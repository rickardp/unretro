//! Reader for cpio archives: the old binary format in either byte order,
//! portable ASCII (`odc`), new ASCII (`newc`) and new ASCII with checksums
//! (`crc`), as described in FreeBSD cpio(5).

use crate::compat::{FastMap, String, Vec, format};
use crate::error::{Error, Result};
use crate::format::ContainerFormat;
use crate::formats::common::tar::Skipped;
use crate::formats::common::unix_mode::format_unix_mode;
use crate::limits::OutputBudget;
use crate::sanitize_archive_path;
use crate::{Container, ContainerInfo, Entry, Metadata, Timestamp};

#[cfg(feature = "edit")]
pub(crate) mod edit;

const TRAILER: &[u8] = b"TRAILER!!!";

// Larger names are treated as damage.
const MAX_NAME_SIZE: u64 = 1024 * 1024;

// Names of one file share its data, so listing them all can yield far more
// than the archive holds.
const LINK_RATIO: u64 = 1000;

const TYPE_MASK: u32 = 0o170_000;
const TYPE_DIRECTORY: u32 = 0o040_000;
const TYPE_REGULAR: u32 = 0o100_000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Variant {
    BinaryLe,
    BinaryBe,
    Odc,
    Newc,
    Crc,
}

#[derive(Clone, Copy)]
enum Field {
    Dev,
    // The other half of the device number in the new formats.
    DevMinor,
    Ino,
    Mode,
    Nlink,
    Mtime,
    NameSize,
    Size,
    Check,
}

impl Variant {
    fn at(data: &[u8]) -> Option<Self> {
        match data {
            [0xc7, 0x71, ..] => Some(Self::BinaryLe),
            [0x71, 0xc7, ..] => Some(Self::BinaryBe),
            _ => match data.get(..6)? {
                b"070701" => Some(Self::Newc),
                b"070702" => Some(Self::Crc),
                b"070707" => Some(Self::Odc),
                _ => None,
            },
        }
    }

    const fn is_new(self) -> bool {
        matches!(self, Self::Newc | Self::Crc)
    }

    const fn header_len(self) -> usize {
        match self {
            Self::BinaryLe | Self::BinaryBe => 26,
            Self::Odc => 76,
            Self::Newc | Self::Crc => 110,
        }
    }

    // Names, counted with the header, and data are padded to this.
    const fn alignment(self) -> usize {
        match self {
            Self::BinaryLe | Self::BinaryBe => 2,
            Self::Odc => 1,
            Self::Newc | Self::Crc => 4,
        }
    }

    // Offset and length of a header field.
    const fn field(self, field: Field) -> Option<(usize, usize)> {
        Some(match self {
            Self::BinaryLe | Self::BinaryBe => match field {
                Field::Dev => (2, 2),
                Field::Ino => (4, 2),
                Field::Mode => (6, 2),
                Field::Nlink => (12, 2),
                Field::Mtime => (16, 4),
                Field::NameSize => (20, 2),
                Field::Size => (22, 4),
                Field::DevMinor | Field::Check => return None,
            },
            Self::Odc => match field {
                Field::Dev => (6, 6),
                Field::Ino => (12, 6),
                Field::Mode => (18, 6),
                Field::Nlink => (36, 6),
                Field::Mtime => (48, 11),
                Field::NameSize => (59, 6),
                Field::Size => (65, 11),
                Field::DevMinor | Field::Check => return None,
            },
            Self::Newc | Self::Crc => match field {
                Field::Ino => (6, 8),
                Field::Mode => (14, 8),
                Field::Nlink => (38, 8),
                Field::Mtime => (46, 8),
                Field::Size => (54, 8),
                Field::Dev => (62, 8),
                Field::DevMinor => (70, 8),
                Field::NameSize => (94, 8),
                Field::Check => (102, 8),
            },
        })
    }

    // Zero for a field the format does not have, `None` for a damaged one.
    fn read(self, header: &[u8], field: Field) -> Option<u64> {
        let Some((at, len)) = self.field(field) else {
            return Some(0);
        };
        let raw = header.get(at..at + len)?;
        match self {
            // The more significant word comes first in either byte order.
            Self::BinaryLe | Self::BinaryBe => Some(raw.chunks_exact(2).fold(0, |value, word| {
                let word = [word[0], word[1]];
                let word = if self == Self::BinaryLe {
                    u16::from_le_bytes(word)
                } else {
                    u16::from_be_bytes(word)
                };
                (value << 16) | u64::from(word)
            })),
            Self::Odc => digits(raw, 8),
            Self::Newc | Self::Crc => digits(raw, 16),
        }
    }
}

