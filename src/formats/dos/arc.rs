//! The ARC family: SEA `ARC`, `PKARC`, NoGate `PAK` and RISC OS `Spark`, also
//! behind a DOS program.
//!
//! Written from the format specification in `docs/arc/`; section numbers refer
//! to it.

mod codecs;
#[cfg(feature = "edit")]
pub(crate) mod edit;

use crate::compat::{FastMap, String, Vec, format, vec};
use crate::error::{Error, Result};
use crate::format::ContainerFormat;
use crate::formats::common::crc16;
use crate::formats::common::program::{mz_image_end, starts_other_archive};
use crate::formats::members::{Member, MemberList, Members};
use crate::{Metadata, Timestamp, sanitize_path_component};

use super::arj::decode_cp437;
use super::listing::{OVER_BUDGET, le16, le32, le32_size, slice};
use codecs::{Hash, Method};

const MARK: u8 = 0x1A;
// Enough headers in a row to be sure.
const MAX_PROBED: usize = 64;
// How far from the end of a program its archive may start.
const REACH: usize = 512;
const MAX_PROGRAMS: usize = 4;
const MAX_COM_STUB: usize = 16 * 1024;

const INFORMATION: core::ops::RangeInclusive<u8> = 20..=22;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Evidence {
    // The chain reaches an end mark.
    Strong,
    // It breaks off, but not at once.
    Weak,
}

/// Whether `data` starts with an ARC archive. One that breaks off is only
/// taken for one if `name` has a fitting extension.
#[must_use]
pub fn is_arc_archive(name: &str, data: &[u8]) -> bool {
    is_accepted(name, walk(data, false))
}

fn is_accepted(name: &str, evidence: Option<Evidence>) -> bool {
    match evidence {
        Some(Evidence::Strong) => true,
        Some(Evidence::Weak) => has_own_extension(name),
        None => false,
    }
}

/// Whether `data` is a DOS program with an ARC archive behind it. A `.com`
/// program has no other sign than that extension of `name`.
#[must_use]
pub fn is_arc_self_extractor(name: &str, data: &[u8]) -> bool {
    self_extractor(name, data).is_some()
}

// Offset of the first header.
pub(crate) fn find_archive(name: &str, data: &[u8]) -> Option<usize> {
    if is_arc_archive(name, data) {
        return Some(0);
    }
    self_extractor(name, data)
}

fn has_own_extension(name: &str) -> bool {
    ["arc", "ark", "pak", "spk", "sdn"]
        .iter()
        .any(|extension| has_extension(name, extension))
}

fn has_extension(name: &str, extension: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(_, found)| found.eq_ignore_ascii_case(extension))
}

fn is_named_pak(name: &str) -> bool {
    ["pak", "sdn"]
        .iter()
        .any(|extension| has_extension(name, extension))
}

// How far behind a break in the chain it may go on. Transfers have doubled
// blocks inside members.
const RESUME_REACH: usize = 1024;
const MAX_RESUMES: usize = 16;

// Where a chain that breaks off at `at` goes on.
fn resume(data: &[u8], at: usize) -> Option<usize> {
    let end = data.len().min(at.saturating_add(RESUME_REACH));
    (at + 1..end).find(|&at| starts_archive(data, at))
}

fn walk(data: &[u8], needs_file: bool) -> Option<Evidence> {
    probe(data.len(), needs_file, |at| {
        &data[at..data.len().min(at + PROBED_LEN)]
    })
}

// The longest header and the first byte of its data.
const PROBED_LEN: usize = 29 + 12 + 1;

// Section 10.1, of an archive of `len` bytes. `head` returns the first
// `PROBED_LEN` of those from an offset on, or all there are. With `needs_file`,
// information items alone are not enough.
fn probe<H: AsRef<[u8]>>(
    len: usize,
    needs_file: bool,
    head: impl Fn(usize) -> H,
) -> Option<Evidence> {
    let mut at = 0;
    let mut members = 0;
    let mut files = 0;
    while members < MAX_PROBED {
        let head = head(at);
        let (head, left) = (head.as_ref(), len - at);
        if members > 0 && matches!(head, [MARK, 0 | 0x80, ..]) {
            return (files > 0 || !needs_file).then_some(Evidence::Strong);
        }
        let Some((len, method)) = member(head, left, false) else {
            let broken_off =
                members >= 2 || (members == 1 && (left == 0 || member(head, left, true).is_some()));
            return broken_off.then_some(Evidence::Weak);
        };
        members += 1;
        files += usize::from(!INFORMATION.contains(&method));
        at += len;
    }
    (files > 0 || !needs_file).then_some(Evidence::Strong)
}

