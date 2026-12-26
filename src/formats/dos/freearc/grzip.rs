// GRZip II, block sorting: docs/freearc/grzip.md.

use super::codec::{Decoded, NO_MEMORY};
use super::input::{Input, TRUNCATED};
use super::lzp::Positions;
use super::work::Work;
use crate::compat::{Box, Vec};

const BAD: &str = "has invalid GRZip data";

const MAX_BLOCK: usize = 8 << 20;
// No encoder makes a block this much larger than its data.
const MAX_PACKED: usize = 2 * MAX_BLOCK;

const STORED: i32 = -1;
const RECORDS: i32 = -2;
const MODE_ST4: i32 = 1 << 1;
const MODE_MTF: i32 = 1 << 2;
const MODE_RESERVED: i32 = 0xF0;
const STRONG: usize = 1 << 30;

const MAX_LZP_BITS: u32 = 24;
const LZP_LEAD: usize = 4;
const LZP_FLAG: u8 = 0xF2;
const LZP_MORE: u8 = 0xF3;
const LZP_MASK: u8 = 0x0C;

const SCALE: u32 = 2048;
const RUN_BITS: usize = 23;

const WFC_SEEN: i32 = 131_072;
// How long ago a byte was delivered, and what its weight loses then.
const WFC_AGES: [(usize, i32); 12] = [
    (1, 114_688),
    (2, 7272),
    (4, 4240),
    (8, 2364),
    (16, 1263),
    (32, 649),
    (64, 320),
    (128, 153),
    (256, 70),
    (512, 31),
    (1024, 14),
    (2048, 8),
];

struct Header {
    size: usize,
    mode: i32,
    lzp: i32,
    index: usize,
    packed: usize,
}

const HEADER_SIZE: usize = 28;

impl Header {
    fn parse(raw: &[u8]) -> Decoded<Self> {
        let mut fields = [0i32; HEADER_SIZE / 4];
        for (field, raw) in fields.iter_mut().zip(raw.chunks_exact(4)) {
            *field = i32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
        }
        let [size, mode, lzp, index, packed, 0, 0] = fields else {
            return Err(BAD);
        };
        let length = |field, max| {
            usize::try_from(field)
                .ok()
                .filter(|&len| len <= max)
                .ok_or(BAD)
        };
        Ok(Self {
            size: length(size, MAX_BLOCK)?,
            mode,
            lzp,
            index: length(index, usize::MAX)?,
            packed: length(packed, MAX_PACKED)?,
        })
    }
}

pub(super) struct Grzip<'a> {
    input: Input<'a>,
    packed: Vec<u8>,
    joined: Vec<u8>,
    decoder: Decoder,
}

impl<'a> Grzip<'a> {
    // The blocks describe themselves, so the parameters do not matter.
    #[allow(clippy::unnecessary_wraps)]
    pub(super) fn new(input: Input<'a>, _parameters: &str) -> Decoded<Self> {
        Ok(Self {
            input,
            packed: Vec::new(),
            joined: Vec::new(),
            decoder: Decoder {
                model: None,
                text: Vec::new(),
                rows: Vec::new(),
                positions: Positions::new(),
            },
        })
    }

    pub(super) fn next(&mut self, out: &mut Vec<u8>) -> Decoded<bool> {
        if self.input.peek()?.is_empty() {
            return Ok(false);
        }
        self.packed.clear();
        self.input.read_exact(HEADER_SIZE, &mut self.packed)?;
        let header = Header::parse(&self.packed)?;
        let work = self.input.work();
        self.packed.clear();
        self.input.read_exact(header.packed, &mut self.packed)?;
        if header.mode == RECORDS {
            self.records(&header, out, work)?;
        } else {
            self.decoder.block(&header, &self.packed, out, work)?;
        }
        Ok(true)
    }

