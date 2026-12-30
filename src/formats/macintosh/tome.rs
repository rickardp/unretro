//! Apple Installer tome (`InstaCompOne` archive) reader.
//!
//! Written from the format description in `docs/tome/`.

mod instacomp;

use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use crate::compat::{Cow, FastMap, String, ToString, Vec, format};
use crate::error::{Error, Result};
use crate::limits::OutputBudget;
use crate::sanitize_path_component;
use crate::{Container, ContainerFormat, ContainerInfo, Entry, Metadata, Timestamp};

use super::encoding::decode_mac_roman;
use super::resource_fork::{RESOURCE_FORK_SUFFIX, Resource, ResourceFork};
use instacomp::{MAX_RATIO, checksum, decode};

// Signature, version 1, and three values that never differ.
const MAGIC: [u8; 16] = [
    0x6B, 0x63, 0, 1, 0, 0, 0, 0x10, 0, 0, 0x07, 0xFA, 0, 0, 0x80, 0,
];
const HEADER: usize = 36;
const RECORD: usize = 128;

const MAX_FILE_NAME: usize = 31;
const MAX_RESOURCE_NAME: usize = 63;

// Pieces of a file that was split before it was packed.
const SPLIT_PIECE: ([u8; 4], [u8; 4]) = (*b"splt", *b"heyu");
// Ends the path of a piece of a resource fork. At the path of a whole one it
// would be opened as such, fail, and be lost.
const PIECE_SUFFIX: &str = ".rsrc";

// Lookups are counted in units of this many bytes, so that they fit an atomic.
const LOOKUP_UNIT: u64 = 1024;

// Why a fork, resource or record is left out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
enum Reason {
    Record,
    OutOfBounds,
    Damaged,
    Truncated,
    Checksum,
    ImpossibleSize,
    TooLarge,
    OverBudget,
}

type Decoded<T> = core::result::Result<T, Reason>;

impl Reason {
    const ALL: [Self; 8] = [
        Self::Record,
        Self::OutOfBounds,
        Self::Damaged,
        Self::Truncated,
        Self::Checksum,
        Self::ImpossibleSize,
        Self::TooLarge,
        Self::OverBudget,
    ];

    const fn text(self) -> &'static str {
        match self {
            Self::Record => "has a damaged record",
            Self::OutOfBounds => "has data outside the archive",
            Self::Damaged => "has damaged compressed data",
            Self::Truncated => "has incomplete compressed data",
            Self::Checksum => "fails its checksum",
            Self::ImpossibleSize => "declares an impossible size",
            Self::TooLarge => "is too large to hold in memory",
            Self::OverBudget => "exceeds the size budget for this archive",
        }
    }
}

fn be16(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(*data.get(at..)?.first_chunk()?))
}

fn be32(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(*data.get(at..)?.first_chunk()?))
}

fn code(data: &[u8], at: usize) -> Option<[u8; 4]> {
    data.get(at..)?.first_chunk().copied()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Files,
    Resources,
}

impl Kind {
    // Whether the record is usable; its data is checked when it is read.
    fn accepts(self, record: &[u8]) -> bool {
        let (length_at, most) = match self {
            Self::Files => (6, MAX_FILE_NAME),
            Self::Resources => (12, MAX_RESOURCE_NAME),
        };
        record.get(1).is_some_and(|flags| flags & 1 != 0)
            && record
                .get(length_at)
                .is_some_and(|&length| usize::from(length) <= most)
    }
}

struct Header {
    kind: Kind,
    records: usize,
    checksum: u32,
}

impl Header {
    fn read(data: &[u8]) -> Option<Self> {
        if !data.starts_with(&MAGIC) {
            return None;
        }
        let kind = match be16(data, 16)? {
            1 => Kind::Files,
            2 => Kind::Resources,
            _ => return None,
        };
        let header = Self {
            kind,
            records: usize::from(be16(data, 26)?),
            checksum: be32(data, 18)?,
        };
        (be32(data, 22)? == HEADER as u32
            && be32(data, 32)? == 0
            && header.records > 0
            && data.len() >= header.catalog_end()
            && kind.accepts(&data[HEADER..HEADER + RECORD]))
        .then_some(header)
    }

