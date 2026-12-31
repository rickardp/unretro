// Edits archives: folders without changes are copied, others are packed again
// with their coders, and the header is written anew.

mod files;
mod method;

#[cfg(test)]
mod tests;

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Read, Write};
use std::ops::Range;

use super::encode::Graph;
use super::folder::Obstacle;
use super::header::records::{self, Additional, Kind, Record, Written};
use super::header::{
    Area, Folder, HEADER, Memory, PACKED_HEADER, Reader, Streams, read as read_header,
};
use super::locate::{MAGIC, START_SIZE, Start};
use super::solid::{
    Budget as Decoding, Failure, OUTPUT_FLOOR, OUTPUT_RATIO, SETUP, STAGE_RATIO, Solid,
};
use super::stream::Shared;
use super::{FILETIME_SECOND, FILETIME_UNIX_OFFSET, MAX_HEADERS, malformed, unpack};
use crate::edit::attributes::{AttributeEdits, FileAttributes, encode as attribute, unsupported};
use crate::edit::{
    ArchiveEditor, MemberData, MemberName, Payload,
    budget::{Budget, limit_error},
};
use crate::formats::common::crc32::crc32;
use crate::limits::max_decompressed_size;
use crate::{EditErrorKind, Error, Result, Timestamp};
use files::Spool;
use method::Method;

// Output of a folder of added files. A larger file has one of its own.
const SOLID_BLOCK: u64 = 64 << 20;

// A regular file with mode 644, and a folder with mode 755, as 7-Zip has them.
const NEW_FILE: u32 = (0o100_644 << 16) | 0x8020;
const NEW_FOLDER: u32 = (0o040_755 << 16) | 0x8010;
const DEVICE_BITS: u32 = 0o170_000;
const SET_ID: u32 = 0o6000;
// Folder and reparse point.
const SPECIAL: u32 = 0x0410;

pub(crate) struct SevenZipEditor {
    version: [u8; 2],
    streams: Streams,
    records: Vec<Record>,
    // The coders of the header if it is packed.
    header: Option<Graph>,
    // Properties that additional streams hold, and the coders of those.
    additional: Vec<(u64, Graph)>,
    has_additional_digests: bool,
    max_output: u64,
}

fn refused(why: &str) -> Error {
    Error::unsupported(format!("editing a 7z archive {why}"))
}

fn member_error(record: &Record, why: impl Into<String>) -> Error {
    Error::edit(EditErrorKind::UnsupportedMember, &record.name, why)
}

fn damaged(record: &Record, failure: Failure) -> Error {
    Error::invalid_format(format!("'{}' {}", record.name, failure.describe(None)))
}

pub(crate) fn open(bytes: &[u8], budget: &mut Budget) -> Result<SevenZipEditor> {
    if !bytes.starts_with(&MAGIC) {
        return Err(Error::unsupported("editing a self-extracting 7z archive"));
    }
    let start = Start::read(bytes).ok_or_else(|| malformed("is truncated"))?;
    if start.major != 0 {
        return Err(Error::unsupported(format!(
            "7z archive of version {}",
            start.major
        )));
    }
    if start.is_blank {
        return Err(refused("that was not finished"));
    }
    if !start.is_intact {
        return Err(malformed(
            "cannot be found: the start of the archive is damaged",
        ));
    }
    let mut editor = SevenZipEditor {
        version: [bytes[6], bytes[7]],
        streams: Streams::default(),
        records: Vec::new(),
        header: None,
        additional: Vec::new(),
        has_additional_digests: false,
        max_output: budget.max_output_bytes(),
    };
    let next = start.header(bytes).ok_or_else(|| {
        Error::invalid_format("the 7z archive is truncated, or a volume of it is missing")
    })?;
    let end = next.as_ptr() as usize - bytes.as_ptr() as usize + next.len();
    if end != bytes.len() {
        return Err(refused("with data after it"));
    }
    if next.is_empty() {
        if start.offset != 0 || start.digest != 0 {
            return Err(malformed("is empty"));
        }
        return Ok(editor);
    }
    if crc32(next) != start.digest {
        return Err(malformed("fails its CRC check"));
    }
    editor.read_header(bytes, next)?;
    for record in &editor.records {
        budget.charge(1, record.name.len(), 0)?;
    }
    Ok(editor)
}

