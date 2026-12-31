// The compressed items of an installer.

use super::super::listing::{le32, le32_size, slice};
use super::front::Generation;
use super::{Decoded, Why};
use crate::compat::{Box, Vec};
use crate::error::Error;
use crate::formats::common::bzip2::NsisBunzip;
use crate::formats::common::inflate::{NsisInflater, StoredLength};
use crate::formats::common::lzma::{LzmaStream, lzma_parse_props};
use crate::limits::OutputBudget;

const COMPRESSED: usize = 1 << 31;
const MAX_DICTIONARY: u32 = 1 << 30;
// History that deflate can refer to.
const WINDOW: usize = 32 * 1024;
// Used output that is worth moving the rest for.
const TRIM: usize = 1 << 20;
// Offsets that are kept; far more than an installer has files.
const MAX_ITEMS: usize = 1 << 20;
// The largest bzip2 block; undoing it is work even if nothing comes out.
const BZIP2_BLOCK: usize = 900_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Method {
    Zlib,
    Deflate,
    // Whether blocks have the bit for randomised ones.
    Bzip2 { random_bit: bool },
    Lzma,
}

impl Method {
    pub(super) const fn name(self) -> &'static str {
        match self {
            Self::Zlib | Self::Deflate => "deflate",
            Self::Bzip2 { .. } => "bzip2",
            Self::Lzma => "lzma",
        }
    }

    // Methods to try, in this order, for a stream that starts with `head`.
    pub(super) fn candidates(
        generation: Generation,
        head: &[u8],
    ) -> impl Iterator<Item = Self> + use<> {
        let old = generation != Generation::C;
        let bzip2 = !old && head.first() == Some(&0x31);
        let lzma = !old
            && head.get(5) == Some(&0)
            && lzma_parse_props(head).is_ok_and(|(_, size)| size <= MAX_DICTIONARY);
        [
            old.then_some(Self::Zlib),
            bzip2.then_some(Self::Bzip2 { random_bit: false }),
            bzip2.then_some(Self::Bzip2 { random_bit: true }),
            lzma.then_some(Self::Lzma),
            (!old).then_some(Self::Deflate),
        ]
        .into_iter()
        .flatten()
    }
}

fn why(error: &Error) -> Why {
    let message = error.message().unwrap_or_default();
    if message.ends_with("size limit") {
        Why::OverBudget
    } else if message.contains("cannot allocate") {
        Why::NoMemory
    } else if message.contains("unexpected end") {
        Why::Truncated
    } else {
        Why::Damaged
    }
}

fn inflate_all(stream: &mut NsisInflater<'_>, limit: usize, out: &mut Vec<u8>) -> Decoded<()> {
    while stream.next(out, limit).map_err(|e| why(&e))? {}
    Ok(())
}

fn charge_up_to(budget: &mut OutputBudget, bytes: usize) {
    let left = usize::try_from(budget.remaining()).unwrap_or(usize::MAX);
    // Cannot fail.
    let _ = budget.charge(bytes.min(left), "");
}

// Decodes a whole compressed item of at most `limit` bytes. Failures are
// charged for as well, and one for want of budget takes the rest of it: else
// many small items could each cost as much as the budget allows for one.
pub(super) fn decompress(
    method: Method,
    input: &[u8],
    limit: usize,
    budget: &mut OutputBudget,
) -> Decoded<Vec<u8>> {
    if budget.remaining() == 0 {
        return Err(Why::OverBudget);
    }
    let mut out = Vec::new();
    let result = decompress_to(method, input, limit, budget, &mut out);
    let cost = match result {
        Err(Why::OverBudget) if budget.remaining() <= limit as u64 => usize::MAX,
        Err(_) if matches!(method, Method::Bzip2 { .. }) => out.len().max(BZIP2_BLOCK),
        _ => out.len(),
    };
    charge_up_to(budget, cost);
    result.map(|()| out)
}

