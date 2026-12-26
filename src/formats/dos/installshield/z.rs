//! `InstallShield` 1 to 3 compressed library (`.Z`) reader.
//!
//! Also reads the single-file relatives of the format: `TSComp` archives and
//! the `_INST*.EX_` files that hold the setup engine. Written from the format
//! description in `docs/installshield/z-archive.md`.

use crate::compat::{Cow, FastMap, String, Vec, format};
use crate::error::{Error, Result};
use crate::limits::OutputBudget;
use crate::{Container, ContainerFormat, ContainerInfo, Entry, Metadata, Timestamp};

use super::dcl::{self, explode};

const LIBRARY_MAGIC: [u8; 5] = [0x13, 0x5D, 0x65, 0x8C, 0x3A];
const TSCOMP_MAGIC: [u8; 8] = [0x65, 0x5D, 0x13, 0x8C, 0x08, 0x01, 0x03, 0x00];
const ENGINE_MAGIC: [u8; 6] = [0x2A, 0xAB, 0x79, 0xD8, 0x00, 0x01];

// Data starts here in every volume.
const HEADER_SIZE: usize = 255;
const DIRECTORY_RECORD: usize = 11;
const FILE_RECORD: usize = 43;
const MAX_DIRECTORY_NAME: usize = 1024;

const HEADER_SPLIT: u16 = 0x0001;
const FILE_STORED: u16 = 0x0010;
const FILE_DELETED: u16 = 0x0020;

// Volumes looked for past a missing one while the size of the set is unknown.
const MAX_GAP: u8 = 8;
const MAX_ENGINE_MEMBERS: u16 = 64;

// A copy of 518 bytes takes at least 22 bits, which is less than this.
pub(super) const OUTPUT_RATIO: u64 = 256;

pub(super) fn slice(data: &[u8], at: usize, len: usize) -> Option<&[u8]> {
    data.get(at..at.checked_add(len)?)
}

pub(super) fn le16(data: &[u8], at: usize) -> Option<u16> {
    let bytes = data.get(at..)?.first_chunk()?;
    Some(u16::from_le_bytes(*bytes))
}

pub(super) fn le32(data: &[u8], at: usize) -> Option<u32> {
    let bytes = data.get(at..)?.first_chunk()?;
    Some(u32::from_le_bytes(*bytes))
}

// A 32-bit offset or size.
pub(super) fn le32_size(data: &[u8], at: usize) -> Option<usize> {
    usize::try_from(le32(data, at)?).ok()
}

// Windows-1252 from 0x80 to 0x9F; 0 where it assigns nothing.
const WINDOWS_1252: [u16; 32] = [
    0x20AC, 0, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021, 0x02C6, 0x2030, 0x0160, 0x2039,
    0x0152, 0, 0x017D, 0, 0, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014, 0x02DC,
    0x2122, 0x0161, 0x203A, 0x0153, 0, 0x017E, 0x0178,
];

// The code page is not recorded. Names with bytes that Windows-1252 does not
// assign are taken for DOS ones.
pub(super) fn decode_name(raw: &[u8]) -> String {
    let windows: Option<String> = raw
        .iter()
        .map(|&byte| match byte {
            0x80..=0x9F => char::from_u32(u32::from(WINDOWS_1252[usize::from(byte - 0x80)]))
                .filter(|&c| c != '\0'),
            _ => Some(char::from(byte)),
        })
        .collect();
    windows.unwrap_or_else(|| crate::formats::dos::arj::decode_cp437(raw))
}

// `path`, which has `\` separators, as a relative path safe to join.
pub(super) fn clean_path(path: &str) -> String {
    let parts: Vec<&str> = path
        .split(['\\', '/'])
        .filter(|part| !part.is_empty() && *part != ".")
        .collect();
    if parts.is_empty() {
        return String::from("_");
    }
    crate::sanitize_archive_path(&parts.join("/")).into_owned()
}

pub(super) struct Member {
    pub path: String,
    pub data: Vec<u8>,
    pub method: &'static str,
    pub modified: Option<Timestamp>,
}

