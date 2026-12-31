// Method 0, a relative of PPMd variant G (brimstone.md; section numbers refer
// to it).

use crate::compat::Vec;

#[cfg(feature = "edit")]
use super::range::CarryEncoder;
use super::range::{CarryCoder, CarryCoding, Input};
use super::{CodecError, reserve};

const MIN_ORDER: u8 = 2;
const MIN_MEMORY_BITS: u8 = 12;
const MAX_MEMORY_BITS: u8 = 28;
const UNIT: u32 = 12;

const NONE: u32 = u32::MAX;
// In a place: the state is inside the context with this number, not in
// `Memory::states`.
const INNER: u32 = 1 << 31;

const MAX_FREQUENCY: u8 = 124;
const BINARY_TOTAL: u32 = 16_384;
const EMPTIED: [u16; 16] = [
    0x3CDD, 0x1F3F, 0x59BF, 0x48F3, 0x5FFB, 0x5545, 0x63D1, 0x5D9D, //
    0x64A1, 0x5ABC, 0x6632, 0x6051, 0x68F6, 0x549B, 0x6BCA, 0x3AB0,
];
const ESCAPE_SHARES: [u16; 16] = [25, 14, 9, 7, 5, 5, 4, 4, 4, 3, 3, 3, 2, 2, 2, 2];

// Block sizes in units (3.2).
const SIZES: usize = 38;
const SIZE: [u8; SIZES] = {
    let mut sizes = [0; SIZES];
    let first = [1, 2, 3, 4, 6, 8, 10, 12, 15, 18, 21, 24];
    let mut index = 0;
    while index < SIZES {
        sizes[index] = if index < first.len() {
            first[index]
        } else {
            28 + 4 * (index - first.len()) as u8
        };
        index += 1;
    }
    sizes
};
// The smallest size that holds this many units.
const CLASS: [u8; 129] = {
    let mut classes = [0; 129];
    let mut units = 1;
    let mut class = 0;
    while units < classes.len() {
        if units > SIZE[class as usize] as usize {
            class += 1;
        }
        classes[units] = class;
        units += 1;
    }
    classes
};

enum Stop {
    // The model memory is used up: start again.
    Full,
    Codec(CodecError),
}

impl From<CodecError> for Stop {
    fn from(error: CodecError) -> Self {
        Self::Codec(error)
    }
}

type Step<T> = Result<T, Stop>;

const BROKEN: Stop = Stop::Codec(CodecError::Corrupt("brimstone: damaged data"));

#[derive(Clone, Copy, Default)]
struct State {
    next: u32,
    symbol: u8,
    frequency: u8,
}

#[derive(Clone, Copy)]
struct Context {
    suffix: u32,
    // Number of states: 0 if raw, 1 if binary.
    len: u16,
    total: u16,
    // The state of a binary or raw context. In a full one `next` is the
    // position of the first state in `Memory::states`.
    inner: State,
}

const fn units(len: usize) -> usize {
    len.div_ceil(2)
}

// Units are only counted as the encoder does. Contexts are never given back,
// so they are stored apart, and both stores grow with use.
struct Memory {
    contexts: Vec<Context>,
    // Two for each unit below `low`.
    states: Vec<State>,
    capacity: u32,
    low: u32,
    high: u32,
    // First free block of each size, linked by its first state.
    free: [u32; SIZES],
}

impl Memory {
    fn new(bits: u8) -> Self {
        Self {
            contexts: Vec::new(),
            states: Vec::new(),
            capacity: (1 << bits) / UNIT,
            low: 0,
            high: 0,
            free: [NONE; SIZES],
        }
    }

    fn clear(&mut self) {
        self.contexts.clear();
        self.low = 0;
        self.high = self.capacity;
        self.free = [NONE; SIZES];
    }

    #[inline(always)]
    fn put(&mut self, class: usize, block: u32) {
        self.states[block as usize * 2].next = self.free[class];
        self.free[class] = block;
    }

    #[inline(always)]
    fn take(&mut self, class: usize) -> Option<u32> {
        let block = self.free[class];
        if block == NONE {
            return None;
        }
        self.free[class] = self.states[block as usize * 2].next;
        Some(block)
    }

