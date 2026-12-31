//! `7z` archive reader.
//!
//! Written from the format description in `docs/7z/`.

mod bcj2;
mod deflate;
mod delta;
#[cfg(feature = "edit")]
pub(crate) mod edit;
#[cfg(feature = "edit")]
mod encode;
mod folder;
mod header;
mod in_place;
mod input;
mod locate;
mod ppmd;
mod solid;
mod stream;
mod swap;
#[cfg(feature = "common")]
mod wrapped;

#[cfg(feature = "common")]
use crate::Streamed;
use crate::compat::{Cow, String, ToString, Vec, format};
use crate::error::{Error, Result};
use crate::format::ContainerFormat;
use crate::formats::PathIndex;
use crate::formats::common::crc32::crc32;
use crate::formats::common::input::Locked;
use crate::sanitize_archive_path;
use crate::{Container, ContainerInfo, Entry, Metadata, Timestamp};

use folder::Obstacle;
use header::{Area, File, Folder, HEADER, Listing, Memory, PACKED_HEADER, Parsed, Reader, Streams};
use locate::{MAGIC, START_SIZE, Start};
use solid::{Budget, Failure, Lookups, Pass, Solid, check};
use stream::Shared;

#[cfg(feature = "common")]
pub use locate::is_within_sevenzip_archive;
pub use locate::{
    is_embedded_sevenzip_archive, is_sevenzip_archive, is_sevenzip_self_extractor, join_volumes,
    volume_position,
};

// Decoded headers of an archive, with all levels and additional streams.
const MAX_HEADERS: u64 = 256 * 1024 * 1024;
const MAX_LEVELS: usize = 4;
// How far from the end an unfinished archive is searched for its header.
const HEADER_SEARCH: usize = 512;

const FILETIME_SECOND: u64 = 10_000_000;
const FILETIME_UNIX_OFFSET: i64 = 11_644_473_600;

const ENCRYPTED: &str = "is encrypted";
const UNSUPPORTED: &str = "uses an unsupported compression method";
const UNFINISHED: &str = "the archive was not finished; its file list was found at the end";

fn malformed(why: &str) -> Error {
    match why {
        ENCRYPTED => Error::unsupported("encrypted 7z archive: nothing in it can be listed"),
        UNSUPPORTED => Error::unsupported(format!("the 7z header {why}")),
        _ => Error::invalid_format(format!("the 7z header {why}")),
    }
}

// Zero stands for a time that was not set.
fn timestamp(filetime: Option<u64>) -> Option<Timestamp> {
    let seconds = filetime.filter(|&time| time != 0)? / FILETIME_SECOND;
    Some(Timestamp::utc(seconds as i64 - FILETIME_UNIX_OFFSET))
}

// Decodes the folder of a header.
fn unpack(
    data: &Shared<'_>,
    streams: &Streams,
    folder: &Folder,
    budget: &mut Budget,
) -> Parsed<Vec<u8>> {
    match folder.obstacle() {
        Some(Obstacle::Encrypted(_)) => return Err(ENCRYPTED),
        Some(Obstacle::Unsupported(_)) => return Err(UNSUPPORTED),
        Some(Obstacle::Cyclic) => return Err("has damaged compressed data"),
        None => {}
    }
    let mut contents = Vec::new();
    Solid::open(data, streams, folder, budget)
        .take(folder.size(), Some(&mut contents), budget)
        .map_err(|failure| match failure {
            Failure::Memory => header::NO_MEMORY,
            Failure::Budget => "is larger than the limit allows",
            Failure::Unsupported => UNSUPPORTED,
            _ => "has damaged compressed data",
        })?;
    if folder
        .digest
        .is_some_and(|digest| digest != crc32(&contents))
    {
        return Err("fails its CRC check");
    }
    Ok(contents)
}

