// The x86 code filter `dispack070`: docs/freearc/filters.md section 12.

use super::codec::{Decoded, MAX_FRAME};
use super::input::Input;
use super::parameters;
use crate::compat::Vec;

const BAD: &str = "has invalid DisPack data";

const TAG_COPY: u32 = 0xC71B_3AE1;
const TAG_CODE: u32 = 0xC71B_3AE2;
const TAGS: core::ops::RangeInclusive<u32> = 0xC71B_3AE0..=0xC71B_3AEF;

const DEFAULT_SIZE: usize = 8 << 20;
const FIRST_BASE: u32 = 1 << 30;
const STREAMS: usize = 19;

// Classes as hexadecimal digits: the low two bits are the form, the high two
// the kind of operand; `F` is invalid. By opcode, by the byte after `0F`, and
// by opcode `F6`, `F7`, `FE`, `FF` and ModRM register.
const OPCODES: &[u8; 256] = b"\
    22224C0022224C00\
    22224C0022224C00\
    22224C0022224C00\
    22224C0022224C00\
    0000000000000000\
    0000000000000000\
    00220000CE460000\
    9999999999999999\
    6E66222222222222\
    0000000000500000\
    111100004C000000\
    44444444CCCCCCCC\
    6680226E408004F0\
    2222440022222222\
    99994444DD190000\
    0F00003300000033\
";
const EXTENDED: &[u8; 256] = b"\
    FFFFFF0F00FFFFFF\
    222222222FFFFFFF\
    2222FFFF22222222\
    000000F0FFFFFFFF\
    2222222222222222\
    2222222222222222\
    2222222222222222\
    66662220FFFFFF22\
    DDDDDDDDDDDDDDDD\
    2222222222222222\
    00026222FFF262F2\
    22222222FFF22222\
    2222222200000000\
    2222222222222222\
    2222222222222222\
    222222222222222F\
";
const GROUPS: &[u8; 32] = b"\
    6F222222\
    EF222222\
    22FFFFFF\
    222F2F2F\
";

const INVALID: u8 = 15;

// Streams by content; the 8-bit displacements take one for each register.
const CODES: usize = 0;
const SIBS: usize = 1;
const INDEXES: usize = 2;
const SHORT_DISPLACEMENTS: usize = 3;
const SHORT_JUMPS: usize = 11;
const IMMEDIATES8: usize = 12;
const IMMEDIATES16: usize = 13;
const IMMEDIATES32: usize = 14;
const DISPLACEMENTS: usize = 15;
const ADDRESSES: usize = 16;
const NEW_TARGETS: usize = 17;
const JUMP_TARGETS: usize = 18;

fn class(table: &[u8], index: usize) -> Decoded<u8> {
    let digit = table[index];
    let class = if digit > b'9' {
        digit - b'A' + 10
    } else {
        digit - b'0'
    };
    if class == INVALID {
        Err(BAD)
    } else {
        Ok(class)
    }
}

pub(super) struct Dispack<'a> {
    input: Input<'a>,
    limit: usize,
    // Size of untagged chunks, once read.
    chunk: Option<usize>,
    base: u32,
    code: Vec<u8>,
}

impl<'a> Dispack<'a> {
    pub(super) fn new(input: Input<'a>, text: &str) -> Self {
        let size = text
            .split(':')
            .find_map(parameters::bare_size)
            .and_then(|size| usize::try_from(size).ok())
            .unwrap_or(DEFAULT_SIZE);
        Self {
            input,
            limit: size.clamp(DEFAULT_SIZE, MAX_FRAME),
            chunk: None,
            base: FIRST_BASE,
            code: Vec::new(),
        }
    }

    fn size(&mut self) -> Decoded<usize> {
        let size = self.input.u32()? as usize;
        if size > self.limit {
            Err(BAD)
        } else {
            Ok(size)
        }
    }

    pub(super) fn next(&mut self, out: &mut Vec<u8>) -> Decoded<bool> {
        let chunk = match self.chunk {
            Some(chunk) => chunk,
            None => {
                if self.input.peek()?.is_empty() {
                    return Ok(false);
                }
                let chunk = self.size()?;
                *self.chunk.insert(chunk)
            }
        };
        let Some(tag) = self.input.record()? else {
            return Ok(false);
        };
        let from = out.len();
        match tag {
            TAG_COPY => {
                let len = self.size()?;
                self.input.read_exact(len, out)?;
            }
            TAG_CODE => {
                let size = self.size()?;
                let packed = self.input.u32()? as usize;
                if packed > self.limit + self.limit / 4 + 1024 {
                    return Err(BAD);
                }
                self.code.clear();
                self.input.read_exact(packed, &mut self.code)?;
                Code::new(&self.code, self.base, size, out)?.decode()?;
            }
            _ if TAGS.contains(&tag) => return Err(BAD),
            _ => {
                out.extend_from_slice(&tag.to_le_bytes());
                self.input
                    .read_exact(chunk.checked_sub(4).ok_or(BAD)?, out)?;
            }
        }
        self.base = self.base.wrapping_add((out.len() - from) as u32);
        if self.base >= 3 << 30 {
            self.base -= 2 << 30;
        }
        Ok(true)
    }
}

