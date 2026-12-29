use super::{
    CENTRAL_HEADER, CENTRAL_HEADER_LEN, CentralEntry, END_RECORD, END_RECORD_LEN, EXTRA_NTFS,
    EXTRA_OLD_UNIX, EXTRA_UNICODE_PATH, EXTRA_UNIX_TIME, EXTRA_ZIP64, FLAG_LZMA_EOS, FLAG_UTF8,
    HOST_FAT, LOCAL_HEADER, LOCAL_HEADER_LEN, METHOD_BZIP2, METHOD_DEFLATE, METHOD_LZMA,
    METHOD_STORED, METHOD_XZ, NTFS_EPOCH, NTFS_SECOND, crc32, entry_name, entry_name_with_extra,
    extract, is_dos_host, is_unix_host, le16, le32, malformed, parse_central_entry, read_directory,
    time_in, unicode_path, utc_time,
};
use crate::edit::attributes::{AttributeEdits, FileAttributes, encode, unsupported};
use crate::edit::{ArchiveEditor, MemberData, MemberName};
use crate::edit::{Payload, budget::Budget};
use crate::{EditErrorKind, Error, Result, Timestamp};
use std::collections::BTreeMap;
use std::io::Write;
use std::ops::Range;

const DESCRIPTOR: u16 = 1 << 3;
const DESCRIPTOR_SIGNATURE: u32 = 0x0807_4b50;

struct Record {
    name: String,
    central: Range<usize>,
    local: Range<usize>,
    data_start: usize,
    replaceable: bool,
    alternate_name: Option<String>,
    directory: bool,
    has_data: bool,
    lossless: bool,
}

pub(crate) struct ZipEditor {
    records: Vec<Record>,
    local_order: Vec<usize>,
    end_record: usize,
}

impl ZipEditor {
    #[cfg(test)]
    pub(crate) fn open(bytes: &[u8]) -> Result<Self> {
        Self::open_limited(bytes, &mut Budget::new(Default::default()))
    }
    pub(crate) fn open_limited(bytes: &[u8], budget: &mut Budget) -> Result<Self> {
        let directory = read_directory(bytes)?;
        let end_record = directory.end;
        let directory_start = usize::try_from(directory.offset).map_err(|_| zip32_limit())?;
        if le32(bytes, end_record) != Some(END_RECORD) || directory.entries >= u64::from(u16::MAX) {
            return Err(zip32_limit());
        }
        let comment_len = usize::from(le16(bytes, end_record + 20).unwrap());
        if le16(bytes, end_record + 8) != le16(bytes, end_record + 10)
            || directory.offset.checked_add(directory.size) != Some(end_record as u64)
            || bytes.len() - end_record != END_RECORD_LEN + comment_len
        {
            return Err(Error::unsupported(
                "editing a split, prefixed or extended ZIP directory",
            ));
        }

        budget.check_members(directory.entries as usize)?;
        let mut central_at = directory_start;
        let mut records = Vec::new();
        for _ in 0..directory.entries {
            let header = &bytes[central_at..end_record];
            let entry = parse_central_entry(header)?;
            let central = central_at..central_at + entry.len;
            central_at = central.end;
            let record = Record::parse(bytes, central, &entry, directory_start)?;
            budget.charge(
                1,
                record.name.len() + record.alternate_name.as_ref().map_or(0, String::len),
                0,
            )?;
            records.push(record);
        }
        if central_at != end_record {
            return Err(Error::unsupported(
                "editing a ZIP with extra directory records",
            ));
        }
        let mut local_order: Vec<_> = (0..records.len()).collect();
        local_order.sort_unstable_by_key(|&i| records[i].local.start);
        let mut expected = 0;
        for &i in &local_order {
            if records[i].local.start != expected {
                return Err(Error::unsupported(
                    "editing a ZIP with overlapping or noncontiguous records",
                ));
            }
            expected = records[i].local.end;
        }
        if expected != directory_start {
            return Err(Error::unsupported("editing a ZIP with extra local records"));
        }
        // Count embedded streams only after verifying that local ranges are disjoint.
        for record in &mut records {
            let header = &bytes[record.central.clone()];
            if record.replaceable && le16(header, 10) == Some(METHOD_XZ) {
                let size = le32(header, 20).unwrap() as usize;
                let data = &bytes[record.data_start..record.data_start + size];
                match crate::formats::common::xz_decode::encode::count_streams(data) {
                    Ok(count) => budget.charge(count - 1, 0, 0)?,
                    // Unrelated edits can still copy this local record verbatim.
                    Err(_) => record.replaceable = false,
                }
            }
        }
        Ok(Self {
            records,
            local_order,
            end_record,
        })
    }
}

