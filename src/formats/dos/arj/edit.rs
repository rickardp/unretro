use super::{
    FLAG_EXTFILE, FLAG_PATHSYM, FLAG_VOLUME, HEADER_ID, HOST_MSDOS, HOST_NEXT, HOST_OS2, HOST_UNIX,
    Header, MAX_BASIC_HEADER, MIN_FIRST_HEADER, Next, TYPE_BINARY, TYPE_DIRECTORY, TYPE_TEXT,
    crc32, entry_path, is_arj_self_extractor, is_dos_host, le16, main_header, read_header, unpack,
};
use crate::edit::attributes::{AttributeEdits, FileAttributes, encode, unsupported};
use crate::edit::{
    ArchiveEditor, MemberData, MemberName, Payload,
    budget::{Budget, limit_error},
    lzh_budget::{MemberSize, ReadBudget},
};
use crate::{EditErrorKind, Error, Result};
use std::{collections::BTreeMap, io::Write, ops::Range};

struct Record {
    name: String,
    directory: bool,
    readable: bool,
    replaceable: bool,
    start: usize,
    body_len: usize,
    payload: Range<usize>,
    unpacked: u32,
    method: u8,
    crc: u32,
}
pub(crate) struct ArjEditor {
    main_end: usize,
    records: Vec<Record>,
    budget: Budget,
}

fn basic_only(header: &Header<'_>, start: usize, body_len: usize) -> bool {
    header.end - start == body_len + 10
}
fn supported_archive(bytes: &[u8], main: &Header<'_>) -> bool {
    let fixed = main.fixed;
    basic_only(main, 0, usize::from(le16(bytes, 2)))
        && matches!(fixed.len(), 30 | 34)
        && main.flags() & !FLAG_PATHSYM == 0
        && fixed[2] <= 3
        && fixed[16..28].iter().all(|&n| n == 0)
        && fixed[28..].iter().all(|&n| n == 0)
}

impl ArjEditor {
    pub(crate) fn open_limited(bytes: &[u8], budget: &mut Budget) -> Result<Self> {
        if is_arj_self_extractor(bytes) {
            return Err(Error::unsupported("self-extracting ARJ archive"));
        }
        let main = main_header(bytes, 0)
            .ok_or_else(|| Error::invalid_format("invalid ARJ main header"))?;
        if !supported_archive(bytes, &main) {
            return Err(Error::unsupported(
                "extended, multi-volume or secured ARJ archive",
            ));
        }
        let mut pos = main.end;
        let mut records = Vec::new();
        loop {
            let h = match read_header(bytes, pos) {
                Next::End => break,
                Next::Header(h) => h,
                Next::Corrupt(reason) => {
                    return Err(Error::invalid_format(format!("ARJ header {reason}")));
                }
            };
            if h.flags() & (FLAG_VOLUME | FLAG_EXTFILE) != 0
                || !matches!(h.file_type(), TYPE_BINARY | TYPE_TEXT | TYPE_DIRECTORY)
                || h.fixed[28..30] != [0, 0]
            {
                return Err(Error::unsupported("split or special ARJ records"));
            }
            let start = pos;
            let body_len = usize::from(le16(bytes, pos + 2));
            let end = h
                .end
                .checked_add(h.compressed_size() as usize)
                .filter(|&n| n <= bytes.len())
                .ok_or_else(|| Error::invalid_format("truncated ARJ payload"))?;
            if !h.name.is_ascii()
                || h.name.is_empty()
                || (h.flags() & FLAG_PATHSYM != 0 && h.name.contains(&b'\\'))
            {
                return Err(Error::unsupported("ambiguous ARJ path"));
            }
            budget.charge(1, h.name.len(), 0)?;
            let mode = h.access_mode();
            let regular = match h.host_os() {
                HOST_MSDOS | HOST_OS2 => mode & 0x18 == 0,
                HOST_UNIX | HOST_NEXT => (mode & 0o6000) == 0 && matches!(mode >> 12, 0 | 1 | 8),
                _ => false,
            };
            let replaceable = h.file_type() == TYPE_BINARY
                && h.flags() & !FLAG_PATHSYM == 0
                && h.method() <= 4
                && h.fixed[2] <= 3
                && basic_only(&h, start, body_len)
                && matches!(h.fixed.len(), 30 | 46)
                && h.fixed.get(30..34).is_none_or(|offset| offset == [0; 4])
                && h.fixed.get(42..46).is_none_or(|extra| extra == [0; 4])
                && regular;
            records.push(Record {
                name: entry_path(&h),
                directory: h.file_type() == TYPE_DIRECTORY,
                readable: h.file_type() != TYPE_DIRECTORY && h.flags() & super::FLAG_GARBLED == 0,
                replaceable,
                start,
                body_len,
                payload: h.end..end,
                unpacked: h.original_size(),
                method: h.method(),
                crc: h.file_crc(),
            });
            pos = end;
        }
        if bytes.len() - pos != 4 {
            return Err(Error::unsupported("trailing ARJ data"));
        }
        Ok(Self {
            main_end: main.end,
            budget: budget.child(),
            records,
        })
    }
}