impl SevenZipEditor {
    fn read_header(&mut self, bytes: &[u8], next: &[u8]) -> Result<()> {
        let data = &Shared::new(bytes);
        let area = Area {
            base: START_SIZE,
            len: bytes.len() - next.len() - START_SIZE,
        };
        let mut memory = Memory::new(bytes.len());
        let mut used = Vec::new();
        let mut reader = Reader::new(next);
        let mut id = reader.number().map_err(malformed)?;
        let unpacked;
        let mut budget = Decoding::for_headers(bytes.len());
        if id == PACKED_HEADER {
            let streams = Streams::read(&mut reader, area, &[], &mut memory).map_err(malformed)?;
            let [folder] = streams.folders.as_slice() else {
                return Err(malformed("is not in a single folder"));
            };
            if reader.left() > 0
                || reader.has_skipped()
                || folder.packed_count() != streams.packed.len()
            {
                return Err(refused("whose header is described in an unknown way"));
            }
            unpacked = unpack(data, &streams, folder, &mut budget).map_err(malformed)?;
            self.header = Some(Graph::like(folder, data, &streams, &budget.stages)?);
            used.extend(streams.packed);
            reader = Reader::new(&unpacked);
            id = reader.number().map_err(malformed)?;
            if id == PACKED_HEADER {
                return Err(refused("whose header is packed more than once"));
            }
        }
        if id != HEADER {
            return Err(malformed("begins with an unknown part"));
        }
        let mut unpack =
            |streams: &Streams, folder: &Folder| unpack(data, streams, folder, &mut budget);
        let header = records::read(reader, area, &mut memory, &mut unpack)?;
        for (stream, property) in header.elsewhere {
            let folder = &header.additional.folders[stream];
            let graph = Graph::like(folder, data, &header.additional, &budget.stages)?;
            self.additional.push((property, graph));
        }
        self.has_additional_digests = !header.additional.packed_digests.is_empty();
        self.streams = header.streams;
        self.records = header.records;

        let folders = &self.streams.folders;
        let encrypted = |folder: &Folder| matches!(folder.obstacle(), Some(Obstacle::Encrypted(_)));
        if folders.iter().any(encrypted) {
            return Err(Error::unsupported("editing an encrypted 7z archive"));
        }
        for streams in [&self.streams, &header.additional] {
            let known = streams.folders.iter().map(Folder::packed_count);
            if known.sum::<usize>() != streams.packed.len() {
                return Err(refused("with data that belongs to no block"));
            }
            used.extend_from_slice(&streams.packed);
        }
        used.sort_unstable_by_key(|range| range.start);
        let mut at = area.base;
        for range in used
            .iter()
            .filter(|range| !range.is_empty())
            .chain([&(area.base + area.len..area.base + area.len)])
        {
            if range.start < at {
                return Err(refused("whose packed data overlaps"));
            }
            // Zeros between them are padding.
            if bytes[at..range.start].iter().any(|&byte| byte != 0) {
                return Err(refused("with data that nothing refers to"));
            }
            at = range.end;
        }
        Ok(())
    }

    fn folder(&self, record: &Record) -> Option<&Folder> {
        self.streams.folders.get(record.place?.0)
    }

    // The folder that an empty file would join: the one on both sides of it.
    fn folder_around(&self, index: usize) -> Option<&Folder> {
        let place = |record: &Record| record.place.map(|place| place.0);
        let before = self.records[..index].iter().rev().find_map(place)?;
        let after = self.records[index + 1..].iter().find_map(place)?;
        (before == after).then(|| &self.streams.folders[before])
    }

    // Whether the folder can be packed again. Damage only shows when it is.
    fn check_folder(&self, record: &Record, folder: Option<&Folder>) -> Result<()> {
        if folder.is_some_and(|folder| folder.obstacle().is_some()) {
            let why = Failure::Obstacle.describe(folder);
            return Err(member_error(
                record,
                format!("{why}, so its block cannot be written again"),
            ));
        }
        Ok(())
    }

    // A file of 0 bytes has a digest only if it has a place in a folder.
    fn check_empty(record: &Record) -> Result<()> {
        if record.size == 0 && record.digest.is_some_and(|digest| digest != 0) {
            return Err(damaged(record, Failure::Digest));
        }
        Ok(())
    }

