// Chunks: compressed runs of data with one or more files in them.

use super::blocks::zlib_body;
use super::digest::{sha1, sha256};
use super::version::Layout;
use crate::compat::{Box, Cow, Vec};
use crate::formats::common::bzip2::bunzip2;
use crate::formats::common::crc32::crc32;
use crate::formats::common::inflate::BlockInflater;
use crate::formats::common::lzma::{LzmaStream, lzma_parse_props, lzma2_decode, lzma2_dict_size};
use crate::formats::common::md5::md5;
use crate::formats::common::zlib::adler32;
use crate::limits::max_decompressed_size;

pub(super) const MAGIC: &[u8; 4] = b"zlb\x1A";
// A compressed LZMA2 piece is decoded in one go, so it may reach this far
// past the last file.
const LZMA2_PIECE: usize = 1 << 21;
// The largest bzip2 block; undoing it is work even if nothing comes out.
const BZIP2_BLOCK: u64 = 900_000;
// Decoded bytes before the current file that are not worth moving away.
const SMALL_PREFIX: usize = 1 << 16;

// Why members are left out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub(super) enum Reason {
    Damaged,
    Checksum,
    Truncated,
    Unsupported,
    Encrypted,
    MissingSlice,
    BadPlace,
    TooLarge,
    OverBudget,
}

impl Reason {
    pub(super) const ALL: [Self; 9] = [
        Self::Damaged,
        Self::Checksum,
        Self::Truncated,
        Self::Unsupported,
        Self::Encrypted,
        Self::MissingSlice,
        Self::BadPlace,
        Self::TooLarge,
        Self::OverBudget,
    ];

    pub(super) const fn text(self) -> &'static str {
        match self {
            Self::Damaged => "has damaged compressed data",
            Self::Checksum => "fails its checksum",
            Self::Truncated => "extends past the end of its data",
            Self::Unsupported => "uses an unsupported compression method",
            Self::Encrypted => "is encrypted",
            Self::MissingSlice => "is in a file of the set that is not available",
            Self::BadPlace => "has an impossible position in the data",
            Self::TooLarge => "is too large to hold in memory",
            Self::OverBudget => "exceeds the size budget for this installer",
        }
    }
}

pub(super) type Decoded<T> = core::result::Result<T, Reason>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) enum Method {
    Stored,
    Zlib,
    Bzip2,
    Lzma,
    Lzma2,
    Zstandard,
}

impl Method {
    pub(super) const fn name(self) -> &'static str {
        match self {
            Self::Stored => "stored",
            Self::Zlib => "deflate",
            Self::Bzip2 => "bzip2",
            Self::Lzma => "lzma",
            Self::Lzma2 => "lzma2",
            Self::Zstandard => "zstd",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Checksum {
    Adler32(u32),
    Crc32(u32),
    Md5([u8; 16]),
    Sha1([u8; 20]),
    Sha256([u8; 32]),
}

impl Checksum {
    pub(super) fn matches(&self, data: &[u8]) -> bool {
        match self {
            Self::Adler32(stored) => adler32(data) == *stored,
            Self::Crc32(stored) => crc32(data) == *stored,
            Self::Md5(stored) => md5(data) == *stored,
            Self::Sha1(stored) => sha1(data) == *stored,
            Self::Sha256(stored) => sha256(data) == *stored,
        }
    }
}

// How the targets of x86 calls and jumps were changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Filter {
    // All 32 bits of all of them.
    Whole,
    // The low 24 bits of near ones, block by block.
    Low24,
    // Also with the high byte following the sign.
    Low24Signed,
}

impl Filter {
    pub(super) fn of(layout: &Layout) -> Self {
        if layout.before(5, 2, 0) {
            Self::Whole
        } else if layout.before(5, 3, 9) {
            Self::Low24
        } else {
            Self::Low24Signed
        }
    }

    // Restores a whole file.
    pub(super) fn undo(self, data: &mut [u8]) {
        if self == Self::Whole {
            undo_whole(data);
            return;
        }
        // Positions are only ever used modulo 2^24.
        let mut base = 0u32;
        for block in data.chunks_mut(1 << 16) {
            undo_block(block, base, self == Self::Low24Signed);
            base = base.wrapping_add(1 << 16);
        }
    }
}

const fn is_branch(byte: u8) -> bool {
    byte == 0xE8 || byte == 0xE9
}

#[allow(clippy::cast_possible_truncation)]
fn undo_whole(data: &mut [u8]) {
    let mut pos = 0;
    while pos < data.len() {
        let byte = data[pos];
        pos += 1;
        if !is_branch(byte) {
            continue;
        }
        let end = data.len().min(pos + 4);
        let operand = &mut data[pos..end];
        let mut value = [0; 4];
        value[..operand.len()].copy_from_slice(operand);
        // Positions wrap with the operands.
        let next = (pos as u32).wrapping_add(4);
        let value = u32::from_le_bytes(value).wrapping_sub(next).to_le_bytes();
        operand.copy_from_slice(&value[..operand.len()]);
        pos = end;
    }
}

fn undo_block(block: &mut [u8], base: u32, signed: bool) {
    let mut at = 0;
    // The offset of the byte after the operand.
    let mut next = base.wrapping_add(5);
    while at + 5 <= block.len() {
        if !is_branch(block[at]) {
            at += 1;
            next = next.wrapping_add(1);
            continue;
        }
        let operand = &mut block[at + 1..at + 5];
        if operand[3] == 0 || operand[3] == 0xFF {
            let low = u32::from_le_bytes([operand[0], operand[1], operand[2], 0]);
            let [a, b, c, _] = low.wrapping_sub(next).to_le_bytes();
            operand[..3].copy_from_slice(&[a, b, c]);
            if signed && c & 0x80 != 0 {
                operand[3] = !operand[3];
            }
        }
        at += 5;
        next = next.wrapping_add(5);
    }
}

// The bytes of a chunk after its magic.
pub(super) struct Packed<'a> {
    pub data: Cow<'a, [u8]>,
    // Why there are fewer than there should be.
    pub shortage: Option<Reason>,
}