    // Blocks of their own whose joined output is a rearrangement of the data.
    fn records(&mut self, header: &Header, out: &mut Vec<u8>, work: &Work) -> Decoded<()> {
        let blocks = match header.lzp {
            1 | 3 => 2,
            2 | 4 => 4,
            _ => return Err(BAD),
        };
        let mut packed = &self.packed[..];
        self.joined.clear();
        for _ in 0..blocks {
            let (raw, rest) = packed.split_at_checked(HEADER_SIZE).ok_or(TRUNCATED)?;
            let nested = Header::parse(raw)?;
            let (body, rest) = rest.split_at_checked(nested.packed).ok_or(TRUNCATED)?;
            packed = rest;
            if nested.mode == RECORDS || nested.size > header.size - self.joined.len() {
                return Err(BAD);
            }
            self.decoder.block(&nested, body, &mut self.joined, work)?;
        }
        if !packed.is_empty() || self.joined.len() != header.size {
            return Err(BAD);
        }

        let joined = &self.joined[..];
        out.try_reserve(header.size).map_err(|_| NO_MEMORY)?;
        let start = out.len();
        match header.lzp {
            1 | 2 => {
                out.resize(start + header.size, 0);
                let mut bytes = joined.iter();
                for plane in 0..blocks {
                    for (byte, &value) in out[start..]
                        .iter_mut()
                        .skip(plane)
                        .step_by(blocks)
                        .zip(&mut bytes)
                    {
                        *byte = value;
                    }
                }
            }
            3 => {
                let (high, rest) = joined.split_at(header.size / 2);
                let mut value = 0u16;
                for (&high, &low) in high.iter().zip(rest) {
                    let folded = u16::from_le_bytes([low, high]);
                    value = value.wrapping_add((folded >> 1) ^ 0u16.wrapping_sub(folded & 1));
                    out.extend_from_slice(&value.to_le_bytes());
                }
                out.extend_from_slice(&joined[header.size / 2 * 2..]);
            }
            _ => {
                let len = header.size / 4;
                let mut value = 0u32;
                for at in 0..len {
                    let folded = u32::from_le_bytes([
                        joined[len + at],
                        joined[2 * len + at],
                        joined[3 * len + at],
                        joined[at],
                    ]);
                    value = value.wrapping_add((folded >> 1) ^ 0u32.wrapping_sub(folded & 1));
                    out.extend_from_slice(&value.to_le_bytes());
                }
                out.extend_from_slice(&joined[4 * len..]);
            }
        }
        Ok(())
    }
}

struct Decoder {
    model: Option<Box<Model>>,
    text: Vec<u8>,
    rows: Vec<u32>,
    positions: Positions,
}

impl Decoder {
    // Appends the data of one block, not a record filter, to `out`.
    fn block(
        &mut self,
        header: &Header,
        packed: &[u8],
        out: &mut Vec<u8>,
        work: &Work,
    ) -> Decoded<()> {
        work.setup()?;
        out.try_reserve(header.size).map_err(|_| NO_MEMORY)?;
        if header.mode == STORED {
            if header.lzp != 0 {
                return self.unlzp(header.lzp, packed, header.size, out, work);
            }
            if packed.len() != header.size {
                return Err(BAD);
            }
            out.extend_from_slice(packed);
            return Ok(());
        }
        let len = usize::try_from(header.lzp).map_err(|_| BAD)?;
        if header.mode < 0 || header.mode & MODE_RESERVED != 0 || len > header.size {
            return Err(BAD);
        }
        let lzp = header.mode >> 8 != 0;
        if !lzp && len != header.size {
            return Err(BAD);
        }
        if header.size == 0 && packed.is_empty() {
            return Ok(());
        }
        let padded = len.next_multiple_of(8);
        let mut text = core::mem::take(&mut self.text);
        text.clear();
        text.try_reserve(padded).map_err(|_| NO_MEMORY)?;
        self.model.insert(Box::new(Model::new())).decode(
            packed,
            header.mode & MODE_MTF != 0,
            padded,
            &mut text,
        )?;
        if header.mode & MODE_ST4 == 0 {
            self.unsort(&mut text, header.index)?;
        } else {
            self.unsort_st4(&mut text, header.index)?;
        }
        if lzp {
            self.unlzp(header.mode, &text[..len], header.size, out, work)?;
        } else {
            out.extend_from_slice(&text[..len]);
        }
        self.text = text;
        Ok(())
    }

