use super::{
    BLOCK, Blocks, Checksum, MAGIC, MAX_WINDOW, Pieces,
    block::{LITERAL, LL, MATCH, ML, OF, width},
    decode,
    entropy::Table,
};
use crate::{
    Error, Result,
    edit::{
        ArchiveEditor, Payload, SingleMember, WrapperCodec,
        budget::{Budget, limit_error},
    },
    formats::common::wrapper_decode_error,
};
use std::io::Write;

struct Layout(Vec<Frame>);
struct Frame {
    end: usize,
    flags: u8,
    descriptor: Option<u8>,
}

pub(crate) fn open_limited(
    bytes: &[u8],
    name: &str,
    budget: &mut Budget,
) -> Result<impl ArchiveEditor + use<>> {
    let mut frames = Vec::new();
    let mut blocks = Blocks::start(bytes);
    let mut end = 0;
    while !blocks.input.is_empty() {
        budget.check_members(frames.len() + 1)?;
        let header = blocks.input;
        if !header.starts_with(&MAGIC.to_le_bytes()) {
            return Err(Error::unsupported(
                "cannot edit Zstandard with skippable frames or trailing bytes",
            ));
        }
        let flags = *header.get(4).ok_or_else(super::invalid)?;
        if flags & 0x13 != 0 {
            return Err(Error::unsupported(
                "unsupported Zstandard frame flags for editing",
            ));
        }
        loop {
            let n = blocks.next()?.ok_or_else(super::invalid)?.len();
            end =
                usize::checked_add(end, n).ok_or_else(|| limit_error("decoded wrapper payload"))?;
            if end as u64 > budget.remaining_retained() {
                return Err(limit_error("decoded wrapper payload"));
            }
            if blocks.frame.is_none() {
                break;
            }
        }
        frames.push(Frame {
            end,
            flags,
            descriptor: (flags & 32 == 0).then(|| header[5]),
        });
    }
    if frames.is_empty() {
        return Err(super::invalid());
    }
    budget.charge(frames.len() - 1, 0, 0)?;
    let stored = crate::loader::decompressed_name(name);
    let canonical = crate::sanitize_path_component(&stored);
    let lossless = canonical == stored;
    SingleMember::new(canonical, lossless, Layout(frames), budget)
}

impl WrapperCodec for Layout {
    fn decode(&self, bytes: &[u8], limit: u64) -> Result<Vec<u8>> {
        decode(bytes, limit).map_err(wrapper_decode_error)
    }
    fn encode(&self, _: &[u8], payload: &Payload<'_>, out: &mut dyn Write) -> Result<()> {
        let mut start: usize = 0;
        for (i, frame) in self.0.iter().enumerate() {
            let end = if i + 1 == self.0.len() {
                payload.len()
            } else {
                frame.end.min(payload.len())
            };
            frame.encode(&payload.part(start..end), out)?;
            start = end;
        }
        Ok(())
    }
}

impl Frame {
    fn encode(&self, payload: &Payload<'_>, out: &mut dyn Write) -> Result<()> {
        let n = payload.len();
        if self.descriptor.is_none() && n > MAX_WINDOW {
            return Err(limit_error("Zstandard single-segment window"));
        }
        let (tag, size, bytes) = match n {
            _ if self.flags & 0xe0 == 0 => (0, 0, 0),
            0..=255 if self.descriptor.is_none() => (0, n, 1),
            256..=65791 => (1, n - 256, 2),
            _ if u32::try_from(n).is_ok() => (2, n, 4),
            _ => (3, n, 8),
        };
        out.write_all(&MAGIC.to_le_bytes())?;
        out.write_all(&[(self.flags & 0x3f) | (tag << 6)])?;
        let mut block = BLOCK;
        if let Some(desc) = self.descriptor {
            out.write_all(&[desc])?;
            block = block.min(1024 << (desc >> 3));
        }
        out.write_all(&(size as u64).to_le_bytes()[..bytes])?;
        let mut sum = (self.flags & 4 != 0).then(Checksum::new);
        let mut start: usize = 0;
        loop {
            let end = start.saturating_add(block).min(n);
            let part = payload.part(start..end);
            let data = part.bytes()?;
            if let Some(sum) = &mut sum {
                sum.update(&data)
            }
            let packed;
            let (kind, size, body) = if data.len() > 1 && data.iter().all(|&b| b == data[0]) {
                (1, data.len(), &data[..1])
            } else if let Some(encoded) = compress(&data) {
                packed = encoded;
                (2, packed.len(), packed.as_slice())
            } else {
                (0, data.len(), &data[..])
            };
            let header = (size << 3) | (kind << 1) | usize::from(end == n);
            out.write_all(&header.to_le_bytes()[..3])?;
            out.write_all(body)?;
            if end == n {
                break;
            }
            start = end;
        }
        if let Some(sum) = sum {
            out.write_all(&sum.finish().to_le_bytes())?
        }
        Ok(())
    }
}

