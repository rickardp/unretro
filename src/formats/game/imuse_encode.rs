//! Block-preserving replacement for iMUSE COMP tracks.

use crate::{
    Result,
    edit::{Payload, budget::limit_error},
};
use std::borrow::Cow;
use std::io::{self, ErrorKind, Read, Seek, SeekFrom, Write};
use std::ops::Range;
use tempfile::{SpooledTempFile, spooled_tempfile};

const BLOCK_SIZE: usize = 8192;

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, message)
}

struct ControlReader<'a> {
    source: &'a [u8],
    word: u16,
    left: u8,
}

impl<'a> ControlReader<'a> {
    fn new(source: &'a [u8]) -> io::Result<Self> {
        let mut reader = Self {
            source,
            word: 0,
            left: 0,
        };
        reader.refill()?;
        Ok(reader)
    }

    fn byte(&mut self) -> io::Result<u8> {
        let (&value, rest) = self
            .source
            .split_first()
            .ok_or_else(|| invalid("truncated COMP block"))?;
        self.source = rest;
        Ok(value)
    }

    fn refill(&mut self) -> io::Result<()> {
        self.word = u16::from_le_bytes([self.byte()?, self.byte()?]);
        self.left = 16;
        Ok(())
    }

    fn bit(&mut self) -> io::Result<bool> {
        let value = self.word & 1 != 0;
        self.word >>= 1;
        self.left -= 1;
        if self.left == 0 {
            self.refill()?;
        }
        Ok(value)
    }
}

fn unpack_block(codec: u32, packed: &[u8], limit: usize) -> io::Result<Cow<'_, [u8]>> {
    match codec {
        0 if packed.len() <= limit => return Ok(Cow::Borrowed(packed)),
        0 => return Err(invalid("oversized stored COMP block")),
        1..=3 => (),
        _ => {
            return Err(io::Error::new(
                ErrorKind::Unsupported,
                format!("unsupported COMP block codec {codec}"),
            ));
        }
    }
    let mut plain = Vec::new();
    let mut reader = ControlReader::new(packed)?;
    loop {
        if reader.bit()? {
            if plain.len() == limit {
                return Err(invalid("oversized COMP block"));
            }
            plain.push(reader.byte()?);
            continue;
        }
        let (distance, length) = if reader.bit()? {
            let low = usize::from(reader.byte()?);
            let other = usize::from(reader.byte()?);
            let length = 3 + (other & 15);
            if length == 3 && reader.byte()? == 0 {
                break;
            }
            (4096 - (low | ((other & 0xf0) << 4)), length)
        } else {
            let length = 3 + 2 * usize::from(reader.bit()?) + usize::from(reader.bit()?);
            (256 - usize::from(reader.byte()?), length)
        };
        if distance > plain.len() || length > limit - plain.len() {
            return Err(invalid("invalid COMP match"));
        }
        for _ in 0..length {
            plain.push(plain[plain.len() - distance]);
        }
    }
    for start in (1..codec as usize).rev() {
        for i in start..plain.len() {
            plain[i] = plain[i].wrapping_add(plain[i - 1]);
        }
    }
    Ok(Cow::Owned(plain))
}

struct ControlWriter {
    bytes: Vec<u8>,
    word_at: usize,
    used: usize,
}

impl ControlWriter {
    fn new() -> Self {
        Self {
            bytes: vec![0; 2],
            word_at: 0,
            used: 0,
        }
    }

    fn bit(&mut self, value: bool) {
        if value {
            self.bytes[self.word_at + self.used / 8] |= 1 << (self.used % 8);
        }
        self.used += 1;
        // On consuming bit sixteen the reader fetches the next word before any payload.
        if self.used == 16 {
            self.word_at = self.bytes.len();
            self.bytes.extend([0, 0]);
            self.used = 0;
        }
    }

