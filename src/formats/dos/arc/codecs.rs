// The methods of the ARC family. Section numbers refer to docs/arc/README.md.

use crate::compat::{Vec, vec};
use crate::formats::amiga::lzh::{self, StreamEnd};
use crate::formats::common::lzw::{self, LzwError};

#[cfg(feature = "edit")]
pub(super) mod encode;

pub(super) type Decoded = core::result::Result<Vec<u8>, &'static str>;

const TOO_LONG: &str = "has more data than its size says";
const TRUNCATED: &str = "has truncated compressed data";
const DAMAGED: &str = "has damaged compressed data";
const NO_MEMORY: &str = "cannot be allocated";

// `step` and the run-length step behind it, which sensible encoders feed at
// most two bytes per output byte. `work` grows by what `step` yields.
fn with_runs(step: impl FnOnce(usize) -> Decoded, limit: usize, work: &mut usize) -> Decoded {
    let most = limit.saturating_mul(2).saturating_add(4096);
    let runs = step(most.min(crate::limits::max_decompressed_size()))?;
    *work += runs.len();
    expand_runs(&runs, limit)
}

pub(super) fn name(method: Method) -> &'static str {
    match method {
        Method::Stored => "stored",
        Method::Packed => "packed",
        Method::Squeezed => "squeezed",
        Method::Hashed | Method::HashedRuns(_) | Method::Crunched => "crunched",
        Method::Squashed => "squashed",
        Method::Crushed => "crushed",
        Method::Trimmed => "trimmed",
        Method::Distilled => "distilled",
        Method::Compressed => "compressed",
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Method {
    Stored,
    Packed,
    Squeezed,
    Hashed,
    HashedRuns(Hash),
    Crunched,
    Squashed,
    Crushed,
    Trimmed,
    Distilled,
    Compressed,
}

// At most `limit` bytes; more is an error. `work` grows by the bytes that all
// steps yield.
pub(super) fn decode(method: Method, packed: &[u8], limit: usize, work: &mut usize) -> Decoded {
    let out = match method {
        Method::Stored => {
            let mut out = Vec::new();
            append(&mut out, packed, limit)?;
            out
        }
        Method::Packed => expand_runs(packed, limit)?,
        Method::Squeezed => with_runs(|most| unsqueeze(packed, most), limit, work)?,
        Method::Hashed => uncrunch_hashed(packed, Hash::A, limit)?,
        Method::HashedRuns(hash) => {
            with_runs(|most| uncrunch_hashed(packed, hash, most), limit, work)?
        }
        Method::Crunched => with_runs(|most| uncrunch(packed, most), limit, work)?,
        Method::Squashed => unlzw(packed, 13, limit)?,
        Method::Crushed => with_runs(|most| uncrush(packed, most), limit, work)?,
        Method::Trimmed => with_runs(|most| untrim(packed, most), limit, work)?,
        Method::Distilled => undistill(packed, limit)?,
        Method::Compressed => match packed.split_first() {
            None => Vec::new(),
            Some((width, codes)) => unlzw(codes, u32::from(width & 0x1F), limit)?,
        },
    };
    *work += out.len();
    Ok(out)
}

fn append(out: &mut Vec<u8>, bytes: &[u8], limit: usize) -> Result<(), &'static str> {
    if bytes.len() > limit - out.len() {
        return Err(TOO_LONG);
    }
    out.try_reserve(bytes.len()).map_err(|_| NO_MEMORY)?;
    out.extend_from_slice(bytes);
    Ok(())
}

// Section 3.1.
fn expand_runs(packed: &[u8], limit: usize) -> Decoded {
    const ESCAPE: u8 = 0x90;
    let mut out = Vec::new();
    let mut last = 0;
    let mut rest = packed;
    while !rest.is_empty() {
        let plain = rest
            .iter()
            .position(|&byte| byte == ESCAPE)
            .unwrap_or(rest.len());
        append(&mut out, &rest[..plain], limit)?;
        last = rest[..plain].last().copied().unwrap_or(last);
        let Some(&count) = rest.get(plain + 1) else {
            break;
        };
        if count == 0 {
            // `last` stays.
            append(&mut out, &[ESCAPE], limit)?;
        } else {
            append(&mut out, &[last; 254][..usize::from(count - 1)], limit)?;
        }
        rest = &rest[plain + 2..];
    }
    Ok(out)
}

