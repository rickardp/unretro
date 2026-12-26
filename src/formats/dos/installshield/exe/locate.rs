// Where an installer keeps its files, and in which form.

use crate::compat::{String, Vec};

use super::super::z::{decode_name, le16, le32, le32_size, slice};

// Both kinds of table header.
pub(super) const TABLE_HEADER: usize = 46;

const MAX_SECTIONS: u16 = 96;
const MAX_RESOURCES: usize = 4096;
const MAX_PLAIN_NAME: usize = 259;
const MAX_DEBUG_PATH: usize = 1024;

// `SCG` and 01, encoded.
const WEB_SETTINGS: [u8; 4] = [0xDC, 0xED, 0xBD, 0xA9];

pub(super) struct NeInfo<'a> {
    pub first: usize,
    pub count: u32,
    // Encoded path that the names start with, in later versions.
    pub source: Option<&'a [u8]>,
}

pub(super) enum Kind<'a> {
    Ne(NeInfo<'a>),
    Web,
    Table,
    Stream,
    Plain { wide: bool },
}

pub(super) struct Package<'a> {
    pub kind: Kind<'a>,
    // The whole file for `Kind::Ne`, otherwise what follows the program.
    pub data: &'a [u8],
}

pub(super) fn locate(data: &[u8]) -> Option<Package<'_>> {
    if !data.starts_with(b"MZ") {
        return None;
    }
    let header_at = le32_size(data, 60)?;
    let header = data.get(header_at..)?;
    if header.starts_with(b"NE") {
        let kind = Kind::Ne(ne_info(data, header)?);
        return Some(Package { kind, data });
    }
    if !header.starts_with(b"PE\0\0") {
        return None;
    }
    let data = skip_debug_record(overlay(data, header)?);
    let kind = if data.starts_with(b"InstallShield\0") {
        Kind::Table
    } else if data.starts_with(b"ISSetupStream\0") {
        Kind::Stream
    } else if data.get(4..8) == Some(&WEB_SETTINGS) {
        Kind::Web
    } else if narrow_record(data).is_some() {
        Kind::Plain { wide: false }
    } else if le32(data, 0)? > 0 && wide_record(&data[4..]).is_some() {
        Kind::Plain { wide: true }
    } else {
        return None;
    };
    let headed = !matches!(kind, Kind::Table | Kind::Stream) || data.len() >= TABLE_HEADER;
    headed.then_some(Package { kind, data })
}

// What follows the last section, up to the signature block if there is one.
fn overlay<'a>(data: &'a [u8], header: &[u8]) -> Option<&'a [u8]> {
    let sections = le16(header, 6)?;
    if sections > MAX_SECTIONS {
        return None;
    }
    let optional = slice(header, 24, usize::from(le16(header, 20)?))?;
    let table = header.get(24 + optional.len()..)?;
    let start = table
        .chunks_exact(40)
        .take(usize::from(sections))
        .filter_map(|section| {
            let size = le32_size(section, 16).filter(|&size| size > 0)?;
            le32_size(section, 20)?.checked_add(size)
        })
        .filter(|&end| end <= data.len())
        .max()?;

    let directories = match le16(optional, 0) {
        Some(0x010B) => 96,
        Some(0x020B) => 112,
        _ => return None,
    };
    // Entry 4, whose address is a file offset.
    let signature = le32(optional, directories - 4)
        .filter(|&count| count > 4)
        .and_then(|_| {
            let size = le32(optional, directories + 36)?;
            le32_size(optional, directories + 32).filter(|_| size > 0)
        })
        .filter(|at| (start..=data.len()).contains(at));
    data.get(start..signature.unwrap_or(data.len()))
}

fn skip_debug_record(data: &[u8]) -> &[u8] {
    if !data.starts_with(b"NB10\0\0\0\0") {
        return data;
    }
    let path = data.get(16..).unwrap_or_default();
    path.iter()
        .take(MAX_DEBUG_PATH + 1)
        .position(|&byte| byte == 0)
        .map_or(data, |len| &path[len + 1..])
}

