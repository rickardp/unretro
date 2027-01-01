//! `ZOO` archives, also behind a DOS program.
//!
//! Written from the format specification in `docs/zoo/`; section numbers refer
//! to it.

#[cfg(feature = "edit")]
pub(crate) mod edit;

use crate::compat::{FastMap, String, Vec, format, vec};
use crate::error::{Error, Result};
use crate::format::ContainerFormat;
use crate::formats::amiga::lzh::{self, StreamEnd};
use crate::formats::common::program::{mz_image_end, starts_other_archive};
use crate::formats::common::{crc16, lzw};
use crate::formats::members::{Member, MemberList, Members};
use crate::{Metadata, Timestamp, sanitize_path_component};

use super::arj::decode_cp437;
use super::listing::{Decoded, NO_MEMORY, OVER_BUDGET, copy_of, le16, le32, slice};

const TAG: [u8; 4] = [0xDC, 0xA7, 0xC4, 0xFD];
const TAG_AT: usize = 20;
const HEADER_LEN: usize = 34;
// How far from the end of a program its archive may start.
const REACH: usize = 512;

fn has_tag(data: &[u8], at: Option<usize>) -> bool {
    at.and_then(|at| data.get(at..))
        .is_some_and(|rest| rest.starts_with(&TAG))
}

/// Whether `data` starts with a ZOO archive header.
#[must_use]
pub fn is_zoo_archive(data: &[u8]) -> bool {
    has_tag(data, Some(TAG_AT)) && is_header(data)
}

/// Whether `data` is a DOS program with a ZOO archive behind it.
#[must_use]
pub fn is_zoo_self_extractor(data: &[u8]) -> bool {
    self_extractor(data).is_some()
}

// Section 7, for `data` that has the tag of a header.
fn is_header(data: &[u8]) -> bool {
    let (Some(first), Some(complement)) = (le32(data, 24), le32(data, 28)) else {
        return false;
    };
    let first_at = first as usize;
    (HEADER_LEN..=data.len()).contains(&first_at)
        && (first.wrapping_add(complement) == 0 || has_tag(data, Some(first_at)))
}

// Where an archive is and what the positions in it count from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Place {
    pub start: usize,
    pub base: usize,
}

pub(crate) fn find_archive(data: &[u8]) -> Option<Place> {
    if is_zoo_archive(data) {
        return Some(Place { start: 0, base: 0 });
    }
    self_extractor(data)
}

// Section 6.
fn self_extractor(data: &[u8]) -> Option<Place> {
    let end = mz_image_end(data)?;
    let near = end.saturating_sub(REACH)..=end + REACH;
    core::iter::once(end).chain(near).find_map(|start| {
        if !has_tag(data, start.checked_add(TAG_AT))
            || start > end && starts_other_archive(&data[end..start])
        {
            return None;
        }
        let first = le32(data, start + 24)? as usize;
        if first < HEADER_LEN {
            return None;
        }
        // Positions count from the archive, or else from the file.
        [start, 0]
            .into_iter()
            .find(|base| has_tag(data, base.checked_add(first)))
            .map(|base| Place { start, base })
    })
}

// Decoded output allowed per input byte, on top of the budget floor.
const OUTPUT_RATIO: u64 = 1024;
const SHARED_READS: usize = 4;
// Length of the smallest entry.
const TYPE_1_LEN: usize = 51;

const TRUNCATED: &str = "has truncated compressed data";
const DAMAGED: &str = "has damaged compressed data";
const TOO_LONG: &str = "has more data than its size says";

struct Item<'a> {
    // Offset of the next one; 0 marks an end without a member.
    next: usize,
    method: u8,
    // `None` if it lies outside of the file.
    packed: Option<&'a [u8]>,
    unpacked_len: usize,
    crc: u16,
    deleted: bool,
    // An older generation has its number behind the name.
    generation: Option<u16>,
    folder: String,
    name: String,
    metadata: Metadata,
}

// The bytes up to the first zero.
fn text(field: &[u8]) -> &[u8] {
    field.split(|&byte| byte == 0).next().unwrap_or(&[])
}

