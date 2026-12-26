//! Transactional Unix compress writer interoperability tests.
#![cfg(all(feature = "edit", feature = "common"))]

use std::process::Command;
use unretro::{EditErrorKind, EditLimits, EntryType, Error, Loader, VisitAction};

fn replacement(flags: u8, plain: &[u8]) -> Vec<u8> {
    let mut tx = Loader::from_bytes(vec![0x1f, 0x9d, flags], "data.Z")
        .edit()
        .unwrap();
    tx.replace("data", plain).unwrap();
    tx.commit_bytes().unwrap()
}

fn noise() -> Vec<u8> {
    let mut seed = 1u32;
    (0..180_000)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as u8
        })
        .collect()
}

#[test]
fn preserves_every_header_and_round_trips_dictionary_boundaries() {
    let content = noise();
    for max_width in 9..=16 {
        for block in [0, 0x80] {
            let encoded = replacement(max_width | block, &content);
            assert_eq!(encoded[2], max_width | block);
            let mut visited = false;
            Loader::from_bytes(encoded, "data.Z")
                .visit(EntryType::Leaves, |entry| {
                    assert!(entry.data == content, "width {max_width}, block {block}");
                    visited = true;
                    Ok(VisitAction::Continue)
                })
                .unwrap();
            assert!(visited);
        }
    }
    assert_eq!(replacement(0x90, &[]), [0x1f, 0x9d, 0x90]);
}

#[test]
fn rejects_invalid_input_and_bounds_the_nested_decode() {
    assert!(
        Loader::from_bytes(vec![0x1f, 0x9d, 0x90, 0, 1, 1, 1], "x.Z")
            .edit()
            .is_err()
    );
    let source = replacement(0x90, &[65; 4096]);
    let mut tx = Loader::from_bytes(source.clone(), "nested.taz")
        .edit_with_limits({
            let mut limits = EditLimits::default();
            limits.max_retained_bytes = 4095;
            limits
        })
        .unwrap();
    assert!(
        matches!(tx.container("nested.tar"), Err(Error::Edit(err)) if err.kind == EditErrorKind::ResourceLimit)
    );
    assert!(tx.add("another", []).is_err());
    assert_eq!(tx.commit_bytes().unwrap(), source);
}

#[test]
fn system_uncompress_reads_the_rebuilt_payload() {
    let plain = noise();
    let work = tempfile::tempdir().unwrap();
    let file = work.path().join("noise.Z");
    for flags in [0x8c, 0x90, 0x10] {
        std::fs::write(&file, replacement(flags, &plain)).unwrap();
        let check = match Command::new("uncompress").arg("-c").arg(&file).output() {
            Ok(result) => result,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
            Err(e) => panic!("{e}"),
        };
        assert!(
            check.status.success(),
            "{}",
            String::from_utf8_lossy(&check.stderr)
        );
        assert!(
            check.stdout == plain,
            "system decoder mismatch for {flags:#x}"
        );
    }
}

#[test]
fn batch_updates_a_tar_inside_taz() {
    let mut tar = tar::Builder::new(Vec::new());
    let mut header = tar::Header::new_ustar();
    header.set_size(3);
    header.set_mode(0o644);
    tar.append_data(&mut header, "one", &b"old"[..]).unwrap();
    let packed = replacement(0x90, &tar.into_inner().unwrap());
    let mut tx = Loader::from_bytes(packed, "bundle.taz").edit().unwrap();
    let mut child = tx.container("bundle.tar").unwrap();
    child.replace("one", b"new").unwrap();
    child.add("two", b"second").unwrap();
    let root = tx.commit_bytes().unwrap();
    let mut contents = Vec::new();
    Loader::from_bytes(root, "bundle.taz")
        .visit(EntryType::Leaves, |entry| {
            contents.push(entry.data.to_vec());
            Ok(VisitAction::Continue)
        })
        .unwrap();
    assert_eq!(contents, [b"new".to_vec(), b"second".to_vec()]);
}
