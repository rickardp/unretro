//! End-to-end whole-file PAK transaction tests.
#![cfg(all(feature = "edit", feature = "game"))]

use unretro::{EntryType, Loader, VisitAction};

fn empty_pak() -> Vec<u8> {
    b"PACK\x0c\0\0\0\0\0\0\0".to_vec()
}

fn fixture() -> Vec<u8> {
    // Independent directory-last fixture with nonzero padding in the name field.
    let mut bytes = b"PACK\x10\0\0\0\x40\0\0\0keep".to_vec();
    bytes.extend_from_slice(b"orig\0");
    bytes.resize(16 + 56, 0xab);
    bytes.extend_from_slice(&12u32.to_le_bytes());
    bytes.extend_from_slice(&4u32.to_le_bytes());
    bytes
}

fn stage(tx: &mut unretro::EditTransaction) {
    tx.replace("orig", b"larger replacement").unwrap();
    let mut child = tx.container("sub/levels.pak").unwrap();
    child.add("maps/new", b"new map").unwrap();
    child.replace("orig", b"x").unwrap();
}

fn archive() -> Vec<u8> {
    let mut tx = Loader::from_bytes(fixture(), "game.pak").edit().unwrap();
    tx.add("sub/levels.pak", fixture()).unwrap();
    tx.add("keep", b"unchanged").unwrap();
    tx.commit_bytes().unwrap()
}

fn verify(loader: Loader) {
    let mut leaves = Vec::new();
    loader
        .visit(EntryType::Leaves, |entry| {
            leaves.push((entry.relative_path().to_owned(), entry.data.to_vec()));
            Ok(VisitAction::Continue)
        })
        .unwrap();
    assert_eq!(
        leaves,
        vec![
            ("orig".into(), b"larger replacement".to_vec()),
            ("orig".into(), b"x".to_vec()),
            ("maps/new".into(), b"new map".to_vec()),
            ("keep".into(), b"unchanged".to_vec()),
        ]
    );
}

#[test]
fn nested_batch_round_trip() {
    let mut tx = Loader::from_bytes(archive(), "root.pak").edit().unwrap();
    stage(&mut tx);
    let bytes = tx.commit_bytes().unwrap();
    let directory = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
    assert_eq!(&bytes[directory..directory + 56], &fixture()[16..16 + 56]);
    verify(Loader::from_bytes(bytes, "root.pak"));
}

#[test]
fn rejects_conflicting_and_invalid_edits() {
    let mut tx = Loader::from_bytes(archive(), "root").edit().unwrap();
    assert!(tx.add("ORIG", []).is_err());
    assert!(tx.add("../bad", []).is_err());
    assert!(tx.replace("absent", []).is_err());
    assert!(tx.container("keep").is_err());
    tx.container("sub/levels.pak")
        .unwrap()
        .add("a", [])
        .unwrap();
    assert!(tx.replace("sub/levels.pak", []).is_err());
    tx.replace("keep", []).unwrap();
    assert!(tx.replace("KEEP", []).is_err());
    let mut shallow = Loader::from_bytes(archive(), "root")
        .with_max_depth(1)
        .edit()
        .unwrap();
    assert!(shallow.container("sub/levels.pak").is_err());
    assert!(
        Loader::from_bytes(empty_pak(), "empty")
            .edit()
            .unwrap()
            .commit()
            .is_err()
    );
}

