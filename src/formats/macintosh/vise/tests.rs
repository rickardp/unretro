use super::*;
use crate::compat::{ToString, vec};
use crate::formats::common::crc32::crc32;

// The complete archives of the specification.
#[rustfmt::skip]
const SVCT: [u8; 365] = [
    0x53, 0x56, 0x43, 0x54, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0xB0, 0x00, 0x00, 0x00,
    0x80, 0x01, 0x03, 0x01, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x7A, 0x80, 0x01, 0x03, 0x01, 0x99, 0x16, 0x9A, 0x3F,
    0xB6, 0xC3, 0x15, 0xC7, 0x9A, 0x99, 0x0C, 0x11, 0x19, 0x97, 0x3F, 0x8E, 0x34, 0x16, 0xD6, 0xE6,
    0xDE, 0x1D, 0xEA, 0x34, 0x66, 0x58, 0x4C, 0x4E, 0x8C, 0xA6, 0x8D, 0x41, 0x8C, 0xA6, 0x65, 0xA7,
    0x12, 0x9D, 0x67, 0xAC, 0x1B, 0xA7, 0x2C, 0x29, 0xB3, 0x4C, 0x67, 0x2D, 0xDA, 0x12, 0xF9, 0x3F,
    0xAC, 0x12, 0xDA, 0x67, 0x8C, 0x05, 0x52, 0x2A, 0x2D, 0xAD, 0x26, 0x18, 0xC7, 0xFD, 0xC7, 0xBA,
    0xC7, 0x16, 0xC2, 0x34, 0xF3, 0x7F, 0x45, 0x15, 0xC7, 0x8C, 0x43, 0x56, 0x43, 0x54, 0x00, 0x00,
    0x00, 0xDF, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x44, 0x56,
    0x43, 0x54, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0xB0, 0x00, 0x00, 0x00, 0xB0, 0x00, 0x00, 0x3C, 0x00, 0x00, 0x00, 0x03, 0x00, 0x00,
    0x00, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x04, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x44, 0x6F, 0x63, 0x73, 0x46, 0x56, 0x43, 0x54, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x54, 0x45, 0x58, 0x54, 0x74, 0x74, 0x78, 0x74, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xB0, 0x00, 0x00, 0x00, 0xB0, 0x00, 0x00, 0x3C, 0x00, 0x00,
    0x00, 0x42, 0x00, 0x00, 0x00, 0x59, 0x00, 0x00, 0x00, 0x0C, 0x00, 0x00, 0x00, 0x05, 0xE0, 0x68,
    0x07, 0xBF, 0x00, 0x00, 0x00, 0x03, 0x00, 0x00, 0x00, 0x04, 0x00, 0x01, 0x00, 0x01, 0x00, 0x00,
    0x00, 0x2C, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x07, 0x00, 0x52, 0x65, 0x61, 0x64, 0x20, 0x4D, 0x65,
];
#[rustfmt::skip]
const VISE: [u8; 138] = [
    0x56, 0x49, 0x53, 0x45, 0xB0, 0x00, 0x00, 0x00, 0x04, 0x00, 0x00, 0x04, 0x00, 0x00, 0x00, 0x1E,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x36, 0x00, 0x00, 0x00, 0x11, 0xCD, 0x0D, 0x03, 0xE0,
    0x60, 0x03, 0xE0, 0xE0, 0xE0, 0xE0, 0xE0, 0xE0, 0x40, 0x22, 0x23, 0x03, 0x01, 0x80, 0x01, 0x01,
    0x21, 0x7B, 0x00, 0xA8, 0x04, 0x9C, 0x00, 0x01, 0x00, 0x00, 0x33, 0x00, 0x54, 0x45, 0x58, 0x54,
    0x74, 0x74, 0x78, 0x74, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xB0, 0x00, 0x00, 0x00,
    0xB0, 0x00, 0x00, 0x3C, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x11,
    0x00, 0x00, 0x00, 0x1E, 0x00, 0x00, 0x00, 0x00, 0x00, 0x18, 0x03, 0x41, 0x42, 0x43, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
];

const TEXT: &[u8] =
    b"She sells sea shells on the sea shore.\rThe shells she sells are sea shells, she is sure.\r";