impl ArchiveEditor for ZipEditor {
    fn members(&self) -> Box<dyn Iterator<Item = MemberName<'_>> + '_> {
        Box::new(self.records.iter().map(|r| MemberName {
            path: &r.name,
            alternate: r.alternate_name.as_deref(),
            lossless: r.lossless,
            directory: r.directory,
        }))
    }

    fn member(&self, bytes: &[u8], index: usize, decoded_left: u64) -> Result<MemberData> {
        let record = &self.records[index];
        let entry = parse_central_entry(&bytes[record.central.clone()])?;
        if entry.method == METHOD_STORED && entry.flags & super::ENCRYPTION_FLAGS == 0 {
            let range = record.data_start..record.data_start + entry.compressed as usize;
            if entry.compressed != entry.uncompressed || crc32(&bytes[range.clone()]) != entry.crc {
                return Err(malformed("stored member size or CRC mismatch"));
            }
            return Ok(MemberData::Range(range));
        }
        if entry.uncompressed > decoded_left {
            return Err(crate::edit::budget::limit_error("retained payloads"));
        }
        let mut input_left = bytes.len();
        extract(
            bytes,
            0,
            &entry,
            &record.name,
            &mut input_left,
            decoded_left,
        )
        .map(MemberData::Owned)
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

    fn can_delete_directory(&self, index: usize) -> Result<()> {
        let record = &self.records[index];
        // Readers list what is not marked as a folder by name.
        if !record.name.ends_with('/') || record.has_data {
            return Err(Error::edit(
                EditErrorKind::UnsupportedMember,
                &record.name,
                "folder record holds data or has no final slash",
            ));
        }
        Ok(())
    }

    fn can_replace(&self, index: usize) -> Result<()> {
        let record = &self.records[index];
        if !record.replaceable {
            return Err(Error::edit(
                EditErrorKind::UnsupportedMember,
                &record.name,
                "unsupported ZIP file type, mode, compression, flags or extra fields",
            ));
        }
        Ok(())
    }

    #[cfg(feature = "macintosh")]
    fn sidecar_path(&self, path: &str) -> String {
        // The last place readers look.
        crate::formats::macintosh::apple_double::resource_fork_paths(path)
            .pop()
            .unwrap_or_default()
    }

    fn check_attributes(
        &self,
        bytes: &[u8],
        index: Option<usize>,
        attributes: &FileAttributes,
    ) -> Result<FileAttributes> {
        if let Some(i) = index {
            let host = bytes[self.records[i].central.start + 5];
            if attributes.mode.is_some() && !is_unix_host(host) {
                return Err(unsupported("ZIP entry was not made on a Unix host"));
            }
            if attributes.dos_attributes.is_some() && !is_dos_host(host) {
                return Err(unsupported("ZIP entry was not made on a DOS host"));
            }
        }
        let rest = encode::check_modified(attributes, |time| {
            let Some(i) = index else {
                return patch_times(
                    [&mut HeaderTime::default(), &mut HeaderTime::default()],
                    time,
                );
            };
            let record = &self.records[i];
            let central = &bytes[record.central.clone()];
            let headers = [&bytes[record.local.start..record.data_start], central];
            let patched = patch_headers(headers, time)?;
            let before = headers[0].len() + headers[1].len();
            zip32(bytes.len() - before + patched[0].len() + patched[1].len()).map(drop)
        })?;
        Ok(FileAttributes {
            mode: None,
            dos_attributes: None,
            ..rest
        })
    }

    fn set_attributes(
        &self,
        archive: Vec<u8>,
        mut edits: AttributeEdits,
        budget: &mut Budget,
    ) -> Result<Vec<u8>> {
        let written = Self::open_limited(&archive, budget)?;
        let attributes: Vec<_> = written
            .records
            .iter()
            .map(|r| edits.take(&written, &r.name))
            .collect();
        edits.finish()?;
        let mut out = Vec::with_capacity(archive.len());
        let mut offsets = vec![0; written.records.len()];
        let mut patched = BTreeMap::new();
        for &i in &written.local_order {
            let record = &written.records[i];
            offsets[i] = zip32(out.len())?;
            let header = &archive[record.local.start..record.data_start];
            if let Some(time) = attributes[i].as_ref().and_then(|a| a.modified) {
                let central = &archive[record.central.clone()];
                let [local, central] = patch_headers([header, central], time)?;
                out.extend(local);
                patched.insert(i, central);
            } else {
                out.extend_from_slice(header);
            }
            out.extend_from_slice(&archive[record.data_start..record.local.end]);
        }
        let directory = out.len();
        for (i, record) in written.records.iter().enumerate() {
            let mut header = patched
                .remove(&i)
                .unwrap_or_else(|| archive[record.central.clone()].to_vec());
            if let Some(mode) = attributes[i].as_ref().and_then(|a| a.mode) {
                let old = le32(&header, 38).unwrap();
                let kind = if old >> 28 == 0 { 0o100000 } else { 0 };
                let unix = encode::permissions(old >> 16, mode) | kind;
                header[38..42].copy_from_slice(&((unix << 16) | old & 0xffff).to_le_bytes());
            }
            if let Some(bits) = attributes[i].as_ref().and_then(|a| a.dos_attributes) {
                if !is_dos_host(header[5]) {
                    // A new entry, so far marked as made on Unix. The names
                    // `add` accepts read the same for both hosts.
                    header[5] = HOST_FAT;
                    header[38..42].fill(0);
                }
                header[38] = encode::dos_bits(header[38], bits);
            }
            header[42..46].copy_from_slice(&offsets[i].to_le_bytes());
            out.extend(header);
        }
        let size = zip32(out.len() - directory)?;
        let mut end = archive[written.end_record..].to_vec();
        end[12..16].copy_from_slice(&size.to_le_bytes());
        end[16..20].copy_from_slice(&zip32(directory)?.to_le_bytes());
        out.extend(end);
        Ok(out)
    }

    fn validate_add(&self, name: &str) -> Result<()> {
        if name.len() > usize::from(u16::MAX) {
            return Err(Error::edit(
                EditErrorKind::InvalidPath,
                name,
                "ZIP member name exceeds 65535 bytes",
            ));
        }
        Ok(())
    }

    fn validate_add_directory(&self, name: &str) -> Result<()> {
        self.validate_add(&format!("{name}/"))
    }

    fn write(
        &self,
        bytes: &[u8],
        changes: &BTreeMap<usize, Payload<'_>>,
        additions: &[(String, Vec<u8>)],
        deleted: &std::collections::BTreeSet<usize>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let count = self
            .records
            .len()
            .checked_sub(deleted.len())
            .and_then(|n| n.checked_add(additions.len()))
            .and_then(|n| u16::try_from(n).ok())
            .filter(|&n| n < u16::MAX)
            .ok_or_else(zip32_limit)?;
        let mut offsets = vec![0; self.records.len()];
        let mut replacement_fields = vec![None; self.records.len()];
        let mut pos = 0u32;
        for &i in &self.local_order {
            if deleted.contains(&i) {
                continue;
            }
            let record = &self.records[i];
            offsets[i] = pos;
            if let Some(payload) = changes.get(&i) {
                let size = zip32(payload.len())?;
                let crc = payload.crc32()?;
                let mut header = bytes[record.local.start..record.data_start].to_vec();
                pos = advance(pos, header.len())?;
                let method = le16(&header, 8).unwrap();
                let packed = if method != METHOD_STORED {
                    // A descriptor lets us stream directly into a non-seekable destination.
                    let flags = le16(&header, 6).unwrap() | DESCRIPTOR;
                    header[6..8].copy_from_slice(&flags.to_le_bytes());
                    header[14..26].fill(0);
                    out.write_all(&header)?;
                    let n = le32(bytes, record.central.start + 20).unwrap() as usize;
                    let original = &bytes[record.data_start..record.data_start + n];
                    let packed = write_compressed(method, flags, original, payload, out)?;
                    for field in [DESCRIPTOR_SIGNATURE, crc, packed, size] {
                        out.write_all(&field.to_le_bytes())?;
                    }
                    pos = advance(pos, 16)?;
                    packed
                } else {
                    set_stored(&mut header, 6, crc, size);
                    out.write_all(&header)?;
                    payload.write_to(out)?;
                    size
                };
                pos = advance(pos, packed as usize)?;
                replacement_fields[i] = Some((crc, size, packed));
            } else {
                let raw = &bytes[record.local.clone()];
                pos = advance(pos, raw.len())?;
                out.write_all(raw)?;
            }
        }

        let mut new_headers = Vec::with_capacity(additions.len());
        for (name, payload) in additions {
            let size = zip32(payload.len())?;
            let crc = crc32(payload);
            let name_size = name.len() as u16;
            let mut local = [0; LOCAL_HEADER_LEN];
            local[..4].copy_from_slice(&LOCAL_HEADER.to_le_bytes());
            local[4..6].copy_from_slice(&20u16.to_le_bytes());
            local[6..8].copy_from_slice(&FLAG_UTF8.to_le_bytes());
            local[12..14].copy_from_slice(&0x21u16.to_le_bytes()); // 1980-01-01.
            set_stored(&mut local, 6, crc, size);
            local[26..28].copy_from_slice(&name_size.to_le_bytes());

            let mut central = [0; CENTRAL_HEADER_LEN];
            central[..4].copy_from_slice(&CENTRAL_HEADER.to_le_bytes());
            central[4..6].copy_from_slice(&[20, 3]);
            central[6..30].copy_from_slice(&local[4..28]);
            // The mode, and the DOS directory bit.
            let attributes = if name.ends_with('/') {
                (0o040755 << 16) | 0x10
            } else {
                0o100644u32 << 16
            };
            central[38..42].copy_from_slice(&attributes.to_le_bytes());
            central[42..46].copy_from_slice(&pos.to_le_bytes());
            new_headers.push(central);

            pos = advance(pos, LOCAL_HEADER_LEN + name.len())?;
            pos = advance(pos, payload.len())?;
            out.write_all(&local)?;
            out.write_all(name.as_bytes())?;
            out.write_all(payload)?;
        }

        let directory_start = pos;
        for (i, record) in self.records.iter().enumerate() {
            if deleted.contains(&i) {
                continue;
            }
            let mut header = bytes[record.central.clone()].to_vec();
            if let Some((crc, size, packed)) = replacement_fields[i] {
                if le16(&header, 10) != Some(METHOD_STORED) {
                    let flags = le16(&header, 8).unwrap() | DESCRIPTOR;
                    header[8..10].copy_from_slice(&flags.to_le_bytes());
                    header[16..20].copy_from_slice(&crc.to_le_bytes());
                    header[20..24].copy_from_slice(&packed.to_le_bytes());
                    header[24..28].copy_from_slice(&size.to_le_bytes());
                } else {
                    set_stored(&mut header, 8, crc, size);
                }
            }
            header[42..46].copy_from_slice(&offsets[i].to_le_bytes());
            pos = advance(pos, header.len())?;
            out.write_all(&header)?;
        }
        for (header, (name, _)) in new_headers.iter().zip(additions) {
            pos = advance(pos, CENTRAL_HEADER_LEN + name.len())?;
            out.write_all(header)?;
            out.write_all(name.as_bytes())?;
        }
        let mut end = bytes[self.end_record..self.end_record + END_RECORD_LEN].to_vec();
        end[8..10].copy_from_slice(&count.to_le_bytes());
        end[10..12].copy_from_slice(&count.to_le_bytes());
        end[12..16].copy_from_slice(&(pos - directory_start).to_le_bytes());
        end[16..20].copy_from_slice(&directory_start.to_le_bytes());
        out.write_all(&end)?;
        out.write_all(&bytes[self.end_record + END_RECORD_LEN..])?;
        Ok(())
    }
}

impl Record {
    fn parse(
        bytes: &[u8],
        central: Range<usize>,
        entry: &CentralEntry<'_>,
        directory_start: usize,
    ) -> Result<Self> {
        if entry.disk != 0
            || [entry.compressed, entry.uncompressed, entry.local_offset]
                .iter()
                .any(|&n| n >= u64::from(u32::MAX))
        {
            return Err(zip32_limit());
        }
        let start = entry.local_offset as usize;
        let data = bytes
            .get(start..directory_start)
            .ok_or_else(|| malformed("local record out of bounds"))?;
        if data.len() < LOCAL_HEADER_LEN || le32(data, 0) != Some(LOCAL_HEADER) {
            return Err(malformed("invalid local header"));
        }
        let name_end = LOCAL_HEADER_LEN + usize::from(le16(data, 26).unwrap());
        let header_len = name_end + usize::from(le16(data, 28).unwrap());
        let extra = data
            .get(name_end..header_len)
            .ok_or_else(|| malformed("truncated local header"))?;
        if data[LOCAL_HEADER_LEN..name_end] != *entry.raw_name
            || le16(data, 6) != Some(entry.flags)
            || le16(data, 8) != Some(entry.method)
        {
            return Err(malformed("local and central ZIP headers disagree"));
        }
        let mut length = header_len
            .checked_add(entry.compressed as usize)
            .filter(|&n| n <= data.len())
            .ok_or_else(|| malformed("truncated local data"))?;
        if entry.flags & DESCRIPTOR != 0 {
            let tail = &data[length..];
            let matches = |at| {
                le32(tail, at) == Some(entry.crc)
                    && le32(tail, at + 4) == Some(entry.compressed as u32)
                    && le32(tail, at + 8) == Some(entry.uncompressed as u32)
            };
            if le32(tail, 0) == Some(DESCRIPTOR_SIGNATURE) && matches(4) {
                length += 16;
            } else if matches(0) {
                length += 12;
            } else {
                return Err(malformed("invalid data descriptor"));
            }
        } else if le32(data, 14) != Some(entry.crc)
            || le32(data, 18) != Some(entry.compressed as u32)
            || le32(data, 22) != Some(entry.uncompressed as u32)
        {
            return Err(malformed("local and central ZIP sizes or CRC disagree"));
        }

        let name = entry_name(entry);
        let mut alternate_name = None;
        let mut reserve = |spelling: String| -> Result<()> {
            if spelling.contains('\0') || name.contains('\0') {
                return Err(Error::unsupported(
                    "editing a ZIP with embedded NUL in a member name",
                ));
            }
            if spelling != name {
                if alternate_name.as_ref().is_some_and(|old| old != &spelling) {
                    return Err(Error::unsupported("conflicting ZIP member name encodings"));
                }
                alternate_name = Some(spelling);
            }
            Ok(())
        };
        if entry.raw_name.contains(&0) || name.contains('\0') {
            return Err(Error::unsupported(
                "editing a ZIP with embedded NUL in a member name",
            ));
        }
        if unicode_path(entry.extra, entry.raw_name).is_some()
            || unicode_path(extra, entry.raw_name).is_some()
        {
            reserve(entry_name_with_extra(entry, extra))?;
            reserve(entry_name_with_extra(entry, &[]))?;
        }
        if entry.flags & FLAG_UTF8 == 0 && !entry.raw_name.is_ascii() {
            reserve(super::normalize_zip_name(
                super::decode_cp437(entry.raw_name),
                entry.host,
            ))?;
        }
        let lossless = entry.flags & FLAG_UTF8 == 0 || std::str::from_utf8(entry.raw_name).is_ok();
        let attrs = le32(&bytes[central.clone()], 38).unwrap();
        let file_type = if matches!(entry.host, 3 | 19) {
            (attrs >> 16) & 0o170000
        } else {
            0
        };
        let local_extras = editable_extras(extra)?;
        let central_extras = editable_extras(entry.extra)?;
        let directory =
            file_type == 0o040000 || (file_type == 0 && (name.ends_with('/') || attrs & 0x10 != 0));
        let privileged = matches!(entry.host, 3 | 19) && ((attrs >> 16) & 0o6000 != 0);
        let replaceable = !privileged
            && !name.ends_with('/')
            && attrs & 0x18 == 0
            && matches!(file_type, 0 | 0o100000)
            && entry.flags & !(FLAG_UTF8 | DESCRIPTOR | 0x6) == 0
            && matches!(
                entry.method,
                METHOD_STORED | METHOD_DEFLATE | METHOD_BZIP2 | METHOD_LZMA | METHOD_XZ
            )
            && local_extras
            && central_extras;
        Ok(Self {
            name,
            alternate_name,
            lossless,
            directory,
            has_data: entry.uncompressed != 0,
            central,
            local: start..start + length,
            data_start: start + header_len,
            replaceable,
        })
    }
}

// Preserve unknown extra fields on untouched entries. A replacement can only
// carry forward fields known to be independent of the old payload.
fn editable_extras(mut extra: &[u8]) -> Result<bool> {
    let mut editable = true;
    let mut seen_unicode_path = false;
    while !extra.is_empty() {
        let id = le16(extra, 0).ok_or_else(|| malformed("truncated ZIP extra field"))?;
        let size = le16(extra, 2).ok_or_else(|| malformed("truncated ZIP extra field"))?;
        extra = extra
            .get(4 + usize::from(size)..)
            .ok_or_else(|| malformed("truncated ZIP extra field"))?;
        match id {
            EXTRA_ZIP64 => return Err(zip32_limit()),
            // Offsets change during rebuilding; alignment constraints need a dedicated writer.
            0xa11e => return Err(Error::unsupported("editing aligned ZIP archives")),
            EXTRA_UNICODE_PATH => {
                if seen_unicode_path {
                    return Err(Error::unsupported(
                        "editing a ZIP with duplicate Unicode Path fields",
                    ));
                }
                seen_unicode_path = true;
            }
            EXTRA_UNIX_TIME | EXTRA_NTFS | EXTRA_OLD_UNIX | 0x7855 | 0x7875 | 0x6375 => {}
            _ => editable = false,
        }
    }
    Ok(editable)
}

// The time fields of one of the two headers of an entry.
#[derive(Default)]
struct HeaderTime {
    // Time and date words.
    dos: [u8; 4],
    extra: Vec<u8>,
}

impl HeaderTime {
    fn set_dos(&mut self, (date, time): (u16, u16)) {
        self.dos[..2].copy_from_slice(&time.to_le_bytes());
        self.dos[2..].copy_from_slice(&date.to_le_bytes());
    }

