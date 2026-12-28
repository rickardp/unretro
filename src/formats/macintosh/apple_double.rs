use crate::compat::{String, ToString, Vec, format, vec};
use crate::error::{Error, Result};
use crate::format::ContainerFormat;
use crate::{Container, ContainerInfo, Entry, Metadata};

use super::macbinary::{AppleTimes, ENTRY_FILE_DATES, finder_info_flags};
use super::resource_fork::is_resource_fork_file;

const APPLE_DOUBLE_MAGIC: u32 = 0x0005_1607;
const APPLE_DOUBLE_HEADER_SIZE: usize = 26;

const ENTRY_RESOURCE_FORK: u32 = 2;
const ENTRY_FINDER_INFO: u32 = 9;

/// Magic `0x00051607` plus a version-1 or version-2 header.
#[must_use]
pub fn is_apple_double_file(data: &[u8]) -> bool {
    if data.len() < APPLE_DOUBLE_HEADER_SIZE {
        return false;
    }
    let magic = u32::from_be_bytes([data[0], data[1], data[2], data[3]]);
    let version = u32::from_be_bytes([data[4], data[5], data[6], data[7]]);
    magic == APPLE_DOUBLE_MAGIC && matches!(version, 0x0001_0000 | 0x0002_0000)
}

#[must_use]
pub fn is_apple_double_path(path: &str) -> bool {
    let filename = path.rsplit('/').next().unwrap_or(path);
    filename.starts_with("._") && filename.len() > 2
}

#[must_use]
pub fn data_fork_path(apple_double_path: &str) -> Option<String> {
    if !is_apple_double_path(apple_double_path) {
        return None;
    }

    let path = inside_macosx(apple_double_path).unwrap_or(apple_double_path);

    if let Some(last_slash) = path.rfind('/') {
        let dir = &path[..=last_slash];
        let filename = &path[last_slash + 1..];
        if let Some(stripped) = filename.strip_prefix("._") {
            return Some(format!("{dir}{stripped}"));
        }
    } else if let Some(stripped) = path.strip_prefix("._") {
        return Some(stripped.to_string());
    }

    None
}

/// The path below the `__MACOSX/` tree in which Finder's ZIP files keep the
/// AppleDouble files of everything else.
pub(crate) fn inside_macosx(path: &str) -> Option<&str> {
    let mut path = path;
    while let Some(rest) = path.strip_prefix("./") {
        path = rest;
    }
    path.strip_prefix("__MACOSX/")
}

/// The AppleDouble file beside a file. `__MACOSX/._name` describes `name`, so
/// one for `__MACOSX/name` is a level further down.
#[cfg(any(test, feature = "edit"))]
#[must_use]
pub fn sidecar_path(data_path: &str) -> String {
    let beside = beside(data_path);
    if inside_macosx(data_path).is_some() {
        format!("__MACOSX/{beside}")
    } else {
        beside
    }
}

fn beside(data_path: &str) -> String {
    data_path.rfind('/').map_or_else(
        || format!("._{data_path}"),
        |last_slash| {
            let dir = &data_path[..=last_slash];
            let filename = &data_path[last_slash + 1..];
            format!("{dir}._{filename}")
        },
    )
}

#[must_use]
pub fn resource_fork_paths(data_path: &str) -> Vec<String> {
    let macosx = format!("__MACOSX/{}", beside(data_path));
    if inside_macosx(data_path).is_some() {
        vec![macosx]
    } else {
        vec![beside(data_path), macosx]
    }
}

#[derive(Debug)]
pub struct AppleDoubleFile {
    pub resource_fork: Vec<u8>,
    metadata: Metadata,
    // Whether there is a dates record, even one holding unknown times.
    #[cfg(feature = "edit")]
    pub(crate) has_dates: bool,
}

