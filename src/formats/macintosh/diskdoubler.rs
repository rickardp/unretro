//! `DiskDoubler` and `AutoDoubler` files (`.dd`): single compressed files,
//! `DDAR` and `DDA2` archives, and split files.
//!
//! Written from the format specification in `docs/diskdoubler/`; section
//! numbers refer to it.

mod codecs;
#[cfg(feature = "edit")]
pub(crate) mod edit;
#[cfg(feature = "edit")]
mod encode;
// Joins the parts of a split file.
pub(crate) mod split;

use crate::compat::{FastMap, String, Vec, format};
use crate::error::{Error, Result};
use crate::format::ContainerFormat;
use crate::formats::common::crc16;
use crate::formats::members::{Member, MemberList, Members};
use crate::{Metadata, sanitize_path_component};

use super::{file_name, file_time};
use codecs::{Fork, method_name, sum16, xor8};

const LABEL: &str = "DiskDoubler";
// Real forks stay below it; a run of the run-length code inside LZH data or
// one LZW string can give more.
const BUDGET_RATIO: u64 = 2048;

const FILE_MAGIC: &[u8] = &[0xAB, 0xCD, 0x00, 0x54];
const FILE_HEADER_LEN: usize = 84;
const FILE_HEADER_CRC: usize = 82;

fn be16(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(*data.get(at..)?.first_chunk()?))
}

fn be32(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(*data.get(at..)?.first_chunk()?))
}

/// Whether `data` starts with a sound header of one of the four forms.
#[must_use]
pub fn is_diskdoubler_file(data: &[u8]) -> bool {
    let Some(magic) = data.first_chunk::<4>() else {
        return false;
    };
    match magic {
        [0xAB, 0xCD, 0x00, 0x54] => is_file_header(data),
        b"DDAR" => has_crc(data, 76),
        b"DDA2" => has_crc(data, 60),
        b"SPLT" => split::is_part_header(data),
        _ => false,
    }
}

// The field at `at` holds the CRC of everything before it.
fn has_crc(data: &[u8], at: usize) -> bool {
    be16(data, at).is_some_and(|crc| crc == crc16::xmodem(&data[..at]))
}

// Section 2. `data` may go on behind the file, whose end is then unknown.
fn is_file_header(data: &[u8]) -> bool {
    if data.len() < FILE_HEADER_LEN {
        return false;
    }
    if has_crc(data, FILE_HEADER_CRC) {
        return true;
    }
    let packed = |at| be32(data, at).map_or(u64::MAX, u64::from);
    let is_method = |at: usize| data[at] & 0x7F <= 10;
    let is_delta = |at| be16(data, at).is_some_and(|delta| delta <= 2);
    // Older versions store no CRC.
    data[82..84] == [0, 0]
        && data[22] == 0x2A
        && data[23] == 0
        && data[53] == 0
        && is_method(20)
        && is_method(21)
        && is_delta(54)
        && is_delta(56)
        && FILE_HEADER_LEN as u64 + packed(8) + packed(16) <= data.len() as u64
}

// `name` is that of the file: a single compressed file stores none (3.3).
pub(crate) fn open(data: &[u8], prefix: String, depth: u32, name: &str) -> Result<Members> {
    if depth == 0 {
        return Err(Error::MaxDepthExceeded);
    }
    if data.starts_with(split::MAGIC) {
        return split::open(data, prefix, depth, name, &|_, _| false);
    }
    if !is_diskdoubler_file(data) {
        return Err(Error::invalid_format("Not a DiskDoubler file"));
    }
    let mut list = MemberList::new(LABEL, data.len(), BUDGET_RATIO);
    match &data[..4] {
        b"DDAR" => read_ddar(data, &mut list),
        b"DDA2" => read_dda2(data, &mut list),
        _ => {
            let path = sanitize_path_component(original_name(name));
            add_compressed(&mut list, path, data, true);
        }
    }
    Ok(list.finish(prefix, ContainerFormat::DiskDoubler))
}

// Section 3.3.
fn original_name(name: &str) -> &str {
    let is_suffix = |at: usize| {
        name.get(at..)
            .is_some_and(|end| end.eq_ignore_ascii_case(".dd") || end.eq_ignore_ascii_case(".sea"))
    };
    match name.rfind('.') {
        Some(at) if at > 0 && is_suffix(at) => &name[..at],
        _ if name.is_empty() => "_",
        _ => name,
    }
}

