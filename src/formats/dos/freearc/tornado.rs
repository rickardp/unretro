// Tornado, LZ77 with four entropy coders: docs/freearc/tornado.md.

use super::codec::{Decoded, NO_MEMORY, PIECE, UNSUPPORTED};
use super::input::{Input, TRUNCATED};
use crate::compat::{Box, Vec};

const BAD: &str = "has invalid Tornado data";
const TOO_LARGE: &str = "has a Tornado window over the size limit";

const MAX_WINDOW: usize = 1 << 30;
// Matches may reach this far back whatever window the header names.
const MIN_WINDOW: usize = 256 << 10;
const FIRST_WINDOW: usize = 64 << 10;

// Length and distance of the match that ends the data.
const END: u64 = 0x3FFF_FFFF;

const DISTANCE_BITS: [u8; 32] = [
    4, 4, 5, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13, 14, 14, 15, 15, 16, 17,
    18, 19, 21, 23, 30,
];
const DISTANCES: [(u32, u32); 32] = ranges(DISTANCE_BITS);
// Of the bit coder.
const SHORT_LENGTHS: [(u32, u32); 8] = ranges([0, 0, 0, 1, 2, 4, 8, 30]);
// Of the Huffman and arithmetic coders.
const LENGTHS: [(u32, u32); 16] = ranges([0, 0, 0, 0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 8, 30]);

// Base and extra bits of codes whose ranges follow one another.
const fn ranges<const N: usize>(bits: [u8; N]) -> [(u32, u32); N] {
    let mut table = [(0, 0); N];
    let mut base = 0;
    let mut code = 0;
    while code < N {
        table[code] = (base, bits[code] as u32);
        base += 1 << bits[code];
        code += 1;
    }
    table
}

const SYMBOLS: usize = 842;
const FIRST_MATCH: usize = 256;
const REBUILD: usize = 832;
const REPEAT_BYTE: usize = 833;
// Length values that announce a table instead of a match.
const TABLES: core::ops::RangeInclusive<u64> = 101..=104;

enum Item {
    Literal(u8),
    Match { len: u64, distance: u32 },
    Table { width: usize, rows: u32 },
}

enum Coder {
    Bytes { flags: u32, items: u32 },
    Bits(BitReader),
    Huffman(BitReader, Box<Huffman>),
    Arithmetic(RangeDecoder, Box<Frequencies>),
}

pub(super) struct Tornado<'a> {
    input: Input<'a>,
    coder: Option<Coder>,
    min_match: u64,
    distances: [u32; 4],
    window: Window,
    match_left: u64,
    distance: usize,
    ended: bool,
}

impl<'a> Tornado<'a> {
    // The stream describes itself, so the parameters do not matter.
    #[allow(clippy::unnecessary_wraps)]
    pub(super) fn new(input: Input<'a>, _parameters: &str) -> Decoded<Self> {
        Ok(Self {
            input,
            coder: None,
            min_match: 0,
            distances: [0; 4],
            window: Window::new(),
            match_left: 0,
            distance: 0,
            ended: false,
        })
    }

    fn start(&mut self) -> Decoded<()> {
        let [coder, min_match] = bytes(&mut self.input)?;
        self.min_match = min_match.into();
        let window = self.input.u32()? as usize;
        if window > MAX_WINDOW {
            return Err(TOO_LARGE);
        }
        self.window.size = window.max(MIN_WINDOW);
        self.coder = Some(match coder {
            1 => Coder::Bytes { flags: 0, items: 0 },
            2 => Coder::Bits(BitReader::new()),
            3 => Coder::Huffman(BitReader::new(), Box::new(Huffman::new())),
            4 => Coder::Arithmetic(
                RangeDecoder::new(&mut self.input)?,
                Box::new(Frequencies::new()),
            ),
            _ => return Err(UNSUPPORTED),
        });
        Ok(())
    }

    pub(super) fn next(&mut self, out: &mut Vec<u8>) -> Decoded<bool> {
        if self.ended {
            return Ok(false);
        }
        if self.coder.is_none() {
            self.start()?;
        }
        while out.len() + self.window.waiting() < PIECE {
            if self.match_left > 0 {
                let room = PIECE - out.len() - self.window.waiting();
                let len = usize::try_from(self.match_left).map_or(room, |left| left.min(room));
                self.window.copy(self.distance, len, out)?;
                self.match_left -= len as u64;
                continue;
            }
            match self.item()? {
                Item::Literal(byte) => self.window.push(byte, out)?,
                Item::Match { len, distance } => {
                    if len == END && u64::from(distance) == END {
                        self.finish(out)?;
                        break;
                    }
                    let distance = distance as usize;
                    if distance == 0
                        || !self.window.reaches(distance)
                        || len > 2 * self.window.size as u64
                    {
                        return Err(BAD);
                    }
                    self.distance = distance;
                    self.match_left = len;
                }
                Item::Table { width, rows } => {
                    self.window.flush(out);
                    let size = u64::from(rows) * width as u64;
                    if self.window.table.left > 0 || size == 0 || size > 2 * self.window.size as u64
                    {
                        return Err(BAD);
                    }
                    self.window.table = Table {
                        left: size,
                        width,
                        column: 0,
                        row: [0; 4],
                        carry: false,
                    };
                }
            }
        }
        self.window.flush(out);
        Ok(true)
    }

