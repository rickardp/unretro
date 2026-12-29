use super::lzh::{self, EntryKind, LzhEntry, Method};
use crate::edit::attributes::{AttributeEdits, FileAttributes, encode, unsupported};
use crate::edit::{
    ArchiveEditor, MemberData, MemberName, Payload,
    budget::{Budget, limit_error},
    lzh_budget::{MemberSize, ReadBudget},
};
use crate::{EditErrorKind, Error, Result, Timestamp};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Write};

struct Record {
    entry: LzhEntry,
    end: usize,
    replaceable: bool,
    header_crc: Option<usize>,
    sizes_offset: Option<usize>,
    dos_offset: Option<usize>,
    mode_offset: Option<usize>,
    unix_times: Vec<usize>,
    windows_times: Vec<usize>,
}

impl Record {
    fn may_retry(&self) -> bool {
        self.entry.kind == EntryKind::File
            && self.entry.crc16.is_some()
            && matches!(
                self.entry.method,
                Method::Lh4 | Method::Lh5 | Method::Lh6 | Method::Lh7
            )
    }

    fn decode(
        &self,
        bytes: &[u8],
        retained: u64,
        work: &mut lzh::Budget,
        findings: &mut Vec<String>,
    ) -> Result<Vec<u8>> {
        if self.entry.unpacked_len > retained {
            return Err(limit_error("decoded LHA member"));
        }
        lzh::read_entry(bytes, &self.entry, work, findings)
    }

    fn write(&self, bytes: &[u8], payload: &Payload<'_>, out: &mut dyn Write) -> Result<usize> {
        write_record(
            bytes[self.entry.header_offset..self.entry.data_offset].to_vec(),
            payload,
            self.entry.crc16.is_some(),
            self.header_crc,
            self.sizes_offset,
            out,
        )
    }
}

pub(crate) struct LhaEditor {
    records: Vec<Record>,
    budget: Budget,
}

impl LhaEditor {
    pub(crate) fn open_limited(bytes: &[u8], budget: &mut Budget) -> Result<Self> {
        let mut pos = 0;
        let mut records = Vec::new();
        while bytes.get(pos) != Some(&0) {
            let rest = &bytes[pos..];
            let meta = lzh::edit_header(rest, pos)
                .ok_or_else(|| Error::invalid_format("invalid LHA header"))?;
            let entry = meta.entry;
            let end = usize::try_from(entry.packed_len)
                .ok()
                .and_then(|n| entry.data_offset.checked_add(n))
                .filter(|&n| n <= bytes.len())
                .ok_or_else(|| Error::invalid_format("truncated LHA record"))?;
            let original = if rest[20] == 0 {
                &rest[22..22 + usize::from(rest[21])]
            } else {
                &entry.raw_name
            };
            let normalized: Vec<_> = original
                .iter()
                .map(|&c| if c == 0xff { b'/' } else { c })
                .collect();
            let original = normalized.as_slice();
            let path = std::str::from_utf8(original)
                .ok()
                .filter(|_| original.is_ascii())
                .ok_or_else(|| Error::unsupported("non-ASCII LHA pathname"))?
                .replace('\\', "/");
            if path.trim_end_matches('/') != entry.path || original.contains(&0) {
                return Err(Error::unsupported("ambiguous LHA pathname"));
            }
            budget.charge(1, entry.path.len() + entry.raw_name.len(), 0)?;
            let safe_area = if rest[20] == 0 {
                let fields_end =
                    22 + usize::from(rest[21]) + usize::from(entry.crc16.is_some()) * 2;
                let area = &rest[fields_end..entry.data_offset - pos];
                area.is_empty()
                    || (area.len() == 12
                        && area[0] == b'U'
                        && u16::from_le_bytes([area[6], area[7]]) & 0o176000 == 0o100000)
            } else {
                meta.safe
            };
            let replaceable = entry.kind == EntryKind::File
                && entry.method != Method::Unsupported
                && safe_area
                && rest[19] & 0x18 == 0;
            records.push(Record {
                header_crc: meta.header_crc,
                sizes_offset: meta.sizes_offset,
                dos_offset: meta.dos_offset,
                mode_offset: meta.mode_offset,
                unix_times: meta.unix_times,
                windows_times: meta.windows_times,
                entry,
                end,
                replaceable,
            });
            pos = end;
        }
        if pos + 1 != bytes.len() {
            return Err(Error::unsupported("trailing LHA data"));
        }
        Ok(Self {
            records,
            budget: budget.child(),
        })
    }
}

