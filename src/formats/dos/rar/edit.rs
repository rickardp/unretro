use super::{
    Layout, OLD_MAGIC, RAR4_MAGIC, RAR5_MAGIC, RarContainer, container4, container5, encode,
};
use crate::edit::attributes::{AttributeEdits, FileAttributes, encode as attribute, unsupported};
use crate::edit::{
    ArchiveEditor, MemberData, MemberName, Payload,
    budget::{Budget, limit_error},
};
use crate::formats::common::crc32::crc32;
use crate::{EditErrorKind, Error, Result};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, Read, Write},
    ops::Range,
};

pub(crate) struct Record {
    pub name: String,
    pub directory: bool,
    pub replaceable: bool,
    pub codec: Option<u8>,
    pub unpacked: u64,
    pub solid: bool,
    pub group: usize,
    pub starts_with_ppmd: bool,
    pub start: usize,
    pub payload: Range<usize>,
    pub crc: Option<u32>,
    // As the reader reports it.
    pub modified: Option<crate::Timestamp>,
    pub five: Option<Five>,
}
pub(crate) struct Five {
    pub compression: u64,
    pub has_crc: bool,
    pub hash_offset: Option<usize>,
    pub attrs: u64,
    pub host: u64,
    pub mtime: Option<u32>,
    pub extra: Range<usize>,
}
pub(crate) struct RarEditor {
    pub prefix: usize,
    pub end: usize,
    pub records: Vec<Record>,
    pub layout: Layout,
    pub decoded: BTreeMap<usize, Box<[u8]>>,
}
pub(crate) fn open(bytes: &[u8], budget: &mut Budget) -> Result<RarEditor> {
    let mut editor = read_headers(bytes, budget)?;
    editor.index_groups(bytes, budget)?;
    Ok(editor)
}

// An editor that knows where the members are but not their data.
fn read_headers(bytes: &[u8], budget: &mut Budget) -> Result<RarEditor> {
    let editor = if bytes.starts_with(&RAR4_MAGIC) {
        container4::edit::open(bytes, budget)?
    } else if bytes.starts_with(&RAR5_MAGIC) {
        container5::edit::open(bytes, budget)?
    } else if bytes.starts_with(&OLD_MAGIC) {
        open_old(bytes, budget)?
    } else {
        return Err(Error::unsupported("self-extracting RAR archive"));
    };
    Ok(editor)
}

fn open_old(bytes: &[u8], budget: &mut Budget) -> Result<RarEditor> {
    let (flags, prefix) = super::old_archive_header(bytes).ok_or_else(bad)?;
    if flags & 5 != 0 {
        return Err(Error::unsupported("multi-volume or locked old RAR archive"));
    }
    let mut records = Vec::new();
    let mut at = prefix;
    while at < bytes.len() {
        let f = super::old_file_header(&bytes[at..]).ok_or_else(bad)?;
        if f.flags & !8 != 0 || !f.name.is_ascii() || f.name.contains(&0) {
            return Err(Error::unsupported(
                "split, encrypted or ambiguous old RAR member",
            ));
        }
        let start = at + f.head_len;
        let end = start
            .checked_add(f.packed_size)
            .filter(|&n| n <= bytes.len())
            .ok_or_else(bad)?;
        if f.method == 0 && f.packed_size as u64 != u64::from(f.unpacked_size) {
            return Err(bad());
        }
        budget.charge(1, f.name.len(), 0)?;
        let directory = f.attributes & 0x10 != 0;
        records.push(Record {
            name: super::old_name(f.name),
            directory,
            replaceable: f.attributes & 0x18 == 0 && f.version == 2 && f.method <= 5,
            codec: (f.method != 0).then_some(13),
            unpacked: u64::from(f.unpacked_size),
            solid: flags & super::OLD_ARCHIVE_SOLID != 0,
            group: 0,
            starts_with_ppmd: false,
            start: at,
            payload: start..end,
            crc: Some(u32::from(f.checksum)),
            modified: None,
            five: None,
        });
        at = end;
    }
    Ok(RarEditor {
        prefix,
        end: at,
        records,
        layout: Layout::Old,
        decoded: BTreeMap::new(),
    })
}

