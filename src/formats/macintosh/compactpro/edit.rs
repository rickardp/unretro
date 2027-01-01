mod lzh;
use super::super::edit_forks::{ForkNames, check_no_fork, validate_name};
use super::{
    CIRCSIZE, ESC1, ESC2, F_CREATDATE, F_CREATOR, F_FNDRFLAGS, F_FTYPE, F_MODDATE, F_VOLUME,
    FLAG_DATA_COMPRESSED, FLAG_RSRC_COMPRESSED, crc32_update, get2, get4, lzh_to, parse_header,
    rle_to,
};
use crate::edit::attributes::{
    AttributeEdits, FileAttributes,
    encode::{self, MacFields},
};
use crate::edit::{
    ArchiveEditor, MemberData, MemberName, Payload,
    budget::{Budget, limit_error},
};
use crate::limits::OutputBudget;
use crate::{Error, Result};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, Write},
    ops::Range,
};

const RESOURCE_SUFFIX: &str = "/..namedfork/rsrc";
// Files and folders in the index; the reader does not recognize more.
const MAX_RECORDS: usize = 10_000;
// The reader leaves files or empty folders out once their paths exceed this multiple of the
// index size, or the floor in `OutputBudget`.
const PATH_RATIO: u64 = 16;

struct Fork {
    packed: Range<usize>,
    size: usize,
    lzh: bool,
}
impl Fork {
    fn decode(&self, bytes: &[u8], emit: impl FnMut(u8)) -> Result<()> {
        let input = &bytes[self.packed.clone()];
        if self.lzh {
            lzh_to(input, self.size, super::BLOCK_SIZE, emit)
        } else if rle_to(input, self.size, emit) != 0 {
            Err(Error::invalid_format("truncated CompactPro RLE"))
        } else {
            Ok(())
        }
    }
}
struct File {
    names: ForkNames,
    parent: Option<usize>,
    index: Range<usize>,
    fields: usize,
    forks: [Fork; 2],
    checksum: u32,
}
struct Folder {
    path: String,
    record: Range<usize>,
    parent: Option<usize>,
}
// Numbered after the existing folders.
struct NewFolder<'a> {
    name: &'a str,
    parent: Option<usize>,
    path_len: usize,
}
struct NewFile<'a> {
    name: &'a str,
    parent: Option<usize>,
    path_len: usize,
    forks: [&'a [u8]; 2],
}
// Folders by parent and case-folded name.
type FolderIds = BTreeMap<(Option<usize>, String), usize>;
#[derive(Clone, Copy)]
enum Entry {
    File(usize),
    Folder(usize),
}
pub(crate) struct CompactProEditor {
    order: Vec<Entry>,
    folders: Vec<Folder>,
    folder_ids: FolderIds,
    // New folders that the transaction counts, in lower case.
    staged: BTreeSet<String>,
    files: Vec<File>,
    index: usize,
    first: usize,
    budget: Budget,
}