// Fields of the file record of `SVCT`.
const FILE: usize = 0xEA;

type Files = Vec<(String, Vec<u8>)>;

fn open_beside(
    data: &[u8],
    path: &str,
    sibling: &dyn Fn(&str) -> Option<Vec<u8>>,
) -> Result<InstallerViseContainer> {
    let name = path.rsplit('/').next().unwrap();
    InstallerViseContainer::from_bytes_with_siblings(data, path.into(), 5, name, sibling)
}

fn open(data: &[u8]) -> Result<InstallerViseContainer> {
    open_beside(data, "Setup", &|_| None)
}

fn files_of(container: &InstallerViseContainer) -> (Files, String) {
    let mut files = Vec::new();
    container
        .visit(&mut |entry| {
            let path = entry.path.strip_prefix(&container.prefix).unwrap();
            files.push((path[1..].to_string(), entry.data.to_vec()));
            Ok(true)
        })
        .unwrap();
    (files, container.skipped_entries().unwrap_or_default())
}

fn read(data: &[u8]) -> (Files, String) {
    files_of(&open(data).unwrap())
}

fn put32(data: &mut [u8], at: usize, value: usize) {
    data[at..at + 4].copy_from_slice(&(value as u32).to_be_bytes());
}

// `SVCT` without its resource fork, which is not a valid one.
fn valid() -> Vec<u8> {
    let mut data = SVCT.to_vec();
    data[FILE + 76..FILE + 84].fill(0);
    put32(&mut data, FILE + 84, crc32(TEXT) as usize);
    data
}

// `data`, cut at `at`, as two parts.
fn split(data: &[u8], at: usize) -> (Vec<u8>, Vec<u8>) {
    let table = be32_size(data, 36).unwrap();
    let mut first = [&data[..at], &data[table..]].concat();
    put32(&mut first, 20, 2);
    put32(&mut first, 36, at);
    let mut second = data[..44].to_vec();
    put32(&mut second, 4, 2);
    put32(&mut second, 20, 0);
    put32(&mut second, 36, 0);
    second.extend_from_slice(&data[at..table]);
    (first, second)
}

#[test]
fn the_documented_archive_is_read() {
    let container = open(&SVCT).unwrap();
    let mut metadata = None;
    container
        .visit(&mut |entry| {
            assert_eq!(entry.path, "Setup/Docs/Read Me");
            assert_eq!(entry.data, TEXT);
            metadata = entry.metadata.cloned();
            Ok(true)
        })
        .unwrap();
    let metadata = metadata.unwrap();
    assert_eq!(metadata.type_code, Some(*b"TEXT"));
    assert_eq!(metadata.creator_code, Some(*b"ttxt"));
    assert_eq!(metadata.compression_method.as_deref(), Some("deflate"));
    assert_eq!(metadata.modified, Timestamp::from_mac(0xB000_003C, true));
    assert_eq!(metadata.created, Timestamp::from_mac(0xB000_0000, true));
    // The resource fork passes the checksum but is none.
    let skipped = container.skipped_entries().unwrap();
    assert!(skipped.contains("without its resource fork"), "{skipped}");
    let rsrc = container.read_file("docs/read me/..namedfork/rsrc");
    assert_eq!(rsrc.as_deref(), Some(&b"ABCDE"[..]));
    assert_eq!(container.info().entry_count, Some(1));

    let (files, skipped) = read(&valid());
    assert_eq!(files, [("Docs/Read Me".into(), TEXT.to_vec())]);
    assert_eq!(skipped, "");
}

#[test]
fn the_documented_old_archive_is_read() {
    let (files, skipped) = read(&VISE);
    assert_eq!(files, [("ABC".into(), b"ABCABCABCABC\rABCD".to_vec())]);
    assert_eq!(skipped, "");
}

#[test]
fn lookups_find_files_by_name() {
    let container = open(&valid()).unwrap();
    assert!(container.has_file("DOCS/read me"));
    assert!(!container.has_file("Docs/Read Me/..namedfork/rsrc"));
    assert!(!container.has_resource_fork("Docs/Read Me"));
    assert!(!container.has_file("Docs"));
    assert_eq!(container.read_file("Docs/Read Me").unwrap(), TEXT);
    assert!(container.read_file("Read Me").is_none());
}

