//! Order-two PPMd member encoding from `docs/rar/rar29-ppmd.md`.

use super::MatchFinder;

const ROOT: usize = 0;
const ORDER: usize = 2;
const BLOCK_SIZE: usize = 32 * 1024;

struct Range<'a> {
    low: u32,
    range: u32,
    out: &'a mut Vec<u8>,
}

impl Range<'_> {
    fn narrow(&mut self, low: u32, width: u32, scale: u32) {
        self.range /= scale;
        self.low = self.low.wrapping_add(self.range * low);
        self.range *= width;
        loop {
            if self.low ^ self.low.wrapping_add(self.range) >= 0x100_0000 {
                if self.range >= 32768 {
                    break;
                }
                self.range = self.low.wrapping_neg() & 32767;
            }
            self.out.push((self.low >> 24) as u8);
            self.range <<= 8;
            self.low <<= 8;
        }
    }
    fn finish(self) {
        self.out.extend(self.low.to_be_bytes());
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Successor {
    None,
    Text(usize),
    Context(usize),
}

#[derive(Clone, Copy)]
struct State {
    symbol: u8,
    freq: u32,
    next: Successor,
}

struct Context {
    suffix: usize,
    states: Vec<State>,
    total: u32,
}

impl Context {
    fn index(&self, symbol: u8) -> usize {
        self.states.iter().position(|s| s.symbol == symbol).unwrap()
    }

    fn rescale(&mut self, index: usize, deficit: usize) {
        self.states[index].freq += 4;
        let mass: u32 = self.states.iter().map(|s| s.freq).sum();
        let mut escape = self.total + 4 - mass;
        for state in &mut self.states {
            state.freq = (state.freq + u32::from(deficit != 0)) / 2;
        }
        self.states.sort_by_key(|s| std::cmp::Reverse(s.freq));
        let active = self.states.partition_point(|s| s.freq != 0);
        escape += (self.states.len() - active) as u32;
        self.states.truncate(active);
        if active == 1 {
            loop {
                self.states[0].freq = self.states[0].freq.div_ceil(2);
                escape >>= 1;
                if escape <= 1 {
                    break;
                }
            }
        } else {
            self.total = self.states.iter().map(|s| s.freq).sum::<u32>() + escape.div_ceil(2);
        }
    }
}

#[derive(Clone, Copy)]
struct Estimate {
    sum: u16,
    shift: u8,
    count: u8,
}

impl Estimate {
    fn take(&mut self) -> u32 {
        let mass = self.sum >> self.shift;
        self.sum -= mass;
        u32::from(mass.max(1))
    }
    fn hit(&mut self) {
        if self.shift < 7 {
            self.count -= 1;
            if self.count == 0 {
                self.sum = self.sum.wrapping_mul(2);
                self.count = 3 << self.shift;
                self.shift += 1;
            }
        }
    }
}

struct Model {
    contexts: Vec<Context>,
    current: usize,
    text: Vec<u8>,
    deficit: usize,
    run: i32,
    success: bool,
    previous: u8,
    escape_seed: u32,
    binary: Vec<[u32; 64]>,
    estimates: [[Estimate; 16]; 25],
}

impl Model {
    fn new() -> Self {
        let root = Context {
            suffix: ROOT,
            total: 257,
            states: (0..=255)
                .map(|symbol| State {
                    symbol,
                    freq: 1,
                    next: Successor::None,
                })
                .collect(),
        };
        let binary = (0..128)
            .map(|row| {
                std::array::from_fn(|col| {
                    let base = [15581, 7999, 22975, 18675, 25761, 23228, 26162, 24657][col % 8];
                    16384 - base / (row + 2)
                })
            })
            .collect();
        Self {
            contexts: vec![root],
            current: ROOT,
            text: Vec::new(),
            deficit: ORDER,
            run: -(ORDER as i32) - 1,
            success: false,
            previous: 0,
            escape_seed: 0,
            binary,
            estimates: std::array::from_fn(|r| {
                [Estimate {
                    sum: (r as u16 * 5 + 10) * 8,
                    shift: 3,
                    count: 4,
                }; 16]
            }),
        }
    }

    fn binary_step(&mut self, range: &mut Range, symbol: u8) -> bool {
        let ctx = &self.contexts[self.current];
        let state = ctx.states[0];
        let suffix_size = self.contexts[ctx.suffix].states.len();
        let column = usize::from(self.success)
            + match suffix_size {
                1 => 0,
                2 => 2,
                3..=11 => 4,
                _ => 6,
            }
            + 8 * usize::from(self.previous >= 64)
            + 16 * usize::from(state.symbol >= 64)
            + 32 * usize::from(self.run < 0);
        let p = &mut self.binary[state.freq as usize - 1][column];
        self.success = state.symbol == symbol;
        let decay = (*p + 32) >> 7;
        if self.success {
            range.narrow(0, *p, 16384);
            *p += 128 - decay;
            self.run += 1;
            self.contexts[self.current].states[0].freq = (state.freq + 1).min(128);
        } else {
            range.narrow(*p, 16384 - *p, 16384);
            *p -= decay;
            self.escape_seed =
                [25, 14, 9, 7, 5, 5, 4, 4, 4, 3, 3, 3, 2, 2, 2, 2][(*p >> 10) as usize];
        }
        self.success
    }

    fn full_step(&mut self, range: &mut Range, symbol: u8) -> Option<usize> {
        let ctx = &mut self.contexts[self.current];
        let mut low = 0;
        self.success = false;
        for i in 0..ctx.states.len() {
            let state = ctx.states[i];
            if state.symbol == symbol {
                range.narrow(low, state.freq, ctx.total);
                self.success = i == 0 && 2 * state.freq > ctx.total;
                self.run += i32::from(self.success);
                ctx.total += 4;
                ctx.states[i].freq += 4;
                let mut i = i;
                if i != 0 && ctx.states[i].freq > ctx.states[i - 1].freq {
                    ctx.states.swap(i, i - 1);
                    i -= 1;
                }
                if ctx.states[i].freq > 124 {
                    ctx.rescale(i, self.deficit);
                    i = 0;
                }
                return Some(i);
            }
            low += state.freq;
        }
        range.narrow(low, ctx.total - low, ctx.total);
        None
    }

    fn estimator(&self, id: usize, masked: usize) -> Option<(usize, usize)> {
        let ctx = &self.contexts[id];
        let n = ctx.states.len();
        if n == 256 {
            return None;
        }
        let unmasked = n - masked;
        const MAX: [usize; 25] = [
            1, 2, 3, 4, 6, 9, 13, 18, 24, 31, 39, 48, 58, 69, 81, 94, 108, 123, 139, 156, 174, 193,
            213, 234, 256,
        ];
        let row = MAX.partition_point(|&x| x < unmasked);
        let col = usize::from(unmasked < self.contexts[ctx.suffix].states.len() - n)
            + usize::from(ctx.total < 11 * n as u32) * 2
            + usize::from(masked > unmasked) * 4
            + usize::from(self.previous >= 64) * 8;
        Some((row, col))
    }

    fn masked_step(
        &mut self,
        range: &mut Range,
        id: usize,
        mask: &[bool; 256],
        count: usize,
        symbol: u8,
    ) -> Option<usize> {
        let estimator = self
            .estimator(id, count)
            .map(|(r, c)| &mut self.estimates[r][c]);
        let ctx = &mut self.contexts[id];
        let mut hit = None;
        let mut mass = 0;
        for (i, state) in ctx.states.iter().enumerate() {
            if !mask[state.symbol as usize] {
                if state.symbol == symbol {
                    hit = Some((i, mass));
                }
                mass += state.freq;
            }
        }
        let mut estimator = estimator;
        let escape = estimator.as_deref_mut().map_or(1, Estimate::take);
        let scale = mass + escape;
        if let Some((mut i, low)) = hit {
            range.narrow(low, ctx.states[i].freq, scale);
            if let Some(estimator) = estimator {
                estimator.hit();
            }
            self.run = -(ORDER as i32) - 1;
            ctx.states[i].freq += 4;
            ctx.total += 4;
            if ctx.states[i].freq > 124 {
                ctx.rescale(i, self.deficit);
                i = 0;
            }
            Some(i)
        } else {
            range.narrow(mass, escape, scale);
            if let Some(estimator) = estimator {
                estimator.sum = estimator.sum.wrapping_add(scale as u16);
            }
            None
        }
    }

    fn send(&mut self, range: &mut Range, symbol: u8) {
        let mut id = self.current;
        let hit = if self.contexts[id].states.len() == 1 {
            self.binary_step(range, symbol).then_some(0)
        } else {
            self.full_step(range, symbol)
        };
        let index = if let Some(index) = hit {
            index
        } else {
            let mut mask = [false; 256];
            loop {
                let count = self.contexts[id].states.len();
                for state in &self.contexts[id].states {
                    mask[state.symbol as usize] = true;
                }
                loop {
                    self.deficit += 1;
                    id = self.contexts[id].suffix;
                    if self.contexts[id].states.len() > count {
                        break;
                    }
                }
                if let Some(i) = self.masked_step(range, id, &mask, count, symbol) {
                    break i;
                }
            }
        };
        self.update(id, index);
        self.previous = symbol;
    }

    fn credit_suffix(&mut self, found: usize, state: State) {
        if found == ROOT || state.freq >= 31 {
            return;
        }
        let suffix = self.contexts[found].suffix;
        let ctx = &mut self.contexts[suffix];
        if ctx.states.len() == 1 {
            if ctx.states[0].freq < 32 {
                ctx.states[0].freq += 1;
            }
        } else {
            let mut i = ctx.index(state.symbol);
            if i != 0 && ctx.states[i].freq >= ctx.states[i - 1].freq {
                ctx.states.swap(i, i - 1);
                i -= 1;
            }
            if ctx.states[i].freq < 115 {
                ctx.states[i].freq += 2;
                ctx.total += 2;
            }
        }
    }

    fn successors(&mut self, found: usize, index: usize, text: usize, include: bool) -> usize {
        let symbol = self.contexts[found].states[index].symbol;
        let mut id = found;
        let mut links = Vec::with_capacity(ORDER);
        if include {
            links.push((id, index));
        }
        while id != ROOT {
            id = self.contexts[id].suffix;
            let i = self.contexts[id].index(symbol);
            match self.contexts[id].states[i].next {
                Successor::Text(t) if t == text => links.push((id, i)),
                Successor::Context(target) => {
                    id = target;
                    break;
                }
                _ => unreachable!("PPMd suffix successor"),
            }
        }
        if links.is_empty() {
            return id;
        }
        let byte = self.text[text];
        let base = &self.contexts[id];
        let freq = if base.states.len() == 1 {
            base.states[0].freq
        } else {
            let a = base.states[base.index(byte)].freq - 1;
            let b = base.total - base.states.len() as u32 - a;
            if 2 * a <= b {
                1 + u32::from(5 * a > b)
            } else {
                1 + (2 * a + 3 * b - 1) / (2 * b)
            }
        };
        for (parent, i) in links.into_iter().rev() {
            let target = self.contexts.len();
            self.contexts.push(Context {
                suffix: id,
                total: 0,
                states: vec![State {
                    symbol: byte,
                    freq,
                    next: Successor::Text(text + 1),
                }],
            });
            self.contexts[parent].states[i].next = Successor::Context(target);
            id = target;
        }
        id
    }

    fn update(&mut self, found: usize, index: usize) {
        let state = self.contexts[found].states[index];
        if self.deficit == 0 {
            if let Successor::Context(next) = state.next {
                self.current = next;
                return;
            }
        }
        self.credit_suffix(found, state);
        if self.deficit == 0 {
            let Successor::Text(t) = state.next else {
                unreachable!("PPMd text successor")
            };
            let next = self.successors(found, index, t, false);
            self.contexts[found].states[index].next = Successor::Context(next);
            self.current = next;
            return;
        }
        self.text.push(state.symbol);
        let mut successor = Successor::Text(self.text.len());
        let next = if state.next == Successor::None {
            self.contexts[found].states[index].next = successor;
            found
        } else {
            let next = match state.next {
                Successor::Context(target) => target,
                Successor::Text(t) => self.successors(found, index, t, true),
                Successor::None => unreachable!(),
            };
            self.deficit -= 1;
            if self.deficit == 0 {
                successor = Successor::Context(next);
                if self.current != found {
                    self.text.pop();
                }
            }
            next
        };
        let found_size = self.contexts[found].states.len();
        let found_escape =
            self.contexts[found].total as i32 - found_size as i32 - (state.freq as i32 - 1);
        let mut id = self.current;
        while id != found {
            let ctx = &mut self.contexts[id];
            let n = ctx.states.len();
            if n == 1 {
                ctx.states[0].freq = if ctx.states[0].freq < 30 {
                    2 * ctx.states[0].freq
                } else {
                    120
                };
                ctx.total = ctx.states[0].freq + self.escape_seed + u32::from(found_size > 3);
            } else {
                if 4 * n <= found_size && ctx.total <= 8 * n as u32 {
                    ctx.total += 2;
                }
                ctx.total += u32::from(2 * n < found_size);
            }
            let cf = 2 * state.freq as i32 * (ctx.total as i32 + 6);
            let sf = found_escape + ctx.total as i32;
            let freq = if cf <= sf {
                1
            } else if cf < 4 * sf {
                2
            } else if cf < 6 * sf {
                3
            } else if cf < 9 * sf {
                4
            } else if cf < 12 * sf {
                5
            } else if cf < 15 * sf {
                6
            } else {
                7
            };
            ctx.total += freq.max(3);
            ctx.states.push(State {
                symbol: state.symbol,
                freq,
                next: successor,
            });
            id = ctx.suffix;
        }
        self.current = next;
    }
}

pub(crate) fn pack_ppmd(input: &[u8]) -> Vec<u8> {
    let mut output = Vec::new();
    let mut remaining = input;
    loop {
        let (block, tail) = remaining.split_at(remaining.len().min(BLOCK_SIZE));
        let mut histogram = [0usize; 256];
        for &b in block {
            histogram[b as usize] += 1;
        }
        let escape = (0..=255u8).min_by_key(|&b| histogram[b as usize]).unwrap();
        // Order two, fresh 16 MiB model per block. Bounded blocks stay well below its arena limit.
        output.extend([0xe1, 15, escape]);
        let mut model = Model::new();
        let mut range = Range {
            low: 0,
            range: u32::MAX,
            out: &mut output,
        };
        let mut finder = MatchFinder::new(block);
        let mut pos = 0;
        while pos < block.len() {
            let (length, distance) = finder.find(pos, 250, 32768);
            if distance == 1 && length >= 8 {
                let n = length.min(259);
                for symbol in [escape, 5, (n - 4) as u8] {
                    model.send(&mut range, symbol);
                }
                pos += n;
            } else if distance >= 2 && length >= 32 {
                let d = distance - 2;
                for symbol in [
                    escape,
                    4,
                    (d >> 16) as u8,
                    (d >> 8) as u8,
                    d as u8,
                    (length - 32) as u8,
                ] {
                    model.send(&mut range, symbol);
                }
                pos += length;
            } else {
                let b = block[pos];
                model.send(&mut range, b);
                if b == escape {
                    model.send(&mut range, 1);
                }
                pos += 1;
            }
        }
        model.send(&mut range, escape);
        model.send(&mut range, if tail.is_empty() { 2 } else { 0 });
        range.finish();
        if tail.is_empty() {
            return output;
        }
        remaining = tail;
    }
}