// Section 4.1.
fn decode_text(raw: &[u8], short: bool) -> String {
    match core::str::from_utf8(raw) {
        Ok(text) => text.into(),
        Err(_) if short => decode_cp437(raw),
        Err(_) => raw.iter().map(|&byte| char::from(byte)).collect(),
    }
}

// Section 2.2, with all positions counted from the start of `data`.
fn read_item(data: &[u8], at: usize) -> Option<Item<'_>> {
    let entry = data.get(at..)?;
    if !entry.starts_with(&TAG) {
        return None;
    }
    let next = le32(entry, 6)? as usize;
    if next == 0 {
        return Some(Item {
            next,
            method: 0,
            packed: None,
            unpacked_len: 0,
            crc: 0,
            deleted: true,
            generation: None,
            folder: String::new(),
            name: String::new(),
            metadata: Metadata::new(),
        });
    }
    let mut modified = Timestamp::from_dos(le16(entry, 14)?, le16(entry, 16)?);
    let short_name = text(entry.get(38..51)?);
    let mut long_name = &[][..];
    let mut folder = &[][..];
    let mut known_system = true;
    let mut mode = None;
    let mut generation = None;
    if entry[4] == 2 {
        // Quarters of an hour west of UTC.
        let zone = *entry.get(53)? as i8;
        if zone.unsigned_abs() <= 56 {
            modified = modified.map(|time| time.to_utc(-900 * i32::from(zone)));
        }
        let fields = slice(entry, 56, usize::from(le16(entry, 51)?))?;
        let long_len = usize::from(fields.first().copied().unwrap_or(0));
        let folder_len = usize::from(fields.get(1).copied().unwrap_or(0));
        long_name = text(slice(fields, 2, long_len).unwrap_or(&[]));
        folder = text(slice(fields, 2 + long_len, folder_len).unwrap_or(&[]));
        let rest = fields.get(2 + long_len + folder_len..).unwrap_or(&[]);
        known_system = le16(rest, 0).unwrap_or(0) <= 2;
        if let Some(&[low, high, 0x40..=0x7F]) = slice(rest, 2, 3) {
            mode = Some(u32::from(u16::from_le_bytes([low, high]) & 0o777));
        }
        // Valid, and not the latest.
        if rest.get(5).is_some_and(|flags| flags & 0xC0 == 0x80) {
            generation = le16(rest, 6);
        }
    }
    let name = if long_name.is_empty() || !known_system {
        // Of two names the short one is a makeshift, and in the same set.
        decode_text(short_name, long_name.is_empty())
    } else {
        decode_text(long_name, false)
    };
    let folder = decode_text(folder, false);
    Some(Item {
        next,
        method: entry[5],
        packed: slice(data, le32(entry, 10)? as usize, le32(entry, 24)? as usize),
        unpacked_len: le32(entry, 20)? as usize,
        crc: le16(entry, 18)?,
        deleted: entry[30] == 1,
        generation,
        folder: if known_system {
            let parts: Vec<String> = folder
                .split('/')
                .filter(|part| !matches!(*part, "" | "."))
                .map(sanitize_path_component)
                .collect();
            parts.join("/")
        } else {
            sanitize_path_component(&folder)
        },
        name: match name.as_str() {
            "" => "_".into(),
            name => sanitize_path_component(name),
        },
        metadata: Metadata::new().with_modified(modified).with_unix_mode(mode),
    })
}