    fn check_regular(&self, index: usize) -> Result<()> {
        let record = &self.records[index];
        if record.is_anti {
            return Err(member_error(
                record,
                "7z anti-item, which only records a deletion",
            ));
        }
        let kind = record.mode().unwrap_or(0) & DEVICE_BITS;
        if !matches!(kind, 0 | 0o100_000)
            || record.attributes.is_some_and(|it| it & SPECIAL != 0)
            || record.start.is_some_and(|start| start != 0)
        {
            return Err(member_error(
                record,
                "7z link, special file or part of a file",
            ));
        }
        Ok(())
    }

    // Reads the records of a finished header as the reader will, whose limits
    // depend on the size of the archive. `additional` has the additional
    // streams' contents, and `load` what these take.
    fn check_readable(
        &self,
        header: &[u8],
        additional: &[Vec<u8>],
        load: Load,
        len: usize,
    ) -> Result<()> {
        let refused = || limit_error("7z file list");
        let allowed = OUTPUT_RATIO.saturating_mul(len as u64).max(OUTPUT_FLOOR);
        let allowed = allowed.min(MAX_HEADERS);
        if (header.len() as u64).saturating_add(load.output) > allowed
            || load.hidden > allowed * STAGE_RATIO / 2
        {
            return Err(refused());
        }
        let area = Area {
            base: START_SIZE,
            len: len - START_SIZE,
        };
        let mut reader = Reader::new(header);
        reader.number().map_err(malformed)?;
        let mut contents = additional.iter().cloned();
        let mut unpack = |_: &Streams, _: &Folder| contents.next().ok_or("lacks contents");
        read_header(reader, area, &mut Memory::new(len), "", &mut unpack)
            .map(drop)
            .map_err(|_| refused())
    }
}

// Where the contents of an item come from.
enum Contents<'a> {
    None,
    Kept,
    New(Payload<'a>),
}

struct Item<'a> {
    record: Record,
    contents: Contents<'a>,
}

// Folders of the new archive.
enum Block {
    Copied(usize),
    // Folder that had the coders, if any, and its items.
    Packed(Option<usize>, Vec<usize>),
}

// What was written so far to be copied behind the start header.
enum Piece {
    Archive(Range<usize>),
    Spool(Range<usize>),
}

fn ticks(time: Timestamp) -> Result<u64> {
    attribute::utc(time)?
        .checked_add(FILETIME_UNIX_OFFSET)
        .and_then(|seconds| u64::try_from(seconds).ok()?.checked_mul(FILETIME_SECOND))
        // Windows takes the time as signed, and zero as unset.
        .filter(|ticks| (1..=i64::MAX as u64).contains(ticks))
        .ok_or_else(|| unsupported("time is outside the range the format can store"))
}

// Changes what is not the same already, so that a time keeps its fraction.
fn set_attributes(record: &mut Record, new: &FileAttributes, is_new: bool) -> Result<()> {
    for (stored, time) in [
        (&mut record.modified, new.modified),
        (&mut record.created, new.created),
    ] {
        if let Some(time) = time.filter(|_| time != super::timestamp(*stored)) {
            *stored = Some(ticks(time)?);
        }
    }
    if let Some(mode) = new.mode {
        let old = record.mode().unwrap_or(0o100_000);
        let low = record.attributes.map_or(0x20, |it| it & 0xFFFF);
        let mode = attribute::permissions(old, mode);
        // As by 7-Zip, a file that nobody may write to is also read-only.
        let read_only = u32::from(mode & 0o222 == 0);
        if record.mode() != Some(mode) {
            record.attributes = Some((mode << 16) | 0x8000 | (low & !1) | read_only);
        }
    }
    if let Some(bits) = new.dos_attributes {
        // A new file is so far marked as made on Unix.
        let old = record.attributes.filter(|_| !is_new).unwrap_or(0);
        let low = attribute::dos_bits(old as u8, bits);
        record.attributes = Some((old & !0xFF) | u32::from(low));
    }
    Ok(())
}

