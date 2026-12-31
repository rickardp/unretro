//! Fork encoders for StuffIt Huffman, LZ-Huffman and Arsenic.

use crate::formats::common::crc32::crc32;
use crate::formats::macintosh::encode_matches::{Item, lz_items};
use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::io::{self, Write};

pub(crate) fn pack(method: u8, plain: &[u8]) -> io::Result<Vec<u8>> {
    if u32::try_from(plain.len()).is_err() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "fork exceeds 4 GiB",
        ));
    }
    match method {
        3 if plain.is_empty() => Ok(Vec::new()),
        3 => {
            let mut packed = Vec::new();
            static_huffman(&|out| out.write_all(plain), &mut packed)?;
            Ok(packed)
        }
        13 if plain.is_empty() => Ok(Vec::new()),
        13 => Ok(lz_huffman(plain)),
        15 => Ok(arsenic(plain)),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "unknown fork encoder",
        )),
    }
}

#[derive(Default)]
struct Bits<const MSB: bool> {
    bytes: Vec<u8>,
    used: u8,
}

impl<const MSB: bool> Bits<MSB> {
    // Hand over the bytes that are complete.
    fn drain(&mut self, out: &mut dyn Write) -> io::Result<()> {
        let open = if self.used == 0 {
            None
        } else {
            self.bytes.pop()
        };
        out.write_all(&self.bytes)?;
        self.bytes.clear();
        self.bytes.extend(open);
        Ok(())
    }

    fn bit(&mut self, bit: u8) {
        if self.used == 0 {
            self.bytes.push(0);
        }
        let shift = if MSB { 7 - self.used } else { self.used };
        *self.bytes.last_mut().unwrap() |= (bit & 1) << shift;
        self.used = (self.used + 1) & 7;
    }

    fn prefix(&mut self, value: u64, width: u8) {
        for shift in (0..width).rev() {
            self.bit((value >> shift) as u8);
        }
    }
}

