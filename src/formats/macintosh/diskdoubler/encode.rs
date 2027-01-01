// The compression methods with real files (sections 9 and 10), written.

use super::super::compactpro;
use super::super::encode_matches::{Item, lz_items};
use super::codecs::{Fork, LZH_BLOCK, Tree, sum16, xor8};
use crate::Result;
use crate::formats::common::crc16;
use crate::formats::common::lzh_encode::{Bits, Code};
use crate::formats::common::lzw_encode::Encoder;
use std::borrow::Cow;
use std::io::Write;

pub(super) const fn can_pack(method: u8) -> bool {
    matches!(method, 0..=2 | 6..=10)
}

// What packers of one method did in different ways.
#[derive(Clone, Copy)]
pub(super) struct Variant {
    // Of method 1: the third byte of its prefix.
    width: u8,
    // Of method 8.
    run_length_only: bool,
}

impl Default for Variant {
    fn default() -> Self {
        Self {
            width: 0x90,
            run_length_only: false,
        }
    }
}

impl Variant {
    // That of a packed fork.
    pub(super) fn of(fork: &Fork, packed: &[u8]) -> Self {
        let mut variant = Self::default();
        match fork.method {
            1 => {
                let width = packed.get(2).map(|byte| byte ^ fork.mask);
                if let Some(width) = width.filter(|width| (10..=16).contains(&(width & 0x1F))) {
                    variant.width = width;
                }
            }
            8 => {
                let prefix = packed.first_chunk::<16>();
                variant.run_length_only = prefix.is_some_and(|prefix| *prefix != [0; 16]);
            }
            _ => {}
        }
        variant
    }
}

// `fork` has the method, delta type and mask, and gets the rest. `base` is where
// the packed fork begins, counted from the start of the file header.
pub(super) fn pack(
    plain: &[u8],
    fork: &mut Fork,
    variant: Variant,
    base: usize,
) -> Result<Vec<u8>> {
    fork.checksum = 0;
    if fork.second_checksum.is_some() {
        fork.second_checksum = Some(crc16::arc(plain));
    }
    let coded = delta(plain, fork.delta);
    let packed = match fork.method {
        1 => {
            let prefix = [0x1F, 0x9D, variant.width];
            fork.checksum = sum16(&coded).wrapping_add(sum16(&prefix));
            compress(&coded, prefix, fork.mask)?
        }
        2 => {
            fork.checksum = sum16(&coded);
            adaptive_trees(&coded, fork.mask)
        }
        6 => autodoubler(&coded, 8192, base),
        9 => autodoubler(&coded, 4096, base),
        7 => {
            let even = if coded.len() % 2 == 0 { 0xFF } else { 0 };
            fork.checksum = u16::from(xor8(&coded) ^ even);
            stac(&coded)
        }
        8 => {
            fork.checksum = crc16::arc(&coded);
            let mut packed = vec![0; 16];
            packed[1] = u8::from(variant.run_length_only);
            let blocks = (!variant.run_length_only).then_some(LZH_BLOCK);
            packed.extend(compactpro::edit::pack_fork(&coded, blocks)?);
            packed
        }
        10 => dd_blocks(&coded),
        _ => coded.into_owned(),
    };
    Ok(packed)
}

// Section 9.
fn delta(plain: &[u8], delta: u16) -> Cow<'_, [u8]> {
    let distance = match delta {
        1 => 1,
        2 => 3,
        _ => return plain.into(),
    };
    let mut coded = plain.to_vec();
    for (byte, before) in coded.iter_mut().skip(distance).zip(plain) {
        *byte = byte.wrapping_sub(*before);
    }
    coded.into()
}

// Section 10.2.
fn compress(plain: &[u8], prefix: [u8; 3], mask: u8) -> Result<Vec<u8>> {
    // The reader accepts 2048 bytes for each byte of the archive, and a code has
    // more than eight bits.
    const LONGEST: usize = 2048;

    let mut packed = prefix.map(|byte| byte ^ mask).to_vec();
    let width = u32::from(prefix[2] & 0x1F);
    let mut encoder = Encoder::new(width, prefix[2] & 0x80 != 0, &mut packed).with_longest(LONGEST);
    for chunk in plain.chunks(4096) {
        let mut masked = [0; 4096];
        for (masked, byte) in masked.iter_mut().zip(chunk) {
            *masked = byte ^ mask;
        }
        encoder.write_all(&masked[..chunk.len()])?;
    }
    encoder.finish()?;
    Ok(packed)
}

