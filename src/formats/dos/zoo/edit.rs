//! Edits of ZOO archives. Section numbers refer to `docs/zoo/README.md`.

use super::{
    OUTPUT_RATIO, TAG, TOO_LONG, TYPE_1_LEN, decode, decode_text, is_zoo_archive, le16, le32,
    read_item,
};
use crate::edit::attributes::{AttributeEdits, FileAttributes, encode as fields, unsupported};
use crate::edit::{
    ArchiveEditor, MemberData, MemberName, Payload,
    budget::{Budget, limit_error},
};
use crate::formats::common::{crc16, lzh_encode};
use crate::formats::dos::arj::decode_cp437;
use crate::limits::OutputBudget;
use crate::{EditErrorKind, Error, Result, Timestamp};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::{self, Write};
use std::ops::Range;

const LEADER: &[u8] = b"@)#(\0";
const TYPE_2_LEN: usize = 56;
const COMMENT_AT: usize = 35;
const FLAGS_AT: usize = 41;
// A zone is one of the quarters of an hour in 14 hours to either side.
const MAX_ZONE: u8 = 56;
const UNKNOWN_ZONE: u8 = 127;
const STORED: u8 = 0;
const LZW: u8 = 1;
const LZH: u8 = 2;

// An entry of the chain, with everything up to the next one.
struct Record {
    // As a reader shows it, or `None` if it does not.
    path: Option<String>,
    // Without a generation.
    plain: String,
    span: Range<usize>,
    // Behind the header.
    head_end: usize,
    data: Range<usize>,
    method: u8,
    unpacked: usize,
    version: u16,
    modified: Option<Timestamp>,
}

pub(crate) struct ZooEditor {
    records: Vec<Record>,
    // Indexes of the records that are members.
    visible: Vec<usize>,
    // The last entry, which is no member.
    trailer: usize,
    // What new entries look like: a header of the second type, and with system,
    // attributes and version.
    is_type_2: bool,
    is_full: bool,
    keeps_generations: bool,
    method: u8,
}

fn damaged(what: &str) -> Error {
    Error::invalid_format(format!("damaged ZOO archive: {what}"))
}

fn unusual() -> Error {
    Error::unsupported("ZOO archive whose entries are not in the usual order")
}

// Where the fields behind the names of a type 2 header start.
fn system_at(header: &[u8]) -> Option<usize> {
    if header.get(4) != Some(&2) {
        return None;
    }
    let long = usize::from(*header.get(TYPE_2_LEN)?);
    let folder = usize::from(*header.get(TYPE_2_LEN + 1)?);
    Some(TYPE_2_LEN + 2 + long + folder)
}

fn header_len(bytes: &[u8], at: usize) -> Option<usize> {
    let entry = bytes.get(at..)?;
    let len = match entry.get(4)? {
        2 => TYPE_2_LEN + usize::from(le16(entry, 51)?),
        _ => TYPE_1_LEN,
    };
    (len <= entry.len()).then_some(len)
}

// Section 2.2; `None` for a header without a checksum.
fn header_crc(header: &[u8]) -> Option<(u16, u16)> {
    if header.len() < TYPE_2_LEN || header[4] != 2 {
        return None;
    }
    let mut crc = crc16::arc(&header[..54]);
    crc = crc16::arc_update(crc, &[0; 2]);
    Some((le16(header, 54)?, crc16::arc_update(crc, &header[56..])))
}

// A checksum that was not right before stays as it is.
fn reseal(header: &mut [u8], was_right: bool) {
    if let Some((_, crc)) = header_crc(header).filter(|_| was_right) {
        header[54..56].copy_from_slice(&crc.to_le_bytes());
    }
}

fn is_sealed(header: &[u8]) -> bool {
    header_crc(header).is_some_and(|(stored, crc)| stored == crc)
}