    fn finish(&mut self, out: &mut Vec<u8>) -> Decoded<()> {
        self.window.flush(out);
        self.ended = true;
        let unread = match &self.coder {
            Some(Coder::Bits(bits) | Coder::Huffman(bits, _)) => bits.count >= 8,
            _ => false,
        };
        if unread || self.window.table.left > 0 || !self.input.peek()?.is_empty() {
            return Err(BAD);
        }
        Ok(())
    }

    #[inline]
    fn item(&mut self) -> Decoded<Item> {
        let input = &mut self.input;
        match &mut self.coder {
            Some(Coder::Bytes { flags, items }) => {
                if *items == 0 {
                    *items = 16;
                    *flags = input.u32()?;
                }
                *items -= 1;
                let kind = *flags & 3;
                *flags >>= 2;
                byte_item(input, kind, self.min_match)
            }
            Some(Coder::Bits(bits)) => {
                let code = bits.take(9, input)?;
                if code < 256 {
                    return Ok(Item::Literal(code as u8));
                }
                let (base, extra) = SHORT_LENGTHS[(code >> 5) as usize - 8];
                let len = u64::from(base + bits.take(extra, input)?) + self.min_match;
                let (base, extra) = DISTANCES[(code & 31) as usize];
                let distance = base + bits.take(extra, input)?;
                Ok(Item::Match { len, distance })
            }
            Some(Coder::Huffman(bits, codes)) => {
                let symbol = loop {
                    let symbol = codes.symbol(bits, input)?;
                    if symbol != REBUILD {
                        break symbol;
                    }
                    let mode = bits.take(3, input)?;
                    codes.rebuild(mode as usize)?;
                };
                codes.count(symbol);
                self.symbol_item(symbol)
            }
            Some(Coder::Arithmetic(range, frequencies)) => {
                let symbol = frequencies.symbol(range, input)?;
                self.symbol_item(symbol)
            }
            None => Err(BAD),
        }
    }

    fn extra(&mut self, bits: u32) -> Decoded<u32> {
        match &mut self.coder {
            Some(Coder::Huffman(reader, _)) => reader.take(bits, &mut self.input),
            Some(Coder::Arithmetic(range, _)) => range.bits(bits, &mut self.input),
            _ => Err(BAD),
        }
    }

    #[inline]
    fn symbol_item(&mut self, symbol: usize) -> Decoded<Item> {
        if symbol < FIRST_MATCH {
            return Ok(Item::Literal(symbol as u8));
        }
        if symbol >= REBUILD {
            if symbol != REPEAT_BYTE {
                return Err(BAD);
            }
            return Ok(Item::Match {
                len: 1,
                distance: self.distances[0],
            });
        }
        let (base, extra) = LENGTHS[symbol % 16];
        let value = u64::from(base + self.extra(extra)?);
        let code = (symbol - FIRST_MATCH) / 16;
        let distance = if code < 4 {
            self.distances[..=code].rotate_right(1);
            self.distances[0]
        } else {
            let (base, extra) = DISTANCES[code - 4];
            let distance = base + self.extra(extra)? + 1;
            self.distances.rotate_right(1);
            self.distances[0] = distance;
            distance
        };
        Ok(if TABLES.contains(&value) {
            Item::Table {
                width: (value - TABLES.start()) as usize + 1,
                rows: distance,
            }
        } else {
            let skipped = if value > *TABLES.end() { 4 } else { 0 };
            Item::Match {
                len: value - skipped + self.min_match,
                distance,
            }
        })
    }
}

fn bytes<const N: usize>(input: &mut Input<'_>) -> Decoded<[u8; N]> {
    if let Some(&bytes) = input.peek()?.first_chunk::<N>() {
        input.skip(N);
        return Ok(bytes);
    }
    let mut bytes = [0; N];
    for byte in &mut bytes {
        *byte = input.byte()?.ok_or(TRUNCATED)?;
    }
    Ok(bytes)
}

