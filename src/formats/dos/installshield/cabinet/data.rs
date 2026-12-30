// Locating, deobfuscating and expanding the data of members.

use crate::compat::{Cow, Vec};
use crate::formats::common::inflate::inflate;
use crate::limits::{max_decompressed_size, prealloc_hint};

use super::header::{Content, VolumeHeader};
use crate::formats::common::md5::md5;

const FLAG_OBFUSCATED: u16 = 2;
pub(super) const FLAG_COMPRESSED: u16 = 4;

const MAX_CHUNK_OUTPUT: usize = 65_536;
// Deflate codes 258 bytes in no less than 2 bits.
const MAX_EXPANSION: u64 = 1032;

const SYNC_MARKER: [u8; 4] = [0, 0, 0xFF, 0xFF];
// An empty final block.
const END_OF_STREAM: [u8; 5] = [1, 0, 0, 0xFF, 0xFF];

// Work charged for starting a deflate stream and for looking at a volume, so
// that many tiny ones are bounded as well.
const STREAM_COST: u64 = 4096;
const VOLUME_COST: u64 = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Problem {
    BadLink,
    MissingVolume,
    OutOfPlace,
    Damaged,
    BadMd5,
    TooLarge,
    OverBudget,
}

impl Problem {
    pub(super) const ALL: [Self; 7] = [
        Self::BadLink,
        Self::MissingVolume,
        Self::OutOfPlace,
        Self::Damaged,
        Self::BadMd5,
        Self::TooLarge,
        Self::OverBudget,
    ];

    pub(super) const fn text(self) -> &'static str {
        match self {
            Self::BadLink => "refers to a file that does not exist",
            Self::MissingVolume => "needs a volume that is not available",
            Self::OutOfPlace => "lies outside its volume",
            Self::Damaged => "has damaged compressed data",
            Self::BadMd5 => "fails its MD5 check",
            Self::TooLarge => "exceeds the size limit",
            Self::OverBudget => "exceeds the output budget of the set",
        }
    }
}

type Decoded<T> = Result<T, Problem>;

// Bytes of input and output that may still be processed. Records can share
// data, so sizes of single members bound neither time nor output.
pub(super) struct Work(pub u64);

impl Work {
    fn charge(&mut self, amount: u64) -> Decoded<()> {
        self.0 = self.0.checked_sub(amount).ok_or(Problem::OverBudget)?;
        Ok(())
    }
}

pub(super) struct Volume {
    pub number: u32,
    pub header: VolumeHeader,
    pub data: Vec<u8>,
}

impl Volume {
    fn run(&self, offset: u64, len: u64) -> Decoded<&[u8]> {
        let end = offset.checked_add(len).ok_or(Problem::OutOfPlace)?;
        let range = usize::try_from(offset).ok().zip(usize::try_from(end).ok());
        range
            .and_then(|(start, end)| self.data.get(start..end))
            .ok_or(Problem::OutOfPlace)
    }
}

// Volumes in ascending order.
pub(super) fn find_volume(volumes: &[Volume], number: u32) -> Option<&Volume> {
    let at = volumes
        .binary_search_by_key(&number, |volume| volume.number)
        .ok()?;
    volumes.get(at)
}

// The pieces of a split member, joined.
fn join_parts(
    volumes: &[Volume],
    mut number: u32,
    index: u32,
    len: u64,
    work: &mut Work,
) -> Decoded<Vec<u8>> {
    let mut joined = Vec::new();
    let mut left = len;
    loop {
        work.charge(VOLUME_COST)?;
        let volume = find_volume(volumes, number).ok_or(Problem::MissingVolume)?;
        let (part, more) = match volume.header.continued(index) {
            Some(part) => (part, true),
            None => {
                let part = volume.header.ending(index).ok_or(Problem::OutOfPlace)?;
                (part, false)
            }
        };
        left = left.checked_sub(part.size).ok_or(Problem::OutOfPlace)?;
        let bytes = volume.run(part.offset, part.size)?;
        joined
            .try_reserve(bytes.len())
            .map_err(|_| Problem::TooLarge)?;
        joined.extend_from_slice(bytes);
        if left == 0 {
            return Ok(joined);
        }
        if !more {
            return Err(Problem::OutOfPlace);
        }
        number += 1;
    }
}

fn stored_bytes<'a>(
    volumes: &'a [Volume],
    content: &Content,
    len: u64,
    work: &mut Work,
) -> Decoded<Cow<'a, [u8]>> {
    let index = content.index;
    if let Some(number) = content.volume {
        let number = u32::from(number);
        let volume = find_volume(volumes, number).ok_or(Problem::MissingVolume)?;
        if volume.header.continued(index).is_some() {
            return join_parts(volumes, number, index, len, work).map(Cow::Owned);
        }
        return volume.run(content.offset, len).map(Cow::Borrowed);
    }

    let mut problem = Problem::MissingVolume;
    for volume in volumes {
        work.charge(VOLUME_COST)?;
        if !volume.header.covers(index) {
            continue;
        }
        if volume.header.continued(index).is_some() && volume.header.ending(index).is_none() {
            return join_parts(volumes, volume.number, index, len, work).map(Cow::Owned);
        }
        // The volume with the start of the member would have come first.
        if volume.header.ending(index).is_some() {
            return Err(problem);
        }
        match volume.run(content.offset, len) {
            Ok(bytes) => return Ok(Cow::Borrowed(bytes)),
            Err(error) => problem = error,
        }
    }
    Err(problem)
}

pub(super) fn deobfuscate(data: &mut [u8]) {
    for run in data.chunks_mut(71) {
        for (position, byte) in (0u8..).zip(run) {
            *byte = (*byte ^ 0xD5).rotate_right(2).wrapping_sub(position);
        }
    }
}

