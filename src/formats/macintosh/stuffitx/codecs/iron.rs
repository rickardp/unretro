// Method 6: block sorting, ranking and run lengths (codecs.md 10).

use crate::compat::Vec;
use crate::formats::macintosh::stuffitx::bits::{BitReader, align, read_p2};

#[cfg(feature = "edit")]
use super::range::Encoder;
use super::range::{Coder, Coding, Input};
use super::sorting::{MAX_BLOCK, TOO_LARGE, undo_bwt, undo_st4};
use super::{CodecError, append, reserve};

const CUT_OFF: CodecError = CodecError::Corrupt("data is cut off");
const MAX_LIMIT_BITS: u64 = 20;
const MAX_RATE: u64 = 12;
const HALF: u16 = 2048;
const MAX_EXTRA: usize = 6;
const RUN_BITS: usize = 24;
// How far back the adaptive ranking looks, a power of two.
const HISTORY: usize = 2048;

struct Parameters {
    st4: bool,
    adaptive: bool,
    limits: [u32; 3],
    value_rates: [u32; 3],
    run_rates: [u32; 3],
}

impl Parameters {
    fn read(bits: &mut BitReader<'_>) -> Result<Self, CodecError> {
        fn numbers(bits: &mut BitReader<'_>, most: u64) -> Result<[u32; 3], CodecError> {
            let mut numbers = [0; 3];
            for number in &mut numbers {
                let value = read_p2(bits).ok_or(CUT_OFF)?;
                if value > most {
                    return Err(CodecError::Corrupt("iron: bad parameters"));
                }
                *number = value as u32;
            }
            Ok(numbers)
        }
        Ok(Self {
            st4: bits.read_bit().ok_or(CUT_OFF)? == 1,
            adaptive: bits.read_bit().ok_or(CUT_OFF)? == 1,
            limits: numbers(bits, MAX_LIMIT_BITS)?.map(|limit| 1 << limit),
            value_rates: numbers(bits, MAX_RATE)?,
            run_rates: numbers(bits, MAX_RATE)?,
        })
    }
}

#[inline(always)]
fn adapt(weight: &mut u16, bit: u32, rate: u32) {
    if bit == 0 {
        *weight += (4096 - *weight) >> rate;
    } else {
        *weight -= *weight >> rate;
    }
}

#[inline(always)]
fn single(
    coder: &mut impl Coding,
    weight: &mut u16,
    rate: u32,
    wanted: u32,
) -> Result<u32, CodecError> {
    let bit = coder.scaled_bit(u32::from(*weight), wanted)?;
    adapt(weight, bit, rate);
    Ok(bit)
}

#[inline(always)]
fn double(
    coder: &mut impl Coding,
    first: &mut u16,
    second: &mut u16,
    rates: [u32; 2],
    wanted: u32,
) -> Result<u32, CodecError> {
    let bit = coder.scaled_bit(u32::from(*first + *second) / 2, wanted)?;
    adapt(first, bit, rates[0]);
    adapt(second, bit, rates[1]);
    Ok(bit)
}

struct Models {
    frequencies: [u32; 4],
    by_byte: [[u32; 4]; 256],
    by_history: [[[u32; 4]; 256]; 4],
    extra: [u16; MAX_EXTRA],
    extra_after: [[u16; MAX_EXTRA]; MAX_EXTRA + 1],
    value: [[u16; 128]; MAX_EXTRA + 1],
    run: [[[u16; RUN_BITS]; 16]; 4],
    run_of_byte: [[u16; RUN_BITS]; 256],
    run_value: [[u16; RUN_BITS]; RUN_BITS],
    last_byte: usize,
    value_history: usize,
    run_history: usize,
    last_extra: usize,
}

impl Models {
    const fn new() -> Self {
        Self {
            frequencies: [1; 4],
            by_byte: [[0; 4]; 256],
            by_history: [[[0; 4]; 256]; 4],
            extra: [HALF; MAX_EXTRA],
            extra_after: [[HALF; MAX_EXTRA]; MAX_EXTRA + 1],
            value: [[HALF; 128]; MAX_EXTRA + 1],
            run: [[[HALF; RUN_BITS]; 16]; 4],
            run_of_byte: [[HALF; RUN_BITS]; 256],
            run_value: [[HALF; RUN_BITS]; RUN_BITS],
            last_byte: 0,
            value_history: 0,
            run_history: 0,
            last_extra: 0,
        }
    }

