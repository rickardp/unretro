#[cfg(any(feature = "macintosh", feature = "dos"))]
use std::borrow::Cow;
#[cfg(any(feature = "macintosh", feature = "dos"))]
use std::collections::HashMap;
use std::fs;
#[cfg(any(feature = "macintosh", feature = "dos"))]
use std::io::Read;
#[cfg(any(feature = "macintosh", feature = "dos"))]
use std::path::Component;
use std::path::{Path, PathBuf};
#[cfg(any(feature = "macintosh", feature = "dos"))]
use std::sync::Mutex;

use crate::error::{Error, Result};
use crate::format::ContainerFormat;
use crate::{Container, ContainerInfo, Entry};

#[cfg(feature = "macintosh")]
use crate::formats::macintosh::resource_fork;

#[cfg(any(feature = "macintosh", feature = "dos"))]
type Names = HashMap<String, Vec<String>>;

// Regular files beside an archive on disk, found by names that may differ in
// case from those on disk.
#[cfg(any(feature = "macintosh", feature = "dos"))]
#[derive(Default)]
pub(crate) struct SiblingFiles {
    // The directory looked into last, and its names by lower case.
    last: Mutex<Option<(PathBuf, Names)>>,
}

#[cfg(any(feature = "macintosh", feature = "dos"))]
impl SiblingFiles {
    pub(crate) fn find(&self, path: &Path) -> Option<PathBuf> {
        let wanted = path.file_name()?.to_str()?;
        let directory = path
            .parent()
            .filter(|directory| !directory.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let mut last = self.last.lock().ok()?;
        if last.as_ref().is_none_or(|(known, _)| known != directory) {
            *last = Some((directory.to_path_buf(), names_in(directory)));
        }
        let names = last.as_ref()?.1.get(&wanted.to_lowercase());
        // Not listed if the system knows it by another form of its letters.
        let name = names.and_then(|names| pick(names, wanted));
        let found = path.with_file_name(name.unwrap_or(wanted));
        let is_regular = fs::symlink_metadata(&found).ok()?.is_file();
        is_regular.then_some(found)
    }

    pub(crate) fn read(
        &self,
        path: &Path,
        limit: u64,
        accepts: fn(&[u8]) -> bool,
    ) -> Option<Vec<u8>> {
        read_regular(&self.find(path)?, limit, accepts)
    }
}

// Out of `names`, which differ in case only.
#[cfg(any(feature = "macintosh", feature = "dos"))]
fn pick<'a>(names: &'a [String], wanted: &str) -> Option<&'a str> {
    let exact = names.iter().find(|name| *name == wanted);
    exact.or(names.first()).map(String::as_str)
}

#[cfg(any(feature = "macintosh", feature = "dos"))]
fn names_in(directory: &Path) -> Names {
    let mut names = Names::new();
    for entry in fs::read_dir(directory).into_iter().flatten().flatten() {
        if let Ok(name) = entry.file_name().into_string() {
            names.entry(name.to_lowercase()).or_default().push(name);
        }
    }
    for spellings in names.values_mut() {
        spellings.sort();
    }
    names
}

// The name of `path` comes from an archive, so nothing but a regular file is
// opened, and only its start is read unless `accepts` agrees.
#[cfg(any(feature = "macintosh", feature = "dos"))]
fn read_regular(path: &Path, limit: u64, accepts: fn(&[u8]) -> bool) -> Option<Vec<u8>> {
    if !fs::symlink_metadata(path).ok()?.is_file() {
        return None;
    }
    let mut options = fs::OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    read_opened(options.read(true).open(path).ok()?, limit, accepts)
}

// For names made from that of the opened archive only: links are followed, as
// they are for the archive itself, but to regular files only.
#[cfg(any(feature = "macintosh", feature = "dos"))]
pub(crate) fn read_volume(path: &Path) -> Option<Vec<u8>> {
    let mut options = fs::OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = options.read(true).open(path).ok()?;
    read_opened(file, crate::MAX_DECOMPRESSED_SIZE, |_| true)
}

