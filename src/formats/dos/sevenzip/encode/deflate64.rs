// Deflate64: RFC 1951 with the changes of docs/7z/codecs.md, section 6.

use std::io;

use super::{Next, PIECE, Stage};
use crate::formats::common::lzh_encode::Code;
use crate::formats::common::zstd::encode::Bits;

const WINDOW: usize = 1 << 16;
const MIN_MATCH: usize = 3;
const MAX_MATCH: usize = 65_538;
// Three literals may be shorter than a match of three from further away.
const SHORT_DISTANCE: usize = 4096;
// Candidates for a match, and a length that ends the search for a better one.
const PROBES: usize = 32;
const GOOD: usize = 128;
// From this length on the next position is not tried.
const LAZY: usize = 32;

const HASH_BITS: u32 = 15;
const NONE: u64 = u64::MAX;

// A block ends at the first of these. Its data stays, as it may be stored.
const MAX_TOKENS: usize = 32 * 1024;
const MAX_PLAIN: usize = 256 * 1024;
const MAX_STORED: usize = 65_535;

const END_OF_BLOCK: usize = 256;
const LITERALS: usize = 286;
const DISTANCES: usize = 32;
// The order in which the lengths of the code lengths' own code are sent.
const LENGTH_ORDER: [usize; 19] = [
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

// A literal has the length 0 and its byte as distance.
#[derive(Clone, Copy)]
struct Token {
    length: u32,
    distance: u32,
}

// Symbol, extra bits and their number. Steps double in width after every
// `1 << group_bits` symbols, from the second group on.
fn slot(value: usize, group_bits: u32) -> (usize, usize, usize) {
    if value < 2 << group_bits {
        return (value, 0, 0);
    }
    let width = value.ilog2() - group_bits;
    let group = value >> width;
    let symbol = ((width as usize) << group_bits) + group;
    (symbol, value - (group << width), width as usize)
}

fn length_symbol(length: usize) -> (usize, usize, usize) {
    if length > 258 {
        return (285, length - MIN_MATCH, 16);
    }
    let (symbol, extra, width) = slot(length - MIN_MATCH, 2);
    (257 + symbol, extra, width)
}

fn distance_symbol(distance: usize) -> (usize, usize, usize) {
    slot(distance - 1, 1)
}

struct Huffman {
    lengths: Vec<u8>,
    // First bit lowest.
    words: Vec<usize>,
}

impl Huffman {
    fn new(code: Code) -> Self {
        let words = code
            .words
            .iter()
            .zip(&code.lengths)
            .map(|(&word, &length)| match length {
                0 => 0,
                _ => word.reverse_bits() >> (usize::BITS - u32::from(length)),
            })
            .collect();
        Self {
            lengths: code.lengths,
            words,
        }
    }

    // Always at least two words: not every decoder takes one of no bits.
    fn from_frequencies(frequencies: &mut [usize], limit: u8) -> Self {
        for i in 0..2 {
            if frequencies.iter().filter(|&&n| n != 0).count() < 2 {
                frequencies[i] = frequencies[i].max(1);
            }
        }
        Self::new(Code::with_limit(frequencies, limit))
    }

    // 3.2.6
    fn fixed() -> [Self; 2] {
        let literals = (0..288).map(|symbol| match symbol {
            0..144 => 8,
            144..256 => 9,
            256..280 => 7,
            _ => 8,
        });
        [
            Self::new(Code::canonical(literals.collect(), None)),
            Self::new(Code::canonical(vec![5; DISTANCES], None)),
        ]
    }

    fn send(&self, bits: &mut Bits, symbol: usize) {
        bits.push(self.words[symbol], usize::from(self.lengths[symbol]));
    }

    // Size of all words.
    fn cost(&self, frequencies: &[usize]) -> usize {
        frequencies
            .iter()
            .zip(&self.lengths)
            .map(|(&n, &length)| n * usize::from(length))
            .sum()
    }
}

// Symbols with extra bits that give the lengths of the two codes.
fn describe(lengths: &[u8]) -> Vec<(usize, usize, usize)> {
    let mut fields = Vec::new();
    let mut rest = lengths;
    while let Some(&length) = rest.first() {
        let run = rest.iter().take_while(|&&other| other == length).count();
        rest = &rest[run..];
        let mut left = run;
        if length != 0 {
            fields.push((usize::from(length), 0, 0));
            left -= 1;
        }
        while left >= MIN_MATCH {
            let (symbol, first, width, most) = match (length, left) {
                (0, 11..) => (18, 11, 7, 138),
                (0, _) => (17, 3, 3, 10),
                _ => (16, 3, 2, 6),
            };
            let count = left.min(most);
            fields.push((symbol, count - first, width));
            left -= count;
        }
        fields.extend(std::iter::repeat_n((usize::from(length), 0, 0), left));
    }
    fields
}

pub(super) struct Deflate64<'a> {
    next: Next<'a>,
    // The window, the current block and what comes after it, from `base` on.
    data: Vec<u8>,
    base: u64,
    block: u64,
    at: u64,
    // Latest position of a hash, and the one before each position.
    heads: Vec<u64>,
    earlier: Vec<u64>,
    tokens: Vec<Token>,
    bits: Bits,
}

