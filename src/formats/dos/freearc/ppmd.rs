// PPMd variant I with model restoration: docs/freearc/ppmd.md, a difference
// to docs/rar/rar29-ppmd.md, which is "H" in section numbers below.

use super::codec::{Decoded, NO_MEMORY, PIECE, UNSUPPORTED};
use super::input::{Input, TRUNCATED};
use super::parameters::{integer, size};
use crate::compat::Vec;
use crate::limits::zeroed_buffer;

const BAD: &str = "has invalid PPMd data";

const MIN_MEMORY: u64 = 2048;
// Offsets need a bit to spare. Memory is not touched before it is used.
const MAX_MEMORY: u64 = (1 << 31) - 1;
// Arena bytes that cost as much as one decoded byte: most stay untouched.
const MEMORY_WORK: u64 = 1024;
// With less than this cutting off can never free enough (13 item 3).
const MIN_CUT_OFF_MEMORY: u64 = 2064;
const MAX_ORDER: u32 = 128;

const TOP: u32 = 1 << 24;
const BOTTOM: u32 = 1 << 15;
const BIN_SCALE: u32 = 1 << 14;

const UNIT: u32 = 12;
const STATE: u32 = 6;
const STATE_SIZE: usize = STATE as usize;
const CLASSES: usize = 38;
const MAX_UNITS: u32 = 128;
const MERGE_INTERVAL: u32 = 8192;

const MAX_FREQ: u32 = 124;
const MAX_BIN_FREQ: u32 = 196;
const BIN_ROWS: usize = 25;
const BIN_COLS: usize = 64;
const SEE_ROWS: usize = 24;
const SEE_COLS: usize = 32;

const ESCAPE_SEEDS: [u8; 16] = [25, 14, 9, 7, 5, 5, 4, 4, 4, 3, 3, 3, 2, 2, 2, 2];
const BIN_INIT: [u32; 8] = [15581, 7999, 22975, 18675, 25761, 23228, 26162, 24657];
const BIN_DIVISORS: [u32; BIN_ROWS] = [
    2, 3, 4, 5, 6, 7, 9, 12, 16, 21, 27, 34, 42, 51, 61, 72, 84, 97, 111, 126, 142, 159, 177, 196,
    216,
];
const SEE_INIT: [u16; SEE_ROWS] = [
    56, 72, 88, 120, 168, 232, 312, 408, 520, 648, 792, 952, 1128, 1320, 1528, 1752, 1992, 2248,
    2520, 2808, 3112, 3432, 3768, 4120,
];

// Context flags.
const LED_BY_HIGH: u8 = 16;
const HAS_HIGH: u8 = 8;
const RESCALED: u8 = 4;

// Four classes in steps of 1, 2 and 3 units, then steps of 4.
const CLASS_UNITS: [u8; CLASSES] = {
    let mut table = [0u8; CLASSES];
    let mut units = 0u8;
    let mut i = 0;
    while i < CLASSES {
        units += if i < 12 { (i / 4) as u8 + 1 } else { 4 };
        table[i] = units;
        i += 1;
    }
    table
};

// Smallest class holding a unit count 1..=128; index 0 is unused.
const UNITS_CLASS: [u8; MAX_UNITS as usize + 1] = {
    let mut table = [0u8; MAX_UNITS as usize + 1];
    let mut class = 0;
    let mut units = 1;
    while units <= MAX_UNITS as usize {
        if CLASS_UNITS[class] < units as u8 {
            class += 1;
        }
        table[units] = class as u8;
        units += 1;
    }
    table
};

// 0 to 4 stand for themselves; value m above that occurs m - 4 times.
const QUANTISED: [u8; 260] = {
    let mut table = [0u8; 260];
    let mut value = 0;
    let mut left = 1;
    let mut i = 0;
    while i < table.len() {
        table[i] = value;
        left -= 1;
        if left == 0 {
            value += 1;
            left = if value > 4 { value - 4 } else { 1 };
        }
        i += 1;
    }
    table
};

const fn class_units(class: usize) -> u32 {
    CLASS_UNITS[class] as u32
}

fn class_of(units: u32) -> usize {
    usize::from(UNITS_CLASS[units.clamp(1, MAX_UNITS) as usize])
}

const fn high_flag(symbol: u8, flag: u8) -> u8 {
    if symbol >= 64 { flag } else { 0 }
}

struct RangeDecoder {
    low: u32,
    range: u32,
    code: u32,
}

impl RangeDecoder {
    fn new(input: &mut Input<'_>) -> Decoded<Self> {
        Ok(Self {
            low: 0,
            range: u32::MAX,
            code: input.u32()?.swap_bytes(),
        })
    }

    #[inline(always)]
    fn query(&mut self, scale: u32) -> Decoded<u32> {
        let unit = self.range.checked_div(scale).unwrap_or(0);
        if unit == 0 {
            return Err(BAD);
        }
        self.range = unit;
        let value = self.code.wrapping_sub(self.low) / unit;
        if value < scale { Ok(value) } else { Err(BAD) }
    }

    #[inline(always)]
    fn narrow(&mut self, low: u32, high: u32, input: &mut Input<'_>) -> Decoded<()> {
        if low >= high {
            return Err(BAD);
        }
        self.low = self.low.wrapping_add(self.range.wrapping_mul(low));
        self.range = self.range.wrapping_mul(high - low);
        loop {
            if (self.low ^ self.low.wrapping_add(self.range)) >= TOP {
                if self.range >= BOTTOM {
                    return Ok(());
                }
                self.range = self.low.wrapping_neg() & (BOTTOM - 1);
                if self.range == 0 {
                    return Err(BAD);
                }
            }
            let byte = input.byte()?.ok_or(TRUNCATED)?;
            self.code = (self.code << 8) | u32::from(byte);
            self.range <<= 8;
            self.low <<= 8;
        }
    }
}

// Layout inside the arena, all integers little-endian:
//
// Context, one unit: suffix u32 (0 = none) | n - 1 u8 | flags u8 | then for
// n >= 2: total u16, offset of the states u32; for n = 1 the single state.
// State, 6 bytes: successor u32 | symbol | frequency.
// Successor: 0 = none, a text offset, or a context offset with CONTEXT set.
// Free block: FREE u32 | next free block of the class u32 | class u32.
//
// No context and no block of states starts with FREE: every allocation clears
// it, and suffixes and successors are below it.
const CONTEXT: u32 = 1 << 31;
const FREE: u32 = u32::MAX;

#[derive(Clone, Copy, Default)]
struct State {
    successor: u32,
    symbol: u8,
    freq: u32,
    found: bool,
}

