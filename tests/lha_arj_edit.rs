//! Whole-file edits in LHA and single-volume ARJ.
#![cfg(all(feature = "edit", any(feature = "amiga", feature = "dos")))]
use std::process::Command;
use unretro::{EntryType, Loader, VisitAction};

fn verify(bytes: Vec<u8>, filename: &str, member: &str, plain: &[u8]) {
    let mut seen = false;
    Loader::from_bytes(bytes.clone(), filename)
        .visit(EntryType::Leaves, |entry| {
            if entry.path.ends_with(&format!("/{member}")) {
                assert_eq!(entry.data, plain);
                seen = true;
            }
            Ok(VisitAction::Continue)
        })
        .unwrap();
    assert!(seen, "{member}");
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join(filename);
    std::fs::write(&file, bytes).unwrap();
    let out = match Command::new("7z")
        .args(["x", "-so"])
        .arg(&file)
        .arg(member)
        .output()
    {
        Ok(out) => out,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
        Err(e) => panic!("{e}"),
    };
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.stdout, plain);
}
#[cfg(feature = "amiga")]
#[test]
fn lha_preserves_untouched_compressed_records_and_adds_to_empty() {
    let original = include_bytes!("../testdata/lha/hdr-l0-dos.lha");
    let mut tx = Loader::from_bytes(original.to_vec(), "old.lzh")
        .edit()
        .unwrap();
    tx.replace("readme.txt", b"replacement").unwrap();
    tx.add("DOCS/NEW.TXT", b"added").unwrap();
    let bytes = tx.commit_bytes().unwrap();
    let payload_end = |b: &[u8]| {
        usize::from(b[0]) + 2 + u32::from_le_bytes(b[7..11].try_into().unwrap()) as usize
    };
    let tail = &original[payload_end(original)..original.len() - 1];
    assert!(bytes[payload_end(&bytes)..].starts_with(tail));
    verify(bytes.clone(), "new.lzh", "README.TXT", b"replacement");
    verify(bytes, "new.lzh", "DOCS/NEW.TXT", b"added");
    let mut tx = Loader::from_bytes(vec![0], "empty.lha").edit().unwrap();
    tx.add("start", &[][..]).unwrap();
    verify(tx.commit_bytes().unwrap(), "new.lha", "start", b"");
}
#[cfg(feature = "amiga")]
#[test]
fn replacing_lz4_keeps_the_larc_storage_method() {
    let original = include_bytes!("../testdata/lha/m-lz4-l0.lha");
    let mut tx = Loader::from_bytes(original.to_vec(), "stored.lha")
        .edit()
        .unwrap();
    tx.replace("EMPTY.BIN", b"no longer empty").unwrap();
    let result = tx.commit_bytes().unwrap();
    assert_eq!(&result[2..7], b"-lz4-");
    verify(result, "stored.lha", "EMPTY.BIN", b"no longer empty");
}

#[cfg(feature = "dos")]
#[test]
fn arj_preserves_header_and_untouched_members_and_adds_to_empty() {
    let original = include_bytes!("../testdata/arj/m1.arj");
    let main_end = 10 + u16::from_le_bytes(original[2..4].try_into().unwrap()) as usize;
    let mut tx = Loader::from_bytes(original.to_vec(), "old.arj")
        .edit()
        .unwrap();
    tx.replace("text.txt", b"text").unwrap();
    tx.add("docs/a.bin", b"added").unwrap();
    let bytes = tx.commit_bytes().unwrap();
    assert_eq!(bytes[..main_end], original[..main_end]);
    verify(bytes.clone(), "new.arj", "text.txt", b"text");
    verify(bytes, "new.arj", "docs/a.bin", b"added");
    let mut untouched = Loader::from_bytes(original.to_vec(), "old.arj")
        .edit()
        .unwrap();
    untouched.add("last", b"ok").unwrap();
    assert!(
        untouched
            .commit_bytes()
            .unwrap()
            .starts_with(&original[..original.len() - 4])
    );
    let mut empty = original[..main_end].to_vec();
    empty.extend_from_slice(&original[original.len() - 4..]);
    let mut tx = Loader::from_bytes(empty, "empty.arj").edit().unwrap();
    tx.add("start", b"").unwrap();
    verify(tx.commit_bytes().unwrap(), "new.arj", "start", b"");
}
#[cfg(all(feature = "amiga", feature = "dos"))]
#[test]
fn nested_mixed_archives_batch_changes() {
    let child = include_bytes!("../testdata/arj/m1.arj");
    let mut outer = Loader::from_bytes(vec![0], "x.lha").edit().unwrap();
    outer.add("inner.arj", child.to_vec()).unwrap();
    let mut tx = Loader::from_bytes(outer.commit_bytes().unwrap(), "x.lha")
        .edit()
        .unwrap();
    let mut nested = tx.container("inner.arj").unwrap();
    nested.replace("text.txt", b"inner").unwrap();
    tx.add("second", b"outer").unwrap();
    verify(tx.commit_bytes().unwrap(), "x.lha", "second", b"outer");
}
#[cfg(feature = "dos")]
#[test]
fn arj_rejects_split_secured_and_chapter_archives() {
    for bytes in [
        &include_bytes!("../testdata/arj/chapter.arj")[..],
        include_bytes!("../testdata/arj/split.arj"),
        include_bytes!("../testdata/arj/garbled.arj"),
    ] {
        assert!(Loader::from_bytes(bytes.to_vec(), "x.arj").edit().is_err());
    }
}