impl AppleDoubleFile {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let fields = AppleDoubleFields::scan(data)?;
        Ok(Self {
            resource_fork: fields.resource_fork.to_vec(),
            metadata: fields.metadata(),
            #[cfg(feature = "edit")]
            has_dates: fields.has_dates,
        })
    }

    #[cfg(feature = "edit")]
    pub(crate) fn metadata(&self) -> &Metadata {
        &self.metadata
    }

    // The data file's metadata with what the sidecar adds to it, or `None`
    // when it adds nothing. The sidecar only supplies a modification time
    // that the container does not have.
    pub(crate) fn enrich(&self, entry: Option<&Metadata>) -> Option<Metadata> {
        if self.metadata.is_empty() {
            return None;
        }
        let own = &self.metadata;
        let mut metadata = entry.cloned().unwrap_or_default();
        metadata.modified = metadata.modified.or(own.modified);
        metadata.created = own.created.or(metadata.created);
        metadata.type_code = own.type_code.or(metadata.type_code);
        metadata.creator_code = own.creator_code.or(metadata.creator_code);
        metadata.finder_flags = own.finder_flags.or(metadata.finder_flags);
        Some(metadata)
    }
}

// Borrowed view of an AppleDouble file, so checks that only look at the fork
// do not copy it.
struct AppleDoubleFields<'a> {
    resource_fork: &'a [u8],
    file_type: Option<[u8; 4]>,
    creator: Option<[u8; 4]>,
    finder_flags: u16,
    times: AppleTimes,
    #[cfg(feature = "edit")]
    has_dates: bool,
}

impl<'a> AppleDoubleFields<'a> {
    fn metadata(&self) -> Metadata {
        let metadata = Metadata::new()
            .with_modified(self.times.modified)
            .with_created(self.times.created)
            .with_finder_flags(self.finder_flags);
        match (self.file_type, self.creator) {
            (Some(file_type), Some(creator)) => metadata.with_type_creator(file_type, creator),
            _ => metadata,
        }
    }

    fn scan(data: &'a [u8]) -> Result<Self> {
        if data.len() < 26 {
            return Err(Error::invalid_format("AppleDouble file too short"));
        }

        let magic = u32::from_be_bytes([data[0], data[1], data[2], data[3]]);
        if magic != APPLE_DOUBLE_MAGIC {
            return Err(Error::invalid_format("Not an AppleDouble file"));
        }

        let num_entries = u16::from_be_bytes([data[24], data[25]]) as usize;

        let mut resource_fork: &[u8] = &[];
        let mut file_type = None;
        let mut creator = None;
        let mut finder_flags = 0;
        let mut times = AppleTimes::default();
        #[cfg(feature = "edit")]
        let mut has_dates = false;

        for i in 0..num_entries {
            let entry_offset = 26 + i * 12;
            if entry_offset + 12 > data.len() {
                break;
            }

            let entry_id = u32::from_be_bytes([
                data[entry_offset],
                data[entry_offset + 1],
                data[entry_offset + 2],
                data[entry_offset + 3],
            ]);
            let offset = u32::from_be_bytes([
                data[entry_offset + 4],
                data[entry_offset + 5],
                data[entry_offset + 6],
                data[entry_offset + 7],
            ]) as usize;
            let length = u32::from_be_bytes([
                data[entry_offset + 8],
                data[entry_offset + 9],
                data[entry_offset + 10],
                data[entry_offset + 11],
            ]) as usize;

            let Some(body) = offset
                .checked_add(length)
                .and_then(|end| data.get(offset..end))
            else {
                continue;
            };

            match entry_id {
                // First non-empty one wins.
                ENTRY_RESOURCE_FORK if resource_fork.is_empty() => {
                    resource_fork = body;
                }
                ENTRY_FINDER_INFO if length >= 8 => {
                    // Finder Info: first 4 bytes = type, next 4 bytes = creator
                    file_type = Some([
                        data[offset],
                        data[offset + 1],
                        data[offset + 2],
                        data[offset + 3],
                    ]);
                    creator = Some([
                        data[offset + 4],
                        data[offset + 5],
                        data[offset + 6],
                        data[offset + 7],
                    ]);
                    finder_flags = finder_info_flags(body);
                }
                ENTRY_FILE_DATES => {
                    times = AppleTimes::read(body);
                    #[cfg(feature = "edit")]
                    {
                        has_dates = true;
                    }
                }
                _ => {}
            }
        }

        Ok(Self {
            resource_fork,
            file_type,
            creator,
            finder_flags,
            times,
            #[cfg(feature = "edit")]
            has_dates,
        })
    }
}