fn parse_state(raw: &[u8]) -> State {
    match *raw {
        [a, b, c, d, symbol, freq, ..] => State {
            successor: u32::from_le_bytes([a, b, c, d]),
            symbol,
            freq: freq.into(),
            found: false,
        },
        _ => State::default(),
    }
}

#[derive(Clone, Copy)]
struct Context {
    suffix: u32,
    n: u32,
    flags: u8,
    // For n >= 2.
    total: u16,
    states: u32,
    // For n = 1.
    single: State,
}

// The state a symbol was found in, and what is known around it: its context,
// the suffix of that, and the state of the suffix credited first, if any,
// with the suffix of its context.
struct Found {
    context: u32,
    suffix: u32,
    state: u32,
    symbol: u8,
    credited: u32,
    credited_suffix: u32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Restoration {
    Restart,
    CutOff,
    Freeze,
}

#[derive(Clone, Copy)]
struct Estimator {
    sum: u16,
    shift: u8,
    count: u8,
}

struct Model {
    mem: Vec<u8>,
    // A write outside the arena was dropped; checked once per symbol.
    fault: bool,
    size: u32,
    max_order: u32,
    restoration: Restoration,
    frozen: bool,

    text: u32,
    units_start: u32,
    low: u32,
    high: u32,
    free: [u32; CLASSES],
    free_counts: [u32; CLASSES],
    merge_countdown: u32,
    // Offsets and units of the merge pass, 0 units = absorbed.
    work: Vec<(u32, u32)>,

    current: u32,
    root: u32,
    deficit: u32,
    run: i32,
    run_reset: i32,
    success: usize,
    seed: u32,
    bin: [[u16; BIN_COLS]; BIN_ROWS],
    see: [[Estimator; SEE_COLS]; SEE_ROWS],
    // A symbol is masked when its entry equals `mask_stamp`.
    masked: [u8; 256],
    mask_stamp: u8,
    list: [u32; MAX_ORDER as usize + 2],
}

impl Model {
    fn new(size: u32, max_order: u32, restoration: Restoration) -> Decoded<Self> {
        let mut model = Self {
            mem: zeroed_buffer(size as usize, "FreeArc").map_err(|_| NO_MEMORY)?,
            fault: false,
            size,
            max_order,
            restoration,
            frozen: false,
            text: 0,
            units_start: 0,
            low: 0,
            high: 0,
            free: [0; CLASSES],
            free_counts: [0; CLASSES],
            merge_countdown: 0,
            work: Vec::new(),
            current: 0,
            root: 0,
            deficit: 0,
            run: 0,
            run_reset: -(max_order.min(12) as i32) - 1,
            success: 0,
            seed: 0,
            bin: [[0; BIN_COLS]; BIN_ROWS],
            see: [[Estimator {
                sum: 0,
                shift: 3,
                count: 7,
            }; SEE_COLS]; SEE_ROWS],
            masked: [0; 256],
            mask_stamp: 0,
            list: [0; MAX_ORDER as usize + 2],
        };
        model.start()?;
        Ok(model)
    }

    fn start(&mut self) -> Decoded<()> {
        self.text = 0;
        self.units_start = self.size - UNIT * (self.size / 8 / UNIT * 7);
        self.low = self.units_start;
        self.high = self.size;
        self.free = [0; CLASSES];
        self.free_counts = [0; CLASSES];
        self.merge_countdown = 0;
        self.success = 0;
        self.deficit = self.max_order;
        self.run = self.run_reset;

        self.root = self.alloc_context().ok_or(BAD)?;
        let states = self.alloc_block(CLASSES - 1).ok_or(BAD)?;
        self.put_context(self.root, 0, 256, 0, 257, states);
        for symbol in 0..=255u8 {
            self.put_state(states + STATE * u32::from(symbol), 0, symbol, 1);
        }
        self.current = self.root;

        for (row, divisor) in self.bin.iter_mut().zip(BIN_DIVISORS) {
            for (p, init) in row.iter_mut().zip(BIN_INIT.iter().cycle()) {
                *p = (BIN_SCALE - init / divisor) as u16;
            }
        }
        for (row, sum) in self.see.iter_mut().zip(SEE_INIT) {
            *row = [Estimator {
                sum,
                shift: 3,
                count: 7,
            }; SEE_COLS];
        }
        Ok(())
    }

    // -- arena access --

    #[inline(always)]
    fn get<const N: usize>(&self, at: u32) -> [u8; N] {
        self.mem
            .get(at as usize..)
            .and_then(|rest| rest.first_chunk::<N>())
            .copied()
            .unwrap_or([0; N])
    }

    #[inline(always)]
    fn put<const N: usize>(&mut self, at: u32, bytes: [u8; N]) {
        match self
            .mem
            .get_mut(at as usize..)
            .and_then(|rest| rest.first_chunk_mut::<N>())
        {
            Some(target) => *target = bytes,
            None => self.fault = true,
        }
    }

    fn u32(&self, at: u32) -> u32 {
        u32::from_le_bytes(self.get(at))
    }

    fn put_u32(&mut self, at: u32, value: u32) {
        self.put(at, value.to_le_bytes());
    }

    fn total(&self, context: u32) -> u16 {
        u16::from_le_bytes(self.get(context + 6))
    }

    fn set_total(&mut self, context: u32, total: u16) {
        self.put(context + 6, total.to_le_bytes());
    }

    #[inline(always)]
    fn state(&self, at: u32) -> State {
        parse_state(&self.get::<STATE_SIZE>(at))
    }

    #[inline(always)]
    fn put_state(&mut self, at: u32, successor: u32, symbol: u8, freq: u32) {
        let [a, b, c, d] = successor.to_le_bytes();
        self.fault |= freq > 255;
        self.put(at, [a, b, c, d, symbol, freq as u8]);
    }

    fn set_freq(&mut self, state: u32, freq: u32) {
        self.fault |= freq > 255;
        self.put(state.wrapping_add(5), [freq as u8]);
    }

    fn swap_states(&mut self, a: u32, b: u32) {
        let first: [u8; STATE_SIZE] = self.get(a);
        let second: [u8; STATE_SIZE] = self.get(b);
        self.put(a, second);
        self.put(b, first);
    }

    // The `n` states at `at`, 6 bytes each.
    #[inline(always)]
    fn run_of_states(&self, at: u32, n: u32) -> Decoded<&[u8]> {
        self.mem
            .get(at as usize..)
            .and_then(|rest| rest.get(..n as usize * STATE_SIZE))
            .ok_or(BAD)
    }