#[test]
fn detection_is_strict() {
    for (at, value) in [
        (0, 0),
        (4, 2),
        (16, 2),
        (16, 0x8002_0301),
        (24, 1),
        (36, 43),
        (36, 0x7B),
        (36, SVCT.len() - 19),
        (36, 0xFFFF_FFFF),
        (0x7A, 0),
    ] {
        let mut data = SVCT;
        put32(&mut data, at, value);
        assert!(!is_installer_vise(&data), "{at} {value:X}");
    }
    for (at, value) in [
        (0, 0),
        (8, 5),
        (9, 1),
        (10, 2),
        (11, 1),
        (19, 1),
        (28, 0),
        (55, 0),
    ] {
        let mut data = VISE;
        data[at] = value;
        assert!(!is_installer_vise(&data), "{at} {value}");
    }
    assert!(open(b"").is_err());
    assert!(!is_installer_vise(&[]));
}

#[test]
fn unknown_versions_and_variants_are_named() {
    let message = |data: &[u8]| {
        assert!(!is_installer_vise(data));
        open(data).err().unwrap().to_string()
    };
    let mut data = SVCT;
    put32(&mut data, 16, 0x8001_0203);
    assert!(message(&data).contains("version 80010203"));

    let (_, second) = split(&valid(), 80);
    assert!(message(&second).contains("Part 2"));
    assert_eq!(volume_position("", &second, &|_| true), Some(2));
    assert_eq!(volume_position("", &SVCT, &|_| true), None);

    let mut half = second;
    put32(&mut half, 4, 1);
    put32(&mut half, 16, 0x8001_0B00);
    assert!(message(&half).contains("application"));
    assert_eq!(volume_position("", &half, &|_| true), Some(1));

    let deep =
        InstallerViseContainer::from_bytes_with_siblings(&SVCT, String::new(), 0, "", &|_| None);
    assert!(matches!(deep, Err(Error::MaxDepthExceeded)));
}

#[cfg(feature = "common")]
fn leaves(name: &str, data: &[u8]) -> Vec<(String, usize)> {
    let mut found = Vec::new();
    crate::Loader::from_bytes(data.to_vec(), name)
        .visit(crate::EntryType::Leaves, |entry| {
            found.push((entry.path.to_string(), entry.data.len()));
            Ok(crate::VisitAction::Continue)
        })
        .unwrap();
    found
}

// A tar archive of one file.
#[cfg(feature = "common")]
fn tar(name: &str, data: &[u8]) -> Vec<u8> {
    let mut header = [0; 512];
    header[..name.len()].copy_from_slice(name.as_bytes());
    header[124..135].copy_from_slice(format!("{:011o}", data.len()).as_bytes());
    header[156] = b'0';
    header[257..265].copy_from_slice(b"ustar\x0000");
    header[148..156].fill(b' ');
    let sum: u32 = header.iter().map(|&byte| u32::from(byte)).sum();
    header[148..155].copy_from_slice(format!("{sum:06o}\0").as_bytes());
    let mut tar = [&header[..], data].concat();
    tar.resize(tar.len().next_multiple_of(512) + 1024, 0);
    tar
}

#[cfg(feature = "common")]
#[test]
fn a_file_that_gives_nothing_is_given_itself() {
    let whole = tar("Setup", &valid());
    let inside = ("t.tar/Setup/Docs/Read Me".to_string(), TEXT.len());
    assert_eq!(leaves("t.tar", &whole), [inside]);

    let (_, later) = split(&valid(), 80);
    let mut unknown = valid();
    put32(&mut unknown, 16, 0x8001_0203);
    // As in web installers and project files.
    let mut empty = valid();
    empty[FILE + 99] = 0;
    let mut old_part = VISE.to_vec();
    (old_part[9], old_part[10]) = (2, 2);
    put32(&mut old_part, 20, 0);
    let mut untold = valid();
    put32(&mut untold, 16, 0x8001_0305);
    for data in [later, unknown, empty, old_part, untold] {
        let found = leaves("t.tar", &tar("Setup", &data));
        assert_eq!(found, [("t.tar/Setup".to_string(), data.len())]);
    }
}

