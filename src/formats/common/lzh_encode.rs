//! LHA and ARJ compression, and what ARC and ZOO share with it. LHA wire formats
//! follow `docs/lha/methods.md`.

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::io;

pub(crate) fn pack(method: &[u8; 5], plain: &[u8]) -> io::Result<Vec<u8>> {
    let (window, min_len, max_len, probes) = match method {
        b"-lzs-" => (2048, 2, 17, 16),
        b"-lz5-" => (4096, 3, 18, 16),
        b"-lh1-" => (4096, 3, 60, 32),
        b"-lh4-" => (4096, 3, 256, 32),
        b"-lh5-" => (8192, 3, 256, 32),
        b"-lh6-" => (32768, 3, 256, 32),
        b"-lh7-" => (65536, 3, 256, 32),
        b"-ar1-" => (16384, 3, 256, 64),
        b"-ar2-" => (16384, 3, 256, 16),
        b"-ar3-" => (16384, 3, 256, 4),
        b"-ar4-" => (15872, 3, 256, 4),
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "unknown compression method",
            ));
        }
    };
    let tokens = Matches::new(plain, window, min_len, max_len, probes);
    Ok(match method {
        b"-lz5-" => lz5(tokens),
        b"-lzs-" => lzs(tokens),
        b"-lh1-" => lh1(tokens, None).bytes,
        b"-ar4-" => arj4(tokens),
        _ => {
            let distance_width = if window <= 8192 { 4 } else { 5 };
            let ratio = if method[1] == b'a' { 1024 } else { 2048 };
            let output = static_blocks(tokens, distance_width, 16384).bytes;
            if output.len() >= plain.len().div_ceil(ratio) {
                output
            } else {
                // Every block has at least 32 header bits and each token emits at most 256 bytes.
                let limit = 4 * ratio / 256;
                let tokens = Matches::new(plain, window, min_len, max_len, probes);
                static_blocks(tokens, distance_width, limit).bytes
            }
        }
    })
}

/// `-lh5-` data closed by an empty block (`docs/zoo/README.md`, section 3.3).
#[cfg(feature = "dos")]
pub(crate) fn lh5_marked(plain: &[u8]) -> Vec<u8> {
    let encode = |limit| {
        let mut bits = static_blocks(Matches::new(plain, 8192, 3, 256, 32), 4, limit);
        bits.write(0, 16);
        bits.bytes
    };
    let packed = encode(16384);
    if packed.len() >= plain.len().div_ceil(1024) {
        packed
    } else {
        encode(16)
    }
}

/// The `-lh1-` variant of ARC 7 (`docs/arc/README.md`, section 3.8).
#[cfg(feature = "dos")]
pub(crate) fn trimmed(plain: &[u8]) -> Vec<u8> {
    lh1(Matches::new(plain, 4096, 3, 59, 32), Some(256)).bytes
}

/// The matches within `window` of 3 to `max_len` bytes.
#[cfg(feature = "dos")]
pub(crate) fn matches(plain: &[u8], window: usize, max_len: usize) -> impl Iterator<Item = Token> {
    Matches::new(plain, window, 3, max_len, 32)
}

/// Length and bits of the code of each symbol, first bit highest. Symbols that
/// do not occur have length 0. At least two must occur.
#[cfg(feature = "dos")]
pub(crate) fn prefix_code(frequencies: &[usize]) -> Vec<(u8, usize)> {
    let code = Code::from_frequencies(frequencies);
    code.lengths.into_iter().zip(code.words).collect()
}

#[derive(Clone, Copy)]
pub(crate) enum Token {
    Byte(u8),
    Copy { length: usize, distance: usize },
}

impl Token {
    fn symbol(self) -> usize {
        match self {
            Self::Byte(byte) => usize::from(byte),
            Self::Copy { length, .. } => length + 253,
        }
    }
}

struct Matches<'a> {
    data: &'a [u8],
    at: usize,
    heads: Vec<usize>,
    previous: Vec<usize>,
    min_len: usize,
    max_len: usize,
    probes: usize,
}

impl<'a> Matches<'a> {
    fn new(data: &'a [u8], window: usize, min_len: usize, max_len: usize, probes: usize) -> Self {
        let slots = window.min(data.len()).max(1);
        Self {
            data,
            at: 0,
            heads: vec![usize::MAX; slots.next_power_of_two()],
            previous: vec![usize::MAX; slots],
            min_len,
            max_len,
            probes,
        }
    }

