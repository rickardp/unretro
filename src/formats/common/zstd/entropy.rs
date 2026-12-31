// RFC 8878 §4. FSE descriptions run forward, coded symbols run backward.
use super::{invalid, take};
use crate::{
    Result,
    compat::{Vec, vec},
};

fn bits(data: &[u8], at: usize, n: usize) -> usize {
    let mut word = 0u64;
    let bytes = &data[at / 8..];
    for (i, &byte) in bytes.iter().take(5).enumerate() {
        word |= u64::from(byte) << (8 * i);
    }
    ((word >> (at % 8)) & ((1u64 << n) - 1)) as usize
}

pub(super) struct Reverse<'a> {
    data: &'a [u8],
    left: usize,
}

impl<'a> Reverse<'a> {
    pub fn new(data: &'a [u8]) -> Result<Self> {
        let last = *data.last().filter(|&&b| b != 0).ok_or_else(invalid)?;
        Ok(Self {
            data,
            left: (data.len() - 1) * 8 + last.ilog2() as usize,
        })
    }

    pub fn read(&mut self, n: usize) -> Result<usize> {
        self.left = self.left.checked_sub(n).ok_or_else(invalid)?;
        Ok(bits(self.data, self.left, n))
    }

    pub fn finish(self) -> Result<()> {
        if self.left != 0 {
            return Err(invalid());
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Default)]
struct Cell {
    symbol: usize,
    base: usize,
    width: usize,
}

#[derive(Default)]
pub(super) struct Table {
    log: usize,
    cells: Vec<Cell>,
}

impl Table {
    fn build(log: usize, counts: &[i16]) -> Result<Self> {
        let size = 1 << log;
        let mut cells = vec![Cell::default(); size];
        let mut high = size;
        let mut next = [0usize; 53];
        for (symbol, &count) in counts.iter().enumerate() {
            next[symbol] = count.unsigned_abs() as usize;
            if count == -1 {
                high -= 1;
                cells[high].symbol = symbol;
            }
        }
        let mut pos = 0;
        let step = (size >> 1) + (size >> 3) + 3;
        for (symbol, &count) in counts.iter().enumerate() {
            for _ in 0..count {
                cells[pos].symbol = symbol;
                loop {
                    pos = (pos + step) & (size - 1);
                    if pos < high {
                        break;
                    }
                }
            }
        }
        if pos != 0 {
            return Err(invalid());
        }
        for cell in &mut cells {
            let state = &mut next[cell.symbol];
            cell.width = log - state.ilog2() as usize;
            cell.base = (*state << cell.width) - size;
            *state += 1;
        }
        Ok(Self { log, cells })
    }

    fn parse(input: &mut &[u8], max_log: usize, symbols: usize) -> Result<Self> {
        let mut at = 0;
        let mut read = |n| {
            if at + n > input.len() * 8 {
                return Err(invalid());
            }
            let value = bits(input, at, n);
            at += n;
            Ok(value)
        };
        let log = read(4)? + 5;
        if log > max_log {
            return Err(invalid());
        }
        let mut left = 1usize << log;
        let mut counts = Vec::new();
        while left > 0 {
            if counts.len() >= symbols {
                return Err(invalid());
            }
            let width = (left + 1).ilog2() as usize;
            let threshold = (2 << width) - (left + 2);
            let mut value = read(width)?;
            if value >= threshold {
                value += read(1)? << width;
                if value >= 1 << width {
                    value -= threshold;
                }
            }
            let count = value as i16 - 1;
            left = left
                .checked_sub(count.unsigned_abs() as usize)
                .ok_or_else(invalid)?;
            counts.push(count);
            if count == 0 {
                loop {
                    let run = read(2)?;
                    if counts.len() + run > symbols {
                        return Err(invalid());
                    }
                    counts.resize(counts.len() + run, 0);
                    if run != 3 {
                        break;
                    }
                }
            }
        }
        take(input, at.div_ceil(8))?;
        Self::build(log, &counts)
    }

