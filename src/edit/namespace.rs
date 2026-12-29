use super::ArchiveEditor;
use crate::{EditErrorKind, Error, Result, sanitize_archive_path};
use std::collections::{BTreeMap, HashSet};

pub(crate) struct MemberName<'a> {
    /// Decoded stored name, before display-path sanitization.
    pub path: &'a str,
    /// A second stored spelling used by readers without the ZIP Unicode extension.
    pub alternate: Option<&'a str>,
    pub directory: bool,
    pub lossless: bool,
}

#[derive(Clone, Copy)]
enum Slot {
    File(usize),
    // The first record. `repeats` holds any others.
    Directory(usize),
    Added(usize),
    AddedDirectory,
    DeletedDirectory,
    // Without a name to address it by.
    Opaque(usize),
    Ambiguous,
}

pub(super) struct Namespace {
    // A prefix range finds implied directories without indexing every ancestor.
    entries: BTreeMap<String, Slot>,
    // Further records of the same directory.
    repeats: BTreeMap<String, Vec<usize>>,
    // Keys that stand for directories whose names differ in case.
    variants: HashSet<String>,
    // Skip tree searches for ancestor lengths absent from the archive.
    occupied_lengths: HashSet<usize>,
    root_blocked: bool,
}

impl Namespace {
    pub fn new(backend: &dyn ArchiveEditor) -> Self {
        let mut index = Self {
            entries: BTreeMap::new(),
            repeats: BTreeMap::new(),
            variants: HashSet::new(),
            occupied_lengths: HashSet::new(),
            root_blocked: false,
        };
        let members: Vec<_> = backend.members().collect();
        for (i, member) in members.iter().enumerate() {
            let addressable = member.lossless
                && member.alternate.is_none()
                && safe(member.path)
                && (member.directory || file_spelling(member.path));
            if addressable {
                let slot = if member.directory {
                    Slot::Directory(i)
                } else {
                    Slot::File(i)
                };
                let path = canonical(member.path);
                let key = storage_key(backend, &path);
                if let (true, Some(Slot::Directory(first))) =
                    (member.directory, index.entries.get(&key))
                {
                    if canonical(members[*first].path) != path {
                        index.variants.insert(key.clone());
                    }
                }
                index.insert(key, slot);
            } else {
                for spelling in std::iter::once(member.path).chain(member.alternate) {
                    let display = sanitize_archive_path(spelling);
                    let displayed = canonical(&display);
                    index.insert(storage_key(backend, &displayed), Slot::Opaque(i));
                    let extracted = canonical(spelling);
                    if displayed != extracted {
                        index.insert(storage_key(backend, &extracted), Slot::Opaque(i));
                    }
                }
            }
        }
        index
    }

    fn insert(&mut self, key: String, slot: Slot) {
        if key.is_empty() {
            self.root_blocked |= !matches!(slot, Slot::Directory(_));
            return;
        }
        self.occupied_lengths.insert(key.len());
        let Some(old) = self.entries.get_mut(&key) else {
            self.entries.insert(key, slot);
            return;
        };
        if let (Slot::Directory(_), Slot::Directory(i)) = (*old, slot) {
            self.repeats.entry(key).or_default().push(i);
        } else {
            *old = Slot::Ambiguous;
        }
    }

    fn ancestors<'a>(&'a self, key: &'a str) -> impl Iterator<Item = Slot> + 'a {
        key.match_indices('/')
            .filter(|(i, _)| self.occupied_lengths.contains(i))
            .filter_map(|(i, _)| self.entries.get(&key[..i]).copied())
    }

    fn blocked_parent(&self, key: &str) -> bool {
        self.root_blocked
            || self.ancestors(key).any(|slot| {
                !matches!(
                    slot,
                    Slot::Directory(_) | Slot::AddedDirectory | Slot::DeletedDirectory
                )
            })
    }

    fn children(&self, key: &str) -> impl Iterator<Item = (&str, Slot)> {
        let prefix = format!("{key}/");
        self.entries
            .range(prefix.clone()..)
            .take_while(move |(next, _)| next.starts_with(&prefix))
            .map(|(name, slot)| (name.as_str(), *slot))
    }

    fn has_children(&self, key: &str) -> bool {
        self.children(key).next().is_some()
    }