    fn bucket(&self, at: usize) -> usize {
        let bytes = &self.data[at..];
        let mut hash = usize::from(bytes[0]) * 251 + usize::from(bytes[1]);
        if self.min_len == 3 {
            hash = hash * 251 + usize::from(bytes[2]);
        }
        (hash ^ (hash >> 8)) & (self.heads.len() - 1)
    }
}

impl Iterator for Matches<'_> {
    type Item = Token;

    fn next(&mut self) -> Option<Token> {
        let at = self.at;
        let &byte = self.data.get(at)?;
        let limit = self.max_len.min(self.data.len() - at);
        let window = self.previous.len();
        let mut token = Token::Byte(byte);
        let mut consumed = 1;
        if limit >= self.min_len {
            let mut candidate = self.heads[self.bucket(at)];
            for _ in 0..self.probes {
                if candidate == usize::MAX || at - candidate > window {
                    break;
                }
                let length = self.data[at..at + limit]
                    .iter()
                    .zip(&self.data[candidate..])
                    .take_while(|(a, b)| a == b)
                    .count();
                if length >= self.min_len && length > consumed {
                    token = Token::Copy {
                        length,
                        distance: at - candidate,
                    };
                    consumed = length;
                    if length == limit {
                        break;
                    }
                }
                candidate = self.previous[candidate % window];
            }
        }
        self.at += consumed;
        for pos in at..self
            .at
            .min(self.data.len().saturating_sub(self.min_len - 1))
        {
            let bucket = self.bucket(pos);
            self.previous[pos % window] = self.heads[bucket];
            self.heads[bucket] = pos;
        }
        Some(token)
    }
}

// Most significant bit first.
#[derive(Default)]
pub(crate) struct Bits {
    pub(crate) bytes: Vec<u8>,
    used: u8,
}

impl Bits {
    #[cfg(feature = "macintosh")]
    pub(crate) const fn is_aligned(&self) -> bool {
        self.used == 0
    }

    pub(crate) fn write(&mut self, value: usize, mut width: u8) {
        while width != 0 {
            if self.used == 0 {
                self.bytes.push(0);
            }
            let take = width.min(8 - self.used);
            width -= take;
            *self.bytes.last_mut().unwrap() |=
                (((value >> width) & ((1 << take) - 1)) << (8 - self.used - take)) as u8;
            self.used = (self.used + take) % 8;
        }
    }
}

fn lzs(tokens: Matches<'_>) -> Vec<u8> {
    let mut bits = Bits::default();
    let mut pos = 2031;
    for token in tokens {
        match token {
            Token::Byte(byte) => {
                bits.write(256 + usize::from(byte), 9);
                pos += 1;
            }
            Token::Copy { length, distance } => {
                bits.write((pos + 2048 - distance) % 2048, 12);
                bits.write(length - 2, 4);
                pos += length;
            }
        }
        pos %= 2048;
    }
    bits.bytes
}

fn lz5(tokens: Matches<'_>) -> Vec<u8> {
    let mut out = Vec::new();
    let mut flag_at = 0;
    let mut pos = 4078;
    for (i, token) in tokens.enumerate() {
        let slot = i % 8;
        if slot == 0 {
            flag_at = out.len();
            out.push(0);
        }
        match token {
            Token::Byte(byte) => {
                out[flag_at] |= 1 << slot;
                out.push(byte);
                pos += 1;
            }
            Token::Copy { length, distance } => {
                let source = (pos + 4096 - distance) % 4096;
                out.push(source as u8);
                out.push(((source >> 4) & 0xf0) as u8 | (length - 3) as u8);
                pos += length;
            }
        }
        pos %= 4096;
    }
    out
}

fn arj4(tokens: Matches<'_>) -> Vec<u8> {
    fn group(bits: &mut Bits, value: usize, first: u8, last: u8) {
        let biased = value + (1 << first);
        let width = biased.ilog2() as u8;
        let ones = width - first;
        bits.write((1 << ones) - 1, ones);
        if width < last {
            bits.write(0, 1);
        }
        bits.write(biased, width);
    }
    let mut bits = Bits::default();
    for token in tokens {
        match token {
            Token::Byte(byte) => bits.write(usize::from(byte), 9),
            Token::Copy { length, distance } => {
                group(&mut bits, length - 2, 0, 7);
                group(&mut bits, distance - 1, 9, 13);
            }
        }
    }
    bits.bytes
}

pub(crate) struct Code {
    pub(crate) lengths: Vec<u8>,
    pub(crate) words: Vec<usize>,
    single: Option<usize>,
}

