// Method 1: BWT, a move-to-front variant and adaptive coding (codecs.md 6).

use crate::compat::Vec;

#[cfg(feature = "edit")]
use super::range::CarryEncoder;
use super::range::{CarryCoder, CarryCoding, Input};
use super::sorting::{MAX_BLOCK, TOO_LARGE, undo_bwt};
use super::{CodecError, reserve};

const BLOCK: u8 = 0x77;
const END: u8 = 0xFF;

// By the classes of the last three symbols, the latest having weight 1.
const CONTEXTS: [u8; 27] = [
    0, 1, 2, 3, 4, 5, 6, 7, 8, //
    3, 9, 10, 3, 4, 5, 11, 11, 8, //
    6, 2, 5, 6, 7, 8, 12, 12, 13,
];

const fn class_order([a, b, c]: [u32; 3]) -> [usize; 3] {
    if a < b {
        if a >= c {
            [2, 0, 1]
        } else if b < c {
            [0, 1, 2]
        } else {
            [0, 2, 1]
        }
    } else if b >= c {
        [2, 1, 0]
    } else if c < a {
        [1, 2, 0]
    } else {
        [1, 0, 2]
    }
}

struct Classes {
    counts: [[u32; 3]; 14],
    // The last three classes, as an index into `CONTEXTS`.
    history: usize,
    run: bool,
}

impl Classes {
    const fn new() -> Self {
        Self {
            counts: [[0; 3]; 14],
            history: 0,
            run: true,
        }
    }

    #[inline(always)]
    fn code(&mut self, coder: &mut impl CarryCoding, wanted: usize) -> Result<usize, CodecError> {
        let context = CONTEXTS[self.history];
        let counts = &mut self.counts[usize::from(context)];
        let order = class_order(*counts);
        let total = counts[0] + counts[1] + counts[2] + 3;
        let slot = coder.slot(total, || {
            let before = order.iter().take_while(|&&class| class != wanted);
            before.map(|&class| counts[class] + 1).sum()
        })?;
        let mut start = 0;
        let mut class = order[2];
        for candidate in &order[..2] {
            let end = start + counts[*candidate] + 1;
            if slot < end {
                class = *candidate;
                break;
            }
            start = end;
        }
        coder.narrow(start, counts[class] + 1)?;

        if class == 0 && !self.run && context == 0 {
            self.run = true;
            *counts = counts.map(|count| count / 2);
            counts[0] += 3;
        } else {
            if class != 0 {
                self.run = false;
            }
            if total > if self.run { 4096 } else { 128 } {
                *counts = counts.map(|count| count / 2);
            }
            counts[class] += 2;
        }
        self.history = (self.history * 3 + class) % 27;
        Ok(class)
    }
}

// Places whose sums are kept, to find one faster.
const GROUP: usize = 16;

// Frequencies always ascend, so the most used symbols are at the end.
struct Model {
    len: usize,
    total: u32,
    sums: [u32; 256 / GROUP],
    frequencies: [u32; 256],
    symbols: [u8; 256],
}

impl Model {
    // `len` from 1 to 256.
    fn new(len: usize) -> Self {
        Self {
            len,
            total: len as u32,
            sums: core::array::from_fn(|group| len.saturating_sub(group * GROUP).min(GROUP) as u32),
            frequencies: [1; 256],
            symbols: core::array::from_fn(|place| (len - 1).saturating_sub(place) as u8),
        }
    }

    // The place of the next symbol.
    #[inline(always)]
    fn find(&self, coder: &mut impl CarryCoding, wanted: usize) -> Result<usize, CodecError> {
        let slot = coder.slot(self.total, || {
            let before = self
                .symbols
                .iter()
                .take_while(|&&symbol| usize::from(symbol) != wanted);
            before
                .zip(&self.frequencies)
                .map(|(_, frequency)| frequency)
                .sum()
        })?;
        let mut group = (self.len - 1) / GROUP;
        let mut start = self.total - self.sums[group];
        while slot < start {
            group -= 1;
            start -= self.sums[group];
        }
        let mut place = group * GROUP;
        while slot - start >= self.frequencies[place] {
            start += self.frequencies[place];
            place += 1;
        }
        coder.narrow(start, self.frequencies[place])?;
        Ok(place)
    }

    // Returns the new place.
    #[inline(always)]
    fn bump(&mut self, place: usize, limit: u32) -> usize {
        let frequencies = &mut self.frequencies[..self.len];
        if self.total >= limit {
            self.total = 0;
            for (sum, frequencies) in self.sums.iter_mut().zip(frequencies.chunks_mut(GROUP)) {
                *sum = 0;
                for frequency in frequencies {
                    *frequency = frequency.div_ceil(2);
                    *sum += *frequency;
                }
                self.total += *sum;
            }
        }
        let same = frequencies[place];
        let last = place + frequencies[place..].partition_point(|&other| other == same) - 1;
        self.symbols.swap(place, last);
        frequencies[last] += 1;
        self.sums[last / GROUP] += 1;
        self.total += 1;
        last
    }
}

// The symbols from 2 up.
struct Values {
    groups: Model,
    members: Vec<Model>,
}

impl Values {
    // `count` symbols are above 2.
    fn new(count: usize) -> Result<Self, CodecError> {
        let mut members = Vec::new();
        reserve(&mut members, 8)?;
        let mut left = count;
        while left > 0 {
            let size = 2 << members.len();
            let len = if left < 3 * size { left } else { size };
            members.push(Model::new(len));
            left -= len;
        }
        Ok(Self {
            groups: Model::new(members.len() + 1),
            members,
        })
    }