fn set_word(header: &mut [u8], at: usize, value: usize) -> Result<()> {
    let value = u32::try_from(value).map_err(|_| limit_error("ZOO archive size"))?;
    header[at..at + 4].copy_from_slice(&value.to_le_bytes());
    Ok(())
}

impl ZooEditor {
    pub(crate) fn open_limited(bytes: &[u8], budget: &mut Budget) -> Result<Self> {
        if !is_zoo_archive(bytes) {
            return Err(Error::unsupported("self-extracting ZOO archive"));
        }
        let start = le32(bytes, 24).map_or(0, |start| start as usize);
        let has_fields = start > FLAGS_AT;
        let mut records: Vec<Record> = Vec::new();
        let mut generations = Vec::new();
        let mut comments = Vec::new();
        let mut at = start;
        let trailer = loop {
            let item = read_item(bytes, at).ok_or_else(|| damaged("the chain is broken"))?;
            // Section 2.3: a leftover that points to itself ends some archives.
            if item.next == 0
                || (item.next == at && item.unpacked_len == 0 && item.packed == Some(&[]))
            {
                break at;
            }
            if item.next <= at {
                return Err(unusual());
            }
            let head_end = header_len(bytes, at).ok_or_else(|| damaged("an entry is cut off"))?;
            let head_end = at + head_end;
            let entry = &bytes[at..];
            let place = |position: usize, len: usize| {
                let from = le32(entry, position).unwrap_or(0) as usize;
                from..from.saturating_add(len)
            };
            let data = place(10, le32(entry, 24).unwrap_or(0) as usize);
            if data.end > bytes.len() {
                return Err(damaged("a member lies outside of the file"));
            }
            if data.start < head_end || data.end > item.next {
                return Err(unusual());
            }
            let comment = place(32, usize::from(le16(entry, 36).unwrap_or(0)));
            if !comment.is_empty() {
                let own = comment.start >= head_end
                    && comment.end <= item.next
                    && (comment.end <= data.start || comment.start >= data.end);
                if !own {
                    comments.push(comment);
                }
            }
            let plain = if item.folder.is_empty() {
                item.name.clone()
            } else {
                format!("{}/{}", item.folder, item.name)
            };
            budget.charge(1, 2 * plain.len() + 8, 0)?;
            if !item.deleted {
                generations.push(item.generation);
            } else {
                generations.push(Some(0));
            }
            let version = system_at(entry)
                .filter(|system| at + system + 8 <= head_end)
                .and_then(|system| le16(entry, system + 6));
            records.push(Record {
                path: (!item.deleted).then(|| plain.clone()),
                plain,
                span: at..item.next,
                head_end,
                data,
                method: item.method,
                unpacked: item.unpacked_len,
                version: version.unwrap_or(0),
                modified: item.metadata.modified,
            });
            at = item.next;
        };
        if has_fields {
            let len = le16(bytes, COMMENT_AT + 4).map_or(0, usize::from);
            let from = le32(bytes, COMMENT_AT).map_or(0, |from| from as usize);
            if len > 0 && !(from > FLAGS_AT && from.saturating_add(len) <= start) {
                comments.push(from..from.saturating_add(len));
            }
        }
        if comments.iter().any(|comment| comment.start < trailer) {
            return Err(unusual());
        }

        // Section 5: older generations show without a current one.
        let current: HashSet<String> = records
            .iter()
            .zip(&generations)
            .filter(|(record, generation)| record.path.is_some() && generation.is_none())
            .map(|(record, _)| record.plain.clone())
            .collect();
        for (record, generation) in records.iter_mut().zip(&generations) {
            if let (Some(path), Some(number)) = (&mut record.path, generation) {
                if current.contains(path) {
                    record.path = None;
                } else {
                    *path = format!("{path};{number}");
                }
            }
        }
        let headers = || records.iter().map(|record| &bytes[record.span.clone()]);
        let is_type_2 = match records.is_empty() {
            true => has_fields || bytes.get(trailer + 4) == Some(&2),
            false => headers().any(|header| header[4] == 2),
        };
        let is_full = match headers().find(|header| header[4] == 2) {
            Some(_) => records.iter().any(|record| {
                let header = &bytes[record.span.start..record.head_end];
                system_at(header).is_some_and(|system| system + 8 <= header.len())
            }),
            None => has_fields,
        };
        Ok(Self {
            visible: (0..records.len())
                .filter(|&at| records[at].path.is_some())
                .collect(),
            is_type_2,
            is_full,
            keeps_generations: has_fields && bytes[FLAGS_AT] & 0x80 != 0,
            method: match records.iter().any(|record| record.method == LZH) {
                true => LZH,
                false => LZW,
            },
            trailer,
            records,
        })
    }

