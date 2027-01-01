//! Container format implementations.
//!
//! Formats are organized into categories:
//!
//! - **common** - Always included formats (`ZIP`, `GZIP`, `BZIP2`, `Zstandard`)
//! - **macintosh** - Classic Macintosh formats (`HFS`, `StuffIt`, `StuffIt X`, `PackIt`,
//!   `DiskDoubler`, `BinHex`, `MacBinary`)
//! - **amiga** - Amiga formats (`LHA`, `ADF`, `RDB`, `DMS`)
//! - **game** - Game-specific formats (`SCUMM`)
//! - **dos** - DOS/PC formats (`FAT`, `MBR`, `GPT`, `ISO 9660`, `RAR`, `ARJ`, `ARC`, `ZOO`, `CUE/BIN`, `NRG`)
//! - **next** - NeXT / BSD formats (NeXT disklabel, `UFS`)
//! - **beos** - BeOS formats (`BFS`)
//! - **lisa** - Apple Lisa formats (Lisa file system)

pub mod common;

#[cfg(feature = "macintosh")]
pub mod macintosh;

// ARC and ZOO use the LHA decoders.
#[cfg(any(feature = "amiga", feature = "dos"))]
pub mod amiga;

#[cfg(feature = "game")]
pub mod game;

#[cfg(feature = "dos")]
pub mod dos;

#[cfg(feature = "next")]
pub mod next;

#[cfg(feature = "beos")]
pub mod beos;

#[cfg(feature = "lisa")]
pub mod lisa;

#[cfg(any(feature = "macintosh", feature = "dos"))]
pub(crate) mod cd_sector;

#[cfg(any(feature = "macintosh", feature = "dos"))]
pub(crate) mod members;

#[cfg(all(feature = "macintosh", feature = "dos"))]
pub(crate) mod hybrid;

use crate::compat::{FastMap, String, Vec};

// The components of a path in the public namespace that name something.
#[cfg(any(
    feature = "common",
    feature = "amiga",
    feature = "dos",
    feature = "macintosh"
))]
fn path_key(path: &str) -> crate::compat::Cow<'_, str> {
    use crate::compat::{Cow, Vec};
    let public = crate::sanitize_archive_path(path.trim_end_matches('/'));
    let is_name = |part: &&str| !matches!(*part, "" | ".");
    if public.split('/').all(|part| is_name(&part)) {
        return public;
    }
    Cow::Owned(
        public
            .split('/')
            .filter(is_name)
            .collect::<Vec<_>>()
            .join("/"),
    )
}

/// The folders in `directories` in which neither `members` nor `directories`
/// has a path, as sanitized paths without a final slash. Both hold paths as
/// stored in the archive.
#[cfg(any(
    feature = "common",
    feature = "amiga",
    feature = "dos",
    feature = "macintosh"
))]
pub(crate) fn empty_directories<'a>(
    directories: &'a [crate::compat::String],
    members: impl Iterator<Item = &'a str>,
) -> crate::compat::Vec<crate::compat::String> {
    #[cfg(all(feature = "no_std", not(feature = "std")))]
    use alloc::collections::{BTreeMap, BTreeSet};
    #[cfg(not(all(feature = "no_std", not(feature = "std"))))]
    use std::collections::{BTreeMap, BTreeSet};

    use crate::compat::{Cow, format};

    let mut folders = BTreeMap::<Cow<'_, str>, Cow<'_, str>>::new();
    for path in directories {
        let key = path_key(path);
        if key.is_empty() {
            continue;
        }
        let spelling = crate::sanitize_archive_path(path.trim_end_matches('/'));
        let first = folders.entry(key).or_insert_with(|| spelling.clone());
        if spelling < *first {
            *first = spelling;
        }
    }
    if folders.is_empty() {
        return crate::compat::Vec::new();
    }

    // Only the folder that holds each path matters.
    let mut occupied = BTreeSet::<Cow<'_, str>>::new();
    let keys = members.map(path_key).chain(folders.keys().cloned());
    for mut key in keys {
        let Some(end) = key.rfind('/') else {
            continue;
        };
        match &mut key {
            Cow::Borrowed(path) => *path = &path[..end],
            Cow::Owned(path) => path.truncate(end),
        }
        occupied.insert(key);
    }
    folders
        .into_iter()
        .filter(|(folder, _)| {
            // Everything below sorts from `folder/` on.
            let below = format!("{folder}/");
            !occupied.contains(folder)
                && !occupied
                    .range::<str, _>((
                        core::ops::Bound::Included(below.as_str()),
                        core::ops::Bound::Unbounded,
                    ))
                    .next()
                    .is_some_and(|path| path.starts_with(&below))
        })
        .map(|(_, spelling)| spelling.into_owned())
        .collect()
}