fn is_unix_host(host: u8) -> bool {
    matches!(host, HOST_UNIX | HOST_NEXT)
}
// Whether only the header of a Unix host can hold these.
fn needs_unix(attributes: &FileAttributes) -> bool {
    attributes.mode.is_some() || attributes.modified.is_some_and(|time| !time.local)
}
fn encode_time(time: crate::Timestamp, unix: bool) -> Result<[u8; 4]> {
    if unix {
        encode::unix(time).map(u32::to_le_bytes)
    } else {
        encode::dos_long(time)
    }
}

fn write_record(mut body: Vec<u8>, payload: &Payload<'_>, out: &mut dyn Write) -> Result<usize> {
    let size = u32::try_from(payload.len())
        .map_err(|_| limit_error("ARJ member size"))?
        .to_le_bytes();
    let compressed = if body[5] == 0 {
        None
    } else {
        let method = [b'-', b'a', b'r', b'0' + body[5], b'-'];
        Some(crate::formats::common::lzh_encode::pack(
            &method,
            &payload.bytes()?,
        )?)
    };
    let packed = compressed.as_deref().map(Payload::Slice);
    let packed = packed.as_ref().unwrap_or(payload);
    body[12..16].copy_from_slice(
        &u32::try_from(packed.len())
            .map_err(|_| limit_error("ARJ packed size"))?
            .to_le_bytes(),
    );
    body[16..20].copy_from_slice(&size);
    body[20..24].copy_from_slice(&payload.crc32()?.to_le_bytes());
    out.write_all(&HEADER_ID)?;
    out.write_all(&(body.len() as u16).to_le_bytes())?;
    out.write_all(&body)?;
    out.write_all(&crc32(&body).to_le_bytes())?;
    out.write_all(&[0; 2])?;
    packed.write_to(out)?;
    Ok(packed.len())
}

