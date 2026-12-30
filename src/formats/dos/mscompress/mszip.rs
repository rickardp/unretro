// MSZIP blocks, KWAJ method 4.

use crate::compat::Vec;
use crate::formats::common::inflate::{BlockInflater, inflate};
use crate::limits::prealloc_hint;

use super::super::listing::{le16, slice};
use super::{DAMAGED, Decoded, NO_MEMORY, OVER_BUDGET, TRUNCATED};

const BLOCK: usize = 32768;

// Length of the block at `at`; 0 where the blocks end.
fn length_at(data: &[u8], at: usize) -> usize {
    le16(data, at).map_or(0, usize::from)
}

pub(super) fn decode(data: &[u8], size: Option<usize>, budget: usize) -> Decoded<Vec<u8>> {
    let mut out = Vec::new();
    let mut inflater = BlockInflater::new();
    let mut at = 0;
    out.try_reserve(prealloc_hint(size.unwrap_or(0) as u64))
        .map_err(|_| NO_MEMORY)?;
    while size != Some(out.len()) {
        let length = length_at(data, at);
        if length == 0 {
            // Without the end mark, a short block shows that it was the last.
            let ends = data.len() >= at + 2 || out.len() % BLOCK != 0;
            return if size.is_none() && ends {
                Ok(out)
            } else {
                Err(TRUNCATED)
            };
        }
        let block = slice(data, at + 2, length).ok_or(TRUNCATED)?;
        let block = block.strip_prefix(b"CK").ok_or(DAMAGED)?;
        at += 2 + length;

        let wanted = match size {
            Some(size) => BLOCK.min(size - out.len()),
            None => BLOCK,
        };
        if wanted > budget - out.len() {
            return Err(OVER_BUDGET);
        }
        if size.is_none() && length_at(data, at) == 0 {
            append_last(block, &mut out)?;
        } else {
            inflater
                .append(block, wanted, &mut out)
                .map_err(|_| DAMAGED)?;
        }
    }
    Ok(out)
}

// The size of the last block is not recorded, so it is inflated to its end:
// as one stream with a stored block that holds the history.
fn append_last(block: &[u8], out: &mut Vec<u8>) -> Decoded<()> {
    let history = &out[out.len().saturating_sub(BLOCK)..];
    let len = history.len() as u16;
    let mut stream = Vec::new();
    stream
        .try_reserve_exact(5 + history.len() + block.len())
        .map_err(|_| NO_MEMORY)?;
    if len > 0 {
        stream.push(0);
        stream.extend_from_slice(&len.to_le_bytes());
        stream.extend_from_slice(&(!len).to_le_bytes());
        stream.extend_from_slice(history);
    }
    stream.extend_from_slice(block);
    let most = (history.len() + BLOCK) as u64;
    let inflated = inflate(&stream, most, most).map_err(|_| DAMAGED)?;
    let new = &inflated.data[history.len()..];
    out.try_reserve(new.len()).map_err(|_| NO_MEMORY)?;
    out.extend_from_slice(new);
    Ok(())
}
