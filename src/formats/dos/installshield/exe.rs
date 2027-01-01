//! `InstallShield` self-extracting installer reader.
//!
//! Written from the format description in `docs/installshield/setup-exe.md`.

mod locate;

use crate::compat::{Cow, String, Vec, format};
use crate::error::{Error, Result};
use crate::formats::common::crc32::crc32;
use crate::formats::common::inflate::inflate;
use crate::formats::dos::cab::CabContainer;
use crate::formats::dos::exe::pe_overlay_range;
use crate::{Container, ContainerFormat, ContainerInfo, Entry, Timestamp};

use super::z::{
    Decoded, Listing, Member, Members, OVER_BUDGET, clean_path, copy_of, decode_name, le16, le32,
    le32_size, slice,
};
use locate::{Kind, Package, TABLE_HEADER, locate, narrow_record, wide_record};

const MAX_NAME: usize = 260;

// Fixed part of a record of an `InstallShield` table.
const TABLE_RECORD: usize = 312;
// The same for an `ISSetupStream` table, and what type 4 adds to it.
const STREAM_RECORD: usize = 24;
const STREAM_RECORD_EXTRA: usize = 24;

const FLAG_ENCODED: u32 = 2;
const FLAG_KEY_RESTARTS: u32 = 4;
const KEY_RESTART: usize = 1024;

const ENCRYPTED: &str = "is encrypted, which is not supported";
const WRONG_CRC: &str = "fails its CRC check";
const OUT_OF_BOUNDS: &str = "extends past the end of the installer";

/// Check if data is an `InstallShield` self-extracting installer.
#[must_use]
pub fn is_installshield_exe(data: &[u8]) -> bool {
    locate(data).is_some()
}

/// Position of the file `name` in a set that another file, which `has_file`
/// finds, is read through; `None` for a file to be opened on its own.
#[must_use]
pub fn volume_position(
    _name: &str,
    _data: &[u8],
    _has_file: &dyn Fn(&str) -> bool,
) -> Option<usize> {
    None
}

// =============================================================================
// Tables behind PE programs
// =============================================================================

// Undoes the encoding of `data` with the key made from `name`.
fn decode_by_name(data: &mut [u8], name: &[u8], flags: u32) {
    if flags & FLAG_ENCODED == 0 || name.is_empty() {
        return;
    }
    let key: Vec<u8> = name
        .iter()
        .zip([0x13, 0x35, 0x86, 0x07].iter().cycle())
        .map(|(byte, mask)| byte ^ mask)
        .collect();
    let restart = if flags & FLAG_KEY_RESTARTS == 0 {
        data.len().max(1)
    } else {
        KEY_RESTART
    };
    for run in data.chunks_mut(restart) {
        for (byte, key) in run.iter_mut().zip(key.iter().cycle()) {
            *byte = !(byte.rotate_left(4) ^ key);
        }
    }
}

fn adler32(data: &[u8]) -> u32 {
    let (mut low, mut high) = (1u32, 0u32);
    // The longest run that cannot overflow `high`.
    for run in data.chunks(5552) {
        for &byte in run {
            low += u32::from(byte);
            high += low;
        }
        low %= 65521;
        high %= 65521;
    }
    (high << 16) | low
}

fn unzlib(stream: &[u8], limit: usize) -> Decoded<Vec<u8>> {
    const DAMAGED: &str = "has damaged compressed data";
    let (&[method, flags], body) = stream.split_first_chunk::<2>().ok_or(DAMAGED)?;
    let check = u16::from_be_bytes([method, flags]);
    if method & 15 != 8 || check % 31 != 0 || flags & 0x20 != 0 {
        return Err(DAMAGED);
    }
    let size_hint = (body.len() as u64).saturating_mul(4);
    let inflated = inflate(body, size_hint, limit as u64).map_err(|error| {
        if error.message().is_some_and(|m| m.ends_with("size limit")) {
            OVER_BUDGET
        } else {
            DAMAGED
        }
    })?;
    let sum = body
        .get(inflated.consumed..)
        .and_then(|rest| rest.first_chunk())
        .ok_or("has truncated compressed data")?;
    if u32::from_be_bytes(*sum) != adler32(&inflated.data) {
        return Err("fails its Adler-32 check");
    }
    Ok(inflated.data)
}

struct Encoding<'a> {
    key: &'a [u8],
    flags: u32,
    zlib: u16,
}