struct Checksum(u16);
impl Write for Checksum {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 = lzh::crc_update(self.0, bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn seal(header: &mut [u8], header_crc: Option<usize>) {
    if header[20] < 2 {
        let base = usize::from(header[0]) + 2;
        header[1] = header[2..base].iter().fold(0u8, |n, b| n.wrapping_add(*b));
    }
    if let Some(at) = header_crc {
        header[at..at + 2].fill(0);
        let crc = lzh::crc_update(0, header);
        header[at..at + 2].copy_from_slice(&crc.to_le_bytes());
    }
}

// Set the time in every place that holds one; the caller seals the header.
fn patch_time(header: &mut [u8], record: &Record, time: Timestamp) -> Result<()> {
    let reported = record.entry.modified.map(|seconds| Timestamp {
        seconds,
        local: record.entry.modified_local,
    });
    if reported == Some(time) {
        return Ok(());
    }
    if record.entry.modified_local {
        header[15..19].copy_from_slice(&encode::dos_long(time)?);
        return Ok(());
    }
    let unix = unix_time(time)?.to_le_bytes();
    if header[20] < 2 {
        let word = |at| u16::from_le_bytes([header[at], header[at + 1]]);
        let offset = Timestamp::from_dos(word(17), word(15))
            .zip(reported)
            .and_then(|(dos, utc)| zone_offset(dos.seconds - utc.seconds));
        let local = dos_or_unset(time.seconds + offset.unwrap_or(0));
        header[15..19].copy_from_slice(&local);
    } else {
        header[15..19].copy_from_slice(&unix);
    }
    for &at in &record.unix_times {
        header[at..at + 4].copy_from_slice(&unix);
    }
    let seconds = time.seconds as u64 + lzh::WINDOWS_EPOCH;
    for &at in &record.windows_times {
        let ticks = u64::from_le_bytes(header[at..at + 8].try_into().unwrap());
        if ticks / 10_000_000 != seconds {
            header[at..at + 8].copy_from_slice(&(seconds * 10_000_000).to_le_bytes());
        }
    }
    Ok(())
}

// The zone that explains a DOS time `difference` seconds ahead of UTC. DOS
// times are even, rounded either way.
fn zone_offset(difference: i64) -> Option<i64> {
    let offset = (difference + 450).div_euclid(900) * 900;
    ((difference - offset).abs() <= 2 && offset.abs() <= 14 * 3600).then_some(offset)
}

// Unlike elsewhere, zero is a time here and not an unset field.
fn unix_time(time: Timestamp) -> Result<u32> {
    if time == Timestamp::utc(0) {
        Ok(0)
    } else {
        encode::unix(time)
    }
}

// For a header that also holds the Unix time, which reaches back to 1970.
fn dos_or_unset(seconds: i64) -> [u8; 4] {
    encode::dos_long(Timestamp::local(seconds)).unwrap_or_default()
}

fn patch(header: &mut [u8], record: &Record, attributes: &FileAttributes) -> Result<()> {
    if let (Some(bits), Some(at)) = (attributes.dos_attributes, record.dos_offset) {
        header[at] = encode::dos_bits(header[at], bits);
    }
    if let (Some(mode), Some(at)) = (attributes.mode, record.mode_offset) {
        let old = u16::from_le_bytes([header[at], header[at + 1]]);
        let mode = encode::typed_permissions(u32::from(old), mode) as u16;
        header[at..at + 2].copy_from_slice(&mode.to_le_bytes());
    }
    if let Some(time) = attributes.modified {
        patch_time(header, record, time)?;
    }
    seal(header, record.header_crc);
    Ok(())
}

/// The level 1 header of a new entry. Most readers know that level, and its
/// extended headers `50` and `54` hold a Unix mode and a UTC time.
fn extended_header(old: &[u8], entry: &LzhEntry, attributes: &FileAttributes) -> Result<Vec<u8>> {
    let (dir, name) = entry
        .path
        .rfind('/')
        .map_or(("", entry.path.as_str()), |at| entry.path.split_at(at + 1));
    let mut extensions: Vec<(u8, Vec<u8>)> = Vec::new();
    // The size byte of the base header leaves room for 230 bytes.
    let base_name = if name.len() > 230 {
        extensions.push((0x01, name.into()));
        ""
    } else {
        name
    };
    if !dir.is_empty() {
        let dir = dir.bytes().map(|b| if b == b'/' { 0xff } else { b });
        extensions.push((0x02, dir.collect()));
    }
    if let Some(mode) = attributes.mode {
        let mode = 0o100_000 | mode as u16;
        extensions.push((0x50, mode.to_le_bytes().into()));
    }
    let mut dos_time = [0; 4];
    if let Some(time) = attributes.modified {
        if time.local {
            dos_time = encode::dos_long(time)?;
        } else {
            dos_time = dos_or_unset(time.seconds);
            extensions.push((0x54, unix_time(time)?.to_le_bytes().into()));
        }
    }
    let size = |extension: Option<&(u8, Vec<u8>)>| {
        let size = extension.map_or(0, |(_, contents)| contents.len() + 3);
        (size as u16).to_le_bytes()
    };
    let mut chain = Vec::new();
    for (i, (kind, contents)) in extensions.iter().enumerate() {
        chain.push(*kind);
        chain.extend_from_slice(contents);
        chain.extend_from_slice(&size(extensions.get(i + 1)));
    }
    let skip = u32::try_from(entry.packed_len + chain.len() as u64)
        .map_err(|_| limit_error("LHA packed size"))?;
    let mut header = old[..22].to_vec();
    header[0] = (25 + base_name.len()) as u8;
    header[7..11].copy_from_slice(&skip.to_le_bytes());
    header[15..19].copy_from_slice(&dos_time);
    header[19] = attributes.dos_attributes.unwrap_or(0x20);
    header[20] = 1;
    header[21] = base_name.len() as u8;
    header.extend_from_slice(base_name.as_bytes());
    header.extend_from_slice(&entry.crc16.unwrap_or(0).to_le_bytes());
    // Only a DOS host's attribute byte is read as such.
    header.push(if attributes.dos_attributes.is_some() {
        b'M'
    } else {
        b'U'
    });
    header.extend_from_slice(&size(extensions.first()));
    header.extend(chain);
    seal(&mut header, None);
    Ok(header)
}

fn write_record(
    mut header: Vec<u8>,
    payload: &Payload<'_>,
    has_crc: bool,
    header_crc: Option<usize>,
    sizes_offset: Option<usize>,
    out: &mut dyn Write,
) -> Result<usize> {
    let size = u32::try_from(payload.len()).map_err(|_| limit_error("LHA member size"))?;
    let method: &[u8; 5] = header[2..7].try_into().unwrap();
    let compressed = if matches!(method, b"-lz4-" | b"-lh0-" | b"-lhd-") {
        None
    } else {
        Some(crate::formats::common::lzh_encode::pack(
            method,
            &payload.bytes()?,
        )?)
    };
    let packed = compressed.as_deref().map(Payload::Slice);
    let packed = packed.as_ref().unwrap_or(payload);
    let level = header[20];
    let base = usize::from(header[0]) + 2;
    let skip = packed
        .len()
        .checked_add(if level == 1 { header.len() - base } else { 0 })
        .and_then(|n| u32::try_from(n).ok())
        .ok_or_else(|| limit_error("LHA packed size"))?;
    header[7..11].copy_from_slice(&skip.to_le_bytes());
    header[11..15].copy_from_slice(&size.to_le_bytes());
    if let Some(at) = sizes_offset {
        header[at..at + 8].copy_from_slice(&(packed.len() as u64).to_le_bytes());
        header[at + 8..at + 16].copy_from_slice(&u64::from(size).to_le_bytes());
    }
    if has_crc {
        let mut crc = Checksum(0);
        payload.write_to(&mut crc)?;
        let offset = if level < 2 {
            22 + usize::from(header[21])
        } else {
            21
        };
        header[offset..offset + 2].copy_from_slice(&crc.0.to_le_bytes());
    }
    seal(&mut header, header_crc);
    out.write_all(&header)?;
    packed.write_to(out)?;
    Ok(packed.len())
}

impl ArchiveEditor for LhaEditor {
    fn members(&self) -> Box<dyn Iterator<Item = MemberName<'_>> + '_> {
        Box::new(self.records.iter().map(|r| MemberName {
            path: &r.entry.path,
            alternate: None,
            directory: r.entry.kind == EntryKind::Directory,
            lossless: true,
        }))
    }
    fn key(&self, path: &str) -> String {
        path.to_ascii_lowercase()
    }
    fn validate_add(&self, path: &str) -> Result<()> {
        if !path.is_ascii() || path.len() > 233 {
            return Err(Error::edit(
                EditErrorKind::InvalidPath,
                path,
                "level 0 LHA needs an ASCII path of at most 233 bytes",
            ));
        }
        Ok(())
    }
    fn validate_add_directory(&self, path: &str) -> Result<()> {
        if path.len() > 232 {
            return Err(Error::edit(
                EditErrorKind::InvalidPath,
                path,
                "level 0 LHA needs a folder path of at most 232 bytes",
            ));
        }
        Ok(())
    }
    fn can_delete_directory(&self, index: usize) -> Result<()> {
        if self.records[index].entry.packed_len != 0 {
            return Err(Error::unsupported("folder record with contents"));
        }
        Ok(())
    }
    fn can_delete(&self, index: usize) -> Result<()> {
        if self.records[index].entry.kind == EntryKind::Directory {
            return Err(Error::edit(
                EditErrorKind::UnsupportedMember,
                &self.records[index].entry.path,
                "expected a file",
            ));
        }
        Ok(())
    }

    fn check_attributes(
        &self,
        bytes: &[u8],
        index: Option<usize>,
        attributes: &FileAttributes,
    ) -> Result<FileAttributes> {
        let rest = FileAttributes {
            modified: None,
            mode: None,
            dos_attributes: None,
            ..*attributes
        };
        let Some(record) = index.map(|i| &self.records[i]) else {
            if let Some(time) = attributes.modified {
                if time.local {
                    encode::dos_long(time)?;
                } else {
                    unix_time(time)?;
                }
            }
            return Ok(rest);
        };
        if attributes.mode.is_some() && record.mode_offset.is_none() {
            return Err(unsupported("LHA entry has no Unix permissions to change"));
        }
        if attributes.dos_attributes.is_some() && record.dos_offset.is_none() {
            return Err(unsupported("LHA entry has no DOS attributes to change"));
        }
        if let Some(time) = attributes.modified {
            let mut header = bytes[record.entry.header_offset..record.entry.data_offset].to_vec();
            patch_time(&mut header, record, time)?;
        }
        Ok(rest)
    }
    fn set_attributes(
        &self,
        archive: Vec<u8>,
        mut edits: AttributeEdits,
        budget: &mut Budget,
    ) -> Result<Vec<u8>> {
        let written = Self::open_limited(&archive, budget)?;
        let mut out = Vec::with_capacity(archive.len());
        for r in &written.records {
            let mut header = archive[r.entry.header_offset..r.entry.data_offset].to_vec();
            if let Some(attributes) = edits.take(&written, &r.entry.path) {
                // Existing entries without a place for these were refused.
                let new = (attributes.mode.is_some() && r.mode_offset.is_none())
                    || (r.entry.modified_local && attributes.modified.is_some_and(|t| !t.local));
                if new {
                    header = extended_header(&header, &r.entry, &attributes)?;
                } else {
                    patch(&mut header, r, &attributes)?;
                }
            }
            out.extend(header);
            out.extend_from_slice(&archive[r.entry.data_offset..r.end]);
        }
        edits.finish()?;
        let end = written.records.last().map_or(0, |r| r.end);
        out.extend_from_slice(&archive[end..]);
        Ok(out)
    }

    fn can_replace(&self, index: usize) -> Result<()> {
        let record = &self.records[index];
        if !record.replaceable {
            return Err(Error::edit(
                EditErrorKind::UnsupportedMember,
                &record.entry.path,
                "special or extended LHA record",
            ));
        }
        Ok(())
    }
    fn member(&self, bytes: &[u8], index: usize, limit: u64) -> Result<MemberData> {
        let r = &self.records[index];
        if matches!(r.entry.method, Method::Lh0 | Method::Lz4) {
            if r.entry.packed_len != r.entry.unpacked_len
                || r.entry.crc16.is_some_and(|crc| {
                    lzh::crc_update(0, &bytes[r.entry.data_offset..r.end]) != crc
                })
            {
                return Err(Error::invalid_format("invalid stored LHA payload"));
            }
            return Ok(MemberData::Range(r.entry.data_offset..r.end));
        }
        Ok(MemberData::Owned(r.decode(
            bytes,
            limit,
            &mut lzh::Budget::new(limit),
            &mut Vec::new(),
        )?))
    }
    fn write(
        &self,
        bytes: &[u8],
        changes: &BTreeMap<usize, Payload<'_>>,
        additions: &[(String, Vec<u8>)],
        deleted: &std::collections::BTreeSet<usize>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let removed: usize = deleted
            .iter()
            .map(|&i| {
                let r = &self.records[i];
                r.end - r.entry.header_offset
            })
            .sum();
        let mut allowance = ReadBudget::plan(
            bytes.len() - 1 - removed,
            super::BUDGET_RATIO,
            self.records
                .iter()
                .enumerate()
                .filter(|(i, _)| !deleted.contains(i))
                .map(|(i, r)| {
                    (
                        i,
                        MemberSize {
                            packed: r.end - r.entry.data_offset,
                            decoded: if r.entry.kind == EntryKind::File
                                && r.entry.method != Method::Unsupported
                            {
                                r.entry.unpacked_len
                            } else {
                                0
                            },
                            name_charge: 0,
                            possible_retry: r.may_retry(),
                            stored: matches!(r.entry.method, Method::Lh0 | Method::Lz4),
                        },
                    )
                }),
            changes,
            additions
                .iter()
                .map(|(name, data)| (24 + name.len() + data.len(), data.len())),
            |index, payload| {
                Ok(crate::formats::common::lzh_encode::pack(
                    &self.records[index].entry.method_id,
                    &payload.bytes()?,
                )?
                .len())
            },
        )?;
        let source_limit =
            crate::limits::OutputBudget::for_input(bytes.len() - 1, super::BUDGET_RATIO)
                .remaining();
        let mut retried = BTreeSet::new();
        let retained = self.budget.remaining_retained();
        let mut probe = lzh::Budget::new(source_limit);
        for (i, r) in self.records.iter().enumerate() {
            if deleted.contains(&i) {
                continue;
            }
            if !allowance.needs_retry_check() {
                break;
            }
            if !changes.contains_key(&i) && r.may_retry() {
                // The native reader reports a finding when a second initial-window pass succeeds.
                let mut findings = Vec::new();
                r.decode(bytes, retained, &mut probe, &mut findings)?;
                allowance.checked_retry(r.entry.unpacked_len, !findings.is_empty());
                if !findings.is_empty() {
                    retried.insert(i);
                }
            }
        }
        let mut work = lzh::Budget::new(source_limit);
        for (i, r) in self.records.iter().enumerate() {
            if deleted.contains(&i) {
                continue;
            }
            let old_packed = r.end - r.entry.data_offset;
            let retry = retried.contains(&i);
            let charge = r
                .entry
                .unpacked_len
                .saturating_mul(if retry { 2 } else { 1 });
            if let Some(change) = changes.get(&i) {
                r.write(bytes, change, out)?;
            } else if r.replaceable && allowance.needs_repack(charge, old_packed) {
                let plain = r.decode(bytes, retained, &mut work, &mut Vec::new())?;
                let packed = r.write(bytes, &Payload::Slice(&plain), out)?;
                allowance.repacked(old_packed, packed);
                if retry {
                    allowance.removed_retry(r.entry.unpacked_len);
                }
            } else {
                out.write_all(&bytes[r.entry.header_offset..r.end])?;
            }
        }
        for (name, data) in additions {
            let mut header = vec![0u8; 24 + name.len()];
            header[0] = (header.len() - 2) as u8;
            // The path of a folder keeps its final separator.
            let folder = name.ends_with('/');
            header[2..7].copy_from_slice(if folder { b"-lhd-" } else { b"-lh0-" });
            header[19] = if folder { 0x10 } else { 0x20 };
            header[21] = name.len() as u8;
            header[22..22 + name.len()].copy_from_slice(name.replace('/', "\\").as_bytes());
            write_record(header, &Payload::Slice(data), true, None, None, out)?;
        }
        allowance.finish()?;
        out.write_all(&[0])?;
        Ok(())
    }
}
