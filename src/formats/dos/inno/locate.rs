// Finds the setup header of an installer.

use super::super::listing::{le16, le32, le32_size, slice};
use super::early;
use super::version::{Layout, identify};
use crate::formats::common::crc32::crc32;

const TABLE_MAGIC: &[u8; 6] = b"rDlPtS";
const RESOURCE_TYPE: u32 = 10;
const RESOURCE_ID: u32 = 11111;
const MAX_SECTIONS: usize = 96;
// Shorter files that only start with an identifier are not taken for a header.
const MIN_EXTERNAL: usize = 80;

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Header {
    pub kind: Kind,
    // Of the header, identifier included.
    pub start: usize,
    // Where the chunks are, unless in other files.
    pub chunks: Option<usize>,
    // The header is a file of its own.
    pub external: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Records(Layout),
    Early(early::Kind),
    // An offset table or identifier of an unknown version.
    Unknown,
}

fn le64_size(data: &[u8], at: usize) -> Option<usize> {
    let bytes = data.get(at..)?.first_chunk()?;
    usize::try_from(u64::from_le_bytes(*bytes)).ok()
}

// Offsets of the header and of the chunks. The outer `None` is an invalid
// table, the inner one an unknown version of it.
fn offsets(table: &[u8]) -> Option<Option<(usize, usize)>> {
    let checked = |at: usize| {
        let stored = le32(table, at)?;
        (crc32(&table[..at]) == stored).then_some(())
    };
    let pair = |at| Some(Some((le32_size(table, at)?, le32_size(table, at + 4)?)));
    match table.strip_prefix(TABLE_MAGIC)?.first_chunk::<6>()? {
        b"02\x87eVx" => pair(36),
        b"04\x87eVx" | b"05\x87eVx" => pair(32),
        b"06\x87eVx" => {
            checked(40)?;
            pair(32)
        }
        b"07\x87eVx" => {
            checked(36)?;
            pair(28)
        }
        b"\xCD\xE6\xD7\x7B\x0B\x2A" => match le32(table, 12)? {
            0 => None,
            1 => {
                checked(40)?;
                pair(32)
            }
            2 => {
                checked(60)?;
                Some(Some((le64_size(table, 40)?, le64_size(table, 48)?)))
            }
            _ => Some(None),
        },
        _ => None,
    }
}

// The table that the word at offset 48 leads to.
fn marked_table(data: &[u8]) -> Option<&[u8]> {
    if slice(data, 48, 4)? != b"Inno" {
        return None;
    }
    let offset = le32(data, 52)?;
    if offset != !le32(data, 56)? {
        return None;
    }
    data.get(usize::try_from(offset).ok()?..)
}

// The raw data resource that holds the table.
fn resource_table(data: &[u8]) -> Option<&[u8]> {
    let header = data.get(le32_size(data, 60)?..)?;
    if !header.starts_with(b"PE\0\0") {
        return None;
    }
    let sections = usize::from(le16(header, 6)?);
    if sections > MAX_SECTIONS {
        return None;
    }
    let optional = slice(header, 24, usize::from(le16(header, 20)?))?;
    let table = header.get(24 + optional.len()..)?;
    let directories = match le16(optional, 0)? {
        0x010B => 96,
        0x020B => 112,
        _ => return None,
    };
    let file_offset = |address: u32| {
        table.chunks_exact(40).take(sections).find_map(|section| {
            let inside = address.checked_sub(le32(section, 12)?)?;
            if inside >= le32(section, 16)? {
                return None;
            }
            usize::try_from(le32(section, 20)?.checked_add(inside)?).ok()
        })
    };
    let resources = data.get(file_offset(le32(optional, directories + 16)?)?..)?;

    // Type, identifier, language.
    let mut at = 0;
    for wanted in [Some(RESOURCE_TYPE), Some(RESOURCE_ID), None] {
        let named = usize::from(le16(resources, at + 12)?);
        let numbered = usize::from(le16(resources, at + 14)?);
        let entry = resources
            .get(at + 16..)?
            .chunks_exact(8)
            .take(named + numbered)
            .find(|entry| wanted.is_none() || le32(entry, 0) == wanted)?;
        let next = le32(entry, 4)?;
        if (next >> 31 != 0) != wanted.is_some() {
            return None;
        }
        at = usize::try_from(next & 0x7FFF_FFFF).ok()?;
    }
    let start = file_offset(le32(resources, at)?)?;
    slice(data, start, le32_size(resources, at.checked_add(4)?)?)
}

fn in_program(data: &[u8]) -> Option<Header> {
    let Some(table) = marked_table(data)
        .filter(|table| offsets(table).is_some())
        .or_else(|| resource_table(data))
    else {
        return early::in_program(data);
    };
    let Some((start, chunks)) = offsets(table)? else {
        return Some(Header {
            kind: Kind::Unknown,
            start: 0,
            chunks: None,
            external: false,
        });
    };
    if start == 0 || chunks > data.len() {
        return None;
    }
    let (layout, _) = identify(data.get(start..)?)?;
    Some(Header {
        kind: Kind::Records(layout),
        start,
        chunks: Some(chunks).filter(|&chunks| chunks != 0),
        external: false,
    })
}

pub(super) fn locate(data: &[u8]) -> Option<Header> {
    if data.starts_with(b"MZ") {
        return in_program(data);
    }
    let kind = match identify(data).filter(|_| data.len() >= MIN_EXTERNAL) {
        Some((layout, _)) => Kind::Records(layout),
        None => early::at_start(data)?,
    };
    Some(Header {
        kind,
        start: 0,
        chunks: None,
        external: true,
    })
}