// Leaves it to the caller to charge for what is in `out` in the end.
fn decompress_to(
    method: Method,
    input: &[u8],
    limit: usize,
    budget: &mut OutputBudget,
    out: &mut Vec<u8>,
) -> Decoded<()> {
    let left = usize::try_from(budget.remaining()).unwrap_or(usize::MAX);
    let limit = limit.min(left);
    match method {
        Method::Zlib => {
            let (&[kind, flags], body) = input.split_first_chunk::<2>().ok_or(Why::Truncated)?;
            let check = u16::from_be_bytes([kind, flags]);
            if kind & 15 != 8 || check % 31 != 0 || flags & 0x20 != 0 {
                return Err(Why::Damaged);
            }
            inflate_all(
                &mut NsisInflater::new(body, StoredLength::Checked),
                limit,
                out,
            )
        }
        Method::Deflate => {
            let mut stream = NsisInflater::new(input, StoredLength::Unknown);
            let result = inflate_all(&mut stream, limit, out);
            // Data can look like the complement of a length.
            let misread = matches!(result, Err(Why::Damaged | Why::Truncated))
                && stream.stored() == StoredLength::Checked;
            if !misread {
                return result;
            }
            charge_up_to(budget, out.len());
            let limit = limit.min(left - out.len());
            out.clear();
            let mut stream = NsisInflater::new(input, StoredLength::Short);
            inflate_all(&mut stream, limit, out)?;
            // Without checksums only this tells a wrong guess.
            if stream.consumed() != input.len() {
                return Err(Why::Damaged);
            }
            Ok(())
        }
        Method::Bzip2 { random_bit } => {
            let mut stream = NsisBunzip::new(input, random_bit);
            while stream.next(out, limit).map_err(|e| why(&e))? {}
            Ok(())
        }
        Method::Lzma => {
            let (mut stream, mut input) = lzma_stream(input)?;
            while !stream.ended() {
                let used = stream.next(input, true, out).map_err(|e| why(&e))?;
                input = &input[used..];
                if out.len() > limit {
                    return Err(Why::OverBudget);
                }
            }
            Ok(())
        }
    }
}

fn lzma_stream(input: &[u8]) -> Decoded<(LzmaStream, &[u8])> {
    let (props, dictionary) = lzma_parse_props(input).map_err(|e| why(&e))?;
    if dictionary > MAX_DICTIONARY {
        return Err(Why::Damaged);
    }
    let stream = LzmaStream::new(props, u64::from(dictionary), None).map_err(|e| why(&e))?;
    Ok((stream, &input[5..]))
}

// The offsets of the items in a data area.
#[derive(Debug, Default)]
pub(super) struct Chain {
    starts: Vec<usize>,
    // Where the walk stopped, and whether it could not go on there.
    stop: usize,
    broken: bool,
}

impl Chain {
    pub(super) fn len(&self) -> usize {
        self.starts.len()
    }

    pub(super) const fn is_broken(&self) -> bool {
        self.broken
    }

    pub(super) const fn stop(&self) -> usize {
        self.stop
    }

    pub(super) fn starts(&self) -> &[usize] {
        &self.starts
    }

    pub(super) fn position(&self, offset: usize) -> Option<usize> {
        self.starts.binary_search(&offset).ok()
    }

    // Whether `offset` may be that of an item lost with the end of the file.
    pub(super) const fn may_hold(&self, offset: usize) -> bool {
        self.broken && offset >= self.stop
    }

    fn push(&mut self, start: usize) -> bool {
        let room = self.starts.len() < MAX_ITEMS && self.starts.try_reserve(1).is_ok();
        if room {
            self.starts.push(start);
        }
        room
    }

    // Walks the items of `area` from `from` on.
    pub(super) fn walk(&mut self, area: &[u8], from: usize) {
        self.stop = from;
        self.broken = false;
        while self.stop < area.len() {
            let end = le32_size(area, self.stop)
                .and_then(|prefix| (self.stop + 4).checked_add(prefix & !COMPRESSED))
                .filter(|&end| end <= area.len());
            match end {
                Some(end) if self.push(self.stop) => self.stop = end,
                _ => {
                    self.broken = true;
                    return;
                }
            }
        }
    }
}

