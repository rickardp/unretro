//! Native RAR member encoders based on the format specifications in `docs/rar/`.

use std::io;

#[derive(Default)]
struct Bits {
    bytes: Vec<u8>,
    used: u8,
}

impl Bits {
    fn put(&mut self, value: usize, mut width: u8) {
        while width != 0 {
            if self.used == 0 {
                self.bytes.push(0);
            }
            let n = width.min(8 - self.used);
            width -= n;
            let part = ((value >> width) & ((1 << n) - 1)) as u8;
            *self.bytes.last_mut().unwrap() |= part << (8 - self.used - n);
            self.used = (self.used + n) % 8;
        }
    }
}

struct Code {
    widths: Vec<u8>,
    values: Vec<usize>,
}

impl Code {
    fn new(widths: Vec<u8>) -> Self {
        let mut counts = [0; 16];
        for &width in &widths {
            if width != 0 {
                counts[width as usize] += 1;
            }
        }
        let mut next = [0; 16];
        for width in 1..16 {
            next[width] = (next[width - 1] + counts[width - 1]) * 2;
        }
        let values = widths
            .iter()
            .map(|&width| {
                let entry = &mut next[width as usize];
                let value = *entry;
                *entry += 1;
                value
            })
            .collect();
        Self { widths, values }
    }

    fn balanced(count: usize) -> Self {
        let width = count.next_power_of_two().ilog2() as u8;
        let short = (1 << width) - count;
        Self::new((0..count).map(|i| width - u8::from(i < short)).collect())
    }

    fn send(&self, bits: &mut Bits, symbol: usize) {
        bits.put(self.values[symbol], self.widths[symbol]);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Format {
    Rar20,
    Rar29,
    Rar5(u8),
}

struct Tables {
    format: Format,
    main: Code,
    distance: Code,
    low: Option<Code>,
    lengths: Code,
}

impl Tables {
    fn new(format: Format) -> Self {
        let (main, distance, low, lengths) = match format {
            Format::Rar20 => (298, 48, None, 28),
            Format::Rar29 => (299, 60, Some(17), 28),
            Format::Rar5(version) => (306, if version == 0 { 64 } else { 80 }, Some(16), 44),
        };
        Self {
            format,
            main: Code::balanced(main),
            distance: Code::balanced(distance),
            low: low.map(Code::balanced),
            lengths: Code::balanced(lengths),
        }
    }

    fn transmit(&self, bits: &mut Bits) {
        let classic20 = self.format == Format::Rar20;
        if !matches!(self.format, Format::Rar5(_)) {
            bits.put(0, 2); // LZ mode, reset the previous lengths.
        }
        let pre = Code::balanced(if classic20 { 19 } else { 20 });
        for &width in &pre.widths {
            bits.put(width as usize, 4);
        }
        for code in [
            Some(&self.main),
            Some(&self.distance),
            self.low.as_ref(),
            Some(&self.lengths),
        ]
        .into_iter()
        .flatten()
        {
            let mut widths = code.widths.as_slice();
            while let Some(&width) = widths.first() {
                let run = widths.iter().take_while(|&&w| w == width).count();
                pre.send(bits, width as usize);
                let mut left = run - 1;
                while left >= 3 {
                    let (symbol, base, extra) = if classic20 {
                        (16, 3, 2)
                    } else if left >= 11 {
                        (17, 11, 7)
                    } else {
                        (16, 3, 3)
                    };
                    let count = left.min(base + (1 << extra) - 1);
                    pre.send(bits, symbol);
                    bits.put(count - base, extra);
                    left -= count;
                }
                for _ in 0..left {
                    pre.send(bits, width as usize);
                }
                widths = &widths[run..];
            }
        }
    }

    fn send_match(&self, bits: &mut Bits, length: usize, distance: usize) {
        let (first, bias) = match self.format {
            Format::Rar5(_) => (
                262,
                2 + usize::from(distance > 256) + usize::from(distance > 8192),
            ),
            Format::Rar29 => (271, 3 + usize::from(distance >= 8192)),
            Format::Rar20 => (270, 3 + usize::from(distance >= 8192)),
        };
        let (slot, extra, width) = slot_for(length - bias, 2);
        self.main.send(bits, first + slot);
        bits.put(extra, width);

        let (slot, extra, width) = slot_for(distance - 1, 1);
        self.distance.send(bits, slot);
        if let Some(low) = self.low.as_ref().filter(|_| width >= 4) {
            bits.put(extra >> 4, width - 4);
            low.send(bits, extra & 15);
        } else {
            bits.put(extra, width);
        }
    }

    fn items(&self, bits: &mut Bits, input: &[u8]) {
        let mut finder = MatchFinder::new(input);
        let max_length = if matches!(self.format, Format::Rar5(_)) {
            4097
        } else {
            258
        };
        let mut pos = 0;
        while pos < input.len() {
            let (length, distance) = finder.find(pos, max_length, 32768);
            if length >= 4 {
                self.send_match(bits, length, distance);
                pos += length;
            } else {
                self.main.send(bits, input[pos] as usize);
                pos += 1;
            }
        }
    }
}

// A slot has 2^group_bits adjacent ranges at each successive extra-bit width.
fn slot_for(value: usize, group_bits: u8) -> (usize, usize, u8) {
    if value < 2 << group_bits {
        return (value, 0, 0);
    }
    let width = value.ilog2() as u8 - group_bits;
    let group = value >> width;
    (
        ((width as usize) << group_bits) + group,
        value - (group << width),
        width,
    )
}

struct MatchFinder<'a> {
    data: &'a [u8],
    positions: Vec<usize>,
}

impl<'a> MatchFinder<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            positions: vec![usize::MAX; 65536],
        }
    }

    fn find(&mut self, pos: usize, max_len: usize, max_distance: usize) -> (usize, usize) {
        let tail = &self.data[pos..];
        let Some(prefix) = tail.first_chunk::<4>() else {
            return (0, 0);
        };
        let key = u32::from_le_bytes(*prefix).wrapping_mul(2654435761) >> 16;
        let previous = std::mem::replace(&mut self.positions[key as usize], pos);
        if previous == usize::MAX || pos - previous > max_distance {
            return (0, 0);
        }
        let length = tail
            .iter()
            .zip(&self.data[previous..])
            .take(max_len)
            .take_while(|(x, y)| x == y)
            .count();
        (length, pos - previous)
    }
}

