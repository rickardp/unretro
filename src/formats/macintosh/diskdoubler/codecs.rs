// The compression methods (sections 7 to 10).

use crate::compat::{Vec, vec};
use crate::formats::common::inflate::copy_match;
use crate::formats::common::{crc16, lzw};
use crate::formats::macintosh::compactpro;
use crate::formats::macintosh::sit::huffman;
use crate::limits::prealloc_hint;

pub(super) type Result<T> = core::result::Result<T, &'static str>;

const CUT_OFF: &str = "the packed data is cut off";
const BAD_DISTANCE: &str = "a match reaches back too far";
const BAD_BLOCK_LENGTH: &str = "wrong block length";
const BAD_CHECKSUM: &str = "wrong checksum";

// Compact Pro has 1FFF0.
pub(super) const LZH_BLOCK: u32 = 0xFFF0;
const MAX_AD_BLOCK: usize = 8192;
// The largest seen is 65,518.
const MAX_DD_BLOCK: usize = 65_536;

// One fork as the file header describes it.
#[derive(Clone, Copy, Default)]
pub(super) struct Fork {
    pub method: u8,
    pub delta: u16,
    pub unpacked_len: u32,
    pub checksum: u16,
    // Of the finished fork.
    pub second_checksum: Option<u16>,
    // Methods 1, 2, 4 and 5 only.
    pub mask: u8,
}

pub(super) const fn method_name(method: u8) -> &'static str {
    match method {
        0 => "stored",
        1 => "lzw",
        2 | 5 => "adaptive tree",
        3 => "rle",
        4 => "huffman",
        6 => "autodoubler b",
        7 => "lzs",
        8 => "rle+lzh",
        9 => "autodoubler a",
        10 => "lz77+huffman",
        _ => "unknown",
    }
}

impl Fork {
    // Whether `packed_len` bytes can give the declared length (12.1).
    fn is_plausible(&self, packed_len: usize) -> bool {
        let packed = packed_len as u64;
        let most = match self.method {
            0 => packed,
            2 | 5 => packed * 8,
            6 | 9 => packed / 12 * MAX_AD_BLOCK as u64,
            10 => packed / 22 * MAX_DD_BLOCK as u64,
            _ => u64::MAX,
        };
        u64::from(self.unpacked_len) <= most
    }

    // What can be told before unpacking.
    pub(super) fn check(&self, packed: &[u8]) -> Result<()> {
        match self.method {
            0..=2 | 4..=10 => {}
            3 => return Err("run-length coding is not supported"),
            _ => return Err("unknown compression method"),
        }
        if self.delta > 2 {
            return Err("unknown delta type");
        }
        if self.is_plausible(packed.len()) {
            Ok(())
        } else {
            Err(CUT_OFF)
        }
    }