// Items that are compressed one by one, or stored.
pub(super) struct Separate<'a> {
    area: &'a [u8],
    method: Option<Method>,
    // The compressed item read last, by its offset.
    last: Option<(usize, Decoded<Vec<u8>>)>,
}

impl<'a> Separate<'a> {
    pub(super) const fn new(area: &'a [u8], method: Option<Method>) -> Self {
        Self {
            area,
            method,
            last: None,
        }
    }

    pub(super) fn load(
        &mut self,
        offset: usize,
        budget: &mut OutputBudget,
    ) -> Decoded<(&[u8], usize, &'static str)> {
        let prefix = le32_size(self.area, offset).ok_or(Why::Truncated)?;
        let len = prefix & !COMPRESSED;
        let stored = slice(self.area, offset + 4, len).ok_or(Why::Truncated)?;
        let next = offset + 4 + len;
        if prefix & COMPRESSED == 0 {
            return Ok((stored, next, "stored"));
        }
        let method = self.method.ok_or(Why::Unsupported)?;
        if self.last.as_ref().is_none_or(|(last, _)| *last != offset) {
            self.last = None;
            let data = decompress(method, stored, usize::MAX, budget);
            self.last = Some((offset, data));
        }
        match &self.last {
            Some((_, Ok(data))) => Ok((data, next, method.name())),
            Some((_, Err(why))) => Err(*why),
            None => Err(Why::NoItem),
        }
    }
}

enum Decoder<'a> {
    Deflate(NsisInflater<'a>),
    Bzip2(NsisBunzip<'a>),
    Lzma {
        stream: Box<LzmaStream>,
        input: &'a [u8],
    },
}

// The one stream of a solid installer. Items can only be read in the order
// they have in it; no more is kept than the one read last needs.
pub(super) struct Solid<'a> {
    input: &'a [u8],
    method: Method,
    decoder: Decoder<'a>,
    buffer: Vec<u8>,
    // Used bytes at the start of `buffer`.
    at: usize,
    // Output that is no longer in `buffer`, and the most there ever was.
    dropped: u64,
    most: u64,
    retried: bool,
    failed: Option<Why>,
    // Offset of the next item in the data area.
    next: usize,
    // Offset and length of the item that starts at `at`.
    current: Option<(usize, usize)>,
}