// An LZMA stream that is decoded as far as it is asked for.
struct Unfinished<'a> {
    stream: LzmaStream,
    packed: Cow<'a, [u8]>,
    pos: usize,
}

// The files of one chunk, in the order of their offsets.
pub(super) struct Contents<'a> {
    // `None` if what is decoded is all there is.
    unfinished: Option<Box<Unfinished<'a>>>,
    // The whole chunk, if it is not compressed.
    stored: Option<Cow<'a, [u8]>>,
    // Decoded bytes from offset `base` on.
    decoded: Vec<u8>,
    base: u64,
    // Bytes decoded past the last file.
    pub(super) excess: u64,
    // Why there are no more.
    failure: Reason,
}

impl<'a> Contents<'a> {
    // `needed` is where the last file ends.
    pub(super) fn open(method: Method, packed: Packed<'a>, needed: u64) -> Decoded<Self> {
        let Packed { data, shortage } = packed;
        let mut contents = Self {
            unfinished: None,
            stored: None,
            decoded: Vec::new(),
            base: 0,
            excess: 0,
            failure: shortage.unwrap_or(Reason::Damaged),
        };
        let size = usize::try_from(needed)
            .ok()
            .filter(|&size| size <= max_decompressed_size());
        let out = &mut contents.decoded;
        // What was decoded before an error is kept where the decoder allows it.
        match method {
            Method::Stored => contents.stored = Some(data),
            Method::Zlib => {
                let size = size.ok_or(Reason::TooLarge)?;
                let body = zlib_body(&data).ok_or(contents.failure)?;
                let _ = BlockInflater::new().append(body, size, out);
            }
            Method::Bzip2 => {
                let size = size.ok_or(Reason::TooLarge)?;
                if let Ok(result) = bunzip2(&data, needed, size as u64) {
                    *out = result.data;
                } else if data.starts_with(b"BZh") {
                    contents.excess = BZIP2_BLOCK;
                }
            }
            Method::Lzma => {
                let (properties, dictionary) =
                    lzma_parse_props(&data).map_err(|_| contents.failure)?;
                let dictionary = u64::from(dictionary).min(needed);
                contents.unfinished = Some(Box::new(Unfinished {
                    stream: LzmaStream::new(properties, dictionary, Some(needed))
                        .map_err(|_| Reason::Damaged)?,
                    packed: data,
                    pos: 5,
                }));
            }
            Method::Lzma2 => {
                let size = size.ok_or(Reason::TooLarge)?;
                let (&property, stream) = data.split_first().ok_or(contents.failure)?;
                let dictionary = lzma2_dict_size(property).map_err(|_| Reason::Damaged)?;
                let limit = size.saturating_add(LZMA2_PIECE);
                let _ = lzma2_decode(stream, dictionary, out, limit as u64);
                contents.excess = (out.len() as u64).saturating_sub(needed);
            }
            Method::Zstandard => return Err(Reason::Unsupported),
        }
        Ok(contents)
    }

    // Decodes more, if there is any.
    fn advance(&mut self) -> bool {
        let Some(source) = &mut self.unfinished else {
            return false;
        };
        let before = self.decoded.len();
        let rest = source.packed.get(source.pos..).unwrap_or_default();
        let used = source.stream.next(rest, true, &mut self.decoded);
        source.pos += used.as_ref().copied().unwrap_or(0);
        if used.is_err() || self.decoded.len() == before {
            self.unfinished = None;
        }
        self.decoded.len() > before
    }

    // `offset` never decreases from one call to the next.
    pub(super) fn file(&mut self, offset: u64, size: u64) -> Decoded<&[u8]> {
        let size = usize::try_from(size).map_err(|_| Reason::TooLarge)?;
        let mut start = usize::try_from(offset.checked_sub(self.base).ok_or(Reason::Damaged)?)
            .map_err(|_| Reason::TooLarge)?;
        while self.stored.is_none() && self.decoded.len() < start.saturating_add(size) {
            let passed = start.min(self.decoded.len());
            if passed > SMALL_PREFIX.max(self.decoded.len() / 2) {
                self.decoded.drain(..passed);
                self.base += passed as u64;
                start -= passed;
            }
            if !self.advance() {
                return Err(self.failure);
            }
        }
        let end = start.checked_add(size).ok_or(Reason::TooLarge)?;
        let data = self.stored.as_deref().unwrap_or(&self.decoded);
        data.get(start..end).ok_or(self.failure)
    }

    // Everything that can be decoded.
    #[cfg(not(all(feature = "no_std", not(feature = "std"))))]
    pub(super) fn into_all(mut self) -> Vec<u8> {
        while self.advance() {}
        self.decoded
    }
}
