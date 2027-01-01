//! `Inno Setup` installer reader.
//!
//! Written from the format description in `docs/inno/`.

mod blocks;
mod chunk;
mod codepages;
mod digest;
mod early;
mod locate;
mod names;
mod records;
mod slices;
mod version;

use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
#[cfg(not(all(feature = "no_std", not(feature = "std"))))]
use std::sync::Mutex;

use super::listing::{OUTPUT_RATIO, copy_of, slice};
use crate::compat::{Cow, FastMap, String, ToString, Vec, format, vec};
use crate::error::{Error, Result};
use crate::limits::OutputBudget;
use crate::{Container, ContainerFormat, ContainerInfo, Entry, Metadata};

use chunk::{Contents, Decoded, Method, Reason};
use locate::{Kind, locate};
use names::Encoding;
use records::Location;
use slices::{Loaded, Naming, Place, Set, Storage};
use version::Layout;

const MAX_FIRST_BLOCK: usize = 64 * 1024 * 1024;
const MAX_SECOND_BLOCK: usize = 256 * 1024 * 1024;
const ENCRYPTION_HEADER: usize = 53;

// Chunks up to this size are kept decoded between lookups.
#[cfg(not(all(feature = "no_std", not(feature = "std"))))]
const MAX_CACHED_CHUNK: u64 = 64 * 1024 * 1024;
// Work that lookups may cause, per byte of the set and at least.
const LOOKUP_RATIO: u64 = 4096;
const LOOKUP_FLOOR: u64 = 64 * 1024 * 1024;
// Work is counted in units of this many bytes, so that it fits an atomic.
const LOOKUP_UNIT: u64 = 1024;
// Longer names are not those of files.
const MAX_BASE: usize = 255;
// Missing files that are named.
const MAX_NAMED: usize = 4;

/// Check if data is an Inno Setup installer, or the setup header of one that
/// is in a file of its own.
#[must_use]
pub fn is_inno_setup(data: &[u8]) -> bool {
    locate(data).is_some()
}

// `name` without `ending`, whatever its case.
fn without_ending<'a>(name: &'a str, ending: &str) -> Option<&'a str> {
    let (base, found) = name.split_at_checked(name.len().checked_sub(ending.len())?)?;
    found.eq_ignore_ascii_case(ending).then_some(base)
}

/// Position of the file `name` in a set that another file, which `has_file`
/// finds, is read through; `None` for a file to be opened on its own.
#[must_use]
pub fn volume_position(name: &str, data: &[u8], has_file: &dyn Fn(&str) -> bool) -> Option<usize> {
    let has_header = slices::is_slice(data);
    if !has_header && !data.starts_with(chunk::MAGIC) {
        return None;
    }
    let digits = |text: &str| {
        text.parse::<usize>()
            .ok()
            .filter(|&number| number > 0 && !text.starts_with('+'))
    };
    let (base, position) = if let Some(stem) = without_ending(name, ".bin") {
        let (base, number) = stem.rsplit_once('-')?;
        let letter = number.chars().last().filter(char::is_ascii_alphabetic);
        let disk = digits(number.trim_end_matches(|c| Some(c) == letter))?;
        let within = letter.map_or(0, |letter| {
            usize::from(letter.to_ascii_lowercase() as u8 - b'a') + 1
        });
        (base, disk.saturating_mul(32).saturating_add(within))
    } else {
        let (base, number) = name.rsplit_once('.')?;
        (base, digits(number)?)
    };
    let headers: &[String] = if has_header {
        &[
            format!("{base}.exe"),
            format!("{base}-0.bin"),
            "setup.0".to_string(),
        ]
    } else {
        // The oldest sets, whose data has no header.
        &[format!("{base}.0")]
    };
    headers
        .iter()
        .any(|name| has_file(name))
        .then_some(position)
}

struct Member {
    path: String,
    location: usize,
}

// Files compressed together.
struct Chunk {
    place: Place,
    method: Method,
    encrypted: bool,
    // Where its last file ends.
    needed: u64,
    // By offset.
    members: Vec<usize>,
}

// Where the first member of some name is.
struct Named {
    chunk: usize,
    member: usize,
    // No other member has the same name.
    alone: bool,
}

// What the setup header says.
struct Setup {
    files: Vec<(String, u32)>,
    locations: Vec<Location>,
    base_filename: Option<String>,
    naming: Naming,
}