    // Frees what is behind the first `kept` size of a block.
    fn split(&mut self, block: u32, size: usize, kept: usize) {
        let kept = SIZE[kept];
        let rest = usize::from(SIZE[size] - kept);
        let block = block + u32::from(kept);
        let class = usize::from(CLASS[rest]);
        if usize::from(SIZE[class]) == rest {
            self.put(class, block);
        } else {
            let first = SIZE[class - 1];
            self.put(class - 1, block);
            let left = rest - usize::from(first);
            self.put(usize::from(CLASS[left]), block + u32::from(first));
        }
    }

    // Returns the first unit.
    fn allocate(&mut self, class: usize) -> Step<u32> {
        if let Some(block) = self.take(class) {
            return Ok(block);
        }
        let size = u32::from(SIZE[class]);
        if size <= self.high - self.low {
            let block = self.low;
            self.low += size;
            let needed = self.low as usize * 2;
            if let Some(more) = needed.checked_sub(self.states.len()) {
                reserve(&mut self.states, more)?;
                self.states.resize(needed, State::default());
            }
            return Ok(block);
        }
        for larger in class + 1..SIZES {
            if let Some(block) = self.take(larger) {
                self.split(block, larger, class);
                return Ok(block);
            }
        }
        Err(Stop::Full)
    }

    fn add_context(&mut self, context: Context) -> Step<u32> {
        if self.high > self.low {
            self.high -= 1;
        } else {
            self.allocate(0)?;
        }
        reserve(&mut self.contexts, 1)?;
        self.contexts.push(context);
        Ok(self.contexts.len() as u32 - 1)
    }

    // Makes room for one more state in a full context.
    #[inline(always)]
    fn grow(&mut self, context: u32) -> Step<()> {
        let Context { len, inner, .. } = self.contexts[context as usize];
        let len = usize::from(len);
        if len >= 256 {
            return Err(BROKEN);
        }
        let old = usize::from(CLASS[units(len)]);
        let new = usize::from(CLASS[units(len + 1)]);
        if old != new {
            let block = self.allocate(new)?;
            let from = inner.next as usize;
            self.states
                .copy_within(from..from + len, block as usize * 2);
            self.put(old, inner.next / 2);
            self.contexts[context as usize].inner.next = block * 2;
        }
        Ok(())
    }

    fn shrink(&mut self, context: u32, old_len: usize, len: usize) {
        let old = usize::from(CLASS[units(old_len)]);
        let new = usize::from(CLASS[units(len)]);
        if old == new {
            return;
        }
        let from = self.contexts[context as usize].inner.next;
        if let Some(block) = self.take(new) {
            let to = block * 2;
            let from = from as usize;
            self.states.copy_within(from..from + len, to as usize);
            self.put(old, from as u32 / 2);
            self.contexts[context as usize].inner.next = to;
        } else {
            self.split(from / 2, old, new);
        }
    }

    #[inline(always)]
    fn context(&self, context: u32) -> &Context {
        &self.contexts[context as usize]
    }

    #[inline(always)]
    fn state(&self, place: u32) -> State {
        if place & INNER == 0 {
            self.states[place as usize]
        } else {
            self.contexts[(place & !INNER) as usize].inner
        }
    }

    #[inline(always)]
    fn state_mut(&mut self, place: u32) -> &mut State {
        if place & INNER == 0 {
            &mut self.states[place as usize]
        } else {
            &mut self.contexts[(place & !INNER) as usize].inner
        }
    }

    // Place of the state with this symbol.
    #[inline(always)]
    fn find(&self, context: u32, symbol: u8) -> Step<u32> {
        let &Context { len, inner, .. } = self.context(context);
        if len == 1 && inner.symbol == symbol {
            return Ok(context | INNER);
        }
        if len < 2 {
            return Err(BROKEN);
        }
        let first = inner.next as usize;
        self.states[first..first + usize::from(len)]
            .iter()
            .position(|state| state.symbol == symbol)
            .map(|index| inner.next + index as u32)
            .ok_or(BROKEN)
    }
}

#[derive(Clone, Copy)]
struct Estimator {
    sum: u16,
    shift: u8,
    countdown: u8,
}

// Where the new contexts start (6.2).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Chain {
    All,
    SkipFound,
    SkipTwo,
}