#[cfg(any(feature = "macintosh", feature = "dos"))]
fn read_opened(mut file: fs::File, limit: u64, accepts: fn(&[u8]) -> bool) -> Option<Vec<u8>> {
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() || metadata.len() > limit {
        return None;
    }
    let mut data = Vec::new();
    file.by_ref().take(36).read_to_end(&mut data).ok()?;
    if !accepts(&data) {
        return None;
    }
    let rest = usize::try_from(metadata.len()).ok()?;
    data.try_reserve(rest.saturating_sub(data.len())).ok()?;
    // It may have grown since.
    file.take(limit.saturating_sub(data.len() as u64).saturating_add(1))
        .read_to_end(&mut data)
        .ok()?;
    (data.len() as u64 <= limit).then_some(data)
}

struct DirEntry {
    path: PathBuf,
    is_directory: bool,
}

pub struct DirectoryContainer {
    #[cfg(any(feature = "macintosh", feature = "dos"))]
    root: PathBuf,
    #[cfg(feature = "dos")]
    siblings: SiblingFiles,
    prefix: String,
    entries: Vec<DirEntry>,
    depth: u32,
}

impl DirectoryContainer {
    pub fn open(path: impl AsRef<Path>, depth: u32) -> Result<Self> {
        let path = path.as_ref();
        let prefix = path.display().to_string();
        Self::open_with_prefix(path, prefix, depth)
    }

    pub fn open_with_prefix(path: impl AsRef<Path>, prefix: String, depth: u32) -> Result<Self> {
        let path = path.as_ref();

        if depth == 0 {
            return Err(Error::MaxDepthExceeded);
        }

        if !path.is_dir() {
            return Err(Error::invalid_format(format!(
                "Not a directory: {}",
                path.display()
            )));
        }

        let mut entries = Vec::new();

        // Read directory contents
        let read_dir = fs::read_dir(path)
            .map_err(|e| Error::invalid_format(format!("Cannot read directory: {e}")))?;

        for entry_result in read_dir {
            let Ok(entry) = entry_result else { continue };

            let entry_path = entry.path();
            let is_dir = entry_path.is_dir();
            entries.push(DirEntry {
                path: entry_path,
                is_directory: is_dir,
            });
        }

        // Sort entries by path for consistent ordering
        entries.sort_by(|a, b| a.path.cmp(&b.path));

        Ok(Self {
            #[cfg(any(feature = "macintosh", feature = "dos"))]
            root: path.to_path_buf(),
            #[cfg(feature = "dos")]
            siblings: SiblingFiles::default(),
            prefix,
            entries,
            depth,
        })
    }
}

#[cfg(any(feature = "macintosh", feature = "dos"))]
impl DirectoryContainer {
    // Sibling paths are relative to the root directory; anything that could
    // escape it is rejected.
    fn sibling_path(&self, rel: &str) -> Option<PathBuf> {
        let rel = Path::new(rel);
        if rel
            .components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
        {
            Some(self.root.join(rel))
        } else {
            None
        }
    }
}

impl Container for DirectoryContainer {
    fn prefix(&self) -> &str {
        &self.prefix
    }

    fn info(&self) -> ContainerInfo {
        ContainerInfo {
            path: self.prefix().to_string(),
            format: ContainerFormat::Directory,
            entry_count: Some(self.entries.len()),
        }
    }

