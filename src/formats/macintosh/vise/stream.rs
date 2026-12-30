// The two compression methods: a deflate variant and an older LZ+Huffman one.

use super::Reason;
use crate::compat::Vec;
use crate::limits::prealloc_hint;

// Largest growth either method can reach.
pub(super) const DEFLATE_RATIO: usize = 1032;
pub(super) const OLD_RATIO: usize = 188;

const FAST_BITS: usize = 10;
const MAX_CODE: usize = 31;

type Step<T> = core::result::Result<T, Reason>;

// What came out of a stream, up to the point where it is damaged.
#[derive(Default)]
pub(super) struct Unpacked {
    pub data: Vec<u8>,
    pub fault: Option<Reason>,
    // Whole bytes left behind the end of the stream.
    pub unread: usize,
    // Blocks with code tables of their own.
    pub tables: usize,
}

#[rustfmt::skip]
const SUBSTITUTION: [u8; 256] = [
    0x6A, 0xB7, 0x36, 0xEC, 0x15, 0xD9, 0xC8, 0x73, 0xE8, 0x38, 0x9A, 0xDF, 0x21, 0x25, 0xD0, 0xCC,
    0xFD, 0xDC, 0x16, 0xD7, 0xE3, 0x43, 0x05, 0xC5, 0x8F, 0x48, 0xDA, 0xF2, 0x3F, 0x10, 0x23, 0x6C,
    0x77, 0x7C, 0xF9, 0xA0, 0xA3, 0xE9, 0xED, 0x46, 0x8B, 0xD8, 0xAC, 0x54, 0xCE, 0x2D, 0x19, 0x5E,
    0x6D, 0x7D, 0x87, 0x5D, 0xFA, 0x5B, 0x9B, 0xE0, 0xC7, 0xEE, 0x9F, 0x52, 0xA9, 0xB9, 0x0A, 0xD1,
    0xFE, 0x78, 0x76, 0x4A, 0x3D, 0x44, 0x5A, 0x96, 0x90, 0x1F, 0x26, 0x9D, 0x58, 0x1B, 0x8E, 0x57,
    0x59, 0xC3, 0x0B, 0x6B, 0xFC, 0x1D, 0xE6, 0xA2, 0x7F, 0x92, 0x4F, 0x40, 0xB4, 0x06, 0x72, 0x4D,
    0xF4, 0x34, 0xAA, 0xD2, 0x49, 0xAD, 0xEF, 0x22, 0x1A, 0xB5, 0xBA, 0xBF, 0x29, 0x68, 0x89, 0x93,
    0x3E, 0x32, 0x04, 0xF5, 0xDE, 0xE1, 0x6F, 0xFB, 0x67, 0xE4, 0x7E, 0x08, 0xAF, 0xF0, 0xAB, 0x41,
    0x82, 0xEA, 0x50, 0x0F, 0x2A, 0xC6, 0x35, 0xB3, 0xA8, 0xCA, 0xE5, 0x4C, 0x45, 0x8A, 0x97, 0xAE,
    0xD6, 0x66, 0x27, 0x53, 0xC9, 0x1C, 0x3C, 0x03, 0x99, 0xC1, 0x09, 0x2E, 0x69, 0x37, 0x8D, 0x2F,
    0x60, 0xC2, 0xA6, 0x18, 0x4E, 0x7A, 0xB8, 0xCF, 0xA7, 0x3A, 0x17, 0xD5, 0x9E, 0xF1, 0x84, 0x51,
    0x0D, 0xA4, 0x64, 0xC4, 0x1E, 0xB1, 0x30, 0x98, 0xBB, 0x79, 0x01, 0xF6, 0x62, 0x0E, 0xB2, 0x63,
    0x91, 0xCB, 0xFF, 0x80, 0x71, 0xE7, 0xD4, 0x00, 0xDB, 0x75, 0x2C, 0xBD, 0x39, 0x33, 0x94, 0xBC,
    0x8C, 0x3B, 0xB6, 0x20, 0x85, 0x24, 0x88, 0x2B, 0x70, 0x83, 0x6E, 0x7B, 0x9C, 0xBE, 0x14, 0x47,
    0x65, 0x4B, 0x56, 0x81, 0xF8, 0x12, 0x11, 0x28, 0xEB, 0x55, 0x74, 0xA1, 0x31, 0xF7, 0xB0, 0x13,
    0x86, 0xDD, 0x5F, 0x42, 0xD3, 0x02, 0x61, 0x95, 0x0C, 0x5C, 0xA5, 0xCD, 0xC0, 0x07, 0xE2, 0xF3,
];