struct Model {
    memory: Memory,
    order: u32,
    current: u32,
    start: u32,
    tip: u32,
    drop: u32,
    hit: bool,
    escape_share: u16,
    binary: [[u16; 16]; 128],
    estimators: [[Estimator; 8]; 43],
    // 0 for a symbol excluded in this step, else all bits.
    masks: [u8; 256],
    // States of the context last escaped from, 0 if none in this symbol.
    escaped: u16,
    chain: Vec<u32>,
}

impl Model {
    fn new(order: u8, memory_bits: u8) -> Self {
        Self {
            memory: Memory::new(memory_bits),
            order: u32::from(order),
            current: 0,
            start: 0,
            tip: 0,
            drop: 0,
            hit: false,
            escape_share: 0,
            binary: [[0; 16]; 128],
            estimators: [[Estimator {
                sum: 0,
                shift: 0,
                countdown: 0,
            }; 8]; 43],
            masks: [u8::MAX; 256],
            escaped: 0,
            chain: Vec::new(),
        }
    }

    // Section 4.
    fn restart(&mut self) -> Step<()> {
        self.memory.clear();
        self.hit = false;
        self.drop = 1;
        let mut context = self.memory.add_context(Context {
            suffix: NONE,
            len: 256,
            total: 385,
            inner: State::default(),
        })?;
        let block = self.memory.allocate(SIZES - 1)?;
        let mut place = block * 2;
        self.memory.contexts[context as usize].inner.next = place;
        for (symbol, state) in self.memory.states[place as usize..][..256]
            .iter_mut()
            .enumerate()
        {
            *state = State {
                next: NONE,
                symbol: symbol as u8,
                frequency: if symbol < 128 { 2 } else { 1 },
            };
        }
        for level in 1..=self.order {
            let raw = level == self.order;
            let next = self.memory.add_context(Context {
                suffix: if raw { NONE } else { context },
                len: u16::from(!raw),
                total: 0,
                inner: State {
                    next: NONE,
                    symbol: 0,
                    frequency: 1,
                },
            })?;
            self.memory.state_mut(place).next = next;
            place = next | INNER;
            if raw {
                self.tip = next;
            } else {
                context = next;
            }
        }
        self.current = context;
        self.start = context;
        for (row, entries) in self.binary.iter_mut().enumerate() {
            *entries = EMPTIED.map(|k| BINARY_TOTAL as u16 - k / (row as u16 + 2));
        }
        for (row, estimators) in self.estimators.iter_mut().enumerate() {
            *estimators = [Estimator {
                sum: (4 * row as u16 + 10) * 8,
                shift: 3,
                countdown: 3,
            }; 8];
        }
        Ok(())
    }

    // Codes the next symbol, or `None` at the end of the data, and returns the
    // place of its state.
    #[inline(always)]
    fn next(&mut self, coder: &mut impl CarryCoding, wanted: Option<u8>) -> Step<Option<u32>> {
        let mut found = match self.memory.context(self.current).len {
            0 => return Err(BROKEN),
            1 => self.next_binary(coder, wanted)?,
            _ => self.next_full(coder, wanted)?,
        };
        while found.is_none() {
            loop {
                self.drop += 1;
                self.current = self.memory.context(self.current).suffix;
                if self.current == NONE {
                    return Ok(None);
                }
                if self.memory.context(self.current).len != self.escaped {
                    break;
                }
            }
            found = self.next_masked(coder, wanted)?;
        }
        Ok(found)
    }

    // Section 5.2.
    #[inline(always)]
    fn next_binary(
        &mut self,
        coder: &mut impl CarryCoding,
        wanted: Option<u8>,
    ) -> Step<Option<u32>> {
        let context = &mut self.memory.contexts[self.current as usize];
        let suffix = context.suffix as usize;
        let state = context.inner;
        let others = self.memory.contexts.get(suffix).ok_or(BROKEN)?.len;
        let column = match others {
            0..=6 => 2 * usize::from(others.max(1)) - 2,
            7..=50 => 12,
            _ => 14,
        };
        let entry = usize::from(state.frequency)
            .checked_sub(1)
            .and_then(|row| self.binary.get_mut(row))
            .ok_or(BROKEN)?;
        let entry = &mut entry[column + usize::from(self.hit)];
        let zero = u32::from(*entry);
        let change = (*entry + 32) / 128;
        let start = || {
            if wanted == Some(state.symbol) {
                0
            } else {
                zero
            }
        };
        if coder.slot(BINARY_TOTAL, start)? < zero {
            coder.narrow(0, zero)?;
            *entry += 128 - change;
            self.hit = true;
            if state.frequency < 128 {
                self.memory.contexts[self.current as usize].inner.frequency += 1;
            }
            return Ok(Some(self.current | INNER));
        }
        coder.narrow(zero, BINARY_TOTAL - zero)?;
        *entry -= change;
        self.escape_share = ESCAPE_SHARES[usize::from(*entry / 1024)];
        self.hit = false;
        self.escaped = 1;
        self.masks[usize::from(state.symbol)] = 0;
        Ok(None)
    }

