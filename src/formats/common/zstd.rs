//! Zstandard frames (RFC 8878).
mod block;
mod checksum;
#[cfg(all(feature = "edit", feature = "common"))]
pub(crate) mod edit;
#[cfg(all(feature = "edit", any(feature = "common", feature = "dos")))]
pub(crate) mod encode;
mod entropy;
#[cfg(feature = "dos")]
pub(crate) mod stream;

#[cfg(feature = "common")]
use super::pieces::{Codec, Pieces, Wrapped};
use crate::compat::Vec;
#[cfg(feature = "common")]
use crate::compat::{String, format};
#[cfg(feature = "common")]
use crate::{
    Container, ContainerFormat, ContainerInfo, Entry, Metadata, Streamed, sanitize_path_component,
};
use crate::{Error, Result};
use checksum::Checksum;

const MAGIC: u32 = 0xfd2fb528;
const SKIP: core::ops::RangeInclusive<u32> = 0x184d2a50..=0x184d2a5f;
const BLOCK: usize = 128 << 10;
const MAX_WINDOW: usize = 128 << 20;
// Output kept beyond the window before it is moved.
const MAX_SLACK: usize = 4 << 20;

fn invalid() -> Error {
    Error::decompression("invalid or truncated Zstandard data")
}
fn take<'a>(input: &mut &'a [u8], n: usize) -> Result<&'a [u8]> {
    let (part, rest) = input.split_at_checked(n).ok_or_else(invalid)?;
    *input = rest;
    Ok(part)
}
fn number(input: &mut &[u8], n: usize) -> Result<u64> {
    let mut bytes = [0; 8];
    bytes[..n].copy_from_slice(take(input, n)?);
    Ok(u64::from_le_bytes(bytes))
}

/// Recognize a standard frame, optionally preceded by skippable frames.
#[cfg(feature = "common")]
#[must_use]
pub fn is_zstd_file(mut data: &[u8]) -> bool {
    data.starts_with(&MAGIC.to_le_bytes())
        || (matches!(data, [0x50..=0x5f, 0x2a, 0x4d, 0x18, ..])
            && matches!(skip(&mut data, &mut 0), Ok(true)))
}

// Adds what it need not read to `unread`.
fn skip(input: &mut &[u8], unread: &mut u64) -> Result<bool> {
    while !input.is_empty() {
        let magic = number(input, 4)? as u32;
        if magic == MAGIC {
            return Ok(true);
        }
        if !SKIP.contains(&magic) {
            return Err(invalid());
        }
        let n = number(input, 4)? as usize;
        take(input, n)?;
        *unread += n as u64;
    }
    Ok(false)
}

struct Frame {
    window: usize,
    size: Option<u64>,
    sum: Option<Checksum>,
    decoded: u64,
    decoder: block::Decoder,
}

impl Frame {
    fn read(input: &mut &[u8]) -> Result<Self> {
        let flags = take(input, 1)?[0];
        if flags & 8 != 0 {
            return Err(invalid());
        }
        let single = flags & 32 != 0;
        let window = if single {
            None
        } else {
            let desc = take(input, 1)?[0];
            let base = 1u64 << (10 + (desc >> 3));
            Some(base + (base >> 3) * u64::from(desc & 7))
        };
        if number(input, [0, 1, 2, 4][(flags & 3) as usize])? != 0 {
            return Err(Error::unsupported("Zstandard dictionaries are unsupported"));
        }
        let bytes = [usize::from(single), 2, 4, 8][(flags >> 6) as usize];
        let size = match bytes {
            0 => None,
            2 => Some(number(input, 2)? + 256),
            n => Some(number(input, n)?),
        };
        let window = window.or(size).ok_or_else(invalid)?;
        if window > MAX_WINDOW as u64 {
            return Err(Error::unsupported("Zstandard window exceeds 128 MiB"));
        }
        Ok(Self {
            window: window as usize,
            size,
            sum: (flags & 4 != 0).then(Checksum::new),
            decoded: 0,
            decoder: block::Decoder::new(),
        })
    }
}

#[cfg(feature = "common")]
pub(crate) struct Blocks<'a> {
    input: &'a [u8],
    // Of the input when it began.
    len: usize,
    frames: Frames,
}

#[cfg(feature = "common")]
impl<'a> Pieces<'a> for Blocks<'a> {
    type Mark = usize;
    fn start(data: &'a [u8]) -> Self {
        Self {
            input: data,
            len: data.len(),
            frames: Frames::default(),
        }
    }
    fn resume(data: &'a [u8], mark: &usize) -> Result<Self> {
        let mut blocks = Self::start(&data[data.len() - mark..]);
        blocks.frames.seen = true;
        Ok(blocks)
    }
    fn mark(&self) -> Option<usize> {
        self.frames.frame.is_none().then_some(self.input.len())
    }
    fn next(&mut self) -> Result<Option<&[u8]>> {
        self.frames.next(&mut self.input)
    }
    fn input_read(&self) -> u64 {
        (self.len - self.input.len()) as u64 - self.frames.unread
    }
}

#[derive(Default)]
struct Frames {
    frame: Option<Frame>,
    history: Vec<u8>,
    seen: bool,
    // In skippable frames.
    unread: u64,
}

