//! Blocks and decoded contents of a folder.

use core::fmt;

use super::listing::{le16, le32};
use super::lzx::Lzx;
use super::quantum::Quantum;
use super::window::FRAME;
use super::{Cabinet, Decoded, Reason};
use crate::compat::{Box, Vec};
use crate::formats::common::inflate::BlockInflater;
use crate::limits::max_decompressed_size;

const BLOCK_HEADER: usize = 8;

// Decoded bytes allowed per byte of the set. Members are streamed, so this
// bounds time rather than memory.
const OUTPUT_RATIO: u64 = 1024;
const OUTPUT_FLOOR: u64 = 16 * 1024 * 1024;

// Work left for a set whose folders and members may all share the same data.
pub(super) struct Effort {
    // Packed bytes to look at.
    packed: u64,
    // Bytes to decode, and bytes to hand out.
    decoded: u64,
    delivered: u64,
}

impl Effort {
    pub(super) fn for_input(len: u64) -> Self {
        let output = len.saturating_mul(OUTPUT_RATIO).max(OUTPUT_FLOOR);
        Self {
            // Folders do not overlap in a sound cabinet.
            packed: len.saturating_mul(2).saturating_add(65536),
            decoded: output,
            delivered: output,
        }
    }

    // For one lookup, out of the `work` that all of them share.
    pub(super) fn for_lookup(len: u64, work: u64) -> Self {
        Self {
            decoded: work,
            delivered: work,
            ..Self::for_input(len)
        }
    }

    pub(super) fn deliver(&mut self, bytes: usize) -> Decoded<()> {
        charge(&mut self.delivered, bytes)
    }

    pub(super) const fn total(&self) -> u64 {
        self.packed
            .saturating_add(self.decoded)
            .saturating_add(self.delivered)
    }
}

fn charge(left: &mut u64, bytes: usize) -> Decoded<()> {
    *left = left.checked_sub(bytes as u64).ok_or(Reason::OverBudget)?;
    Ok(())
}

// =============================================================================
// Compression methods
// =============================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Method {
    Stored,
    Mszip,
    // With the exponent of the window size.
    Quantum(u32),
    Lzx(u32),
}

impl Method {
    pub(super) fn from_kind(kind: u16) -> Decoded<Self> {
        let window = u32::from(kind >> 8);
        match kind & 0x0F {
            0 => Ok(Self::Stored),
            1 => Ok(Self::Mszip),
            2 if (10..=21).contains(&window) => Ok(Self::Quantum(window)),
            3 if (15..=21).contains(&window) => Ok(Self::Lzx(window)),
            2 | 3 => Err(Reason::Damaged),
            _ => Err(Reason::Unsupported),
        }
    }

    pub(super) const fn max_packed(self) -> usize {
        match self {
            Self::Stored => 32768,
            Self::Mszip => 32780,
            Self::Quantum(_) | Self::Lzx(_) => 38912,
        }
    }

    pub(super) fn decoder(self) -> Decoder {
        match self {
            Self::Stored => Decoder::Stored,
            Self::Mszip => Decoder::Mszip(BlockInflater::new(), Vec::new()),
            Self::Quantum(window) => Decoder::Quantum(Quantum::new(window)),
            Self::Lzx(window) => Decoder::Lzx(Lzx::new(window)),
        }
    }
}

impl fmt::Display for Method {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Stored => f.write_str("stored"),
            Self::Mszip => f.write_str("mszip"),
            Self::Quantum(window) => write!(f, "quantum:{window}"),
            Self::Lzx(window) => write!(f, "lzx:{window}"),
        }
    }
}

#[allow(clippy::large_enum_variant)]
pub(super) enum Decoder {
    Stored,
    // With the end of the output so far, for matches to refer to.
    Mszip(BlockInflater, Vec<u8>),
    Quantum(Quantum),
    Lzx(Lzx),
}

impl Decoder {
    // Appends the `size` bytes that `packed` holds. After an error the
    // decoder is of no more use.
    pub(super) fn block(&mut self, packed: &[u8], size: usize, out: &mut Vec<u8>) -> Decoded<()> {
        match self {
            Self::Stored => {
                if packed.len() != size {
                    return Err(Reason::Damaged);
                }
                out.extend_from_slice(packed);
                Ok(())
            }
            Self::Mszip(inflater, history) => {
                let stream = packed.strip_prefix(b"CK").ok_or(Reason::Damaged)?;
                if history.len() > 4 * FRAME {
                    history.drain(..history.len() - FRAME);
                }
                let start = history.len();
                inflater
                    .append(stream, size, history)
                    .map_err(|_| Reason::Damaged)?;
                out.extend_from_slice(&history[start..]);
                Ok(())
            }
            Self::Quantum(decoder) => decoder.block(packed, size, out),
            Self::Lzx(decoder) => decoder.block(packed, size, out),
        }
    }
}

