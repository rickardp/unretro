// LZFSE and LZVN decoding, written from docs/lzfse/README.md; section numbers
// in comments refer to it. Whether this is used depends on the enabled format
// features.

mod lzvn;
#[cfg(test)]
mod tests;

use crate::compat::{Vec, format};
use crate::error::{Error, Result};

const BLOCK_RAW: [u8; 4] = *b"bvx-";
const BLOCK_PLAIN: [u8; 4] = *b"bvx1";
const BLOCK_PACKED: [u8; 4] = *b"bvx2";
const BLOCK_LZVN: [u8; 4] = *b"bvxn";
const BLOCK_END: [u8; 4] = *b"bvx$";

const MAX_LITERALS: usize = 40_000;
const MAX_TRIPLETS: usize = 10_000;

const L_SYMBOLS: usize = 20;
const M_SYMBOLS: usize = 20;
const D_SYMBOLS: usize = 64;
const LITERAL_SYMBOLS: usize = 256;
const SYMBOLS: usize = L_SYMBOLS + M_SYMBOLS + D_SYMBOLS + LITERAL_SYMBOLS;

const L_STATES: usize = 64;
const M_STATES: usize = 64;
const D_STATES: usize = 256;
const LITERAL_STATES: usize = 1024;

// Sizes of the headers behind the signature and the unpacked size.
const PLAIN_HEADER_LEN: usize = 764;
const PLAIN_FREQUENCIES: usize = 42;
const PACKED_HEADER_LEN: usize = 24;
const COMMON_HEADER_LEN: usize = 8;

const LM_EXTRA: usize = 16;
const L_EXTRA_BITS: [u8; 4] = [2, 3, 5, 8];
const M_EXTRA_BITS: [u8; 4] = [3, 5, 8, 11];

fn malformed(what: impl core::fmt::Display) -> Error {
    Error::decompression(format!("lzfse: {what}"))
}

fn truncated() -> Error {
    malformed("unexpected end of compressed data")
}

fn too_large() -> Error {
    malformed("output exceeds the expected size")
}

// Decodes a stream whose output must fill `out` exactly. Bytes after the end
// marker are ignored. On error the contents of `out` are unspecified.
pub(crate) fn lzfse_decode_exact(stream: &[u8], out: &mut [u8]) -> Result<()> {
    let mut input = stream;
    let mut pos = 0usize;
    let mut literals = Vec::new();
    loop {
        let signature: [u8; 4] = take_array(&mut input)?;
        if signature == BLOCK_END {
            break;
        }
        if ![BLOCK_RAW, BLOCK_PLAIN, BLOCK_PACKED, BLOCK_LZVN].contains(&signature) {
            return Err(malformed("unknown block signature"));
        }
        let unpacked = take_u32(&mut input)? as usize;
        let end = pos
            .checked_add(unpacked)
            .filter(|&end| end <= out.len())
            .ok_or_else(too_large)?;
        // Everything up to `end` is visible, so matches reach earlier blocks.
        let window = &mut out[..end];
        match signature {
            BLOCK_RAW => window[pos..].copy_from_slice(take(&mut input, unpacked)?),
            BLOCK_LZVN => {
                let payload_len = take_u32(&mut input)? as usize;
                let payload = take(&mut input, payload_len)?;
                if lzvn::decode(payload, window, pos)? != payload.len() {
                    return Err(malformed("data after the LZVN end marker"));
                }
            }
            _ => {
                let header = if signature == BLOCK_PLAIN {
                    Header::read_plain(&mut input)?
                } else {
                    Header::read_packed(&mut input)?
                };
                header.check()?;
                let literal_payload = take(&mut input, header.literal_payload)?;
                let lmd_payload = take(&mut input, header.lmd_payload)?;
                decode_literals(&header, literal_payload, &mut literals)?;
                decode_triplets(&header, lmd_payload, &literals, window, pos)?;
            }
        }
        pos = end;
    }
    if pos != out.len() {
        return Err(malformed(format_args!(
            "stream holds {pos} bytes, expected {}",
            out.len()
        )));
    }
    Ok(())
}

// Decodes a bare LZVN opcode stream whose output must fill `out` exactly.
// Bytes after the end marker are ignored. On error the contents of `out` are
// unspecified.
pub(crate) fn lzvn_decode_exact(stream: &[u8], out: &mut [u8]) -> Result<()> {
    lzvn::decode(stream, out, 0).map(|_| ())
}

fn take<'a>(input: &mut &'a [u8], len: usize) -> Result<&'a [u8]> {
    let (head, rest) = input.split_at_checked(len).ok_or_else(truncated)?;
    *input = rest;
    Ok(head)
}