// The system that defines a member's attribute field.
#[derive(PartialEq, Eq)]
enum Host {
    Dos,
    Unix,
    Other,
}

fn host(classic: &[u8]) -> Host {
    match classic[15] {
        0..=super::RAR4_HOST_WINDOWS => Host::Dos,
        super::RAR4_HOST_UNIX => Host::Unix,
        _ => Host::Other,
    }
}

impl RarEditor {
    fn host(&self, bytes: &[u8], record: &Record) -> Host {
        match (self.layout, &record.five) {
            (Layout::Old, _) => Host::Dos,
            (_, Some(five)) => match five.host {
                0 => Host::Dos,
                1 => Host::Unix,
                _ => Host::Other,
            },
            _ => host(&bytes[record.start..]),
        }
    }

    // Preserve the original decoder state for every compressed sibling in a solid group.
    fn index_groups(&mut self, bytes: &[u8], budget: &mut Budget) -> Result<()> {
        let mut group = None;
        let mut members = BTreeMap::<usize, Vec<usize>>::new();
        for (i, rec) in self.records.iter_mut().enumerate() {
            if rec.directory {
                // RAR 1.5 gives directories a compressed method; they carry no coded data.
                rec.codec = None;
                continue;
            }
            if rec.codec.is_none() {
                if self.layout == Layout::Rar5 && !rec.solid {
                    group = None;
                }
                continue;
            }
            if !rec.solid {
                group = None;
            }
            if group.is_none() && rec.solid && !matches!(rec.codec, Some(13 | 15)) {
                rec.replaceable = false;
            }
            rec.group = *group.get_or_insert(i);
            members.entry(rec.group).or_default().push(i);
        }
        for indices in members.values().filter(|indices| indices.len() > 1) {
            for &i in indices {
                budget.charge(0, 0, self.records[i].unpacked)?;
            }
            for (i, entry) in indices.iter().copied().zip(self.decode(bytes, indices)?) {
                self.records[i].starts_with_ppmd = entry.starts_with_ppmd;
                self.decoded.insert(i, entry.data.into_boxed_slice());
            }
        }
        Ok(())
    }

    fn decode(&self, bytes: &[u8], indices: &[usize]) -> Result<Vec<super::RarEntry>> {
        let mut archive = bytes[..self.prefix].to_vec();
        for &i in indices {
            let rec = &self.records[i];
            archive.extend_from_slice(&bytes[rec.start..rec.payload.end]);
        }
        archive.extend_from_slice(&bytes[self.end..]);
        let native = RarContainer::from_bytes(&archive, String::new(), 0)?;
        if let Some(reason) = native.skipped {
            return Err(Error::invalid_format(reason));
        }
        if native.entries.len() != indices.len() {
            return Err(bad());
        }
        let mut entries: Vec<_> = native.entries.into_iter().map(Some).collect();
        indices
            .iter()
            .map(|&i| {
                let rec = &self.records[i];
                let index = native.path_index.find(&rec.name).ok_or_else(bad)?;
                let entry = entries[index].take().ok_or_else(bad)?;
                if entry.path != rec.name || entry.data.len() as u64 != rec.unpacked {
                    return Err(bad());
                }
                Ok(entry)
            })
            .collect()
    }
}
pub(crate) fn bad() -> Error {
    Error::invalid_format("invalid RAR record lengths or checksum")
}

pub(crate) fn put_vint(dst: &mut Vec<u8>, mut v: u64) {
    while v >= 128 {
        dst.push((v as u8 & 0x7f) | 0x80);
        v >>= 7;
    }
    dst.push(v as u8);
}

fn old_header(name: &str, attributes: u8) -> Vec<u8> {
    let n = name.replace('/', "\\");
    let mut h = vec![0; 21 + n.len()];
    let size = h.len() as u16;
    h[10..12].copy_from_slice(&size.to_le_bytes());
    h[16] = attributes;
    h[18] = 2;
    h[19] = n.len() as u8;
    h[21..].copy_from_slice(n.as_bytes());
    h
}

