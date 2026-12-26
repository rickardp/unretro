// The filters `dict`, `delta`, `exe` and `mm`: docs/freearc/filters.md.

use super::codec::{Decoded, MAX_FRAME, PIECE};
use super::input::{Input, TRUNCATED};
use super::parameters;
use crate::compat::{Vec, vec};

// =============================================================================
// Signed records, shared with the `lz4` link
// =============================================================================

pub(super) enum Record {
    Plain(usize),
    Coded(usize),
}

impl Record {
    pub(super) fn read(input: &mut Input<'_>) -> Decoded<Option<Self>> {
        let Some(word) = input.record()? else {
            return Ok(None);
        };
        let len = (word as i32).unsigned_abs() as usize;
        if len > i32::MAX as usize {
            return Err("has an invalid record size");
        }
        Ok(Some(if (word as i32) < 0 {
            Self::Plain(len)
        } else {
            Self::Coded(len)
        }))
    }
}

// Copies up to a piece of the `left` bytes of a plain record.
pub(super) fn copy_plain(
    input: &mut Input<'_>,
    left: &mut usize,
    out: &mut Vec<u8>,
) -> Decoded<()> {
    let len = (*left).min(PIECE);
    input.read_exact(len, out)?;
    *left -= len;
    Ok(())
}

// =============================================================================
// dict: words behind one- and two-byte codes
// =============================================================================

const BAD_DICT: &str = "has invalid dictionary data";
const DICT_SIZE: usize = 64 << 20;

pub(super) struct Dict<'a> {
    input: Input<'a>,
    limit: usize,
    plain: usize,
    block: Vec<u8>,
}

impl<'a> Dict<'a> {
    pub(super) fn new(input: Input<'a>, text: &str) -> Self {
        let size = text
            .split(':')
            .find_map(parameters::bare_size)
            .and_then(|size| usize::try_from(size).ok())
            .unwrap_or(DICT_SIZE);
        Self {
            input,
            limit: size.clamp(PIECE, MAX_FRAME),
            plain: 0,
            block: Vec::new(),
        }
    }

    pub(super) fn next(&mut self, out: &mut Vec<u8>) -> Decoded<bool> {
        if self.plain == 0 {
            match Record::read(&mut self.input)? {
                None => return Ok(false),
                Some(Record::Plain(len)) => self.plain = len,
                Some(Record::Coded(len)) => {
                    self.block.clear();
                    self.input.read_exact(len, &mut self.block)?;
                    undict(&self.block, self.limit, out)?;
                    return Ok(true);
                }
            }
        }
        copy_plain(&mut self.input, &mut self.plain, out)?;
        Ok(true)
    }
}

// The words of a block, end to end.
struct Words {
    text: Vec<u8>,
    // Start and end of a word: by code for one-byte codes, then 256 for each
    // first byte of two-byte codes.
    spans: Vec<(usize, usize)>,
}

fn split<'a>(data: &mut &'a [u8], len: usize) -> Decoded<&'a [u8]> {
    let (head, rest) = data.split_at_checked(len).ok_or(BAD_DICT)?;
    *data = rest;
    Ok(head)
}

const LITERAL: u8 = 0;
const FIRST_OF_TWO: u8 = 1;