// Length of the member that starts with `data`, header included, and its method
// without the RISC OS bit; `None` unless all of it is plausible. The file has
// `left` bytes from there on, which the packed data may exceed with `cut`.
fn member(data: &[u8], left: usize, cut: bool) -> Option<(usize, u8)> {
    let head = data.first_chunk::<25>()?;
    let (raw, method) = (head[1], head[1] & 0x7F);
    if head[0] != MARK || !(matches!(method, 1..=11 | 20..=22 | 30) || raw == 0xFF) {
        return None;
    }
    let name_len = head[2..15].iter().position(|&byte| byte == 0)?;
    let name = &head[2..2 + name_len];
    if name.iter().any(|&byte| byte < 0x20) || (name.is_empty() && !matches!(method, 20 | 22)) {
        return None;
    }
    let packed_len = le32_size(data, 15)?;
    let header_len = if method == 1 { 25 } else { 29 } + if raw & 0x80 != 0 { 12 } else { 0 };
    if left < header_len || (packed_len > left - header_len && !cut) {
        return None;
    }
    if method != 1 {
        let unpacked_len = le32_size(data, 25)?;
        let possible = match method {
            2 => unpacked_len == packed_len,
            _ => unpacked_len as u64 <= (packed_len as u64 + 1) << 20,
        };
        if !possible {
            return None;
        }
    }
    let first = data.get(header_len).filter(|_| packed_len > 0);
    let starts_well = match raw {
        0x08 | 0x88 => first.is_none_or(|&byte| byte == 0x0C),
        0xFF => first.is_none_or(|&byte| (9..=16).contains(&(byte & 0x1F))),
        _ => true,
    };
    starts_well.then_some((header_len.checked_add(packed_len)?, method))
}

fn starts_archive(data: &[u8], at: usize) -> bool {
    data.get(at) == Some(&MARK) && walk(&data[at..], true) == Some(Evidence::Strong)
}

// Section 8.
fn self_extractor(name: &str, data: &[u8]) -> Option<usize> {
    let mut program = 0;
    for _ in 0..MAX_PROGRAMS {
        let Some(end) = mz_image_end(&data[program..]) else {
            break;
        };
        let end = program + end;
        let near = end.saturating_sub(REACH).max(program + 1)..=end + REACH;
        let found = core::iter::once(end)
            .chain(near)
            .find(|&at| starts_archive(data, at))
            .filter(|&at| at <= end || !starts_other_archive(&data[end..at]))
            .or_else(|| {
                let next = end + member(&data[end..], data.len() - end, false)?.0;
                resume(data, next).map(|_| end)
            })
            // Cut-off downloads; the place is evidence enough.
            .or_else(|| walk(&data[end..], true).map(|_| end));
        if found.is_some() {
            return found;
        }
        program = end;
    }
    if !has_extension(name, "com") {
        return None;
    }
    (1..data.len().min(MAX_COM_STUB))
        .find(|&at| starts_archive(data, at))
        .filter(|&at| !starts_other_archive(&data[..at]))
}

// Decoded output allowed per input byte, on top of the budget floor.
const OUTPUT_RATIO: u64 = 1024;
const MAX_FOLDER_DEPTH: usize = 64;

const FILE_TYPE_ARCHIVE: u32 = 0xFFF_DDC;
// Seconds from 1900 to 1970.
const RISC_OS_EPOCH: i64 = 2_208_988_800;

const WRONG_CHECKSUM: &str = "fails its checksum";