impl CompactProEditor {
    pub(crate) fn open(bytes: &[u8], budget: &mut Budget) -> Result<Self> {
        let h = parse_header(bytes)?;
        let index = h.offset as usize;
        let first = index
            .checked_add(7 + usize::from(h.comment_size))
            .filter(|&n| n <= bytes.len())
            .ok_or_else(|| Error::invalid_format("short CompactPro index"))?;
        if bytes[1] > 1 || crc32_update(u32::MAX, &bytes[index + 4..]) != h.hdr_crc {
            return Err(Error::invalid_format(
                "segmented CompactPro archive or invalid index checksum",
            ));
        }
        budget.check_members(usize::from(h.entries) * 2)?;
        let mut work = OutputBudget::for_input(bytes.len(), super::BUDGET_RATIO);
        let mut files = Vec::new();
        let mut folders: Vec<Folder> = Vec::new();
        let mut order = Vec::new();
        let mut stack: Vec<(usize, usize)> = Vec::new();
        let mut folder_ids = FolderIds::new();
        let mut at = first;
        let mut packed_at = 8;
        for row in 0..usize::from(h.entries) {
            let tag = *bytes
                .get(at)
                .ok_or_else(|| Error::invalid_format("short CompactPro record"))?;
            let name_len = usize::from(tag & 0x3f);
            if !(1..=31).contains(&name_len) || tag & 0x40 != 0 {
                return Err(Error::unsupported("extended CompactPro name"));
            }
            let fields = at + 1 + name_len;
            let is_folder = tag & 0x80 != 0;
            let end = fields
                .checked_add(if is_folder { 2 } else { 45 })
                .filter(|&n| n <= bytes.len())
                .ok_or_else(|| Error::invalid_format("short CompactPro record"))?;
            let raw = &bytes[fields..end];
            let name = std::str::from_utf8(&bytes[at + 1..fields])
                .map_err(|_| Error::unsupported("non-ASCII CompactPro name"))?;
            validate_name(name)?;
            while stack.last().is_some_and(|(_, end)| *end == row) {
                stack.pop();
            }
            let parent = stack.last().map(|(folder, _)| *folder);
            let path = if let Some(parent) = parent {
                format!("{}/{name}", folders[parent].path)
            } else {
                name.to_owned()
            };
            if is_folder {
                budget.charge(1, path.len(), 0)?;
                let id = folders.len();
                let key = (parent, name.to_ascii_lowercase());
                if folder_ids.insert(key, id).is_some() {
                    return Err(Error::unsupported("ambiguous CompactPro folder"));
                }
                let until = row + 1 + usize::from(get2(raw));
                if until > stack.last().map_or(usize::from(h.entries), |(_, end)| *end) {
                    return Err(Error::invalid_format("invalid CompactPro folder extent"));
                }
                folders.push(Folder {
                    path,
                    record: at..end,
                    parent,
                });
                order.push(Entry::Folder(id));
                stack.push((id, until));
                at = end;
                continue;
            }
            let flags = get2(&raw[27..]);
            let position = get4(&raw[1..]) as usize;
            if raw[0] > 1 || flags & !6 != 0 || position != packed_at {
                return Err(Error::unsupported(
                    "encrypted, segmented, or non-sequential CompactPro entry",
                ));
            }
            let mut make = |slot: usize, flag: u16| -> Result<Fork> {
                let size = get4(&raw[29 + 4 * slot..]) as usize;
                work.charge(size, "CompactPro forks")?;
                let len = get4(&raw[37 + 4 * slot..]) as usize;
                let end = packed_at
                    .checked_add(len)
                    .filter(|&n| n <= index)
                    .ok_or_else(|| Error::invalid_format("CompactPro fork outside payload area"))?;
                let packed = packed_at..end;
                packed_at = end;
                Ok(Fork {
                    size,
                    packed,
                    lzh: flags & flag != 0,
                })
            };
            let resource = make(0, FLAG_RSRC_COMPRESSED)?;
            let data = make(1, FLAG_DATA_COMPRESSED)?;
            order.push(Entry::File(files.len()));
            files.push(File {
                names: ForkNames::new(&path, budget)?,
                parent,
                index: at..end,
                fields: fields - at,
                forks: [data, resource],
                checksum: get4(&raw[23..]),
            });
            at = end;
        }
        if at != bytes.len() || packed_at != index {
            return Err(Error::unsupported("trailing CompactPro data"));
        }
        Ok(Self {
            files,
            folders,
            order,
            folder_ids,
            staged: BTreeSet::new(),
            index,
            first,
            budget: budget.child(),
        })
    }
    // The deepest existing folder on the way to `path`, and the rest of it:
    // the names of missing folders and of the file.
    fn descend<'a>(&self, path: &'a str) -> (Option<usize>, &'a str) {
        let (mut folder, mut rest) = (None, path);
        while let Some((name, below)) = rest.split_once('/') {
            let Some(&id) = self.folder_ids.get(&(folder, name.to_ascii_lowercase())) else {
                break;
            };
            (folder, rest) = (Some(id), below);
        }
        (folder, rest)
    }
    // Create the folders missing on the way to `path`; the first spelling of
    // each stays. Returns the parent, name and path length of the file.
    fn place<'a>(
        &self,
        path: &'a str,
        created: &mut Vec<NewFolder<'a>>,
        ids: &mut FolderIds,
        contents: &mut BTreeMap<Option<usize>, Vec<Entry>>,
    ) -> (Option<usize>, &'a str, usize) {
        let (mut parent, mut rest) = self.descend(path);
        let mut len = parent.map_or(0, |id| self.folders[id].path.len() + 1);
        while let Some((name, below)) = rest.split_once('/') {
            len += name.len();
            let id = *ids
                .entry((parent, name.to_ascii_lowercase()))
                .or_insert_with(|| {
                    let id = self.folders.len() + created.len();
                    created.push(NewFolder {
                        name,
                        parent,
                        path_len: len,
                    });
                    contents.entry(parent).or_default().push(Entry::Folder(id));
                    id
                });
            len += 1;
            (parent, rest) = (Some(id), below);
        }
        (parent, rest, len + rest.len())
    }
    // Charge what `open` charges for folders.
    fn charge_folders(&self, count: usize, names: usize) -> Result<Budget> {
        let mut budget = self.budget.child();
        budget.charge(count, names, 0)?;
        Ok(budget)
    }
}

