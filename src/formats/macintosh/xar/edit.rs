use super::super::edit_forks::check_no_fork;
use super::{
    Blob, Encoding, FINDER_INFO, FINDER_INFO_LEN, FORK_SUFFIX, File, Kind, MAGIC, MAX_TOC,
    OUTPUT_RATIO, RESOURCE_FORK, Toc, check_toc, digest, hex, malformed, open, parse_toc, paths,
    sources, toc,
};
use crate::edit::attributes::{
    AttributeEdits, FileAttributes,
    encode::{self, MacFields},
    unsupported,
};
use crate::edit::{
    ArchiveEditor, MemberData, MemberName, Payload,
    budget::{Budget, limit_error},
    canonical,
};
use crate::formats::common::xz_decode::encode::encode_streams_like;
use crate::{EditErrorKind, Error, Result};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    io::Write,
    ops::Range,
};

// Within what the parser accepts.
const MAX_FOLDERS: usize = 500;

const FINDER_FIELDS: MacFields = MacFields {
    type_code: 0,
    creator: 4,
    flags: 8,
    // Unused: the format has no creation date, and its own modification time.
    created: 0,
    modified: 0,
    local: false,
};

pub(crate) struct XarEditor {
    text: String,
    toc: Toc,
    // Where the heap starts.
    heap: usize,
    // Members are the data and resource fork of each of these in turn,
    // followed by the folders. Both are indices into the files of the TOC.
    files: Vec<usize>,
    folders: Vec<usize>,
    // By file.
    names: Vec<Names>,
    sources: Vec<Option<usize>>,
    // Files with another name in this archive.
    linked: BTreeSet<usize>,
    // First names whose data cannot pass to another name: that one shares its
    // ID with an unrelated file.
    bound: BTreeSet<usize>,
    // The digests of new data.
    style: String,
    budget: Budget,
}

struct Names {
    data: String,
    fork: String,
    lossless: bool,
}

#[derive(Clone, Copy)]
enum Slot {
    Data(usize),
    Fork(usize),
    Folder(usize),
}

// Changes to the text, by position, and to the heap.
struct Plan<'a> {
    editor: &'a XarEditor,
    patches: Vec<(Range<usize>, String)>,
    // Elements that go, along with anything in them.
    removed: Vec<Range<usize>>,
    // Stored data that no longer belongs to its element.
    dropped: Vec<Range<usize>>,
    // Stored data that moves to another element.
    moved: Vec<(usize, usize)>,
    // New data, which follows the old heap.
    added: Vec<u8>,
    // Where each piece of new data has its offset, and that in `added`.
    offsets: Vec<(Range<usize>, usize)>,
}

fn refuse(path: &str, detail: &str) -> Error {
    Error::edit(EditErrorKind::UnsupportedMember, path, detail)
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn format_time(seconds: i64) -> String {
    let (days, time) = (seconds.div_euclid(86_400), seconds.rem_euclid(86_400));
    // Civil date from days, in years that start in March.
    let day = days + 719_468;
    let era = day.div_euclid(146_097);
    let day_of_era = day.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month = (5 * day_of_year + 2) / 153;
    let (month, day) = (
        if month < 10 { month + 3 } else { month - 9 },
        day_of_year - (153 * month + 2) / 5 + 1,
    );
    let year = era * 400 + year_of_era + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        time / 3600,
        time / 60 % 60,
        time % 60
    )
}