impl<'a> Deflate64<'a> {
    pub(super) fn new(next: Next<'a>) -> Self {
        Self {
            next,
            data: Vec::new(),
            base: 0,
            block: 0,
            at: 0,
            heads: vec![NONE; 1 << HASH_BITS],
            earlier: vec![NONE; WINDOW],
            tokens: Vec::new(),
            bits: Bits::default(),
        }
    }

    fn bucket(&self, index: usize) -> Option<usize> {
        let &[a, b, c] = self.data[index..].first_chunk::<3>()?;
        let hash = u32::from_le_bytes([a, b, c, 0]).wrapping_mul(0x9e37_79b1);
        Some((hash >> (32 - HASH_BITS)) as usize)
    }

    // Makes a position known to later ones.
    fn enter(&mut self, at: u64) {
        if let Some(bucket) = self.bucket((at - self.base) as usize) {
            self.earlier[at as usize % WINDOW] = std::mem::replace(&mut self.heads[bucket], at);
        }
    }

    // The longest match found for `at`, which is not entered yet.
    fn find(&self, at: u64) -> Token {
        let index = (at - self.base) as usize;
        let mut best = Token {
            length: 0,
            distance: 0,
        };
        let Some(bucket) = self.bucket(index) else {
            return best;
        };
        let mut candidate = self.heads[bucket];
        let ahead = &self.data[index..];
        let ahead = &ahead[..ahead.len().min(MAX_MATCH)];
        for _ in 0..PROBES {
            if candidate == NONE || at - candidate > WINDOW as u64 {
                break;
            }
            let distance = (at - candidate) as usize;
            let longest = best.length as usize;
            let from = &self.data[index - distance..];
            if longest >= ahead.len() {
                break;
            }
            if from[longest] == ahead[longest] {
                let length = common(ahead, from);
                if length > longest.max(MIN_MATCH - 1)
                    && (length > MIN_MATCH || distance <= SHORT_DISTANCE)
                {
                    best = Token {
                        length: length as u32,
                        distance: distance as u32,
                    };
                    if length >= GOOD {
                        break;
                    }
                }
            }
            candidate = self.earlier[candidate as usize % WINDOW];
        }
        best
    }

    // Goes on while there is enough data for the longest match, at the end
    // through all of it.
    fn advance(&mut self, ends: bool) -> io::Result<()> {
        let end = self.base + self.data.len() as u64;
        let mut found = None;
        while self.at < end && (ends || end - self.at > (MAX_MATCH + MIN_MATCH) as u64) {
            let at = self.at;
            let token = found.take().unwrap_or_else(|| self.find(at));
            self.enter(at);
            let mut length = token.length as usize;
            if length != 0 && length < LAZY {
                let later = self.find(at + 1);
                if later.length > token.length {
                    found = Some(later);
                    length = 0;
                }
            }
            if length == 0 {
                self.tokens.push(Token {
                    length: 0,
                    distance: u32::from(self.data[(at - self.base) as usize]),
                });
                self.at += 1;
            } else {
                self.tokens.push(token);
                for inside in at + 1..at + length as u64 {
                    self.enter(inside);
                }
                self.at += length as u64;
            }
            if self.tokens.len() >= MAX_TOKENS || self.at - self.block >= MAX_PLAIN as u64 {
                self.send_block(false)?;
            }
        }
        // What neither the window nor the block needs.
        let kept = self.block.min(self.at.saturating_sub(WINDOW as u64));
        let done = (kept - self.base) as usize;
        if done >= MAX_PLAIN {
            self.data.drain(..done);
            self.base = kept;
        }
        Ok(())
    }