/// Read-only Inno Setup installer.
///
/// Members are decoded while the installer is visited, or again when one is
/// looked up.
pub struct InnoSetupContainer {
    prefix: String,
    consumed: Vec<String>,
    members: Vec<Member>,
    locations: Vec<Location>,
    chunks: Vec<Chunk>,
    storage: Storage,
    // Problems that opening already showed.
    damage: Vec<String>,
    names: FastMap<String, Named>,
    // Bytes of all files of the set.
    input_len: usize,
    lookup_work: AtomicUsize,
    #[cfg(not(all(feature = "no_std", not(feature = "std"))))]
    cache: Mutex<Option<(usize, Vec<u8>)>>,
    // Outcome of the latest visit: members left out, and whose reason to give.
    skipped: AtomicUsize,
    first_skipped: AtomicUsize,
    first_reason: AtomicUsize,
    visited: AtomicBool,
}

fn invalid(what: &str) -> Error {
    Error::invalid_format(format!("Inno Setup: the setup header {what}"))
}

fn read_setup(data: &[u8], start: usize, layout: Layout) -> Result<Setup> {
    let (_, len) = version::identify(&data[start..]).ok_or_else(|| invalid("is damaged"))?;
    let mut at = start + len;
    if layout.from(6, 5, 0) {
        let head = slice(data, at, ENCRYPTION_HEADER).ok_or_else(|| invalid("is cut off"))?;
        let stored = super::listing::le32(head, 0);
        if stored != Some(crate::formats::common::crc32::crc32(&head[4..])) || head[4] > 2 {
            return Err(invalid("is damaged"));
        }
        if head[4] == 2 {
            return Err(Error::unsupported("encrypted Inno Setup installer"));
        }
        at += ENCRYPTION_HEADER;
    }
    let (first, at) = blocks::read_block(data, at, &layout, MAX_FIRST_BLOCK).map_err(invalid)?;
    let (layout, header) = [Some(layout), layout.second()]
        .into_iter()
        .flatten()
        .find_map(|layout| Some((layout, records::read_first(&first, layout)?)))
        .ok_or_else(|| {
            let version = layout.name();
            if layout.is_too_new() {
                Error::unsupported(format!("Inno Setup {version}"))
            } else {
                Error::invalid_format(format!(
                    "Inno Setup: the setup header does not have the layout of version {version}"
                ))
            }
        })?;
    let (second, _) = blocks::read_block(data, at, &layout, MAX_SECOND_BLOCK).map_err(invalid)?;
    let locations = records::read_locations(&second, layout, header.locations, header.method)
        .ok_or_else(|| invalid("has a damaged list of file locations"))?;
    drop(second);

    let encoding = Encoding::of(&layout, &header.languages);
    Ok(Setup {
        base_filename: header.base_filename.map(|raw| encoding.decode(raw)),
        naming: Naming::of(&layout, header.slices_per_disk),
        files: names::paths(header.files, &encoding, header.uninstall_dir).collect(),
        locations,
    })
}

// The names the files of a set may start with.
fn bases(name: &str, external: bool, base_filename: Option<String>) -> Vec<String> {
    let own = without_ending(name, "-0.bin")
        .or_else(|| name.rsplit_once('.').map(|(stem, _)| stem))
        .unwrap_or(name);
    let mut bases = vec![own.to_string()];
    if let Some(base) = base_filename.filter(|base| {
        (1..=MAX_BASE).contains(&base.len()) && !base.contains(['\\', '/', ':', '\0'])
    }) {
        // The name `setup.0` says nothing.
        let first = external && name.eq_ignore_ascii_case("setup.0");
        bases.insert(usize::from(!first), base);
    }
    bases.push("setup".to_string());
    let mut seen = Vec::new();
    bases.retain(|base| {
        let key = base.to_lowercase();
        let new = !seen.contains(&key);
        seen.push(key);
        new
    });
    bases
}

// Bounds what a visit or a lookup does.
struct Effort {
    delivered: OutputBudget,
    // Bytes read and written by the decoders.
    work: u64,
}

impl Effort {
    fn start(&mut self, chunk: &Chunk) -> Decoded<()> {
        self.work = chunk
            .needed
            .checked_add(chunk.place.packed)
            .and_then(|cost| self.work.checked_sub(cost))
            .ok_or(Reason::OverBudget)?;
        Ok(())
    }