fn take_array<const N: usize>(input: &mut &[u8]) -> Result<[u8; N]> {
    let (head, rest) = input.split_first_chunk().ok_or_else(truncated)?;
    *input = rest;
    Ok(*head)
}

fn take_u32(input: &mut &[u8]) -> Result<u32> {
    take_array(input).map(u32::from_le_bytes)
}

// Copies `len` bytes from `distance` bytes back, repeating the pattern when the
// ranges overlap. The caller has checked 1 <= distance <= pos and that
// pos + len lies inside `out`.
#[inline]
fn copy_match(out: &mut [u8], mut pos: usize, distance: usize, mut len: usize) {
    let start = pos - distance;
    if len <= distance {
        out.copy_within(start..start + len, pos);
        return;
    }
    // The source grows with each round, and always holds whole patterns.
    while len > 0 {
        let run = len.min(pos - start);
        out.copy_within(start..start + run, pos);
        pos += run;
        len -= run;
    }
}

struct Header {
    literal_count: usize,
    triplet_count: usize,
    literal_payload: usize,
    lmd_payload: usize,
    literal_padding: u32,
    lmd_padding: u32,
    literal_states: [u16; 4],
    // L, M, D.
    lmd_states: [u16; 3],
    frequencies: [u16; SYMBOLS],
}

impl Header {
    fn read_plain(input: &mut &[u8]) -> Result<Self> {
        let raw: [u8; PLAIN_HEADER_LEN] = take_array(input)?;
        let long = |at: usize| u32::from_le_bytes([raw[at], raw[at + 1], raw[at + 2], raw[at + 3]]);
        let short = |at: usize| u16::from_le_bytes([raw[at], raw[at + 1]]);
        let padding = |at: usize| match long(at).wrapping_neg() {
            bits @ 0..=7 => Ok(bits),
            _ => Err(malformed("bit count out of range")),
        };

        let (literal_payload, lmd_payload) = (long(12), long(16));
        if literal_payload.checked_add(lmd_payload) != Some(long(0)) {
            return Err(malformed("payload sizes do not add up"));
        }
        Ok(Self {
            literal_count: long(4) as usize,
            triplet_count: long(8) as usize,
            literal_payload: literal_payload as usize,
            lmd_payload: lmd_payload as usize,
            literal_padding: padding(20)?,
            lmd_padding: padding(32)?,
            literal_states: core::array::from_fn(|i| short(24 + 2 * i)),
            lmd_states: core::array::from_fn(|i| short(36 + 2 * i)),
            frequencies: core::array::from_fn(|i| short(PLAIN_FREQUENCIES + 2 * i)),
        })
    }

    fn read_packed(input: &mut &[u8]) -> Result<Self> {
        let a = u64::from_le_bytes(take_array(input)?);
        let b = u64::from_le_bytes(take_array(input)?);
        let c = u64::from_le_bytes(take_array(input)?);
        let field = |word: u64, at: u32, width: u32| ((word >> at) & ((1 << width) - 1)) as u32;

        let packed_len = (field(c, 0, 32) as usize)
            .checked_sub(COMMON_HEADER_LEN + PACKED_HEADER_LEN)
            .ok_or_else(|| malformed("header size is too small"))?;
        let packed = take(input, packed_len)?;
        Ok(Self {
            literal_count: field(a, 0, 20) as usize,
            triplet_count: field(a, 40, 20) as usize,
            literal_payload: field(a, 20, 20) as usize,
            lmd_payload: field(b, 40, 20) as usize,
            literal_padding: 7 - field(a, 60, 3),
            lmd_padding: 7 - field(b, 60, 3),
            literal_states: [0, 10, 20, 30].map(|at| field(b, at, 10) as u16),
            lmd_states: [32, 42, 52].map(|at| field(c, at, 10) as u16),
            frequencies: unpack_frequencies(packed)?,
        })
    }

    // Section 4.4, except for the checks made while reading.
    fn check(&self) -> Result<()> {
        if self.literal_count > MAX_LITERALS || self.triplet_count > MAX_TRIPLETS {
            return Err(malformed("too many literals or triplets"));
        }
        if self.literal_count % 4 != 0 {
            return Err(malformed("number of literals is not a multiple of 4"));
        }
        let [l, m, d] = self.lmd_states.map(usize::from);
        if self
            .literal_states
            .iter()
            .any(|&state| usize::from(state) >= LITERAL_STATES)
            || l >= L_STATES
            || m >= M_STATES
            || d >= D_STATES
        {
            return Err(malformed("initial state out of range"));
        }

        let (l, m, d, literal) = self.tables();
        let lmd_used = self.triplet_count != 0;
        for (table, states, used) in [
            (l, L_STATES, lmd_used),
            (m, M_STATES, lmd_used),
            (d, D_STATES, lmd_used),
            (literal, LITERAL_STATES, self.literal_count != 0),
        ] {
            let sum: usize = table.iter().map(|&f| usize::from(f)).sum();
            if sum != states && (used || sum != 0) {
                return Err(malformed("frequencies do not add up"));
            }
        }
        Ok(())
    }