    fn record(&self, member: usize) -> &Record {
        &self.records[self.visible[member]]
    }

    fn encode_name(&self, name: &str) -> Option<Vec<u8>> {
        let is_plain = |c: char| !c.is_control() && !matches!(c, '\\' | ':' | ';' | '*' | '?');
        if !name.chars().all(is_plain) {
            return None;
        }
        if !self.is_type_2 {
            let find = |c| (0x20..=0xFF).find(|&byte| decode_cp437(&[byte]).starts_with(c));
            let raw: Vec<u8> = name.chars().map(find).collect::<Option<_>>()?;
            return (decode_text(&raw, true) == name).then_some(raw);
        }
        let latin = |c| u8::try_from(u32::from(c)).ok();
        let raw: Vec<u8> = name.chars().map(latin).collect::<Option<_>>()?;
        // Readers take bytes that happen to be UTF-8 for it.
        (decode_text(&raw, false) == name).then_some(raw)
    }

    // Whether the name fits the field for a short one.
    fn is_short(name: &[u8]) -> bool {
        let (stem, extension) = split_name(name);
        name.is_ascii() && (1..=8).contains(&stem.len()) && extension.len() <= 3 && {
            !stem.contains(&b'.') && name.last() != Some(&b'.')
        }
    }

    fn new_header(
        &self,
        path: &str,
        method: u8,
        data: &[u8],
        packed: usize,
        at: usize,
        version: u16,
    ) -> Result<Vec<u8>> {
        let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
        let name = self.encode_name(name).unwrap_or_default();
        let folder = self.encode_name(folder).unwrap_or_default();
        let mut header = TAG.to_vec();
        header.extend_from_slice(&[if self.is_type_2 { 2 } else { 1 }, method]);
        header.resize(TYPE_1_LEN, 0);
        header[18..20].copy_from_slice(&crc16::arc(data).to_le_bytes());
        set_word(&mut header, 20, data.len())?;
        set_word(&mut header, 24, packed)?;
        header[28..30].copy_from_slice(if method == LZH { &[2, 1] } else { &[1, 0] });
        let has_long = self.is_type_2 && !Self::is_short(&name);
        let short = if has_long {
            short_name(&name)
        } else {
            name.clone()
        };
        header[38..38 + short.len()].copy_from_slice(&short);
        if self.is_type_2 {
            header.extend_from_slice(&[0, 0, UNKNOWN_ZONE, 0, 0]);
            let mut texts = Vec::new();
            for text in [&name[..if has_long { name.len() } else { 0 }], &folder] {
                header.push(if text.is_empty() {
                    0
                } else {
                    text.len() as u8 + 1
                });
                if !text.is_empty() {
                    texts.extend_from_slice(text);
                    texts.push(0);
                }
            }
            header.extend(texts);
            if self.is_full {
                // System and attributes.
                header.extend_from_slice(&[0; 5]);
                header.push(if version > 0 { 0xC0 } else { 0 });
                header.extend_from_slice(&version.to_le_bytes());
            }
            let fields = (header.len() - TYPE_2_LEN) as u16;
            header[51..53].copy_from_slice(&fields.to_le_bytes());
        }
        let data_at = at + header.len() + LEADER.len();
        set_word(&mut header, 6, data_at + packed)?;
        set_word(&mut header, 10, data_at)?;
        reseal(&mut header, true);
        Ok(header)
    }