    // Exactly the declared length, checked as far as the method allows.
    pub(super) fn unpack(&self, packed: &[u8]) -> Result<Vec<u8>> {
        self.check(packed)?;
        let len = usize::try_from(self.unpacked_len).map_err(|_| "the fork is too long")?;
        // What a method adds to the sum of the bytes.
        let mut sum = 0u16;
        let mut out = match self.method {
            0 => packed.get(..len).ok_or(CUT_OFF)?.to_vec(),
            1 => {
                let (prefix, codes) = packed.split_first_chunk::<3>().ok_or(CUT_OFF)?;
                let prefix = prefix.map(|byte| byte ^ self.mask);
                sum = sum16(&prefix);
                let width = u32::from(prefix[2] & 0x1F);
                match lzw::decode(codes, width, prefix[2] & 0x80 != 0, len, true) {
                    Ok(out) => out,
                    Err(lzw::LzwError::Corrupt(why)) => return Err(why),
                    Err(lzw::LzwError::Limit) => return Err("out of memory"),
                }
            }
            2 => adaptive_trees(packed, 256, len)?,
            4 => huffman::decode(packed, len).map_err(|_| "the coded data is damaged")?,
            5 => {
                let (&count, stream) = packed.split_first().ok_or(CUT_OFF)?;
                let count = if count == 0 { 256 } else { usize::from(count) };
                adaptive_trees(stream, count, len)?
            }
            6 | 9 => autodoubler_blocks(packed, len)?,
            7 => stac(packed, len)?,
            8 => {
                let (prefix, stream) = packed.split_first_chunk::<16>().ok_or(CUT_OFF)?;
                if *prefix == [0; 16] {
                    compactpro::decompress_rle_lzh(stream, len, LZH_BLOCK)
                        .map_err(|_| "the LZH data is damaged")?
                } else {
                    compactpro::decompress_rle(stream, len)
                }
            }
            _ => dd_blocks(packed, len)?,
        };
        if out.len() != len {
            return Err(CUT_OFF);
        }
        let is_sound = match self.method {
            1 | 2 | 4 | 5 => {
                out.iter_mut().for_each(|byte| *byte ^= self.mask);
                sum16(&out).wrapping_add(sum) == self.checksum
            }
            7 => {
                let even = if len % 2 == 0 { 0xFF } else { 0 };
                u16::from(xor8(&out) ^ even) == self.checksum
            }
            8 => crc16::arc(&out) == self.checksum,
            _ => true,
        };
        if !is_sound {
            return Err(BAD_CHECKSUM);
        }
        undo_delta(&mut out, self.delta);
        match self.second_checksum {
            Some(stored) if stored != crc16::arc(&out) => Err(BAD_CHECKSUM),
            _ => Ok(out),
        }
    }
}

pub(super) fn sum16(data: &[u8]) -> u16 {
    data.iter()
        .fold(0, |sum, &byte| sum.wrapping_add(u16::from(byte)))
}

pub(super) fn xor8(data: &[u8]) -> u8 {
    data.iter().fold(0, |sum, byte| sum ^ byte)
}

// Section 9.
fn undo_delta(data: &mut [u8], delta: u16) {
    let distance = match delta {
        1 => 1,
        2 => 3,
        _ => return,
    };
    for at in distance..data.len() {
        data[at] = data[at].wrapping_add(data[at - distance]);
    }
}

// Most significant bit first.
struct Bits<'a> {
    data: &'a [u8],
    // The next `count` bits, from the top.
    cache: u64,
    count: u32,
}

impl<'a> Bits<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            cache: 0,
            count: 0,
        }
    }

    // The next 1 to 32 bits; those behind the end are 0 and cannot be skipped.
    fn peek(&mut self, count: u32) -> u32 {
        if self.count < count {
            while self.count <= 56 {
                let Some((&byte, rest)) = self.data.split_first() else {
                    break;
                };
                self.cache |= u64::from(byte) << (56 - self.count);
                self.count += 8;
                self.data = rest;
            }
        }
        (self.cache >> (64 - count)) as u32
    }

    // At most as many as the last `peek` was for.
    fn skip(&mut self, count: u32) -> Result<()> {
        self.count = self.count.checked_sub(count).ok_or(CUT_OFF)?;
        self.cache <<= count;
        Ok(())
    }

    fn read(&mut self, count: u32) -> Result<u32> {
        if count == 0 {
            return Ok(0);
        }
        let value = self.peek(count);
        self.skip(count)?;
        Ok(value)
    }
}

// Section 10.3. Nodes 1 to 255 are inner nodes with 1 as the root, 256 to 511
// the leaves.
#[derive(Clone)]
pub(super) struct Tree {
    pub(super) parents: [u16; 512],
    pub(super) children: [[u16; 2]; 256],
}

impl Tree {
    pub(super) fn new() -> Self {
        Self {
            parents: core::array::from_fn(|node| node as u16 / 2),
            children: core::array::from_fn(|node| [node as u16 * 2, node as u16 * 2 + 1]),
        }
    }

    // Exchanges the leaf, and then every second node above it, with the
    // sibling of its parent.
    pub(super) fn update(&mut self, leaf: usize) {
        let mut node = leaf;
        loop {
            let parent = usize::from(self.parents[node]);
            if parent == 1 {
                return;
            }
            let top = usize::from(self.parents[parent]);
            let side = usize::from(usize::from(self.children[top][0]) == parent);
            let own_side = usize::from(usize::from(self.children[parent][1]) == node);
            let sibling = self.children[top][side];
            self.children[top][side] = node as u16;
            self.children[parent][own_side] = sibling;
            self.parents[node] = top as u16;
            self.parents[usize::from(sibling)] = parent as u16;
            if top == 1 {
                return;
            }
            node = top;
        }
    }
}