fn read_encoded(
    stored: &[u8],
    encoding: &Encoding<'_>,
    listing: &mut Listing,
) -> Decoded<(Vec<u8>, &'static str)> {
    if encoding.key.is_empty() {
        return Err("has no name");
    }
    if encoding.zlib > 1 {
        return Err("uses an unsupported compression method");
    }
    listing.charge(stored.len())?;
    let mut data = copy_of(stored)?;
    decode_by_name(&mut data, encoding.key, encoding.flags);
    if encoding.zlib == 0 {
        return Ok((data, "stored"));
    }
    let out = unzlib(&data, listing.allowance())?;
    listing.charge(out.len())?;
    Ok((out, "deflate"))
}

fn add(listing: &mut Listing, path: String, read: Decoded<(Vec<u8>, &'static str)>) {
    match read {
        Ok((data, method)) => listing.add(Member {
            path,
            data,
            method,
            modified: None,
        }),
        Err(why) => listing.skip(&path, why),
    }
}

fn read_table(data: &[u8], listing: &mut Listing) {
    let count = le16(data, 14).unwrap_or(0);
    let mut at = TABLE_HEADER;
    for index in 0..count {
        let Some(record) = slice(data, at, TABLE_RECORD) else {
            missing_files(listing, usize::from(count - index));
            return;
        };
        let name = &record[..MAX_NAME];
        let name = name.split(|&byte| byte == 0).next().unwrap_or(name);
        let path = clean_path(&decode_name(name));
        let encoding = Encoding {
            key: name,
            flags: le32(record, 260).unwrap_or(0),
            zlib: le16(record, 280).unwrap_or(0),
        };
        let size = le32_size(record, 268).unwrap_or(usize::MAX);
        let Some(stored) = slice(data, at + TABLE_RECORD, size) else {
            listing.skip(&path, OUT_OF_BOUNDS);
            if count - index > 1 {
                missing_files(listing, usize::from(count - index - 1));
            }
            return;
        };
        let read = read_encoded(stored, &encoding, listing);
        add(listing, path, read);
        at += TABLE_RECORD + size;
    }
}

fn missing_files(listing: &mut Listing, count: usize) {
    listing.note(|| format!("the last {count} files of the installer are missing"));
}

fn read_stream(data: &[u8], listing: &mut Listing) -> Result<()> {
    let count = le16(data, 14).unwrap_or(0);
    let extra = match le32(data, 16) {
        Some(0..=3) => 0,
        Some(4) => STREAM_RECORD_EXTRA,
        kind => {
            return Err(Error::unsupported(format!(
                "InstallShield setup stream of type {}",
                kind.unwrap_or(0)
            )));
        }
    };
    let mut at = TABLE_HEADER;
    for index in 0..count {
        let name_at = at + STREAM_RECORD + extra;
        let record = slice(data, at, STREAM_RECORD).and_then(|record| {
            let len = le32_size(record, 0)?;
            let valid = len % 2 == 0 && (2..=2 * MAX_NAME).contains(&len);
            Some((record, slice(data, name_at, len).filter(|_| valid)?))
        });
        let Some((record, name)) = record else {
            missing_files(listing, usize::from(count - index));
            return Ok(());
        };
        let name_len = name.len();
        let name = locate::decode_wide(locate::wide_units(name));
        let path = clean_path(&name);
        let encoding = Encoding {
            key: name.as_bytes(),
            flags: le32(record, 4).unwrap_or(0),
            zlib: le16(record, 22).unwrap_or(0),
        };
        let size = le32_size(record, 10).unwrap_or(usize::MAX);
        let Some(stored) = slice(data, name_at + name_len, size) else {
            listing.skip(&path, OUT_OF_BOUNDS);
            if count - index > 1 {
                missing_files(listing, usize::from(count - index - 1));
            }
            return Ok(());
        };
        let read = read_encoded(stored, &encoding, listing);
        add(listing, path, read);
        at = name_at + name_len + size;
    }
    Ok(())
}

fn read_plain(data: &[u8], wide: bool, listing: &mut Listing) {
    let (mut at, mut left) = if wide { (4, le32(data, 0)) } else { (0, None) };
    while at < data.len() && left != Some(0) {
        let rest = &data[at..];
        let Some(record) = (if wide {
            wide_record(rest)
        } else {
            narrow_record(rest)
        }) else {
            break;
        };
        let read = listing
            .charge(record.data.len())
            .and_then(|()| copy_of(record.data))
            .map(|data| (data, "stored"));
        add(listing, clean_path(&record.path), read);
        at += record.len;
        left = left.map(|left| left - 1);
    }
    match left {
        Some(0) => {}
        Some(left) => missing_files(listing, left as usize),
        // Up to 7 zeros align a signature block.
        None if data[at..].len() < 8 && data[at..].iter().all(|&byte| byte == 0) => {}
        None => listing.note(|| format!("the file record at {at} of the table is damaged")),
    }
}

// =============================================================================
// 16-bit archive
// =============================================================================

// Undoes the name cipher of the 16-bit archive.
fn decode_ne_text(raw: &[u8]) -> Vec<u8> {
    const KEY: [u8; 8] = [0xB3, 0xF2, 0xEA, 0x1F, 0xAA, 0x27, 0x66, 0x13];
    raw.iter()
        .enumerate()
        .map(|(at, byte)| {
            let at = at % 8;
            (byte ^ KEY[7 - at]).rotate_right(7 - at as u32) ^ KEY[at]
        })
        .collect()
}

// The name in the archive for the full path on the packager's computer.
fn ne_name<'a>(name: &'a [u8], source: &[u8]) -> &'a [u8] {
    let inside = name
        .split_at_checked(source.len())
        .filter(|(start, rest)| {
            !source.is_empty() && !rest.is_empty() && start.eq_ignore_ascii_case(source)
        })
        .map(|(_, rest)| rest);
    inside.unwrap_or_else(|| last_component(name))
}

