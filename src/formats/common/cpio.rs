//! Reader for cpio archives: the old binary format in either byte order,
//! portable ASCII (`odc`), new ASCII (`newc`) and new ASCII with checksums
//! (`crc`), as described in FreeBSD cpio(5).

use core::ops::Range;

use crate::compat::{Arc, Cow, FastMap, String, Vec, format};
use crate::error::{Error, Result};
use crate::format::ContainerFormat;
use crate::formats::common::input::{Input, Locked};
use crate::formats::common::pieces::Passing;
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

const MAX_HEADER_LEN: usize = 110;

// Data that is only looked at is read in pieces of this size.
const PIECE: usize = 64 * 1024;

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
            Self::Newc | Self::Crc => MAX_HEADER_LEN,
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

// Where the name with its terminator lies, and the offset of the data.
fn name_at(pos: usize, header: &Header) -> Option<(Range<usize>, usize)> {
    if header.name_size == 0 || header.name_size > MAX_NAME_SIZE {
        return None;
    }
    let len = header.variant.header_len();
    let padded = (len + header.name_size as usize).next_multiple_of(header.variant.alignment());
    let start = pos.checked_add(len)?;
    let end = start.checked_add(header.name_size as usize)?;
    Some((start..end, pos.checked_add(padded)?))
}

struct Record<'a> {
    header: Header,
    name: Cow<'a, [u8]>,
    data: Range<usize>,
    // May lie past the end of the input if only padding is missing.
    next: usize,
}

impl Record<'_> {
    fn is_trailer(&self) -> bool {
        *self.name == *TRAILER
    }
}

// A header with its name, and where they and the data begin.
struct Head<'a> {
    pos: usize,
    header: Header,
    // With the terminator.
    name: Cow<'a, [u8]>,
    data: usize,
}

fn head_at<I: Input + ?Sized>(input: &I, pos: usize) -> Result<Head<'_>> {
    let raw = input.read_up_to(pos..pos.saturating_add(MAX_HEADER_LEN))?;
    let header = Header::parse(&raw)
        .ok_or_else(|| malformed(format_args!("invalid header at offset {pos}")))?;
    let invalid = || malformed(format_args!("invalid name at offset {pos}"));
    let (range, data) = name_at(pos, &header).ok_or_else(invalid)?;
    let len = range.len();
    let name = input.read_up_to(range)?;
    if name.len() != len {
        return Err(invalid());
    }
    Ok(Head {
        pos,
        header,
        name,
        data,
    })
}

impl<'a> Head<'a> {
    // Whether it looks like the first one of an archive. The binary magic is
    // only two bytes, so names with control characters count against it, but
    // for the one that macOS uses, `Icon\r`.
    fn is_plausible(&self) -> bool {
        let is_binary = matches!(self.header.variant, Variant::BinaryLe | Variant::BinaryBe);
        self.name.split_last().is_some_and(|(&end, name)| {
            let name = until_nul(name);
            let odd = name.strip_suffix(b"\r").unwrap_or(name);
            end == 0
                && !name.is_empty()
                && !(is_binary && odd.iter().any(|&b| b < 0x20 || b == 0x7f))
        }) && matches!(self.header.mode >> 12, 0..=2 | 4 | 6 | 8..=10 | 12)
    }

    fn data_end(&self) -> Option<usize> {
        self.data
            .checked_add(usize::try_from(self.header.size).ok()?)
    }

    fn record<I: Input + ?Sized>(self, input: &I) -> Result<Record<'a>> {
        let Self {
            pos,
            header,
            name,
            data: start,
        } = &self;
        let name_end = pos + header.variant.header_len() + name.len();
        let data = if header.size == 0 {
            // The padding of the name may be missing.
            let start = if input.reaches(*start)? {
                *start
            } else {
                name_end
            };
            Some(start..start)
        } else {
            match self.data_end() {
                Some(end) if input.reaches(end)? => Some(*start..end),
                _ => None,
            }
        };
        let next = usize::try_from(header.size)
            .ok()
            .and_then(|size| size.checked_next_multiple_of(header.variant.alignment()))
            .and_then(|size| start.checked_add(size));
        let name = match self.name {
            Cow::Borrowed(name) => Cow::Borrowed(until_nul(name)),
            Cow::Owned(mut name) => {
                name.truncate(until_nul(&name).len());
                Cow::Owned(name)
            }
        };
        let (Some(data), Some(next)) = (data, next) else {
            return Err(entry_error(
                &String::from_utf8_lossy(&name),
                "data is truncated",
            ));
        };
        Ok(Record {
            header: self.header,
            name,
            data,
            next,
        })
    }
}

