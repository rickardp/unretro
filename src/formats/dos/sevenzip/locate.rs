// The signature header, archives behind a program, and volumes
// (docs/7z/container.md, sections 3, 13 and 14).

use crate::compat::{String, Vec, format};
use crate::error::{Error, Result};
use crate::formats::common::crc32::crc32;
use crate::formats::dos::exe::pe_overlay_range;

use super::header::{HEADER, PACKED_HEADER};

pub(super) const MAGIC: [u8; 6] = [0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C];
pub(super) const START_SIZE: usize = 32;

const CONFIG_START: &[u8] = b";!@Install@!UTF-8!";
const CONFIG_END: &[u8] = b";!@InstallEnd@!";
const MAX_CONFIG: usize = 64 * 1024;
// What looking for an archive may read beyond the size of the file.
const SEARCH_WORK: usize = 64 * 1024 * 1024;

const MAX_VOLUMES: usize = 100_000;

fn field<const N: usize>(data: &[u8], at: usize) -> Option<[u8; N]> {
    data.get(at..)?.first_chunk().copied()
}

fn le32(data: &[u8], at: usize) -> Option<u32> {
    field(data, at).map(u32::from_le_bytes)
}

fn le64(data: &[u8], at: usize) -> Option<u64> {
    field(data, at).map(u64::from_le_bytes)
}

// The 32 bytes at the start of an archive.
pub(super) struct Start {
    pub(super) major: u8,
    pub(super) is_intact: bool,
    // Never filled in, as the archive was not finished.
    pub(super) is_blank: bool,
    // Of the next header, counted from the end of these bytes.
    pub(super) offset: u64,
    pub(super) size: u64,
    pub(super) digest: u32,
}

impl Start {
    pub(super) fn read(data: &[u8]) -> Option<Self> {
        let start = data.get(..START_SIZE).filter(|it| it.starts_with(&MAGIC))?;
        Some(Self {
            major: start[6],
            is_intact: le32(start, 8)? == crc32(&start[12..]),
            is_blank: start[8..].iter().all(|&byte| byte == 0),
            offset: le64(start, 12)?,
            size: le64(start, 20)?,
            digest: le32(start, 28)?,
        })
    }

    // Where the archive ends.
    fn len(&self) -> Option<u64> {
        (START_SIZE as u64)
            .checked_add(self.offset)?
            .checked_add(self.size)
    }

    // The next header in `archive`, unless it does not hold all of it.
    pub(super) fn header<'a>(&self, archive: &'a [u8]) -> Option<&'a [u8]> {
        let end = usize::try_from(self.len()?).ok()?;
        archive.get(end - self.size as usize..end)
    }
}

/// Check if data is a 7z archive. The first volume of a set is one as well.
#[must_use]
pub fn is_sevenzip_archive(data: &[u8]) -> bool {
    data.starts_with(&MAGIC)
}

/// Check if data is a program with a 7z archive directly behind it.
#[must_use]
pub fn is_sevenzip_self_extractor(data: &[u8]) -> bool {
    behind_program(data).is_some()
}

/// Check if data is a program with a 7z archive anywhere in or behind it.
#[must_use]
pub fn is_embedded_sevenzip_archive(data: &[u8]) -> bool {
    search(data).is_some()
}

/// Check if data is a program with a 7z archive that holds the bytes in `range`,
/// such as an archive of another format stored in it.
#[cfg(feature = "common")]
#[must_use]
pub fn is_within_sevenzip_archive(data: &[u8], range: &core::ops::Range<usize>) -> bool {
    let holds = |at: usize| {
        let len = Start::read(&data[at..])?.len()?;
        let end = usize::try_from(len).ok()?.checked_add(at)?;
        Some(at < range.start && range.end <= end)
    };
    find(data).and_then(holds).unwrap_or(false)
}

// Where the archive in a self-extractor starts.
pub(super) fn find(data: &[u8]) -> Option<usize> {
    behind_program(data).or_else(|| search(data))
}

fn behind_program(data: &[u8]) -> Option<usize> {
    let end = program_end(data)?;
    let rest = data.get(end..)?;
    let mut work = usize::MAX;
    if is_valid(rest, true, &mut work) {
        return Some(end);
    }
    let blank = |data: &[u8]| {
        data.iter()
            .take(16)
            .take_while(|byte| matches!(byte, b'\r' | b'\n' | 0xEF | 0xBB | 0xBF))
            .count()
    };
    let config = &rest[blank(rest)..rest.len().min(MAX_CONFIG)];
    if !config.starts_with(CONFIG_START) {
        return None;
    }
    let len = config
        .windows(CONFIG_END.len())
        .position(|text| text == CONFIG_END)?
        + CONFIG_END.len();
    let at = data.len() - rest.len() + blank(rest) + len;
    let at = at + blank(&data[at..]);
    is_valid(&data[at..], true, &mut work).then_some(at)
}