fn last_component(name: &[u8]) -> &[u8] {
    name.rsplit(|&byte| byte == b'\\').next().unwrap_or(name)
}

// The packed data, size and CRC-32 of the only entry of the ZIP file `data`,
// if that is a deflated file called `name`.
fn wrapped_entry<'a>(data: &'a [u8], name: &[u8]) -> Option<(&'a [u8], usize, u32)> {
    const END_SIZE: usize = 22;
    if !data.starts_with(b"PK\x03\x04") {
        return None;
    }
    let last = data.len().checked_sub(END_SIZE)?;
    let end = (last.saturating_sub(0xFFFF)..=last)
        .rev()
        .map(|at| &data[at..])
        .find(|end| end.starts_with(b"PK\x05\x06"))?;
    if le16(end, 8)? != 1 || le16(end, 10)? != 1 {
        return None;
    }
    let central = data.get(le32_size(end, 16)?..)?;
    let entry_name = slice(central, 46, usize::from(le16(central, 28)?))?;
    let encrypted = le16(central, 8)? & 1 != 0;
    if !central.starts_with(b"PK\x01\x02")
        || encrypted
        || le16(central, 10)? != 8
        || !entry_name.eq_ignore_ascii_case(name)
    {
        return None;
    }
    let local = data.get(le32_size(central, 42)?..)?;
    if !local.starts_with(b"PK\x03\x04") {
        return None;
    }
    let start = 30 + usize::from(le16(local, 26)?) + usize::from(le16(local, 28)?);
    let packed = slice(local, start, le32_size(central, 20)?)?;
    Some((packed, le32_size(central, 24)?, le32(central, 16)?))
}

fn read_ne_data(
    stored: &[u8],
    name: &[u8],
    listing: &mut Listing,
) -> Decoded<(Vec<u8>, &'static str)> {
    if let Some((packed, size, crc)) = wrapped_entry(stored, name) {
        if size > listing.allowance() {
            return Err(OVER_BUDGET);
        }
        if let Ok(inflated) = inflate(packed, size as u64, size as u64) {
            listing.charge(inflated.data.len())?;
            if inflated.data.len() == size && crc32(&inflated.data) == crc {
                return Ok((inflated.data, "deflate"));
            }
        }
    }
    listing.charge(stored.len())?;
    Ok((copy_of(stored)?, "stored"))
}