fn adaptive_trees(packed: &[u8], count: usize, len: usize) -> Result<Vec<u8>> {
    let mut trees = vec![Tree::new(); count];
    let mut out = Vec::with_capacity(prealloc_hint(len as u64));
    let mut bits = Bits::new(packed);
    let mut current = 0;
    while out.len() < len {
        let tree = &mut trees[current];
        let mut node = 1;
        while node < 256 {
            node = usize::from(tree.children[node][bits.read(1)? as usize]);
        }
        tree.update(node);
        out.push(node as u8);
        current = (node - 256) % count;
    }
    Ok(out)
}

// Section 10.5.
fn autodoubler_blocks(mut packed: &[u8], len: usize) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(prealloc_hint(len as u64));
    while out.len() < len {
        let (header, rest) = packed.split_first_chunk::<12>().ok_or(CUT_OFF)?;
        if xor8(header) != 0 {
            return Err(BAD_CHECKSUM);
        }
        let packed_len = usize::from(u16::from_be_bytes([header[0], header[1]]));
        let block_len = usize::from(u16::from_be_bytes([header[2], header[3]]));
        let (block, next) = rest.split_at_checked(packed_len).ok_or(CUT_OFF)?;
        packed = next;
        if xor8(block) != header[8] {
            return Err(BAD_CHECKSUM);
        }
        if block_len == 0 || block_len > MAX_AD_BLOCK || block_len > len - out.len() {
            return Err(BAD_BLOCK_LENGTH);
        }
        if header[9] & 1 != 0 {
            out.extend_from_slice(block.get(..block_len).ok_or(CUT_OFF)?);
        } else {
            autodoubler_block(block, block_len, &mut out)?;
        }
    }
    Ok(out)
}

fn autodoubler_block(block: &[u8], block_len: usize, out: &mut Vec<u8>) -> Result<()> {
    // The longest item.
    const ITEM: u32 = 20;

    let start = out.len();
    let end = start + block_len;
    let mut bits = Bits::new(block);
    while out.len() < end {
        let item = bits.peek(ITEM);
        if item >> 19 == 0 {
            bits.skip(9)?;
            out.push((item >> 11) as u8);
            continue;
        }
        let (distance, distance_end) = if item >> 18 == 0b10 {
            ((item >> 10) & 0xFF, 10)
        } else {
            ((item >> 6) & 0xFFF, 14)
        };
        let length = (item >> (ITEM - distance_end - 6)) & 0x3F;
        let (length, length_bits) = match length >> 3 {
            0..=3 => (2, 1),
            4 => (3, 3),
            5 => (4, 3),
            _ => (5 + (length & 0xF) as usize, 6),
        };
        bits.skip(distance_end + length_bits)?;
        let distance = distance as usize;
        if distance == 0 || distance > out.len() - start {
            return Err(BAD_DISTANCE);
        }
        copy_match(out, distance, length.min(end - out.len()));
    }
    Ok(())
}