    // Section 5.3.
    #[inline(always)]
    fn next_full(&mut self, coder: &mut impl CarryCoding, wanted: Option<u8>) -> Step<Option<u32>> {
        let context = &mut self.memory.contexts[self.current as usize];
        let total = u32::from(context.total);
        let place = context.inner.next;
        let first = place as usize;
        let states = &mut self.memory.states[first..first + usize::from(context.len)];
        let slot = coder.slot(total, || {
            let before = states
                .iter()
                .take_while(|state| wanted != Some(state.symbol));
            before.map(|state| u32::from(state.frequency)).sum()
        })?;
        let mut start = 0;
        for index in 0..states.len() {
            let frequency = states[index].frequency;
            let end = start + u32::from(frequency);
            if slot >= end {
                start = end;
                continue;
            }
            coder.narrow(start, u32::from(frequency))?;
            self.hit = index == 0 && 2 * u32::from(frequency) > total;
            states[index].frequency += 4;
            context.total = context.total.wrapping_add(4);
            let mut index = index;
            if index > 0 && states[index].frequency > states[index - 1].frequency {
                states.swap(index, index - 1);
                index -= 1;
            } else if index > 0 {
                return Ok(Some(place + index as u32));
            }
            let place = place + index as u32;
            return Ok(Some(if states[index].frequency > MAX_FREQUENCY {
                self.rescale(place)
            } else {
                place
            }));
        }
        coder.narrow(start, total - start)?;
        self.hit = false;
        self.escaped = context.len;
        for state in states {
            self.masks[usize::from(state.symbol)] = 0;
        }
        Ok(None)
    }

    // Section 5.4.
    #[inline(always)]
    fn next_masked(
        &mut self,
        coder: &mut impl CarryCoding,
        wanted: Option<u8>,
    ) -> Step<Option<u32>> {
        let &Context {
            suffix,
            len,
            total,
            inner,
        } = self.memory.context(self.current);
        let left = match len.checked_sub(self.escaped) {
            Some(left) if left > 0 && len > 1 => usize::from(left),
            _ => return Err(BROKEN),
        };
        let mut estimator = None;
        let mut share = 1;
        if len < 256 {
            let suffix_len = self.memory.contexts.get(suffix as usize).ok_or(BROKEN)?.len;
            let row = match left - 1 {
                more @ 0..4 => more,
                more @ 4..12 => 4 + (more - 4) / 2,
                more @ 12..44 => 8 + (more - 12) / 4,
                more => 16 + (more - 44) / 8,
            };
            let column = usize::from(left + usize::from(len) < usize::from(suffix_len))
                + 2 * usize::from(u32::from(total) < 11 * u32::from(len))
                + 4 * usize::from(usize::from(self.escaped) > left);
            let entry = &mut self.estimators[row][column];
            let mean = entry.sum >> entry.shift;
            entry.sum -= mean;
            share = u32::from(mean % 1024).max(1);
            estimator = Some(entry);
        }

        let first = inner.next as usize;
        let states = &mut self.memory.states[first..first + usize::from(len)];
        let masks = &self.masks;
        let open = |state: &State| u32::from(state.frequency & masks[usize::from(state.symbol)]);
        let known: u32 = states.iter().map(open).sum();
        let slot = coder.slot(known + share, || {
            let before = states
                .iter()
                .take_while(|state| wanted != Some(state.symbol));
            before.map(open).sum()
        })?;
        if slot >= known {
            coder.narrow(known, share)?;
            if let Some(estimator) = estimator {
                estimator.sum = estimator.sum.wrapping_add((known + share) as u16);
            }
            self.escaped = len;
            for state in states {
                self.masks[usize::from(state.symbol)] = 0;
            }
            return Ok(None);
        }

        let mut start = 0;
        let mut index = 0;
        loop {
            let end = start + open(states.get(index).ok_or(BROKEN)?);
            if slot < end {
                break;
            }
            start = end;
            index += 1;
        }
        let state = &mut states[index];
        coder.narrow(start, u32::from(state.frequency))?;
        if let Some(estimator) = estimator.filter(|estimator| estimator.shift < 7) {
            estimator.countdown -= 1;
            if estimator.countdown == 0 {
                estimator.sum = estimator.sum.wrapping_mul(2);
                estimator.countdown = 3 << estimator.shift;
                estimator.shift += 1;
            }
        }
        state.frequency += 4;
        let place = inner.next + index as u32;
        let rescale = state.frequency > MAX_FREQUENCY;
        self.memory.contexts[self.current as usize].total = total.wrapping_add(4);
        Ok(Some(if rescale { self.rescale(place) } else { place }))
    }