    fn reset_rows(&mut self, len: usize) -> Decoded<()> {
        self.rows.clear();
        self.rows.try_reserve_exact(len).map_err(|_| NO_MEMORY)?;
        self.rows.resize(len, 0);
        Ok(())
    }

    // Inverse BWT, in place. A row holds the next row above its byte.
    fn unsort(&mut self, text: &mut [u8], index: usize) -> Decoded<()> {
        let strong = index & STRONG != 0;
        let index = index & !STRONG;
        let len = text.len();
        if len == 0 {
            return if index == 0 { Ok(()) } else { Err(BAD) };
        }
        if index >= len + usize::from(strong) || (strong && index == 0) {
            return Err(BAD);
        }
        // The strong variant has a row more, which holds no byte.
        let hole = if strong { index } else { usize::MAX };
        self.reset_rows(len + usize::from(strong))?;
        let mut starts = starts(text);
        for (at, &byte) in text.iter().enumerate() {
            let next = &mut starts[usize::from(byte)];
            let row = at + usize::from(at >= hole);
            self.rows[row] = ((*next + u32::from(strong)) << 8) | u32::from(byte);
            *next += 1;
        }
        let mut row = if strong { 0 } else { index };
        for byte in text.iter_mut().rev() {
            if row == hole {
                return Err(BAD);
            }
            let entry = self.rows[row];
            *byte = entry as u8;
            row = (entry >> 8) as usize;
        }
        if strong && row != hole {
            return Err(BAD);
        }
        Ok(())
    }

    // Inverse ST4, in place.
    fn unsort_st4(&mut self, text: &mut [u8], index: usize) -> Decoded<()> {
        let len = text.len();
        if len == 0 {
            return if index == 0 { Ok(()) } else { Err(BAD) };
        }
        if index >= len {
            return Err(BAD);
        }
        let starts = starts(text);

        // Bit k is set in the first row of every group of rows that agree in
        // the first k + 1 bytes of the key. The rows with byte c in `text`
        // lead, in order, to the rows whose key starts with c, so groups for
        // one more byte follow from a pass over the text.
        let mut firsts = Vec::new();
        firsts.try_reserve_exact(len).map_err(|_| NO_MEMORY)?;
        firsts.resize(len, 0u8);
        for start in starts {
            if let Some(first) = firsts.get_mut(start as usize) {
                *first = 1;
            }
        }
        for level in 1..4 {
            let mut next = starts;
            let mut last_group = [u32::MAX; 256];
            let mut group = 0;
            for (row, &byte) in text.iter().enumerate() {
                if firsts[row] & (1 << (level - 1)) != 0 {
                    group = row as u32;
                }
                let byte = usize::from(byte);
                if last_group[byte] != group {
                    last_group[byte] = group;
                    firsts[next[byte] as usize] |= 1 << level;
                }
                next[byte] += 1;
            }
        }

        // Pairs: the group that follows a row above the byte of the row, and
        // the number of rows used up in the group that starts at the row.
        self.reset_rows(2 * len)?;
        let mut next = starts;
        let mut group = [0u32; 256];
        for (row, &value) in text.iter().enumerate() {
            let byte = usize::from(value);
            let target = next[byte];
            next[byte] += 1;
            if firsts[target as usize] & (1 << 3) != 0 {
                group[byte] = target;
            }
            self.rows[2 * row] = (group[byte] << 8) | u32::from(value);
        }
        let mut row = index;
        for byte in text.iter_mut() {
            let group = (self.rows[2 * row] >> 8) as usize;
            let used = &mut self.rows[2 * group + 1];
            row = group + *used as usize;
            if *used > 0 && firsts.get(row).is_none_or(|first| first & (1 << 3) != 0) {
                return Err(BAD);
            }
            *used += 1;
            *byte = self.rows[2 * row] as u8;
        }
        Ok(())
    }

