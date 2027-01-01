//! Microsoft Cabinet (`MSCF`) reader.
//!
//! Written from the format description in `docs/cab/`.

mod cache;
mod folder;
mod listing;
mod lzx;
mod quantum;
mod set;
mod window;

use core::cell::RefCell;
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use crate::compat::{Box, Cow, FastMap, String, ToString, Vec, format, vec};
use crate::error::{Error, Result};
use crate::format::ContainerFormat;
use crate::sanitize_archive_path;
use crate::{Container, ContainerInfo, Entry, Metadata, Timestamp};

use cache::{FolderCache, copy_of};
use folder::{Contents, Effort, Method, Pieces, extent_of};
use listing::{Listing, embedded_cabinets, starts_cabinet};

// Why members are left out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
enum Reason {
    Damaged,
    Checksum,
    Truncated,
    Unsupported,
    EarlierCabinet,
    LaterCabinet,
    TooLarge,
    OverBudget,
}

type Decoded<T> = core::result::Result<T, Reason>;

impl Reason {
    const ALL: [Self; 8] = [
        Self::Damaged,
        Self::Checksum,
        Self::Truncated,
        Self::Unsupported,
        Self::EarlierCabinet,
        Self::LaterCabinet,
        Self::TooLarge,
        Self::OverBudget,
    ];

    const fn text(self) -> &'static str {
        match self {
            Self::Damaged => "has damaged compressed data",
            Self::Checksum => "fails its checksum",
            Self::Truncated => "extends past the end of its data",
            Self::Unsupported => "uses an unsupported compression method",
            Self::EarlierCabinet => "starts in an earlier cabinet, which is not available",
            Self::LaterCabinet => "continues in a later cabinet, which is not available",
            Self::TooLarge => "is too large to hold in memory",
            Self::OverBudget => "exceeds the size budget for this cabinet",
        }
    }
}

// Folders up to this size are kept decoded between lookups.
const MAX_CACHED_FOLDER: u64 = 64 * 1024 * 1024;
// Work that lookups may cause, per byte of the set and at least.
const LOOKUP_RATIO: u64 = 4096;
const LOOKUP_FLOOR: u64 = 64 * 1024 * 1024;
// Work is counted in units of this many bytes, so that it fits an atomic.
const LOOKUP_UNIT: u64 = 1024;

// Cabinets read from one program, and problems of a file that are named.
const MAX_EMBEDDED: usize = 1024;
const MAX_DAMAGE: usize = 16;

struct Cabinet {
    listing: Listing,
    data: Vec<u8>,
}

impl Cabinet {
    // `data` may go on after the cabinet.
    fn copy_of(data: &[u8]) -> Result<Self> {
        let listing =
            Listing::read(data).ok_or_else(|| Error::invalid_format("Damaged cabinet header"))?;
        let mut copy = Vec::new();
        copy.try_reserve_exact(listing.end)
            .map_err(|_| Error::decompression("Cabinet: cannot allocate a copy"))?;
        copy.extend_from_slice(&data[..listing.end]);
        Ok(Self {
            listing,
            data: copy,
        })
    }

    fn from_file(mut data: Vec<u8>) -> Option<Self> {
        let listing = Listing::read(&data)?;
        data.truncate(listing.end);
        Some(Self { listing, data })
    }
}

/// Check if data is a Microsoft cabinet, or an executable with one.
#[must_use]
pub fn is_cab_archive(data: &[u8]) -> bool {
    starts_cabinet(data) || embedded_cabinets(data).next().is_some()
}

/// Position of the file `name` in a set that another file, which `has_file`
/// finds, is read through; `None` for a file to be opened on its own.
#[must_use]
pub fn volume_position(name: &str, data: &[u8], has_file: &dyn Fn(&str) -> bool) -> Option<usize> {
    let listing = Listing::read(data)?;
    let previous = listing.previous.as_deref()?;
    (listing.starts_inside_folder() && set::is_other_file(previous, name) && has_file(previous))
        .then_some(usize::from(listing.index))
}

/// Whether a file that starts with `head`, its first 36 bytes, can be one of a set.
pub(crate) fn starts_volume(head: &[u8]) -> bool {
    starts_cabinet(head)
}

struct Member {
    cabinet: usize,
    // Index into the file table of `cabinet`.
    file: usize,
}

// A folder, joined from its pieces in consecutive cabinets.
struct Folder {
    // Cabinet and index of the folder there.
    pieces: Vec<(usize, usize)>,
    starts_earlier: bool,
    ends_later: bool,
    // By offset.
    members: Vec<Member>,
    // How far into the folder its members reach.
    needed: u64,
}

// Where the first member of some name is.
struct Named {
    folder: usize,
    member: usize,
    // No other member has the same name.
    alone: bool,
}