fn code(data: &[u8], at: usize) -> [u8; 4] {
    be32(data, at).unwrap_or(0).to_be_bytes()
}

// `index` is 0 for the data and 1 for the resource fork.
fn stored_fork(header: &[u8; FILE_HEADER_LEN], index: usize) -> Fork {
    let short = |at| be16(header, at).unwrap_or(0);
    let info = header[52];
    Fork {
        method: header[20 + index] & 0x7F,
        delta: short(54 + 2 * index),
        unpacked_len: be32(header, 4 + 8 * index).unwrap_or(0),
        checksum: short(48 + 2 * index),
        second_checksum: (info & 0x40 != 0).then(|| short(78 + 2 * index)),
        mask: if header[22] >= 0x2A && info & 0x80 == 0 {
            0x5A
        } else {
            0
        },
    }
}

// Section 3: a file header at the start of `data` and the forks behind it.
fn add_compressed(list: &mut MemberList, path: String, data: &[u8], has_copy: bool) {
    let Some((header, body)) = data.split_first_chunk::<FILE_HEADER_LEN>() else {
        return list.skip(path, "the file header is cut off");
    };
    let long = |at| be32(header, at).unwrap_or(0);
    let short = |at| be16(header, at).unwrap_or(0);
    let forks = [stored_fork(header, 0), stored_fork(header, 1)];
    let packed_len = [long(8) as usize, long(16) as usize];
    let resource_end = packed_len[0].saturating_add(packed_len[1]);
    let packed = [
        body.get(..packed_len[0]),
        body.get(packed_len[0]..resource_end),
    ];

    let mut unpacked = [Vec::new(), Vec::new()];
    for index in 0..2 {
        match read_fork(list, &forks[index], packed[index]) {
            Ok(fork) => unpacked[index] = fork,
            Err(why) => {
                let method = forks[index].method;
                // A file is not listed without its data fork.
                if index == 0 || forks[0].unpacked_len == 0 {
                    let which = ["data", "resource"][index];
                    return list.skip(path, format!("{which} fork, method {method}: {why}"));
                }
                list.note(|| format!("'{path}': resource fork, method {method}: {why}"));
            }
        }
    }

    let flags = has_copy
        .then(|| copied_flags(header, body.get(resource_end..)?))
        .flatten()
        .unwrap_or_else(|| short(40));
    let metadata = Metadata::new()
        .with_type_creator(code(header, 32), code(header, 36))
        .with_finder_flags(flags)
        .with_modified(file_time(long(24)))
        .with_created(file_time(long(28)))
        .with_compression_method(methods(&forks));
    let [data, resource_fork] = unpacked;
    list.add(Member {
        path,
        data,
        resource_fork,
        metadata,
    });
}

fn methods(forks: &[Fork; 2]) -> String {
    let [data, resource] = forks.map(|fork| method_name(fork.method));
    match forks.map(|fork| fork.unpacked_len) {
        [_, 0] => data.into(),
        [0, _] => resource.into(),
        _ if data == resource => data.into(),
        _ => format!("data:{data}, rsrc:{resource}"),
    }
}

// The packer cleared some Finder flags in the header at the front only (3.1).
fn copied_flags(header: &[u8; FILE_HEADER_LEN], rest: &[u8]) -> Option<u16> {
    let copy = rest.get(..FILE_HEADER_LEN)?;
    (copy[..40] == header[..40] && copy[42..82] == header[42..82] && has_crc(copy, FILE_HEADER_CRC))
        .then(|| be16(copy, 40))?
}

fn read_fork(list: &mut MemberList, fork: &Fork, packed: Option<&[u8]>) -> codecs::Result<Vec<u8>> {
    if fork.unpacked_len == 0 {
        return Ok(Vec::new());
    }
    let packed = packed.ok_or("the packed data is cut off")?;
    fork.check(packed)?;
    let len = fork.unpacked_len as usize;
    if len > list.allowance() || list.charge(len).is_err() {
        return Err("output exceeds the size budget for this input");
    }
    fork.unpack(packed)
}