// =============================================================================
// Blocks
// =============================================================================

// Exclusive OR of the 32-bit words of `bytes`; an incomplete one at the end
// has its bytes in the opposite order.
pub(super) fn checksum(seed: u32, bytes: &[u8]) -> u32 {
    let mut words = bytes.chunks_exact(4);
    let sum = words.by_ref().fold(seed, |sum, word| {
        sum ^ u32::from_le_bytes([word[0], word[1], word[2], word[3]])
    });
    let rest = words.remainder();
    sum ^ rest
        .iter()
        .fold(0, |number, &byte| (number << 8) | u32::from(byte))
}

// A CFDATA entry: the whole of a block, or its part in one cabinet.
#[derive(Clone, Copy)]
struct Part<'a> {
    checksum: u32,
    // Sizes and reserve, then the packed bytes.
    sizes: &'a [u8],
    packed: &'a [u8],
}

impl Part<'_> {
    fn is_intact(&self) -> bool {
        let sum = checksum(0, self.packed);
        // Whether the reserve counts is unsettled; it is always zero.
        self.checksum == 0
            || self.checksum == checksum(sum, self.sizes)
            || self.checksum == checksum(sum, &self.sizes[..4])
    }
}

// Reads the blocks of a folder in order, across its cabinets.
#[derive(Clone)]
pub(super) struct Pieces<'a> {
    cabinets: &'a [Cabinet],
    rest: &'a [(usize, usize)],
    ends_later: bool,
    max_packed: usize,
    kind: Option<u16>,
    // The current piece.
    data: &'a [u8],
    reserve: usize,
    pos: usize,
    left: u16,
    // Where blocks beyond the counted ones would have to end. `None` if there
    // are none: only a count of full blocks may have been too large to store.
    uncounted: Option<usize>,
}

impl<'a> Pieces<'a> {
    pub(super) fn new(
        cabinets: &'a [Cabinet],
        pieces: &'a [(usize, usize)],
        ends_later: bool,
        max_packed: usize,
    ) -> Self {
        let uncounted = match pieces {
            &[(cabinet, index)] if !ends_later => {
                let listing = &cabinets[cabinet].listing;
                let folder = &listing.folders[index];
                (folder.blocks > 0).then(|| listing.next_folder_after(folder.start))
            }
            _ => None,
        };
        Self {
            cabinets,
            rest: pieces,
            ends_later,
            max_packed,
            kind: None,
            data: &[],
            reserve: 0,
            pos: 0,
            left: 0,
            uncounted,
        }
    }

    // Moves on to the first block of the next piece that has any.
    fn next_piece(&mut self) -> Decoded<bool> {
        while self.left == 0 {
            let Some((&(cabinet, index), rest)) = self.rest.split_first() else {
                return Ok(false);
            };
            self.rest = rest;
            let cabinet = &self.cabinets[cabinet];
            let folder = &cabinet.listing.folders[index];
            if *self.kind.get_or_insert(folder.kind) != folder.kind {
                return Err(Reason::Damaged);
            }
            self.data = &cabinet.data;
            self.reserve = cabinet.listing.data_reserve;
            self.pos = folder.start;
            self.left = folder.blocks;
        }
        Ok(true)
    }

    fn part(&mut self) -> Decoded<(Part<'a>, usize)> {
        let read = || {
            let header = self.data.get(self.pos..)?;
            let packed_len = usize::from(le16(header, 4)?);
            let body = header.get(4..)?;
            let sizes_len = 4 + self.reserve;
            let part = Part {
                checksum: le32(header, 0)?,
                sizes: body.get(..sizes_len)?,
                packed: body.get(sizes_len..)?.get(..packed_len)?,
            };
            Some((part, usize::from(le16(header, 6)?)))
        };
        let (part, size) = read().ok_or(Reason::Truncated)?;
        self.pos += BLOCK_HEADER + self.reserve + part.packed.len();
        Ok((part, size))
    }