// The information block of a 16-bit archive, from the resources of type 1024.
fn ne_info<'a>(data: &'a [u8], header: &[u8]) -> Option<NeInfo<'a>> {
    let table = header.get(usize::from(le16(header, 36)?)..)?;
    let shift = u32::from(le16(table, 0)?);
    if shift > 15 {
        return None;
    }
    let mut at = 2;
    let mut seen = 0;
    while seen < MAX_RESOURCES {
        let kind = le16(table, at)?;
        if kind == 0 {
            break;
        }
        let entries = usize::from(le16(table, at + 2)?);
        let block = table.get(at + 8..)?;
        if kind == 0x8000 | 1024 {
            let found = block
                .chunks_exact(12)
                .take(entries.min(MAX_RESOURCES))
                .find_map(|entry| {
                    let start = usize::from(le16(entry, 0)?) << shift;
                    let len = usize::from(le16(entry, 2)?) << shift;
                    read_ne_info(data, slice(data, start, len)?)
                });
            if found.is_some() {
                return found;
            }
        }
        at += 8 + 12 * entries;
        seen += entries + 1;
    }
    None
}

fn read_ne_info<'a>(data: &[u8], block: &'a [u8]) -> Option<NeInfo<'a>> {
    let source = match (le32(block, 0)?, le32(block, 4)?) {
        (272, 4) => None,
        (404, 6) => {
            if le32_size(block, 16)? > data.len() {
                return None;
            }
            Some(slice(block, 276, 128)?)
        }
        _ => return None,
    };
    let first = le32_size(block, 8)?;
    (first < data.len()).then_some(NeInfo {
        first,
        count: le32(block, 12)?,
        source,
    })
}

pub(super) struct PlainRecord<'a> {
    pub path: String,
    pub data: &'a [u8],
    // Of the whole record.
    pub len: usize,
}

pub(super) fn decode_wide(units: impl IntoIterator<Item = u16>) -> String {
    char::decode_utf16(units)
        .map(|unit| unit.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect()
}

pub(super) fn wide_units(raw: &[u8]) -> impl Iterator<Item = u16> {
    raw.chunks_exact(2)
        .map(|unit| u16::from_le_bytes([unit[0], unit[1]]))
}

pub(super) fn narrow_record(data: &[u8]) -> Option<PlainRecord<'_>> {
    plain_record(
        data,
        |rest, limit| {
            let len = rest.iter().take(limit + 1).position(|&byte| byte == 0)?;
            Some((
                rest[..len].iter().copied().map(u16::from).collect(),
                len + 1,
            ))
        },
        |path| {
            let raw: Vec<u8> = path.iter().map(|&unit| unit as u8).collect();
            decode_name(&raw)
        },
    )
}

pub(super) fn wide_record(data: &[u8]) -> Option<PlainRecord<'_>> {
    plain_record(
        data,
        |rest, limit| {
            let text: Vec<u16> = wide_units(rest)
                .take(limit + 1)
                .take_while(|&unit| unit != 0)
                .collect();
            let end = 2 * (text.len() + 1);
            (text.len() <= limit && end <= rest.len()).then_some((text, end))
        },
        |path| decode_wide(path.iter().copied()),
    )
}

// `text` gives the zero-terminated text at the start of its argument, of at
// most the given length, and the bytes it takes.
fn plain_record<'a>(
    data: &'a [u8],
    text: impl Fn(&[u8], usize) -> Option<(Vec<u16>, usize)>,
    decode: impl Fn(&[u16]) -> String,
) -> Option<PlainRecord<'a>> {
    let mut at = 0;
    let mut next = |limit: usize, allowed: fn(u16) -> bool| {
        let (text, len) = text(data.get(at..)?, limit)?;
        at += len;
        (!text.is_empty() && text.iter().all(|&unit| allowed(unit))).then_some(text)
    };
    let name = next(MAX_PLAIN_NAME, |unit| unit >= 0x20)?;
    let path = next(MAX_PLAIN_NAME, |unit| unit >= 0x20)?;
    let folder = path.strip_suffix(name.as_slice())?;
    if !folder.is_empty() && folder.last() != Some(&u16::from(b'\\')) {
        return None;
    }
    next(31, |unit| unit == 0x2E || (0x30..=0x39).contains(&unit))?;
    let size = next(10, |unit| (0x30..=0x39).contains(&unit))?
        .iter()
        .fold(0u64, |size, &unit| size * 10 + u64::from(unit - 0x30));
    let contents = slice(data, at, usize::try_from(size).ok()?)?;
    Some(PlainRecord {
        path: decode(&path),
        data: contents,
        len: at + contents.len(),
    })
}
