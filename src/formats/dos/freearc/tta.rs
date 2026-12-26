// Lossless audio: docs/freearc/tta.md.

use super::codec::{Decoded, NO_MEMORY, PIECE};
use super::input::{Input, TRUNCATED};
use crate::compat::Vec;

const BAD: &str = "has invalid TTA data";

const FLOAT: u8 = 1;
const RAW: u8 = 2;
// Largest block accepted; its samples are in memory at once.
const MAX_BLOCK: usize = 1 << 28;
// A unary code of this length stands for a 32-bit number after it.
const LONG_UNARY: u32 = 50;

const MAX_ORDER: usize = 32;
// Work of setting up the filters of a signal.
const SIGNAL_WORK: u64 = 1024;
// How far the rows of a filter move before they are shifted back.
const SLACK: usize = 128;

// Order, shift, and whether the history keeps differences.
type FilterKind = (usize, u32, bool);

const fn filters(level: u8, width: usize) -> &'static [FilterKind] {
    match (level, width) {
        (1, 2) => &[(8, 9, true)],
        (1, 4) => &[(8, 12, false)],
        (1, _) => &[(8, 10, true)],
        (2, 2) => &[(16, 9, false), (8, 11, true)],
        (2, 4) => &[(16, 12, false)],
        (2, _) => &[(16, 10, false), (8, 10, true)],
        (_, 1) => &[(32, 11, false), (8, 10, true)],
        (_, 2) => &[(16, 9, false), (32, 11, false), (8, 11, true)],
        (_, 3) => &[(16, 10, false), (32, 11, false), (8, 10, true)],
        _ => &[(32, 12, false)],
    }
}

struct Filter {
    order: usize,
    shift: u32,
    differences: bool,
    weights: [i32; MAX_ORDER],
    // The rows in use start at `at`.
    history: [i32; MAX_ORDER + SLACK],
    steps: [i32; MAX_ORDER + SLACK],
    at: usize,
}

impl Filter {
    const fn new((order, shift, differences): FilterKind) -> Self {
        Self {
            order,
            shift,
            differences,
            weights: [0; MAX_ORDER],
            history: [0; MAX_ORDER + SLACK],
            steps: [0; MAX_ORDER + SLACK],
            at: 0,
        }
    }

    fn next(&mut self, x: i32) -> i32 {
        match self.order {
            8 => self.run::<8>(x),
            16 => self.run::<16>(x),
            _ => self.run::<32>(x),
        }
    }

    #[inline]
    fn run<const N: usize>(&mut self, x: i32) -> i32 {
        let weights = &mut self.weights[..N];
        let history = &self.history[self.at..self.at + N];
        let steps = &self.steps[self.at..self.at + N];
        let mut sum = 1 << (self.shift - 1);
        for (&weight, &value) in weights.iter().zip(history) {
            sum = weight.wrapping_mul(value).wrapping_add(sum);
        }
        let y = x.wrapping_add(sum >> self.shift);
        let sign = x.signum();
        for (weight, &step) in weights.iter_mut().zip(steps) {
            *weight = weight.wrapping_add(step * sign);
        }

        if self.at == SLACK {
            self.history.copy_within(SLACK.., 0);
            self.steps.copy_within(SLACK.., 0);
            self.at = 0;
        }
        self.at += 1;
        let end = self.at + N;
        let newest = &mut self.history[end - 4..end];
        newest[3] = y;
        if self.differences {
            for index in (0..3).rev() {
                newest[index] = newest[index + 1].wrapping_sub(newest[index]);
            }
        }
        let steps = &mut self.steps[end - 4..end];
        for ((step, &value), size) in steps.iter_mut().zip(&*newest).zip([1, 2, 2, 4]) {
            *step = if value >= 0 { size } else { -size };
        }
        y
    }
}

struct Bits<'b> {
    data: &'b [u8],
    held: u64,
    count: u32,
}

impl Bits<'_> {
    fn fill(&mut self) {
        while self.count <= 56 {
            let Some((&byte, rest)) = self.data.split_first() else {
                return;
            };
            self.data = rest;
            self.held |= u64::from(byte) << self.count;
            self.count += 8;
        }
    }

    // Up to 32 bits.
    fn take(&mut self, len: u32) -> Decoded<u32> {
        if self.count < len {
            self.fill();
            if self.count < len {
                return Err(TRUNCATED);
            }
        }
        let value = self.held & ((1 << len) - 1);
        self.held >>= len;
        self.count -= len;
        Ok(value as u32)
    }

    // Number of 1 bits before a 0 bit, which is taken too.
    fn unary(&mut self) -> Decoded<u32> {
        if self.count <= LONG_UNARY {
            self.fill();
        }
        let ones = self.held.trailing_ones();
        if ones > LONG_UNARY {
            return Err(BAD);
        }
        if ones >= self.count {
            return Err(TRUNCATED);
        }
        self.held >>= ones + 1;
        self.count -= ones + 1;
        Ok(ones)
    }
}