    fn check_time(entry: Option<&[u8]>, is_type_2: bool, time: Timestamp) -> Result<Vec<u8>> {
        let zone = entry
            .filter(|entry| entry[4] == 2)
            .map(|entry| entry[53])
            .filter(|&zone| (zone as i8).unsigned_abs() <= MAX_ZONE);
        // Only an entry without a zone can get one, and only a new one does.
        let (local, zone) = match zone {
            Some(zone) if time.local => {
                return Err(unsupported(format!(
                    "expected a UTC time, as the entry states a time zone ({})",
                    zone as i8
                )));
            }
            Some(zone) => (time.seconds - 900 * i64::from(zone as i8), zone),
            None if !time.local && entry.is_none() && is_type_2 => (time.seconds, 0),
            None => {
                let (date, clock) = fields::dos(time)?;
                return Ok([date.to_le_bytes(), clock.to_le_bytes()].concat());
            }
        };
        let (date, clock) = fields::dos(Timestamp::local(local))?;
        Ok([&date.to_le_bytes()[..], &clock.to_le_bytes(), &[zone]].concat())
    }
}

// At the last dot, unless there is nothing before it.
fn split_name(name: &[u8]) -> (&[u8], &[u8]) {
    match name.iter().rposition(|&byte| byte == b'.') {
        Some(at) if at > 0 => (&name[..at], &name[at + 1..]),
        _ => (name, &[]),
    }
}

// Section 4.1: a makeshift for DOS. What does not fit the stem of a name
// without an extension becomes one.
fn short_name(name: &[u8]) -> Vec<u8> {
    let plain = |part: &[u8]| -> Vec<u8> {
        part.iter()
            .map(|&byte| match byte {
                b'.' | b' ' | 0x80.. => b'_',
                other => other,
            })
            .collect()
    };
    let (stem, extension) = split_name(name);
    let (mut stem, mut extension) = (plain(stem), plain(extension));
    if extension.is_empty() && stem.len() > 8 {
        extension = stem.split_off(8);
    }
    stem.truncate(8);
    extension.truncate(3);
    if !extension.is_empty() {
        stem.push(b'.');
        stem.extend(extension);
    }
    stem
}

// Section 3.2. A code then stands for at most `longest` bytes.
fn lzw(plain: &[u8], longest: usize) -> Vec<u8> {
    const CLEAR: usize = 256;
    const END: usize = 257;
    const FIRST: usize = 258;
    const ENTRIES: usize = 8192;

    let mut out = Vec::new();
    let mut held = 0u32;
    let mut count = 0;
    let mut write = |code: usize, width: u32| {
        held |= (code as u32) << count;
        count += width;
        while count >= 8 {
            out.push(held as u8);
            held >>= 8;
            count -= 8;
        }
    };
    let mut strings: HashMap<(usize, u8), usize> = HashMap::new();
    write(CLEAR, 9);
    let mut width = 9;
    // The number that the next string gets, and the entries the decoder has:
    // it makes each one a code later.
    let mut next = FIRST;
    let mut current: Option<(usize, usize)> = None;
    for &byte in plain {
        if let Some((code, length)) = current {
            if length < longest {
                if let Some(&longer) = strings.get(&(code, byte)) {
                    current = Some((longer, length + 1));
                    continue;
                }
            }
            write(code, width);
            if next == 1 << width && width < 13 {
                width += 1;
            }
            if next == ENTRIES {
                write(CLEAR, width);
                strings.clear();
                next = FIRST;
                width = 9;
            } else {
                strings.insert((code, byte), next);
                next += 1;
            }
        }
        current = Some((usize::from(byte), 1));
    }
    if let Some((code, _)) = current {
        write(code, width);
        if next == 1 << width && width < 13 {
            width += 1;
        }
    }
    write(END, width);
    write(0, 7);
    out
}