#[test]
fn a_false_number_of_parts_is_not_searched_for() {
    let mut data = valid();
    put32(&mut data, 20, 999);
    let lookups = core::cell::Cell::new(0);
    let container = open_beside(&data, "x/Tool 1/Setup 1", &|_| {
        lookups.set(lookups.get() + 1);
        None
    })
    .unwrap();
    assert!(lookups.get() < 400, "{}", lookups.get());
    let (files, skipped) = files_of(&container);
    assert_eq!(files.len(), 1);
    assert!(skipped.contains("part 2 to 999 of 999"), "{skipped}");
}

#[test]
fn a_name_leads_to_the_file_with_data() {
    // The same file again, but outside the archive.
    let mut data = valid();
    let mut record = data[FILE..].to_vec();
    record[99] = 0;
    data.extend(record);
    data[0x7A + 17] = 3;
    let container = open(&data).unwrap();
    assert_eq!(files_of(&container).0.len(), 1);
    assert!(container.has_file("Docs/Read Me"));
    assert_eq!(container.read_file("Docs/Read Me").unwrap(), TEXT);
}

#[test]
fn a_fork_continues_in_the_next_part() {
    // In the data, between the forks, and with nothing left in part 1.
    for cut in [80, 0x6E, 44] {
        let (first, second) = split(&SVCT, cut);
        let container = open_beside(&first, "x/Tool 1/Setup", &|name| {
            (name == "../Tool 2/Segment.2").then(|| second.clone())
        })
        .unwrap();
        let (files, _) = files_of(&container);
        assert_eq!(files, [("Docs/Read Me".into(), TEXT.to_vec())]);
        assert_eq!(container.consumed, ["x/Tool 2/Segment.2"]);
    }

    let (first, second) = split(&valid(), 80);
    let (files, skipped) = read(&first);
    assert!(files.is_empty());
    assert!(
        skipped.contains("part 2 of 2 is not available"),
        "{skipped}"
    );
    assert!(
        skipped.contains("1 file(s) with data in a part"),
        "{skipped}"
    );
    // A part of another set.
    for at in [4, 12, 16] {
        let mut other = second.clone();
        other[at + 3] ^= 3;
        let container = open_beside(&first, "Setup", &|_| Some(other.clone())).unwrap();
        assert!(files_of(&container).0.is_empty(), "{at}");
    }
}

#[test]
fn old_parts_are_joined() {
    let stream = &VISE[24..54];
    let mut first = [&VISE[..34], &VISE[54..]].concat();
    (first[9], first[10]) = (1, 2);
    put32(&mut first, 20, 34);
    let mut second = VISE[..24].to_vec();
    (second[9], second[10]) = (2, 2);
    put32(&mut second, 20, 0);
    second.extend_from_slice(&stream[10..]);
    let container = open_beside(&first, "Index.1", &|name| {
        (name == "Index.2").then(|| second.clone())
    })
    .unwrap();
    let (files, skipped) = files_of(&container);
    assert_eq!(files[0].1, b"ABCABCABCABC\rABCD");
    assert_eq!(skipped, "");
    assert!(open(&second).is_err());
    let (files, skipped) = read(&first);
    assert!(files.is_empty());
    assert!(skipped.contains("part 2 of 2"), "{skipped}");
}

