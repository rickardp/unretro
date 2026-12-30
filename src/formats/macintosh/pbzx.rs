//! Reader for pbzx files, the compressed payloads of newer macOS installer
//! packages: chunks that are each an `.xz` stream or stored as they are.

use crate::compat::{String, Vec, format};
use crate::error::{Error, Result};
use crate::format::ContainerFormat;
use crate::formats::common::xz_decode::xz_decode;
use crate::sanitize_path_component;
use crate::{Container, ContainerInfo, Entry, Metadata};

const MAGIC: &[u8; 4] = b"pbzx";
// The magic and the largest size of a chunk.
const HEADER_LEN: usize = 12;
// The decoded and the stored size of the chunk.
const CHUNK_HEADER_LEN: usize = 16;

/// Whether `data` starts with a pbzx header.
#[must_use]
pub fn is_pbzx_file(data: &[u8]) -> bool {
    data.len() >= HEADER_LEN && data.starts_with(MAGIC)
}

fn malformed(what: impl core::fmt::Display) -> Error {
    Error::invalid_format(format!("Invalid pbzx file: {what}"))
}

struct Chunk<'a> {
    size: u64,
    stored: &'a [u8],
}

fn chunks(data: &[u8]) -> Result<Vec<Chunk<'_>>> {
    if !is_pbzx_file(data) {
        return Err(malformed("no header"));
    }
    let mut rest = &data[HEADER_LEN..];
    let mut chunks = Vec::new();
    let mut total = 0u64;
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
        total = total.saturating_add(size);
        if total > crate::MAX_DECOMPRESSED_SIZE {
            return Err(Error::decompression("pbzx: the content is too large"));
        }
        chunks.push(Chunk { size, stored });
        rest = next;
    }
    Ok(chunks)
}

fn decode(data: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut append = |bytes: &[u8]| {
        out.try_reserve(bytes.len())
            .map_err(|_| Error::decompression("pbzx: not enough memory"))?;
        out.extend_from_slice(bytes);
        Ok::<_, Error>(())
    };
    for (index, chunk) in chunks(data)?.iter().enumerate() {
        // Data that does not get smaller is stored.
        if chunk.stored.len() as u64 == chunk.size {
            append(chunk.stored)?;
            continue;
        }
        let problem = |what: &str| Error::decompression(format!("pbzx chunk {index}: {what}"));
        let decoded = xz_decode(chunk.stored, chunk.size, chunk.size)
            .map_err(|error| problem(error.message().unwrap_or("unreadable")))?;
        if decoded.data.len() as u64 != chunk.size {
            return Err(problem("the data has the wrong size"));
        }
        append(&decoded.data)?;
    }
    Ok(out)
}

/// Container for a pbzx file, which holds a single file.
pub struct PbzxContainer {
    prefix: String,
    inner_name: String,
    data: Vec<u8>,
}

impl PbzxContainer {
    pub fn from_bytes(
        data: &[u8],
        prefix: String,
        inner_name: String,
        _depth: u32,
    ) -> Result<Self> {
        Ok(Self {
            prefix,
            inner_name,
            data: decode(data)?,
        })
    }
}

impl Container for PbzxContainer {
    fn prefix(&self) -> &str {
        &self.prefix
    }

    fn visit(&self, visitor: &mut dyn FnMut(&Entry<'_>) -> Result<bool>) -> Result<()> {
        let name = sanitize_path_component(&self.inner_name);
        let path = format!("{}/{name}", self.prefix);
        let metadata = Metadata::new().with_compression_method("lzma2");
        let entry = Entry::new(&path, &self.prefix, &self.data).with_metadata(&metadata);
        visitor(&entry)?;
        Ok(())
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
}