// Section 10.6. All bits but those of literals are inverted.
fn stac(packed: &[u8], len: usize) -> Result<Vec<u8>> {
    let chunks = packed
        .get(6..10)
        .ok_or(CUT_OFF)?
        .iter()
        .fold(0, |number, &byte| (number << 8) | u64::from(byte));
    let start = usize::try_from(18 + 2 * chunks).map_err(|_| CUT_OFF)?;
    let (prefix, stream) = packed.split_at_checked(start).ok_or(CUT_OFF)?;
    if crc16::xmodem(&prefix[2..]).to_be_bytes() != prefix[..2] {
        return Err(BAD_CHECKSUM);
    }
    let mut out = Vec::with_capacity(prealloc_hint(len as u64));
    let mut bits = Bits::new(stream);
    while out.len() < len {
        let item = bits.peek(13);
        if item >> 12 == 1 {
            bits.skip(9)?;
            out.push((item >> 4) as u8);
            continue;
        }
        let distance = if item >> 11 == 0 {
            bits.skip(9)?;
            !(item >> 4) & 0x7F
        } else {
            bits.skip(13)?;
            !item & 0x7FF
        } as usize;
        if distance == 0 || distance > out.len() {
            return Err(if item >> 4 == 0x7F {
                "the packed data ends early"
            } else {
                BAD_DISTANCE
            });
        }
        let left = len - out.len();
        let mut length = match bits.read(2)? ^ 3 {
            3 => 5 + (bits.read(2)? ^ 3) as usize,
            value => 2 + value as usize,
        };
        if length == 8 {
            loop {
                let group = (bits.read(4)? ^ 15) as usize;
                length += group;
                if group != 15 || length >= left {
                    break;
                }
            }
        }
        copy_match(&mut out, distance, length.min(left));
    }
    Ok(out)
}

// A code table of method 10 (section 10.8).
struct Code {
    // Symbol and length for the codes of at most FAST bits, by the next bits.
    fast: Vec<(u8, u8)>,
    counts: [u16; 32],
    max: usize,
    symbols: Vec<u8>,
}

impl Code {
    const FAST: usize = 9;

    // The code at the start of `data`, and the data behind it.
    fn read(data: &[u8]) -> Result<(Self, &[u8])> {
        let (head, rest) = data.split_first_chunk::<4>().ok_or(CUT_OFF)?;
        let head = u32::from_be_bytes(*head);
        let (table, coded) = rest
            .split_at_checked(((head >> 13) & 0x7FF) as usize)
            .ok_or(CUT_OFF)?;
        let max = ((head >> 8) & 0x1F) as usize;
        let width = (head >> 3) & 0x1F;
        let has_flags = head & 4 != 0;

        let mut bits = Bits::new(table);
        let mut lengths = Vec::with_capacity(256);
        let mut counts = [0u16; 32];
        for _ in 0..=head >> 24 {
            let length = if has_flags && bits.read(1)? == 0 {
                0
            } else {
                bits.read(width)? as usize
            };
            if length > max {
                return Err("a code is too long");
            }
            lengths.push(length as u8);
            counts[length] += 1;
        }
        counts[0] = 0;

        // Of each length, the first code and its place among the symbols.
        let mut codes = [0u64; 32];
        let mut places = [0usize; 32];
        for length in 1..=max {
            codes[length] = (codes[length - 1] + u64::from(counts[length - 1])) << 1;
            places[length] = places[length - 1] + usize::from(counts[length - 1]);
            if codes[length] + u64::from(counts[length]) > 1 << length {
                return Err("too many codes");
            }
        }
        let mut symbols = vec![0; lengths.len()];
        let mut fast = vec![(0, 0); 1 << Self::FAST];
        for (symbol, &bits) in lengths.iter().enumerate() {
            let length = usize::from(bits);
            if length == 0 {
                continue;
            }
            symbols[places[length]] = symbol as u8;
            places[length] += 1;
            if length <= Self::FAST {
                let span = 1 << (Self::FAST - length);
                let at = codes[length] as usize * span;
                fast[at..at + span].fill((symbol as u8, bits));
            }
            codes[length] += 1;
        }
        let code = Self {
            fast,
            counts,
            max,
            symbols,
        };
        Ok((code, coded))
    }

    fn decode(&self, bits: &mut Bits<'_>) -> Result<u8> {
        let next = bits.peek(31);
        let (symbol, length) = self.fast[(next >> (31 - Self::FAST)) as usize];
        if length > 0 {
            bits.skip(u32::from(length))?;
            return Ok(symbol);
        }
        let mut first = 0;
        let mut place = 0;
        for length in 1..=self.max {
            let count = u32::from(self.counts[length]);
            // Not below `first`, or a shorter code would have matched.
            let offset = (next >> (31 - length)) - first;
            if offset < count {
                bits.skip(length as u32)?;
                return Ok(self.symbols[(place + offset) as usize]);
            }
            place += count;
            first = (first + count) << 1;
        }
        Err("invalid code")
    }
}