#[test]
fn a_bundle_takes_its_data_from_the_other_half() {
    // The record of the 0B versions is longer and has a longer table header.
    let mut record = vec![0; 212];
    record[..124].copy_from_slice(&valid()[FILE..FILE + 124]);
    record[97] = 0;
    record[124] = 4;
    record[187] = 5;
    record.extend_from_slice(b"Caf_Caf\xC3\xA9");
    let mut table = b"CVCT".to_vec();
    table.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0]);
    table.extend_from_slice(b"PACK");
    table.resize(100, 0);
    table.extend_from_slice(&record);
    let mut program = SVCT[..44].to_vec();
    put32(&mut program, 16, 0x8001_0B00);
    put32(&mut program, 36, 64);
    program.extend_from_slice(b"\0\0\0\0Joy!peffpwpc\0\0\0\0");
    let mut half = [&program[..44], &SVCT[44..0x7A]].concat();
    put32(&mut half, 20, 0);
    program.extend_from_slice(&table);

    let path = "Demo.app/Contents/MacOSClassic/Demo";
    let container = open_beside(&program, path, &|name| {
        (name == "../InstallerData/Installer.data").then(|| half.clone())
    })
    .unwrap();
    let (files, skipped) = files_of(&container);
    assert_eq!(files, [("Café".into(), TEXT.to_vec())]);
    assert_eq!(skipped, "");
    let consumed = "Demo.app/Contents/InstallerData/Installer.data";
    assert_eq!(container.consumed, [consumed]);

    let (files, skipped) = read(&program);
    assert!(files.is_empty());
    assert!(skipped.contains("Installer.data' is not available"));
}

#[test]
fn damaged_files_are_reported() {
    let expect = |change: &dyn Fn(&mut Vec<u8>), message: &str| {
        let mut data = valid();
        change(&mut data);
        let (files, skipped) = read(&data);
        assert!(files.is_empty(), "{message}");
        assert!(skipped.contains(message), "{message}: {skipped}");
        assert!(skipped.contains("'Docs/Read Me'"), "{skipped}");
    };
    expect(&|data| data[FILE + 99] = 0, "outside the archive");
    expect(&|data| data[FILE + 99] = 2, "past the end");
    expect(&|data| data[FILE + 84] ^= 1, "CRC");
    expect(&|data| data[50] ^= 1, "damaged data");
    expect(&|data| put32(data, FILE + 72, 1 << 30), "damaged data");
    expect(&|data| put32(data, FILE + 72, 88), "damaged data");
    expect(&|data| put32(data, FILE + 72, 90), "damaged data");
    expect(&|data| put32(data, FILE + 68, 0xFFFF_FFFF), "past the end");
    expect(&|data| put32(data, FILE + 100, 43), "past the end");
    expect(&|data| put32(data, FILE + 100, 0xFFFF_FFFF), "past the end");
}

#[test]
fn records_that_do_not_fit_are_reported() {
    let mut data = valid();
    data[FILE + 97] = 5;
    let (files, skipped) = read(&data);
    assert_eq!(files[0].0, "Docs/Read Me");
    assert!(skipped.contains("do not fit the folders: 1"), "{skipped}");

    let mut data = valid();
    data[0x7A + 17] = 9;
    let (files, skipped) = read(&data);
    assert_eq!(files.len(), 1);
    assert!(skipped.contains("last 7 records are missing"), "{skipped}");

    // The folder's file is moved to the root.
    let mut data = valid();
    data[FILE + 97] = 0;
    let container = open(&data).unwrap();
    assert_eq!(files_of(&container).0[0].0, "Read Me");
    assert_eq!(container.empty_directories(), ["Docs"]);
}

#[test]
fn names_stay_in_their_folder() {
    for (name, expected) in [
        (&b"../../x"[..], "Docs/.._.._x"),
        (b"a:b\\c\0", "Docs/a_b_c_"),
        (b"..", "Docs/__"),
        (b"", "Docs/_"),
    ] {
        let mut data = valid();
        data[FILE + 122] = name.len() as u8;
        data.truncate(FILE + 124);
        data.extend_from_slice(name);
        assert_eq!(read(&data).0[0].0, expected);
    }
}

// The stored form of a deflate stream of even length.
fn stored_form(mut stream: Vec<u8>) -> Vec<u8> {
    let mut stored = [0; 256];
    for byte in 0..=255 {
        let mut restored = [byte];
        stream::restore(&mut restored, true);
        stored[usize::from(restored[0])] = byte;
    }
    for byte in &mut stream {
        *byte = stored[usize::from(*byte)];
    }
    stream::restore(&mut stream, false);
    stream
}