    const fn catalog_end(&self) -> usize {
        HEADER + RECORD * self.records
    }
}

/// Check if data is in this format.
#[must_use]
pub fn is_apple_tome(data: &[u8]) -> bool {
    Header::read(data).is_some()
}

// The stored data of a fork or resource.
#[derive(Clone, Copy)]
struct Extent {
    size: u32,
    offset: u32,
    stored: u32,
    checksum: u32,
}

impl Extent {
    fn read(record: &[u8], at: usize) -> Option<Self> {
        Some(Self {
            size: be32(record, at)?,
            offset: be32(record, at + 4)?,
            stored: be32(record, at + 8)?,
            checksum: be32(record, at + 12)?,
        })
    }
}

struct Member {
    path: String,
    data: Extent,
    // `None` for a resource.
    file: Option<FileInfo>,
}

struct FileInfo {
    resource_fork: Extent,
    codes: ([u8; 4], [u8; 4]),
    created: u32,
    modified: u32,
    finder_flags: u16,
}

impl FileInfo {
    fn is_split_piece(&self) -> bool {
        self.codes == SPLIT_PIECE
    }
}

impl Member {
    fn read(kind: Kind, record: &[u8], numeric_identifiers: bool) -> Option<Self> {
        if !kind.accepts(record) {
            return None;
        }
        // A length-prefixed string; what follows it is undefined.
        let name = |at: usize| {
            let length = usize::from(*record.get(at)?);
            Some(decode_mac_roman(record.get(at + 1..=at + length)?))
        };
        match kind {
            Kind::Files => {
                let name = name(6)?;
                Some(Self {
                    path: if name.is_empty() {
                        "_".to_string()
                    } else {
                        sanitize_path_component(&name)
                    },
                    data: Extent::read(record, 60)?,
                    file: Some(FileInfo {
                        resource_fork: Extent::read(record, 76)?,
                        codes: (code(record, 38)?, code(record, 42)?),
                        created: be32(record, 46)?,
                        modified: be32(record, 50)?,
                        finder_flags: be16(record, 58)?,
                    }),
                })
            }
            Kind::Resources => {
                let resource = Resource {
                    resource_type: code(record, 8)?,
                    resource_id: be16(record, 6)? as i16,
                    name: Some(name(12)?).filter(|name| !name.is_empty()),
                    data: Vec::new(),
                };
                Some(Self {
                    path: if numeric_identifiers {
                        resource.path_segment_numeric()
                    } else {
                        resource.path_segment()
                    },
                    data: Extent::read(record, 78)?,
                    file: None,
                })
            }
        }
    }
}

// The data of a fork, and whether it was compressed.
type Fork = (Vec<u8>, bool);

const fn method_name(compressed: bool) -> &'static str {
    if compressed { "instacompone" } else { "stored" }
}

fn metadata_of(member: &Member, data: Option<&Fork>, resource_fork: Option<&Fork>) -> Metadata {
    let method = |fork: Option<&Fork>| {
        fork.filter(|(bytes, _)| !bytes.is_empty())
            .map(|&(_, compressed)| method_name(compressed))
    };
    let metadata = match (method(data), method(resource_fork)) {
        (Some(data), Some(fork)) if data != fork => {
            Metadata::new().with_compression_method(format!("data:{data}, rsrc:{fork}"))
        }
        (data, fork) => {
            Metadata::new().with_compression_method(data.or(fork).unwrap_or(method_name(false)))
        }
    };
    let Some(file) = &member.file else {
        return metadata;
    };
    metadata
        .with_type_creator(file.codes.0, file.codes.1)
        .with_modified(Timestamp::from_mac(file.modified, true))
        .with_created(Timestamp::from_mac(file.created, true))
        .with_finder_flags(file.finder_flags)
}