fn undict(mut block: &[u8], limit: usize, out: &mut Vec<u8>) -> Decoded<()> {
    let data = &mut block;
    let kinds = split(data, 256)?;
    let pairs = kinds.iter().filter(|&&kind| kind == FIRST_OF_TWO).count();
    let reuse = split(data, pairs * 256)?;

    let mut words = Words {
        text: Vec::new(),
        spans: Vec::with_capacity(256 + reuse.len()),
    };
    for &kind in kinds {
        let len = if kind == FIRST_OF_TWO { 0 } else { kind };
        let start = words.text.len();
        words.text.extend_from_slice(split(data, usize::from(len))?);
        words.spans.push((start, words.text.len()));
    }
    let separator = split(data, 1)?[0];
    let mut previous = (0, 0);
    for &reused in reuse {
        let reused = usize::from(reused);
        if reused > previous.1 - previous.0 {
            return Err(BAD_DICT);
        }
        let len = data
            .iter()
            .position(|&byte| byte == separator)
            .ok_or(BAD_DICT)?;
        let start = words.text.len();
        words
            .text
            .extend_from_within(previous.0..previous.0 + reused);
        words.text.extend_from_slice(&data[..len]);
        *data = &data[len + 1..];
        previous = (start, words.text.len());
        words.spans.push(previous);
    }
    let prefix = split(data, 1)?[0];

    // Where the words of each first byte start in `spans`.
    let mut groups = [0; 256];
    let mut group = 256;
    for (start, &kind) in groups.iter_mut().zip(kinds) {
        if kind == FIRST_OF_TWO {
            *start = group;
            group += 256;
        }
    }

    let from = out.len();
    let mut text = data.iter();
    while let Some(&code) = text.next() {
        let kind = kinds[usize::from(code)];
        let literal;
        let word = if code == prefix {
            literal = [*text.next().ok_or(BAD_DICT)?];
            &literal[..]
        } else if kind == LITERAL {
            literal = [code];
            &literal[..]
        } else {
            let index = if kind == FIRST_OF_TWO {
                groups[usize::from(code)] + usize::from(*text.next().ok_or(BAD_DICT)?)
            } else {
                usize::from(code)
            };
            let (start, end) = words.spans[index];
            &words.text[start..end]
        };
        if word.len() > limit - (out.len() - from) {
            return Err(BAD_DICT);
        }
        out.extend_from_slice(word);
    }
    Ok(())
}

// =============================================================================
// delta: differences between the rows of binary tables
// =============================================================================

const BAD_DELTA: &str = "has invalid delta tables";
const MAX_WIDTH: u32 = 30;

pub(super) struct Delta<'a> {
    input: Input<'a>,
    tables: Vec<u8>,
    area: Vec<u8>,
}

impl<'a> Delta<'a> {
    pub(super) const fn new(input: Input<'a>) -> Self {
        Self {
            input,
            tables: Vec::new(),
            area: Vec::new(),
        }
    }

    pub(super) fn next(&mut self, out: &mut Vec<u8>) -> Decoded<bool> {
        let Some(size) = self.input.record()? else {
            return Ok(false);
        };
        let tables = self.input.u32()?;
        if size as usize > MAX_FRAME || tables % 4 != 0 || tables as usize > MAX_FRAME {
            return Err(BAD_DELTA);
        }
        self.tables.clear();
        self.input
            .read_exact(tables as usize * 3, &mut self.tables)?;
        let from = out.len();
        self.input.read_exact(size as usize, out)?;

        let count = tables as usize / 4;
        let field = |index: usize| {
            let at = index * 4;
            let bytes = &self.tables[at..at + 4];
            u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
        };
        let mut rest = &mut out[from..];
        for table in 0..count {
            let (skip, kind, rows) = (field(table), field(count + table), field(count * 2 + table));
            let width = kind.checked_ilog2().ok_or(BAD_DELTA)?;
            if !(1..=MAX_WIDTH).contains(&width) {
                return Err(BAD_DELTA);
            }
            let len = usize::try_from(u64::from(width) * u64::from(rows)).map_err(|_| BAD_DELTA)?;
            let (area, after) = rest
                .split_at_mut_checked(skip as usize)
                .and_then(|(_, rest)| rest.split_at_mut_checked(len))
                .ok_or(BAD_DELTA)?;
            undelta(area, width as usize, kind, &mut self.area);
            rest = after;
        }
        Ok(true)
    }
}

