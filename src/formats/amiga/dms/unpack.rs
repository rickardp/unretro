// Decoding of single tracks (dms.md 8 to 13) and the state between them.

use crate::compat::{Box, Vec, vec};

use super::super::lzh::bits::BitReader;
use super::super::lzh::lhdyn::{Tree, read_upper};
use super::code::Tables;

pub(super) const KEEP_STATE: u8 = 1;
const NEW_TABLES: u8 = 2;
const HEAVY_RUNS: u8 = 4;

const BUFFER: usize = 16_384;
const ESCAPE: u8 = 0x90;

// Symbols from here on are matches of length symbol - 253.
const FIRST_MATCH: usize = 256;
const LENGTH_BIAS: usize = 253;

#[derive(Clone, Copy)]
pub(super) struct Packed<'a> {
    pub mode: u8,
    pub flags: u8,
    pub intermediate: usize,
    pub unpacked: usize,
    pub checksum: u16,
    pub data: &'a [u8],
}

impl Packed<'_> {
    pub(super) const fn is_heavy(&self) -> bool {
        matches!(self.mode, 5 | 6)
    }

    pub(super) fn work(&self) -> usize {
        self.unpacked.max(self.dictionary_work())
    }

    pub(super) const fn dictionary_work(&self) -> usize {
        match self.mode {
            2..=6 => self.intermediate,
            _ => 0,
        }
    }

    // With what a track costs that has no output: its code tables, a reset,
    // and runs of no bytes.
    pub(super) fn search_work(&self) -> usize {
        self.work().max(self.data.len()) + 4096
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Problem {
    Mode(u8),
    Tables(&'static str),
    Input,
    Runs,
    Checksum,
}

impl Problem {
    // Whether a wrong last distance can be the cause.
    pub(super) const fn is_content(self) -> bool {
        matches!(self, Self::Input | Self::Runs | Self::Checksum)
    }
}

impl core::fmt::Display for Problem {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Mode(mode) => write!(f, "unsupported compression mode {mode}"),
            Self::Tables(what) => f.write_str(what),
            Self::Input => f.write_str("the packed data ends early"),
            Self::Runs => f.write_str("the run-length data ends early"),
            Self::Checksum => f.write_str("wrong checksum"),
        }
    }
}

// As much of the track as could be decoded.
pub(super) struct Unpacked {
    pub data: Vec<u8>,
    pub problem: Option<Problem>,
}

// Positions count on without end; each use reduces them to its window.
#[derive(Clone)]
struct Positions {
    quick: usize,
    medium: usize,
    deep: usize,
    heavy: usize,
}

const START: Positions = Positions {
    quick: 251,
    medium: 16_318,
    deep: 16_324,
    heavy: 0,
};

#[derive(Clone)]
pub(super) struct Decoder {
    buffer: Vec<u8>,
    positions: Positions,
    // `None`: as at the start.
    tree: Option<Box<Tree>>,
    // These survive a reset.
    tables: Option<Tables>,
    pub last: usize,
    // Whether the current section has given a distance itself, and whether it
    // used the last one before that.
    pub distance_given: bool,
    pub inherited_used: bool,
}

struct Output<'a> {
    buffer: &'a mut [u8],
    mask: usize,
    position: usize,
    data: Vec<u8>,
    size: usize,
}

impl Output<'_> {
    fn is_full(&self) -> bool {
        self.data.len() >= self.size
    }

    fn push(&mut self, byte: u8) {
        self.buffer[self.position & self.mask] = byte;
        self.position = self.position.wrapping_add(1);
        // The surplus of a match only reaches the buffer.
        if self.data.len() < self.size {
            self.data.push(byte);
        }
    }

    fn copy(&mut self, length: usize, distance: usize) {
        for _ in 0..length {
            let from = self.position.wrapping_sub(distance) & self.mask;
            self.push(self.buffer[from]);
        }
    }
}

impl Decoder {
    pub(super) fn new() -> Self {
        Self {
            buffer: vec![0; BUFFER],
            positions: START,
            tree: None,
            tables: None,
            last: 0,
            distance_given: false,
            inherited_used: false,
        }
    }

    pub(super) fn reset(&mut self) {
        self.buffer.fill(0);
        self.positions = START;
        self.tree = None;
    }

    pub(super) fn start_section(&mut self) {
        self.reset();
        self.distance_given = false;
        self.inherited_used = false;
    }

    // Back to the state at the start of a file.
    pub(super) fn clear(&mut self) {
        self.start_section();
        self.tables = None;
        self.last = 0;
    }

    pub(super) fn unpack(&mut self, track: &Packed<'_>) -> Unpacked {
        let unpacked = self.unpack_data(track);
        if track.flags & KEEP_STATE == 0 {
            self.reset();
        }
        unpacked
    }

    fn unpack_data(&mut self, track: &Packed<'_>) -> Unpacked {
        let (data, mut problem) = match track.mode {
            0 => {
                let size = track.unpacked.min(track.data.len());
                (track.data[..size].to_vec(), None)
            }
            1 => expand(track.data, track.unpacked),
            2..=6 => {
                let (data, problem) = self.intermediate(track);
                if track.is_heavy() && track.flags & HEAVY_RUNS == 0 {
                    let mut data = data;
                    data.truncate(track.unpacked);
                    (data, problem)
                } else if data.is_empty() && problem.is_some() {
                    (data, problem)
                } else {
                    let (data, runs) = expand(&data, track.unpacked);
                    (data, problem.or(runs))
                }
            }
            mode => (Vec::new(), Some(Problem::Mode(mode))),
        };
        if problem.is_none() {
            if data.len() < track.unpacked {
                problem = Some(Problem::Input);
            } else if checksum(&data) != track.checksum {
                problem = Some(Problem::Checksum);
            }
        }
        Unpacked { data, problem }
    }