    fn field(&self, id: u16) -> Result<Option<Range<usize>>> {
        let mut found = None;
        let mut at = 0;
        while let (Some(tag), Some(size)) = (le16(&self.extra, at), le16(&self.extra, at + 2)) {
            let body = at + 4..at + 4 + usize::from(size);
            at = body.end;
            if tag == id && found.replace(body).is_some() {
                return Err(unsupported("repeated ZIP timestamp field"));
            }
        }
        Ok(found)
    }

    // Change the UTC times this header has.
    fn update_utc(&mut self, time: Timestamp) -> Result<()> {
        for id in [EXTRA_UNIX_TIME, EXTRA_NTFS, EXTRA_OLD_UNIX] {
            let Some(body) = self.field(id)? else {
                continue;
            };
            let Some((at, old)) = time_in(id, &self.extra[body.clone()]) else {
                continue;
            };
            if old == time.seconds {
                continue;
            }
            let at = body.start + at;
            if id == EXTRA_NTFS {
                let ticks = encode::utc(time)?
                    .checked_add(NTFS_EPOCH)
                    .and_then(|seconds| u64::try_from(seconds).ok()?.checked_mul(NTFS_SECOND))
                    // Windows takes the time as signed, and zero as unset.
                    .filter(|ticks| (1..=i64::MAX as u64).contains(ticks))
                    .ok_or_else(|| unsupported("time is outside the NTFS range"))?;
                self.extra[at..at + 8].copy_from_slice(&ticks.to_le_bytes());
            } else {
                let unix = encode::unix_signed(time)?.to_le_bytes();
                self.extra[at..at + 4].copy_from_slice(&unix);
            }
        }
        Ok(())
    }