    // Section 5.5. Returns the new place of the state at `found`.
    #[cold]
    fn rescale(&mut self, found: u32) -> u32 {
        let context = &mut self.memory.contexts[self.current as usize];
        let len = usize::from(context.len);
        let first = context.inner.next as usize;
        let states = &mut self.memory.states[first..first + len];
        states[found as usize - first].frequency += 4;
        let mut rest = u32::from(context.total) + 4;
        let round = u8::from(self.drop > 0);
        let mut sum = 0;
        for index in 0..len {
            let mut state = states[index];
            rest = rest.wrapping_sub(u32::from(state.frequency));
            state.frequency = (state.frequency + round) / 2;
            sum += u32::from(state.frequency);
            let mut to = index;
            while to > 0 && states[to - 1].frequency < state.frequency {
                states[to] = states[to - 1];
                to -= 1;
            }
            states[to] = state;
        }
        let zeros = states
            .iter()
            .rev()
            .take_while(|state| state.frequency == 0)
            .count();
        if zeros > 0 {
            rest = rest.wrapping_add(zeros as u32);
            let left = len - zeros;
            context.len = left as u16;
            if left == 1 {
                let mut state = states[0];
                loop {
                    state.frequency = state.frequency.div_ceil(2);
                    rest /= 2;
                    if rest <= 1 {
                        break;
                    }
                }
                context.inner = state;
                self.memory
                    .put(usize::from(CLASS[units(len)]), first as u32 / 2);
                return self.current | INNER;
            }
        }
        context.total = (sum + rest.div_ceil(2)) as u16;
        if zeros > 0 {
            self.memory.shrink(self.current, len, len - zeros);
        }
        self.memory.context(self.current).inner.next
    }

    // Goes on to the context for the next symbol (5.1 step 4).
    #[inline(always)]
    fn advance(&mut self, found: u32) -> Step<()> {
        if self.escaped > 0 {
            self.escaped = 0;
            self.masks = [u8::MAX; 256];
        }
        let next = self.memory.state(found).next;
        if self.drop == 0 {
            if next == NONE {
                return Err(BROKEN);
            }
            if self.memory.context(next).len > 0 {
                self.current = next;
                self.start = next;
                return Ok(());
            }
        }
        self.update(found)
    }

    // Section 6.
    fn update(&mut self, found: u32) -> Step<()> {
        let State {
            next: successor,
            symbol,
            frequency,
        } = self.memory.state(found);
        let suffix = self.memory.context(self.current).suffix;
        let mut credited = None;
        if frequency < 31 && suffix != NONE {
            credited = Some(self.credit(suffix, symbol)?);
        }

        if self.drop == 0 {
            self.build_chain(found, successor, Chain::SkipTwo, None)?;
            self.current = self.memory.state(found).next;
            self.start = self.current;
            return Ok(());
        }
        self.drop -= 1;
        let (tip, chain) = if self.drop == 0 {
            if successor == NONE {
                return Err(BROKEN);
            }
            (successor, Chain::SkipFound)
        } else {
            let raw = self.memory.add_context(Context {
                suffix: NONE,
                len: 0,
                total: 0,
                inner: State {
                    next: NONE,
                    symbol: 0,
                    frequency: 0,
                },
            })?;
            (raw, Chain::All)
        };
        let last = &mut self.memory.contexts[self.tip as usize];
        if last.len == 0 {
            last.inner.symbol = symbol;
            last.inner.next = tip;
        }

        self.add_symbol(symbol, frequency, tip)?;

        if successor == NONE {
            self.memory.state_mut(found).next = tip;
            self.drop += 1;
        } else {
            if self.memory.context(successor).len == 0 {
                self.build_chain(found, successor, chain, credited)?;
            }
            self.current = self.memory.state(found).next;
        }
        self.start = self.current;
        self.tip = tip;
        Ok(())
    }