    #[cfg(any(feature = "macintosh", feature = "dos"))]
    fn read_file(&self, path: &str) -> Option<Cow<'_, [u8]>> {
        let full = self.sibling_path(path)?;
        if !full.is_file() {
            return None;
        }
        fs::read(full).ok().map(Cow::Owned)
    }

    #[cfg(feature = "dos")]
    fn find_sibling(&self, path: &str) -> Option<String> {
        let found = self.siblings.find(&self.sibling_path(path)?)?;
        let directory = &path[..path.rfind('/').map_or(0, |at| at + 1)];
        Some(format!("{directory}{}", found.file_name()?.to_str()?))
    }

    #[cfg(feature = "dos")]
    fn read_sibling(
        &self,
        path: &str,
        limit: u64,
        accepts: fn(&[u8]) -> bool,
    ) -> Option<Cow<'_, [u8]>> {
        read_regular(&self.sibling_path(path)?, limit, accepts).map(Cow::Owned)
    }

    #[cfg(any(feature = "macintosh", feature = "dos"))]
    fn sibling_key(&self, path: &str) -> String {
        let Some(full) = self.sibling_path(path) else {
            return path.to_string();
        };
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if let Ok(meta) = full.metadata() {
                return format!("{}:{}", meta.dev(), meta.ino());
            }
        }
        #[cfg(windows)]
        if let Ok(canonical) = full.canonicalize() {
            return canonical.to_string_lossy().into_owned();
        }
        path.to_string()
    }

    #[cfg(feature = "dos")]
    fn replay_matches(&self, _path: &str, _data: &[u8]) -> bool {
        true
    }

    // The fork itself is read when the file is visited; the header and the
    // length are enough to tell whether it will be yielded.
    #[cfg(feature = "macintosh")]
    fn has_resource_fork(&self, path: &str) -> bool {
        use std::io::Read;
        let Some(full) = self.sibling_path(path) else {
            return false;
        };
        let fork_path = format!("{}{}", full.display(), resource_fork::RESOURCE_FORK_SUFFIX);
        let Ok(mut file) = fs::File::open(fork_path) else {
            return false;
        };
        let Some(fork_len) = file
            .metadata()
            .ok()
            .and_then(|meta| usize::try_from(meta.len()).ok())
        else {
            return false;
        };
        let mut header = [0u8; 16];
        file.read_exact(&mut header).is_ok()
            && resource_fork::ResourceFork::is_valid_header(&header, fork_len)
    }

    #[cfg(any(feature = "macintosh", feature = "dos"))]
    fn has_file(&self, path: &str) -> bool {
        self.sibling_path(path).is_some_and(|p| p.is_file())
    }

    #[cfg(feature = "macintosh")]
    fn has_dir(&self, path: &str) -> bool {
        self.sibling_path(path).is_some_and(|p| p.is_dir())
    }

    fn visit(&self, visitor: &mut dyn FnMut(&Entry<'_>) -> Result<bool>) -> Result<()> {
        for dir_entry in &self.entries {
            if dir_entry.is_directory {
                // Subdirectory - recurse into it
                if let Ok(container) = Self::open(&dir_entry.path, self.depth - 1) {
                    container.visit(visitor)?;
                }
            } else {
                // Regular file - read and yield
                #[cfg(feature = "dos")]
                let cue_directory = dir_entry
                    .path
                    .extension()
                    .filter(|ext| ext.eq_ignore_ascii_case("cue"))
                    .and_then(|_| dir_entry.path.parent())
                    .map(crate::fs_access::ConfinedDir::open)
                    .transpose()?;
                #[cfg(feature = "dos")]
                let data_result = match &cue_directory {
                    Some(root) => root.read(
                        Path::new(dir_entry.path.file_name().unwrap()),
                        crate::MAX_DECOMPRESSED_SIZE,
                    ),
                    None => fs::read(&dir_entry.path),
                };
                #[cfg(not(feature = "dos"))]
                let data_result = fs::read(&dir_entry.path);
                let data = match data_result {
                    Ok(d) => d,
                    Err(e) => {
                        return Err(Error::invalid_format(format!(
                            "Cannot read file {}: {e}",
                            dir_entry.path.display()
                        )));
                    }
                };

                let path_str = dir_entry.path.to_string_lossy();
                #[allow(unused_mut)]
                let mut entry = Entry::new(&path_str, &self.prefix, &data);
                #[cfg(feature = "dos")]
                {
                    entry.cue_directory = cue_directory.as_ref();
                }
                visitor(&entry)?;

                // Native fork (macOS). Only the fork entry is yielded; the
                // loader descends into it like any other `..namedfork/rsrc`
                // entry, honoring its options.
                #[cfg(feature = "macintosh")]
                if let Some(rsrc) = resource_fork::read_native_resource_fork(&dir_entry.path) {
                    let rsrc_path = format!("{path_str}{}", resource_fork::RESOURCE_FORK_SUFFIX);
                    visitor(&Entry::new(&rsrc_path, &self.prefix, &rsrc))?;
                }
            }
        }
        Ok(())
    }
}