    // `mode` holds the hash bits in its second byte, the match length above.
    fn unlzp(
        &mut self,
        mode: i32,
        packed: &[u8],
        size: usize,
        out: &mut Vec<u8>,
        work: &Work,
    ) -> Decoded<()> {
        let bits = (mode >> 8) as u32 & 0xFF;
        let min_match = (mode >> 16) as usize;
        if mode < 0 || bits > MAX_LZP_BITS || size < LZP_LEAD {
            return Err(BAD);
        }
        let (lead, mut packed) = packed.split_at_checked(LZP_LEAD).ok_or(TRUNCATED)?;
        self.positions.reset(bits, size, work)?;
        let start = out.len();
        out.extend_from_slice(lead);
        let mut context = u32::from_be_bytes([lead[0], lead[1], lead[2], lead[3]]);
        while let Some((&byte, rest)) = packed.split_first() {
            packed = rest;
            let at = out.len() - start;
            let slot =
                ((context >> 15) ^ context ^ (context >> 3)) as usize & ((1usize << bits) - 1);
            let from = self.positions.get(slot);
            if at < size {
                self.positions.set(slot, at);
            }
            let mut sum = 0;
            if let (Some(_), LZP_FLAG) = (from, byte) {
                loop {
                    let (&more, rest) = packed.split_first().ok_or(TRUNCATED)?;
                    packed = rest;
                    sum += usize::from(more ^ LZP_MASK);
                    if more != LZP_MORE {
                        break;
                    }
                }
            }
            let Some(from) = from.filter(|_| sum > 0) else {
                if at >= size {
                    return Err(BAD);
                }
                out.push(byte);
                context = (context << 8) | u32::from(byte);
                continue;
            };
            let mut left = sum + min_match - 1;
            if left > size - at {
                return Err(BAD);
            }
            let from = start + from;
            while left > 0 {
                let run = left.min(out.len() - from);
                out.extend_from_within(from..from + run);
                left -= run;
            }
            if let [.., a, b, c, d] = out[..] {
                context = u32::from_be_bytes([a, b, c, d]);
            }
        }
        if out.len() - start != size {
            return Err(BAD);
        }
        Ok(())
    }
}

// Number of bytes in `text` below each byte value.
fn starts(text: &[u8]) -> [u32; 256] {
    let mut counts = [0u32; 256];
    for &byte in text {
        counts[usize::from(byte)] += 1;
    }
    let mut sum = 0;
    for count in &mut counts {
        sum += core::mem::replace(count, sum);
    }
    counts
}

// =============================================================================
// The entropy stage: ranks in a list of recent bytes, and run lengths
// =============================================================================

struct RangeDecoder<'b> {
    data: &'b [u8],
    range: u32,
    code: u32,
}

impl<'b> RangeDecoder<'b> {
    fn new(data: &'b [u8]) -> Decoded<Self> {
        // The first byte has no meaning.
        let (head, data) = data.split_first_chunk::<5>().ok_or(TRUNCATED)?;
        Ok(Self {
            data,
            range: u32::MAX,
            code: u32::from_be_bytes([head[1], head[2], head[3], head[4]]),
        })
    }

    fn query(&mut self, total: u32) -> Decoded<u32> {
        self.range /= total;
        let value = self.code / self.range;
        if value < total { Ok(value) } else { Err(BAD) }
    }

    #[inline]
    fn narrow(&mut self, low: u32, width: u32) -> Decoded<()> {
        self.code -= low * self.range;
        self.range *= width;
        while self.range < 1 << 24 {
            let (&byte, rest) = self.data.split_first().ok_or(TRUNCATED)?;
            self.data = rest;
            self.range <<= 8;
            self.code = (self.code << 8) | u32::from(byte);
        }
        Ok(())
    }

    // `zero` is the probability of a 0 bit, of `SCALE`.
    #[inline]
    fn bit(&mut self, zero: u32) -> Decoded<bool> {
        self.range /= SCALE;
        let split = zero * self.range;
        if self.code < split {
            self.narrow(0, zero)?;
            Ok(false)
        } else if self.code < SCALE * self.range {
            self.narrow(zero, SCALE - zero)?;
            Ok(true)
        } else {
            Err(BAD)
        }
    }