fn read_ne(data: &[u8], info: &locate::NeInfo, listing: &mut Listing) {
    let source = info.source.map_or_else(Vec::new, |raw| {
        let mut text = decode_ne_text(raw);
        let len = text.iter().position(|&byte| byte == 0);
        text.truncate(len.unwrap_or(text.len()));
        text
    });
    let mut at = info.first;
    for index in 0..info.count {
        let record = (|| {
            let name_len = le32_size(data, at)?;
            let name = slice(data, at + 4, name_len)?;
            let after = at + 4 + name_len;
            let fields = slice(data, after, 8)?;
            let valid = (1..=MAX_NAME).contains(&name_len);
            valid.then_some((name, fields, after + 8))
        })();
        let Some((name, fields, start)) = record else {
            missing_files(listing, (info.count - index) as usize);
            return;
        };
        let full = decode_ne_text(name);
        let path = clean_path(&decode_name(ne_name(&full, &source)));
        let stored = le32_size(fields, 4).and_then(|size| slice(data, start, size));
        let Some(stored) = stored else {
            listing.skip(&path, OUT_OF_BOUNDS);
            if info.count - index > 1 {
                missing_files(listing, (info.count - index - 1) as usize);
            }
            return;
        };
        match read_ne_data(stored, last_component(&full), listing) {
            Ok((data, method)) => listing.add(Member {
                path,
                data,
                method,
                modified: le16(fields, 0)
                    .zip(le16(fields, 2))
                    .and_then(|(date, time)| Timestamp::from_dos(date, time)),
            }),
            Err(why) => listing.skip(&path, why),
        }
        at = start + stored.len();
    }
}

// =============================================================================
// PackageForTheWeb
// =============================================================================

fn decode_settings(raw: &[u8], old: bool) -> Vec<u8> {
    raw.iter()
        .zip((b'a'..=b'z').cycle())
        .map(|(&byte, letter)| if old { byte } else { !byte.rotate_left(4) } ^ letter)
        .collect()
}

#[derive(Default)]
struct Settings {
    password: bool,
    crc: Option<u32>,
}

// `None` if the items do not end where the settings do.
fn read_settings(settings: &[u8]) -> Option<Settings> {
    let mut found = Settings::default();
    let mut at = 8;
    while at < settings.len() {
        let tag = settings[at];
        at += match tag {
            0x80.. => 2,
            0x12 => {
                found.crc = Some(le32(settings, at + 1)?);
                5
            }
            _ => {
                found.password |= tag == 0x0C;
                3 + usize::from(le16(settings, at + 1)?)
            }
        };
    }
    (at == settings.len()).then_some(found)
}

// The Microsoft cabinet in `data`, the area behind the program, or why it
// cannot be read.
fn web_cabinet(data: &[u8], old: bool) -> Decoded<&[u8]> {
    const DAMAGED: &str = "has damaged settings";
    let len = le32_size(data, 0).ok_or(DAMAGED)?;
    let settings = decode_settings(slice(data, 4, len).ok_or("is truncated")?, old);
    let size = le32_size(&settings, 4).ok_or(DAMAGED)?;
    let found = read_settings(&settings).ok_or(DAMAGED)?;
    if found.password {
        return Err(ENCRYPTED);
    }
    let cabinet = slice(data, 4 + len, size).ok_or("is truncated")?;
    if found.crc.is_some_and(|crc| crc != crc32(cabinet)) {
        return Err(WRONG_CRC);
    }
    Ok(cabinet)
}

// The cabinets that a search finds in `file`, where the one that belongs there
// cannot be read for the reason `why`.
fn other_cabinets(
    file: &[u8],
    why: &str,
    prefix: &str,
    depth: u32,
    name: &str,
) -> Option<CabContainer> {
    // A cabinet that is encrypted or has the wrong checksum must not be found.
    let searched = if why == ENCRYPTED || why == WRONG_CRC {
        let end = pe_overlay_range(file)?.start;
        &file[..end]
    } else {
        file
    };
    CabContainer::from_bytes_with_siblings(searched, prefix.into(), depth, name, &|_| None).ok()
}

// =============================================================================
// Container
// =============================================================================

enum Contents {
    Files(Members),
    Cabinet(CabContainer),
}

/// Read-only `InstallShield` self-extracting installer.
pub struct InstallShieldExeContainer {
    prefix: String,
    contents: Contents,
    // Why `contents` is not the cabinet that belongs there.
    problem: Option<String>,
    consumed: Vec<String>,
}

