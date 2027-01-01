use super::*;
use crate::compat::vec;
use crate::formats::common::crc32::crc32;

// The archive of section 11 of the description.
fn small_archive() -> Vec<u8> {
    #[rustfmt::skip]
    const HEADER: [u8; 63] = [
        0x13, 0x5D, 0x65, 0x8C, 0x3A, 0x01, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x96, 0x1B,
        0x8D, 0x81, 0x48, 0x01, 0x00, 0x00, 0x07, 0x00, 0x00, 0x00, 0xFF, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0xFF, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x0B, 0x01, 0x00, 0x00, 0x0B, 0x00, 0x00,
        0x00, 0x01, 0x00, 0x16, 0x01, 0x00, 0x00, 0x32, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    ];
    #[rustfmt::skip]
    const REST: [u8; 73] = [
        0x00, 0x06, 0x88, 0x24, 0x99, 0xB2, 0xC4, 0x85, 0x9D, 0x98, 0x80, 0x7F,
        0x01, 0x00, 0x0B, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x07, 0x00, 0x00, 0x00, 0x0C, 0x00, 0x00, 0x00, 0xFF, 0x00, 0x00, 0x00,
        0x94, 0x1B, 0x8F, 0x8A, 0x20, 0x00, 0x00, 0x00, 0x32, 0x00, 0x00, 0x00, 0x02, 0x00, 0x07,
        0x44, 0x49, 0x53, 0x4B, 0x2E, 0x56, 0x31, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00,
    ];
    let mut data = HEADER.to_vec();
    data.resize(HEADER_SIZE, 0);
    data.extend_from_slice(&REST);
    data
}

// A library of stored files in one directory, all with the data `shared`.
fn library(directory: &[u8], names: &[&[u8]], shared: &[u8]) -> Vec<u8> {
    let mut directories = vec![0, 0];
    directories.extend_from_slice(&(directory.len() as u16 + 11).to_le_bytes());
    directories.extend_from_slice(&(directory.len() as u16).to_le_bytes());
    directories.extend_from_slice(directory);
    directories.extend_from_slice(&[0; 5]);
    let mut files = Vec::new();
    for name in names {
        files.extend_from_slice(&[0; 3]);
        files.extend_from_slice(&(shared.len() as u32).to_le_bytes());
        files.extend_from_slice(&(shared.len() as u32).to_le_bytes());
        files.extend_from_slice(&(HEADER_SIZE as u32).to_le_bytes());
        files.extend_from_slice(&[0; 8]);
        files.extend_from_slice(&(name.len() as u16 + 43).to_le_bytes());
        files.extend_from_slice(&FILE_STORED.to_le_bytes());
        files.extend_from_slice(&[0, 0, name.len() as u8]);
        files.extend_from_slice(name);
        files.extend_from_slice(&[0; 13]);
    }
    let mut data = LIBRARY_MAGIC.to_vec();
    data.extend_from_slice(&[1, 2]);
    data.resize(HEADER_SIZE, 0);
    data[12..14].copy_from_slice(&(names.len() as u16).to_le_bytes());
    data[49] = 1;
    let directory_at = HEADER_SIZE + shared.len();
    for (at, value) in [
        (41, directory_at),
        (45, directories.len()),
        (51, directory_at + directories.len()),
        (55, files.len()),
    ] {
        data[at..at + 4].copy_from_slice(&(value as u32).to_le_bytes());
    }
    [&data, shared, &directories, &files].concat()
}

fn open(data: &[u8]) -> InstallShieldZContainer {
    InstallShieldZContainer::from_bytes_with_siblings(data, "p".into(), 1, "T.Z", &|_| None)
        .unwrap()
}

fn paths(data: &[u8]) -> Vec<String> {
    let mut paths = Vec::new();
    open(data)
        .visit(&mut |entry| {
            paths.push(entry.path.into());
            Ok(true)
        })
        .unwrap();
    paths
}

#[test]
fn the_documented_archive_opens() {
    let data = small_archive();
    assert_eq!(data.len(), 328);
    assert!(is_installshield_z(&data));
    let container = open(&data);
    assert!(container.skipped_entries().is_none());
    assert_eq!(container.info().entry_count, Some(1));
    let file = container.get_file("disk.v1").unwrap();
    assert_eq!((file.len(), crc32(file)), (7, 0x2CB1_0A37));
    container
        .visit(&mut |entry| {
            let metadata = entry.metadata.unwrap();
            assert_eq!(entry.path, "p/DISK.V1");
            assert_eq!(metadata.compression_method.as_deref(), Some("dcl-implode"));
            let time = Timestamp::civil_seconds(1993, 12, 20, 17, 20, 30).unwrap();
            assert_eq!(metadata.modified, Some(Timestamp::local(time)));
            Ok(true)
        })
        .unwrap();
}

