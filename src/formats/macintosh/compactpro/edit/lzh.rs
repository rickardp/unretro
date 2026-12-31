// Compact Pro accounts for each literal as two units and each match as three.
use super::super::CIRCSIZE;
use std::io::{self, Write};

pub(super) struct Encoder<'a> {
    out: &'a mut dyn Write,
    positions: Vec<usize>,
    block: Vec<u8>,
    units: u32,
    block_size: u32,
    bits: u8,
    written: u64,
}

impl<'a> Encoder<'a> {
    pub(super) fn new(block_size: u32, out: &'a mut dyn Write) -> Self {
        Self {
            out,
            positions: vec![usize::MAX; 4096],
            block: Vec::new(),
            units: 0,
            block_size,
            bits: 0,
            written: 0,
        }
    }

    fn push_bits(&mut self, value: u32, width: u8) {
        for shift in (0..width).rev() {
            if self.bits == 0 {
                self.block.push(0);
            }
            *self.block.last_mut().unwrap() |= (((value >> shift) & 1) as u8) << (7 - self.bits);
            self.bits = (self.bits + 1) % 8;
        }
    }

    fn finish_block(&mut self) -> io::Result<()> {
        if self.units == 0 {
            return Ok(());
        }
        // Fixed canonical trees for 256 literals, 64 lengths and 128 high offsets.
        for (pairs, lengths) in [(128, 0x88), (32, 0x66), (64, 0x77)] {
            self.out.write_all(&[pairs as u8])?;
            self.out.write_all(&[lengths; 128][..pairs])?;
            self.written += 1 + pairs as u64;
        }
        self.out.write_all(&self.block)?;
        let trailer = 2 + self.block.len() % 2;
        self.out.write_all(&[0; 3][..trailer])?;
        self.written += (self.block.len() + trailer) as u64;
        self.block.clear();
        self.units = 0;
        self.bits = 0;
        Ok(())
    }

    pub(super) fn finish(mut self) -> io::Result<u64> {
        self.finish_block()?;
        Ok(self.written)
    }
}

impl Write for Encoder<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let mut pos = 0;
        while pos < bytes.len() {
            let tail = &bytes[pos..];
            let mut length = 0;
            let mut distance = 0;
            if let Some(&[a, b, c]) = tail.first_chunk::<3>() {
                let key = ((usize::from(a) * 251 + usize::from(b)) * 251 + usize::from(c)) % 4096;
                let previous = std::mem::replace(&mut self.positions[key], pos);
                if previous < pos && pos - previous < CIRCSIZE {
                    distance = pos - previous;
                    length = tail
                        .iter()
                        .zip(&bytes[previous..])
                        .take(63)
                        .take_while(|(x, y)| x == y)
                        .count();
                }
            }
            if length >= 3 {
                // Zero tag, six-bit length, seven high and six low distance bits.
                self.push_bits(((length as u32) << 13) | distance as u32, 20);
                self.units += 3;
                pos += length;
            } else {
                self.push_bits(0x100 | u32::from(tail[0]), 9);
                self.units += 2;
                pos += 1;
            }
            if self.units >= self.block_size {
                self.finish_block()?;
            }
        }
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}
