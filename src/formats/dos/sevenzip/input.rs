// What the stages of a folder share: buffered input, and output that comes
// out before the error that ends it.

use super::stream::{Boxed, NO_MEMORY, Stream};
use crate::compat::Vec;
use crate::error::{Error, Result};
use crate::formats::common::ppmd::ByteSource;

// Output of one step of a slow decoder.
pub(super) const STEP: usize = 64 * 1024;

pub(super) fn corrupt(what: &'static str) -> Error {
    Error::decompression(what)
}

pub(super) fn reserve(out: &mut Vec<u8>, len: usize) -> Result<()> {
    out.try_reserve(len).map_err(|_| corrupt(NO_MEMORY))
}

// For decoders that read byte by byte.
pub(super) struct Bytes<'a> {
    stream: Boxed<'a>,
    piece: Vec<u8>,
    used: usize,
    ended: bool,
    failed: Option<Error>,
}

impl<'a> Bytes<'a> {
    pub(super) fn new(stream: Boxed<'a>) -> Self {
        Self {
            stream,
            piece: Vec::new(),
            used: 0,
            ended: false,
            failed: None,
        }
    }

    // Unread bytes, empty at the end or at a failure.
    #[inline]
    pub(super) fn peek(&mut self) -> &[u8] {
        if self.used == self.piece.len() {
            self.fetch();
        }
        &self.piece[self.used..]
    }

    #[cold]
    #[inline(never)]
    fn fetch(&mut self) {
        self.used = 0;
        self.piece.clear();
        while !self.ended && self.piece.is_empty() {
            match self.stream.next(&mut self.piece) {
                Ok(more) => self.ended = !more,
                // What came before the failure is still in `piece`.
                Err(error) => {
                    self.ended = true;
                    self.failed = Some(error);
                }
            }
        }
    }

    // Moves past `len` bytes of what `peek` returned.
    #[inline]
    pub(super) fn skip(&mut self, len: usize) {
        self.used += len;
        debug_assert!(self.used <= self.piece.len());
    }

    // Big-endian.
    pub(super) fn u32(&mut self) -> Option<u32> {
        let mut raw = [0; 4];
        for byte in &mut raw {
            *byte = self.next_byte()?;
        }
        Some(u32::from_be_bytes(raw))
    }

    // Why the decoder cannot go on: the stage before failed, or else `error`.
    pub(super) fn blame(&mut self, error: Error) -> Error {
        self.failed.take().unwrap_or(error)
    }

    // Fails unless everything was read.
    pub(super) fn finish(&mut self, left_over: &'static str) -> Result<()> {
        if !self.peek().is_empty() {
            return Err(corrupt(left_over));
        }
        self.failed.take().map_or(Ok(()), Err)
    }
}

impl ByteSource for Bytes<'_> {
    #[inline]
    fn next_byte(&mut self) -> Option<u8> {
        let byte = self.peek().first().copied()?;
        self.used += 1;
        Some(byte)
    }
}

pub(super) trait Decode: Send {
    // Appends the next piece to the empty `out`; nothing at the end. With an
    // error, `out` has the bytes before it.
    fn fill(&mut self, out: &mut Vec<u8>) -> Result<()>;
}

// The stream of a decoder. An error comes only after all bytes before it, and
// ends the stream.
pub(super) struct Stage<D> {
    decoder: D,
    failed: Option<Error>,
    ended: bool,
}

impl<D: Decode> Stage<D> {
    pub(super) const fn new(decoder: D) -> Self {
        Self {
            decoder,
            failed: None,
            ended: false,
        }
    }
}

impl<D: Decode> Stream for Stage<D> {
    fn next(&mut self, out: &mut Vec<u8>) -> Result<bool> {
        out.clear();
        if let Some(error) = self.failed.take() {
            return Err(error);
        }
        if self.ended {
            return Ok(false);
        }
        let result = self.decoder.fill(out);
        self.ended = result.is_err() || out.is_empty();
        match result {
            Err(error) if out.is_empty() => Err(error),
            Err(error) => {
                self.failed = Some(error);
                Ok(true)
            }
            Ok(()) => Ok(!out.is_empty()),
        }
    }
}

#[cfg(test)]
pub(super) mod testing {
    use super::*;
    use crate::compat::Box;

    // Hands out `data` in pieces of `cut` bytes. A failure comes with the last.
    pub(in super::super) struct Pieces {
        data: Vec<u8>,
        used: usize,
        cut: usize,
        fails: bool,
    }

    impl Stream for Pieces {
        fn next(&mut self, out: &mut Vec<u8>) -> Result<bool> {
            out.clear();
            let rest = &self.data[self.used..];
            out.extend_from_slice(&rest[..rest.len().min(self.cut)]);
            self.used += out.len();
            if self.fails && self.used == self.data.len() {
                return Err(corrupt("the stage before"));
            }
            Ok(!out.is_empty())
        }
    }

    pub(in super::super) fn pieces(data: &[u8], cut: usize) -> Boxed<'static> {
        Box::new(Pieces {
            data: data.to_vec(),
            used: 0,
            cut,
            fails: false,
        })
    }

    pub(in super::super) fn failing(data: &[u8], cut: usize) -> Boxed<'static> {
        Box::new(Pieces {
            data: data.to_vec(),
            used: 0,
            cut,
            fails: true,
        })
    }

    // All output, and the error it ended with.
    pub(in super::super) fn drain(mut stream: impl Stream) -> (Vec<u8>, Option<String>) {
        let (mut all, mut piece) = (Vec::new(), Vec::new());
        loop {
            match stream.next(&mut piece) {
                Ok(true) => {
                    assert!(!piece.is_empty() && piece.len() <= 1 << 20);
                    all.extend_from_slice(&piece);
                }
                end => {
                    assert!(piece.is_empty());
                    assert!(matches!(stream.next(&mut piece), Ok(false)));
                    return (all, end.err().map(|error| error.to_string()));
                }
            }
        }
    }

    pub(in super::super) fn hex(text: &str) -> Vec<u8> {
        text.split_whitespace()
            .map(|byte| u8::from_str_radix(byte, 16).unwrap())
            .collect()
    }

    // Bytes that look random.
    pub(in super::super) fn noise(seed: u32, len: usize) -> Vec<u8> {
        let mut state = seed;
        (0..len)
            .map(|_| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (state >> 24) as u8
            })
            .collect()
    }
}
