use super::window::Window;
use super::{Decoded, Reason};
use crate::compat::Vec;

const LITERALS: usize = 256;
const MAX_MAIN_SYMBOLS: usize = LITERALS + 8 * 50;
const LENGTH_SYMBOLS: usize = 249;
const PRETREE_SYMBOLS: usize = 20;
const ALIGNED_SYMBOLS: usize = 8;

const MAX_CODE_LEN: usize = 16;
const LOOKUP_BITS: usize = 10;

// Offsets of the folder from which frames are no longer translated.
const TRANSLATED_BYTES: u64 = 32768 * 32768;

// Bits come from little-endian 16-bit words, most significant bit first.
struct BitReader<'a> {
    data: &'a [u8],
    pos: usize,
    // Unread bits, left-aligned. Holds whole words, less what was consumed.
    bits: u64,
    count: u32,
}

impl<'a> BitReader<'a> {
    const fn new(data: &'a [u8], pos: usize) -> Self {
        Self {
            data,
            pos,
            bits: 0,
            count: 0,
        }
    }

    // Leaves at least 32 bits unless the data runs out.
    #[inline(always)]
    fn refill(&mut self) {
        while self.count <= 32 {
            let Some(&[low, high]) = self
                .data
                .get(self.pos..)
                .and_then(|rest| rest.first_chunk::<2>())
            else {
                return;
            };
            self.bits |= u64::from(u16::from_le_bytes([low, high])) << (48 - self.count);
            self.count += 16;
            self.pos += 2;
        }
    }

    #[inline(always)]
    fn consume(&mut self, count: u32) -> Decoded<()> {
        if count > self.count {
            return Err(Reason::Damaged);
        }
        self.bits <<= count;
        self.count -= count;
        Ok(())
    }

    // `count` is at most 32.
    #[inline(always)]
    fn take(&mut self, count: u32) -> Decoded<u32> {
        if self.count < count {
            self.refill();
        }
        let value = (self.bits >> 1 >> (63 - count)) as u32;
        self.consume(count)?;
        Ok(value)
    }

    // Skips to the next word boundary, a whole word if already at one, and
    // returns the position there.
    fn end_of_word(&mut self) -> Decoded<usize> {
        self.refill();
        self.consume(match self.count % 16 {
            0 => 16,
            partial => partial,
        })?;
        Ok(self.pos - (self.count / 8) as usize)
    }
}

// Canonical prefix code: shorter codes first, equal lengths in symbol order.
struct Huffman<const SYMBOLS: usize> {
    // (symbol << 5) | length for codes of up to LOOKUP_BITS bits, else 0.
    lookup: [u16; 1 << LOOKUP_BITS],
    // Per length: first code, exclusive upper bound left-aligned to 16 bits,
    // and index of the first symbol in `symbols`.
    first: [u32; MAX_CODE_LEN + 1],
    upper: [u32; MAX_CODE_LEN + 1],
    offset: [u16; MAX_CODE_LEN + 1],
    symbols: [u16; SYMBOLS],
}

impl<const SYMBOLS: usize> Huffman<SYMBOLS> {
    const fn new() -> Self {
        Self {
            lookup: [0; 1 << LOOKUP_BITS],
            first: [0; MAX_CODE_LEN + 1],
            upper: [0; MAX_CODE_LEN + 1],
            offset: [0; MAX_CODE_LEN + 1],
            symbols: [0; SYMBOLS],
        }
    }