// Reads what the start header leads to, which is `next` in `area`.
fn read_listing(
    data: &Shared<'_>,
    next: &[u8],
    area: Area,
    stem: &str,
    must_end: bool,
) -> Parsed<Listing> {
    let mut memory = Memory::new(data.bytes().len());
    let mut budget = Budget::for_headers(data.bytes().len());
    let mut header = Cow::Borrowed(next);
    for _ in 0..=MAX_LEVELS {
        let mut reader = Reader::new(&header);
        let unpacked = match reader.number()? {
            HEADER => {
                let mut unpack =
                    |streams: &Streams, folder: &Folder| unpack(data, streams, folder, &mut budget);
                let (listing, left) = header::read(reader, area, &mut memory, stem, &mut unpack)?;
                if must_end && left > 0 {
                    return Err("is not at the end");
                }
                return Ok(listing);
            }
            PACKED_HEADER => {
                let streams = Streams::read(&mut reader, area, &[], &mut memory)?;
                let [folder] = streams.folders.as_slice() else {
                    return Err("is not in a single folder");
                };
                if must_end && (reader.left() > 0 || folder.digest.is_none()) {
                    return Err("is not at the end");
                }
                unpack(data, &streams, folder, &mut budget)?
            }
            _ => return Err("begins with an unknown part"),
        };
        header = Cow::Owned(unpacked);
    }
    Err("is packed too many times")
}

// The header of an archive whose start was never filled in.
fn read_unfinished(data: &Shared<'_>, base: usize, stem: &str) -> Option<Listing> {
    let bytes = data.bytes();
    if bytes.last() != Some(&0) {
        return None;
    }
    let from = base.max(bytes.len().saturating_sub(HEADER_SEARCH));
    let at = from
        + bytes
            .get(from..)?
            .windows(2)
            .rposition(|pair| matches!(pair, [0x17, 0x06] | [0x01, 0x04]))?;
    let len = at - base;
    read_listing(data, &bytes[at..], Area { base, len }, stem, true).ok()
}

// Files left out of the latest visit.
#[derive(Default)]
struct Skipped {
    count: usize,
    first: String,
}

/// `7z` archive.
///
/// Folders are solid and can be far larger than memory, so files are decoded
/// while the archive is visited and not kept.
pub struct SevenZipContainer<'a> {
    data: Shared<'a>,
    prefix: String,
    // Paths are safe to use.
    listing: Listing,
    index: PathIndex,
    empty_directories: Vec<String>,
    damage: Option<&'static str>,
    skipped: Locked<Skipped>,
    lookups: Locked<Lookups<'a>>,
    #[cfg(feature = "common")]
    wrapped: Option<wrapped::Archive<'a>>,
}

impl<'a> SevenZipContainer<'a> {
    /// Open the archive in `data`, which it takes over. With `in_pieces`, a
    /// large TAR or cpio archive that is its only file is not held in memory.
    ///
    /// # Errors
    ///
    /// Fails if `data` is not a `7z` archive, if its header is damaged,
    /// missing or encrypted, or if `depth` is zero.
    pub fn from_bytes(
        data: impl AsRef<[u8]> + Send + Sync + 'a,
        prefix: String,
        depth: u32,
        in_pieces: bool,
    ) -> Result<Self> {
        if depth == 0 {
            return Err(Error::MaxDepthExceeded);
        }
        let data = Shared::new(data);
        let (listing, damage) = read_archive(&data, stem(&prefix))?;
        let index = PathIndex::new(listing.files.iter().map(|file| file.path.as_str()));
        let others = listing
            .files
            .iter()
            .map(|file| &file.path)
            .chain(&listing.devices);
        let empty_directories =
            crate::formats::empty_directories(&listing.directories, others.map(String::as_str));
        #[cfg(not(feature = "common"))]
        let _ = in_pieces;
        Ok(Self {
            #[cfg(feature = "common")]
            wrapped: Some(&listing)
                .filter(|_| in_pieces)
                .and_then(|listing| wrapped::open(&data, listing, &prefix)),
            data,
            prefix,
            listing,
            index,
            empty_directories,
            damage,
            skipped: Locked::new(Skipped::default()),
            lookups: Locked::new(Lookups::new()),
        })
    }