fn search(data: &[u8]) -> Option<usize> {
    if !is_program(data) {
        return None;
    }
    let end = program_end(data).unwrap_or(0).min(data.len());
    let mut work = data.len().saturating_add(SEARCH_WORK);
    let mut find = |from: usize, to: usize| {
        let mut at = from;
        while let Some(next) = data[at..to].iter().position(|&byte| byte == MAGIC[0]) {
            at += next;
            if data[at..].starts_with(&MAGIC) && is_valid(&data[at..], false, &mut work) {
                return Some(at);
            }
            at += 1;
        }
        None
    };
    find(end, data.len()).or_else(|| find(0, end))
}

// Whether an archive that can be listed starts here. Checking the header is
// paid for with `work`.
fn is_valid(data: &[u8], may_be_empty: bool, work: &mut usize) -> bool {
    let Some(start) = Start::read(data).filter(|it| it.major == 0 && it.is_intact) else {
        return false;
    };
    if start.size == 0 {
        return may_be_empty && start.offset == 0 && start.digest == 0;
    }
    let Some(header) = start.header(data) else {
        return false;
    };
    let Some(left) = work.checked_sub(header.len()) else {
        return false;
    };
    *work = left;
    matches!(u64::from(header[0]), HEADER | PACKED_HEADER) && crc32(header) == start.digest
}

fn is_program(data: &[u8]) -> bool {
    data.starts_with(b"MZ") || data.starts_with(b"#!") || program_end(data).is_some()
}

// Where the program that `data` begins with ends, for formats that say so.
fn program_end(data: &[u8]) -> Option<usize> {
    let end = match field::<4>(data, 0)? {
        [b'M', b'Z', ..] => return pe_overlay_range(data).map(|range| range.start),
        [0x7F, b'E', b'L', b'F'] => elf_end(data)?,
        [0xCE | 0xCF, 0xFA, 0xED, 0xFE] => mach_end(data)?,
        [0xCA, 0xFE, 0xBA, 0xBE | 0xBF] => mach_parts_end(data)?,
        _ => return None,
    };
    usize::try_from(end).ok().filter(|&end| end <= data.len())
}

fn elf_end(data: &[u8]) -> Option<u64> {
    let wide = match data.get(4)? {
        1 => false,
        2 => true,
        _ => return None,
    };
    let big = data.get(5) == Some(&2);
    let short = |at: usize| {
        field(data, at).map(|raw| {
            u64::from(if big {
                u16::from_be_bytes(raw)
            } else {
                u16::from_le_bytes(raw)
            })
        })
    };
    let word = |at: usize| {
        if wide {
            field(data, at).map(if big {
                u64::from_be_bytes
            } else {
                u64::from_le_bytes
            })
        } else {
            let raw = field(data, at);
            raw.map(if big {
                u32::from_be_bytes
            } else {
                u32::from_le_bytes
            })
            .map(u64::from)
        }
    };
    let (segments, sections, sizes, place, len) = if wide {
        (32, 40, 54, 8, 32)
    } else {
        (28, 32, 42, 4, 16)
    };
    let table = |offset: usize, size: usize| {
        let (at, each, count) = (word(offset)?, short(size)?, short(size + 2)?);
        Some((at, each, count, at.checked_add(each * count)?))
    };
    let (at, each, count, mut end) = table(segments, sizes)?;
    end = end.max(table(sections, sizes + 4)?.3);
    for index in 0..count {
        let segment = usize::try_from(at.checked_add(index * each)?).ok()?;
        let start = word(segment.checked_add(place)?)?;
        end = end.max(start.checked_add(word(segment.checked_add(len)?)?)?);
    }
    Some(end)
}

fn mach_end(data: &[u8]) -> Option<u64> {
    const SEGMENT: u32 = 1;
    const WIDE_SEGMENT: u32 = 0x19;
    let mut at = if data[0] == 0xCF { 32 } else { 28 };
    let mut end = 0;
    for _ in 0..le32(data, 16)?.min(0xFFFF) {
        let command = data.get(at..)?;
        let size = usize::try_from(le32(command, 4)?).ok()?;
        let last = match le32(command, 0)? {
            SEGMENT => u64::from(le32(command, 32)?) + u64::from(le32(command, 36)?),
            WIDE_SEGMENT => le64(command, 40)?.checked_add(le64(command, 48)?)?,
            _ => 0,
        };
        end = end.max(last);
        if size < 8 {
            return None;
        }
        at = at.checked_add(size)?;
    }
    (end > 0).then_some(end)
}

