// The two compressed blocks of the setup header.

use super::super::listing::{Decoded, NO_MEMORY, le32, slice};
use super::version::Layout;
use crate::compat::Vec;
use crate::formats::common::crc32::crc32;
use crate::formats::common::inflate::inflate;
use crate::formats::common::lzma::{EndMarker, lzma_decode, lzma_parse_props};
use crate::formats::common::zlib::adler32;

const PART: usize = 4096;
const DAMAGED: &str = "has damaged compressed data";
const TRUNCATED: &str = "is cut off";

// Decodes one complete zlib stream.
pub(super) fn unzip(data: &[u8], size_hint: usize, limit: usize) -> Decoded<Vec<u8>> {
    let body = zlib_body(data).ok_or(DAMAGED)?;
    let inflated = inflate(body, size_hint as u64, limit as u64).map_err(|_| DAMAGED)?;
    let stored = body
        .get(inflated.consumed..)
        .and_then(|rest| rest.first_chunk())
        .ok_or(TRUNCATED)?;
    if u32::from_be_bytes(*stored) != adler32(&inflated.data) {
        return Err(DAMAGED);
    }
    Ok(inflated.data)
}

// What follows a valid zlib stream header without a preset dictionary.
pub(super) fn zlib_body(data: &[u8]) -> Option<&[u8]> {
    let (&[method, flags], body) = data.split_first_chunk()?;
    (method & 0x0F == 8
        && method >> 4 <= 7
        && flags & 0x20 == 0
        && u16::from_be_bytes([method, flags]) % 31 == 0)
        .then_some(body)
}

// Decodes the block at `start` and returns the offset of what follows it.
pub(super) fn read_block(
    data: &[u8],
    start: usize,
    layout: &Layout,
    limit: usize,
) -> Decoded<(Vec<u8>, usize)> {
    let old = layout.before(4, 0, 9);
    let head_len = if old {
        12
    } else if layout.from(6, 7, 0) {
        13
    } else {
        9
    };
    let head = slice(data, start, head_len).ok_or(TRUNCATED)?;
    if le32(head, 0) != Some(crc32(&head[4..])) {
        return Err("has a damaged block head");
    }
    let size = |at| {
        le32(head, at)
            .and_then(|size| usize::try_from(size).ok())
            .ok_or(TRUNCATED)
    };
    let body = start + head_len;
    let (compressed, mut left, unpacked) = if old {
        let unpacked = size(8)?;
        let compressed = le32(head, 4) != Some(u32::MAX);
        let joined = if compressed { size(4)? } else { unpacked };
        let checksums = joined.div_ceil(PART) * 4;
        let left = joined.checked_add(checksums).ok_or(TRUNCATED)?;
        (compressed, left, Some(unpacked))
    } else {
        // The upper half of a 64-bit size is beyond any setup header.
        if head_len == 13 && size(8)? != 0 {
            return Err(TRUNCATED);
        }
        let compressed = match head[head_len - 1] {
            0 => false,
            1 => true,
            _ => return Err("has a damaged block head"),
        };
        (compressed, size(4)?, None)
    };
    let end = body.checked_add(left).ok_or(TRUNCATED)?;
    let mut parts = data.get(body..end).ok_or(TRUNCATED)?;

    let mut joined = Vec::new();
    joined.try_reserve_exact(left).map_err(|_| NO_MEMORY)?;
    while left > 0 {
        let (stored, rest) = parts.split_first_chunk().ok_or(TRUNCATED)?;
        let (part, rest) = rest.split_at(rest.len().min(PART));
        if part.is_empty() {
            return Err(TRUNCATED);
        }
        if crc32(part) != u32::from_le_bytes(*stored) {
            return Err("fails a checksum");
        }
        joined.extend_from_slice(part);
        parts = rest;
        left = rest.len();
    }

    if !compressed || joined.is_empty() {
        if joined.len() > limit {
            return Err("is too large");
        }
        return Ok((joined, end));
    }
    if unpacked.is_some_and(|size| size > limit) {
        return Err("is too large");
    }
    let block = if layout.before(4, 1, 6) {
        unzip(&joined, unpacked.unwrap_or(0), limit)?
    } else {
        let (properties, dictionary) = lzma_parse_props(&joined).map_err(|_| DAMAGED)?;
        let stream = &joined[5..];
        let decoded = lzma_decode(
            stream,
            properties,
            dictionary,
            None,
            EndMarker::Required,
            0,
            limit as u64,
        )
        .map_err(|_| DAMAGED)?;
        if decoded.consumed != stream.len() {
            return Err(DAMAGED);
        }
        decoded.data
    };
    if unpacked.is_some_and(|size| size != block.len()) {
        return Err("has the wrong size");
    }
    Ok((block, end))
}
