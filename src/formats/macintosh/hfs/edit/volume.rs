//! Volumes of HFS and HFS Plus, which differ in what `Format` describes.
use super::{
    Allocation,
    btree::{Change, Keys, Tree},
    check_name, classic,
    format::{FILE, FILE_THREAD, FOLDER, FOLDER_THREAD, FORK_KINDS, ForkFields, Format, put_long},
    invalid, long,
    plus::{self, Attributes, Limits},
    space::{Extent, Geometry, Patches, Placed, Space, blocks, full},
    unsupported, word,
};
use crate::{
    EditErrorKind, Error, Result,
    edit::{
        ArchiveEditor, MemberData, MemberName, Payload,
        attributes::{self, AttributeEdits, FileAttributes, encode},
        budget::{Budget, limit_error},
    },
    formats::macintosh::edit_forks::check_no_fork,
};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    io::Write,
    ops::Range,
};

const ROOT: u32 = 2;
const EXTENTS_ID: u32 = 3;
const CATALOG_ID: u32 = 4;
const BAD_BLOCKS_ID: u32 = 5;
const FIRST_ID: u32 = 16;
const FORK_SUFFIX: &str = "/..namedfork/rsrc";
const MAX_DEPTH: usize = 128;
const HEADER: usize = 1024;

// Change a count by `delta`.
fn adjust(target: &mut [u8], delta: i64) -> Result<()> {
    let wide = target.len() == 4;
    let old = if wide {
        long(target, 0)
    } else {
        word(target, 0)
    };
    let new = old as i64 + delta;
    if let (true, Ok(new)) = (wide, u32::try_from(new)) {
        target.copy_from_slice(&new.to_be_bytes());
    } else if let (false, Ok(new)) = (wide, u16::try_from(new)) {
        target.copy_from_slice(&new.to_be_bytes());
    } else {
        return Err(full("an HFS folder or volume holds too many items"));
    }
    Ok(())
}
fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_owned()
    } else {
        format!("{dir}/{name}")
    }
}

/// Extent records of the forks that have more extents than their own record
/// takes: the first block of each record in its fork, and its extents.
type Overflow = BTreeMap<(u32, u8), Vec<(u32, Vec<Extent>)>>;

#[derive(Default)]
struct Fork {
    size: usize,
    extents: Vec<Extent>,
    // First blocks of its records in the extents overflow file.
    overflow: Vec<u32>,
}
struct File {
    id: u32,
    parent: u32,
    name: Vec<u8>,
    // Its catalog data in the catalog file.
    record: Range<usize>,
    // None if it is not listed.
    entry: Option<usize>,
    limits: Limits,
    thread: bool,
    forks: [Fork; 2],
}
struct Folder {
    id: u32,
    parent: u32,
    name: Vec<u8>,
    // Why it has to stay.
    kept: Option<&'static str>,
    // Whether what is in it has to stay too.
    locked: bool,
    // Whether it counts the folders in it.
    counts: bool,
    // Not for users, along with all that is in it.
    private: bool,
}
struct Entry {
    path: String,
    lossless: bool,
    target: Target,
}
#[derive(Clone, Copy)]
enum Target {
    Folder(usize),
    Fork(usize, usize),
}

pub(super) struct Volume {
    format: &'static Format,
    // The part of the image that it takes.
    range: Range<usize>,
    geometry: Geometry,
    entries: Vec<Entry>,
    files: Vec<File>,
    folders: Vec<Folder>,
    folder_ids: HashMap<u32, usize>,
    // By lookup key; the root is the empty one.
    by_path: BTreeMap<String, usize>,
    catalog: Fork,
    extents: Fork,
    attributes_file: Fork,
    attributes: Attributes,
    // The parts of the allocation bitmap in the image.
    bitmap: Vec<Range<usize>>,
    // Why the volume only takes edits that move nothing.
    fixed: Option<&'static str>,
    // Counts the folders that a commit creates.
    budget: Budget,
}

// Reads the extents of forks and claims their blocks.
struct Claims {
    format: &'static Format,
    space: Allocation,
    overflow: Overflow,
}
impl Claims {
    fn fork(&mut self, record: &[u8], fields: ForkFields, fork: (u32, u8)) -> Result<Fork> {
        let format = self.format;
        let mut result = Fork {
            size: format.fork_size(record, fields)?,
            extents: format.read_extents(&record[fields.extents..])?,
            overflow: Vec::new(),
        };
        // Claimed one by one, so that their sum stays within the volume.
        let mut total = 0;
        let mut claim = |extents: &[Extent]| -> Result<usize> {
            for &(start, len) in extents {
                total += self.space.claim(start as usize, len as usize)?.len();
            }
            Ok(total)
        };
        let mut total = claim(&result.extents)?;
        for (first, extents) in self.overflow.remove(&fork).unwrap_or_default() {
            if first != blocks(&result.extents) || extents.is_empty() {
                return Err(invalid());
            }
            total = claim(&extents)?;
            result.overflow.push(first);
            result.extents.extend(extents);
        }
        let allocated = format.allocated(record, fields, self.space.size)?;
        if result.size > total || allocated.is_some_and(|n| n != total) {
            return Err(unsupported());
        }
        Ok(result)
    }
    // All records of the extents overflow file.
    fn read_overflow(&mut self, tree: &Tree<'_>) -> Result<()> {
        let format = self.format;
        tree.walk(|row| {
            let (key, data) = format.extents.split(&tree.bytes()[row])?;
            let (fork, first) = format.split_extents_key(key).ok_or_else(unsupported)?;
            if data.len() != format.extents_size() {
                return Err(unsupported());
            }
            let extents = format.read_extents(data)?;
            self.overflow
                .entry(fork)
                .or_default()
                .push((first, extents));
            Ok(())
        })
    }
}

fn gather(bytes: &[u8], parts: &[Range<usize>]) -> Vec<u8> {
    let parts: Vec<_> = parts.iter().map(|part| &bytes[part.clone()]).collect();
    parts.concat()
}