#[derive(Clone, Copy)]
struct Named {
    record: usize,
    // No other member has this path.
    alone: bool,
}

/// Read-only Apple Installer Tome.
pub struct AppleTomeContainer {
    prefix: String,
    data: Vec<u8>,
    header: Header,
    numeric_identifiers: bool,
    // Problems that do not depend on the data of members.
    notes: Vec<String>,
    // By lower-case path.
    names: FastMap<String, Named>,
    lookup_work: AtomicUsize,
    // What the last visit left out. The first is named by twice its record
    // number, plus one for a resource fork.
    visited: AtomicBool,
    skipped: AtomicUsize,
    first_skipped: AtomicUsize,
    first_reason: AtomicUsize,
}

impl AppleTomeContainer {
    /// Open `data`, a file called `name`. `sibling` is asked for other files
    /// by name, in the same directory as `name`.
    ///
    /// Every tome of a set is complete by itself, so neither is used.
    ///
    /// # Errors
    ///
    /// Fails if `data` is not in this format, or if `depth` is zero.
    pub fn from_bytes_with_siblings(
        data: &[u8],
        prefix: String,
        depth: u32,
        _name: &str,
        _sibling: &dyn Fn(&str) -> Option<Vec<u8>>,
    ) -> Result<Self> {
        if depth == 0 {
            return Err(Error::MaxDepthExceeded);
        }
        let header = Header::read(data)
            .ok_or_else(|| Error::invalid_format("Not an Apple Installer tome"))?;
        let mut copy = Vec::new();
        copy.try_reserve_exact(data.len())
            .map_err(|_| Error::decompression("Apple Installer tome: cannot allocate a copy"))?;
        copy.extend_from_slice(data);

        let mut container = Self {
            prefix,
            data: copy,
            header,
            numeric_identifiers: false,
            notes: Vec::new(),
            names: FastMap::default(),
            lookup_work: AtomicUsize::new(0),
            visited: AtomicBool::new(false),
            skipped: AtomicUsize::new(0),
            first_skipped: AtomicUsize::new(0),
            first_reason: AtomicUsize::new(0),
        };
        let work = container.budget().remaining() / LOOKUP_UNIT;
        container.lookup_work = AtomicUsize::new(usize::try_from(work).unwrap_or(usize::MAX));
        container.note_problems();
        container.index_names();
        Ok(container)
    }

    /// Name resources by their number even if they have a name.
    #[must_use]
    pub fn with_numeric_identifiers(mut self, numeric: bool) -> Self {
        if self.numeric_identifiers != numeric {
            self.numeric_identifiers = numeric;
            self.index_names();
        }
        self
    }

    fn note_problems(&mut self) {
        // The packer sums the length of header and catalog, but starts at the
        // catalog, so the first member data is covered as well.
        let covered = self.data.get(HEADER..HEADER + self.header.catalog_end());
        if covered.is_some_and(|covered| checksum(covered) != self.header.checksum) {
            self.notes
                .push("the catalog fails its checksum".to_string());
        }
        let pieces = self
            .members()
            .filter_map(|(_, member)| member?.file)
            .filter(FileInfo::is_split_piece)
            .count();
        if pieces > 0 {
            self.notes.push(format!(
                "pieces of split files, which are not joined: {pieces}"
            ));
        }
    }

    fn index_names(&mut self) {
        let mut names = FastMap::<String, Named>::default();
        for (record, member) in self.members() {
            let Some(member) = member else {
                continue;
            };
            names
                .entry(member.path.to_lowercase())
                .and_modify(|named| named.alone = false)
                .or_insert(Named {
                    record,
                    alone: true,
                });
        }
        self.names = names;
    }

    // `None` for a damaged record.
    fn member(&self, record: usize) -> Option<Member> {
        let at = HEADER + RECORD * record;
        let bytes = self.data.get(at..at + RECORD)?;
        Member::read(self.header.kind, bytes, self.numeric_identifiers)
    }