impl InstallShieldExeContainer {
    /// Open the archive in `data`, which is called `name`. `sibling` is asked
    /// for the other files of the set by name, in the same directory as `name`.
    ///
    /// # Errors
    ///
    /// Fails if `data` is not an `InstallShield` self-extracting installer, if
    /// the cabinet in it cannot be opened, or if `depth` is zero.
    pub fn from_bytes_with_siblings(
        data: &[u8],
        prefix: String,
        depth: u32,
        name: &str,
        _sibling: &dyn Fn(&str) -> Option<Vec<u8>>,
    ) -> Result<Self> {
        if depth == 0 {
            return Err(Error::MaxDepthExceeded);
        }
        let file = data;
        let Package { kind, data } =
            locate(data).ok_or_else(|| Error::invalid_format("Not an InstallShield installer"))?;
        let mut listing = Listing::new(data.len());
        let mut cabinet = None;
        let mut problem = None;
        match kind {
            Kind::Ne(info) => read_ne(data, &info, &mut listing),
            Kind::Table => read_table(data, &mut listing),
            Kind::Stream => read_stream(data, &mut listing)?,
            Kind::Plain { wide } => read_plain(data, wide, &mut listing),
            Kind::Web { old } => match web_cabinet(data, old) {
                Ok(bytes) => {
                    cabinet = Some(CabContainer::from_bytes_with_siblings(
                        bytes,
                        prefix.clone(),
                        depth,
                        name,
                        &|_| None,
                    )?);
                }
                Err(why) => {
                    let text = format!("the cabinet in the installer {why}");
                    // The mark of early versions is not proof enough to hide
                    // what a search would find.
                    if old {
                        cabinet = other_cabinets(file, why, &prefix, depth, name);
                    }
                    if cabinet.is_some() {
                        problem = Some(text);
                    } else {
                        listing.note(|| text);
                    }
                }
            },
        }
        Ok(Self {
            prefix,
            contents: cabinet.map_or_else(|| Contents::Files(listing.finish()), Contents::Cabinet),
            problem,
            consumed: Vec::new(),
        })
    }

    // Names, as passed to `sibling`, of the files that were used.
    pub(crate) fn consumed_siblings(&self) -> &[String] {
        &self.consumed
    }
}

impl Container for InstallShieldExeContainer {
    fn prefix(&self) -> &str {
        &self.prefix
    }

    fn visit(&self, visitor: &mut dyn FnMut(&Entry<'_>) -> Result<bool>) -> Result<()> {
        match &self.contents {
            Contents::Files(files) => files.visit(&self.prefix, visitor),
            Contents::Cabinet(cabinet) => cabinet.visit(visitor),
        }
    }

    fn skipped_entries(&self) -> Option<String> {
        match &self.contents {
            Contents::Files(files) => files.skipped.clone(),
            Contents::Cabinet(cabinet) => {
                let problems = [self.problem.clone(), cabinet.skipped_entries()];
                let problems: Vec<String> = problems.into_iter().flatten().collect();
                (!problems.is_empty()).then(|| problems.join("; "))
            }
        }
    }

    fn info(&self) -> ContainerInfo {
        ContainerInfo {
            path: self.prefix.clone(),
            format: ContainerFormat::InstallShieldExe,
            entry_count: match &self.contents {
                Contents::Files(files) => Some(files.len()),
                Contents::Cabinet(cabinet) => cabinet.info().entry_count,
            },
        }
    }

    fn get_file(&self, path: &str) -> Option<&[u8]> {
        match &self.contents {
            Contents::Files(files) => files.get(path),
            Contents::Cabinet(cabinet) => cabinet.get_file(path),
        }
    }

    // A cabinet decodes its files on demand.
    fn read_file(&self, path: &str) -> Option<Cow<'_, [u8]>> {
        match &self.contents {
            Contents::Files(files) => files.get(path).map(Cow::Borrowed),
            Contents::Cabinet(cabinet) => cabinet.read_file(path),
        }
    }

    fn has_file(&self, path: &str) -> bool {
        match &self.contents {
            Contents::Files(files) => files.get(path).is_some(),
            Contents::Cabinet(cabinet) => cabinet.has_file(path),
        }
    }

    fn replay_matches(&self, path: &str, data: &[u8]) -> bool {
        match &self.contents {
            Contents::Files(files) => files
                .get(path)
                .is_some_and(|stored| core::ptr::eq(stored, data)),
            Contents::Cabinet(cabinet) => cabinet.replay_matches(path, data),
        }
    }

    fn read_cue_file(&self, sheet: &str, name: &str, limit: u64) -> Option<Cow<'_, [u8]>> {
        match &self.contents {
            Contents::Files(files) => {
                let path = match sheet.rsplit_once('/') {
                    Some((directory, _)) => format!("{directory}/{name}"),
                    None => String::from(name),
                };
                let data = files.get(&path)?;
                (data.len() as u64 <= limit).then_some(Cow::Borrowed(data))
            }
            Contents::Cabinet(cabinet) => cabinet.read_cue_file(sheet, name, limit),
        }
    }
}

#[cfg(test)]
mod tests;
