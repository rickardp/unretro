// The encoders of the ARC family. Section numbers refer to docs/arc/README.md.

use std::collections::HashMap;
use std::io::{self, Write};

use super::{
    CRUSH_FIRST, CRUSH_SYMBOLS, Crusher, END, FREE_SLOTS, Hash, HashTable, Method, NO_PREFIX,
    SLOT_CODES,
};
use crate::formats::common::lzh_encode::{self, Token};
use crate::formats::common::lzw_encode::Encoder;

// What a reader may yield for each packed byte, results of the first step
// included.
const RATIO: usize = super::super::OUTPUT_RATIO as usize;

#[derive(Clone, Copy)]
struct Shape {
    // Of a run that is stored as one.
    longest_run: usize,
    // For the methods based on LZW, the longest string of a code.
    longest_string: usize,
}

pub(in super::super) struct Packed {
    pub data: Vec<u8>,
    // Bytes that all steps of the decoder yield.
    pub work: usize,
}

/// `width` is the largest code width of method `FF`.
pub(in super::super) fn encode(method: Method, width: u8, plain: &[u8]) -> io::Result<Packed> {
    let packed = shaped(
        method,
        width,
        plain,
        Shape {
            longest_run: 255,
            longest_string: usize::MAX,
        },
    )?;
    if method == Method::Stored || packed.work / RATIO < packed.data.len().max(1) {
        return Ok(packed);
    }
    // Data that shrinks more than readers accept. A code has nine bits or more
    // once there are enough of them to matter.
    let has_runs = matches!(
        method,
        Method::HashedRuns(_) | Method::Crunched | Method::Crushed
    );
    shaped(
        method,
        width,
        plain,
        Shape {
            longest_run: if method == Method::Trimmed { 32 } else { 255 },
            longest_string: if has_runs { 12 } else { 1000 },
        },
    )
}

fn shaped(method: Method, width: u8, plain: &[u8], shape: Shape) -> io::Result<Packed> {
    let runs = matches!(
        method,
        Method::Packed
            | Method::Squeezed
            | Method::HashedRuns(_)
            | Method::Crunched
            | Method::Crushed
            | Method::Trimmed
    )
    .then(|| pack_runs(plain, shape.longest_run));
    let input = runs.as_deref().unwrap_or(plain);
    let data = match method {
        Method::Stored | Method::Packed => input.to_vec(),
        Method::Squeezed => squeeze(input),
        Method::Hashed => crunch_hashed(input, Hash::A, shape.longest_string),
        Method::HashedRuns(hash) => crunch_hashed(input, hash, shape.longest_string),
        Method::Crunched => lzw(vec![12], 12, input, shape)?,
        Method::Squashed => lzw(Vec::new(), 13, input, shape)?,
        Method::Compressed => lzw(vec![width], u32::from(width & 0x1F), input, shape)?,
        Method::Crushed => crush(input, shape.longest_string)
            // Single bytes do not depend on the table.
            .or_else(|| crush(input, 1))
            .ok_or_else(|| io::Error::other("cannot crush this data"))?,
        Method::Trimmed => lzh_encode::trimmed(input),
        Method::Distilled => distill(input),
    };
    let inner = match (&runs, method) {
        (Some(runs), method) if method != Method::Packed => runs.len(),
        _ => 0,
    };
    Ok(Packed {
        data,
        work: plain.len() + inner,
    })
}

// Section 3.1.
fn pack_runs(plain: &[u8], longest: usize) -> Vec<u8> {
    const ESCAPE: u8 = 0x90;
    let mut out = Vec::with_capacity(plain.len());
    let mut rest = plain;
    while let Some(&byte) = rest.first() {
        if byte == ESCAPE {
            out.extend_from_slice(&[ESCAPE, 0]);
            rest = &rest[1..];
            continue;
        }
        let run = rest
            .iter()
            .take(longest)
            .take_while(|&&next| next == byte)
            .count();
        if run >= 4 {
            out.extend_from_slice(&[byte, ESCAPE, run as u8]);
        } else {
            out.extend_from_slice(&rest[..run]);
        }
        rest = &rest[run..];
    }
    out
}

