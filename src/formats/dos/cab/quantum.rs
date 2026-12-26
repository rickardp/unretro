use super::window::Window;
use super::{Decoded, Reason};
use crate::compat::Vec;

const MAX_SYMBOLS: usize = 64;
const MAX_COUNT: u16 = 3800;
const COUNT_STEP: u16 = 8;
const FIRST_REORDER: u8 = 4;
const REORDER_INTERVAL: u8 = 50;

const LENGTH_BASE: [u16; 27] = [
    0, 1, 2, 3, 4, 5, 6, 8, 10, 12, 14, 18, 22, 26, 30, 38, 46, 54, 62, 78, 94, 110, 126, 158, 190,
    222, 254,
];
const LENGTH_EXTRA: [u8; 27] = [
    0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];

// First distance, less one, and number of extra bits of a position slot.
const fn position(slot: u32) -> (u32, u32) {
    if slot < 4 {
        (slot, 0)
    } else {
        let extra = slot / 2 - 1;
        ((2 + slot % 2) << extra, extra)
    }
}

// Bits are consumed from the most significant end of each byte.
struct BitReader<'a> {
    data: &'a [u8],
    // Unread bits, left-aligned.
    bits: u64,
    count: u32,
    // Bytes of zeros still allowed after the data: the look-ahead of the
    // arithmetic decoder may pass its end.
    padding: u32,
}

impl<'a> BitReader<'a> {
    const fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            bits: 0,
            count: 0,
            padding: 2,
        }
    }

    // `count` is at most 19.
    #[inline(always)]
    fn take(&mut self, count: u32) -> Decoded<u32> {
        if self.count < count {
            self.refill(count)?;
        }
        let value = (self.bits >> 1 >> (63 - count)) as u32;
        self.bits <<= count;
        self.count -= count;
        Ok(value)
    }

    fn refill(&mut self, wanted: u32) -> Decoded<()> {
        while self.count <= 56 {
            let byte = match self.data.split_first() {
                Some((&byte, rest)) => {
                    self.data = rest;
                    byte
                }
                None if self.count >= wanted => return Ok(()),
                None if self.padding > 0 => {
                    self.padding -= 1;
                    0
                }
                None => return Err(Reason::Damaged),
            };
            self.bits |= u64::from(byte) << (56 - self.count);
            self.count += 8;
        }
        Ok(())
    }
}

struct Model {
    len: usize,
    until_reorder: u8,
    symbols: [u8; MAX_SYMBOLS],
    // Cumulative from the end, with a sentinel of 0.
    counts: [u16; MAX_SYMBOLS + 1],
}

impl Model {
    fn new(first: u8, len: usize) -> Self {
        let mut model = Self {
            len,
            until_reorder: FIRST_REORDER,
            symbols: [0; MAX_SYMBOLS],
            counts: [0; MAX_SYMBOLS + 1],
        };
        for at in 0..len {
            model.symbols[at] = first + at as u8;
            model.counts[at] = (len - at) as u16;
        }
        model
    }

    fn rescale(&mut self) {
        let len = self.len;
        self.until_reorder -= 1;
        if self.until_reorder > 0 {
            for at in (0..len).rev() {
                self.counts[at] = (self.counts[at] / 2).max(self.counts[at + 1] + 1);
            }
            return;
        }
        self.until_reorder = REORDER_INTERVAL;
        for at in 0..len {
            self.counts[at] = (self.counts[at] - self.counts[at + 1]).div_ceil(2);
        }
        // Not stable: how ties end up is part of the format.
        for at in 0..len - 1 {
            for other in at + 1..len {
                if self.counts[at] < self.counts[other] {
                    self.counts.swap(at, other);
                    self.symbols.swap(at, other);
                }
            }
        }
        for at in (0..len).rev() {
            self.counts[at] += self.counts[at + 1];
        }
    }
}

struct Coder<'a> {
    input: BitReader<'a>,
    high: u32,
    low: u32,
    code: u32,
}

impl<'a> Coder<'a> {
    fn new(data: &'a [u8]) -> Decoded<Self> {
        let mut input = BitReader::new(data);
        let code = input.take(16)?;
        Ok(Self {
            input,
            high: 0xFFFF,
            low: 0,
            code,
        })
    }

    fn symbol(&mut self, model: &mut Model) -> Decoded<u8> {
        if self.code < self.low || self.code > self.high {
            return Err(Reason::Damaged);
        }
        let range = self.high - self.low + 1;
        let total = u32::from(model.counts[0]);
        let wanted = ((self.code - self.low + 1) * total - 1) / range;

        let mut entry = 0;
        while entry + 1 < model.len && u32::from(model.counts[entry + 1]) > wanted {
            entry += 1;
        }
        let symbol = model.symbols[entry];
        let above = u32::from(model.counts[entry]);
        let below = u32::from(model.counts[entry + 1]);
        // `range` is over 4000 (hex) after renormalising and `total` is below
        // that, so no interval is empty.
        self.high = self.low + above * range / total - 1;
        self.low += below * range / total;

        for count in &mut model.counts[..=entry] {
            *count += COUNT_STEP;
        }
        if model.counts[0] > MAX_COUNT {
            model.rescale();
        }

        loop {
            let differing = self.high ^ self.low;
            let shift = if differing & 0x8000 == 0 {
                ((differing << 16) | 0x8000).leading_zeros()
            } else if self.low & 0x4000 != 0 && self.high & 0x4000 == 0 {
                self.code ^= 0x4000;
                self.low &= 0x3FFF;
                self.high |= 0x4000;
                1
            } else {
                return Ok(symbol);
            };
            self.low = (self.low << shift) & 0xFFFF;
            self.high = ((self.high << shift) | ((1 << shift) - 1)) & 0xFFFF;
            self.code = ((self.code << shift) & 0xFFFF) | self.input.take(shift)?;
        }
    }
}

pub(super) struct Quantum {
    window: Window,
    selector: Model,
    literals: [Model; 4],
    // For matches of length 3, 4 and more.
    positions: [Model; 3],
    lengths: Model,
}

impl Quantum {
    // `exponent` is 10 to 21.
    pub(super) fn new(exponent: u32) -> Self {
        let slots = 2 * exponent as usize;
        Self {
            window: Window::new(exponent),
            selector: Model::new(0, 7),
            literals: [0, 64, 128, 192].map(|first| Model::new(first, 64)),
            positions: [24, 36, 42].map(|most| Model::new(0, slots.min(most))),
            lengths: Model::new(0, 27),
        }
    }

    pub(super) fn block(&mut self, packed: &[u8], size: usize, out: &mut Vec<u8>) -> Decoded<()> {
        self.window.begin_frame(size)?;
        let mut coder = Coder::new(packed)?;
        while self.window.missing() > 0 {
            let selector = usize::from(coder.symbol(&mut self.selector)?);
            if let Some(literals) = self.literals.get_mut(selector) {
                let byte = coder.symbol(literals)?;
                self.window.push(byte)?;
                continue;
            }
            let len = if selector == 6 {
                let slot = usize::from(coder.symbol(&mut self.lengths)?);
                let extra = coder.input.take(u32::from(LENGTH_EXTRA[slot]))?;
                usize::from(LENGTH_BASE[slot]) + extra as usize + 5
            } else {
                selector - 1
            };
            let slot = coder.symbol(&mut self.positions[selector - 4])?;
            let (base, extra) = position(u32::from(slot));
            let distance = base + coder.input.take(extra)? + 1;
            self.window.copy(distance as usize, len)?;
        }
        out.extend_from_slice(self.window.frame(size));
        Ok(())
    }
}