    fn folder(&self, file: &File) -> Option<&Folder> {
        self.listing.streams.folders.get(file.place?.0)
    }

    // Files that cannot be had in any case are not found.
    fn find(&self, path: &str) -> Option<usize> {
        let number = self.index.find(path)?;
        let file = &self.listing.files[number];
        let is_readable = file.size == 0
            || self
                .folder(file)
                .is_some_and(|folder| folder.obstacle().is_none());
        is_readable.then_some(number)
    }

    fn metadata(&self, file: &File) -> Metadata {
        let mut metadata = Metadata::new()
            .with_modified(timestamp(file.modified))
            .with_created(timestamp(file.created));
        if let Some(folder) = self.folder(file) {
            metadata = metadata.with_compression_method(folder.method_name());
        }
        match (file.attributes, file.unix_type()) {
            (Some(attributes), Some(_)) => metadata.with_unix_mode(Some(attributes >> 16)),
            (attributes, _) => metadata.with_dos_word(attributes),
        }
    }

    fn visit_files(
        &self,
        skipped: &mut Skipped,
        visitor: &mut dyn FnMut(&Entry<'_>) -> Result<bool>,
    ) -> Result<()> {
        let mut note = |file: &File, why: &str| {
            if skipped.count == 0 {
                skipped.first = format!("'{}' {why}", file.path);
            }
            skipped.count += 1;
        };
        let mut pass = Pass::new(&self.data, &self.listing);
        for file in &self.listing.files {
            let contents = match pass.file(file) {
                Ok((contents, is_common_wrong)) => {
                    if is_common_wrong {
                        note(file, "or a file packed with it fails its CRC check");
                    }
                    contents
                }
                Err(failure) => {
                    note(file, &failure.describe(self.folder(file)));
                    continue;
                }
            };
            let path = format!("{}/{}", self.prefix, file.path);
            let metadata = self.metadata(file);
            let entry = Entry::new(&path, &self.prefix, contents).with_metadata(&metadata);
            if !visitor(&entry)? {
                break;
            }
        }
        Ok(())
    }
}

// The file list, and what is wrong with the archive as a whole.
fn read_archive(data: &Shared<'_>, stem: &str) -> Result<(Listing, Option<&'static str>)> {
    let bytes = data.bytes();
    let at = if bytes.starts_with(&MAGIC) {
        0
    } else {
        locate::find(bytes).ok_or_else(|| Error::invalid_format("Not a 7z archive"))?
    };
    let start = Start::read(&bytes[at..]).ok_or_else(|| malformed("is truncated"))?;
    if start.major != 0 {
        return Err(Error::unsupported(format!(
            "7z archive of version {}",
            start.major
        )));
    }
    let base = at + START_SIZE;
    let (mut listing, damage) = if start.is_blank {
        let listing = read_unfinished(data, base, stem)
            .ok_or_else(|| Error::invalid_format("the 7z archive was not finished"))?;
        (listing, Some(UNFINISHED))
    } else if !start.is_intact {
        return Err(malformed(
            "cannot be found: the start of the archive is damaged",
        ));
    } else if start.size == 0 {
        if start.offset != 0 || start.digest != 0 {
            return Err(malformed("is empty"));
        }
        (Listing::default(), None)
    } else {
        let next = start.header(&bytes[at..]).ok_or_else(|| {
            Error::invalid_format("the 7z archive is truncated, or a volume of it is missing")
        })?;
        if crc32(next) != start.digest {
            return Err(malformed("fails its CRC check"));
        }
        let len = next.as_ptr() as usize - bytes.as_ptr() as usize - base;
        let area = Area { base, len };
        let listing = read_listing(data, next, area, stem, false).map_err(malformed)?;
        (listing, None)
    };
    for file in &mut listing.files {
        if let Cow::Owned(path) = sanitize_archive_path(&file.path) {
            file.path = path;
        }
    }
    Ok((listing, damage))
}

// The name of the archive for files that have none.
fn stem(prefix: &str) -> &str {
    let name = prefix.rsplit(['/', '\\']).next().unwrap_or(prefix);
    let name = name
        .rsplit_once('.')
        .filter(|(_, digits)| digits.bytes().all(|byte| byte.is_ascii_digit()))
        .map_or(name, |(name, _)| name);
    match name.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() => stem,
        _ if name.is_empty() => "unknown",
        _ => name,
    }
}

