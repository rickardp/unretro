//! Reader for pbzx files, the compressed payloads of newer macOS installer
//! packages: chunks that are each an `.xz` stream or stored as they are.

#[cfg(feature = "common")]
use core::ops::Range;

#[cfg(feature = "common")]
use crate::Streamed;
#[cfg(feature = "common")]
use crate::compat::{Box, Cow, ToOwned};
use crate::compat::{String, Vec, format};
use crate::error::{Error, Result};
use crate::format::ContainerFormat;
use crate::formats::common::xz_decode::xz_append;
#[cfg(feature = "common")]
use crate::formats::common::{
    cpio::{CpioContainer, is_cpio_archive},
    input::{Input, Locked},
};
use crate::sanitize_path_component;
use crate::{Container, ContainerInfo, Entry, MAX_DECOMPRESSED_SIZE, Metadata};

const MAGIC: &[u8; 4] = b"pbzx";
// The magic and the largest size of a chunk.
const HEADER_LEN: usize = 12;
// The decoded and the stored size of the chunk.
const CHUNK_HEADER_LEN: usize = 16;

// Bytes the chunks may decode to per stored byte, if that is more than the
// limit for a single file.
const OUTPUT_RATIO: u64 = 64;

// What lookups of single files may decode, relative to the whole.
#[cfg(feature = "common")]
const LOOKUP_RATIO: u64 = 8;
#[cfg(feature = "common")]
const USUAL_CHUNK: u64 = 64 * 1024 * 1024;
#[cfg(feature = "common")]
const LOOKUP_FLOOR: u64 = 64 * 1024 * 1024;

/// Whether `data` starts with a pbzx header.
#[must_use]
pub fn is_pbzx_file(data: &[u8]) -> bool {
    data.len() >= HEADER_LEN && data.starts_with(MAGIC)
}

fn malformed(what: impl core::fmt::Display) -> Error {
    Error::invalid_format(format!("Invalid pbzx file: {what}"))
}

struct Chunk<'a> {
    // Where the content lies in that of the file.
    #[cfg_attr(not(feature = "common"), allow(dead_code))]
    start: u64,
    size: u64,
    stored: &'a [u8],
}

fn too_large() -> Error {
    Error::decompression("pbzx: the content is too large")
}

impl Chunk<'_> {
    // Data that does not get smaller is stored.
    const fn is_stored(&self) -> bool {
        self.stored.len() as u64 == self.size
    }

    #[cfg(feature = "common")]
    const fn end(&self) -> u64 {
        self.start + self.size
    }

    // Adds the content to `out`, which is left as it was if that fails.
    fn decode(&self, index: usize, out: &mut Vec<u8>) -> Result<()> {
        let len = out.len();
        let problem = |what: &str| Error::decompression(format!("pbzx chunk {index}: {what}"));
        let end = usize::try_from(self.size)
            .ok()
            .and_then(|size| len.checked_add(size))
            .ok_or_else(too_large)?;
        let done = if self.is_stored() {
            out.try_reserve(self.stored.len())
                .map_err(|_| problem("not enough memory"))
                .map(|()| out.extend_from_slice(self.stored))
        } else {
            xz_append(self.stored, out, end)
                .map_err(|error| problem(error.message().unwrap_or("unreadable")))
        };
        let done = done.and_then(|()| {
            if out.len() == end {
                Ok(())
            } else {
                Err(problem("the data has the wrong size"))
            }
        });
        if done.is_err() {
            out.truncate(len);
        }
        done
    }
}

fn chunks(data: &[u8]) -> Result<Vec<Chunk<'_>>> {
    if !is_pbzx_file(data) {
        return Err(malformed("no header"));
    }
    let mut rest = &data[HEADER_LEN..];
    let mut chunks = Vec::new();
    let mut total = 0u64;
    let limit = (data.len() as u64)
        .saturating_mul(OUTPUT_RATIO)
        .max(MAX_DECOMPRESSED_SIZE);
    while !rest.is_empty() {
        let truncated = || malformed(format_args!("chunk {} is truncated", chunks.len()));
        let (header, body) = rest
            .split_at_checked(CHUNK_HEADER_LEN)
            .ok_or_else(truncated)?;
        let long = |at: usize| {
            let mut bytes = [0; 8];
            bytes.copy_from_slice(&header[at..at + 8]);
            u64::from_be_bytes(bytes)
        };
        let (size, len) = (long(0), long(8));
        let (stored, next) = usize::try_from(len)
            .ok()
            .and_then(|len| body.split_at_checked(len))
            .ok_or_else(truncated)?;
        let start = total;
        total = total.saturating_add(size);
        if total > limit {
            return Err(too_large());
        }
        chunks.push(Chunk {
            start,
            size,
            stored,
        });
        rest = next;
    }
    Ok(chunks)
}