impl XarEditor {
    pub(crate) fn open(bytes: &[u8], budget: &mut Budget) -> Result<Self> {
        let (text, heap) = open(bytes)?;
        budget.charge(0, 0, text.len() as u64)?;
        let toc = parse_toc(&text, bytes.len())?;
        check_toc(&toc, bytes, heap)?;
        if toc.signed {
            return Err(Error::unsupported(
                "editing a signed xar archive, whose signature would become invalid",
            ));
        }
        if toc.foreign {
            return Err(Error::unsupported(
                "editing a xar archive with unknown references to its heap",
            ));
        }
        let algorithm = u32::from_be_bytes(bytes[24..28].try_into().unwrap());
        let style = match &toc.checksum {
            None if algorithm == 0 => "sha1".to_owned(),
            Some((style, _)) if digest(style, b"").is_some() => style.clone(),
            _ => {
                return Err(Error::unsupported(
                    "editing a xar archive with this checksum",
                ));
            }
        };
        for blob in toc.files.iter().flat_map(blobs) {
            blob.range(heap)?;
        }

        let mut names = Vec::with_capacity(toc.files.len());
        for (file, path) in toc.files.iter().zip(paths(&toc.files, bytes.len())?) {
            let data = String::from_utf8_lossy(&path);
            let lossless = matches!(data, std::borrow::Cow::Borrowed(_));
            let fork = format!("{data}{FORK_SUFFIX}");
            if file.kind == Kind::Directory {
                budget.charge(1, data.len(), 0)?;
            } else {
                budget.charge(2, data.len() + fork.len(), 0)?;
            }
            names.push(Names {
                data: data.into_owned(),
                fork,
                lossless,
            });
        }
        let (folders, files) =
            (0..toc.files.len()).partition(|&i| toc.files[i].kind == Kind::Directory);
        let sources = sources(&toc.files);
        let mut ids = BTreeMap::<&str, usize>::new();
        for file in &toc.files {
            *ids.entry(&file.id).or_default() += 1;
        }
        let mut linked = BTreeSet::new();
        let mut bound = BTreeSet::new();
        for (i, source) in sources.iter().enumerate() {
            if *source != Some(i) {
                linked.insert(i);
                linked.extend(source);
                if ids[toc.files[i].id.as_str()] > 1 {
                    bound.extend(source);
                }
            }
        }
        Ok(Self {
            heap: bytes.len() - heap.len(),
            text,
            toc,
            files,
            folders,
            names,
            sources,
            linked,
            bound,
            style,
            budget: budget.child(),
        })
    }

    fn slot(&self, index: usize) -> Slot {
        match self.files.get(index / 2) {
            Some(&file) if index % 2 == 0 => Slot::Data(file),
            Some(&file) => Slot::Fork(file),
            None => Slot::Folder(self.folders[index - 2 * self.files.len()]),
        }
    }

    fn file(&self, index: usize) -> Result<usize> {
        match self.slot(index) {
            Slot::Data(i) | Slot::Fork(i) if self.toc.files[i].kind != Kind::Other => Ok(i),
            Slot::Data(i) | Slot::Fork(i) | Slot::Folder(i) => {
                Err(refuse(&self.names[i].data, "expected a regular xar file"))
            }
        }
    }

    fn blob(&self, index: usize) -> Result<Option<&Blob>> {
        let file = self.file(index)?;
        Ok(match self.slot(index) {
            Slot::Fork(_) => self.toc.files[file].attribute(RESOURCE_FORK),
            _ => {
                let source = self.sources[file]
                    .ok_or_else(|| refuse(&self.names[file].data, "a link to a missing file"))?;
                self.toc.files[source].data.as_ref()
            }
        })
    }
}

fn blobs(file: &File) -> impl Iterator<Item = &Blob> {
    file.data.iter().chain(&file.attributes)
}

fn heap_extent(blob: &Blob) -> Range<usize> {
    let value = |field: &Option<(u64, _)>| field.as_ref().map_or(0, |(n, _)| *n as usize);
    let start = value(&blob.offset);
    start..start + value(&blob.length)
}

fn can_encode(blob: &Blob) -> bool {
    let known = |sum: &Option<toc::Digest>| {
        sum.as_ref()
            .is_none_or(|sum| digest(&sum.style, b"").is_some())
    };
    !blob.extra
        && blob.size.is_some()
        && blob.encoding().is_some()
        && known(&blob.archived)
        && known(&blob.extracted)
}