// Which folders hold something, in archives whose records nest. Records of one
// folder count together, also when they differ in case. Works on names, as
// joined paths can be far larger than the archive.
#[cfg(feature = "macintosh")]
pub(crate) struct FolderTree {
    // By parent and folded name.
    ids: FastMap<(usize, String), usize>,
    occupied: Vec<bool>,
}

#[cfg(feature = "macintosh")]
impl FolderTree {
    pub(crate) const ROOT: usize = 0;

    pub(crate) fn new() -> Self {
        Self {
            ids: FastMap::default(),
            occupied: crate::compat::vec![true],
        }
    }

    // The folder `name` in `parent`, and whether this is its first record.
    pub(crate) fn folder(&mut self, parent: usize, name: &str) -> (usize, bool) {
        self.occupy(parent);
        let next = self.occupied.len();
        let id = *self
            .ids
            .entry((parent, name.to_lowercase()))
            .or_insert(next);
        if id == next {
            self.occupied.push(false);
        }
        (id, id == next)
    }

    pub(crate) fn occupy(&mut self, folder: usize) {
        self.occupied[folder] = true;
    }

    pub(crate) fn is_empty(&self, folder: usize) -> bool {
        !self.occupied[folder]
    }
}

// Equal for paths that differ only in case and in empty or `.` segments.
#[allow(dead_code)]
pub(crate) fn fold_path(path: &str) -> String {
    let skipped = |part: &&str| matches!(*part, "" | ".");
    if !path.split('/').any(|part| skipped(&part)) {
        return path.to_lowercase();
    }
    let parts: Vec<_> = path.split('/').filter(|part| !skipped(part)).collect();
    parts.join("/").to_lowercase()
}

// Entries are looked up by the paths they are given out with.
fn fold_given_path(path: &str) -> String {
    fold_path(&crate::sanitize_archive_path(path))
}

// Finds entries by exact path, or in another case or with other `.` segments
// where only one spelling exists. Of repeated paths the last counts.
#[allow(dead_code)] // Without a backend feature nothing uses it.
pub(crate) struct PathIndex {
    // By folded path; `None` where `exact` holds several spellings.
    folded: FastMap<String, Option<usize>>,
    exact: FastMap<String, usize>,
    // Entries found by a path that earlier ones have as well.
    repeated: FastMap<usize, ()>,
}

