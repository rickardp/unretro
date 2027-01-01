//! Single compressed members.

use crate::compat::Vec;
use crate::error::Error;
use crate::formats::common::crc32::crc32;
use crate::formats::common::inflate::{Fed, FeedInflater, Inflated, Variant, inflate};
use crate::formats::dos::listing::{copy_of, le16, le32, le32_size, slice};
use crate::limits::prealloc_hint;

// Most bytes that DEFLATE makes of one.
pub(super) const MAX_RATIO: usize = 1032;

const SUM: usize = 4;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Packing {
    // Followed by the CRC-32.
    Deflate,
    // Behind a ZIP local header.
    Zip,
    // Without a checksum.
    Bare,
    Stored,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Fault {
    Damaged,
    Checksum,
    // More output than allowed.
    TooLong,
    NoMemory,
    Unsupported,
}

pub(super) struct Unpacked {
    pub data: Vec<u8>,
    pub crc: u32,
    pub method: &'static str,
}

struct Local<'a> {
    packed: &'a [u8],
    crc: u32,
    size: usize,
    deflated: bool,
}

// The member at the start of `data` and its length there.
fn local_file(data: &[u8]) -> Result<(Local<'_>, usize), Fault> {
    let read = || {
        let start = 30 + usize::from(le16(data, 26)?) + usize::from(le16(data, 28)?);
        let packed = slice(data, start, le32_size(data, 18)?)?;
        let local = Local {
            packed,
            crc: le32(data, 14)?,
            size: le32_size(data, 22)?,
            deflated: le16(data, 8)? == 8,
        };
        Some((local, start + packed.len()))
    };
    if !data.starts_with(b"PK\x03\x04") {
        return Err(Fault::Damaged);
    }
    if !matches!(le16(data, 8), Some(0 | 8)) || le16(data, 6).is_none_or(|flags| flags & 1 != 0) {
        return Err(Fault::Unsupported);
    }
    read().ok_or(Fault::Damaged)
}

fn deflated(data: &[u8], limit: usize) -> Result<Inflated, Fault> {
    inflate(data, limit as u64, limit as u64).map_err(|error| fault(&error))
}

fn fault(error: &Error) -> Fault {
    match error.message() {
        Some(message) if message.ends_with("size limit") => Fault::TooLong,
        Some(message) if message.contains("allocate") => Fault::NoMemory,
        _ => Fault::Damaged,
    }
}

// The same, and sets `produced` to the bytes of output even if it fails.
fn deflated_counting(data: &[u8], limit: usize, produced: &mut usize) -> Result<Inflated, Fault> {
    let mut stream = FeedInflater::new(Variant::Deflate);
    stream.push(data).map_err(|error| fault(&error))?;
    stream.finish();
    let mut out = Vec::new();
    out.try_reserve(prealloc_hint(limit as u64))
        .map_err(|_| Fault::NoMemory)?;
    let result = stream.next(&mut out, limit.saturating_add(1));
    *produced = out.len();
    if out.len() > limit {
        return Err(Fault::TooLong);
    }
    match result {
        Ok(Fed::End) => Ok(Inflated {
            data: out,
            consumed: data.len() - stream.unread(),
        }),
        Ok(Fed::Full | Fed::Hungry) => Err(Fault::Damaged),
        Err(error) => Err(fault(&error)),
    }
}

fn checked(data: Vec<u8>, crc: u32, method: &'static str) -> Result<Unpacked, Fault> {
    if crc32(&data) != crc {
        return Err(Fault::Checksum);
    }
    Ok(Unpacked { data, crc, method })
}

fn unpack_local(local: &Local<'_>, limit: usize, produced: &mut usize) -> Result<Unpacked, Fault> {
    if local.size > limit {
        return Err(Fault::TooLong);
    }
    let (data, method) = if local.deflated {
        let out = deflated_counting(local.packed, local.size, produced)?;
        if out.consumed != local.packed.len() {
            return Err(Fault::Damaged);
        }
        (out.data, "deflate")
    } else {
        *produced = local.packed.len();
        (
            copy_of(local.packed).map_err(|_| Fault::NoMemory)?,
            "stored",
        )
    };
    if data.len() != local.size {
        return Err(Fault::Damaged);
    }
    checked(data, local.crc, method)
}

// The member that takes all of `stored`, if it has at most `limit` bytes. Sets
// `produced` to the bytes that were unpacked even if it fails.
pub(super) fn unpack(
    stored: &[u8],
    packing: Packing,
    limit: usize,
    produced: &mut usize,
) -> Result<Unpacked, Fault> {
    match packing {
        Packing::Deflate => {
            let (packed, sum) = stored.split_last_chunk::<SUM>().ok_or(Fault::Damaged)?;
            let out = deflated_counting(packed, limit, produced)?;
            // One stray byte before the checksum does occur.
            if packed.len() - out.consumed > 1 {
                return Err(Fault::Damaged);
            }
            checked(out.data, u32::from_le_bytes(*sum), "deflate")
        }
        Packing::Zip => {
            let (local, len) = local_file(stored)?;
            if len != stored.len() {
                return Err(Fault::Damaged);
            }
            unpack_local(&local, limit, produced)
        }
        Packing::Bare => {
            let out = deflated_counting(stored, limit, produced)?;
            if out.consumed != stored.len() {
                return Err(Fault::Damaged);
            }
            Ok(Unpacked {
                data: out.data,
                crc: 0,
                method: "deflate",
            })
        }
        Packing::Stored => {
            if stored.len() > limit {
                return Err(Fault::TooLong);
            }
            *produced = stored.len();
            Ok(Unpacked {
                data: copy_of(stored).map_err(|_| Fault::NoMemory)?,
                crc: 0,
                method: "stored",
            })
        }
    }
}

// Length and unpacked size of the member that `data` starts with.
pub(super) fn measure(data: &[u8], packing: Packing, limit: usize) -> Option<(usize, usize)> {
    match packing {
        Packing::Deflate => {
            let out = deflated(data, limit).ok()?;
            let sum = crc32(&out.data);
            let end = [out.consumed, out.consumed + 1]
                .into_iter()
                .find(|&at| le32(data, at) == Some(sum))?;
            Some((end + SUM, out.data.len()))
        }
        Packing::Zip => {
            let (local, len) = local_file(data).ok()?;
            Some((len, unpack_local(&local, limit, &mut 0).ok()?.data.len()))
        }
        Packing::Bare | Packing::Stored => None,
    }
}