// What the catalog says besides the files and folders.
#[derive(Default)]
struct Catalog {
    // Folder or file ID, with the kind of thread, the parent and the name.
    threads: HashMap<u32, (u8, u32, Vec<u8>)>,
    // Numbers of items and folders that each folder says it holds.
    said: HashMap<u32, (usize, usize)>,
    children: HashMap<u32, (usize, usize)>,
}

impl Volume {
    /// Open the volume in this part of an image, which has a header and its
    /// alternate copy.
    pub fn open(bytes: &[u8], range: Range<usize>, budget: &mut Budget) -> Result<Self> {
        let volume = &bytes[range.clone()];
        let header = volume.get(HEADER..HEADER + 512).ok_or_else(unsupported)?;
        let mut fixed = None;
        let mut journal = Vec::new();
        let (format, space, geometry, map) = if &header[..2] == b"BD" {
            let (space, map) = classic::space(volume, header)?;
            (&classic::HFS, space, classic::geometry(header), Some(map))
        } else {
            let (format, known) = plus::format_of(volume, header)?;
            if !known {
                fixed = Some("the order of its names is unknown");
            } else if plus::is_protected(header) {
                fixed = Some("the volume encrypts its files");
            }
            journal = plus::journal(volume, header)?;
            let space = plus::space(bytes, &range, header)?;
            (format, space, plus::geometry(header, range.start), None)
        };
        let mut claims = Claims {
            format,
            space,
            overflow: Overflow::new(),
        };
        let fields = &format.header;
        let extents = claims.fork(header, fields.extents, (EXTENTS_ID, 0))?;
        let load = |fork: &Fork| geometry.load(bytes, &fork.extents, fork.size);
        let extents_tree = (extents.size > 0)
            .then(|| Tree::parse(load(&extents)))
            .transpose()?;
        if let Some(tree) = &extents_tree {
            claims.read_overflow(tree)?;
        }
        let catalog = claims.fork(header, fields.catalog, (CATALOG_ID, 0))?;
        let mut attributes_file = Fork::default();
        let mut attributes = Attributes::default();
        let bitmap = if let Some(map) = map {
            vec![map]
        } else {
            let file = claims.fork(header, plus::ALLOCATION, (plus::ALLOCATION_ID, 0))?;
            claims.fork(header, plus::STARTUP, (plus::STARTUP_ID, 0))?;
            attributes_file = claims.fork(header, plus::ATTRIBUTES, (plus::ATTRIBUTES_ID, 0))?;
            Placed::new(geometry, &file.extents).split(0..file.size)
        };
        if attributes_file.size > 0 {
            let tree = Tree::parse(load(&attributes_file))?;
            attributes = Attributes::read(&tree, &mut claims.space, budget)?;
            if !attributes.known
                || !plus::has_known_keys(&tree, false)
                || tree.check(plus::ATTRIBUTE_KEYS).is_err()
            {
                fixed = Some("the attributes file is damaged or of an unknown kind");
            }
        }
        let tree = Tree::parse(load(&catalog))?;
        let mut volume = Self {
            format,
            range: range.clone(),
            geometry,
            entries: Vec::new(),
            files: Vec::new(),
            folders: Vec::new(),
            folder_ids: HashMap::new(),
            by_path: BTreeMap::new(),
            catalog,
            extents,
            attributes_file,
            attributes,
            bitmap,
            fixed,
            budget: budget.child(),
        };
        let found = volume.read_catalog(&tree, &mut claims, &journal, budget)?;
        for (&(id, _), records) in &claims.overflow {
            if id != BAD_BLOCKS_ID {
                volume.fixed = Some("the volume has extents of an unknown file");
            }
            for &(start, len) in records.iter().flat_map(|(_, extents)| extents) {
                claims.space.claim(start as usize, len as usize)?;
            }
        }
        let map = gather(bytes, &volume.bitmap);
        claims.space.bitmap(&map)?;
        let alternate = &bytes[range.end - HEADER..];
        if !format.wide {
            let (files, folders) = (volume.files.len(), volume.folders.len());
            classic::check_mounted(header, alternate, &claims.space, &map, files, folders)?;
        }
        let keys = |tree: &Tree<'_>, padded| !format.wide || plus::has_known_keys(tree, padded);
        if extents_tree.is_none_or(|tree| !keys(&tree, true) || tree.check(format.extents).is_err())
        {
            volume.fixed = Some("the extents overflow file is damaged");
        } else if !keys(&tree, false) || tree.check(format.catalog).is_err() {
            volume.fixed = Some("the catalog is damaged");
        } else if volume.fixed.is_none() {
            volume.fixed = volume.inconsistency(header, alternate, &map, &found);
        }
        volume.list(budget)?;
        Ok(volume)
    }