// Least significant bit first.
#[derive(Default)]
struct Bits {
    out: Vec<u8>,
    held: u64,
    count: u32,
}

impl Bits {
    // Up to 32 bits.
    fn write(&mut self, value: usize, bits: u32) {
        self.held |= (value as u64) << self.count;
        self.count += bits;
        while self.count >= 8 {
            self.out.push(self.held as u8);
            self.held >>= 8;
            self.count -= 8;
        }
    }

    // A code whose first bit is its highest one.
    fn write_code(&mut self, code: usize, bits: u32) {
        self.write((code as u64).reverse_bits() as usize >> (64 - bits), bits);
    }

    fn finish(mut self) -> Vec<u8> {
        if self.count > 0 {
            self.out.push(self.held as u8);
        }
        self.out
    }
}

#[derive(Clone, Copy)]
enum Branch {
    Open,
    Inner(usize),
    Symbol(usize),
}

// The tree of a complete code, root first.
fn tree(code: &[(u8, usize)]) -> Vec<[Branch; 2]> {
    let mut nodes = vec![[Branch::Open; 2]];
    for (symbol, &(length, word)) in code.iter().enumerate() {
        let mut node = 0;
        for bit in (0..length).rev() {
            let side = (word >> bit) & 1;
            if bit == 0 {
                nodes[node][side] = Branch::Symbol(symbol);
            } else if let Branch::Inner(next) = nodes[node][side] {
                node = next;
            } else {
                nodes.push([Branch::Open; 2]);
                let next = nodes.len() - 1;
                nodes[node][side] = Branch::Inner(next);
                node = next;
            }
        }
    }
    nodes
}

// Only the end of the data: both branches lead to it.
fn code_of(frequencies: &[usize]) -> (Vec<(u8, usize)>, Vec<[Branch; 2]>) {
    if frequencies.iter().filter(|&&count| count > 0).count() == 1 {
        let mut code = vec![(0, 0); END + 1];
        code[END] = (1, 0);
        return (code, vec![[Branch::Symbol(END); 2]]);
    }
    let code = lzh_encode::prefix_code(frequencies);
    let tree = tree(&code);
    (code, tree)
}

// Section 3.2.
fn squeeze(runs: &[u8]) -> Vec<u8> {
    let mut frequencies = [0; END + 1];
    for &byte in runs {
        frequencies[usize::from(byte)] += 1;
    }
    frequencies[END] = 1;
    let (code, tree) = code_of(&frequencies);
    let mut bits = Bits::default();
    bits.write(tree.len(), 16);
    for branch in tree.into_iter().flatten() {
        let value = match branch {
            Branch::Inner(node) => node as u16,
            Branch::Symbol(symbol) => !(symbol as u16),
            // A complete code has none.
            Branch::Open => !(END as u16),
        };
        bits.write(usize::from(value), 16);
    }
    for symbol in runs.iter().map(|&byte| usize::from(byte)).chain([END]) {
        let (length, word) = code[symbol];
        bits.write_code(word, u32::from(length));
    }
    bits.finish()
}

// Section 3.3.
fn crunch_hashed(input: &[u8], hash: Hash, longest: usize) -> Vec<u8> {
    let mut table = HashTable::new(hash);
    let mut roots = [0; 256];
    for (at, slot) in table.slots.iter().enumerate() {
        if slot.used && slot.prefix == NO_PREFIX {
            roots[usize::from(slot.byte)] = at as u16;
        }
    }
    let mut strings: HashMap<(u16, u8), u16> = HashMap::new();
    let mut codes = Vec::new();
    let mut added = 0;
    let mut current = None;
    for &byte in input {
        if let Some((code, length)) = current {
            if length < longest {
                if let Some(&next) = strings.get(&(code, byte)) {
                    current = Some((next, length + 1));
                    continue;
                }
            }
            codes.push(code);
            if added < FREE_SLOTS {
                strings.insert((code, byte), table.add(code, byte) as u16);
                added += 1;
            }
        }
        current = Some((roots[usize::from(byte)], 1));
    }
    codes.extend(current.map(|(code, _)| code));
    let mut out = Vec::with_capacity(codes.len() * 3 / 2 + 1);
    for pair in codes.chunks(2) {
        out.push((pair[0] >> 4) as u8);
        match pair.get(1) {
            Some(second) => {
                out.push((pair[0] << 4) as u8 | (second >> 8) as u8);
                out.push(*second as u8);
            }
            None => out.push((pair[0] << 4) as u8),
        }
    }
    out
}