fn encode_like(blob: &Blob, stored: &[u8], payload: &Payload<'_>) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    match blob.encoding() {
        Some(Encoding::Stored) => payload.write_to(&mut out)?,
        Some(Encoding::Gzip) => {
            // The level the old stream claims in its header.
            let level = match stored.get(1).map(|flags| flags >> 6) {
                Some(0) => flate2::Compression::fast(),
                Some(3) => flate2::Compression::best(),
                _ => flate2::Compression::default(),
            };
            let mut encoder = flate2::write::ZlibEncoder::new(&mut out, level);
            payload.write_to(&mut encoder)?;
            encoder.finish()?;
        }
        Some(Encoding::Bzip2) => {
            let level = match stored.get(3) {
                Some(level @ b'1'..=b'9') => level - b'0',
                _ => 9,
            };
            let mut encoder =
                bzip2::write::BzEncoder::new(&mut out, bzip2::Compression::new(level.into()));
            payload.write_to(&mut encoder)?;
            encoder.finish()?;
        }
        Some(Encoding::Lzma) if stored.starts_with(b"\xfd7zXZ\0") => {
            encode_streams_like(stored, payload, &mut out)?;
        }
        _ => return Err(Error::unsupported("replacing data in this xar encoding")),
    }
    Ok(out)
}

impl<'a> Plan<'a> {
    fn new(editor: &'a XarEditor) -> Self {
        Self {
            editor,
            patches: Vec::new(),
            removed: Vec::new(),
            dropped: Vec::new(),
            moved: Vec::new(),
            added: Vec::new(),
            offsets: Vec::new(),
        }
    }

    // An element along with the white space before it.
    fn remove(&mut self, element: &Range<usize>) {
        let start = self.editor.text[..element.start].trim_end().len();
        self.removed.push(start..element.end);
    }

    // Before the end tag at `end` and its indentation.
    fn insert(&mut self, end: usize, text: String) {
        let at = self.editor.text[..end].trim_end().len();
        self.patches.push((at..at, text));
    }

    fn sum(style: &str, data: &[u8]) -> Result<String> {
        digest(style, data)
            .map(|sum| hex(&sum))
            .ok_or_else(|| Error::unsupported("unknown xar checksum"))
    }

    // The elements inside a new `data` or `ea`. Its offset is filled in once
    // the size of the heap is known; until then a placeholder stands there.
    fn new_blob(&mut self, data: &[u8]) -> Result<String> {
        let style = &self.editor.style;
        let sum = Self::sum(style, data)?;
        let at = self.added.len();
        self.added.extend_from_slice(data);
        let len = data.len();
        Ok(format!(
            "<archived-checksum style=\"{style}\">{sum}</archived-checksum>\
             <extracted-checksum style=\"{style}\">{sum}</extracted-checksum>\
             <encoding style=\"application/octet-stream\"/>\
             <size>{len}</size><offset>\0{at}\0</offset><length>{len}</length>"
        ))
    }

    fn new_data(&mut self, data: &[u8]) -> Result<String> {
        if data.is_empty() {
            return Ok(String::new());
        }
        Ok(format!("\n<data>{}</data>", self.new_blob(data)?))
    }

    fn new_attribute(&mut self, id: u64, name: &str, data: &[u8]) -> Result<String> {
        if data.is_empty() {
            return Ok(String::new());
        }
        Ok(format!(
            "\n<ea id=\"{id}\"><name>{name}</name>{}</ea>",
            self.new_blob(data)?
        ))
    }

