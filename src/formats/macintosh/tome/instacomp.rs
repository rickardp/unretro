// InstaCompOne fork data: raw and LZ segments with fixed codes.
// See `docs/tome/README.md`, sections 7 and 8.

use crate::compat::Vec;
use crate::limits::prealloc_hint;

use super::{Decoded, Reason};

const SEGMENT: usize = 65536;
const MARKER: usize = 4;
// Above the longest copy, so that a segment's buffer is reserved at once.
const MAX_OVERRUN: usize = 4096;
// Output bytes per stored byte that no stream reaches.
pub(super) const MAX_RATIO: usize = 1024;
// A shorter literal run may not be followed by another one.
const FULL_RUN: usize = 63;

const LAST_CLASS: u32 = 11;
const MAX_FAR_BITS: u32 = 15;

struct Variant {
    // By the number of ones: base and extra bits of a length code.
    lengths: [(usize, u32); 11],
    // The highest position of each distance class but the last.
    limits: [usize; 11],
    literal_bits: u32,
    // Positions at which a far distance has 11 bits against the rule.
    long_far: core::ops::Range<usize>,
}

static GENERAL: Variant = Variant {
    lengths: [
        (0, 1),
        // One and two ones have codes of their own.
        (2, 0),
        (5, 0),
        (11, 3),
        (19, 3),
        (27, 5),
        (59, 6),
        (123, 7),
        (251, 8),
        (507, 9),
        (1019, 10),
    ],
    limits: [10, 20, 40, 80, 160, 672, 1000, 2688, 5376, 10752, 21504],
    literal_bits: 8,
    long_far: 1645..1665,
};

static TEXT: Variant = Variant {
    lengths: [
        (0, 2),
        (4, 2),
        (8, 2),
        (12, 3),
        (20, 4),
        (36, 5),
        (68, 6),
        (132, 7),
        (260, 8),
        (516, 9),
        (1028, 10),
    ],
    limits: [10, 20, 40, 80, 160, 320, 832, 1280, 2560, 5120, 10240],
    literal_bits: 7,
    long_far: 0..0,
};

impl Variant {
    fn length_code(&self, bits: &mut Bits<'_>) -> Decoded<usize> {
        let ones = bits.ones(10)?;
        if self.literal_bits == 8 && matches!(ones, 1 | 2) {
            return Ok(match (ones, bits.take(1)?) {
                (1, 0) => 2,
                (1, _) => 3 + bits.take(1)?,
                (_, 0) => 5 + bits.take(1)?,
                _ => 7 + bits.take(2)?,
            });
        }
        let (base, extra) = self.lengths[ones as usize];
        Ok(base + bits.take(extra)?)
    }

    fn distance(&self, bits: &mut Bits<'_>, position: usize) -> Decoded<usize> {
        let class = self.limits.partition_point(|&limit| limit < position) as u32;
        debug_assert!(class <= LAST_CLASS);
        let near = 1usize << class;
        let distance = if bits.take(1)? == 0 {
            1 + bits.take(class)?
        } else if bits.take(1)? == 0 {
            near + 1 + bits.take(class + 2)?
        } else {
            let start = 5 * near + 1;
            let farthest = position.checked_sub(start).ok_or(Reason::Damaged)?;
            let extra = if self.long_far.contains(&position) {
                11
            } else {
                (usize::BITS - farthest.leading_zeros()).clamp(1, MAX_FAR_BITS)
            };
            start + bits.take(extra)?
        };
        if distance > position {
            return Err(Reason::Damaged);
        }
        Ok(distance)
    }