impl SevenZipEditor {
    // All members of the new archive in order, and whether anything about
    // them is new.
    fn items<'a>(
        &self,
        changes: &BTreeMap<usize, Payload<'a>>,
        additions: &'a [(String, Vec<u8>)],
        deleted: &BTreeSet<usize>,
        mut edits: AttributeEdits,
    ) -> Result<(Vec<Item<'a>>, bool)> {
        let mut is_new = !(changes.is_empty() && additions.is_empty() && deleted.is_empty());
        let mut items = Vec::new();
        let fill = |record: &mut Record, payload: Payload<'a>| {
            if payload.len() > max_decompressed_size() {
                return Err(limit_error("7z member size"));
            }
            record.size = payload.len() as u64;
            if payload.len() == 0 {
                record.kind = Kind::EmptyFile;
                record.digest = None;
                return Ok(Contents::None);
            }
            record.kind = Kind::Data;
            record.digest = Some(payload.crc32()?);
            Ok(Contents::New(payload))
        };
        for (index, record) in self.records.iter().enumerate() {
            if deleted.contains(&index) {
                continue;
            }
            let mut record = record.clone();
            let contents = match changes.get(&index) {
                Some(payload) => fill(&mut record, payload.clone())?,
                None if record.kind == Kind::Data => Contents::Kept,
                None => Contents::None,
            };
            if record.kind != Kind::Directory && !record.is_anti {
                if let Some(attributes) = edits.take(self, &record.name) {
                    set_attributes(&mut record, &attributes, false)?;
                    is_new |= record.attributes != self.records[index].attributes
                        || record.modified != self.records[index].modified
                        || record.created != self.records[index].created;
                }
            }
            items.push(Item { record, contents });
        }
        // Libarchive refuses archives where only some entries have attributes.
        let has_attributes =
            self.records.is_empty() || self.records.iter().any(|it| it.attributes.is_some());
        let default = |attributes| has_attributes.then_some(attributes);
        for (name, data) in additions {
            let item = if let Some(folder) = name.strip_suffix('/') {
                Item {
                    record: Record::new(folder, Kind::Directory, default(NEW_FOLDER)),
                    contents: Contents::None,
                }
            } else {
                let mut record = Record::new(name, Kind::EmptyFile, default(NEW_FILE));
                let contents = fill(&mut record, Payload::Slice(data))?;
                if let Some(attributes) = edits.take(self, name) {
                    set_attributes(&mut record, &attributes, true)?;
                }
                Item { record, contents }
            };
            items.push(item);
        }
        edits.finish()?;
        Ok((items, is_new))
    }

    // Whether added files share folders: unless the archive has several files
    // with contents, each in a folder of its own.
    fn is_solid(&self) -> bool {
        let folders = &self.streams.folders;
        folders.iter().any(|folder| folder.parts > 1)
            || folders.iter().filter(|folder| folder.parts > 0).count() < 2
    }

    // Divides the items with contents into folders. The files of an archive
    // are in the order of its folders.
    fn blocks(
        &self,
        items: &mut [Item<'_>],
        changes: &BTreeMap<usize, Payload<'_>>,
        deleted: &BTreeSet<usize>,
    ) -> Result<Vec<Block>> {
        let mut dirty: BTreeSet<usize> = changes
            .keys()
            .chain(deleted)
            .filter_map(|&index| Some(self.records[index].place?.0))
            .collect();
        // A file that was empty joins the folder that both its neighbours are in.
        let mut next = None;
        let mut following = vec![None; items.len()];
        for (index, item) in items.iter().enumerate().rev() {
            following[index] = next;
            next = item.record.place.map(|place| place.0).or(next);
        }
        let mut groups: Vec<(Option<usize>, Vec<usize>)> = Vec::new();
        let mut last = None;
        let mut last_added = None;
        let is_solid = self.is_solid();
        let old_count = items.len();
        for index in 0..old_count {
            let place = items[index].record.place.map(|place| place.0);
            if items[index].record.kind != Kind::Data {
                last = place.or(last);
                continue;
            }
            let folder = place.or_else(|| last.filter(|_| last == following[index]));
            last = folder.or(last);
            if place.is_none() {
                dirty.extend(folder);
            }
            let size = items[index].record.size;
            match (groups.last_mut(), folder) {
                (Some((Some(group), members)), Some(folder)) if *group == folder => {
                    members.push(index);
                }
                (Some((None, members)), None)
                    if is_solid
                        && last_added.is_some_and(|total: u64| {
                            total.saturating_add(size) <= SOLID_BLOCK
                        }) =>
                {
                    members.push(index);
                    last_added = last_added.map(|total| total + size);
                }
                _ => {
                    groups.push((folder, vec![index]));
                    last_added = folder.is_none().then_some(size);
                }
            }
        }

        // Folders without files keep their place among the others.
        let mut bare = (0..self.streams.folders.len())
            .filter(|&index| self.streams.folders[index].parts == 0)
            .peekable();
        let mut blocks = Vec::new();
        for (folder, mut members) in groups {
            if let Some(folder) = folder {
                while let Some(index) = bare.next_if(|&index| index < folder) {
                    blocks.push(Block::Copied(index));
                }
                if !dirty.contains(&folder) {
                    blocks.push(Block::Copied(folder));
                    continue;
                }
            }
            // Files of 0 bytes need no part of a folder.
            for &index in &members {
                Self::check_empty(&items[index].record)?;
            }
            members.retain(|&index| {
                let record = &mut items[index].record;
                if record.size == 0 {
                    record.kind = Kind::EmptyFile;
                    record.digest = None;
                    items[index].contents = Contents::None;
                    return false;
                }
                true
            });
            if !members.is_empty() {
                blocks.push(Block::Packed(folder, members));
            }
        }
        blocks.extend(bare.map(Block::Copied));
        Ok(blocks)
    }

    fn write_all(
        &self,
        bytes: &[u8],
        changes: &BTreeMap<usize, Payload<'_>>,
        additions: &[(String, Vec<u8>)],
        deleted: &BTreeSet<usize>,
        edits: AttributeEdits,
        out: &mut dyn Write,
    ) -> Result<()> {
        let (mut items, is_new) = self.items(changes, additions, deleted, edits)?;
        if !is_new {
            out.write_all(bytes)?;
            return Ok(());
        }
        let blocks = self.blocks(&mut items, changes, deleted)?;
        let data = &Shared::new(bytes);
        let mut spool = Spool::new(self.max_output);
        let mut budget = Decoding::for_archive(bytes.len());
        let mut pieces = Vec::new();
        let mut folders = Vec::new();
        let mut method = None;
        let mut copied = Load::default();
        let mut repacked = Load::default();
        // Number of the first part of each folder.
        let mut first = 0;
        let firsts: Vec<_> = self
            .streams
            .folders
            .iter()
            .map(|folder| {
                first += folder.parts;
                first - folder.parts
            })
            .collect();
        for block in blocks {
            match block {
                Block::Copied(index) => {
                    let folder = &self.streams.folders[index];
                    let packed = &self.streams.packed[folder.first_packed..];
                    let packed = &packed[..folder.packed_count()];
                    if let (Some(from), Some(to)) = (packed.first(), packed.last()) {
                        pieces.push(Piece::Archive(from.start..to.end));
                    }
                    let written = Written::copied(&self.streams, index, firsts[index]);
                    if folder.obstacle().is_none() {
                        copied.add(&written);
                    }
                    folders.push(written);
                }
                Block::Packed(folder, members) => {
                    let files: Vec<_> = members.iter().map(|&index| &items[index]).collect();
                    let old = folder.map(|index| &self.streams.folders[index]);
                    let graph = if let Some(folder) = old {
                        self.check_folder(&files[0].record, old)?;
                        let like = Graph::like(folder, data, &self.streams, &budget.stages)?;
                        Cow::Owned(like)
                    } else {
                        if method.is_none() {
                            method = Some(Method::of(data, &self.streams, &budget)?);
                        }
                        let sizes = files.iter().map(|item| item.record.size);
                        let size = sizes.fold(0u64, u64::saturating_add);
                        let method = method.as_ref().ok_or_else(|| malformed("lacks a method"))?;
                        method.graph(size)?
                    };
                    let (written, range) = files::pack(
                        data,
                        &self.streams,
                        old,
                        files,
                        &graph,
                        &mut spool,
                        &mut budget,
                    )?;
                    repacked.add(&written);
                    folders.push(written);
                    pieces.push(Piece::Spool(range));
                }
            }
        }

        let records: Vec<_> = items.into_iter().map(|item| item.record).collect();
        if records.is_empty() && folders.is_empty() {
            return self.write_start(&[], 0, out);
        }
        let packed = pieces
            .iter()
            .map(|(Piece::Archive(range) | Piece::Spool(range))| range.len())
            .sum::<usize>();
        // What the reader decodes has to be in proportion to the archive.
        let least = least_size(copied, repacked, bytes.len());
        let gap = least.saturating_sub(packed);
        let mut at = packed + gap;
        let mut behind = Vec::new();
        let mut additional = Additional {
            at: at as u64,
            ..Additional::default()
        };
        let mut external = Vec::new();
        let mut load = Load::default();
        for (property, graph) in &self.additional {
            let values = records::values(*property, &records);
            if values.is_empty() {
                continue;
            }
            let size = values.len() as u64;
            let with_digests = self.has_additional_digests;
            let (mut written, range) =
                spool.pack(graph, &mut values.as_slice(), size, with_digests)?;
            let digest = Some(crc32(&values));
            written.digest = digest;
            written.parts = vec![(size, digest)];
            load.add(&written);
            at += range.len();
            behind.push(range);
            additional.folders.push(written);
            additional.properties.push(*property);
            external.push(values);
        }
        let mut next = records::write(&folders, &records, &additional);
        if let Some(graph) = &self.header {
            let digest = crc32(&next);
            let size = next.len() as u64;
            let (mut written, range) = spool.pack(graph, &mut next.as_slice(), size, false)?;
            written.digest = Some(digest);
            let start = records::write_packed(at as u64, written);
            at += range.len();
            self.check_readable(&next, &external, load, START_SIZE + at + start.len())?;
            behind.push(range);
            next = start;
        } else {
            self.check_readable(&next, &external, load, START_SIZE + at + next.len())?;
        }
        self.write_start(&next, at, out)?;
        for piece in pieces {
            match piece {
                Piece::Archive(range) => out.write_all(&bytes[range])?,
                Piece::Spool(range) => spool.part(range).write_to(out)?,
            }
        }
        io::copy(&mut io::repeat(0).take(gap as u64), out)?;
        for range in behind {
            spool.part(range).write_to(out)?;
        }
        out.write_all(&next)?;
        Ok(())
    }

    fn write_start(&self, next: &[u8], offset: usize, out: &mut dyn Write) -> Result<()> {
        let mut place = Vec::new();
        place.extend_from_slice(&(offset as u64).to_le_bytes());
        place.extend_from_slice(&(next.len() as u64).to_le_bytes());
        place.extend_from_slice(&crc32(next).to_le_bytes());
        out.write_all(&MAGIC)?;
        out.write_all(&self.version)?;
        out.write_all(&crc32(&place).to_le_bytes())?;
        out.write_all(&place)?;
        Ok(())
    }
}

