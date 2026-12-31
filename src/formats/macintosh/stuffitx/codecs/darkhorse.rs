// Method 2: LZ77 with adaptive binary coding (codecs.md 7).

use crate::compat::Vec;
use crate::formats::common::inflate::copy_match;

#[cfg(feature = "edit")]
use super::range::Encoder;
use super::range::{Coder, Coding, Input};
use super::{CodecError, reserve};

const MIN_WINDOW_BITS: u8 = 20;
const MAX_WINDOW_BITS: u8 = 30;
// Length value that ends the stream instead of a new distance.
const END: usize = 271;
const HALF: u16 = 2048;
const FIRST_TREE_SLOT: usize = 4;
const FIRST_EVEN_SLOT: usize = 14;
const SLOTS: usize = 60;

struct Weights {
    kind: [u16; 4],
    repeated: u16,
    literal: [[u16; 256]; 16],
    guess: [[[u16; 2]; 256]; 16],
    long_length: u16,
    short: [[u16; 16]; 4],
    long: [u16; 256],
    slot: [[u16; 64]; 4],
    middle: [[u16; 64]; FIRST_EVEN_SLOT - FIRST_TREE_SLOT],
    low: [u16; 16],
    which: [u16; 3],
    longer: [u16; 4],
}

impl Weights {
    const fn new() -> Self {
        Self {
            kind: [HALF; 4],
            repeated: HALF,
            literal: [[HALF; 256]; 16],
            guess: [[[HALF; 2]; 256]; 16],
            long_length: HALF,
            short: [[HALF; 16]; 4],
            long: [HALF; 256],
            slot: [[HALF; 64]; 4],
            middle: [[HALF; 64]; FIRST_EVEN_SLOT - FIRST_TREE_SLOT],
            low: [HALF; 16],
            which: [HALF; 3],
            longer: [HALF; 4],
        }
    }

    #[inline(always)]
    fn literal(
        &mut self,
        coder: &mut impl Coding,
        previous: u8,
        guess: Option<u8>,
        wanted: u8,
    ) -> Result<u8, CodecError> {
        let context = usize::from(previous >> 4);
        let wanted = usize::from(wanted);
        let mut node = 1;
        if let Some(guess) = guess {
            for shift in (0..8).rev() {
                let expected = usize::from((guess >> shift) & 1);
                let bit = coder.threshold_bit(
                    &mut self.guess[context][node][expected],
                    (wanted >> shift) & 1,
                )?;
                node = 2 * node + bit;
                if bit != expected {
                    break;
                }
            }
        }
        while node < 256 {
            let shift = 7 - node.ilog2();
            let weight = &mut self.literal[context][node];
            node = 2 * node + coder.threshold_bit(weight, (wanted >> shift) & 1)?;
        }
        Ok(node as u8)
    }

    // The length minus 2.
    #[inline(always)]
    fn length(
        &mut self,
        coder: &mut impl Coding,
        phase: usize,
        wanted: usize,
    ) -> Result<usize, CodecError> {
        if coder.threshold_bit(&mut self.long_length, usize::from(wanted >= 16))? == 0 {
            coder.tree(&mut self.short[phase], 4, wanted)
        } else {
            Ok(16 + coder.tree(&mut self.long, 8, wanted.wrapping_sub(16))?)
        }
    }

    // The distance minus 1.
    #[inline(always)]
    fn distance(
        &mut self,
        coder: &mut impl Coding,
        length: usize,
        wanted: u32,
    ) -> Result<u32, CodecError> {
        let wanted_slot = if wanted < 4 {
            wanted
        } else {
            let bits = wanted.ilog2() - 1;
            2 * bits + (wanted >> bits)
        };
        let slot = coder.tree(&mut self.slot[length.min(3)], 6, wanted_slot as usize)?;
        if slot < FIRST_TREE_SLOT {
            return Ok(slot as u32);
        }
        if slot >= SLOTS {
            return Err(CodecError::Corrupt("darkhorse: no such distance"));
        }
        let bits = slot as u32 / 2 - 1;
        let base = (2 + slot as u32 % 2) << bits;
        let wanted = wanted.wrapping_sub(base);
        if slot < FIRST_EVEN_SLOT {
            let weights = &mut self.middle[slot - FIRST_TREE_SLOT];
            let extra = coder.tree(weights, bits, wanted as usize)?;
            return Ok(base + extra as u32);
        }
        let mut high = 0;
        for shift in (4..bits).rev() {
            high = 2 * high + coder.even_bit((wanted >> shift) & 1)?;
        }
        Ok(base + (high << 4) + coder.tree(&mut self.low, 4, wanted as usize)? as u32)
    }

    // Which of the remembered distances is used.
    #[inline(always)]
    fn repeat(&mut self, coder: &mut impl Coding, wanted: usize) -> Result<usize, CodecError> {
        let mut which = 0;
        while which < 3 {
            let more = usize::from(wanted > which);
            if coder.threshold_bit(&mut self.which[which], more)? == 0 {
                break;
            }
            which += 1;
        }
        Ok(which)
    }
}