fn classic_header(name: &str, attributes: u8) -> Vec<u8> {
    let name = name.replace('/', "\\");
    let mut h = vec![0; 32 + name.len()];
    h[2] = 0x74;
    h[3..5].copy_from_slice(&0x8000u16.to_le_bytes());
    let len = h.len() as u16;
    h[5..7].copy_from_slice(&len.to_le_bytes());
    h[15] = 2;
    h[24] = 20;
    h[25] = 0x30;
    h[26..28].copy_from_slice(&(name.len() as u16).to_le_bytes());
    h[28] = attributes;
    h[32..].copy_from_slice(name.as_bytes());
    h
}

impl Layout {
    fn write_folder(self, name: &str, out: &mut dyn Write) -> Result<()> {
        let mut header = match self {
            Self::Old => old_header(name, 0x10),
            Self::Rar4 => classic_header(name, 0x10),
            Self::Rar5 => {
                // Type 2 with an empty data area, which some readers insist on;
                // directory flag; size, attributes, compression and host.
                let mut head = vec![2, 2, 0, 1, 0, 0x10, 0, 0];
                put_vint(&mut head, name.len() as u64);
                head.extend_from_slice(name.as_bytes());
                return write_five_header(&head, 0, out);
            }
        };
        if self == Self::Rar4 {
            header[3] |= 0xe0;
            let crc = crc32(&header[2..]) as u16;
            header[..2].copy_from_slice(&crc.to_le_bytes());
        }
        out.write_all(&header)?;
        Ok(())
    }
}

fn write_old(
    bytes: &[u8],
    name: &str,
    record: Option<&Record>,
    payload: &Payload<'_>,
    packed: &Payload<'_>,
    out: &mut dyn Write,
) -> Result<()> {
    let mut h = if let Some(r) = record {
        bytes[r.start..r.payload.start].to_vec()
    } else {
        old_header(name, 0x20)
    };
    let size = |n| u32::try_from(n).map_err(|_| limit_error("old RAR member size"));
    h[..4].copy_from_slice(&size(packed.len())?.to_le_bytes());
    h[4..8].copy_from_slice(&size(payload.len())?.to_le_bytes());
    h[8..10].copy_from_slice(&super::sum16(&payload.bytes()?).to_le_bytes());
    out.write_all(&h)?;
    packed.write_to(out)?;
    Ok(())
}

