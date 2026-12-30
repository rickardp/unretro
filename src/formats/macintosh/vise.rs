//! `Installer VISE` archive reader.
//!
//! Written from the format descriptions in `docs/vise/`.

mod old;
mod parts;
mod stream;
mod svct;

use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use crate::compat::{Cow, FastMap, String, Vec, format};
use crate::error::{Error, Result};
use crate::formats::FolderTree;
use crate::formats::common::crc32::crc32_update;
use crate::limits::OutputBudget;
use crate::{Container, ContainerFormat, ContainerInfo, Entry, Metadata, Timestamp};

use super::encoding::decode_mac_roman;
use super::resource_fork::{RESOURCE_FORK_SUFFIX, ResourceFork};
#[allow(unused_imports)] // For the loader.
pub(crate) use parts::beside;
use parts::{Block, Parts};
use stream::{DEFLATE_RATIO, OLD_RATIO, Unpacked};

// Bytes of work per byte of input: more than either method can expand.
const WORK_RATIO: u64 = 2048;
// The least a stream costs, for its code tables.
const STREAM_WORK: usize = 16 * 1024;
// And what each block with tables of its own adds. It can be 13 bytes long.
const TABLE_WORK: usize = 2048;
// Lookup work is counted in units of this many bytes, so that it fits an atomic.
const LOOKUP_UNIT: u64 = 1024;

const MAX_DEPTH: usize = 100;
// Bytes of all paths together, per byte of input.
const PATH_RATIO: u64 = 16;

fn be16(data: &[u8], at: usize) -> Option<u16> {
    let bytes = data.get(at..)?.first_chunk()?;
    Some(u16::from_be_bytes(*bytes))
}

fn be32(data: &[u8], at: usize) -> Option<u32> {
    let bytes = data.get(at..)?.first_chunk()?;
    Some(u32::from_be_bytes(*bytes))
}

// A 32-bit offset or size.
fn be32_size(data: &[u8], at: usize) -> Option<usize> {
    usize::try_from(be32(data, at)?).ok()
}

fn tag(data: &[u8], at: usize) -> [u8; 4] {
    be32(data, at).unwrap_or(0).to_be_bytes()
}

// =============================================================================
// Detection
// =============================================================================

enum Kind {
    Svct(svct::Header, svct::Kind),
    Old(old::Header),
}

fn kind_of(data: &[u8]) -> Option<Kind> {
    match data.first_chunk::<4>()? {
        b"SVCT" => svct::Header::read(data).map(|(header, kind)| Kind::Svct(header, kind)),
        b"VISE" => old::Header::read(data).map(Kind::Old),
        _ => None,
    }
}

/// Check if data is an archive that gives any files.
///
/// Others are of more use as plain files: later parts without the first one,
/// archives of unknown versions, and those without data.
#[must_use]
pub fn is_installer_vise(data: &[u8]) -> bool {
    match kind_of(data) {
        Some(Kind::Svct(header, svct::Kind::Archive)) => svct::has_files(data, &header),
        Some(Kind::Old(header)) => !header.is_later_part(),
        _ => false,
    }
}

/// Position of a file in a set that another file is read through; `None` for a
/// file to be opened on its own.
#[must_use]
#[allow(dead_code)] // Without `dos` nothing uses it.
pub fn volume_position(
    _name: &str,
    data: &[u8],
    _has_file: &dyn Fn(&str) -> bool,
) -> Option<usize> {
    match kind_of(data)? {
        Kind::Svct(header, svct::Kind::LaterPart) => usize::try_from(header.part).ok(),
        Kind::Svct(_, svct::Kind::DataHalf) => Some(1),
        Kind::Old(header) if header.is_later_part() => Some(header.part.into()),
        _ => None,
    }
}

// =============================================================================
// Contents
// =============================================================================

// Why something is left out, or not as it should be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
enum Reason {
    Outside,
    MissingPart,
    Truncated,
    Damaged,
    Checksum,
    TooLarge,
    OverBudget,
    // The data fork is still given for these.
    ResourceFork,
    Unread,
}