// Decoded members, and why others are missing.
pub(super) struct Listing {
    members: Vec<Member>,
    budget: OutputBudget,
    problems: usize,
    first_problem: String,
}

impl Listing {
    pub(super) fn new(input_len: usize) -> Self {
        Self {
            members: Vec::new(),
            budget: OutputBudget::for_input(input_len, OUTPUT_RATIO),
            problems: 0,
            first_problem: String::new(),
        }
    }

    pub(super) fn add(&mut self, member: Member) {
        self.members.push(member);
    }

    pub(super) fn note(&mut self, problem: impl FnOnce() -> String) {
        if self.problems == 0 {
            self.first_problem = problem();
        }
        self.problems += 1;
    }

    pub(super) fn skip(&mut self, path: &str, why: &str) {
        self.note(|| format!("'{path}' {why}"));
    }

    // Bytes that may still be decoded.
    pub(super) fn allowance(&self) -> usize {
        usize::try_from(self.budget.remaining()).unwrap_or(usize::MAX)
    }

    pub(super) fn charge(&mut self, bytes: usize) -> Decoded<()> {
        self.budget.charge(bytes, "").map_err(|_| OVER_BUDGET)
    }

    pub(super) fn finish(self) -> Members {
        let index = crate::formats::build_path_index(
            self.members
                .iter()
                .enumerate()
                .map(|(index, member)| (index, &member.path)),
        );
        let skipped = match self.problems {
            0 => None,
            1 => Some(self.first_problem),
            more => Some(format!("{} (and {} more)", self.first_problem, more - 1)),
        };
        Members {
            members: self.members,
            index,
            skipped,
        }
    }
}

pub(super) struct Members {
    members: Vec<Member>,
    index: FastMap<String, usize>,
    pub skipped: Option<String>,
}

impl Members {
    pub(super) fn len(&self) -> usize {
        self.members.len()
    }

    pub(super) fn visit(
        &self,
        prefix: &str,
        visitor: &mut dyn FnMut(&Entry<'_>) -> Result<bool>,
    ) -> Result<()> {
        for member in &self.members {
            let path = format!("{prefix}/{}", member.path);
            let metadata = Metadata::new()
                .with_compression_method(member.method)
                .with_modified(member.modified);
            let entry = Entry::new(&path, prefix, &member.data).with_metadata(&metadata);
            if !visitor(&entry)? {
                break;
            }
        }
        Ok(())
    }

    pub(super) fn get(&self, path: &str) -> Option<&[u8]> {
        let index = *self.index.get(&path.to_lowercase())?;
        Some(&self.members.get(index)?.data)
    }
}

pub(super) type Decoded<T> = core::result::Result<T, &'static str>;

pub(super) const OVER_BUDGET: &str = "exceeds the size budget for this archive";
pub(super) const NO_MEMORY: &str = "cannot be allocated";
const OUT_OF_BOUNDS: &str = "has data outside the archive";

pub(super) fn copy_of(data: &[u8]) -> Decoded<Vec<u8>> {
    let mut copy = Vec::new();
    copy.try_reserve_exact(data.len()).map_err(|_| NO_MEMORY)?;
    copy.extend_from_slice(data);
    Ok(copy)
}

// Decodes a DCL stream whose output must have `size` bytes.
fn explode_exact(packed: &[u8], size: usize) -> Decoded<Vec<u8>> {
    if packed.is_empty() && size == 0 {
        return Ok(Vec::new());
    }
    if size as u64 > (packed.len() as u64) * OUTPUT_RATIO + 518 {
        return Err("declares an impossible size");
    }
    let out = explode(packed, size)?;
    if out.len() != size {
        return Err("is shorter than declared");
    }
    Ok(out)
}

// =============================================================================
// Compressed library
// =============================================================================

#[derive(Clone, Copy)]
struct Header {
    encrypted: bool,
    split: bool,
    files: u16,
    total: u32,
    volumes: u8,
    number: u8,
    directories: u16,
    directory_at: usize,
    directory_size: usize,
    file_at: usize,
    file_size: usize,
}

impl Header {
    // `None` as well if a table does not fit the file or its own count.
    fn read(data: &[u8]) -> Option<Self> {
        if data.len() < HEADER_SIZE || !data.starts_with(&LIBRARY_MAGIC) {
            return None;
        }
        let split = le16(data, 10)? & HEADER_SPLIT != 0;
        let header = Self {
            encrypted: data[9] != 0,
            split,
            files: le16(data, 12)?,
            total: le32(data, 18)?,
            volumes: data[30],
            number: if split { data[31].max(1) } else { 0 },
            directory_at: le32_size(data, 41)?,
            directory_size: le32_size(data, 45)?,
            directories: le16(data, 49)?,
            file_at: le32_size(data, 51)?,
            file_size: le32_size(data, 55)?,
        };
        slice(data, header.directory_at, header.directory_size)?;
        slice(data, header.file_at, header.file_size)?;
        (header.directory_at >= HEADER_SIZE
            && header.file_at >= header.directory_at.checked_add(header.directory_size)?
            && header.directory_size >= usize::from(header.directories) * DIRECTORY_RECORD
            && header.file_size >= usize::from(header.files) * FILE_RECORD)
            .then_some(header)
    }
}

/// Whether a file that starts with `head` can be a volume of a library.
pub(crate) fn starts_volume(head: &[u8]) -> bool {
    head.starts_with(&LIBRARY_MAGIC)
}

struct Volume<'a> {
    header: Header,
    data: Cow<'a, [u8]>,
}

