use super::{
    CENTRAL_HEADER, CENTRAL_HEADER_LEN, CentralEntry, END_RECORD, END_RECORD_LEN,
    EXTRA_UNICODE_PATH, EXTRA_UNIX_TIME, EXTRA_ZIP64, FLAG_LZMA_EOS, FLAG_UTF8, LOCAL_HEADER,
    LOCAL_HEADER_LEN, METHOD_BZIP2, METHOD_DEFLATE, METHOD_LZMA, METHOD_STORED, METHOD_XZ, crc32,
    entry_name, entry_name_with_extra, extract, le16, le32, malformed, parse_central_entry,
    read_directory, unicode_path,
};
use crate::edit::{ArchiveEditor, MemberData, MemberName};
use crate::edit::{Payload, budget::Budget};
use crate::{EditErrorKind, Error, Result};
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
            central[38..42].copy_from_slice(&(0o100644u32 << 16).to_le_bytes());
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
            EXTRA_UNIX_TIME | 0x000a | 0x5855 | 0x7855 | 0x7875 | 0x6375 => {}
            _ => editable = false,
        }
    }
    Ok(editable)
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
