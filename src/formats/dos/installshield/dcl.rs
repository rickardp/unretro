// PKWARE DCL "explode", written from the description in
// `docs/installshield/dcl-implode.md`.

use crate::compat::Vec;
use crate::limits::prealloc_hint;

const LITERAL_BITS: u32 = 13;
const LENGTH_BITS: u32 = 7;
const DISTANCE_BITS: u32 = 8;

// Code lengths of the literal bytes.
#[rustfmt::skip]
const LITERAL_LENGTHS: [u8; 256] = [
    11, 12, 12, 12, 12, 12, 12, 12, 12, 8, 7, 12, 12, 7, 12, 12,
    12, 12, 12, 12, 12, 12, 12, 12, 12, 12, 13, 12, 12, 12, 12, 12,
    4, 10, 8, 12, 10, 12, 10, 8, 7, 7, 8, 9, 7, 6, 7, 8,
    7, 6, 7, 7, 7, 7, 8, 7, 7, 8, 8, 12, 11, 7, 9, 11,
    12, 6, 7, 6, 6, 5, 7, 8, 8, 6, 11, 9, 6, 7, 6, 6,
    7, 11, 6, 6, 6, 7, 9, 8, 9, 9, 11, 8, 11, 9, 12, 8,
    12, 5, 6, 6, 6, 5, 6, 6, 6, 5, 11, 7, 5, 6, 5, 5,
    6, 10, 5, 5, 5, 5, 8, 7, 8, 8, 10, 11, 11, 12, 12, 12,
    13, 13, 13, 13, 13, 13, 13, 13, 13, 13, 13, 13, 13, 13, 13, 13,
    13, 13, 13, 13, 13, 13, 13, 13, 13, 13, 13, 13, 13, 13, 13, 13,
    13, 13, 13, 13, 13, 13, 13, 13, 13, 13, 13, 13, 13, 13, 13, 13,
    12, 12, 12, 12, 12, 12, 12, 12, 12, 12, 12, 12, 12, 12, 12, 12,
    12, 12, 12, 12, 12, 12, 12, 12, 12, 12, 12, 12, 12, 12, 12, 12,
    12, 12, 12, 12, 12, 12, 12, 12, 12, 12, 12, 12, 12, 12, 12, 12,
    13, 12, 13, 13, 13, 12, 13, 13, 13, 12, 13, 13, 13, 13, 12, 13,
    13, 13, 12, 12, 12, 13, 13, 13, 13, 13, 13, 13, 13, 13, 13, 13,
];
const LENGTH_LENGTHS: [u8; 16] = [2, 3, 3, 3, 4, 4, 4, 5, 5, 5, 5, 6, 6, 6, 7, 7];
const DISTANCE_LENGTHS: [u8; 64] = [
    2, 4, 4, 5, 5, 5, 5, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7,
    7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8,
];

const LENGTH_BASE: [u16; 16] = [3, 2, 4, 5, 6, 7, 8, 9, 10, 12, 16, 24, 40, 72, 136, 264];
const LENGTH_EXTRA: [u8; 16] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8];
const END_CODE: usize = 519;

static LITERALS: [u16; 1 << LITERAL_BITS] = decode_table(&LITERAL_LENGTHS);
static LENGTHS: [u16; 1 << LENGTH_BITS] = decode_table(&LENGTH_LENGTHS);
static DISTANCES: [u16; 1 << DISTANCE_BITS] = decode_table(&DISTANCE_LENGTHS);

// Table indexed by the next bits, first bit lowest: symbol << 4 | code length.
// The codes are canonical ones with every bit inverted, and complete.
const fn decode_table<const SIZE: usize>(lengths: &[u8]) -> [u16; SIZE] {
    let mut table = [0; SIZE];
    let mut code = 0usize;
    let mut len = 1;
    while (1 << len) <= SIZE {
        let mut symbol = 0;
        while symbol < lengths.len() {
            if lengths[symbol] as usize == len {
                let mut index = 0;
                let mut bit = 0;
                while bit < len {
                    index |= ((!code >> (len - 1 - bit)) & 1) << bit;
                    bit += 1;
                }
                while index < SIZE {
                    table[index] = ((symbol as u16) << 4) | len as u16;
                    index += 1 << len;
                }
                code += 1;
            }
            symbol += 1;
        }
        code <<= 1;
        len += 1;
    }
    table
}

type Decoded<T> = core::result::Result<T, &'static str>;

pub(super) const TOO_LONG: &str = "is longer than declared";
const TRUNCATED: &str = "has truncated compressed data";

struct Bits<'a> {
    input: &'a [u8],
    pos: usize,
    bits: u64,
    count: u32,
}

impl Bits<'_> {
    // No item needs more than 30 bits.
    fn refill(&mut self) {
        while self.count <= 56 {
            let Some(&byte) = self.input.get(self.pos) else {
                break;
            };
            self.bits |= u64::from(byte) << self.count;
            self.count += 8;
            self.pos += 1;
        }
    }

    fn take(&mut self, len: u32) -> Decoded<usize> {
        self.count = self.count.checked_sub(len).ok_or(TRUNCATED)?;
        let value = self.bits & ((1 << len) - 1);
        self.bits >>= len;
        Ok(value as usize)
    }

    fn symbol(&mut self, table: &[u16]) -> Decoded<usize> {
        let entry = table[self.bits as usize & (table.len() - 1)];
        self.take(u32::from(entry & 15))?;
        Ok(usize::from(entry >> 4))
    }
}

// Decodes the stream at the start of `input`, whose output may take up to
// `limit` bytes. What follows its end code is ignored.
pub(super) fn explode(input: &[u8], limit: usize) -> Decoded<Vec<u8>> {
    let (&[mode, dictionary], body) = input.split_first_chunk::<2>().ok_or(TRUNCATED)?;
    if mode > 1 || !(4..=6).contains(&dictionary) {
        return Err("has an invalid compression header");
    }
    let mut out = Vec::new();
    let reserve = |out: &mut Vec<u8>, len: usize| {
        if len > limit - out.len() {
            return Err(TOO_LONG);
        }
        out.try_reserve(len).map_err(|_| "cannot be allocated")
    };
    let expected = limit.min(input.len().saturating_mul(4));
    reserve(&mut out, prealloc_hint(expected as u64))?;

    let mut bits = Bits {
        input: body,
        pos: 0,
        bits: 0,
        count: 0,
    };
    loop {
        bits.refill();
        if bits.take(1)? == 0 {
            let byte = if mode == 0 {
                bits.take(8)?
            } else {
                bits.symbol(&LITERALS)?
            };
            reserve(&mut out, 1)?;
            out.push(byte as u8);
            continue;
        }
        let symbol = bits.symbol(&LENGTHS)?;
        let extra = bits.take(u32::from(LENGTH_EXTRA[symbol]))?;
        let length = usize::from(LENGTH_BASE[symbol]) + extra;
        if length == END_CODE {
            return Ok(out);
        }
        let low_bits = if length == 2 {
            2
        } else {
            u32::from(dictionary)
        };
        let high = bits.symbol(&DISTANCES)?;
        let distance = (high << low_bits) + bits.take(low_bits)? + 1;
        let start = out
            .len()
            .checked_sub(distance)
            .ok_or("refers to data before its start")?;
        reserve(&mut out, length)?;
        if distance >= length {
            out.extend_from_within(start..start + length);
        } else {
            for at in start..start + length {
                out.push(out[at]);
            }
        }
    }
}

#[cfg(test)]
mod tests;