impl Reason {
    const ALL: [Self; 9] = [
        Self::Outside,
        Self::MissingPart,
        Self::Truncated,
        Self::Damaged,
        Self::Checksum,
        Self::TooLarge,
        Self::OverBudget,
        Self::ResourceFork,
        Self::Unread,
    ];

    const fn text(self) -> &'static str {
        match self {
            Self::Outside => "stored outside the archive",
            Self::MissingPart => "with data in a part that is not available",
            Self::Truncated => "with data past the end of the archive",
            Self::Damaged => "with damaged data",
            Self::Checksum => "failing the CRC check",
            Self::TooLarge => "too large to hold in memory",
            Self::OverBudget => "exceeding the size budget for this archive",
            Self::ResourceFork => "without its resource fork, which is not valid",
            Self::Unread => "with unread data at the end",
        }
    }
}

// A fork as a range of an unpacked stream.
struct Fork {
    block: Block,
    at: usize,
    size: usize,
}

struct FinderInfo {
    file_type: [u8; 4],
    creator: [u8; 4],
    flags: u16,
    created: u32,
    modified: u32,
}

struct Member {
    path: String,
    data: Fork,
    rsrc: Fork,
    // Of both forks. The old format has none.
    crc: Option<u32>,
    is_outside: bool,
    finder: FinderInfo,
}

#[derive(Clone, Copy)]
enum Codec {
    Deflate,
    Old { length_first: bool },
}

struct Archive {
    parts: Parts,
    codec: Codec,
    members: Vec<Member>,
    damage: Vec<String>,
    // Names as passed to `sibling`.
    consumed: Vec<String>,
    outline: Outline,
}