// `base.N` as `base` and N.
fn volume_name(name: &str) -> Option<(&str, u8)> {
    let (base, extension) = name.rsplit_once('.')?;
    let plain = !extension.starts_with('0') && extension.bytes().all(|b| b.is_ascii_digit());
    Some((base, extension.parse().ok().filter(|_| plain)?))
}

fn read_volumes<'a>(
    data: &'a [u8],
    own: Header,
    name: &str,
    sibling: &dyn Fn(&str) -> Option<Vec<u8>>,
    consumed: &mut Vec<String>,
) -> Vec<Volume<'a>> {
    let mut volumes = Vec::new();
    let base = volume_name(name)
        .filter(|&(_, number)| own.split && number == own.number)
        .map(|(base, _)| base);
    if let Some(base) = base {
        // Only volume 1 tells how many there are.
        let mut last = if own.number == 1 { own.volumes } else { 0 };
        let mut missed = 0;
        for number in 1..=u8::MAX {
            let past_end = if last > 0 {
                number > last
            } else {
                missed == MAX_GAP && number > own.number
            };
            if past_end {
                break;
            }
            if number == own.number {
                missed = 0;
                continue;
            }
            let name = format!("{base}.{number}");
            let found = sibling(&name).and_then(|data| {
                let header = Header::read(&data)?;
                let same = header.split
                    && header.number == number
                    && header.total == own.total
                    && header.files == own.files;
                same.then_some(Volume {
                    header,
                    data: Cow::Owned(data),
                })
            });
            let Some(volume) = found else {
                missed = (missed + 1).min(MAX_GAP);
                continue;
            };
            missed = 0;
            if number == 1 {
                last = volume.header.volumes;
            }
            consumed.push(name);
            volumes.push(volume);
        }
    }
    let at = volumes.partition_point(|volume| volume.header.number < own.number);
    volumes.insert(
        at,
        Volume {
            header: own,
            data: Cow::Borrowed(data),
        },
    );
    volumes
}

struct FileRecord<'a> {
    directory: usize,
    name: &'a [u8],
    flags: u16,
    size: usize,
    packed: usize,
    offset: usize,
    first: u8,
    last: u8,
    modified: Option<Timestamp>,
}