// A file stored as it is, with the forks one after the other.
fn add_stored(
    list: &mut MemberList,
    path: String,
    [data, resource_fork]: [&[u8]; 2],
    is_sound: [bool; 2],
    metadata: Metadata,
) {
    const DAMAGED: &str = "wrong checksum";
    if !is_sound[0] || !is_sound[1] && data.is_empty() {
        return list.skip(path, DAMAGED);
    }
    if !is_sound[1] {
        list.note(|| format!("'{path}': resource fork: {DAMAGED}"));
    }
    if let Err(error) = list.charge(data.len() + resource_fork.len()) {
        return list.skip(path, error);
    }
    list.add(Member {
        path,
        data: data.to_vec(),
        resource_fork: if is_sound[1] {
            resource_fork.to_vec()
        } else {
            Vec::new()
        },
        metadata: metadata.with_compression_method(method_name(0)),
    });
}

// A stored name of at most `most` bytes behind its length.
fn stored_name(record: &[u8], at: usize, most: usize) -> String {
    let len = usize::from(record[at]).min(most);
    file_name(&record[at + 1..=at + len])
}

const CUT_OFF: &str = "the archive is cut off";
const BAD_RECORD: &str = "a record is damaged";
// Deeper ones are not listed. In DDAR their contents go to the deepest folder
// that is, in DDA2 to the top.
const MAX_FOLDER_DEPTH: usize = 100;
const TOO_DEEP: &str = "folders are nested too deeply; their contents are listed higher up";

// Section 4.
const DDAR_HEADER_LEN: usize = 78;
const DDAR_RECORD_LEN: usize = 124;

fn read_ddar(data: &[u8], list: &mut MemberList) {
    let end = be32(data, 8).map_or(0, |len| len as usize);
    if end > data.len() {
        list.incomplete(CUT_OFF);
    }
    let mut rest = data[..end.min(data.len())]
        .get(DDAR_HEADER_LEN..)
        .unwrap_or_default();
    let mut folders: Vec<String> = Vec::new();
    // Folders that are open below the deepest one kept.
    let mut too_deep = 0usize;
    while !rest.is_empty() {
        // The copy of a file header that its record does not count.
        if rest.starts_with(FILE_MAGIC) && rest.len() >= FILE_HEADER_LEN {
            rest = &rest[FILE_HEADER_LEN..];
            continue;
        }
        let Some((record, body)) = rest.split_first_chunk::<DDAR_RECORD_LEN>() else {
            return list.incomplete(CUT_OFF);
        };
        if !record.starts_with(b"DDAR") || !has_crc(record, DDAR_RECORD_LEN - 2) {
            return list.incomplete(BAD_RECORD);
        }
        rest = body;
        // The end of a folder repeats the fields of the last file.
        if record[73] != 0 {
            if too_deep > 0 {
                too_deep -= 1;
            } else {
                folders.pop();
            }
            continue;
        }
        if record[72] != 0 && folders.len() == MAX_FOLDER_DEPTH {
            too_deep += 1;
            list.note(|| TOO_DEEP.into());
            continue;
        }
        let parent = folders.last().map_or("", String::as_str);
        let path = match list.join(parent, &stored_name(record, 8, 63)) {
            Ok(path) => path,
            Err(error) => return list.incomplete(error),
        };
        if record[72] != 0 {
            if let Err(error) = list.charge(path.len()) {
                return list.incomplete(error);
            }
            list.add_directory(path.clone());
            folders.push(path);
            continue;
        }

        let long = |at| be32(record, at).unwrap_or(0);
        let short = |at| be16(record, at).unwrap_or(0);
        let Some((first, second, next)) =
            body.split_at_checked(long(74) as usize)
                .and_then(|(first, rest)| {
                    let (second, next) = rest.split_at_checked(long(78) as usize)?;
                    Some((first, second, next))
                })
        else {
            if long(78) == 0 && is_compressed(record, body) {
                add_compressed(list, path, body, true);
            } else {
                list.skip(path, CUT_OFF);
            }
            return list.incomplete(CUT_OFF);
        };
        rest = next;
        let is_sound = [sum16(first) == short(118), sum16(second) == short(120)];
        if second.is_empty() && is_compressed(record, first) {
            if is_sound[0] {
                add_compressed(list, path, first, true);
            } else {
                list.skip(path, "the packed data has a wrong checksum");
            }
            continue;
        }
        let metadata = Metadata::new()
            .with_type_creator(code(record, 90), code(record, 94))
            .with_finder_flags(short(98))
            .with_created(file_time(long(82)))
            .with_modified(file_time(long(86)));
        add_stored(list, path, [first, second], is_sound, metadata);
    }
}

