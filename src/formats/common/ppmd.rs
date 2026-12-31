// The model of PPMd variant H with its memory manager. RAR 2.9 and 7z use it
// with different range coders and symbol layers.
//
// Written from docs/rar/rar29-ppmd.md and section 5 of docs/7z/codecs.md only
// (clean-room); section numbers in comments refer to the former.

use crate::compat::{Vec, format};
use crate::error::{Error, Result};

// Packed bytes, consumed one at a time and never ahead of need: what follows
// a RAR block is found by the position (10.3).
pub(crate) trait ByteSource {
    fn next_byte(&mut self) -> Option<u8>;
}

#[cfg(test)]
pub(crate) struct SliceSource<'a> {
    data: &'a [u8],
    pos: usize,
}

#[cfg(test)]
impl<'a> SliceSource<'a> {
    pub(crate) fn new(data: &'a [u8], pos: usize) -> Self {
        Self { data, pos }
    }

    pub(crate) fn position(&self) -> usize {
        self.pos
    }
}

#[cfg(test)]
impl ByteSource for SliceSource<'_> {
    fn next_byte(&mut self) -> Option<u8> {
        let byte = *self.data.get(self.pos)?;
        self.pos += 1;
        Some(byte)
    }
}

// The scale of a binary step.
pub(crate) const BINARY_SCALE: u32 = 1 << 14;

pub(crate) trait RangeCoder {
    // Position of the code among `scale` parts of the range; below `scale`.
    // `place` gives the first part of a symbol, or of the escape if this step
    // does not offer it: an encoder answers with that of the next symbol.
    fn query<S: ByteSource>(
        &mut self,
        scale: u32,
        place: impl FnOnce(u8) -> u32,
        src: &mut S,
    ) -> Result<u32>;

    // Requires lo < hi <= scale of the preceding query.
    fn narrow<S: ByteSource>(&mut self, lo: u32, hi: u32, src: &mut S) -> Result<()>;

    // 8.2: whether `symbol`, that of the only state, follows, with probability
    // `p`, 0 < p < BINARY_SCALE.
    fn binary<S: ByteSource>(&mut self, symbol: u8, p: u32, src: &mut S) -> Result<bool>;
}

// Puts `prefix` in front of an error that does not have it.
#[cold]
pub(crate) fn named(prefix: &str, error: Error) -> Error {
    match error {
        Error::DecompressionError { message } if !message.starts_with(prefix) => {
            Error::DecompressionError {
                message: format!("{prefix}{message}"),
            }
        }
        named => named,
    }
}

fn broken() -> Error {
    Error::decompression("PPMd model is inconsistent")
}

// ---- model memory (section 6) ----

const UNIT: u32 = 12;
const STATE: u32 = 6;
const CLASSES: usize = 38;
const MAX_UNITS: u32 = 128;

// 6.3: four classes in steps of 1, 2 and 3 units, then steps of 4.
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

fn class_units(class: usize) -> u32 {
    u32::from(CLASS_UNITS[class.min(CLASSES - 1)])
}

fn class_of(units: u32) -> usize {
    usize::from(UNITS_CLASS[units.clamp(1, MAX_UNITS) as usize])
}

// Section 14 item 1: the arena is backed in pieces of this size that come
// into existence when first written. Any declared size is accepted.
const CHUNK_BITS: u32 = 16;
const CHUNK: usize = 1 << CHUNK_BITS;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fault {
    None,
    Memory,
    Bounds,
}

// Accessors never fail: a read outside written memory gives zeros, a write
// that cannot be done is dropped and recorded in `fault`, which is checked
// once per symbol.
struct Arena {
    chunks: Vec<Vec<u8>>,
    size: u32,
    // Pieces that may still come into existence.
    allowance: u64,
    fault: Fault,
}

impl Arena {
    fn new(size: u32, limit: u64) -> Result<Self> {
        let count = (size as usize).div_ceil(CHUNK);
        let mut chunks = Vec::new();
        chunks.try_reserve_exact(count).map_err(|_| no_memory())?;
        chunks.resize_with(count, Vec::new);
        Ok(Self {
            chunks,
            size,
            allowance: limit.div_ceil(CHUNK as u64),
            fault: Fault::None,
        })
    }

    #[inline]
    fn byte(&self, off: u32) -> u8 {
        self.chunks
            .get((off >> CHUNK_BITS) as usize)
            .and_then(|chunk| chunk.get(off as usize & (CHUNK - 1)))
            .copied()
            .unwrap_or(0)
    }

    // `len` bytes at `off`, when they are backed and lie in one piece.
    #[inline]
    fn span(&self, off: u32, len: usize) -> Option<&[u8]> {
        let at = off as usize & (CHUNK - 1);
        self.chunks
            .get((off >> CHUNK_BITS) as usize)?
            .get(at..at + len)
    }

    #[inline]
    fn get<const N: usize>(&self, off: u32) -> [u8; N] {
        match self.span(off, N).map(<[u8; N]>::try_from) {
            Some(Ok(bytes)) => bytes,
            _ => self.get_split(off),
        }
    }

    #[cold]
    #[inline(never)]
    fn get_split<const N: usize>(&self, off: u32) -> [u8; N] {
        let mut out = [0u8; N];
        for (i, b) in out.iter_mut().enumerate() {
            *b = self.byte(off.wrapping_add(i as u32));
        }
        out
    }

    #[inline]
    fn set_byte(&mut self, off: u32, value: u8) {
        let at = off as usize & (CHUNK - 1);
        match self
            .chunks
            .get_mut((off >> CHUNK_BITS) as usize)
            .and_then(|chunk| chunk.get_mut(at))
        {
            Some(b) if off < self.size => *b = value,
            _ => self.set_byte_unbacked(off, value),
        }
    }

    #[cold]
    #[inline(never)]
    fn set_byte_unbacked(&mut self, off: u32, value: u8) {
        let chunk = match self.chunks.get_mut((off >> CHUNK_BITS) as usize) {
            Some(chunk) if off < self.size => chunk,
            _ => {
                self.fault = Fault::Bounds;
                return;
            }
        };
        if chunk.is_empty() {
            if self.allowance == 0 || chunk.try_reserve_exact(CHUNK).is_err() {
                self.fault = Fault::Memory;
                return;
            }
            self.allowance -= 1;
            chunk.resize(CHUNK, 0);
        }
        if let Some(b) = chunk.get_mut(off as usize & (CHUNK - 1)) {
            *b = value;
        }
    }

    #[inline]
    fn put<const N: usize>(&mut self, off: u32, bytes: [u8; N]) {
        let at = off as usize & (CHUNK - 1);
        // The last piece may reach past `size`.
        let inside = off
            .checked_add(N as u32)
            .is_some_and(|end| end <= self.size);
        match self
            .chunks
            .get_mut((off >> CHUNK_BITS) as usize)
            .and_then(|chunk| chunk.get_mut(at..at + N))
        {
            Some(dst) if inside => dst.copy_from_slice(&bytes),
            _ => self.put_split(off, &bytes),
        }
    }