fn digits(raw: &[u8], radix: u32) -> Option<u64> {
    raw.iter().try_fold(0u64, |value, &byte| {
        let digit = char::from(byte).to_digit(radix)?;
        Some(value * u64::from(radix) + u64::from(digit))
    })
}

// Identifies a file with several names.
type FileId = (u64, u64, u64);

struct Header {
    variant: Variant,
    id: FileId,
    mode: u32,
    nlink: u64,
    mtime: u64,
    name_size: u64,
    size: u64,
    check: u32,
}

impl Header {
    fn parse(data: &[u8]) -> Option<Self> {
        let variant = Variant::at(data)?;
        let header = data.get(..variant.header_len())?;
        let read = |field| variant.read(header, field);
        Some(Self {
            variant,
            id: (read(Field::Dev)?, read(Field::DevMinor)?, read(Field::Ino)?),
            mode: u32::try_from(read(Field::Mode)?).ok()?,
            nlink: read(Field::Nlink)?,
            mtime: read(Field::Mtime)?,
            name_size: read(Field::NameSize)?,
            size: read(Field::Size)?,
            check: u32::try_from(read(Field::Check)?).ok()?,
        })
    }

    const fn is_directory(&self) -> bool {
        self.mode & TYPE_MASK == TYPE_DIRECTORY
    }

    // Some writers leave the type out.
    const fn is_regular(&self) -> bool {
        matches!(self.mode & TYPE_MASK, TYPE_REGULAR | 0)
    }

    // The new formats store the data of a file with several names once.
    const fn lacks_linked_data(&self) -> bool {
        self.variant.is_new() && self.is_regular() && self.nlink > 1 && self.size == 0
    }
}

// The name with its terminator, and the offset of the data.
fn name_at<'a>(data: &'a [u8], pos: usize, header: &Header) -> Option<(&'a [u8], usize)> {
    if header.name_size == 0 || header.name_size > MAX_NAME_SIZE {
        return None;
    }
    let len = header.variant.header_len();
    let padded = (len + header.name_size as usize).next_multiple_of(header.variant.alignment());
    let start = pos.checked_add(len)?;
    let name = data.get(start..start.checked_add(header.name_size as usize)?)?;
    Some((name, pos.checked_add(padded)?))
}

struct Record<'a> {
    header: Header,
    name: &'a [u8],
    data: core::ops::Range<usize>,
    // May lie past the end of the input if only padding is missing.
    next: usize,
}

impl Record<'_> {
    fn is_trailer(&self) -> bool {
        self.name == TRAILER
    }
}

fn record_at(data: &[u8], pos: usize) -> Result<Record<'_>> {
    let header = data
        .get(pos..)
        .and_then(Header::parse)
        .ok_or_else(|| malformed(format_args!("invalid header at offset {pos}")))?;
    let (name, start) = name_at(data, pos, &header)
        .ok_or_else(|| malformed(format_args!("invalid name at offset {pos}")))?;
    let name = until_nul(name);
    let end = usize::try_from(header.size)
        .ok()
        .and_then(|size| start.checked_add(size))
        .filter(|&end| header.size == 0 || end <= data.len());
    let next = end.and_then(|end| {
        let size = end - start;
        start.checked_add(size.checked_next_multiple_of(header.variant.alignment())?)
    });
    let (Some(end), Some(next)) = (end, next) else {
        return Err(entry_error(
            &String::from_utf8_lossy(name),
            "data is truncated",
        ));
    };
    Ok(Record {
        header,
        name,
        // The padding of the name may be missing too.
        data: start.min(data.len())..end.min(data.len()),
        next,
    })
}

fn until_nul(bytes: &[u8]) -> &[u8] {
    let len = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    &bytes[..len]
}

fn byte_sum(data: &[u8]) -> u32 {
    data.iter()
        .fold(0, |sum, &byte| sum.wrapping_add(u32::from(byte)))
}

