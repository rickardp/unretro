// Pull streams, of which the coders of a folder are chained.

use core::ops::Range;

use crate::compat::{Arc, Box, Vec};
use crate::error::{Error, Result};
use crate::formats::common::bzip2::{BunzipStream, MAX_BLOCK_INPUT};
use crate::formats::common::input::Locked;
use crate::formats::common::lzma::{Lzma2Stream, LzmaStream, MAX_CHUNK_INPUT};
use crate::formats::common::zstd::stream::{MAX_STEP_INPUT, ZstdStream};

// Largest piece that a stream should hand out.
pub(super) const PIECE: usize = 1 << 20;

pub(super) const NO_MEMORY: &str = "needs more memory than is available";
pub(super) const TRUNCATED: &str = "has truncated compressed data";
pub(super) const TOO_MUCH_WORK: &str = "exceeds the output budget of the archive";

// A block, chunk or frame, in bytes of output. Most are far larger, but tiny
// ones may need tables of the same size.
pub(super) const BLOCK: u64 = 2048;

// Work that does not show in the output and is still allowed, in bytes of
// output. The coders of all folders that it is for share it.
#[derive(Clone)]
pub(super) struct Meter(Arc<Locked<u64>>);

impl Meter {
    pub(super) fn new(allowed: u64) -> Self {
        Self(Arc::new(Locked::new(allowed)))
    }

    #[cfg(feature = "common")]
    pub(super) fn left(&self) -> u64 {
        self.0.with(|left| *left)
    }

    // Takes nothing if it does not suffice.
    pub(super) fn try_take(&self, cost: u64) -> bool {
        self.0.with(|left| match left.checked_sub(cost) {
            Some(rest) => {
                *left = rest;
                true
            }
            None => false,
        })
    }

    // For work that was done: if it was too much, nothing more is allowed.
    pub(super) fn charge(&self, cost: u64) -> Result<()> {
        if self.try_take(cost) {
            return Ok(());
        }
        self.0.with(|left| *left = 0);
        Err(Error::decompression(TOO_MUCH_WORK))
    }
}

pub(super) trait Stream: Send {
    // Replaces the contents of `out` with the next piece, which is not empty;
    // false at the end. On failure `out` has what could still be decoded.
    fn next(&mut self, out: &mut Vec<u8>) -> Result<bool>;
}

pub(super) type Boxed<'a> = Box<dyn Stream + 'a>;

pub(super) fn append(out: &mut Vec<u8>, data: &[u8]) -> Result<()> {
    out.try_reserve(data.len())
        .map_err(|_| Error::decompression(NO_MEMORY))?;
    out.extend_from_slice(data);
    Ok(())
}

// The bytes of the archive. Streams hold on to them, so that they can be kept
// together.
#[derive(Clone)]
pub(super) struct Shared<'a>(Arc<dyn AsRef<[u8]> + Send + Sync + 'a>);

impl<'a> Shared<'a> {
    pub(super) fn new(data: impl AsRef<[u8]> + Send + Sync + 'a) -> Self {
        Self(Arc::new(data))
    }

    pub(super) fn bytes(&self) -> &[u8] {
        (*self.0).as_ref()
    }
}

impl AsRef<[u8]> for Shared<'_> {
    fn as_ref(&self) -> &[u8] {
        self.bytes()
    }
}

// Part of the archive; `range` must lie within it.
pub(super) struct Slice<'a> {
    pub(super) data: Shared<'a>,
    pub(super) range: Range<usize>,
}

impl Slice<'_> {
    pub(super) fn bytes(&self) -> &[u8] {
        &self.data.bytes()[self.range.clone()]
    }
}

impl Stream for Slice<'_> {
    fn next(&mut self, out: &mut Vec<u8>) -> Result<bool> {
        out.clear();
        let len = self.range.len().min(PIECE);
        append(out, &self.bytes()[..len])?;
        self.range.start += len;
        Ok(len > 0)
    }
}

// What a coder reads.
pub(super) enum Source<'a> {
    Slice(Slice<'a>),
    Stream(Boxed<'a>),
}

impl<'a> Source<'a> {
    pub(super) fn boxed(self) -> Boxed<'a> {
        match self {
            Self::Slice(slice) => Box::new(slice),
            Self::Stream(stream) => stream,
        }
    }
}

// Gives a decoder as much input at a time as it asks for.
pub(super) struct Input<'a> {
    source: Source<'a>,
    piece: Vec<u8>,
    // Pieces on their way to the decoder, and how much of them is used.
    buffer: Vec<u8>,
    used: usize,
    ended: bool,
    failed: Option<Error>,
}

impl<'a> Input<'a> {
    pub(super) const fn new(source: Source<'a>) -> Self {
        Self {
            source,
            piece: Vec::new(),
            buffer: Vec::new(),
            used: 0,
            ended: false,
            failed: None,
        }
    }