    // Set the data (no `name`) or an attribute of a stored file. Empty data
    // has no element, as xar itself writes it.
    fn set(
        &mut self,
        heap: &[u8],
        file: usize,
        name: Option<&str>,
        payload: &Payload<'_>,
    ) -> Result<()> {
        let file = &self.editor.toc.files[file];
        let blob = match name {
            Some(name) => file.attribute(name),
            None => file.data.as_ref(),
        };
        let Some(blob) = blob else {
            let data = payload.bytes()?;
            let text = match name {
                Some(name) => {
                    let ids = file.attributes.iter().filter_map(|blob| blob.id);
                    let id = NewIds::new(ids.collect(), 0).next();
                    self.new_attribute(id, name, &data)?
                }
                None => self.new_data(&data)?,
            };
            self.insert(file.end, text);
            return Ok(());
        };
        let extent = heap_extent(blob);
        if payload.len() == 0 {
            self.remove(&blob.element);
            self.dropped.push(extent);
            return Ok(());
        }
        let encoded = encode_like(blob, &heap[extent.clone()], payload)?;
        let mut patch = |place: &Range<usize>, text: String| {
            self.patches.push((place.clone(), text));
        };
        if let Some(sum) = &blob.archived {
            patch(&sum.hex.1, Self::sum(&sum.style, &encoded)?);
        }
        if let Some(sum) = &blob.extracted {
            patch(&sum.hex.1, Self::sum(&sum.style, &payload.bytes()?)?);
        }
        if let (Some((_, size)), Some((_, length)), Some((_, offset))) =
            (&blob.size, &blob.length, &blob.offset)
        {
            patch(size, payload.len().to_string());
            patch(length, encoded.len().to_string());
            self.offsets.push((offset.clone(), self.added.len()));
        }
        self.added.extend_from_slice(&encoded);
        self.dropped.push(extent);
        Ok(())
    }

    fn delete(&mut self, file: usize) {
        let file = &self.editor.toc.files[file];
        self.remove(&file.element);
        self.dropped.extend(blobs(file).map(heap_extent));
    }