    #[inline]
    fn single(&mut self, zero: &mut u16, shift: u32) -> Decoded<bool> {
        let bit = self.bit(u32::from(*zero))?;
        adapt(zero, shift, bit);
        Ok(bit)
    }

    // A bit with the mean of two probabilities.
    #[inline]
    fn mixed(&mut self, a: (&mut u16, u32), b: (&mut u16, u32)) -> Decoded<bool> {
        let bit = self.bit((u32::from(*a.0) + u32::from(*b.0)) / 2)?;
        adapt(a.0, a.1, bit);
        adapt(b.0, b.1, bit);
        Ok(bit)
    }
}

#[inline]
fn adapt(zero: &mut u16, shift: u32, bit: bool) {
    if bit {
        *zero -= *zero >> shift;
    } else {
        *zero += (SCALE as u16 - *zero) >> shift;
    }
}

type Weights = [u16; 4];

fn credit(weights: &mut Weights, class: usize, limit: u16, round: u16) {
    weights[class] += 2;
    if weights.iter().sum::<u16>() > limit {
        for weight in weights {
            *weight = (*weight + round) >> 1;
        }
    }
}

const EVEN: u16 = SCALE as u16 / 2;

struct Model {
    common: Weights,
    by_byte: [Weights; 256],
    by_history: [Weights; 1024],
    group: [u16; 6],
    group_by_last: [[u16; 6]; 7],
    position: [[u16; 128]; 7],
    run: [[[u16; RUN_BITS]; 16]; 4],
    run_by_byte: [[u16; RUN_BITS]; 256],
    run_low: [[u16; RUN_BITS]; RUN_BITS],
    list: List,
}

impl Model {
    fn new() -> Self {
        Self {
            common: [1; 4],
            by_byte: [[0; 4]; 256],
            by_history: [[0; 4]; 1024],
            group: [EVEN; 6],
            group_by_last: [[EVEN; 6]; 7],
            position: [[EVEN; 128]; 7],
            run: [[[EVEN; RUN_BITS]; 16]; 4],
            run_by_byte: [[EVEN; RUN_BITS]; 256],
            run_low: [[EVEN; RUN_BITS]; RUN_BITS],
            list: List::new(),
        }
    }

    // Appends exactly `size` bytes to the empty `out`.
    fn decode(&mut self, packed: &[u8], mtf: bool, size: usize, out: &mut Vec<u8>) -> Decoded<()> {
        let mut coder = RangeDecoder::new(packed)?;
        let mut byte = 0u8;
        let mut classes = 0usize;
        let mut runs = 0usize;
        let mut last_group = 0;
        loop {
            let class = self.class(&mut coder, byte, 4 * classes + (runs & 3))?;
            classes = (classes * 4 + class) & 0xFF;
            let rank = if class < 3 {
                class
            } else {
                match self.large_rank(&mut coder, &mut last_group)? {
                    Some(rank) => rank,
                    None => break,
                }
            };
            let position = (rank + 1) & 0xFF;
            byte = if mtf {
                self.list.move_to_front(position)
            } else {
                self.list.weighted(position)
            };
            let len = self.run(&mut coder, class, &mut runs, byte)?;
            if len > size - out.len() {
                return Err(BAD);
            }
            if len == 1 {
                out.push(byte);
            } else {
                out.resize(out.len() + len, byte);
            }
        }
        if out.len() != size || !coder.data.is_empty() {
            return Err(BAD);
        }
        Ok(())
    }