fn pack_classic(format: Format, input: &[u8], tables_needed: bool) -> Vec<u8> {
    let tables = Tables::new(format);
    let mut bits = Bits::default();
    if tables_needed {
        tables.transmit(&mut bits);
    }
    tables.items(&mut bits, input);
    if format == Format::Rar29 {
        tables.main.send(&mut bits, 256);
        bits.put(1, 2); // End member, request a fresh table at the next member.
    }
    bits.bytes
}

pub(crate) fn pack20_continuation(input: &[u8]) -> Vec<u8> {
    pack_classic(Format::Rar20, input, false)
}

fn pack5(version: u8, input: &[u8]) -> Vec<u8> {
    let tables = Tables::new(Format::Rar5(version));
    let mut out = Vec::new();
    let mut remaining = input;
    loop {
        let (chunk, rest) = remaining.split_at(remaining.len().min(1 << 20));
        let mut bits = Bits::default();
        tables.transmit(&mut bits);
        tables.items(&mut bits, chunk);
        let size = bits.bytes.len();
        let size_bytes = if size < 256 {
            1
        } else if size < 65536 {
            2
        } else {
            3
        };
        let flags = 0x80
            | (u8::from(rest.is_empty()) << 6)
            | (((size_bytes - 1) as u8) << 3)
            | ((bits.used.wrapping_sub(1)) & 7);
        let size_field = size.to_le_bytes();
        let size_field = &size_field[..size_bytes];
        out.push(flags);
        out.push(
            size_field
                .iter()
                .fold(0x5a ^ flags, |check, byte| check ^ byte),
        );
        out.extend_from_slice(size_field);
        out.extend_from_slice(&bits.bytes);
        if rest.is_empty() {
            return out;
        }
        remaining = rest;
    }
}