#[cfg(feature = "amiga")]
#[test]
fn lha_extended_dos_file_type_prevents_regular_file_replacement() {
    for (base_attr, extended_attr, editable) in [
        (0x20, 0x20, true),
        (0x10, 0x20, false),
        (0x20, 0x10, false),
        (0x20, 8, false),
    ] {
        let mut archive = vec![0u8; 26];
        archive[2..7].copy_from_slice(b"-lh0-");
        archive[19] = base_attr;
        archive[20] = 2;
        archive[23] = b'M';
        archive[24..26].copy_from_slice(&7u16.to_le_bytes());
        archive.extend(b"\x01item");
        archive.extend(5u16.to_le_bytes());
        archive.extend([0x40, extended_attr, 0, 0, 0]);
        let size = archive.len() as u16;
        archive[..2].copy_from_slice(&size.to_le_bytes());
        archive.push(0);
        let mut tx = Loader::from_bytes(archive, "flags.lha").edit().unwrap();
        assert_eq!(tx.replace("item", b"changed").is_ok(), editable);
    }
}

fn check_blank_disk(bytes: &[u8], filename: &str, sibling_size: usize, blank: (usize, u8)) {
    let mut found = Vec::new();
    Loader::from_bytes(bytes.to_vec(), filename)
        .visit(EntryType::Leaves, |entry| {
            let name = entry.path.rsplit('/').next().unwrap();
            match name {
                "blank.bin" => {
                    assert_eq!(entry.data.len(), blank.0);
                    assert!(entry.data.iter().all(|&b| b == blank.1));
                }
                "other.bin" => {
                    assert_eq!(entry.data.len(), sibling_size);
                    assert!(entry.data.iter().all(|&b| b == 0));
                }
                unexpected => panic!("unexpected entry {unexpected}"),
            }
            found.push(name.to_owned());
            Ok(VisitAction::Continue)
        })
        .unwrap();
    found.sort();
    assert_eq!(found, ["blank.bin", "other.bin"]);
}