// Section 3.2.
fn unlzw(packed: &[u8], limit: usize) -> Decoded<Vec<u8>> {
    const CLEAR: usize = 256;
    const END: usize = 257;
    const FIRST: usize = 258;
    const ENTRIES: usize = 8192;

    let mut out: Vec<u8> = Vec::new();
    // Where in `out` an entry's string stands, and its length. It is the
    // previous string and the byte behind it.
    let mut entries = vec![(0, 0); ENTRIES];
    let mut free = FIRST;
    let mut width = 9;
    let mut previous = None;
    let mut bit = 0u64;
    let end = packed.len() as u64 * 8;
    loop {
        if bit + u64::from(width) > end {
            return Err(TRUNCATED);
        }
        let code = lzw::read_code(packed, bit, width) as usize;
        bit += u64::from(width);
        match code {
            END => return Ok(out),
            CLEAR => {
                free = FIRST;
                width = 9;
                previous = None;
                continue;
            }
            _ => {}
        }
        let start = out.len();
        if let Some((from, len)) = previous {
            if free < ENTRIES {
                entries[free] = (from, len + 1);
                free += 1;
                if free == 1 << width && width < 13 {
                    width += 1;
                }
            }
        }
        let (from, len) = match code {
            0..CLEAR => (start, 1),
            _ if code < free && previous.is_some() => entries[code],
            _ => return Err(DAMAGED),
        };
        if len > limit - start {
            return Err(TOO_LONG);
        }
        out.try_reserve(len).map_err(|_| NO_MEMORY)?;
        if code < CLEAR {
            out.push(code as u8);
        } else if from + len <= start {
            out.extend_from_within(from..from + len);
        } else {
            // The entry just made, which ends with its own first byte.
            out.extend_from_within(from..start);
            out.push(out[start]);
        }
        previous = Some((start, len));
    }
}

fn decode(item: &Item<'_>, packed: &[u8], limit: usize) -> Decoded<Vec<u8>> {
    match item.method {
        0 if packed.len() > limit => Err(TOO_LONG),
        0 => copy_of(packed),
        1 => unlzw(packed, limit),
        _ => {
            let stream = lzh::decode_lh5_marked(packed, limit).map_err(|_| NO_MEMORY)?;
            match stream.end {
                StreamEnd::Marked => Ok(stream.data),
                // Complete all the same; the checksum decides.
                StreamEnd::Broken if stream.data.len() == item.unpacked_len => Ok(stream.data),
                StreamEnd::Broken => Err(DAMAGED),
                StreamEnd::OverLimit => Err(TOO_LONG),
            }
        }
    }
}

fn read_items<'a>(data: &'a [u8], first: usize, list: &mut MemberList) -> Result<Vec<Item<'a>>> {
    let mut items = Vec::new();
    let mut visited = FastMap::default();
    let mut at = first;
    // A repeated position ends the archive as well (section 2.3).
    while visited.insert(at, ()).is_none() {
        if visited.len() > data.len() / TYPE_1_LEN {
            list.incomplete("the directory has too many entries");
            break;
        }
        let Some(item) = read_item(data, at) else {
            list.incomplete("the chain of members is broken");
            break;
        };
        if item.next == 0 {
            break;
        }
        // Entries can share long names.
        list.charge(item.folder.len() + item.name.len())?;
        let next = item.next;
        let leftover = next == at && item.unpacked_len == 0 && item.packed == Some(&[]);
        if !item.deleted && !leftover {
            items.push(item);
        }
        at = next;
    }
    Ok(items)
}