// Rice parameter with the running mean it follows.
struct Rate {
    bits: u32,
    sum: u32,
}

impl Rate {
    const fn new() -> Self {
        Self {
            bits: 10,
            sum: 1 << 14,
        }
    }

    // Keeps `bits` at 27 or less, as `sum` has 32 bits.
    fn adapt(&mut self, value: u32) {
        self.sum = self.sum.wrapping_add(value.wrapping_sub(self.sum >> 4));
        let sum = u64::from(self.sum);
        if self.bits > 0 && sum < 1 << (self.bits + 4) {
            self.bits -= 1;
        } else if sum > 1 << (self.bits + 5) {
            self.bits += 1;
        }
    }
}

struct Rice {
    low: Rate,
    high: Rate,
}

impl Rice {
    fn next(&mut self, bits: &mut Bits<'_>) -> Decoded<i32> {
        let mut unary = bits.unary()?;
        if unary == LONG_UNARY {
            unary = bits.take(32)?;
        }
        let value = if unary == 0 {
            bits.take(self.low.bits)?
        } else {
            let high = ((unary - 1) << self.high.bits).wrapping_add(bits.take(self.high.bits)?);
            self.high.adapt(high);
            high.wrapping_add(1 << self.low.bits)
        };
        self.low.adapt(value);
        Ok(if value & 1 == 1 {
            (value.wrapping_add(1) >> 1) as i32
        } else {
            -((value >> 1) as i32)
        })
    }
}

enum Residuals<'b> {
    Packed(Bits<'b>),
    Raw(&'b [u8]),
}

struct Format {
    level: u8,
    float: bool,
    raw: bool,
    channels: usize,
    width: usize,
}

impl Format {
    const fn signals(&self) -> usize {
        self.channels << self.float as u32
    }

    fn signal(
        &self,
        residuals: &mut Residuals<'_>,
        frames: usize,
        values: &mut Vec<i32>,
    ) -> Decoded<()> {
        let mut rice = Rice {
            low: Rate::new(),
            high: Rate::new(),
        };
        let mut chain = [const { None }; 3];
        for (slot, &kind) in chain.iter_mut().zip(filters(self.level, self.width)) {
            *slot = Some(Filter::new(kind));
        }
        let mut previous = 0i32;
        for _ in 0..frames {
            let mut value = match residuals {
                Residuals::Packed(bits) => rice.next(bits)?,
                Residuals::Raw(data) => {
                    let (raw, rest) = data.split_first_chunk::<4>().ok_or(TRUNCATED)?;
                    *data = rest;
                    i32::from_le_bytes(*raw)
                }
            };
            for filter in chain.iter_mut().flatten() {
                value = filter.next(value);
            }
            let predicted = match self.width {
                1 => previous.wrapping_mul(15) >> 4,
                4 => previous,
                _ => previous.wrapping_mul(31) >> 5,
            };
            previous = value.wrapping_add(predicted);
            values.push(previous);
        }
        Ok(())
    }

    // Turns `values`, one signal after the other, into samples.
    fn combine(&self, values: &mut [i32], frames: usize, out: &mut Vec<u8>) {
        for frame in 0..frames {
            if self.float {
                for channel in 0..self.channels {
                    let high = values[channel * frames + frame];
                    let low = values[(self.channels + channel) * frames + frame];
                    let mantissa = (low.unsigned_abs().wrapping_sub(1) as u16).reverse_bits();
                    let sample = ((high as u32).wrapping_add(0x3F80) << 16)
                        | u32::from(mantissa)
                        | (low as u32 & (1 << 31));
                    out.extend_from_slice(&sample.to_le_bytes());
                }
                continue;
            }
            let mut last = values[(self.channels - 1) * frames + frame];
            if self.channels > 1 {
                last = last.wrapping_add(values[(self.channels - 2) * frames + frame] / 2);
                values[(self.channels - 1) * frames + frame] = last;
                for channel in (0..self.channels - 1).rev() {
                    let value = &mut values[channel * frames + frame];
                    last = last.wrapping_sub(*value);
                    *value = last;
                }
            }
            let bias = if self.width == 1 { 128 } else { 0 };
            for channel in 0..self.channels {
                let sample = values[channel * frames + frame].wrapping_add(bias);
                out.extend_from_slice(&sample.to_le_bytes()[..self.width]);
            }
        }
    }
}

enum State {
    Header,
    // Plain bytes left ahead of the blocks.
    Prefix(u32),
    Stored,
    Blocks,
}

pub(super) struct Tta<'a> {
    input: Input<'a>,
    state: State,
    format: Format,
    packed: Vec<u8>,
    values: Vec<i32>,
}