/// Read-only Microsoft cabinet set.
///
/// Folders are solid and can be far larger than memory, so members are
/// decoded while the set is visited, or again when one is looked up.
pub struct CabContainer {
    prefix: String,
    cabinets: Vec<Cabinet>,
    folders: Vec<Folder>,
    consumed: Vec<String>,
    // What is wrong with the tables or the set.
    damage: Vec<String>,
    names: FastMap<String, Named>,
    // Bytes of all cabinets.
    input_len: u64,
    lookup_work: AtomicUsize,
    cache: FolderCache,
    // Outcome of the latest visit: members left out, and whose reason to give.
    skipped: AtomicUsize,
    first_skipped: AtomicUsize,
    first_reason: AtomicUsize,
    visited: AtomicBool,
}

impl CabContainer {
    /// Open the archive in `data`, which is called `name`. `sibling` is asked
    /// for the other files of the set by name, in the same directory as `name`.
    ///
    /// # Errors
    ///
    /// Fails if `data` is not a Microsoft cabinet, or an executable with one,
    /// if its header is damaged, or if `depth` is zero.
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
        let mut damage = Vec::new();
        let firsts = if starts_cabinet(data) {
            vec![Cabinet::copy_of(data)?]
        } else {
            if embedded_cabinets(data).nth(MAX_EMBEDDED).is_some() {
                damage.push(format!("only the first {MAX_EMBEDDED} cabinets are read"));
            }
            embedded_cabinets(data)
                .take(MAX_EMBEDDED)
                .map(|range| Cabinet::copy_of(&data[range]))
                .collect::<Result<Vec<_>>>()?
        };
        if firsts.is_empty() {
            return Err(Error::invalid_format("Not a cabinet"));
        }

