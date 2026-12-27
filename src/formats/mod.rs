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

#[cfg(all(feature = "common", feature = "no_std", not(feature = "std")))]
use alloc::collections::BTreeSet;
#[cfg(all(feature = "common", not(all(feature = "no_std", not(feature = "std")))))]
use std::collections::BTreeSet;

use crate::compat::FastMap;

/// The paths in `directories` below which neither `files` nor `directories`
/// has a path. Directories may end in a slash; the result does not.
#[cfg(feature = "common")]
pub(crate) fn empty_directories<'a>(
    directories: &'a [crate::compat::String],
    files: impl Iterator<Item = &'a str>,
) -> crate::compat::Vec<crate::compat::String> {
    use crate::compat::String;
    let directories: BTreeSet<&str> = directories
        .iter()
        .map(|path| path.trim_end_matches('/'))
        .filter(|path| !path.is_empty() && *path != ".")
        .collect();
    let mut paths: BTreeSet<&str> = files.collect();
    paths.extend(&directories);
    directories
        .into_iter()
        .filter(|directory| {
            // Everything below sorts from `directory/` on.
            let below = crate::compat::format!("{directory}/");
            !paths
                .range::<str, _>((
                    core::ops::Bound::Included(below.as_str()),
                    core::ops::Bound::Unbounded,
                ))
                .next()
                .is_some_and(|path| path.starts_with(&below))
        })
        .map(String::from)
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