fn decode(data: &[u8]) -> Result<Vec<u8>> {
    let chunks = chunks(data)?;
    let total = chunks.iter().map(|chunk| chunk.size).sum::<u64>();
    if total > MAX_DECOMPRESSED_SIZE {
        return Err(too_large());
    }
    // Growing step by step would take up to three times as much.
    let mut out = Vec::new();
    usize::try_from(total)
        .ok()
        .and_then(|total| out.try_reserve_exact(total).ok())
        .ok_or_else(|| Error::decompression("pbzx: not enough memory"))?;
    for (index, chunk) in chunks.iter().enumerate() {
        chunk.decode(index, &mut out)?;
    }
    Ok(out)
}

// The latest chunk that was decoded, or what is wrong with it.
#[cfg(feature = "common")]
#[derive(Default)]
struct Slot {
    index: Option<usize>,
    // Its memory serves the next chunk too; most have the same size.
    content: Vec<u8>,
    problem: Option<String>,
}

#[cfg(feature = "common")]
impl Slot {
    // Passes on the chunk if it is the one held.
    fn held(&self, index: usize, take: &mut dyn FnMut(&[u8])) -> Option<Result<()>> {
        if self.index != Some(index) {
            return None;
        }
        Some(match &self.problem {
            Some(problem) => Err(Error::decompression(problem.clone())),
            None => {
                take(&self.content);
                Ok(())
            }
        })
    }

    fn load(&mut self, index: usize, chunk: &Chunk<'_>, take: &mut dyn FnMut(&[u8])) -> Result<()> {
        self.index = None;
        self.content.clear();
        // A larger size may be a lie.
        if chunk.size <= USUAL_CHUNK {
            self.content
                .try_reserve_exact(chunk.size as usize)
                .map_err(|_| Error::decompression("pbzx: not enough memory"))?;
        }
        self.problem = chunk
            .decode(index, &mut self.content)
            .err()
            .map(|problem| problem.message().unwrap_or("unreadable").to_owned());
        self.index = Some(index);
        self.held(index, take).unwrap_or(Ok(()))
    }
}

// The content of a pbzx file, of which only a chunk or two are held.
#[cfg(feature = "common")]
struct Content<'a> {
    chunks: Vec<Chunk<'a>>,
    len: usize,
    current: Locked<Slot>,
    // The same for lookups, and the bytes that they may still decode.
    looked_up: Locked<(Slot, u64)>,
}

#[cfg(feature = "common")]
impl<'a> Content<'a> {
    fn new(data: &'a [u8]) -> Result<Self> {
        let chunks = chunks(data)?;
        let total = chunks.last().map_or(0, Chunk::end);
        Ok(Self {
            chunks,
            len: usize::try_from(total).map_err(|_| too_large())?,
            current: Locked::default(),
            looked_up: Locked::new((
                Slot::default(),
                total.saturating_mul(LOOKUP_RATIO).max(LOOKUP_FLOOR),
            )),
        })
    }

    fn gather(
        &self,
        range: Range<usize>,
        mut with_chunk: impl FnMut(usize, &mut dyn FnMut(&[u8])) -> Result<()>,
    ) -> Result<Cow<'_, [u8]>> {
        let mut pos = range.start as u64;
        let end = range.end as u64;
        let first = self.chunks.partition_point(|chunk| chunk.end() <= pos);
        if let Some(chunk) = self.chunks.get(first) {
            if chunk.is_stored() && end <= chunk.end() {
                let start = (pos - chunk.start) as usize;
                return Ok(Cow::Borrowed(&chunk.stored[start..start + range.len()]));
            }
        }
        let mut out = Vec::new();
        out.try_reserve_exact(range.len())
            .map_err(|_| Error::decompression("pbzx: not enough memory"))?;
        for (index, chunk) in self.chunks.iter().enumerate().skip(first) {
            if pos >= end {
                break;
            }
            let part = (pos - chunk.start) as usize..(end.min(chunk.end()) - chunk.start) as usize;
            let mut take = |content: &[u8]| out.extend_from_slice(&content[part.clone()]);
            if chunk.is_stored() {
                take(chunk.stored);
            } else {
                with_chunk(index, &mut take)?;
            }
            pos = chunk.end();
        }
        Ok(Cow::Owned(out))
    }
}