    fn read_catalog(
        &mut self,
        tree: &Tree<'_>,
        claims: &mut Claims,
        journal: &[u32],
        budget: &mut Budget,
    ) -> Result<Catalog> {
        let format = self.format;
        let mut found = Catalog::default();
        let mut ids = HashSet::new();
        tree.walk(|row| {
            let (key, b) = format.catalog.split(&tree.bytes()[row.clone()])?;
            let (parent, name) = format.split_key(key).ok_or_else(invalid)?;
            budget.charge(1, name.len(), 0)?;
            let kind = format.kind(b);
            if matches!(kind, FOLDER | FILE) {
                let children = found.children.entry(parent).or_default();
                children.0 += 1;
                children.1 += usize::from(kind == FOLDER);
            }
            match kind {
                FOLDER => {
                    if b.len() < 12 {
                        return Err(invalid());
                    }
                    let id = long(b, format.folder_id) as u32;
                    if !ids.insert(id) {
                        return Err(invalid());
                    }
                    let mut folder = Folder {
                        id,
                        parent,
                        name: name.to_vec(),
                        kept: None,
                        locked: false,
                        counts: false,
                        private: false,
                    };
                    if b.len() < format.folder_size {
                        self.fixed = Some("the catalog has folder records of an unknown kind");
                    } else if format.wide {
                        let (limits, locked, counts) = plus::folder_limits(b);
                        folder.kept = limits.kept;
                        folder.locked = locked;
                        folder.counts = counts;
                        folder.private = plus::is_private(parent, name);
                    } else if word(b, 2) != 0 {
                        folder.kept = Some("the folder has unknown flags");
                    }
                    let subfolders = if folder.counts {
                        long(b, plus::SUBFOLDERS)
                    } else {
                        0
                    };
                    found.said.insert(id, (format.number(b, 4), subfolders));
                    self.folder_ids.insert(id, self.folders.len());
                    self.folders.push(folder);
                }
                FILE => {
                    if b.len() < format.file_size {
                        return Err(invalid());
                    }
                    let id = long(b, format.file_id) as u32;
                    if id < FIRST_ID || !ids.insert(id) {
                        return Err(invalid());
                    }
                    let mut forks = [Fork::default(), Fork::default()];
                    for ((fork, fields), kind) in forks.iter_mut().zip(format.forks).zip(FORK_KINDS)
                    {
                        *fork = claims.fork(b, fields, (id, kind))?;
                    }
                    let mut limits = Limits::default();
                    if format.wide {
                        limits = plus::file_limits(b, self.attributes.compressed.contains(&id));
                        let start = forks[0].extents.first().map(|extent| extent.0);
                        if start.is_some_and(|start| journal.contains(&start))
                            || plus::is_journal(parent, name)
                        {
                            limits.kept = Some("the file holds the journal of the volume");
                        }
                    } else if b[2] & 1 != 0 {
                        limits.kept = Some("the file is locked");
                    }
                    self.files.push(File {
                        id,
                        parent,
                        name: name.to_vec(),
                        record: row.end - b.len()..row.end,
                        entry: None,
                        limits,
                        thread: false,
                        forks,
                    });
                }
                FOLDER_THREAD | FILE_THREAD => {
                    let (above, name) = format.split_thread(b);
                    found.threads.insert(parent, (kind, above, name));
                }
                _ => return Err(unsupported()),
            }
            Ok(())
        })?;
        Ok(found)
    }