fn append(out: &mut Vec<u8>, bytes: &[u8]) -> Decoded<()> {
    out.try_reserve(bytes.len())
        .map_err(|_| Problem::TooLarge)?;
    out.extend_from_slice(bytes);
    Ok(())
}

// Deflate streams, each after its length.
pub(super) fn expand_chunks(mut input: &[u8], size: usize, work: &mut Work) -> Decoded<Vec<u8>> {
    let mut out = Vec::new();
    out.try_reserve(prealloc_hint(size as u64))
        .map_err(|_| Problem::TooLarge)?;
    while !input.is_empty() {
        work.charge(STREAM_COST)?;
        let (len, rest) = input.split_first_chunk::<2>().ok_or(Problem::Damaged)?;
        let len = usize::from(u16::from_le_bytes(*len));
        let packed = rest.get(..len).ok_or(Problem::Damaged)?;
        let room = (size - out.len()).min(MAX_CHUNK_OUTPUT) as u64;
        let chunk = inflate(packed, room, room).map_err(|_| Problem::Damaged)?;
        if chunk.data.is_empty() {
            return Err(Problem::Damaged);
        }
        append(&mut out, &chunk.data)?;
        input = &rest[len..];
    }
    if out.len() == size {
        Ok(out)
    } else {
        Err(Problem::Damaged)
    }
}

// Deflate data whose blocks end in a sync flush and that has no final block.
// One is appended, since a flush leaves the stream at a byte boundary.
pub(super) fn expand_flushed(input: &[u8], size: usize, work: &mut Work) -> Decoded<Vec<u8>> {
    let mut stream = Vec::new();
    stream
        .try_reserve_exact(input.len() + END_OF_STREAM.len())
        .map_err(|_| Problem::TooLarge)?;
    stream.extend_from_slice(input);
    stream.extend_from_slice(&END_OF_STREAM);

    let mut out = Vec::new();
    let mut at = 0;
    while at < input.len() {
        work.charge(STREAM_COST)?;
        let room = (size - out.len()) as u64;
        let hint = if at == 0 { room } else { 0 };
        let piece = inflate(&stream[at..], hint, room).map_err(|_| Problem::Damaged)?;
        at += piece.consumed;
        if at > input.len() && at != stream.len() {
            return Err(Problem::Damaged);
        }
        if out.is_empty() {
            out = piece.data;
        } else {
            append(&mut out, &piece.data)?;
        }
    }
    if out.len() == size {
        Ok(out)
    } else {
        Err(Problem::Damaged)
    }
}

// `bytes` expanded and checked. Of two readings that both have the right size
// the one with the right MD5 is taken.
fn expand<'a>(
    bytes: Cow<'a, [u8]>,
    content: &Content,
    size: usize,
    work: &mut Work,
) -> Decoded<Cow<'a, [u8]>> {
    let intact = |data: &[u8]| content.md5.is_none_or(|expected| md5(data) == expected);
    if content.flags & FLAG_COMPRESSED == 0 {
        return if intact(&bytes) {
            Ok(bytes)
        } else {
            Err(Problem::BadMd5)
        };
    }
    let mut problem = Problem::Damaged;
    if content.volume.is_none() && bytes.ends_with(&SYNC_MARKER) {
        match expand_flushed(&bytes, size, work) {
            Ok(out) if intact(&out) => return Ok(Cow::Owned(out)),
            Ok(_) => problem = Problem::BadMd5,
            Err(Problem::Damaged) => {}
            Err(error) => return Err(error),
        }
    }
    match expand_chunks(&bytes, size, work) {
        Ok(out) if intact(&out) => Ok(Cow::Owned(out)),
        Ok(_) => Err(Problem::BadMd5),
        Err(Problem::Damaged) => Err(problem),
        Err(error) => Err(error),
    }
}

pub(super) fn read_member<'a>(
    volumes: &'a [Volume],
    content: &Content,
    work: &mut Work,
) -> Decoded<Cow<'a, [u8]>> {
    let size = usize::try_from(content.size)
        .ok()
        .filter(|&size| size <= max_decompressed_size())
        .ok_or(Problem::TooLarge)?;
    // Empty members may lie at the end of a volume, or past it.
    if size == 0 {
        return Ok(Cow::Borrowed(&[]));
    }
    let compressed = content.flags & FLAG_COMPRESSED != 0;
    let len = if compressed {
        content.packed
    } else {
        content.size
    };
    let largest = len
        .saturating_mul(MAX_EXPANSION)
        .saturating_add(MAX_EXPANSION);
    if compressed && content.size > largest {
        return Err(Problem::Damaged);
    }
    let bytes = stored_bytes(volumes, content, len, work)?;
    let cost = len.saturating_add(content.size);
    work.charge(cost)?;

    let v5 = content.volume.is_none();
    if content.flags & FLAG_OBFUSCATED == 0 {
        return expand(bytes, content, size, work);
    }
    if !v5 {
        let mut plain = bytes.into_owned();
        deobfuscate(&mut plain);
        return expand(Cow::Owned(plain), content, size, work);
    }
    // Version 5 sets the flag on plain data. The other reading counts only
    // if a checksum confirms it.
    match expand(bytes.clone(), content, size, work) {
        Err(problem @ (Problem::Damaged | Problem::BadMd5)) if content.md5.is_some() => {
            work.charge(cost)?;
            let mut plain = bytes.into_owned();
            deobfuscate(&mut plain);
            expand(Cow::Owned(plain), content, size, work).map_err(|_| problem)
        }
        result => result,
    }
}