struct Header<'a> {
    // Without the RISC OS bit.
    method: u8,
    name: &'a [u8],
    // Cut off if the file is.
    packed: &'a [u8],
    cut: bool,
    date: u16,
    time: u16,
    crc: u16,
    unpacked_len: usize,
    // Load and execution address.
    risc_os: Option<(u32, u32)>,
}

impl Header<'_> {
    fn name(&self) -> String {
        let name: String = match self.risc_os {
            Some(_) => self.name.iter().map(|&byte| char::from(byte)).collect(),
            None => decode_cp437(self.name),
        };
        safe_name(&name)
    }

    // Section 7.
    fn modified(&self) -> Option<Timestamp> {
        if let Some((load, execution)) = self.risc_os {
            let centiseconds = (i64::from(load & 0xFF) << 32) | i64::from(execution);
            if load >> 20 == 0xFFF && centiseconds != 0 {
                return Some(Timestamp::utc(centiseconds / 100 - RISC_OS_EPOCH));
            }
        }
        Timestamp::from_dos(self.date, self.time)
    }

    fn is_folder(&self) -> bool {
        match self.risc_os {
            Some((load, _)) if self.method == 2 && load >> 8 == FILE_TYPE_ARCHIVE => {
                // Other files can have the type.
                is_folder_data(self.packed)
            }
            _ => self.method == 30,
        }
    }
}

fn is_folder_data(data: &[u8]) -> bool {
    data.is_empty() || matches!(next(data, 0), Next::End | Next::Member(..))
}

fn safe_name(name: &str) -> String {
    if name.is_empty() {
        return "_".into();
    }
    sanitize_path_component(name)
}

enum Next<'a> {
    // And the offset behind it.
    Member(Header<'a>, usize),
    End,
    Broken,
}

// Section 2.
fn next(data: &[u8], at: usize) -> Next<'_> {
    let read = || {
        let head = data.get(at..)?;
        let raw = *head.get(1)?;
        if head[0] != MARK {
            return None;
        }
        let method = raw & 0x7F;
        if matches!(method, 0 | 31) {
            return Some(Next::End);
        }
        let field = head.get(2..15)?;
        let name = field.split(|&byte| byte == 0).next()?;
        if name.is_empty() && !INFORMATION.contains(&method) {
            return None;
        }
        let packed_len = le32_size(head, 15)?;
        let (unpacked_len, end) = match method {
            1 => (packed_len, 25),
            _ => (le32_size(head, 25)?, 29),
        };
        let (risc_os, end) = match raw & 0x80 {
            0 => (None, end),
            _ => (Some((le32(head, end)?, le32(head, end + 4)?)), end + 12),
        };
        let rest = head.get(end..)?;
        Some(Next::Member(
            Header {
                method,
                name,
                packed: &rest[..packed_len.min(rest.len())],
                cut: packed_len > rest.len(),
                date: le16(head, 19)?,
                time: le16(head, 21)?,
                crc: le16(head, 23)?,
                unpacked_len,
                risc_os,
            },
            at.saturating_add(end).saturating_add(packed_len),
        ))
    };
    read().unwrap_or(Next::Broken)
}

struct Found<'a> {
    header: Header<'a>,
    name: String,
    // Index into the folders.
    folder: usize,
    // Counts the members outside of folders from 1.
    number: Option<usize>,
}

struct Reader<'a> {
    list: MemberList,
    folders: Vec<String>,
    found: Vec<Found<'a>>,
    // Information items or folders of ARC 6 and 7.
    is_sea: bool,
}