    fn members(&self) -> impl Iterator<Item = (usize, Option<Member>)> + '_ {
        (0..self.header.records).map(|record| (record, self.member(record)))
    }

    // Records can share their data.
    fn budget(&self) -> OutputBudget {
        OutputBudget::for_input(self.data.len(), MAX_RATIO as u64)
    }

    fn read(&self, extent: &Extent, budget: &mut OutputBudget) -> Decoded<Fork> {
        if extent.size == 0 {
            return Ok((Vec::new(), false));
        }
        let size = usize::try_from(extent.size).map_err(|_| Reason::TooLarge)?;
        let stored = usize::try_from(extent.offset)
            .ok()
            .filter(|&start| start >= self.header.catalog_end())
            .zip(usize::try_from(extent.stored).ok())
            .and_then(|(start, stored)| self.data.get(start..)?.get(..stored))
            .ok_or(Reason::OutOfBounds)?;
        // Before the charge, which would be at the expense of other members.
        if size.div_ceil(MAX_RATIO) > stored.len() {
            return Err(Reason::ImpossibleSize);
        }
        budget.charge(size, "").map_err(|_| Reason::OverBudget)?;
        let (bytes, compressed) = decode(stored, size)?;
        if checksum(&bytes) != extent.checksum {
            return Err(Reason::Checksum);
        }
        Ok((bytes, compressed))
    }

    // The member at `path`, and whether its resource fork is meant.
    fn find(&self, path: &str) -> Option<(Named, bool)> {
        let path = path.to_lowercase();
        if let Some(&named) = self.names.get(&path) {
            return Some((named, false));
        }
        let whole = path.strip_suffix(RESOURCE_FORK_SUFFIX);
        let named = *self
            .names
            .get(whole.or_else(|| path.strip_suffix(PIECE_SUFFIX))?)?;
        if whole.is_none() && !self.member(named.record)?.file?.is_split_piece() {
            return None;
        }
        self.extent_of(named, true).map(|_| (named, true))
    }

    fn extent_of(&self, named: Named, resource_fork: bool) -> Option<Extent> {
        let member = self.member(named.record)?;
        if !resource_fork {
            return Some(member.data);
        }
        Some(member.file?.resource_fork).filter(|fork| fork.size > 0)
    }

    fn visit_members(
        &self,
        note: &mut dyn FnMut(usize, Reason),
        visitor: &mut dyn FnMut(&Entry<'_>) -> Result<bool>,
    ) -> Result<()> {
        let mut budget = self.budget();
        for (record, member) in self.members() {
            let Some(member) = member else {
                note(2 * record, Reason::Record);
                continue;
            };
            let data = self
                .read(&member.data, &mut budget)
                .map_err(|reason| note(2 * record, reason))
                .ok();
            let fork = member
                .file
                .as_ref()
                .filter(|file| file.resource_fork.size > 0)
                .and_then(|file| {
                    self.read(&file.resource_fork, &mut budget)
                        .map_err(|reason| note(2 * record + 1, reason))
                        .ok()
                });

            let path = format!("{}/{}", self.prefix, member.path);
            let metadata = metadata_of(&member, data.as_ref(), fork.as_ref());
            if let Some((bytes, _)) = data {
                let entry = Entry::new(&path, &self.prefix, &bytes).with_metadata(&metadata);
                if !visitor(&entry)? {
                    return Ok(());
                }
            }
            if let Some((bytes, _)) = fork {
                let is_piece = member.file.is_some_and(|file| file.is_split_piece())
                    && !ResourceFork::is_valid(&bytes);
                let (suffix, parent) = if is_piece {
                    (PIECE_SUFFIX, &self.prefix)
                } else {
                    (RESOURCE_FORK_SUFFIX, &path)
                };
                let fork_path = format!("{path}{suffix}");
                if !visitor(&Entry::new(&fork_path, parent, &bytes))? {
                    return Ok(());
                }
            }
        }
        Ok(())
    }
}