    // `lengths` holds at most SYMBOLS entries, each at most MAX_CODE_LEN.
    fn build(&mut self, lengths: &[u8]) -> Decoded<()> {
        let mut counts = [0u32; MAX_CODE_LEN + 1];
        for &len in lengths {
            counts[usize::from(len)] += 1;
        }
        let mut code = 0u32;
        let mut index = 0u32;
        let mut next = [0u32; MAX_CODE_LEN + 1];
        for len in 1..=MAX_CODE_LEN {
            code <<= 1;
            self.first[len] = code;
            self.offset[len] = index as u16;
            next[len] = index;
            code += counts[len];
            index += counts[len];
            if code > 1 << len {
                return Err(Reason::Damaged);
            }
            self.upper[len] = code << (MAX_CODE_LEN - len);
        }
        if code != 1 << MAX_CODE_LEN {
            return Err(Reason::Damaged);
        }

        self.lookup.fill(0);
        for (symbol, &len) in lengths.iter().enumerate() {
            let len = usize::from(len);
            if len == 0 {
                continue;
            }
            let slot = next[len];
            next[len] += 1;
            self.symbols[slot as usize] = symbol as u16;
            if len <= LOOKUP_BITS {
                let code = self.first[len] + (slot - u32::from(self.offset[len]));
                let shift = LOOKUP_BITS - len;
                let base = (code as usize) << shift;
                self.lookup[base..base + (1 << shift)].fill(((symbol as u16) << 5) | len as u16);
            }
        }
        Ok(())
    }

    // For a tree that may go unused: any use of it then fails.
    fn clear(&mut self) {
        self.lookup.fill(0);
        self.upper.fill(0);
    }

    // The caller has refilled `bits`.
    #[inline(always)]
    fn decode(&self, bits: &mut BitReader<'_>) -> Decoded<usize> {
        let entry = self.lookup[(bits.bits >> (64 - LOOKUP_BITS)) as usize];
        if entry != 0 {
            bits.consume(u32::from(entry & 31))?;
            return Ok(usize::from(entry >> 5));
        }
        self.decode_long(bits)
    }

    fn decode_long(&self, bits: &mut BitReader<'_>) -> Decoded<usize> {
        let code = (bits.bits >> (64 - MAX_CODE_LEN)) as u32;
        for len in LOOKUP_BITS + 1..=MAX_CODE_LEN {
            if code < self.upper[len] {
                let rank = (code >> (MAX_CODE_LEN - len)) - self.first[len];
                bits.consume(len as u32)?;
                let symbol = self.symbols[usize::from(self.offset[len]) + rank as usize];
                return Ok(usize::from(symbol));
            }
        }
        Err(Reason::Damaged)
    }
}

// First distance, plus 2, and number of extra bits of a position slot.
const fn position(slot: usize) -> (u32, u32) {
    let slot = slot as u32;
    match slot {
        0..=3 => (slot, 0),
        4..=35 => {
            let extra = slot / 2 - 1;
            ((2 + slot % 2) << extra, extra)
        }
        _ => ((slot - 34) << 17, 17),
    }
}