    // What an edit that moves something would build on, but does not hold.
    fn inconsistency(
        &mut self,
        header: &[u8],
        alternate: &[u8],
        map: &[u8],
        found: &Catalog,
    ) -> Option<&'static str> {
        let (format, geometry) = (self.format, self.geometry);
        let fields = &format.header;
        if [&self.catalog, &self.extents, &self.attributes_file]
            .iter()
            .any(|fork| blocks(&fork.extents) as usize * geometry.block != fork.size)
        {
            return Some("a tree of the volume does not fill its blocks");
        }
        if fields
            .fixed
            .iter()
            .any(|field| header[field.clone()] != alternate[field.clone()])
        {
            return Some("the alternate header of the volume describes another one");
        }
        let free = Space::new(map, geometry.count as u32).free;
        if free as usize != format.number(header, fields.free) {
            return Some("the free block count is wrong");
        }
        let names = self.files.iter().map(|file| &file.name);
        let mut names = names.chain(self.folders.iter().map(|folder| &folder.name));
        if format.wide && !names.all(|name| super::unicode::is_decomposed(name)) {
            return Some("the catalog has names in a form that HFS Plus does not allow");
        }
        let mut threads = found.threads.len();
        for folder in &self.folders {
            match found.threads.get(&folder.id) {
                Some((FOLDER_THREAD, parent, name))
                    if (*parent, name) == (folder.parent, &folder.name) =>
                {
                    threads -= 1;
                }
                _ => return Some("a folder has no matching thread record"),
            }
            let mut held = found.children.get(&folder.id).copied().unwrap_or_default();
            if !folder.counts {
                held.1 = 0;
            }
            if found.said[&folder.id] != held {
                return Some("a folder counts its items wrong");
            }
        }
        for file in &mut self.files {
            if let Some((kind, parent, name)) = found.threads.get(&file.id) {
                if (*kind, *parent, name) != (FILE_THREAD, file.parent, &file.name) {
                    return Some("a file has no matching thread record");
                }
                file.thread = true;
                threads -= 1;
            } else if format.wide {
                return Some("a file has no matching thread record");
            }
        }
        if threads != 0 {
            return Some("a thread record has no file or folder");
        }
        let ids = self.files.iter().map(|file| file.id);
        let ids = ids.chain(self.folders.iter().map(|folder| folder.id));
        // Attributes that have lost their file would go to a new one.
        let ids = ids.chain(self.attributes.records.keys().copied());
        if ids.max().unwrap_or(0) as usize >= long(header, fields.next_id)
            || self.files.len() != long(header, fields.files)
            || self.folders.len() != long(header, fields.folders) + 1
            || !self
                .folders
                .iter()
                .any(|dir| (dir.id, dir.parent) == (ROOT, 1))
            || self
                .folders
                .iter()
                .any(|dir| dir.id < FIRST_ID && dir.id != ROOT)
        {
            return Some("the volume counts its files, folders or IDs wrong");
        }
        // Other volumes and startup programs refer to these by their IDs.
        for folder in &mut self.folders {
            let startup = fields.startup.clone().step_by(4);
            if startup
                .into_iter()
                .any(|at| long(header, at) == folder.id as usize)
            {
                folder.kept = Some("the system starts up from the folder or opens it");
            }
        }
        None
    }

    // The path of an item, and whether edits can name it. None if it is not for
    // users.
    fn path(&self, name: &[u8], mut parent: u32) -> Result<Option<(String, bool)>> {
        let decode = self.format.names.decode;
        let mut names = vec![name];
        while parent != ROOT {
            let folder = &self.folders[*self.folder_ids.get(&parent).ok_or_else(invalid)?];
            if names.len() > MAX_DEPTH {
                return Err(unsupported());
            }
            if folder.private {
                return Ok(None);
            }
            names.push(&folder.name);
            parent = folder.parent;
        }
        let parts = names.iter().rev().map(|name| decode(name));
        let mut parts: Vec<_> = parts.map(Option::unwrap_or_default).collect();
        let lossless = parts.iter().all(|part| check_name(part).is_ok());
        if !lossless {
            // As readers show it.
            for part in &mut parts {
                *part = crate::sanitize_path_component(part);
            }
        }
        Ok(Some((parts.join("/"), lossless)))
    }

    fn list(&mut self, budget: &mut Budget) -> Result<()> {
        let fold = self.format.names.fold;
        let mut entries = Vec::new();
        for (i, folder) in self.folders.iter().enumerate() {
            if folder.id == ROOT {
                self.by_path.insert(String::new(), i);
                continue;
            }
            if folder.private {
                continue;
            }
            let Ok(path) = self.path(&folder.name, folder.parent) else {
                self.fixed = Some("the volume has a folder without a path");
                continue;
            };
            let Some((path, lossless)) = path else {
                continue;
            };
            budget.charge(1, path.len(), 0)?;
            if lossless {
                self.by_path.insert(fold(&path), i);
            }
            entries.push(Entry {
                path,
                lossless,
                target: Target::Folder(i),
            });
        }
        for i in 0..self.files.len() {
            let file = &self.files[i];
            let Some((path, lossless)) = self.path(&file.name, file.parent)? else {
                continue;
            };
            self.files[i].entry = Some(entries.len());
            budget.charge(2, 2 * path.len() + FORK_SUFFIX.len(), 0)?;
            let resource = format!("{path}{FORK_SUFFIX}");
            for (fork, path) in [path, resource].into_iter().enumerate() {
                entries.push(Entry {
                    path,
                    lossless,
                    target: Target::Fork(i, fork),
                });
            }
        }
        self.entries = entries;
        Ok(())
    }

    fn refuse<T>(&self, i: usize, reason: &str) -> Result<T> {
        let path = &self.entries[i].path;
        Err(Error::edit(EditErrorKind::UnsupportedMember, path, reason))
    }
    fn check_movable(&self, path: &str) -> Result<()> {
        match self.fixed {
            Some(reason) => Err(Error::edit(
                EditErrorKind::UnsupportedMember,
                path,
                format!("only edits of the same size are possible: {reason}"),
            )),
            None => Ok(()),
        }
    }
    fn check_fork_size(&self, len: usize) -> Result<()> {
        if len > self.format.max_fork {
            return Err(limit_error("HFS fork size"));
        }
        Ok(())
    }
    // Refuse to take an item out of a locked folder.
    fn check_parent(&self, i: usize, parent: u32) -> Result<()> {
        let folder = self.folder_ids.get(&parent);
        if folder.is_some_and(|&folder| self.folders[folder].locked) {
            return self.refuse(i, "the folder of the item is locked");
        }
        Ok(())
    }
    fn fork(&self, i: usize) -> Result<(&File, &Fork)> {
        match self.entries[i].target {
            Target::Fork(file, fork) => {
                let file = &self.files[file];
                Ok((file, &file.forks[fork]))
            }
            Target::Folder(_) => self.refuse(i, "the member is a folder"),
        }
    }
    fn fold(&self, path: &str) -> String {
        (self.format.names.fold)(path)
    }
    // The deepest stored folder above `path`, and the rest of the path.
    fn split_stored<'p>(&self, path: &'p str) -> (usize, &'p str) {
        // Folding works on each name, so it keeps the slashes.
        let folded = self.fold(path);
        path.rmatch_indices('/')
            .zip(folded.rmatch_indices('/'))
            .find_map(|((i, _), (end, _))| {
                Some((*self.by_path.get(&folded[..end])?, &path[i + 1..]))
            })
            .unwrap_or_else(|| (self.by_path.get("").copied().unwrap_or(0), path))
    }

    /// The parts of the volume that the edits change.
    pub fn patches<'a>(
        &self,
        bytes: &[u8],
        changes: &'a BTreeMap<usize, Payload<'a>>,
        adds: &'a [(String, Vec<u8>)],
        deleted: &BTreeSet<usize>,
        edits: Option<AttributeEdits>,
    ) -> Result<Patches<'a>> {
        let geometry = self.geometry;
        let mut patches = Patches::default();
        let mut edits = edits.unwrap_or_default();
        let catalog = Placed::new(geometry, &self.catalog.extents);
        let mut records = Records {
            stored: |file: usize| gather(bytes, &catalog.split(self.files[file].record.clone())),
            edited: BTreeMap::new(),
        };
        for (i, file) in self.files.iter().enumerate() {
            let entry = file.entry.map(|entry| &self.entries[entry].path);
            if let Some(attributes) = entry.and_then(|path| edits.take(self, path)) {
                let mut record = records.take(i);
                self.format.fields.patch(&mut record, &attributes)?;
                records.edited.insert(i, record);
            }
        }
        let mut moves = !adds.is_empty() || !deleted.is_empty();
        for (&i, data) in changes {
            self.validate_size(i, data.len())?;
            let (_, fork) = self.fork(i)?;
            if data.len() == fork.size {
                patches.put(geometry, &fork.extents, data, false);
            } else {
                moves = true;
            }
        }
        if !moves {
            for (i, record) in records.edited {
                patches.set_split(&catalog, self.files[i].record.start, &record);
            }
            edits.finish()?;
            return Ok(patches);
        }
        self.check_movable("")?;
        let fields = &self.format.header;
        let header = self.range.start + HEADER;
        let mut commit = Commit {
            volume: self,
            format: self.format,
            geometry,
            patches,
            space: Space::new(&gather(bytes, &self.bitmap), geometry.count as u32),
            header: bytes[header..header + fields.size].to_vec(),
            catalog: Vec::new(),
            overflow: BTreeMap::new(),
            attributes: Vec::new(),
            held: BTreeMap::new(),
        };
        // Some tools miscount what the root holds, which no reader depends on.
        if let Some([files, folders]) = fields.root {
            let count = |parent: &u32| *parent == ROOT;
            let in_root = [
                self.files
                    .iter()
                    .map(|file| file.parent)
                    .filter(count)
                    .count(),
                self.folders
                    .iter()
                    .map(|dir| dir.parent)
                    .filter(count)
                    .count(),
            ];
            for (at, count) in [files, folders].into_iter().zip(in_root) {
                commit.header[at..at + 2].fill(0);
                commit.count(at..at + 2, count as i64)?;
            }
        }
        commit.remove(deleted, &mut records)?;
        commit.resize(changes, &mut records)?;
        commit.add(adds, &mut edits)?;
        edits.finish()?;
        for (i, record) in records.edited {
            let file = &self.files[i];
            let key = self.format.catalog_key(file.parent, &file.name);
            commit.catalog.push((key, Change::Replace(record)));
        }
        commit.finish(bytes)
    }
}