    fn deliver(&mut self, size: u64) -> Decoded<()> {
        let size = usize::try_from(size).map_err(|_| Reason::TooLarge)?;
        self.delivered
            .charge(size, "")
            .map_err(|_| Reason::OverBudget)
    }
}

impl InnoSetupContainer {
    /// Open `data`, a file called `name`. `sibling` is asked for other files
    /// by name, in the same directory as `name`.
    ///
    /// # Errors
    ///
    /// Fails if `data` is not an Inno Setup installer, if its setup header is
    /// damaged, encrypted or of an unknown version, or if `depth` is zero.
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
        let header =
            locate(data).ok_or_else(|| Error::invalid_format("Not an Inno Setup installer"))?;
        let plain = matches!(
            header.kind,
            Kind::Early(early::Kind::Is | early::Kind::I108)
        );
        let setup = match header.kind {
            Kind::Records(layout) => read_setup(data, header.start, layout)?,
            Kind::Early(kind) => {
                let (files, locations) = early::read(data, &header, kind).map_err(invalid)?;
                Setup {
                    files,
                    locations,
                    base_filename: None,
                    naming: Naming::Dot,
                }
            }
            Kind::Unknown => {
                return Err(Error::unsupported("this version of Inno Setup"));
            }
        };

        let mut container = Self {
            prefix,
            consumed: Vec::new(),
            members: Vec::new(),
            locations: setup.locations,
            chunks: Vec::new(),
            storage: Storage::Slices(FastMap::default()),
            damage: Vec::new(),
            names: FastMap::default(),
            input_len: data.len(),
            lookup_work: AtomicUsize::new(0),
            #[cfg(not(all(feature = "no_std", not(feature = "std"))))]
            cache: Mutex::new(None),
            skipped: AtomicUsize::new(0),
            first_skipped: AtomicUsize::new(0),
            first_reason: AtomicUsize::new(0),
            visited: AtomicBool::new(false),
        };
        container.add_members(setup.files, header.chunks.is_some());
        if container.members.is_empty() {
            container.damage.push("the installer lists no files".into());
        }

        if let Some(start) = header.chunks {
            container.storage = container.copy_chunks(&data[start..])?;
        } else {
            let set = Set {
                bases: bases(name, header.external, setup.base_filename),
                naming: setup.naming,
                plain,
                sibling,
            };
            let places = container.chunks.iter().map(|chunk| chunk.place);
            let Loaded {
                storage,
                consumed,
                missing,
                len,
            } = set.load(places);
            container.storage = storage;
            container.consumed = consumed;
            container.input_len = container
                .input_len
                .saturating_add(usize::try_from(len).unwrap_or(usize::MAX));
            if !missing.is_empty() {
                let more = missing.len().saturating_sub(MAX_NAMED);
                let mut text = missing[..missing.len() - more].join("', '");
                text = format!("missing files of the set: '{text}'");
                if more > 0 {
                    text = format!("{text} and {more} more");
                }
                container.damage.push(text);
            }
        }