    fn finish(mut self, bytes: &[u8], out: &mut dyn Write) -> Result<()> {
        let editor = self.editor;
        let heap = &bytes[editor.heap..];
        // A folder can go along with its contents.
        self.removed
            .sort_by_key(|range| (range.start, usize::MAX - range.end));
        let mut end = 0;
        self.removed.retain(|range| {
            let outermost = range.end > end;
            end = end.max(range.end);
            outermost
        });
        let gone = |at: usize| {
            let next = self.removed.partition_point(|range| range.start <= at);
            next > 0 && at < self.removed[next - 1].end
        };

        // Data stays where some element still refers to it.
        let replaced: BTreeSet<usize> = self.offsets.iter().map(|(text, _)| text.start).collect();
        let live: Vec<&Blob> = editor
            .toc
            .files
            .iter()
            .flat_map(blobs)
            .filter(|blob| {
                blob.offset
                    .as_ref()
                    .is_some_and(|(_, text)| !gone(text.start) && !replaced.contains(&text.start))
            })
            .collect();
        let checksum = editor.toc.checksum.as_ref().map(|(_, blob)| Blob {
            length: blob.size.clone(),
            offset: blob.offset.clone(),
            ..Blob::default()
        });
        let moved = self
            .moved
            .iter()
            .filter_map(|&(from, _)| editor.toc.files[from].data.as_ref());
        let mut kept: Vec<_> = live
            .iter()
            .copied()
            .chain(moved)
            .chain(&checksum)
            .map(heap_extent)
            .filter(|extent| !extent.is_empty())
            .collect();
        kept.sort_by_key(|extent| extent.start);
        // Merged, so that both ends rise.
        let mut merged: Vec<Range<usize>> = Vec::new();
        for extent in kept {
            match merged.last_mut() {
                Some(last) if extent.start < last.end => last.end = last.end.max(extent.end),
                _ => merged.push(extent),
            }
        }
        self.dropped.retain(|extent| {
            let next = merged.partition_point(|kept| kept.end <= extent.start);
            !extent.is_empty() && merged.get(next).is_none_or(|kept| kept.start >= extent.end)
        });
        self.dropped.sort_by_key(|extent| extent.start);
        // The start of each cut, and how much was cut up to its end.
        let mut cuts: Vec<(Range<usize>, usize)> = Vec::new();
        for extent in &self.dropped {
            let (end, before) = cuts.last().map_or((0, 0), |(cut, total)| (cut.end, *total));
            let cut = extent.start.max(end)..extent.end;
            if !cut.is_empty() {
                let total = before + cut.len();
                cuts.push((cut, total));
            }
        }
        let shift = |offset: usize| {
            let next = cuts.partition_point(|(cut, _)| cut.end <= offset);
            // Empty data can lie within a cut.
            let offset = match cuts.get(next) {
                Some((cut, _)) => offset.min(cut.start),
                None => offset,
            };
            offset - if next == 0 { 0 } else { cuts[next - 1].1 }
        };
        let new_heap = heap.len() - cuts.last().map_or(0, |(_, total)| *total);

        for blob in live.iter().copied().chain(&checksum) {
            if let Some((old, text)) = &blob.offset {
                let new = shift(*old as usize) as u64;
                if new != *old {
                    self.patches.push((text.clone(), new.to_string()));
                }
            }
        }
        for (text, at) in std::mem::take(&mut self.offsets) {
            self.patches.push((text, (new_heap + at).to_string()));
        }
        for (from, to) in std::mem::take(&mut self.moved) {
            let (source, heir) = (&editor.toc.files[from], &editor.toc.files[to]);
            self.patches
                .push((heir.link.clone(), "original".to_owned()));
            if let Some(blob) = &source.data {
                let mut text = editor.text[blob.element.clone()].to_owned();
                if let Some((old, place)) = &blob.offset {
                    let place = place.start - blob.element.start..place.end - blob.element.start;
                    text.replace_range(place, &shift(*old as usize).to_string());
                }
                self.insert(heir.end, format!("\n{text}"));
            }
        }

        let removed = std::mem::take(&mut self.removed);
        self.patches
            .extend(removed.into_iter().map(|range| (range, String::new())));
        // Insertions keep their order, ahead of a removal at the same place.
        self.patches
            .sort_by_key(|(range, _)| (range.start, !range.is_empty()));
        let mut text = String::with_capacity(editor.text.len());
        let mut cursor = 0;
        for (range, new) in &self.patches {
            text.push_str(&editor.text[cursor..range.start]);
            let mut parts = new.split('\0');
            text.push_str(parts.next().unwrap_or_default());
            while let (Some(at), Some(rest)) = (parts.next(), parts.next()) {
                let at: usize = at.parse().map_err(|_| malformed("invalid offset"))?;
                write!(text, "{}{rest}", new_heap + at).map_err(std::io::Error::other)?;
            }
            cursor = range.end;
        }
        text.push_str(&editor.text[cursor..]);

        let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
        encoder.write_all(text.as_bytes())?;
        let packed = encoder.finish()?;
        let readable = (packed.len() as u64)
            .saturating_mul(OUTPUT_RATIO)
            .min(MAX_TOC);
        if text.len() as u64 > readable {
            return Err(limit_error("xar table of contents"));
        }

        let header_len = usize::from(u16::from_be_bytes([bytes[4], bytes[5]]));
        let mut header = bytes[..header_len].to_vec();
        debug_assert!(header.starts_with(MAGIC));
        header[8..16].copy_from_slice(&(packed.len() as u64).to_be_bytes());
        header[16..24].copy_from_slice(&(text.len() as u64).to_be_bytes());
        out.write_all(&header)?;
        out.write_all(&packed)?;

        let sum = editor
            .toc
            .checksum
            .as_ref()
            .and_then(|(style, _)| digest(style, &packed));
        let place = checksum.as_ref().map(heap_extent).unwrap_or_default();
        let sum = sum.unwrap_or_default();
        if sum.len() != place.len() || heap.get(place.clone()).is_none() {
            return Err(malformed("the checksum has the wrong size"));
        }
        let mut heap_out = |range: Range<usize>| -> Result<()> {
            // The checksum is never cut, so it lies in one piece.
            if range.start <= place.start && place.end <= range.end && !place.is_empty() {
                out.write_all(&heap[range.start..place.start])?;
                out.write_all(&sum)?;
                out.write_all(&heap[place.end..range.end])?;
            } else {
                out.write_all(&heap[range])?;
            }
            Ok(())
        };
        let mut cursor = 0;
        for (cut, _) in &cuts {
            heap_out(cursor..cut.start)?;
            cursor = cut.end;
        }
        heap_out(cursor..heap.len())?;
        out.write_all(&self.added)?;
        Ok(())
    }
}