// Section 10.3 with 256 trees.
fn adaptive_trees(plain: &[u8], mask: u8) -> Vec<u8> {
    let mut trees = vec![Tree::new(); 256];
    let mut bits = Bits::default();
    let mut current = 0;
    let mut path = Vec::new();
    for byte in plain {
        let value = usize::from(byte ^ mask);
        let tree = &mut trees[current];
        let mut node = 256 + value;
        while node != 1 {
            let parent = usize::from(tree.parents[node]);
            path.push(usize::from(usize::from(tree.children[parent][1]) == node));
            node = parent;
        }
        while let Some(bit) = path.pop() {
            bits.write(bit, 1);
        }
        tree.update(256 + value);
        current = value;
    }
    bits.bytes
}

// Section 10.5.
fn autodoubler(plain: &[u8], block_len: usize, base: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let mut starts = vec![base];
    for block in plain.chunks(block_len) {
        let coded = autodoubler_block(block);
        let is_stored = coded.len() >= block.len();
        let body = if is_stored { block } else { &coded };
        let padding = body.len().wrapping_neg() % 4;
        let mut header = [0; 12];
        header[..2].copy_from_slice(&((body.len() + padding) as u16).to_be_bytes());
        header[2..4].copy_from_slice(&(block.len() as u16).to_be_bytes());
        header[8] = xor8(body);
        header[9] =
            u8::from(is_stored) | ((padding as u8) << 1) | (u8::from(block_len == 8192) << 3);
        header[11] = xor8(&header);
        out.extend_from_slice(&header);
        out.extend_from_slice(body);
        out.extend_from_slice(&[0; 3][..padding]);
        starts.push(base + out.len());
    }
    out.extend(autodoubler_index(&starts, block_len));
    out
}

fn autodoubler_block(block: &[u8]) -> Vec<u8> {
    let mut bits = Bits::default();
    let mut at = 0;
    lz_items(block, 4095, 20, |item| {
        let (length, distance) = match item {
            Item::Literal(_) => (1, 1),
            Item::Match { length, distance } => (length, distance),
        };
        let start = at;
        while at < start + length {
            // No real match reaches into itself, and `unar` refuses one that
            // does. What repeats is also found a multiple further back.
            let distance = ((at - start) / distance + 1) * distance;
            let length = (start + length - at).min(distance);
            if length == 1 {
                bits.write(usize::from(block[at]), 9);
                at += 1;
                continue;
            }
            if distance <= 0xFF {
                bits.write((0b10 << 8) | distance, 10);
            } else {
                bits.write((0b11 << 12) | distance, 14);
            }
            match length {
                2 => bits.write(0, 1),
                3 | 4 => bits.write(0b100 | (length - 3), 3),
                _ => bits.write((0b11 << 4) | (length - 5), 6),
            }
            at += length;
        }
    });
    bits.bytes
}

// What follows the blocks; `starts` has their places and the end of the last.
fn autodoubler_index(starts: &[usize], block_len: usize) -> Vec<u8> {
    let count = starts.len() as u32 - 1;
    let places: Vec<u8> = starts
        .iter()
        .flat_map(|&start| (start as u32).to_be_bytes())
        .collect();
    let mut index = Vec::new();
    for value in [count, count, block_len as u32] {
        index.extend_from_slice(&value.to_be_bytes());
    }
    index.extend_from_slice(&[xor8(&places), 0, 0, 0]);
    index.extend(places);
    index.extend_from_slice(&(index.len() as u32).to_be_bytes());
    index
}

