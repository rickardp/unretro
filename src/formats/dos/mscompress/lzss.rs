// LZSS with a 4096-byte ring buffer full of spaces.

use crate::compat::Vec;
use crate::limits::prealloc_hint;

use super::{Decoded, NO_MEMORY, OVER_BUDGET, TRUNCATED};

pub(super) const WINDOW: usize = 4096;
const MIN_MATCH: usize = 3;

pub(super) struct Output {
    pub data: Vec<u8>,
    limit: usize,
    // Whether output stops at `limit` or must not reach beyond it.
    exact: bool,
}

impl Output {
    pub(super) fn new(size: Option<usize>, budget: usize) -> Decoded<Self> {
        let limit = size.unwrap_or(budget);
        let mut data = Vec::new();
        if size.is_some() {
            data.try_reserve(prealloc_hint(limit as u64))
                .map_err(|_| NO_MEMORY)?;
        }
        Ok(Self {
            data,
            limit,
            exact: size.is_some(),
        })
    }

    pub(super) fn is_done(&self) -> bool {
        self.exact && self.data.len() == self.limit
    }

    fn room(&mut self, len: usize) -> Decoded<usize> {
        let left = self.limit - self.data.len();
        if len > left && !self.exact {
            return Err(OVER_BUDGET);
        }
        let len = len.min(left);
        self.data.try_reserve(len).map_err(|_| NO_MEMORY)?;
        Ok(len)
    }

    pub(super) fn literal(&mut self, byte: u8) -> Decoded<()> {
        if self.room(1)? == 1 {
            self.data.push(byte);
        }
        Ok(())
    }

    // `distance` is taken modulo the size of the window; 0 means all of it.
    pub(super) fn copy(&mut self, distance: usize, len: usize) -> Decoded<()> {
        let distance = match distance % WINDOW {
            0 => WINDOW,
            distance => distance,
        };
        for _ in 0..self.room(len)? {
            let byte = self
                .data
                .len()
                .checked_sub(distance)
                .map_or(b' ', |from| self.data[from]);
            self.data.push(byte);
        }
        Ok(())
    }
}

// `start` is the position in the ring buffer of the first byte.
pub(super) fn decode(
    data: &[u8],
    start: usize,
    size: Option<usize>,
    budget: usize,
) -> Decoded<Vec<u8>> {
    let mut out = Output::new(size, budget)?;
    let mut input = data;
    while !out.is_done() {
        let Some((&control, rest)) = input.split_first() else {
            break;
        };
        input = rest;
        for bit in 0..8 {
            if out.is_done() {
                break;
            }
            match *input {
                [] => break,
                [byte, ref rest @ ..] if (control >> bit) & 1 != 0 => {
                    out.literal(byte)?;
                    input = rest;
                }
                [low, high, ref rest @ ..] => {
                    let position = usize::from(low) | (usize::from(high & 0xF0) << 4);
                    let here = (start + out.data.len()) % WINDOW;
                    out.copy(
                        here + WINDOW - position,
                        usize::from(high & 0x0F) + MIN_MATCH,
                    )?;
                    input = rest;
                }
                [_] => return Err(TRUNCATED),
            }
        }
    }
    if size.is_some() && !out.is_done() {
        return Err(TRUNCATED);
    }
    Ok(out.data)
}