    fn copy_units(&mut self, from: u32, to: u32, units: u32) {
        let (from, to, len) = (from as usize, to as usize, (units * UNIT) as usize);
        if from.max(to) + len <= self.mem.len() {
            self.mem.copy_within(from..from + len, to);
        } else {
            self.fault = true;
        }
    }

    #[inline(always)]
    fn put_context(&mut self, at: u32, suffix: u32, n: u32, flags: u8, total: u16, states: u32) {
        self.put_u32(at, suffix);
        self.put_head(at, n, flags, total, states);
    }

    // All of a context with n >= 2 but its suffix.
    #[inline(always)]
    fn put_head(&mut self, at: u32, n: u32, flags: u8, total: u16, states: u32) {
        let [t0, t1] = total.to_le_bytes();
        let [s0, s1, s2, s3] = states.to_le_bytes();
        self.put(at + 4, [(n - 1) as u8, flags, t0, t1, s0, s1, s2, s3]);
    }

    // Makes the context binary; its states are the caller's to release.
    fn put_binary(&mut self, at: u32, flags: u8, state: State, freq: u32) {
        let flags = (flags & LED_BY_HIGH) | high_flag(state.symbol, HAS_HIGH);
        self.put(at + 4, [0, flags]);
        self.put_state(at + STATE, state.successor, state.symbol, freq);
    }

    // The context at `at`, which must be a unit in use.
    #[inline(always)]
    fn context(&self, at: u32) -> Decoded<Context> {
        let raw: [u8; UNIT as usize] = self.get(at);
        let suffix = u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
        if at < self.units_start || at > self.size - UNIT || suffix == FREE {
            return Err(BAD);
        }
        let n = u32::from(raw[4]) + 1;
        let states = u32::from_le_bytes([raw[8], raw[9], raw[10], raw[11]]);
        if n > 1 && states >= self.size {
            return Err(BAD);
        }
        Ok(Context {
            suffix,
            n,
            flags: raw[5],
            total: u16::from_le_bytes([raw[6], raw[7]]),
            states,
            single: parse_state(&raw[STATE_SIZE..]),
        })
    }

    // -- allocator (H 6.4 to 6.7, section 8) --

    #[inline]
    fn push_free(&mut self, class: usize, at: u32) {
        let [n0, n1, n2, n3] = self.free[class].to_le_bytes();
        let [m0, m1, m2, m3] = FREE.to_le_bytes();
        self.put(at, [m0, m1, m2, m3, n0, n1, n2, n3, class as u8, 0, 0, 0]);
        self.free[class] = at;
        self.free_counts[class] += 1;
    }

    #[inline]
    fn pop_free(&mut self, class: usize) -> Option<u32> {
        let at = self.free[class];
        if at == 0 {
            return None;
        }
        self.free[class] = self.u32(at + 4);
        self.free_counts[class] = self.free_counts[class].wrapping_sub(1);
        self.put_u32(at, 0);
        Some(at)
    }

    #[inline]
    fn alloc_context(&mut self) -> Option<u32> {
        if self.high != self.low {
            self.high -= UNIT;
            self.put_u32(self.high, 0);
            return Some(self.high);
        }
        self.pop_free(0).or_else(|| self.alloc_slow(0))
    }

    fn alloc_block(&mut self, class: usize) -> Option<u32> {
        if let Some(at) = self.pop_free(class) {
            return Some(at);
        }
        let bytes = UNIT * class_units(class);
        if bytes <= self.high - self.low {
            let at = self.low;
            self.low += bytes;
            self.put_u32(at, 0);
            return Some(at);
        }
        self.alloc_slow(class)
    }

    fn alloc_slow(&mut self, class: usize) -> Option<u32> {
        if self.merge_countdown == 0 {
            self.merge_countdown = MERGE_INTERVAL;
            self.merge();
            if let Some(at) = self.pop_free(class) {
                return Some(at);
            }
        }
        for larger in class + 1..CLASSES {
            if let Some(at) = self.pop_free(larger) {
                self.split(at, larger, class);
                return Some(at);
            }
        }
        self.merge_countdown -= 1;
        let bytes = UNIT * class_units(class);
        if self.units_start.saturating_sub(self.text) > bytes {
            self.units_start -= bytes;
            self.put_u32(self.units_start, 0);
            return Some(self.units_start);
        }
        None
    }

    // The block keeps its first units, the rest is freed.
    fn split(&mut self, at: u32, old: usize, new: usize) {
        let kept = class_units(new);
        let rest = class_units(old) - kept;
        if rest > 0 {
            self.free_units(at + UNIT * kept, rest, false);
        }
    }

    // Frees up to 128 units that need not be an exact class.
    fn free_units(&mut self, at: u32, units: u32, tail_first: bool) {
        let class = class_of(units);
        if class_units(class) == units {
            self.push_free(class, at);
            return;
        }
        let head = class_units(class - 1);
        let tail = (class_of(units - head), at + UNIT * head);
        if tail_first {
            self.push_free(tail.0, tail.1);
            self.push_free(class - 1, at);
        } else {
            self.push_free(class - 1, at);
            self.push_free(tail.0, tail.1);
        }
    }

    // Moves a full block of `units` units to one with a unit more.
    fn grow(&mut self, at: u32, units: u32) -> Option<u32> {
        let (old, new) = (class_of(units), class_of(units + 1));
        if old == new {
            return Some(at);
        }
        let to = self.alloc_block(new)?;
        self.copy_units(at, to, units);
        self.push_free(old, at);
        Some(to)
    }

    fn shrink(&mut self, at: u32, units: u32, to_units: u32) -> u32 {
        let (old, new) = (class_of(units), class_of(to_units));
        if old == new {
            return at;
        }
        if let Some(to) = self.pop_free(new) {
            self.copy_units(at, to, to_units);
            self.push_free(old, at);
            return to;
        }
        self.split(at, old, new);
        at
    }

    // Frees one unit, giving it back to the text side at its edge.
    fn release_unit(&mut self, at: u32) {
        if at == self.units_start {
            self.units_start += UNIT;
        } else {
            self.push_free(0, at);
        }
    }