// A kept fork of method 6 or 9 with its index made for a new place, if it has a
// sound one for the old place.
pub(super) fn moved(fork: &Fork, packed: &[u8], from: usize, to: usize) -> Option<Vec<u8>> {
    let block_len = match fork.method {
        6 => 8192,
        9 => 4096,
        _ => return None,
    };
    let mut starts = vec![0];
    let (mut at, mut left) = (0usize, fork.unpacked_len as usize);
    while left > 0 {
        let header = packed.get(at..)?.first_chunk::<4>()?;
        at += 12 + usize::from(u16::from_be_bytes([header[0], header[1]]));
        let len = usize::from(u16::from_be_bytes([header[2], header[3]]));
        left = left.checked_sub(len).filter(|_| len > 0)?;
        starts.push(at);
    }
    let index = |base| {
        let starts: Vec<_> = starts.iter().map(|start| start + base).collect();
        autodoubler_index(&starts, block_len)
    };
    (packed.get(at..)? == index(from)).then(|| [&packed[..at], &index(to)].concat())
}

// Section 10.6.
fn stac(plain: &[u8]) -> Vec<u8> {
    const CHUNK: usize = 0x3000;
    // The largest seen in real files.
    const WINDOW: usize = 2039;
    const LONGEST: usize = 1920;

    // All bits but those of literals are inverted.
    fn inverted(bits: &mut Bits, value: usize, width: u8) {
        bits.write(!value & ((1 << width) - 1), width);
    }

    let mut bits = Bits::default();
    // Where the item that ends each chunk but the last begins.
    let mut ends = Vec::new();
    let mut at = 0;
    lz_items(plain, WINDOW, LONGEST, |item| {
        // Bytes that are complete before this item.
        let start = bits.bytes.len() - usize::from(!bits.is_aligned());
        match item {
            Item::Literal(byte) => {
                bits.write(0x100 | usize::from(byte), 9);
                at += 1;
            }
            Item::Match { length, distance } => {
                if distance <= 0x7F {
                    inverted(&mut bits, (0b11 << 7) | distance, 9);
                } else {
                    inverted(&mut bits, (0b10 << 11) | distance, 13);
                }
                match length {
                    2..=4 => inverted(&mut bits, length - 2, 2),
                    5..=7 => inverted(&mut bits, 0b1100 | (length - 5), 4),
                    _ => {
                        inverted(&mut bits, 0xF, 4);
                        let mut rest = length - 8;
                        while rest >= 15 {
                            inverted(&mut bits, 15, 4);
                            rest -= 15;
                        }
                        inverted(&mut bits, rest, 4);
                    }
                }
                at += length;
            }
        }
        if at >= (ends.len() + 1) * CHUNK {
            ends.push(start);
        }
    });
    inverted(&mut bits, 0b11 << 7, 9);
    // The unused bits are set.
    while !bits.is_aligned() {
        bits.write(1, 1);
    }
    let stream = bits.bytes;

    let count = plain.len().div_ceil(CHUNK);
    ends.truncate(count - 1);
    ends.push(stream.len());
    let mut packed = vec![0; 2];
    packed.extend_from_slice(&(CHUNK as u32).to_be_bytes());
    packed.extend_from_slice(&(count as u32).to_be_bytes());
    packed.extend_from_slice(&[0; 8]);
    let mut before = 0;
    for end in ends {
        packed.extend_from_slice(&((end - before) as u16).to_be_bytes());
        before = end;
    }
    let crc = crc16::xmodem(&packed[2..]);
    packed[..2].copy_from_slice(&crc.to_be_bytes());
    packed.extend(stream);
    packed
}

#[derive(Default)]
struct Block {
    len: usize,
    commands: Vec<u8>,
    literals: Vec<u8>,
    // Symbol, and the value and number of the extra bits.
    distances: Vec<(usize, usize, u8)>,
    // Literals without a command so far.
    run: usize,
}

// Section 10.8. Blocks end where those of real files do.
fn dd_blocks(plain: &[u8]) -> Vec<u8> {
    const WINDOW: usize = 65_534;
    const LONGEST: usize = 129;
    const MOST_ITEMS: usize = 5121;
    const MOST_BYTES: usize = 65_404;

    let mut out = Vec::new();
    let mut block = Block::default();
    let mut at = 0;
    lz_items(plain, WINDOW, LONGEST, |item| {
        match item {
            Item::Literal(byte) => {
                block.literals.push(byte);
                block.run += 1;
                block.len += 1;
            }
            Item::Match { length, distance } => {
                block.end_run();
                block.commands.push((length - 2) as u8);
                let value = distance - 1;
                block.distances.push(if value < 4 {
                    (value, 0, 0)
                } else {
                    let extra = value.ilog2() - 1;
                    let symbol = 2 * extra as usize + (value >> extra);
                    (symbol, value & ((1 << extra) - 1), extra as u8)
                });
                block.len += length;
            }
        }
        let items = block.literals.len() + block.distances.len();
        if items >= MOST_ITEMS || block.len >= MOST_BYTES {
            let end = at + block.len;
            std::mem::take(&mut block).write(&plain[at..end], &mut out);
            at = end;
        }
    });
    if block.len > 0 {
        block.write(&plain[at..], &mut out);
    }
    out
}