    fn class(&mut self, coder: &mut RangeDecoder<'_>, byte: u8, history: usize) -> Decoded<usize> {
        let by_byte = &mut self.by_byte[usize::from(byte)];
        let by_history = &mut self.by_history[history];
        let width = |class: usize| {
            u32::from(self.common[class]) + u32::from(by_byte[class] + by_history[class])
        };
        let widths = [width(0), width(1), width(2), width(3)];
        let value = coder.query(widths.iter().sum())?;
        let mut class = 0;
        let mut low = 0;
        while class < 3 && value >= low + widths[class] {
            low += widths[class];
            class += 1;
        }
        coder.narrow(low, widths[class])?;
        credit(&mut self.common, class, 58, 1);
        credit(by_byte, class, 62, 0);
        credit(by_history, class, 204, 0);
        Ok(class)
    }

    // `None` at the end of the block.
    fn large_rank(
        &mut self,
        coder: &mut RangeDecoder<'_>,
        last_group: &mut usize,
    ) -> Decoded<Option<usize>> {
        let mut group = 0;
        while group < 6
            && coder.mixed(
                (&mut self.group[group], 4),
                (&mut self.group_by_last[*last_group][group], 6),
            )?
        {
            group += 1;
        }
        *last_group = group;
        let mut node = 1;
        for _ in 0..=group {
            node = 2 * node + usize::from(coder.single(&mut self.position[group][node], 7)?);
        }
        let position = node - (2 << group);
        if group == 6 && position == 127 {
            return Ok(None);
        }
        let base = if group == 0 { 3 } else { (2 << group) + 1 };
        Ok(Some(base + position))
    }

    fn run(
        &mut self,
        coder: &mut RangeDecoder<'_>,
        class: usize,
        runs: &mut usize,
        byte: u8,
    ) -> Decoded<usize> {
        let by_class = &mut self.run[class][*runs];
        let by_byte = &mut self.run_by_byte[usize::from(byte)];
        let mut bits = 0;
        while coder.mixed((&mut by_class[bits], 6), (&mut by_byte[bits], 3))? {
            bits += 1;
            if bits == RUN_BITS {
                return Err(BAD);
            }
        }
        *runs = (*runs * 2 + usize::from(bits >= 2)) & 15;
        let mut len = 1;
        for zero in &mut self.run_low[bits][..bits] {
            len = 2 * len + usize::from(coder.single(zero, 6)?);
        }
        Ok(len)
    }
}

// All byte values, the likely ones first.
struct List {
    bytes: [u8; 256],
    // Index of each value in `bytes`, and its weight; for `weighted` only.
    places: [u8; 256],
    weights: [i32; 256],
    // The last bytes delivered, a ring that `delivered` counts through.
    recent: [u8; 2048],
    delivered: usize,
}

impl List {
    fn new() -> Self {
        let mut bytes = [0; 256];
        for (byte, value) in bytes.iter_mut().zip(0..=255) {
            *byte = value;
        }
        Self {
            bytes,
            places: bytes,
            weights: [0; 256],
            recent: [0; 2048],
            delivered: 0,
        }
    }

    fn move_to_front(&mut self, position: usize) -> u8 {
        let byte = self.bytes[position];
        self.bytes.copy_within(..position, 1);
        self.bytes[0] = byte;
        byte
    }

    fn weighted(&mut self, position: usize) -> u8 {
        for &byte in &self.bytes[..position] {
            self.places[usize::from(byte)] += 1;
        }
        let byte = self.move_to_front(position);
        self.places[usize::from(byte)] = 0;
        self.weights[usize::from(byte)] += WFC_SEEN;
        for (age, loss) in WFC_AGES {
            if age > self.delivered {
                break;
            }
            let old = self.recent[(self.delivered - age) % 2048];
            let weight = self.weights[usize::from(old)] - loss;
            self.weights[usize::from(old)] = weight;
            if old == byte {
                continue;
            }
            let mut place = usize::from(self.places[usize::from(old)]);
            while let Some(&next) = self.bytes.get(place + 1) {
                if self.weights[usize::from(next)] <= weight {
                    break;
                }
                self.bytes[place] = next;
                self.places[usize::from(next)] = place as u8;
                place += 1;
            }
            self.bytes[place] = old;
            self.places[usize::from(old)] = place as u8;
        }
        self.recent[self.delivered % 2048] = byte;
        self.delivered += 1;
        byte
    }
}