    fn tables(&self) -> (&[u16], &[u16], &[u16], &[u16]) {
        let (l, rest) = self.frequencies.split_at(L_SYMBOLS);
        let (m, rest) = rest.split_at(M_SYMBOLS);
        let (d, literal) = rest.split_at(D_SYMBOLS);
        (l, m, d, literal)
    }
}

// Section 4.3.
fn unpack_frequencies(packed: &[u8]) -> Result<[u16; SYMBOLS]> {
    let mut frequencies = [0u16; SYMBOLS];
    if packed.is_empty() {
        return Ok(frequencies);
    }
    let mut bytes = packed.iter();
    let mut bits = 0u32;
    let mut count = 0u32;
    for frequency in &mut frequencies {
        while count < 14 {
            let Some(&byte) = bytes.next() else { break };
            bits |= u32::from(byte) << count;
            count += 8;
        }
        let (len, value) = match bits & 0b1111 {
            0b1111 => (14, 24 + ((bits >> 4) & 0x3FF)),
            0b0111 => (8, 8 + ((bits >> 4) & 0xF)),
            0b0011 | 0b1011 => (5, 4 + ((bits >> 3) & 0b11)),
            0b0001 | 0b1001 => (3, 2),
            0b0101 | 0b1101 => (3, 3),
            low => (2, (low >> 1) & 1),
        };
        if len > count {
            return Err(malformed("truncated frequency table"));
        }
        bits >>= len;
        count -= len;
        *frequency = value as u16;
    }
    if count >= 8 || !bytes.as_slice().is_empty() {
        return Err(malformed("header size does not match the frequencies"));
    }
    Ok(frequencies)
}

// Calls `emit(state, symbol, bits, base)` for each state, where the next state
// is `base` plus a number of `bits` bits (section 5.1). The frequencies must
// add up to `states`, a power of two.
fn for_each_state(frequencies: &[u16], states: usize, mut emit: impl FnMut(usize, usize, u8, u16)) {
    let states = states as u32;
    let mut state = 0usize;
    for (symbol, &frequency) in frequencies.iter().enumerate() {
        let f = u32::from(frequency);
        if f == 0 {
            continue;
        }
        let k = f.leading_zeros() - states.leading_zeros();
        let threshold = ((2 * states) >> k) - f;
        for j in 0..f {
            // k = 0 only for f = states, where j < threshold always holds.
            let (bits, base) = if j < threshold {
                (k, ((f + j) << k) - states)
            } else {
                (k - 1, (j - threshold) << (k - 1))
            };
            emit(state, symbol, bits as u8, base as u16);
            state += 1;
        }
    }
}

#[derive(Clone, Copy, Default)]
struct LiteralEntry {
    base: u16,
    bits: u8,
    literal: u8,
}

#[derive(Clone, Copy, Default)]
struct ValueEntry {
    value: u32,
    base: u16,
    bits: u8,
    extra_bits: u8,
}

fn value_table<const N: usize>(
    frequencies: &[u16],
    extra_bits: impl Fn(usize) -> u8,
) -> [ValueEntry; N] {
    let mut values = [(0u32, 0u8); D_SYMBOLS];
    let mut next = 0u32;
    for (symbol, slot) in values.iter_mut().enumerate().take(frequencies.len()) {
        let extra = extra_bits(symbol);
        *slot = (next, extra);
        next += 1 << extra;
    }
    let mut table = [ValueEntry::default(); N];
    for_each_state(frequencies, N, |state, symbol, bits, base| {
        let (value, extra_bits) = values[symbol];
        table[state] = ValueEntry {
            value,
            base,
            bits,
            extra_bits,
        };
    });
    table
}

// Reads a payload from its end towards its start (section 5.3).
struct BitReader<'a> {
    // Bytes not yet loaded; the next one is the last.
    input: &'a [u8],
    // Pending bits, next bit in the most-significant position. Bits below the
    // top `count` are zero or a preview of the next bytes in their final
    // position, so loading those bytes again by OR is harmless.
    bits: u64,
    count: u32,
}

impl<'a> BitReader<'a> {
    fn new(input: &'a [u8], padding: u32) -> Result<Self> {
        let mut reader = Self {
            input,
            bits: 0,
            count: 0,
        };
        reader.refill();
        if reader.take(padding)? != 0 {
            return Err(malformed("padding bits are not zero"));
        }
        Ok(reader)
    }