#[cfg(target_os = "linux")]
#[test]
fn linux_atomic_replacement() {
    use std::{fs, io::Read, os::unix::fs::MetadataExt};
    // tmpfs supports linkable O_TMPFILE even when the checkout is on a shared mount.
    let dir =
        std::path::Path::new("/dev/shm").join(format!("unretro-pak-edit-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let path = dir.join("root.pak");
    let original = archive();
    fs::write(&path, &original).unwrap();
    let mut old_handle = fs::File::open(&path).unwrap();

    let mut tx = Loader::from_path(&path).edit().unwrap();
    stage(&mut tx);
    assert_eq!(fs::read(&path).unwrap(), original);
    assert!(Loader::from_path(&path).edit().is_err());
    drop(tx);
    assert_eq!(fs::read(&path).unwrap(), original);

    let mut tx = Loader::from_path(&path).edit().unwrap();
    stage(&mut tx);
    tx.commit().unwrap();
    assert_ne!(
        old_handle.metadata().unwrap().ino(),
        fs::metadata(&path).unwrap().ino()
    );
    let mut old_bytes = Vec::new();
    old_handle.read_to_end(&mut old_bytes).unwrap();
    assert_eq!(old_bytes, original);
    verify(Loader::from_path(&path));

    let mut tx = Loader::from_path(&path).edit().unwrap();
    tx.replace("keep", b"stale").unwrap();
    let replacement = dir.join("other");
    fs::write(&replacement, &original).unwrap();
    fs::rename(replacement, &path).unwrap();
    assert!(tx.commit().is_err());
    assert_eq!(fs::read(&path).unwrap(), original);
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    fs::remove_file(path).unwrap();
    fs::remove_dir(dir).unwrap();
}

#[test]
fn visiting_a_child_for_edit_preserves_its_original_encoding() {
    let mut tx = Loader::from_bytes(archive(), "root.pak").edit().unwrap();
    tx.container("sub/levels.pak").unwrap();
    tx.add("another", b"payload").unwrap();
    let bytes = tx.commit_bytes().unwrap();
    let mut found = false;
    Loader::from_bytes(bytes, "root.pak")
        .visit(EntryType::Containers, |entry| {
            if entry.relative_path() == "sub/levels.pak" {
                assert_eq!(entry.data, fixture());
                found = true;
            }
            Ok(VisitAction::Continue)
        })
        .unwrap();
    assert!(found);
}

#[test]
fn ambiguous_sanitized_names_are_rejected() {
    let mut bytes = fixture();
    let mut record = bytes[16..80].to_vec();
    bytes[16..20].copy_from_slice(b"a:_b");
    record[..4].copy_from_slice(b"a_:b");
    bytes.extend_from_slice(&record);
    bytes[8..12].copy_from_slice(&128u32.to_le_bytes());
    let mut tx = Loader::from_bytes(bytes, "ambiguous.pak").edit().unwrap();
    assert!(tx.replace("a__b", []).is_err());
    assert!(tx.add("A__B", []).is_err());
}

#[test]
fn rejects_oversized_rebuild_before_writing_payloads() {
    // A small PAK can reference the same on-disk range many times.
    let mut bytes = empty_pak();
    bytes.resize(12 + 1024 * 1024, 0);
    let directory = bytes.len() as u32;
    bytes[4..8].copy_from_slice(&directory.to_le_bytes());
    bytes[8..12].copy_from_slice(&(2048u32 * 64).to_le_bytes());
    let mut record = [0; 64];
    record[..4].copy_from_slice(b"data");
    record[56..60].copy_from_slice(&12u32.to_le_bytes());
    record[60..].copy_from_slice(&(1024u32 * 1024).to_le_bytes());
    for _ in 0..2048 {
        bytes.extend_from_slice(&record);
    }
    let mut tx = Loader::from_bytes(bytes, "shared.pak").edit().unwrap();
    tx.add("extra", []).unwrap();
    assert!(tx.commit_bytes().is_err());
}

#[test]
fn delete_nested_member_and_replace_sibling_in_one_commit() {
    let mut tx = Loader::from_bytes(archive(), "root.pak").edit().unwrap();
    tx.container("sub/levels.pak")
        .unwrap()
        .delete("orig")
        .unwrap();
    tx.delete("orig").unwrap();
    tx.replace("keep", b"changed").unwrap();
    tx.add("new", b"new file").unwrap();
    let mut tx = Loader::from_bytes(tx.commit_bytes().unwrap(), "root.pak")
        .edit()
        .unwrap();
    assert!(tx.read("orig").is_err());
    assert_eq!(tx.read("keep").unwrap(), b"changed");
    assert_eq!(tx.read("new").unwrap(), b"new file");
    let mut child = tx.container("sub/levels.pak").unwrap();
    assert!(child.read("orig").is_err());
    child.add("another", b"child").unwrap();
}