    // Collects the parts of the next block and returns its unpacked size, or
    // `None` after the last one.
    fn next_block(&mut self, parts: &mut Vec<Part<'a>>) -> Decoded<Option<usize>> {
        parts.clear();
        let mut packed = 0;
        loop {
            if !self.next_piece()? {
                if let Some(end) = self.uncounted.filter(|&end| self.pos < end) {
                    self.data = &self.data[..end];
                    self.left = u16::MAX;
                    continue;
                }
                return match (self.ends_later, parts.is_empty()) {
                    (true, _) => Err(Reason::LaterCabinet),
                    (false, true) => Ok(None),
                    (false, false) => Err(Reason::Damaged),
                };
            }
            let (part, size) = self.part()?;
            self.left -= 1;
            packed += part.packed.len();
            if packed > self.max_packed || size > FRAME {
                return Err(Reason::Damaged);
            }
            parts.push(part);
            if size != FRAME {
                self.uncounted = None;
            }
            if size > 0 {
                return Ok(Some(size));
            }
            if self.left > 0 {
                return Err(Reason::Damaged);
            }
        }
    }
}

// Unpacked size that the headers of a folder's blocks promise, and why there
// is no more.
pub(super) struct Extent {
    size: u64,
    end: Reason,
}

pub(super) fn extent_of(mut pieces: Pieces<'_>, needed: u64, effort: &mut Effort) -> Extent {
    let mut parts = Vec::new();
    let mut size = 0;
    while size < needed {
        let end = match pieces.next_block(&mut parts) {
            Ok(Some(block)) => {
                size += block as u64;
                let packed = parts
                    .iter()
                    .map(|part| part.packed.len() + BLOCK_HEADER)
                    .sum();
                match charge(&mut effort.packed, packed) {
                    Ok(()) => continue,
                    Err(reason) => reason,
                }
            }
            Ok(None) => Reason::Truncated,
            Err(reason) => reason,
        };
        return Extent { size, end };
    }
    Extent {
        size,
        end: Reason::Truncated,
    }
}

// Decoded bytes of a folder. Members are asked for in order of their offset.
pub(super) struct Contents<'a> {
    pieces: Pieces<'a>,
    parts: Vec<Part<'a>>,
    // A block put together from several parts.
    joined: Vec<u8>,
    extent: Extent,
    decoder: Box<Decoder>,
    // Decoded bytes from folder offset `base` on.
    bytes: Vec<u8>,
    base: u64,
    failure: Option<Reason>,
}

impl<'a> Contents<'a> {
    pub(super) const fn new(pieces: Pieces<'a>, extent: Extent, decoder: Box<Decoder>) -> Self {
        Self {
            pieces,
            parts: Vec::new(),
            joined: Vec::new(),
            extent,
            decoder,
            bytes: Vec::new(),
            base: 0,
            failure: None,
        }
    }

    pub(super) fn member(&mut self, offset: u64, size: u32, effort: &mut Effort) -> Decoded<&[u8]> {
        let end = offset + u64::from(size);
        if end > self.extent.size {
            return Err(self.extent.end);
        }
        let size = size as usize;
        if size > max_decompressed_size() {
            return Err(Reason::TooLarge);
        }
        effort.deliver(size)?;

        self.drop_before(offset);
        while self.base + (self.bytes.len() as u64) < end {
            if let Some(reason) = self.failure {
                return Err(reason);
            }
            if let Err(reason) = self.decode_block(effort) {
                self.failure = Some(reason);
            }
            self.drop_before(offset);
        }
        let start = (offset - self.base) as usize;
        Ok(&self.bytes[start..start + size])
    }

    // The first `len` bytes of the folder, or those before the damage.
    pub(super) fn into_start(mut self, len: u64, effort: &mut Effort) -> Vec<u8> {
        let len = len.min(self.extent.size);
        while (self.bytes.len() as u64) < len && self.decode_block(effort).is_ok() {}
        self.bytes
    }

    fn drop_before(&mut self, offset: u64) {
        let unused = (offset - self.base).min(self.bytes.len() as u64) as usize;
        // Moving the rest down only now and then keeps the cost in proportion
        // when many members overlap.
        if unused > self.bytes.len() / 2 {
            self.bytes.drain(..unused);
            self.base += unused as u64;
        }
    }

    fn decode_block(&mut self, effort: &mut Effort) -> Decoded<()> {
        let size = self
            .pieces
            .next_block(&mut self.parts)?
            .ok_or(Reason::Truncated)?;
        charge(&mut effort.decoded, size)?;
        if !self.parts.iter().all(Part::is_intact) {
            return Err(Reason::Checksum);
        }
        let packed = if let [part] = self.parts[..] {
            part.packed
        } else {
            self.joined.clear();
            for part in &self.parts {
                self.joined.extend_from_slice(part.packed);
            }
            &self.joined
        };
        self.bytes.try_reserve(size).map_err(|_| Reason::TooLarge)?;
        let before = self.bytes.len();
        let result = self.decoder.block(packed, size, &mut self.bytes);
        if result.is_err() {
            self.bytes.truncate(before);
        }
        result
    }
}
