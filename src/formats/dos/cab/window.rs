use super::{Decoded, Reason};
use crate::compat::Vec;

// Output of one CFDATA block, except for the last of a folder.
pub(super) const FRAME: usize = 32768;

// The last `capacity` bytes decoded. Frames start at multiples of `FRAME`, so
// each one is contiguous; only match sources wrap around.
pub(super) struct Window {
    // Grows with the output up to `capacity`.
    bytes: Vec<u8>,
    capacity: usize,
    pos: usize,
    // End of the current frame.
    end: usize,
    // Whether `bytes` has been filled once.
    wrapped: bool,
}

impl Window {
    pub(super) fn new(exponent: u32) -> Self {
        Self {
            bytes: Vec::new(),
            capacity: (1usize << exponent).max(FRAME),
            pos: 0,
            end: 0,
            wrapped: false,
        }
    }

    pub(super) fn begin_frame(&mut self, size: usize) -> Decoded<()> {
        // A frame after a short one: that is only allowed at the folder's end.
        if self.pos % FRAME != 0 || size > FRAME {
            return Err(Reason::Damaged);
        }
        if self.pos == self.capacity {
            self.pos = 0;
            self.wrapped = true;
        }
        if self.pos == self.bytes.len() {
            self.bytes
                .try_reserve(FRAME)
                .map_err(|_| Reason::TooLarge)?;
            self.bytes.resize(self.pos + FRAME, 0);
        }
        self.end = self.pos + size;
        Ok(())
    }

    // Bytes the current frame still lacks.
    pub(super) const fn missing(&self) -> usize {
        self.end - self.pos
    }

    pub(super) fn frame(&self, size: usize) -> &[u8] {
        &self.bytes[self.end - size..self.end]
    }

    #[inline(always)]
    pub(super) fn push(&mut self, byte: u8) -> Decoded<()> {
        if self.pos == self.end {
            return Err(Reason::Damaged);
        }
        self.bytes[self.pos] = byte;
        self.pos += 1;
        Ok(())
    }

    pub(super) fn extend(&mut self, bytes: &[u8]) -> Decoded<()> {
        if bytes.len() > self.missing() {
            return Err(Reason::Damaged);
        }
        self.bytes[self.pos..self.pos + bytes.len()].copy_from_slice(bytes);
        self.pos += bytes.len();
        Ok(())
    }

    #[inline(always)]
    pub(super) fn copy(&mut self, distance: usize, len: usize) -> Decoded<()> {
        if len > self.end - self.pos || distance == 0 {
            return Err(Reason::Damaged);
        }
        if distance >= len && distance <= self.pos {
            let from = self.pos - distance;
            self.bytes.copy_within(from..from + len, self.pos);
            self.pos += len;
            return Ok(());
        }
        self.copy_slowly(distance, len)
    }

    // Sources that overlap the output or wrap around.
    fn copy_slowly(&mut self, distance: usize, len: usize) -> Decoded<()> {
        let mut from = if distance <= self.pos {
            self.pos - distance
        } else if self.wrapped && distance <= self.capacity {
            self.pos + self.capacity - distance
        } else {
            return Err(Reason::Damaged);
        };
        if distance == 1 {
            let byte = self.bytes[from];
            self.bytes[self.pos..self.pos + len].fill(byte);
            self.pos += len;
            return Ok(());
        }
        for _ in 0..len {
            if from == self.capacity {
                from = 0;
            }
            self.bytes[self.pos] = self.bytes[from];
            self.pos += 1;
            from += 1;
        }
        Ok(())
    }
}