// Records of stored files as edited so far.
struct Records<F> {
    stored: F,
    edited: BTreeMap<usize, Vec<u8>>,
}
impl<F: Fn(usize) -> Vec<u8>> Records<F> {
    fn take(&mut self, file: usize) -> Vec<u8> {
        self.edited
            .remove(&file)
            .unwrap_or_else(|| (self.stored)(file))
    }
}

struct Commit<'a, 'v> {
    volume: &'v Volume,
    format: &'static Format,
    geometry: Geometry,
    patches: Patches<'a>,
    space: Space,
    header: Vec<u8>,
    catalog: Vec<(Vec<u8>, Change)>,
    // By key: whether the record is stored, and its new contents.
    overflow: BTreeMap<Vec<u8>, (bool, Option<Vec<u8>>)>,
    attributes: Vec<(Vec<u8>, Change)>,
    // How the numbers of items and folders in each folder change.
    held: BTreeMap<u32, (i64, i64)>,
}
impl<'a> Commit<'a, '_> {
    fn count(&mut self, at: Range<usize>, delta: i64) -> Result<()> {
        adjust(&mut self.header[at], delta)
    }
    // Count an item that `parent` gets or loses.
    fn count_item(&mut self, parent: u32, folder: bool, delta: i64) -> Result<()> {
        let held = self.held.entry(parent).or_default();
        held.0 += delta;
        let fields = &self.format.header;
        let all = if folder {
            held.1 += delta;
            fields.folders
        } else {
            fields.files
        };
        self.count(all..all + 4, delta)?;
        if let Some(root) = fields.root.filter(|_| parent == ROOT) {
            let at = root[usize::from(folder)];
            self.count(at..at + 2, delta)?;
        }
        Ok(())
    }
    fn drop_overflow(&mut self, fork: (u32, u8), records: &[u32]) {
        for &first in records {
            let key = self.format.extents_key(fork, first);
            self.overflow.insert(key, (true, None));
        }
    }
    // Store the extents that do not fit the record of the fork.
    fn put_overflow(&mut self, fork: (u32, u8), extents: &[Extent]) {
        let inline = self.format.inline;
        let mut first = blocks(&extents[..extents.len().min(inline)]);
        for part in extents.get(inline..).unwrap_or_default().chunks(inline) {
            let data = self.format.extent_record(part);
            let key = self.format.extents_key(fork, first);
            self.overflow.entry(key).or_insert((false, None)).1 = Some(data);
            first += blocks(part);
        }
    }
    fn blocks_for(&self, len: usize) -> Result<u32> {
        let blocks = len.div_ceil(self.geometry.block);
        if blocks > self.geometry.count {
            return Err(full("the volume is full"));
        }
        Ok(blocks as u32)
    }
    fn drop_attributes(&mut self, id: u32) {
        let volume = self.volume;
        for (key, extents) in volume.attributes.records.get(&id).into_iter().flatten() {
            self.attributes.push((key.clone(), Change::Delete));
            for &extent in extents {
                self.space.release(extent);
            }
        }
    }

    fn remove<F: Fn(usize) -> Vec<u8>>(
        &mut self,
        deleted: &BTreeSet<usize>,
        records: &mut Records<F>,
    ) -> Result<()> {
        let volume = self.volume;
        for &i in deleted {
            match volume.entries[i].target {
                Target::Folder(folder) => {
                    let folder = &volume.folders[folder];
                    let key = self.format.catalog_key(folder.parent, &folder.name);
                    self.catalog.push((key, Change::Delete));
                    let thread = self.format.catalog_key(folder.id, &[]);
                    self.catalog.push((thread, Change::Delete));
                    self.count_item(folder.parent, true, -1)?;
                    self.drop_attributes(folder.id);
                }
                Target::Fork(file, 1)
                    if (volume.files[file].entry).is_some_and(|entry| deleted.contains(&entry)) => {
                }
                Target::Fork(file, 1) => {
                    let mut record = records.take(file);
                    self.store(&mut record, file, 1, None)?;
                    records.edited.insert(file, record);
                }
                Target::Fork(file, _) => {
                    let file = &volume.files[file];
                    let key = self.format.catalog_key(file.parent, &file.name);
                    self.catalog.push((key, Change::Delete));
                    if file.thread {
                        let thread = self.format.catalog_key(file.id, &[]);
                        self.catalog.push((thread, Change::Delete));
                    }
                    self.count_item(file.parent, false, -1)?;
                    self.drop_attributes(file.id);
                    for (fork, kind) in file.forks.iter().zip(FORK_KINDS) {
                        self.drop_overflow((file.id, kind), &fork.overflow);
                        for &extent in &fork.extents {
                            self.space.release(extent);
                        }
                    }
                }
            }
        }
        // Nothing is left to count in these.
        for &i in deleted {
            if let Target::Folder(folder) = volume.entries[i].target {
                self.held.remove(&volume.folders[folder].id);
            }
        }
        Ok(())
    }

    fn resize<F: Fn(usize) -> Vec<u8>>(
        &mut self,
        changes: &'a BTreeMap<usize, Payload<'a>>,
        records: &mut Records<F>,
    ) -> Result<()> {
        let mut grown = Vec::new();
        for (&i, data) in changes {
            let Target::Fork(file, fork) = self.volume.entries[i].target else {
                return Err(invalid());
            };
            let old = &self.volume.files[file].forks[fork];
            if old.size == data.len() {
                continue;
            }
            if self.blocks_for(data.len())? > blocks(&old.extents) {
                // Free its blocks before any fork gets new ones.
                for &extent in &old.extents {
                    self.space.release(extent);
                }
                grown.push((file, fork, data));
            } else {
                let mut record = records.take(file);
                self.store(&mut record, file, fork, Some(data))?;
                records.edited.insert(file, record);
            }
        }
        for (file, fork, data) in grown {
            let mut record = records.take(file);
            self.store(&mut record, file, fork, Some(data))?;
            records.edited.insert(file, record);
        }
        Ok(())
    }

    // Store another length of a fork, whose blocks are free if it grows.
    fn store(
        &mut self,
        record: &mut [u8],
        file: usize,
        fork: usize,
        data: Option<&Payload<'a>>,
    ) -> Result<()> {
        let file = &self.volume.files[file];
        let old = &file.forks[fork];
        let len = data.map_or(0, Payload::len);
        let needed = self.blocks_for(len)?;
        let mut extents = Vec::new();
        if needed > blocks(&old.extents) {
            extents = self.space.take(needed, 1)?;
        } else {
            let mut left = needed;
            for &(start, len) in &old.extents {
                let kept = len.min(left);
                if kept > 0 {
                    extents.push((start, kept));
                }
                self.space.release((start + kept, len - kept));
                left -= kept;
            }
        }
        self.drop_overflow((file.id, FORK_KINDS[fork]), &old.overflow);
        if let Some(data) = data {
            self.patches.put(self.geometry, &extents, data, true);
        }
        self.describe(record, file.id, fork, len, &extents)
    }

    // Put where a fork is into the record of its file.
    fn describe(
        &mut self,
        record: &mut [u8],
        id: u32,
        fork: usize,
        len: usize,
        extents: &[Extent],
    ) -> Result<()> {
        let (fields, block) = (self.format.forks[fork], self.geometry.block);
        self.format.put_fork(record, fields, len, block, extents)?;
        self.put_overflow((id, FORK_KINDS[fork]), extents);
        Ok(())
    }

    fn new_id(&mut self) -> Result<u32> {
        let at = self.format.header.next_id;
        let id = long(&self.header, at) as u32;
        let next = id
            .checked_add(1)
            .ok_or_else(|| full("no catalog IDs are left"))?;
        self.header[at..at + 4].copy_from_slice(&next.to_be_bytes());
        Ok(id)
    }

    fn add(&mut self, adds: &'a [(String, Vec<u8>)], edits: &mut AttributeEdits) -> Result<()> {
        let volume = self.volume;
        let encode = |name: &str| (self.format.names.encode)(name).ok_or_else(invalid);
        let mut budget = volume.budget.child();
        let resources: HashMap<_, _> = adds
            .iter()
            .filter_map(|(path, data)| Some((path.strip_suffix(FORK_SUFFIX)?, data)))
            .map(|(owner, data)| (volume.fold(owner), data))
            .collect();
        // Folders of this commit by lookup key, in the order they are made.
        let mut created = HashMap::<String, u32>::new();
        let mut folders = Vec::new();
        for (path, data) in adds {
            if path.ends_with(FORK_SUFFIX) {
                continue;
            }
            let (stored, rest) = volume.split_stored(path);
            let mut parent = volume.folders[stored].id;
            let mut above = volume.fold(&path[..path.len() - rest.len()]);
            let staged_folder = rest.ends_with('/');
            let mut parts = rest.trim_end_matches('/').split('/').peekable();
            while let Some(name) = parts.next() {
                let key = join(above.trim_end_matches('/'), &volume.fold(name));
                let last = parts.peek().is_none();
                if last && !staged_folder {
                    let forks = [
                        data,
                        resources
                            .get(&key)
                            .copied()
                            .unwrap_or(const { &Vec::new() }),
                    ];
                    let attributes = edits.take(volume, path).unwrap_or_default();
                    self.add_file(parent, &encode(name)?, forks, &attributes)?;
                } else if let Some(&id) = created.get(&key) {
                    parent = id;
                } else {
                    // The transaction counts what is staged on its own.
                    if !last {
                        budget.charge(1, key.len(), 0)?;
                    }
                    let id = self.new_id()?;
                    self.count_item(parent, true, 1)?;
                    folders.push((id, parent, encode(name)?));
                    created.insert(key.clone(), id);
                    parent = id;
                }
                above = key;
            }
        }
        let counts = volume
            .folders
            .iter()
            .any(|dir| dir.id == ROOT && dir.counts);
        for (id, parent, name) in folders {
            let mut record = self.format.record(FOLDER, self.format.folder_size);
            put_long(&mut record, self.format.folder_id, id as usize)?;
            if self.format.wide {
                plus::set_flags(&mut record, true, counts);
            }
            let held = self.held.remove(&id).unwrap_or_default();
            self.adjust_folder(&mut record, held, counts)?;
            self.insert(parent, &name, id, record, FOLDER_THREAD)?;
        }
        Ok(())
    }
    // Change what the record of a folder counts.
    fn adjust_folder(&self, record: &mut [u8], held: (i64, i64), counts: bool) -> Result<()> {
        adjust(&mut record[self.format.number_at(4)], held.0)?;
        if counts {
            adjust(&mut record[plus::SUBFOLDERS..plus::SUBFOLDERS + 4], held.1)?;
        }
        Ok(())
    }
    // Add a file or folder with its thread record.
    fn insert(
        &mut self,
        parent: u32,
        name: &[u8],
        id: u32,
        record: Vec<u8>,
        thread: u8,
    ) -> Result<()> {
        let format = self.format;
        let key = format.catalog_key(parent, name);
        self.catalog.push((key, Change::Insert(record)));
        // HFS does without those of files.
        if thread == FOLDER_THREAD || format.wide {
            let record = format.thread(thread, parent, name)?;
            let key = format.catalog_key(id, &[]);
            self.catalog.push((key, Change::Insert(record)));
        }
        Ok(())
    }

    // Edits must not depend on the clock, so the dates are unset by default.
    fn add_file(
        &mut self,
        parent: u32,
        name: &[u8],
        forks: [&'a Vec<u8>; 2],
        attributes: &FileAttributes,
    ) -> Result<()> {
        let format = self.format;
        let id = self.new_id()?;
        let mut record = format.record(FILE, format.file_size);
        put_long(&mut record, format.file_id, id as usize)?;
        if format.wide {
            plus::set_flags(&mut record, false, false);
        }
        format.fields.patch(&mut record, attributes)?;
        for (i, data) in forks.into_iter().enumerate() {
            let needed = self.blocks_for(data.len())?;
            let extents = self.space.take(needed, 1)?;
            let payload = Payload::Slice(data);
            self.patches.put(self.geometry, &extents, &payload, true);
            self.describe(&mut record, id, i, data.len(), &extents)?;
        }
        self.count_item(parent, false, 1)?;
        self.insert(parent, name, id, record, FILE_THREAD)
    }

    // Change a tree of the volume, and lengthen its file if needed.
    fn change_tree(
        &mut self,
        mut tree: Tree<'_>,
        file: &Fork,
        keys: Keys,
        changes: Vec<(Vec<u8>, Change)>,
        fields: ForkFields,
        clump: usize,
    ) -> Result<Vec<Extent>> {
        let geometry = self.geometry;
        let mut extents = file.extents.clone();
        let node = tree.node_size();
        let clump = long(&self.header, clump);
        let space = &mut self.space;
        tree.apply(keys, changes, &mut |nodes| {
            // Each node stays in one piece.
            let unit = node.div_ceil(geometry.block) as u32;
            let blocks_for = |len: usize| u32::try_from(len.div_ceil(geometry.block));
            let least = blocks_for(nodes * node)
                .ok()
                .and_then(|len| len.checked_next_multiple_of(unit))
                .ok_or_else(|| full("the volume is full"))?;
            let clump = blocks_for(clump)
                .unwrap_or(1)
                .clamp(1, geometry.count as u32)
                .next_multiple_of(unit);
            space.extend(&mut extents, least, least.next_multiple_of(clump), unit)?;
            Ok(blocks(&extents) as usize * geometry.block)
        })?;
        let placed = Placed::new(geometry, &extents);
        for (at, node) in tree.take_dirty() {
            self.patches.set_split(&placed, at, &node);
        }
        let (size, block) = (tree.bytes().len(), geometry.block);
        (self.format).put_fork(&mut self.header, fields, size, block, &extents)?;
        Ok(extents)
    }

    fn finish(mut self, bytes: &[u8]) -> Result<Patches<'a>> {
        let (volume, format) = (self.volume, self.format);
        let fields = &format.header;
        let geometry = self.geometry;
        let load = |fork: &Fork| Tree::parse(geometry.load(bytes, &fork.extents, fork.size));
        let tree = load(&volume.catalog)?;
        for folder in &volume.folders {
            let held = self.held.remove(&folder.id).unwrap_or_default();
            if held == (0, 0) {
                continue;
            }
            let key = format.catalog_key(folder.parent, &folder.name);
            let stored = tree.get(format.catalog, &key)?.ok_or_else(invalid)?;
            let mut record = tree.bytes()[stored].to_vec();
            self.adjust_folder(&mut record, held, folder.counts)?;
            self.catalog.push((key, Change::Replace(record)));
        }
        let changes = std::mem::take(&mut self.catalog);
        let (at, clump) = (fields.catalog, fields.catalog_clump);
        let extents =
            self.change_tree(tree, &volume.catalog, format.catalog, changes, at, clump)?;
        if extents != volume.catalog.extents {
            self.drop_overflow((CATALOG_ID, 0), &volume.catalog.overflow);
            self.put_overflow((CATALOG_ID, 0), &extents);
        }
        let changes = std::mem::take(&mut self.attributes);
        if !changes.is_empty() {
            let (file, at) = (&volume.attributes_file, plus::ATTRIBUTES);
            let (tree, clump) = (load(file)?, at.size + 8);
            // The index can need more room for longer keys that come first.
            let extents = self.change_tree(tree, file, plus::ATTRIBUTE_KEYS, changes, at, clump)?;
            if extents != file.extents {
                self.drop_overflow((plus::ATTRIBUTES_ID, 0), &file.overflow);
                self.put_overflow((plus::ATTRIBUTES_ID, 0), &extents);
            }
        }
        let changes = std::mem::take(&mut self.overflow).into_iter();
        let changes = changes.filter_map(|(key, change)| match change {
            (true, Some(data)) => Some((key, Change::Replace(data))),
            (true, None) => Some((key, Change::Delete)),
            (false, Some(data)) => Some((key, Change::Insert(data))),
            (false, None) => None,
        });
        let changes = changes.collect();
        let (at, clump) = (fields.extents, fields.extents_clump);
        let extents = self.change_tree(
            load(&volume.extents)?,
            &volume.extents,
            format.extents,
            changes,
            at,
            clump,
        )?;
        if extents.len() > format.inline {
            return Err(full("the free space is too fragmented"));
        }

        let free = self.space.free.to_be_bytes();
        let at = format.number_at(fields.free);
        self.header[at.clone()].copy_from_slice(&free[4 - at.len()..]);
        if format.wide {
            plus::stamp(&mut self.header);
        }
        let alternate = volume.range.end - HEADER;
        self.patches.set(alternate, self.header.clone());
        self.patches.set(volume.range.start + HEADER, self.header);
        let mut map = self.space.bitmap;
        for part in volume.bitmap.iter().rev() {
            let bytes = map.split_off(map.len() - part.len());
            self.patches.set(part.start, bytes);
        }
        Ok(self.patches)
    }
}