#[cfg(feature = "common")]
impl Input for Content<'_> {
    fn len(&self) -> usize {
        self.len
    }

    fn read(&self, range: Range<usize>) -> Result<Cow<'_, [u8]>> {
        self.gather(range, |index, take| {
            self.current.with(|slot| {
                let held = slot.held(index, take);
                held.unwrap_or_else(|| slot.load(index, &self.chunks[index], take))
            })
        })
    }

    // Leaves the chunk alone that is being visited.
    fn lookup(&self, range: Range<usize>) -> Result<Cow<'_, [u8]>> {
        self.gather(range, |index, take| {
            if let Some(done) = self.current.with(|slot| slot.held(index, take)) {
                return done;
            }
            self.looked_up.with(|(slot, left)| {
                if let Some(done) = slot.held(index, take) {
                    return done;
                }
                let chunk = &self.chunks[index];
                *left = left.checked_sub(chunk.size).ok_or_else(|| {
                    Error::decompression("lookups of files by name exceed their budget")
                })?;
                slot.load(index, chunk, take)
            })
        })
    }
}

/// Container for a pbzx file, which holds a single file.
///
/// The content is decoded when it is visited.
pub struct PbzxContainer<D> {
    prefix: String,
    inner_name: String,
    data: D,
}

impl<D: AsRef<[u8]> + Send + Sync> PbzxContainer<D> {
    pub fn from_bytes(data: D, prefix: String, inner_name: String, _depth: u32) -> Result<Self> {
        chunks(data.as_ref())?;
        Ok(Self {
            prefix,
            inner_name,
            data,
        })
    }

    fn metadata() -> Metadata {
        Metadata::new().with_compression_method("lzma2")
    }

    fn inner_path(&self) -> String {
        let name = sanitize_path_component(&self.inner_name);
        format!("{}/{name}", self.prefix)
    }
}

impl<D: AsRef<[u8]> + Send + Sync> Container for PbzxContainer<D> {
    fn prefix(&self) -> &str {
        &self.prefix
    }

    fn visit(&self, visitor: &mut dyn FnMut(&Entry<'_>) -> Result<bool>) -> Result<()> {
        let data = decode(self.data.as_ref())?;
        let path = self.inner_path();
        let metadata = Self::metadata();
        let entry = Entry::new(&path, &self.prefix, &data).with_metadata(&metadata);
        visitor(&entry)?;
        Ok(())
    }

    #[cfg(feature = "common")]
    fn open_streamed(&self, depth: u32) -> Option<Streamed<'_>> {
        const HEAD: usize = 64 * 1024;
        let content = Content::new(self.data.as_ref()).ok()?;
        let len = content.len;
        let path = self.inner_path();
        let head = content.read(0..len.min(HEAD)).ok()?;
        if !is_cpio_archive(&head)
            || crate::detect_format(&path, Some(&head)) != Some(ContainerFormat::Cpio)
        {
            return None;
        }
        drop(head);
        let archive = CpioContainer::from_bytes(content, path, depth).ok()?;
        Some(Streamed {
            len: Some(len),
            metadata: Self::metadata(),
            archive: Box::new(archive),
        })
    }

