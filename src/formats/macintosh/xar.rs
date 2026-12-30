//! Reader for xar archives, the format of macOS installer packages (`.pkg`):
//! a compressed XML table of contents, followed by a heap with the data.

use crate::compat::{FastMap, String, Vec, format};
use crate::error::{Error, Result};
use crate::format::ContainerFormat;
use crate::formats::common::{
    bzip2::bunzip2, lzma::lzma_alone_decode, md5::md5, sha, unix_mode::format_unix_mode, xz_decode,
    zlib::zlib_decode_exact,
};
use crate::limits::{OutputBudget, checked_output_size, zeroed_buffer};
use crate::{Container, ContainerInfo, Entry, Metadata, Timestamp, sanitize_archive_path};

use super::resource_fork::ResourceFork;
use toc::{Blob, File, Kind, Toc};

#[cfg(feature = "edit")]
pub(crate) mod edit;
mod toc;

const MAGIC: &[u8; 4] = b"xar!";
const MIN_HEADER: usize = 28;
const MAX_TOC: u64 = 256 * 1024 * 1024;

// Paths repeat the names of their folders, and may together take this much.
const MAX_PATHS: usize = 64 * 1024 * 1024;

// Decoded bytes allowed per byte of archive. Files may share heap data.
const OUTPUT_RATIO: u64 = 2048;

const RESOURCE_FORK: &str = "com.apple.ResourceFork";
const FINDER_INFO: &str = "com.apple.FinderInfo";
#[cfg(feature = "edit")]
const FINDER_INFO_LEN: usize = 32;
const FORK_SUFFIX: &str = "/..namedfork/rsrc";

/// Whether `data` starts with a xar header.
#[must_use]
pub fn is_xar_archive(data: &[u8]) -> bool {
    data.len() >= MIN_HEADER
        && data.starts_with(MAGIC)
        && usize::from(u16::from_be_bytes([data[4], data[5]])) >= MIN_HEADER
}

fn malformed(what: impl core::fmt::Display) -> Error {
    Error::invalid_format(format!("Invalid xar archive: {what}"))
}

fn entry_problem(path: &str, problem: &Error) -> Error {
    Error::decompression(format!(
        "xar entry '{path}': {}",
        problem.message().unwrap_or("unreadable")
    ))
}

// The table of contents as text, and the heap.
fn open(data: &[u8]) -> Result<(String, &[u8])> {
    if !is_xar_archive(data) {
        return Err(malformed("no header"));
    }
    let long = |at: usize| {
        let mut bytes = [0; 8];
        bytes.copy_from_slice(&data[at..at + 8]);
        u64::from_be_bytes(bytes)
    };
    let start = usize::from(u16::from_be_bytes([data[4], data[5]]));
    let end = usize::try_from(long(8))
        .ok()
        .and_then(|len| start.checked_add(len));
    let (Some(packed), Some(heap)) = (
        end.and_then(|end| data.get(start..end)),
        end.and_then(|end| data.get(end..)),
    ) else {
        return Err(malformed("the table of contents is truncated"));
    };
    let size = long(16);
    if size > MAX_TOC || size > (packed.len() as u64).saturating_mul(OUTPUT_RATIO) {
        return Err(malformed("the table of contents is too large"));
    }
    let mut text = zeroed_buffer(size as usize, "xar table of contents")?;
    zlib_decode_exact(packed, &mut text)?;
    let text =
        String::from_utf8(text).map_err(|_| malformed("the table of contents is not UTF-8"))?;
    Ok((text, heap))
}

fn check_toc(toc: &Toc, data: &[u8], heap: &[u8]) -> Result<()> {
    let Some((style, blob)) = &toc.checksum else {
        return Ok(());
    };
    let packed =
        &data[usize::from(u16::from_be_bytes([data[4], data[5]]))..data.len() - heap.len()];
    let stored = blob
        .offset
        .as_ref()
        .zip(blob.size.as_ref())
        .and_then(|((offset, _), (size, _))| heap_range(heap, *offset, *size))
        .ok_or_else(|| malformed("the checksum lies outside the heap"))?;
    match digest(style, packed) {
        Some(found) if found != heap[stored] => {
            Err(malformed("the table of contents fails its checksum"))
        }
        _ => Ok(()),
    }
}

fn heap_range(heap: &[u8], offset: u64, len: u64) -> Option<core::ops::Range<usize>> {
    let start = usize::try_from(offset).ok()?;
    let end = start.checked_add(usize::try_from(len).ok()?)?;
    (end <= heap.len()).then_some(start..end)
}