    // The unread bytes and whether they are all that is left. If not, they are
    // at least `want`, unless what they come from has failed.
    pub(super) fn fill(&mut self, want: usize) -> (&[u8], bool) {
        let stream = match &mut self.source {
            Source::Slice(slice) => return (slice.bytes(), true),
            Source::Stream(stream) => stream,
        };
        while !self.ended && self.failed.is_none() && self.buffer.len() - self.used < want {
            if self.used >= self.buffer.len() / 2 {
                self.buffer.copy_within(self.used.., 0);
                self.buffer.truncate(self.buffer.len() - self.used);
                self.used = 0;
            }
            let result = stream.next(&mut self.piece);
            let result = append(&mut self.buffer, &self.piece).and(result);
            match result {
                Ok(more) => self.ended = !more,
                Err(error) => self.failed = Some(error),
            }
        }
        (&self.buffer[self.used..], self.ended)
    }

    // Moves past `len` bytes of what `fill` returned.
    pub(super) fn skip(&mut self, len: usize) {
        match &mut self.source {
            Source::Slice(slice) => slice.range.start += len,
            Source::Stream(_) => self.used += len,
        }
    }

    // Why there are not enough bytes.
    pub(super) fn failure(&mut self) -> Error {
        self.failed
            .take()
            .unwrap_or_else(|| Error::decompression(TRUNCATED))
    }
}

// A decoder that takes its input in pieces.
pub(super) trait Decoder: Send {
    // Input without which it may not get any further.
    const WANT: usize;

    // Appends to `out` and returns the bytes of `input` that were used. Goes
    // through one block at most.
    fn decode(&mut self, input: &[u8], last: bool, out: &mut Vec<u8>) -> Result<usize>;
    fn ended(&self) -> bool;
}

impl Decoder for LzmaStream {
    const WANT: usize = 64 * 1024;

    fn decode(&mut self, input: &[u8], last: bool, out: &mut Vec<u8>) -> Result<usize> {
        self.next(input, last, out)
    }

    fn ended(&self) -> bool {
        self.ended()
    }
}

impl Decoder for Lzma2Stream {
    const WANT: usize = MAX_CHUNK_INPUT;

    fn decode(&mut self, input: &[u8], _last: bool, out: &mut Vec<u8>) -> Result<usize> {
        self.next(input, out)
    }

    fn ended(&self) -> bool {
        self.ended()
    }
}

impl Decoder for BunzipStream {
    const WANT: usize = MAX_BLOCK_INPUT;

    fn decode(&mut self, input: &[u8], _last: bool, out: &mut Vec<u8>) -> Result<usize> {
        self.next(input, out)
    }

    fn ended(&self) -> bool {
        self.ended()
    }
}

impl Decoder for ZstdStream {
    const WANT: usize = MAX_STEP_INPUT;

    fn decode(&mut self, input: &[u8], last: bool, out: &mut Vec<u8>) -> Result<usize> {
        self.next(input, last, out)
    }

    fn ended(&self) -> bool {
        self.ended()
    }
}

pub(super) struct Decoding<'a, D> {
    input: Input<'a>,
    decoder: D,
    meter: Meter,
}

impl<'a, D: Decoder> Decoding<'a, D> {
    pub(super) const fn new(source: Source<'a>, decoder: D, meter: Meter) -> Self {
        Self {
            input: Input::new(source),
            decoder,
            meter,
        }
    }
}

impl<D: Decoder> Stream for Decoding<'_, D> {
    fn next(&mut self, out: &mut Vec<u8>) -> Result<bool> {
        out.clear();
        while !self.decoder.ended() {
            self.meter.charge(BLOCK)?;
            let (input, last) = self.input.fill(D::WANT);
            // Short of input for a reason that says more than its end.
            let failed = !last && input.len() < D::WANT;
            let result = self.decoder.decode(input, last, out);
            match result {
                Ok(used) => {
                    self.input.skip(used);
                    if !out.is_empty() {
                        return Ok(true);
                    }
                    if used == 0 && !self.decoder.ended() {
                        return Err(self.input.failure());
                    }
                }
                Err(_) if failed => return Err(self.input.failure()),
                Err(error) => return Err(error),
            }
        }
        Ok(false)
    }
}

// Cuts a coder's output at its declared size, which it must reach.
pub(super) struct Sized<'a> {
    stream: Boxed<'a>,
    left: u64,
}

impl<'a> Sized<'a> {
    pub(super) const fn new(stream: Boxed<'a>, size: u64) -> Self {
        Self { stream, left: size }
    }
}

impl Stream for Sized<'_> {
    fn next(&mut self, out: &mut Vec<u8>) -> Result<bool> {
        out.clear();
        if self.left == 0 {
            return Ok(false);
        }
        let result = self.stream.next(out);
        if out.len() as u64 > self.left {
            out.truncate(self.left as usize);
        }
        self.left -= out.len() as u64;
        match result {
            // What comes after a failure is of no interest at the end.
            Err(_) if self.left == 0 => Ok(true),
            Ok(false) => Err(Error::decompression(TRUNCATED)),
            result => result,
        }
    }
}
