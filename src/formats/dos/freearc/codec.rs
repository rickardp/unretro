// Decoders for the compression methods of data and control blocks, chained as
// pull streams so that a solid block never has to be in memory as a whole.

use super::dispack::Dispack;
use super::filters::{Delta, Dict, Exe, Mm, Record, copy_plain};
use super::grzip::Grzip;
use super::input::{Input, TRUNCATED};
use super::lzp::Lzp;
use super::parameters;
use super::ppmd::Ppmd;
use super::tornado::Tornado;
use super::tta::Tta;
use super::work::Work;
use crate::compat::{Box, String, ToString, Vec};
use crate::formats::common::lzma::{LzmaProps, LzmaStream, MAX_SYMBOL_INPUT};
use crate::limits::max_decompressed_size;

pub(super) type Decoded<T> = core::result::Result<T, &'static str>;

pub(super) const UNSUPPORTED: &str = "uses an unsupported compression method";
pub(super) const ENCRYPTED: &str = "is encrypted";
pub(super) const NO_DATA: &str = "is not stored in the archive";

const BAD_FRAME: &str = "has an invalid 4x4 frame";
const BAD_LZMA: &str = "has invalid LZMA data";
const BAD_LZ4: &str = "has invalid LZ4 data";
const BAD_CHUNK: &str = "has an invalid REP chunk";
pub(super) const NO_MEMORY: &str = "needs more memory than is available";
pub(super) const NO_BUDGET: &str = "exceeds the output budget of the archive";

// Largest piece the stored and REP stages hand out at a time.
pub(super) const PIECE: usize = 1 << 20;
// Largest LZ4 or dictionary block, delta record and REP chunk accepted; each
// is held in memory.
pub(super) const MAX_FRAME: usize = 1 << 28;
const MAX_METHOD_LEN: usize = 2048;

// Every link may hold a window or model of its own.
const MAX_LINKS: usize = 8;

const STORED_FRAME: u32 = u32::MAX;
const LZ4_VERSION: u8 = 1;
const MIN_MATCH: usize = 4;