impl<'a> FileRecord<'a> {
    // Reads the record at the start of `table`, giving its length as well.
    fn read(table: &'a [u8]) -> Option<(Self, usize)> {
        let name_len = usize::from(*table.get(29)?);
        let len = usize::from(le16(table, 23)?);
        if len < name_len + 31 || len > table.len() {
            return None;
        }
        let record = Self {
            last: table[0],
            directory: usize::from(le16(table, 1)?),
            size: le32_size(table, 3)?,
            packed: le32_size(table, 7)?,
            offset: le32_size(table, 11)?,
            modified: Timestamp::from_dos(le16(table, 15)?, le16(table, 17)?),
            flags: le16(table, 25)?,
            first: table[28],
            name: &table[30..30 + name_len],
        };
        Some((record, len))
    }

    // The stored bytes of the file, joined if they are spread over volumes.
    fn collect<'v>(&self, volumes: &'v [Volume<'_>]) -> Decoded<Cow<'v, [u8]>> {
        let split = volumes.iter().any(|volume| volume.header.split);
        let (first, last) = if split {
            (self.first, self.last)
        } else {
            (0, 0)
        };
        if split && first == 0 {
            return Err("is in a later volume, but volume 1 is not available");
        }
        let mut joined: Cow<'v, [u8]> = Cow::Borrowed(&[]);
        for number in first..=last {
            let volume = volumes
                .iter()
                .find(|volume| volume.header.number == number)
                .ok_or("is in a volume that is not available")?;
            let start = if number == first {
                self.offset
            } else {
                HEADER_SIZE
            };
            let area = volume
                .data
                .get(start.max(HEADER_SIZE)..volume.header.directory_at)
                .filter(|_| start >= HEADER_SIZE)
                .ok_or(OUT_OF_BOUNDS)?;
            let piece = &area[..area.len().min(self.packed - joined.len())];
            if joined.is_empty() {
                joined = Cow::Borrowed(piece);
            } else {
                let joined = joined.to_mut();
                joined.try_reserve(piece.len()).map_err(|_| NO_MEMORY)?;
                joined.extend_from_slice(piece);
            }
        }
        if joined.len() != self.packed {
            return Err(OUT_OF_BOUNDS);
        }
        Ok(joined)
    }

    fn read_data(&self, volumes: &[Volume<'_>], listing: &mut Listing) -> Decoded<Vec<u8>> {
        // Charged ahead of decoding, since records can share their data.
        listing.charge(self.packed.saturating_add(self.size))?;
        let packed = self.collect(volumes)?;
        if self.flags & FILE_STORED == 0 {
            return explode_exact(&packed, self.size);
        }
        if self.size != self.packed {
            return Err("is stored, but declares two sizes");
        }
        copy_of(&packed)
    }
}

// Names of the directories, `None` for one that is too long. Ends early if
// the table is damaged.
fn read_directories<'a>(table: &'a [u8], header: &Header) -> Vec<Option<&'a [u8]>> {
    let mut rest = table;
    let mut names = Vec::new();
    for _ in 0..header.directories {
        let record = (|| {
            let len = usize::from(le16(rest, 2)?);
            let name_len = usize::from(le16(rest, 4)?);
            let name = slice(rest, 6, name_len)?;
            (len >= name_len + 7).then_some((name, rest.get(len..)?))
        })();
        let Some((name, after)) = record else {
            break;
        };
        names.push(Some(name).filter(|name| name.len() <= MAX_DIRECTORY_NAME));
        rest = after;
    }
    names
}

