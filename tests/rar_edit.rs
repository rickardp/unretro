//! Stored RAR4/RAR5 records verified using independent archive tools.
#![cfg(all(feature = "edit", feature = "dos"))]

use std::process::Command;
use unretro::{EntryType, Loader, VisitAction};

fn hex(s: &str) -> Vec<u8> {
    s.split_ascii_whitespace()
        .map(|v| u8::from_str_radix(v, 16).unwrap())
        .collect()
}

fn four() -> Vec<u8> {
    // Classic header, one stored member with extended times, end header (RAR4 specification G1).
    let mut bytes = hex("52 61 72 21 1A 07 00 CF 90 73 00 00 0D 00 00 00 00 00 00 00
 34 40 74 20 90 32 00 18 00 00 00 18 00 00 00 03 00 88 59 0B A3 20 43 2A
 14 30 05 00 A4 81 00 00 61 2E 74 78 74 C0 CF 0F 41 6D 5D EF 2E 42 A3 20 43 2A");
    bytes.extend_from_slice(b"hello hello hello hello\n");
    bytes.extend(hex("C4 3D 7B 00 40 07 00"));
    bytes
}
fn five() -> Vec<u8> {
    // Independently documented RAR5 C1 test vector.
    hex(
        "52 61 72 21 1a 07 01 00 c5 1a 33 32 03 01 00 00 15 0a 5e 31 14 02 02 0e
 04 0e a4 83 02 18 a7 55 7b 00 01 05 61 2e 74 78 74 48 65 6c 6c 6f 2c 20
 77 6f 72 6c 64 21 0a 19 b2 3a 35 03 05 00 00",
    )
}
#[test]
fn stored_members_round_trip_through_7zip_and_unar() {
    for original in [four(), five()] {
        let mut tx = Loader::from_bytes(original.clone(), "files.rar")
            .edit()
            .unwrap();
        tx.add("dir/zero", []).unwrap();
        let appended = tx.commit_bytes().unwrap();
        let end_len = if original[6] == 0 { 7 } else { 8 };
        assert!(appended.starts_with(&original[..original.len() - end_len]));
        let mut tx = Loader::from_bytes(appended, "files.rar").edit().unwrap();
        tx.replace("a.txt", vec![43; 17000]).unwrap();
        tx.add("dir/other", b"additional").unwrap();
        let bytes = tx.commit_bytes().unwrap();
        let mut n = 0;
        Loader::from_bytes(bytes.clone(), "files.rar")
            .visit(EntryType::Leaves, |e| {
                n += 1;
                if e.path.ends_with("/a.txt") {
                    assert_eq!(e.data, vec![43; 17000]);
                }
                Ok(VisitAction::Handled)
            })
            .unwrap();
        assert_eq!(n, 3);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("files.rar");
        std::fs::write(&path, bytes).unwrap();
        for tool in ["7zz", "unar"] {
            let mut cmd = Command::new(tool);
            if tool == "7zz" {
                cmd.args(["x", "-so"]).arg(&path).arg("dir/other");
            } else {
                cmd.args(["-q", "-D", "-o"]).arg(dir.path()).arg(&path);
            }
            let out = match cmd.output() {
                Ok(o) => o,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => panic!("{e}"),
            };
            assert!(
                out.status.success(),
                "{tool}: {} {}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            if tool == "7zz" {
                assert_eq!(out.stdout, b"additional");
            } else {
                assert_eq!(
                    std::fs::read(dir.path().join("a.txt")).unwrap(),
                    vec![43; 17000]
                );
            }
        }
    }
}

#[test]
fn edited_nested_stored_archive_retains_its_untouched_sibling() {
    let mut tx = Loader::from_bytes(four(), "top.rar").edit().unwrap();
    tx.add("inner.rar", five()).unwrap();
    let before = tx.commit_bytes().unwrap();
    let mut tx = Loader::from_bytes(before, "top.rar").edit().unwrap();
    let mut inner = tx.container("inner.rar").unwrap();
    inner.replace("a.txt", b"nested").unwrap();
    inner.add("empty", []).unwrap();
    let mut seen = false;
    Loader::from_bytes(tx.commit_bytes().unwrap(), "top.rar")
        .visit(EntryType::Leaves, |e| {
            if e.path == "top.rar/inner.rar/a.txt" {
                seen = true;
                assert_eq!(e.data, b"nested");
            }
            Ok(VisitAction::Continue)
        })
        .unwrap();
    assert!(seen);
}

fn crc(bytes: &[u8]) -> u32 {
    let mut h = flate2::Crc::new();
    h.update(bytes);
    h.sum()
}

#[test]
fn rejects_locked_multivolume_and_unsupported_headers() {
    for flag in [1, 4, 0x20, 0x80] {
        let mut b = four();
        b[10] = flag;
        let checksum = crc(&b[9..20]) as u16;
        b[7..9].copy_from_slice(&checksum.to_le_bytes());
        assert!(Loader::from_bytes(b, "blocked.rar").edit().is_err());
    }
    for flag in [1, 8, 16] {
        let mut b = five();
        b[15] = flag;
        let checksum = crc(&b[12..16]);
        b[8..12].copy_from_slice(&checksum.to_le_bytes());
        assert!(Loader::from_bytes(b, "blocked.rar").edit().is_err());
    }
    let mut b = five();
    b[36] = 0;
    let checksum = crc(&b[20..41]);
    b[16..20].copy_from_slice(&checksum.to_le_bytes());
    assert!(Loader::from_bytes(b, "nul.rar").edit().is_err());
}

#[test]
fn empty_archives_accept_first_member() {
    for (mut b, main, end) in [(four(), 20, 7), (five(), 16, 8)] {
        let removed = b.len() - end;
        b.drain(main..removed);
        let mut tx = Loader::from_bytes(b, "empty.rar").edit().unwrap();
        tx.add("one", b"1").unwrap();
        let mut seen = false;
        Loader::from_bytes(tx.commit_bytes().unwrap(), "filled.rar")
            .visit(EntryType::Leaves, |e| {
                assert_eq!(e.data, b"1");
                seen = true;
                Ok(VisitAction::Continue)
            })
            .unwrap();
        assert!(seen);
    }
}

#[test]
fn rar5_locator_placeholders_survive_edits_and_active_offsets_are_rejected() {
    for offset in [0, 10] {
        let original = five();
        let mut archive = original[..8].to_vec();
        // Main header with a locator. Each of its two offsets occupies two bytes.
        let header = [11, 1, 1, 7, 0, 6, 1, 3, 0x80 | offset, 0, 0x80, 0];
        archive.extend_from_slice(&crc(&header).to_le_bytes());
        archive.extend_from_slice(&header);
        let prefix = archive.clone();
        archive.extend_from_slice(&original[16..]);
        let edit = Loader::from_bytes(archive, "locator.rar").edit();
        if offset != 0 {
            assert!(matches!(
                edit,
                Err(unretro::Error::UnsupportedFormat { .. })
            ));
        } else {
            let mut edit = edit.unwrap();
            edit.replace("a.txt", b"new payload").unwrap();
            assert!(edit.commit_bytes().unwrap().starts_with(&prefix));
        }
    }
}