// A file record without a name, for `size` zeros.
fn aliased_record(stored: usize, size: usize) -> Vec<u8> {
    let mut record = valid()[FILE..FILE + 124].to_vec();
    record[97] = 0;
    record[122] = 1;
    record.push(b'R');
    put32(&mut record, 68, stored);
    put32(&mut record, 72, size);
    put32(&mut record, 84, crc32(&vec![0; size]) as usize);
    record
}

fn aliased(stream: &[u8], records: &[u8]) -> Vec<u8> {
    let table = 44 + stream.len();
    let mut data = [&SVCT[..44], stream, &SVCT[0x7A..0x8E]].concat();
    put32(&mut data, 36, table);
    data[table + 17] = (records.len() / 125) as u8;
    data.extend(records);
    data
}

// Such a block is 13 bytes long and takes as long to read as kilobytes of
// ordinary data.
#[test]
fn blocks_without_output_take_from_the_budget() {
    // No literals: only the end mark, with a code of one bit.
    let mut block = "001".to_string() + "00000" + "00000" + "0111";
    for symbol in [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1] {
        block.push_str(match symbol {
            18 => "100",
            0 | 1 => "010",
            _ => "000",
        });
    }
    block.push_str("01111111" /* 138 zeros */);
    block.push_str("01101011" /* 118 */);
    block.push_str("11" /* the end mark */);
    block.push_str("10" /* no distance */);
    block.push('0');
    let bits = block.repeat(8 * 600);
    let mut stream = vec![0; bits.len() / 8];
    for (at, _) in bits.bytes().enumerate().filter(|(_, bit)| *bit == b'1') {
        stream[at / 8] |= 1 << (at % 8);
    }
    let unpacked = stream::inflate(&stream, 1, 1);
    assert_eq!(unpacked.tables, 8 * 600);

    let stream = stored_form(stream);
    // Different lengths, so that each file is unpacked on its own.
    let records: Vec<u8> = (0..60)
        .flat_map(|less| aliased_record(stream.len() - 2 * less, 1))
        .collect();
    let container = open(&aliased(&stream, &records)).unwrap();
    let (files, skipped) = files_of(&container);
    assert!(files.is_empty());
    assert!(skipped.contains("exceeding the size budget"), "{skipped}");
}

#[test]
fn aliased_files_share_a_budget() {
    const COUNT: usize = 40;
    const RUNS: usize = 4000;
    // A fixed block of zeros: a literal, and matches of 258 at distance 1.
    let mut bits = "110".to_string() + "00110000";
    bits.extend((0..RUNS).map(|_| "1100010100000"));
    bits.push_str("0000000");
    let mut stream = vec![0; (bits.len() / 8 + 1).next_multiple_of(2)];
    for (at, _) in bits.bytes().enumerate().filter(|(_, bit)| *bit == b'1') {
        stream[at / 8] |= 1 << (at % 8);
    }
    let stream = stored_form(stream);
    let size = 1 + RUNS * 258;
    let record = aliased_record(stream.len(), size);
    let data = aliased(&stream, &record.repeat(COUNT));
    let container = open(&data).unwrap();
    let mut given = 0;
    container
        .visit(&mut |entry| {
            given += entry.data.len();
            Ok(true)
        })
        .unwrap();
    let limit = data.len() * 2048;
    assert!(
        (1..=limit).contains(&given),
        "{given}: {:?}",
        container.skipped_entries()
    );
    let skipped = container.skipped_entries().unwrap();
    assert!(skipped.contains("exceeding the size budget"), "{skipped}");
    // Lookups have a budget of their own, and it ends too.
    let found = (0..COUNT).filter(|_| container.read_file("R").is_some());
    assert!((1..COUNT).contains(&found.count()));
}

#[test]
fn damage_anywhere_is_survived() {
    for original in [&SVCT[..], &VISE] {
        for len in 0..original.len() {
            if let Ok(container) = open(&original[..len]) {
                files_of(&container);
            }
        }
        for at in 0..original.len() {
            for value in [0, 1, 0x7F, 0x80, 0xFF] {
                let mut data = original.to_vec();
                data[at] = value;
                if let Ok(container) = open_beside(&data, "a/b", &|_| Some(data.clone())) {
                    files_of(&container);
                    container.read_file("Docs/Read Me");
                }
            }
        }
    }
}