        let work = (container.input_len as u64)
            .saturating_mul(LOOKUP_RATIO)
            .max(LOOKUP_FLOOR);
        container.lookup_work =
            AtomicUsize::new(usize::try_from(work / LOOKUP_UNIT).unwrap_or(usize::MAX));
        container.index_names();
        Ok(container)
    }

    // Names, as passed to `sibling`, of the files that were used.
    pub(crate) fn consumed_siblings(&self) -> &[String] {
        &self.consumed
    }

    // `inside` says that the chunks are not in slices.
    fn add_members(&mut self, files: Vec<(String, u32)>, inside: bool) {
        // The chunk of each location, also of those no file refers to.
        let mut chunks = FastMap::<(Place, Method, bool), usize>::default();
        let mut chunk_of = Vec::new();
        for location in &self.locations {
            let place = location
                .slices
                .filter(|&(first, last)| !inside || (first == 0 && last == 0))
                .map(|(first, last)| Place {
                    first,
                    last,
                    start: location.start,
                    packed: location.packed,
                });
            let end = location.offset.checked_add(location.size);
            let Some((place, end)) = place.zip(end) else {
                chunk_of.push(None);
                continue;
            };
            let index = *chunks
                .entry((place, location.method, location.encrypted))
                .or_insert_with(|| {
                    self.chunks.push(Chunk {
                        place,
                        method: location.method,
                        encrypted: location.encrypted,
                        needed: 0,
                        members: Vec::new(),
                    });
                    self.chunks.len() - 1
                });
            let chunk = &mut self.chunks[index];
            chunk.needed = chunk.needed.max(end);
            chunk_of.push(Some(index));
        }

        let mut seen = FastMap::<(String, u32), ()>::default();
        let mut misplaced = 0usize;
        for (path, number) in files {
            if seen.insert((path.clone(), number), ()).is_some() {
                continue;
            }
            let location = usize::try_from(number).unwrap_or(usize::MAX);
            let Some(chunk) = chunk_of.get(location).copied().flatten() else {
                if misplaced == 0 {
                    self.damage
                        .push(format!("'{path}' {}", Reason::BadPlace.text()));
                }
                misplaced += 1;
                continue;
            };
            self.chunks[chunk].members.push(self.members.len());
            self.members.push(Member { path, location });
        }
        if misplaced > 1 {
            self.damage
                .push(format!("so have {} more files", misplaced - 1));
        }

        self.chunks.retain(|chunk| !chunk.members.is_empty());
        for chunk in &mut self.chunks {
            let (members, locations) = (&self.members, &self.locations);
            chunk
                .members
                .sort_by_key(|&member| locations[members[member].location].offset);
        }
    }

    // The part of the installer from the first chunk to the last.
    fn copy_chunks(&self, data: &[u8]) -> Result<Storage> {
        let places = || self.chunks.iter().map(|chunk| chunk.place);
        let len = data.len() as u64;
        let start = places()
            .map(|place| place.start)
            .min()
            .unwrap_or(0)
            .min(len);
        let end = places()
            .map(|place| {
                place
                    .start
                    .saturating_add(chunk::MAGIC.len() as u64)
                    .saturating_add(place.packed)
            })
            .max()
            .unwrap_or(0)
            .clamp(start, len);
        let range = usize::try_from(start).ok().zip(usize::try_from(end).ok());
        let part = range.and_then(|(start, end)| data.get(start..end));
        let data = copy_of(part.unwrap_or_default())
            .map_err(|_| Error::decompression("Inno Setup: cannot allocate a copy"))?;
        Ok(Storage::Inside { data, start })
    }

    fn index_names(&mut self) {
        for (chunk, members) in self.chunks.iter().enumerate() {
            for &member in &members.members {
                self.names
                    .entry(self.members[member].path.to_lowercase())
                    .and_modify(|named| named.alone = false)
                    .or_insert(Named {
                        chunk,
                        member,
                        alone: true,
                    });
            }
        }
    }

    fn find(&self, path: &str) -> Option<&Named> {
        self.names.get(&path.to_lowercase())
    }

    fn location_of(&self, member: usize) -> &Location {
        &self.locations[self.members[member].location]
    }

    fn open_chunk(&self, chunk: &Chunk, effort: &mut Effort) -> Decoded<Contents<'_>> {
        if chunk.encrypted {
            return Err(Reason::Encrypted);
        }
        if chunk.method == Method::Zstandard {
            return Err(Reason::Unsupported);
        }
        let packed = self.storage.packed(&chunk.place, &mut effort.work)?;
        effort.start(chunk)?;
        let contents = Contents::open(chunk.method, packed, chunk.needed)?;
        // Nothing in the files of a sound installer.
        effort.work = effort.work.saturating_sub(contents.excess);
        Ok(contents)
    }

    fn read_member(&self, named: &Named, effort: &mut Effort) -> Option<Vec<u8>> {
        let chunk = &self.chunks[named.chunk];
        let location = self.location_of(named.member);
        if location.size == 0 && !chunk.encrypted {
            return Some(finish(location, &[]).ok()?.into_owned());
        }
        effort.deliver(location.size).ok()?;
        #[cfg(not(all(feature = "no_std", not(feature = "std"))))]
        if chunk.method != Method::Stored && chunk.needed <= MAX_CACHED_CHUNK {
            let mut last = self.cache.lock().ok()?;
            if last
                .as_ref()
                .is_none_or(|(cached, _)| *cached != named.chunk)
            {
                // Frees the old contents first.
                *last = None;
                let contents = self.open_chunk(chunk, effort).ok()?;
                *last = Some((named.chunk, contents.into_all()));
            }
            let start = usize::try_from(location.offset).ok()?;
            let end = start.checked_add(usize::try_from(location.size).ok()?)?;
            let data = last.as_ref()?.1.get(start..end)?;
            return Some(finish(location, data).ok()?.into_owned());
        }
        let mut contents = self.open_chunk(chunk, effort).ok()?;
        let data = contents.file(location.offset, location.size).ok()?;
        Some(finish(location, data).ok()?.into_owned())
    }

    fn visit_members(
        &self,
        note: &mut dyn FnMut(usize, Reason),
        visitor: &mut dyn FnMut(&Entry<'_>) -> Result<bool>,
    ) -> Result<()> {
        let mut effort = Effort {
            delivered: OutputBudget::for_input(self.input_len, OUTPUT_RATIO),
            work: (self.input_len as u64)
                .saturating_mul(OUTPUT_RATIO)
                .max(LOOKUP_FLOOR),
        };
        for chunk in &self.chunks {
            let mut contents = self.open_chunk(chunk, &mut effort);
            for &member in &chunk.members {
                let location = self.location_of(member);
                let data = match &mut contents {
                    // Whatever became of the rest.
                    _ if location.size == 0 && !chunk.encrypted => Ok(&[][..]),
                    Ok(contents) => effort
                        .deliver(location.size)
                        .and_then(|()| contents.file(location.offset, location.size)),
                    Err(reason) => Err(*reason),
                };
                let data = match data.and_then(|data| finish(location, data)) {
                    Ok(data) => data,
                    Err(reason) => {
                        note(member, reason);
                        continue;
                    }
                };
                let path = format!("{}/{}", self.prefix, self.members[member].path);
                let metadata = Metadata::new()
                    .with_compression_method(chunk.method.name())
                    .with_modified(location.modified);
                let entry = Entry::new(&path, &self.prefix, &data).with_metadata(&metadata);
                if !visitor(&entry)? {
                    return Ok(());
                }
            }
        }
        Ok(())
    }
}