    fn add_unix_time(&mut self, time: Timestamp) -> Result<()> {
        let unix = encode::unix_signed(time)?.to_le_bytes();
        let Some(body) = self.field(EXTRA_UNIX_TIME)? else {
            self.extra.extend(EXTRA_UNIX_TIME.to_le_bytes());
            self.extra.extend([5, 0, 1]);
            self.extra.extend(unix);
            return Ok(());
        };
        // Its flags have to say that there is no modification time, which
        // comes before any other.
        let size = u16::try_from(body.len() + 4).ok();
        let (Some(size), Some(0)) = (size, self.extra[body.clone()].first().map(|b| b & 1)) else {
            return Err(unsupported("malformed ZIP timestamp field"));
        };
        self.extra[body.start] |= 1;
        self.extra.splice(body.start + 1..body.start + 1, unix);
        self.extra[body.start - 2..body.start].copy_from_slice(&size.to_le_bytes());
        Ok(())
    }
}

// Set the times of the local and the central header. Readers prefer a UTC time
// in either to the DOS one, so a zone-less time cannot be set beside it.
fn patch_times(headers: [&mut HeaderTime; 2], time: Timestamp) -> Result<()> {
    for header in &headers {
        for id in [EXTRA_UNIX_TIME, EXTRA_NTFS, EXTRA_OLD_UNIX] {
            header.field(id)?;
        }
    }
    let old = utc_time(&headers[1].extra).or_else(|| utc_time(&headers[0].extra));
    if time.local && old.is_some() {
        return Err(unsupported(
            "ZIP entry records a UTC time, got a zone-less local one",
        ));
    }
    // The fields may be more precise than the equal time.
    if old == Some(time) {
        return Ok(());
    }
    for header in headers {
        if time.local {
            header.set_dos(encode::dos(time)?);
            continue;
        }
        // For readers without the extension; 1980-01-01 is the earliest.
        let wall = time.to_local(zone_offset(old, header.dos));
        header.set_dos(wall.to_dos().unwrap_or((0x21, 0)));
        header.update_utc(time)?;
        if old.is_none() {
            header.add_unix_time(time)?;
        }
    }
    Ok(())
}

// How far the zone that a DOS time was written in lies east of UTC, or zero
// where the two times do not tell.
fn zone_offset(utc: Option<Timestamp>, dos: [u8; 4]) -> i32 {
    const QUARTER: i64 = 15 * 60;
    let word = |at| u16::from_le_bytes([dos[at], dos[at + 1]]);
    let (Some(utc), Some(wall)) = (utc, Timestamp::from_dos(word(2), word(0))) else {
        return 0;
    };
    let east = wall.seconds.saturating_sub(utc.seconds);
    let zone = east.saturating_add(QUARTER / 2).div_euclid(QUARTER) * QUARTER;
    // Writers round to two seconds, up or down.
    if (east - zone).abs() <= 2 && zone.abs() <= 14 * 3600 {
        zone as i32
    } else {
        0
    }
}

// The local and the central header with a new time. They may grow.
fn patch_headers(headers: [&[u8]; 2], time: Timestamp) -> Result<[Vec<u8>; 2]> {
    // Size of the fixed part, name length and DOS time.
    const LAYOUT: [(usize, usize, usize); 2] =
        [(LOCAL_HEADER_LEN, 26, 10), (CENTRAL_HEADER_LEN, 28, 12)];
    let extra_range = |i: usize| {
        let (fixed, lengths, _) = LAYOUT[i];
        let start = fixed + usize::from(le16(headers[i], lengths).unwrap());
        start..start + usize::from(le16(headers[i], lengths + 2).unwrap())
    };
    let [mut local, mut central] = [0, 1].map(|i| {
        let at = LAYOUT[i].2;
        HeaderTime {
            dos: headers[i][at..at + 4].try_into().unwrap(),
            extra: headers[i][extra_range(i)].to_vec(),
        }
    });
    patch_times([&mut local, &mut central], time)?;
    let build = |i: usize, new: HeaderTime| {
        let (_, lengths, at) = LAYOUT[i];
        let len = u16::try_from(new.extra.len())
            .map_err(|_| unsupported("no space for a time in the ZIP extra field"))?;
        let mut header = headers[i].to_vec();
        header[at..at + 4].copy_from_slice(&new.dos);
        header[lengths + 2..lengths + 4].copy_from_slice(&len.to_le_bytes());
        header.splice(extra_range(i), new.extra);
        Ok::<_, Error>(header)
    };
    Ok([build(0, local)?, build(1, central)?])
}

// These fields have the same layout relative to the flags in both headers.
fn set_stored(header: &mut [u8], flags_at: usize, crc: u32, size: u32) {
    let flags = le16(header, flags_at).unwrap() & FLAG_UTF8;
    let data = &mut header[flags_at..];
    data[..2].copy_from_slice(&flags.to_le_bytes());
    data[2..4].copy_from_slice(&METHOD_STORED.to_le_bytes());
    data[8..12].copy_from_slice(&crc.to_le_bytes());
    data[12..16].copy_from_slice(&size.to_le_bytes());
    data[16..20].copy_from_slice(&size.to_le_bytes());
}

fn zip32_limit() -> Error {
    Error::unsupported("editing ZIP64 archives or archives exceeding classic ZIP limits")
}

fn zip32(value: usize) -> Result<u32> {
    u32::try_from(value)
        .ok()
        .filter(|&n| n < u32::MAX)
        .ok_or_else(zip32_limit)
}

fn advance(pos: u32, len: usize) -> Result<u32> {
    pos.checked_add(zip32(len)?)
        .filter(|&n| n < u32::MAX)
        .ok_or_else(zip32_limit)
}

fn write_compressed(
    method: u16,
    flags: u16,
    original: &[u8],
    payload: &Payload<'_>,
    out: &mut dyn Write,
) -> Result<u32> {
    let mut sink = crate::formats::common::CountingWriter::new(out);
    match method {
        METHOD_DEFLATE => {
            let level = [6, 9, 3, 1][usize::from((flags >> 1) & 3)];
            let mut encoder =
                flate2::write::DeflateEncoder::new(&mut sink, flate2::Compression::new(level));
            payload.write_to(&mut encoder)?;
            encoder.finish()?;
        }
        METHOD_BZIP2 => {
            let level = original
                .get(3)
                .copied()
                .filter(|n| matches!(n, b'1'..=b'9'))
                .ok_or_else(|| malformed("invalid BZIP2 level"))?
                - b'0';
            let mut encoder =
                bzip2::write::BzEncoder::new(&mut sink, bzip2::Compression::new(level.into()));
            payload.write_to(&mut encoder)?;
            encoder.finish()?;
        }
        METHOD_LZMA => {
            let prefix = original
                .get(..9)
                .filter(|s| s[2..4] == [5, 0])
                .ok_or_else(|| malformed("invalid ZIP LZMA properties"))?;
            let (props, dict) = super::lzma_parse_props(&prefix[4..])?;
            let mut options = lzma_rust2::LzmaOptions::with_preset(0);
            options.dict_size = dict.clamp(4096, options.dict_size);
            options.lc = props.lc.into();
            options.lp = props.lp.into();
            options.pb = props.pb.into();
            if options.lc + options.lp > 4 {
                return Err(Error::unsupported("ZIP LZMA lc + lp above four"));
            }
            sink.write_all(prefix)?;
            let mut encoder = lzma_rust2::LzmaWriter::new_no_header(
                &mut sink,
                &options,
                flags & FLAG_LZMA_EOS != 0,
            )?;
            payload.write_to(&mut encoder)?;
            encoder.finish()?;
        }
        METHOD_XZ => crate::formats::common::xz_decode::encode::encode_streams_like(
            original, payload, &mut sink,
        )?,
        _ => return Err(Error::unsupported("unknown ZIP compression method")),
    }
    u32::try_from(sink.bytes).map_err(|_| zip32_limit())
}