/// A standalone AppleDouble file (no data-fork companion).
///
/// Yields the resource fork as `{prefix}/..namedfork/rsrc`, carrying the Finder
/// type/creator. The loader then descends into it like any other fork.
pub struct AppleDoubleContainer {
    prefix: String,
    resource_fork: Vec<u8>,
    metadata: Metadata,
}

impl AppleDoubleContainer {
    pub fn from_bytes(data: &[u8], prefix: String) -> Result<Self> {
        if !is_apple_double_file(data) {
            return Err(Error::invalid_format("Not an AppleDouble file"));
        }
        let fields = AppleDoubleFields::scan(data)?;
        if !has_valid_resource_fork(fields.resource_fork) {
            return Err(Error::invalid_format(
                "AppleDouble file has no valid resource fork",
            ));
        }
        Ok(Self {
            prefix,
            metadata: fields.metadata(),
            resource_fork: fields.resource_fork.to_vec(),
        })
    }
}

// Strict, so the container always yields at least one resource: a lenient
// check would open macOS's empty placeholder fork as a container with nothing
// in it, and the file's bytes would vanish from leaf traversal.
fn has_valid_resource_fork(resource_fork: &[u8]) -> bool {
    is_resource_fork_file(resource_fork)
}

/// AppleDouble file whose resource fork is structurally valid and holds at
/// least one resource.
///
/// Only these open as a standalone container; others (e.g. a Finder-info-only
/// `._Folder`, or a sidecar with an empty placeholder fork) stay leaves so
/// their bytes are still listed and extracted.
#[must_use]
pub fn is_standalone_apple_double(data: &[u8]) -> bool {
    is_apple_double_file(data)
        && AppleDoubleFields::scan(data)
            .is_ok_and(|fields| has_valid_resource_fork(fields.resource_fork))
}

impl Container for AppleDoubleContainer {
    fn prefix(&self) -> &str {
        &self.prefix
    }