// What folders take of the reader's budget.
#[derive(Clone, Copy, Default)]
struct Load {
    output: u64,
    hidden: u64,
}

impl Load {
    fn add(&mut self, folder: &Written) {
        let (own, inner) = folder.output();
        // Folders without files are not decoded.
        if own > 0 {
            self.output = self.output.saturating_add(own);
            self.hidden = self
                .hidden
                .saturating_add(inner)
                .saturating_add(SETUP * folder.coder_count() as u64);
        }
    }
}

// The bytes the packed data has to have so that the reader accepts what it
// unpacks to. The sizes of copied folders are only claims, so they count for no
// more than what the archive of `old_len` bytes allowed for.
fn least_size(copied: Load, repacked: Load, old_len: usize) -> usize {
    let allowed = OUTPUT_RATIO
        .saturating_mul(old_len as u64)
        .max(OUTPUT_FLOOR);
    let output = copied.output.min(allowed).saturating_add(repacked.output);
    let hidden = copied
        .hidden
        .min(allowed.saturating_mul(STAGE_RATIO))
        .saturating_add(repacked.hidden);
    if output <= OUTPUT_FLOOR && hidden <= OUTPUT_FLOOR * STAGE_RATIO / 2 {
        return 0;
    }
    // A share is left for the blocks that the coders divide the data into.
    let hidden = hidden.saturating_add(hidden / 32);
    let least = output
        .div_ceil(OUTPUT_RATIO)
        .max(hidden.div_ceil(OUTPUT_RATIO * STAGE_RATIO));
    usize::try_from(least).unwrap_or(usize::MAX)
}