pub(crate) fn pack(unpack_version: u8, rar5: bool, input: &[u8]) -> io::Result<Vec<u8>> {
    match (rar5, unpack_version) {
        (true, v @ 0..=1) => Ok(pack5(v, input)),
        (false, 20 | 26) => Ok(pack_classic(Format::Rar20, input, true)),
        (false, 29 | 36) => Ok(pack_classic(Format::Rar29, input, true)),
        (false, 13 | 15) => Ok(LegacyEncoder::new().pack(input)),
        _ => Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "unsupported RAR compression version",
        )),
    }
}

struct Places {
    bytes: [u8; 256],
    places: [u8; 256],
    counts: [u8; 256],
    starts: [usize; 256],
    limit: u8,
}

impl Places {
    fn new(flags: bool, limit: u8) -> Self {
        let bytes = std::array::from_fn(|i| {
            if flags {
                (i as u8).wrapping_neg()
            } else {
                i as u8
            }
        });
        Self {
            bytes,
            places: bytes,
            counts: [0; 256],
            starts: [0; 256],
            limit,
        }
    }

    fn regroup(&mut self) {
        self.counts = std::array::from_fn(|p| 7 - (p >> 5) as u8);
        self.starts = std::array::from_fn(|c| 7usize.saturating_sub(c) * 32);
    }

    fn take(&mut self, byte: u8) -> usize {
        let p = self.places[byte as usize] as usize;
        if self.counts[p] == self.limit {
            self.regroup();
        }
        let count = self.counts[p] as usize;
        let q = self.starts[count];
        self.starts[count] += 1;
        self.places[self.bytes[q] as usize] = p as u8;
        self.places[byte as usize] = q as u8;
        self.bytes.swap(p, q);
        self.counts[q] += 1;
        p
    }
}

fn sequential_code(runs: &[(u8, usize)]) -> Code {
    let widths = runs
        .iter()
        .flat_map(|&(w, n)| std::iter::repeat_n(w, n))
        .collect();
    Code::new(widths)
}

struct LegacyCodes {
    place: [Code; 5],
    length: [Code; 2],
}

impl LegacyCodes {
    fn new() -> Self {
        Self {
            place: [
                sequential_code(&[(4, 8), (5, 8), (6, 8), (7, 9), (12, 224)]),
                sequential_code(&[
                    (5, 4),
                    (6, 40),
                    (7, 16),
                    (8, 16),
                    (9, 4),
                    (11, 47),
                    (12, 130),
                ]),
                sequential_code(&[(5, 2), (6, 5), (7, 46), (8, 64), (9, 116), (10, 24)]),
                sequential_code(&[(6, 2), (7, 14), (8, 202), (9, 33), (10, 6)]),
                sequential_code(&[(8, 255), (9, 2)]),
            ],
            length: [
                sequential_code(&[
                    (2, 2),
                    (3, 1),
                    (4, 2),
                    (5, 2),
                    (6, 4),
                    (7, 5),
                    (8, 4),
                    (9, 4),
                    (10, 8),
                    (12, 224),
                ]),
                sequential_code(&[
                    (3, 5),
                    (4, 2),
                    (5, 2),
                    (6, 4),
                    (7, 5),
                    (8, 4),
                    (9, 4),
                    (10, 8),
                    (11, 2),
                    (12, 220),
                ]),
            ],
        }
    }
}

// The adaptive code for a flag byte has to precede all the item data it governs.
#[derive(Default)]
struct FlagGroup {
    out: Bits,
    items: Bits,
    flags: u8,
    count: u8,
}

impl FlagGroup {
    fn flush(&mut self, state: &mut LegacyEncoder) {
        if self.count == 0 {
            return;
        }
        let place = state.flags.take(self.flags << (8 - self.count));
        state.codes.place[2].send(&mut self.out, place);
        for (i, &byte) in self.items.bytes.iter().enumerate() {
            let width = if i + 1 == self.items.bytes.len() && self.items.used != 0 {
                self.items.used
            } else {
                8
            };
            self.out.put((byte >> (8 - width)) as usize, width);
        }
        self.flags = 0;
        self.count = 0;
        self.items.bytes.clear();
        self.items.used = 0;
    }

