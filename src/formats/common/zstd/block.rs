use super::{
    entropy::{Huffman, Reverse, Table},
    invalid, number, take,
};
use crate::{Result, compat::Vec};

// RFC 8878 §3.1.1.3.2.2, in sequence header order.
pub(super) const LL: &[i16] = &[
    4, 3, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 1, 1, 1, 2, 2, 2, 2, 2, 2, 2, 2, 2, 3, 2, 1, 1, 1, 1, 1,
    -1, -1, -1, -1,
];
pub(super) const OF: &[i16] = &[
    1, 1, 1, 1, 1, 1, 2, 2, 2, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, -1, -1, -1, -1, -1,
];
pub(super) const ML: &[i16] = &[
    1, 4, 3, 2, 2, 2, 2, 2, 2, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, -1, -1, -1, -1, -1, -1, -1,
];

pub(super) const LITERAL: &[usize] = &[
    0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 18, 20, 22, 24, 28, 32, 40, 48, 64,
    128, 256, 512, 1024, 2048, 4096, 8192, 16384, 32768, 65536, 131072,
];
pub(super) const MATCH: &[usize] = &[
    3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27,
    28, 29, 30, 31, 32, 33, 34, 35, 37, 39, 41, 43, 47, 51, 59, 67, 83, 99, 131, 259, 515, 1027,
    2051, 4099, 8195, 16387, 32771, 65539, 131075,
];

pub(super) fn width(bases: &[usize], code: usize) -> usize {
    (bases[code + 1] - bases[code]).ilog2() as usize
}

#[derive(Default)]
pub(super) struct Decoder {
    huffman: Huffman,
    ll: Table,
    of: Table,
    ml: Table,
    repeat: [usize; 3],
    literals: Vec<u8>,
}

impl Decoder {
    pub fn new() -> Self {
        Self {
            repeat: [1, 4, 8],
            ..Self::default()
        }
    }

    fn literals(&mut self, input: &mut &[u8], limit: usize) -> Result<()> {
        self.literals.clear();
        let first = *input.first().ok_or_else(invalid)?;
        let kind = first & 3;
        let format = ((first >> 2) & 3) as usize;
        if kind < 2 {
            let bytes = [1, 2, 1, 3][format];
            let n = number(input, bytes)? as usize >> if bytes == 1 { 3 } else { 4 };
            if n > limit {
                return Err(invalid());
            }
            if kind == 0 {
                self.literals.extend_from_slice(take(input, n)?)
            } else {
                self.literals.resize(n, take(input, 1)?[0]);
            }
            return Ok(());
        }
        let bits = [10, 10, 14, 18][format];
        let header = number(input, (bits * 2 + 4) / 8)? >> 4;
        let n = (header & ((1 << bits) - 1)) as usize;
        if n > limit {
            return Err(invalid());
        }
        let mut data = take(input, (header >> bits) as usize)?;
        if kind == 2 {
            self.huffman = Huffman::parse(&mut data)?
        }
        if format == 0 {
            return self.huffman.decode(data, n, &mut self.literals);
        }
        let chunk = n.div_ceil(4);
        if n < 6 || chunk * 3 > n {
            return Err(invalid());
        }
        let mut sizes = take(&mut data, 6)?;
        for _ in 0..3 {
            let size = number(&mut sizes, 2)? as usize;
            self.huffman
                .decode(take(&mut data, size)?, chunk, &mut self.literals)?;
        }
        self.huffman.decode(data, n - 3 * chunk, &mut self.literals)
    }

    fn distance(&mut self, value: usize, empty: bool) -> Result<usize> {
        if value > 3 {
            self.repeat.rotate_right(1);
            self.repeat[0] = value - 3;
        } else {
            let index = value - 1 + usize::from(empty);
            if index == 3 {
                let d = self.repeat[0].checked_sub(1).ok_or_else(invalid)?;
                self.repeat.rotate_right(1);
                self.repeat[0] = d;
            } else {
                self.repeat[..=index].rotate_right(1);
            }
        }
        Ok(self.repeat[0])
    }

    pub fn decode(
        &mut self,
        mut input: &[u8],
        out: &mut Vec<u8>,
        window: usize,
        limit: usize,
    ) -> Result<()> {
        self.literals(&mut input, limit - out.len())?;
        let count = match take(&mut input, 1)?[0] as usize {
            0 => {
                if !input.is_empty() {
                    return Err(invalid());
                }
                out.extend_from_slice(&self.literals);
                return Ok(());
            }
            255 => 0x7f00 + number(&mut input, 2)? as usize,
            n @ 128.. => ((n - 128) << 8) + number(&mut input, 1)? as usize,
            n => n,
        };
        let modes = take(&mut input, 1)?[0];
        if modes & 3 != 0 || count == 0 || count * 3 > limit - out.len() {
            return Err(invalid());
        }
        self.ll.update(&mut input, modes >> 6, LL, 36)?;
        self.of.update(&mut input, modes >> 4, OF, 32)?;
        self.ml.update(&mut input, modes >> 2, ML, 53)?;
        let mut stream = Reverse::new(input)?;
        let mut ll = self.ll.start(&mut stream)?;
        let mut of = self.of.start(&mut stream)?;
        let mut ml = self.ml.start(&mut stream)?;
        let mut at = 0;
        for i in 0..count {
            let l = self.ll.symbol(ll);
            let m = self.ml.symbol(ml);
            let o = self.of.symbol(of);
            let offset = (1usize << o) + stream.read(o)?;
            let len = MATCH[m] + stream.read(width(MATCH, m))?;
            let n = LITERAL[l] + stream.read(width(LITERAL, l))?;
            if out.len() + n + len > limit {
                return Err(invalid());
            }
            out.extend_from_slice(self.literals.get(at..at + n).ok_or_else(invalid)?);
            at += n;
            let d = self.distance(offset, n == 0)?;
            if d == 0 || d > window || d > out.len() {
                return Err(invalid());
            }
            let start = out.len() - d;
            let end = out.len() + len;
            while out.len() < end {
                let copy = (end - out.len()).min(out.len() - start);
                out.extend_from_within(start..start + copy);
            }
            if i + 1 < count {
                self.ll.advance(&mut ll, &mut stream)?;
                self.ml.advance(&mut ml, &mut stream)?;
                self.of.advance(&mut of, &mut stream)?;
            }
        }
        stream.finish()?;
        if out.len() + self.literals.len() - at > limit {
            return Err(invalid());
        }
        out.extend_from_slice(&self.literals[at..]);
        Ok(())
    }
}