// Appends one stream, up to its end mark, and returns the input behind it.
pub(super) fn decode<'a>(
    mut input: Input<'a>,
    limit: usize,
    out: &mut Vec<u8>,
) -> Result<Input<'a>, CodecError> {
    let window_bits = input.byte()?;
    if window_bits > MAX_WINDOW_BITS {
        return Err(CodecError::Corrupt("darkhorse: bad window size"));
    }
    let window = 1usize << window_bits.max(MIN_WINDOW_BITS);
    let mut coder = Coder::new(input)?;
    let mut weights = Weights::new();
    let start = out.len();
    let mut distances = [0u32; 4];
    let mut guess = None;
    loop {
        let phase = (out.len() - start) % 4;
        if coder.threshold_bit(&mut weights.kind[phase], 0)? == 0 {
            let previous = if out.len() > start {
                out[out.len() - 1]
            } else {
                0
            };
            let byte = weights.literal(&mut coder, previous, guess, 0)?;
            if out.len() >= limit {
                return Err(CodecError::Limit);
            }
            reserve(out, 1)?;
            out.push(byte);
            guess = None;
            continue;
        }

        let length = if coder.threshold_bit(&mut weights.repeated, 0)? == 0 {
            let length = weights.length(&mut coder, phase, 0)?;
            if length == END {
                return Ok(coder.input);
            }
            let distance = weights.distance(&mut coder, length, 0)?;
            distances.rotate_right(1);
            distances[0] = distance;
            length + 2
        } else {
            let which = weights.repeat(&mut coder, 0)?;
            if which == 0 && coder.threshold_bit(&mut weights.longer[phase], 0)? == 0 {
                1
            } else {
                distances[..=which].rotate_right(1);
                weights.length(&mut coder, phase, 0)? + 2
            }
        };

        let distance = distances[0] as usize + 1;
        let made = out.len() - start;
        if distance > made || distance > window {
            return Err(CodecError::Corrupt("darkhorse: distance out of range"));
        }
        if length > limit - out.len() {
            return Err(CodecError::Limit);
        }
        reserve(out, length)?;
        copy_match(out, distance, length);
        guess = Some(out[out.len() - distance]);
    }
}

// Three bytes farther back than this cost less as literals.
#[cfg(feature = "edit")]
const MAX_SHORT_DISTANCE: usize = 1 << 14;

// Appends `plain` as one stream.
#[cfg(feature = "edit")]
pub(super) fn encode(window_bits: u8, plain: &[u8], out: &mut Vec<u8>) -> Result<(), CodecError> {
    use crate::formats::macintosh::encode_matches::{Item, lz_items};

    out.push(window_bits);
    let mut coder = Encoder::new(out);
    let mut weights = Weights::new();
    let mut distances = [0u32; 4];
    let mut guess = None;
    let mut at = 0;
    let mut result = Ok(());
    // Smaller windows are real, though the reader treats them as the smallest.
    let window = 1 << window_bits.min(MIN_WINDOW_BITS);
    // A length of 273 would end the stream.
    lz_items(plain, window, END + 1, |item| {
        let mut code = |length, distance: usize| {
            let phase = at % 4;
            let matches = length > 1;
            coder.threshold_bit(&mut weights.kind[phase], matches.into())?;
            if !matches {
                let previous = if at == 0 { 0 } else { plain[at - 1] };
                weights.literal(&mut coder, previous, guess.take(), plain[at])?;
                at += 1;
                return Ok(());
            }
            let stored = distance as u32 - 1;
            let which = distances.iter().position(|&known| known == stored);
            coder.threshold_bit(&mut weights.repeated, which.is_some().into())?;
            if let Some(which) = which {
                weights.repeat(&mut coder, which)?;
                if which == 0 {
                    coder.threshold_bit(&mut weights.longer[phase], 1)?;
                }
                distances[..=which].rotate_right(1);
                weights.length(&mut coder, phase, length - 2)?;
            } else {
                weights.length(&mut coder, phase, length - 2)?;
                weights.distance(&mut coder, length - 2, stored)?;
                distances.rotate_right(1);
                distances[0] = stored;
            }
            at += length;
            guess = Some(plain[at - distance]);
            Ok(())
        };
        let coded: Result<(), CodecError> = match item {
            Item::Match {
                length: 3,
                distance,
            } if distance > MAX_SHORT_DISTANCE => (0..3).try_for_each(|_| code(1, 0)),
            Item::Match { length, distance } => code(length, distance),
            Item::Literal(_) => code(1, 0),
        };
        if result.is_ok() {
            result = coded;
        }
    });
    result?;
    let phase = at % 4;
    coder.threshold_bit(&mut weights.kind[phase], 1)?;
    coder.threshold_bit(&mut weights.repeated, 0)?;
    weights.length(&mut coder, phase, END)?;
    coder.finish();
    Ok(())
}
