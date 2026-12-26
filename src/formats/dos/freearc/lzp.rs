// LZP preprocessor: docs/freearc/lzp.md.

use super::codec::{Decoded, NO_MEMORY, UNSUPPORTED};
use super::input::{Input, TRUNCATED};
use super::parameters::{integer, size};
use super::work::Work;
use crate::compat::Vec;

const BAD: &str = "has invalid LZP data";
const TOO_LARGE: &str = "has an LZP block over the size limit";

const ESCAPE: u8 = 0xB5;
// Bytes at the start of a compressed block that are copied as they are.
const LEAD: usize = 12;
const OLD_LEAD: usize = 4;
// What an unused table entry stands for; nothing in the old format.
const UNUSED: usize = 5;
// Distance of the table entries made inside a match.
const OLD_STEP: usize = 5;
const MAX_HASH_BITS: u32 = 24;
const MAX_BLOCK: usize = 1 << 29;

// Hash table of positions, emptied for each block without touching it: an
// entry counts only if it is above `base`.
pub(super) struct Positions {
    table: Vec<u32>,
    base: u32,
    // Largest position stored since `base` was set.
    reach: u32,
}

impl Positions {
    pub(super) const fn new() -> Self {
        Self {
            table: Vec::new(),
            base: 0,
            reach: 0,
        }
    }

    // Starts a block with 2^`bits` slots and positions up to `limit`.
    pub(super) fn reset(&mut self, bits: u32, limit: usize, work: &Work) -> Decoded<()> {
        let slots = 1usize << bits;
        if self.table.len() < slots {
            work.table(slots * size_of::<u32>())?;
            self.table = Vec::new();
            self.table.try_reserve_exact(slots).map_err(|_| NO_MEMORY)?;
            self.table.resize(slots, 0);
            self.base = 0;
            self.reach = 0;
        }
        let limit = u32::try_from(limit).map_err(|_| NO_MEMORY)?;
        self.base += self.reach;
        self.reach = 0;
        if self.base.checked_add(limit).is_none() {
            self.table.fill(0);
            self.base = 0;
        }
        Ok(())
    }

    #[inline]
    pub(super) fn get(&self, slot: usize) -> Option<usize> {
        let position = self.table[slot].checked_sub(self.base)?;
        (position != 0).then_some(position as usize)
    }

    // `position` is above 0, within the limit of the block and not below
    // earlier ones.
    #[inline]
    pub(super) fn set(&mut self, slot: usize, position: usize) {
        self.reach = position as u32;
        self.table[slot] = self.base + self.reach;
    }
}

pub(super) struct Lzp<'a> {
    input: Input<'a>,
    max_block: usize,
    hash_bits: u32,
    min_match: u64,
    // Matches from further back than `barrier` are at least `far_match` long.
    barrier: u64,
    far_match: u64,
    // Written before FreeArc 0.31: section 3.3.
    old: bool,
    positions: Positions,
    packed: Vec<u8>,
}

fn word(data: &[u8], end: usize) -> u32 {
    match data[end - 4..end] {
        [a, b, c, d] => u32::from_le_bytes([a, b, c, d]),
        _ => 0,
    }
}

impl<'a> Lzp<'a> {
    pub(super) fn new(input: Input<'a>, parameters: &str) -> Decoded<Self> {
        let mut block = 8 << 20;
        let mut min_match = 64;
        let mut hash_bits = 18;
        let mut barrier = 0x7FFF_FFFF;
        let mut far_match = 32;
        let mut old = false;
        for parameter in parameters.split(':').filter(|text| !text.is_empty()) {
            let value = parameter.get(1..).unwrap_or_default();
            let known = if let Some(number) = integer(parameter) {
                min_match = number;
                true
            } else if let Some(percent) = parameter.strip_suffix('%') {
                integer(percent).is_some()
            } else {
                match parameter.as_bytes()[0] {
                    b'b' => size(value).map(|size| block = size),
                    b'l' => integer(value).map(|number| (min_match, old) = (number, true)),
                    b'h' => integer(value).map(|number| hash_bits = number),
                    b'd' => size(value).map(|size| barrier = size),
                    b's' => integer(value).map(|number| far_match = number),
                    _ => size(parameter).map(|size| block = size),
                }
                .is_some()
            };
            if !known {
                return Err(UNSUPPORTED);
            }
        }
        if !(1..=MAX_HASH_BITS).contains(&hash_bits) || min_match == 0 || far_match == 0 {
            return Err(UNSUPPORTED);
        }
        Ok(Self {
            input,
            max_block: usize::try_from(block).map_or(MAX_BLOCK, |block| block.min(MAX_BLOCK)),
            hash_bits,
            min_match: min_match.into(),
            barrier,
            far_match: far_match.into(),
            old,
            positions: Positions::new(),
            packed: Vec::new(),
        })
    }