// Sections 3.4 to 3.6; `out` holds the width byte, if there is one. It is
// written for empty members too: `unar` rejects them without.
fn lzw(mut out: Vec<u8>, width: u32, input: &[u8], shape: Shape) -> io::Result<Vec<u8>> {
    let mut encoder = Encoder::new(width, true, &mut out).with_longest(shape.longest_string);
    encoder.write_all(input)?;
    encoder.finish()?;
    Ok(out)
}

// Section 3.7. `None` if a replacement changed the string of a symbol just
// sent, which needs a table where nearly everything is in use.
fn crush(runs: &[u8], longest: usize) -> Option<Vec<u8>> {
    let mut crusher = Crusher::new();
    let mut strings: HashMap<(usize, u8), usize> = HashMap::new();
    let mut keys = vec![None; CRUSH_SYMBOLS - CRUSH_FIRST];
    let mut bits = Bits::default();
    let mut rest = runs;
    while let Some(&first) = rest.first() {
        let mut symbol = usize::from(first);
        let mut length = 1;
        while let Some(&byte) = rest.get(length).filter(|_| length < longest) {
            let Some(&next) = strings.get(&(symbol, byte)) else {
                break;
            };
            symbol = next;
            length += 1;
        }
        let value = match (crusher.flagged, symbol < END) {
            (true, true) => symbol << 1,
            (true, false) => ((symbol - END) << 1) | 1,
            (false, true) => symbol ^ 0xFF,
            (false, false) => symbol,
        };
        let width = match (crusher.flagged, symbol < END) {
            (true, true) => 9,
            (true, false) => crusher.width + 1,
            (false, _) => crusher.width,
        };
        if value >> width != 0 {
            return None;
        }
        bits.write(value, width);
        if let Some(entry) = crusher.enter(symbol).ok()? {
            let table = &crusher.table;
            let key = (usize::from(table.prefixes[entry]), table.bytes[entry]);
            let old = keys[entry - CRUSH_FIRST].replace(key);
            // Another entry may hold the same string by now.
            if let Some(old) = old.filter(|old| strings.get(old) == Some(&entry)) {
                strings.remove(&old);
            }
            strings.insert(key, entry);
        }
        let (sent, left) = rest.split_at(length);
        let mut wanted = sent.iter().rev();
        let mut same = true;
        crusher
            .string(symbol, |byte| same &= wanted.next() == Some(&byte))
            .ok()?;
        if !same || wanted.next().is_some() {
            return None;
        }
        rest = left;
    }
    if crusher.flagged {
        bits.write(1, crusher.width + 1);
    } else {
        bits.write(END, crusher.width);
    }
    Some(bits.finish())
}

// Section 3.9.
fn distill(plain: &[u8]) -> Vec<u8> {
    const LONGEST: usize = 60;
    let symbol = |token| match token {
        Token::Byte(byte) => usize::from(byte),
        Token::Copy { length, .. } => length + 254,
    };
    let tokens = || lzh_encode::matches(plain, 8192, LONGEST);
    let mut frequencies = [0; LONGEST + 255];
    for token in tokens() {
        frequencies[symbol(token)] += 1;
    }
    frequencies[END] = 1;
    let (code, tree) = code_of(&frequencies);
    let count = tree.len() * 2;
    // The root is the last pair.
    let position = |node: usize| count - 2 - node * 2;
    let largest = count + frequencies.len() - 1;
    let width = largest.ilog2() + 1;
    let mut bits = Bits::default();
    bits.write(count, 16);
    bits.write(width as usize, 8);
    for branch in tree.into_iter().rev().flatten() {
        let value = match branch {
            Branch::Inner(node) => position(node),
            Branch::Symbol(symbol) => count + symbol,
            Branch::Open => count + END,
        };
        bits.write(value, width);
    }
    let slots: Vec<(u32, usize)> = SLOT_CODES
        .iter()
        .flat_map(|(length, codes)| codes.iter().map(|&code| (*length, usize::from(code))))
        .collect();
    let mut produced = 0;
    for token in tokens() {
        let (length, word) = code[symbol(token)];
        bits.write_code(word, u32::from(length));
        match token {
            Token::Byte(_) => produced += 1,
            Token::Copy { length, distance } => {
                let extra = super::distance_bits(produced);
                let offset = distance - 1;
                let (width, word) = slots[offset >> extra];
                bits.write_code(word, width);
                bits.write(offset & ((1 << extra) - 1), extra);
                produced += length;
            }
        }
    }
    let (length, word) = code[END];
    bits.write_code(word, u32::from(length));
    bits.finish()
}

