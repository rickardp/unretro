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
    Directory,
    Added(usize),
    Opaque,
    Ambiguous,
}

pub(super) struct Namespace {
    // A prefix range finds implied directories without indexing every ancestor.
    entries: BTreeMap<String, Slot>,
    // Skip tree searches for ancestor lengths absent from the archive.
    occupied_lengths: HashSet<usize>,
    root_blocked: bool,
}

impl Namespace {
    pub fn new(backend: &dyn ArchiveEditor) -> Self {
        let mut index = Self {
            entries: BTreeMap::new(),
            occupied_lengths: HashSet::new(),
            root_blocked: false,
        };
        for (i, member) in backend.members().enumerate() {
            let addressable = member.lossless
                && member.alternate.is_none()
                && safe(member.path)
                && (member.directory || file_spelling(member.path));
            if addressable {
                let slot = if member.directory {
                    Slot::Directory
                } else {
                    Slot::File(i)
                };
                index.insert(storage_key(backend, &canonical(member.path)), slot);
            } else {
                for spelling in std::iter::once(member.path).chain(member.alternate) {
                    let display = sanitize_archive_path(spelling);
                    let displayed = canonical(&display);
                    index.insert(storage_key(backend, &displayed), Slot::Opaque);
                    let extracted = canonical(spelling);
                    if displayed != extracted {
                        index.insert(storage_key(backend, &extracted), Slot::Opaque);
                    }
                }
            }
        }
        index
    }

    fn insert(&mut self, key: String, slot: Slot) {
        if key.is_empty() {
            self.root_blocked |= !matches!(slot, Slot::Directory);
            return;
        }
        self.occupied_lengths.insert(key.len());
        self.entries
            .entry(key)
            .and_modify(|old| {
                if !matches!((*old, slot), (Slot::Directory, Slot::Directory)) {
                    *old = Slot::Ambiguous;
                }
            })
            .or_insert(slot);
    }

    fn blocked_parent(&self, key: &str) -> bool {
        self.root_blocked
            || key.match_indices('/').any(|(i, _)| {
                self.occupied_lengths.contains(&i)
                    && self
                        .entries
                        .get(&key[..i])
                        .is_some_and(|slot| !matches!(slot, Slot::Directory))
            })
    }

    fn has_children(&self, key: &str) -> bool {
        let prefix = format!("{key}/");
        self.entries
            .range(prefix.clone()..)
            .next()
            .is_some_and(|(next, _)| next.starts_with(&prefix))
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
                    Some(Slot::Directory | Slot::Opaque | Slot::Ambiguous)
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
            Some(Slot::Opaque) => Err(Error::edit(
                EditErrorKind::UnsupportedMember,
                path,
                "member has no lossless addressable name",
            )),
            Some(Slot::File(_) | Slot::Ambiguous) => Err(Error::edit(
                EditErrorKind::Ambiguous,
                path,
                "conflicting archive records",
            )),
            Some(Slot::Directory) => Err(Error::edit(
                EditErrorKind::UnsupportedMember,
                path,
                "member is a directory",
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
        if self.entries.contains_key(&key) || self.has_children(&key) {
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