#[allow(dead_code)]
impl PathIndex {
    pub(crate) fn new<'a>(paths: impl Iterator<Item = &'a str>) -> Self {
        let paths: Vec<_> = paths.collect();
        let mut folded = FastMap::<String, Option<usize>>::default();
        let mut exact = FastMap::<String, usize>::default();
        let mut repeated = FastMap::<usize, ()>::default();
        for (i, &path) in paths.iter().enumerate() {
            let slot = folded.entry(fold_given_path(path)).or_insert(Some(i));
            match *slot {
                Some(old) if old == i => {}
                Some(old) if paths[old] == path => {
                    repeated.insert(i, ());
                    *slot = Some(i);
                }
                old => {
                    if let Some(old) = old {
                        exact.insert(paths[old].into(), old);
                    }
                    if exact.insert(path.into(), i).is_some() {
                        repeated.insert(i, ());
                    }
                    *slot = None;
                }
            }
        }
        // Which of `README` and `readme` does `._Readme` describe?
        #[cfg(feature = "macintosh")]
        if !exact.is_empty() {
            for (i, &path) in paths.iter().enumerate() {
                let owner = macintosh::apple_double::data_fork_path(path);
                if owner.is_some_and(|owner| folded.get(&fold_given_path(&owner)) == Some(&None)) {
                    exact.insert(path.into(), i);
                    folded.insert(fold_given_path(path), None);
                }
            }
        }
        Self {
            folded,
            exact,
            repeated,
        }
    }

    pub(crate) fn find(&self, path: &str) -> Option<usize> {
        self.folded
            .get(&fold_given_path(path))?
            .or_else(|| self.exact.get(path).copied())
    }

    // Whether `path` finds an entry that no other one shares its path with.
    #[cfg(feature = "dos")]
    pub(crate) fn is_alone(&self, path: &str) -> bool {
        self.find(path)
            .is_some_and(|index| !self.repeated.contains_key(&index))
    }

    // Equal for the paths that find the same entry.
    #[cfg(any(feature = "macintosh", feature = "dos"))]
    pub(crate) fn key(&self, path: &str) -> String {
        let folded = fold_given_path(path);
        match self.folded.get(&folded) {
            Some(None) => path.into(),
            _ => folded,
        }
    }
}

#[cfg(test)]
mod path_index_tests {
    use super::PathIndex;

    #[test]
    fn sanitized_names_find_their_entries() {
        let index = PathIndex::new(["Icon\r", "a:b/c", "x:y", "x_y"].into_iter());
        assert_eq!(index.find("Icon_"), Some(0));
        assert_eq!(index.find("Icon\r"), Some(0));
        assert_eq!(index.find("a_b/C"), Some(1));
        assert_eq!((index.find("x:y"), index.find("x_y")), (Some(2), Some(3)));
    }

    #[test]
    fn exact_names_win_and_unclear_ones_find_nothing() {
        let index = PathIndex::new(["b/Mixed", "README", "x", "readme", "x"].into_iter());
        assert_eq!(index.find("README"), Some(1));
        assert_eq!(index.find("readme"), Some(3));
        assert_eq!(index.find("ReadMe"), None);
        assert_eq!(index.find("B/MIXED"), Some(0));
        assert_eq!(index.find("X"), Some(4));
        assert_eq!(index.find("y"), None);
        let three = PathIndex::new(["a", "A", "a", "A"].into_iter());
        assert_eq!((three.find("a"), three.find("A")), (Some(2), Some(3)));
        let dotted = PathIndex::new(["./App", "dir//x", "./y", "y"].into_iter());
        assert_eq!(dotted.find("app"), Some(0));
        assert_eq!(dotted.find("dir/./x"), Some(1));
        assert_eq!((dotted.find("./y"), dotted.find("y")), (Some(2), Some(3)));
        assert_eq!(dotted.find("././y"), None);
    }

    #[cfg(any(feature = "macintosh", feature = "dos"))]
    #[test]
    fn files_that_differ_in_case_have_different_keys() {
        let index = PathIndex::new(["SET.R00", "set.r00", "Other"].into_iter());
        assert_ne!(index.key("SET.R00"), index.key("set.r00"));
        assert_eq!(index.key("OTHER"), index.key("Other"));
    }

    #[cfg(feature = "macintosh")]
    #[test]
    fn a_companion_needs_the_case_of_its_owner_if_there_are_several() {
        let index = PathIndex::new(["README", "readme", "._readme", "App", "._app"].into_iter());
        assert_eq!(index.find("._readme"), Some(2));
        assert_eq!(index.find("._README"), None);
        assert_eq!(index.find("._App"), Some(4));
    }
}
