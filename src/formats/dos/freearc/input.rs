// Buffered bytes of the stage before a decoder.

use super::codec::{Decoded, Stream};
use crate::compat::{Box, Vec};

pub(super) const TRUNCATED: &str = "has a truncated compressed stream";
const TOO_LONG: &str = "expands beyond the size of the block";

pub(super) struct Input<'a> {
    stream: Box<Stream<'a>>,
    piece: Vec<u8>,
    used: usize,
    // Bytes the stage may still produce.
    left: u64,
    failed: Option<&'static str>,
}

impl<'a> Input<'a> {
    pub(super) fn new(stream: Stream<'a>) -> Self {
        Self {
            stream: Box::new(stream),
            piece: Vec::new(),
            used: 0,
            left: u64::MAX,
            failed: None,
        }
    }

    // Fails once the stage has produced more than `limit` bytes.
    pub(super) const fn limited(mut self, limit: u64) -> Self {
        self.left = limit;
        self
    }

    // Unread bytes at hand, fetching more if there are none; empty at the end.
    pub(super) fn peek(&mut self) -> Decoded<&[u8]> {
        if self.used == self.piece.len() {
            self.used = 0;
            if let Some(why) = self.failed {
                self.piece.clear();
                return Err(why);
            }
            // What came before a failure is still good.
            if let Err(why) = self.stream.next(&mut self.piece) {
                self.failed = Some(why);
                if self.piece.is_empty() {
                    return Err(why);
                }
            }
            if let Some(left) = self.left.checked_sub(self.piece.len() as u64) {
                self.left = left;
            } else {
                self.piece.clear();
                self.failed = Some(TOO_LONG);
                return Err(TOO_LONG);
            }
        }
        Ok(&self.piece[self.used..])
    }

    // Moves past `len` bytes of what `peek` returned.
    pub(super) fn skip(&mut self, len: usize) {
        self.used += len;
        debug_assert!(self.used <= self.piece.len());
    }

    // Next byte, `None` at the end.
    pub(super) fn byte(&mut self) -> Decoded<Option<u8>> {
        let byte = self.peek()?.first().copied();
        if byte.is_some() {
            self.used += 1;
        }
        Ok(byte)
    }

    // Appends up to `len` bytes, fewer only at the end.
    pub(super) fn read(&mut self, len: usize, out: &mut Vec<u8>) -> Decoded<usize> {
        let mut left = len;
        while left > 0 {
            let rest = self.peek()?;
            if rest.is_empty() {
                break;
            }
            let take = rest.len().min(left);
            out.extend_from_slice(&rest[..take]);
            self.used += take;
            left -= take;
        }
        Ok(len - left)
    }

    pub(super) fn read_exact(&mut self, len: usize, out: &mut Vec<u8>) -> Decoded<()> {
        if self.read(len, out)? == len {
            Ok(())
        } else {
            Err(TRUNCATED)
        }
    }

    pub(super) fn u32(&mut self) -> Decoded<u32> {
        let mut raw = [0; 4];
        for byte in &mut raw {
            *byte = self.byte()?.ok_or(TRUNCATED)?;
        }
        Ok(u32::from_le_bytes(raw))
    }

    // First word of a record, `None` at the end.
    pub(super) fn record(&mut self) -> Decoded<Option<u32>> {
        if self.peek()?.is_empty() {
            return Ok(None);
        }
        self.u32().map(Some)
    }
}