    #[cold]
    #[inline(never)]
    fn put_split(&mut self, off: u32, bytes: &[u8]) {
        for (i, &b) in bytes.iter().enumerate() {
            self.set_byte(off.wrapping_add(i as u32), b);
        }
    }

    // Runs `f` on the `n` (at most 256) states at `base`, 6 bytes each.
    #[inline]
    fn with_states<R>(&self, base: u32, n: u32, f: impl FnOnce(&[u8]) -> R) -> R {
        let len = (STATE * n.min(256)) as usize;
        match self.span(base, len) {
            Some(states) => f(states),
            None => self.with_split_states(base, len, f),
        }
    }

    #[cold]
    #[inline(never)]
    fn with_split_states<R>(&self, base: u32, len: usize, f: impl FnOnce(&[u8]) -> R) -> R {
        let mut copy = [0u8; 256 * STATE as usize];
        let len = len.min(copy.len());
        for (i, b) in copy[..len].iter_mut().enumerate() {
            *b = self.byte(base.wrapping_add(i as u32));
        }
        f(&copy[..len])
    }
}

// A context as read from its unit.
#[derive(Clone, Copy)]
struct Ctx {
    suffix: u32,
    n: u32,
    // For n >= 2.
    total: u16,
    states: u32,
    // For n = 1.
    single: StateRec,
}

fn state_rec(raw: &[u8]) -> StateRec {
    match *raw {
        [s0, s1, s2, s3, symbol, freq, ..] => StateRec {
            successor: u32::from_le_bytes([s0, s1, s2, s3]),
            symbol,
            freq: u32::from(freq),
            found: false,
        },
        _ => StateRec::default(),
    }
}

// What 9.4 starts from: the context the symbol was found in with its
// suffix, the state found and the text reference it holds, and the state
// credited in 9.2 (0 = none) with the suffix of its context.
struct Chain {
    found_in: u32,
    suffix: u32,
    state: u32,
    text: u32,
    credited: u32,
    credited_suffix: u32,
    symbol: u8,
}

// Where a code value falls among the states of a context.
enum Scan {
    // Index of the state, the sum of the frequencies before it, its own.
    Hit(u32, u32, u32),
    // No state: the sum of all frequencies counted.
    Escape(u32),
}

pub(crate) fn no_memory() -> Error {
    Error::decompression("not enough memory for the PPMd model")
}

// ---- the model (sections 5, 7, 8, 9) ----

// Layout inside the arena (free under 6.8). All integers little-endian.
//
// Context, one unit: suffix u32 (0 = none) | n u16 | then for n >= 2:
// total u16, offset of the states u32; for n = 1 the single state.
// State, 6 bytes: successor u32 | symbol | frequency.
// Successor: 0 = none, a text offset, or a context offset. Contexts lie at or
// above `units_start`, which moves down only as far as no text offset reaches.
// Free block: FREE_MARK u32 | next free block of the class u32. No context
// and no block of states starts with FREE_MARK, because a suffix and a
// successor are below it, and every allocation clears the field.
const FREE_MARK: u32 = u32::MAX;

const MAX_FREQ: u32 = 124;
const BIN_ROWS: usize = 128;
const BIN_COLS: usize = 64;
const SEE_ROWS: usize = 25;
const SEE_COLS: usize = 16;

// 7.1
const ESCAPE_SEEDS: [u8; 16] = [25, 14, 9, 7, 5, 5, 4, 4, 4, 3, 3, 3, 2, 2, 2, 2];
// 7.2
const BIN_INIT: [u32; 8] = [15581, 7999, 22975, 18675, 25761, 23228, 26162, 24657];

// 7.3: estimator row for a number of unmasked symbols; rows 0..=2 hold one
// value each, row g >= 3 holds g - 2 values.
const SEE_ROW: [u8; 257] = {
    let mut table = [0u8; 257];
    let mut unmasked = 1;
    let mut row = 0;
    while unmasked <= 256 {
        let width = if row < 3 { 1 } else { row - 2 };
        let mut k = 0;
        while k < width && unmasked <= 256 {
            table[unmasked] = row as u8;
            unmasked += 1;
            k += 1;
        }
        row += 1;
    }
    table
};

#[derive(Clone, Copy)]
struct See {
    sum: u16,
    shift: u8,
    count: u8,
}

#[derive(Clone, Copy, Default)]
struct StateRec {
    successor: u32,
    symbol: u8,
    freq: u32,
    found: bool,
}

pub(crate) struct Model {
    mem: Arena,
    pub(crate) max_order: u32,

    // 6.1, 6.3
    pub(crate) text: u32,
    units_start: u32,
    pub(crate) low: u32,
    pub(crate) high: u32,
    pub(crate) free: [u32; CLASSES],
    merge_countdown: u8,
    // Working list of the merge pass: offset and units, 0 units = absorbed.
    work: Vec<(u32, u32)>,

    // 5.3
    pub(crate) current: u32,
    pub(crate) deficit: u32,
    run: i32,
    run_reset: i32,
    success: u32,
    last: u8,
    seed: u32,
    bin: Vec<u16>,
    see: Vec<See>,
    // A symbol is masked when its entry equals `mask_stamp`.
    masked: [u8; 256],
    mask_stamp: u8,
    mask_used: bool,
}

impl Model {
    pub(crate) fn new(size: u32, max_order: u32) -> Result<Self> {
        Self::with_limit(size, max_order, u64::MAX)
    }

    // `size` is at least 2,048 and at most 2^32 - 37, `max_order` 2..=64.
    // Fails once more than `limit` bytes of `size` were written to, counted in
    // pieces of 64 KiB.
    pub(crate) fn with_limit(size: u32, max_order: u32, limit: u64) -> Result<Self> {
        let mut bin = Vec::new();
        bin.try_reserve_exact(BIN_ROWS * BIN_COLS)
            .map_err(|_| no_memory())?;
        bin.resize(BIN_ROWS * BIN_COLS, 0);
        let mut see = Vec::new();
        see.try_reserve_exact(SEE_ROWS * SEE_COLS)
            .map_err(|_| no_memory())?;
        see.resize(
            SEE_ROWS * SEE_COLS,
            See {
                sum: 0,
                shift: 0,
                count: 0,
            },
        );
        let mut model = Self {
            mem: Arena::new(size, limit)?,
            max_order,
            text: 0,
            units_start: 0,
            low: 0,
            high: 0,
            free: [0; CLASSES],
            merge_countdown: 0,
            work: Vec::new(),
            current: 0,
            deficit: 0,
            run: 0,
            run_reset: 0,
            success: 0,
            last: 0,
            seed: 0,
            bin,
            see,
            masked: [0; 256],
            mask_stamp: 1,
            mask_used: false,
        };
        model.start();
        model.health()?;
        Ok(model)
    }

    pub(crate) const fn size(&self) -> u32 {
        self.mem.size
    }

    #[cfg(test)]
    pub(crate) fn backed_pieces(&self) -> usize {
        self.mem.chunks.iter().filter(|c| !c.is_empty()).count()
    }

    pub(crate) fn restart(&mut self, max_order: u32) -> Result<()> {
        self.max_order = max_order;
        self.start();
        self.health()
    }