// Literal 81 82 is escaped with a zero, even when the two bytes straddle spool chunks.
struct RleWriter<'a> {
    out: &'a mut dyn Write,
    previous: u8,
    size: u64,
}
impl Write for RleWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let mut start = 0;
        let mut i = 0;
        while i < bytes.len() {
            let ch = bytes[i];
            if ch == ESC2 && self.previous == ESC1 {
                self.out.write_all(&bytes[start..=i])?;
                self.out.write_all(&[0])?;
                self.size += (i + 2 - start) as u64;
                start = i + 1;
            } else if ch != ESC1 && ch != ESC2 {
                let mut end = i + 1;
                while end < bytes.len() && end - i < 255 && bytes[end] == ch {
                    end += 1;
                }
                if end - i > 4 {
                    self.out.write_all(&bytes[start..=i])?;
                    self.out.write_all(&[ESC1, ESC2, (end - i) as u8])?;
                    self.size += (i + 4 - start) as u64;
                    start = end;
                }
                i = end - 1;
            }
            self.previous = ch;
            i += 1;
        }
        self.out.write_all(&bytes[start..])?;
        self.size += (bytes.len() - start) as u64;
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}
fn encode_rle(p: &Payload<'_>, out: &mut dyn Write) -> Result<u32> {
    let mut sink = RleWriter {
        out,
        previous: 0,
        size: 0,
    };
    p.write_to(&mut sink)?;
    // Other unpackers look at the byte after an 81 before they emit it.
    if sink.previous == ESC1 {
        sink.out.write_all(&[0])?;
        sink.size += 1;
    }
    u32::try_from(sink.size).map_err(|_| limit_error("CompactPro packed fork length"))
}
fn encode_fork(p: &Payload<'_>, compressed: bool, out: &mut dyn Write) -> Result<u32> {
    if !compressed {
        return encode_rle(p, out);
    }
    let mut lzh = lzh::Encoder::new(super::BLOCK_SIZE, out);
    encode_rle(p, &mut lzh)?;
    u32::try_from(lzh.finish()?).map_err(|_| limit_error("CompactPro packed fork length"))
}
// A fork of `DiskDoubler`: the run-length code, inside LZH blocks of the given
// size if there is one.
pub(in crate::formats::macintosh) fn pack_fork(
    plain: &[u8],
    block_size: Option<u32>,
) -> Result<Vec<u8>> {
    let mut coded = Vec::new();
    encode_rle(&Payload::Slice(plain), &mut coded)?;
    let Some(block_size) = block_size else {
        return Ok(coded);
    };
    let mut packed = Vec::new();
    let mut lzh = lzh::Encoder::new(block_size, &mut packed);
    lzh.write_all(&coded)?;
    lzh.finish()?;
    Ok(packed)
}
struct Checksum(u32);
impl Write for Checksum {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 = crc32_update(self.0, bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
fn fold_fork(f: &Fork, bytes: &[u8], crc: &mut Checksum) -> Result<()> {
    let mut chunk = [0; CIRCSIZE];
    let mut used = 0;
    f.decode(bytes, |ch| {
        chunk[used] = ch;
        used += 1;
        if used == chunk.len() {
            crc.0 = crc32_update(crc.0, &chunk);
            used = 0;
        }
    })?;
    crc.0 = crc32_update(crc.0, &chunk[..used]);
    Ok(())
}

impl ArchiveEditor for CompactProEditor {
    fn has_resource_forks(&self) -> bool {
        true
    }
    fn key(&self, name: &str) -> String {
        name.to_ascii_lowercase()
    }
    fn members(&self) -> Box<dyn Iterator<Item = MemberName<'_>> + '_> {
        Box::new(
            self.files
                .iter()
                .flat_map(|f| f.names.members())
                .chain(self.folders.iter().map(|f| MemberName {
                    path: &f.path,
                    alternate: None,
                    directory: true,
                    lossless: true,
                })),
        )
    }
    fn validate_add(&self, path: &str) -> Result<()> {
        let file = path.strip_suffix(RESOURCE_SUFFIX).unwrap_or(path);
        let (folder, rest) = self.descend(file);
        for name in rest.split('/') {
            validate_name(name)?;
        }
        // `write` checks the totals of the transaction.
        let missing = rest.matches('/').count();
        if missing == 0 {
            return Ok(());
        }
        if missing + 1 > MAX_RECORDS {
            return Err(limit_error("CompactPro record count"));
        }
        let parent = folder.map_or(0, |id| self.folders[id].path.len() + 1);
        let lower = file.to_ascii_lowercase();
        let (mut count, mut names) = (1, path.len());
        for (at, _) in rest.match_indices('/') {
            if !self.staged.contains(&lower[..parent + at]) {
                count += 1;
                names += parent + at;
            }
        }
        self.charge_folders(count, names).map(drop)
    }
    fn validate_add_directory(&self, path: &str) -> Result<()> {
        check_no_fork(path)
    }
    fn directory_staged(&mut self, path: &str) {
        self.staged.insert(path.to_ascii_lowercase());
    }
    fn can_delete_directory(&self, _: usize) -> Result<()> {
        Ok(())
    }
    fn allows_fork_add(&self) -> bool {
        true
    }
    fn check_attributes(
        &self,
        _: &[u8],
        _: Option<usize>,
        attributes: &FileAttributes,
    ) -> Result<FileAttributes> {
        encode::check_mac(attributes, true)
    }
    fn set_attributes(
        &self,
        mut archive: Vec<u8>,
        mut edits: AttributeEdits,
        budget: &mut Budget,
    ) -> Result<Vec<u8>> {
        // The reader's offsets count from a 32-byte name field.
        const FIELDS: MacFields = MacFields {
            type_code: F_FTYPE - F_VOLUME,
            creator: F_CREATOR - F_VOLUME,
            flags: F_FNDRFLAGS - F_VOLUME,
            created: F_CREATDATE - F_VOLUME,
            modified: F_MODDATE - F_VOLUME,
            local: true,
        };
        let written = Self::open(&archive, budget)?;
        for file in &written.files {
            if let Some(attributes) = edits.take(&written, &file.names.data) {
                let fields = file.index.start + file.fields;
                FIELDS.patch(&mut archive[fields..file.index.end], &attributes)?;
            }
        }
        edits.finish()?;
        let crc = crc32_update(u32::MAX, &archive[written.index + 4..]);
        archive[written.index..written.index + 4].copy_from_slice(&crc.to_be_bytes());
        Ok(archive)
    }
    fn can_delete(&self, _: usize) -> Result<()> {
        Ok(())
    }
    fn delete_covers(&self, i: usize) -> Option<usize> {
        // Folders follow the two forks of each file.
        (i < self.files.len() * 2 && i % 2 == 0).then_some(i + 1)
    }
    fn can_replace(&self, _: usize) -> Result<()> {
        Ok(())
    }
    fn member(&self, bytes: &[u8], index: usize, limit: u64) -> Result<MemberData> {
        let file = &self.files[index / 2];
        let f = &file.forks[index % 2];
        if f.size as u64 > limit {
            return Err(limit_error("CompactPro fork size"));
        }
        let mut data = Vec::new();
        data.try_reserve_exact(f.size)
            .map_err(|_| limit_error("CompactPro decoded allocation"))?;
        let mut crc = Checksum(u32::MAX);
        for slot in [1, 0] {
            if slot == index % 2 {
                f.decode(bytes, |ch| data.push(ch))?;
                crc.write_all(&data)?;
            } else {
                fold_fork(&file.forks[slot], bytes, &mut crc)?;
            }
        }
        if crc.0 != file.checksum {
            return Err(Error::invalid_format("CompactPro file checksum"));
        }
        Ok(MemberData::Owned(data))
    }
    fn write(
        &self,
        bytes: &[u8],
        changes: &BTreeMap<usize, Payload<'_>>,
        adds: &[(String, Vec<u8>)],
        deleted: &std::collections::BTreeSet<usize>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let mut forks: BTreeMap<_, _> = adds
            .iter()
            .filter_map(|(path, data)| Some((path.strip_suffix(RESOURCE_SUFFIX)?, data)))
            .map(|(owner, data)| (self.key(owner), data.as_slice()))
            .collect();
        let mut created = Vec::new();
        let mut ids = FolderIds::new();
        let mut contents: BTreeMap<Option<usize>, Vec<Entry>> = BTreeMap::new();
        let mut added = Vec::new();
        // Folders staged on their own, which the transaction counts.
        let (mut staged, mut staged_names) = (0, 0);
        for (path, data) in adds {
            if path.ends_with(RESOURCE_SUFFIX) {
                continue;
            }
            let (parent, name, path_len) = self.place(path, &mut created, &mut ids, &mut contents);
            if let Some(folder) = path.strip_suffix('/') {
                staged += 1;
                staged_names += folder.len();
                continue;
            }
            let entry = Entry::File(self.files.len() + added.len());
            contents.entry(parent).or_default().push(entry);
            let resource = forks.remove(&self.key(path)).unwrap_or_default();
            added.push(NewFile {
                name,
                parent,
                path_len,
                forks: [data.as_slice(), resource],
            });
        }
        let first_folder = self.files.len() * 2;
        let removed = |entry: Entry| match entry {
            // The numbers of new files go on where the stored ones end.
            Entry::File(i) => i < self.files.len() && deleted.contains(&(i * 2)),
            Entry::Folder(i) => deleted.contains(&(first_folder + i)),
        };
        let count = self.order.iter().filter(|entry| !removed(**entry)).count()
            + created.len()
            + added.len();
        if count > MAX_RECORDS {
            return Err(limit_error("CompactPro record count"));
        }
        let created_names: usize = created.iter().map(|f| f.path_len).sum();
        let _charge = self.charge_folders(created.len() - staged, created_names - staged_names)?;

        // New entries come first in an existing folder and last in the root.
        let at_root = contents.remove(&None).unwrap_or_default();
        let mut order = Vec::with_capacity(count);
        let mut pending = Vec::new();
        for entry in self.order.iter().copied().chain(at_root) {
            if removed(entry) {
                continue;
            }
            pending.push(entry);
            while let Some(entry) = pending.pop() {
                order.push(entry);
                if let Entry::Folder(i) = entry {
                    let inside = contents.remove(&Some(i)).unwrap_or_default();
                    pending.extend(inside.into_iter().rev());
                }
            }
        }

        // Records below each folder. Parents have lower numbers.
        let mut descendants = vec![0usize; self.folders.len() + created.len()];
        let mut path_bytes = Vec::new();
        for &entry in &order {
            let Entry::File(i) = entry else { continue };
            let (parent, len) = match self.files.get(i) {
                Some(file) => (file.parent, file.names.data.len()),
                None => {
                    let file = &added[i - self.files.len()];
                    (file.parent, file.path_len)
                }
            };
            if let Some(parent) = parent {
                descendants[parent] += 1;
            }
            path_bytes.push(len);
        }
        for i in (0..descendants.len()).rev() {
            if removed(Entry::Folder(i)) {
                continue;
            }
            let parent = match self.folders.get(i) {
                Some(folder) => folder.parent,
                None => created[i - self.folders.len()].parent,
            };
            if let Some(parent) = parent {
                descendants[parent] += descendants[i] + 1;
            }
        }
        let record_count =
            |n: usize| u16::try_from(n).map_err(|_| limit_error("CompactPro record count"));
        let mut pos = 8u32;
        let mut index = bytes[self.index + 4..self.first].to_vec();
        index[..2].copy_from_slice(&record_count(count)?.to_be_bytes());
        for &entry in &order {
            let i = match entry {
                Entry::File(i) => i,
                Entry::Folder(i) => {
                    if let Some(folder) = self.folders.get(i) {
                        let hdr = &bytes[folder.record.clone()];
                        index.extend_from_slice(&hdr[..hdr.len() - 2]);
                    } else {
                        let name = created[i - self.folders.len()].name;
                        index.push(0x80 | name.len() as u8);
                        index.extend_from_slice(name.as_bytes());
                    }
                    index.extend(record_count(descendants[i])?.to_be_bytes());
                    continue;
                }
            };
            let old = self.files.get(i);
            let (mut header, fields) = if let Some(file) = old {
                (bytes[file.index.clone()].to_vec(), file.fields)
            } else {
                let name = added[i - self.files.len()].name;
                let fields = 1 + name.len();
                let mut header = vec![0; fields + 45];
                header[0] = name.len() as u8;
                header[1..fields].copy_from_slice(name.as_bytes());
                header[fields] = bytes[1];
                (header, fields)
            };
            let fixed = &mut header[fields..];
            fixed[1..5].copy_from_slice(&pos.to_be_bytes());
            let changed = old.is_none()
                || changes.contains_key(&(i * 2))
                || changes.contains_key(&(i * 2 + 1))
                || deleted.contains(&(i * 2 + 1));
            let mut crc = Checksum(u32::MAX);
            if let Some(f) = old.filter(|_| changed) {
                for slot in [1, 0] {
                    fold_fork(&f.forks[slot], bytes, &mut crc)?;
                }
                if crc.0 != f.checksum {
                    return Err(Error::invalid_format("CompactPro file checksum"));
                }
                crc.0 = u32::MAX;
            }
            for slot in [1, 0] {
                let p = if old.is_none() {
                    Some(Payload::Slice(added[i - self.files.len()].forks[slot]))
                } else if deleted.contains(&(i * 2 + slot)) {
                    Some(Payload::Slice(&[]))
                } else {
                    changes.get(&(i * 2 + slot)).cloned()
                };
                let length = if let Some(p) = p {
                    let compressed = old.is_some_and(|f| f.forks[slot].lzh);
                    let raw = 1 - slot;
                    let size =
                        u32::try_from(p.len()).map_err(|_| limit_error("CompactPro fork size"))?;
                    let packed = encode_fork(&p, compressed, &mut io::sink())?;
                    fixed[29 + 4 * raw..33 + 4 * raw].copy_from_slice(&size.to_be_bytes());
                    fixed[37 + 4 * raw..41 + 4 * raw].copy_from_slice(&packed.to_be_bytes());
                    p.write_to(&mut crc)?;
                    packed
                } else {
                    let f = &old.unwrap().forks[slot];
                    if changed {
                        fold_fork(f, bytes, &mut crc)?;
                    }
                    f.packed.len() as u32
                };
                pos = pos
                    .checked_add(length)
                    .ok_or_else(|| limit_error("CompactPro index position"))?;
            }
            if changed {
                fixed[23..27].copy_from_slice(&crc.0.to_be_bytes());
            }
            index.extend_from_slice(&header);
        }
        let records = index.len() - (self.first - self.index - 4);
        let check_paths = |lengths: Vec<usize>| {
            let mut paths = OutputBudget::for_input(records, PATH_RATIO);
            for len in lengths {
                paths
                    .charge(len, "CompactPro paths")
                    .map_err(|_| limit_error("CompactPro path lengths"))?;
            }
            Ok::<_, Error>(())
        };
        if !added.is_empty() {
            check_paths(path_bytes)?;
        }
        if staged != 0 {
            // The reader lists no empty folders at all beyond its limit.
            let empty = order.iter().filter_map(|entry| match *entry {
                Entry::Folder(i) if descendants[i] == 0 => Some(match self.folders.get(i) {
                    Some(folder) => folder.path.len(),
                    None => created[i - self.folders.len()].path_len,
                }),
                _ => None,
            });
            check_paths(empty.collect())?;
        }
        out.write_all(&bytes[..4])?;
        out.write_all(&pos.to_be_bytes())?;
        for entry in order {
            let Entry::File(i) = entry else { continue };
            let Some(file) = self.files.get(i) else {
                for slot in [1, 0] {
                    let fork = added[i - self.files.len()].forks[slot];
                    encode_fork(&Payload::Slice(fork), false, out)?;
                }
                continue;
            };
            for slot in [1, 0] {
                if deleted.contains(&(i * 2 + slot)) {
                    encode_fork(&Payload::Slice(&[]), file.forks[slot].lzh, out)?;
                } else if let Some(p) = changes.get(&(i * 2 + slot)) {
                    encode_fork(p, file.forks[slot].lzh, out)?;
                } else {
                    out.write_all(&bytes[file.forks[slot].packed.clone()])?;
                }
            }
        }
        out.write_all(&crc32_update(u32::MAX, &index).to_be_bytes())?;
        out.write_all(&index)?;
        Ok(())
    }
}
