// The first header, and where the parts of an installer are.

use super::super::exe::pe_overlay_range;
use super::super::listing::{le32, le32_size, slice};
use crate::formats::common::crc32::crc32;

// The stub is a small program; icons and a manifest add to it.
const MAX_BASE: usize = 16 * 1024 * 1024;
const ALIGNMENT: usize = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Generation {
    A,
    B,
    C,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Front {
    pub generation: Generation,
    pub base: usize,
    pub flags: u32,
    // Behind the first header.
    pub body: usize,
    // Decompressed length of the script header.
    pub script_len: usize,
    // A: its stored length. B: offset of its item in the data area.
    pub script_at: usize,
    // Behind the installer with its checksum.
    pub end: u64,
}

impl Front {
    // `data` starts at the first header, the file at `base` before it.
    fn read(data: &[u8], base: usize) -> Option<Self> {
        let first = le32(data, 0)?;
        let magic = slice(data, 4, 16)?;
        let start = base as u64;
        if first & !3 == 0xDEAD_BEEC && magic.starts_with(b"NullSoftInst") {
            let stored = le32_size(data, 16)?;
            let unpacked = le32_size(data, 20)?;
            let rest = le32(data, 24)?;
            let checksum = if first & 1 == 0 { 0 } else { 4 };
            return (stored > 0 && rest > 0).then_some(Self {
                generation: Generation::A,
                base,
                flags: first & 3,
                body: base + 28,
                script_len: unpacked,
                script_at: stored,
                end: start + 28 + u64::from(rest) + checksum,
            });
        }
        if first >= 16 || magic[..4] != [0xEF, 0xBE, 0xAD, 0xDE] {
            return None;
        }
        let script_len = le32_size(data, 20).filter(|&len| len > 0)?;
        match &magic[4..] {
            b"NullSoftInst" if first < 8 => {
                let script_at = le32(data, 24)?;
                let total = le32(data, 28)?;
                (u64::from(script_at) + 36 <= u64::from(total)).then_some(Self {
                    generation: Generation::B,
                    base,
                    flags: first,
                    body: base + 32,
                    script_len,
                    script_at: usize::try_from(script_at).ok()?,
                    end: start + u64::from(total),
                })
            }
            b"NullsoftInst" => {
                let total = le32(data, 24)?;
                (total > 28).then_some(Self {
                    generation: Generation::C,
                    base,
                    flags: first,
                    body: base + 28,
                    script_len,
                    script_at: 0,
                    end: start + u64::from(total),
                })
            }
            _ => None,
        }
    }

    pub(super) fn find(file: &[u8]) -> Option<Self> {
        if !file.starts_with(b"MZ") {
            return None;
        }
        // Any later one belongs to an installer inside another archive.
        let only = pe_overlay_range(file).map(|overlay| overlay.start.div_ceil(ALIGNMENT));
        file.chunks(ALIGNMENT)
            .take(MAX_BASE / ALIGNMENT + 1)
            .enumerate()
            .skip(only.unwrap_or(1).max(1))
            .take(only.map_or(usize::MAX, |_| 1))
            .find_map(|(index, block)| {
                // `NullSoftInst` or `NullsoftInst` behind one word or two.
                let named =
                    |at: usize| slice(block, at, 12).is_some_and(|m| m.starts_with(b"Null"));
                if !named(4) && !named(8) {
                    return None;
                }
                Self::read(block, index * ALIGNMENT)
            })
    }
}

pub(super) fn adler32(data: &[u8], start: u32) -> u32 {
    let (mut low, mut high) = (start, 0u32);
    // The longest run that cannot overflow `high`.
    for run in data.chunks(5552) {
        for &byte in run {
            low += u32::from(byte);
            high += low;
        }
        low %= 65521;
        high %= 65521;
    }
    (high << 16) | low
}

// Whether the checksum that is the last 4 bytes of `file` is right.
pub(super) fn checksum_matches(file: &[u8], generation: Generation) -> bool {
    let Some((body, stored)) = file.split_last_chunk::<4>() else {
        return false;
    };
    let sum = match generation {
        Generation::A => adler32(body, 1),
        Generation::B => adler32(body, 0),
        Generation::C => crc32(body.get(512..).unwrap_or_default()),
    };
    sum == u32::from_le_bytes(*stored)
}