// New files and folders below one that is stored, or at the top.
#[derive(Default)]
struct NewFolder<'a> {
    folders: BTreeMap<&'a str, NewFolder<'a>>,
    files: Vec<(&'a str, &'a [u8], &'a [u8])>,
}

struct NewIds {
    taken: BTreeSet<u64>,
    next: u64,
}

impl NewIds {
    // Above all that are taken, or at `first` if there are none.
    fn new(taken: BTreeSet<u64>, first: u64) -> Self {
        let next = taken.last().map_or(first, |&id| Self::after(id));
        Self { taken, next }
    }

    fn next(&mut self) -> u64 {
        while self.taken.contains(&self.next) {
            self.next = Self::after(self.next);
        }
        let id = self.next;
        self.next = Self::after(id);
        id
    }

    // The gaps follow the largest number.
    fn after(id: u64) -> u64 {
        id.checked_add(1).unwrap_or(1)
    }
}

fn start_file(ids: &mut NewIds, name: &str, kind: &str, mode: &str) -> String {
    let name = escape(name);
    let id = ids.next();
    format!("\n<file id=\"{id}\"><name>{name}</name><type>{kind}</type><mode>{mode}</mode>")
}

impl NewFolder<'_> {
    fn write(&self, plan: &mut Plan<'_>, ids: &mut NewIds, out: &mut String) -> Result<()> {
        for &(name, data, fork) in &self.files {
            out.push_str(&start_file(ids, name, "file", "0644"));
            let fork = plan.new_attribute(0, RESOURCE_FORK, fork)?;
            out.push_str(&fork);
            out.push_str(&plan.new_data(data)?);
            out.push_str("</file>");
        }
        for (name, folder) in &self.folders {
            out.push_str(&start_file(ids, name, "directory", "0755"));
            folder.write(plan, ids, out)?;
            out.push_str("</file>");
        }
        Ok(())
    }
}

impl ArchiveEditor for XarEditor {
    fn has_resource_forks(&self) -> bool {
        true
    }

    fn allows_fork_add(&self) -> bool {
        true
    }

    fn members(&self) -> Box<dyn Iterator<Item = MemberName<'_>> + '_> {
        let member = |path, lossless, directory| MemberName {
            path,
            alternate: None,
            lossless,
            directory,
        };
        let files = self.files.iter().flat_map(move |&i| {
            let names = &self.names[i];
            [
                member(&names.data, names.lossless, false),
                member(&names.fork, names.lossless, false),
            ]
        });
        let folders = self.folders.iter().map(move |&i| {
            let names = &self.names[i];
            member(&names.data, names.lossless, true)
        });
        Box::new(files.chain(folders))
    }

    fn member(&self, bytes: &[u8], index: usize, decoded_left: u64) -> Result<MemberData> {
        let Some(blob) = self.blob(index)? else {
            return Ok(MemberData::Owned(Vec::new()));
        };
        if blob.size() > decoded_left {
            return Err(limit_error("xar file size"));
        }
        let data = blob.decode(&bytes[self.heap..])?;
        Ok(MemberData::Owned(data.into_owned()))
    }

    fn validate_add(&self, path: &str) -> Result<()> {
        // XML has no way to write these.
        let unwritable = |c: char| c.is_control() || matches!(c, '\u{fffe}' | '\u{ffff}');
        let problem = if path.contains(unwritable) {
            "name has characters that xar cannot store"
        } else if path.matches('/').count() > MAX_FOLDERS {
            "path has too many folders"
        } else {
            return Ok(());
        };
        Err(Error::edit(EditErrorKind::InvalidPath, path, problem))
    }

    fn validate_add_directory(&self, path: &str) -> Result<()> {
        check_no_fork(path)
    }

    fn can_delete(&self, index: usize) -> Result<()> {
        // Any file can go, but only a regular one has a fork.
        match self.slot(index) {
            Slot::Data(file) if self.bound.contains(&file) => Err(refuse(
                &self.names[file].data,
                "another name of the file shares its ID with an unrelated file",
            )),
            Slot::Data(_) => Ok(()),
            _ => self.can_replace(index),
        }
    }