    fn intermediate(&mut self, track: &Packed<'_>) -> (Vec<u8>, Option<Problem>) {
        let mut bits = BitReader::new(track.data);
        if track.is_heavy() {
            return self.heavy(track, &mut bits);
        }
        let (window, position, longest) = match track.mode {
            2 => (256, &mut self.positions.quick, 5),
            3 => (BUFFER, &mut self.positions.medium, 66),
            _ => (BUFFER, &mut self.positions.deep, 60),
        };
        let mut out = Output {
            buffer: &mut self.buffer,
            mask: window - 1,
            position: *position,
            data: Vec::with_capacity(track.intermediate),
            size: track.intermediate,
        };
        let done = match track.mode {
            2 => quick(&mut bits, &mut out),
            3 => medium(&mut bits, &mut out),
            _ => {
                let tree = self.tree.get_or_insert_with(|| Box::new(Tree::new()));
                deep(&mut bits, tree, &mut out)
            }
        };
        *position = out.position.wrapping_add(longest) & (BUFFER - 1);
        (out.data, done.is_none().then_some(Problem::Input))
    }

    fn heavy(
        &mut self,
        track: &Packed<'_>,
        bits: &mut BitReader<'_>,
    ) -> (Vec<u8>, Option<Problem>) {
        let (window, distance_symbols) = match track.mode {
            5 => (4096, 14),
            _ => (8192, 15),
        };
        if track.flags & NEW_TABLES != 0 {
            // Unusable until the next ones if this fails.
            self.tables = None;
            match Tables::read(bits, distance_symbols) {
                Ok(tables) => self.tables = Some(tables),
                Err(what) => return (Vec::new(), Some(Problem::Tables(what))),
            }
        }
        let Some(tables) = &self.tables else {
            let problem = Problem::Tables("there is no code table yet");
            return (Vec::new(), Some(problem));
        };
        let mut out = Output {
            buffer: &mut self.buffer,
            mask: window - 1,
            position: self.positions.heavy,
            data: Vec::with_capacity(track.intermediate),
            size: track.intermediate,
        };
        let mut done = Some(());
        while !out.is_full() && done.is_some() {
            done = (|| {
                let symbol = tables.literal(bits)?;
                if symbol < FIRST_MATCH {
                    out.push(symbol as u8);
                    return Some(());
                }
                let value = match tables.distance(bits)? {
                    0 => 0,
                    last if last == distance_symbols - 1 => {
                        self.inherited_used |= !self.distance_given;
                        out.copy(symbol - LENGTH_BIAS, self.last + 1);
                        return Some(());
                    }
                    symbol => {
                        let extra = symbol as u32 - 1;
                        (1 << extra) + bits.read_bits(extra)? as usize
                    }
                };
                self.last = value;
                self.distance_given = true;
                out.copy(symbol - LENGTH_BIAS, value + 1);
                Some(())
            })();
        }
        self.positions.heavy = out.position & (BUFFER - 1);
        (out.data, done.is_none().then_some(Problem::Input))
    }
}

fn quick(bits: &mut BitReader<'_>, out: &mut Output<'_>) -> Option<()> {
    while !out.is_full() {
        if bits.read_bit()? == 1 {
            out.push(bits.read_bits(8)? as u8);
        } else {
            let length = bits.read_bits(2)? as usize + 2;
            out.copy(length, bits.read_bits(8)? as usize + 1);
        }
    }
    Some(())
}

fn far_distance(bits: &mut BitReader<'_>) -> Option<usize> {
    let upper = read_upper(bits)?;
    Some((256 * upper + bits.read_bits(8)?) as usize + 1)
}

fn medium(bits: &mut BitReader<'_>, out: &mut Output<'_>) -> Option<()> {
    while !out.is_full() {
        if bits.read_bit()? == 1 {
            out.push(bits.read_bits(8)? as u8);
        } else {
            let length = read_upper(bits)? as usize + 3;
            out.copy(length, far_distance(bits)?);
        }
    }
    Some(())
}

fn deep(bits: &mut BitReader<'_>, tree: &mut Tree, out: &mut Output<'_>) -> Option<()> {
    while !out.is_full() {
        let symbol = tree.read_symbol(bits)?;
        tree.update(symbol);
        if symbol < FIRST_MATCH {
            out.push(symbol as u8);
        } else {
            out.copy(symbol - LENGTH_BIAS, far_distance(bits)?);
        }
    }
    Some(())
}

// The run-length stage (dms.md 8.1). Runs past `size` are cut, input after it
// is ignored, and an incomplete run writes nothing.
fn expand(mut input: &[u8], size: usize) -> (Vec<u8>, Option<Problem>) {
    let mut out = Vec::with_capacity(size);
    while out.len() < size {
        let (value, count, used) = match *input {
            [ESCAPE, 0, ..] => (ESCAPE, 1, 2),
            [ESCAPE, 0xFF, value, high, low, ..] => {
                (value, usize::from(u16::from_be_bytes([high, low])), 5)
            }
            [ESCAPE, count, value, ..] if count != 0xFF => (value, usize::from(count), 3),
            [value, ..] if value != ESCAPE => (value, 1, 1),
            _ => return (out, Some(Problem::Runs)),
        };
        out.resize(size.min(out.len() + count), value);
        input = &input[used..];
    }
    (out, None)
}

pub(super) fn checksum(data: &[u8]) -> u16 {
    data.iter()
        .fold(0, |sum: u16, &byte| sum.wrapping_add(u16::from(byte)))
}