    pub(super) fn next(&mut self, out: &mut Vec<u8>) -> Decoded<bool> {
        if self.input.peek()?.is_empty() {
            return Ok(false);
        }
        let header = self.input.u32()? as i32;
        let len = header.unsigned_abs() as usize;
        if len > self.max_block {
            return Err(TOO_LARGE);
        }
        if header < 0 {
            self.input.read_exact(len, out)?;
            return Ok(true);
        }
        self.packed.clear();
        self.input.read_exact(len, &mut self.packed)?;
        self.positions
            .reset(self.hash_bits, self.max_block, self.input.work())?;
        self.block(out)?;
        Ok(true)
    }

    fn slot(&self, out: &[u8], at: usize) -> usize {
        let context = word(out, at);
        let hash = if self.old {
            context.wrapping_add((context >> 15).wrapping_mul(5))
        } else {
            context
                .wrapping_add(context.rotate_right(17).wrapping_mul(5))
                .wrapping_add(word(out, at - 1).wrapping_mul(3))
        };
        hash as usize & ((1 << self.hash_bits) - 1)
    }

    // Literals and flags are read from the front of the block, lengths from
    // its back.
    fn block(&mut self, out: &mut Vec<u8>) -> Decoded<()> {
        out.clear();
        let lead = if self.old { OLD_LEAD } else { LEAD };
        let mut front = lead;
        let mut back = self.packed.len();
        if back <= front {
            return Err(BAD);
        }
        out.try_reserve(back).map_err(|_| NO_MEMORY)?;
        out.extend_from_slice(&self.packed[..lead]);
        let mut interval = 1;
        let mut countdown = 1;
        while front < back {
            let at = out.len();
            let slot = self.slot(out, at);
            let from = self
                .positions
                .get(slot)
                .or((!self.old).then_some(UNUSED))
                .filter(|&from| self.packed[front] == ESCAPE && word(out, from) == word(out, at));
            countdown -= 1;
            if countdown == 0 {
                self.positions.set(slot, at);
                countdown = interval;
            }
            let byte = self.packed[front];
            front += 1;
            let mut length_byte = u8::MAX;
            if from.is_some() {
                length_byte = self.take_back(front, &mut back)?;
            }
            let Some(from) = from.filter(|_| length_byte != u8::MAX) else {
                if at >= self.max_block {
                    return Err(TOO_LARGE);
                }
                out.push(byte);
                continue;
            };
            self.positions.set(slot, at);
            let distance = at - from;
            let far = distance > (interval + 1) << self.hash_bits;
            if far && interval < 7 && !self.old {
                interval += 1;
            }
            let step = if self.old { OLD_STEP } else { 2 * interval + 1 };
            let mut len = if distance as u64 > self.barrier {
                self.far_match
            } else {
                self.min_match
            } - 1;
            while length_byte == 0 {
                len += 254;
                length_byte = self.take_back(front, &mut back)?;
            }
            len += u64::from(length_byte);
            if len > (self.max_block - at) as u64 {
                return Err(TOO_LARGE);
            }
            // Also leaves room for all literals to come.
            let len = len as usize;
            out.try_reserve(len + (back - front))
                .map_err(|_| NO_MEMORY)?;
            self.copy(out, from, len, step);
        }
        Ok(())
    }

    fn take_back(&self, front: usize, back: &mut usize) -> Decoded<u8> {
        if *back <= front {
            return Err(TRUNCATED);
        }
        *back -= 1;
        Ok(self.packed[*back])
    }

    // Copies a match, entering every `step`-th position in the table.
    fn copy(&mut self, out: &mut Vec<u8>, from: usize, len: usize, step: usize) {
        let mut done = 0;
        loop {
            let end = len.min(done + step);
            for index in from + done..from + end {
                out.push(out[index]);
            }
            done = end;
            if done == len {
                return;
            }
            let at = out.len();
            let slot = self.slot(out, at);
            self.positions.set(slot, at);
        }
    }
}