    #[inline(always)]
    fn rank_value(
        &mut self,
        coder: &mut impl Coding,
        parameters: &Parameters,
        wanted: usize,
    ) -> Result<usize, CodecError> {
        let first = &mut self.frequencies;
        let second = &mut self.by_byte[self.last_byte];
        let third = &mut self.by_history[self.run_history % 4][self.value_history];
        let weights: [u32; 4] = core::array::from_fn(|i| first[i] + second[i] + third[i]);
        let value = coder.choice(&weights, wanted.min(3))?;
        for (index, table) in [first, second, third].into_iter().enumerate() {
            table[value] += 2;
            if table.iter().sum::<u32>() > parameters.limits[index] {
                let round = u32::from(index == 0);
                *table = table.map(|frequency| (frequency + round) / 2);
            }
        }
        if value < 3 {
            return Ok(value);
        }

        let [rate1, rate2, rate3] = parameters.value_rates;
        let after = &mut self.extra_after[self.last_extra];
        // With a 1 in front of its bits.
        let wanted = wanted.saturating_sub(1).max(2);
        let wanted_extra = wanted.ilog2() as usize - 1;
        let mut extra = 0;
        while extra < MAX_EXTRA
            && double(
                coder,
                &mut self.extra[extra],
                &mut after[extra],
                [rate1, rate2],
                u32::from(extra < wanted_extra),
            )? == 1
        {
            extra += 1;
        }
        self.last_extra = extra;
        let weights = &mut self.value[extra];
        let mut value = 1;
        for shift in (0..=extra).rev() {
            let bit = (wanted >> shift) as u32 & 1;
            value = 2 * value + single(coder, &mut weights[value], rate3, bit)? as usize;
        }
        Ok(value + 1)
    }

    #[inline(always)]
    fn run_length(
        &mut self,
        coder: &mut impl Coding,
        parameters: &Parameters,
        value: usize,
        byte: u8,
        wanted: usize,
    ) -> Result<usize, CodecError> {
        let [rate1, rate2, rate3] = parameters.run_rates;
        let value = value.min(3);
        self.last_byte = usize::from(byte);
        let first = &mut self.run[value][self.run_history];
        let second = &mut self.run_of_byte[self.last_byte];
        let wanted_bits = wanted.max(1).ilog2() as usize;
        let mut bits = 0;
        while double(
            coder,
            &mut first[bits],
            &mut second[bits],
            [rate1, rate2],
            u32::from(bits < wanted_bits),
        )? == 1
        {
            bits += 1;
            if bits == RUN_BITS {
                return Err(CodecError::Corrupt("iron: run too long"));
            }
        }
        let mut length = 1;
        for (weight, shift) in self.run_value[bits][..bits].iter_mut().zip((0..bits).rev()) {
            let bit = (wanted >> shift) as u32 & 1;
            length = 2 * length + single(coder, weight, rate3, bit)? as usize;
        }
        self.value_history = (4 * self.value_history + value) % 256;
        self.run_history = (2 * self.run_history + usize::from(bits > 1)) % 16;
        Ok(length)
    }
}

// Section 10.5.
struct Ranking {
    bytes: [u8; 256],
    adaptive: Option<Scores>,
}

struct Scores {
    scores: [u32; 256],
    places: [u8; 256],
    runs: usize,
    // The bytes of the last runs, by run number modulo `HISTORY`.
    history: [u8; HISTORY],
}

impl Ranking {
    fn new(adaptive: bool) -> Self {
        let bytes = core::array::from_fn(|index| index as u8);
        Self {
            bytes,
            adaptive: adaptive.then_some(Scores {
                scores: [0; 256],
                places: bytes,
                runs: 0,
                history: [0; HISTORY],
            }),
        }
    }

    #[inline(always)]
    fn take(&mut self, place: usize) -> u8 {
        let byte = self.bytes[place];
        self.bytes.copy_within(0..place, 1);
        self.bytes[0] = byte;
        if let Some(scores) = &mut self.adaptive {
            scores.update(&mut self.bytes, place, byte);
        }
        byte
    }
}

impl Scores {
    // `byte` came from `place` to the front of `bytes`.
    fn update(&mut self, bytes: &mut [u8; 256], place: usize, byte: u8) {
        for (index, &moved) in bytes[..=place].iter().enumerate() {
            self.places[usize::from(moved)] = index as u8;
        }
        self.scores[usize::from(byte)] += 16_384;
        for shift in 0..=HISTORY.ilog2() {
            let back = 1 << shift;
            if back > self.runs {
                break;
            }
            let earlier = self.history[(self.runs - back) % HISTORY];
            let score = &mut self.scores[usize::from(earlier)];
            // A run gives back over time exactly what it added.
            *score -= if shift == 0 { 14_337 } else { 2048 >> shift };
            let score = *score;
            if earlier == byte {
                continue;
            }
            let mut place = usize::from(self.places[usize::from(earlier)]);
            while let Some(&next) = bytes.get(place + 1) {
                if self.scores[usize::from(next)] <= score {
                    break;
                }
                bytes[place] = next;
                self.places[usize::from(next)] = place as u8;
                place += 1;
            }
            bytes[place] = earlier;
            self.places[usize::from(earlier)] = place as u8;
        }
        self.history[self.runs % HISTORY] = byte;
        self.runs += 1;
    }
}