impl<'a> Reader<'a> {
    // Follows a chain and returns the offset behind its end mark.
    fn walk(&mut self, data: &'a [u8], folder: usize, level: usize) -> Result<Option<usize>> {
        let mut at = 0;
        let mut number = 0;
        let mut resumes = 0;
        let mut long_name = None;
        loop {
            let (header, end) = match next(data, at) {
                Next::Member(header, end) => (header, end),
                Next::End => return Ok(Some(at + 2)),
                Next::Broken => {
                    if at >= data.len() {
                        self.list.incomplete("the end mark is missing");
                        return Ok(None);
                    }
                    self.list.incomplete("the chain of members is broken");
                    resumes += 1;
                    match resume(data, at) {
                        Some(next) if level == 0 && resumes <= MAX_RESUMES => at = next,
                        _ => return Ok(None),
                    }
                    continue;
                }
            };
            at = end;
            if header.cut && !header.is_folder() {
                let name = header.name();
                self.list.incomplete(format!("'{name}' is cut off"));
                return Ok(None);
            }
            if INFORMATION.contains(&header.method) {
                self.is_sea = true;
                if header.method == 21 {
                    long_name = information(header.packed, 1);
                }
                continue;
            }
            number += 1;
            let name = match long_name.take() {
                Some(name) => safe_name(&decode_cp437(name)),
                None => header.name(),
            };
            if header.is_folder() {
                self.is_sea |= header.method == 30;
                let path = self.list.join(&self.folders[folder].clone(), &name)?;
                self.list.add_directory(path.clone());
                if header.packed.is_empty() {
                    continue;
                }
                if level == MAX_FOLDER_DEPTH {
                    self.list.incomplete("the folders are nested too deeply");
                    continue;
                }
                self.folders.push(path);
                let inner = self.folders.len() - 1;
                self.walk(header.packed, inner, level + 1)?;
            } else {
                self.found.push(Found {
                    header,
                    name,
                    folder,
                    number: (level == 0).then_some(number),
                });
            }
        }
    }

    // The unpacked data and the method's name.
    fn decode(
        &mut self,
        header: &Header<'_>,
        crushed: bool,
    ) -> Result<core::result::Result<(Vec<u8>, &'static str), &'static str>> {
        let mut problem = None;
        for &method in methods(header.method, crushed) {
            let allowance = self.list.allowance();
            let limit = header.unpacked_len.min(allowance);
            let mut work = 0;
            let decoded = codecs::decode(method, header.packed, limit, &mut work);
            if decoded.is_err() {
                // Unknown. The share keeps one wrong size from using up all.
                work += limit.min(allowance / 16);
            }
            self.list.charge(work.min(allowance))?;
            match decoded {
                // Sizes can be rounded up (section 14.2, 13).
                Ok(data) if crc16::arc(&data) == header.crc => {
                    return Ok(Ok((data, codecs::name(method))));
                }
                Ok(_) => problem = problem.or(Some(WRONG_CHECKSUM)),
                Err(_) if limit < header.unpacked_len => problem = Some(OVER_BUDGET),
                Err(why) => problem = problem.or(Some(why)),
            }
        }
        Ok(Err(problem.unwrap_or(WRONG_CHECKSUM)))
    }
}

// What the number can mean, likely meaning first.
const fn methods(number: u8, crushed: bool) -> &'static [Method] {
    match number {
        1 | 2 => &[Method::Stored],
        3 => &[Method::Packed],
        4 => &[Method::Squeezed],
        5 => &[Method::Hashed],
        6 => &[Method::HashedRuns(Hash::A)],
        7 => &[Method::HashedRuns(Hash::B)],
        8 => &[Method::Crunched],
        9 => &[Method::Squashed],
        // Section 3.10: the checksum decides.
        10 if crushed => &[Method::Crushed, Method::Trimmed],
        10 => &[Method::Trimmed, Method::Crushed],
        11 => &[Method::Distilled],
        127 => &[Method::Compressed],
        _ => &[],
    }
}

const fn is_known(number: u8) -> bool {
    !methods(number, false).is_empty()
}

// Section 6: the text of the first item of `kind`.
fn information(mut items: &[u8], kind: u8) -> Option<&[u8]> {
    loop {
        let len = usize::from(le16(items, 0)?);
        let item = items.get(..len).filter(|item| item.len() >= 3)?;
        if item[2] == kind {
            let text = item[3..].split(|&byte| byte == 0).next()?;
            return (!text.is_empty()).then_some(text);
        }
        items = &items[len..];
    }
}