// Least significant bit first.
struct Bits<'a> {
    data: &'a [u8],
    held: u64,
    count: u32,
}

impl<'a> Bits<'a> {
    const fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            held: 0,
            count: 0,
        }
    }

    // Up to 32 bits, with zeros behind the end.
    fn peek(&mut self, bits: u32) -> usize {
        while self.count < bits {
            let Some((&byte, rest)) = self.data.split_first() else {
                break;
            };
            self.held |= u64::from(byte) << self.count;
            self.count += 8;
            self.data = rest;
        }
        (self.held & ((1 << bits) - 1)) as usize
    }

    fn skip(&mut self, bits: u32) -> Result<(), &'static str> {
        self.count = self.count.checked_sub(bits).ok_or(TRUNCATED)?;
        self.held >>= bits;
        Ok(())
    }

    fn read(&mut self, bits: u32) -> Result<usize, &'static str> {
        let value = self.peek(bits);
        self.skip(bits)?;
        Ok(value)
    }
}

// A prefix code given as a tree. Codes of at most `FAST` bits are looked up,
// unless there is too little data to be worth it.
struct Code<F> {
    // What follows for each bit: another node, or a symbol.
    step: F,
    root: usize,
    // No sound code is longer.
    max_len: usize,
    // Symbol and length; length 0 for codes to be walked.
    fast: Vec<(u16, u8)>,
}

#[derive(Clone, Copy)]
enum Node {
    Inner(usize),
    Symbol(usize),
}

const FAST: u32 = 10;

impl<F: Fn(usize, usize) -> Result<Node, &'static str>> Code<F> {
    fn new(root: usize, max_len: usize, packed_len: usize, step: F) -> Self {
        let size = if packed_len < 1 << FAST { 0 } else { 1 << FAST };
        let mut fast = vec![(0, 0); size];
        for (bits, slot) in fast.iter_mut().enumerate() {
            let mut node = root;
            for len in 0..FAST {
                match step(node, (bits >> len) & 1) {
                    Ok(Node::Inner(next)) => node = next,
                    Ok(Node::Symbol(symbol)) => {
                        *slot = (symbol as u16, len as u8 + 1);
                        break;
                    }
                    Err(_) => break,
                }
            }
        }
        Self {
            step,
            root,
            max_len,
            fast,
        }
    }

    fn read(&self, bits: &mut Bits<'_>) -> Result<usize, &'static str> {
        match self.fast.get(bits.peek(FAST)) {
            None | Some((_, 0)) => {}
            Some(&(symbol, len)) => {
                bits.skip(u32::from(len))?;
                return Ok(usize::from(symbol));
            }
        }
        let mut node = self.root;
        for _ in 0..self.max_len {
            match (self.step)(node, bits.read(1)?)? {
                Node::Inner(next) => node = next,
                Node::Symbol(symbol) => return Ok(symbol),
            }
        }
        Err(DAMAGED)
    }
}

const END: usize = 256;

// Section 3.2, without the run-length step.
fn unsqueeze(packed: &[u8], limit: usize) -> Decoded {
    let count = packed
        .first_chunk()
        .map(|&bytes| usize::from(u16::from_le_bytes(bytes)))
        .ok_or(TRUNCATED)?;
    if count == 0 {
        return Ok(Vec::new());
    }
    if count > 256 {
        return Err(DAMAGED);
    }
    let table = packed.get(2..2 + count * 4).ok_or(TRUNCATED)?;
    let step = |node: usize, bit: usize| {
        let at = node * 4 + bit * 2;
        let value = i16::from_le_bytes([table[at], table[at + 1]]);
        match usize::try_from(value) {
            Ok(next) if next < count => Ok(Node::Inner(next)),
            Ok(_) => Err(DAMAGED),
            Err(_) => match usize::from(!(value as u16)) {
                symbol @ 0..=END => Ok(Node::Symbol(symbol)),
                _ => Err(DAMAGED),
            },
        }
    };
    let code = Code::new(0, count, packed.len(), step);
    let mut bits = Bits::new(&packed[2 + count * 4..]);
    let mut out = Vec::new();
    loop {
        match code.read(&mut bits)? {
            END => return Ok(out),
            byte => append(&mut out, &[byte as u8], limit)?,
        }
    }
}