fn read_block(
    coder: &mut impl Coding,
    parameters: &Parameters,
    len: usize,
    sorted: &mut Vec<u8>,
) -> Result<(), CodecError> {
    let mut models = Models::new();
    let mut ranking = Ranking::new(parameters.adaptive);
    sorted.clear();
    while sorted.len() < len {
        let value = models.rank_value(coder, parameters, 0)?;
        let byte = ranking.take((value + 1) % 256);
        let run = models.run_length(coder, parameters, value, byte, 0)?;
        if run > len - sorted.len() {
            return Err(CodecError::Corrupt("iron: run leaves the block"));
        }
        reserve(sorted, run)?;
        sorted.resize(sorted.len() + run, byte);
    }
    Ok(())
}

pub(super) fn decode(
    mut input: Input<'_>,
    limit: usize,
    out: &mut Vec<u8>,
    pending: &mut usize,
) -> Result<(), CodecError> {
    // Leaves the input behind the last bit read.
    fn advance(input: &mut Input<'_>, bits: &mut BitReader<'_>) -> Result<(), CodecError> {
        align(bits);
        input.take((bits.bit_pos() / 8) as usize)?;
        Ok(())
    }

    let mut bits = BitReader::new(input.rest());
    let parameters = Parameters::read(&mut bits)?;
    advance(&mut input, &mut bits)?;
    let mut sorted = Vec::new();
    loop {
        let mut bits = BitReader::new(input.rest());
        if bits.read_bit().ok_or(CUT_OFF)? == 1 {
            return Ok(());
        }
        let len = read_p2(&mut bits).ok_or(CUT_OFF)?;
        if len == 0 {
            return Err(CodecError::Corrupt("iron: empty block"));
        }
        if len > (limit - out.len()) as u64 {
            return Err(CodecError::Limit);
        }
        let len = len as usize;
        if bits.read_bit().ok_or(CUT_OFF)? == 1 {
            advance(&mut input, &mut bits)?;
            append(out, input.take(len)?, limit)?;
            continue;
        }
        if len > MAX_BLOCK {
            return Err(TOO_LARGE);
        }
        let start = read_p2(&mut bits).ok_or(CUT_OFF)?;
        if start >= len as u64 {
            return Err(CodecError::Corrupt("start row outside the block"));
        }
        advance(&mut input, &mut bits)?;
        let mut coder = Coder::new(input)?;
        let block = read_block(&mut coder, &parameters, len, &mut sorted);
        *pending = sorted.len();
        block?;
        input = coder.input;
        let undo = if parameters.st4 { undo_st4 } else { undo_bwt };
        undo(&sorted, start as usize, out)?;
        *pending = 0;
    }
}

// The parameters of nearly every real stream, for ST4.
#[cfg(feature = "edit")]
const ST4_HEADER: [u8; 7] = [0xED, 0x7B, 0x59, 0xF3, 0x9E, 0x6B, 0x06];
#[cfg(feature = "edit")]
const MAX_ST4_BLOCK: usize = 4 << 20;
#[cfg(feature = "edit")]
const MAX_BWT_BLOCK: usize = 1 << 20;

// Appends `plain` as one stream, with the transform that `old` uses. The
// ranking is always the plain one: that a byte can come to rest in the last
// place is not known for the other one (codecs.md 10.5).
#[cfg(feature = "edit")]
pub(super) fn encode(old: &[u8], plain: &[u8], out: &mut Vec<u8>) -> Result<(), CodecError> {
    use super::super::bits::BitWriter;

    let st4 = old.first().is_none_or(|first| first & 1 == 1);
    let mut header = ST4_HEADER;
    header[0] &= !u8::from(!st4);
    let parameters = Parameters::read(&mut BitReader::new(&header))?;
    out.extend(header);
    let most = if st4 { MAX_ST4_BLOCK } else { MAX_BWT_BLOCK };
    for block in plain.chunks(most) {
        let mut bits = BitWriter::default();
        bits.bit(0);
        bits.p2(block.len() as u64);
        let mut raw = bits.clone();
        let (sorted, start) = if st4 {
            super::sorting::st4(block)
        } else {
            super::sorting::bwt(block)
        };
        bits.bit(0);
        bits.p2(start as u64);
        let before = out.len();
        out.append(&mut bits.bytes);
        let mut coder = Encoder::new(out);
        let mut models = Models::new();
        let mut ranking = Ranking::new(false);
        for run in sorted.chunk_by(|a, b| a == b) {
            let place = ranking
                .bytes
                .iter()
                .take_while(|&&byte| byte != run[0])
                .count();
            // Only the first run can have its byte in front.
            let value = (place + 255) % 256;
            ranking.take(place);
            models.rank_value(&mut coder, &parameters, value)?;
            models.run_length(&mut coder, &parameters, value, run[0], run.len())?;
        }
        coder.finish();
        if out.len() - before > block.len() {
            out.truncate(before);
            raw.bit(1);
            out.append(&mut raw.bytes);
            out.extend(block);
        }
    }
    out.push(1);
    Ok(())
}
