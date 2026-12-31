// The three layouts before 1.12, described in docs/inno/early.md.

use super::super::listing::{Decoded, le16, le32, le32_size, slice};
use super::blocks::unzip;
use super::chunk::{Checksum, Method};
use super::locate;
use super::names::{member_path, uninstaller_path};
use super::records::{Location, file_time};
use crate::Timestamp;
use crate::compat::{Cow, String, Vec, format};
use crate::formats::common::zlib::adler32;

const IS_MAGIC: &[u8; 6] = b"IS\x01\x1A\x01\x20";
const I108_MAGIC: &[u8; 8] = b"i108h16\x1A";
const I109_MAGIC: &[u8; 8] = b"i109-32\x1A";
const TABLE_MAGIC: &[u8; 12] = b"rDlPtSVx\x87eVx";
const TABLE_LEN: usize = 40;
// How much of a program is searched for the table.
const SEARCHED: usize = 256 * 1024;

const STREAM_HEAD: usize = 16;
const MAX_HEADER: usize = 1024;
const DAMAGED: &str = "is damaged";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Is,
    I108,
    I109,
}

// Made by versions that were never found.
fn is_unknown(data: &[u8]) -> bool {
    matches!(
        data,
        [
            b'i',
            b'1',
            b'1',
            b'0' | b'1',
            b'h' | b'-',
            b'1' | b'3',
            b'6' | b'2',
            0x1A,
            ..
        ]
    )
}

// A header in a file of its own.
pub(super) fn at_start(data: &[u8]) -> Option<locate::Kind> {
    if data.starts_with(IS_MAGIC) {
        return is_files(data).map(|_| locate::Kind::Early(Kind::Is));
    }
    if data.starts_with(I108_MAGIC) {
        return Stream::at(data, I108_MAGIC.len()).map(|_| locate::Kind::Early(Kind::I108));
    }
    is_unknown(data).then_some(locate::Kind::Unknown)
}

pub(super) fn in_program(data: &[u8]) -> Option<locate::Header> {
    let searched = &data[..data.len().min(SEARCHED)];
    let mut from = 0;
    while let Some(found) = searched[from..]
        .iter()
        .position(|&byte| byte == TABLE_MAGIC[0])
    {
        let at = from + found;
        from = at + 1;
        if !searched[at..].starts_with(TABLE_MAGIC) {
            continue;
        }
        let header = slice(data, at, TABLE_LEN).and_then(|table| header_of(data, table));
        if header.is_some() {
            return header;
        }
    }
    None
}

fn header_of(data: &[u8], table: &[u8]) -> Option<locate::Header> {
    let start = le32_size(table, 32)?;
    let chunks = le32_size(table, 36)?;
    if le32_size(table, 12)? > data.len() || chunks > data.len() {
        return None;
    }
    let identifier = data.get(start..)?;
    let kind = if identifier.starts_with(I109_MAGIC) {
        locate::Kind::Early(Kind::I109)
    } else if is_unknown(identifier) {
        locate::Kind::Unknown
    } else {
        return None;
    };
    Some(locate::Header {
        kind,
        start,
        chunks: Some(chunks).filter(|&chunks| chunks != 0),
        external: false,
    })
}

// A length byte and text in a field of `size` bytes.
fn short_string(data: &[u8], at: usize, size: usize) -> Option<&[u8]> {
    let (&len, text) = slice(data, at, size)?.split_first()?;
    text.get(..usize::from(len))
}

fn dos_time(data: &[u8], at: usize) -> Option<Timestamp> {
    Timestamp::from_dos(le16(data, at + 2)?, le16(data, at)?)
}

// The file records of the `IS` layout, whose tables fill `data` exactly.
fn is_files(data: &[u8]) -> Option<&[u8]> {
    let count = |at| le16(data, at).map(usize::from);
    let [directories, files, icons, registry] =
        [count(296)?, count(298)?, count(300)?, count(304)?];
    let start = 306 + directories * 48;
    let end = start + files * 95;
    let total = end + icons * 289 + registry * 310;
    // The size of what the other count stands for is not known.
    let fits = if count(302)? == 0 {
        data.len() == total
    } else {
        data.len() > total
    };
    let strings_fit = [(6, 64), (70, 64), (134, 64), (198, 48), (246, 48)]
        .iter()
        .all(|&(at, size)| short_string(data, at, size).is_some());
    data.get(start..end).filter(|_| fits && strings_fit)
}

fn is_path(raw: &[u8]) -> String {
    let name = super::super::listing::decode_name(raw);
    let directory = [("%a\\", "app"), ("%w\\", "win"), ("%s\\", "sys")];
    let name = directory
        .iter()
        .find_map(|(short, long)| Some(format!("{long}\\{}", name.strip_prefix(short)?)))
        .unwrap_or(name);
    super::super::listing::clean_path(&name)
}

// The fields that `i108` and `IS` have in common, from the path on.
fn dos_file(record: &[u8], start: usize, path: usize) -> Option<Location> {
    Some(Location {
        slices: Some((0, 0)),
        modified: dos_time(record, path + 64),
        ..zlib_file(record, start, path + 76)?
    })
}

fn zlib_file(record: &[u8], start: usize, sizes: usize) -> Option<Location> {
    Some(Location {
        slices: None,
        start: u64::from(le32(record, start)?),
        offset: 0,
        size: u64::from(le32(record, sizes)?),
        packed: u64::from(le32(record, sizes + 4)?),
        checksum: Checksum::Adler32(le32(record, sizes + 8)?),
        modified: None,
        method: Method::Zlib,
        filter: None,
        encrypted: false,
    })
}