impl ArchiveEditor for SevenZipEditor {
    fn members(&self) -> Box<dyn Iterator<Item = MemberName<'_>> + '_> {
        Box::new(self.records.iter().map(|record| MemberName {
            path: &record.name,
            alternate: None,
            directory: record.kind == Kind::Directory,
            lossless: record.has_exact_name() && !record.name.is_empty(),
        }))
    }

    fn validate_add(&self, path: &str) -> Result<()> {
        if path.contains('\0') {
            return Err(Error::edit(
                EditErrorKind::InvalidPath,
                path,
                "a 7z name cannot contain NUL",
            ));
        }
        Ok(())
    }

    fn validate_add_directory(&self, _: &str) -> Result<()> {
        Ok(())
    }

    fn can_delete_directory(&self, _: usize) -> Result<()> {
        Ok(())
    }

    fn can_delete(&self, index: usize) -> Result<()> {
        let record = &self.records[index];
        match self.folder(record) {
            Some(folder) if folder.parts > 1 => self.check_folder(record, Some(folder)),
            _ => Ok(()),
        }
    }

    fn can_set_attributes(&self, index: usize) -> Result<()> {
        self.check_regular(index)
    }

    fn can_replace(&self, index: usize) -> Result<()> {
        self.check_regular(index)?;
        let record = &self.records[index];
        if record.mode().is_some_and(|mode| mode & SET_ID != 0) {
            return Err(member_error(record, "7z file with a set-ID bit"));
        }
        let folder = self.folder(record).or_else(|| self.folder_around(index));
        self.check_folder(record, folder)
    }