fn write_classic(
    bytes: &[u8],
    name: &str,
    record: Option<&Record>,
    payload: &Payload<'_>,
    packed: &Payload<'_>,
    reset_solid: bool,
    out: &mut dyn Write,
) -> Result<()> {
    let mut header = if let Some(r) = record {
        bytes[r.start..r.payload.start].to_vec()
    } else {
        classic_header(name, 0x20)
    };
    let size = u32::try_from(payload.len())
        .map_err(|_| limit_error("classic RAR member size"))?
        .to_le_bytes();
    let packed_size =
        u32::try_from(packed.len()).map_err(|_| limit_error("classic RAR packed size"))?;
    if reset_solid {
        header[3] &= !0x10;
    }
    header[7..11].copy_from_slice(&packed_size.to_le_bytes());
    header[11..15].copy_from_slice(&size);
    header[16..20].copy_from_slice(&payload.crc32()?.to_le_bytes());
    let crc = crc32(&header[2..]) as u16;
    header[..2].copy_from_slice(&crc.to_le_bytes());
    out.write_all(&header)?;
    packed.write_to(out)?;
    Ok(())
}
// `container4::edit::open` has checked the lengths.
fn set_classic_time(header: &mut [u8], time: crate::Timestamp) -> Result<()> {
    header[20..24].copy_from_slice(&attribute::dos_long(time)?);
    let extended = 32 + usize::from(u16::from_le_bytes([header[26], header[27]]));
    if header[4] & 0x10 != 0 {
        // The first group refines the time: bit 2 adds a second, the low bits
        // count the bytes of a fraction.
        let mut group = header[extended + 1] >> 4;
        if group & 8 != 0 {
            group = (group & !4) | ((time.seconds & 1) as u8 * 4);
            header[extended + 1] = (header[extended + 1] & 0x0f) | (group << 4);
            header[extended + 2..][..usize::from(group & 3)].fill(0);
        }
    }
    Ok(())
}
fn write_five(
    bytes: &[u8],
    name: &str,
    meta: Option<&Five>,
    payload: &Payload<'_>,
    packed: &Payload<'_>,
    reset_solid: bool,
    out: &mut dyn Write,
) -> Result<()> {
    let meta = meta.unwrap_or(&Five {
        compression: 0,
        has_crc: true,
        hash_offset: None,
        attrs: 0x20,
        host: 0,
        mtime: None,
        extra: 0..0,
    });
    let mut extra = bytes[meta.extra.clone()].to_vec();
    if let Some(at) = meta.hash_offset {
        extra[at..at + 32].copy_from_slice(&container5::blake2sp(&payload.bytes()?));
    }
    let mut head = Vec::new();
    put_vint(&mut head, 2);
    put_vint(&mut head, 2 + u64::from(!extra.is_empty()));
    if !extra.is_empty() {
        put_vint(&mut head, extra.len() as u64);
    }
    put_vint(&mut head, packed.len() as u64);
    put_vint(
        &mut head,
        4 * u64::from(meta.has_crc) + 2 * u64::from(meta.mtime.is_some()),
    );
    put_vint(&mut head, payload.len() as u64);
    put_vint(&mut head, meta.attrs);
    if let Some(t) = meta.mtime {
        head.extend_from_slice(&t.to_le_bytes());
    }
    if meta.has_crc {
        head.extend_from_slice(&payload.crc32()?.to_le_bytes());
    }
    put_vint(
        &mut head,
        if reset_solid {
            meta.compression & !0x40
        } else {
            meta.compression
        },
    );
    put_vint(&mut head, meta.host);
    put_vint(&mut head, name.len() as u64);
    head.extend_from_slice(name.as_bytes());
    head.extend_from_slice(&extra);
    write_five_header(&head, 0, out)?;
    packed.write_to(out)?;
    Ok(())
}

pub(crate) fn put_vint_width(dst: &mut Vec<u8>, value: u64, width: usize) {
    let start = dst.len();
    put_vint(dst, value);
    while dst.len() - start < width {
        *dst.last_mut().unwrap() |= 0x80;
        dst.push(0);
    }
}

pub(crate) fn write_five_header(head: &[u8], size_width: usize, out: &mut dyn Write) -> Result<()> {
    if head.len() > 0x1fffff {
        return Err(limit_error("RAR5 header"));
    }
    let mut len = Vec::with_capacity(3);
    put_vint_width(&mut len, head.len() as u64, size_width);
    let mut crc = container4::Crc32::new();
    crc.update(&len);
    crc.update(head);
    out.write_all(&crc.finish().to_le_bytes())?;
    out.write_all(&len)?;
    out.write_all(head)?;
    Ok(())
}

// Delay at most ceil(MAX_DECOMPRESSED_SIZE / 1000) bytes. Once the archive
// reaches the minimum length, forward its bytes directly to the commit writer.
struct ArchiveOutput<'a> {
    dest: &'a mut dyn Write,
    pending: Vec<u8>,
    minimum: usize,
}

impl Write for ArchiveOutput<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if self.pending.len().saturating_add(data.len()) < self.minimum {
            self.pending.extend_from_slice(data);
        } else {
            if !self.pending.is_empty() {
                self.dest.write_all(&self.pending)?;
                self.pending.clear();
            }
            self.minimum = 0;
            self.dest.write_all(data)?;
        }
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.dest.flush()
    }
}

impl Record {
    fn write_padded(
        &self,
        bytes: &[u8],
        layout: Layout,
        padding: usize,
        out: &mut dyn Write,
    ) -> Result<()> {
        let packed = self.payload.len() + padding;
        match layout {
            Layout::Rar5 => container5::edit::write_padded_header(
                &bytes[self.start..self.payload.start],
                packed,
                out,
            )?,
            Layout::Old | Layout::Rar4 => {
                let size = u32::try_from(packed)
                    .map_err(|_| limit_error("classic RAR packed size"))?
                    .to_le_bytes();
                let mut header = bytes[self.start..self.payload.start].to_vec();
                if layout == Layout::Old {
                    header[..4].copy_from_slice(&size);
                } else {
                    header[7..11].copy_from_slice(&size);
                    let crc = crc32(&header[2..]) as u16;
                    header[..2].copy_from_slice(&crc.to_le_bytes());
                }
                out.write_all(&header)?;
            }
        }
        out.write_all(&bytes[self.payload.clone()])?;
        io::copy(&mut io::repeat(0).take(padding as u64), out)?;
        Ok(())
    }
}