// Section 5: the folders by member number, and whether there are any records.
fn pak_records(mut rest: &[u8]) -> (FastMap<usize, String>, bool) {
    const PATH: u8 = 2;
    let mut paths = FastMap::default();
    let mut any = false;
    while let Some(&[0xFE, kind, low, high]) = rest.first_chunk() {
        if kind == 0 {
            break;
        }
        let Some(data) = le32_size(rest, 4).and_then(|len| slice(rest, 8, len)) else {
            break;
        };
        any = true;
        if kind == PATH {
            let path = decode_cp437(data);
            let parts: Vec<String> = path
                .split('\\')
                .filter(|part| !matches!(*part, "" | "."))
                .map(sanitize_path_component)
                .collect();
            if !parts.is_empty() {
                let number = usize::from(u16::from_le_bytes([low, high]));
                paths.insert(number, parts.join("/"));
            }
        }
        rest = &rest[8 + data.len()..];
    }
    (paths, any)
}

// `name` as for detection.
pub(crate) fn open(data: &[u8], prefix: String, depth: u32, name: &str) -> Result<Members> {
    if depth == 0 {
        return Err(Error::MaxDepthExceeded);
    }
    let start =
        find_archive(name, data).ok_or_else(|| Error::invalid_format("Not an ARC archive"))?;
    let archive = &data[start..];
    let mut reader = Reader {
        list: MemberList::new("ARC", archive.len(), OUTPUT_RATIO),
        folders: vec![String::new()],
        found: Vec::new(),
        is_sea: false,
    };
    let end = reader.walk(archive, 0, 0)?;
    let (paths, has_records) = pak_records(end.map_or(&[], |end| &archive[end..]));
    let found = core::mem::take(&mut reader.found);
    let crushed = !reader.is_sea
        && (has_records
            || is_named_pak(name)
            || found.iter().any(|found| found.header.method == 11));

    let mut good = 0;
    let mut bad = Vec::new();
    for Found {
        header,
        name,
        folder,
        number,
    } in found
    {
        // Section 8: the program itself, which has no valid checksum.
        if start > 0 && header.name.starts_with(b"* unpacker *") {
            continue;
        }
        let folder = number
            .and_then(|number| paths.get(&number))
            .unwrap_or(&reader.folders[folder]);
        let path = reader.list.join(folder, &name)?;
        if !is_known(header.method) {
            let method = header.method;
            reader
                .list
                .skip(path, format!("unsupported compression method {method}"));
            continue;
        }
        match reader.decode(&header, crushed)? {
            Ok((data, method)) => {
                good += usize::from(!header.packed.is_empty());
                let metadata = Metadata::new()
                    .with_compression_method(method)
                    .with_modified(header.modified());
                reader.list.add(Member::new(path, data, metadata));
            }
            Err(why) => bad.push((path, why, header.crc)),
        }
    }
    for (path, why, crc) in bad {
        // Nothing marks encrypted members, but then none can be read (section
        // 9). A checksum of 0 was often just not written.
        let hint = if good == 0 && crc != 0 && why != OVER_BUDGET {
            " and may be encrypted"
        } else {
            ""
        };
        reader.list.skip(path, format!("{why}{hint}"));
    }
    Ok(reader.list.finish(prefix, ContainerFormat::Arc))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::{Vec, vec};

    fn stored(name: &[u8], data: &[u8]) -> Vec<u8> {
        let mut member = vec![MARK, 2];
        member.extend_from_slice(name);
        member.resize(15, 0);
        member.extend_from_slice(&(data.len() as u32).to_le_bytes());
        member.extend_from_slice(&[0; 4]);
        member.extend_from_slice(&crc16::arc(data).to_le_bytes());
        member.extend_from_slice(&(data.len() as u32).to_le_bytes());
        member.extend_from_slice(data);
        member
    }

    fn archive() -> Vec<u8> {
        [stored(b"A.TXT", b"one"), stored(b"B", b""), vec![MARK, 0]].concat()
    }

    #[test]
    fn a_chain_with_an_end_mark_is_enough() {
        assert!(is_arc_archive("", &archive()));
        let mut trailing = archive();
        trailing.extend_from_slice(b"\xFE\0 and more");
        assert!(is_arc_archive("x.bin", &trailing));
        let mut spark = archive();
        spark[1] = 0x82;
        spark.splice(29..29, [0; 12]);
        assert!(is_arc_archive("", &spark));
    }

    #[test]
    fn a_broken_chain_needs_an_extension() {
        let whole = archive();
        let one = &whole[..32];
        for cut in [one, &whole[..61], &whole[..62]] {
            assert!(!is_arc_archive("x.bin", cut));
            assert!(is_arc_archive("dir/X.ARC", cut));
        }
        for cut in [&whole[..31], &whole[..33], &whole[..60]] {
            assert!(!is_arc_archive("x.arc", cut), "{}", cut.len());
        }
    }

    #[test]
    fn implausible_headers_are_rejected() {
        // Method, control character in the name, size against each other.
        for (at, value) in [
            (0, 0x1B),
            (1, 0),
            (1, 12),
            (1, 0x7F),
            (2, 7),
            (15, 4),
            (25, 2),
        ] {
            let mut damaged = archive();
            damaged[at] = value;
            assert!(!is_arc_archive("x.arc", &damaged), "{at}");
        }
        let mut crunched = archive();
        crunched[1] = 8;
        assert!(!is_arc_archive("", &crunched));
        crunched[29] = 0x0C;
        assert!(is_arc_archive("", &crunched));
        assert!(!is_arc_archive("x.arc", &[MARK, 0]));
        assert!(!is_arc_archive("x.arc", &[]));
        // Compiled terminfo starts like a member of method 1.
        let mut terminfo = b"\x1A\x01\x2A\0\x26\0\x0F\0\x9D\x01\x6E\x05".to_vec();
        terminfo.resize(1000, 0);
        assert!(!is_arc_archive("x.arc", &terminfo));
    }

    #[test]
    fn a_cut_off_archive_must_start_at_the_image_end() {
        let mut program = vec![0; 1024];
        program[..6].copy_from_slice(b"MZ\0\0\x02\0");
        let whole = archive();
        for cut in [32, 60, 62] {
            let at_end = [program.as_slice(), &whole[..cut]].concat();
            assert_eq!(
                self_extractor("X.EXE", &at_end),
                (cut != 60).then_some(1024),
                "{cut}"
            );
            let behind = [program.as_slice(), &[0], &whole[..cut]].concat();
            assert_eq!(self_extractor("X.EXE", &behind), None, "{cut}");
        }
    }

    #[test]
    fn finds_archives_behind_programs() {
        let program = |len: usize| {
            let mut program = vec![0u8; len];
            let pages = len.div_ceil(512) as u16;
            program[..2].copy_from_slice(b"MZ");
            program[2..4].copy_from_slice(&((len % 512) as u16).to_le_bytes());
            program[4..6].copy_from_slice(&pages.to_le_bytes());
            program
        };
        for gap in [0, 152, 512] {
            let file = [program(1000), vec![0; gap], archive()].concat();
            assert_eq!(find_archive("x.exe", &file), Some(1000 + gap));
        }
        let early = [&program(1000)[..520], &archive()].concat();
        assert_eq!(find_archive("x.exe", &early), None);
        let long = [early, vec![0; 600]].concat();
        assert_eq!(find_archive("x.exe", &long), Some(520));
        let two = [program(1000), program(700), archive()].concat();
        assert_eq!(find_archive("x.exe", &two), Some(1700));

        let com = [&[0xE9, 0, 0][..], &archive()].concat();
        assert_eq!(find_archive("X.COM", &com), Some(3));
        assert_eq!(find_archive("x.bin", &com), None);
        // Information items alone prove nothing in a program.
        let mut information = stored(b"", b"");
        information[1] = 20;
        information.extend_from_slice(&[MARK, 0]);
        let com = [&[0xE9][..], &information].concat();
        assert_eq!(find_archive("x.com", &com), None);
    }

    const S1: &[u8] = b"ABABABABA------------\x90ABAB";
    const T: &[u8] = b"the cat sat on the mat; the cat sat on the hat.";
    const STAMP: Option<Timestamp> = Some(Timestamp::local(725_889_600));

    fn sample(name: &str) -> Vec<u8> {
        let path = format!("{}/testdata/arc/{name}", env!("CARGO_MANIFEST_DIR"));
        std::fs::read(path).unwrap()
    }

    fn listing(name: &str, data: &[u8]) -> (Vec<(String, Vec<u8>, Metadata)>, Members) {
        use crate::Container;
        let members = open(data, "p".into(), 1, name).unwrap();
        let mut found = Vec::new();
        members
            .visit(&mut |entry| {
                let path = entry.path.strip_prefix("p/").unwrap().into();
                found.push((path, entry.data.to_vec(), entry.metadata.unwrap().clone()));
                Ok(true)
            })
            .unwrap();
        (found, members)
    }

    // Path, data and method.
    type File = (String, Vec<u8>, String);

    fn read(name: &str, data: &[u8]) -> (Vec<File>, Option<String>) {
        use crate::Container;
        let (found, members) = listing(name, data);
        let found = found
            .into_iter()
            .map(|(path, data, metadata)| (path, data, metadata.compression_method.unwrap()))
            .collect();
        (found, members.skipped_entries())
    }

    fn entry(path: &str, data: &[u8], method: &str) -> File {
        (path.into(), data.into(), method.into())
    }

    #[test]
    fn reads_all_methods() {
        let (found, skipped) = read("x", &sample("small.arc"));
        assert_eq!(skipped, None);
        let expected = [
            (T, "stored"),
            (T, "stored"),
            (S1, "packed"),
            (S1, "squeezed"),
            (T, "crunched"),
            (S1, "crunched"),
            (S1, "crunched"),
            (S1, "crunched"),
            (S1, "squashed"),
        ];
        assert_eq!(found.len(), expected.len());
        for ((path, data, method), expected) in found.iter().zip(expected) {
            assert_eq!((&data[..], method.as_str()), expected, "{path}");
        }
        let (found, _) = listing("x", &sample("small.arc"));
        assert!(
            found
                .iter()
                .all(|(.., metadata)| metadata.modified == STAMP)
        );
    }

    #[test]
    fn applies_pak_records() {
        let data = sample("small.pak");
        let spaces = [b"   ", T].concat();
        let expected = [
            entry("CRUSHED.BIN", S1, "crushed"),
            entry("DIR/DISTILL.TXT", T, "distilled"),
            entry("SPACES.TXT", &spaces, "distilled"),
        ];
        assert_eq!(read("x.pak", &data), (expected.to_vec(), None));
        // The checksum settles which method 10 it is.
        assert_eq!(read("x.arc", &data).0, expected);
        let mut hostile = stored(b"A", b"");
        hostile.extend_from_slice(b"\x1A\0\xFE\x02\x01\0\x0D\0\0\0C:\\..\\.\\a/b\\\\\xFE\x07");
        assert_eq!(read("x", &hostile).0, [entry("C_/__/a_b/A", b"", "stored")]);
        for cut in 0..data.len() {
            let _ = open(&data[..cut], String::new(), 1, "x.pak");
        }
    }

    #[test]
    fn reads_folders_and_information_of_arc_7() {
        let expected = [
            entry("Trimmed member.bin", S1, "trimmed"),
            entry("DIR/INNER.TXT", T, "trimmed"),
        ];
        let data = sample("small7.arc");
        assert_eq!(read("x", &data), (expected.to_vec(), None));
        assert_eq!(read("x.pak", &data).0, expected);
    }

    #[test]
    fn reads_risc_os_archives() {
        let (found, members) = listing("x", &sample("small.spk"));
        let paths: Vec<_> = found
            .iter()
            .map(|(path, data, _)| (path.as_str(), &data[..]))
            .collect();
        assert_eq!(paths, [("Dir/Text", T), ("Data", S1), ("Old", T)]);
        assert_eq!(crate::Container::skipped_entries(&members), None);

        // The time stamp of the example in section 7.
        let mut spark = archive();
        spark[1] = 0x82;
        let address = [0x42, 0xDC, 0xFD, 0xFF, 0x82, 0x37, 0x3C, 0xE7, 3, 0, 0, 0];
        spark.splice(29..29, address);
        spark[2] = 0xE4;
        let (found, _) = listing("x", &spark);
        assert_eq!(found[0].0, "\u{E4}.TXT");
        assert_eq!(found[0].2.modified, Some(Timestamp::utc(664_484_448)));
        // A file that only has the type of a folder.
        assert_eq!(found[0].1, b"one");

        let mut folder = spark.clone();
        folder[15..19].fill(0);
        folder[25..29].fill(0);
        folder.drain(41..44);
        let members = open(&folder, "p".into(), 1, "x").unwrap();
        assert_eq!(
            crate::Container::empty_directories(&members),
            ["\u{E4}.TXT"]
        );
    }

    #[test]
    fn reports_what_cannot_be_read() {
        let mut archive = sample("small.arc");
        archive[29] ^= 1;
        let (found, skipped) = read("x", &archive);
        assert_eq!(found.len(), 8);
        let skipped = skipped.unwrap();
        assert!(skipped.contains("fails its checksum"), "{skipped}");
        assert!(!skipped.contains("encrypted"), "{skipped}");

        // Garbled with the password "KEY".
        let mut garbled = sample("small.pak");
        let mut at = 0;
        while garbled[at + 1] != 0 {
            let len = le32_size(&garbled, at + 15).unwrap();
            for (byte, key) in garbled[at + 29..at + 29 + len]
                .iter_mut()
                .zip(b"KEY".iter().cycle())
            {
                *byte ^= key;
            }
            at += 29 + len;
        }
        let (found, skipped) = read("x.pak", &garbled);
        assert!(found.is_empty());
        assert!(skipped.unwrap().contains("may be encrypted (and 2 more)"));

        let mut unknown = stored(b"A", b"x");
        unknown[1] = 13;
        let unknown = [stored(b"0", b"").repeat(MAX_PROBED), unknown, archive].concat();
        let (found, skipped) = read("x", &unknown);
        assert_eq!(found.len(), MAX_PROBED + 8);
        assert!(
            skipped
                .unwrap()
                .contains("'A': unsupported compression method 13")
        );
    }

    #[test]
    fn sizes_only_limit() {
        // Rounded up, as an Atari program does.
        let mut long = sample("small.arc");
        let at = 25 + T.len() + 29 + T.len();
        assert_eq!(long[at + 1], 3);
        long[at + 26] = 2;
        assert_eq!(read("x", &long), read("x", &sample("small.arc")));
        long[at + 25] = 25;
        long[at + 26] = 0;
        let (found, skipped) = read("x", &long);
        assert_eq!(found.len(), 8);
        assert!(skipped.unwrap().contains("more data than its size says"));
    }

    #[test]
    fn goes_on_behind_a_break() {
        let gap = [0x55; 128];
        let broken = [&archive()[..32], &gap[..], &archive()].concat();
        let (found, skipped) = read("x.arc", &[stored(b"0", b""), broken].concat());
        assert_eq!(found.len(), 4);
        assert!(skipped.unwrap().contains("the chain of members is broken"));
        for cut in 62..archive().len() + 1 {
            let (found, skipped) = read("x.arc", &archive()[..cut]);
            assert_eq!((found.len(), skipped.is_none()), (2, cut == 63));
        }
    }

    #[test]
    fn folders_nest_to_a_limit() {
        let mut data = vec![MARK, 31];
        for _ in 0..200 {
            let mut folder = stored(b"D", &data);
            folder[1] = 30;
            folder.extend_from_slice(&[MARK, 31]);
            data = folder;
        }
        data.truncate(data.len() - 2);
        data.extend_from_slice(&[MARK, 0]);
        let (found, skipped) = read("x", &[stored(b"A", b""), data].concat());
        assert_eq!(found.len(), 1);
        assert!(skipped.unwrap().contains("nested too deeply"));
    }

    #[test]
    fn damage_is_survived() {
        for name in ["small.arc", "small.pak", "small7.arc", "small.spk"] {
            let whole = sample(name);
            for at in 0..whole.len() {
                for change in [0x01, 0x80, 0xFF] {
                    let mut damaged = whole.clone();
                    damaged[at] ^= change;
                    let _ = open(&damaged, String::new(), 1, name);
                }
            }
        }
    }
}