        let mut container = Self {
            prefix,
            cabinets: Vec::new(),
            folders: Vec::new(),
            consumed: Vec::new(),
            damage,
            names: FastMap::default(),
            input_len: 0,
            lookup_work: AtomicUsize::new(0),
            cache: FolderCache::default(),
            skipped: AtomicUsize::new(0),
            first_skipped: AtomicUsize::new(0),
            first_reason: AtomicUsize::new(0),
            visited: AtomicBool::new(false),
        };
        // Files asked for by the sets so far: a file belongs to one set only,
        // so the cabinets of a program cannot each hold a copy of it.
        let mut used = FastMap::<String, ()>::default();
        for first in firsts {
            let asked = RefCell::new(Vec::new());
            let set = set::join(first, name, &|wanted| {
                let key = wanted.to_lowercase();
                if used.contains_key(&key) {
                    return None;
                }
                asked.borrow_mut().push(key);
                sibling(wanted)
            });
            used.extend(asked.into_inner().into_iter().map(|key| (key, ())));
            container.damage.extend(set.damage);
            container.consumed.extend(set.consumed);
            container.add_set(set.cabinets);
        }
        let unnamed = container.damage.len().saturating_sub(MAX_DAMAGE);
        if unnamed > 0 {
            container.damage.truncate(MAX_DAMAGE);
            container.damage.push(format!("{unnamed} more problems"));
        }
        container.input_len = container
            .cabinets
            .iter()
            .map(|cabinet| cabinet.data.len() as u64)
            .sum();
        let work = container
            .input_len
            .saturating_mul(LOOKUP_RATIO)
            .max(LOOKUP_FLOOR);
        container.lookup_work =
            AtomicUsize::new(usize::try_from(work / LOOKUP_UNIT).unwrap_or(usize::MAX));
        container.names = container.index_names();
        Ok(container)
    }

    fn index_names(&self) -> FastMap<String, Named> {
        let mut names = FastMap::<String, Named>::default();
        for (folder, members) in self.folders.iter().enumerate() {
            for (index, member) in members.members.iter().enumerate() {
                names
                    .entry(self.path_of(member).to_lowercase())
                    .and_modify(|named| named.alone = false)
                    .or_insert(Named {
                        folder,
                        member: index,
                        alone: true,
                    });
            }
        }
        names
    }

    fn find(&self, path: &str) -> Option<&Named> {
        self.names.get(&path.to_lowercase())
    }

    fn file_named(&self, named: &Named) -> &listing::File {
        file_of(
            &self.cabinets,
            &self.folders[named.folder].members[named.member],
        )
    }

    fn read_member(&self, named: &Named, effort: &mut Effort) -> Option<Vec<u8>> {
        let file = self.file_named(named);
        if file.size == 0 {
            return Some(Vec::new());
        }
        let folder = &self.folders[named.folder];
        let offset = u64::from(file.offset);
        let size = usize::try_from(file.size).ok()?;
        let method = self.method_of(folder);
        let needed = folder.needed;
        if needed > MAX_CACHED_FOLDER {
            let mut contents = self.open_folder(folder, method, needed, effort).ok()?;
            return copy_of(contents.member(offset, file.size, effort).ok()?);
        }
        effort.deliver(size).ok()?;
        let start = usize::try_from(offset).ok()?;
        self.cache
            .copy(named.folder, start..start.checked_add(size)?, || {
                self.open_folder(folder, method, needed, effort)
                    .map(|contents| contents.into_start(needed, effort))
                    .unwrap_or_default()
            })
    }

    // Names, as passed to `sibling`, of the files that were used.
    pub(crate) fn consumed_siblings(&self) -> &[String] {
        &self.consumed
    }

    // Adds cabinets each of which goes on with the last folder of the one before.
    fn add_set(&mut self, cabinets: Vec<Cabinet>) {
        let first_cabinet = self.cabinets.len();
        let first_folder = self.folders.len();
        // Members that a later cabinet lists again.
        let mut listed = FastMap::<(usize, u32, u32, u16, Vec<u8>), ()>::default();
        let mut bad_folders = 0usize;
        for cabinet in cabinets {
            let number = self.cabinets.len();
            let listing = &cabinet.listing;
            let is_first = number == first_cabinet;
            if listing.incomplete {
                self.damage.push("the file list is incomplete".to_string());
            }

            let mut base = self.folders.len();
            let shared = usize::from(!is_first);
            if let Some(folder) = self.folders.last_mut().filter(|_| !is_first) {
                base -= 1;
                folder.pieces.push((number, 0));
                folder.ends_later = false;
            }
            for index in shared..listing.folders.len() {
                self.folders.push(Folder {
                    pieces: vec![(number, index)],
                    starts_earlier: index == 0 && listing.starts_inside_folder(),
                    ends_later: false,
                    members: Vec::new(),
                    needed: 0,
                });
            }
            let ends_inside_folder = listing.ends_inside_folder();
            if ends_inside_folder {
                if let Some(folder) = self.folders.last_mut() {
                    folder.ends_later = true;
                }
            }

            for (index, file) in listing.files.iter().enumerate() {
                let Some(folder) = listing.folder_of(file) else {
                    bad_folders += 1;
                    continue;
                };
                let continued = !is_first && file.is_continued();
                if continued || ends_inside_folder {
                    let name = cabinet.data[file.name.clone()].to_vec();
                    let key = (base + folder, file.offset, file.size, file.date, name);
                    if continued && listed.contains_key(&key) {
                        continue;
                    }
                    listed.insert(key, ());
                }
                self.folders[base + folder].members.push(Member {
                    cabinet: number,
                    file: index,
                });
            }
            self.cabinets.push(cabinet);
        }
        if bad_folders > 0 {
            self.damage
                .push(format!("files that belong to no folder: {bad_folders}"));
        }
        for folder in &mut self.folders[first_folder..] {
            let cabinets = &self.cabinets;
            folder.needed = folder
                .members
                .iter()
                .map(|member| file_of(cabinets, member))
                .filter(|file| file.size > 0)
                .map(|file| u64::from(file.offset) + u64::from(file.size))
                .max()
                .unwrap_or(0);
            folder
                .members
                .sort_by_key(|member| file_of(cabinets, member).offset);
        }
    }

    fn members(&self) -> impl Iterator<Item = &Member> {
        self.folders.iter().flat_map(|folder| &folder.members)
    }

    // Paths of all members, without the prefix.
    pub(crate) fn paths(&self) -> impl Iterator<Item = String> + '_ {
        self.members().map(|member| self.path_of(member))
    }

    fn path_of(&self, member: &Member) -> String {
        let cabinet = &self.cabinets[member.cabinet];
        let file = file_of(&self.cabinets, member);
        let name = cabinet
            .listing
            .path_of(file, &cabinet.data)
            .replace('\\', "/");
        let parts: Vec<_> = name.split('/').filter(|part| !part.is_empty()).collect();
        if parts.is_empty() {
            "_".to_string()
        } else {
            sanitize_archive_path(&parts.join("/")).into_owned()
        }
    }

    fn visit_members(
        &self,
        note: &mut dyn FnMut(usize, Reason),
        visitor: &mut dyn FnMut(&Entry<'_>) -> Result<bool>,
    ) -> Result<()> {
        let mut effort = Effort::for_input(self.input_len);
        let mut index = 0;
        for folder in &self.folders {
            let method = self.method_of(folder);
            let name = match method {
                Ok(method) => method.to_string(),
                Err(_) => "unknown".to_string(),
            };
            let mut contents = self.open_folder(folder, method, folder.needed, &mut effort);

            for member in &folder.members {
                let number = index;
                index += 1;
                let file = file_of(&self.cabinets, member);
                let data = match (&mut contents, file.size) {
                    (_, 0) => Ok(&[][..]),
                    (Ok(contents), size) => {
                        contents.member(u64::from(file.offset), size, &mut effort)
                    }
                    (Err(reason), _) => Err(*reason),
                };
                let data = match data {
                    Ok(data) => data,
                    Err(reason) => {
                        note(number, reason);
                        continue;
                    }
                };
                let path = format!("{}/{}", self.prefix, self.path_of(member));
                let metadata = Metadata::new()
                    .with_compression_method(name.as_str())
                    .with_modified(Timestamp::from_dos(file.date, file.time))
                    .with_dos_word(Some(u32::from(file.attributes)));
                let entry = Entry::new(&path, &self.prefix, data).with_metadata(&metadata);
                if !visitor(&entry)? {
                    return Ok(());
                }
            }
        }
        Ok(())
    }

    fn method_of(&self, folder: &Folder) -> Decoded<Method> {
        let kind = folder.pieces.first().map_or(0, |&(cabinet, index)| {
            self.cabinets[cabinet].listing.folders[index].kind
        });
        Method::from_kind(kind)
    }

    fn open_folder<'a>(
        &'a self,
        folder: &'a Folder,
        method: Decoded<Method>,
        needed: u64,
        effort: &mut Effort,
    ) -> Decoded<Contents<'a>> {
        // Nothing asks for the folder's data.
        if needed == 0 {
            return Err(Reason::Truncated);
        }
        if folder.starts_earlier {
            return Err(Reason::EarlierCabinet);
        }
        let method = method?;
        let pieces = Pieces::new(
            &self.cabinets,
            &folder.pieces,
            folder.ends_later,
            method.max_packed(),
        );
        let extent = extent_of(pieces.clone(), needed, effort);
        Ok(Contents::new(pieces, extent, Box::new(method.decoder())))
    }
}