impl Code {
    pub(crate) fn canonical(lengths: Vec<u8>, single: Option<usize>) -> Self {
        let mut counts = [0; 17];
        for &n in &lengths {
            if n > 0 {
                counts[n as usize] += 1;
            }
        }
        let mut next = [0; 17];
        for n in 1..17 {
            next[n] = (next[n - 1] + counts[n - 1]) << 1;
        }
        let words = lengths
            .iter()
            .map(|&n| {
                let cursor = &mut next[n as usize];
                let value = *cursor;
                *cursor += 1;
                value
            })
            .collect();
        Self {
            lengths,
            words,
            single,
        }
    }

    fn from_frequencies(freq: &[usize]) -> Self {
        Self::with_limit(freq, 16)
    }

    // The longest word has at most `limit` bits, up to 16.
    pub(crate) fn with_limit(freq: &[usize], limit: u8) -> Self {
        let active: Vec<_> = (0..freq.len()).filter(|&i| freq[i] != 0).collect();
        let mut lengths = vec![0; active.last().copied().unwrap_or(0) + 1];
        if active.len() < 2 {
            return Self::canonical(lengths, Some(active.first().copied().unwrap_or(0)));
        }
        let mut pending: BinaryHeap<_> = active.iter().map(|&i| Reverse((freq[i], i))).collect();
        let mut parents = vec![0; freq.len()];
        while pending.len() > 1 {
            let Reverse((fa, a)) = pending.pop().unwrap();
            let Reverse((fb, b)) = pending.pop().unwrap();
            let parent = parents.len();
            parents[a] = parent;
            parents[b] = parent;
            parents.push(0);
            pending.push(Reverse((fa + fb, parent)));
        }
        for &i in &active {
            let mut node = i;
            while parents[node] != 0 {
                lengths[i] += 1;
                node = parents[node];
            }
        }
        if lengths.iter().any(|&n| n > limit) {
            // Flatter frequencies until it fits: in the end all are equal.
            let flatter: Vec<_> = freq.iter().map(|n| n.div_ceil(2)).collect();
            return Self::with_limit(&flatter, limit);
        }
        Self::canonical(lengths, None)
    }

    fn emit(&self, bits: &mut Bits, symbol: usize) {
        bits.write(self.words[symbol], self.lengths[symbol]);
    }

    fn write_lengths(&self, bits: &mut Bits, width: u8, skip_field: bool) {
        if let Some(symbol) = self.single {
            bits.write(0, width);
            bits.write(symbol, width);
            return;
        }
        bits.write(self.lengths.len(), width);
        for (i, &n) in self.lengths.iter().enumerate() {
            bits.write(usize::from(n.min(7)), 3);
            if n >= 7 {
                bits.write((1 << (n - 6)) - 2, n - 6);
            }
            if i == 2 && skip_field {
                bits.write(0, 2);
            }
        }
    }
}

// Table C transmits runs of unused symbols through table T.
fn describe_lengths(lengths: &[u8]) -> Vec<(usize, usize, u8)> {
    let mut fields = Vec::new();
    let mut i = 0;
    while i < lengths.len() {
        if lengths[i] != 0 {
            fields.push((usize::from(lengths[i]) + 2, 0, 0));
            i += 1;
        } else {
            let count = lengths[i..].iter().take_while(|&&n| n == 0).count();
            i += count;
            match count {
                1 | 2 => fields.extend(std::iter::repeat_n((0, 0, 0), count)),
                3..=18 => fields.push((1, count - 3, 4)),
                19 => fields.extend([(0, 0, 0), (1, 15, 4)]),
                _ => fields.push((2, count - 20, 9)),
            }
        }
    }
    fields
}

fn static_blocks(mut tokens: Matches<'_>, distance_width: u8, token_limit: usize) -> Bits {
    let mut bits = Bits::default();
    let mut block = Vec::new();
    loop {
        block.clear();
        block.extend(tokens.by_ref().take(token_limit));
        if block.is_empty() {
            return bits;
        }
        let mut main_freq = [0; 510];
        let mut distance_freq = [0; 17];
        for &token in &block {
            main_freq[token.symbol()] += 1;
            if let Token::Copy { distance, .. } = token {
                distance_freq[(usize::BITS - (distance - 1).leading_zeros()) as usize] += 1;
            }
        }
        let main = Code::from_frequencies(&main_freq);
        let distances = Code::from_frequencies(&distance_freq);
        bits.write(block.len(), 16);
        if let Some(symbol) = main.single {
            bits.write(0, 10);
            bits.write(0, 9);
            bits.write(symbol, 9);
        } else {
            let fields = describe_lengths(&main.lengths);
            let mut freq = [0; 19];
            for &(symbol, ..) in &fields {
                freq[symbol] += 1;
            }
            let table = Code::from_frequencies(&freq);
            table.write_lengths(&mut bits, 5, true);
            bits.write(main.lengths.len(), 9);
            for (symbol, extra, width) in fields {
                table.emit(&mut bits, symbol);
                bits.write(extra, width);
            }
        }
        distances.write_lengths(&mut bits, distance_width, false);
        for &token in &block {
            main.emit(&mut bits, token.symbol());
            if let Token::Copy { distance, .. } = token {
                let offset = distance - 1;
                let class = (usize::BITS - offset.leading_zeros()) as u8;
                distances.emit(&mut bits, class as usize);
                bits.write(offset, class.saturating_sub(1));
            }
        }
    }
}

