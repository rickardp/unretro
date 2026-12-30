// LZ77 with five fixed Huffman codes, KWAJ method 3.

use crate::compat::Vec;

use super::lzss::Output;
use super::{DAMAGED, Decoded, TRUNCATED};

const MAX_LENGTH: usize = 15;
const LONGEST_RUN: u8 = 31;

// Bits from the most significant one of each byte.
struct Bits<'a> {
    data: &'a [u8],
    // Of the next byte to load.
    pos: usize,
    // The next bits, in the low `count` ones.
    held: u32,
    count: u32,
}

impl<'a> Bits<'a> {
    const fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            pos: 0,
            held: 0,
            count: 0,
        }
    }

    // The next `MAX_LENGTH` bits, and zeros after the last one.
    fn peek(&mut self) -> u32 {
        while self.count <= 24 {
            let Some(&byte) = self.data.get(self.pos) else {
                break;
            };
            self.held = (self.held << 8) | u32::from(byte);
            self.count += 8;
            self.pos += 1;
        }
        let wanted = MAX_LENGTH as u32;
        let bits = if self.count >= wanted {
            self.held >> (self.count - wanted)
        } else {
            self.held << (wanted - self.count)
        };
        bits & ((1 << wanted) - 1)
    }

    fn skip(&mut self, len: u32) -> Decoded<()> {
        self.count = self.count.checked_sub(len).ok_or(TRUNCATED)?;
        Ok(())
    }

    fn take(&mut self, len: u32) -> Decoded<u8> {
        let bits = self.peek() >> (MAX_LENGTH as u32 - len);
        self.skip(len)?;
        Ok(bits as u8)
    }

    // The last byte is filled up with ones, which are too few for a match and
    // never start a run.
    fn at_end(&mut self) -> bool {
        self.peek();
        let ones = (1 << self.count.min(8)) - 1;
        self.count < 8 && self.held & ones == ones
    }
}

struct Code {
    // For each length, where codes of it end, in `MAX_LENGTH` bits.
    ends: [u32; MAX_LENGTH + 1],
    // For each length, what to subtract from a code for its rank.
    offsets: [i32; MAX_LENGTH + 1],
    // By rank.
    symbols: [u8; 256],
}

impl Code {
    fn read(bits: &mut Bits<'_>, encoding: u8, symbols: usize) -> Decoded<Self> {
        let mut lengths = [0u8; 256];
        read_lengths(bits, encoding, &mut lengths[..symbols])?;
        Self::new(&lengths[..symbols])
    }

    // Code words may be left unused, and there may be none at all.
    fn new(lengths: &[u8]) -> Decoded<Self> {
        let mut code = Self {
            ends: [0; MAX_LENGTH + 1],
            offsets: [0; MAX_LENGTH + 1],
            symbols: [0; 256],
        };
        let mut next = 0u32;
        let mut rank = 0;
        for length in 1..=MAX_LENGTH {
            next <<= 1;
            code.offsets[length] = next as i32 - rank as i32;
            for (symbol, _) in lengths
                .iter()
                .enumerate()
                .filter(|&(_, &of)| usize::from(of) == length)
            {
                code.symbols[rank] = symbol as u8;
                rank += 1;
                next += 1;
            }
            if next > 1 << length {
                return Err(DAMAGED);
            }
            code.ends[length] = next << (MAX_LENGTH - length);
        }
        Ok(code)
    }

    fn symbol(&self, bits: &mut Bits<'_>) -> Decoded<u8> {
        let ahead = bits.peek();
        let length = (1..=MAX_LENGTH)
            .find(|&length| ahead < self.ends[length])
            .ok_or(DAMAGED)?;
        bits.skip(length as u32)?;
        let word = (ahead >> (MAX_LENGTH - length)) as i32;
        usize::try_from(word - self.offsets[length])
            .ok()
            .and_then(|rank| self.symbols.get(rank).copied())
            .ok_or(DAMAGED)
    }
}

fn read_lengths(bits: &mut Bits<'_>, encoding: u8, lengths: &mut [u8]) -> Decoded<()> {
    if encoding == 0 {
        lengths.fill(lengths.len().trailing_zeros() as u8);
        return Ok(());
    }
    let mut previous = 0;
    for (index, length) in lengths.iter_mut().enumerate() {
        *length = match encoding {
            _ if index == 0 => bits.take(4)?,
            1 if bits.take(1)? == 0 => previous,
            1 if bits.take(1)? == 0 => previous + 1,
            2 => match bits.take(2)? {
                0 => previous.checked_sub(1).ok_or(DAMAGED)?,
                1 => previous,
                2 => previous + 1,
                _ => bits.take(4)?,
            },
            1 | 3 => bits.take(4)?,
            _ => return Err(DAMAGED),
        };
        if usize::from(*length) > MAX_LENGTH {
            return Err(DAMAGED);
        }
        previous = *length;
    }
    Ok(())
}

pub(super) fn decode(data: &[u8], size: Option<usize>, budget: usize) -> Decoded<Vec<u8>> {
    let mut out = Output::new(size, budget)?;
    if out.is_done() {
        return Ok(out.data);
    }
    let mut bits = Bits::new(data);
    let mut encodings = [0; 6];
    for encoding in &mut encodings {
        *encoding = bits.take(4)?;
    }
    let match_lengths = Code::read(&mut bits, encodings[0], 16)?;
    let match_lengths_after_run = Code::read(&mut bits, encodings[1], 16)?;
    let run_lengths = Code::read(&mut bits, encodings[2], 32)?;
    let distances = Code::read(&mut bits, encodings[3], 64)?;
    let literals = Code::read(&mut bits, encodings[4], 256)?;

    let mut after_run = false;
    while !out.is_done() {
        if bits.at_end() {
            if size.is_some() {
                return Err(TRUNCATED);
            }
            break;
        }
        let lengths = if after_run {
            &match_lengths_after_run
        } else {
            &match_lengths
        };
        let length = lengths.symbol(&mut bits)?;
        if length == 0 {
            let run = run_lengths.symbol(&mut bits)?;
            for _ in 0..=run {
                out.literal(literals.symbol(&mut bits)?)?;
                if out.is_done() {
                    break;
                }
            }
            after_run = run != LONGEST_RUN;
        } else {
            let high = usize::from(distances.symbol(&mut bits)?);
            let low = usize::from(bits.take(6)?);
            out.copy((high << 6) | low, usize::from(length) + 2)?;
            after_run = false;
        }
    }
    Ok(out.data)
}