// A coded part of a block and the number of items left in it.
struct Coded<'a> {
    code: Code,
    bits: Bits<'a>,
    left: usize,
}

const TOO_FEW: &str = "a block has fewer literals or matches than it uses";

impl<'a> Coded<'a> {
    // A part without items may be empty.
    fn new(part: &'a [u8], count: usize) -> Result<Option<Self>> {
        if count == 0 {
            return Ok(None);
        }
        let (code, coded) = Code::read(part)?;
        Ok(Some(Self {
            code,
            bits: Bits::new(coded),
            left: count,
        }))
    }

    fn take(&mut self, count: usize) -> Result<()> {
        self.left = self.left.checked_sub(count).ok_or(TOO_FEW)?;
        Ok(())
    }

    fn next(&mut self) -> Result<u8> {
        self.code.decode(&mut self.bits)
    }

    fn next_distance(&mut self) -> Result<usize> {
        self.take(1)?;
        let distance = match u32::from(self.next()?) {
            symbol @ 0..=3 => symbol + 1,
            symbol @ 4..=31 => {
                let extra = symbol / 2 - 1;
                ((2 + symbol % 2) << extra) + 1 + self.bits.read(extra)?
            }
            _ => return Err("invalid distance"),
        };
        Ok(distance as usize)
    }
}

enum Literals<'a> {
    Plain(&'a [u8]),
    Coded(Option<Coded<'a>>),
}

impl Literals<'_> {
    fn copy(&mut self, count: usize, out: &mut Vec<u8>) -> Result<()> {
        match self {
            Self::Plain(bytes) => {
                let (run, rest) = bytes.split_at_checked(count).ok_or(TOO_FEW)?;
                out.extend_from_slice(run);
                *bytes = rest;
            }
            Self::Coded(coded) => {
                let coded = coded.as_mut().ok_or(TOO_FEW)?;
                coded.take(count)?;
                for _ in 0..count {
                    out.push(coded.next()?);
                }
            }
        }
        Ok(())
    }
}

fn dd_blocks(mut packed: &[u8], len: usize) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(prealloc_hint(len as u64));
    while out.len() < len {
        let (header, rest) = packed.split_first_chunk::<22>().ok_or(CUT_OFF)?;
        if xor8(header) != 0 {
            return Err(BAD_CHECKSUM);
        }
        let field = |at: usize| usize::from(u16::from_be_bytes([header[at], header[at + 1]]));
        let block_len = (field(0) << 16) | field(2);
        if block_len == 0 || block_len > len - out.len() {
            return Err(BAD_BLOCK_LENGTH);
        }
        let start = out.len();
        if header[14] & 0x40 != 0 {
            let (block, next) = rest.split_at_checked(block_len).ok_or(CUT_OFF)?;
            out.extend_from_slice(block);
            packed = next;
        } else {
            if block_len > MAX_DD_BLOCK {
                return Err(BAD_BLOCK_LENGTH);
            }
            let (distances, rest) = rest.split_at_checked(field(12)).ok_or(CUT_OFF)?;
            let (literals, rest) = rest.split_at_checked(field(10)).ok_or(CUT_OFF)?;
            let (commands, next) = rest.split_at_checked(field(8)).ok_or(CUT_OFF)?;
            packed = next;
            if [xor8(commands), xor8(literals), xor8(distances)] != header[16..19] {
                return Err(BAD_CHECKSUM);
            }
            let literals = if header[14] & 0x80 == 0 {
                Literals::Plain(literals.get(..field(4)).ok_or(CUT_OFF)?)
            } else {
                Literals::Coded(Coded::new(literals, field(4))?)
            };
            let distances = Coded::new(distances, field(6))?;
            dd_block(commands, literals, distances, start + block_len, &mut out)?;
        }
        if xor8(&out[start..]) != header[19] {
            return Err(BAD_CHECKSUM);
        }
    }
    Ok(out)
}