// Undoes the call filter and verifies the checksum.
fn finish<'a>(location: &Location, data: &'a [u8]) -> Decoded<Cow<'a, [u8]>> {
    let data = match location.filter {
        Some(filter) => {
            let mut copy = copy_of(data).map_err(|_| Reason::TooLarge)?;
            filter.undo(&mut copy);
            Cow::Owned(copy)
        }
        None => Cow::Borrowed(data),
    };
    if location.checksum.matches(&data) {
        Ok(data)
    } else {
        Err(Reason::Checksum)
    }
}

impl Container for InnoSetupContainer {
    fn prefix(&self) -> &str {
        &self.prefix
    }

    fn visit(&self, visitor: &mut dyn FnMut(&Entry<'_>) -> Result<bool>) -> Result<()> {
        let mut skipped = 0;
        let mut first = (0, Reason::Damaged);
        let result = self.visit_members(
            &mut |member, reason| {
                if skipped == 0 {
                    first = (member, reason);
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
            let first = self.members.get(self.first_skipped.load(Ordering::Relaxed));
            let reason = Reason::ALL.get(self.first_reason.load(Ordering::Relaxed));
            if let Some((member, reason)) = first.zip(reason) {
                let more = match skipped - 1 {
                    0 => String::new(),
                    others => format!(" (and {others} more files were left out)"),
                };
                parts.push(format!("'{}' {}{more}", member.path, reason.text()));
            }
        }
        (!parts.is_empty()).then(|| format!("Inno Setup: {}", parts.join("; ")))
    }

    fn info(&self) -> ContainerInfo {
        ContainerInfo {
            path: self.prefix.clone(),
            format: ContainerFormat::InnoSetup,
            entry_count: Some(self.members.len()),
        }
    }

    fn read_file(&self, path: &str) -> Option<Cow<'_, [u8]>> {
        let named = self.find(path)?;
        let units = self.lookup_work.load(Ordering::Relaxed);
        let work = (units as u64).saturating_mul(LOOKUP_UNIT);
        let mut effort = Effort {
            delivered: OutputBudget::for_input(self.input_len, OUTPUT_RATIO),
            work,
        };
        let data = self.read_member(named, &mut effort);
        let spent = (work - effort.work).div_ceil(LOOKUP_UNIT);
        // An update lost to another thread only makes the bound looser.
        self.lookup_work.store(
            units.saturating_sub(usize::try_from(spent).unwrap_or(usize::MAX)),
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
        if self.location_of(self.find(&path)?.member).size > limit {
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