// Section 4.3.
fn is_compressed(record: &[u8], body: &[u8]) -> bool {
    code(record, 94) == *b"DDAP" && is_compressed_file(body)
}

// Section 5: where a record has its checksum, and its shortest length.
const fn dda2_shape(kind: u16) -> (usize, usize) {
    match kind {
        0x8000.. => (86, 88),
        0x4000.. => (54, 140),
        _ => (88, 90),
    }
}

const DDA2_HEADER_LEN: usize = 62;
// The parent of the outermost folder.
const DDA2_ROOT: u32 = 1;

fn read_dda2(data: &[u8], list: &mut MemberList) {
    let mut rest = data.get(DDA2_HEADER_LEN..).unwrap_or_default();
    // Paths by folder id. The archive itself is a folder that is not shown.
    let mut folders: FastMap<u32, String> = FastMap::default();
    loop {
        if rest.starts_with(b"DDA2\xBB\xBB") {
            return;
        }
        // The shortest fields that all records have.
        if rest.len() < 54 {
            return list.incomplete(CUT_OFF);
        }
        let long = |at| be32(rest, at).unwrap_or(0);
        let short = |at| be16(rest, at).unwrap_or(0);
        let kind = short(4);
        let (crc_at, least) = dda2_shape(kind);
        if rest.len() < least {
            return list.incomplete(CUT_OFF);
        }
        let len = long(42) as usize;
        if !rest.starts_with(b"DDA2") || !has_crc(rest, crc_at) || len < least {
            return list.incomplete(BAD_RECORD);
        }
        let (record, next) = rest.split_at_checked(len).unwrap_or((rest, &[]));
        let name = stored_name(record, 6, 31);
        let (parent_id, id) = (long(38), long(62));

        if parent_id == DDA2_ROOT && kind >= 0x8000 && folders.is_empty() {
            folders.insert(id, String::new());
            rest = next;
            continue;
        }
        let parent = folders.get(&parent_id).map_or_else(
            || {
                list.note(|| format!("'{name}' is in an unknown folder"));
                ""
            },
            String::as_str,
        );
        let path = match list.join(parent, &name) {
            Ok(path) => path,
            Err(error) => return list.incomplete(error),
        };
        match kind {
            0x8000.. if path.matches('/').count() >= MAX_FOLDER_DEPTH => {
                list.note(|| TOO_DEEP.into());
            }
            0x8000.. => {
                if let Err(error) = list.charge(path.len()) {
                    return list.incomplete(error);
                }
                let mut is_new = false;
                folders.entry(id).or_insert_with(|| {
                    is_new = true;
                    path.clone()
                });
                if !is_new {
                    list.note(|| format!("'{path}' has the number of another folder"));
                }
                list.add_directory(path);
            }
            0x4000.. => {
                let file = &record[56..];
                if is_compressed_file(file) {
                    add_compressed(list, path, file, false);
                } else {
                    list.skip(path, "the file header is damaged");
                }
            }
            _ => {
                let forks = record[90..]
                    .split_at_checked(long(78) as usize)
                    .and_then(|(data, rest)| Some([data, rest.get(..long(82) as usize)?]));
                if let Some(forks) = forks {
                    let is_sound = [xor8(forks[0]) == rest[86], xor8(forks[1]) == rest[87]];
                    let metadata = Metadata::new()
                        .with_type_creator(code(rest, 62), code(rest, 66))
                        .with_finder_flags(short(70))
                        .with_created(file_time(long(54)))
                        .with_modified(file_time(long(58)));
                    add_stored(list, path, forks, is_sound, metadata);
                } else {
                    list.skip(path, CUT_OFF);
                }
            }
        }
        if record.len() < len {
            return list.incomplete(CUT_OFF);
        }
        rest = next;
    }
}