    // Section 6.1. Returns the place of the credited state.
    #[inline(always)]
    fn credit(&mut self, suffix: u32, symbol: u8) -> Step<u32> {
        let mut place = self.memory.find(suffix, symbol)?;
        if place & INNER != 0 {
            let state = self.memory.state_mut(place);
            if state.frequency < 32 {
                state.frequency += 1;
            }
            return Ok(place);
        }
        let context = &mut self.memory.contexts[suffix as usize];
        let states = &mut self.memory.states;
        let mut at = place as usize;
        if place > context.inner.next && states[at].frequency >= states[at - 1].frequency {
            states.swap(at, at - 1);
            at -= 1;
            place -= 1;
        }
        if states[at].frequency < 108 {
            states[at].frequency += 2;
            context.total = context.total.wrapping_add(2);
        }
        Ok(place)
    }

    // Section 6.3.
    #[inline(always)]
    fn add_symbol(&mut self, symbol: u8, frequency: u8, next: u32) -> Step<()> {
        if self.start == self.current {
            return Ok(());
        }
        let &Context { len, total, .. } = self.memory.context(self.current);
        if len < 2 {
            return Err(BROKEN);
        }
        let final_len = u32::from(len);
        let frequency = i32::from(frequency);
        let others = i32::from(total) - i32::from(len) - (frequency - 1);

        let mut at = self.start;
        while at != self.current {
            let &Context { suffix, len, .. } =
                self.memory.contexts.get(at as usize).ok_or(BROKEN)?;
            let len = u32::from(len);
            let mut added = 0;
            match len {
                0 => return Err(BROKEN),
                1 => {
                    let place = self.memory.allocate(0)? * 2;
                    let context = &mut self.memory.contexts[at as usize];
                    let mut state = context.inner;
                    state.frequency = if state.frequency < 30 {
                        2 * state.frequency
                    } else {
                        120
                    };
                    self.memory.states[place as usize] = state;
                    context.inner.next = place;
                    context.total =
                        u16::from(state.frequency) + self.escape_share + u16::from(final_len > 3);
                }
                _ => {
                    if len % 2 == 0 {
                        self.memory.grow(at)?;
                    }
                    let total = u32::from(self.memory.context(at).total);
                    if 4 * len <= final_len && total <= 8 * len {
                        added = 2;
                    }
                    added += u16::from(2 * len < final_len);
                }
            }
            let context = &mut self.memory.contexts[at as usize];
            context.total = context.total.wrapping_add(added);
            let total = i32::from(context.total);
            let product = 2 * frequency * (total + 6);
            let weight = others + total;
            let (share, added) = match () {
                () if product >= 15 * weight => (7, 7),
                () if product >= 12 * weight => (6, 6),
                () if product >= 9 * weight => (5, 5),
                () if product >= 6 * weight => (4, 4),
                () if product >= 4 * weight => (3, 3),
                () if product > weight => (2, 3),
                () => (1, 3),
            };
            context.total = context.total.wrapping_add(added);
            context.len += 1;
            self.memory.states[(context.inner.next + len) as usize] = State {
                next,
                symbol,
                frequency: share,
            };
            at = suffix;
        }
        Ok(())
    }