fn pack(method: u8, plain: &[u8]) -> Option<Vec<u8>> {
    match method {
        STORED => None,
        LZW => {
            let packed = lzw(plain, usize::MAX);
            if plain.len() as u64 / OUTPUT_RATIO < packed.len() as u64 {
                Some(packed)
            } else {
                // Data that shrinks more than readers accept.
                Some(lzw(plain, 1000))
            }
        }
        _ => Some(lzh_encode::lh5_marked(plain)),
    }
}

// Readers limit all output together. Stated sizes can be wrong, so the files that
// stay are unpacked if these are too much. `new` is what the rest takes.
fn check_expansion(bytes: &[u8], untouched: &[&Record], new: usize, len: usize) -> Result<()> {
    let over = || limit_error("archive reader output budget");
    let allowed = OutputBudget::for_input(len, OUTPUT_RATIO).remaining();
    let mut left = usize::try_from(allowed)
        .unwrap_or(usize::MAX)
        .checked_sub(new)
        .ok_or_else(over)?;
    let stated = untouched
        .iter()
        .fold(0usize, |sum, record| sum.saturating_add(record.unpacked));
    if stated <= left {
        return Ok(());
    }
    for record in untouched {
        let item = read_item(bytes, record.span.start).ok_or_else(|| damaged("an entry"))?;
        let limit = record.unpacked.min(left);
        left -= match decode(&item, &bytes[record.data.clone()], limit) {
            Ok(data) => data.len(),
            Err(TOO_LONG) if limit < record.unpacked => return Err(over()),
            // What readers charge for a damaged one.
            Err(_) => limit.min(left / 16),
        };
    }
    Ok(())
}

struct Checksum(u16);

impl Write for Checksum {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 = crc16::arc_update(self.0, bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

enum Contents<'a> {
    // Data and what follows it.
    Kept(Range<usize>),
    New(Payload<'a>, Option<Vec<u8>>),
}

impl Contents<'_> {
    fn write_to(&self, bytes: &[u8], out: &mut dyn Write) -> io::Result<()> {
        match self {
            Self::Kept(range) => out.write_all(&bytes[range.clone()]),
            Self::New(_, Some(packed)) => out.write_all(packed),
            Self::New(payload, None) => payload.write_to(out),
        }
    }
    fn len(&self) -> usize {
        match self {
            Self::Kept(range) => range.len(),
            Self::New(_, Some(packed)) => packed.len(),
            Self::New(payload, None) => payload.len(),
        }
    }
}

struct Part<'a> {
    // Header, and what stands between it and the data.
    head: Vec<u8>,
    contents: Contents<'a>,
    rest: Range<usize>,
    // Old place of a comment behind the last entry, and the length of the header.
    comment: Option<(usize, usize)>,
}

impl ArchiveEditor for ZooEditor {
    fn members(&self) -> Box<dyn Iterator<Item = MemberName<'_>> + '_> {
        Box::new(self.visible.iter().map(|&at| MemberName {
            path: self.records[at].path.as_deref().unwrap_or(""),
            alternate: None,
            directory: false,
            lossless: true,
        }))
    }
    fn key(&self, path: &str) -> String {
        path.to_ascii_lowercase()
    }
    fn validate_add(&self, path: &str) -> Result<()> {
        let refuse = |why| Err(Error::edit(EditErrorKind::InvalidPath, path, why));
        let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
        let (Some(folder), Some(name)) = (self.encode_name(folder), self.encode_name(name)) else {
            return refuse(if self.is_type_2 {
                "names in ZOO archives are Latin-1 without `;` and other special characters"
            } else {
                "names in archives of ZOO 1 use code page 437"
            });
        };
        if self.is_type_2 {
            if folder.len().max(name.len()) > 254 {
                return refuse("folder and name in a ZOO archive have at most 254 bytes each");
            }
        } else if !folder.is_empty() {
            return refuse("archives of ZOO 1.0 to 1.3 have no folders");
        } else if name.len() > 12 {
            return refuse("names in archives of ZOO 1.0 to 1.3 have at most 12 characters");
        }
        Ok(())
    }
    fn validate_add_directory(&self, path: &str) -> Result<()> {
        Err(Error::edit(
            EditErrorKind::UnsupportedMember,
            path,
            "ZOO archives do not store empty folders",
        ))
    }
    fn can_delete(&self, _: usize) -> Result<()> {
        Ok(())
    }