    // Decodes items until `out` reaches `boundary`; only a copy or run may go
    // past it, and nothing past `size`. Returns the bytes used.
    fn segment(
        &self,
        stored: &[u8],
        out: &mut Vec<u8>,
        boundary: usize,
        size: usize,
    ) -> Decoded<usize> {
        let mut bits = Bits::new(stored);
        let mut after_open_run = false;
        while out.len() < boundary {
            let code = self.length_code(&mut bits)?;
            let room = size - out.len();
            if code == 0 && !after_open_run {
                let extra = bits.ones(5)?;
                let run = (1 << extra) + bits.take(extra)?;
                if run > room {
                    return Err(Reason::Damaged);
                }
                for _ in 0..run {
                    out.push(bits.take(self.literal_bits)? as u8);
                }
                after_open_run = run < FULL_RUN;
                continue;
            }
            let length = code + if after_open_run { 3 } else { 2 };
            after_open_run = false;
            let distance = self.distance(&mut bits, out.len())?;
            if length > room {
                return Err(Reason::Damaged);
            }
            let start = out.len() - distance;
            let end = out.len() + length;
            // What is written so far repeats with the period `distance`.
            while out.len() < end {
                let piece = (end - out.len()).min(out.len() - start);
                out.extend_from_within(start..start + piece);
            }
        }
        Ok(bits.used_bytes())
    }
}

// Bits from the most significant end of each byte.
struct Bits<'a> {
    data: &'a [u8],
    next: usize,
    // `count` unread bits, from the top.
    pending: u64,
    count: u32,
}

impl<'a> Bits<'a> {
    const fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            next: 0,
            pending: 0,
            count: 0,
        }
    }

    fn refill(&mut self) {
        while self.count <= 56 {
            let Some(&byte) = self.data.get(self.next) else {
                return;
            };
            self.pending |= u64::from(byte) << (56 - self.count);
            self.count += 8;
            self.next += 1;
        }
    }

    fn skip(&mut self, bits: u32) -> Decoded<()> {
        self.count = self.count.checked_sub(bits).ok_or(Reason::Truncated)?;
        self.pending <<= bits;
        Ok(())
    }

    // At most 15 bits.
    fn take(&mut self, bits: u32) -> Decoded<usize> {
        if bits == 0 {
            return Ok(0);
        }
        if self.count < bits {
            self.refill();
        }
        let value = self.pending >> (64 - bits);
        self.skip(bits)?;
        Ok(value as usize)
    }

    // Ones up to a zero, which is consumed, or up to `most`.
    fn ones(&mut self, most: u32) -> Decoded<u32> {
        if self.count <= most {
            self.refill();
        }
        let ones = self.pending.leading_ones().min(most);
        self.skip(if ones == most { ones } else { ones + 1 })?;
        Ok(ones)
    }

    const fn used_bytes(&self) -> usize {
        self.next - (self.count / 8) as usize
    }
}

// The `size` bytes of a fork, and whether any segment was compressed.
pub(super) fn decode(stored: &[u8], size: usize) -> Decoded<(Vec<u8>, bool)> {
    let mut out = Vec::new();
    out.try_reserve(prealloc_hint(size as u64))
        .map_err(|_| Reason::TooLarge)?;
    let mut rest = stored;
    let mut compressed = false;
    while out.len() < size {
        // Boundaries do not move when a copy has run past one.
        let boundary = (out.len() / SEGMENT + 1).saturating_mul(SEGMENT).min(size);
        let wanted = boundary - out.len();
        out.try_reserve((wanted + MAX_OVERRUN).min(size - out.len()))
            .map_err(|_| Reason::TooLarge)?;
        let (marker, body) = rest
            .split_first_chunk::<MARKER>()
            .ok_or(Reason::Truncated)?;
        let used = match marker {
            // The other bytes of a raw marker are leftovers.
            [1, ..] => {
                out.extend_from_slice(body.get(..wanted).ok_or(Reason::Truncated)?);
                wanted
            }
            [0, variant @ (0 | 1), ..] => {
                compressed = true;
                let variant = if *variant == 1 { &GENERAL } else { &TEXT };
                variant.segment(body, &mut out, boundary, size)?
            }
            _ => return Err(Reason::Damaged),
        };
        rest = &body[used..];
    }
    Ok((out, compressed))
}

pub(super) fn checksum(data: &[u8]) -> u32 {
    data.iter().fold(u32::MAX, |state, &byte| {
        // The original adds signed characters.
        state.rotate_left(8) ^ (byte as i8) as u32
    })
}
