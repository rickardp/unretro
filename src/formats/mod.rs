//! Container format implementations.
//!
//! Formats are organized into categories:
//!
//! - **common** - Always included formats (`ZIP`, `GZIP`, `BZIP2`)
//! - **macintosh** - Classic Macintosh formats (`HFS`, `StuffIt`, `BinHex`, `MacBinary`)
//! - **amiga** - Amiga formats (`LHA`, `ADF`)
//! - **game** - Game-specific formats (`SCUMM`)
//! - **dos** - DOS/PC formats (`FAT`, `MBR`, `GPT`, `ISO 9660`, `RAR`, `ARJ`, `CUE/BIN`, `NRG`)
//! - **next** - NeXT / BSD formats (NeXT disklabel, `UFS`)
//! - **beos** - BeOS formats (`BFS`)
//! - **lisa** - Apple Lisa formats (Lisa file system)

pub mod common;

#[cfg(feature = "macintosh")]
pub mod macintosh;

#[cfg(feature = "amiga")]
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

#[cfg(all(feature = "macintosh", feature = "dos"))]
pub(crate) mod hybrid;

use crate::compat::FastMap;

// The components of a path in the public namespace that name something.
#[cfg(feature = "common")]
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
#[cfg(feature = "common")]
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

/// Build a case-insensitive path index from entries.
///
/// Maps lowercased path keys to entry indices, enabling O(1) sibling lookups
/// in [`Container::get_file`](crate::Container::get_file).
// Used by the `common`, `amiga`, `game`, and `dos` backends. With no backend
// features enabled this function is unreachable; silence the lint rather than
// duplicate four cfg gates.
#[allow(dead_code)]
pub(crate) fn build_path_index<S: AsRef<str>>(
    paths: impl Iterator<Item = (usize, S)>,
) -> FastMap<crate::compat::String, usize> {
    paths.map(|(i, p)| (p.as_ref().to_lowercase(), i)).collect()
}
