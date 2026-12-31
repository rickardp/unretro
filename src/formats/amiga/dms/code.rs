// The prefix codes of modes 5 and 6 (dms.md 13.2 to 13.5).

use crate::compat::{Vec, vec};

use super::super::lzh::bits::BitReader;

const LITERAL_SYMBOLS: usize = 510;
const MAX_LENGTH: usize = 31;

#[derive(Clone)]
struct Code {
    // Number of codes of each length; none if `symbols` is a single one that
    // takes no bits.
    counts: [u16; MAX_LENGTH + 1],
    // In order of their codes.
    symbols: Vec<u16>,
}

impl Code {
    // A count of `count_bits` bits, then lengths of `length_bits` bits.
    fn read(
        bits: &mut BitReader<'_>,
        count_bits: u32,
        length_bits: u32,
        symbols: usize,
    ) -> Result<Self, &'static str> {
        const CUT: &str = "the data ends in a code table";
        let count = bits.read_bits(count_bits).ok_or(CUT)? as usize;
        let mut counts = [0; MAX_LENGTH + 1];
        if count == 0 {
            let symbol = bits.read_bits(count_bits).ok_or(CUT)?;
            if symbol as usize >= symbols {
                return Err("a code table has an unknown symbol");
            }
            return Ok(Self {
                counts,
                symbols: vec![symbol as u16],
            });
        }
        if count > symbols {
            return Err("a code table is too long");
        }
        let mut lengths = [0u8; LITERAL_SYMBOLS];
        for length in &mut lengths[..count] {
            *length = bits.read_bits(length_bits).ok_or(CUT)? as u8;
            counts[usize::from(*length)] += 1;
        }
        counts[0] = 0;
        let whole = 1u64 << MAX_LENGTH;
        let used = (1..=MAX_LENGTH).fold(0, |sum, length| {
            sum + (u64::from(counts[length]) << (MAX_LENGTH - length))
        });
        if used != whole {
            return Err("a code table is not complete");
        }
        let mut order = Vec::new();
        for length in 1..=MAX_LENGTH as u8 {
            if counts[usize::from(length)] != 0 {
                let with = lengths.iter().enumerate().filter(|item| *item.1 == length);
                order.extend(with.map(|(symbol, _)| symbol as u16));
            }
        }
        Ok(Self {
            counts,
            symbols: order,
        })
    }

    // `None`: the data ends inside the code.
    fn symbol(&self, bits: &mut BitReader<'_>) -> Option<usize> {
        if let [symbol] = self.symbols[..] {
            return Some(usize::from(symbol));
        }
        let mut code = 0u32;
        let mut first = 0u32;
        let mut index = 0u32;
        for &count in &self.counts[1..] {
            code = (code << 1) | bits.read_bit()?;
            first <<= 1;
            let count = u32::from(count);
            if code - first < count {
                let at = (index + code - first) as usize;
                return self.symbols.get(at).copied().map(usize::from);
            }
            index += count;
            first += count;
        }
        None
    }
}

#[derive(Clone)]
pub(super) struct Tables {
    literals: Code,
    distances: Code,
}

impl Tables {
    pub(super) fn read(
        bits: &mut BitReader<'_>,
        distance_symbols: usize,
    ) -> Result<Self, &'static str> {
        Ok(Self {
            literals: Code::read(bits, 9, 5, LITERAL_SYMBOLS)?,
            distances: Code::read(bits, 5, 4, distance_symbols)?,
        })
    }

    pub(super) fn literal(&self, bits: &mut BitReader<'_>) -> Option<usize> {
        self.literals.symbol(bits)
    }

    pub(super) fn distance(&self, bits: &mut BitReader<'_>) -> Option<usize> {
        self.distances.symbol(bits)
    }
}