// Undoes how a deflate stream is stored. Tables lack the substitution.
pub(super) fn restore(bytes: &mut [u8], substituted: bool) {
    for pair in bytes.chunks_exact_mut(2) {
        pair.swap(0, 1);
    }
    if substituted {
        for byte in bytes {
            *byte = SUBSTITUTION[usize::from(*byte)];
        }
    }
}

struct Bits<'a> {
    input: &'a [u8],
    // First byte not yet in `bits`.
    pos: usize,
    // The next bit is the lowest one; zeros at and above `count`.
    bits: u64,
    count: usize,
}

impl<'a> Bits<'a> {
    const fn new(input: &'a [u8], pos: usize) -> Self {
        Self {
            input,
            pos,
            bits: 0,
            count: 0,
        }
    }

    // At least 56 bits, unless the input ends before that.
    fn refill(&mut self) {
        while self.count < 56 {
            let Some(&byte) = self.input.get(self.pos) else {
                return;
            };
            self.bits |= u64::from(byte) << self.count;
            self.count += 8;
            self.pos += 1;
        }
    }

    fn consume(&mut self, len: usize) -> Step<()> {
        if len > self.count {
            return Err(Reason::Damaged);
        }
        self.bits >>= len;
        self.count -= len;
        Ok(())
    }

    // Up to 16 bits.
    fn take(&mut self, len: usize) -> Step<usize> {
        if self.count < len {
            self.refill();
        }
        let value = (self.bits & ((1 << len) - 1)) as usize;
        self.consume(len)?;
        Ok(value)
    }

    // Position behind the last byte of which a bit was used.
    const fn position(&self) -> usize {
        self.pos - self.count / 8
    }

    fn unread(&self) -> usize {
        self.input.len().saturating_sub(self.position())
    }
}

// A canonical prefix code. Codes start at the lowest bit.
struct Codes {
    // In order of their codes.
    symbols: Vec<u16>,
    counts: [u32; MAX_CODE + 1],
    // Length and symbol by the next bits, for short codes; 0 for others.
    fast: Vec<u16>,
    inverted: bool,
}

impl Codes {
    // `ordered` has lengths and symbols, by length. The code may be incomplete.
    fn new(ordered: &[(u8, u16)], inverted: bool) -> Step<Self> {
        let mut codes = Self {
            symbols: Vec::with_capacity(ordered.len()),
            counts: [0; MAX_CODE + 1],
            fast: Vec::new(),
            inverted,
        };
        codes.fast.resize(1 << FAST_BITS, 0);
        // Codes of all lengths together, in units of the longest one.
        let mut used = 0u64;
        let mut code = 0u64;
        let mut last = 0;
        for &(len, symbol) in ordered.iter().filter(|(len, _)| *len > 0) {
            let len = usize::from(len);
            used += 1 << (MAX_CODE - len);
            if used > 1 << MAX_CODE {
                return Err(Reason::Damaged);
            }
            code <<= len - last;
            last = len;
            codes.symbols.push(symbol);
            codes.counts[len] += 1;
            if len <= FAST_BITS {
                let first_bits = if inverted {
                    !code & ((1 << len) - 1)
                } else {
                    code
                };
                let start = (first_bits.reverse_bits() >> (64 - len)) as usize;
                let entry = ((len as u16) << 9) | symbol;
                for slot in codes.fast[start..].iter_mut().step_by(1 << len) {
                    *slot = entry;
                }
            }
            code += 1;
        }
        Ok(codes)
    }