const SLOTS: usize = 4096;
const FREE_SLOTS: usize = SLOTS - 256;
const NO_PREFIX: u16 = 0xFFFF;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Hash {
    // Methods 5 and 6.
    A,
    // Method 7.
    B,
}

#[derive(Clone, Copy, Default)]
struct Slot {
    used: bool,
    prefix: u16,
    byte: u8,
    // A later slot of the chain, or 0.
    link: u16,
    // Distance to a later slot, with only used ones between; 0 if unused.
    skip: u16,
}

// Chains and runs of used slots get shortcuts when they are walked, as many
// strings can have the same key.
struct HashTable {
    hash: Hash,
    slots: Vec<Slot>,
    #[cfg(test)]
    steps: usize,
}

impl HashTable {
    fn new(hash: Hash) -> Self {
        let mut table = Self {
            hash,
            slots: vec![Slot::default(); SLOTS],
            #[cfg(test)]
            steps: 0,
        };
        for byte in 0..=255 {
            table.add(NO_PREFIX, byte);
        }
        table
    }

    fn chain_end(&mut self, mut at: usize) -> usize {
        while self.slots[at].link != 0 {
            #[cfg(test)]
            {
                self.steps += 1;
            }
            let next = usize::from(self.slots[at].link);
            if self.slots[next].link != 0 {
                self.slots[at].link = self.slots[next].link;
            }
            at = next;
        }
        at
    }

    // The first unused slot from `at` on.
    fn unused(&mut self, mut at: usize) -> usize {
        while self.slots[at].skip != 0 {
            #[cfg(test)]
            {
                self.steps += 1;
            }
            let next = (at + usize::from(self.slots[at].skip)) % SLOTS;
            self.slots[at].skip += self.slots[next].skip;
            at = next;
        }
        at
    }

    // Returns the slot. There must be an unused one.
    fn add(&mut self, prefix: u16, byte: u8) -> usize {
        let key = u32::from(prefix.wrapping_add(u16::from(byte)));
        let hash = match self.hash {
            Hash::A => {
                let key = key | 0x800;
                key.wrapping_mul(key) >> 6
            }
            Hash::B => key * 15_073,
        };
        let mut at = hash as usize % SLOTS;
        if self.slots[at].used {
            let last = self.chain_end(at);
            at = self.unused((last + 101) % SLOTS);
            // Slot 0 does not extend a chain: the next string replaces it.
            self.slots[last].link = at as u16;
        }
        self.slots[at] = Slot {
            used: true,
            prefix,
            byte,
            link: 0,
            skip: 1,
        };
        at
    }
}

// Section 3.3, without the run-length step.
fn uncrunch_hashed(packed: &[u8], hash: Hash, limit: usize) -> Decoded {
    let mut table = HashTable::new(hash);
    let mut added = 0;
    let mut previous = None;
    let mut first = 0;
    let mut out = Vec::new();
    let mut string = Vec::with_capacity(SLOTS);
    for index in 0..packed.len() * 2 / 3 {
        let at = index / 2 * 3;
        let code = if index % 2 == 0 {
            (usize::from(packed[at]) << 4) | usize::from(packed[at + 1] >> 4)
        } else {
            (usize::from(packed[at + 1] & 15) << 8) | usize::from(packed[at + 2])
        };
        string.clear();
        let mut from = code;
        if !table.slots[code].used {
            from = previous.ok_or(DAMAGED)?;
            string.push(first);
        }
        loop {
            let slot = table.slots[from];
            if !slot.used || string.len() > SLOTS {
                return Err(DAMAGED);
            }
            string.push(slot.byte);
            if slot.prefix == NO_PREFIX {
                break;
            }
            from = usize::from(slot.prefix);
        }
        string.reverse();
        first = string[0];
        append(&mut out, &string, limit)?;
        match previous {
            Some(previous) if added < FREE_SLOTS => {
                table.add(previous as u16, first);
                added += 1;
            }
            _ => {}
        }
        previous = Some(code);
    }
    Ok(out)
}

