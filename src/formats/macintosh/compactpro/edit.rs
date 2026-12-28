mod lzh;
use super::super::edit_forks::{ForkNames, validate_name};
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
    collections::BTreeMap,
    io::{self, Write},
    ops::Range,
};

const RESOURCE_SUFFIX: &str = "/..namedfork/rsrc";

struct Fork {
    packed: Range<usize>,
    size: usize,
    lzh: bool,
}
impl Fork {
    fn decode(&self, bytes: &[u8], emit: impl FnMut(u8)) -> Result<()> {
        let input = &bytes[self.packed.clone()];
        if self.lzh {
            lzh_to(input, self.size, emit)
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
    descendants: usize,
    parent: Option<usize>,
}
#[derive(Clone, Copy)]
enum Entry {
    File(usize),
    Folder(usize),
}
pub(crate) struct CompactProEditor {
    order: Vec<Entry>,
    folders: Vec<Folder>,
    folder_paths: BTreeMap<String, usize>,
    files: Vec<File>,
    index: usize,
    first: usize,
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
        let mut folder_paths = BTreeMap::new();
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
                if folder_paths.insert(path.to_ascii_lowercase(), id).is_some() {
                    return Err(Error::unsupported("ambiguous CompactPro folder"));
                }
                let descendants = usize::from(get2(raw));
                let until = row + 1 + descendants;
                if until > stack.last().map_or(usize::from(h.entries), |(_, end)| *end) {
                    return Err(Error::invalid_format("invalid CompactPro folder extent"));
                }
                folders.push(Folder {
                    path,
                    record: at..end,
                    descendants,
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
            folder_paths,
            index,
            first,
        })
    }
    fn destination<'a>(&self, path: &'a str) -> Result<(Option<usize>, &'a str)> {
        match path.rsplit_once('/') {
            Some((parent, name)) => {
                let id = *self
                    .folder_paths
                    .get(&parent.to_ascii_lowercase())
                    .ok_or_else(|| {
                        Error::edit(
                            crate::EditErrorKind::NotFound,
                            parent,
                            "CompactPro folder does not exist",
                        )
                    })?;
                Ok((Some(id), name))
            }
            None => Ok((None, path)),
        }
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
    u32::try_from(sink.size).map_err(|_| limit_error("CompactPro packed fork length"))
}
fn encode_fork(p: &Payload<'_>, compressed: bool, out: &mut dyn Write) -> Result<u32> {
    if !compressed {
        return encode_rle(p, out);
    }
    let mut lzh = lzh::Encoder::new(out);
    encode_rle(p, &mut lzh)?;
    u32::try_from(lzh.finish()?).map_err(|_| limit_error("CompactPro packed fork length"))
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
        validate_name(self.destination(file)?.1)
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
        (i % 2 == 0).then_some(i + 1)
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
        // Path, data fork and resource fork of each new file.
        let adds: Vec<(&str, [&[u8]; 2])> = adds
            .iter()
            .filter(|(path, _)| !path.ends_with(RESOURCE_SUFFIX))
            .map(|(path, data)| {
                let resource = forks.remove(&self.key(path)).unwrap_or_default();
                (path.as_str(), [data.as_slice(), resource])
            })
            .collect();
        let count = self.order.len() + adds.len() - deleted.iter().filter(|i| *i % 2 == 0).count();
        if count > 10000 {
            return Err(limit_error("CompactPro record count"));
        }
        let mut delta = vec![0isize; self.folders.len()];
        let mut added: BTreeMap<Option<usize>, Vec<Entry>> = BTreeMap::new();
        for (n, (path, _)) in adds.iter().enumerate() {
            let (parent, _) = self.destination(path)?;
            if let Some(p) = parent {
                delta[p] += 1;
            }
            added
                .entry(parent)
                .or_default()
                .push(Entry::File(self.files.len() + n));
        }
        let mut order = Vec::with_capacity(count);
        for &entry in &self.order {
            match entry {
                Entry::File(i) if deleted.contains(&(i * 2)) => {
                    if let Some(parent) = self.files[i].parent {
                        delta[parent] -= 1;
                    }
                }
                Entry::Folder(i) => {
                    order.push(entry);
                    if let Some(additions) = added.remove(&Some(i)) {
                        order.extend(additions);
                    }
                }
                _ => order.push(entry),
            }
        }
        if let Some(root) = added.remove(&None) {
            order.extend(root);
        }
        for (i, folder) in self.folders.iter().enumerate().rev() {
            if let Some(parent) = folder.parent {
                delta[parent] += delta[i];
            }
        }
        let mut pos = 8u32;
        let mut index = bytes[self.index + 4..self.first].to_vec();
        index[..2].copy_from_slice(&(count as u16).to_be_bytes());
        for &entry in &order {
            let i = match entry {
                Entry::File(i) => i,
                Entry::Folder(i) => {
                    let hdr = &bytes[self.folders[i].record.clone()];
                    index.extend_from_slice(&hdr[..hdr.len() - 2]);
                    index.extend(
                        ((self.folders[i].descendants as isize + delta[i]) as u16).to_be_bytes(),
                    );
                    continue;
                }
            };
            let old = self.files.get(i);
            let (mut header, fields) = if let Some(file) = old {
                (bytes[file.index.clone()].to_vec(), file.fields)
            } else {
                let (_, name) = self.destination(adds[i - self.files.len()].0)?;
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
                    Some(Payload::Slice(adds[i - self.files.len()].1[slot]))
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
        out.write_all(&bytes[..4])?;
        out.write_all(&pos.to_be_bytes())?;
        for entry in order {
            let Entry::File(i) = entry else { continue };
            let Some(file) = self.files.get(i) else {
                for slot in [1, 0] {
                    let fork = adds[i - self.files.len()].1[slot];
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