    fn check_attributes(
        &self,
        bytes: &[u8],
        index: Option<usize>,
        attributes: &FileAttributes,
    ) -> Result<FileAttributes> {
        let header = index.map(|index| {
            let record = self.record(index);
            &bytes[record.span.start..record.head_end]
        });
        if let Some(time) = attributes.modified {
            let known = index.and_then(|index| self.record(index).modified);
            if known != Some(time) {
                Self::check_time(header, self.is_type_2, time)?;
            }
        }
        let takes_mode = match header {
            None => self.is_type_2 && self.is_full,
            // Other systems and forms have no known meaning.
            Some(header) => system_at(header).is_some_and(|system| {
                header.len() >= system + 5
                    && (header[system + 2..system + 5] == [0; 3]
                        || (0x40..=0x7F).contains(&header[system + 4]))
            }),
        };
        Ok(FileAttributes {
            modified: None,
            mode: attributes.mode.filter(|_| !takes_mode),
            ..*attributes
        })
    }
    fn set_attributes(
        &self,
        mut archive: Vec<u8>,
        mut edits: AttributeEdits,
        budget: &mut Budget,
    ) -> Result<Vec<u8>> {
        let written = Self::open_limited(&archive, budget)?;
        for &at in &written.visible {
            let record = &written.records[at];
            let Some(path) = &record.path else { continue };
            let Some(attributes) = edits.take(&written, path) else {
                continue;
            };
            let header = &mut archive[record.span.start..record.head_end];
            let was_right = is_sealed(header);
            if let Some(time) = attributes
                .modified
                .filter(|&time| record.modified != Some(time))
            {
                // Of the entries without a zone, only new ones get here with UTC.
                let has_zone = header[4] == 2 && header[53] != UNKNOWN_ZONE;
                let entry = (time.local || has_zone).then_some(&*header);
                let fields = Self::check_time(entry, header[4] == 2, time)?;
                header[14..18].copy_from_slice(&fields[..4]);
                if let Some(&zone) = fields.get(4) {
                    header[53] = zone;
                }
            }
            if let Some(mode) = attributes.mode {
                if let Some(system) = system_at(header) {
                    let field = &mut header[system + 2..system + 5];
                    field[0] = mode as u8;
                    field[1] = (field[1] & 0xFE) | (mode >> 8) as u8;
                    field[2] = (field[2] & 0x3F) | 0x40;
                }
            }
            reseal(header, was_right);
        }
        edits.finish()?;
        Ok(archive)
    }