    pub fn update(
        &mut self,
        input: &mut &[u8],
        mode: u8,
        defaults: &[i16],
        max: usize,
    ) -> Result<()> {
        *self = match mode & 3 {
            0 => Self::build(if max == 32 { 5 } else { 6 }, defaults)?,
            1 => {
                let symbol = take(input, 1)?[0] as usize;
                if symbol >= max {
                    return Err(invalid());
                }
                Self {
                    log: 0,
                    cells: vec![Cell {
                        symbol,
                        ..Cell::default()
                    }],
                }
            }
            2 => Self::parse(input, if max == 32 { 8 } else { 9 }, max)?,
            _ if !self.cells.is_empty() => return Ok(()),
            _ => return Err(invalid()),
        };
        Ok(())
    }

    pub fn start(&self, stream: &mut Reverse<'_>) -> Result<usize> {
        stream.read(self.log)
    }
    pub fn symbol(&self, state: usize) -> usize {
        self.cells[state].symbol
    }
    pub fn advance(&self, state: &mut usize, stream: &mut Reverse<'_>) -> Result<()> {
        let cell = self.cells[*state];
        *state = cell.base + stream.read(cell.width)?;
        Ok(())
    }
}

fn weights(input: &mut &[u8]) -> Result<Vec<usize>> {
    let header = take(input, 1)?[0] as usize;
    if header >= 128 {
        let n = header - 127;
        let raw = take(input, n.div_ceil(2))?;
        return Ok((0..n)
            .map(|i| ((raw[i / 2] >> (4 * (1 - i % 2))) & 15) as usize)
            .collect());
    }
    let mut data = take(input, header)?;
    let table = Table::parse(&mut data, 6, 12)?;
    let mut stream = Reverse::new(data)?;
    let mut a = table.start(&mut stream)?;
    let mut b = table.start(&mut stream)?;
    let mut out = Vec::new();
    while out.len() < 254 {
        out.push(table.symbol(a));
        if table.cells[a].width > stream.left {
            out.push(table.symbol(b));
            return Ok(out);
        }
        table.advance(&mut a, &mut stream)?;
        core::mem::swap(&mut a, &mut b);
    }
    Err(invalid())
}

#[derive(Default)]
pub(super) struct Huffman {
    log: usize,
    entries: Vec<(u8, usize)>,
}

impl Huffman {
    pub fn parse(input: &mut &[u8]) -> Result<Self> {
        let mut weights = weights(input)?;
        let sum: usize = weights.iter().map(|w| (1 << w) >> 1).sum();
        if sum == 0 || sum >= 2048 {
            return Err(invalid());
        }
        let log = sum.ilog2() as usize + 1;
        let rest = (1usize << log) - sum;
        if !rest.is_power_of_two() {
            return Err(invalid());
        }
        weights.push(rest.ilog2() as usize + 1);
        if weights.iter().filter(|&&w| w == 1).count() < 2 {
            return Err(invalid());
        }
        let mut entries = Vec::with_capacity(1 << log);
        for weight in 1..=log {
            for (symbol, &w) in weights.iter().enumerate() {
                if w == weight {
                    entries.resize(entries.len() + (1 << (w - 1)), (symbol as u8, log + 1 - w));
                }
            }
        }
        Ok(Self { log, entries })
    }

    pub fn decode(&self, data: &[u8], len: usize, out: &mut Vec<u8>) -> Result<()> {
        if self.entries.is_empty() {
            return Err(invalid());
        }
        let mut stream = Reverse::new(data)?;
        for _ in 0..len {
            let n = self.log.min(stream.left);
            let index = bits(data, stream.left - n, n) << (self.log - n);
            let (symbol, width) = self.entries[index];
            stream.left = stream.left.checked_sub(width).ok_or_else(invalid)?;
            out.push(symbol);
        }
        stream.finish()
    }
}

#[cfg(all(feature = "edit", any(feature = "common", feature = "dos")))]
impl Table {
    pub(super) fn predefined(counts: &[i16]) -> Self {
        Self::build(if counts.len() == 29 { 5 } else { 6 }, counts).unwrap()
    }

    // Invert the decoder transition for a known successor state.
    pub(super) fn transition(&self, symbol: usize, next: Option<usize>) -> (usize, usize, usize) {
        for (i, c) in self.cells.iter().enumerate() {
            if c.symbol == symbol {
                let Some(next) = next else { return (i, 0, 0) };
                if (c.base..c.base + (1 << c.width)).contains(&next) {
                    return (i, next - c.base, c.width);
                }
            }
        }
        unreachable!("predefined table covers every encoder symbol")
    }
}