#[cfg(feature = "edit")]
fn record_at<I: Input + ?Sized>(input: &I, pos: usize) -> Result<Record<'_>> {
    head_at(input, pos)?.record(input)
}

fn until_nul(bytes: &[u8]) -> &[u8] {
    let len = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    &bytes[..len]
}

fn byte_sum(data: &[u8]) -> u32 {
    data.iter()
        .fold(0, |sum, &byte| sum.wrapping_add(u32::from(byte)))
}

// Of as much of `range` as there is.
fn checksum(input: &impl Input, mut range: Range<usize>) -> Result<u32> {
    let mut sum = 0u32;
    while !range.is_empty() {
        let piece =
            input.read_up_to(range.start..range.end.min(range.start.saturating_add(PIECE)))?;
        if piece.is_empty() {
            break;
        }
        sum = sum.wrapping_add(byte_sum(&piece));
        range.start += piece.len();
    }
    Ok(sum)
}

fn first_nonzero(input: &impl Input, from: usize) -> Result<Option<usize>> {
    let mut at = from;
    // Archives may follow one another closely.
    let mut len = PIECE / 16;
    loop {
        let piece = input.read_up_to(at..at.saturating_add(len))?;
        if piece.is_empty() {
            return Ok(None);
        }
        if let Some(found) = piece.iter().position(|&b| b != 0) {
            return Ok(Some(at + found));
        }
        at += piece.len();
        len = (len * 2).min(PIECE);
    }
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
    head_at(&data, 0).is_ok_and(|head| head.is_plausible())
}

struct CpioEntry {
    path: String,
    // `None` until the data of a link is found.
    content: Option<Range<usize>>,
    metadata: Metadata,
}

// What an archive holds, and where.
pub(crate) struct Listing {
    prefix: String,
    entries: Vec<CpioEntry>,
    path_index: crate::formats::PathIndex,
    empty_directories: Vec<String>,
    skipped: Option<String>,
}

/// Read-only cpio archive. Data stays in the input until it is visited.
pub struct CpioContainer<I> {
    input: I,
    listing: Arc<Listing>,
    // Found by the latest visit.
    unreadable: Locked<Skipped>,
}

struct Reader<'a, I> {
    input: &'a I,
    pos: usize,
    damaged: bool,
    entries: Vec<CpioEntry>,
    directories: Vec<String>,
    // Members that are not listed but do occupy their folder.
    unlisted: Vec<String>,
    skipped: Skipped,
    // Bytes that links have yielded again.
    linked_bytes: usize,
    // Entries of the current archive that wait for the data of a file.
    links: Vec<(usize, FileId)>,
    // `None` if the data cannot be used.
    linked: FastMap<FileId, Option<Range<usize>>>,
    // The file whose data has just been found.
    latest: Option<FileId>,
    // Links whose data is still to come, when they are resolved early.
    pending: FastMap<FileId, Vec<usize>>,
    // Entries that have got the data of another one.
    resolved: Vec<usize>,
}