fn is_compressed_file(data: &[u8]) -> bool {
    data.starts_with(FILE_MAGIC) && is_file_header(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::{Vec, vec};

    fn sealed(magic: &[u8], len: usize) -> Vec<u8> {
        let mut header = vec![0u8; len];
        header[..4].copy_from_slice(magic);
        header[9] = 7;
        let crc = crc16::xmodem(&header[..len - 2]);
        header[len - 2..].copy_from_slice(&crc.to_be_bytes());
        header
    }

    #[test]
    fn headers_need_their_checksum() {
        for (magic, len) in [
            (&[0xAB, 0xCD, 0x00, 0x54][..], 84),
            (b"DDAR", 78),
            (b"DDA2", 62),
        ] {
            let header = sealed(magic, len);
            assert!(is_diskdoubler_file(&header));
            assert!(!is_diskdoubler_file(&header[..len - 1]));
            for at in 0..len {
                let mut damaged = header.clone();
                damaged[at] ^= 0x10;
                assert!(!is_diskdoubler_file(&damaged), "{len} {at}");
            }
        }
    }

    #[test]
    fn older_files_have_no_checksum() {
        let mut file = vec![0u8; 100];
        file[..4].copy_from_slice(&[0xAB, 0xCD, 0x00, 0x54]);
        file[11] = 10;
        file[19] = 6;
        file[20] = 0x81;
        file[22] = 0x2A;
        file[55] = 1;
        assert!(is_diskdoubler_file(&file));
        assert!(!is_diskdoubler_file(&file[..99]));
        for (at, value) in [(20, 11), (22, 0), (23, 1), (53, 1), (55, 3), (8, 0xFF)] {
            let mut damaged = file.clone();
            damaged[at] = value;
            assert!(!is_diskdoubler_file(&damaged), "{at}");
        }
    }

    use crate::Container;
    use codecs::tests::hex;

    // Fills in the checksum of a header or record.
    fn seal(mut record: Vec<u8>, at: usize) -> Vec<u8> {
        let crc = crc16::xmodem(&record[..at]).to_be_bytes();
        record[at..at + 2].copy_from_slice(&crc);
        record
    }

    fn put(record: &mut [u8], at: usize, value: u32) {
        record[at..at + 4].copy_from_slice(&value.to_be_bytes());
    }

    // A data fork by method 2 and a stored resource fork.
    const PACKED: &str = "3B 38 28 3B 89 DD C7 7B 30";
    const PLAIN: &[u8] = b"abracadabra";

    fn compressed(resource_fork: &[u8], flags: u8) -> Vec<u8> {
        let packed = hex(PACKED);
        let mut file = vec![0u8; FILE_HEADER_LEN];
        file[..4].copy_from_slice(FILE_MAGIC);
        put(&mut file, 4, PLAIN.len() as u32);
        put(&mut file, 8, packed.len() as u32);
        put(&mut file, 12, resource_fork.len() as u32);
        put(&mut file, 16, resource_fork.len() as u32);
        file[20] = 2;
        file[22] = 0x2A;
        put(&mut file, 24, 0xA000_0002);
        put(&mut file, 28, 0x0001_5FFE);
        file[32..40].copy_from_slice(b"TEXTttxt");
        file[40] = flags;
        file[48..50].copy_from_slice(&[0x04, 0x54]);
        let mut file = seal(file, FILE_HEADER_CRC);
        file.extend_from_slice(&packed);
        file.extend_from_slice(resource_fork);
        file
    }

    // The smallest one: header and an empty map.
    fn fork() -> Vec<u8> {
        let mut fork = vec![0u8; 286];
        fork[2] = 1;
        fork[6] = 1;
        fork[15] = 30;
        fork
    }

    fn read(data: &[u8]) -> Members {
        open(data, "p".into(), 1, "x.dd").unwrap()
    }

    fn files(members: &Members) -> Vec<(String, Vec<u8>)> {
        let mut files = Vec::new();
        members
            .visit(&mut |entry| {
                files.push((entry.path.into(), entry.data.to_vec()));
                Ok(true)
            })
            .unwrap();
        files
    }

    fn problem(members: &Members) -> String {
        members.skipped_entries().unwrap_or_default()
    }

    #[test]
    fn suffixes_are_removed_from_names() {
        for (name, original) in [
            ("a.dd", "a"),
            ("a.b.SEA", "a.b"),
            ("a.txt", "a.txt"),
            (".dd", ".dd"),
            ("", "_"),
            ("ä.dd", "ä"),
        ] {
            assert_eq!(original_name(name), original);
        }
    }

    #[test]
    fn single_files() {
        let file = compressed(&fork(), 1);
        let members = read(&file);
        assert_eq!(members.get_file("x"), Some(PLAIN));
        assert_eq!(members.get_file("x/..namedfork/rsrc"), Some(&fork()[..]));
        members
            .visit(&mut |entry| {
                let metadata = entry.metadata.unwrap();
                assert_eq!(metadata.type_code, Some(*b"TEXT"));
                assert_eq!(metadata.finder_flags, Some(0x0100));
                assert_eq!(metadata.modified, file_time(0xA000_0002));
                // A clock that was not set.
                assert_eq!(metadata.created, None);
                assert_eq!(
                    metadata.compression_method.as_deref(),
                    Some("data:adaptive tree, rsrc:stored")
                );
                Ok(false)
            })
            .unwrap();

        // The header behind the forks has the true flags, unless it differs.
        let flags = |copy: &[u8]| {
            let mut flags = None;
            read(&[&file, copy].concat())
                .visit(&mut |entry| {
                    flags = entry.metadata.unwrap().finder_flags;
                    Ok(false)
                })
                .unwrap();
            flags
        };
        let copy = &compressed(&fork(), 0x21)[..FILE_HEADER_LEN];
        assert_eq!(flags(copy), Some(0x2100));
        assert_eq!(flags(&copy[..80]), Some(0x0100));
        let mut other = copy.to_vec();
        other[45] = 1;
        assert_eq!(flags(&seal(other, FILE_HEADER_CRC)), Some(0x0100));
    }

    #[test]
    fn damaged_single_files() {
        let file = compressed(&fork(), 0);
        for cut in FILE_HEADER_LEN..file.len() {
            let members = read(&file[..cut]);
            let has_data = cut >= FILE_HEADER_LEN + 9;
            assert_eq!(members.get_file("x"), has_data.then_some(PLAIN));
            assert_eq!(members.get_file("x/..namedfork/rsrc"), None);
            assert!(problem(&members).contains("cut off"));
        }
        let mut damaged = file.clone();
        damaged[FILE_HEADER_LEN + 4] ^= 1;
        let members = read(&damaged);
        assert!(files(&members).is_empty());
        assert!(problem(&members).contains("data fork, method 2"));

        let mut unknown = file;
        unknown[21] = 3;
        let members = read(&seal(unknown, FILE_HEADER_CRC));
        assert_eq!(members.get_file("x"), Some(PLAIN));
        assert!(problem(&members).contains("resource fork, method 3"));
    }

    // `kind` is 1 at the start and 2 at the end of a folder.
    fn ddar_record(name: &str, kind: u8, creator: &[u8; 4], forks: [&[u8]; 2]) -> Vec<u8> {
        let mut record = vec![0u8; 124];
        record[..4].copy_from_slice(b"DDAR");
        record[8] = name.len() as u8;
        record[9..9 + name.len()].copy_from_slice(name.as_bytes());
        record[72] = kind & 1;
        record[73] = kind >> 1;
        put(&mut record, 74, forks[0].len() as u32);
        put(&mut record, 78, forks[1].len() as u32);
        record[94..98].copy_from_slice(creator);
        record[118..120].copy_from_slice(&sum16(forks[0]).to_be_bytes());
        record[120..122].copy_from_slice(&sum16(forks[1]).to_be_bytes());
        let mut record = seal(record, 122);
        if kind == 0 {
            record.extend_from_slice(&forks.concat());
        }
        record
    }

    fn ddar(records: &[Vec<u8>]) -> Vec<u8> {
        let records = records.concat();
        let mut archive = vec![0u8; 78];
        archive[..4].copy_from_slice(b"DDAR");
        put(&mut archive, 8, 78 + records.len() as u32);
        let mut archive = seal(archive, 76);
        archive.extend_from_slice(&records);
        archive
    }

    #[test]
    fn ddar_archives() {
        let file = compressed(b"", 0);
        let with_copy = [&file[..], &file[..FILE_HEADER_LEN]].concat();
        let none: [&[u8]; 2] = [b"", b""];
        let archive = ddar(&[
            ddar_record("a", 1, b"\0\0\0\0", none),
            ddar_record("b", 1, b"\0\0\0\0", none),
            ddar_record("in/side", 0, b"DDAP", [&with_copy, b""]),
            // The end of a folder has the lengths of the last file.
            ddar_record("junk", 2, b"DDAP", [&with_copy, b""]),
            ddar_record("plain", 0, b"ttxt", [b"data", &fork()]),
            ddar_record("junk", 2, b"\0\0\0\0", none),
            ddar_record("junk", 2, b"\0\0\0\0", none),
            ddar_record("last", 0, b"DDAP", [&file, b""]),
            file[..FILE_HEADER_LEN].to_vec(),
            ddar_record("empty", 1, b"\0\0\0\0", none),
        ]);
        let members = read(&archive);
        assert_eq!(problem(&members), "");
        assert_eq!(members.empty_directories(), ["empty"]);
        assert_eq!(members.get_file("a/b/in_side"), Some(PLAIN));
        assert_eq!(members.get_file("last"), Some(PLAIN));
        assert_eq!(members.get_file("a/plain"), Some(&b"data"[..]));
        assert_eq!(
            members.get_file("a/plain/..namedfork/rsrc"),
            Some(&fork()[..])
        );
        // What follows the archive is not part of it.
        assert_eq!(problem(&read(&[&archive[..], b"tail"].concat())), "");
        for cut in 78..archive.len() {
            assert!(problem(&read(&archive[..cut])).contains("cut off"));
        }
        for at in 78..archive.len() {
            let mut damaged = archive.clone();
            damaged[at] ^= 1;
            let read = read(&damaged);
            assert!(
                !problem(&read).is_empty() || files(&read) == files(&members),
                "{at}"
            );
        }
    }

    fn dda2_record(kind: u16, parent: u32, name: &str, rest: &[u8]) -> Vec<u8> {
        let mut record = vec![0u8; 54];
        record[..4].copy_from_slice(b"DDA2");
        record[4..6].copy_from_slice(&kind.to_be_bytes());
        record[6] = name.len() as u8;
        record[7..7 + name.len()].copy_from_slice(name.as_bytes());
        put(&mut record, 38, parent);
        put(&mut record, 42, 54 + rest.len() as u32);
        record.extend_from_slice(rest);
        record
    }

    fn dda2_folder(parent: u32, id: u32, name: &str) -> Vec<u8> {
        let mut rest = vec![0u8; 34];
        put(&mut rest, 8, id);
        seal(dda2_record(0x9000, parent, name, &rest), 86)
    }

    fn dda2_file(parent: u32, name: &str, file: &[u8]) -> Vec<u8> {
        let rest = [&[0, 0], file].concat();
        seal(dda2_record(0x5000, parent, name, &rest), 54)
    }

    fn dda2_plain(parent: u32, name: &str, forks: [&[u8]; 2]) -> Vec<u8> {
        let mut rest = vec![0u8; 36];
        put(&mut rest, 24, forks[0].len() as u32);
        put(&mut rest, 28, forks[1].len() as u32);
        rest[32] = xor8(forks[0]);
        rest[33] = xor8(forks[1]);
        rest.extend_from_slice(&forks.concat());
        seal(dda2_record(0x1000, parent, name, &rest), 88)
    }

    fn dda2(records: &[Vec<u8>]) -> Vec<u8> {
        let mut archive = vec![0u8; 62];
        archive[..6].copy_from_slice(b"DDA2\x00\x3E");
        let mut archive = seal(archive, 60);
        archive.extend_from_slice(&records.concat());
        archive.extend_from_slice(b"DDA2\xBB\xBB\xBE\xCD");
        archive
    }

    #[test]
    fn dda2_archives() {
        let file = compressed(b"", 0);
        let archive = dda2(&[
            dda2_folder(1, 2, "archive"),
            dda2_folder(2, 3, "a"),
            dda2_folder(3, 4, "b"),
            dda2_file(4, "one", &file),
            dda2_folder(3, 5, "c"),
            dda2_file(5, "two", &file),
            dda2_plain(2, "plain", [b"data", &fork()]),
            dda2_folder(5, 6, "empty"),
        ]);
        let members = read(&archive);
        assert_eq!(problem(&members), "");
        assert_eq!(members.empty_directories(), ["a/c/empty"]);
        assert_eq!(members.get_file("a/b/one"), Some(PLAIN));
        assert_eq!(members.get_file("a/c/two"), Some(PLAIN));
        assert_eq!(members.get_file("plain"), Some(&b"data"[..]));
        assert_eq!(
            members.get_file("plain/..namedfork/rsrc"),
            Some(&fork()[..])
        );
        for cut in 62..archive.len() - 2 {
            assert!(problem(&read(&archive[..cut])).contains("cut off"), "{cut}");
        }
        for at in 62..archive.len() - 2 {
            let mut damaged = archive.clone();
            damaged[at] ^= 1;
            let read = read(&damaged);
            assert!(
                !problem(&read).is_empty() || files(&read) == files(&members),
                "{at}"
            );
        }
    }

    // The paths would add up to gigabytes.
    #[test]
    fn folders_nest_only_so_deep() {
        const DEPTH: usize = 3000;
        let name = "n".repeat(31);
        let none: [&[u8]; 2] = [b"", b""];
        let mut records = vec![ddar_record(&name, 1, b"\0\0\0\0", none); DEPTH];
        records.push(ddar_record("deep", 0, b"ttxt", [b"1", b""]));
        records.extend(vec![ddar_record("", 2, b"\0\0\0\0", none); DEPTH]);
        records.push(ddar_record("top", 0, b"ttxt", [b"2", b""]));
        let members = read(&ddar(&records));
        assert!(problem(&members).contains("nested too deeply"));
        let deepest = vec![name.as_str(); MAX_FOLDER_DEPTH].join("/");
        let path = format!("{deepest}/deep");
        assert_eq!(members.get_file(&path), Some(&b"1"[..]));
        assert_eq!(members.get_file("top"), Some(&b"2"[..]));

        let mut records = vec![dda2_folder(1, 2, "archive")];
        for id in 2..2 + DEPTH as u32 {
            records.push(dda2_folder(id, id + 1, &name));
        }
        records.push(dda2_plain(2, "top", [b"2", b""]));
        let members = read(&dda2(&records));
        assert!(problem(&members).contains("nested too deeply"));
        assert_eq!(members.get_file("top"), Some(&b"2"[..]));
        let longest = members.empty_directories().iter().map(String::len).max();
        assert_eq!(longest, Some(deepest.len()));
    }

    #[test]
    fn dda2_folder_numbers_are_checked() {
        let members = read(&dda2(&[
            dda2_folder(1, 2, "archive"),
            dda2_folder(2, 3, "a"),
            dda2_folder(3, 3, "again"),
            dda2_plain(3, "one", [b"1", b""]),
            dda2_plain(9, "two", [b"2", b""]),
        ]));
        assert_eq!(members.get_file("a/one"), Some(&b"1"[..]));
        assert_eq!(members.get_file("two"), Some(&b"2"[..]));
        assert_eq!(
            problem(&members),
            "DiskDoubler: 'a/again' has the number of another folder (and 1 more)"
        );
        // A record without a length would be read for ever.
        let mut record = dda2_plain(1, "x", [b"", b""]);
        put(&mut record, 42, 0);
        let members = read(&dda2(&[seal(record, 88)]));
        assert!(problem(&members).contains("a record is damaged"));
    }

    // Every file claims far more than the archive may give.
    #[test]
    fn output_is_limited() {
        let mut file = compressed(b"", 0);
        put(&mut file, 4, u32::MAX);
        file[20] = 7;
        let file = seal(file, FILE_HEADER_CRC);
        let members = read(&dda2(&[dda2_folder(1, 2, "x"), dda2_file(2, "y", &file)]));
        assert!(problem(&members).contains("size budget"));
    }
}