impl ArchiveEditor for ArjEditor {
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
        if !path.is_ascii() || path.len() > MAX_BASIC_HEADER - MIN_FIRST_HEADER - 2 {
            return Err(Error::edit(
                EditErrorKind::InvalidPath,
                path,
                "ARJ pathname exceeds ASCII header limits",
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
        if self.records[index].directory {
            return Err(Error::edit(
                EditErrorKind::UnsupportedMember,
                &self.records[index].name,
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
        let host = match index {
            Some(i) => bytes[self.records[i].start + 7],
            None if needs_unix(attributes) => HOST_UNIX,
            None => HOST_MSDOS,
        };
        let unix = is_unix_host(host);
        if attributes.mode.is_some() && !unix {
            return Err(unsupported("ARJ entry was not made on a Unix host"));
        }
        if attributes.dos_attributes.is_some() && !is_dos_host(host) {
            return Err(unsupported(
                "an ARJ entry with Unix permissions or a UTC time has no DOS attributes",
            ));
        }
        let rest = encode::check_modified(attributes, |time| encode_time(time, unix))?;
        Ok(FileAttributes {
            mode: None,
            dos_attributes: None,
            ..rest
        })
    }
    fn set_attributes(
        &self,
        mut archive: Vec<u8>,
        mut edits: AttributeEdits,
        budget: &mut Budget,
    ) -> Result<Vec<u8>> {
        let written = Self::open_limited(&archive, budget)?;
        for r in &written.records {
            let Some(attributes) = edits.take(&written, &r.name) else {
                continue;
            };
            let start = r.start + 4;
            let body = &mut archive[start..start + r.body_len];
            // A new entry is so far marked as made on DOS.
            if needs_unix(&attributes) && !is_unix_host(body[3]) {
                body[3] = HOST_UNIX;
                // ARJ marks a regular file with 0x1000.
                body[26..28].copy_from_slice(&0o010_644u16.to_le_bytes());
            }
            if let Some(time) = attributes.modified {
                let time = encode_time(time, is_unix_host(body[3]))?;
                body[8..12].copy_from_slice(&time);
            }
            if let Some(mode) = attributes.mode {
                let mode = encode::permissions(u32::from(le16(body, 26)), mode) as u16;
                body[26..28].copy_from_slice(&mode.to_le_bytes());
            }
            if let Some(bits) = attributes.dos_attributes {
                body[26] = encode::dos_bits(body[26], bits);
            }
            let crc = crc32(body).to_le_bytes();
            archive[start + r.body_len..][..4].copy_from_slice(&crc);
        }
        edits.finish()?;
        Ok(archive)
    }

    fn can_replace(&self, index: usize) -> Result<()> {
        let r = &self.records[index];
        if !r.replaceable {
            return Err(Error::edit(
                EditErrorKind::UnsupportedMember,
                &r.name,
                "special or extended ARJ record",
            ));
        }
        Ok(())
    }
    fn member(&self, bytes: &[u8], index: usize, limit: u64) -> Result<MemberData> {
        let r = &self.records[index];
        if !r.readable {
            return Err(Error::edit(
                EditErrorKind::UnsupportedMember,
                &r.name,
                "encrypted or non-file ARJ member",
            ));
        }
        let packed = &bytes[r.payload.clone()];
        if r.method == 0 {
            if packed.len() != r.unpacked as usize || crc32(packed) != r.crc {
                return Err(Error::invalid_format("invalid stored ARJ payload"));
            }
            return Ok(MemberData::Range(r.payload.clone()));
        }
        if u64::from(r.unpacked) > limit {
            return Err(limit_error("decoded ARJ member"));
        }
        Ok(MemberData::Owned(
            unpack(r.method, packed, r.unpacked as usize, r.crc).map_err(Error::invalid_format)?,
        ))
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
                r.payload.end - r.start
            })
            .sum();
        let mut allowance = ReadBudget::plan(
            bytes.len() - removed,
            super::OUTPUT_BUDGET_RATIO,
            self.records
                .iter()
                .enumerate()
                .filter(|(i, _)| !deleted.contains(i))
                .map(|(i, r)| {
                    (
                        i,
                        MemberSize {
                            packed: r.payload.len(),
                            decoded: if r.readable { u64::from(r.unpacked) } else { 0 },
                            name_charge: if r.readable { r.name.len() } else { 0 },
                            stored: r.method == 0,
                            possible_retry: false,
                        },
                    )
                }),
            changes,
            additions.iter().map(|(name, data)| {
                (
                    MIN_FIRST_HEADER + 12 + name.len() + data.len(),
                    name.len() + data.len(),
                )
            }),
            |index, payload| {
                let method = [b'-', b'a', b'r', b'0' + self.records[index].method, b'-'];
                Ok(crate::formats::common::lzh_encode::pack(&method, &payload.bytes()?)?.len())
            },
        )?;
        let mut work =
            crate::limits::OutputBudget::for_input(bytes.len(), super::OUTPUT_BUDGET_RATIO);
        out.write_all(&bytes[..self.main_end])?;
        for (i, r) in self.records.iter().enumerate() {
            if deleted.contains(&i) {
                continue;
            }
            let body = r.start + 4;
            let write = |payload: &Payload<'_>, out: &mut dyn Write| {
                write_record(bytes[body..body + r.body_len].to_vec(), payload, out)
            };
            if let Some(change) = changes.get(&i) {
                write(change, out)?;
            } else if r.replaceable
                && allowance.needs_repack(u64::from(r.unpacked), r.payload.len())
            {
                work.charge(r.unpacked as usize, "unchanged ARJ member")?;
                let MemberData::Owned(plain) =
                    self.member(bytes, i, self.budget.remaining_retained())?
                else {
                    return Err(Error::invalid_format("unexpected stored ARJ size"));
                };
                allowance.repacked(r.payload.len(), write(&Payload::Slice(&plain), out)?);
            } else {
                out.write_all(&bytes[r.start..r.payload.end])?;
            }
        }
        for (name, data) in additions {
            let mut body = vec![0; MIN_FIRST_HEADER];
            let folder = name.strip_suffix('/');
            let (kind, mode) = match folder {
                Some(_) => (TYPE_DIRECTORY, 0x10),
                None => (TYPE_BINARY, 0x20),
            };
            let name = folder.unwrap_or(name);
            body[..7].copy_from_slice(&[30, 3, 1, HOST_MSDOS, FLAG_PATHSYM, 0, kind]);
            let file_pos = name.rfind('/').map_or(0, |i| i + 1) as u16;
            body[24..26].copy_from_slice(&file_pos.to_le_bytes());
            body[26] = mode;
            body.extend_from_slice(name.as_bytes());
            body.extend_from_slice(&[0; 2]);
            write_record(body, &Payload::Slice(data), out)?;
        }
        allowance.finish()?;
        out.write_all(&[0x60, 0xea, 0, 0])?;
        Ok(())
    }
}