    fn info(&self) -> ContainerInfo {
        ContainerInfo {
            path: self.prefix.clone(),
            format: ContainerFormat::Pbzx,
            entry_count: Some(1),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::common::md5::md5;

    const PAYLOAD: &[u8] = include_bytes!("../../../testdata/pbzx/payload.pbzx");
    const BLOCKS: &[u8] = include_bytes!("../../../testdata/pbzx/blocks.pbzx");

    fn build(chunks: &[(u64, &[u8])]) -> Vec<u8> {
        let mut out = MAGIC.to_vec();
        out.extend((1u64 << 24).to_be_bytes());
        for &(size, stored) in chunks {
            out.extend(size.to_be_bytes());
            out.extend((stored.len() as u64).to_be_bytes());
            out.extend(stored);
        }
        out
    }

    #[test]
    fn output_of_apple_tools_is_decoded() {
        let cpio = decode(PAYLOAD).unwrap();
        assert_eq!(cpio.len(), 5120);
        assert!(cpio.starts_with(b"070707"));

        let kinds: Vec<bool> = chunks(BLOCKS)
            .unwrap()
            .iter()
            .map(|chunk| chunk.stored.len() as u64 == chunk.size)
            .collect();
        assert_eq!(kinds, [true, false, false, false, false, false, false]);
        let archive = decode(BLOCKS).unwrap();
        assert_eq!(archive.len(), 99_252);
        let sum: String = md5(&archive).iter().map(|b| format!("{b:02x}")).collect();
        assert!(include_str!("../../../testdata/pbzx/README.md").contains(&sum));
    }

    #[test]
    fn sizes_must_match_and_stay_within_the_limit() {
        let xz = chunks(PAYLOAD).unwrap()[0].stored;
        assert_eq!(decode(&build(&[])).unwrap(), b"");
        let mixed = build(&[(3, b"raw"), (5120, xz), (0, b"")]);
        assert_eq!(decode(&mixed).unwrap().len(), 5123);
        for size in [0, 5119, 5121, 1 << 30] {
            assert!(decode(&build(&[(size, xz)])).is_err(), "{size}");
        }
        assert!(decode(&build(&[(4, b"raw")])).is_err());
        for chunks in [&[(u64::MAX, xz)][..], &[(1 << 31, xz); 3]] {
            let error = decode(&build(chunks)).unwrap_err();
            assert!(error.message().unwrap().contains("too large"));
        }
        let mut long = build(&[(3, b"raw")]);
        long[20..28].copy_from_slice(&u64::MAX.to_be_bytes());
        assert!(decode(&long).is_err());
    }

    #[test]
    fn damage_is_rejected_and_never_panics() {
        for whole in [PAYLOAD, BLOCKS] {
            let mut ends = Vec::from([HEADER_LEN]);
            for chunk in chunks(whole).unwrap() {
                ends.push(ends[ends.len() - 1] + CHUNK_HEADER_LEN + chunk.stored.len());
            }
            for len in (0..whole.len()).filter(|len| !ends.contains(len)) {
                assert!(chunks(&whole[..len]).is_err(), "{len}");
            }
        }
        for at in 0..PAYLOAD.len() {
            for bits in [1, 0x80, 0xff] {
                let mut data = PAYLOAD.to_vec();
                data[at] ^= bits;
                let _ = decode(&data);
            }
        }
    }

    #[cfg(feature = "common")]
    #[test]
    fn content_is_the_same_in_pieces() {
        let xz = chunks(PAYLOAD).unwrap()[0].stored;
        let mixed = build(&[(3, b"raw"), (5120, xz), (0, b""), (4, b"tail"), (5120, xz)]);
        for data in [&mixed[..], BLOCKS] {
            let whole = decode(data).unwrap();
            let content = Content::new(data).unwrap();
            assert_eq!(content.len(), whole.len());
            for start in (0..=whole.len()).step_by(997) {
                for len in [0, 1, 4, 5130, usize::MAX] {
                    let range = start..start.saturating_add(len).min(whole.len());
                    assert_eq!(*content.read(range.clone()).unwrap(), whole[range.clone()]);
                    assert_eq!(*content.lookup(range.clone()).unwrap(), whole[range]);
                }
            }
        }
        let content = Content::new(&mixed).unwrap();
        assert!(matches!(
            content.read(5123..5127),
            Ok(Cow::Borrowed(b"tail"))
        ));
    }

    #[cfg(feature = "common")]
    #[test]
    fn only_cpio_archives_are_streamed() {
        let opens = |data: &[u8]| {
            let file = PbzxContainer::from_bytes(data, "a".into(), "a".into(), 3).unwrap();
            file.open_streamed(2)
                .map(|it| (it.len, it.archive.prefix().to_owned()))
        };
        assert_eq!(opens(PAYLOAD), Some((Some(5120), "a/a".to_owned())));
        assert_eq!(opens(BLOCKS), None);
        assert_eq!(opens(&build(&[])), None);
    }

    // A damaged chunk stays damaged, and lookups run out.
    #[cfg(feature = "common")]
    #[test]
    fn work_on_chunks_is_bounded() {
        let xz = chunks(PAYLOAD).unwrap()[0].stored;
        let data = build(&[(5119, xz), (5120, xz)]);
        let content = Content::new(&data).unwrap();
        assert!(content.read(0..1).is_err());
        assert!(
            content
                .current
                .with(|slot| slot.index == Some(0) && slot.problem.is_some())
        );
        assert!(content.read(0..1).is_err());
        assert_eq!(content.read(5119..5122).unwrap().len(), 3);
        content.looked_up.with(|(_, left)| *left = 5119);
        // The chunk at hand costs nothing.
        assert!(content.lookup(5119..5122).is_ok());
        assert!(content.lookup(0..1).is_err());
        assert!(content.read(0..1).is_err());
        let error = content.lookup(5119..5122).unwrap_err();
        assert!(error.message().unwrap().contains("budget"));
    }
}