impl ArchiveEditor for RarEditor {
    fn members(&self) -> Box<dyn Iterator<Item = MemberName<'_>> + '_> {
        Box::new(self.records.iter().map(|r| MemberName {
            path: &r.name,
            alternate: None,
            directory: r.directory,
            lossless: true,
        }))
    }
    fn key(&self, path: &str) -> String {
        path.to_ascii_lowercase()
    }
    fn validate_add(&self, path: &str) -> Result<()> {
        if (self.layout == Layout::Old && path.len() > 255)
            || !path.is_ascii()
            || path.len() > u16::MAX as usize - 32
        {
            return Err(Error::edit(
                EditErrorKind::InvalidPath,
                path,
                "RAR additions require an ASCII path within the header size limit",
            ));
        }
        Ok(())
    }
    fn validate_add_directory(&self, _: &str) -> Result<()> {
        Ok(())
    }
    fn can_delete_directory(&self, index: usize) -> Result<()> {
        if !self.records[index].payload.is_empty() {
            return Err(Error::unsupported("folder record with contents"));
        }
        Ok(())
    }
    fn can_delete(&self, index: usize) -> Result<()> {
        self.can_replace(index)
    }

    fn check_attributes(
        &self,
        bytes: &[u8],
        index: Option<usize>,
        attributes: &FileAttributes,
    ) -> Result<FileAttributes> {
        if let Some(i) = index {
            let host = self.host(bytes, &self.records[i]);
            if attributes.mode.is_some() && host != Host::Unix {
                return Err(unsupported("RAR entry was not made on a Unix host"));
            }
            if attributes.dos_attributes.is_some() && host != Host::Dos {
                return Err(unsupported(
                    "RAR entry was not made on a DOS or Windows host",
                ));
            }
        }
        let mut attributes = attributes.clone();
        if let Some(i) = index {
            // Writing back an unchanged time keeps its fraction.
            attributes.modified = attributes
                .modified
                .filter(|_| self.records[i].modified != attributes.modified);
        }
        let attributes = &attributes;
        let rest = match self.layout {
            // The reader does not report the time these have.
            Layout::Old => FileAttributes {
                dos_attributes: None,
                ..*attributes
            },
            Layout::Rar4 => attribute::check_modified(attributes, attribute::dos_long)?,
            Layout::Rar5 => attribute::check_modified(attributes, attribute::unix)?,
        };
        Ok(match self.layout {
            Layout::Old => rest,
            _ => FileAttributes {
                mode: None,
                dos_attributes: None,
                ..rest
            },
        })
    }
    fn set_attributes(
        &self,
        archive: Vec<u8>,
        mut edits: AttributeEdits,
        budget: &mut Budget,
    ) -> Result<Vec<u8>> {
        let written = read_headers(&archive, budget)?;
        let mut out = Vec::with_capacity(archive.len());
        out.extend_from_slice(&archive[..written.prefix]);
        for r in &written.records {
            let header = &archive[r.start..r.payload.start];
            let edit = edits.take(&written, &r.name).map(|a| FileAttributes {
                modified: a.modified.filter(|_| a.modified != r.modified),
                ..a
            });
            match (edit, self.layout) {
                (None, _) => out.extend_from_slice(header),
                (Some(a), Layout::Rar5) => out.extend(container5::edit::with_attributes(
                    header,
                    a.modified.map(attribute::unix).transpose()?,
                    |host, old| match (a.mode, a.dos_attributes) {
                        // A new entry is so far marked as made on Windows.
                        (Some(mode), _) if host == 0 => (1, u64::from(0o100_000 | mode)),
                        (Some(mode), _) => {
                            let mode = attribute::typed_permissions(old as u32, mode);
                            (host, (old & !0xffff_ffff) | u64::from(mode))
                        }
                        (None, Some(bits)) => {
                            let low = attribute::dos_bits(old as u8, bits);
                            (host, (old & !0xff) | u64::from(low))
                        }
                        (None, None) => (host, old),
                    },
                )?),
                (Some(a), Layout::Old) => {
                    let at = out.len() + 16;
                    out.extend_from_slice(header);
                    if let Some(bits) = a.dos_attributes {
                        out[at] = attribute::dos_bits(out[at], bits);
                    }
                }
                (Some(a), Layout::Rar4) => {
                    let mut header = header.to_vec();
                    if let Some(bits) = a.dos_attributes {
                        header[28] = attribute::dos_bits(header[28], bits);
                    }
                    if let Some(mode) = a.mode {
                        if self::host(&header) == Host::Dos {
                            header[15] = super::RAR4_HOST_UNIX;
                            header[28..32].copy_from_slice(&0o100_000u32.to_le_bytes());
                        }
                        let old = u32::from_le_bytes(header[28..32].try_into().unwrap());
                        let mode = attribute::typed_permissions(old, mode);
                        header[28..32].copy_from_slice(&mode.to_le_bytes());
                    }
                    if let Some(time) = a.modified {
                        set_classic_time(&mut header, time)?;
                    }
                    let crc = crc32(&header[2..]) as u16;
                    header[..2].copy_from_slice(&crc.to_le_bytes());
                    out.extend(header);
                }
            }
            out.extend_from_slice(&archive[r.payload.clone()]);
        }
        edits.finish()?;
        out.extend_from_slice(&archive[written.end..]);
        Ok(out)
    }