    fn health(&self) -> Result<()> {
        match self.mem.fault {
            Fault::None => Ok(()),
            Fault::Memory => Err(no_memory()),
            Fault::Bounds => Err(broken()),
        }
    }

    // Section 7. Also the restart of 9.7; `seed` is left as it is.
    fn start(&mut self) {
        let size = self.mem.size;
        let units_area = UNIT * ((size / 8) / UNIT * 7);
        self.text = 0;
        self.units_start = size - units_area;
        self.low = self.units_start;
        self.high = size;
        self.free = [0; CLASSES];
        self.merge_countdown = 0;
        self.work.clear();

        self.masked = [0; 256];
        self.mask_stamp = 1;
        self.mask_used = false;
        self.success = 0;
        self.deficit = self.max_order;
        self.run_reset = -(self.max_order.min(12) as i32) - 1;
        self.run = self.run_reset;
        self.last = 0;

        let root = self.alloc_context();
        let states = self.alloc_block(CLASSES - 1);
        let (Some(root), Some(states)) = (root, states) else {
            self.mem.fault = Fault::Bounds;
            return;
        };
        self.w32(root, 0);
        self.w16(root + 4, 256);
        self.w16(root + 6, 257);
        self.w32(root + 8, states);
        for symbol in 0..=255u8 {
            self.put_state(states + STATE * u32::from(symbol), 0, symbol, 1);
        }
        self.current = root;

        for (row, columns) in (2..).zip(self.bin.chunks_exact_mut(BIN_COLS)) {
            let start = BIN_INIT.map(|init| (BINARY_SCALE - init / row) as u16);
            for part in columns.chunks_exact_mut(start.len()) {
                part.copy_from_slice(&start);
            }
        }
        for (i, see) in self.see.iter_mut().enumerate() {
            *see = See {
                sum: ((5 * (i / SEE_COLS) + 10) * 8) as u16,
                shift: 3,
                count: 4,
            };
        }
    }

    // -- arena access --

    #[inline]
    fn r8(&self, off: u32) -> u8 {
        self.mem.byte(off)
    }

    #[inline]
    fn r16(&self, off: u32) -> u16 {
        u16::from_le_bytes(self.mem.get(off))
    }

    #[inline]
    fn r32(&self, off: u32) -> u32 {
        u32::from_le_bytes(self.mem.get(off))
    }

    #[inline]
    fn w8(&mut self, off: u32, value: u8) {
        self.mem.set_byte(off, value);
    }

    #[inline]
    fn w16(&mut self, off: u32, value: u16) {
        self.mem.put(off, value.to_le_bytes());
    }

    #[inline]
    fn w32(&mut self, off: u32, value: u32) {
        self.mem.put(off, value.to_le_bytes());
    }

    fn copy_units(&mut self, from: u32, to: u32, units: u32) {
        for i in 0..units {
            let unit: [u8; UNIT as usize] = self.mem.get(from.wrapping_add(i * UNIT));
            self.mem.put(to.wrapping_add(i * UNIT), unit);
        }
    }

    // -- allocator (6.4 to 6.7) --

    #[inline]
    fn push_free(&mut self, class: usize, off: u32) {
        let Some(head) = self.free.get_mut(class) else {
            return;
        };
        let next = core::mem::replace(head, off);
        let (mark, next) = (FREE_MARK.to_le_bytes(), next.to_le_bytes());
        self.mem.put(
            off,
            [
                mark[0], mark[1], mark[2], mark[3], next[0], next[1], next[2], next[3],
            ],
        );
    }

    #[inline]
    fn pop_free(&mut self, class: usize) -> Option<u32> {
        let off = *self.free.get(class)?;
        if off == 0 {
            return None;
        }
        self.free[class] = self.r32(off + 4);
        self.w32(off, 0);
        Some(off)
    }

    // 6.4. `None` is the exhaustion that restarts the model.
    #[inline]
    fn alloc_context(&mut self) -> Option<u32> {
        if self.high >= self.low.saturating_add(UNIT) {
            self.high -= UNIT;
            self.w32(self.high, 0);
            return Some(self.high);
        }
        if let Some(off) = self.pop_free(0) {
            return Some(off);
        }
        self.alloc_slow(0)
    }

    fn alloc_block(&mut self, class: usize) -> Option<u32> {
        if let Some(off) = self.pop_free(class) {
            return Some(off);
        }
        let bytes = UNIT * class_units(class);
        if self.low.saturating_add(bytes) <= self.high {
            let off = self.low;
            self.low += bytes;
            self.w32(off, 0);
            return Some(off);
        }
        self.alloc_slow(class)
    }

    // 6.5
    fn alloc_slow(&mut self, class: usize) -> Option<u32> {
        if self.merge_countdown == 0 {
            self.merge_countdown = 255;
            self.merge();
            if let Some(off) = self.pop_free(class) {
                return Some(off);
            }
        }
        for larger in class + 1..CLASSES {
            if let Some(off) = self.pop_free(larger) {
                self.split(off, larger, class);
                return Some(off);
            }
        }
        self.merge_countdown = self.merge_countdown.saturating_sub(1);
        let bytes = UNIT * class_units(class);
        // Strictly greater: 6.5 step 3.
        if self.units_start.saturating_sub(self.text) > bytes {
            self.units_start -= bytes;
            self.w32(self.units_start, 0);
            return Some(self.units_start);
        }
        None
    }

    // Split rule of 6.5: the block keeps its first units, the rest is freed.
    fn split(&mut self, off: u32, old: usize, new: usize) {
        let rest = class_units(old).saturating_sub(class_units(new));
        if rest == 0 {
            return;
        }
        self.free_run(off + UNIT * class_units(new), rest, false);
    }

    // Frees 1..=128 units that need not be an exact class. The split rule
    // frees the leading part first, the merge pass the trailing part.
    fn free_run(&mut self, off: u32, units: u32, tail_first: bool) {
        let class = class_of(units);
        if class_units(class) == units {
            self.push_free(class, off);
            return;
        }
        let head = class_units(class - 1);
        let tail = (off + UNIT * head, class_of(units - head));
        if tail_first {
            self.push_free(tail.1, tail.0);
            self.push_free(class - 1, off);
        } else {
            self.push_free(class - 1, off);
            self.push_free(tail.1, tail.0);
        }
    }

    // 6.6
    fn grow(&mut self, off: u32, units: u32) -> Option<u32> {
        let (old, new) = (class_of(units), class_of(units + 1));
        if old == new {
            return Some(off);
        }
        let to = self.alloc_block(new)?;
        self.copy_units(off, to, units);
        self.push_free(old, off);
        Some(to)
    }

    fn shrink(&mut self, off: u32, units: u32, to_units: u32) -> u32 {
        let (old, new) = (class_of(units), class_of(to_units));
        if old == new {
            return off;
        }
        if let Some(to) = self.pop_free(new) {
            self.copy_units(off, to, to_units);
            self.push_free(old, off);
            return to;
        }
        self.split(off, old, new);
        off
    }

    fn release(&mut self, off: u32, units: u32) {
        self.push_free(class_of(units), off);
    }