#[cfg(test)]
mod tests {
    use super::super::decode;
    use super::*;

    const METHODS: [Method; 13] = [
        Method::Stored,
        Method::Packed,
        Method::Squeezed,
        Method::Hashed,
        Method::HashedRuns(Hash::A),
        Method::HashedRuns(Hash::B),
        Method::Crunched,
        Method::Squashed,
        Method::Crushed,
        Method::Trimmed,
        Method::Distilled,
        Method::Compressed,
        Method::Compressed,
    ];

    fn noise(len: usize, mask: u32) -> Vec<u8> {
        let mut seed = 0x2545_F491u32;
        (0..len)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                (seed & mask) as u8
            })
            .collect()
    }

    // Words that come and go, so that tables fill up and are used.
    fn text(len: usize) -> Vec<u8> {
        let picks = noise(len, 0xFFFF_FFFF);
        let mut out = Vec::new();
        for (at, pair) in picks.windows(2).enumerate() {
            let word = usize::from(pair[0]) * (1 + at / 4000) + usize::from(pair[1] & 3);
            out.extend_from_slice(format!("{word:x} ").as_bytes());
            if pair[1] == 7 {
                out.extend_from_slice(&[pair[0]; 40]);
                out.extend_from_slice(&[0x90; 5]);
            }
            if out.len() >= len {
                break;
            }
        }
        out.truncate(len);
        out
    }

    fn check(plain: &[u8]) {
        for (at, method) in METHODS.into_iter().enumerate() {
            for width in if at < 12 { 16..=16 } else { 9..=15 } {
                let packed = encode(method, width, plain).unwrap();
                let mut work = 0;
                let out = decode(method, &packed.data, plain.len(), &mut work);
                assert!(
                    out.as_deref() == Ok(plain),
                    "{} {} bytes: {:?}",
                    super::super::name(method),
                    plain.len(),
                    out.err()
                );
                assert_eq!(packed.work, work);
                assert!(work <= (packed.data.len() + 16 * 1024) * RATIO);
            }
        }
    }

    #[test]
    fn small_data_survives() {
        check(b"");
        check(b"A");
        check(b"\x90");
        check(b"ABABABABA------------\x90ABAB");
        check(b"\x90\x90\x90\x90\x90\x01\x01\x01\x01\x01");
        for len in [2, 3, 4, 5, 255, 256, 257, 300] {
            check(&vec![0; len]);
            check(&noise(len, 0xFF));
            check(&noise(len, 1));
        }
        let all: Vec<u8> = (0..=255).collect();
        check(&all.repeat(3));
    }

    #[test]
    fn full_tables_survive() {
        for mask in [0xFF, 0x0F, 1] {
            check(&noise(150_000, mask));
        }
        check(&text(400_000));
        let mut mixed = text(100_000);
        mixed.extend(noise(60_000, 0xFF));
        mixed.extend(vec![0; 60_000]);
        mixed.extend(text(100_000));
        check(&mixed);
    }

    #[test]
    fn expansion_stays_within_what_readers_accept() {
        check(&vec![0; 20 << 20]);
        check(&b"0123456789ABCDEF".repeat(1 << 20));
    }

    #[test]
    fn a_code_for_nothing_but_the_end() {
        assert_eq!(squeeze(b""), [1, 0, 0xFF, 0xFE, 0xFF, 0xFE, 0]);
    }
}