// One record of filtered code.
struct Code<'a, 'o> {
    streams: [&'a [u8]; STREAMS],
    out: &'o mut Vec<u8>,
    // Address of the start of `out`, and the length it has to reach.
    origin: u32,
    end: usize,
    targets: [u32; 256],
}

impl<'a, 'o> Code<'a, 'o> {
    fn new(data: &'a [u8], base: u32, size: usize, out: &'o mut Vec<u8>) -> Decoded<Self> {
        let (sizes, mut rest) = data.split_at_checked(STREAMS * 4).ok_or(BAD)?;
        let mut streams = [&[][..]; STREAMS];
        for (stream, size) in streams.iter_mut().zip(sizes.chunks_exact(4)) {
            let size = u32::from_le_bytes([size[0], size[1], size[2], size[3]]) as usize;
            (*stream, rest) = rest.split_at_checked(size).ok_or(BAD)?;
        }
        if !rest.is_empty() {
            return Err(BAD);
        }
        Ok(Self {
            streams,
            origin: base.wrapping_sub(out.len() as u32),
            end: out.len() + size,
            out,
            targets: [0; 256],
        })
    }

    fn address(&self) -> u32 {
        self.origin.wrapping_add(self.out.len() as u32)
    }

    fn write(&mut self, bytes: &[u8]) -> Decoded<()> {
        if bytes.len() > self.end - self.out.len() {
            return Err(BAD);
        }
        self.out.extend_from_slice(bytes);
        Ok(())
    }

    fn take<const N: usize>(&mut self, stream: usize) -> Decoded<[u8; N]> {
        let (bytes, rest) = self.streams[stream].split_first_chunk::<N>().ok_or(BAD)?;
        self.streams[stream] = rest;
        Ok(*bytes)
    }

    // Copies a value, big-endian in the stream and little-endian outside.
    fn copy<const N: usize>(&mut self, stream: usize) -> Decoded<()> {
        let mut bytes = self.take::<N>(stream)?;
        bytes.reverse();
        self.write(&bytes)
    }

    fn copy_byte(&mut self, stream: usize) -> Decoded<u8> {
        let [byte] = self.take(stream)?;
        self.write(&[byte])?;
        Ok(byte)
    }

    // Puts `target` first; entries before `from` move back by one.
    fn promote(&mut self, target: u32, from: usize) {
        self.targets.copy_within(..from, 1);
        self.targets[0] = target;
    }

    fn target(&mut self) -> Decoded<u32> {
        let [index] = self.take(INDEXES)?;
        let (target, from) = match usize::from(index) {
            0 => (u32::from_be_bytes(self.take(NEW_TARGETS)?), 255),
            index => (self.targets[index - 1], index - 1),
        };
        self.promote(target, from);
        Ok(target)
    }

    fn decode(mut self) -> Decoded<()> {
        let mut function_start = true;
        while !self.streams[CODES].is_empty() {
            let [code] = self.take(CODES)?;
            if code == 0xCE {
                let [more] = self.take(CODES)?;
                for _ in 0..=more {
                    let target = self.target()?;
                    self.write(&target.to_le_bytes())?;
                }
                continue;
            }
            if function_start && code != 0xCC {
                self.promote(self.address(), 255);
                function_start = false;
            }
            if code == 0xF1 {
                self.copy_byte(CODES)?;
                continue;
            }
            self.write(&[code])?;
            self.instruction(code, &mut function_start)?;
        }
        if self.out.len() != self.end || self.streams.iter().any(|stream| !stream.is_empty()) {
            return Err(BAD);
        }
        Ok(())
    }

    // The rest of an instruction after its first byte.
    fn instruction(&mut self, first: u8, function_start: &mut bool) -> Decoded<()> {
        let short = first == 0x66;
        let code = if short { self.copy_byte(CODES)? } else { first };
        if matches!(code, 0xC2 | 0xC3 | 0xCC) {
            *function_start = true;
        }
        let mut class_of = if code == 0x0F {
            let second = self.copy_byte(CODES)?;
            class(EXTENDED, usize::from(second))?
        } else {
            class(OPCODES, usize::from(code))?
        };
        if matches!(code, 0x9A | 0xEA | 0xC8) {
            self.copy::<2>(IMMEDIATES16)?;
        }
        if class_of & 2 != 0 {
            let mode = self.copy_byte(CODES)?;
            if class_of & 3 == 3 {
                let row = usize::from(code & 1) + usize::from((code >> 3) & 1) * 2;
                class_of = class(GROUPS, row * 8 + usize::from((mode >> 3) & 7))?;
            }
            let sib = if mode & 7 == 4 && mode < 0xC0 {
                Some(self.copy_byte(SIBS)?)
            } else {
                None
            };
            let absolute = mode & 0xC7 == 5;
            if mode >> 6 == 1 {
                self.copy_byte(SHORT_DISPLACEMENTS + usize::from(mode & 7))?;
            }
            if mode >> 6 == 2 || absolute || (mode < 0x40 && sib.is_some_and(|sib| sib & 7 == 5)) {
                self.copy::<4>(if absolute { ADDRESSES } else { DISPLACEMENTS })?;
            }
        }
        match (class_of & 3, class_of >> 2) {
            (1, 0) => self.copy::<4>(ADDRESSES),
            (1, 1) => self.copy::<4>(JUMP_TARGETS),
            (1, 2) => self.copy_byte(SHORT_JUMPS).map(drop),
            (1, _) => {
                let target = if code == 0xE8 {
                    self.target()?
                } else {
                    u32::from_be_bytes(self.take(JUMP_TARGETS)?)
                };
                let next = self.address().wrapping_add(4);
                self.write(&target.wrapping_sub(next).to_le_bytes())
            }
            (_, 0) => Ok(()),
            (_, 1) => self.copy_byte(IMMEDIATES8).map(drop),
            (_, 3) if !short => self.copy::<4>(IMMEDIATES32),
            _ => self.copy::<2>(IMMEDIATES16),
        }
    }
}