    fn can_replace(&self, index: usize) -> Result<()> {
        let record = self.record(index);
        if record.method > LZH {
            return Err(Error::edit(
                EditErrorKind::UnsupportedMember,
                record.path.as_deref().unwrap_or(""),
                "unknown ZOO compression method",
            ));
        }
        Ok(())
    }
    fn member(&self, bytes: &[u8], index: usize, limit: u64) -> Result<MemberData> {
        self.can_replace(index)?;
        let record = self.record(index);
        let packed = &bytes[record.data.clone()];
        let crc = le16(bytes, record.span.start + 18);
        if record.method == STORED && Some(crc16::arc(packed)) == crc {
            return Ok(MemberData::Range(record.data.clone()));
        }
        let limit = usize::try_from(limit).unwrap_or(usize::MAX);
        let item = read_item(bytes, record.span.start)
            .ok_or_else(|| Error::invalid_format("invalid ZOO entry"))?;
        match decode(&item, packed, record.unpacked.min(limit)) {
            Ok(data) if Some(crc16::arc(&data)) == crc => Ok(MemberData::Owned(data)),
            Err(TOO_LONG) if limit < record.unpacked => Err(limit_error("decoded ZOO member")),
            _ => Err(Error::invalid_format("damaged ZOO member")),
        }
    }
    fn write(
        &self,
        bytes: &[u8],
        changes: &BTreeMap<usize, Payload<'_>>,
        additions: &[(String, Vec<u8>)],
        deleted: &BTreeSet<usize>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let first = self.records.first().map_or(self.trailer, |r| r.span.start);
        let mut parts: Vec<Part<'_>> = Vec::new();
        let mut at = first;
        let mut work = 0usize;
        let mut untouched = Vec::new();
        let mut member = 0;
        for record in &self.records {
            let index = member;
            member += usize::from(record.path.is_some());
            if record.path.is_some() && deleted.contains(&index) {
                continue;
            }
            // Up to the data, and what follows it.
            let mut head = bytes[record.span.start..record.data.start].to_vec();
            let rest = record.data.end..record.span.end;
            let head_len = record.head_end - record.span.start;
            let was_right = is_sealed(&head[..head_len]);
            let change = changes.get(&index).filter(|_| record.path.is_some());
            let (contents, packed) = match change {
                Some(payload) => {
                    let packed = pack(record.method, &payload.bytes()?);
                    let contents = Contents::New(payload.clone(), packed);
                    let len = contents.len();
                    let mut crc = Checksum(0);
                    payload.write_to(&mut crc)?;
                    head[18..20].copy_from_slice(&crc.0.to_le_bytes());
                    set_word(&mut head, 20, payload.len())?;
                    set_word(&mut head, 24, len)?;
                    work = work.saturating_add(payload.len());
                    (contents, len)
                }
                None => {
                    if record.path.is_some() && record.method <= LZH {
                        untouched.push(record);
                    }
                    let place = record.data.start..record.span.end;
                    (Contents::Kept(place), record.data.len())
                }
            };
            let data_at = at + head.len();
            // The comment before or behind the data.
            let comment = le32(&head, 32).map_or(0, |at| at as usize);
            if comment >= record.data.end && comment <= record.span.end && comment < self.trailer {
                set_word(
                    &mut head,
                    32,
                    data_at + packed + (comment - record.data.end),
                )?;
            } else if (record.span.start..record.data.end).contains(&comment) {
                set_word(&mut head, 32, at + (comment - record.span.start))?;
            }
            let next = data_at + packed + rest.len();
            set_word(&mut head, 6, next)?;
            set_word(&mut head, 10, data_at)?;
            reseal(&mut head[..head_len], was_right);
            let rest = match contents {
                Contents::Kept(_) => 0..0,
                Contents::New(..) => rest,
            };
            parts.push(Part {
                head,
                contents,
                rest,
                // Its place is only known once the rest is.
                comment: (comment >= self.trailer).then_some((comment, head_len)),
            });
            at = next;
        }
        let counts = self.keeps_generations && self.is_full;
        let mut versions: HashMap<String, u16> = HashMap::new();
        if counts && !additions.is_empty() {
            for record in &self.records {
                let last = versions.entry(self.key(&record.plain)).or_default();
                *last = record.version.max(*last);
            }
        }
        for (path, data) in additions {
            let version = if counts {
                let last = versions.get(&self.key(path)).copied();
                last.unwrap_or(0).saturating_add(1)
            } else {
                0
            };
            let packed = pack(self.method, data).filter(|packed| packed.len() < data.len());
            let method = if packed.is_some() {
                self.method
            } else {
                STORED
            };
            let contents = Contents::New(Payload::Slice(data), packed);
            let mut head = self.new_header(path, method, data, contents.len(), at, version)?;
            head.extend_from_slice(LEADER);
            work = work.saturating_add(data.len());
            at += head.len() + contents.len();
            parts.push(Part {
                head,
                contents,
                rest: 0..0,
                comment: None,
            });
        }

        // Everything from the last entry on moves as one.
        let moved = |position: usize| {
            let behind = position.checked_sub(self.trailer)?;
            Some(at + behind)
        };
        let moved_word = |header: &[u8], field| {
            le32(header, field).and_then(|position| moved(position as usize))
        };
        let mut start = bytes[..first].to_vec();
        if first > FLAGS_AT {
            if let Some(to) = moved_word(bytes, COMMENT_AT) {
                set_word(&mut start, COMMENT_AT, to)?;
            }
        }
        let mut tail = bytes[self.trailer..].to_vec();
        let tail_len = header_len(bytes, self.trailer).unwrap_or(0);
        let was_right = is_sealed(&tail[..tail_len]);
        for field in [6, 10, 32] {
            if let Some(to) = moved_word(&tail[..tail_len], field) {
                set_word(&mut tail, field, to)?;
            }
        }
        reseal(&mut tail[..tail_len], was_right);

        let len = at + tail.len();
        let names = |path: &str| 2 * path.len() + 256;
        let names = self.records.iter().map(|record| names(&record.plain));
        let names: usize = names.sum::<usize>()
            + additions
                .iter()
                .map(|(path, _)| 2 * path.len() + 256)
                .sum::<usize>();
        check_expansion(bytes, &untouched, work.saturating_add(names), len)?;

        out.write_all(&start)?;
        for mut part in parts {
            if let Some((comment, head_len)) = part.comment {
                let head = &mut part.head[..head_len];
                let was_right = is_sealed(head);
                set_word(head, 32, moved(comment).unwrap_or(comment))?;
                reseal(head, was_right);
            }
            out.write_all(&part.head)?;
            part.contents.write_to(bytes, out)?;
            out.write_all(&bytes[part.rest])?;
        }
        out.write_all(&tail)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::unlzw;
    use super::*;

    #[test]
    fn lzw_survives_full_tables() {
        let mut seed = 0x2545_F491u32;
        let mut noise = |len: usize, mask: u32| -> Vec<u8> {
            (0..len)
                .map(|_| {
                    seed ^= seed << 13;
                    seed ^= seed >> 17;
                    seed ^= seed << 5;
                    (seed & mask) as u8
                })
                .collect()
        };
        let mut samples = vec![Vec::new(), b"A".to_vec(), vec![0; 20 << 20]];
        for len in [2, 253, 254, 255, 256, 257, 7934, 7935, 7936, 100_000] {
            samples.push(noise(len, 0xFF));
            samples.push(noise(len, 3));
        }
        for plain in samples {
            for longest in [1, 1000, usize::MAX] {
                let packed = lzw(&plain, longest);
                assert!(unlzw(&packed, plain.len()).as_ref() == Ok(&plain));
            }
            let packed = pack(LZW, &plain).unwrap();
            assert!(plain.len() <= (packed.len() + 1) * OUTPUT_RATIO as usize);
        }
    }

    #[test]
    fn short_names_are_made_as_documented() {
        for (name, short) in [
            ("ChangeLog", "ChangeLo.g"),
            ("a_long_name.text", "a_long_n.tex"),
            (".profile", "_profile"),
            ("a.b.c", "a_b.c"),
        ] {
            assert_eq!(short_name(name.as_bytes()), short.as_bytes(), "{name}");
            assert!(!ZooEditor::is_short(name.as_bytes()));
        }
        for name in ["a", "readme.txt", "12345678.123", "Makefile"] {
            assert!(ZooEditor::is_short(name.as_bytes()));
        }
    }
}