#[derive(Default)]
struct Bits {
    bytes: Vec<u8>,
    pending: u64,
    used: usize,
}
impl Bits {
    fn push(&mut self, value: usize, width: usize) {
        self.pending |= (value as u64) << self.used;
        self.used += width;
        while self.used >= 8 {
            self.bytes.push(self.pending as u8);
            self.pending >>= 8;
            self.used -= 8;
        }
    }
}

// Greedy matches within one block, raw literals and predefined FSE tables.
fn compress(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 12 {
        return None;
    }
    let mut positions = vec![usize::MAX; 16384];
    let mut sequences = Vec::new();
    let mut literals = Vec::new();
    let mut start: usize = 0;
    let mut at = 0;
    while at + 4 <= data.len() {
        let word = u32::from_le_bytes(data[at..at + 4].try_into().unwrap());
        let index = (word.wrapping_mul(2654435761) >> 18) as usize;
        let old = std::mem::replace(&mut positions[index], at);
        if old == usize::MAX || data[old..old + 4] != data[at..at + 4] {
            at += 1;
            continue;
        }
        let mut len = 4;
        while at + len < data.len() && data[old + len] == data[at + len] {
            len += 1
        }
        literals.extend_from_slice(&data[start..at]);
        sequences.push((at - start, len, at - old + 3));
        at += len;
        start = at;
    }
    if sequences.is_empty() {
        return None;
    }
    literals.extend_from_slice(&data[start..]);
    let n = literals.len();
    let (header, bytes) = match n {
        0..=31 => (n << 3, 1),
        32..=4095 => ((n << 4) | 4, 2),
        _ => ((n << 4) | 12, 3),
    };
    let mut bits = Bits::default();
    bits.bytes.extend_from_slice(&header.to_le_bytes()[..bytes]);
    bits.bytes.extend(literals);
    match sequences.len() {
        n @ 0..=127 => bits.bytes.push(n as u8),
        n @ 128..=32511 => bits.bytes.extend([128 + (n >> 8) as u8, n as u8]),
        n => {
            bits.bytes.push(255);
            bits.bytes
                .extend_from_slice(&((n - 32512) as u16).to_le_bytes())
        }
    }
    bits.bytes.push(0);
    let tables = [
        Table::predefined(LL),
        Table::predefined(OF),
        Table::predefined(ML),
    ];
    let mut states = [None; 3];
    for (lit, len, offset) in sequences.into_iter().rev() {
        let l = LITERAL.partition_point(|&b| b <= lit) - 1;
        let m = MATCH.partition_point(|&b| b <= len) - 1;
        let o = offset.ilog2() as usize;
        for (i, code) in [(1, o), (2, m), (0, l)] {
            let (state, value, width) = tables[i].transition(code, states[i]);
            bits.push(value, width);
            states[i] = Some(state);
        }
        bits.push(lit - LITERAL[l], width(LITERAL, l));
        bits.push(len - MATCH[m], width(MATCH, m));
        bits.push(offset - (1 << o), o);
    }
    for (i, width) in [(2, 6), (1, 5), (0, 6)] {
        bits.push(states[i].unwrap(), width)
    }
    bits.push(1, 1);
    if bits.used != 0 {
        bits.bytes.push(bits.pending as u8)
    }
    (bits.bytes.len() < data.len()).then_some(bits.bytes)
}