fn edit_blank_disk_sibling(original: &[u8], filename: &str) {
    // A one-symbol stream of 256 blocks of 65,535 'A' literals, following an empty file.
    let blank = (256 * 65_535, b'A');
    check_blank_disk(original, filename, 0, blank);
    let replace = |bytes: &[u8], size| {
        let mut tx = Loader::from_bytes(bytes.to_vec(), filename).edit().unwrap();
        tx.replace("other.bin", vec![0; size]).unwrap();
        tx.commit_bytes().unwrap()
    };
    let roomy = replace(original, 32 * 1024);
    check_blank_disk(&roomy, filename, 32 * 1024, blank);
    let second_record = |bytes: &[u8]| {
        if filename.ends_with(".lha") {
            usize::from(bytes[0])
                + 2
                + u32::from_le_bytes(bytes[7..11].try_into().unwrap()) as usize
        } else {
            let main = 10 + usize::from(u16::from_le_bytes(bytes[2..4].try_into().unwrap()));
            main + 10
                + usize::from(u16::from_le_bytes(
                    bytes[main + 2..main + 4].try_into().unwrap(),
                ))
                + u32::from_le_bytes(bytes[main + 16..main + 20].try_into().unwrap()) as usize
        }
    };
    assert_eq!(
        &roomy[second_record(&roomy)..],
        &original[second_record(original)..]
    );
    for source in [original, &roomy] {
        let output = replace(source, 512);
        check_blank_disk(&output, filename, 512, blank);
        let record = second_record(&output);
        if filename.ends_with(".lha") {
            assert_eq!(&output[record + 2..record + 7], b"-lh5-");
        } else {
            assert_eq!(output[record + 9], 1);
        }
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(filename);
        std::fs::write(&file, &output).unwrap();
        let mut cmd = if filename.ends_with(".lha") {
            let mut cmd = Command::new("lha");
            cmd.arg("pq");
            cmd
        } else {
            let mut cmd = Command::new("7zz");
            cmd.args(["x", "-so"]);
            cmd
        };
        match cmd.arg(file).arg("blank.bin").output() {
            Ok(out) => {
                assert!(
                    out.status.success(),
                    "{}",
                    String::from_utf8_lossy(&out.stderr)
                );
                assert_eq!(out.stdout.len(), 256 * 65_535);
                assert!(out.stdout.iter().all(|&b| b == b'A'));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => panic!("{e}"),
        }
    }
    let mut limited = Loader::from_bytes(original.to_vec(), filename)
        .edit_with_limits({
            let mut limits = unretro::EditLimits::default();
            limits.max_retained_bytes = blank.0 as u64;
            limits
        })
        .unwrap();
    limited.replace("other.bin", vec![0; 512]).unwrap();
    assert!(
        matches!(limited.commit_bytes(), Err(unretro::Error::Edit(e)) if e.kind == unretro::EditErrorKind::ResourceLimit)
    );
}

#[cfg(feature = "amiga")]
#[test]
fn lha_counts_both_legacy_initial_window_passes() {
    // The standard space-filled window fails the CRC, and the zero-filled retry succeeds.
    let source = include_bytes!("../testdata/lzh-edit/blank.lha");
    let first = usize::from(source[0]) + 2;
    let end = first + usize::from(source[first]) + 2;
    let mut source = source[..end].to_vec();
    let header = &mut source[first..];
    header[7..11].copy_from_slice(&7u32.to_le_bytes());
    header[11..15].copy_from_slice(&(8u32 << 20).to_le_bytes());
    let crc = header.len() - 2;
    header[crc..].fill(0);
    header[1] = header[2..].iter().fold(0u8, |n, b| n.wrapping_add(*b));
    source.extend_from_slice(&[0x80, 0, 0, 0, 0x1f, 0xd0, 0, 0]);
    let blank = (8 << 20, 0);
    check_blank_disk(&source, "disk.lha", 0, blank);
    let mut tx = Loader::from_bytes(source, "disk.lha").edit().unwrap();
    tx.replace("other.bin", [0u8; 512]).unwrap();
    check_blank_disk(&tx.commit_bytes().unwrap(), "disk.lha", 512, blank);
}

#[cfg(feature = "amiga")]
#[test]
fn lha_sibling_edit_preserves_blank_disk() {
    edit_blank_disk_sibling(include_bytes!("../testdata/lzh-edit/blank.lha"), "disk.lha");
}

#[cfg(feature = "dos")]
#[test]
fn arj_sibling_edit_preserves_blank_disk() {
    edit_blank_disk_sibling(include_bytes!("../testdata/lzh-edit/blank.arj"), "disk.arj");
}

#[test]
#[allow(clippy::single_element_loop)] // One element per enabled format.
fn deleting_a_stored_sibling_preserves_the_compressed_blank_disk() {
    for (source, name) in [
        #[cfg(feature = "amiga")]
        (
            include_bytes!("../testdata/lzh-edit/blank.lha").as_slice(),
            "disk.lha",
        ),
        #[cfg(feature = "dos")]
        (
            include_bytes!("../testdata/lzh-edit/blank.arj").as_slice(),
            "disk.arj",
        ),
    ] {
        let mut tx = Loader::from_bytes(source.to_vec(), name).edit().unwrap();
        tx.delete("other.bin").unwrap();
        tx.add("new", b"added").unwrap();
        let bytes = tx.commit_bytes().unwrap();
        let mut paths = Vec::new();
        let report = Loader::from_bytes(bytes, name)
            .visit_with_report(EntryType::Leaves, |entry| {
                paths.push(entry.path.rsplit('/').next().unwrap().to_lowercase());
                Ok(VisitAction::Continue)
            })
            .unwrap();
        assert!(report.diagnostics.is_empty());
        assert_eq!(paths, ["blank.bin", "new"]);
    }
}