fn malformed(what: impl core::fmt::Display) -> Error {
    Error::invalid_format(format!("Invalid cpio archive: {what}"))
}

fn entry_error(name: &str, what: impl core::fmt::Display) -> Error {
    Error::decompression(format!("cpio entry '{name}': {what}"))
}

/// Whether `data` starts with a cpio header and a well-formed name.
#[must_use]
pub fn is_cpio_archive(data: &[u8]) -> bool {
    let Some(header) = Header::parse(data) else {
        return false;
    };
    // The binary magic is two bytes, so the name has to look like one.
    name_at(data, 0, &header).is_some_and(|(name, _)| {
        name.split_last().is_some_and(|(&end, name)| {
            let name = until_nul(name);
            end == 0 && !name.is_empty() && !name.iter().any(|&b| b < 0x20 || b == 0x7f)
        })
    }) && matches!(header.mode >> 12, 0..=2 | 4 | 6 | 8..=10 | 12)
}

struct CpioEntry {
    path: String,
    // Index into the contents. `None` until the data of a link is found.
    content: Option<usize>,
    metadata: Metadata,
}

pub struct CpioContainer {
    prefix: String,
    entries: Vec<CpioEntry>,
    contents: Vec<Vec<u8>>,
    path_index: crate::formats::PathIndex,
    empty_directories: Vec<String>,
    skipped: Option<String>,
}

struct Reader<'a> {
    data: &'a [u8],
    entries: Vec<CpioEntry>,
    contents: Vec<Vec<u8>>,
    directories: Vec<String>,
    // Members that are not listed but do occupy their folder.
    unlisted: Vec<String>,
    skipped: Skipped,
    link_budget: OutputBudget,
    // Entries of the current archive that wait for the data of a file.
    links: Vec<(usize, FileId)>,
    // `None` if the data cannot be used.
    linked: FastMap<FileId, Option<usize>>,
}

impl Reader<'_> {
    fn member(&mut self, record: Record<'_>) {
        let Record {
            header, name, data, ..
        } = record;
        let path = String::from_utf8_lossy(name).into_owned();
        if header.is_directory() {
            self.directories.push(path);
            return;
        }
        // Links, devices, FIFOs and sockets.
        if !header.is_regular() {
            self.unlisted.push(path);
            return;
        }
        let data = &self.data[data];
        let problem = if path.is_empty() || path.ends_with('/') {
            Some("the name is not that of a file")
        } else if header.size > crate::MAX_DECOMPRESSED_SIZE {
            Some("the file is too large")
        } else if header.variant == Variant::Crc && header.size != 0 {
            (byte_sum(data) != header.check).then_some("checksum mismatch")
        } else {
            None
        };
        let shared = header.variant.is_new() && header.nlink > 1 && header.size != 0;
        if let Some(problem) = problem {
            if shared {
                self.linked.insert(header.id, None);
            }
            self.skipped.note(&entry_error(&path, problem));
            self.unlisted.push(path);
            return;
        }
        let content = if header.lacks_linked_data() {
            self.links.push((self.entries.len(), header.id));
            None
        } else {
            self.contents.push(data.to_vec());
            Some(self.contents.len() - 1)
        };
        if shared {
            self.linked.insert(header.id, content);
        }
        let modified = i64::try_from(header.mtime).ok().map(Timestamp::utc);
        self.entries.push(CpioEntry {
            path,
            content,
            metadata: Metadata::new()
                .with_modified(modified)
                .with_mode(format_unix_mode(header.mode)),
        });
    }

    // Writers put the data of a file with its first or its last name.
    fn resolve_links(&mut self, complete: bool) {
        let mut empty = None;
        for (index, id) in core::mem::take(&mut self.links) {
            let found = match self.linked.get(&id) {
                Some(Some(content)) => {
                    let size = self.contents[*content].len();
                    self.link_budget
                        .charge(size, "cpio hard links")
                        .map(|()| *content)
                }
                Some(None) => Err(Error::decompression("the data of this link is damaged")),
                None if complete => Ok(*empty.get_or_insert_with(|| {
                    self.contents.push(Vec::new());
                    self.contents.len() - 1
                })),
                None => Err(Error::decompression("the data of this link is missing")),
            };
            match found {
                Ok(content) => self.entries[index].content = Some(content),
                Err(problem) => {
                    let path = &self.entries[index].path;
                    let reason = problem.message().unwrap_or("unreadable");
                    self.skipped.note(&entry_error(path, reason));
                    self.unlisted.push(path.clone());
                }
            }
        }
        self.linked = FastMap::default();
    }
}