    // Section 6.4. `raw` is the successor of the state at `found`.
    #[inline(always)]
    fn build_chain(
        &mut self,
        found: u32,
        raw: u32,
        mode: Chain,
        credited: Option<u32>,
    ) -> Step<()> {
        self.chain.clear();
        let base = self.collect_chain(found, raw, mode, credited)?;
        let Some(&Context {
            len, total, inner, ..
        }) = self.memory.contexts.get(base as usize)
        else {
            return Err(BROKEN);
        };
        let State { symbol, next, .. } = self.memory.context(raw).inner;
        let frequency = if len == 1 {
            inner.frequency
        } else {
            let place = self.memory.find(base, symbol)?;
            let high = u32::from(self.memory.state(place).frequency.saturating_sub(1));
            let rest = u32::from(total)
                .checked_sub(u32::from(len) + high)
                .filter(|&rest| rest > 0)
                .ok_or(BROKEN)?;
            let share = if 2 * high <= rest {
                1 + u32::from(5 * high > rest)
            } else {
                1 + (2 * high + 3 * rest - 1) / (2 * rest)
            };
            share as u8
        };
        let inner = State {
            next,
            symbol,
            frequency,
        };
        self.memory.contexts[raw as usize].inner = inner;

        let mut suffix = base;
        while let Some(place) = self.chain.pop() {
            suffix = self.memory.add_context(Context {
                suffix,
                len: 1,
                total: 0,
                inner,
            })?;
            self.memory.state_mut(place).next = suffix;
        }
        if self.drop == 0 {
            let context = &mut self.memory.contexts[raw as usize];
            context.len = 1;
            context.suffix = suffix;
        }
        Ok(())
    }

    // Puts the states whose successors have to be made in `chain` and returns
    // the context below them.
    #[inline(always)]
    fn collect_chain(
        &mut self,
        found: u32,
        raw: u32,
        mode: Chain,
        credited: Option<u32>,
    ) -> Step<u32> {
        let suffix = |memory: &Memory, context: u32| {
            memory
                .contexts
                .get(context as usize)
                .map(|context| context.suffix)
                .ok_or(BROKEN)
        };
        let symbol = self.memory.state(found).symbol;
        let mut at = self.current;
        match mode {
            Chain::All => {
                self.push_chain(found)?;
                if suffix(&self.memory, at)? == NONE {
                    return Ok(at);
                }
            }
            Chain::SkipFound => {}
            Chain::SkipTwo => at = suffix(&self.memory, at)?,
        }
        let mut place = credited;
        loop {
            at = suffix(&self.memory, at)?;
            if at == NONE {
                return Err(BROKEN);
            }
            let place = match place.take() {
                Some(place) => place,
                None => self.memory.find(at, symbol)?,
            };
            let next = self.memory.state(place).next;
            if next != raw {
                return Ok(next);
            }
            self.push_chain(place)?;
            if suffix(&self.memory, at)? == NONE {
                return Ok(at);
            }
        }
    }

    #[inline(always)]
    fn push_chain(&mut self, place: u32) -> Step<()> {
        if self.chain.len() >= 255 {
            return Err(BROKEN);
        }
        reserve(&mut self.chain, 1)?;
        self.chain.push(place);
        Ok(())
    }
}

fn restart(model: &mut Model) -> Result<(), CodecError> {
    model.restart().map_err(|stop| match stop {
        Stop::Full => CodecError::Corrupt("brimstone: too little memory"),
        Stop::Codec(error) => error,
    })
}

// Appends one stream, up to its end mark, and returns the input behind it.
pub(super) fn decode<'a>(
    mut input: Input<'a>,
    limit: usize,
    out: &mut Vec<u8>,
) -> Result<Input<'a>, CodecError> {
    let memory_bits = input.byte()?;
    let order = input.byte()?;
    if order < MIN_ORDER || memory_bits < MIN_MEMORY_BITS {
        return Err(CodecError::Corrupt("brimstone: bad parameters"));
    }
    if memory_bits > MAX_MEMORY_BITS {
        return Err(CodecError::Unsupported("brimstone with so much memory"));
    }
    let mut model = Model::new(order, memory_bits);
    let mut coder = CarryCoder::new(input)?;
    restart(&mut model)?;
    loop {
        let found = match model.next(&mut coder, None) {
            Ok(Some(found)) => found,
            Ok(None) => return Ok(coder.input),
            Err(Stop::Codec(error)) => return Err(error),
            Err(Stop::Full) => return Err(CodecError::Corrupt("brimstone: damaged data")),
        };
        if out.len() >= limit {
            return Err(CodecError::Limit);
        }
        reserve(out, 1)?;
        out.push(model.memory.state(found).symbol);
        match model.advance(found) {
            Ok(()) => {}
            Err(Stop::Full) => restart(&mut model)?,
            Err(Stop::Codec(error)) => return Err(error),
        }
    }
}