impl ArchiveEditor for Volume {
    fn members(&self) -> Box<dyn Iterator<Item = MemberName<'_>> + '_> {
        Box::new(self.entries.iter().map(|entry| MemberName {
            path: &entry.path,
            alternate: None,
            directory: matches!(entry.target, Target::Folder(_)),
            lossless: entry.lossless,
        }))
    }
    fn has_resource_forks(&self) -> bool {
        true
    }
    fn allows_fork_add(&self) -> bool {
        true
    }
    fn key(&self, path: &str) -> String {
        self.fold(path)
    }
    fn validate_add(&self, path: &str) -> Result<()> {
        self.check_movable(path)?;
        let names = &self.format.names;
        let file = path.strip_suffix(FORK_SUFFIX).unwrap_or(path);
        let fail = |reason: &str| Err(Error::edit(EditErrorKind::InvalidPath, path, reason));
        if file.matches('/').count() >= MAX_DEPTH {
            return fail("folders are nested too deeply");
        }
        let (stored, rest) = self.split_stored(file);
        let mut len = file.len() - rest.len();
        for name in rest.split('/') {
            let encoded = (names.encode)(name).filter(|_| check_name(name).is_ok());
            let Some(encoded) = encoded else {
                return fail(names.rule);
            };
            // The key without a name is that of a thread record.
            let key = |name: &[u8]| self.format.catalog_key(ROOT, name);
            if (self.format.catalog.order)(&key(&encoded), &key(&[])).is_eq() {
                return fail("the volume ignores all characters of the name");
            }
            let stored = (names.decode)(&encoded).unwrap_or_default();
            len += stored.len() + 1;
        }
        if len - 1 > names.max_path {
            return fail("the path is longer than readers of the volume take");
        }
        if self.folders.get(stored).is_some_and(|dir| dir.locked) {
            return Err(Error::edit(
                EditErrorKind::UnsupportedMember,
                path,
                "the folder is locked",
            ));
        }
        Ok(())
    }
    fn validate_add_data(&self, _: &str, data: &[u8]) -> Result<()> {
        self.check_fork_size(data.len())
    }
    fn validate_add_directory(&self, path: &str) -> Result<()> {
        check_no_fork(path)
    }
    fn can_delete_directory(&self, i: usize) -> Result<()> {
        self.check_movable(&self.entries[i].path)?;
        let Target::Folder(folder) = self.entries[i].target else {
            return self.refuse(i, "the member is not a folder");
        };
        let folder = &self.folders[folder];
        match folder.kept {
            Some(reason) => self.refuse(i, reason),
            None => self.check_parent(i, folder.parent),
        }
    }
    fn can_delete(&self, i: usize) -> Result<()> {
        let (file, _) = self.fork(i)?;
        if file.entry == Some(i) {
            if let Some(reason) = file.limits.kept {
                return self.refuse(i, reason);
            }
            self.check_parent(i, file.parent)?;
        } else {
            self.can_replace(i)?;
        }
        self.check_movable(&self.entries[i].path)
    }
    // The resource fork goes with its file.
    fn delete_covers(&self, i: usize) -> Option<usize> {
        matches!(self.entries[i].target, Target::Fork(_, 0)).then_some(i + 1)
    }
    fn can_replace(&self, i: usize) -> Result<()> {
        let limits = self.fork(i)?.0.limits;
        match limits.kept.or(limits.opaque) {
            Some(reason) => self.refuse(i, reason),
            None => Ok(()),
        }
    }
    fn validate_size(&self, i: usize, len: usize) -> Result<()> {
        if self.fork(i)?.1.size == len {
            return Ok(());
        }
        self.check_fork_size(len)?;
        self.check_movable(&self.entries[i].path)
    }
    fn check_attributes(
        &self,
        _: &[u8],
        _: Option<usize>,
        attributes: &FileAttributes,
    ) -> Result<FileAttributes> {
        let links = self.format.link_types;
        if let Some(code) = attributes.type_code.filter(|code| links.contains(code)) {
            return Err(attributes::unsupported(format!(
                "file type '{}' marks a link on HFS Plus",
                String::from_utf8_lossy(&code)
            )));
        }
        encode::check_mac(attributes, self.format.fields.local)
    }
    fn member(&self, bytes: &[u8], i: usize, limit: u64) -> Result<MemberData> {
        let (file, fork) = self.fork(i)?;
        if let Some(reason) = file.limits.unread {
            return self.refuse(i, reason);
        }
        if let Some(range) = self.geometry.contiguous(&fork.extents, fork.size) {
            return Ok(MemberData::Range(range));
        }
        if fork.size as u64 > limit {
            return Err(limit_error("decoded volume fork"));
        }
        let data = self.geometry.load(bytes, &fork.extents, fork.size);
        Ok(MemberData::Owned(data.into_owned()))
    }
    // Attributes go into the catalog records that the other edits change too.
    fn patches_while_writing(&self) -> bool {
        true
    }
    fn write_patched(
        &self,
        bytes: &[u8],
        changes: &BTreeMap<usize, Payload<'_>>,
        additions: &[(String, Vec<u8>)],
        deleted: &BTreeSet<usize>,
        edits: AttributeEdits,
        out: &mut dyn Write,
    ) -> Result<()> {
        self.patches(bytes, changes, additions, deleted, Some(edits))?
            .write(bytes, out)
    }
    fn write(
        &self,
        bytes: &[u8],
        changes: &BTreeMap<usize, Payload<'_>>,
        additions: &[(String, Vec<u8>)],
        deleted: &BTreeSet<usize>,
        out: &mut dyn Write,
    ) -> Result<()> {
        self.patches(bytes, changes, additions, deleted, None)?
            .write(bytes, out)
    }
}