    // While it runs, free blocks hold their index in `work` in place of the
    // list link.
    fn merge(&mut self) {
        let mut work = core::mem::take(&mut self.work);
        work.clear();
        let count: u64 = self.free_counts.iter().map(|&count| u64::from(count)).sum();
        if count > u64::from(self.size / UNIT) || work.try_reserve(count as usize).is_err() {
            self.fault = true;
            return;
        }
        for class in 0..CLASSES {
            for _ in 0..self.free_counts[class] {
                let at = self.free[class];
                self.free[class] = self.u32(at + 4);
                self.put_u32(at + 4, work.len() as u32);
                work.push((at, class_units(class)));
            }
            self.free[class] = 0;
            self.free_counts[class] = 0;
        }

        for i in 0..work.len() {
            let (at, mut units) = work[i];
            if units == 0 {
                continue;
            }
            loop {
                let next = at + UNIT * units;
                // Neither beyond the arena nor in the gap.
                if next > self.size - UNIT
                    || (self.low..self.high).contains(&next)
                    || self.u32(next) != FREE
                {
                    break;
                }
                match work.get_mut(self.u32(next + 4) as usize) {
                    Some(entry) if entry.0 == next && entry.1 != 0 => {
                        units += entry.1;
                        entry.1 = 0;
                    }
                    _ => break,
                }
                self.put_u32(next, 0);
            }
            work[i].1 = units;
        }

        for &(mut at, mut units) in &work {
            if units == 0 {
                continue;
            }
            while units > MAX_UNITS {
                self.push_free(CLASSES - 1, at);
                at += UNIT * MAX_UNITS;
                units -= MAX_UNITS;
            }
            self.free_units(at, units, true);
        }
        self.work = work;
    }

    fn used_memory(&self) -> u32 {
        let free: u32 = self
            .free_counts
            .iter()
            .enumerate()
            .map(|(class, &count)| count.wrapping_mul(UNIT * class_units(class)))
            .fold(0, u32::wrapping_add);
        self.size
            .wrapping_sub(self.high - self.low)
            .wrapping_sub(self.units_start.wrapping_sub(self.text))
            .wrapping_sub(free)
    }

    // -- decoding one symbol (section 6) --

    #[inline]
    fn mask(&mut self, symbol: u8) {
        self.masked[usize::from(symbol)] = self.mask_stamp;
    }

    fn mask_all(&mut self, context: &Context) {
        for index in 0..context.n {
            let [symbol] = self.get(context.states + STATE * index + 4);
            self.mask(symbol);
        }
    }

    // `None` at the end of the data.
    fn decode(&mut self, coder: &mut RangeDecoder, input: &mut Input<'_>) -> Decoded<Option<u8>> {
        let start = self.current;
        let mut at = start;
        let mut context = self.context(at)?;
        let mut hit = if context.n == 1 {
            self.binary_step(at, &context, coder, input)?
        } else {
            self.full_step(at, &context, coder, input)?
        };
        let state = loop {
            if let Some(state) = hit {
                break state;
            }
            // All states of the context are masked now.
            let masked = context.n;
            while context.n <= masked {
                at = context.suffix;
                if at == 0 {
                    return Ok(None);
                }
                self.deficit += 1;
                if self.deficit > self.max_order {
                    return Err(BAD);
                }
                context = self.context(at)?;
            }
            hit = self.masked_step(at, &context, coder, input)?;
        };
        let record = self.state(state);
        self.update(start, at, context.suffix, state, record)?;
        if self.fault {
            return Err(BAD);
        }
        Ok(Some(record.symbol))
    }

    fn next_mask(&mut self) {
        self.mask_stamp = self.mask_stamp.wrapping_add(1);
        if self.mask_stamp == 0 {
            self.masked = [0; 256];
            self.mask_stamp = 1;
        }
    }

    #[inline(always)]
    fn binary_step(
        &mut self,
        at: u32,
        context: &Context,
        coder: &mut RangeDecoder,
        input: &mut Input<'_>,
    ) -> Decoded<Option<u32>> {
        let state = at + STATE;
        let State { symbol, freq, .. } = context.single;
        if context.suffix == 0 || !(1..=MAX_BIN_FREQ).contains(&freq) {
            return Err(BAD);
        }
        let column = self.success
            + match self.context(context.suffix)?.n {
                1 => 0,
                2 => 2,
                3..=11 => 4,
                _ => 6,
            }
            + usize::from(context.flags & (LED_BY_HIGH | HAS_HIGH))
            + if self.run < 0 { 32 } else { 0 };
        let entry = &mut self.bin[usize::from(QUANTISED[freq as usize - 1])][column];
        let p = u32::from(*entry);
        let step = (p + 32) >> 7;
        let value = coder.query(BIN_SCALE)?;
        if value < p {
            *entry = (p + 128 - step) as u16;
            coder.narrow(0, p, input)?;
            self.success = 1;
            self.run = self.run.wrapping_add(1);
            if freq < MAX_BIN_FREQ {
                self.set_freq(state, freq + 1);
            }
            Ok(Some(state))
        } else {
            *entry = (p - step) as u16;
            self.seed = ESCAPE_SEEDS[((p - step) >> 10) as usize & 15].into();
            coder.narrow(p, BIN_SCALE, input)?;
            self.success = 0;
            self.next_mask();
            self.mask(symbol);
            Ok(None)
        }
    }

    #[inline(always)]
    fn full_step(
        &mut self,
        at: u32,
        context: &Context,
        coder: &mut RangeDecoder,
        input: &mut Input<'_>,
    ) -> Decoded<Option<u32>> {
        let total = u32::from(context.total);
        let value = coder.query(total)?;
        let mut sum = 0;
        let mut before = 0;
        let mut scan = None;
        for (index, state) in self
            .run_of_states(context.states, context.n)?
            .chunks_exact(STATE_SIZE)
            .enumerate()
        {
            let freq = u32::from(state[5]);
            if value < sum + freq {
                scan = Some((index as u32, freq));
                break;
            }
            sum += freq;
            before = freq;
        }
        let Some((index, freq)) = scan else {
            self.success = 0;
            coder.narrow(sum, total, input)?;
            self.next_mask();
            self.mask_all(context);
            return Ok(None);
        };
        coder.narrow(sum, sum + freq, input)?;
        self.success = usize::from(index == 0 && 2 * freq >= total);
        self.run = self.run.wrapping_add(self.success as i32);
        let state = context.states + STATE * index;
        let freq = freq + 4;
        self.set_freq(state, freq);
        self.set_total(at, context.total.wrapping_add(4));
        if index == 0 {
            if freq > MAX_FREQ {
                return self.rescale(at, context, 0).map(Some);
            }
            return Ok(Some(state));
        }
        if freq <= before {
            return Ok(Some(state));
        }
        self.swap_states(state, state - STATE);
        if freq > MAX_FREQ {
            return self.rescale(at, context, index - 1).map(Some);
        }
        Ok(Some(state - STATE))
    }