// Appends `plain` as one stream. `parameters` are its first two bytes.
#[cfg(feature = "edit")]
pub(super) fn encode(
    parameters: [u8; 2],
    plain: &[u8],
    out: &mut Vec<u8>,
) -> Result<(), CodecError> {
    let [memory_bits, order] = parameters;
    out.extend(parameters);
    let mut model = Model::new(order, memory_bits);
    let mut coder = CarryEncoder::new(out);
    restart(&mut model)?;
    let code = |model: &mut Model, coder: &mut CarryEncoder<'_>, wanted| {
        model.next(coder, wanted).map_err(|stop| match stop {
            Stop::Codec(error) => error,
            Stop::Full => CodecError::Limit,
        })
    };
    for &byte in plain {
        // The lowest context has all bytes.
        let found = code(&mut model, &mut coder, Some(byte))?.ok_or(CodecError::Limit)?;
        match model.advance(found) {
            Ok(()) => {}
            Err(Stop::Full) => restart(&mut model)?,
            Err(Stop::Codec(error)) => return Err(error),
        }
    }
    code(&mut model, &mut coder, None)?;
    coder.finish();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // The example of section 3.5.
    #[test]
    fn allocator() {
        const NOTHING: Context = Context {
            suffix: NONE,
            len: 0,
            total: 0,
            inner: State {
                next: NONE,
                symbol: 0,
                frequency: 0,
            },
        };
        let class = |units: usize| usize::from(CLASS[units]);
        let mut memory = Memory::new(12);
        memory.capacity = 20;
        memory.clear();
        let allocate = |memory: &mut Memory, units| memory.allocate(usize::from(CLASS[units])).ok();
        memory.add_context(NOTHING).ok().unwrap();
        assert_eq!(allocate(&mut memory, 5), Some(0));
        assert_eq!(allocate(&mut memory, 1), Some(6));
        assert_eq!(allocate(&mut memory, 2), Some(7));
        // Arrays of 4 and 6 states grow.
        memory.contexts[0].inner.next = 14;
        for (len, block) in [(4, 9), (6, 12)] {
            memory.contexts[0].len = len;
            assert!(memory.grow(0).is_ok());
            assert_eq!(memory.context(0).inner.next, block * 2);
        }
        memory.put(0, 6);
        memory.add_context(NOTHING).ok().unwrap();
        assert_eq!((memory.low, memory.high), (16, 18));
        assert_eq!(allocate(&mut memory, 4), None);
        assert_eq!(allocate(&mut memory, 2), Some(7));
        memory.contexts[0].inner.next = 0;
        memory.shrink(0, 12, 2);
        assert_eq!(memory.context(0).inner.next, 12);
        assert_eq!(allocate(&mut memory, 1), Some(16));
        assert_eq!(allocate(&mut memory, 3), Some(9));
        memory.contexts[0].inner.next = 24;
        memory.shrink(0, 8, 2);
        assert_eq!(memory.context(0).inner.next, 24);
        assert_eq!(memory.free[class(3)], 13);
        assert_eq!(allocate(&mut memory, 2), Some(13));
        assert_eq!((memory.free[class(1)], memory.free[class(6)]), (15, 0));
        for free in [15, NONE, 5, NONE] {
            memory.add_context(NOTHING).ok().unwrap();
            assert_eq!(memory.free[class(1)], free);
        }
        assert_eq!(memory.free[class(4)], 1);
        assert_eq!((memory.low, memory.high), (17, 17));
    }

    #[test]
    fn parameters() {
        let mut out = Vec::new();
        let mut run = |bits, order| {
            let data = [bits, order, 0xFF, 0xAE, 0x64, 0x72, 0];
            decode(Input::new(&data), 0, &mut out).map(|input| input.rest().len())
        };
        assert_eq!(run(20, 8), Ok(0));
        for (bits, order) in [(20, 1), (20, 0), (11, 8)] {
            assert!(matches!(run(bits, order), Err(CodecError::Corrupt(_))));
        }
        // 341 units hold 129 and one for each order.
        assert!(!matches!(run(12, 212), Err(CodecError::Corrupt(_))));
        assert!(matches!(run(12, 213), Err(CodecError::Corrupt(_))));
        assert!(matches!(run(29, 8), Err(CodecError::Unsupported(_))));
        assert!(!matches!(run(28, 8), Err(CodecError::Unsupported(_))));
    }
}