pub(super) enum Stream<'a> {
    Stored(&'a [u8]),
    // Data and how much of it has been handed out.
    Owned(Vec<u8>, usize),
    // What an input has left.
    Rest(Box<Input<'a>>),
    Lzma(Box<Lzma<'a>>),
    Frames(Box<Frames<'a>>),
    Lz4(Box<Lz4<'a>>),
    Dict(Box<Dict<'a>>),
    Delta(Box<Delta<'a>>),
    Exe(Box<Exe<'a>>),
    Mm(Box<Mm<'a>>),
    Dispack(Box<Dispack<'a>>),
    Rep(Box<Rep<'a>>),
    Ppmd(Box<Ppmd<'a>>),
    Tornado(Box<Tornado<'a>>),
    Grzip(Box<Grzip<'a>>),
    Lzp(Box<Lzp<'a>>),
    Tta(Box<Tta<'a>>),
}

// Opens `packed`, compressed with `method`, which decodes to `size` bytes.
// `work` pays for everything but the result.
//
// A method is a chain in the order the compressor applied it; each link is a
// name and `:`-separated parameters.
pub(super) fn open<'a>(
    method: &str,
    packed: &'a [u8],
    size: u64,
    work: &'a Work,
) -> Decoded<Stream<'a>> {
    if method.len() > MAX_METHOD_LEN || links(method).count() > MAX_LINKS {
        return Err(UNSUPPORTED);
    }
    // Before any decoder runs, so that the reason does not depend on the data.
    match obstacle(method) {
        Some((_, Obstacle::Encrypted)) => return Err(ENCRYPTED),
        Some((_, Obstacle::NoData)) => return Err(NO_DATA),
        _ => {}
    }
    let mut stream = Stream::Stored(packed);
    let mut links = links(method).rev().peekable();
    while let Some(link) = links.next() {
        let last = links.peek().is_none();
        stream = transform(link, stream, last.then_some(size), work)?;
    }
    Ok(stream)
}

// Why the data behind a method cannot be had.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Obstacle {
    Encrypted,
    NoData,
    // An external program or plug-in, or a broken method string.
    Unknown,
}

// FreeArc 0.24 joined links with commas.
fn links(method: &str) -> impl DoubleEndedIterator<Item = &str> {
    method.split(['+', ','])
}

fn name(link: &str) -> &str {
    link.split(':').next().unwrap_or_default()
}

// The link inside a `4x4` with these parameters. The parameters of `4x4`
// itself have a digit among their first two characters.
fn inner_link(mut text: &str) -> &str {
    while name(text) != "4x4"
        && !text.is_empty()
        && (text.starts_with(':') || text.bytes().take(2).any(|byte| byte.is_ascii_digit()))
    {
        text = text.split_once(':').map_or("", |(_, rest)| rest);
    }
    text
}

// The first link to undo that has no decoder.
pub(super) fn obstacle(method: &str) -> Option<(&str, Obstacle)> {
    links(method).rev().find_map(|link| {
        let link = match link.split_once(':') {
            Some(("4x4", parameters)) => match inner_link(parameters) {
                "" => return None,
                inner => inner,
            },
            _ => link,
        };
        let name = name(link);
        let obstacle = match name {
            "fake" | "crc" => Obstacle::NoData,
            "storing" | "copy" | "lzma" | "rep" | "4x4" | "lz4" | "lz4b" | "dict" | "delta"
            | "exe" | "bcj" | "mm" | "dispack" | "dispack070" | "ppmd" | "tor" | "grzip"
            | "lzp" | "tta" => return None,
            _ if matches!(
                name.split(['-', '/']).next(),
                Some("aes" | "blowfish" | "serpent" | "twofish")
            ) =>
            {
                Obstacle::Encrypted
            }
            _ => Obstacle::Unknown,
        };
        Some((link, obstacle))
    })
}

// Puts the codec of `link` behind `stream`.
// `size` is the size of the result, if known.
fn transform<'a>(
    link: &str,
    stream: Stream<'a>,
    size: Option<u64>,
    work: &'a Work,
) -> Decoded<Stream<'a>> {
    let (name, parameters) = link.split_once(':').unwrap_or((link, ""));
    if matches!(name, "storing" | "copy") {
        return Ok(stream);
    }
    work.setup()?;
    let mut input = Input::new(stream, work);
    Ok(match name {
        "lzma" => Stream::Lzma(Box::new(Lzma::new(input, parameters, size)?)),
        "rep" => Stream::Rep(Box::new(Rep::new(input))),
        "4x4" => Stream::Frames(Box::new(Frames::new(input, parameters)?)),
        "lz4" | "lz4b" => Stream::Lz4(Box::new(Lz4::new(input, parameters))),
        "dict" => Stream::Dict(Box::new(Dict::new(input, parameters))),
        "delta" => Stream::Delta(Box::new(Delta::new(input))),
        "exe" | "bcj" => Stream::Exe(Box::new(Exe::new(input))),
        "mm" => Stream::Mm(Box::new(Mm::new(input))),
        "dispack" | "dispack070" => Stream::Dispack(Box::new(Dispack::new(input, parameters))),
        "ppmd" => Stream::Ppmd(Box::new(Ppmd::new(input, parameters)?)),
        "tor" => Stream::Tornado(Box::new(Tornado::new(input, parameters)?)),
        "grzip" => Stream::Grzip(Box::new(Grzip::new(input, parameters)?)),
        "lzp" => Stream::Lzp(Box::new(Lzp::new(input, parameters)?)),
        "tta" => Stream::Tta(Box::new(Tta::new(input, parameters)?)),
        // External programs' data follows a byte that is 0 if the program
        // did not run and the data is stored.
        _ if input.byte()? == Some(0) => Stream::Rest(Box::new(input)),
        _ => return Err(UNSUPPORTED),
    })
}

impl Stream<'_> {
    // Replaces `out` with the next bytes, at least one; `false` at the end.
    // On failure `out` has what could still be decoded.
    pub(super) fn next(&mut self, out: &mut Vec<u8>) -> Decoded<bool> {
        out.clear();
        match self {
            Self::Stored(data) => {
                let (piece, rest) = data.split_at(data.len().min(PIECE));
                out.extend_from_slice(piece);
                *data = rest;
            }
            Self::Owned(data, used) => {
                let rest = &data[*used..];
                let piece = &rest[..rest.len().min(PIECE)];
                out.extend_from_slice(piece);
                *used += piece.len();
            }
            Self::Rest(input) => {
                input.read(PIECE, out)?;
            }
            Self::Lzma(lzma) => while out.is_empty() && lzma.next(out)? {},
            Self::Frames(frames) => while out.is_empty() && frames.next(out)? {},
            Self::Lz4(lz4) => while out.is_empty() && lz4.next(out)? {},
            Self::Dict(dict) => while out.is_empty() && dict.next(out)? {},
            Self::Delta(delta) => while out.is_empty() && delta.next(out)? {},
            Self::Exe(exe) => while out.is_empty() && exe.next(out)? {},
            Self::Mm(mm) => while out.is_empty() && mm.next(out)? {},
            Self::Dispack(dispack) => while out.is_empty() && dispack.next(out)? {},
            Self::Rep(rep) => while out.is_empty() && rep.next(out)? {},
            Self::Ppmd(ppmd) => while out.is_empty() && ppmd.next(out)? {},
            Self::Tornado(tornado) => while out.is_empty() && tornado.next(out)? {},
            Self::Grzip(grzip) => while out.is_empty() && grzip.next(out)? {},
            Self::Lzp(lzp) => while out.is_empty() && lzp.next(out)? {},
            Self::Tta(tta) => while out.is_empty() && tta.next(out)? {},
        }
        Ok(!out.is_empty())
    }
}

fn split<'a>(data: &mut &'a [u8], len: usize) -> Decoded<&'a [u8]> {
    let (head, rest) = data.split_at_checked(len).ok_or(TRUNCATED)?;
    *data = rest;
    Ok(head)
}

// =============================================================================
// lzma
// =============================================================================

const LZMA_DICT: u64 = 64 << 20;

pub(super) struct Lzma<'a> {
    input: Input<'a>,
    decoder: LzmaStream,
    // Input on its way to the decoder, and how much of it is used.
    buffer: Vec<u8>,
    used: usize,
    // Whether `buffer` ends where the input does.
    last: bool,
    ended: bool,
}

impl<'a> Lzma<'a> {
    fn new(input: Input<'a>, text: &str, size: Option<u64>) -> Decoded<Self> {
        let mut props = LzmaProps {
            lc: 3,
            lp: 0,
            pb: 2,
        };
        let mut dict = LZMA_DICT;
        for parameter in text.split(':') {
            let value = |prefix: &str| {
                parameter
                    .strip_prefix(prefix)
                    .filter(|value| value.starts_with(|c: char| c == '=' || c.is_ascii_digit()))
            };
            for (prefix, field) in [
                ("lc", &mut props.lc),
                ("lp", &mut props.lp),
                ("pb", &mut props.pb),
            ] {
                if let Some(value) = value(prefix) {
                    *field = parameters::integer(value)
                        .and_then(|value| u8::try_from(value).ok())
                        .ok_or(BAD_LZMA)?;
                }
            }
            if let Some(size) = parameters::bare_size(parameter) {
                dict = size;
            } else if let Some(value) = value("d") {
                dict = parameters::size(value).ok_or(BAD_LZMA)?;
            }
        }
        // No more than the output is worth keeping.
        let dict = size.map_or(dict, |size| dict.min(size));
        if dict > max_decompressed_size() as u64 {
            return Err(NO_MEMORY);
        }
        Ok(Self {
            input,
            decoder: LzmaStream::new(props, dict, size).map_err(|_| BAD_LZMA)?,
            buffer: Vec::new(),
            used: 0,
            last: false,
            ended: false,
        })
    }

    fn next(&mut self, out: &mut Vec<u8>) -> Decoded<bool> {
        if self.ended {
            return Ok(false);
        }
        while !self.last && self.buffer.len() - self.used <= MAX_SYMBOL_INPUT {
            self.buffer.copy_within(self.used.., 0);
            self.buffer.truncate(self.buffer.len() - self.used);
            self.used = 0;
            let piece = self.input.peek()?;
            let len = piece.len();
            self.last = len == 0;
            if self.last && self.buffer.is_empty() && !self.decoder.started() {
                self.ended = true;
                return Ok(false);
            }
            self.buffer.extend_from_slice(piece);
            self.input.skip(len);
        }
        let used = self
            .decoder
            .next(&self.buffer[self.used..], self.last, out)
            .map_err(|_| BAD_LZMA)?;
        self.used += used;
        if self.decoder.ended() {
            self.ended = true;
            // Without a marker the end is only known by the size.
            if self.used < self.buffer.len() || !self.input.peek()?.is_empty() {
                return Err(BAD_LZMA);
            }
        }
        Ok(true)
    }
}

// =============================================================================
// 4x4: independently compressed frames
// =============================================================================

pub(super) struct Frames<'a> {
    input: Input<'a>,
    // The link that every frame goes through, or `None` for LZ4 blocks.
    link: Option<String>,
    started: bool,
    // The frame being decoded and the output it still has to give.
    frame: Option<Box<Stream<'a>>>,
    left: u64,
    body: Vec<u8>,
    swapped: bool,
}

impl<'a> Frames<'a> {
    fn new(input: Input<'a>, text: &str) -> Decoded<Self> {
        let inner = inner_link(text);
        let link = match name(inner) {
            "4x4" => return Err(BAD_FRAME),
            "" => Some("tor:3:1mb".to_string()),
            "lz4" | "lz4b" => None,
            _ => Some(inner.to_string()),
        };
        Ok(Self {
            input,
            link,
            started: false,
            frame: None,
            left: 0,
            body: Vec::new(),
            swapped: false,
        })
    }

    fn next(&mut self, out: &mut Vec<u8>) -> Decoded<bool> {
        if let Some(frame) = &mut self.frame {
            let more = frame.next(out)?;
            self.left = self.left.checked_sub(out.len() as u64).ok_or(BAD_FRAME)?;
            if !more {
                self.frame = None;
                if self.left != 0 {
                    return Err(BAD_FRAME);
                }
            }
            return Ok(true);
        }
        if !self.started {
            match self.input.record()? {
                None => return Ok(false),
                Some(0) => self.started = true,
                Some(_) => return Err(BAD_FRAME),
            }
        }
        let Some(original) = self.input.record()? else {
            return Ok(false);
        };
        let packed = self.input.u32()? as usize;
        self.body.clear();
        if original == STORED_FRAME {
            self.input.read_exact(packed, &mut self.body)?;
            self.left = packed as u64;
            self.frame = Some(Box::new(Stream::Owned(core::mem::take(&mut self.body), 0)));
            return Ok(true);
        }
        self.input.read_exact(packed, &mut self.body)?;
        self.left = u64::from(original);
        if let Some(link) = &self.link {
            let body = Stream::Owned(core::mem::take(&mut self.body), 0);
            let frame = transform(link, body, Some(self.left), self.input.work())?;
            self.frame = Some(Box::new(frame));
            return Ok(true);
        }
        let original = original as usize;
        let Some((&LZ4_VERSION, block)) = self.body.split_first() else {
            return Err(BAD_FRAME);
        };
        if original > MAX_FRAME {
            return Err(BAD_FRAME);
        }
        unlz4(block, original, Some(original), &mut self.swapped, out)?;
        Ok(true)
    }
}

// =============================================================================
// lz4
// =============================================================================

const LZ4_BLOCK: usize = 1 << 20;

pub(super) struct Lz4<'a> {
    input: Input<'a>,
    limit: usize,
    started: bool,
    plain: usize,
    block: Vec<u8>,
    swapped: bool,
}

impl<'a> Lz4<'a> {
    fn new(input: Input<'a>, text: &str) -> Self {
        let size = text
            .split(':')
            .find_map(|parameter| parameters::bare_size(parameter.strip_prefix('b')?))
            .and_then(|size| usize::try_from(size).ok())
            .unwrap_or(LZ4_BLOCK);
        Self {
            input,
            limit: size.clamp(LZ4_BLOCK, MAX_FRAME),
            started: false,
            plain: 0,
            block: Vec::new(),
            swapped: false,
        }
    }

    fn next(&mut self, out: &mut Vec<u8>) -> Decoded<bool> {
        if !self.started {
            match self.input.byte()? {
                None => return Ok(false),
                Some(LZ4_VERSION) => self.started = true,
                Some(_) => return Err(BAD_LZ4),
            }
        }
        if self.plain == 0 {
            match Record::read(&mut self.input)? {
                None => return Ok(false),
                Some(Record::Plain(len)) => self.plain = len,
                Some(Record::Coded(len)) => {
                    self.block.clear();
                    self.input.read_exact(len, &mut self.block)?;
                    unlz4(&self.block, self.limit, None, &mut self.swapped, out)?;
                    return Ok(true);
                }
            }
        }
        copy_plain(&mut self.input, &mut self.plain, out)?;
        Ok(true)
    }
}

// Decodes a block whose distances may be in either byte order: Linux builds
// of the compressor wrote them with the high byte first. `swapped` is the
// order to try first and then the one that worked.
fn unlz4(
    block: &[u8],
    limit: usize,
    size: Option<usize>,
    swapped: &mut bool,
    out: &mut Vec<u8>,
) -> Decoded<()> {
    for order in [*swapped, !*swapped] {
        out.clear();
        let decoded = if order {
            unlz4_block::<true>(block, limit, out)
        } else {
            unlz4_block::<false>(block, limit, out)
        };
        if decoded.is_ok() && size.is_none_or(|size| size == out.len()) {
            *swapped = order;
            return Ok(());
        }
    }
    out.clear();
    Err(BAD_LZ4)
}

// Lengths of 15 and up continue in bytes that are added until one is not 255.
fn lz4_length(block: &mut &[u8], nibble: u8) -> Decoded<usize> {
    let mut len = usize::from(nibble);
    if nibble == 15 {
        loop {
            let byte = split(block, 1)?[0];
            len += usize::from(byte);
            if byte != 255 {
                break;
            }
        }
    }
    Ok(len)
}

// Decodes one LZ4 block into the empty `out`, never past `limit` bytes.
fn unlz4_block<const SWAPPED: bool>(
    mut block: &[u8],
    limit: usize,
    out: &mut Vec<u8>,
) -> Decoded<()> {
    while let Some((&token, rest)) = block.split_first() {
        block = rest;
        let literals = lz4_length(&mut block, token >> 4)?;
        let literals = split(&mut block, literals)?;
        if literals.len() > limit - out.len() {
            return Err(BAD_LZ4);
        }
        out.extend_from_slice(literals);
        if block.is_empty() {
            break;
        }
        let distance = split(&mut block, 2)?;
        let distance = [distance[0], distance[1]];
        let distance = usize::from(if SWAPPED {
            u16::from_be_bytes(distance)
        } else {
            u16::from_le_bytes(distance)
        });
        let len = lz4_length(&mut block, token & 15)? + MIN_MATCH;
        if distance == 0 || distance > out.len() || len > limit - out.len() {
            return Err(BAD_LZ4);
        }
        let from = out.len() - distance;
        let mut left = len;
        // The source grows as it is copied, doubling a repeated pattern.
        while left > 0 {
            let run = left.min(out.len() - from);
            out.extend_from_within(from..from + run);
            left -= run;
        }
    }
    Ok(())
}

// =============================================================================
// REP: long-distance matches over a large window
// =============================================================================

pub(super) struct Rep<'a> {
    input: Input<'a>,
    // Ring of the last `size` output bytes, allocated as it fills.
    window: Vec<u8>,
    size: usize,
    total: u64,
    chunk: Vec<u8>,
    matches: usize,
    record: usize,
    // Next unread literal of `chunk`, and what is left of the current record.
    literal: usize,
    literals_left: usize,
    match_left: usize,
    distance: usize,
    ended: bool,
}

impl<'a> Rep<'a> {
    fn new(input: Input<'a>) -> Self {
        Self {
            input,
            window: Vec::new(),
            size: 0,
            total: 0,
            chunk: Vec::new(),
            matches: 0,
            record: 0,
            literal: 0,
            literals_left: 0,
            match_left: 0,
            distance: 0,
            ended: false,
        }
    }

    // Fills `chunk` with exactly `len` input bytes.
    fn fill(&mut self, len: usize) -> Decoded<()> {
        self.chunk.clear();
        self.input.read_exact(len, &mut self.chunk)
    }

    fn word(&self, index: usize) -> usize {
        let at = index * 4;
        let bytes = &self.chunk[at..at + 4];
        u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize
    }

    // A chunk is a match count N, N match lengths, N distances, N + 1 literal
    // run lengths, then the literals.
    fn load_chunk(&mut self) -> Decoded<bool> {
        self.fill(4)?;
        let len = self.word(0);
        if len == 0 {
            return Ok(false);
        }
        if !(8..=MAX_FRAME).contains(&len) {
            return Err(BAD_CHUNK);
        }
        self.fill(len)?;
        let matches = self.word(0);
        if matches > (len - 8) / 12 {
            return Err(BAD_CHUNK);
        }
        let tables = 8 + matches * 12;
        let runs = 1 + matches * 2;
        let literals: u64 = (runs..=runs + matches)
            .map(|index| self.word(index) as u64)
            .sum();
        if literals != (len - tables) as u64 {
            return Err(BAD_CHUNK);
        }
        self.matches = matches;
        self.literal = tables;
        self.start_record(0);
        Ok(true)
    }

    fn start_record(&mut self, record: usize) {
        self.record = record;
        self.literals_left = self.word(1 + self.matches * 2 + record);
        (self.match_left, self.distance) = if record < self.matches {
            (self.word(1 + record), self.word(1 + self.matches + record))
        } else {
            (0, 0)
        };
    }

    fn next(&mut self, out: &mut Vec<u8>) -> Decoded<bool> {
        if self.ended {
            return Ok(false);
        }
        if self.size == 0 {
            if self.input.peek()?.is_empty() {
                self.ended = true;
                return Ok(false);
            }
            self.fill(4)?;
            self.size = self.word(0);
            if self.size == 0 {
                return Err(BAD_CHUNK);
            }
            self.chunk.clear();
        }
        if self.chunk.is_empty() && !self.load_chunk()? {
            self.ended = true;
            if !self.input.peek()?.is_empty() {
                return Err(BAD_CHUNK);
            }
            return Ok(false);
        }
        while out.len() < PIECE {
            if self.literals_left > 0 {
                self.copy_literals(out)?;
            } else if self.match_left > 0 {
                self.copy_match(out)?;
            } else if self.record < self.matches {
                self.start_record(self.record + 1);
            } else {
                self.chunk.clear();
                break;
            }
        }
        Ok(true)
    }

    fn position(&self, back: usize) -> usize {
        ((self.total - back as u64) % self.size as u64) as usize
    }

    // Bytes that can be written at `at` in one go.
    fn room(&mut self, at: usize, wanted: usize, out: &[u8]) -> Decoded<usize> {
        let len = wanted.min(self.size - at).min(PIECE - out.len());
        if self.window.len() < self.size {
            self.window.try_reserve(len).map_err(|_| NO_MEMORY)?;
        }
        Ok(len)
    }

    fn copy_literals(&mut self, out: &mut Vec<u8>) -> Decoded<()> {
        let at = self.position(0);
        let len = self.room(at, self.literals_left, out)?;
        let literals = &self.chunk[self.literal..self.literal + len];
        if at == self.window.len() {
            self.window.extend_from_slice(literals);
        } else {
            self.window[at..at + len].copy_from_slice(literals);
        }
        out.extend_from_slice(literals);
        self.literal += len;
        self.literals_left -= len;
        self.total += len as u64;
        Ok(())
    }

    fn copy_match(&mut self, out: &mut Vec<u8>) -> Decoded<()> {
        let distance = self.distance;
        if distance == 0 || distance > self.size || distance as u64 > self.total {
            return Err(BAD_CHUNK);
        }
        let from = self.position(distance);
        let at = self.position(0);
        let wanted = self.match_left.min(distance).min(self.size - from);
        let len = self.room(at, wanted, out)?;
        if at == self.window.len() {
            self.window.extend_from_within(from..from + len);
        } else {
            self.window.copy_within(from..from + len, at);
        }
        out.extend_from_slice(&self.window[at..at + len]);
        self.match_left -= len;
        self.total += len as u64;
        // The match repeats what it has just copied, so take more at a time.
        if len == distance && distance <= self.size / 2 {
            self.distance = 2 * distance;
        }
        Ok(())
    }
}