    fn masked_step(
        &mut self,
        at: u32,
        context: &Context,
        coder: &mut RangeDecoder,
        input: &mut Input<'_>,
    ) -> Decoded<Option<u32>> {
        let n = context.n;
        let states = self.run_of_states(context.states, n)?;
        let mut open = 0;
        let mut live = 0;
        // Without a branch, as masked symbols are hard to predict.
        for state in states.chunks_exact(STATE_SIZE) {
            let unmasked = u32::from(self.masked[usize::from(state[4])] != self.mask_stamp);
            open += unmasked;
            live += unmasked * u32::from(state[5]);
        }

        let mut estimator = None;
        let mut escape = 1;
        if n != 256 {
            if context.suffix == 0 {
                return Err(BAD);
            }
            let suffix = self.context(context.suffix)?;
            let column = usize::from(u32::from(context.total) > 11 * n)
                + 2 * usize::from(2 * n < suffix.n + (n - open))
                + usize::from(context.flags & (LED_BY_HIGH | HAS_HIGH | RESCALED));
            let row = usize::from(QUANTISED[n as usize + 1]).saturating_sub(3);
            let entry = &mut self.see[row][column];
            let estimate = entry.sum >> entry.shift;
            entry.sum -= estimate;
            escape = u32::from(estimate).max(1);
            estimator = Some((row, column));
        }

        let value = coder.query(escape + live)?;
        if value >= live {
            coder.narrow(live, escape + live, input)?;
            if let Some((row, column)) = estimator {
                let entry = &mut self.see[row][column];
                entry.sum = entry.sum.wrapping_add((escape + live) as u16);
            }
            self.mask_all(context);
            return Ok(None);
        }

        let mut hit = None;
        let mut sum = 0;
        for (index, state) in self
            .run_of_states(context.states, n)?
            .chunks_exact(STATE_SIZE)
            .enumerate()
        {
            // A masked state counts as 0 and is never hit.
            let unmasked = u32::from(self.masked[usize::from(state[4])] != self.mask_stamp);
            let freq = unmasked * u32::from(state[5]);
            if value < sum + freq {
                hit = Some((index as u32, sum, freq));
                break;
            }
            sum += freq;
        }
        let Some((index, sum, freq)) = hit else {
            return Err(BAD);
        };
        coder.narrow(sum, sum + freq, input)?;
        if let Some((row, column)) = estimator {
            let entry = &mut self.see[row][column];
            if entry.shift < 7 {
                entry.count = entry.count.wrapping_sub(1);
                if entry.count == 0 {
                    entry.sum = entry.sum.wrapping_mul(2);
                    entry.count = 3 << entry.shift;
                    entry.shift += 1;
                }
            }
        }
        let state = context.states + STATE * index;
        self.set_freq(state, freq + 4);
        self.set_total(at, context.total.wrapping_add(4));
        self.run = self.run_reset;
        if freq + 4 > MAX_FREQ {
            return self.rescale(at, context, index).map(Some);
        }
        Ok(Some(state))
    }

    // Halves the frequencies after the one at `index` got too high. Returns
    // where that state ends up.
    fn rescale(&mut self, at: u32, context: &Context, index: u32) -> Decoded<u32> {
        let mut states = [State::default(); 256];
        let n = context.n;
        let states = &mut states[..n as usize];
        let base = context.states;
        let mut sum = 0;
        for (state, offset) in states.iter_mut().zip(0..) {
            *state = self.state(base + STATE * offset);
            if offset == index {
                state.freq += 4;
                state.found = true;
            }
            sum += state.freq as i32;
        }
        let mut escape = i32::from(self.total(at)) + 4 - sum;

        let round = u32::from(self.deficit != 0 || self.frozen);
        let mut total = 0;
        for i in 0..states.len() {
            let mut state = states[i];
            state.freq = (state.freq + round) >> 1;
            total += state.freq as i32;
            let mut place = i;
            while place > 0 && states[place - 1].freq < state.freq {
                states[place] = states[place - 1];
                place -= 1;
            }
            states[place] = state;
        }

        let left = states.len() - states.iter().rev().take_while(|s| s.freq == 0).count();
        let removed = states.len() - left;
        escape += removed as i32;
        let states = &states[..left];
        let units = n.div_ceil(2);
        let mut flags = context.flags;
        if let [state] = states {
            if escape < 1 {
                return Err(BAD);
            }
            let freq = (2 * state.freq as i32 + escape - 1) / escape;
            self.push_free(class_of(units), base);
            self.put_binary(at, flags, *state, freq.min(41) as u32);
            return Ok(at + STATE);
        }

        let mut found = None;
        let mut high = 0;
        for (state, offset) in states.iter().zip(0..) {
            self.put_state(
                base + STATE * offset,
                state.successor,
                state.symbol,
                state.freq,
            );
            high |= high_flag(state.symbol, HAS_HIGH);
            if state.found {
                found = Some(offset);
            }
        }
        let found = found.ok_or(BAD)?;
        let mut base = base;
        if removed > 0 {
            flags = (flags & !HAS_HIGH) | high;
            base = self.shrink(base, units, (left as u32).div_ceil(2));
        }
        total += escape - (escape >> 1);
        self.put_head(at, left as u32, flags | RESCALED, total as u16, base);
        Ok(base + STATE * found)
    }

    // -- updating the model (section 7) --

    #[inline(always)]
    fn find(&self, at: u32, context: &Context, symbol: u8) -> Decoded<(u32, State)> {
        if context.n == 1 {
            return if context.single.symbol == symbol {
                Ok((at + STATE, context.single))
            } else {
                Err(BAD)
            };
        }
        self.run_of_states(context.states, context.n)?
            .chunks_exact(STATE_SIZE)
            .zip(0..)
            .find(|(state, _)| state[4] == symbol)
            .map(|(state, index)| (context.states + STATE * index, parse_state(state)))
            .ok_or(BAD)
    }