const POSITIONS: [(u32, u32); 50] = {
    let mut table = [(0, 0); 50];
    let mut slot = 0;
    while slot < table.len() {
        table[slot] = position(slot);
        slot += 1;
    }
    table
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum BlockKind {
    Verbatim,
    Aligned,
    Uncompressed,
}

pub(super) struct Lzx {
    window: Window,
    max_distance: usize,
    main_symbols: usize,
    // R0, R1, R2.
    repeated: [u32; 3],
    main_lengths: [u8; MAX_MAIN_SYMBOLS],
    length_lengths: [u8; LENGTH_SYMBOLS],
    main: Huffman<MAX_MAIN_SYMBOLS>,
    length: Huffman<LENGTH_SYMBOLS>,
    aligned: Huffman<ALIGNED_SYMBOLS>,
    pretree: Huffman<PRETREE_SYMBOLS>,
    kind: BlockKind,
    block_left: usize,
    // The current uncompressed block has an odd size.
    odd: bool,
    // The byte that pads such a block was not in the frame it ended in.
    pad_due: bool,
    // Size the call translation wraps at, once read; 0 for none.
    translation: Option<u32>,
    // Folder offset of the current frame.
    offset: u64,
}

impl Lzx {
    // `exponent` is 15 to 21.
    pub(super) fn new(exponent: u32) -> Self {
        let slots = match exponent {
            20 => 42,
            21 => 50,
            _ => 2 * exponent as usize,
        };
        Self {
            window: Window::new(exponent),
            max_distance: (1 << exponent) - 3,
            main_symbols: LITERALS + 8 * slots,
            repeated: [1; 3],
            main_lengths: [0; MAX_MAIN_SYMBOLS],
            length_lengths: [0; LENGTH_SYMBOLS],
            main: Huffman::new(),
            length: Huffman::new(),
            aligned: Huffman::new(),
            pretree: Huffman::new(),
            kind: BlockKind::Verbatim,
            block_left: 0,
            odd: false,
            pad_due: false,
            translation: None,
            offset: 0,
        }
    }

    pub(super) fn block(&mut self, packed: &[u8], size: usize, out: &mut Vec<u8>) -> Decoded<()> {
        self.window.begin_frame(size)?;
        let skipped = usize::from(core::mem::take(&mut self.pad_due));
        let mut bits = BitReader::new(packed, skipped);

        let translation = match self.translation {
            Some(size) => size,
            None => {
                let size = if bits.take(1)? == 1 {
                    bits.take(32)?
                } else {
                    0
                };
                if size > i32::MAX as u32 {
                    return Err(Reason::Damaged);
                }
                self.translation = Some(size);
                size
            }
        };

        while self.window.missing() > 0 {
            if self.block_left == 0 {
                self.block_header(&mut bits)?;
                continue;
            }
            let run = self.block_left.min(self.window.missing());
            if self.kind == BlockKind::Uncompressed {
                let from = bits.pos;
                let bytes = packed
                    .get(from..)
                    .and_then(|rest| rest.get(..run))
                    .ok_or(Reason::Damaged)?;
                self.window.extend(bytes)?;
                bits.pos = from + run;
            } else {
                let end = self.window.missing() - run;
                if self.kind == BlockKind::Aligned {
                    self.symbols::<true>(&mut bits, end)?;
                } else {
                    self.symbols::<false>(&mut bits, end)?;
                }
            }
            self.block_left -= run;
            if self.block_left == 0 && self.odd {
                self.odd = false;
                if bits.pos < packed.len() {
                    bits.pos += 1;
                } else {
                    self.pad_due = true;
                }
            }
        }

        let start = out.len();
        out.extend_from_slice(self.window.frame(size));
        if translation != 0 && self.offset < TRANSLATED_BYTES {
            translate_calls(&mut out[start..], self.offset as i32, translation as i32);
        }
        self.offset += size as u64;
        Ok(())
    }

    fn block_header(&mut self, bits: &mut BitReader<'_>) -> Decoded<()> {
        self.kind = match bits.take(3)? {
            1 => BlockKind::Verbatim,
            2 => BlockKind::Aligned,
            3 => BlockKind::Uncompressed,
            _ => return Err(Reason::Damaged),
        };
        let size = bits.take(24)? as usize;
        if self.kind == BlockKind::Uncompressed {
            let at = bits.end_of_word()?;
            let repeated = bits
                .data
                .get(at..)
                .and_then(|rest| rest.first_chunk::<12>())
                .ok_or(Reason::Damaged)?;
            for (distance, bytes) in self.repeated.iter_mut().zip(repeated.chunks_exact(4)) {
                *distance = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
            }
            *bits = BitReader::new(bits.data, at + 12);
            self.odd = size % 2 != 0;
        } else {
            if self.kind == BlockKind::Aligned {
                let mut lengths = [0; ALIGNED_SYMBOLS];
                for len in &mut lengths {
                    *len = bits.take(3)? as u8;
                }
                self.aligned.build(&lengths)?;
            }
            let (literals, matches) = self.main_lengths[..self.main_symbols].split_at_mut(LITERALS);
            read_lengths(bits, &mut self.pretree, literals)?;
            read_lengths(bits, &mut self.pretree, matches)?;
            self.main.build(&self.main_lengths[..self.main_symbols])?;
            read_lengths(bits, &mut self.pretree, &mut self.length_lengths)?;
            if self.length_lengths.iter().all(|&len| len == 0) {
                self.length.clear();
            } else {
                self.length.build(&self.length_lengths)?;
            }
        }
        self.block_left = size;
        Ok(())
    }

    // Decodes until the frame lacks no more than `end` bytes.
    fn symbols<const ALIGNED: bool>(
        &mut self,
        bits: &mut BitReader<'_>,
        end: usize,
    ) -> Decoded<()> {
        while self.window.missing() > end {
            bits.refill();
            let symbol = self.main.decode(bits)?;
            if symbol < LITERALS {
                self.window.push(symbol as u8)?;
                continue;
            }
            let symbol = symbol - LITERALS;
            let len = match symbol % 8 {
                7 => self.length.decode(bits)? + 9,
                header => header + 2,
            };
            let distance = match symbol / 8 {
                0 => self.repeated[0],
                recent @ (1 | 2) => {
                    self.repeated.swap(0, recent);
                    self.repeated[0]
                }
                slot => {
                    let (base, extra) = POSITIONS[slot];
                    let footer = if ALIGNED && extra >= 3 {
                        let upper = bits.take(extra - 3)? * 8;
                        bits.refill();
                        upper + self.aligned.decode(bits)? as u32
                    } else {
                        bits.take(extra)?
                    };
                    let distance = base + footer - 2;
                    self.repeated = [distance, self.repeated[0], self.repeated[1]];
                    distance
                }
            } as usize;
            if distance > self.max_distance || len > self.window.missing() - end {
                return Err(Reason::Damaged);
            }
            self.window.copy(distance, len)?;
        }
        Ok(())
    }
}

// Updates a section of code lengths, sent as differences.
fn read_lengths(
    bits: &mut BitReader<'_>,
    pretree: &mut Huffman<PRETREE_SYMBOLS>,
    lengths: &mut [u8],
) -> Decoded<()> {
    let mut pretree_lengths = [0; PRETREE_SYMBOLS];
    for len in &mut pretree_lengths {
        *len = bits.take(4)? as u8;
    }
    pretree.build(&pretree_lengths)?;

    let changed = |old: u8, symbol: usize| ((usize::from(old) + 17 - symbol) % 17) as u8;
    let mut at = 0;
    while at < lengths.len() {
        bits.refill();
        let old = lengths[at];
        let (run, len) = match pretree.decode(bits)? {
            17 => (bits.take(4)? + 4, 0),
            18 => (bits.take(5)? + 20, 0),
            19 => {
                let run = bits.take(1)? + 4;
                bits.refill();
                match pretree.decode(bits)? {
                    symbol @ 0..=16 => (run, changed(old, symbol)),
                    _ => return Err(Reason::Damaged),
                }
            }
            symbol => (1, changed(old, symbol)),
        };
        lengths
            .get_mut(at..at + run as usize)
            .ok_or(Reason::Damaged)?
            .fill(len);
        at += run as usize;
    }
    Ok(())
}

// Turns the absolute targets of x86 calls back into relative ones. `offset`
// is that of `frame` in the folder, below 2^30.
fn translate_calls(frame: &mut [u8], offset: i32, size: i32) {
    let end = frame.len().saturating_sub(10);
    let mut at = 0;
    while let Some(next) = frame[..end]
        .get(at..)
        .and_then(|rest| rest.iter().position(|&byte| byte == 0xE8))
    {
        at += next;
        let current = offset + at as i32;
        if let Some(target) = frame[at + 1..].first_chunk_mut::<4>() {
            let value = i32::from_le_bytes(*target);
            if value >= -current && value < size {
                let relative = if value >= 0 {
                    value - current
                } else {
                    value + size
                };
                *target = relative.to_le_bytes();
            }
        }
        at += 5;
    }
}