// Sections 3.4 to 3.6.
fn unlzw(codes: &[u8], width: u32, limit: usize) -> Decoded {
    lzw::decode(codes, width, true, limit, false).map_err(|error| match error {
        LzwError::Corrupt(_) => DAMAGED,
        LzwError::Limit => TOO_LONG,
    })
}

fn uncrunch(packed: &[u8], limit: usize) -> Decoded {
    match packed.split_first() {
        None => Ok(Vec::new()),
        Some((12, codes)) => unlzw(codes, 12, limit),
        Some(_) => Err(DAMAGED),
    }
}

const CRUSH_FIRST: usize = 257;
const CRUSH_SYMBOLS: usize = 8192;
const CRUSH_MARKS: usize = 500;

struct Crushed {
    prefixes: Vec<u16>,
    bytes: Vec<u8>,
    uses: Vec<u8>,
    count: usize,
    cursor: usize,
}

impl Crushed {
    // Replacement can make chains of damaged data endless.
    fn chain(&self, mut symbol: usize, mut each: impl FnMut(usize)) -> Result<u8, &'static str> {
        for _ in 0..CRUSH_SYMBOLS {
            each(symbol);
            if symbol < END {
                return Ok(symbol as u8);
            }
            symbol = usize::from(self.prefixes[symbol]);
        }
        Err(DAMAGED)
    }

    fn victim(&mut self) -> usize {
        let start = self.cursor;
        let mut victim = start;
        let mut lowest = u8::MAX;
        loop {
            self.cursor += 1;
            if self.cursor == CRUSH_SYMBOLS {
                self.cursor = CRUSH_FIRST;
            }
            let uses = &mut self.uses[self.cursor];
            if *uses < lowest {
                lowest = *uses;
                victim = self.cursor;
            }
            *uses = uses.saturating_sub(1);
            if *uses == 0 || self.cursor == start {
                return victim;
            }
        }
    }
}

// The state that decoder and encoder share.
struct Crusher {
    table: Crushed,
    marks: [bool; CRUSH_MARKS],
    position: usize,
    marked: usize,
    flagged: bool,
    width: u32,
    grow_at: i32,
    previous: Option<usize>,
}

impl Crusher {
    fn new() -> Self {
        let mut crusher = Self {
            table: Crushed {
                prefixes: vec![0; CRUSH_SYMBOLS],
                bytes: vec![0; CRUSH_SYMBOLS],
                uses: vec![0; CRUSH_SYMBOLS],
                count: CRUSH_FIRST,
                cursor: CRUSH_FIRST,
            },
            marks: [false; CRUSH_MARKS],
            position: 0,
            marked: 0,
            flagged: true,
            width: 1,
            grow_at: 0,
            previous: None,
        };
        crusher.set_growth();
        crusher
    }

    fn set_growth(&mut self) {
        self.grow_at = (1 << self.width) - if self.flagged { 0 } else { 256 };
    }

    // Steps 2 to 6, and 8. Returns the table entry that was made.
    fn enter(&mut self, symbol: usize) -> Result<Option<usize>, &'static str> {
        let table = &mut self.table;
        let is_next = symbol == table.count && symbol < CRUSH_SYMBOLS;
        if symbol >= table.count && !(is_next && self.previous.is_some()) {
            return Err(DAMAGED);
        }
        if !is_next {
            let mut uses = core::mem::take(&mut table.uses);
            table.chain(symbol, |at| uses[at] = 4)?;
            table.uses = uses;
        }