fn read_library(volumes: &[Volume<'_>], listing: &mut Listing) {
    // Volume 1 is written last, so only its tables are complete. Without it
    // the latest volume knows most.
    let Some(volume) = volumes
        .iter()
        .find(|volume| volume.header.number <= 1)
        .or(volumes.last())
    else {
        return;
    };
    let header = &volume.header;
    let table = |at, len| slice(&volume.data, at, len).unwrap_or_default();
    let directories = read_directories(table(header.directory_at, header.directory_size), header);
    let mut rest = table(header.file_at, header.file_size);
    for index in 0..header.files {
        let Some((record, len)) = FileRecord::read(rest) else {
            listing.note(|| format!("the file list is damaged at file {}", index + 1));
            break;
        };
        rest = &rest[len..];
        if record.flags & FILE_DELETED != 0 {
            continue;
        }
        let name = decode_name(record.name);
        let Some(&Some(directory)) = directories.get(record.directory) else {
            listing.skip(
                &clean_path(&name),
                "is in a directory with a damaged record",
            );
            continue;
        };
        if listing.charge(directory.len()).is_err() {
            listing.skip(&clean_path(&name), OVER_BUDGET);
            continue;
        }
        let path = clean_path(&format!("{}\\{name}", decode_name(directory)));
        if header.encrypted {
            listing.skip(&path, "is encrypted, which is not supported");
            continue;
        }
        match record.read_data(volumes, listing) {
            Ok(data) => listing.add(Member {
                path,
                data,
                method: if record.flags & FILE_STORED == 0 {
                    "dcl-implode"
                } else {
                    "stored"
                },
                modified: record.modified,
            }),
            Err(why) => listing.skip(&path, why),
        }
    }
}

// =============================================================================
// TSComp and _INST*.EX_
// =============================================================================

fn read_tscomp(data: &[u8], listing: &mut Listing) {
    let mut at = 13;
    loop {
        let header = (|| {
            let rest = data.get(at..)?;
            let name_len = usize::from(*rest.get(15)?);
            (rest[0] == 0x12).then_some(())?;
            let name = slice(rest, 16, name_len)?;
            Some((rest, name, le32_size(rest, 1)?, le32_size(rest, 5)?))
        })();
        let Some((rest, name, packed, next)) = header else {
            listing.note(|| format!("the member record at {at} is damaged"));
            return;
        };
        let path = clean_path(&decode_name(name));
        let start = at + 17 + name.len();
        let Some(stream) = slice(data, start, packed) else {
            listing.skip(&path, OUT_OF_BOUNDS);
            return;
        };
        // The size of the file is not recorded.
        let limit = listing.allowance();
        let read = explode(stream, limit)
            .map_err(|why| {
                if why == dcl::TOO_LONG {
                    OVER_BUDGET
                } else {
                    why
                }
            })
            .and_then(|out| {
                listing.charge(out.len())?;
                Ok(out)
            });
        match read {
            Ok(out) => listing.add(Member {
                path,
                data: out,
                method: "dcl-implode",
                modified: le16(rest, 9)
                    .zip(le16(rest, 11))
                    .and_then(|(date, time)| Timestamp::from_dos(date, time)),
            }),
            Err(why) => listing.skip(&path, why),
        }
        if next == 0 {
            return;
        }
        if next < start + packed {
            listing.note(|| format!("the member record at {at} is damaged"));
            return;
        }
        at = next;
    }
}

fn read_engine(data: &[u8], listing: &mut Listing) {
    let mut at = 82;
    for index in 0..le16(data, 78).unwrap_or(0) {
        let record = (|| {
            let name_len = usize::from(le16(data, at + 20)?);
            let name = slice(data, at + 22, name_len)?;
            let second_len = usize::from(le16(data, at + 22 + name_len)?);
            slice(data, at + 24 + name_len, second_len)?;
            let end = at + 24 + name_len + second_len;
            let (offset, packed) = (le32_size(data, at)?, le32_size(data, at + 4)?);
            Some((name, offset, packed, le32_size(data, at + 8)?, end))
        })();
        let Some((name, offset, packed, size, end)) = record else {
            listing.note(|| format!("the file list is damaged at file {}", index + 1));
            return;
        };
        at = end;
        let path = clean_path(&decode_name(name));
        let read = listing
            .charge(packed.saturating_add(size))
            .and_then(|()| slice(data, offset, packed).ok_or(OUT_OF_BOUNDS))
            .and_then(|stream| explode_exact(stream, size));
        match read {
            Ok(data) => listing.add(Member {
                path,
                data,
                method: "dcl-implode",
                modified: None,
            }),
            Err(why) => listing.skip(&path, why),
        }
    }
}

fn is_tscomp(data: &[u8]) -> bool {
    data.starts_with(&TSCOMP_MAGIC) && matches!(data.get(8), Some(1 | 2)) && data.len() > 13
}

fn is_engine(data: &[u8]) -> bool {
    data.starts_with(&ENGINE_MAGIC)
        && le16(data, 78).is_some_and(|count| (1..=MAX_ENGINE_MEMBERS).contains(&count))
}

/// Check if data is an `InstallShield` compressed library or one of its
/// single-file relatives. Unix `compress` files, also called `.Z`, are not.
#[must_use]
pub fn is_installshield_z(data: &[u8]) -> bool {
    let library = data.len() >= HEADER_SIZE
        && data.starts_with(&LIBRARY_MAGIC)
        && (data[5..8] == [1, 2, 0] || Header::read(data).is_some());
    library || is_tscomp(data) || is_engine(data)
}

/// Position of the file `name` in a set that another file, which `has_file`
/// finds, is read through; `None` for a file to be opened on its own.
#[must_use]
pub fn volume_position(name: &str, data: &[u8], has_file: &dyn Fn(&str) -> bool) -> Option<usize> {
    let header = Header::read(data)?;
    let (base, number) = volume_name(name)?;
    let earlier = header.split
        && header.number == number
        && (1..number).any(|earlier| has_file(&format!("{base}.{earlier}")));
    earlier.then_some(usize::from(number))
}

/// Read-only `InstallShield` compressed library.
pub struct InstallShieldZContainer {
    prefix: String,
    members: Members,
    consumed: Vec<String>,
}

impl InstallShieldZContainer {
    /// Open the archive in `data`, which is called `name`. `sibling` is asked
    /// for the other files of the set by name, in the same directory as `name`.
    ///
    /// # Errors
    ///
    /// Fails if `data` is not an `InstallShield` compressed library or `depth` is zero.
    pub fn from_bytes_with_siblings(
        data: &[u8],
        prefix: String,
        depth: u32,
        name: &str,
        sibling: &dyn Fn(&str) -> Option<Vec<u8>>,
    ) -> Result<Self> {
        if depth == 0 {
            return Err(Error::MaxDepthExceeded);
        }
        if !is_installshield_z(data) {
            return Err(Error::invalid_format("Not an InstallShield archive"));
        }
        let mut consumed = Vec::new();
        let listing = if is_tscomp(data) {
            let mut listing = Listing::new(data.len());
            read_tscomp(data, &mut listing);
            listing
        } else if is_engine(data) {
            let mut listing = Listing::new(data.len());
            read_engine(data, &mut listing);
            listing
        } else {
            let header = Header::read(data).ok_or_else(|| {
                Error::invalid_format("InstallShield archive with a damaged or truncated file list")
            })?;
            let volumes = read_volumes(data, header, name, sibling, &mut consumed);
            let input = volumes
                .iter()
                .fold(0usize, |sum, volume| sum.saturating_add(volume.data.len()));
            let mut listing = Listing::new(input);
            read_library(&volumes, &mut listing);
            listing
        };
        Ok(Self {
            prefix,
            members: listing.finish(),
            consumed,
        })
    }

    // Names, as passed to `sibling`, of the files that were used.
    pub(crate) fn consumed_siblings(&self) -> &[String] {
        &self.consumed
    }
}

impl Container for InstallShieldZContainer {
    fn prefix(&self) -> &str {
        &self.prefix
    }

    fn visit(&self, visitor: &mut dyn FnMut(&Entry<'_>) -> Result<bool>) -> Result<()> {
        self.members.visit(&self.prefix, visitor)
    }

    fn skipped_entries(&self) -> Option<String> {
        self.members.skipped.clone()
    }

    fn info(&self) -> ContainerInfo {
        ContainerInfo {
            path: self.prefix.clone(),
            format: ContainerFormat::InstallShieldZ,
            entry_count: Some(self.members.len()),
        }
    }

    fn get_file(&self, path: &str) -> Option<&[u8]> {
        self.members.get(path)
    }
}

#[cfg(test)]
mod tests;