    fn delete_covers(&self, index: usize) -> Option<usize> {
        matches!(self.slot(index), Slot::Data(_)).then_some(index + 1)
    }

    fn can_delete_directory(&self, _index: usize) -> Result<()> {
        Ok(())
    }

    fn can_replace(&self, index: usize) -> Result<()> {
        self.can_set_attributes(index)?;
        let file = self.file(index)?;
        let path = &self.names[file].data;
        if self.toc.files[file].mode().is_some_and(|m| m & 0o6000 != 0) {
            return Err(refuse(path, "privileged xar member"));
        }
        if self.blob(index)?.is_some_and(|blob| !can_encode(blob)) {
            return Err(refuse(
                path,
                "unknown xar encoding, checksum or data element",
            ));
        }
        Ok(())
    }

    fn can_set_attributes(&self, index: usize) -> Result<()> {
        let file = self.file(index)?;
        if self.linked.contains(&file) {
            return Err(refuse(
                &self.names[file].data,
                "the file has other names in this archive",
            ));
        }
        Ok(())
    }

    fn check_attributes(
        &self,
        _bytes: &[u8],
        index: Option<usize>,
        attributes: &FileAttributes,
    ) -> Result<FileAttributes> {
        let rest = encode::check_modified(attributes, |time| {
            let seconds = encode::utc(time)?;
            // The years 0000 to 9999.
            if !(-62_167_219_200..253_402_300_800).contains(&seconds) {
                return Err(unsupported(
                    "time is outside the range the format can store",
                ));
            }
            Ok(())
        })?;
        let mac = [attributes.type_code, attributes.creator_code];
        if mac.iter().any(Option::is_some) || attributes.finder_flags.is_some() {
            let file = index.map(|i| self.file(i)).transpose()?;
            let info = file.and_then(|i| self.toc.files[i].attribute(FINDER_INFO));
            if info.is_some_and(|blob| !can_encode(blob) || blob.size() != FINDER_INFO_LEN as u64) {
                return Err(unsupported("the stored Finder info cannot be changed"));
            }
        }
        Ok(FileAttributes {
            created: rest.created,
            dos_attributes: rest.dos_attributes,
            ..FileAttributes::default()
        })
    }

    fn set_attributes(
        &self,
        archive: Vec<u8>,
        mut edits: AttributeEdits,
        budget: &mut Budget,
    ) -> Result<Vec<u8>> {
        let written = Self::open(&archive, budget)?;
        let heap = &archive[written.heap..];
        let mut plan = Plan::new(&written);
        for &i in &written.files {
            let file = &written.toc.files[i];
            let Some(attributes) = edits.take(&written, &written.names[i].data) else {
                continue;
            };
            if let Some(mode) = attributes.mode {
                let mode = encode::permissions(file.mode().unwrap_or(0), mode);
                match &file.mode {
                    Some((_, text)) => plan.patches.push((text.clone(), format!("{mode:04o}"))),
                    None => plan.insert(file.end, format!("\n<mode>{mode:04o}</mode>")),
                }
            }
            let modified = attributes
                .modified
                .filter(|&time| file.modified() != Some(time));
            if let Some(time) = modified {
                let time = format_time(encode::utc(time)?);
                match &file.mtime {
                    Some((_, text)) => plan.patches.push((text.clone(), time)),
                    None => plan.insert(file.end, format!("\n<mtime>{time}</mtime>")),
                }
            }
            if attributes.type_code.is_some()
                || attributes.creator_code.is_some()
                || attributes.finder_flags.is_some()
            {
                let mut info = match file.attribute(FINDER_INFO) {
                    Some(blob) => blob.decode(heap)?.into_owned(),
                    None => vec![0; FINDER_INFO_LEN],
                };
                FINDER_FIELDS.patch_finder(&mut info, &attributes);
                plan.set(heap, i, Some(FINDER_INFO), &Payload::Slice(&info))?;
            }
        }
        edits.finish()?;
        let mut out = Vec::with_capacity(archive.len());
        plan.finish(&archive, &mut out)?;
        Ok(out)
    }