fn undelta(area: &mut [u8], width: usize, kind: u32, scratch: &mut Vec<u8>) {
    let fixed = |column: usize| (kind >> column) & 1 != 0;
    let fixed_columns = (0..width).filter(|&column| fixed(column)).count();
    if (1..width).contains(&fixed_columns) {
        // Stored with the fixed columns of all rows first.
        scratch.clear();
        scratch.extend_from_slice(area);
        let (first, second) = scratch.split_at(area.len() / width * fixed_columns);
        let (mut first, mut second) = (first.iter(), second.iter());
        for row in area.chunks_exact_mut(width) {
            for (column, byte) in row.iter_mut().enumerate() {
                let source = if fixed(column) {
                    &mut first
                } else {
                    &mut second
                };
                *byte = source.next().copied().unwrap_or_default();
            }
        }
    }
    for row in 1..area.len() / width {
        // Neighbouring differenced columns are one little-endian number.
        let mut carry = 0;
        for column in 0..width {
            if fixed(column) {
                carry = 0;
            } else {
                let at = row * width + column;
                let sum = u16::from(area[at]) + u16::from(area[at - width]) + carry;
                area[at] = sum as u8;
                carry = sum >> 8;
            }
        }
    }
}

// =============================================================================
// exe: x86 branch targets
// =============================================================================

// The original works through a buffer of this size, which decides where the
// unconverted tail of the stream starts.
const EXE_BUFFER: usize = 1 << 18;

pub(super) struct Exe<'a> {
    input: Input<'a>,
    buffer: Vec<u8>,
    // Output position of `buffer`, modulo 2^32.
    base: u32,
    // How far before `buffer` the last examined opcode is.
    behind: usize,
    mask: u8,
}

impl<'a> Exe<'a> {
    pub(super) const fn new(input: Input<'a>) -> Self {
        Self {
            input,
            buffer: Vec::new(),
            base: 0,
            behind: 1,
            mask: 0,
        }
    }

    pub(super) fn next(&mut self, out: &mut Vec<u8>) -> Decoded<bool> {
        let missing = EXE_BUFFER - self.buffer.len();
        let read = self.input.read(missing, &mut self.buffer);
        if self.buffer.is_empty() {
            return read.map(|_| false);
        }
        let done = if self.buffer.len() <= 5 {
            self.buffer.len()
        } else {
            self.convert()
        };
        out.extend_from_slice(&self.buffer[..done]);
        self.buffer.copy_within(done.., 0);
        self.buffer.truncate(self.buffer.len() - done);
        self.base = self.base.wrapping_add(done as u32);
        read.map(|_| true)
    }

    // Converts `buffer` and returns how much of it is finished.
    fn convert(&mut self) -> usize {
        let data = &mut self.buffer;
        let end = data.len() - 4;
        let mut at = 0;
        // Positions here are ahead by `behind`, to stay positive.
        let ahead = self.behind;
        let mut last = 0;
        while at < end {
            let Some(skip) = data[at..end].iter().position(|&byte| byte & 0xFE == 0xE8) else {
                at = end;
                break;
            };
            at += skip;
            let distance = at + ahead - last;
            last = at + ahead;
            self.mask = if distance > 3 {
                0
            } else {
                (self.mask << (distance - 1)) & 7
            };

            let top = data[at + 4];
            let nearest = match self.mask {
                0 => None,
                1 => Some(1),
                2 => Some(2),
                4 => Some(3),
                _ => Some(0),
            };
            let accepted = is_sign(top)
                && nearest.is_none_or(|back| back != 0 && !is_sign(data[at + 4 - back]));
            if !accepted {
                self.mask = ((self.mask << 1) | 1) & 7;
                at += 1;
                continue;
            }
            let next = self.base.wrapping_add(at as u32 + 5);
            let mut target = u32::from_le_bytes([data[at + 1], data[at + 2], data[at + 3], top]);
            let mut relative = target.wrapping_sub(next);
            if let Some(back) = nearest {
                let shift = 32 - 8 * back as u32;
                // Real data needs at most two rounds.
                for _ in 0..4 {
                    if !is_sign((relative >> (shift - 8)) as u8) {
                        break;
                    }
                    target = relative ^ ((1 << shift) - 1);
                    relative = target.wrapping_sub(next);
                }
            }
            data[at + 1..at + 4].copy_from_slice(&relative.to_le_bytes()[..3]);
            data[at + 4] = if (relative >> 24) & 1 == 0 { 0 } else { 0xFF };
            at += 5;
        }
        // Distances above 3 are all alike.
        self.behind = (at + ahead - last).min(8);
        at
    }
}