#[cfg(all(test, feature = "dos"))]
mod tests {
    use super::*;

    fn accepts(head: &[u8]) -> bool {
        head.starts_with(b"good") && head.len() <= 36
    }

    #[test]
    fn siblings_are_found_without_regard_to_case() {
        let scratch = tempfile::tempdir().unwrap();
        let inner = scratch.path().join("Sub");
        fs::create_dir(&inner).unwrap();
        fs::write(inner.join("SPLIT-2.CAB"), b"good data").unwrap();
        let container = DirectoryContainer::open(scratch.path(), 4).unwrap();
        // The name on disk, also where the file system ignores case itself.
        for wanted in ["Sub/Split-2.CAB", "Sub/split-2.cab", "Sub/SPLIT-2.CAB"] {
            let found = container.find_sibling(wanted);
            assert_eq!(found.as_deref(), Some("Sub/SPLIT-2.CAB"));
        }
        assert_eq!(container.find_sibling("Sub/split-3.cab"), None);
        assert_eq!(container.find_sibling("../split-2.cab"), None);
        let data = container.read_sibling("Sub/SPLIT-2.CAB", 9, accepts);
        assert_eq!(data.as_deref(), Some(&b"good data"[..]));
    }

    #[test]
    fn an_exact_name_comes_first() {
        let names = vec!["A.CAB".to_string(), "a.cab".to_string()];
        assert_eq!(pick(&names, "a.cab"), Some("a.cab"));
        assert_eq!(pick(&names, "A.cab"), Some("A.CAB"));
        assert_eq!(pick(&[], "a.cab"), None);
    }

    #[test]
    fn siblings_are_checked_before_they_are_read() {
        let scratch = tempfile::tempdir().unwrap();
        let path = scratch.path().join("file");
        fs::write(&path, [&b"good"[..], &[7; 96]].concat()).unwrap();
        let files = SiblingFiles::default();
        assert_eq!(files.read(&path, 100, accepts).unwrap().len(), 100);
        assert_eq!(files.read(&path, 99, accepts), None);
        // Takes no space on disk, but would in memory.
        let file = fs::File::create(&path).unwrap();
        file.set_len(8 << 30).unwrap();
        assert_eq!(files.read(&path, u64::MAX, accepts), None);
    }

    #[cfg(unix)]
    #[test]
    fn only_regular_files_are_siblings() {
        let scratch = tempfile::tempdir().unwrap();
        let path = |name: &str| scratch.path().join(name);
        fs::write(path("file"), b"good").unwrap();
        std::os::unix::fs::symlink(path("file"), path("link")).unwrap();
        std::os::unix::fs::symlink("/dev/zero", path("zero")).unwrap();
        fs::create_dir(path("directory")).unwrap();
        let made = std::process::Command::new("mkfifo")
            .arg(path("fifo"))
            .status();
        assert!(made.unwrap().success());
        let files = SiblingFiles::default();
        for name in ["link", "zero", "directory", "fifo"] {
            assert_eq!(files.find(&path(name)), None, "{name}");
            assert_eq!(files.read(&path(name), 100, |_| true), None, "{name}");
            assert_eq!(read_regular(&path(name), 100, |_| true), None, "{name}");
        }
        assert!(files.read(&path("file"), 100, accepts).is_some());

        for name in ["zero", "directory", "fifo"] {
            assert_eq!(read_volume(&path(name)), None, "{name}");
        }
        assert_eq!(read_volume(&path("link")).unwrap(), b"good");
        let file = fs::File::create(path("sparse")).unwrap();
        file.set_len(crate::MAX_DECOMPRESSED_SIZE + 1).unwrap();
        assert_eq!(read_volume(&path("sparse")), None);
    }
}