// Files with the numbers of their locations, and those.
pub(super) type Files = (Vec<(String, u32)>, Vec<Location>);

pub(super) fn read(data: &[u8], header: &locate::Header, kind: Kind) -> Decoded<Files> {
    let mut paths = Vec::new();
    let mut locations = Vec::new();
    let mut add = |path: Option<String>, location: Option<Location>| -> Decoded<()> {
        let number = u32::try_from(locations.len()).map_err(|_| DAMAGED)?;
        paths.push((path.ok_or(DAMAGED)?, number));
        locations.push(location.ok_or(DAMAGED)?);
        Ok(())
    };
    match kind {
        Kind::Is => {
            for record in is_files(data).ok_or(DAMAGED)?.chunks_exact(95) {
                add(
                    short_string(record, 6, 64).map(is_path),
                    dos_file(record, 2, 6),
                )?;
            }
        }
        Kind::I108 => {
            let [files, _] = streams(data, I108_MAGIC.len(), 288, 2, 304, [94, 0])?;
            for record in &files {
                add(
                    short_string(record, 4, 64).map(constant_path),
                    dos_file(record, 0, 4),
                )?;
            }
        }
        Kind::I109 => {
            // Chunks after the header end the chain.
            let end = header
                .chunks
                .filter(|&chunks| chunks > header.start)
                .unwrap_or(data.len());
            let start = header.start + I109_MAGIC.len();
            let [files, places] = streams(&data[..end], start, 384, 4, 416, [95, 12])?;
            for (record, place) in files.iter().zip(&places) {
                let slices = || {
                    let first = le32(place, 0)?.checked_sub(1)?;
                    let last = le32(place, 4)?.checked_sub(1)?;
                    (first <= last).then_some((first, last))
                };
                let location = zlib_file(record, 0, 80).and_then(|location| {
                    let time = record.get(64..)?.first_chunk()?;
                    Some(Location {
                        slices: slices(),
                        start: u64::from(le32(place, 8)?),
                        modified: file_time(u64::from_le_bytes(*time)).map(|time| Timestamp {
                            local: true,
                            ..time
                        }),
                        ..location
                    })
                });
                add(short_string(record, 0, 64).map(constant_path), location)?;
            }
        }
    }
    Ok((paths, locations))
}

fn constant_path(raw: &[u8]) -> String {
    if raw.is_empty() {
        return uninstaller_path(None);
    }
    member_path(&super::super::listing::decode_name(raw))
}

// One item of the chains of `i108` and `i109`.
struct Stream<'a> {
    // `None` if it is stored.
    packed: Option<&'a [u8]>,
    stored: &'a [u8],
    size: usize,
    checksum: u32,
    end: usize,
}

impl<'a> Stream<'a> {
    fn at(data: &'a [u8], start: usize) -> Option<Self> {
        let head = slice(data, start, STREAM_HEAD)?;
        if le32(head, 0)? != adler32(&head[4..]) {
            return None;
        }
        let size = le32_size(head, 8)?;
        let is_packed = le32(head, 4)? != u32::MAX;
        let len = if is_packed { le32_size(head, 4)? } else { size };
        let body = slice(data, start + STREAM_HEAD, len)?;
        Some(Self {
            packed: is_packed.then_some(body),
            stored: body,
            size,
            checksum: le32(head, 12)?,
            end: start + STREAM_HEAD + len,
        })
    }

    // Only for small ones.
    fn read(&self) -> Decoded<Cow<'a, [u8]>> {
        let data = match self.packed {
            Some(packed) => Cow::Owned(unzip(packed, self.size, self.size)?),
            None => Cow::Borrowed(self.stored),
        };
        if data.len() != self.size || adler32(&data) != self.checksum {
            return Err(DAMAGED);
        }
        Ok(data)
    }
}

// The records of the wanted sizes in the chain from `start` on, as many as the
// header at its beginning says; a size of 0 means that there are none.
fn streams(
    data: &[u8],
    start: usize,
    counts: usize,
    count_size: usize,
    license: usize,
    sizes: [usize; 2],
) -> Decoded<[Vec<Cow<'_, [u8]>>; 2]> {
    let first = Stream::at(data, start)
        .filter(|stream| stream.size <= MAX_HEADER)
        .ok_or(DAMAGED)?;
    let header = first.read()?;
    let files = match count_size {
        2 => le16(&header, counts + 2).map(u32::from),
        _ => le32(&header, counts + 4),
    }
    .and_then(|count| usize::try_from(count).ok())
    .ok_or(DAMAGED)?;
    let mut skip_text = le32(&header, license).ok_or(DAMAGED)? != 0;

    let mut found = [Vec::new(), Vec::new()];
    let mut at = first.end;
    while at < data.len() {
        let Some(stream) = Stream::at(data, at) else {
            break;
        };
        at = stream.end;
        if core::mem::take(&mut skip_text) || stream.size == 0 {
            continue;
        }
        if let Some(index) = sizes.iter().position(|&size| size == stream.size) {
            found[index].push(stream.read()?);
        }
    }
    let complete = found
        .iter()
        .zip(sizes)
        .all(|(found, size)| size == 0 || found.len() == files);
    if complete { Ok(found) } else { Err(DAMAGED) }
}