impl<I: Input> Reader<'_, I> {
    // `sum` is the checksum of the data in archives that have them.
    fn member(&mut self, record: Record<'_>, sum: Option<Result<u32>>) {
        let Record {
            header, name, data, ..
        } = record;
        let path = String::from_utf8_lossy(&name).into_owned();
        if header.is_directory() {
            self.directories.push(path);
            return;
        }
        // Links, devices, FIFOs and sockets.
        if !header.is_regular() {
            self.unlisted.push(path);
            return;
        }
        let mut damage = None;
        let problem = if path.is_empty() || path.ends_with('/') {
            Some("the name is not that of a file")
        } else if header.size > crate::MAX_DECOMPRESSED_SIZE {
            Some("the file is too large")
        } else if let Some(sum) = sum {
            match sum {
                Ok(sum) => (sum != header.check).then_some("checksum mismatch"),
                Err(error) => Some(damage.insert(error).message().unwrap_or("unreadable")),
            }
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
            Some(data)
        };
        if shared {
            self.linked.insert(header.id, content.clone());
            self.latest = Some(header.id);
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
        let mut links = core::mem::take(&mut self.links);
        for (id, indexes) in core::mem::take(&mut self.pending) {
            links.extend(indexes.into_iter().map(|index| (index, id)));
        }
        links.sort_unstable_by_key(|link| link.0);
        for (index, id) in links {
            self.resolve(index, id, complete);
        }
        self.linked = FastMap::default();
        self.latest = None;
    }

    // The same for what the latest member settles.
    fn resolve_latest(&mut self) {
        for (index, id) in core::mem::take(&mut self.links) {
            if self.linked.contains_key(&id) {
                self.resolve(index, id, false);
            } else {
                self.pending.entry(id).or_default().push(index);
            }
        }
        if let Some(id) = self.latest.take() {
            for index in self.pending.remove(&id).unwrap_or_default() {
                self.resolve(index, id, false);
            }
        }
    }

    fn resolve(&mut self, index: usize, id: FileId, complete: bool) {
        let found = match self.linked.get(&id) {
            Some(Some(content)) => {
                let bytes = self.linked_bytes.saturating_add(content.len());
                OutputBudget::for_input(self.input.len(), LINK_RATIO)
                    .charge(bytes, "cpio hard links")
                    .map(|()| {
                        self.linked_bytes = bytes;
                        content.clone()
                    })
            }
            Some(None) => Err(Error::decompression("the data of this link is damaged")),
            None if complete => Ok(0..0),
            None => Err(Error::decompression("the data of this link is missing")),
        };
        match found {
            Ok(content) => {
                self.entries[index].content = Some(content);
                self.resolved.push(index);
            }
            Err(problem) => {
                let path = &self.entries[index].path;
                let reason = problem.message().unwrap_or("unreadable");
                self.skipped.note(&entry_error(path, reason));
                self.unlisted.push(path.clone());
            }
        }
    }
}

impl<'a, I: Input> Reader<'a, I> {
    fn new(input: &'a I) -> Self {
        Self {
            input,
            pos: 0,
            damaged: false,
            entries: Vec::new(),
            directories: Vec::new(),
            unlisted: Vec::new(),
            skipped: Skipped::default(),
            linked_bytes: 0,
            links: Vec::new(),
            linked: FastMap::default(),
            latest: None,
            pending: FastMap::default(),
            resolved: Vec::new(),
        }
    }

    // False at the end.
    fn step(&mut self) -> Result<bool> {
        let (input, pos) = (self.input, self.pos);
        let record = head_at(input, pos).and_then(|head| {
            let sum = (head.header.variant == Variant::Crc
                && head.header.is_regular()
                && head.header.size != 0)
                .then(|| checksum(input, head.data..head.data_end().unwrap_or(usize::MAX)));
            Ok((head.record(input)?, sum))
        });
        let (record, sum) = match record {
            Ok(record) => record,
            Err(problem) if pos == 0 => return Err(problem),
            Err(problem) => {
                let more = input.reaches(pos.saturating_add(1)).unwrap_or(true);
                let problem = if !more {
                    malformed("the end record is missing")
                } else {
                    problem
                };
                self.skipped.note(&problem);
                self.resolve_links(false);
                self.damaged = true;
                return Ok(false);
            }
        };
        self.pos = record.next;
        if !record.is_trailer() {
            self.member(record, sum);
            return Ok(true);
        }
        self.resolve_links(true);
        // An initramfs may hold several archives, one after another.
        let next = first_nonzero(input, self.pos).and_then(|next| {
            let Some(next) = next else {
                return Ok(None);
            };
            if head_at(input, next).is_ok_and(|head| head.is_plausible()) {
                return Ok(Some(next));
            }
            // Finds out how much there is.
            input.reaches(usize::MAX)?;
            Err(malformed(format_args!(
                "the {} bytes from offset {next} on are not part of it",
                input.len() - next
            )))
        });
        match next {
            Ok(Some(next)) => {
                self.pos = next;
                Ok(true)
            }
            Ok(None) => Ok(false),
            Err(problem) => {
                self.skipped.note(&problem);
                Ok(false)
            }
        }
    }
}