pub(crate) fn open(data: &[u8], prefix: String, depth: u32) -> Result<Members> {
    if depth == 0 {
        return Err(Error::MaxDepthExceeded);
    }
    let place = find_archive(data).ok_or_else(|| Error::invalid_format("Not a ZOO archive"))?;
    let first = le32(data, place.start + 24).map_or(0, |first| first as usize);
    let data = &data[place.base..];
    let mut list = MemberList::new("ZOO", data.len(), OUTPUT_RATIO);
    let items = read_items(data, first, &mut list)?;

    let mut current = FastMap::default();
    for item in items.iter().filter(|item| item.generation.is_none()) {
        current.insert((item.folder.clone(), item.name.clone()), ());
    }
    // Sound entries do not share data.
    let mut readable = data.len().saturating_mul(SHARED_READS);
    for mut item in items {
        let mut name = core::mem::take(&mut item.name);
        let folder = core::mem::take(&mut item.folder);
        if let Some(number) = item.generation {
            // Superseded, like a deleted one.
            let key = (folder.clone(), name.clone());
            if current.contains_key(&key) {
                continue;
            }
            name = format!("{name};{number}");
        }
        let path = list.join(&folder, &name)?;
        let Some(packed) = item.packed else {
            list.skip(path, "lies outside of the file");
            continue;
        };
        let method = match item.method {
            0 => "stored",
            1 => "lzw",
            2 => "lzh",
            other => {
                list.skip(path, format!("unsupported compression method {other}"));
                continue;
            }
        };
        let Some(left) = readable.checked_sub(packed.len()) else {
            list.incomplete("entries share too much data");
            break;
        };
        readable = left;
        let allowance = list.allowance();
        let limit = item.unpacked_len.min(allowance);
        let decoded = decode(&item, packed, limit);
        match decoded {
            Ok(unpacked) => {
                list.charge(unpacked.len())?;
                // Sizes written on VMS can be too large (section 3.4).
                if crc16::arc(&unpacked) == item.crc {
                    let metadata = item.metadata.with_compression_method(method);
                    list.add(Member::new(path, unpacked, metadata));
                } else {
                    list.skip(path, "fails its checksum");
                }
            }
            Err(why) => {
                // How much was decoded is not known. The share keeps one
                // wrong size from using up all.
                list.charge(limit.min(allowance / 16))?;
                let over = limit < item.unpacked_len;
                list.skip(path, if over { OVER_BUDGET } else { why });
            }
        }
    }
    Ok(list.finish(prefix, ContainerFormat::Zoo))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::{Vec, vec};

    fn archive() -> Vec<u8> {
        let mut archive = b"ZOO 2.10 Archive.\x1A\0\0".to_vec();
        archive.extend_from_slice(&TAG);
        archive.extend_from_slice(&34u32.to_le_bytes());
        archive.extend_from_slice(&34u32.wrapping_neg().to_le_bytes());
        archive.extend_from_slice(&[1, 0]);
        archive.extend_from_slice(&TAG);
        archive.resize(85, 0);
        archive
    }

    #[test]
    fn detects_the_tag_and_the_position() {
        let good = archive();
        assert!(is_zoo_archive(&good));
        let mut other_text = good.clone();
        other_text[..20].fill(b' ');
        assert!(is_zoo_archive(&other_text));
        // A wrong complement is accepted for the entry behind it.
        let mut damaged = good.clone();
        damaged[28] ^= 1;
        assert!(is_zoo_archive(&damaged));
        damaged[34] = 0;
        assert!(!is_zoo_archive(&damaged));
        let mut far = good.clone();
        far[24..28].copy_from_slice(&86u32.to_le_bytes());
        far[28..32].copy_from_slice(&86u32.wrapping_neg().to_le_bytes());
        assert!(!is_zoo_archive(&far));
        for cut in 0..34 {
            assert!(!is_zoo_archive(&good[..cut]));
        }
    }

    #[test]
    fn finds_archives_behind_programs() {
        for (gap, own_base) in [(0, true), (7, true), (0, false)] {
            let mut program = vec![0u8; 1100];
            program[..6].copy_from_slice(&[b'M', b'Z', 76, 0, 3, 0]);
            program.resize(1100 + gap, 0);
            let mut archive = archive();
            let base = if own_base {
                program.len()
            } else {
                let first = program.len() as u32 + 34;
                archive[24..28].copy_from_slice(&first.to_le_bytes());
                0
            };
            let start = program.len();
            program.extend_from_slice(&archive);
            assert_eq!(find_archive(&program), Some(Place { start, base }));
            assert!(!is_zoo_archive(&program) && is_zoo_self_extractor(&program));
            program[0] = 0;
            assert_eq!(find_archive(&program), None);
        }
    }

    const S1: &[u8] = b"ABABABABA------------\x90ABAB";
    const T: &[u8] = b"the cat sat on the mat; the cat sat on the hat.";
    // 1993-01-01 12:00:00.
    const STAMP: i64 = 725_889_600;

    fn sample(name: &str) -> Vec<u8> {
        let path = format!("{}/testdata/zoo/{name}", env!("CARGO_MANIFEST_DIR"));
        std::fs::read(path).unwrap()
    }

    type File = (String, Vec<u8>, Metadata);

    // The files, and what was skipped.
    fn read(data: &[u8]) -> (Vec<File>, Option<String>) {
        use crate::Container;
        let members = open(data, "p".into(), 1).unwrap();
        let mut found = Vec::new();
        members
            .visit(&mut |entry| {
                let path = entry.path.strip_prefix("p/").unwrap().into();
                found.push((path, entry.data.to_vec(), entry.metadata.unwrap().clone()));
                Ok(true)
            })
            .unwrap();
        (found, members.skipped_entries())
    }

    fn paths(data: &[u8]) -> Vec<String> {
        read(data).0.into_iter().map(|(path, ..)| path).collect()
    }

    #[test]
    fn reads_type_1_entries() {
        let (found, skipped) = read(&sample("type1.zoo"));
        assert_eq!(skipped, None);
        let time = Some(Timestamp::local(STAMP));
        for ((path, data, metadata), expected) in found
            .iter()
            .zip([("STORED.TXT", T, "stored"), ("LZW.BIN", S1, "lzw")])
        {
            let method = metadata.compression_method.as_deref().unwrap();
            assert_eq!((path.as_str(), &data[..], method), expected);
            assert_eq!(metadata.modified, time);
        }
        assert_eq!(found.len(), 2);
    }

    #[test]
    fn reads_type_2_entries() {
        let data = sample("type2.zoo");
        let (found, skipped) = read(&data);
        assert_eq!(skipped, None);
        // Neither the deleted entry nor the superseded generation.
        assert_eq!(
            paths(&data),
            ["STORED.TXT", "sub/dir/a_long_name.text", "gen.txt"]
        );
        assert_eq!(found[0].2.modified, Some(Timestamp::utc(STAMP + 5 * 3600)));
        assert_eq!(found[1].1, T);
        assert_eq!(found[1].2.modified, Some(Timestamp::utc(STAMP - 3600)));
        assert_eq!(found[1].2.mode.as_deref(), Some("-rw-r--r--"));
        assert_eq!(found[2].1, b"two");
    }

    fn position(data: &[u8], needle: &[u8]) -> usize {
        data.windows(needle.len())
            .position(|window| window == needle)
            .unwrap()
    }

    #[test]
    fn keeps_an_older_generation_without_a_current_one() {
        let mut data = sample("type2.zoo");
        let last = data
            .windows(7)
            .rposition(|window| window == b"gen.txt")
            .unwrap();
        // Marks the current one as deleted.
        data[last - 8] = 1;
        assert_eq!(
            paths(&data),
            ["STORED.TXT", "sub/dir/a_long_name.text", "gen.txt;1"]
        );
    }

    #[test]
    fn cleans_paths() {
        let mut data = sample("type2.zoo");
        let at = position(&data, b"sub/dir");
        data[at..at + 7].copy_from_slice(b"/../a\xE4/");
        assert_eq!(paths(&data)[1], "__/a\u{E4}/a_long_name.text");
        // An unknown system.
        data[at + 8] = 9;
        assert_eq!(paths(&data)[1], "_.._a\u{E4}_/a_long_n.txt");
    }

    #[test]
    fn a_smaller_size_than_stated_is_accepted() {
        let mut data = sample("type1.zoo");
        // Of the LZW member.
        data[137 + 20] += 100;
        assert_eq!(read(&data).0[1].1, S1);
        assert_eq!(read(&data).1, None);
        data[137 + 20] = 25;
        let (found, skipped) = read(&data);
        assert_eq!(found.len(), 1);
        assert!(skipped.unwrap().contains("more data than its size says"));
    }

    #[test]
    fn reports_damage_and_goes_on() {
        let whole = sample("type1.zoo");
        for (at, value, why) in [
            (34 + 5, 3, "'STORED.TXT': unsupported compression method 3"),
            (34 + 11, 1, "'STORED.TXT': lies outside of the file"),
            (34 + 18, 0, "'STORED.TXT': fails its checksum"),
        ] {
            let mut data = whole.clone();
            data[at] = value;
            let (found, skipped) = read(&data);
            assert_eq!(found.len(), 1);
            assert!(skipped.unwrap().contains(why), "{why}");
        }
        let mut data = whole.clone();
        data[137] = 0;
        let (found, skipped) = read(&data);
        assert_eq!(found.len(), 1);
        assert!(skipped.unwrap().contains("chain of members is broken"));
        // Only the start of the last entry matters.
        assert_eq!(read(&whole[..209 + 10]).1, None);
    }

    #[test]
    fn a_chain_that_returns_ends() {
        let mut data = sample("type1.zoo");
        // The second entry points to the first.
        data[137 + 6] = 34;
        assert_eq!(paths(&data), ["STORED.TXT", "LZW.BIN"]);
        // Or to itself, without any data.
        data[137 + 6] = 137;
        data[137 + 20] = 0;
        data[137 + 24] = 0;
        assert_eq!(paths(&data), ["STORED.TXT"]);
        assert_eq!(read(&data).1, None);
    }

    #[test]
    fn shared_data_is_limited() {
        // Overlong LZW streams that yield nothing, all the same bytes.
        let codes = 1 << 20;
        let mut data = archive()[..34].to_vec();
        let entries = 20_000;
        let packed_at = (34 + entries * TYPE_1_LEN) as u32;
        for index in 0..entries {
            let mut entry = TAG.to_vec();
            entry.extend_from_slice(&[1, 1]);
            entry.extend_from_slice(&((34 + (index + 1) * TYPE_1_LEN) as u32).to_le_bytes());
            entry.extend_from_slice(&packed_at.to_le_bytes());
            entry.resize(24, 0);
            entry.extend_from_slice(&(codes as u32).to_le_bytes());
            entry.resize(38, 0);
            entry.push(b'A');
            entry.resize(TYPE_1_LEN, 0);
            data.extend_from_slice(&entry);
        }
        // Code 256 again and again.
        let mut bits = Vec::new();
        for _ in 0..codes / 9 {
            bits.extend_from_slice(&[0, 1, 2, 4, 8, 16, 32, 64, 128]);
        }
        bits.resize(codes, 0);
        data.extend_from_slice(&bits);
        let skipped = read(&data).1.unwrap();
        // Seven reads, the limit, and the end of the chain.
        assert!(skipped.contains("(and 8 more)"), "{skipped}");
    }

    #[test]
    fn decodes_the_examples() {
        let packed = [
            0x00, 0x83, 0x08, 0x11, 0x48, 0x70, 0x60, 0x8b, 0x83, 0x08, 0x13, 0x1e, 0x84, 0x54,
            0x30, 0x20,
        ];
        assert_eq!(unlzw(&packed, 26).as_deref(), Ok(S1));
        assert_eq!(unlzw(&packed, 25), Err(TOO_LONG));
        assert_eq!(unlzw(&packed[..15], 26), Err(TRUNCATED));
        // Without the leading code 256 as well.
        assert_eq!(unlzw(&[0x41, 0x02, 0x02], 9).as_deref(), Ok(&b"A"[..]));
        assert_eq!(unlzw(&[0, 3, 2], 0), Ok(Vec::new()));
        for first in [&[2, 1, 0][..], &[0x41, 0x58, 0x02]] {
            assert_eq!(unlzw(first, 100), Err(DAMAGED));
        }
    }

    #[test]
    fn damage_is_survived() {
        for name in ["type1.zoo", "type2.zoo"] {
            let whole = sample(name);
            for at in 0..whole.len() {
                let _ = open(&whole[..at], String::new(), 1);
                for change in [0x01, 0x80, 0xFF] {
                    let mut damaged = whole.clone();
                    damaged[at] ^= change;
                    let _ = open(&damaged, String::new(), 1);
                }
            }
        }
    }
}