    // 6.7. The document's working list read front to back is `work` read
    // from its end. During the pass a free block holds its index in `work`
    // where it otherwise holds the list link.
    fn merge(&mut self) {
        let mut work = core::mem::take(&mut self.work);
        work.clear();
        let limit = (self.mem.size / UNIT) as usize;
        for class in 0..CLASSES {
            loop {
                let off = self.free[class];
                if off == 0 {
                    break;
                }
                self.free[class] = self.r32(off + 4);
                if work.len() >= limit || work.try_reserve(1).is_err() {
                    self.mem.fault = Fault::Memory;
                    self.free = [0; CLASSES];
                    return;
                }
                self.w32(off + 4, work.len() as u32);
                work.push((off, class_units(class)));
            }
        }

        for i in (0..work.len()).rev() {
            let (off, mut units) = work[i];
            if units == 0 {
                continue;
            }
            loop {
                let next = off + UNIT * units;
                // Not beyond the arena, not the untouched gap (14 item 7).
                if next > self.mem.size - UNIT || (next >= self.low && next < self.high) {
                    break;
                }
                if self.r32(next) != FREE_MARK {
                    break;
                }
                let j = self.r32(next + 4) as usize;
                match work.get_mut(j) {
                    Some(entry) if entry.0 == next && entry.1 != 0 && units + entry.1 < 65536 => {
                        units += entry.1;
                        entry.1 = 0;
                    }
                    _ => break,
                }
                self.w32(next, 0);
            }
            work[i].1 = units;
        }

        for &(mut off, mut units) in work.iter().rev() {
            if units == 0 {
                continue;
            }
            while units > MAX_UNITS {
                self.push_free(CLASSES - 1, off);
                off += UNIT * MAX_UNITS;
                units -= MAX_UNITS;
            }
            self.free_run(off, units, true);
        }
        work.clear();
        self.work = work;
    }

    // -- records --

    #[inline]
    fn state(&self, off: u32) -> StateRec {
        let raw: [u8; STATE as usize] = self.mem.get(off);
        state_rec(&raw)
    }

    #[inline]
    fn put_state(&mut self, off: u32, successor: u32, symbol: u8, freq: u32) {
        let s = successor.to_le_bytes();
        if freq > 255 {
            self.mem.fault = Fault::Bounds;
        }
        self.mem
            .put(off, [s[0], s[1], s[2], s[3], symbol, freq as u8]);
    }

    #[inline]
    fn freq(&self, state: u32) -> u32 {
        u32::from(self.r8(state.wrapping_add(5)))
    }

    #[inline]
    fn set_freq(&mut self, state: u32, freq: u32) {
        if freq > 255 {
            self.mem.fault = Fault::Bounds;
        }
        self.w8(state.wrapping_add(5), freq as u8);
    }

    #[inline]
    fn swap_states(&mut self, a: u32, b: u32) {
        let x: [u8; STATE as usize] = self.mem.get(a);
        let y: [u8; STATE as usize] = self.mem.get(b);
        self.mem.put(a, y);
        self.mem.put(b, x);
    }

    // Number of states of the context at `off`, which must be a unit of the
    // units area holding a plausible context (section 14 item 5).
    #[inline]
    fn context(&self, off: u32) -> Result<u32> {
        if off < self.units_start || off > self.mem.size - UNIT {
            return Err(broken());
        }
        let n = u32::from(self.r16(off + 4));
        if n == 0 || n > 256 {
            return Err(broken());
        }
        Ok(n)
    }