impl<'a> Solid<'a> {
    fn decoder(input: &'a [u8], method: Method, stored: StoredLength) -> Decoded<Decoder<'a>> {
        Ok(match method {
            Method::Zlib => return Err(Why::Unsupported),
            Method::Deflate => Decoder::Deflate(NsisInflater::new(input, stored)),
            Method::Bzip2 { random_bit } => Decoder::Bzip2(NsisBunzip::new(input, random_bit)),
            Method::Lzma => {
                let (stream, input) = lzma_stream(input)?;
                Decoder::Lzma {
                    stream: Box::new(stream),
                    input,
                }
            }
        })
    }

    pub(super) fn new(input: &'a [u8], method: Method) -> Decoded<Self> {
        Ok(Self {
            input,
            method,
            decoder: Self::decoder(input, method, StoredLength::Unknown)?,
            buffer: Vec::new(),
            at: 0,
            dropped: 0,
            most: 0,
            retried: false,
            failed: None,
            next: 0,
            current: None,
        })
    }

    // Decodes some more; false at the end of the stream.
    fn step(&mut self, budget: &mut OutputBudget) -> Decoded<bool> {
        let before = self.buffer.len();
        // Output that a second attempt repeats is free.
        let known = self.most.saturating_sub(self.dropped + before as u64);
        let allowance = budget.remaining().saturating_add(known);
        if allowance == 0 {
            return Err(Why::OverBudget);
        }
        let limit = before.saturating_add(usize::try_from(allowance).unwrap_or(usize::MAX));
        let more = match &mut self.decoder {
            Decoder::Deflate(stream) => stream.next(&mut self.buffer, limit),
            Decoder::Bzip2(stream) => stream.next(&mut self.buffer, limit),
            Decoder::Lzma { stream, input } => {
                stream.next(input, true, &mut self.buffer).map(|used| {
                    *input = &input[used..];
                    !stream.ended()
                })
            }
        };
        let total = self.dropped + self.buffer.len() as u64;
        let fresh = total.saturating_sub(self.most);
        self.most = self.most.max(total);
        let charged = usize::try_from(fresh)
            .ok()
            .and_then(|fresh| budget.charge(fresh, "").ok());
        let more = more.map_err(|e| why(&e))?;
        charged.ok_or(Why::OverBudget)?;
        Ok(more || self.buffer.len() > before)
    }

    // Forgets output that is used and out of reach.
    fn trim(&mut self) {
        let from = self.at.saturating_sub(WINDOW);
        if from >= TRIM.max(self.buffer.len() / 2) {
            self.buffer.drain(..from);
            self.at -= from;
            self.dropped += from as u64;
        }
    }

    // Starts anew with stored blocks that lack a complement, if the stream
    // may have been misread, and goes on where it was.
    fn restart(&mut self, budget: &mut OutputBudget) -> bool {
        let misread = match &self.decoder {
            Decoder::Deflate(stream) => stream.stored() == StoredLength::Checked,
            _ => false,
        };
        if self.retried || !misread {
            return false;
        }
        self.retried = true;
        let Ok(decoder) = Self::decoder(self.input, self.method, StoredLength::Short) else {
            return false;
        };
        let target = self.dropped + self.at as u64;
        self.decoder = decoder;
        self.buffer.clear();
        self.at = 0;
        self.dropped = 0;
        loop {
            self.at = self.buffer.len();
            let total = self.dropped + self.at as u64;
            if let Some(over) = total.checked_sub(target) {
                // Within what the last step added.
                self.at -= usize::try_from(over).unwrap_or(0);
                return true;
            }
            self.trim();
            if self.step(budget) != Ok(true) {
                return false;
            }
        }
    }

    // Makes sure that `len` unused bytes are in the buffer.
    fn fill(&mut self, len: usize, budget: &mut OutputBudget) -> Decoded<()> {
        while self.buffer.len() - self.at < len {
            if let Some(why) = self.failed {
                return Err(why);
            }
            self.trim();
            let why = match self.step(budget) {
                Ok(true) => continue,
                Ok(false) => Why::Truncated,
                Err(why) => why,
            };
            let misread = matches!(why, Why::Damaged | Why::Truncated);
            if !misread || !self.restart(budget) {
                self.failed = Some(why);
            }
        }
        Ok(())
    }

    fn skip(&mut self, mut len: usize, budget: &mut OutputBudget) -> Decoded<()> {
        loop {
            let step = len.min(self.buffer.len() - self.at);
            self.at += step;
            len -= step;
            if len == 0 {
                return Ok(());
            }
            self.fill(1, budget)?;
        }
    }

    fn word(&mut self, budget: &mut OutputBudget) -> Decoded<u32> {
        self.fill(4, budget)?;
        let word = le32(&self.buffer, self.at).ok_or(Why::Truncated)?;
        self.at += 4;
        Ok(word)
    }

    // The first `len` bytes of the output.
    pub(super) fn head(&mut self, len: usize, budget: &mut OutputBudget) -> Decoded<&[u8]> {
        self.fill(len, budget)?;
        Ok(&self.buffer[..len])
    }

    // Reads the length in front of the script header, which has to be `len`.
    fn begin(&mut self, len: usize, budget: &mut OutputBudget) -> Decoded<()> {
        if usize::try_from(self.word(budget)?) == Ok(len) {
            return Ok(());
        }
        // Its first bytes can be what a stored block was misread for.
        self.at -= 4;
        if self.restart(budget) && usize::try_from(self.word(budget)?) == Ok(len) {
            return Ok(());
        }
        Err(Why::Damaged)
    }

    // The script header, which is `len` bytes long. Comes before all items.
    pub(super) fn script(&mut self, len: usize, budget: &mut OutputBudget) -> Decoded<Vec<u8>> {
        self.begin(len, budget)?;
        self.fill(len, budget)?;
        let script = super::copy_of(&self.buffer[self.at..self.at + len])?;
        self.at += len;
        Ok(script)
    }

    pub(super) fn skip_script(&mut self, len: usize, budget: &mut OutputBudget) -> Decoded<()> {
        self.begin(len, budget)?;
        self.skip(len, budget)
    }

    // Goes to the next item and returns its offset; `None` at the end.
    fn advance(&mut self, budget: &mut OutputBudget) -> Decoded<Option<usize>> {
        if let Some((_, len)) = self.current.take() {
            self.skip(len, budget)?;
        }
        let rest = self.fill(4, budget);
        if self.buffer.len() == self.at {
            return match rest {
                Err(why) if why != Why::Truncated || !self.at_end() => Err(why),
                _ => Ok(None),
            };
        }
        rest?;
        let len = usize::try_from(self.word(budget)?).map_err(|_| Why::NoMemory)?;
        let start = self.next;
        self.next = start
            .checked_add(4)
            .and_then(|at| at.checked_add(len))
            .ok_or(Why::NoMemory)?;
        self.current = Some((start, len));
        Ok(Some(start))
    }

    // Whether the stream was finished, not cut off.
    fn at_end(&mut self) -> bool {
        match &mut self.decoder {
            Decoder::Deflate(stream) => matches!(stream.next(&mut Vec::new(), 0), Ok(false)),
            Decoder::Bzip2(stream) => matches!(stream.next(&mut Vec::new(), 0), Ok(false)),
            Decoder::Lzma { stream, .. } => stream.ended(),
        }
    }

    // Walks the rest of the stream.
    pub(super) fn chain(&mut self, budget: &mut OutputBudget) -> Chain {
        let mut chain = Chain::default();
        loop {
            match self.advance(budget) {
                Ok(Some(start)) => {
                    chain.stop = start;
                    // Only items that are there to the end count.
                    let len = self.current.take().map_or(0, |(_, len)| len);
                    if self.skip(len, budget).is_err() || !chain.push(start) {
                        chain.broken = true;
                        return chain;
                    }
                }
                Ok(None) => {
                    chain.stop = self.next;
                    return chain;
                }
                Err(_) => {
                    chain.stop = self.next;
                    chain.broken = true;
                    return chain;
                }
            }
        }
    }

    pub(super) fn load(
        &mut self,
        offset: usize,
        budget: &mut OutputBudget,
    ) -> Decoded<(&[u8], usize, &'static str)> {
        let len = self.seek(offset, budget)?;
        self.fill(len, budget)?;
        let data = &self.buffer[self.at..self.at + len];
        Ok((data, self.next, self.method.name()))
    }

    // Goes to the item at `offset` and returns its length.
    pub(super) fn seek(&mut self, offset: usize, budget: &mut OutputBudget) -> Decoded<usize> {
        loop {
            match self.current {
                Some((start, len)) if start == offset => return Ok(len),
                Some((start, _)) if start > offset => return Err(Why::NoItem),
                None if self.next > offset => return Err(Why::NoItem),
                _ => {}
            }
            if self.advance(budget)?.is_none() {
                return Err(Why::NoItem);
            }
        }
    }
}

pub(super) enum Items<'a> {
    Separate(Separate<'a>),
    Solid(Box<Solid<'a>>),
}

impl Items<'_> {
    // The item at `offset`, the offset behind it and how it was stored.
    // Offsets have to be asked for in ascending order.
    pub(super) fn load(
        &mut self,
        offset: usize,
        budget: &mut OutputBudget,
    ) -> Decoded<(&[u8], usize, &'static str)> {
        match self {
            Self::Separate(items) => items.load(offset, budget),
            Self::Solid(items) => items.load(offset, budget),
        }
    }
}
