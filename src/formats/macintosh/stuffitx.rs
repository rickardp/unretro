//! `StuffIt X` (`.sitx`) archives, also behind a Windows program.
//!
//! Written from the format specification in `docs/stuffitx/`; section numbers
//! refer to `container.md` there.

mod bits;
mod catalog;
mod codecs;
mod contents;
#[cfg(feature = "edit")]
pub(crate) mod edit;
mod elements;
mod filters;
mod recovery;
#[cfg(test)]
mod tests;

use crate::compat::String;
use crate::error::{Error, Result};
use crate::format::ContainerFormat;
use crate::formats::members::{MemberList, Members};

use bits::{BitReader, align, read_p2};
use contents::Contents;
use elements::{Element, Item, algorithm, kind};

const SIGNATURE: &[u8] = b"StuffIt!";
const TEXT_SIGNATURE: &[u8] = b"StuffIt?";
// Where the archive behind a program is looked for, and how often the
// signature may occur in the program itself.
const MAX_STUB: usize = 4 * 1024 * 1024;
const MAX_CANDIDATES: usize = 16;
// Unpacked bytes allowed per byte of the archive, as for `StuffIt`.
const BUDGET_RATIO: u64 = 1024;
// Enough elements in a row to be sure.
const MAX_PROBED: usize = 4096;

/// Whether `data` starts with a `StuffIt X` archive, binary or as text.
#[must_use]
pub fn is_stuffitx_archive(data: &[u8]) -> bool {
    root(data).is_some() || is_text_encoded(data)
}

/// Whether `data` is a Windows program with a `StuffIt X` archive in it.
#[must_use]
pub fn is_stuffitx_self_extractor(data: &[u8]) -> bool {
    self_extractor(data).is_some()
}

// Section 2.1. The encoding is not known, but it is text without spaces.
fn is_text_encoded(data: &[u8]) -> bool {
    data.strip_prefix(TEXT_SIGNATURE)
        .and_then(|rest| rest.get(..16))
        .is_some_and(|rest| rest.iter().all(u8::is_ascii_graphic))
}

// The root element and the reader behind its last field.
fn root(data: &[u8]) -> Option<(Element, BitReader<'_>)> {
    let list = data.strip_prefix(SIGNATURE)?;
    // The flag and the type 7, which every archive begins with.
    if list.first()? & 0x3F != 0x21 {
        return None;
    }
    let mut bits = BitReader::new(list);
    let root = Element::read(&mut bits)?;
    read_p2(&mut bits)?;
    Some((root, bits))
}

// Offset of the signature that the archive starts with.
fn find_archive(data: &[u8]) -> Option<usize> {
    if root(data).is_some() {
        return Some(0);
    }
    self_extractor(data)
}

// Section 2.3.
fn self_extractor(data: &[u8]) -> Option<usize> {
    if !data.starts_with(b"MZ") {
        return None;
    }
    data[..data.len().min(MAX_STUB)]
        .windows(SIGNATURE.len())
        .enumerate()
        .filter(|(_, window)| *window == SIGNATURE)
        .take(MAX_CANDIDATES)
        .map(|(at, _)| at)
        .find(|&at| reaches_catalog(&data[at..]))
}

// The list parses up to the header of the first catalog.
fn reaches_catalog(data: &[u8]) -> bool {
    let Some((root, mut bits)) = root(data) else {
        return false;
    };
    let list = &data[SIGNATURE.len()..];
    if root.algorithm(algorithm::REDUNDANCY).is_some() {
        // Packets follow instead of elements (section 7.2).
        align(&mut bits);
        return matches!(bits.peek_bits(8), 0xB1 | 0xB2);
    }
    for _ in 0..MAX_PROBED {
        match Item::read(list, &mut bits) {
            None | Some(Item::End) => return false,
            Some(Item::Stream(element, _)) if element.kind == kind::CATALOG => return true,
            Some(_) => {}
        }
    }
    true
}

pub(crate) fn open(data: &[u8], prefix: String, depth: u32) -> Result<Members> {
    if depth == 0 {
        return Err(Error::MaxDepthExceeded);
    }
    if is_text_encoded(data) {
        return Err(Error::unsupported("text-encoded StuffIt X archives"));
    }
    let (list, (root, mut bits)) = find_archive(data)
        .and_then(|start| data.get(start..))
        .and_then(|data| Some((&data[SIGNATURE.len()..], root(data)?)))
        .ok_or_else(|| Error::invalid_format("Not a StuffIt X archive"))?;
    let mut members = MemberList::new("StuffIt X", data.len(), BUDGET_RATIO);
    match root.algorithm(algorithm::REDUNDANCY) {
        None => Contents::read(list, &mut bits).deliver(&mut members, None)?,
        Some(0) => {
            align(&mut bits);
            let packets = usize::try_from(bits.bit_pos() / 8).unwrap_or(usize::MAX);
            let (list, problem) = recovery::unwrap(list.get(packets..).unwrap_or(&[]));
            Contents::read(&list, &mut BitReader::new(&list)).deliver(&mut members, problem)?;
        }
        Some(_) => {
            return Err(Error::unsupported(
                "StuffIt X archives with this recovery data",
            ));
        }
    }
    Ok(members.finish(prefix, ContainerFormat::StuffItX))
}