    fn read(&self, bits: &mut Bits<'_>) -> Step<usize> {
        if bits.count < MAX_CODE {
            bits.refill();
        }
        let entry = self.fast[(bits.bits & ((1 << FAST_BITS) - 1)) as usize];
        if entry != 0 {
            bits.consume(usize::from(entry >> 9))?;
            return Ok(usize::from(entry & 0x1FF));
        }
        let (mut code, mut first, mut index) = (0u64, 0u64, 0u64);
        for (len, &count) in self.counts.iter().enumerate().skip(1) {
            let bit = (bits.bits >> (len - 1)) & 1;
            code = (code << 1) | (bit ^ u64::from(self.inverted));
            let count = u64::from(count);
            // `code` never falls behind `first`.
            if code - first < count {
                bits.consume(len)?;
                let at = (index + code - first) as usize;
                return self
                    .symbols
                    .get(at)
                    .map(|&s| usize::from(s))
                    .ok_or(Reason::Damaged);
            }
            index += count;
            first = (first + count) << 1;
        }
        Err(Reason::Damaged)
    }
}

struct Output {
    data: Vec<u8>,
    limit: usize,
    tables: usize,
}

impl Output {
    fn new(size_hint: usize, limit: usize) -> Step<Self> {
        let mut data = Vec::new();
        data.try_reserve(prealloc_hint(size_hint as u64).min(limit))
            .map_err(|_| Reason::TooLarge)?;
        Ok(Self {
            data,
            limit,
            tables: 0,
        })
    }

    // Fails before more than `limit` bytes are written.
    fn reserve(&mut self, len: usize) -> Step<()> {
        if len > self.limit - self.data.len() {
            return Err(Reason::Damaged);
        }
        self.data.try_reserve(len).map_err(|_| Reason::TooLarge)
    }

    fn push(&mut self, byte: u8) -> Step<()> {
        self.reserve(1)?;
        self.data.push(byte);
        Ok(())
    }

    fn copy(&mut self, distance: usize, mut len: usize) -> Step<()> {
        let start = self
            .data
            .len()
            .checked_sub(distance)
            .ok_or(Reason::Damaged)?;
        self.reserve(len)?;
        // What is there repeats, so that each round can copy more.
        while len > 0 {
            let run = len.min(self.data.len() - start);
            self.data.extend_from_within(start..start + run);
            len -= run;
        }
        Ok(())
    }
}

// =============================================================================
// Deflate with stored blocks aligned to 16 bits
// =============================================================================