    fn can_replace(&self, index: usize) -> Result<()> {
        let r = &self.records[index];
        if !r.replaceable {
            return Err(Error::edit(
                EditErrorKind::UnsupportedMember,
                &r.name,
                "RAR replacement requires a regular member with supported compression",
            ));
        }
        Ok(())
    }
    fn member(&self, bytes: &[u8], i: usize, remaining: u64) -> Result<MemberData> {
        self.can_replace(i)?;
        let r = &self.records[i];
        if r.codec.is_some() {
            if r.unpacked > remaining {
                return Err(limit_error("decoded RAR member"));
            }
            let data = match self.decoded.get(&i) {
                Some(data) => data.to_vec(),
                None => self.decode(bytes, &[i])?.pop().ok_or_else(bad)?.data,
            };
            return Ok(MemberData::Owned(data));
        }
        let data = &bytes[r.payload.clone()];
        if let Some(crc) = r.crc {
            let actual = if self.layout == Layout::Old {
                u32::from(super::sum16(data))
            } else {
                crc32(data)
            };
            if crc != actual {
                return Err(bad());
            }
        }
        let hash = r.five.as_ref().and_then(|meta| {
            let start = meta.extra.start + meta.hash_offset?;
            Some(&bytes[start..start + 32])
        });
        if hash.is_some_and(|expected| container5::blake2sp(data) != expected) {
            return Err(bad());
        }
        Ok(MemberData::Range(r.payload.clone()))
    }