    fn copy(&mut self, distance: usize, length: usize) {
        self.bit(false);
        let short = distance <= 256 && length <= 6;
        self.bit(!short);
        if short {
            self.bit((length - 3) & 2 != 0);
            self.bit((length - 3) & 1 != 0);
            self.bytes.push((256 - distance) as u8);
        } else {
            let source = 4096 - distance;
            self.bytes.extend([
                source as u8,
                ((source >> 4) & 0xf0) as u8 | (length - 3) as u8,
            ]);
        }
    }
}

fn pack_block(codec: u32, plain: &[u8]) -> Vec<u8> {
    let mut data = plain.to_vec();
    if codec == 0 {
        return data;
    }
    for start in 1..codec as usize {
        for i in (start..data.len()).rev() {
            data[i] = data[i].wrapping_sub(data[i - 1]);
        }
    }
    let mut bits = ControlWriter::new();
    const BUCKETS: usize = 4096;
    let mut latest = [usize::MAX; BUCKETS];
    let mut at = 0;
    let bucket = |pos: usize| {
        (usize::from(data[pos]) * 251 * 251
            + usize::from(data[pos + 1]) * 251
            + usize::from(data[pos + 2]))
            % BUCKETS
    };
    while at < data.len() {
        let mut length = 1;
        if data.len() - at >= 3 {
            let prev = latest[bucket(at)];
            if prev != usize::MAX && at - prev <= 4096 {
                let count = data[at..]
                    .iter()
                    .take(18)
                    .zip(&data[prev..])
                    .take_while(|(a, b)| a == b)
                    .count();
                if count >= 4 || (count == 3 && at - prev <= 256) {
                    length = count;
                    bits.copy(at - prev, length);
                }
            }
        }
        if length == 1 {
            bits.bit(true);
            bits.bytes.push(data[at]);
        }
        for pos in at..(at + length).min(data.len().saturating_sub(2)) {
            latest[bucket(pos)] = pos;
        }
        at += length;
    }
    bits.bit(false);
    bits.bit(true);
    bits.bytes.extend([0, 0, 0]);
    bits.bytes
}

fn number(bytes: &[u8]) -> usize {
    u32::from_be_bytes(bytes[..4].try_into().unwrap()) as usize
}

pub(super) fn reserve_output(left: &mut u64, amount: u64) -> Result<()> {
    *left = left
        .checked_sub(amount)
        .ok_or_else(|| limit_error("encoded iMUSE bundle"))?;
    Ok(())
}

pub(super) struct PackedTrack {
    rows: Range<u64>,
    data: Range<u64>,
    header: [u8; 16],
}

impl PackedTrack {
    pub(super) fn len(&self) -> usize {
        // Bundle output is bounded by signed 32-bit offsets.
        16 + self.count() * 16 + (self.data.end - self.data.start) as usize
    }

    fn count(&self) -> usize {
        ((self.rows.end - self.rows.start) / 12) as usize
    }
}

// All changed tracks share the two spools. The block count needed for on-disk
// offsets is known only after shrinking or growing the decoded track.
pub(super) struct PackedTracks {
    rows: SpooledTempFile,
    data: SpooledTempFile,
}

impl PackedTracks {
    pub(super) fn new() -> Self {
        Self {
            rows: spooled_tempfile(64 * 1024),
            data: spooled_tempfile(64 * 1024),
        }
    }

    fn block(&mut self, flags: &[u8], packed: &[u8], left: &mut u64) -> Result<()> {
        reserve_output(left, 16 + packed.len() as u64)?;
        self.rows.write_all(&(packed.len() as u32).to_be_bytes())?;
        self.rows.write_all(flags)?;
        self.data.write_all(packed)?;
        Ok(())
    }