#[derive(Clone, Copy)]
enum Name<'a> {
    // Or in the encoding of the author's system, which is not recorded.
    MacRoman(&'a [u8]),
    Utf8(&'a [u8]),
}

// The folders that are open at a record, and what is wrong with the records.
struct Outline {
    // Length of the path up to the folder, and its number in `tree`.
    open: Vec<(usize, usize)>,
    path: String,
    tree: FolderTree,
    // Paths and numbers of folders without records of their own so far.
    childless: Vec<(String, usize)>,
    budget: OutputBudget,
    missing: usize,
    misplaced: usize,
}

impl Outline {
    fn new(input_len: usize) -> Self {
        Self {
            open: Vec::new(),
            path: String::new(),
            tree: FolderTree::new(),
            childless: Vec::new(),
            budget: OutputBudget::for_input(input_len, PATH_RATIO),
            missing: 0,
            misplaced: 0,
        }
    }

    fn open_folders(&self) -> usize {
        self.open.len()
    }

    fn close_to(&mut self, depth: usize) {
        if depth > self.open.len() {
            self.misplaced += 1;
        }
        self.open.truncate(depth);
        self.path
            .truncate(self.open.last().map_or(0, |&(len, _)| len));
    }

    fn close_one(&mut self) {
        match self.open.len().checked_sub(1) {
            Some(depth) => self.close_to(depth),
            None => self.misplaced += 1,
        }
    }

    fn expect_closed(&mut self) {
        self.misplaced += usize::from(!self.open.is_empty());
    }

    fn records_missing(&mut self, count: usize) {
        self.missing = count;
    }

    fn component(name: Name<'_>) -> String {
        let name = match name {
            Name::MacRoman([]) | Name::Utf8([]) => return "_".into(),
            Name::MacRoman(name) => decode_mac_roman(name),
            Name::Utf8(name) => {
                String::from_utf8(name.to_vec()).unwrap_or_else(|_| decode_mac_roman(name))
            }
        };
        crate::sanitize_path_component(&name)
    }

    fn parent(&self) -> usize {
        self.open.last().map_or(FolderTree::ROOT, |&(_, id)| id)
    }

    fn open(&mut self, name: Name<'_>) {
        if self.open.len() == MAX_DEPTH {
            self.misplaced += 1;
            return;
        }
        let name = Self::component(name);
        let (id, is_new) = self.tree.folder(self.parent(), &name);
        if !self.path.is_empty() {
            self.path.push('/');
        }
        self.path.push_str(&name);
        self.open.push((self.path.len(), id));
        if is_new && self.budget.charge(self.path.len(), "").is_ok() {
            self.childless.push((self.path.clone(), id));
        }
    }

    // The path of a file in the innermost folder; `None` once the paths take
    // too much memory.
    fn file(&mut self, name: Name<'_>) -> Option<String> {
        self.tree.occupy(self.parent());
        let name = Self::component(name);
        self.budget
            .charge(self.path.len() + 1 + name.len(), "")
            .ok()?;
        Some(if self.path.is_empty() {
            name
        } else {
            format!("{}/{name}", self.path)
        })
    }

    fn finish(self, damage: &mut Vec<String>) -> Vec<String> {
        if self.misplaced > 0 {
            damage.push(format!(
                "records that do not fit the folders: {}",
                self.misplaced
            ));
        }
        if self.missing > 0 {
            damage.push(format!("the last {} records are missing", self.missing));
            return Vec::new();
        }
        let mut empty: Vec<String> = self
            .childless
            .into_iter()
            .filter(|&(_, id)| self.tree.is_empty(id))
            .map(|(path, _)| path)
            .collect();
        empty.sort();
        empty
    }
}

// Unpacked streams of the current file. Files in a shared block follow one
// another, so keeping these decodes it once.
#[derive(Default)]
struct Cache([Option<(Block, Unpacked)>; 2]);

impl Cache {
    // Index of `block`, for which other streams than `kept` make room.
    fn load(
        &mut self,
        block: &Block,
        kept: Option<usize>,
        unpack: impl FnOnce() -> Unpacked,
    ) -> usize {
        let found = |slot: &Option<(Block, _)>| slot.as_ref().is_some_and(|(b, _)| b == block);
        if let Some(index) = self.0.iter().position(found) {
            return index;
        }
        for (index, slot) in self.0.iter_mut().enumerate() {
            if kept != Some(index) {
                *slot = None;
            }
        }
        let index = usize::from(kept == Some(0));
        self.0[index] = Some((*block, unpack()));
        index
    }

    fn fork(&self, index: Option<usize>, fork: &Fork) -> core::result::Result<&[u8], Reason> {
        if fork.size == 0 {
            return Ok(&[]);
        }
        let (_, unpacked) = index
            .and_then(|index| self.0[index].as_ref())
            .ok_or(Reason::Damaged)?;
        fork.at
            .checked_add(fork.size)
            .and_then(|end| unpacked.data.get(fork.at..end))
            .ok_or_else(|| unpacked.fault.unwrap_or(Reason::Damaged))
    }

    fn has_unread(&self, index: Option<usize>) -> bool {
        index
            .and_then(|index| self.0[index].as_ref())
            .is_some_and(|(_, unpacked)| unpacked.unread > 0)
    }
}

struct Contents<'a> {
    data: &'a [u8],
    rsrc: &'a [u8],
    has_unread: bool,
}

// Where the last member of some name is, among those with data.
struct Named {
    member: usize,
    // No other member has the same name.
    #[cfg_attr(not(feature = "dos"), allow(dead_code))]
    is_alone: bool,
}

/// Read-only Installer VISE Archive.
///
/// Files are decoded while the archive is visited, or again when one is
/// looked up.
pub struct InstallerViseContainer {
    prefix: String,
    parts: Parts,
    codec: Codec,
    members: Vec<Member>,
    names: FastMap<String, Named>,
    empty_directories: Vec<String>,
    #[cfg_attr(not(feature = "dos"), allow(dead_code))]
    consumed: Vec<String>,
    damage: Vec<String>,
    lookup_work: AtomicUsize,
    // Outcome of the latest visit, by reason: files, and the first of them.
    problems: [(AtomicUsize, AtomicUsize); Reason::ALL.len()],
    visited: AtomicBool,
}

