//! Transactional disk-image edits on FAT and AmigaDOS.
#![cfg(all(feature = "edit", feature = "amiga", feature = "dos"))]
use std::{
    io::{Cursor, Read},
    process::Command,
};
use unretro::Loader;

fn checked(program: &str, args: &[&str]) -> Option<Vec<u8>> {
    match Command::new(program).args(args).output() {
        Ok(o) => {
            assert!(
                o.status.success(),
                "{program}: {} {}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            );
            Some(o.stdout)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => panic!("{program}: {e}"),
    }
}

#[test]
fn exact_size_adf_replacement_keeps_bitmap_and_passes_amitools_fsck() {
    for gzip in [
        include_bytes!("../testdata/adf/notes-ofs.adf.gz").as_slice(),
        include_bytes!("../testdata/adf/notes-ffs.adf.gz").as_slice(),
    ] {
        let mut image = Vec::new();
        flate2::read::GzDecoder::new(gzip)
            .read_to_end(&mut image)
            .unwrap();
        let mut edit = Loader::from_bytes(image.clone(), "notes.adf")
            .edit()
            .unwrap();
        let replacement = vec![0x6a; 4096];
        edit.replace("notes/leaf", &replacement[..]).unwrap();
        let rebuilt = edit.commit_bytes().unwrap();
        Loader::from_bytes(rebuilt.clone(), "notes.adf")
            .edit()
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("edited.adf");
        std::fs::write(&path, &rebuilt).unwrap();
        let file = dir.path().join("leaf");
        if checked(
            "xdftool",
            &[
                path.to_str().unwrap(),
                "read",
                "notes/leaf",
                file.to_str().unwrap(),
            ],
        )
        .is_some()
        {
            assert_eq!(std::fs::read(file).unwrap(), replacement);
            let report = checked("xdftool", &[path.to_str().unwrap(), "fsck"]).unwrap();
            assert!(String::from_utf8_lossy(&report).contains("clean"));
        }
        let root = 880usize * 512;
        let bitmap =
            u32::from_be_bytes(image[root + 316..root + 320].try_into().unwrap()) as usize * 512;
        assert_eq!(&image[bitmap..bitmap + 512], &rebuilt[bitmap..bitmap + 512]);
        image[bitmap] ^= 1;
        assert!(Loader::from_bytes(image, "corrupt.adf").edit().is_err());
    }
}

const LONG_DIR: &str = "A directory name that is longer than thirty characters";
const LONG_FILE: &str =
    "A file name that is longer than thirty characters and leaves no room for its comment.txt";

fn long_name_volumes() -> [Vec<u8>; 2] {
    [
        include_bytes!("../testdata/adf/long-ofs.adf.gz").as_slice(),
        include_bytes!("../testdata/adf/long-ffs.adf.gz").as_slice(),
    ]
    .map(|gzip| {
        let mut image = Vec::new();
        flate2::read::GzDecoder::new(gzip)
            .read_to_end(&mut image)
            .unwrap();
        image
    })
}

fn long_at(image: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(image[at..at + 4].try_into().unwrap())
}

/// Stores a long in an ADF header block and corrects the block's checksum.
fn put_long(image: &mut [u8], block: usize, offset: usize, value: u32) {
    let block = &mut image[block * 512..][..512];
    block[offset..offset + 4].copy_from_slice(&value.to_be_bytes());
    block[20..24].fill(0);
    let sum = block.chunks_exact(4).fold(0u32, |sum, long| {
        sum.wrapping_sub(u32::from_be_bytes(long.try_into().unwrap()))
    });
    block[20..24].copy_from_slice(&sum.to_be_bytes());
}

#[test]
fn long_name_adf_replacement_changes_only_file_data() {
    let long = format!("{LONG_DIR}/{LONG_FILE}");
    let short = format!("{LONG_DIR}/short");
    for image in long_name_volumes() {
        let read = |image: &[u8]| {
            let mut entries = Vec::new();
            let report = Loader::from_bytes(image.to_vec(), "long.adf")
                .visit_with_report(unretro::EntryType::Leaves, |entry| {
                    entries.push((
                        entry.path.to_string(),
                        entry.data.to_vec(),
                        entry.metadata.and_then(|m| m.modified),
                    ));
                    Ok(unretro::VisitAction::Continue)
                })
                .unwrap();
            assert!(report.diagnostics.is_empty());
            entries.sort_by(|a, b| a.0.cmp(&b.0));
            entries
        };
        let before = read(&image);
        assert_eq!(before.len(), 2);
        assert_eq!(before[0].0, format!("long.adf/{long}"));
        assert_eq!(before[0].1, [0; 4096]);
        // Set with `xdftool ... time "24.12.2026 18:30:15"`.
        assert_eq!(before[0].2, Some(unretro::Timestamp::local(1_798_137_015)));
        assert_eq!(before[1].0, format!("long.adf/{short}"));
        assert_eq!(before[1].1, b"hello world\n");

        let mut edit = Loader::from_bytes(image.clone(), "long.adf")
            .edit()
            .unwrap();
        let contents: Vec<u8> = (0..4096u32).map(|i| (i % 251) as u8).collect();
        edit.replace(&long, &contents[..]).unwrap();
        edit.replace(&short, b"HELLO WORLD\n").unwrap();
        let rebuilt = edit.commit_bytes().unwrap();
        let after = read(&rebuilt);
        assert_eq!(after[0].1, contents);
        assert_eq!(after[1].1, b"HELLO WORLD\n");
        assert_eq!((&after[0].0, after[0].2), (&before[0].0, before[0].2));

        // The data blocks of both files change, and nothing else does.
        let bitmap = long_at(&image, 880 * 512 + 316) as usize;
        let changed: Vec<usize> = (0..image.len() / 512)
            .filter(|b| image[b * 512..][..512] != rebuilt[b * 512..][..512])
            .collect();
        assert_eq!(changed.len(), if image[3] == 6 { 10 } else { 9 });
        assert!(
            changed
                .iter()
                .all(|&b| { b > 1 && b != bitmap && !matches!(long_at(&image, b * 512), 2 | 64) })
        );

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("edited.adf");
        std::fs::write(&path, &rebuilt).unwrap();
        for (name, expected) in [(&long, &contents[..]), (&short, b"HELLO WORLD\n")] {
            let file = dir.path().join("out");
            if checked(
                "xdftool",
                &[path.to_str().unwrap(), "read", name, file.to_str().unwrap()],
            )
            .is_some()
            {
                assert_eq!(std::fs::read(file).unwrap(), expected);
                let report = checked("xdftool", &[path.to_str().unwrap(), "fsck"]).unwrap();
                assert!(String::from_utf8_lossy(&report).contains("clean"));
            }
        }
    }
}

#[test]
fn long_name_adf_is_editable_inside_a_gzip_file() {
    let gzip = include_bytes!("../testdata/adf/long-ffs.adf.gz").to_vec();
    let mut edit = Loader::from_bytes(gzip, "long.adf.gz").edit().unwrap();
    let mut inner = edit.container("long.adf").unwrap();
    inner
        .replace(&format!("{LONG_DIR}/short"), b"HELLO WORLD\n")
        .unwrap();
    let rebuilt = edit.commit_bytes().unwrap();

    let mut expected = long_name_volumes()[1].clone();
    let at = expected
        .windows(12)
        .position(|window| window == b"hello world\n")
        .unwrap();
    expected[at..at + 12].copy_from_slice(b"HELLO WORLD\n");
    let mut image = Vec::new();
    flate2::read::GzDecoder::new(&rebuilt[..])
        .read_to_end(&mut image)
        .unwrap();
    assert!(image == expected);
}

#[test]
fn long_name_adf_with_accented_names_is_edited_with_its_comment_blocks() {
    for mut image in long_name_volumes() {
        // The new name has the hash slot of "short".
        let entry = (2..image.len() / 512)
            .find(|b| image[b * 512 + 328..][..6] == *b"\x05short")
            .unwrap();
        put_long(&mut image, entry, 328, u32::from_be_bytes(*b"\x05\xe9vc"));
        let mut edit = Loader::from_bytes(image.clone(), "long.adf")
            .edit()
            .unwrap();
        let accented = format!("{LONG_DIR}/\u{e9}vcrt");
        assert_eq!(edit.read(&accented).unwrap(), b"hello world\n");
        let used = |image: &[u8]| long_at(image, 880 * 512 + 468);
        edit.replace(&accented, vec![0x55; 5000]).unwrap();
        // Its header, comment and data blocks go.
        edit.delete(&format!("{LONG_DIR}/{LONG_FILE}")).unwrap();
        let rebuilt = edit.commit_bytes().unwrap();
        let ofs = image[3] == 6;
        let (freed, added) = if ofs { (2 + 9, 10) } else { (2 + 8, 9) };
        assert_eq!(used(&rebuilt), used(&image) - freed + added);
        let mut found = Vec::new();
        Loader::from_bytes(rebuilt.clone(), "long.adf")
            .visit(unretro::EntryType::Leaves, |e| {
                found.push((e.path.to_string(), e.data.len()));
                Ok(unretro::VisitAction::Continue)
            })
            .unwrap();
        assert_eq!(found, [(format!("long.adf/{accented}"), 5000)]);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("edited.adf");
        std::fs::write(&path, &rebuilt).unwrap();
        if let Some(report) = checked("xdftool", &[path.to_str().unwrap(), "fsck"]) {
            assert!(String::from_utf8_lossy(&report).contains("clean"));
        }
    }
}

#[test]
fn inconsistent_long_name_adf_volumes_are_not_editable() {
    for image in long_name_volumes() {
        let find = |kind: u32| {
            (2..image.len() / 512)
                .find(|b| long_at(&image, b * 512) == kind && *b != 880)
                .unwrap()
        };
        let comment = find(64);
        let entry = long_at(&image, comment * 512 + 8) as usize;
        assert_eq!(long_at(&image, entry * 512 + 440) as usize, comment);
        let editable = |block: usize, offset: usize, value: u32| {
            let mut changed = image.clone();
            put_long(&mut changed, block, offset, value);
            Loader::from_bytes(changed, "long.adf").edit().is_ok()
        };
        assert!(editable(880, 0, 2));
        // The long that holds the cache pointer of other types means nothing.
        assert!(editable(880, 504, 881));
        // Signature in the root block, then each way to break the comment.
        assert!(!editable(880, 496, 0x444f_5303));
        assert!(!editable(comment, 0, 2));
        assert!(!editable(comment, 4, 2));
        assert!(!editable(comment, 8, 880));
        assert!(!editable(comment, 24, 80 << 24));
        assert!(!editable(entry, 440, 0));
        assert!(!editable(entry, 440, 881));
        assert!(!editable(entry, 440, u32::MAX));
        // Name lengths outside the field, and a hard link.
        assert!(!editable(entry, 328, 111 << 24));
        assert!(!editable(entry, 328, 0));
        assert!(!editable(entry, 508, -4i32 as u32));
    }
}

#[test]
fn fat_add_and_grow_pass_independent_readback_and_fsck() {
    // Created with mformat, mmd and mcopy; the input directory contains a short-name alias.
    for gzip in [
        include_bytes!("../testdata/fat/notes-12.img.gz").as_slice(),
        include_bytes!("../testdata/fat/notes-16.img.gz").as_slice(),
        include_bytes!("../testdata/fat/notes-32.img.gz").as_slice(),
    ] {
        let mut image = Vec::new();
        flate2::read::GzDecoder::new(gzip)
            .read_to_end(&mut image)
            .unwrap();
        let mut edit = Loader::from_bytes(image.clone(), "files.img")
            .edit()
            .unwrap();
        let new = vec![0xb3; 7000];
        edit.replace("notes/existing-long-name.txt", &new[..])
            .unwrap();
        assert!(edit.replace("notes/EXISTI~1.TXT", []).is_err());
        edit.add("notes/new-file.txt", b"added").unwrap();
        let result = edit.commit_bytes().unwrap();
        Loader::from_bytes(result.clone(), "files.img")
            .edit()
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("edited.img");
        std::fs::write(&path, &result).unwrap();
        let fs = fatfs::FileSystem::new(Cursor::new(result), fatfs::FsOptions::new()).unwrap();
        for (name, expected) in [
            ("notes/existing-long-name.txt", new.as_slice()),
            ("notes/keep.txt", b"keep"),
            ("notes/new-file.txt", b"added"),
        ] {
            let mut raw = Vec::new();
            fs.root_dir()
                .open_file(name)
                .unwrap()
                .read_to_end(&mut raw)
                .unwrap();
            assert_eq!(raw, expected);
            if let Some(raw) = checked(
                "mtype",
                &["-i", path.to_str().unwrap(), &format!("::{name}")],
            ) {
                assert_eq!(raw, expected);
            }
            if let Some(raw) = checked("7z", &["e", "-tFAT", "-so", path.to_str().unwrap(), name]) {
                assert_eq!(raw, expected);
            }
        }
        checked("fsck_msdos", &["-n", path.to_str().unwrap()]);
        let sec = u16::from_le_bytes(image[11..13].try_into().unwrap()) as usize;
        let offset = u16::from_le_bytes(image[14..16].try_into().unwrap()) as usize * sec;
        image[offset] ^= 1;
        assert!(Loader::from_bytes(image, "corrupt.img").edit().is_err());
    }
}

#[test]
fn fat_rejects_crosslinked_files_and_reports_volume_full() {
    let mut image = Vec::new();
    flate2::read::GzDecoder::new(include_bytes!("../testdata/fat/notes-12.img.gz").as_slice())
        .read_to_end(&mut image)
        .unwrap();
    let mut edit = Loader::from_bytes(image.clone(), "full.img")
        .edit()
        .unwrap();
    edit.add("notes/oversize.bin", vec![0; image.len()])
        .unwrap();
    assert!(edit.commit_bytes().is_err());
    let at = |name: &[u8]| image.windows(name.len()).position(|w| w == name).unwrap();
    let from = at(b"KEEP    TXT") + 26;
    let to = at(b"EXISTI~1TXT") + 26;
    image.copy_within(from..from + 2, to);
    assert!(Loader::from_bytes(image, "crosslinked.img").edit().is_err());
}

#[cfg(feature = "dos")]
#[test]
fn deleting_a_fat_long_name_updates_its_directory_and_clusters() {
    let mut image = Vec::new();
    flate2::read::GzDecoder::new(&include_bytes!("../testdata/fat/notes-12.img.gz")[..])
        .read_to_end(&mut image)
        .unwrap();
    let mut tx = Loader::from_bytes(image, "volume.img").edit().unwrap();
    tx.delete("notes/existing-long-name.txt").unwrap();
    tx.add("notes/new.txt", b"added").unwrap();
    let output = tx.commit_bytes().unwrap();
    let fs = fatfs::FileSystem::new(std::io::Cursor::new(output), fatfs::FsOptions::new()).unwrap();
    assert!(
        fs.root_dir()
            .open_file("notes/existing-long-name.txt")
            .is_err()
    );
    assert!(fs.root_dir().open_file("notes/new.txt").is_ok());
    assert!(fs.root_dir().open_file("notes/keep.txt").is_ok());
}

#[test]
fn full_fat_volume_can_reallocate_between_replacements_in_either_order() {
    let mut source = Vec::new();
    flate2::read::GzDecoder::new(&include_bytes!("../testdata/fat/notes-12.img.gz")[..])
        .read_to_end(&mut source)
        .unwrap();
    let stats = fatfs::FileSystem::new(Cursor::new(source.clone()), fatfs::FsOptions::new())
        .unwrap()
        .stats()
        .unwrap();
    let cluster = stats.cluster_size() as usize;
    let large = vec![b'x'; cluster * (stats.free_clusters() as usize - 1)];
    for (first, second) in [("a", "b"), ("b", "a")] {
        let mut tx = Loader::from_bytes(source.clone(), "disk.img")
            .edit()
            .unwrap();
        tx.add(first, if first == "a" { &[1][..] } else { &large })
            .unwrap();
        tx.add(second, if second == "a" { &[1][..] } else { &large })
            .unwrap();
        let full = tx.commit_bytes().unwrap();
        let mut tx = Loader::from_bytes(full.clone(), "disk.img").edit().unwrap();
        tx.replace("a", &large[..]).unwrap();
        tx.replace("b", [2]).unwrap();
        let result = tx.commit_bytes().unwrap();
        let fs = fatfs::FileSystem::new(Cursor::new(result), fatfs::FsOptions::new()).unwrap();
        for (name, expected) in [("a", large.as_slice()), ("b", &[2][..])] {
            let mut data = Vec::new();
            fs.root_dir()
                .open_file(name)
                .unwrap()
                .read_to_end(&mut data)
                .unwrap();
            assert_eq!(data, expected);
        }
        let mut too_big = Loader::from_bytes(full, "disk.img").edit().unwrap();
        too_big.replace("a", &large[..]).unwrap();
        assert!(too_big.commit_bytes().is_err());
    }
}

fn notes_12() -> Vec<u8> {
    let mut image = Vec::new();
    flate2::read::GzDecoder::new(&include_bytes!("../testdata/fat/notes-12.img.gz")[..])
        .read_to_end(&mut image)
        .unwrap();
    image
}

fn fat_names(image: &[u8], dir: &str) -> Vec<String> {
    let fs = fatfs::FileSystem::new(Cursor::new(image.to_vec()), fatfs::FsOptions::new()).unwrap();
    let root = fs.root_dir();
    let dir = if dir.is_empty() {
        root
    } else {
        root.open_dir(dir).unwrap()
    };
    dir.iter()
        .map(|e| e.unwrap().file_name())
        .filter(|n| n != "." && n != "..")
        .collect()
}

fn assert_clean_fat(image: &[u8]) {
    Loader::from_bytes(image.to_vec(), "clean.img")
        .edit()
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("clean.img");
    std::fs::write(&path, image).unwrap();
    checked("fsck_msdos", &["-n", path.to_str().unwrap()]);
}

#[test]
fn fat_additions_do_not_revive_slots_after_the_end_marker() {
    // Root: the marker is slot 1, followed by entries that alias cluster 3.
    let mut image = notes_12();
    let root = 19 * 512;
    assert_eq!(image[root + 32], 0);
    for i in 2..6 {
        let slot = &mut image[root + i * 32..][..32];
        slot[..11].copy_from_slice(format!("STALE{i}  BIN").as_bytes());
        slot[11] = 0x20;
        slot[26] = 3;
        slot[28] = 100;
    }
    let mut tx = Loader::from_bytes(image.clone(), "a.img").edit().unwrap();
    tx.add("NEW.TXT", b"new").unwrap();
    let output = tx.commit_bytes().unwrap();
    assert_eq!(fat_names(&output, ""), ["notes", "NEW.TXT"]);
    assert_clean_fat(&output);
    // Directories without additions keep their bytes.
    let mut tx = Loader::from_bytes(image.clone(), "a.img").edit().unwrap();
    tx.add("notes/new.txt", b"new").unwrap();
    let output = tx.commit_bytes().unwrap();
    assert_eq!(output[root + 32..root + 512], image[root + 32..root + 512]);

    // Subdirectory: stale slots continue in later clusters of its chain.
    let mut tx = Loader::from_bytes(notes_12(), "a.img").edit().unwrap();
    for i in 0..40 {
        tx.add(&format!("notes/OLD{i}.TXT"), []).unwrap();
    }
    let mut image = tx.commit_bytes().unwrap();
    let mut marker = image.windows(11).position(|w| w == b"OLD0    TXT").unwrap();
    if image[marker - 32 + 11] == 0xf {
        marker -= 32; // Its long name slot.
    }
    image[marker] = 0;
    let before = fat_names(&image, "notes");
    assert_eq!(before.len(), 2);
    let mut tx = Loader::from_bytes(image, "a.img").edit().unwrap();
    for i in 0..18 {
        tx.add(&format!("notes/NEW{i}.TXT"), b"x").unwrap();
    }
    let output = tx.commit_bytes().unwrap();
    let mut expected = before;
    expected.extend((0..18).map(|i| format!("NEW{i}.TXT")));
    assert_eq!(fat_names(&output, "notes"), expected);
    assert_clean_fat(&output);
}

#[test]
fn fat_replacements_keep_dates_and_additions_get_a_fixed_date() {
    let image = notes_12();
    let slot = |b: &[u8], name: &[u8; 11]| b.windows(11).position(|w| w == name).unwrap();
    let edit = || {
        let mut tx = Loader::from_bytes(image.clone(), "a.img").edit().unwrap();
        tx.replace("notes/keep.txt", vec![7; 3000]).unwrap();
        tx.replace("notes/existing-long-name.txt", []).unwrap();
        tx.add("notes/NEW.TXT", b"new").unwrap();
        tx.commit_bytes().unwrap()
    };
    let output = edit();
    assert_eq!(output, edit());
    for name in [b"KEEP    TXT", b"EXISTI~1TXT"] {
        let at = slot(&image, name);
        assert_eq!(at, slot(&output, name));
        assert_ne!(image[at + 22..at + 26], [0; 4]);
        assert_eq!(output[at + 11..at + 26], image[at + 11..at + 26]);
    }
    let new = &output[slot(&output, b"NEW     TXT")..][..32];
    assert_eq!(new[13..20], [0, 0, 0, 0x21, 0, 0x21, 0]);
    assert_eq!(new[22..26], [0, 0, 0x21, 0]);
    assert_clean_fat(&output);
}