    /// The key and all records of a stored directory, or `None` if `path` is
    /// something else, which `existing` then tells apart.
    pub fn directory(
        &self,
        backend: &dyn ArchiveEditor,
        path: &str,
    ) -> Result<Option<(String, Vec<usize>)>> {
        if !safe(path) || !file_spelling(path) {
            return Ok(None);
        }
        let key = storage_key(backend, &canonical(path));
        if self.blocked_parent(&key) {
            return Ok(None);
        }
        match self.entries.get(&key) {
            Some(Slot::Directory(_)) if self.variants.contains(&key) => Err(Error::edit(
                EditErrorKind::Ambiguous,
                path,
                "the names of several folders differ from this only in case",
            )),
            Some(&Slot::Directory(first)) => {
                let mut records = vec![first];
                records.extend(self.repeats.get(&key).into_iter().flatten());
                Ok(Some((key, records)))
            }
            Some(Slot::AddedDirectory) => Err(Error::edit(
                EditErrorKind::Conflict,
                path,
                "already added in this transaction",
            )),
            _ => Ok(None),
        }
    }

    /// Something still stored or staged below the directory with this key.
    pub fn content(&self, key: &str, live: &dyn Fn(usize) -> bool) -> Option<&str> {
        self.children(key)
            .find(|(_, slot)| match *slot {
                Slot::File(i) | Slot::Opaque(i) => live(i),
                Slot::DeletedDirectory => false,
                _ => true,
            })
            .map(|(name, _)| name)
    }

    /// Whether a directory with exactly this path is stored, staged or implied.
    #[cfg(feature = "macintosh")]
    pub fn has_directory(
        &self,
        backend: &dyn ArchiveEditor,
        path: &str,
        live: &dyn Fn(usize) -> bool,
    ) -> bool {
        let key = storage_key(backend, &canonical(path));
        matches!(
            self.entries.get(&key),
            Some(Slot::Directory(_) | Slot::AddedDirectory)
        ) || self.content(&key, live).is_some()
    }

    pub fn delete_directory(&mut self, key: String) {
        self.entries.insert(key, Slot::DeletedDirectory);
    }

    pub fn existing(&self, backend: &dyn ArchiveEditor, path: &str) -> Result<(usize, String)> {
        if !safe(path) || !file_spelling(path) {
            return Err(Error::edit(
                EditErrorKind::InvalidPath,
                path,
                "expected a relative file path",
            ));
        }
        let canonical = backend.key(&canonical(path));
        let key = encode_fork(backend, canonical.clone());
        if key.strip_suffix('\0').is_some_and(|owner| {
            self.has_children(owner)
                || matches!(
                    self.entries.get(owner),
                    Some(
                        Slot::Directory(_)
                            | Slot::AddedDirectory
                            | Slot::DeletedDirectory
                            | Slot::Opaque(_)
                            | Slot::Ambiguous
                    )
                )
        }) {
            return Err(Error::edit(
                EditErrorKind::Ambiguous,
                path,
                "fork owner has conflicting archive records",
            ));
        }
        if self.blocked_parent(&key) {
            return Err(Error::edit(
                EditErrorKind::Conflict,
                path,
                "parent is not a directory",
            ));
        }
        match self.entries.get(&key) {
            Some(Slot::File(i)) if !self.has_children(&key) => Ok((*i, canonical)),
            Some(Slot::Added(_)) => Err(Error::edit(
                EditErrorKind::Conflict,
                path,
                "already added in this transaction",
            )),
            Some(Slot::Opaque(_)) => Err(Error::edit(
                EditErrorKind::UnsupportedMember,
                path,
                "member has no lossless addressable name",
            )),
            Some(Slot::File(_) | Slot::Ambiguous) => Err(Error::edit(
                EditErrorKind::Ambiguous,
                path,
                "conflicting archive records",
            )),
            Some(Slot::Directory(_) | Slot::AddedDirectory) => Err(Error::edit(
                EditErrorKind::UnsupportedMember,
                path,
                "member is a directory",
            )),
            Some(Slot::DeletedDirectory) => Err(Error::edit(
                EditErrorKind::NotFound,
                path,
                "member was deleted",
            )),
            None if self.has_children(&key) => Err(Error::edit(
                EditErrorKind::UnsupportedMember,
                path,
                "member is an implied directory",
            )),
            None => Err(Error::edit(
                EditErrorKind::NotFound,
                path,
                "member does not exist",
            )),
        }
    }