// Programs for several processors in one file. Java classes begin like them,
// with a version number in place of the count.
fn mach_parts_end(data: &[u8]) -> Option<u64> {
    const MAX_PARTS: u32 = 30;
    let big32 = |at: usize| field(data, at).map(u32::from_be_bytes);
    let big64 = |at: usize| field(data, at).map(u64::from_be_bytes);
    let wide = data[3] == 0xBF;
    let count = big32(4).filter(|count| (1..=MAX_PARTS).contains(count))?;
    (0..count as usize)
        .map(|index| {
            if wide {
                let at = 8 + 32 * index;
                big64(at + 8)?.checked_add(big64(at + 16)?)
            } else {
                let at = 8 + 20 * index;
                Some(u64::from(big32(at + 8)?) + u64::from(big32(at + 12)?))
            }
        })
        .try_fold(0, |end, part| Some(part?.max(end)))
}

// `x.7z.001`: what comes before the number, the number, and its digits.
fn volume_name(name: &str) -> Option<(&str, usize, usize)> {
    let (base, digits) = name.rsplit_once('.')?;
    let is_number = digits.len() >= 2 && digits.bytes().all(|byte| byte.is_ascii_digit());
    if base.is_empty() || !is_number {
        return None;
    }
    Some((base, digits.parse().ok()?, digits.len()))
}

/// Position of a later volume whose first one exists.
#[must_use]
pub fn volume_position(name: &str, data: &[u8], has_file: &dyn Fn(&str) -> bool) -> Option<usize> {
    let (base, number, width) = volume_name(name)?;
    // Volumes have no signature. Unless the name says enough, take binary
    // data only.
    let is_named = [".7z", ".exe"].iter().any(|ending| {
        base.len()
            .checked_sub(ending.len())
            .and_then(|at| base.get(at..))
            .is_some_and(|end| end.eq_ignore_ascii_case(ending))
    });
    let is_volume = is_named || data.iter().take(64).any(|&byte| byte >= 0x80);
    // Numbers that outgrow their digits have more of them.
    let has_first = || {
        (2..=width.min(3))
            .rev()
            .any(|width| has_file(&format!("{base}.{:0width$}", 1)))
    };
    (number > 1 && is_volume && has_first()).then(|| number - 1)
}

/// The whole archive that `data`, the volume called `name`, begins, and the
/// names of the other volumes; `None` if it is not one of several.
///
/// # Errors
///
/// Fails if a volume is missing: the list of files is in the last one.
pub fn join_volumes(
    data: &[u8],
    name: &str,
    sibling: &dyn Fn(&str) -> Option<Vec<u8>>,
) -> Result<Option<(Vec<u8>, Vec<String>)>> {
    let Some((base, 1, width)) = volume_name(name) else {
        return Ok(None);
    };
    // 7-Zip leaves the program out of the volumes, so what is in one is whole.
    if !data.starts_with(&MAGIC[..data.len().min(MAGIC.len())]) {
        return Ok(None);
    }
    let mut joined = Vec::new();
    let mut names = Vec::new();
    loop {
        let archive = if names.is_empty() { data } else { &joined };
        if let Some(start) = Start::read(archive) {
            if !start.is_intact || start.len().is_none_or(|len| len <= archive.len() as u64) {
                break;
            }
        }
        let next = format!("{base}.{:0width$}", names.len() + 2);
        let part = Some(names.len())
            .filter(|&count| count < MAX_VOLUMES)
            .and_then(|_| sibling(&next))
            .ok_or_else(|| {
                Error::invalid_format(format!("7z: volume '{next}' is missing or too large"))
            })?;
        if names.is_empty() {
            append(&mut joined, data)?;
        }
        append(&mut joined, &part)?;
        names.push(next);
    }
    Ok((!names.is_empty()).then_some((joined, names)))
}

fn append(joined: &mut Vec<u8>, part: &[u8]) -> Result<()> {
    joined
        .try_reserve(part.len())
        .map_err(|_| Error::decompression("7z: cannot allocate the joined volumes"))?;
    joined.extend_from_slice(part);
    Ok(())
}