impl Block {
    // Runs of 1, 2, 4, ... 128 literals.
    fn end_run(&mut self) {
        while self.run > 0 {
            let power = self.run.trailing_zeros().min(7);
            self.commands.push(128 + power as u8);
            self.run -= 1 << power;
        }
    }

    fn write(mut self, plain: &[u8], out: &mut Vec<u8>) {
        self.end_run();
        let coded = |symbols, values: &[u8]| {
            let values = values.iter().map(|&value| (usize::from(value), 0, 0));
            coded_part(symbols, &values.collect::<Vec<_>>())
        };
        let distances = coded_part(32, &self.distances);
        let literals = coded(256, &self.literals);
        let commands = coded(136, &self.commands);
        let is_coded = literals.len() < self.literals.len();
        let literals = if is_coded {
            literals
        } else {
            self.literals.clone()
        };

        let mut header = [0; 22];
        header[..4].copy_from_slice(&(plain.len() as u32).to_be_bytes());
        let fields = [
            self.literals.len(),
            self.distances.len(),
            commands.len(),
            literals.len(),
            distances.len(),
        ];
        for (at, value) in (4..).step_by(2).zip(fields) {
            header[at..at + 2].copy_from_slice(&(value as u16).to_be_bytes());
        }
        header[14] = u8::from(is_coded) << 7;
        header[16] = xor8(&commands);
        header[17] = xor8(&literals);
        header[18] = xor8(&distances);
        header[19] = xor8(plain);
        header[21] = xor8(&header);
        for part in [&header[..], &distances, &literals, &commands] {
            out.extend_from_slice(part);
        }
    }
}