    // Leaves at least 56 valid bits unless the payload is exhausted, in which
    // case every remaining byte has been loaded. `count` never exceeds 63.
    #[inline(always)]
    fn refill(&mut self) {
        if let Some(word) = self.input.last_chunk::<8>() {
            let whole = (63 - self.count) >> 3;
            self.bits |= u64::from_le_bytes(*word) >> self.count;
            self.count += whole << 3;
            self.input = &self.input[..self.input.len() - whole as usize];
        } else {
            while self.count < 56 {
                let Some((&byte, rest)) = self.input.split_last() else {
                    break;
                };
                self.bits |= u64::from(byte) << (56 - self.count);
                self.count += 8;
                self.input = rest;
            }
        }
    }

    // Reads `n` bits, `n <= 15`.
    #[inline(always)]
    fn take(&mut self, n: u32) -> Result<u32> {
        if n > self.count {
            return Err(malformed("bit stream is exhausted"));
        }
        let value = ((self.bits >> 1) >> (63 - n)) as u32;
        self.bits <<= n;
        self.count -= n;
        Ok(value)
    }

    #[inline(always)]
    fn next_state(&mut self, base: u16, bits: u8) -> Result<usize> {
        Ok(usize::from(base) + self.take(u32::from(bits))? as usize)
    }

    #[inline(always)]
    fn value<const N: usize>(
        &mut self,
        table: &[ValueEntry; N],
        state: &mut usize,
    ) -> Result<usize> {
        let entry = table[*state];
        *state = self.next_state(entry.base, entry.bits)?;
        Ok((entry.value + self.take(u32::from(entry.extra_bits))?) as usize)
    }
}

// Section 5.4.
fn decode_literals(header: &Header, payload: &[u8], literals: &mut Vec<u8>) -> Result<()> {
    let mut reader = BitReader::new(payload, header.literal_padding)?;
    literals.clear();
    if header.literal_count == 0 {
        return Ok(());
    }
    // At most MAX_LITERALS.
    literals.resize(header.literal_count, 0);

    let mut table = [LiteralEntry::default(); LITERAL_STATES];
    let (_, _, _, frequencies) = header.tables();
    for_each_state(frequencies, LITERAL_STATES, |state, symbol, bits, base| {
        table[state] = LiteralEntry {
            base,
            bits,
            literal: symbol as u8,
        };
    });

    let mut states = header.literal_states.map(usize::from);
    for group in literals.chunks_exact_mut(4) {
        // Four literals need at most 40 bits.
        reader.refill();
        for (literal, state) in group.iter_mut().zip(&mut states) {
            let entry = table[*state];
            *literal = entry.literal;
            *state = reader.next_state(entry.base, entry.bits)?;
        }
    }
    Ok(())
}

// Sections 5.5 and 5.6. The block fills `out` from `pos` on.
fn decode_triplets(
    header: &Header,
    payload: &[u8],
    mut literals: &[u8],
    out: &mut [u8],
    mut pos: usize,
) -> Result<()> {
    let mut reader = BitReader::new(payload, header.lmd_padding)?;
    if header.triplet_count != 0 {
        let lm_extra = |bits: [u8; 4]| {
            move |symbol: usize| symbol.checked_sub(LM_EXTRA).map_or(0, |index| bits[index])
        };
        let (l, m, d, _) = header.tables();
        let l_table: [_; L_STATES] = value_table(l, lm_extra(L_EXTRA_BITS));
        let m_table: [_; M_STATES] = value_table(m, lm_extra(M_EXTRA_BITS));
        let d_table: [_; D_STATES] = value_table(d, |symbol| (symbol / 4) as u8);

        let [mut l_state, mut m_state, mut d_state] = header.lmd_states.map(usize::from);
        let mut previous = 0;
        for _ in 0..header.triplet_count {
            // A triplet needs at most 54 bits.
            reader.refill();
            let literal_len = reader.value(&l_table, &mut l_state)?;
            let match_len = reader.value(&m_table, &mut m_state)?;
            let distance = reader.value(&d_table, &mut d_state)?;

            if literal_len + match_len > out.len() - pos {
                return Err(malformed("output exceeds the unpacked size of the block"));
            }
            let (run, rest) = literals
                .split_at_checked(literal_len)
                .ok_or_else(|| malformed("literals are exhausted"))?;
            literals = rest;
            out[pos..pos + literal_len].copy_from_slice(run);
            pos += literal_len;

            if distance != 0 {
                previous = distance;
            }
            // Checked for empty matches too.
            if previous == 0 || previous > pos {
                return Err(malformed("match distance out of range"));
            }
            copy_match(out, pos, previous, match_len);
            pos += match_len;
        }
    }
    if pos != out.len() {
        return Err(malformed("block is shorter than its unpacked size"));
    }
    Ok(())
}