fn byte_item(input: &mut Input<'_>, kind: u32, min_match: u64) -> Decoded<Item> {
    let (len, distance) = match kind {
        0 => return Ok(Item::Literal(bytes::<1>(input)?[0])),
        1 => {
            let value = u32::from(u16::from_le_bytes(bytes(input)?));
            (value >> 12, value & 0xFFF)
        }
        2 => {
            let [a, b, c] = bytes(input)?;
            let value = u32::from_le_bytes([a, b, c, 0]);
            (value >> 18, value & 0x3_FFFF)
        }
        _ => {
            let [mut len] = bytes(input)?;
            let mut high = 0;
            if len == 255 {
                [high, len] = bytes(input)?;
            }
            let len = if len == 254 {
                let [a, b, c, low] = bytes(input)?;
                u32::from_le_bytes([low, a, b, c])
            } else {
                len.into()
            };
            let [a, b, c] = bytes(input)?;
            (len, u32::from_le_bytes([a, b, c, high]))
        }
    };
    Ok(Item::Match {
        len: u64::from(len) + min_match,
        distance,
    })
}

// =============================================================================
// History and output
// =============================================================================

// A run of rows that are stored as differences to the row before.
struct Table {
    left: u64,
    width: usize,
    column: usize,
    row: [u8; 4],
    carry: bool,
}

// Matches copy from the bytes as decoded, before tables are restored.
struct Window {
    // Ring of the last `size` bytes, enlarged as it fills.
    ring: Vec<u8>,
    size: usize,
    at: usize,
    // From where on the ring is not in the output yet.
    flushed: usize,
    // Whether all of the ring has been written.
    full: bool,
    table: Table,
}

impl Window {
    const fn new() -> Self {
        Self {
            ring: Vec::new(),
            size: 0,
            at: 0,
            flushed: 0,
            full: false,
            table: Table {
                left: 0,
                width: 1,
                column: 0,
                row: [0; 4],
                carry: false,
            },
        }
    }

    const fn waiting(&self) -> usize {
        self.at - self.flushed
    }

    const fn reaches(&self, distance: usize) -> bool {
        distance <= self.at || (self.full && distance <= self.size)
    }

    // Makes room for at least one byte at `at`.
    #[cold]
    fn turn(&mut self, out: &mut Vec<u8>) -> Decoded<()> {
        if self.at < self.size {
            let len = (2 * self.at).clamp(FIRST_WINDOW, self.size);
            self.ring
                .try_reserve_exact(len - self.ring.len())
                .map_err(|_| NO_MEMORY)?;
            self.ring.resize(len, 0);
        } else {
            self.flush(out);
            self.full = true;
            self.at = 0;
            self.flushed = 0;
        }
        Ok(())
    }

    #[inline]
    fn push(&mut self, byte: u8, out: &mut Vec<u8>) -> Decoded<()> {
        if self.at == self.ring.len() {
            self.turn(out)?;
        }
        self.ring[self.at] = byte;
        self.at += 1;
        Ok(())
    }

    // The caller has checked that `distance` is within reach.
    fn copy(&mut self, distance: usize, mut len: usize, out: &mut Vec<u8>) -> Decoded<()> {
        while len > 0 {
            if self.at == self.ring.len() {
                self.turn(out)?;
            }
            let from = if distance <= self.at {
                self.at - distance
            } else {
                self.at + self.size - distance
            };
            let run = len
                .min(self.ring.len() - self.at)
                .min(self.ring.len() - from);
            if distance >= run {
                self.ring.copy_within(from..from + run, self.at);
            } else if distance == 1 {
                let byte = self.ring[from];
                self.ring[self.at..self.at + run].fill(byte);
            } else {
                for index in 0..run {
                    self.ring[self.at + index] = self.ring[from + index];
                }
            }
            self.at += run;
            len -= run;
        }
        Ok(())
    }

    fn flush(&mut self, out: &mut Vec<u8>) {
        let mut decoded = &self.ring[self.flushed..self.at];
        self.flushed = self.at;
        let table = &mut self.table;
        if table.left > 0 {
            let len = usize::try_from(table.left).map_or(decoded.len(), |x| x.min(decoded.len()));
            table.left -= len as u64;
            for &byte in &decoded[..len] {
                let above = &mut table.row[table.column];
                let (sum, first) = byte.overflowing_add(*above);
                let (sum, second) = sum.overflowing_add(u8::from(table.carry));
                *above = sum;
                out.push(sum);
                table.column += 1;
                table.carry = first || second;
                if table.column == table.width {
                    table.column = 0;
                    table.carry = false;
                }
            }
            decoded = &decoded[len..];
        }
        out.extend_from_slice(decoded);
    }
}