    fn write(
        &self,
        bytes: &[u8],
        changes: &BTreeMap<usize, Payload<'_>>,
        adds: &[(String, Vec<u8>)],
        deleted: &std::collections::BTreeSet<usize>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let dirty_groups: BTreeSet<_> = changes
            .keys()
            .chain(deleted.iter())
            .filter_map(|&i| {
                let r = &self.records[i];
                r.codec.map(|_| r.group)
            })
            .collect();
        let total = self
            .records
            .iter()
            .enumerate()
            .filter(|(i, r)| !r.directory && !deleted.contains(i))
            .map(|(i, r)| changes.get(&i).map_or(r.unpacked, |p| p.len() as u64))
            .chain(adds.iter().map(|(_, data)| data.len() as u64))
            .fold(0u64, u64::saturating_add)
            .min(crate::MAX_DECOMPRESSED_SIZE);
        let ratio = super::MAX_COMPRESSION_RATIO;
        let candidate = self.records.iter().enumerate().position(|(i, r)| {
            r.replaceable
                && !deleted.contains(&i)
                && r.codec.is_some()
                && !changes.contains_key(&i)
                && !dirty_groups.contains(&r.group)
                && r.unpacked.div_ceil(ratio) > r.payload.len() as u64
        });
        let minimum = if total > crate::limits::BUDGET_FLOOR && candidate.is_some() {
            total.div_ceil(ratio) as usize
        } else {
            0
        };
        let mut output = ArchiveOutput {
            dest: out,
            pending: Vec::new(),
            minimum,
        };
        let out = &mut output;
        let mut pad_at = 0;
        let mut legacy = None;
        let mut active_group = None;
        out.write_all(&bytes[..self.prefix])?;
        for (i, r) in self.records.iter().enumerate() {
            if deleted.contains(&i) {
                continue;
            }
            let first = r.codec.is_some() && active_group != Some(r.group);
            if r.codec.is_some() {
                active_group = Some(r.group);
            }
            let reset_solid = first && i != r.group;
            let data = if let Some(p) = changes.get(&i) {
                p.clone()
            } else if r.codec.is_some() && dirty_groups.contains(&r.group) {
                self.can_replace(i)?;
                Payload::Slice(self.decoded.get(&i).ok_or_else(bad)?)
            } else {
                if candidate == Some(i) {
                    pad_at = out.pending.len();
                }
                out.write_all(&bytes[r.start..r.payload.end])?;
                continue;
            };
            let mut encoded;
            let packed = if let Some(version) = r.codec {
                let plain = data.bytes()?;
                encoded = match (self.layout, version) {
                    (Layout::Rar5, _) => encode::pack(version, true, &plain)?,
                    (_, 13 | 15) => {
                        if first {
                            legacy = Some(encode::LegacyEncoder::new());
                        }
                        legacy.as_mut().ok_or_else(bad)?.pack(&plain)
                    }
                    (_, 20 | 26) if !first => encode::pack20_continuation(&plain),
                    (_, 29 | 36) if r.starts_with_ppmd => encode::pack_ppmd(&plain),
                    _ => encode::pack(version, false, &plain)?,
                };
                // The old codecs stop at the unpacked size (rar15.md §10, rar20.md §3).
                // RAR29 and RAR5 stop at the end marker (rar29-lz.md §3, rar5-compression.md §11.1).
                let minimum = plain.len().div_ceil(ratio as usize);
                if encoded.len() < minimum {
                    encoded.resize(minimum, 0);
                }
                Payload::Slice(&encoded)
            } else {
                data.clone()
            };
            match self.layout {
                Layout::Old => write_old(bytes, &r.name, Some(r), &data, &packed, out)?,
                Layout::Rar4 => {
                    write_classic(bytes, &r.name, Some(r), &data, &packed, reset_solid, out)?
                }
                Layout::Rar5 => write_five(
                    bytes,
                    &r.name,
                    r.five.as_ref(),
                    &data,
                    &packed,
                    reset_solid,
                    out,
                )?,
            }
        }
        for (name, data) in adds {
            if let Some(folder) = name.strip_suffix('/') {
                self.layout.write_folder(folder, out)?;
                continue;
            }
            let p = Payload::Slice(data);
            match self.layout {
                Layout::Old => write_old(bytes, name, None, &p, &p, out)?,
                Layout::Rar4 => write_classic(bytes, name, None, &p, &p, false, out)?,
                Layout::Rar5 => write_five(bytes, name, None, &p, &p, false, out)?,
            }
        }
        out.write_all(&bytes[self.end..])?;
        if out.minimum > 0 {
            let rec = &self.records[candidate.ok_or_else(bad)?];
            let padding = out.minimum - out.pending.len();
            out.dest.write_all(&out.pending[..pad_at])?;
            rec.write_padded(bytes, self.layout, padding, out.dest)?;
            let after = pad_at + (rec.payload.end - rec.start);
            out.dest.write_all(&out.pending[after..])?;
        }
        Ok(())
    }
}