impl InstallerViseContainer {
    /// Open `data`, a file called `name`. `sibling` is asked for other files
    /// by name, in the same directory as `name`. The names can start with
    /// `../`: data files of Mac OS X bundles and disks are in other folders.
    ///
    /// # Errors
    ///
    /// Fails if `data` is not in this format, if it is one of the later parts
    /// or an unsupported variant, if its table is damaged, or if `depth` is
    /// zero.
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
        let folder = prefix
            .strip_suffix(name)
            .and_then(|path| path.strip_suffix('/'))
            .map_or("", |path| {
                path.rsplit_once('/').map_or(path, |(_, folder)| folder)
            });
        let later_part = |number: u32| {
            Err(Error::unsupported(format!(
                "Part {number} of an Installer VISE archive, which is read through part 1"
            )))
        };
        let archive = match kind_of(data) {
            Some(Kind::Svct(header, svct::Kind::Archive)) => {
                svct::open(data, &header, name, folder, sibling)?
            }
            Some(Kind::Svct(header, svct::Kind::LaterPart)) => return later_part(header.part),
            Some(Kind::Svct(_, svct::Kind::DataHalf)) => {
                return Err(Error::unsupported(
                    "Installer VISE data file, which is read through its application",
                ));
            }
            Some(Kind::Old(header)) if header.is_later_part() => {
                return later_part(header.part.into());
            }
            Some(Kind::Old(header)) => old::open(data, &header, name, folder, sibling)?,
            None => return Err(Error::invalid_format("Not an Installer VISE archive")),
        };
        let mut damage = archive.damage;
        let empty_directories = archive.outline.finish(&mut damage);
        let mut names = FastMap::<String, Named>::default();
        let given = archive.members.iter().enumerate();
        for (member, path) in given
            .filter(|(_, member)| !member.is_outside)
            .map(|(index, member)| (index, &member.path))
        {
            names
                .entry(path.to_lowercase())
                .and_modify(|named| {
                    *named = Named {
                        member,
                        is_alone: false,
                    }
                })
                .or_insert(Named {
                    member,
                    is_alone: true,
                });
        }
        let consumed = archive
            .consumed
            .iter()
            .filter_map(|name| parts::beside(&prefix, name))
            .collect();
        let work = Self::work_for(&archive.parts).remaining() / LOOKUP_UNIT;
        Ok(Self {
            prefix,
            parts: archive.parts,
            codec: archive.codec,
            members: archive.members,
            names,
            empty_directories,
            consumed,
            damage,
            lookup_work: AtomicUsize::new(usize::try_from(work).unwrap_or(usize::MAX)),
            problems: Default::default(),
            visited: AtomicBool::new(false),
        })
    }

    fn work_for(parts: &Parts) -> OutputBudget {
        OutputBudget::for_input(parts.input_len(), WORK_RATIO)
    }

    fn unpack(&self, block: &Block, work: &mut OutputBudget) -> Unpacked {
        let failed = |reason| Unpacked {
            fault: Some(reason),
            ..Unpacked::default()
        };
        let ratio = match self.codec {
            Codec::Deflate => DEFLATE_RATIO,
            Codec::Old { .. } => OLD_RATIO,
        };
        if block.size > block.stored.saturating_mul(ratio) {
            return failed(Reason::Damaged);
        }
        let available = block.stored.min(self.parts.input_len());
        if work.charge(available, "").is_err() || work.charge(STREAM_WORK, "").is_err() {
            return failed(Reason::OverBudget);
        }
        let (mut stored, fault) = self.parts.gather(block);
        // Damage here can go unnoticed until the checksum fails.
        if let (Codec::Deflate, Some(fault)) = (self.codec, fault) {
            return failed(fault);
        }
        if block.size as u64 > work.remaining() {
            return failed(Reason::OverBudget);
        }
        let mut unpacked = match self.codec {
            Codec::Deflate => {
                if let Cow::Borrowed(bytes) = stored {
                    match parts::copy_of(bytes) {
                        Ok(copy) => stored = Cow::Owned(copy),
                        Err(_) => return failed(Reason::TooLarge),
                    }
                }
                stream::restore(stored.to_mut(), true);
                let mut unpacked = stream::inflate(&stored, block.size, block.size);
                if unpacked.fault.is_some() {
                    unpacked.data = Vec::new();
                }
                // A stored block can leave some, which means nothing.
                unpacked.unread = 0;
                unpacked
            }
            Codec::Old { length_first } => stream::unpack_old(&stored, length_first, block.size),
        };
        if unpacked.fault.is_some() {
            unpacked.fault = fault.or(unpacked.fault);
        }
        // Within the budget, as the size was.
        let _ = work.charge(unpacked.data.len(), "");
        // What is unpacked is given even if this takes all that is left.
        let left = usize::try_from(work.remaining()).unwrap_or(usize::MAX);
        let _ = work.charge(unpacked.tables.saturating_mul(TABLE_WORK).min(left), "");
        unpacked
    }

    fn read<'a>(
        &self,
        member: &Member,
        cache: &'a mut Cache,
        work: &mut OutputBudget,
    ) -> core::result::Result<Contents<'a>, Reason> {
        if member.is_outside {
            return Err(Reason::Outside);
        }
        let mut load = |fork: &Fork, kept| {
            (fork.size > 0)
                .then(|| cache.load(&fork.block, kept, || self.unpack(&fork.block, work)))
        };
        // The old format puts the resource fork first, but decodes either.
        let data = load(&member.data, None);
        let rsrc = load(&member.rsrc, data);
        let contents = Contents {
            data: cache.fork(data, &member.data)?,
            rsrc: cache.fork(rsrc, &member.rsrc)?,
            has_unread: cache.has_unread(data) || cache.has_unread(rsrc),
        };
        // Files that share a stream are not decoded anew, but given anew.
        work.charge(contents.data.len(), "")
            .and_then(|()| work.charge(contents.rsrc.len(), ""))
            .map_err(|_| Reason::OverBudget)?;
        if let Some(crc) = member.crc {
            let register = crc32_update(u32::MAX, contents.data);
            if !crc32_update(register, contents.rsrc) != crc {
                return Err(Reason::Checksum);
            }
        }
        Ok(contents)
    }

    fn metadata(&self, member: &Member) -> Metadata {
        let finder = &member.finder;
        let mut metadata = Metadata::new()
            .with_type_creator(finder.file_type, finder.creator)
            .with_modified(Timestamp::from_mac(finder.modified, true))
            .with_created(Timestamp::from_mac(finder.created, true))
            .with_finder_flags(finder.flags);
        if member.data.size > 0 || member.rsrc.size > 0 {
            metadata = metadata.with_compression_method(match self.codec {
                Codec::Deflate => "deflate",
                Codec::Old { .. } => "lz77+huff",
            });
        }
        metadata
    }

    fn visit_members(
        &self,
        note: &mut dyn FnMut(usize, Reason),
        visitor: &mut dyn FnMut(&Entry<'_>) -> Result<bool>,
    ) -> Result<()> {
        let mut work = Self::work_for(&self.parts);
        let mut cache = Cache::default();
        for (index, member) in self.members.iter().enumerate() {
            let contents = match self.read(member, &mut cache, &mut work) {
                Ok(contents) => contents,
                Err(reason) => {
                    note(index, reason);
                    continue;
                }
            };
            if contents.has_unread {
                note(index, Reason::Unread);
            }
            let path = format!("{}/{}", self.prefix, member.path);
            let metadata = self.metadata(member);
            let entry = Entry::new(&path, &self.prefix, contents.data).with_metadata(&metadata);
            if !visitor(&entry)? {
                return Ok(());
            }
            if ResourceFork::is_valid(contents.rsrc) {
                let rsrc_path = format!("{path}{RESOURCE_FORK_SUFFIX}");
                if !visitor(&Entry::new(&rsrc_path, &path, contents.rsrc))? {
                    return Ok(());
                }
            } else if !contents.rsrc.is_empty() {
                note(index, Reason::ResourceFork);
            }
        }
        Ok(())
    }

    // The file at `path`, and whether its resource fork is meant.
    fn find(&self, path: &str) -> Option<(&Named, bool)> {
        let (path, is_rsrc) = match path.strip_suffix(RESOURCE_FORK_SUFFIX) {
            Some(path) => (path, true),
            None => (path, false),
        };
        let named = self.names.get(&path.to_lowercase())?;
        let member = self.members.get(named.member)?;
        (!is_rsrc || member.rsrc.size > 0).then_some((named, is_rsrc))
    }
}