impl Container for SevenZipContainer<'_> {
    fn prefix(&self) -> &str {
        &self.prefix
    }

    fn read_file(&self, path: &str) -> Option<Cow<'_, [u8]>> {
        let number = self.find(path)?;
        let file = &self.listing.files[number];
        if let Some(contents) = Lookups::stored(&self.data, &self.listing, file) {
            let paid = self
                .lookups
                .with(|lookups| lookups.pay(&self.data, &self.listing, contents.len()));
            return (paid && check(file, &contents).is_ok()).then_some(contents);
        }
        self.lookups
            .with(|lookups| lookups.read(&self.data, &self.listing, number))
            .map(Cow::Owned)
    }

    fn has_file(&self, path: &str) -> bool {
        self.find(path).is_some()
    }

    fn read_cue_file(&self, sheet: &str, name: &str, limit: u64) -> Option<Cow<'_, [u8]>> {
        let path = match sheet.rsplit_once('/') {
            Some((directory, _)) => format!("{directory}/{name}"),
            None => name.to_string(),
        };
        self.read_sibling(&path, limit, |_| true)
    }

    fn read_sibling(
        &self,
        path: &str,
        limit: u64,
        accepts: fn(&[u8]) -> bool,
    ) -> Option<Cow<'_, [u8]>> {
        let number = self.find(path)?;
        if self.listing.files[number].size > limit {
            return None;
        }
        self.read_file(path)
            .filter(|data| accepts(&data[..data.len().min(36)]))
    }

    fn sibling_key(&self, path: &str) -> String {
        self.index.key(path)
    }

    // Files are not kept, so a name must lead back to the entry it is of.
    fn replay_matches(&self, path: &str, _data: &[u8]) -> bool {
        self.find(path).is_some() && self.index.is_alone(path)
    }

    fn visit(&self, visitor: &mut dyn FnMut(&Entry<'_>) -> Result<bool>) -> Result<()> {
        let mut skipped = Skipped::default();
        let result = self.visit_files(&mut skipped, visitor);
        self.skipped.with(|latest| *latest = skipped);
        result
    }

    #[cfg(feature = "common")]
    fn open_streamed(&self, _depth: u32) -> Option<Streamed<'_>> {
        let (len, archive) = self.wrapped.as_ref()?.archive()?;
        let metadata = self.metadata(self.listing.files.first()?);
        Some(Streamed {
            len,
            metadata,
            archive,
        })
    }

    fn empty_directories(&self) -> &[String] {
        &self.empty_directories
    }

    // Damage to files is only known once they have been visited.
    fn skipped_entries(&self) -> Option<String> {
        let mut messages = Vec::new();
        messages.extend(self.damage.map(String::from));
        self.skipped.with(|skipped| match skipped.count {
            0 => {}
            1 => messages.push(skipped.first.clone()),
            more => messages.push(format!("{} (and {} more)", skipped.first, more - 1)),
        });
        let refused = self.lookups.with(|lookups| lookups.refused);
        if refused > 0 {
            messages.push(format!(
                "{refused} lookups of files by name exceed their budget; \
                 sets of files and Mac metadata may be incomplete"
            ));
        }
        (!messages.is_empty()).then(|| messages.join("; "))
    }

    fn info(&self) -> ContainerInfo {
        ContainerInfo {
            path: self.prefix.clone(),
            format: ContainerFormat::SevenZip,
            entry_count: Some(self.listing.files.len()),
        }
    }
}

#[cfg(test)]
mod tests;