    fn flag(&mut self, state: &mut LegacyEncoder, bit: bool) {
        if self.count == 8 {
            self.flush(state);
        }
        self.flags = (self.flags << 1) | u8::from(bit);
        self.count += 1;
    }
}

pub(crate) struct LegacyEncoder {
    codes: LegacyCodes,
    literals: Places,
    flags: Places,
    distances: Places,
    literal_weight: usize,
    match_weight: usize,
    literal_run: usize,
    literal_average: usize,
    distance_average: usize,
    length_average: usize,
}

impl LegacyEncoder {
    pub(crate) fn new() -> Self {
        let mut distances = Places::new(false, 255);
        distances.regroup();
        Self {
            codes: LegacyCodes::new(),
            literals: Places::new(false, 161),
            flags: Places::new(true, 255),
            distances,
            literal_weight: 128,
            match_weight: 128,
            literal_run: 0,
            literal_average: 13568,
            distance_average: 0,
            length_average: 0,
        }
    }

    fn literal_code(&self) -> &Code {
        let id = match self.literal_average {
            0..3584 => 0,
            3584..13824 => 1,
            13824..24064 => 2,
            24064..30208 => 3,
            _ => 4,
        };
        &self.codes.place[id]
    }

    fn literal(&mut self, bits: &mut Bits, byte: u8) {
        let p = self.literals.take(byte);
        self.literal_code().send(bits, p);
        self.literal_average += p;
        self.literal_average -= self.literal_average >> 8;
        self.literal_weight += 16;
        if self.literal_weight > 255 {
            self.literal_weight = 144;
            self.match_weight >>= 1;
        }
    }

    fn long_match(&mut self, bits: &mut Bits, value: usize, distance: usize) {
        match self.length_average {
            0..64 if value < 8 => bits.put(1, value as u8 + 1),
            0..64 => bits.put(value, 16),
            64..122 => self.codes.length[0].send(bits, value),
            _ => self.codes.length[1].send(bits, value),
        }
        let p = self.distances.take((distance >> 7) as u8);
        let code = match self.distance_average {
            0..1792 => 0,
            1792..10496 => 1,
            _ => 2,
        };
        self.codes.place[code].send(bits, p);
        bits.put(distance & 127, 7);
        self.length_average += value;
        self.length_average -= self.length_average >> 5;
        self.distance_average += p;
        self.distance_average -= self.distance_average >> 8;
        self.match_weight += 16;
        if self.match_weight > 255 {
            self.match_weight = 144;
            self.literal_weight >>= 1;
        }
        self.literal_run = 0;
    }

    pub(crate) fn pack(&mut self, input: &[u8]) -> Vec<u8> {
        let mut finder = MatchFinder::new(input);
        let mut group = FlagGroup::default();
        let mut pos = 0;
        while pos < input.len() {
            // Below 8193 the adaptive far-distance threshold never changes the length.
            let (len, distance) = finder.find(pos, 258, 8192);
            let bias = if distance <= 256 { 11 } else { 3 };
            let matched = len >= bias.max(5);
            if matched != (self.match_weight > self.literal_weight) {
                group.flag(self, false);
            }
            group.flag(self, true);
            if matched {
                self.long_match(&mut group.items, len - bias, distance);
                pos += len;
            } else {
                let enters_stored_mode = self.literal_run >= 16 && group.count == 8;
                self.literal(&mut group.items, input[pos]);
                self.literal_run += 1;
                pos += 1;
                if enters_stored_mode && pos < input.len() {
                    self.literal_code().send(&mut group.items, 0);
                    group.items.put(1, 1); // Leave stored mode before selecting the next item.
                    self.literal_run = 0;
                }
            }
        }
        group.flush(self);
        group.out.bytes
    }
}

#[path = "encode/ppmd.rs"]
mod ppmd;
pub(crate) use ppmd::pack_ppmd;