        self.marked -= usize::from(self.marks[self.position]);
        self.marks[self.position] = symbol > END;
        self.marked += usize::from(self.marks[self.position]);
        self.position = (self.position + 1) % CRUSH_MARKS;
        if self.flagged != (self.marked < 375) {
            self.flagged = !self.flagged;
            self.set_growth();
        }

        let table = &mut self.table;
        let mut entry = None;
        if let Some(previous) = self.previous {
            let first = table.chain(if is_next { previous } else { symbol }, |_| {})?;
            let at = if table.count < CRUSH_SYMBOLS {
                table.count += 1;
                table.count - 1
            } else {
                table.victim()
            };
            table.prefixes[at] = previous as u16;
            table.bytes[at] = first;
            table.uses[at] = 2;
            entry = Some(at);
        }
        self.previous = Some(symbol);
        if (table.count - CRUSH_FIRST) as i32 >= self.grow_at {
            self.width += 1;
            self.set_growth();
        }
        Ok(entry)
    }

    // The string of `symbol`, last byte first.
    fn string(&self, symbol: usize, mut each: impl FnMut(u8)) -> Result<(), &'static str> {
        let bytes = &self.table.bytes;
        self.table
            .chain(symbol, |at| {
                each(if at < END { at as u8 } else { bytes[at] });
            })
            .map(|_| ())
    }
}

// Section 3.7, without the run-length step.
fn uncrush(packed: &[u8], limit: usize) -> Decoded {
    let mut bits = Bits::new(packed);
    let mut crusher = Crusher::new();
    let mut out: Vec<u8> = Vec::new();
    loop {
        let symbol = if crusher.flagged {
            match bits.read(1)? {
                0 => bits.read(8)?,
                _ => bits.read(crusher.width)? + END,
            }
        } else {
            match bits.read(crusher.width)? {
                byte @ 0..END => byte ^ 0xFF,
                symbol => symbol,
            }
        };
        if symbol == END {
            return Ok(out);
        }
        crusher.enter(symbol)?;
        let start = out.len();
        out.try_reserve(CRUSH_SYMBOLS).map_err(|_| NO_MEMORY)?;
        crusher.string(symbol, |byte| out.push(byte))?;
        if out.len() > limit {
            return Err(TOO_LONG);
        }
        out[start..].reverse();
    }
}

// Section 3.8, without the run-length step.
fn untrim(packed: &[u8], limit: usize) -> Decoded {
    let stream = lzh::decode_trimmed(packed, limit).map_err(|_| NO_MEMORY)?;
    match stream.end {
        StreamEnd::Marked => Ok(stream.data),
        StreamEnd::OverLimit => Err(TOO_LONG),
        StreamEnd::Broken => Err(DAMAGED),
    }
}

// Distance slots by code length; codes with the first bit on the left.
const SLOT_CODES: [(u32, &[u8]); 6] = [
    (3, &[0b000]),
    (4, &[0b0100, 0b0010, 0b0011]),
    (
        5,
        &[
            0b10000, 0b01100, 0b01010, 0b01110, 0b10001, 0b01101, 0b01011, 0b01111,
        ],
    ),
    (
        6,
        &[
            0b101000, 0b100100, 0b101100, 0b101010, 0b100110, 0b101110, 0b101001, 0b100101,
            0b101101, 0b101011, 0b100111, 0b101111,
        ],
    ),
    (
        7,
        &[
            0b1100000, 0b1110000, 0b1101000, 0b1100100, 0b1110100, 0b1101100, 0b1100010, 0b1110010,
            0b1101010, 0b1100110, 0b1110110, 0b1101110, 0b1100001, 0b1110001, 0b1101001, 0b1100101,
            0b1110101, 0b1101101, 0b1100011, 0b1110011, 0b1101011, 0b1100111, 0b1110111, 0b1101111,
        ],
    ),
    (
        8,
        &[
            0b11110000, 0b11111000, 0b11110100, 0b11111100, 0b11110010, 0b11111010, 0b11110110,
            0b11111110, 0b11110001, 0b11111001, 0b11110101, 0b11111101, 0b11110011, 0b11111011,
            0b11110111, 0b11111111,
        ],
    ),
];