    fn send_block(&mut self, last: bool) -> io::Result<()> {
        let mut literals = [0; LITERALS];
        let mut distances = [0; DISTANCES];
        let mut extra = 0;
        for token in &self.tokens {
            if token.length == 0 {
                literals[token.distance as usize] += 1;
                continue;
            }
            let (symbol, _, width) = length_symbol(token.length as usize);
            literals[symbol] += 1;
            extra += width;
            let (symbol, _, width) = distance_symbol(token.distance as usize);
            distances[symbol] += 1;
            extra += width;
        }
        literals[END_OF_BLOCK] = 1;

        let codes = [
            Huffman::from_frequencies(&mut literals.clone(), 15),
            Huffman::from_frequencies(&mut distances.clone(), 15),
        ];
        let lengths = [&codes[0].lengths[..], &codes[1].lengths[..]].concat();
        let fields = describe(&lengths);
        let mut uses = [0; 19];
        fields.iter().for_each(|&(symbol, ..)| uses[symbol] += 1);
        let own = Huffman::from_frequencies(&mut uses.clone(), 7);
        let own_length = |symbol: usize| own.lengths.get(symbol).copied().unwrap_or(0);
        let sent = LENGTH_ORDER
            .iter()
            .rposition(|&symbol| own_length(symbol) != 0)
            .map_or(4, |last| (last + 1).max(4));

        let cost = |codes: &[Huffman; 2]| codes[0].cost(&literals) + codes[1].cost(&distances);
        let extra_of_fields: usize = fields.iter().map(|field| field.2).sum();
        let dynamic = 14 + 3 * sent + own.cost(&uses) + extra_of_fields + cost(&codes) + extra;
        let fixed_codes = Huffman::fixed();
        let fixed = cost(&fixed_codes) + extra;
        let plain = (self.at - self.block) as usize;
        let stored = 8 * plain + 40 * plain.div_ceil(MAX_STORED).max(1);

        let bits = &mut self.bits;
        if stored <= dynamic.min(fixed) {
            let from = (self.block - self.base) as usize;
            let mut rest = &self.data[from..from + plain];
            loop {
                let (part, later) = rest.split_at(rest.len().min(MAX_STORED));
                rest = later;
                bits.push(usize::from(last && rest.is_empty()), 3);
                bits.align();
                let size = part.len() as u16;
                bits.bytes.extend(size.to_le_bytes());
                bits.bytes.extend((!size).to_le_bytes());
                bits.bytes.extend_from_slice(part);
                if rest.is_empty() {
                    break;
                }
            }
        } else {
            bits.push(usize::from(last), 1);
            let codes = if fixed <= dynamic {
                bits.push(1, 2);
                &fixed_codes
            } else {
                bits.push(2, 2);
                bits.push(codes[0].lengths.len() - 257, 5);
                bits.push(codes[1].lengths.len() - 1, 5);
                bits.push(sent - 4, 4);
                for &symbol in &LENGTH_ORDER[..sent] {
                    bits.push(usize::from(own_length(symbol)), 3);
                }
                for (symbol, value, width) in fields {
                    own.send(bits, symbol);
                    bits.push(value, width);
                }
                &codes
            };
            for token in &self.tokens {
                if token.length == 0 {
                    codes[0].send(bits, token.distance as usize);
                    continue;
                }
                let (symbol, value, width) = length_symbol(token.length as usize);
                codes[0].send(bits, symbol);
                bits.push(value, width);
                let (symbol, value, width) = distance_symbol(token.distance as usize);
                codes[1].send(bits, symbol);
                bits.push(value, width);
            }
            codes[0].send(bits, END_OF_BLOCK);
        }
        if last {
            bits.align();
        }
        self.next.write(&bits.bytes)?;
        bits.bytes.clear();
        self.tokens.clear();
        self.block = self.at;
        Ok(())
    }
}

// Length of what two slices begin with alike.
fn common(a: &[u8], b: &[u8]) -> usize {
    let words = a.chunks_exact(8).zip(b.chunks_exact(8));
    let start = 8 * words.take_while(|(a, b)| a == b).count();
    let rest = a[start..].iter().zip(&b[start..]);
    start + rest.take_while(|(a, b)| a == b).count()
}

impl Stage for Deflate64<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<()> {
        for piece in data.chunks(PIECE) {
            self.data.extend_from_slice(piece);
            self.advance(false)?;
        }
        Ok(())
    }

    fn finish(mut self: Box<Self>) -> io::Result<()> {
        self.advance(true)?;
        self.send_block(true)?;
        self.next.finish()
    }
}