const LENGTH_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const DISTANCE_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const LENGTH_ORDER: [usize; 19] = [
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

// Extra bits of a length symbol, from 0.
const fn length_extra(symbol: usize) -> usize {
    match symbol {
        0..=7 | 28 => 0,
        _ => symbol / 4 - 1,
    }
}

fn deflate_codes(lengths: &[u8]) -> Step<Codes> {
    let mut ordered: Vec<(u8, u16)> = lengths.iter().copied().zip(0..).collect();
    ordered.sort_unstable();
    Codes::new(&ordered, false)
}

fn fixed_codes() -> Step<(Codes, Codes)> {
    let mut lengths = [8; 288];
    lengths[144..256].fill(9);
    lengths[256..280].fill(7);
    Ok((deflate_codes(&lengths)?, deflate_codes(&[5; 32])?))
}

fn dynamic_codes(bits: &mut Bits<'_>) -> Step<(Codes, Codes)> {
    let literals = bits.take(5)? + 257;
    let distances = bits.take(5)? + 1;
    let count = bits.take(4)? + 4;
    let mut lengths = [0; 19];
    for &symbol in &LENGTH_ORDER[..count] {
        lengths[symbol] = bits.take(3)? as u8;
    }
    let codes = deflate_codes(&lengths)?;

    let mut lengths = [0u8; 288 + 32];
    let total = literals + distances;
    let mut at = 0;
    while at < total {
        let (value, run) = match codes.read(bits)? {
            16 => {
                let previous = at.checked_sub(1).ok_or(Reason::Damaged)?;
                (lengths[previous], 3 + bits.take(2)?)
            }
            17 => (0, 3 + bits.take(3)?),
            18 => (0, 11 + bits.take(7)?),
            length => (length as u8, 1),
        };
        if run > total - at {
            return Err(Reason::Damaged);
        }
        lengths[at..at + run].fill(value);
        at += run;
    }
    Ok((
        deflate_codes(&lengths[..literals])?,
        deflate_codes(&lengths[literals..total])?,
    ))
}

fn stored_block(bits: &mut Bits<'_>, out: &mut Output) -> Step<()> {
    let start = bits.position().next_multiple_of(2);
    let field = |at: usize| {
        let bytes = bits.input.get(at..)?.first_chunk()?;
        Some(u16::from_le_bytes(*bytes))
    };
    let len = field(start).ok_or(Reason::Damaged)?;
    if field(start + 2) != Some(!len) {
        return Err(Reason::Damaged);
    }
    let len = usize::from(len);
    let bytes = bits
        .input
        .get(start + 4..start + 4 + len)
        .ok_or(Reason::Damaged)?;
    out.reserve(len)?;
    out.data.extend_from_slice(bytes);
    let end = (start + 4 + len).next_multiple_of(2);
    *bits = Bits::new(bits.input, end.min(bits.input.len()));
    Ok(())
}

fn inflate_into(bits: &mut Bits<'_>, out: &mut Output) -> Step<()> {
    // Made once: a block can be as short as 10 bits.
    let mut fixed = None;
    let mut dynamic;
    loop {
        let last = bits.take(1)? == 1;
        let (literals, distances) = match bits.take(2)? {
            0 => {
                stored_block(bits, out)?;
                if last {
                    return Ok(());
                }
                continue;
            }
            1 => match &mut fixed {
                Some(codes) => &*codes,
                none => &*none.insert(fixed_codes()?),
            },
            2 => {
                out.tables += 1;
                dynamic = dynamic_codes(bits)?;
                &dynamic
            }
            _ => return Err(Reason::Damaged),
        };
        loop {
            let symbol = literals.read(bits)?;
            if symbol < 256 {
                out.push(symbol as u8)?;
                continue;
            }
            let Some(symbol) = symbol.checked_sub(257) else {
                break;
            };
            let base = *LENGTH_BASE.get(symbol).ok_or(Reason::Damaged)?;
            let len = usize::from(base) + bits.take(length_extra(symbol))?;
            let symbol = distances.read(bits)?;
            let base = *DISTANCE_BASE.get(symbol).ok_or(Reason::Damaged)?;
            let extra = (symbol / 2).saturating_sub(1);
            out.copy(usize::from(base) + bits.take(extra)?, len)?;
        }
        if last {
            return Ok(());
        }
    }
}

// Unpacks a restored stream to at most `limit` bytes.
pub(super) fn inflate(input: &[u8], size_hint: usize, limit: usize) -> Unpacked {
    let mut bits = Bits::new(input, 0);
    finish(Output::new(size_hint, limit), |out| {
        inflate_into(&mut bits, out)?;
        Ok(bits.unread())
    })
}

fn finish(out: Step<Output>, unpack: impl FnOnce(&mut Output) -> Step<usize>) -> Unpacked {
    let mut out = match out {
        Ok(out) => out,
        Err(fault) => {
            return Unpacked {
                fault: Some(fault),
                ..Unpacked::default()
            };
        }
    };
    let result = unpack(&mut out);
    Unpacked {
        data: out.data,
        fault: result.err(),
        unread: result.unwrap_or(0),
        tables: out.tables,
    }
}

// =============================================================================
// The method of the `VISE` container
// =============================================================================

const OLD_MARK: u8 = 0xCD;
const OLD_SYMBOLS: usize = 256;

// Codes of equal length are given out in the order this very sort leaves, so
// no other one will do.
fn sort_by_length(list: &mut [(u8, u16)]) {
    if list.len() < 2 {
        return;
    }
    let pivot = list[(list.len() - 1) / 2].0;
    // The range not yet looked at is `left..right`.
    let (mut left, mut right) = (0, list.len());
    while left < right {
        while list[left].0 < pivot {
            left += 1;
        }
        while list[right - 1].0 > pivot {
            right -= 1;
        }
        if left < right {
            list.swap(left, right - 1);
            left += 1;
            right -= 1;
        }
    }
    sort_by_length(&mut list[..right]);
    sort_by_length(&mut list[left..]);
}

fn old_codes(input: &[u8], pos: &mut usize) -> Step<Codes> {
    let count = usize::from(*input.get(*pos).ok_or(Reason::Damaged)?);
    let runs = input
        .get(*pos + 1..*pos + 1 + count)
        .ok_or(Reason::Damaged)?;
    *pos += 1 + count;
    let mut list = [(0u8, 0u16); OLD_SYMBOLS];
    for (entry, symbol) in list.iter_mut().zip(0..) {
        entry.1 = symbol;
    }
    let mut symbol = 0;
    for run in runs {
        let end = symbol + usize::from(run >> 5) + 1;
        for entry in list.get_mut(symbol..end).ok_or(Reason::Damaged)? {
            entry.0 = run & 31;
        }
        symbol = end;
    }
    sort_by_length(&mut list);
    Codes::new(&list, true)
}

// Unpacks a stream, which starts with its unpacked size. `length_first` is the
// order of the match fields in version 2.
pub(super) fn unpack_old(input: &[u8], length_first: bool, size: usize) -> Unpacked {
    finish(Output::new(size, size), |out| {
        let head = input.first_chunk::<5>().ok_or(Reason::Damaged)?;
        let [a, b, c, d, mark] = *head;
        let stated = usize::try_from(u32::from_be_bytes([a, b, c, d]));
        if mark != OLD_MARK || stated != Ok(size) {
            return Err(Reason::Damaged);
        }
        let mut pos = head.len();
        let literals = old_codes(input, &mut pos)?;
        let lengths = old_codes(input, &mut pos)?;
        let distances = old_codes(input, &mut pos)?;
        let mut bits = Bits::new(input, pos);
        while out.data.len() < size {
            if bits.take(1)? == 1 {
                let byte = literals.read(&mut bits)?;
                out.push(byte as u8)?;
                continue;
            }
            let early = if length_first {
                lengths.read(&mut bits)?
            } else {
                0
            };
            let distance = bits.take(8)? + (distances.read(&mut bits)? << 8) + 3;
            let length = if length_first {
                early
            } else {
                lengths.read(&mut bits)?
            };
            out.copy(distance, length + 3)?;
        }
        Ok(bits.unread())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::vec;
    use crate::formats::common::crc32::crc32;

    fn unstore(stored: &[u8], size: usize) -> Unpacked {
        let mut bytes = stored.to_vec();
        restore(&mut bytes, true);
        inflate(&bytes, size, size)
    }

    #[test]
    fn substitution_matches_its_check_values() {
        let sum: u32 = SUBSTITUTION.iter().map(|&byte| u32::from(byte)).sum();
        assert_eq!(sum, 32640);
        assert_eq!(crc32(&SUBSTITUTION), 0xF8B7_CB20);
    }

    #[test]
    fn stored_blocks_are_aligned_to_words() {
        let stored = [
            0xC7, 0xBA, 0xC7, 0x16, 0xC2, 0x34, 0xF3, 0x7F, 0x45, 0x15, 0xC7, 0x8C,
        ];
        let out = unstore(&stored, 5);
        assert_eq!(out.data, b"ABCDE");
        assert_eq!((out.fault, out.unread), (None, 0));
        assert_eq!(unstore(&stored, 4).fault, Some(Reason::Damaged));

        // Two blocks, the first of odd length.
        let input = [
            0, 0, 1, 0, 0xFE, 0xFF, b'x', 0, 1, 0, 2, 0, 0xFD, 0xFF, b'y', b'z',
        ];
        let out = inflate(&input, 3, 3);
        assert_eq!((&out.data[..], out.fault), (&b"xyz"[..], None));
    }

    #[test]
    fn fixed_blocks_are_read() {
        // `a` and a match of 9 at distance 1.
        let out = inflate(&[0x4B, 0x84, 0x03, 0x00], 10, 10);
        assert_eq!((&out.data[..], out.fault), (&b"aaaaaaaaaa"[..], None));
    }

    #[test]
    fn unstable_sort_gives_the_documented_orders() {
        let order = |lengths: &[u8]| {
            let mut list = [(0, 0); OLD_SYMBOLS];
            for (at, entry) in list.iter_mut().enumerate() {
                *entry = (lengths.get(at).copied().unwrap_or(0), at as u16);
            }
            sort_by_length(&mut list);
            let used = list.iter().filter(|(len, _)| *len > 0);
            used.map(|&(_, symbol)| symbol).collect::<Vec<_>>()
        };
        assert_eq!(order(&[2; 4]), [1, 0, 3, 2]);
        assert_eq!(order(&[1, 2, 3, 3]), [0, 1, 3, 2]);
        assert_eq!(order(&[3; 8]), [2, 3, 0, 1, 6, 7, 4, 5]);
        assert_eq!(
            order(&[4; 16]),
            [5, 4, 7, 6, 1, 0, 3, 2, 13, 12, 15, 14, 9, 8, 11, 10]
        );
    }

    const OLD_HEAD: [u8; 25] = [
        0, 0, 0, 17, 0xCD, 13, 3, 0xE0, 0x60, 3, 0xE0, 0xE0, 0xE0, 0xE0, 0xE0, 0xE0, 0x40, 0x22,
        0x23, 3, 1, 0x80, 1, 1, 0x21,
    ];

    #[test]
    fn old_streams_of_both_versions() {
        for (length_first, items) in [
            (false, [0x7B, 0x00, 0xA8, 0x04, 0x9C]),
            (true, [0x7B, 0x00, 0xB0, 0x0C, 0x98]),
        ] {
            let stream = [&OLD_HEAD[..], &items].concat();
            let out = unpack_old(&stream, length_first, 17);
            assert_eq!(out.data, b"ABCABCABCABC\rABCD");
            assert_eq!((out.fault, out.unread), (None, 0));
            // Every shorter stream is damaged but gives its beginning.
            for len in 0..stream.len() {
                let out = unpack_old(&stream[..len], length_first, 17);
                assert_eq!(out.fault, Some(Reason::Damaged));
                assert!(b"ABCABCABCABC\rABCD".starts_with(&out.data));
            }
        }
    }

    #[test]
    fn oversubscribed_and_missing_codes_are_errors() {
        assert!(Codes::new(&[(1, 0), (1, 1), (1, 2)], false).is_err());
        assert!(Codes::new(&[(1, 0), (31, 1), (31, 2)], true).is_ok());
        let empty = Codes::new(&[], true).unwrap();
        assert!(empty.read(&mut Bits::new(&[0x55; 8], 0)).is_err());
        // More than 256 symbols.
        let mut table = vec![40];
        table.resize(41, 0xE3);
        assert!(old_codes(&table, &mut 0).is_err());
    }

    #[test]
    fn long_codes_are_found_without_the_fast_table() {
        // Lengths 1 to 14 and once more 14, in deflate's order of bits.
        let mut lengths: Vec<u8> = (1..=14).collect();
        lengths.push(14);
        let codes = deflate_codes(&lengths).unwrap();
        for (ones, symbol) in [(0u32, 0), (9, 9), (10, 10), (12, 12), (13, 13), (14, 14)] {
            let input = ((1u32 << ones) - 1).to_le_bytes();
            assert_eq!(codes.read(&mut Bits::new(&input, 0)), Ok(symbol));
        }
    }

    #[test]
    fn noise_is_handled() {
        let mut state = 1u32;
        for round in 0..4000 {
            let input: Vec<u8> = (0..round % 90)
                .map(|_| {
                    state = state.wrapping_mul(1_103_515_245).wrapping_add(12345);
                    (state >> 16) as u8
                })
                .collect();
            assert!(inflate(&input, 1000, 1000).data.len() <= 1000);
            let old = [&[0, 0, 3, 232, OLD_MARK][..], &input].concat();
            assert!(unpack_old(&old, round % 2 == 0, 1000).data.len() <= 1000);
        }
    }
}