    // The context at `off`, checked like `context`.
    #[inline(always)]
    fn load(&self, off: u32) -> Result<Ctx> {
        if off < self.units_start || off > self.mem.size - UNIT {
            return Err(broken());
        }
        let raw: [u8; UNIT as usize] = self.mem.get(off);
        let n = u32::from(u16::from_le_bytes([raw[4], raw[5]]));
        if n == 0 || n > 256 {
            return Err(broken());
        }
        Ok(Ctx {
            suffix: u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]),
            n,
            total: u16::from_le_bytes([raw[6], raw[7]]),
            states: u32::from_le_bytes([raw[8], raw[9], raw[10], raw[11]]),
            single: state_rec(&raw[STATE as usize..]),
        })
    }

    #[inline]
    fn is_context(&self, successor: u32) -> bool {
        successor >= self.units_start
    }

    #[inline]
    fn successor_context(&self, successor: u32) -> Result<u32> {
        self.context(successor)?;
        Ok(successor)
    }

    #[inline]
    pub(crate) fn total(&self, context: u32) -> u16 {
        self.r16(context + 6)
    }

    #[inline]
    fn states(&self, context: u32) -> u32 {
        self.r32(context + 8)
    }

    // The state of the context `ctx` at `context` that holds `symbol`.
    #[inline(always)]
    fn find(&self, context: u32, ctx: &Ctx, symbol: u8) -> Result<(u32, StateRec)> {
        if ctx.n == 1 {
            return if ctx.single.symbol == symbol {
                Ok((context + STATE, ctx.single))
            } else {
                Err(broken())
            };
        }
        let found = self.mem.with_states(ctx.states, ctx.n, |states| {
            states
                .chunks_exact(STATE as usize)
                .enumerate()
                .find(|(_, state)| state[4] == symbol)
                .map(|(index, state)| (index as u32, state_rec(state)))
        });
        let (index, rec) = found.ok_or_else(broken)?;
        Ok((ctx.states.wrapping_add(STATE * index), rec))
    }

    #[inline]
    fn mask(&mut self, symbol: u8) {
        self.masked[usize::from(symbol)] = self.mask_stamp;
        self.mask_used = true;
    }

    // Masks every symbol of the context's states.
    fn mask_all(&mut self, base: u32, n: u32) {
        let (masked, stamp) = (&mut self.masked, self.mask_stamp);
        self.mem.with_states(base, n, |states| {
            for state in states.chunks_exact(STATE as usize) {
                masked[usize::from(state[4])] = stamp;
            }
        });
        self.mask_used = true;
    }

    // -- decoding one symbol (section 8) --

    // The errors of the model itself do not name the format: see `named`.
    pub(crate) fn decode<R: RangeCoder, S: ByteSource>(
        &mut self,
        rc: &mut R,
        src: &mut S,
    ) -> Result<u8> {
        if self.mask_used {
            self.mask_used = false;
            self.mask_stamp = self.mask_stamp.wrapping_add(1);
            if self.mask_stamp == 0 {
                self.masked = [0; 256];
                self.mask_stamp = 1;
            }
        }
        let start = self.current;
        let mut found_in = start;
        let mut ctx = self.load(found_in)?;
        let mut hit = if ctx.n == 1 {
            self.binary_step(found_in, &ctx, rc, src)?
        } else {
            self.full_step(found_in, &ctx, rc, src)?
        };
        let state = loop {
            if let Some(state) = hit {
                break state;
            }
            // 8.1 step 3: after an escape all n symbols of the context are
            // masked.
            let masked = ctx.n;
            loop {
                found_in = ctx.suffix;
                if found_in == 0 {
                    return Err(Error::decompression("PPMd escape from the root context"));
                }
                self.deficit += 1;
                if self.deficit > self.max_order {
                    return Err(broken());
                }
                ctx = self.load(found_in)?;
                if ctx.n > masked {
                    break;
                }
            }
            hit = self.masked_step(found_in, &ctx, rc, src)?;
        };
        // The steps leave the suffix of a context alone.
        let rec = self.state(state);
        let symbol = rec.symbol;
        let restarted = self.update(start, found_in, ctx.suffix, state, rec)?;
        // 9.6: the symbol whose update restarted the model is not remembered.
        self.last = if restarted { 0 } else { symbol };
        self.health()?;
        Ok(symbol)
    }

    // 8.2
    fn binary_step<R: RangeCoder, S: ByteSource>(
        &mut self,
        context: u32,
        ctx: &Ctx,
        rc: &mut R,
        src: &mut S,
    ) -> Result<Option<u32>> {
        let state = context + STATE;
        let freq = ctx.single.freq;
        let symbol = ctx.single.symbol;
        let suffix = ctx.suffix;
        if suffix == 0 || freq == 0 || freq > 128 {
            return Err(broken());
        }
        let column = self.success as usize
            + match self.context(suffix)? {
                1 => 0,
                2 => 2,
                3..=11 => 4,
                _ => 6,
            }
            + if self.last >= 64 { 8 } else { 0 }
            + if symbol >= 64 { 16 } else { 0 }
            + if self.run < 0 { 32 } else { 0 };
        let index = (freq as usize - 1) * BIN_COLS + column;
        let p = u32::from(*self.bin.get(index).ok_or_else(broken)?);
        if p == 0 || p >= BINARY_SCALE {
            return Err(broken());
        }
        let step = (p + 32) >> 7;
        if rc.binary(symbol, p, src)? {
            self.success = 1;
            self.run = self.run.wrapping_add(1);
            if freq < 128 {
                self.set_freq(state, freq + 1);
            }
            self.bin[index] = (p + 128 - step) as u16;
            Ok(Some(state))
        } else {
            self.success = 0;
            let p = p - step;
            self.bin[index] = p as u16;
            self.seed = u32::from(ESCAPE_SEEDS[(p >> 10) as usize & 15]);
            self.mask(symbol);
            Ok(None)
        }
    }

    // 8.3
    fn full_step<R: RangeCoder, S: ByteSource>(
        &mut self,
        context: u32,
        ctx: &Ctx,
        rc: &mut R,
        src: &mut S,
    ) -> Result<Option<u32>> {
        let (base, n) = (ctx.states, ctx.n);
        let total = u32::from(ctx.total);
        let place = |symbol| {
            self.mem.with_states(base, n, |states| {
                states
                    .chunks_exact(STATE as usize)
                    .take_while(|state| state[4] != symbol)
                    .map(|state| u32::from(state[5]))
                    .sum()
            })
        };
        let v = rc.query(total, place, src)?;
        // Also the frequency of the state before the one found.
        let (scan, before_freq) = self.mem.with_states(base, n, |states| {
            let mut sum = 0;
            let mut before = 0;
            for (i, state) in states.chunks_exact(STATE as usize).enumerate() {
                let freq = u32::from(state[5]);
                if v < sum + freq {
                    return (Scan::Hit(i as u32, sum, freq), before);
                }
                sum += freq;
                before = freq;
            }
            (Scan::Escape(sum), before)
        });
        let grown = ctx.total.wrapping_add(4);
        match scan {
            Scan::Hit(0, _, first) => {
                rc.narrow(0, first, src)?;
                self.success = u32::from(2 * first > total);
                if self.success == 1 {
                    self.run = self.run.wrapping_add(1);
                }
                self.set_freq(base, first + 4);
                self.w16(context + 6, grown);
                if first + 4 > MAX_FREQ {
                    return self.rescale(context, n, 0).map(Some);
                }
                Ok(Some(base))
            }
            Scan::Hit(i, sum, freq) => {
                self.success = 0;
                let state = base.wrapping_add(STATE * i);
                rc.narrow(sum, sum + freq, src)?;
                let freq = freq + 4;
                self.set_freq(state, freq);
                self.w16(context + 6, grown);
                let before = state.wrapping_sub(STATE);
                if freq <= before_freq {
                    return Ok(Some(state));
                }
                self.swap_states(state, before);
                if freq > MAX_FREQ {
                    return self.rescale(context, n, i - 1).map(Some);
                }
                Ok(Some(before))
            }
            Scan::Escape(sum) => {
                self.success = 0;
                rc.narrow(sum, total, src)?;
                self.mask_all(base, n);
                Ok(None)
            }
        }
    }

    // 8.4
    fn masked_step<R: RangeCoder, S: ByteSource>(
        &mut self,
        context: u32,
        ctx: &Ctx,
        rc: &mut R,
        src: &mut S,
    ) -> Result<Option<u32>> {
        let (base, n) = (ctx.states, ctx.n);
        let (masked, stamp) = (&self.masked, self.mask_stamp);
        let (unmasked, live) = self.mem.with_states(base, n, |states| {
            let mut unmasked = 0u32;
            let mut live = 0u32;
            // Without a branch: which symbols are masked is hard to predict.
            for state in states.chunks_exact(STATE as usize) {
                let open = u32::from(masked[usize::from(state[4])] != stamp);
                unmasked += open;
                live += open * u32::from(state[5]);
            }
            (unmasked, live)
        });
        if unmasked == 0 {
            return Err(broken());
        }

        let mut estimator = None;
        let mut escape = 1;
        if n != 256 {
            let suffix = ctx.suffix;
            if suffix == 0 {
                return Err(broken());
            }
            let suffix_n = self.context(suffix)?;
            let masked = n - unmasked;
            let column = usize::from(unmasked + n < suffix_n)
                + if u32::from(ctx.total) < 11 * n { 2 } else { 0 }
                + if masked > unmasked { 4 } else { 0 }
                + if self.last >= 64 { 8 } else { 0 };
            let index = usize::from(SEE_ROW[unmasked as usize]) * SEE_COLS + column;
            let see = self.see.get_mut(index).ok_or_else(broken)?;
            let e = see.sum.checked_shr(u32::from(see.shift)).unwrap_or(0);
            see.sum = see.sum.wrapping_sub(e);
            escape = u32::from(e).max(1);
            estimator = Some(index);
        }

        let place = |symbol| {
            self.mem.with_states(base, n, |states| {
                states
                    .chunks_exact(STATE as usize)
                    .take_while(|state| state[4] != symbol)
                    .filter(|state| masked[usize::from(state[4])] != stamp)
                    .map(|state| u32::from(state[5]))
                    .sum()
            })
        };
        let v = rc.query(escape + live, place, src)?;
        if v >= live {
            rc.narrow(live, escape + live, src)?;
            if let Some(index) = estimator {
                let see = &mut self.see[index];
                see.sum = see.sum.wrapping_add((escape + live) as u16);
            }
            self.mask_all(base, n);
            return Ok(None);
        }

        let (masked, stamp) = (&self.masked, self.mask_stamp);
        let scan = self.mem.with_states(base, n, |states| {
            let mut sum = 0;
            for (i, state) in states.chunks_exact(STATE as usize).enumerate() {
                // A masked state counts as frequency 0 and is never hit,
                // since `v >= sum` here.
                let open = u32::from(masked[usize::from(state[4])] != stamp);
                let freq = open * u32::from(state[5]);
                if v < sum + freq {
                    return Scan::Hit(i as u32, sum, freq);
                }
                sum += freq;
            }
            Scan::Escape(sum)
        });
        if let Scan::Hit(i, sum, freq) = scan {
            let state = base.wrapping_add(STATE * i);
            rc.narrow(sum, sum + freq, src)?;
            if let Some(index) = estimator {
                let see = &mut self.see[index];
                if see.shift < 7 {
                    see.count = see.count.wrapping_sub(1);
                    if see.count == 0 {
                        see.sum = see.sum.wrapping_mul(2);
                        see.count = (3u32 << see.shift) as u8;
                        see.shift += 1;
                    }
                }
            }
            self.set_freq(state, freq + 4);
            self.w16(context + 6, ctx.total.wrapping_add(4));
            self.run = self.run_reset;
            if freq + 4 > MAX_FREQ {
                return self.rescale(context, n, i).map(Some);
            }
            return Ok(Some(state));
        }
        Err(broken())
    }

    // 8.5. `at` is the index of the found state; returns where it ends up.
    fn rescale(&mut self, context: u32, n: u32, at: u32) -> Result<u32> {
        let mut states = [StateRec::default(); 256];
        let count = n as usize;
        let mut base = self.states(context);
        if count < 2 || count > states.len() || at >= n {
            return Err(broken());
        }
        let mut sum = 0i32;
        for (i, rec) in states[..count].iter_mut().enumerate() {
            *rec = self.state(base.wrapping_add(STATE * i as u32));
            if i == at as usize {
                rec.freq += 4;
                rec.found = true;
            }
            sum += rec.freq as i32;
        }
        let mut escape = i32::from(self.total(context)) + 4 - sum;

        let adder = u32::from(self.deficit != 0);
        let mut total = 0u32;
        for i in 0..count {
            let mut rec = states[i];
            rec.freq = (rec.freq + adder) >> 1;
            total += rec.freq;
            let mut j = i;
            while j > 0 && states[j - 1].freq < rec.freq {
                states[j] = states[j - 1];
                j -= 1;
            }
            states[j] = rec;
        }

        let zeros = states[..count]
            .iter()
            .rev()
            .take_while(|rec| rec.freq == 0)
            .count();
        let left = count - zeros;
        if left == 0 {
            return Err(broken());
        }
        escape += zeros as i32;
        let units_before = n.div_ceil(2);
        if left == 1 {
            let rec = states[0];
            let mut freq = rec.freq;
            loop {
                freq = (freq + 1) >> 1;
                escape >>= 1;
                if escape <= 1 {
                    break;
                }
            }
            self.release(base, units_before);
            self.w16(context + 4, 1);
            let state = context + STATE;
            self.put_state(state, rec.successor, rec.symbol, freq);
            return Ok(state);
        }

        for (i, rec) in states[..left].iter().enumerate() {
            self.put_state(
                base.wrapping_add(STATE * i as u32),
                rec.successor,
                rec.symbol,
                rec.freq,
            );
        }
        let units = (left as u32).div_ceil(2);
        if units != units_before {
            base = self.shrink(base, units_before, units);
            self.w32(context + 8, base);
        }
        self.w16(context + 4, left as u16);
        self.w16(context + 6, (total as i32 + ((escape + 1) >> 1)) as u16);
        let index = states[..left]
            .iter()
            .position(|rec| rec.found)
            .ok_or_else(broken)?;
        Ok(base.wrapping_add(STATE * index as u32))
    }

    // -- updating the model (section 9) --

    // Returns whether the model was restarted (9.7).
    // `suffix` is the suffix of `found_in`, `rec` the state at `state`.
    #[inline(always)]
    fn update(
        &mut self,
        start: u32,
        found_in: u32,
        suffix: u32,
        state: u32,
        rec: StateRec,
    ) -> Result<bool> {
        let StateRec {
            successor,
            symbol,
            freq,
            ..
        } = rec;

        // 9.1
        if self.deficit == 0 && self.is_context(successor) {
            self.current = self.successor_context(successor)?;
            return Ok(false);
        }

        // 9.2
        let mut credited = 0;
        let mut credited_suffix = 0;
        if freq < 31 && suffix != 0 {
            let ctx = self.load(suffix)?;
            let (mut twin, twin_rec) = self.find(suffix, &ctx, symbol)?;
            let twin_freq = twin_rec.freq;
            if ctx.n == 1 {
                if twin_freq < 32 {
                    self.set_freq(twin, twin_freq + 1);
                }
            } else {
                let before = twin.wrapping_sub(STATE);
                if twin != ctx.states && twin_freq >= self.freq(before) {
                    self.swap_states(twin, before);
                    twin = before;
                }
                if twin_freq < 115 {
                    self.set_freq(twin, twin_freq + 2);
                    self.w16(suffix + 6, ctx.total.wrapping_add(2));
                }
            }
            credited = twin;
            credited_suffix = ctx.suffix;
        }
        let chain = Chain {
            found_in,
            suffix,
            state,
            text: successor,
            credited,
            credited_suffix,
            symbol,
        };

        // 9.3 case A
        if self.deficit == 0 {
            if successor == 0 {
                return Err(broken());
            }
            let Some(next) = self.build_chain(&chain, false)? else {
                self.start();
                return Ok(true);
            };
            self.w32(state, next);
            self.current = next;
            return Ok(false);
        }

        self.w8(self.text, symbol);
        self.text += 1;
        if self.text >= self.units_start {
            self.start();
            return Ok(true);
        }
        let mut new_successor = self.text;

        let next = if successor == 0 {
            // Case C
            self.w32(state, new_successor);
            found_in
        } else {
            // Case B
            let next = if self.is_context(successor) {
                self.successor_context(successor)?
            } else {
                match self.build_chain(&chain, true)? {
                    Some(next) => next,
                    None => {
                        self.start();
                        return Ok(true);
                    }
                }
            };
            self.deficit -= 1;
            if self.deficit == 0 {
                new_successor = next;
                if start != found_in {
                    self.text -= 1;
                }
            }
            next
        };

        if start != found_in && !self.add_symbol(start, found_in, freq, symbol, new_successor)? {
            self.start();
            return Ok(true);
        }
        self.current = next;
        Ok(false)
    }

    // 9.4. `None`: a context could not be allocated.
    fn build_chain(&mut self, chain: &Chain, include_state: bool) -> Result<Option<u32>> {
        let Chain {
            found_in,
            state,
            text,
            credited,
            symbol,
            ..
        } = *chain;
        let mut list = [0u32; 64];
        let mut len = 0usize;
        let limit = (self.max_order as usize).min(list.len());
        let mut context = found_in;
        // The suffix of `context`.
        let mut suffix = chain.suffix;
        let mut walk = true;

        if include_state {
            list[0] = state;
            len = 1;
            walk = suffix != 0;
        }
        if walk && credited != 0 {
            context = suffix;
            let successor = self.r32(credited);
            if successor != text {
                context = self.successor_context(successor)?;
                walk = false;
            } else {
                *list
                    .get_mut(len)
                    .filter(|_| len < limit)
                    .ok_or_else(broken)? = credited;
                len += 1;
                suffix = chain.credited_suffix;
                walk = suffix != 0;
            }
        }
        while walk {
            context = suffix;
            if context == 0 {
                return Err(broken());
            }
            let ctx = self.load(context)?;
            let (twin, rec) = self.find(context, &ctx, symbol)?;
            if rec.successor != text {
                context = self.successor_context(rec.successor)?;
                break;
            }
            *list
                .get_mut(len)
                .filter(|_| len < limit)
                .ok_or_else(broken)? = twin;
            len += 1;
            suffix = ctx.suffix;
            walk = suffix != 0;
        }
        if len == 0 {
            return Ok(Some(context));
        }

        // Section 14 item 5: only text already written may be read.
        if text == 0 || text >= self.text {
            return Err(broken());
        }
        let next_symbol = self.r8(text);
        let ctx = self.load(context)?;
        let (_, twin) = self.find(context, &ctx, next_symbol)?;
        let n = ctx.n;
        let freq = if n == 1 {
            twin.freq
        } else {
            let a = twin.freq as i32 - 1;
            let b = i32::from(ctx.total) - n as i32 - a;
            if 2 * a <= b {
                if 5 * a > b { 2 } else { 1 }
            } else if b <= 0 {
                return Err(broken());
            } else {
                (1 + (2 * a + 3 * b - 1) / (2 * b)) as u32
            }
        };
        if freq == 0 || freq > 255 {
            return Err(broken());
        }

        for &listed in list[..len].iter().rev() {
            let Some(new) = self.alloc_context() else {
                return Ok(None);
            };
            let (suffix, successor) = (context.to_le_bytes(), (text + 1).to_le_bytes());
            self.mem.put(
                new,
                [
                    suffix[0],
                    suffix[1],
                    suffix[2],
                    suffix[3],
                    1,
                    0,
                    successor[0],
                    successor[1],
                    successor[2],
                    successor[3],
                    next_symbol,
                    freq as u8,
                ],
            );
            self.w32(listed, new);
            context = new;
        }
        Ok(Some(context))
    }

    // 9.5. `false`: memory ran out.
    fn add_symbol(
        &mut self,
        start: u32,
        found_in: u32,
        freq: u32,
        symbol: u8,
        successor: u32,
    ) -> Result<bool> {
        let found_n = self.context(found_in)?;
        if found_n < 2 {
            return Err(broken());
        }
        let found_n = found_n as i32;
        let s0 = i32::from(self.total(found_in)) - found_n - (freq as i32 - 1);

        let mut context = start;
        let mut steps = 0;
        while context != found_in {
            steps += 1;
            if context == 0 || steps > self.max_order {
                return Err(broken());
            }
            let ctx = self.load(context)?;
            let n = ctx.n;
            let (base, mut total) = if n >= 2 {
                if n >= 256 {
                    return Err(broken());
                }
                let mut base = ctx.states;
                if n % 2 == 0 {
                    let Some(grown) = self.grow(base, n / 2) else {
                        return Ok(false);
                    };
                    base = grown;
                }
                let mut total = ctx.total;
                if 4 * n as i32 <= found_n && u32::from(total) <= 8 * n {
                    total = total.wrapping_add(2);
                }
                if 2 * (n as i32) < found_n {
                    total = total.wrapping_add(1);
                }
                (base, total)
            } else {
                let Some(base) = self.alloc_block(0) else {
                    return Ok(false);
                };
                let rec = ctx.single;
                let own = if rec.freq < 30 { 2 * rec.freq } else { 120 };
                self.put_state(base, rec.successor, rec.symbol, own);
                let total = own + self.seed + u32::from(found_n > 3);
                (base, total as u16)
            };

            let cf = 2 * freq as i32 * (i32::from(total) + 6);
            let sf = s0 + i32::from(total);
            let (new_freq, add) = if cf <= sf {
                (1, 3)
            } else if cf < 4 * sf {
                (2, 3)
            } else if cf < 6 * sf {
                (3, 3)
            } else if cf < 9 * sf {
                (4, 4)
            } else if cf < 12 * sf {
                (5, 5)
            } else if cf < 15 * sf {
                (6, 6)
            } else {
                (7, 7)
            };
            total = total.wrapping_add(add);
            self.put_state(base.wrapping_add(STATE * n), successor, symbol, new_freq);
            let (count, total, states) = (
                ((n + 1) as u16).to_le_bytes(),
                total.to_le_bytes(),
                base.to_le_bytes(),
            );
            self.mem.put(
                context + 4,
                [
                    count[0], count[1], total[0], total[1], states[0], states[1], states[2],
                    states[3],
                ],
            );
            context = ctx.suffix;
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::vec;

    // Records that lie in two pieces of the arena, and unbacked memory.
    #[test]
    fn arena_pieces() {
        let mut arena = Arena::new(2 * CHUNK as u32, u64::MAX).unwrap();
        assert_eq!(arena.get::<4>(CHUNK as u32 - 2), [0; 4]);
        assert_eq!(arena.span(0, 4), None);
        let at = CHUNK as u32 - 3;
        arena.put(at, [1, 2, 3, 4, 5, 6]);
        arena.put(at + 6, [7, 8, 9, 10, 11, 12]);
        assert_eq!(arena.get::<6>(at), [1, 2, 3, 4, 5, 6]);
        assert_eq!(arena.span(at, 6), None);
        assert_eq!(arena.span(at + 6, 6), Some(&[7, 8, 9, 10, 11, 12][..]));
        let symbols = |states: &[u8]| -> Vec<u8> {
            states.chunks_exact(STATE as usize).map(|s| s[4]).collect()
        };
        assert_eq!(arena.with_states(at, 2, symbols), [5, 11]);
        assert_eq!(arena.with_states(at + 6, 1, symbols), [11]);
        assert!(arena.fault == Fault::None);
        arena.put(2 * CHUNK as u32 - 2, [1, 2, 3, 4]);
        assert!(arena.fault == Fault::Bounds);
    }

    #[test]
    fn tables_match_the_document() {
        assert_eq!(
            &CLASS_UNITS[..13],
            &[1, 2, 3, 4, 6, 8, 10, 12, 15, 18, 21, 24, 28]
        );
        assert_eq!(CLASS_UNITS[37], 128);
        assert_eq!((class_of(5), class_of(13), class_of(122)), (4, 8, 36));
        assert_eq!(
            (SEE_ROW[1], SEE_ROW[4], SEE_ROW[6], SEE_ROW[7]),
            (0, 3, 4, 5)
        );
        assert_eq!((SEE_ROW[234], SEE_ROW[235], SEE_ROW[256]), (23, 24, 24));
        let model = Model::new(1 << 20, 2).unwrap();
        let bin = |row: usize, col: usize| model.bin[row * BIN_COLS + col];
        assert_eq!(
            (bin(0, 0), bin(0, 6), bin(1, 62), bin(2, 62)),
            (8594, 3303, 7664, 9844)
        );
        assert_eq!((bin(127, 7), bin(127, 63)), (16193, 16193));
        assert_eq!((model.see[0].sum, model.see[24 * 16 + 15].sum), (80, 1040));
    }

    // Free lists as (units, offsets top first), empty lists left out.
    fn free_lists(model: &Model) -> Vec<(u32, Vec<u32>)> {
        let mut lists = Vec::new();
        for class in 0..CLASSES {
            let mut offsets = Vec::new();
            let mut off = model.free[class];
            while off != 0 {
                offsets.push(off);
                off = model.r32(off + 4);
            }
            if !offsets.is_empty() {
                lists.push((class_units(class), offsets));
            }
        }
        lists
    }

    fn pointers(model: &Model) -> (u32, u32, u32) {
        (model.low, model.high, model.units_start)
    }

    fn units(model: &mut Model, count: u32) -> Option<u32> {
        model.alloc_block(class_of(count))
    }

    // 6.9, sequence A. The model start performs A1 to A3.
    #[test]
    fn allocator_sequence_a() {
        let mut m = Model::new(1 << 20, 2).unwrap();
        assert_eq!(m.current, 1048564);
        assert_eq!(m.states(m.current), 131128);
        assert_eq!(pointers(&m), (132664, 1048564, 131128));
        // A4, A5
        assert_eq!(units(&mut m, 1), Some(132664));
        assert_eq!(units(&mut m, 1), Some(132676));
        assert_eq!(units(&mut m, 1), Some(132688));
        assert_eq!(units(&mut m, 2), Some(132700));
        assert_eq!(pointers(&m), (132724, 1048564, 131128));
        // A6, A7
        m.release(132676, 1);
        m.release(132664, 1);
        assert_eq!(free_lists(&m), [(1, vec![132664, 132676])]);
        assert_eq!(units(&mut m, 1), Some(132664));
        assert_eq!(free_lists(&m), [(1, vec![132676])]);
        // A8 to A12
        assert_eq!(m.grow(132664, 1), Some(132724));
        assert_eq!(m.grow(132724, 2), Some(132748));
        assert_eq!(m.grow(132748, 3), Some(132784));
        assert_eq!(m.grow(132784, 4), Some(132832));
        assert_eq!(m.grow(132832, 5), Some(132832));
        assert_eq!(pointers(&m), (132904, 1048564, 131128));
        let base = vec![(1, vec![132664, 132676]), (2, vec![132724])];
        let mut want = base.clone();
        want.extend([(3, vec![132748]), (4, vec![132784])]);
        assert_eq!(free_lists(&m), want);
        // A13 to A15
        assert_eq!(m.shrink(132832, 6, 3), 132748);
        let mut want = base.clone();
        want.extend([(4, vec![132784]), (6, vec![132832])]);
        assert_eq!(free_lists(&m), want);
        assert_eq!(units(&mut m, 6), Some(132832));
        assert_eq!(m.shrink(132832, 6, 3), 132832);
        let mut want = base.clone();
        want.extend([(3, vec![132868]), (4, vec![132784])]);
        assert_eq!(free_lists(&m), want);
        // A16 to A19
        assert_eq!(units(&mut m, 128), Some(132904));
        assert_eq!(m.shrink(132904, 128, 5), 132904);
        let mut want = vec![(1, vec![132664, 132676]), (2, vec![134416, 132724])];
        want.extend([(3, vec![132868]), (4, vec![132784]), (120, vec![132976])]);
        assert_eq!(free_lists(&m), want);
        assert_eq!(units(&mut m, 13), Some(134440));
        assert_eq!(m.alloc_context(), Some(1048552));
        assert_eq!(pointers(&m), (134620, 1048552, 131128));
        // A20, A21
        let mut last = None;
        for _ in 0..595 {
            last = units(&mut m, 128);
        }
        assert_eq!(last, Some(1047004));
        assert_eq!(m.alloc_context(), Some(1048540));
        assert_eq!(pointers(&m), (1048540, 1048540, 131128));
        assert_eq!(free_lists(&m), want);
        // A22
        m.release(132700, 2);
        m.release(132688, 1);
        // A23: the merge pass runs.
        m.text = 1000;
        assert_eq!(units(&mut m, 8), Some(132976));
        assert_eq!(m.merge_countdown, 255);
        let mut want = vec![(1, vec![132736]), (2, vec![134416]), (3, vec![132868])];
        want.extend([(4, vec![132784]), (6, vec![132664]), (112, vec![133072])]);
        assert_eq!(free_lists(&m), want);
        // A24, A25
        assert_eq!(m.alloc_context(), Some(132736));
        assert_eq!(units(&mut m, 128), Some(129592));
        assert_eq!(m.merge_countdown, 254);
        assert_eq!(pointers(&m), (1048540, 1048540, 129592));
        // A26: exactly 1536 bytes of text space left is not enough.
        m.text = 128056;
        assert_eq!(units(&mut m, 128), None);
        assert_eq!(m.merge_countdown, 253);
        // A27
        assert_eq!(units(&mut m, 100), Some(133072));
        let mut want = vec![(2, vec![134416]), (3, vec![132868]), (4, vec![132784])];
        want.extend([(6, vec![132664]), (12, vec![134272])]);
        assert_eq!(free_lists(&m), want);
        assert_eq!(pointers(&m), (1048540, 1048540, 129592));
        m.health().unwrap();
    }

    // 6.9, sequence B: a joined run longer than 128 units.
    #[test]
    fn allocator_sequence_b() {
        let mut m = Model::new(1 << 20, 2).unwrap();
        for (count, want) in [(128, 132664), (128, 134200), (2, 135736), (128, 135760)] {
            assert_eq!(units(&mut m, count), Some(want));
        }
        assert_eq!(units(&mut m, 1), Some(137296));
        assert_eq!(pointers(&m), (137308, 1048564, 131128));
        let mut last = None;
        for _ in 0..593 {
            last = units(&mut m, 128);
        }
        assert_eq!(last, Some(1046620));
        for _ in 0..34 {
            last = m.alloc_context();
        }
        assert_eq!(last, Some(1048156));
        assert_eq!(pointers(&m), (1048156, 1048156, 131128));
        m.release(132664, 128);
        m.release(135736, 2);
        m.release(131128, 128);
        m.release(134200, 128);
        assert_eq!(
            free_lists(&m),
            [(2, vec![135736]), (128, vec![134200, 131128, 132664])]
        );
        assert_eq!(units(&mut m, 3), Some(134200));
        let small = vec![(1, vec![135724]), (2, vec![135736])];
        let mut want = small.clone();
        want.extend([(124, vec![134236]), (128, vec![132664, 131128])]);
        assert_eq!(free_lists(&m), want);
        assert_eq!(units(&mut m, 128), Some(132664));
        assert_eq!(units(&mut m, 128), Some(131128));
        assert_eq!(units(&mut m, 20), Some(134236));
        let mut want = small.clone();
        want.extend([(3, vec![135688]), (100, vec![134488])]);
        assert_eq!(free_lists(&m), want);
        m.health().unwrap();
    }
}