impl Frames {
    // Decodes a block from the start of `input`.
    fn next(&mut self, input: &mut &[u8]) -> Result<Option<&[u8]>> {
        if self.frame.is_none() {
            if !skip(input, &mut self.unread)? {
                return if self.seen { Ok(None) } else { Err(invalid()) };
            }
            self.seen = true;
            self.frame = Some(Frame::read(input)?);
            self.history.clear();
        }
        let frame = self.frame.as_mut().unwrap();
        let header = number(input, 3)? as usize;
        let size = header >> 3;
        let max = frame.window.min(BLOCK);
        if size > max {
            return Err(invalid());
        }
        // Amortize sliding the history without retaining a whole frame.
        let keep = frame.window + frame.window.clamp(BLOCK, MAX_SLACK);
        if self.history.len() > keep {
            self.history.drain(..self.history.len() - frame.window);
        }
        let start = self.history.len();
        let kind = (header >> 1) & 3;
        let need = if kind == 2 { max } else { size };
        if start + need > self.history.capacity() {
            let target = (start * 2).max(start + need).min(keep + max);
            self.history
                .try_reserve_exact(target - start)
                .map_err(|_| Error::decompression("cannot allocate Zstandard window"))?;
        }
        match kind {
            0 => self.history.extend_from_slice(take(input, size)?),
            1 => self.history.resize(start + size, take(input, 1)?[0]),
            2 => frame.decoder.decode(
                take(input, size)?,
                &mut self.history,
                frame.window,
                start + max,
            )?,
            _ => return Err(invalid()),
        }
        let block = &self.history[start..];
        frame.decoded += block.len() as u64;
        if let Some(sum) = &mut frame.sum {
            sum.update(block)
        }
        let last = header & 1 != 0;
        if frame
            .size
            .is_some_and(|n| frame.decoded > n || (last && frame.decoded != n))
        {
            return Err(Error::decompression("Zstandard frame size mismatch"));
        }
        if last {
            if let Some(sum) = &frame.sum {
                if number(input, 4)? as u32 != sum.finish() {
                    return Err(Error::decompression("Zstandard checksum mismatch"));
                }
            }
            self.frame = None;
        }
        Ok(Some(block))
    }
}

#[cfg(feature = "common")]
fn decode(data: &[u8], limit: u64) -> Result<Vec<u8>> {
    let mut blocks = Blocks::start(data);
    let mut out = Vec::new();
    while let Some(piece) = blocks.next()? {
        if out.len() as u64 + piece.len() as u64 > limit {
            return Err(Error::decompression(
                "Zstandard output exceeds the size limit",
            ));
        }
        out.try_reserve(piece.len())
            .map_err(|_| Error::decompression("cannot allocate Zstandard output"))?;
        out.extend_from_slice(piece);
    }
    Ok(out)
}

#[cfg(feature = "common")]
pub(crate) struct Zstd;
#[cfg(feature = "common")]
impl Codec for Zstd {
    type Mark = usize;
    type Pieces<'a> = Blocks<'a>;
    const SPACING: u64 = 1 << 20;
    const MARKS: usize = 16384;
    fn decode(data: &[u8]) -> Result<Vec<u8>> {
        decode(data, crate::MAX_DECOMPRESSED_SIZE)
    }
}

/// Container for Zstandard-compressed files.
///
/// Zstd wraps a single file, so this yields at most one entry.
#[cfg(feature = "common")]
pub struct ZstdContainer<D> {
    /// Display path prefix.
    prefix: String,
    /// Path of the entry, named like the file without .zst.
    path: String,
    content: Wrapped<Zstd, D>,
}

#[cfg(feature = "common")]
impl<D: AsRef<[u8]> + Send + Sync> ZstdContainer<D> {
    /// Open a Zstandard file from bytes.
    ///
    /// Concatenated frames yield one file. With `in_pieces`, large TAR and
    /// cpio payloads are read a block at a time.
    pub fn from_bytes(
        data: D,
        prefix: String,
        inner_name: String,
        in_pieces: bool,
    ) -> Result<Self> {
        let path = format!("{prefix}/{}", sanitize_path_component(&inner_name));
        Ok(Self {
            content: Wrapped::open(data, &path, in_pieces)?,
            prefix,
            path,
        })
    }

    fn metadata() -> Metadata {
        Metadata::new().with_compression_method("zstd")
    }
}

#[cfg(feature = "common")]
impl<D: AsRef<[u8]> + Send + Sync> Container for ZstdContainer<D> {
    fn prefix(&self) -> &str {
        &self.prefix
    }

    fn visit(&self, visitor: &mut dyn FnMut(&Entry<'_>) -> Result<bool>) -> Result<()> {
        let content = self.content.whole()?;
        let metadata = Self::metadata();
        let entry = Entry::new(&self.path, &self.prefix, &content).with_metadata(&metadata);
        visitor(&entry)?;
        Ok(())
    }

    fn open_streamed(&self, _depth: u32) -> Option<Streamed<'_>> {
        let (len, archive) = self.content.archive()?;
        Some(Streamed {
            len,
            metadata: Self::metadata(),
            archive,
        })
    }

    fn info(&self) -> ContainerInfo {
        ContainerInfo {
            path: self.prefix.clone(),
            format: ContainerFormat::Zstd,
            entry_count: Some(1),
        }
    }
}