impl Bits<false> {
    fn number(&mut self, value: usize, width: u8) {
        for shift in 0..width {
            self.bit((value >> shift) as u8);
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Code {
    value: u64,
    width: u8,
}

impl Code {
    fn write<const MSB: bool>(self, out: &mut Bits<MSB>) {
        out.prefix(self.value, self.width);
    }
}

#[derive(Clone, Copy)]
enum Node {
    Leaf(usize),
    Branch(usize, usize),
}

fn huffman_tree(counts: &[u64]) -> Vec<Node> {
    let mut nodes = Vec::new();
    let mut heap = BinaryHeap::new();
    for (symbol, &count) in counts.iter().enumerate().filter(|&(_, n)| *n != 0) {
        heap.push(Reverse((count, nodes.len())));
        nodes.push(Node::Leaf(symbol));
    }
    while heap.len() > 1 {
        let Reverse((wa, a)) = heap.pop().unwrap();
        let Reverse((wb, b)) = heap.pop().unwrap();
        heap.push(Reverse((wa + wb, nodes.len())));
        nodes.push(Node::Branch(a, b));
    }
    nodes
}

fn visit_tree(nodes: &[Node], index: usize, path: Code, visit: &mut impl FnMut(Node, Code)) {
    let node = nodes[index];
    visit(node, path);
    if let Node::Branch(a, b) = node {
        for (bit, child) in [a, b].into_iter().enumerate() {
            let next = Code {
                value: path.value * 2 + bit as u64,
                width: path.width + 1,
            };
            visit_tree(nodes, child, next, visit);
        }
    }
}

struct Counts([u64; 256]);

impl Write for Counts {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        for &byte in bytes {
            self.0[usize::from(byte)] += 1;
        }
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct HuffmanWriter<'a> {
    codes: [Code; 256],
    bits: Bits<true>,
    out: &'a mut dyn Write,
}

impl Write for HuffmanWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let step = &bytes[..bytes.len().min(16 * 1024)];
        for &byte in step {
            self.codes[usize::from(byte)].write(&mut self.bits);
        }
        self.bits.drain(self.out)?;
        Ok(step.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// One tree and the codes of what `plain` writes, the same data each time it is
/// called, and not nothing.
pub(crate) fn static_huffman(
    plain: &dyn Fn(&mut dyn Write) -> io::Result<()>,
    out: &mut dyn Write,
) -> io::Result<()> {
    let mut counts = Counts([0; 256]);
    plain(&mut counts)?;
    let nodes = huffman_tree(&counts.0);
    let mut codes = [Code::default(); 256];
    let mut bits = Bits::<true>::default();
    visit_tree(
        &nodes,
        nodes.len() - 1,
        Code::default(),
        &mut |node, path| match node {
            Node::Leaf(symbol) => {
                codes[symbol] = path;
                bits.bit(1);
                bits.prefix(symbol as u64, 8);
            }
            Node::Branch(_, _) => bits.bit(0),
        },
    );
    let mut writer = HuffmanWriter { codes, bits, out };
    plain(&mut writer)?;
    writer.out.write_all(&writer.bits.bytes)
}

// The header transmits canonical lengths using these fixed, noncanonical meta codes.
const LENGTH_CODES: [(u16, u8); 32] = [
    (0b00100, 5),
    (0b00011011101, 11),
    (0b00011010, 8),
    (0b00000010, 8),
    (0b00000011, 8),
    (0b00000000, 8),
    (0b0001111, 7),
    (0b110101, 6),
    (0b00101, 5),
    (0b00110, 5),
    (0b00111, 5),
    (0b11011, 5),
    (0b110100, 6),
    (0b00001, 5),
    (0b000001, 6),
    (0b0001110, 7),
    (0b0001100, 7),
    (0b000110110, 9),
    (0b000110111101, 12),
    (0b0000000110, 10),
    (0b00000001011, 11),
    (0b00000001110, 11),
    (0b000000011111, 12),
    (0b000000011110, 12),
    (0b00000001001, 11),
    (0b00000001000, 11),
    (0b00000001010, 11),
    (0b000110111100, 12),
    (0b000110111111, 12),
    (0b000110111110, 12),
    (0b000110111001, 12),
    (0b000110111000, 12),
];

fn canonical_codes(counts: &mut [u64]) -> Vec<Code> {
    // Supply a complete code even if zero or one symbols were used.
    let missing = 2usize.saturating_sub(counts.iter().filter(|&&n| n != 0).count());
    for count in counts.iter_mut().filter(|n| **n == 0).take(missing) {
        *count = 1;
    }
    let mut codes = vec![Code::default(); counts.len()];
    loop {
        let nodes = huffman_tree(counts);
        visit_tree(
            &nodes,
            nodes.len() - 1,
            Code::default(),
            &mut |node, path| {
                if let Node::Leaf(symbol) = node {
                    codes[symbol].width = path.width;
                }
            },
        );
        if codes.iter().all(|code| code.width <= 31) {
            break;
        }
        for count in counts.iter_mut() {
            *count = count.div_ceil(2);
        }
    }
    let mut next = 0;
    for width in 1..=31 {
        for code in codes.iter_mut().filter(|code| code.width == width) {
            code.value = next;
            next += 1;
        }
        next *= 2;
    }
    codes
}

fn describe_codes(out: &mut Bits<false>, codes: &[Code]) {
    let mut i = 0;
    while i < codes.len() {
        let width = codes[i].width;
        let (prefix, bits) = LENGTH_CODES[usize::from(width)];
        out.prefix(u64::from(prefix), bits);
        i += 1;
        let mut repeats = codes[i..]
            .iter()
            .take_while(|code| code.width == width)
            .count();
        i += repeats;
        while repeats != 0 {
            let (prefix, width, extra, minimum, maximum) = match repeats {
                1..=2 => (0b111, 3, 1, 1, 2),
                3..=10 => (0b1100, 4, 3, 3, 10),
                _ => (0b00010, 5, 6, 11, 74),
            };
            let count = repeats.min(maximum);
            out.prefix(prefix, width);
            out.number(count - minimum, extra);
            repeats -= count;
        }
    }
}

impl Item {
    fn symbol(self) -> usize {
        match self {
            Self::Literal(byte) => usize::from(byte),
            Self::Match { length, .. } => match length {
                3..=64 => 253 + length,
                65..=1088 => 318,
                _ => 319,
            },
        }
    }
}

fn distance_symbol(distance: usize) -> usize {
    (usize::BITS - (distance - 1).leading_zeros()) as usize
}

fn lz_huffman(plain: &[u8]) -> Vec<u8> {
    let mut items = [0; 321];
    let mut distances = [0; 17];
    items[320] = 1;
    lz_items(plain, 65536, 65 + 32767, |item| {
        items[item.symbol()] += 1;
        if let Item::Match { distance, .. } = item {
            distances[distance_symbol(distance)] += 1;
        }
    });
    let distance_count = distances
        .iter()
        .rposition(|&n| n != 0)
        .map_or(10, |i| (i + 1).max(10));
    let codes = canonical_codes(&mut items);
    let distance_codes = canonical_codes(&mut distances[..distance_count]);
    let mut out = Bits::<false>::default();
    out.number(8 + distance_count - 10, 8);
    describe_codes(&mut out, &codes);
    describe_codes(&mut out, &distance_codes);
    lz_items(plain, 65536, 65 + 32767, |item| {
        let symbol = item.symbol();
        codes[symbol].write(&mut out);
        if let Item::Match { length, distance } = item {
            if symbol >= 318 {
                out.number(length - 65, if symbol == 318 { 10 } else { 15 });
            }
            let d = distance_symbol(distance);
            distance_codes[d].write(&mut out);
            if d >= 2 {
                out.number(distance - 1 - (1 << (d - 1)), (d - 1) as u8);
            }
        }
    });
    codes[320].write(&mut out);
    out.bytes
}

struct Model {
    counts: Vec<u32>,
    total: u32,
    increment: u32,
    limit: u32,
}

impl Model {
    fn new(size: usize, increment: u32, limit: u32) -> Self {
        Self {
            counts: vec![increment; size],
            total: size as u32 * increment,
            increment,
            limit,
        }
    }

    fn update(&mut self, symbol: usize) {
        self.counts[symbol] += self.increment;
        self.total += self.increment;
        if self.total > self.limit {
            self.total = 0;
            for count in &mut self.counts {
                *count = count.div_ceil(2);
                self.total += *count;
            }
        }
    }
}

struct Arithmetic {
    low: u64,
    range: u32,
    pending: u8,
    bytes: Vec<u8>,
}

impl Arithmetic {
    fn new() -> Self {
        Self {
            low: 0,
            range: 1 << 25,
            pending: 0,
            bytes: Vec::new(),
        }
    }

    fn carry(&mut self) {
        // The first bit of the complete 26-bit initial interval is always zero.
        for byte in self.bytes.iter_mut().rev() {
            let (sum, carry) = byte.overflowing_add(1);
            *byte = sum;
            if !carry {
                return;
            }
        }
        unreachable!("Arsenic interval overflow");
    }

    fn symbol(&mut self, model: &mut Model, symbol: usize) {
        let unit = self.range / model.total;
        let below = unit * model.counts[..symbol].iter().sum::<u32>();
        self.low += u64::from(below);
        self.range = if symbol + 1 == model.counts.len() {
            self.range - below
        } else {
            unit * model.counts[symbol]
        };
        while self.range <= 1 << 24 {
            self.range *= 2;
            self.low *= 2;
            self.pending += 1;
            if self.pending == 8 {
                let byte = self.low >> 26;
                if byte >= 256 {
                    self.carry();
                }
                self.bytes.push(byte as u8);
                self.low &= (1 << 26) - 1;
                self.pending = 0;
            }
        }
        model.update(symbol);
    }

    fn number(&mut self, primary: &mut Model, value: u32, width: u8) {
        for shift in 0..width {
            self.symbol(primary, ((value >> shift) & 1) as usize);
        }
    }

    fn finish(mut self) -> Vec<u8> {
        // Pick the lowest point of the final interval and supply every lookahead bit.
        let width = 26 + self.pending;
        if self.low >> width != 0 {
            self.carry();
        }
        let mut tail = Bits::<true> {
            bytes: self.bytes,
            used: 0,
        };
        tail.prefix(self.low, width);
        tail.bytes
    }
}

const BLOCK_BITS: u8 = 19;
const BLOCK_CAPACITY: usize = 1 << BLOCK_BITS;

fn run_block(plain: &[u8], block: &mut Vec<u8>) -> usize {
    block.clear();
    let mut pos = 0;
    // Keep all four literal bytes and their count in the same block.
    while pos < plain.len() && BLOCK_CAPACITY - block.len() >= 5 {
        let byte = plain[pos];
        let mut length = 1;
        while length < 259 && length < plain.len() - pos && plain[pos + length] == byte {
            length += 1;
        }
        block.extend_from_slice(&plain[pos..pos + length.min(4)]);
        if length >= 4 {
            block.push((length - 4) as u8);
        }
        pos += length;
    }
    pos
}

// Sort cyclic rotations by doubling the length of their known prefix each pass.
pub(in crate::formats::macintosh) fn sorted_rotations(block: &[u8]) -> Vec<usize> {
    let n = block.len();
    let mut order: Vec<_> = (0..n).collect();
    order.sort_unstable_by_key(|&i| block[i]);
    let mut ranks = vec![0usize; n];
    let mut classes = 1;
    for pair in order.windows(2) {
        classes += usize::from(block[pair[0]] != block[pair[1]]);
        ranks[pair[1]] = classes - 1;
    }
    let mut scratch = vec![0; n];
    let mut next_ranks = vec![0; n];
    let mut offsets = Vec::new();
    let mut width = 1;
    while classes < n && width < n {
        offsets.clear();
        offsets.resize(classes, 0);
        for &rank in &ranks {
            offsets[rank] += 1;
        }
        let mut offset = 0;
        for count in &mut offsets {
            let next = offset + *count;
            *count = offset;
            offset = next;
        }
        // Shifting the old order back by width sorts by the second half.
        for &second in &order {
            let first = if second < width {
                n - width + second
            } else {
                second - width
            };
            let slot = &mut offsets[ranks[first]];
            scratch[*slot] = first;
            *slot += 1;
        }
        std::mem::swap(&mut scratch, &mut order);
        let halves = |i: usize| {
            let tail = i + width;
            (ranks[i], ranks[if tail < n { tail } else { tail - n }])
        };
        classes = 1;
        next_ranks[order[0]] = 0;
        for pair in order.windows(2) {
            classes += usize::from(halves(pair[0]) != halves(pair[1]));
            next_ranks[pair[1]] = classes - 1;
        }
        std::mem::swap(&mut ranks, &mut next_ranks);
        width *= 2;
    }
    order
}

fn zero_run(out: &mut Arithmetic, classes: &mut Model, mut run: usize) {
    while run != 0 {
        run -= 1;
        out.symbol(classes, run & 1);
        run /= 2;
    }
}

fn arsenic_block(out: &mut Arithmetic, primary: &mut Model, block: &[u8]) {
    let rotations = sorted_rotations(block);
    let origin = rotations.iter().position(|&i| i == 0).unwrap();
    out.number(primary, 0, 2); // Another block; randomisation disabled.
    out.number(primary, origin as u32, BLOCK_BITS);
    let mut list: [u8; 256] = std::array::from_fn(|i| i as u8);
    let mut classes = Model::new(11, 8, 1024);
    let mut ranks: [_; 7] =
        std::array::from_fn(|i| Model::new(2 << i, [8, 4, 4, 4, 2, 2, 1][i], 1024));
    let mut run = 0;
    for start in rotations {
        let byte = block[if start == 0 {
            block.len() - 1
        } else {
            start - 1
        }];
        if byte == list[0] {
            run += 1;
            continue;
        }
        zero_run(out, &mut classes, run);
        run = 0;
        let rank = list.iter().position(|&v| v == byte).unwrap();
        let group = rank.ilog2() as usize;
        out.symbol(&mut classes, group + 2);
        if group != 0 {
            out.symbol(&mut ranks[group - 1], rank - (1 << group));
        }
        list.copy_within(..rank, 1);
        list[0] = byte;
    }
    zero_run(out, &mut classes, run);
    out.symbol(&mut classes, 10);
}

fn arsenic(plain: &[u8]) -> Vec<u8> {
    let mut out = Arithmetic::new();
    let mut primary = Model::new(2, 1, 256);
    out.number(&mut primary, 0x41, 8);
    out.number(&mut primary, 0x73, 8);
    out.number(&mut primary, u32::from(BLOCK_BITS - 9), 4);
    let mut block = Vec::with_capacity(plain.len().min(BLOCK_CAPACITY));
    let mut remaining = plain;
    while !remaining.is_empty() {
        let consumed = run_block(remaining, &mut block);
        arsenic_block(&mut out, &mut primary, &block);
        remaining = &remaining[consumed..];
    }
    out.number(&mut primary, 1, 1);
    out.number(&mut primary, crc32(plain), 32);
    out.finish()
}
