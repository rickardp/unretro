use super::lzh::{self, EntryKind, LzhEntry, Method};
use crate::edit::{
    ArchiveEditor, MemberData, MemberName, Payload,
    budget::{Budget, limit_error},
    lzh_budget::{MemberSize, ReadBudget},
};
use crate::{EditErrorKind, Error, Result};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Write};

struct Record {
    entry: LzhEntry,
    end: usize,
    replaceable: bool,
    header_crc: Option<usize>,
    sizes_offset: Option<usize>,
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
    let compressed = if matches!(method, b"-lz4-" | b"-lh0-") {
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
    if level < 2 {
        header[1] = header[2..base].iter().fold(0u8, |n, b| n.wrapping_add(*b));
    }
    if let Some(at) = header_crc {
        header[at..at + 2].fill(0);
        let crc = lzh::crc_update(0, &header);
        header[at..at + 2].copy_from_slice(&crc.to_le_bytes());
    }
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
            header[2..7].copy_from_slice(b"-lh0-");
            header[19] = 0x20;
            header[21] = name.len() as u8;
            header[22..22 + name.len()].copy_from_slice(name.replace('/', "\\").as_bytes());
            write_record(header, &Payload::Slice(data), true, None, None, out)?;
        }
        allowance.finish()?;
        out.write_all(&[0])?;
        Ok(())
    }
}
