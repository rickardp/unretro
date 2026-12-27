//! Creation times and Finder flags of the Macintosh formats, and the empty
//! folders of ZIP and TAR archives.
#![cfg(all(feature = "macintosh", feature = "common"))]

use std::io::Read;

use unretro::{EntryType, Loader, Metadata, Timestamp, VisitAction};

fn fixture(name: &str) -> Vec<u8> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("testdata")
        .join(name);
    let bytes = std::fs::read(path).unwrap();
    if !name.ends_with(".gz") {
        return bytes;
    }
    let mut out = Vec::new();
    flate2::read::GzDecoder::new(&bytes[..])
        .read_to_end(&mut out)
        .unwrap();
    out
}

fn metadata(bytes: Vec<u8>, name: &str, entry: &str) -> Metadata {
    let mut found = None;
    let wanted = format!("{name}/{entry}");
    Loader::from_bytes(bytes, name)
        .visit(EntryType::All, |e| {
            if e.path == wanted {
                found = e.metadata.cloned();
            }
            Ok(VisitAction::Continue)
        })
        .unwrap();
    found.unwrap_or_else(|| panic!("{wanted} is missing"))
}

// Seconds from 1904 to 1970.
const MAC_EPOCH: i64 = 2_082_844_800;

#[test]
fn volumes_give_creation_times_and_finder_flags() {
    // The date fields are at these distances from the file type.
    let classic = |created| (created, 40isize, 44isize, true);
    for (name, codes, file, (created, created_at, modified_at, local)) in [
        (
            "mac-edit/classic.img.gz",
            b"????????",
            "Readme",
            classic(3_000_000_000u32),
        ),
        (
            "mac-edit/mfs.img.gz",
            b"????????",
            "Readme",
            classic(2_500_000_000),
        ),
        (
            "hfsplus/plain.img.gz",
            b"TEXTttxt",
            "Read Me.txt",
            (3_700_000_001, -36, -32, false),
        ),
    ] {
        let mut image = fixture(name);
        let at = image.windows(8).position(|w| w == codes).unwrap();
        let mut put = |distance: isize, bytes: &[u8]| {
            let at = at.checked_add_signed(distance).unwrap();
            image[at..at + bytes.len()].copy_from_slice(bytes);
        };
        put(8, &0x4180u16.to_be_bytes());
        put(created_at, &created.to_be_bytes());
        put(modified_at, &(created + 60).to_be_bytes());

        let found = metadata(image, "disk.img", file);
        assert_eq!(found.finder_flags, Some(0x4180), "{name}");
        let seconds = i64::from(created) - MAC_EPOCH;
        let time = |seconds| Some(Timestamp { seconds, local });
        assert_eq!(found.created, time(seconds), "{name}");
        assert_eq!(found.modified, time(seconds + 60), "{name}");
    }
}

#[test]
fn archives_give_the_creation_times_and_finder_flags_that_lsar_reports() {
    // `TZ=UTC lsar -j` prints the stored wall-clock time.
    let at = |year, month, day, hour, minute, second| {
        Timestamp::civil_seconds(year, month, day, hour, minute, second).map(Timestamp::local)
    };
    let compact = metadata(
        fixture("compactpro/test-image.cpt"),
        "test.cpt",
        "Test Image.img",
    );
    assert_eq!(compact.finder_flags, Some(256));
    assert_eq!(compact.created, at(2026, 1, 6, 10, 1, 11));
    assert_eq!(compact.modified, at(2026, 1, 6, 10, 2, 41));

    let stuffit = metadata(
        fixture("stuffit/classic-m1-both-forks.sit"),
        "test.sit",
        "both forks",
    );
    assert_eq!(stuffit.finder_flags, None);
    assert_eq!(stuffit.created, at(2000, 8, 16, 8, 23, 28));
    assert_eq!(stuffit.modified, at(2000, 8, 16, 9, 23, 28));
}

fn zip(members: &[(&str, &[u8])]) -> Vec<u8> {
    use std::io::Write;
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    for (name, data) in members {
        if name.ends_with('/') {
            writer.add_directory(*name, options).unwrap();
        } else {
            writer.start_file(*name, options).unwrap();
            writer.write_all(data).unwrap();
        }
    }
    writer.finish().unwrap().into_inner()
}

#[test]
fn a_sidecar_gives_its_file_flags_and_times() {
    // AppleDouble with Finder Info (9) and File Dates Info (8).
    let mut sidecar = 0x0005_1607u32.to_be_bytes().to_vec();
    sidecar.extend(0x0002_0000u32.to_be_bytes());
    sidecar.extend([0; 16]);
    sidecar.extend(2u16.to_be_bytes());
    for (id, offset, length) in [(9u32, 50u32, 32u32), (8, 82, 16)] {
        sidecar.extend(id.to_be_bytes());
        sidecar.extend(offset.to_be_bytes());
        sidecar.extend(length.to_be_bytes());
    }
    let mut finder = b"TEXTttxt\x40\x00".to_vec();
    finder.resize(32, 0);
    sidecar.extend(finder);
    for time in [100i32, 200, i32::MIN, i32::MIN] {
        sidecar.extend(time.to_be_bytes());
    }

    let archive = zip(&[("note", b"text"), ("._note", &sidecar)]);
    let found = metadata(archive, "a.zip", "note");
    assert_eq!(found.type_code, Some(*b"TEXT"));
    assert_eq!(found.finder_flags, Some(0x4000));
    assert_eq!(found.created, Some(Timestamp::utc(946_684_900)));
    // The archive's own time stays.
    assert_ne!(found.modified, Some(Timestamp::utc(946_685_000)));
    assert!(found.modified.is_some());
}