#[test]
fn signatures_alone_are_not_enough() {
    assert!(!is_installshield_z(&LIBRARY_MAGIC));
    assert!(!is_installshield_z(&[0x1F, 0x9D, 0x90, 0x61, 0x00]));
    assert!(!is_installshield_z(b""));
    let mut data = small_archive();
    data[4] = 0x3B;
    assert!(!is_installshield_z(&data));
    // Unknown version bytes are fine with tables that fit.
    let mut data = small_archive();
    data[5] = 9;
    assert!(is_installshield_z(&data));
    data.pop();
    assert!(!is_installshield_z(&data));
    // Styles 0 and 3 of TSComp.
    for style in [0, 3] {
        let mut data = TSCOMP_MAGIC.to_vec();
        data.push(style);
        data.resize(64, 0);
        assert!(!is_installshield_z(&data));
    }
}

#[test]
fn a_truncated_library_is_an_error() {
    let data = small_archive();
    let cut = &data[..data.len() - 1];
    assert!(is_installshield_z(cut));
    let open = |data: &[u8], depth| {
        InstallShieldZContainer::from_bytes_with_siblings(data, "p".into(), depth, "T.Z", &|_| None)
    };
    assert!(open(cut, 1).is_err());
    assert!(matches!(open(&data, 0), Err(Error::MaxDepthExceeded)));
}

#[test]
fn encrypted_and_deleted_files_are_left_out() {
    let mut data = small_archive();
    data[9] = 1;
    assert_eq!(
        open(&data).skipped_entries().as_deref(),
        Some("'DISK.V1' is encrypted, which is not supported")
    );
    let mut data = small_archive();
    let flags = 278 + 25;
    data[flags] = FILE_DELETED as u8;
    let container = open(&data);
    assert!(container.skipped_entries().is_none());
    assert_eq!(container.info().entry_count, Some(0));
}

#[test]
fn sizes_must_match() {
    let size = 278 + 3;
    for (value, why) in [
        (6, dcl::TOO_LONG),
        (8, "is shorter than declared"),
        (0xFF, "is shorter than declared"),
    ] {
        let mut data = small_archive();
        data[size] = value;
        let skipped = open(&data).skipped_entries().unwrap();
        assert!(skipped.ends_with(why), "{skipped}");
    }
    let mut data = small_archive();
    data[size + 2] = 1;
    let skipped = open(&data).skipped_entries().unwrap();
    assert!(skipped.contains("impossible"), "{skipped}");
}

#[test]
fn paths_stay_below_the_archive() {
    let names: [&[u8]; 5] = [b"..\\..\\up", b"C:\\abs", b"a\0b", b"\\", b"caf\xE9"];
    assert_eq!(
        paths(&library(b"\\..\\.\\dir\\", &names, b"x")),
        [
            "p/_/dir/_/_/up",
            "p/_/dir/C_/abs",
            "p/_/dir/a_b",
            "p/_/dir",
            "p/_/dir/caf\u{E9}"
        ]
    );
    assert_eq!(paths(&library(b"", &[b""], b"x")), ["p/_"]);
}

#[test]
fn shared_data_counts_towards_the_budget() {
    let shared = vec![7; 1 << 20];
    let names = vec![&b"n"[..]; 1000];
    let data = library(b"", &names, &shared);
    let container = open(&data);
    // 256 times the input, half of it for reading.
    let count = container.info().entry_count.unwrap();
    assert!((120..=140).contains(&count), "{count}");
    assert!(container.skipped_entries().unwrap().contains("budget"));
}

#[test]
fn only_later_volumes_are_deferred() {
    let mut data = small_archive();
    let has = |name: &str| name == "SETUP.2";
    assert_eq!(volume_position("SETUP.3", &data, &has), None);
    data[10] = 1;
    data[31] = 3;
    assert_eq!(volume_position("SETUP.3", &data, &has), Some(3));
    assert_eq!(volume_position("SETUP.4", &data, &has), None);
    assert_eq!(volume_position("SETUP.03", &data, &has), None);
    assert_eq!(volume_position("OTHER.3", &data, &has), None);
    assert_eq!(volume_position("SETUP.3", &data, &|_| false), None);
}

#[test]
fn a_wrong_size_does_not_use_up_the_budget() {
    let wrong = (crate::limits::BUDGET_FLOOR as u32 - 1).to_le_bytes();
    for stored in [true, false] {
        let mut data = library(b"", &[b"bad", b"good"], b"x");
        let record = data.len() - (43 + 3) - (43 + 4);
        data[record + 3..record + 7].copy_from_slice(&wrong);
        if !stored {
            data[record + 25..record + 27].copy_from_slice(&[0, 0]);
        }
        assert_eq!(paths(&data), ["p/good"]);
        let skipped = open(&data).skipped_entries().unwrap();
        let why = if stored { "two sizes" } else { "impossible" };
        assert!(skipped.contains(why), "{skipped}");
    }
}