impl<'a> Tta<'a> {
    // The stream describes itself, so the parameters do not matter.
    #[allow(clippy::unnecessary_wraps)]
    pub(super) fn new(input: Input<'a>, _parameters: &str) -> Decoded<Self> {
        Ok(Self {
            input,
            state: State::Header,
            format: Format {
                level: 0,
                float: false,
                raw: false,
                channels: 0,
                width: 0,
            },
            packed: Vec::new(),
            values: Vec::new(),
        })
    }

    pub(super) fn next(&mut self, out: &mut Vec<u8>) -> Decoded<bool> {
        if matches!(self.state, State::Header) {
            // The original writes nothing for no data.
            if self.input.peek()?.is_empty() {
                return Ok(false);
            }
            self.header()?;
        }
        if let State::Prefix(left) = self.state {
            if left > 0 {
                let len = PIECE.min(left as usize);
                self.input.read_exact(len, out)?;
                self.state = State::Prefix(left - len as u32);
                return Ok(true);
            }
            self.state = State::Blocks;
        }
        if matches!(self.state, State::Stored) {
            return Ok(self.input.read(PIECE, out)? > 0);
        }
        if self.input.peek()?.is_empty() {
            return Ok(false);
        }
        self.block(out)?;
        Ok(true)
    }

    fn header(&mut self) -> Decoded<()> {
        let [level, flags, channels, bits] = self.input.u32()?.to_le_bytes();
        if level == 0 {
            self.state = State::Stored;
            return Ok(());
        }
        let float = flags & FLOAT != 0;
        let width = usize::from(bits).div_ceil(8);
        if level > 3
            || flags > FLOAT | RAW
            || channels == 0
            || !(1..=4).contains(&width)
            || float != (width == 4)
        {
            return Err(BAD);
        }
        self.format = Format {
            level,
            float,
            raw: flags & RAW != 0,
            channels: channels.into(),
            width,
        };
        self.state = State::Prefix(self.input.u32()?);
        Ok(())
    }

    fn block(&mut self, out: &mut Vec<u8>) -> Decoded<()> {
        let format = &self.format;
        let size = self.input.u32()? as usize;
        if size == 0 || size > MAX_BLOCK {
            return Err(BAD);
        }
        let frame = format.channels * format.width;
        let frames = size / frame;
        let count = frames * format.signals();
        self.input
            .work()
            .charge(format.signals() as u64 * SIGNAL_WORK)?;
        self.packed.clear();
        if format.raw {
            self.input.read_exact(count * 4, &mut self.packed)?;
        } else {
            let packed = self.input.u32()? as usize;
            if packed == 0 {
                return self.input.read_exact(size, out);
            }
            if packed > MAX_BLOCK {
                return Err(BAD);
            }
            self.input.read_exact(packed, &mut self.packed)?;
            // Every value takes at least one bit.
            if count > packed * 8 {
                return Err(BAD);
            }
        }
        self.values.clear();
        self.values.try_reserve(count).map_err(|_| NO_MEMORY)?;
        let mut residuals = if format.raw {
            Residuals::Raw(&self.packed)
        } else {
            Residuals::Packed(Bits {
                data: &self.packed,
                held: 0,
                count: 0,
            })
        };
        if frames > 0 {
            for _ in 0..format.signals() {
                format.signal(&mut residuals, frames, &mut self.values)?;
            }
        }
        if let Residuals::Packed(bits) = residuals {
            if !bits.data.is_empty() || bits.count >= 8 {
                return Err(BAD);
            }
        }
        out.try_reserve(size).map_err(|_| NO_MEMORY)?;
        format.combine(&mut self.values, frames, out);
        self.input.read_exact(size % frame, out)
    }
}