    #[inline(always)]
    fn update(
        &mut self,
        start: u32,
        at: u32,
        suffix: u32,
        state: u32,
        record: State,
    ) -> Decoded<()> {
        let State {
            successor,
            symbol,
            freq,
            ..
        } = record;
        if self.deficit == 0 && successor & CONTEXT != 0 {
            self.current = successor ^ CONTEXT;
            return Ok(());
        }

        let mut found = Found {
            context: at,
            suffix,
            state,
            symbol,
            credited: 0,
            credited_suffix: 0,
        };
        if freq < 31 && suffix != 0 {
            let context = self.context(suffix)?;
            let (mut twin, twin_record) = self.find(suffix, &context, symbol)?;
            let twin_freq = twin_record.freq;
            if context.n == 1 {
                if twin_freq < 32 {
                    self.set_freq(twin, twin_freq + 1);
                }
            } else {
                if twin != context.states && twin_freq >= self.state(twin - STATE).freq {
                    self.swap_states(twin, twin - STATE);
                    twin -= STATE;
                }
                if twin_freq < 115 {
                    self.set_freq(twin, twin_freq + 2);
                    self.set_total(suffix, context.total.wrapping_add(2));
                }
            }
            found.credited = twin;
            found.credited_suffix = context.suffix;
        }

        if self.deficit == 0 && successor != 0 {
            let Some(next) = self.build_chain(&found, successor, false)? else {
                return self.restore(start, at, start, successor);
            };
            self.put_u32(state, next | CONTEXT);
            self.current = next;
            return Ok(());
        }

        self.put(self.text, [symbol]);
        self.text += 1;
        if self.text >= self.units_start {
            return self.restore(start, at, start, successor);
        }
        let mut leads_to = self.text;

        let next = if successor & CONTEXT != 0 {
            Some(successor ^ CONTEXT)
        } else if successor != 0 {
            self.build_chain(&found, successor, true)?
        } else {
            self.reduce_order(start, &found, leads_to)?
        };
        let Some(next) = next else {
            return self.restore(start, at, start, successor);
        };
        self.deficit = self.deficit.checked_sub(1).ok_or(BAD)?;
        if self.deficit == 0 {
            leads_to = next | CONTEXT;
            if start != at {
                self.text = self.text.checked_sub(1).ok_or(BAD)?;
            }
        } else if self.frozen {
            leads_to = next | CONTEXT;
            self.text = 0;
            self.deficit = 0;
        }

        if start != at {
            if let Some(failed) = self.add_symbol(start, at, freq, symbol, leads_to)? {
                return self.restore(start, at, failed, next | CONTEXT);
            }
        }
        self.current = next;
        Ok(())
    }

    // 7.2. Every state without a successor gets the text reference `text`.
    // `None`: memory ran out.
    fn reduce_order(&mut self, start: u32, found: &Found, text: u32) -> Decoded<Option<u32>> {
        self.put_u32(found.state, text);
        self.deficit += 1;
        self.list[0] = found.state;
        let mut len = 1;
        let mut at = found.context;
        let mut suffix = found.suffix;
        let mut credited = found.credited;
        let mut end = None;
        while suffix != 0 {
            at = suffix;
            let context = self.context(at)?;
            let (state, record) = if credited != 0 {
                (credited, self.state(credited))
            } else {
                let (state, record) = self.find(at, &context, found.symbol)?;
                if context.n == 1 {
                    if record.freq < 32 {
                        self.set_freq(state, record.freq + 1);
                    }
                } else if record.freq < 115 {
                    self.set_freq(state, record.freq + 2);
                    self.set_total(at, context.total.wrapping_add(2));
                }
                (state, record)
            };
            credited = 0;
            suffix = context.suffix;
            if record.successor != 0 {
                end = Some((state, record.successor));
                break;
            }
            self.put_u32(state, text);
            self.deficit += 1;
            *self.list.get_mut(len).ok_or(BAD)? = state;
            len += 1;
        }

        let mut result = at;
        if let Some((state, successor)) = end {
            if successor & CONTEXT != 0 {
                result = successor ^ CONTEXT;
            } else {
                let nested = Found {
                    context: at,
                    suffix,
                    state,
                    symbol: found.symbol,
                    credited: 0,
                    credited_suffix: 0,
                };
                match self.build_chain(&nested, successor, true)? {
                    Some(built) => result = built,
                    None => return Ok(None),
                }
            }
            if !self.frozen && self.deficit == 1 && found.context == start {
                self.put_u32(found.state, result | CONTEXT);
                self.text = self.text.checked_sub(1).ok_or(BAD)?;
            }
        }
        if self.frozen {
            for index in 0..len {
                self.put_u32(self.list[index], result | CONTEXT);
            }
            self.text = 1;
            self.deficit = 1;
        }
        Ok(Some(result))
    }

    // 7.3: makes the contexts that the text reference `text` stands for.
    // `None`: memory ran out.
    fn build_chain(&mut self, found: &Found, text: u32, with_state: bool) -> Decoded<Option<u32>> {
        let mut len = 0;
        let mut at = found.context;
        let mut suffix = found.suffix;
        let mut credited = found.credited;
        if with_state {
            self.list[0] = found.state;
            len = 1;
        }
        while suffix != 0 {
            at = suffix;
            let (state, successor) = if credited != 0 {
                suffix = found.credited_suffix;
                (credited, self.u32(credited))
            } else {
                let context = self.context(at)?;
                suffix = context.suffix;
                let (state, record) = self.find(at, &context, found.symbol)?;
                if context.n > 1 {
                    if record.freq < 115 {
                        self.set_freq(state, record.freq + 1);
                        self.set_total(at, context.total.wrapping_add(1));
                    }
                } else if record.freq < 24 && self.context(suffix)?.n == 1 {
                    self.set_freq(state, record.freq + 1);
                }
                (state, record.successor)
            };
            credited = 0;
            if successor != text {
                if successor & CONTEXT == 0 {
                    return Err(BAD);
                }
                at = successor ^ CONTEXT;
                break;
            }
            *self.list.get_mut(len).ok_or(BAD)? = state;
            len += 1;
        }
        if len == 0 {
            return Ok(Some(at));
        }

        if text >= self.text {
            return Err(BAD);
        }
        let [symbol] = self.get(text);
        let context = self.context(at)?;
        let (_, twin) = self.find(at, &context, symbol)?;
        let freq = if context.n == 1 {
            twin.freq
        } else {
            // One more than ppmd.md 7.3 has: see the clean-room feedback there.
            let a = twin.freq as i32 - 1;
            let b = i32::from(context.total) - context.n as i32 - a + 1;
            if 2 * a <= b {
                if 5 * a > b { 2 } else { 1 }
            } else if b < 1 {
                return Err(BAD);
            } else {
                (1 + (a + 2 * b - 3) / b) as u32
            }
        };
        let flags = high_flag(found.symbol, LED_BY_HIGH) | high_flag(symbol, HAS_HIGH);
        for index in (0..len).rev() {
            let Some(new) = self.alloc_context() else {
                return Ok(None);
            };
            self.put_u32(new, at);
            self.put(new + 4, [0, flags]);
            self.put_state(new + STATE, text + 1, symbol, freq);
            self.put_u32(self.list[index], new | CONTEXT);
            at = new;
        }
        Ok(Some(at))
    }