const fn is_sign(byte: u8) -> bool {
    matches!(byte, 0 | 0xFF)
}

// =============================================================================
// mm: differences between samples
// =============================================================================

const BAD_MM: &str = "has an invalid multimedia header";

enum MmState {
    Start,
    // Bytes to copy, then frames after this much padding.
    Head(usize, usize),
    Frames,
    Copy,
}

pub(super) struct Mm<'a> {
    input: Input<'a>,
    state: MmState,
    sample: usize,
    frame: usize,
    previous: Vec<u32>,
}

impl<'a> Mm<'a> {
    pub(super) const fn new(input: Input<'a>) -> Self {
        Self {
            input,
            state: MmState::Start,
            sample: 0,
            frame: 0,
            previous: Vec::new(),
        }
    }

    pub(super) fn next(&mut self, out: &mut Vec<u8>) -> Decoded<bool> {
        match &mut self.state {
            MmState::Start => match self.input.byte()? {
                None => return Ok(false),
                Some(0) => self.state = MmState::Copy,
                Some(1) => self.header()?,
                Some(_) => return Err(BAD_MM),
            },
            MmState::Head(left, _) if *left > 0 => copy_plain(&mut self.input, left, out)?,
            MmState::Head(_, padding) => {
                let padding = *padding;
                self.pad(padding)?;
                self.state = MmState::Frames;
            }
            MmState::Frames => {
                let whole = PIECE - PIECE % self.frame;
                let read = self.input.read(whole, out);
                if self.sample <= 4 {
                    self.restore(out);
                }
                return read.map(|len| len != 0);
            }
            MmState::Copy => return Ok(self.input.read(PIECE, out)? != 0),
        }
        Ok(true)
    }

    fn header(&mut self) -> Decoded<()> {
        let channels = usize::from(self.input.byte()?.ok_or(TRUNCATED)?);
        let bits = self.input.byte()?.ok_or(TRUNCATED)?;
        let head = self.input.u32()? as usize;
        if channels == 0 || bits == 0 {
            return Err(BAD_MM);
        }
        self.sample = usize::from(bits).div_ceil(8);
        self.frame = channels * self.sample;
        self.previous = vec![0; channels];
        let over = (7 + head % self.frame) % self.frame;
        self.state = MmState::Head(head, (self.frame - over) % self.frame);
        Ok(())
    }

    // The padding lies over the first of the previous samples.
    fn pad(&mut self, len: usize) -> Decoded<()> {
        let mut padding = Vec::new();
        self.input.read(len, &mut padding)?;
        let step = if self.sample == 3 { 4 } else { self.sample };
        if step <= 4 {
            for (sample, bytes) in self.previous.iter_mut().zip(padding.chunks(step)) {
                *sample = little_endian(bytes);
            }
        }
        Ok(())
    }

    fn restore(&mut self, data: &mut [u8]) {
        for frame in data.chunks_exact_mut(self.frame) {
            for (bytes, previous) in frame.chunks_exact_mut(self.sample).zip(&mut self.previous) {
                *previous = little_endian(bytes).wrapping_add(*previous);
                bytes.copy_from_slice(&previous.to_le_bytes()[..bytes.len()]);
            }
        }
    }
}

// The value of at most 4 bytes.
fn little_endian(bytes: &[u8]) -> u32 {
    bytes
        .iter()
        .rev()
        .fold(0, |value, &byte| (value << 8) | u32::from(byte))
}
