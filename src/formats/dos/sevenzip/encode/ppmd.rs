// PPMd variant H: docs/7z/codecs.md, section 5. The model is that of the
// decoder, which asks its range coder what comes next.

use std::io;

use super::super::folder::MAX_MEMORY;
use super::super::ppmd::PpmdProperties;
use super::range::RangeEncoder;
use super::{Next, PIECE, Stage};
use crate::error::{Error, Result};
use crate::formats::common::ppmd::{BINARY_SCALE, ByteSource, Model, RangeCoder};

struct Coder {
    range: RangeEncoder,
    symbol: u8,
}

struct NoInput;

impl ByteSource for NoInput {
    fn next_byte(&mut self) -> Option<u8> {
        None
    }
}

fn inconsistent() -> Error {
    Error::unsupported("7z: PPMd model is inconsistent")
}

impl RangeCoder for Coder {
    #[inline(always)]
    fn query<S: ByteSource>(
        &mut self,
        scale: u32,
        place: impl FnOnce(u8) -> u32,
        _: &mut S,
    ) -> Result<u32> {
        let unit = self.range.range.checked_div(scale);
        self.range.range = unit.filter(|&unit| unit != 0).ok_or_else(inconsistent)?;
        Some(place(self.symbol))
            .filter(|&value| value < scale)
            .ok_or_else(inconsistent)
    }

    #[inline(always)]
    fn narrow<S: ByteSource>(&mut self, lo: u32, hi: u32, _: &mut S) -> Result<()> {
        if lo >= hi {
            return Err(inconsistent());
        }
        let unit = self.range.range;
        self.range.narrow(unit * lo, unit * (hi - lo));
        Ok(())
    }

    #[inline(always)]
    fn binary<S: ByteSource>(&mut self, symbol: u8, p: u32, _: &mut S) -> Result<bool> {
        let range = self.range.range;
        let bound = range / BINARY_SCALE * p;
        let hit = symbol == self.symbol;
        if hit {
            self.range.narrow(0, bound);
        } else {
            self.range.narrow(bound, range - bound);
        }
        Ok(hit)
    }
}

pub(super) struct Ppmd<'a> {
    next: Next<'a>,
    model: Model,
    coder: Coder,
}

impl<'a> Ppmd<'a> {
    pub(super) fn new(next: Next<'a>, properties: PpmdProperties) -> Result<Self> {
        Ok(Self {
            next,
            model: Model::with_limit(properties.memory, properties.order, MAX_MEMORY)?,
            coder: Coder {
                range: RangeEncoder::new(),
                symbol: 0,
            },
        })
    }

    fn drain(&mut self) -> io::Result<()> {
        self.next.write(&self.coder.range.out)?;
        self.coder.range.out.clear();
        Ok(())
    }
}

impl Stage for Ppmd<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<()> {
        for piece in data.chunks(PIECE) {
            for &byte in piece {
                self.coder.symbol = byte;
                let coded = self
                    .model
                    .decode(&mut self.coder, &mut NoInput)
                    .map_err(io::Error::other)?;
                if coded != byte {
                    return Err(io::Error::other(inconsistent()));
                }
            }
            self.drain()?;
        }
        Ok(())
    }

    fn finish(mut self: Box<Self>) -> io::Result<()> {
        self.coder.range.finish();
        self.drain()?;
        self.next.finish()
    }
}