// Visits the files while they are listed, all names of a file together. The
// visitor is also told where the data of each one lies.
pub(crate) fn visit_forward<I: Passing>(
    input: &I,
    prefix: &str,
    visitor: &mut dyn FnMut(&Entry<'_>, usize) -> Result<()>,
) -> Result<Listing> {
    let mut reader = Reader::new(input);
    let mut listed = 0;
    loop {
        input.keep_from(reader.pos);
        let more = reader.step()?;
        let mut ready: Vec<usize> = (listed..reader.entries.len())
            .filter(|&index| reader.entries[index].content.is_some())
            .collect();
        listed = reader.entries.len();
        reader.resolve_latest();
        ready.append(&mut reader.resolved);
        ready.sort_by(|&a, &b| {
            let [a, b] = [a, b].map(|index| &reader.entries[index]);
            a.place().cmp(&b.place()).then_with(|| a.path.cmp(&b.path))
        });
        for index in ready {
            let entry = &reader.entries[index];
            let content = entry.content.clone().unwrap_or_default();
            let path = format!("{prefix}/{}", sanitize_archive_path(&entry.path));
            let mut give = |data: &[u8]| {
                let visited = Entry::new(&path, prefix, data).with_metadata(&entry.metadata);
                visitor(&visited, content.start)
            };
            if input.give(content.clone(), &mut give)? {
                continue;
            }
            // A name that follows the one with the data.
            match input.again(content.clone()) {
                Ok(data) => give(&data)?,
                Err(problem) => {
                    let reason = problem.message().unwrap_or("unreadable");
                    reader.skipped.note(&entry_error(&entry.path, reason));
                }
            }
        }
        if !more {
            return Ok(Listing::of(reader, prefix.into()));
        }
    }
}

impl CpioEntry {
    fn place(&self) -> Option<usize> {
        self.content.as_ref().map(|data| data.start)
    }
}

impl Listing {
    // Reads forward only, but for a few bytes.
    pub(crate) fn read<I: Input>(input: &I, prefix: String) -> Result<Self> {
        let mut reader = Reader::new(input);
        while reader.step()? {}
        Ok(Self::of(reader, prefix))
    }

    fn of<I: Input>(reader: Reader<'_, I>, prefix: String) -> Self {
        let input = reader.input;
        let damaged = reader.damaged;
        let Reader {
            mut entries,
            directories,
            unlisted,
            skipped,
            ..
        } = reader;
        entries.retain(|entry| entry.content.is_some());
        if input.as_slice().is_some() {
            entries.sort_by(|a, b| a.path.cmp(&b.path));
        } else {
            // By where the data lies, as going back means decoding again.
            entries.sort_by(|a, b| a.place().cmp(&b.place()).then_with(|| a.path.cmp(&b.path)));
        }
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
        Self {
            prefix,
            entries,
            path_index,
            empty_directories,
            skipped,
        }
    }

    pub(crate) fn empty_directories(&self) -> &[String] {
        &self.empty_directories
    }

    pub(crate) fn skipped(&self) -> Option<&str> {
        self.skipped.as_deref()
    }

    #[cfg(feature = "macintosh")]
    pub(crate) fn paths(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().map(|entry| entry.path.as_str())
    }

    #[cfg(feature = "macintosh")]
    pub(crate) fn place(&self, path: &str) -> Option<usize> {
        self.content(path).map(|content| content.start)
    }

    fn content(&self, path: &str) -> Option<Range<usize>> {
        let index = self.path_index.find(path)?;
        self.entries[index].content.clone()
    }
}

impl<I: Input> CpioContainer<I> {
    pub fn from_bytes(input: I, prefix: String, _depth: u32) -> Result<Self> {
        let listing = Listing::read(&input, prefix)?;
        Ok(Self::with_listing(input, Arc::new(listing)))
    }

    // `listing` has been read from the same content.
    pub(crate) fn with_listing(input: I, listing: Arc<Listing>) -> Self {
        Self {
            input,
            listing,
            unreadable: Locked::default(),
        }
    }
}

impl<I: Input> Container for CpioContainer<I> {
    fn prefix(&self) -> &str {
        &self.listing.prefix
    }

    fn visit(&self, visitor: &mut dyn FnMut(&Entry<'_>) -> Result<bool>) -> Result<()> {
        self.unreadable
            .with(|unreadable| *unreadable = Skipped::default());
        // The names of one file follow one another when it has to be decoded.
        let mut last = (0..0, Ok(Cow::Borrowed(&[][..])));
        for entry in &self.listing.entries {
            let content = entry.content.clone().unwrap_or_default();
            if last.0 != content {
                // Freed first, so that only one file is held at a time.
                last.1 = Ok(Cow::Borrowed(&[]));
                last = (content.clone(), self.input.read(content));
            }
            let data = match &last.1 {
                Ok(data) => data,
                Err(problem) => {
                    let reason = problem.message().unwrap_or("unreadable");
                    let problem = entry_error(&entry.path, reason);
                    self.unreadable.with(|unreadable| unreadable.note(&problem));
                    continue;
                }
            };
            let path = format!(
                "{}/{}",
                self.listing.prefix,
                sanitize_archive_path(&entry.path)
            );
            let entry =
                Entry::new(&path, &self.listing.prefix, data).with_metadata(&entry.metadata);
            visitor(&entry)?;
        }
        Ok(())
    }

    fn empty_directories(&self) -> &[String] {
        &self.listing.empty_directories
    }

    fn skipped_entries(&self) -> Option<String> {
        let unreadable = self.unreadable.with(|unreadable| unreadable.message());
        match (self.listing.skipped.clone(), unreadable) {
            (Some(skipped), Some(unreadable)) => Some(format!("{skipped}; {unreadable}")),
            (skipped, unreadable) => skipped.or(unreadable),
        }
    }

    fn info(&self) -> ContainerInfo {
        ContainerInfo {
            path: self.listing.prefix.clone(),
            format: ContainerFormat::Cpio,
            entry_count: Some(self.listing.entries.len()),
        }
    }

    fn get_file(&self, path: &str) -> Option<&[u8]> {
        self.input.as_slice()?.get(self.listing.content(path)?)
    }

    #[cfg(any(feature = "macintosh", feature = "dos"))]
    fn read_file(&self, path: &str) -> Option<Cow<'_, [u8]>> {
        match self.input.lookup(self.listing.content(path)?) {
            Ok(data) => Some(data),
            Err(problem) => {
                let reason = problem.message().unwrap_or("unreadable");
                let problem = entry_error(path, reason);
                self.unreadable.with(|unreadable| unreadable.note(&problem));
                None
            }
        }
    }

    #[cfg(any(feature = "macintosh", feature = "dos"))]
    fn has_file(&self, path: &str) -> bool {
        self.listing.path_index.find(path).is_some()
    }

    #[cfg(feature = "dos")]
    fn read_cue_file(&self, sheet: &str, name: &str, limit: u64) -> Option<Cow<'_, [u8]>> {
        let path = match sheet.rsplit_once('/') {
            Some((directory, _)) => format!("{directory}/{name}"),
            None => name.into(),
        };
        let content = self.listing.content(&path)?;
        (content.len() as u64 <= limit).then(|| self.read_file(&path))?
    }

    #[cfg(feature = "dos")]
    fn replay_matches(&self, path: &str, data: &[u8]) -> bool {
        match self.get_file(path) {
            Some(stored) => core::ptr::eq(stored, data),
            // Decoded data has no place, so the name must be that of one file.
            None => self.listing.path_index.is_alone(path),
        }
    }

    #[cfg(any(feature = "macintosh", feature = "dos"))]
    fn sibling_key(&self, path: &str) -> String {
        self.listing.path_index.key(path)
    }
}

#[cfg(test)]
mod tests;