    // 7.4. Returns the context at which memory ran out, if any.
    fn add_symbol(
        &mut self,
        start: u32,
        end: u32,
        freq: u32,
        symbol: u8,
        successor: u32,
    ) -> Decoded<Option<u32>> {
        let found = self.context(end)?;
        if found.n < 2 {
            return Err(BAD);
        }
        let others = i32::from(found.total) - found.n as i32 - (freq as i32 - 1);
        let mut at = start;
        while at != end {
            let context = self.context(at)?;
            let n = context.n;
            let mut total = i32::from(context.total);
            let mut base = context.states;
            if n >= 256 || context.suffix == 0 {
                return Err(BAD);
            }
            if n >= 2 {
                if n % 2 == 0 {
                    let Some(grown) = self.grow(base, n / 2) else {
                        return Ok(Some(at));
                    };
                    base = grown;
                }
                total += i32::from(3 * n - 1 < found.n);
            } else {
                let Some(block) = self.alloc_block(0) else {
                    return Ok(Some(at));
                };
                base = block;
                let single = context.single;
                let own = if single.freq < 30 {
                    2 * single.freq
                } else {
                    120
                };
                self.put_state(base, single.successor, single.symbol, own);
                total = (own + self.seed) as i32 + i32::from(found.n > 3);
            }

            let cf = 2 * freq as i32 * (total + 6);
            let sf = others + total;
            let (new_freq, added) = if cf <= sf {
                (1, 4)
            } else if cf < 4 * sf {
                (2, 4)
            } else if cf < 6 * sf {
                (3, 4)
            } else if cf <= 9 * sf {
                (4, 4)
            } else if cf <= 12 * sf {
                (5, 5)
            } else if cf <= 15 * sf {
                (6, 6)
            } else {
                (7, 7)
            };
            self.put_state(base + STATE * n, successor, symbol, new_freq);
            let flags = context.flags | high_flag(symbol, HAS_HIGH);
            self.put_head(at, n + 1, flags, (total + added) as u16, base);
            at = context.suffix;
        }
        Ok(None)
    }

    // -- restoration (section 9) --

    // `failed` is the context up to which the symbol was added, `next` the
    // successor known so far.
    #[cold]
    #[inline(never)]
    fn restore(&mut self, start: u32, end: u32, failed: u32, next: u32) -> Decoded<()> {
        self.text = 0;
        if self.restoration == Restoration::Restart {
            return self.start();
        }
        let mut at = start;
        while at != failed {
            let context = self.context(at)?;
            let n = context.n - 1;
            if n == 0 || context.suffix == 0 {
                return Err(BAD);
            }
            if n == 1 {
                let state = self.state(context.states);
                self.release_unit(context.states);
                self.put_binary(at, context.flags, state, (state.freq + 11) >> 3);
            } else {
                self.refresh(at, &context, n, context.total, false)?;
            }
            at = context.suffix;
        }
        while at != end {
            let context = self.context(at)?;
            if context.suffix == 0 {
                return Err(BAD);
            }
            if context.n == 1 {
                let freq = context.single.freq;
                self.set_freq(at + STATE, freq - freq / 2);
            } else {
                let total = context.total.wrapping_add(4);
                self.set_total(at, total);
                if u32::from(total) > 124 + 4 * context.n {
                    self.refresh(at, &context, context.n, total, true)?;
                }
            }
            at = context.suffix;
        }

        if self.frozen {
            if next & CONTEXT == 0 {
                return Err(BAD);
            }
            self.current = next ^ CONTEXT;
            if self.free_counts[1] % 2 == 0 {
                self.merge_countdown += 1;
            }
            return Ok(());
        }
        let mut contexts = self.size / UNIT;
        if self.restoration == Restoration::Freeze {
            self.prune(self.root, 0, &mut contexts)?;
            self.frozen = true;
        } else {
            if self.used_memory() < self.size / 2 {
                return self.start();
            }
            // Two passes take away at least one level of the tree.
            let mut passes = 2 * self.max_order + 8;
            loop {
                contexts = self.size / UNIT;
                self.cut_off(self.root, 0, &mut contexts)?;
                self.reclaim_text();
                if self.used_memory() <= 3 * (self.size / 4) {
                    break;
                }
                passes = passes.checked_sub(1).ok_or(BAD)?;
                if self.fault {
                    return Err(BAD);
                }
            }
        }
        self.current = self.root;
        self.merge_countdown = 0;
        self.deficit = self.max_order;
        Ok(())
    }

    // 9.4: keeps the first `n` states of what `context` was read from.
    fn refresh(
        &mut self,
        at: u32,
        context: &Context,
        n: u32,
        total: u16,
        halve: bool,
    ) -> Decoded<()> {
        let base = self.shrink(context.states, context.n.div_ceil(2), n.div_ceil(2));
        let shift = u32::from(halve);
        let kept = if halve { RESCALED } else { 0 };
        let mut flags = context.flags & (LED_BY_HIGH | kept);
        let mut sum = 0;
        let mut new_sum = 0;
        for index in 0..n {
            let [symbol, freq] = self.get(base + STATE * index + 4);
            flags |= high_flag(symbol, HAS_HIGH);
            let new = (u32::from(freq) + shift) >> shift;
            self.set_freq(base + STATE * index, new);
            sum += i32::from(freq);
            new_sum += new as i32;
        }
        let escape = i32::from(total) - sum;
        if escape < 0 {
            return Err(BAD);
        }
        let total = new_sum + ((escape + shift as i32) >> shift);
        self.put_head(at, n, flags, total as u16, base);
        Ok(())
    }

    // In 9.3 a context given back to the text side earlier in the same walk
    // counts as no successor, as an address below US would be text.
    fn leads_to_context(&self, successor: u32) -> bool {
        successor & CONTEXT != 0 && successor ^ CONTEXT >= self.units_start
    }

    // 9.3 for one successor; whether it is still there afterwards.
    fn cut_successor(&mut self, state: u32, depth: u32, contexts: &mut u32) -> Decoded<bool> {
        let successor = self.u32(state);
        if depth < self.max_order && self.cut_off(successor ^ CONTEXT, depth + 1, contexts)? {
            return Ok(true);
        }
        self.put_u32(state, 0);
        Ok(false)
    }