    pub(super) fn repack(
        &mut self,
        original: &[u8],
        plain: &Payload<'_>,
        left: &mut u64,
    ) -> Result<Option<PackedTrack>> {
        let mut header: [u8; 16] = original
            .get(..16)
            .ok_or_else(|| invalid("missing COMP header"))?
            .try_into()
            .unwrap();
        let count = number(&header[4..]);
        if count == 0 || count > (original.len() - 16) / 16 {
            return Err(invalid("invalid COMP block count").into());
        }
        reserve_output(left, 16)?;
        let table_end = 16 + count * 16;
        let table = &original[16..table_end];
        let data_start = self.data.stream_position()?;
        let rows_start = self.rows.stream_position()?;
        let mut changed = false;
        let mut pos = 0;
        let mut last_size = 0;
        let budget = original.len().saturating_mul(16).max(16 << 20);
        let mut packed_budget = budget;
        let mut plain_budget = budget;
        for (i, row) in table.chunks_exact(16).enumerate() {
            let offset = number(row);
            let length = number(&row[4..]);
            if offset < table_end || offset > original.len() || length > original.len() - offset {
                return Err(invalid("COMP block outside track").into());
            }
            packed_budget = packed_budget
                .checked_sub(length)
                .ok_or_else(|| invalid("COMP packed block budget exceeded"))?;
            let packed = &original[offset..offset + length];
            let codec = u32::from_be_bytes(row[8..12].try_into().unwrap());
            let old = unpack_block(codec, packed, plain_budget.min(BLOCK_SIZE))?;
            plain_budget -= old.len();
            // Engines address rows by decoded offset / 8192.
            let drop_block = pos == plain.len() && i != 0;
            let size = BLOCK_SIZE.min(plain.len() - pos);
            let part = plain.part(pos..pos + size);
            let replacement = part.bytes()?;
            let matches = !drop_block && replacement.as_ref() == old.as_ref();
            let header_changed =
                i + 1 == count && (pos + size < plain.len() || number(&header[12..]) != size);
            if !changed && (!matches || header_changed) {
                // A matching layout and payload retain original padding and aliased
                // block offsets. Materialize the unchanged prefix on the first edit.
                for previous in table[..i * 16].chunks_exact(16) {
                    let at = number(previous);
                    let len = number(&previous[4..]);
                    self.block(&previous[8..], &original[at..at + len], left)?;
                }
                changed = true;
            }
            if !drop_block {
                if changed {
                    if matches {
                        self.block(&row[8..], packed, left)?;
                    } else {
                        self.block(&row[8..], &pack_block(codec, &replacement), left)?;
                    }
                }
                pos += size;
                last_size = size;
            }
        }
        if !changed {
            reserve_output(left, (original.len() - 16) as u64)?;
            return Ok(None);
        }
        let flags = &table[table.len() - 8..];
        let codec = u32::from_be_bytes(flags[..4].try_into().unwrap());
        while pos < plain.len() {
            last_size = BLOCK_SIZE.min(plain.len() - pos);
            let part = plain.part(pos..pos + last_size);
            self.block(flags, &pack_block(codec, &part.bytes()?), left)?;
            pos += last_size;
        }
        let rows = rows_start..self.rows.stream_position()?;
        let data = data_start..self.data.stream_position()?;
        header[4..8].copy_from_slice(&(((rows.end - rows.start) / 12) as u32).to_be_bytes());
        header[12..16].copy_from_slice(&(last_size as u32).to_be_bytes());
        Ok(Some(PackedTrack { rows, data, header }))
    }

    pub(super) fn write_track(&mut self, track: &PackedTrack, out: &mut dyn Write) -> Result<()> {
        out.write_all(&track.header)?;
        self.rows.seek(SeekFrom::Start(track.rows.start))?;
        let mut rows = io::BufReader::new((&mut self.rows).take(track.rows.end - track.rows.start));
        let mut offset = (16 + track.count() * 16) as u32;
        for _ in 0..track.count() {
            let mut row = [0; 12];
            rows.read_exact(&mut row)?;
            out.write_all(&offset.to_be_bytes())?;
            out.write_all(&row)?;
            offset += number(&row) as u32;
        }
        self.data.seek(SeekFrom::Start(track.data.start))?;
        let n = track.data.end - track.data.start;
        if io::copy(&mut (&mut self.data).take(n), out)? != n {
            return Err(io::Error::from(ErrorKind::UnexpectedEof).into());
        }
        Ok(())
    }
}