// A code table and the symbols with their extra bits.
fn coded_part(symbols: usize, items: &[(usize, usize, u8)]) -> Vec<u8> {
    let mut counts = vec![0; symbols];
    for (symbol, ..) in items {
        counts[*symbol] += 1;
    }
    // Every known table is a complete code, which takes two symbols.
    for symbol in 0..2 {
        if counts.iter().filter(|&&count| count > 0).count() < 2 {
            counts[symbol] = counts[symbol].max(1);
        }
    }
    let code = Code::with_limit(&counts, 15);
    let lengths = |at| usize::from(code.lengths.get(at).copied().unwrap_or(0));
    let longest = (0..symbols).map(lengths).max().unwrap_or(0);
    let width = if longest < 8 { 3 } else { 4 };
    let used = (0..symbols).filter(|&at| lengths(at) > 0).count();
    let has_flags = symbols + used * width < symbols * width;

    let mut table = Bits::default();
    for length in (0..symbols).map(lengths) {
        if has_flags {
            table.write(usize::from(length > 0), 1);
        }
        if !has_flags || length > 0 {
            table.write(length, width as u8);
        }
    }
    let table = table.bytes;
    let descriptor = ((symbols - 1) << 24)
        | (table.len() << 13)
        | (longest << 8)
        | (width << 3)
        | (usize::from(has_flags) << 2);
    let mut part = (descriptor as u32).to_be_bytes().to_vec();
    part.extend(table);
    let mut bits = Bits::default();
    for &(symbol, extra, count) in items {
        bits.write(code.words[symbol], code.lengths[symbol]);
        bits.write(extra, count);
    }
    part.extend(bits.bytes);
    part
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(len: usize) -> Vec<u8> {
        let mut state = 1u32;
        let next = |_| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 24) as u8
        };
        (0..len).map(next).collect()
    }

    fn inputs() -> Vec<Vec<u8>> {
        let text = b"It was a bright cold day in April. ".repeat(3000);
        let words: Vec<u8> = noise(150_000).iter().map(|byte| byte & 7).collect();
        let mut wave: Vec<u8> = (0..70_000u64).map(|n| (n * n / 5000) as u8).collect();
        wave.extend(noise(5000));
        let mut inputs = vec![text, words, wave, noise(100_000), vec![0; 300_000]];
        inputs.push(b"\x81\x82\x81\x81\x82\x81".repeat(50));
        inputs.extend((1..10).map(noise));
        inputs.extend([4095, 4096, 4097, 8192, 8193, 12_287, 12_288, 12_289].map(noise));
        inputs.extend([2, 5121, 12_288, 24_577, 65_404, 65_405].map(|len| vec![b'x'; len]));
        inputs
    }

    #[test]
    fn packed_forks_unpack_to_the_same() {
        for plain in inputs() {
            for method in [0, 1, 2, 6, 7, 8, 9, 10] {
                for (delta, mask, run_length_only) in
                    [(0, 0x5A, false), (1, 0x5A, false), (2, 0, true)]
                {
                    let mut fork = Fork {
                        method,
                        delta,
                        mask,
                        unpacked_len: plain.len() as u32,
                        second_checksum: (delta == 1).then_some(0),
                        ..Fork::default()
                    };
                    let variant = Variant {
                        width: if mask == 0 { 0x8E } else { 0x90 },
                        run_length_only,
                    };
                    let packed = pack(&plain, &mut fork, variant, 84).unwrap();
                    let what = format!("method {method}, delta {delta}, {}", plain.len());
                    assert!(fork.unpack(&packed).as_deref() == Ok(&plain[..]), "{what}");
                    let found = Variant::of(&fork, &packed);
                    if method == 1 {
                        assert_eq!(found.width, variant.width);
                    }
                    if method == 8 {
                        assert_eq!(found.run_length_only, run_length_only);
                    }
                    // Damage is found wherever the method has a checksum.
                    if fork.second_checksum.is_some() {
                        fork.second_checksum = Some(!fork.second_checksum.unwrap());
                        assert!(fork.unpack(&packed).is_err(), "{what}");
                    }
                }
            }
        }
    }

    // `unar` fails on a fork that ends in half an escape.
    #[test]
    fn a_last_escape_byte_is_followed_by_another() {
        for (plain, coded) in [
            (&b"a\x81"[..], &b"a\x81\0"[..]),
            (b"\x81\x81", b"\x81\x81\0"),
            (b"\x81\x82", b"\x81\x82\0"),
            (b"\x81a", b"\x81a"),
        ] {
            let mut fork = Fork {
                method: 8,
                unpacked_len: plain.len() as u32,
                ..Fork::default()
            };
            let variant = Variant {
                run_length_only: true,
                ..Variant::default()
            };
            let packed = pack(plain, &mut fork, variant, 84).unwrap();
            assert_eq!(&packed[16..], coded);
            assert_eq!(fork.unpack(&packed).unwrap(), plain);
        }
    }

    #[test]
    fn compressible_forks_shrink() {
        let text = b"It was a bright cold day in April. ".repeat(3000);
        for method in [1, 2, 6, 7, 8, 9, 10] {
            let mut fork = Fork {
                method,
                unpacked_len: text.len() as u32,
                ..Fork::default()
            };
            let packed = pack(&text, &mut fork, Variant::default(), 84).unwrap();
            let least = if method == 2 { 2 } else { 6 };
            assert!(
                packed.len() < text.len() / least,
                "{method}: {}",
                packed.len()
            );
        }
    }

    #[test]
    fn an_index_follows_its_fork() {
        let plain = b"abcdefgh".repeat(4000);
        for method in [6, 9] {
            let mut fork = Fork {
                method,
                unpacked_len: plain.len() as u32,
                ..Fork::default()
            };
            let mut packed_at = |base| pack(&plain, &mut fork, Variant::default(), base).unwrap();
            let (from, to) = (packed_at(84), packed_at(1000));
            assert_ne!(from, to);
            assert_eq!(moved(&fork, &from, 84, 1000).as_ref(), Some(&to));
            // Not the index of this place.
            assert_eq!(moved(&fork, &from, 85, 1000), None);
            assert_eq!(moved(&fork, &from[..40], 84, 1000), None);
        }
        assert_eq!(moved(&Fork::default(), &plain, 84, 1000), None);
    }
}