fn dd_block(
    commands: &[u8],
    mut literals: Literals<'_>,
    mut distances: Option<Coded<'_>>,
    end: usize,
    out: &mut Vec<u8>,
) -> Result<()> {
    let (code, coded) = Code::read(commands)?;
    let mut bits = Bits::new(coded);
    while out.len() < end {
        let left = end - out.len();
        match code.decode(&mut bits)? {
            0 => literals.copy(1, out)?,
            command @ 1..=127 => {
                let distance = distances.as_mut().ok_or(TOO_FEW)?.next_distance()?;
                if distance > out.len() {
                    return Err(BAD_DISTANCE);
                }
                copy_match(out, distance, (usize::from(command) + 2).min(left));
            }
            command @ 128..=135 => literals.copy((1 << (command - 128)).min(left), out)?,
            _ => return Err("invalid command"),
        }
    }
    Ok(())
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    pub(in super::super) fn hex(text: &str) -> Vec<u8> {
        text.split_whitespace()
            .map(|byte| u8::from_str_radix(byte, 16).unwrap())
            .collect()
    }

    fn fork(method: u8, len: usize, checksum: u16) -> Fork {
        Fork {
            method,
            unpacked_len: len as u32,
            checksum,
            mask: 0x5A,
            ..Fork::default()
        }
    }

    struct Vector {
        fork: Fork,
        packed: Vec<u8>,
        plain: Vec<u8>,
        // Bytes at the end that are not needed.
        spare: usize,
    }

    // Those of section 10, and one for LZW.
    fn vectors() -> Vec<Vector> {
        let text = b"abracadabra";
        let blocks = "00 0C 00 11 00 00 00 00 79 04 00 60 30 98 8C 70 1C 80 E1 92 0A C8 00 00 \
                      00 00 00 01 00 00 00 01 00 00 10 00 38 00 00 00 00 00 00 54 00 00 00 6C \
                      00 00 00 18";
        [
            (1, "45 C7 CA 3B 70 04 04", &b"abab"[..], 0x014C + 0x0186, 0),
            (2, "3B 38 28 3B 89 DD C7 7B 30", text, 0x0454, 0),
            (2, "5A 5A CE 95 68", &[0, 0, 0, 0xFF, 0], 0x00FF, 0),
            (4, "4E C9 CC F9 28 9C 3E 45 7C", text, 0x0454, 0),
            (5, "03 3B 38 D0 77 8C 1C 91 46 00", text, 0x0454, 0),
            (9, blocks, b"abcabcabcdabcabca", 0, 28),
            (
                7,
                "2C 7E 00 00 30 00 00 00 00 01 00 00 00 00 00 00 00 00 00 09 B0 D8 AC 67 C2 B2 1D \
                 73 FF",
                b"abcabcabcdab",
                0x00F8,
                1,
            ),
            (
                7,
                "DD 91 00 00 30 00 00 00 00 01 00 00 00 00 00 00 00 00 00 06 BC 1F 80 03 4F FF",
                &[b'x'; 41],
                0x0078,
                1,
            ),
            (
                8,
                "00 01 00 00 00 00 00 00 00 00 00 00 00 00 00 00 41 81 82 05 42 81 82 00 81 43 81 \
                 81 82 03",
                b"AAAAAB\x81\x82\x81C\x81\x81\x81",
                0x83ED,
                0,
            ),
        ]
        .into_iter()
        .map(|(method, packed, plain, checksum, spare)| Vector {
            fork: fork(method, plain.len(), checksum),
            packed: hex(packed),
            plain: plain.to_vec(),
            spare,
        })
        .collect()
    }

    #[test]
    fn decodes_the_vectors() {
        for Vector {
            fork,
            packed,
            plain,
            spare,
        } in vectors()
        {
            let method = fork.method;
            assert_eq!(fork.unpack(&packed).as_ref(), Ok(&plain), "{method}");
            let least = packed.len() - spare;
            assert_eq!(
                fork.unpack(&packed[..least]).as_ref(),
                Ok(&plain),
                "{method}"
            );
            for cut in 0..least {
                assert!(fork.unpack(&packed[..cut]).is_err(), "{method} {cut}");
            }
            if matches!(method, 1 | 2 | 4 | 5 | 7 | 8) {
                let checksum = fork.checksum ^ 0x100;
                assert_eq!(Fork { checksum, ..fork }.unpack(&packed), Err(BAD_CHECKSUM));
            }
        }
    }

    // No input may panic or give the wrong length.
    #[test]
    fn survives_damaged_input() {
        let mut state = 1u32;
        let mut random = move || {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12345);
            state >> 16
        };
        for vector in vectors() {
            for _ in 0..2000 {
                let mut packed = vector.packed.clone();
                for _ in 0..1 + random() % 3 {
                    let at = random() as usize % packed.len();
                    packed[at] = random() as u8;
                }
                let fork = Fork {
                    unpacked_len: random() % 200,
                    ..vector.fork
                };
                if let Ok(out) = fork.unpack(&packed) {
                    assert_eq!(out.len(), fork.unpacked_len as usize);
                }
            }
        }
    }

    // Section 9: its table.
    #[test]
    fn undoes_delta_coding() {
        let stored = hex("0A 01 01 FF 05 00 80 80");
        for (delta, plain) in [
            (0, "0A 01 01 FF 05 00 80 80"),
            (1, "0A 0B 0C 0B 10 10 90 10"),
            (2, "0A 01 01 09 06 01 89 86"),
        ] {
            let fork = Fork {
                delta,
                ..fork(0, 8, 0)
            };
            assert_eq!(fork.unpack(&stored), Ok(hex(plain)));
        }
        let fork = Fork {
            delta: 3,
            ..fork(0, 8, 0)
        };
        assert_eq!(fork.unpack(&stored), Err("unknown delta type"));
    }

    // The second checksum covers the fork after delta coding.
    #[test]
    fn checks_the_second_checksum() {
        let mut fork = Fork {
            delta: 1,
            second_checksum: Some(crc16::arc(b"\x01\x03\x06")),
            ..fork(0, 3, 0)
        };
        assert_eq!(fork.unpack(b"\x01\x02\x03").unwrap(), b"\x01\x03\x06");
        fork.second_checksum = Some(1);
        assert_eq!(fork.unpack(b"\x01\x02\x03"), Err(BAD_CHECKSUM));
    }

    #[test]
    fn refuses_methods_it_does_not_know() {
        for method in [3, 11, 0x7F] {
            assert!(fork(method, 1, 0).unpack(&[0; 100]).is_err());
        }
    }

    #[test]
    fn refuses_lengths_no_input_can_give() {
        for method in [0, 2, 5, 6, 9, 10] {
            assert_eq!(
                fork(method, u32::MAX as usize, 0).check(&[0; 100]),
                Err(CUT_OFF)
            );
        }
        // Nothing is reserved for the declared length alone.
        for method in [1, 7, 8] {
            assert!(
                fork(method, u32::MAX as usize, 0)
                    .unpack(&[0; 100])
                    .is_err()
            );
        }
    }

    // Without the flag for CLEAR the first entry is 256.
    #[test]
    fn lzw_without_clear_codes() {
        let packed = hex("45 C7 4A 3B 70 00 04");
        let sum = sum16(&hex("1F 9D 10")) + sum16(b"abab");
        assert_eq!(fork(1, 4, sum).unpack(&packed).unwrap(), b"abab");
    }

    fn sealed(mut header: [u8; 22], plain: &[u8]) -> Vec<u8> {
        header[2..4].copy_from_slice(&(plain.len() as u16).to_be_bytes());
        header[19] = xor8(plain);
        header[21] = xor8(&header);
        header.to_vec()
    }

    // A stored block, then one with a match into it. The code of the second
    // has the symbols 0, 1 and 128, the distance is 3.
    #[test]
    fn method_10_blocks() {
        let mut stored = sealed(
            {
                let mut header = [0; 22];
                header[14] = 0x40;
                header
            },
            b"abc",
        );
        stored.extend_from_slice(b"abc");

        // 129 symbols with a flag each: 1, 1 and 2 of two bits.
        let mut table = Vec::new();
        let mut put = |bits: &[u8]| table.extend_from_slice(bits);
        put(&[1, 0, 1]);
        put(&[1, 1, 0]);
        put(&[0; 126]);
        put(&[1, 1, 0]);
        let pack = |bits: &[u8]| -> Vec<u8> {
            bits.chunks(8)
                .map(|byte| {
                    byte.iter()
                        .enumerate()
                        .fold(0, |value, (at, bit)| value | (bit << (7 - at)))
                })
                .collect()
        };
        let table = pack(&table);
        let descriptor = (128 << 24) | ((table.len() as u32) << 13) | (2 << 8) | (2 << 3) | 4;
        let mut commands = Vec::new();
        commands.extend_from_slice(&descriptor.to_be_bytes());
        commands.extend_from_slice(&table);
        // Symbol 1 is 10: a match of 3; symbol 0 is 0: a literal.
        commands.push(0b1000_0000);

        // Symbols 0 to 2; the only code is 0 for symbol 2.
        let mut distances = ((2u32 << 24) | (1 << 13) | (1 << 8) | (1 << 3))
            .to_be_bytes()
            .to_vec();
        distances.extend_from_slice(&[0b0010_0000, 0]);

        let mut header = [0; 22];
        header[5] = 1;
        header[7] = 1;
        header[9] = commands.len() as u8;
        header[11] = 1;
        header[13] = distances.len() as u8;
        header[16] = xor8(&commands);
        header[17] = b'!';
        header[18] = xor8(&distances);
        let mut coded = sealed(header, b"abc!");
        coded.extend_from_slice(&distances);
        coded.push(b'!');
        coded.extend_from_slice(&commands);

        let packed = [&stored[..], &coded, &stored].concat();
        let fork = fork(10, 10, 0);
        assert_eq!(fork.unpack(&packed).unwrap(), b"abcabc!abc");
        for at in 0..packed.len() {
            assert!(fork.unpack(&packed[..at]).is_err(), "{at}");
            let mut damaged = packed.clone();
            damaged[at] ^= 0x04;
            assert!(fork.unpack(&damaged).is_err(), "{at}");
        }
        assert_eq!(self::fork(10, 4, 0).unpack(&coded), Err(BAD_DISTANCE));
    }

    #[test]
    fn code_tables_are_checked() {
        let code = |text: &str| Code::read(&hex(text)).map(|_| ());
        // Two symbols of one bit; then three; then one longer than declared.
        assert_eq!(code("01 00 21 08 C0"), Ok(()));
        assert_eq!(code("02 00 21 08 E0"), Err("too many codes"));
        assert_eq!(code("01 00 21 10 C0"), Err("a code is too long"));
        assert_eq!(code("01 00 01 08"), Err(CUT_OFF));
        assert_eq!(code("01 00 21 08"), Err(CUT_OFF));
        // Codes of up to 31 bits: 1, 2, ..., 30, 31, 31.
        let mut data = ((31u32 << 24) | (20 << 13) | (31 << 8) | (5 << 3))
            .to_be_bytes()
            .to_vec();
        let mut bits = 0u32;
        let mut count = 0;
        for length in (1..=31).chain([31]) {
            bits = (bits << 5) | length;
            count += 5;
            while count >= 8 {
                count -= 8;
                data.push((bits >> count) as u8);
            }
        }
        data.extend_from_slice(&[0xFF, 0xFF, 0xFF, 0xFD, 0xFF, 0xC0]);
        let (code, coded) = Code::read(&data).unwrap();
        let mut bits = Bits::new(coded);
        assert_eq!(code.decode(&mut bits), Ok(30));
        assert_eq!(code.decode(&mut bits), Ok(11));
        assert_eq!(code.decode(&mut bits), Ok(0));
    }

    #[test]
    fn trees_stay_whole() {
        let mut tree = Tree::new();
        for round in 0..2000usize {
            tree.update(256 + round * round % 256);
            for node in 2..512usize {
                let parent = usize::from(tree.parents[node]);
                assert!((1..256).contains(&parent));
                assert!(tree.children[parent].contains(&(node as u16)));
            }
        }
    }
}