// `None` if there is nothing to compare or the method is not known.
fn digest(style: &str, data: &[u8]) -> Option<Vec<u8>> {
    Some(match style.to_ascii_lowercase().as_str() {
        "sha1" => sha::sha1(data).to_vec(),
        "sha256" => xz_decode::sha256(data).to_vec(),
        "sha512" => sha::sha512(data).to_vec(),
        "md5" => md5(data).to_vec(),
        _ => return None,
    })
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn check_digest(expected: Option<&toc::Digest>, data: &[u8]) -> Result<()> {
    let Some(expected) = expected else {
        return Ok(());
    };
    match digest(&expected.style, data) {
        Some(found) if !hex(&found).eq_ignore_ascii_case(&expected.hex.0) => {
            Err(Error::decompression("checksum mismatch"))
        }
        _ => Ok(()),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Encoding {
    Stored,
    // A zlib stream, despite its name.
    Gzip,
    Bzip2,
    // An `.xz` or a legacy `.lzma` file.
    Lzma,
}

impl Blob {
    fn encoding(&self) -> Option<Encoding> {
        Some(match self.encoding.as_deref() {
            None | Some("" | "application/octet-stream") => Encoding::Stored,
            Some("application/x-gzip") => Encoding::Gzip,
            Some("application/x-bzip2") => Encoding::Bzip2,
            Some("application/x-lzma" | "application/x-xz") => Encoding::Lzma,
            Some(_) => return None,
        })
    }

    fn size(&self) -> u64 {
        self.size.as_ref().map_or(0, |(size, _)| *size)
    }

    fn range(&self, heap: &[u8]) -> Result<core::ops::Range<usize>> {
        let (Some((offset, _)), Some((length, _))) = (&self.offset, &self.length) else {
            return Err(malformed("data without a place"));
        };
        heap_range(heap, *offset, *length).ok_or_else(|| malformed("the data is truncated"))
    }

    fn decode(&self, heap: &[u8]) -> Result<Vec<u8>> {
        let stored = &heap[self.range(heap)?];
        check_digest(self.archived.as_ref(), stored)?;
        let size = self.size();
        let len = checked_output_size(size, "xar data")?;
        let encoding = self
            .encoding()
            .ok_or_else(|| Error::unsupported("unknown xar encoding"))?;
        let data = match encoding {
            Encoding::Stored => stored.to_vec(),
            Encoding::Gzip => {
                let mut data = zeroed_buffer(len, "xar data")?;
                zlib_decode_exact(stored, &mut data)?;
                data
            }
            Encoding::Bzip2 => bunzip2(stored, size, size)?.data,
            Encoding::Lzma if stored.starts_with(b"\xfd7zXZ\0") => {
                xz_decode::xz_decode(stored, size, size)?.data
            }
            Encoding::Lzma => lzma_alone_decode(stored, size)?.data,
        };
        if data.len() != len {
            return Err(Error::decompression("the data does not have its size"));
        }
        check_digest(self.extracted.as_ref(), &data)?;
        Ok(data)
    }
}

impl File {
    fn attribute(&self, name: &str) -> Option<&Blob> {
        self.attributes.iter().find(|blob| blob.name == name)
    }

    fn mode(&self) -> Option<u32> {
        let (mode, _) = self.mode.as_ref()?;
        u32::from_str_radix(mode, 8).ok()
    }

    fn modified(&self) -> Option<Timestamp> {
        let (time, _) = self.mtime.as_ref()?;
        parse_time(time)
    }
}

// `2001-02-03T04:05:06Z`, always in UTC. A fraction is dropped.
fn parse_time(text: &str) -> Option<Timestamp> {
    let bytes = text.as_bytes();
    let number = |at: usize, len: usize| {
        bytes.get(at..at + len)?.iter().try_fold(0u32, |n, &digit| {
            digit
                .is_ascii_digit()
                .then(|| n * 10 + u32::from(digit - b'0'))
        })
    };
    for (at, mark) in [(4, b'-'), (7, b'-'), (10, b'T'), (13, b':'), (16, b':')] {
        if bytes.get(at) != Some(&mark) {
            return None;
        }
    }
    Timestamp::civil_seconds(
        i64::from(number(0, 4)?),
        number(5, 2)?,
        number(8, 2)?,
        number(11, 2)?,
        number(14, 2)?,
        number(17, 2)?,
    )
    .map(Timestamp::utc)
}

// The path of each file, in order.
fn paths(files: &[File]) -> Result<Vec<Vec<u8>>> {
    let mut paths: Vec<Vec<u8>> = Vec::with_capacity(files.len());
    let mut total = 0usize;
    for file in files {
        let mut path = Vec::new();
        // Folders come before what they hold.
        if let Some(parent) = file.parent {
            total = total.saturating_add(paths[parent].len());
            if total > MAX_PATHS {
                return Err(malformed("the paths are too long"));
            }
            path.extend_from_slice(&paths[parent]);
            path.push(b'/');
        }
        path.extend_from_slice(&file.name);
        paths.push(path);
    }
    Ok(paths)
}

// The file that holds the data of each one, or `None` for a dangling link.
fn sources(files: &[File]) -> Vec<Option<usize>> {
    let mut ids = FastMap::<&str, usize>::default();
    for (i, file) in files.iter().enumerate() {
        if matches!(file.kind, Kind::File | Kind::Original) {
            ids.entry(&file.id).or_insert(i);
        }
    }
    files
        .iter()
        .enumerate()
        .map(|(i, file)| match &file.kind {
            Kind::Link(id) => ids.get(id.as_str()).copied(),
            _ => Some(i),
        })
        .collect()
}

struct XarEntry {
    path: String,
    data: Vec<u8>,
    resource_fork: Vec<u8>,
    metadata: Metadata,
}

pub struct XarContainer {
    prefix: String,
    entries: Vec<XarEntry>,
    path_index: crate::formats::PathIndex,
    empty_directories: Vec<String>,
    skipped: Option<String>,
}

impl XarContainer {
    pub fn from_bytes(data: &[u8], prefix: String, _depth: u32) -> Result<Self> {
        let (text, heap) = open(data)?;
        let toc = toc::parse(&text)?;
        check_toc(&toc, data, heap)?;
        let paths = paths(&toc.files)?;
        let sources = sources(&toc.files);

        let mut budget = OutputBudget::for_input(data.len(), OUTPUT_RATIO);
        let mut decode = |blob: Option<&Blob>| {
            let Some(blob) = blob else {
                return Ok(Vec::new());
            };
            budget.charge(checked_output_size(blob.size(), "xar data")?, "xar data")?;
            blob.decode(heap)
        };
        let mut entries = Vec::new();
        let mut directories = Vec::new();
        let mut unlisted = Vec::new();
        let mut problems = 0usize;
        let mut first = None;
        let mut note = |path: &str, problem: &Error| {
            problems += 1;
            first.get_or_insert_with(|| format!("{}", entry_problem(path, problem)));
        };
        for ((file, path), source) in toc.files.iter().zip(&paths).zip(&sources) {
            let path = String::from_utf8_lossy(path).into_owned();
            match file.kind {
                Kind::Directory => {
                    directories.push(path);
                    continue;
                }
                Kind::Other => {
                    unlisted.push(path);
                    continue;
                }
                Kind::File | Kind::Original | Kind::Link(_) => {}
            }
            let data = if file.name.is_empty() {
                Err(malformed("a file without a name"))
            } else {
                source
                    .ok_or_else(|| malformed("a link to a missing file"))
                    .and_then(|source| decode(toc.files[source].data.as_ref()))
            };
            let data = match data {
                Ok(data) => data,
                Err(problem) => {
                    note(&path, &problem);
                    unlisted.push(path);
                    continue;
                }
            };
            let mut attribute = |name| match decode(file.attribute(name)) {
                Ok(data) => data,
                Err(problem) => {
                    note(&format!("{path} ({name})"), &problem);
                    Vec::new()
                }
            };
            let mut metadata = Metadata::new().with_modified(file.modified());
            if let Some(mode) = file.mode() {
                metadata = metadata.with_mode(format_unix_mode(mode));
            }
            if let Some(info) = attribute(FINDER_INFO).first_chunk::<10>() {
                let code = |at: usize| [info[at], info[at + 1], info[at + 2], info[at + 3]];
                metadata = metadata
                    .with_type_creator(code(0), code(4))
                    .with_finder_flags(u16::from_be_bytes([info[8], info[9]]));
            }
            let resource_fork = attribute(RESOURCE_FORK);
            entries.push(XarEntry {
                path,
                data,
                resource_fork,
                metadata,
            });
        }
        entries.sort_by(|a, b| a.path.cmp(&b.path));
        let path_index =
            crate::formats::PathIndex::new(entries.iter().map(|entry| entry.path.as_str()));
        let empty_directories = crate::formats::empty_directories(
            &directories,
            entries
                .iter()
                .map(|entry| &entry.path)
                .chain(&unlisted)
                .map(String::as_str),
        );
        let skipped = first.map(|first| match problems {
            1 => first,
            _ => format!("{first} (and {} more problems)", problems - 1),
        });
        Ok(Self {
            prefix,
            entries,
            path_index,
            empty_directories,
            skipped,
        })
    }
}

impl Container for XarContainer {
    fn prefix(&self) -> &str {
        &self.prefix
    }

    fn visit(&self, visitor: &mut dyn FnMut(&Entry<'_>) -> Result<bool>) -> Result<()> {
        for entry in &self.entries {
            let path = format!("{}/{}", self.prefix, sanitize_archive_path(&entry.path));
            let file = Entry::new(&path, &self.prefix, &entry.data).with_metadata(&entry.metadata);
            if !visitor(&file)? {
                return Ok(());
            }
            if ResourceFork::is_valid(&entry.resource_fork) {
                let fork_path = format!("{path}{FORK_SUFFIX}");
                if !visitor(&Entry::new(&fork_path, &path, &entry.resource_fork))? {
                    return Ok(());
                }
            }
        }
        Ok(())
    }

    fn empty_directories(&self) -> &[String] {
        &self.empty_directories
    }

    fn skipped_entries(&self) -> Option<String> {
        self.skipped.clone()
    }

    fn info(&self) -> ContainerInfo {
        ContainerInfo {
            path: self.prefix.clone(),
            format: ContainerFormat::Xar,
            entry_count: Some(self.entries.len()),
        }
    }

    fn get_file(&self, path: &str) -> Option<&[u8]> {
        self.path_index
            .find(path)
            .map(|index| self.entries[index].data.as_slice())
    }

    fn sibling_key(&self, path: &str) -> String {
        self.path_index.key(path)
    }
}

#[cfg(test)]
mod tests;