// =============================================================================
// Bit and Huffman coders
// =============================================================================

// Bits of `held` above `count` may already hold what the next `fill` adds.
struct BitReader {
    held: u64,
    count: u32,
}

impl BitReader {
    const fn new() -> Self {
        Self { held: 0, count: 0 }
    }

    // Holds at least 56 bits afterwards, fewer only at the end.
    #[inline]
    fn fill(&mut self, input: &mut Input<'_>) -> Decoded<()> {
        if let Some(&word) = input.peek()?.first_chunk::<8>() {
            self.held |= u64::from_le_bytes(word) << self.count;
            let taken = (63 - self.count) / 8;
            input.skip(taken as usize);
            self.count += taken * 8;
            return Ok(());
        }
        while self.count < 56 {
            let Some(byte) = input.byte()? else {
                break;
            };
            self.held |= u64::from(byte) << self.count;
            self.count += 8;
        }
        Ok(())
    }

    #[inline]
    fn skip(&mut self, len: u32) -> Decoded<()> {
        self.count = self.count.checked_sub(len).ok_or(TRUNCATED)?;
        self.held >>= len;
        Ok(())
    }

    // Up to 32 bits.
    #[inline]
    fn take(&mut self, len: u32, input: &mut Input<'_>) -> Decoded<u32> {
        if self.count < len {
            self.fill(input)?;
        }
        let value = self.held & ((1 << len) - 1);
        self.skip(len)?;
        Ok(value as u32)
    }
}

const LOOKUP_BITS: u32 = 11;
// Marks an inner node, as opposed to a symbol.
const INNER: u16 = 1 << 15;

struct Huffman {
    counts: [u32; SYMBOLS],
    // Children of the inner nodes, in the order they were made.
    nodes: [[u16; 2]; SYMBOLS - 1],
    // For the next `LOOKUP_BITS` bits the node reached and the bits used.
    lookup: [(u16, u8); 1 << LOOKUP_BITS],
    // Symbols decoded, less what the rebuilds so far have used up.
    credit: u64,
}

impl Huffman {
    fn new() -> Self {
        let mut codes = Self {
            counts: [1; SYMBOLS],
            nodes: [[0; 2]; SYMBOLS - 1],
            lookup: [(0, 0); 1 << LOOKUP_BITS],
            credit: 4096,
        };
        codes.build();
        codes
    }

    fn count(&mut self, symbol: usize) {
        self.counts[symbol] = self.counts[symbol].saturating_add(1);
        self.credit += 1;
    }

    fn rebuild(&mut self, mode: usize) -> Decoded<()> {
        // Encoders rebuild after thousands of symbols. Without a limit a few
        // bits of input could each time ask for all this work.
        self.credit = self.credit.checked_sub(64).ok_or(BAD)?;
        self.build();
        let divisor = [2, 3, 4, 6, 8, 10, 12, 16][mode];
        for count in &mut self.counts {
            *count -= if (2..divisor).contains(count) {
                1
            } else {
                *count / divisor
            };
        }
        Ok(())
    }

    fn build(&mut self) {
        let mut leaves = [0u16; SYMBOLS];
        for (leaf, symbol) in leaves.iter_mut().zip(0..) {
            *leaf = symbol;
        }
        leaves.sort_unstable_by_key(|&symbol| (self.counts[usize::from(symbol)], symbol));

        // Both the leaves and the inner nodes come in ascending weight.
        let mut weights = [u64::MAX; SYMBOLS + 1];
        let (mut leaf, mut inner) = (0, 0);
        for made in 0..SYMBOLS - 1 {
            let leaf_weight = |index: usize| {
                leaves
                    .get(index)
                    .map_or(u64::MAX, |&symbol| self.counts[usize::from(symbol)].into())
            };
            let (a1, a2) = (leaf_weight(leaf), leaf_weight(leaf + 1));
            let (b1, b2) = (weights[inner], weights[inner + 1]);
            let node = |index: usize| INNER | index as u16;
            (self.nodes[made], weights[made]) = if a2 < b1 {
                leaf += 2;
                ([leaves[leaf - 2], leaves[leaf - 1]], a1 + a2)
            } else if a1 > b2 {
                inner += 2;
                ([node(inner - 2), node(inner - 1)], b1 + b2)
            } else {
                leaf += 1;
                inner += 1;
                ([leaves[leaf - 1], node(inner - 1)], a1 + b1)
            };
        }

        // The slots of a code repeat at intervals of 2^length, so each level
        // of the tree is written over the one above.
        let root = INNER | (SYMBOLS - 2) as u16;
        self.lookup[0] = (root, 0);
        for depth in 0..LOOKUP_BITS {
            let half = 1 << depth;
            for slot in 0..half {
                let (node, len) = self.lookup[slot];
                if node & INNER == 0 {
                    self.lookup[slot + half] = (node, len);
                } else {
                    let [left, right] = self.nodes[usize::from(node ^ INNER)];
                    self.lookup[slot] = (left, len + 1);
                    self.lookup[slot + half] = (right, len + 1);
                }
            }
        }
    }