    pub fn check_add(&self, backend: &dyn ArchiveEditor, path: &str) -> Result<String> {
        self.check_new(backend, path, None)
    }

    /// Like `check_add`, but a folder that only deleted members imply is free.
    pub fn check_add_directory(
        &self,
        backend: &dyn ArchiveEditor,
        path: &str,
        live: &dyn Fn(usize) -> bool,
    ) -> Result<String> {
        self.check_new(backend, path, Some(live))
    }

    fn check_new(
        &self,
        backend: &dyn ArchiveEditor,
        path: &str,
        live: Option<&dyn Fn(usize) -> bool>,
    ) -> Result<String> {
        if !safe(path) || path.split('/').any(|part| matches!(part, "" | ".")) {
            return Err(Error::edit(
                EditErrorKind::InvalidPath,
                path,
                "expected a normalized relative file path",
            ));
        }
        if backend.has_resource_forks()
            && !backend.allows_fork_add()
            && path
                .split('/')
                .any(|s| s.eq_ignore_ascii_case("..namedfork"))
        {
            return Err(Error::edit(
                EditErrorKind::InvalidPath,
                path,
                "reserved fork path",
            ));
        }
        backend.validate_add(path)?;
        let key = storage_key(backend, path);
        if matches!(self.entries.get(&key), Some(Slot::DeletedDirectory)) {
            return Err(Error::edit(
                EditErrorKind::AlreadyExists,
                path,
                "directory was deleted in this transaction; its name is free after the commit",
            ));
        }
        let implied = match live {
            Some(live) => self.content(&key, live).is_some(),
            None => self.has_children(&key),
        };
        if implied || self.entries.contains_key(&key) {
            return Err(Error::edit(
                EditErrorKind::AlreadyExists,
                path,
                "name already used by a member or directory",
            ));
        }
        if self.blocked_parent(&key) {
            return Err(Error::edit(
                EditErrorKind::Conflict,
                path,
                "parent is not a directory",
            ));
        }
        if self
            .ancestors(&key)
            .any(|slot| matches!(slot, Slot::DeletedDirectory))
        {
            return Err(Error::edit(
                EditErrorKind::Conflict,
                path,
                "parent directory was deleted in this transaction",
            ));
        }
        Ok(key)
    }

    pub fn added(&self, backend: &dyn ArchiveEditor, path: &str) -> Option<usize> {
        if !safe(path) || !file_spelling(path) {
            return None;
        }
        match self.entries.get(&storage_key(backend, &canonical(path))) {
            Some(Slot::Added(i)) => Some(*i),
            _ => None,
        }
    }
    pub fn add(&mut self, key: String, index: usize) {
        self.insert(key, Slot::Added(index));
    }
    pub fn add_directory(&mut self, key: String) {
        self.insert(key, Slot::AddedDirectory);
    }
    // Take back the most recent `add`.
    pub fn remove_added(&mut self, backend: &dyn ArchiveEditor, path: &str) {
        self.entries.remove(&storage_key(backend, &canonical(path)));
    }
}

pub(super) fn safe(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('/')
        && !path.split('/').any(|part| part == "..")
        && sanitize_archive_path(path) == path
}

fn file_spelling(path: &str) -> bool {
    !matches!(path.rsplit('/').next(), None | Some("" | "."))
}

pub(super) fn canonical(path: &str) -> String {
    let mut parts = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            _ => parts.push(part),
        }
    }
    parts.join("/")
}

// Keep a fork beside its owner in the index while exposing the traversal path.
// NUL cannot occur in a directly addressable member name.
fn encode_fork(backend: &dyn ArchiveEditor, mut key: String) -> String {
    if backend.has_resource_forks() {
        if let Some(owner) = key.strip_suffix("/..namedfork/rsrc") {
            key.truncate(owner.len());
            key.push('\0');
        }
    }
    key
}

pub(super) fn storage_key(backend: &dyn ArchiveEditor, path: &str) -> String {
    encode_fork(backend, backend.key(path))
}
