// Blocks and frames of Zstandard for the writers of `.zst` and 7z.
#[cfg(feature = "dos")]
use super::{BLOCK, Checksum, MAGIC};
use super::{
    block::{LITERAL, LL, MATCH, ML, OF, width},
    entropy::Table,
};
use std::io::{self, Write};

pub(super) fn write_block(data: &[u8], last: bool, out: &mut dyn Write) -> io::Result<()> {
    let packed;
    let (kind, size, body) = if data.len() > 1 && data.iter().all(|&b| b == data[0]) {
        (1, data.len(), &data[..1])
    } else if let Some(encoded) = compress(data) {
        packed = encoded;
        (2, packed.len(), packed.as_slice())
    } else {
        (0, data.len(), data)
    };
    let header = (size << 3) | (kind << 1) | usize::from(last);
    out.write_all(&header.to_le_bytes()[..3])?;
    out.write_all(body)
}

// One frame of data whose size is not known before its end.
#[cfg(feature = "dos")]
pub(crate) struct FrameWriter<W: Write> {
    out: W,
    // Less than a block, or one that may be the last.
    held: Vec<u8>,
    sum: Option<Checksum>,
    started: bool,
}

#[cfg(feature = "dos")]
impl<W: Write> FrameWriter<W> {
    pub(crate) fn new(out: W, with_checksum: bool) -> Self {
        Self {
            out,
            held: Vec::new(),
            sum: with_checksum.then(Checksum::new),
            started: false,
        }
    }

    fn block(&mut self, last: bool) -> io::Result<()> {
        if !self.started {
            self.started = true;
            self.out.write_all(&MAGIC.to_le_bytes())?;
            // No content size; a window of 128 KiB, as matches stay in a block.
            let flags = if self.sum.is_some() { 4 } else { 0 };
            self.out.write_all(&[flags, 7 << 3])?;
        }
        if let Some(sum) = &mut self.sum {
            sum.update(&self.held);
        }
        write_block(&self.held, last, &mut self.out)?;
        self.held.clear();
        Ok(())
    }

    pub(crate) fn finish(mut self) -> io::Result<W> {
        self.block(true)?;
        if let Some(sum) = self.sum.take() {
            self.out.write_all(&sum.finish().to_le_bytes())?;
        }
        Ok(self.out)
    }
}

#[cfg(feature = "dos")]
impl<W: Write> Write for FrameWriter<W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let mut rest = data;
        while !rest.is_empty() {
            if self.held.len() == BLOCK {
                self.block(false)?;
            }
            let (now, later) = rest.split_at(rest.len().min(BLOCK - self.held.len()));
            self.held.extend_from_slice(now);
            rest = later;
        }
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[derive(Default)]
pub(crate) struct Bits {
    pub(crate) bytes: Vec<u8>,
    pending: u64,
    used: usize,
}

impl Bits {
    // The first bit is the lowest. `width` is at most 56.
    pub(crate) fn push(&mut self, value: usize, width: usize) {
        self.pending |= (value as u64) << self.used;
        self.used += width;
        while self.used >= 8 {
            self.bytes.push(self.pending as u8);
            self.pending >>= 8;
            self.used -= 8;
        }
    }

    // Fills the last byte with zeros.
    pub(crate) fn align(&mut self) {
        if self.used != 0 {
            self.push(0, 8 - self.used);
        }
    }
}

// Greedy matches within one block, raw literals and predefined FSE tables.
fn compress(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 12 {
        return None;
    }
    let mut positions = vec![usize::MAX; 16384];
    let mut sequences = Vec::new();
    let mut literals = Vec::new();
    let mut start: usize = 0;
    let mut at = 0;
    while at + 4 <= data.len() {
        let word = u32::from_le_bytes(data[at..at + 4].try_into().unwrap());
        let index = (word.wrapping_mul(2654435761) >> 18) as usize;
        let old = std::mem::replace(&mut positions[index], at);
        if old == usize::MAX || data[old..old + 4] != data[at..at + 4] {
            at += 1;
            continue;
        }
        let mut len = 4;
        while at + len < data.len() && data[old + len] == data[at + len] {
            len += 1
        }
        literals.extend_from_slice(&data[start..at]);
        sequences.push((at - start, len, at - old + 3));
        at += len;
        start = at;
    }
    if sequences.is_empty() {
        return None;
    }
    literals.extend_from_slice(&data[start..]);
    let n = literals.len();
    let (header, bytes) = match n {
        0..=31 => (n << 3, 1),
        32..=4095 => ((n << 4) | 4, 2),
        _ => ((n << 4) | 12, 3),
    };
    let mut bits = Bits::default();
    bits.bytes.extend_from_slice(&header.to_le_bytes()[..bytes]);
    bits.bytes.extend(literals);
    match sequences.len() {
        n @ 0..=127 => bits.bytes.push(n as u8),
        n @ 128..=32511 => bits.bytes.extend([128 + (n >> 8) as u8, n as u8]),
        n => {
            bits.bytes.push(255);
            bits.bytes
                .extend_from_slice(&((n - 32512) as u16).to_le_bytes())
        }
    }
    bits.bytes.push(0);
    let tables = [
        Table::predefined(LL),
        Table::predefined(OF),
        Table::predefined(ML),
    ];
    let mut states = [None; 3];
    for (lit, len, offset) in sequences.into_iter().rev() {
        let l = LITERAL.partition_point(|&b| b <= lit) - 1;
        let m = MATCH.partition_point(|&b| b <= len) - 1;
        let o = offset.ilog2() as usize;
        for (i, code) in [(1, o), (2, m), (0, l)] {
            let (state, value, width) = tables[i].transition(code, states[i]);
            bits.push(value, width);
            states[i] = Some(state);
        }
        bits.push(lit - LITERAL[l], width(LITERAL, l));
        bits.push(len - MATCH[m], width(MATCH, m));
        bits.push(offset - (1 << o), o);
    }
    for (i, width) in [(2, 6), (1, 5), (0, 6)] {
        bits.push(states[i].unwrap(), width)
    }
    bits.push(1, 1);
    bits.align();
    (bits.bytes.len() < data.len()).then_some(bits.bytes)
}