const SYMBOLS: usize = 314;
const ROOT: usize = 2 * SYMBOLS - 2;

#[derive(Clone, Copy)]
enum Branch {
    Leaf(usize),
    Pair(usize),
}

#[derive(Clone, Copy)]
struct Node {
    weight: u16,
    branch: Branch,
}

struct Adaptive {
    nodes: Vec<Node>,
    parents: [usize; ROOT + 1],
    leaves: [usize; SYMBOLS],
}

impl Adaptive {
    fn new() -> Self {
        let mut nodes: Vec<_> = (0..SYMBOLS)
            .map(|s| Node {
                weight: 1,
                branch: Branch::Leaf(s),
            })
            .collect();
        for child in (0..ROOT).step_by(2) {
            nodes.push(Node {
                weight: nodes[child].weight + nodes[child + 1].weight,
                branch: Branch::Pair(child),
            });
        }
        let mut tree = Self {
            nodes,
            parents: [0; ROOT + 1],
            leaves: [0; SYMBOLS],
        };
        tree.index_all();
        tree
    }

    fn index(&mut self, pos: usize) {
        match self.nodes[pos].branch {
            Branch::Leaf(s) => self.leaves[s] = pos,
            Branch::Pair(first) => {
                self.parents[first] = pos;
                self.parents[first + 1] = pos;
            }
        }
    }

    fn index_all(&mut self) {
        for i in 0..self.nodes.len() {
            self.index(i);
        }
    }

    fn rebuild(&mut self) {
        self.nodes
            .retain(|node| matches!(node.branch, Branch::Leaf(_)));
        for node in &mut self.nodes {
            node.weight = node.weight.div_ceil(2);
        }
        for child in (0..ROOT).step_by(2) {
            let weight = self.nodes[child].weight + self.nodes[child + 1].weight;
            let pos = self.nodes.partition_point(|node| node.weight <= weight);
            self.nodes.insert(
                pos,
                Node {
                    weight,
                    branch: Branch::Pair(child),
                },
            );
        }
        self.index_all();
    }

    fn write_symbol(&mut self, bits: &mut Bits, symbol: usize) {
        let mut pos = self.leaves[symbol];
        let mut path = 0;
        let mut width = 0;
        while pos != ROOT {
            path |= (pos & 1) << width;
            width += 1;
            pos = self.parents[pos];
        }
        bits.write(path, width);
        if self.nodes[ROOT].weight >= 32768 {
            self.rebuild();
        }
        pos = self.leaves[symbol];
        loop {
            let weight = self.nodes[pos].weight;
            if pos < ROOT && self.nodes[pos + 1].weight == weight {
                let last = pos + self.nodes[pos + 1..].partition_point(|n| n.weight == weight);
                self.nodes.swap(pos, last);
                self.index(pos);
                self.index(last);
                pos = last;
            }
            self.nodes[pos].weight += 1;
            if pos == ROOT {
                break;
            }
            pos = self.parents[pos];
        }
    }
}

// With an `end` symbol, lengths start behind it.
fn lh1(tokens: Matches<'_>, end: Option<usize>) -> Bits {
    let mut tree = Adaptive::new();
    let mut bits = Bits::default();
    let distance_lengths = [(3, 1), (4, 3), (5, 8), (6, 12), (7, 24), (8, 16)]
        .into_iter()
        .flat_map(|(length, count)| std::iter::repeat_n(length, count))
        .collect();
    let distances = Code::canonical(distance_lengths, None);
    for token in tokens {
        let shift = usize::from(end.is_some() && matches!(token, Token::Copy { .. }));
        tree.write_symbol(&mut bits, token.symbol() + shift);
        if let Token::Copy { distance, .. } = token {
            let offset = distance - 1;
            distances.emit(&mut bits, offset / 64);
            bits.write(offset, 6);
        }
    }
    if let Some(end) = end {
        tree.write_symbol(&mut bits, end);
    }
    bits
}