impl Container for AppleTomeContainer {
    fn prefix(&self) -> &str {
        &self.prefix
    }

    fn visit(&self, visitor: &mut dyn FnMut(&Entry<'_>) -> Result<bool>) -> Result<()> {
        let mut skipped = 0;
        let mut first = (0, Reason::Record);
        let result = self.visit_members(
            &mut |fork, reason| {
                if skipped == 0 {
                    first = (fork, reason);
                }
                skipped += 1;
            },
            visitor,
        );
        self.skipped.store(skipped, Ordering::Relaxed);
        self.first_skipped.store(first.0, Ordering::Relaxed);
        self.first_reason.store(first.1 as usize, Ordering::Relaxed);
        self.visited.store(true, Ordering::Release);
        result
    }

    // Damage to members is only known once they have been visited.
    fn skipped_entries(&self) -> Option<String> {
        let mut parts = self.notes.clone();
        let skipped = self.skipped.load(Ordering::Relaxed);
        if self.visited.load(Ordering::Acquire) && skipped > 0 {
            let first = self.first_skipped.load(Ordering::Relaxed);
            let name = match self.member(first / 2) {
                Some(member) if first % 2 == 1 => format!("resource fork of '{}'", member.path),
                Some(member) => format!("'{}'", member.path),
                None => format!("member {}", first / 2 + 1),
            };
            let reason = Reason::ALL
                .get(self.first_reason.load(Ordering::Relaxed))
                .map_or("", |reason| reason.text());
            let more = match skipped - 1 {
                0 => String::new(),
                others => format!(" (and {others} more forks or resources were left out)"),
            };
            parts.push(format!("{name} {reason}{more}"));
        }
        (!parts.is_empty()).then(|| format!("Apple Installer tome: {}", parts.join("; ")))
    }

    fn info(&self) -> ContainerInfo {
        ContainerInfo {
            path: self.prefix.clone(),
            format: ContainerFormat::AppleTome,
            entry_count: Some(self.header.records),
        }
    }

    fn read_file(&self, path: &str) -> Option<Cow<'_, [u8]>> {
        let (named, resource_fork) = self.find(path)?;
        let extent = self.extent_of(named, resource_fork)?;
        // An update lost to another thread only makes the bound looser.
        let cost = usize::try_from(u64::from(extent.size).div_ceil(LOOKUP_UNIT)).ok()?;
        let left = self.lookup_work.load(Ordering::Relaxed).checked_sub(cost)?;
        self.lookup_work.store(left, Ordering::Relaxed);
        let (bytes, _) = self.read(&extent, &mut self.budget()).ok()?;
        Some(Cow::Owned(bytes))
    }

    fn has_file(&self, path: &str) -> bool {
        self.find(path).is_some()
    }

    fn has_resource_fork(&self, path: &str) -> bool {
        self.read_file(&format!("{path}{RESOURCE_FORK_SUFFIX}"))
            .is_some_and(|fork| ResourceFork::is_valid(&fork))
    }

    #[cfg(feature = "dos")]
    fn read_cue_file(&self, sheet: &str, name: &str, limit: u64) -> Option<Cow<'_, [u8]>> {
        let path = match sheet.rsplit_once('/') {
            Some((directory, _)) => format!("{directory}/{name}"),
            None => name.to_string(),
        };
        let (named, resource_fork) = self.find(&path)?;
        let extent = self.extent_of(named, resource_fork)?;
        if u64::from(extent.size) > limit {
            return None;
        }
        self.read_file(&path)
    }

    // Members are not kept, so a path must lead back to the entry it is of.
    #[cfg(feature = "dos")]
    fn replay_matches(&self, path: &str, _data: &[u8]) -> bool {
        self.find(path).is_some_and(|(named, _)| named.alone)
    }
}

#[cfg(test)]
mod tests;