impl CpioContainer {
    pub fn from_bytes(data: &[u8], prefix: String, _depth: u32) -> Result<Self> {
        let mut reader = Reader {
            data,
            entries: Vec::new(),
            contents: Vec::new(),
            directories: Vec::new(),
            unlisted: Vec::new(),
            skipped: Skipped::default(),
            link_budget: OutputBudget::for_input(data.len(), LINK_RATIO),
            links: Vec::new(),
            linked: FastMap::default(),
        };
        let mut pos = 0;
        let mut damaged = false;
        loop {
            let record = match record_at(data, pos) {
                Ok(record) => record,
                Err(problem) if pos == 0 => return Err(problem),
                Err(problem) => {
                    let problem = if pos >= data.len() {
                        malformed("the end record is missing")
                    } else {
                        problem
                    };
                    reader.skipped.note(&problem);
                    reader.resolve_links(false);
                    damaged = true;
                    break;
                }
            };
            pos = record.next;
            if !record.is_trailer() {
                reader.member(record);
                continue;
            }
            reader.resolve_links(true);
            // An initramfs may hold several archives, one after another.
            let rest = data.get(pos..).unwrap_or_default();
            let Some(zeros) = rest.iter().position(|&b| b != 0) else {
                break;
            };
            if !is_cpio_archive(&rest[zeros..]) {
                reader.skipped.note(&malformed(format_args!(
                    "the {} bytes from offset {} on are not part of it",
                    rest.len() - zeros,
                    pos + zeros
                )));
                break;
            }
            pos += zeros;
        }

        let Reader {
            mut entries,
            contents,
            directories,
            unlisted,
            skipped,
            ..
        } = reader;
        entries.retain(|entry| entry.content.is_some());
        entries.sort_by(|a, b| a.path.cmp(&b.path));
        let path_index =
            crate::formats::PathIndex::new(entries.iter().map(|entry| entry.path.as_str()));
        // What follows damage may lie in any folder.
        let empty_directories = if damaged {
            Vec::new()
        } else {
            crate::formats::empty_directories(
                &directories,
                entries
                    .iter()
                    .map(|entry| &entry.path)
                    .chain(&unlisted)
                    .map(String::as_str),
            )
        };
        let skipped = skipped.into_message().map(|problem| {
            if damaged {
                format!("{problem}; empty folders are not listed")
            } else {
                problem
            }
        });
        Ok(Self {
            prefix,
            entries,
            contents,
            path_index,
            empty_directories,
            skipped,
        })
    }

    fn data(&self, entry: &CpioEntry) -> &[u8] {
        entry.content.map_or(&[], |i| self.contents[i].as_slice())
    }
}

impl Container for CpioContainer {
    fn prefix(&self) -> &str {
        &self.prefix
    }

    fn visit(&self, visitor: &mut dyn FnMut(&Entry<'_>) -> Result<bool>) -> Result<()> {
        for entry in &self.entries {
            let path = format!("{}/{}", self.prefix, sanitize_archive_path(&entry.path));
            let entry =
                Entry::new(&path, &self.prefix, self.data(entry)).with_metadata(&entry.metadata);
            visitor(&entry)?;
        }
        Ok(())
    }

    fn empty_directories(&self) -> &[String] {
        &self.empty_directories
    }

    fn skipped_entries(&self) -> Option<String> {
        self.skipped.clone()
    }

    fn info(&self) -> ContainerInfo {
        ContainerInfo {
            path: self.prefix.clone(),
            format: ContainerFormat::Cpio,
            entry_count: Some(self.entries.len()),
        }
    }

    fn get_file(&self, path: &str) -> Option<&[u8]> {
        self.path_index
            .find(path)
            .map(|index| self.data(&self.entries[index]))
    }

    #[cfg(any(feature = "macintosh", feature = "dos"))]
    fn sibling_key(&self, path: &str) -> String {
        self.path_index.key(path)
    }
}

#[cfg(test)]
mod tests;