fn file_of<'a>(cabinets: &'a [Cabinet], member: &Member) -> &'a listing::File {
    &cabinets[member.cabinet].listing.files[member.file]
}

impl Container for CabContainer {
    fn prefix(&self) -> &str {
        &self.prefix
    }

    fn visit(&self, visitor: &mut dyn FnMut(&Entry<'_>) -> Result<bool>) -> Result<()> {
        let mut skipped = 0;
        let mut first = (0, Reason::Damaged);
        let result = self.visit_members(
            &mut |number, reason| {
                if skipped == 0 {
                    first = (number, reason);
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
        let mut parts = self.damage.clone();
        let skipped = self.skipped.load(Ordering::Relaxed);
        if self.visited.load(Ordering::Acquire) && skipped > 0 {
            let first = self.first_skipped.load(Ordering::Relaxed);
            let reason = Reason::ALL.get(self.first_reason.load(Ordering::Relaxed));
            if let (Some(member), Some(reason)) = (self.members().nth(first), reason) {
                let more = match skipped - 1 {
                    0 => String::new(),
                    others => format!(" (and {others} more files were left out)"),
                };
                parts.push(format!(
                    "'{}' {}{more}",
                    self.path_of(member),
                    reason.text()
                ));
            }
        }
        (!parts.is_empty()).then(|| format!("Cabinet: {}", parts.join("; ")))
    }

    fn info(&self) -> ContainerInfo {
        ContainerInfo {
            path: self.prefix.clone(),
            format: ContainerFormat::Cab,
            entry_count: Some(self.members().count()),
        }
    }

    fn read_file(&self, path: &str) -> Option<Cow<'_, [u8]>> {
        let named = self.find(path)?;
        let work = self.lookup_work.load(Ordering::Relaxed);
        let mut effort =
            Effort::for_lookup(self.input_len, (work as u64).saturating_mul(LOOKUP_UNIT));
        let before = effort.total();
        let data = self.read_member(named, &mut effort);
        let spent = (before - effort.total()).div_ceil(LOOKUP_UNIT);
        // An update lost to another thread only makes the bound looser.
        self.lookup_work.store(
            work.saturating_sub(usize::try_from(spent).unwrap_or(usize::MAX)),
            Ordering::Relaxed,
        );
        data.map(Cow::Owned)
    }

    fn has_file(&self, path: &str) -> bool {
        self.find(path).is_some()
    }

    fn read_cue_file(&self, sheet: &str, name: &str, limit: u64) -> Option<Cow<'_, [u8]>> {
        let path = match sheet.rsplit_once('/') {
            Some((directory, _)) => format!("{directory}/{name}"),
            None => name.to_string(),
        };
        let size = self.file_named(self.find(&path)?).size;
        if u64::from(size) > limit {
            return None;
        }
        self.read_file(&path)
    }

    // The key the names are found by.
    fn sibling_key(&self, path: &str) -> String {
        path.to_lowercase()
    }

    // Members are not kept, so a name must lead back to the entry it is of.
    fn replay_matches(&self, path: &str, _data: &[u8]) -> bool {
        self.find(path).is_some_and(|named| named.alone)
    }
}

#[cfg(test)]
mod tests;