// Slot and code length for the next eight bits. The code is complete.
fn slot_table() -> [(u8, u8); 256] {
    let mut table = [(0, 0); 256];
    let mut slot = 0;
    for (len, codes) in SLOT_CODES {
        for code in codes {
            let first = usize::from(code.reverse_bits() >> (8 - len));
            for entry in table.iter_mut().skip(first).step_by(1 << len) {
                *entry = (slot, len as u8);
            }
            slot += 1;
        }
    }
    table
}

// Beside the slot: one more once 4, 68, 196, 452... bytes exist.
fn distance_bits(produced: usize) -> u32 {
    match produced {
        0..4 => 0,
        _ => ((produced + 60).ilog2() - 5).min(7),
    }
}

// Section 3.9.
fn undistill(packed: &[u8], limit: usize) -> Decoded {
    let mut bits = Bits::new(packed);
    let count = bits.read(16)?;
    let width = bits.read(8)? as u32;
    if !(2..=628).contains(&count) || count % 2 != 0 || !(1..=12).contains(&width) {
        return Err(DAMAGED);
    }
    let mut entries = Vec::with_capacity(count);
    for _ in 0..count {
        entries.push(bits.read(width)?);
    }
    let step = |node: usize, bit: usize| match entries[node + bit] {
        next if next < count && next % 2 == 0 => Ok(Node::Inner(next)),
        next if next < count => Err(DAMAGED),
        symbol if symbol - count <= 314 => Ok(Node::Symbol(symbol - count)),
        _ => Err(DAMAGED),
    };
    let code = Code::new(count - 2, count / 2, packed.len(), step);
    let slots = slot_table();
    let mut out: Vec<u8> = Vec::new();
    loop {
        let symbol = code.read(&mut bits)?;
        if symbol < END {
            append(&mut out, &[symbol as u8], limit)?;
            continue;
        }
        if symbol == END {
            return Ok(out);
        }
        let len = symbol - 254;
        let (slot, slot_len) = slots[bits.peek(8)];
        bits.skip(u32::from(slot_len))?;
        let extra = distance_bits(out.len());
        let distance = (usize::from(slot) << extra) + bits.read(extra)? + 1;
        if len > limit - out.len() {
            return Err(TOO_LONG);
        }
        out.try_reserve(len).map_err(|_| NO_MEMORY)?;
        for _ in 0..len {
            // The window starts as spaces.
            let byte = out
                .len()
                .checked_sub(distance)
                .map_or(b' ', |from| out[from]);
            out.push(byte);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S1: &[u8] = b"ABABABABA------------\x90ABAB";
    const T: &[u8] = b"the cat sat on the mat; the cat sat on the hat.";

    fn hex(text: &str) -> Vec<u8> {
        text.split_whitespace()
            .map(|byte| u8::from_str_radix(byte, 16).unwrap())
            .collect()
    }

    fn run(method: Method, packed: &[u8], limit: usize) -> Decoded {
        decode(method, packed, limit, &mut 0)
    }

    // The examples of section 3.
    fn examples() -> Vec<(Method, Vec<u8>, Vec<u8>)> {
        let hashed_t = "d8 ea 65 99 c7 cf 91 68 90 d8 e7 cf d4 b5 20 7c fc 3d bf 97 cf c0 \
             6b 08 bb 65 20 eb 41 6b 19 dd 0c e4 0b ae c8 91 e8 20 fb 08 a6 55 20 b5 f0";
        let spaces_t = "1e 00 09 8b 18 35 8a 04 40 80 c7 90 06 fe 10 40 00 d3 07 03 49 86 3e \
             32 c9 12 68 90 04 0a 10 2c 38 c0 a0 40 c3 a2 f3 f3 b9 c9 2b 09 d5 01 f7 86 3f ee 11";
        let squashed = "41 84 04 1C 28 B0 85 C1 83 08 0D 42 22 08";
        let squeezed = "06 00 be ff 01 00 bd ff 02 00 03 00 04 00 d2 ff ff fe 6f ff 05 00 ff ff \
             f3 ff 92 64 ee df 93 16";
        let trimmed_t = "00 FA 7C 75 9E FF 6E 2E 17 FE 34 07 FB FD 5C 8E 07 7E 70 2D F1 E3 C1 \
             13 21 7C 4B 36 F7 51 80";
        [
            (
                Method::Packed,
                "41 42 2D 90 0C 90 00 41",
                &b"AB------------\x90A"[..],
            ),
            (Method::Packed, "41 90 01", b"A"),
            (Method::Packed, "90 03 41 90", b"\0\0A"),
            (Method::Packed, "41 90 00 41 90 03 42", b"A\x90AAAB"),
            (Method::Packed, "90 00 90 03", b"\x90\0\0"),
            (Method::Squeezed, squeezed, S1),
            (Method::Squeezed, "01 00 FF FE FF FE 01", b""),
            (
                Method::HashedRuns(Hash::A),
                "0A 50 82 D6 69 8B 37 7B 1E 4F F2 C1 4F F8 00 03 80",
                S1,
            ),
            (
                Method::HashedRuns(Hash::B),
                "84 03 21 E4 2F 23 D2 2E AC 3A F7 AB 3A F5 1F 9C 50",
                S1,
            ),
            (Method::Hashed, hashed_t, T),
            (
                Method::Crunched,
                "0C 41 84 04 1C 28 B0 05 24 06 90 00 10 04",
                S1,
            ),
            (Method::Squashed, squashed, S1),
            (Method::Compressed, &format!("10 {squashed}"), S1),
            (Method::Crushed, "82 08 FD 6A 01 89 01 24 80 14 00", S1),
            (
                Method::Trimmed,
                "E6 F3 A4 40 3B 91 CC C6 0E 32 38 13 18",
                S1,
            ),
            (Method::Trimmed, trimmed_t, T),
            (
                Method::Distilled,
                "08 00 09 4a 10 a2 48 d2 50 00 00 02 3b 89",
                b" ABABABABA",
            ),
            (Method::Distilled, spaces_t, &[b"   ", T].concat()),
        ]
        .into_iter()
        .map(|(method, packed, out)| (method, hex(packed), out.to_vec()))
        .collect()
    }

    #[test]
    fn decodes_the_examples() {
        for (method, packed, expected) in examples() {
            let what = name(method);
            for limit in [expected.len(), 1 << 20] {
                assert_eq!(run(method, &packed, limit), Ok(expected.clone()), "{what}");
            }
            if let Some(short) = expected.len().checked_sub(1) {
                assert_eq!(run(method, &packed, short), Err(TOO_LONG), "{what}");
            }
            // Without its end the result is wrong, or an error.
            for cut in 0..packed.len() {
                let _ = run(method, &packed[..cut], expected.len());
            }
        }
    }

    // The examples come from another encoder. Its trees, and its use of a string
    // that is only being made, differ for the methods left out.
    #[cfg(feature = "edit")]
    #[test]
    fn encodes_the_examples() {
        for (method, packed, plain) in examples() {
            let same = matches!(
                method,
                Method::Hashed
                    | Method::HashedRuns(_)
                    | Method::Crunched
                    | Method::Squashed
                    | Method::Trimmed
                    | Method::Compressed
            );
            if same {
                let found = encode::encode(method, 16, &plain).unwrap().data;
                assert_eq!(found, packed, "{}", name(method));
            }
        }
    }

    #[test]
    fn the_hash_tables_start_as_described() {
        for (hash, first, crc) in [(Hash::A, 0x800, 0xFD8E), (Hash::B, 0x51F, 0x29A1)] {
            let table = HashTable::new(hash);
            let mut slots = vec![0u16; 256];
            for (at, slot) in table.slots.iter().enumerate() {
                if slot.used {
                    slots[usize::from(slot.byte)] = at as u16;
                }
            }
            assert_eq!(slots[0], first);
            let bytes: Vec<u8> = slots.iter().flat_map(|slot| slot.to_le_bytes()).collect();
            let big: Vec<u8> = slots.iter().flat_map(|slot| slot.to_be_bytes()).collect();
            let crcs = [&bytes, &big].map(|bytes| crate::formats::common::crc16::arc(bytes));
            assert!(crcs.contains(&crc), "{crcs:04X?}");
        }
    }

    // Section 3.3 to the letter.
    fn place(slots: &mut [Option<u16>], hash: Hash, prefix: u16, byte: u8) -> usize {
        let key = usize::from(prefix.wrapping_add(u16::from(byte)));
        let mut at = match hash {
            Hash::A => ((key | 0x800) * (key | 0x800)) >> 6,
            Hash::B => key * 15_073,
        } % SLOTS;
        if slots[at].is_some() {
            while let Some(next @ 1..) = slots[at] {
                at = usize::from(next);
            }
            let last = at;
            at = (at + 101) % SLOTS;
            while slots[at].is_some() {
                at = (at + 1) % SLOTS;
            }
            slots[last] = Some(at as u16);
        }
        slots[at] = Some(0);
        at
    }

    #[test]
    fn strings_with_few_keys_are_placed_as_described_and_fast() {
        for hash in [Hash::A, Hash::B] {
            for keys in [1, 2, 50, 700, 4096] {
                let mut table = HashTable::new(hash);
                let mut slots = vec![None; SLOTS];
                for byte in 0..=255 {
                    place(&mut slots, hash, NO_PREFIX, byte);
                }
                let mut seed = 1u32;
                for _ in 0..FREE_SLOTS {
                    seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                    let prefix = ((seed >> 16) % keys) as u16;
                    let expected = place(&mut slots, hash, prefix, 7);
                    assert_eq!(table.add(prefix, 7), expected, "{keys}");
                }
                assert!(table.steps < 8 * SLOTS, "{keys}: {}", table.steps);
            }
        }
    }

    #[test]
    fn damaged_trees_are_rejected() {
        for packed in [
            // Too many nodes, a node out of range, a symbol out of range, a loop.
            "01 01",
            "01 00 01 00 FF FE 00",
            "01 00 FE FE FF FE 00",
            "01 00 00 00 00 00 00 00 00 00 00 00 00",
        ] {
            assert!(unsqueeze(&hex(packed), 100).is_err(), "{packed}");
        }
        for packed in [
            "01 00 09 00 00 00",
            "00 00 09 00 00 00",
            "02 00 00 00 00 00",
            "02 00 0D 00 00 00",
            "02 00 08 00 00 00 00",
            "04 00 08 01 01 01 01 00",
            "02 00 0C FF FF FF 00",
        ] {
            assert!(undistill(&hex(packed), 100).is_err(), "{packed}");
        }
    }

    #[test]
    fn damaged_streams_end() {
        // A generator is enough to reach every state.
        let mut seed = 0x2545_F491u32;
        let mut noise = |len: usize| -> Vec<u8> {
            (0..len)
                .map(|_| {
                    seed ^= seed << 13;
                    seed ^= seed >> 17;
                    seed ^= seed << 5;
                    seed as u8
                })
                .collect()
        };
        let mut methods = examples();
        methods.dedup_by_key(|(method, ..)| core::mem::discriminant(method));
        for (method, packed, _) in methods {
            for _ in 0..200 {
                let mut data = packed.clone();
                let from = data.len() / 2;
                data.truncate(from);
                data.extend(noise(3000));
                let mut work = 0;
                if let Ok(out) = decode(method, &data, 50_000, &mut work) {
                    assert!(out.len() <= 50_000 && work <= 200_000);
                }
            }
        }
    }
}