#[test]
fn the_report_names_empty_folders_of_nested_archives() {
    let inner = zip(&[("kept/file", b"x"), ("kept/", b""), ("hollow/", b"")]);
    let mut tar = tar::Builder::new(Vec::new());
    for name in ["outer/", "outer/deep/", "used/"] {
        let mut header = tar::Header::new_ustar();
        header.set_entry_type(tar::EntryType::Directory);
        header.set_size(0);
        header.set_mode(0o755);
        tar.append_data(&mut header, name, &b""[..]).unwrap();
    }
    let mut header = tar::Header::new_ustar();
    header.set_size(inner.len() as u64);
    header.set_mode(0o644);
    tar.append_data(&mut header, "used/in.zip", &inner[..])
        .unwrap();
    let bytes = tar.into_inner().unwrap();

    let mut paths = Vec::new();
    let report = Loader::from_bytes(bytes, "a.tar")
        .visit_with_report(EntryType::Leaves, |entry| {
            paths.push(entry.path.to_string());
            Ok(VisitAction::Continue)
        })
        .unwrap();
    assert_eq!(paths, ["a.tar/used/in.zip/kept/file"]);
    let mut empty = report.empty_directories;
    empty.sort();
    assert_eq!(empty, ["a.tar/outer/deep", "a.tar/used/in.zip/hollow"]);
}

fn tar(members: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    for (name, data) in members {
        // The tar crate rejects some of the names used here.
        let mut header = tar::Header::new_ustar();
        header.as_mut_bytes()[..name.len()].copy_from_slice(name.as_bytes());
        header.set_entry_type(if name.ends_with('/') {
            tar::EntryType::Directory
        } else {
            tar::EntryType::Regular
        });
        header.set_size(data.len() as u64);
        header.set_mode(0o755);
        header.set_cksum();
        out.extend_from_slice(header.as_bytes());
        out.extend_from_slice(data);
        out.resize(out.len().next_multiple_of(512), 0);
    }
    out.resize(out.len() + 1024, 0);
    out
}

#[test]
fn folders_are_compared_by_their_public_paths() {
    for (names, expected) in [
        (&["a:b/", "a_b/file"][..], &[][..]),
        (&["./docs/", "docs/readme"], &[]),
        (&["docs/", "./docs/readme"], &[]),
        (&["docs//", "docs/x"], &[]),
        (&["../", "_/x"], &[]),
        (&["./", "/", "x"], &[]),
        (&["a:b/", "a_b/"], &["a_b"]),
        (&["docs/", "./docs/", "docs//"], &["./docs"]),
        (&["foo/", "foobar/x"], &["foo"]),
        (&["a/", "a/b/"], &["a/b"]),
        (&["a/", "a-b/x", "a/b/c/d"], &[]),
    ] {
        let members: Vec<(&str, &[u8])> = names
            .iter()
            .map(|name| (*name, if name.ends_with('/') { &b""[..] } else { b"x" }))
            .collect();
        for (bytes, root) in [(zip(&members), "a.zip"), (tar(&members), "a.tar")] {
            let report = Loader::from_bytes(bytes, root)
                .visit_with_report(EntryType::Leaves, |_| Ok(VisitAction::Continue))
                .unwrap();
            assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
            let expected: Vec<String> = expected.iter().map(|p| format!("{root}/{p}")).collect();
            assert_eq!(report.empty_directories, expected, "{root} {names:?}");
        }
    }
}

#[test]
fn a_filter_lists_only_empty_folders_at_or_below_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.zip");
    let members = [("top/mid/low/", &b""[..]), ("top/other/", b""), ("f", b"x")];
    std::fs::write(&path, zip(&members)).unwrap();
    let root = path.display().to_string();
    for (filter, expected) in [
        ("top/mid/low", &["top/mid/low"][..]),
        ("top", &["top/mid/low", "top/other"]),
        ("top/mid/low/file", &[]),
        ("top/oth", &[]),
        ("f", &[]),
    ] {
        let report = Loader::from_virtual_path(format!("{root}/{filter}"))
            .visit_with_report(EntryType::Leaves, |_| Ok(VisitAction::Continue))
            .unwrap();
        let expected: Vec<String> = expected.iter().map(|p| format!("{root}/{p}")).collect();
        assert_eq!(report.empty_directories, expected, "{filter}");
    }
}