    fn write(
        &self,
        bytes: &[u8],
        changes: &BTreeMap<usize, Payload<'_>>,
        additions: &[(String, Vec<u8>)],
        deleted: &BTreeSet<usize>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let heap = &bytes[self.heap..];
        let mut plan = Plan::new(self);
        let mut gone = BTreeSet::new();
        for &index in deleted {
            match self.slot(index) {
                Slot::Fork(file) => {
                    // Along with the file, there is nothing left to do.
                    if !deleted.contains(&(index - 1)) {
                        plan.set(heap, file, Some(RESOURCE_FORK), &Payload::Slice(&[]))?;
                    }
                }
                Slot::Data(file) | Slot::Folder(file) => {
                    plan.delete(file);
                    gone.insert(file);
                }
            }
        }
        for (&index, payload) in changes {
            match self.slot(index) {
                Slot::Fork(file) => plan.set(heap, file, Some(RESOURCE_FORK), payload)?,
                Slot::Data(file) | Slot::Folder(file) => plan.set(heap, file, None, payload)?,
            }
        }

        // The first name left of a file takes over its data.
        let mut heirs = BTreeMap::new();
        for (link, source) in self.sources.iter().enumerate() {
            let Some(source) = *source else { continue };
            if !gone.contains(&source) || gone.contains(&link) {
                continue;
            }
            if let Some(&heir) = heirs.get(&source) {
                let heir: &File = &self.toc.files[heir];
                let id = escape(&heir.id);
                plan.patches.push((self.toc.files[link].link.clone(), id));
            } else {
                heirs.insert(source, link);
                plan.moved.push((source, link));
            }
        }

        let mut stored = BTreeMap::new();
        for &i in self.folders.iter().filter(|i| !gone.contains(i)) {
            let path = canonical(&self.names[i].data);
            stored.entry(path).or_insert(i);
        }
        let forks: BTreeMap<&str, &[u8]> = additions
            .iter()
            .filter_map(|(path, data)| Some((path.strip_suffix(FORK_SUFFIX)?, data.as_slice())))
            .collect();
        let mut new = BTreeMap::<Option<usize>, NewFolder<'_>>::new();
        // The transaction has counted the folders that were staged on their own.
        let staged: BTreeSet<&str> = additions
            .iter()
            .filter_map(|(path, _)| path.strip_suffix('/'))
            .collect();
        let mut implied = BTreeSet::new();
        for (path, data) in additions {
            if path.ends_with(FORK_SUFFIX) {
                continue;
            }
            let parents = path.trim_end_matches('/').rmatch_indices('/');
            let found = parents
                .into_iter()
                .find_map(|(at, _)| Some((Some(*stored.get(&path[..at])?), &path[at + 1..])));
            let (parent, mut rest) = found.unwrap_or((None, path.as_str()));
            let above = path.len() - rest.len();
            implied.extend(rest.match_indices('/').map(|(at, _)| &path[..above + at]));
            let mut folder = new.entry(parent).or_default();
            while let Some((name, below)) = rest.split_once('/') {
                folder = folder.folders.entry(name).or_default();
                rest = below;
            }
            if !rest.is_empty() {
                let fork = forks.get(path.as_str()).copied().unwrap_or_default();
                folder.files.push((rest, data, fork));
            }
        }
        let implied: Vec<_> = implied.difference(&staged).collect();
        let lengths = implied.iter().map(|path| path.len()).sum();
        self.budget.child().charge(implied.len(), lengths, 0)?;
        // A new file must not become what a link to a missing one means.
        let taken = self.toc.files.iter().flat_map(|file| {
            let target = match &file.kind {
                Kind::Link(target) => target.parse().ok(),
                _ => None,
            };
            file.id.parse().ok().into_iter().chain(target)
        });
        let mut ids = NewIds::new(taken.collect(), 1);
        for (parent, folder) in new {
            let mut text = String::new();
            folder.write(&mut plan, &mut ids, &mut text)?;
            let end = parent.map_or(self.toc.end, |i| self.toc.files[i].end);
            plan.insert(end, text);
        }
        plan.finish(bytes, out)
    }
}