    fn visit(&self, visitor: &mut dyn FnMut(&Entry<'_>) -> Result<bool>) -> Result<()> {
        let rsrc_path = format!("{}/..namedfork/rsrc", self.prefix);
        let entry = Entry::new(&rsrc_path, &self.prefix, &self.resource_fork);
        let entry = if self.metadata.is_empty() {
            entry
        } else {
            entry.with_metadata(&self.metadata)
        };
        visitor(&entry)?;
        Ok(())
    }

    fn info(&self) -> ContainerInfo {
        ContainerInfo {
            path: self.prefix.clone(),
            format: ContainerFormat::AppleDouble,
            entry_count: Some(1),
        }
    }
}

// `visit` was the previous entrypoint that both yielded the enriched data
// entry and yielded a `..namedfork/rsrc` sibling from the AD sidecar, then
// returned "handled" to the caller. That suppressed recursion into container
// data forks (e.g. BinHex files shipped next to `__MACOSX/._file` sidecars).
// The loader now drives the flow directly using `is_apple_double_path`,
// `is_apple_double_file`, `data_fork_path`, `resource_fork_paths`, and
// `AppleDoubleFile::parse` so the enrichment and yield/recurse stay in the
// same place.

// AppleDouble with optional Finder Info and a resource-fork entry.
#[cfg(test)]
pub(crate) fn build_apple_double(version: u32, rsrc: &[u8], finder: Option<&[u8; 8]>) -> Vec<u8> {
    let mut entries: Vec<(u32, Vec<u8>)> = Vec::new();
    if let Some(f) = finder {
        let mut info = f.to_vec();
        info.resize(32, 0);
        entries.push((ENTRY_FINDER_INFO, info));
    }
    entries.push((ENTRY_RESOURCE_FORK, rsrc.to_vec()));
    let mut out = APPLE_DOUBLE_MAGIC.to_be_bytes().to_vec();
    out.extend_from_slice(&version.to_be_bytes());
    out.extend_from_slice(&[0u8; 16]);
    out.extend_from_slice(&(entries.len() as u16).to_be_bytes());
    let mut offset = 26 + 12 * entries.len();
    for (id, body) in &entries {
        out.extend_from_slice(&id.to_be_bytes());
        out.extend_from_slice(&(offset as u32).to_be_bytes());
        out.extend_from_slice(&(body.len() as u32).to_be_bytes());
        offset += body.len();
    }
    for (_, body) in &entries {
        out.extend_from_slice(body);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_is_apple_double_path() {
        assert!(is_apple_double_path("._file"));
        assert!(is_apple_double_path("dir/._file"));
        assert!(is_apple_double_path("a/b/c/._file.txt"));
        assert!(!is_apple_double_path("file"));
        assert!(!is_apple_double_path("dir/file"));
        assert!(!is_apple_double_path("._"));
    }

    #[test]
    fn test_data_fork_path() {
        assert_eq!(data_fork_path("._file"), Some("file".to_string()));
        assert_eq!(data_fork_path("dir/._file"), Some("dir/file".to_string()));
        assert_eq!(
            data_fork_path("a/b/._test.txt"),
            Some("a/b/test.txt".to_string())
        );
        assert_eq!(data_fork_path("file"), None);
        assert_eq!(data_fork_path("dir/file"), None);
    }

    #[test]
    fn test_sidecar_path() {
        assert_eq!(sidecar_path("file"), "._file");
        assert_eq!(sidecar_path("dir/file"), "dir/._file");
        assert_eq!(sidecar_path("a/b/test.txt"), "a/b/._test.txt");
        // Whichever file it is for, it leads back to that one only.
        for path in ["file", "a/file", "__MACOSX/file", "__MACOSX/a/file"] {
            assert!(resource_fork_paths(path).contains(&sidecar_path(path)));
            for sidecar in resource_fork_paths(path) {
                assert_eq!(data_fork_path(&sidecar).as_deref(), Some(path));
            }
        }
    }

    #[test]
    fn detection_requires_magic_and_known_version() {
        let fork =
            crate::formats::macintosh::resource_fork::build_test_fork(&[(*b"CODE", 1, None, &[1])]);
        assert!(is_apple_double_file(&build_apple_double(
            0x0002_0000,
            &fork,
            None
        )));
        assert!(is_apple_double_file(&build_apple_double(
            0x0001_0000,
            &fork,
            None
        )));
        assert!(!is_apple_double_file(&build_apple_double(
            0x0003_0000,
            &fork,
            None
        )));
        assert!(!is_apple_double_file(&APPLE_DOUBLE_MAGIC.to_be_bytes()));
    }

    #[test]
    fn standalone_container_yields_fork_with_finder_info() {
        let fork =
            crate::formats::macintosh::resource_fork::build_test_fork(&[(*b"CODE", 1, None, &[1])]);
        let ad = build_apple_double(0x0002_0000, &fork, Some(b"APPLtest"));
        let container = AppleDoubleContainer::from_bytes(&ad, "app.rsrc".to_string()).unwrap();
        assert_eq!(container.info().format, ContainerFormat::AppleDouble);
        let mut seen = Vec::new();
        container
            .visit(&mut |e| {
                let m = e.metadata.unwrap();
                seen.push((
                    e.path.to_string(),
                    e.data.to_vec(),
                    m.type_code,
                    m.creator_code,
                ));
                Ok(true)
            })
            .unwrap();
        assert_eq!(
            seen,
            vec![(
                "app.rsrc/..namedfork/rsrc".to_string(),
                fork,
                Some(*b"APPL"),
                Some(*b"test")
            )]
        );
    }

    #[test]
    fn repeated_resource_fork_entries_use_the_first() {
        let bodies: [&[u8]; 3] = [b"first", b"second", b"third"];
        let mut ad = APPLE_DOUBLE_MAGIC.to_be_bytes().to_vec();
        ad.extend_from_slice(&0x0002_0000u32.to_be_bytes());
        ad.extend_from_slice(&[0u8; 16]);
        ad.extend_from_slice(&(bodies.len() as u16).to_be_bytes());
        let mut offset = APPLE_DOUBLE_HEADER_SIZE + 12 * bodies.len();
        for body in bodies {
            ad.extend_from_slice(&ENTRY_RESOURCE_FORK.to_be_bytes());
            ad.extend_from_slice(&(offset as u32).to_be_bytes());
            ad.extend_from_slice(&(body.len() as u32).to_be_bytes());
            offset += body.len();
        }
        for body in bodies {
            ad.extend_from_slice(body);
        }
        assert_eq!(AppleDoubleFile::parse(&ad).unwrap().resource_fork, b"first");
    }

    #[test]
    fn out_of_range_entries_are_skipped() {
        let fork =
            crate::formats::macintosh::resource_fork::build_test_fork(&[(*b"CODE", 1, None, &[1])]);
        let good = build_apple_double(0x0002_0000, &fork, Some(b"APPLtest"));
        assert!(is_standalone_apple_double(&good));

        // Resource fork descriptor is the second entry. offset + length wraps
        // a 32-bit usize to a small in-bounds value.
        let rsrc_entry = APPLE_DOUBLE_HEADER_SIZE + 12;
        for (offset, length) in [
            (0xFFFF_FFF0u32, 0x20u32),
            (0x20, 0xFFFF_FFF0),
            (u32::MAX, u32::MAX),
            (good.len() as u32, 1),
        ] {
            let mut bad = good.clone();
            bad[rsrc_entry + 4..rsrc_entry + 8].copy_from_slice(&offset.to_be_bytes());
            bad[rsrc_entry + 8..rsrc_entry + 12].copy_from_slice(&length.to_be_bytes());
            let ad = AppleDoubleFile::parse(&bad).unwrap();
            assert!(ad.resource_fork.is_empty(), "{offset:#x}+{length:#x}");
            assert_eq!(ad.metadata.type_code, Some(*b"APPL"));
            assert!(!is_standalone_apple_double(&bad));
            assert!(AppleDoubleContainer::from_bytes(&bad, "x".to_string()).is_err());
        }
    }

    #[test]
    fn empty_placeholder_fork_is_not_standalone() {
        let blank = crate::formats::macintosh::resource_fork::build_placeholder_fork();
        let ad = build_apple_double(0x0002_0000, &blank, Some(b"TEXTttxt"));
        assert_eq!(AppleDoubleFile::parse(&ad).unwrap().resource_fork, blank);
        assert!(!is_standalone_apple_double(&ad));
        assert!(AppleDoubleContainer::from_bytes(&ad, "._x".to_string()).is_err());
    }

    #[test]
    fn test_parse_finder_info() {
        // AppleDouble with Finder Info entry (type=TEXT, creator=ttxt)
        let mut data = vec![
            0x00, 0x05, 0x16, 0x07, // Magic
            0x00, 0x02, 0x00, 0x00, // Version
        ];
        data.extend_from_slice(&[0u8; 16]); // Filler
        data.extend_from_slice(&[0x00, 0x01]); // Num entries = 1
        // Entry: ID=9, Offset=38, Length=32
        data.extend_from_slice(&[0x00, 0x00, 0x00, 0x09]); // Entry ID
        data.extend_from_slice(&[0x00, 0x00, 0x00, 0x26]); // Offset = 38
        data.extend_from_slice(&[0x00, 0x00, 0x00, 0x20]); // Length = 32
        // Finder Info at offset 38
        data.extend_from_slice(b"TEXT"); // File type
        data.extend_from_slice(b"ttxt"); // Creator
        data.extend_from_slice(&[0u8; 24]); // Rest of Finder Info

        let ad = AppleDoubleFile::parse(&data).unwrap();
        assert_eq!(ad.metadata.type_code, Some(*b"TEXT"));
        assert_eq!(ad.metadata.creator_code, Some(*b"ttxt"));
        assert!(ad.resource_fork.is_empty());
    }
}