    #[inline]
    fn symbol(&self, bits: &mut BitReader, input: &mut Input<'_>) -> Decoded<usize> {
        if bits.count < LOOKUP_BITS {
            bits.fill(input)?;
        }
        let slot = bits.held as usize & ((1 << LOOKUP_BITS) - 1);
        let (mut node, len) = self.lookup[slot];
        bits.skip(len.into())?;
        while node & INNER != 0 {
            let side = bits.take(1, input)?;
            node = self.nodes[usize::from(node ^ INNER)][side as usize];
        }
        Ok(node.into())
    }
}

// =============================================================================
// Arithmetic coder
// =============================================================================

struct RangeDecoder {
    range: u32,
    code: u32,
}

impl RangeDecoder {
    fn new(input: &mut Input<'_>) -> Decoded<Self> {
        let [_, code @ ..] = bytes::<5>(input)?;
        Ok(Self {
            range: u32::MAX,
            code: u32::from_be_bytes(code),
        })
    }

    // Value in a total of 2^`bits`, up to 24.
    #[inline]
    fn query(&mut self, bits: u32) -> Decoded<u32> {
        self.range >>= bits;
        let value = self.code / self.range;
        if value >> bits == 0 {
            Ok(value)
        } else {
            Err(BAD)
        }
    }

    #[inline]
    fn narrow(&mut self, low: u32, width: u32, input: &mut Input<'_>) -> Decoded<()> {
        self.code -= low * self.range;
        self.range *= width;
        while self.range < 1 << 24 {
            let byte = input.byte()?.ok_or(TRUNCATED)?;
            self.range <<= 8;
            self.code = (self.code << 8) | u32::from(byte);
        }
        Ok(())
    }

    // Up to 39 bits as far as the coder goes; no table asks for more than 30.
    fn bits(&mut self, len: u32, input: &mut Input<'_>) -> Decoded<u32> {
        if len > 24 {
            let low = self.bits(15, input)?;
            return Ok((self.bits(len - 15, input)? << 15) | low);
        }
        if len == 0 {
            return Ok(0);
        }
        let value = self.query(len)?;
        self.narrow(value, 1, input)?;
        Ok(value)
    }
}

const TOTAL_BITS: u32 = 14;

struct Frequencies {
    live: [u16; SYMBOLS],
    // Sum of the coding counts before each symbol.
    sums: [u16; SYMBOLS + 1],
    lookup: [u16; 1 << TOTAL_BITS],
    // Symbols until the live counts become the coding counts.
    budget: u16,
}

impl Frequencies {
    fn new() -> Self {
        let mut live = [19; SYMBOLS];
        live[..386].fill(20);
        let mut frequencies = Self {
            live,
            sums: [0; SYMBOLS + 1],
            lookup: [0; 1 << TOTAL_BITS],
            budget: 0,
        };
        frequencies.rescale();
        frequencies
    }

    // The live counts add up to 2^`TOTAL_BITS` here.
    fn rescale(&mut self) {
        let mut sum = 0;
        self.budget = 0;
        for (symbol, live) in self.live.iter_mut().enumerate() {
            self.sums[symbol] = sum;
            let end = sum + *live;
            self.lookup[usize::from(sum)..usize::from(end)].fill(symbol as u16);
            sum = end;
            let loss = if (2..6).contains(live) { 1 } else { *live / 6 };
            *live -= loss;
            self.budget += loss;
        }
        self.sums[SYMBOLS] = sum;
    }

    #[inline]
    fn symbol(&mut self, range: &mut RangeDecoder, input: &mut Input<'_>) -> Decoded<usize> {
        let value = range.query(TOTAL_BITS)?;
        let symbol = usize::from(self.lookup[value as usize]);
        let low = self.sums[symbol];
        range.narrow(low.into(), (self.sums[symbol + 1] - low).into(), input)?;
        self.live[symbol] += 1;
        self.budget -= 1;
        if self.budget == 0 {
            self.rescale();
        }
        Ok(symbol)
    }
}