    fn member(&self, bytes: &[u8], index: usize, decoded_left: u64) -> Result<MemberData> {
        let record = &self.records[index];
        if record.is_anti {
            self.check_regular(index)?;
        }
        let Some((folder, place)) = record.place.filter(|_| record.size > 0) else {
            Self::check_empty(record)?;
            return Ok(MemberData::Owned(Vec::new()));
        };
        self.check_folder(record, self.folder(record))?;
        let data = &Shared::new(bytes);
        let folder = &self.streams.folders[folder];
        let failed = |failure: Failure| damaged(record, failure);
        let check = |contents: &[u8]| match record.digest {
            Some(digest) if digest != crc32(contents) => Err(failed(Failure::Digest)),
            _ => Ok(()),
        };
        if let Some(stored) = folder.stored(data, &self.streams) {
            let range = usize::try_from(place + record.size)
                .ok()
                .filter(|&end| end <= stored.range.len())
                .map(|end| stored.range.start + place as usize..stored.range.start + end)
                .ok_or_else(|| failed(Failure::Truncated))?;
            check(&bytes[range.clone()])?;
            return Ok(MemberData::Range(range));
        }
        if record.size > decoded_left {
            return Err(limit_error("retained payloads"));
        }
        let mut budget = Decoding::for_archive(bytes.len());
        let mut contents = Vec::new();
        let mut solid = Solid::open(data, &self.streams, folder, &mut budget);
        solid
            .take(place, None, &mut budget)
            .and_then(|()| solid.take(record.size, Some(&mut contents), &mut budget))
            .map_err(failed)?;
        check(&contents)?;
        Ok(MemberData::Owned(contents))
    }

    fn check_attributes(
        &self,
        _: &[u8],
        index: Option<usize>,
        attributes: &FileAttributes,
    ) -> Result<FileAttributes> {
        if let Some(record) = index.map(|index| &self.records[index]) {
            if attributes.mode.is_some() && record.attributes.is_some() && record.mode().is_none() {
                return Err(unsupported("7z entry was not made on a Unix system"));
            }
            if attributes.dos_attributes.is_some() && record.mode().is_some() {
                return Err(unsupported("7z entry was made on a Unix system"));
            }
        }
        for time in attributes.modified.iter().chain(&attributes.created) {
            ticks(*time)?;
        }
        Ok(FileAttributes {
            modified: None,
            created: None,
            mode: None,
            dos_attributes: None,
            ..*attributes
        })
    }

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
        self.write_all(bytes, changes, additions, deleted, edits, out)
    }

    fn write(
        &self,
        bytes: &[u8],
        changes: &BTreeMap<usize, Payload<'_>>,
        additions: &[(String, Vec<u8>)],
        deleted: &BTreeSet<usize>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let edits = AttributeEdits::default();
        self.write_all(bytes, changes, additions, deleted, edits, out)
    }
}