    // 9.3. Returns whether the context is kept. `contexts` limits the visits
    // in case the contexts do not form a tree.
    fn cut_off(&mut self, at: u32, depth: u32, contexts: &mut u32) -> Decoded<bool> {
        *contexts = contexts.checked_sub(1).ok_or(BAD)?;
        let mut context = self.context(at)?;
        if context.n == 1 {
            if self.leads_to_context(context.single.successor)
                && (self.cut_successor(at + STATE, depth, contexts)? || depth <= 9)
            {
                return Ok(true);
            }
            self.release_unit(at);
            return Ok(false);
        }

        let n = context.n;
        let units = n.div_ceil(2);
        let class = class_of(units);
        let base = context.states;
        let top = self.free[class];
        if base <= self.units_start.saturating_add(1 << 14) && top != 0 && base <= top {
            if let Some(to) = self.pop_free(class) {
                self.copy_units(base, to, units);
                if base == self.units_start {
                    self.units_start += UNIT * class_units(class);
                } else {
                    self.push_free(class, base);
                }
                context.states = to;
                self.put_u32(at + 8, to);
            }
        }
        let base = context.states;

        let mut kept = n;
        for index in (0..n).rev() {
            let state = base + STATE * index;
            if self.leads_to_context(self.u32(state)) {
                self.cut_successor(state, depth, contexts)?;
            } else {
                kept -= 1;
                self.put_u32(state, 0);
                self.swap_states(state, base + STATE * kept);
            }
        }
        if kept == n || depth == 0 {
            return Ok(true);
        }
        match kept {
            0 => {
                self.push_free(class, base);
                self.release_unit(at);
                return Ok(false);
            }
            1 => {
                let state = self.state(base);
                self.push_free(class, base);
                self.put_binary(at, context.flags, state, (state.freq + 11) >> 3);
            }
            _ => {
                let halve = u32::from(context.total) > 16 * (kept - 1);
                self.refresh(at, &context, kept, context.total, halve)?;
            }
        }
        Ok(true)
    }

    // 9.5: moves the start of the units past the free blocks there.
    fn reclaim_text(&mut self) {
        let mut taken = [0u32; CLASSES];
        while self.units_start <= self.size - UNIT
            && !(self.low..self.high).contains(&self.units_start)
            && self.u32(self.units_start) == FREE
        {
            let [class] = self.get(self.units_start + 8);
            let class = usize::from(class).min(CLASSES - 1);
            taken[class] += 1;
            self.units_start += UNIT * class_units(class);
        }
        for (class, taken) in taken.into_iter().enumerate() {
            let mut left = taken;
            let mut last = None;
            let mut at = self.free[class];
            while left > 0 && at != 0 {
                let next = self.u32(at + 4);
                if at >= self.units_start {
                    last = Some(at);
                } else {
                    left -= 1;
                    match last {
                        Some(last) => self.put_u32(last + 4, next),
                        None => self.free[class] = next,
                    }
                }
                at = next;
            }
            self.free_counts[class] = self.free_counts[class].wrapping_sub(taken);
        }
    }

    // 9.6. Returns whether the context is kept.
    fn prune(&mut self, at: u32, depth: u32, contexts: &mut u32) -> Decoded<bool> {
        *contexts = contexts.checked_sub(1).ok_or(BAD)?;
        let context = self.context(at)?;
        let base = if context.n == 1 {
            at + STATE
        } else {
            context.states
        };
        let mut leads_on = false;
        for index in (0..context.n).rev() {
            let state = base + STATE * index;
            let successor = self.u32(state);
            leads_on = successor & CONTEXT != 0
                && depth < self.max_order
                && self.prune(successor ^ CONTEXT, depth + 1, contexts)?;
            if !leads_on {
                self.put_u32(state, 0);
            }
        }
        if context.n > 1 || leads_on {
            return Ok(true);
        }
        // Units freed in this pass are the only free ones that contexts
        // still refer to.
        let given_back = self.u32(context.suffix) == FREE;
        if given_back || self.context(context.suffix)?.n == 1 {
            self.push_free(0, at);
            return Ok(false);
        }
        Ok(true)
    }
}

pub(super) struct Ppmd<'a> {
    input: Input<'a>,
    model: Model,
    coder: Option<RangeDecoder>,
    ended: bool,
}

impl<'a> Ppmd<'a> {
    pub(super) fn new(input: Input<'a>, parameters: &str) -> Decoded<Self> {
        let mut order = 10;
        let mut memory = 48 << 20;
        let mut method = 0;
        for parameter in parameters.split(':').filter(|text| !text.is_empty()) {
            let value = parameter.get(1..).unwrap_or_default();
            let known = if let Some(number) = integer(parameter) {
                order = number;
                true
            } else if let Some(value) = parameter.strip_prefix("mem") {
                size(value).map(|size| memory = size).is_some()
            } else {
                match parameter.as_bytes()[0] {
                    b'o' => integer(value).map(|number| order = number),
                    b'm' => size(value).map(|size| memory = size),
                    b'r' if value.is_empty() => {
                        method = 1;
                        Some(())
                    }
                    b'r' => integer(value).map(|number| method = number),
                    b'c' => integer(value)
                        .map(u64::from)
                        .or_else(|| size(value))
                        .map(|_| ()),
                    _ => size(parameter).map(|size| memory = size),
                }
                .is_some()
            };
            if !known {
                return Err(UNSUPPORTED);
            }
        }
        let restoration = match method {
            0 => Restoration::Restart,
            1 if memory >= MIN_CUT_OFF_MEMORY => Restoration::CutOff,
            2 => Restoration::Freeze,
            _ => return Err(UNSUPPORTED),
        };
        if !(2..=MAX_ORDER).contains(&order) || !(MIN_MEMORY..=MAX_MEMORY).contains(&memory) {
            return Err(UNSUPPORTED);
        }
        input.work().charge(memory / MEMORY_WORK)?;
        Ok(Self {
            input,
            model: Model::new(memory as u32, order, restoration)?,
            coder: None,
            ended: false,
        })
    }

    pub(super) fn next(&mut self, out: &mut Vec<u8>) -> Decoded<bool> {
        if self.ended {
            return Ok(false);
        }
        if self.coder.is_none() {
            self.coder = Some(RangeDecoder::new(&mut self.input)?);
        }
        let coder = self.coder.as_mut().ok_or(BAD)?;
        while out.len() < PIECE {
            let Some(byte) = self.model.decode(coder, &mut self.input)? else {
                self.ended = true;
                if !self.input.peek()?.is_empty() {
                    return Err(BAD);
                }
                break;
            };
            out.push(byte);
        }
        Ok(true)
    }
}