    #[inline(always)]
    fn code(&mut self, coder: &mut impl CarryCoding, wanted: usize) -> Result<usize, CodecError> {
        let wanted_group = if wanted > 2 {
            (wanted - 1).ilog2().min(self.members.len() as u32)
        } else {
            0
        };
        let place = self.groups.find(coder, wanted_group as usize)?;
        let group = usize::from(self.groups.symbols[place]);
        let place = self.groups.bump(place, 256);
        self.groups.bump(place, 65_536);
        if group == 0 {
            return Ok(2);
        }
        let model = &mut self.members[group - 1];
        let place = model.find(coder, wanted.wrapping_sub((1 << group) + 1))?;
        let member = usize::from(model.symbols[place]);
        model.bump(place, (128 * model.len as u32).min(16_384));
        Ok((1 << group) + 1 + member)
    }
}

// Decodes the `len` symbols of a block into the bytes they stand for.
fn read_block(
    coder: &mut CarryCoder<'_>,
    len: usize,
    count: usize,
    sorted: &mut Vec<u8>,
) -> Result<(), CodecError> {
    let mut classes = Classes::new();
    let mut values = Values::new(count)?;
    let mut table: [u8; 256] = core::array::from_fn(|index| index as u8);
    // Symbols since the last 0, for the exchange below.
    let mut since = 1usize;
    sorted.clear();
    while sorted.len() < len {
        reserve(sorted, 1)?;
        match classes.code(coder, 0)? {
            0 => {
                sorted.push(table[0]);
                since = 0;
            }
            1 => {
                sorted.push(table[1]);
                if since >= 2 {
                    table.swap(0, 1);
                }
            }
            _ => {
                let symbol = values.code(coder, 0)?;
                let byte = *table
                    .get(symbol)
                    .ok_or(CodecError::Corrupt("cyanide: no such symbol"))?;
                sorted.push(byte);
                table.copy_within(1..symbol, 2);
                table[1] = byte;
            }
        }
        since += 1;
    }
    Ok(())
}

// Appends one stream, up to its end mark, and returns the input behind it.
pub(super) fn decode<'a>(
    mut input: Input<'a>,
    limit: usize,
    out: &mut Vec<u8>,
    pending: &mut usize,
) -> Result<Input<'a>, CodecError> {
    // A block size that nothing depends on.
    input.byte()?;
    let mut sorted = Vec::new();
    loop {
        match input.byte()? {
            BLOCK => {}
            END => return Ok(input),
            _ => return Err(CodecError::Corrupt("cyanide: bad block mark")),
        }
        let len = input.number()? as usize;
        let start = input.number()? as usize;
        let count = usize::from(input.byte()?);
        if start >= len {
            return Err(CodecError::Corrupt("start row outside the block"));
        }
        if len > limit - out.len() {
            return Err(CodecError::Limit);
        }
        if len > MAX_BLOCK {
            return Err(TOO_LARGE);
        }
        let mut coder = CarryCoder::new(input)?;
        let block = read_block(&mut coder, len, count, &mut sorted);
        *pending = sorted.len();
        block?;
        input = coder.input;
        undo_bwt(&sorted, start, out)?;
        *pending = 0;
    }
}

#[cfg(feature = "edit")]
const ENCODED_BLOCK_BITS: u8 = 20;

// Appends `plain` as one stream.
#[cfg(feature = "edit")]
pub(super) fn encode(plain: &[u8], out: &mut Vec<u8>) -> Result<(), CodecError> {
    out.push(ENCODED_BLOCK_BITS);
    for block in plain.chunks(1 << ENCODED_BLOCK_BITS) {
        let (sorted, start) = super::sorting::bwt(block);
        out.push(BLOCK);
        out.extend((block.len() as u32).to_be_bytes());
        out.extend((start as u32).to_be_bytes());
        out.push(u8::MAX);
        let mut coder = CarryEncoder::new(out);
        let mut classes = Classes::new();
        let mut values = Values::new(u8::MAX.into())?;
        let mut table: [u8; 256] = core::array::from_fn(|index| index as u8);
        let mut since = 1usize;
        for &byte in &sorted {
            let symbol = table.iter().take_while(|&&other| other != byte).count();
            classes.code(&mut coder, symbol.min(2))?;
            match symbol {
                0 => since = 0,
                1 if since >= 2 => table.swap(0, 1),
                1 => {}
                _ => {
                    values.code(&mut coder, symbol)?;
                    table.copy_within(1..symbol, 2);
                    table[1] = byte;
                }
            }
            since += 1;
        }
        coder.finish();
    }
    out.push(END);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // The table of codecs.md 6.3, line by line.
    #[test]
    fn class_order_follows_the_table() {
        for a in 0..3 {
            for b in 0..3 {
                for c in 0..3 {
                    let order = if a < b && a < c && b < c {
                        [0, 1, 2]
                    } else if a < b && a < c {
                        [0, 2, 1]
                    } else if a < b {
                        [2, 0, 1]
                    } else if b < c && c < a {
                        [1, 2, 0]
                    } else if b < c {
                        [1, 0, 2]
                    } else {
                        [2, 1, 0]
                    };
                    assert_eq!(class_order([a, b, c]), order);
                }
            }
        }
    }

    #[test]
    fn group_sizes() {
        let sizes = |count| {
            let values = Values::new(count).unwrap();
            assert_eq!(values.groups.len, values.members.len() + 1);
            values.members.iter().map(|m| m.len).collect::<Vec<_>>()
        };
        assert_eq!(sizes(0), []);
        assert_eq!(sizes(5), [5]);
        assert_eq!(sizes(6), [2, 4]);
        assert_eq!(sizes(255), [2, 4, 8, 16, 32, 64, 129]);
    }
}