impl Container for InstallerViseContainer {
    fn prefix(&self) -> &str {
        &self.prefix
    }

    fn visit(&self, visitor: &mut dyn FnMut(&Entry<'_>) -> Result<bool>) -> Result<()> {
        let mut problems = [(0, 0); Reason::ALL.len()];
        let result = self.visit_members(
            &mut |member, reason| {
                let (count, first) = &mut problems[reason as usize];
                if *count == 0 {
                    *first = member;
                }
                *count += 1;
            },
            visitor,
        );
        for ((count, first), found) in self.problems.iter().zip(problems) {
            count.store(found.0, Ordering::Relaxed);
            first.store(found.1, Ordering::Relaxed);
        }
        self.visited.store(true, Ordering::Release);
        result
    }

    // Damage to files is only known once they have been visited.
    fn skipped_entries(&self) -> Option<String> {
        let mut found = self.damage.clone();
        if self.visited.load(Ordering::Acquire) {
            for (reason, (count, first)) in Reason::ALL.iter().zip(&self.problems) {
                let count = count.load(Ordering::Relaxed);
                let member = self.members.get(first.load(Ordering::Relaxed));
                if let Some(member) = member.filter(|_| count > 0) {
                    let which = if count > 1 { "first" } else { "namely" };
                    found.push(format!(
                        "{count} file(s) {}, {which} '{}'",
                        reason.text(),
                        member.path
                    ));
                }
            }
        }
        (!found.is_empty()).then(|| format!("Installer VISE: {}", found.join("; ")))
    }

    fn empty_directories(&self) -> &[String] {
        &self.empty_directories
    }

    #[cfg(feature = "dos")]
    fn consumed_siblings(&self) -> &[String] {
        &self.consumed
    }

    fn info(&self) -> ContainerInfo {
        ContainerInfo {
            path: self.prefix.clone(),
            format: ContainerFormat::InstallerVise,
            entry_count: Some(self.members.len()),
        }
    }

    // Files are not kept, so `get_file` has nothing to lend.
    fn read_file(&self, path: &str) -> Option<Cow<'_, [u8]>> {
        let (named, is_rsrc) = self.find(path)?;
        let before = self.lookup_work.load(Ordering::Relaxed);
        let mut work = Self::work_for(&self.parts);
        let spent = work
            .remaining()
            .saturating_sub((before as u64).saturating_mul(LOOKUP_UNIT));
        work.charge(usize::try_from(spent).ok()?, "").ok()?;
        let mut cache = Cache::default();
        let contents = self.read(&self.members[named.member], &mut cache, &mut work);
        // An update lost to another thread only makes the bound looser.
        let left = usize::try_from(work.remaining() / LOOKUP_UNIT).unwrap_or(usize::MAX);
        self.lookup_work.store(left, Ordering::Relaxed);
        let contents = contents.ok()?;
        let fork = if is_rsrc {
            contents.rsrc
        } else {
            contents.data
        };
        Some(Cow::Owned(parts::copy_of(fork).ok()?))
    }

    fn has_file(&self, path: &str) -> bool {
        self.find(path).is_some()
    }

    fn has_resource_fork(&self, path: &str) -> bool {
        self.has_file(&format!("{path}{RESOURCE_FORK_SUFFIX}"))
    }

    // The key the names are found by.
    fn sibling_key(&self, path: &str) -> String {
        path.to_lowercase()
    }

    #[cfg(feature = "dos")]
    fn read_cue_file(&self, sheet: &str, name: &str, limit: u64) -> Option<Cow<'_, [u8]>> {
        let path = match sheet.rsplit_once('/') {
            Some((directory, _)) => format!("{directory}/{name}"),
            None => name.into(),
        };
        let size = self.members[self.find(&path)?.0.member].data.size;
        if size as u64 > limit {
            return None;
        }
        self.read_file(&path)
    }

    // A name must lead back to the entry it is of.
    #[cfg(feature = "dos")]
    fn replay_matches(&self, path: &str, _data: &[u8]) -> bool {
        self.find(path).is_some_and(|(named, _)| named.is_alone)
    }
}

#[cfg(test)]
mod tests;
