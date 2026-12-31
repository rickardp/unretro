//! Exact-length changes in tool-made filesystem images.
#![cfg(all(feature = "edit", any(feature = "next", feature = "beos")))]
use std::io::Read;
use unretro::{EntryType, Loader, VisitAction};

fn image(gz: &[u8]) -> Vec<u8> {
    let mut data = Vec::new();
    flate2::read::GzDecoder::new(gz)
        .read_to_end(&mut data)
        .unwrap();
    data
}
fn replace(bytes: Vec<u8>, name: &str, path: &str) -> Vec<u8> {
    let mut original = None;
    Loader::from_bytes(bytes.clone(), name)
        .with_max_depth(1)
        .visit(EntryType::All, |e| {
            if e.path == format!("{name}/{path}") {
                original = Some(e.data.to_vec());
            }
            Ok(VisitAction::Handled)
        })
        .unwrap();
    let contents = original.unwrap();
    let mut tx = Loader::from_bytes(bytes.clone(), name).edit().unwrap();
    assert!(tx.add("new", []).is_err());
    assert!(tx.replace(path, vec![0; contents.len() + 1]).is_err());
    let changed: Vec<_> = contents.iter().map(|v| !v).collect();
    tx.replace(path, &changed[..]).unwrap();
    let rebuilt = tx.commit_bytes().unwrap();
    assert_eq!(rebuilt.len(), bytes.len());
    assert_eq!(
        rebuilt.iter().zip(&bytes).filter(|(a, b)| a != b).count(),
        contents.len()
    );
    let mut seen = false;
    Loader::from_bytes(rebuilt.clone(), name)
        .with_max_depth(1)
        .visit(EntryType::All, |e| {
            if e.path == format!("{name}/{path}") {
                assert_eq!(e.data, changed);
                seen = true;
            }
            Ok(VisitAction::Handled)
        })
        .unwrap();
    assert!(seen);
    rebuilt
}

#[cfg(feature = "next")]
#[test]
fn replaces_contiguous_ufs1_file() {
    let gz = include_bytes!("../testdata/ufs/makefs-le-8k.img.gz");
    let bytes = image(gz);
    let _updated = replace(bytes.clone(), "unix.img", "docs/readme.txt");
    let mut dirty = bytes;
    dirty[8192 + 209] = 0;
    assert!(Loader::from_bytes(dirty, "unix.img").edit().is_err());
}
#[cfg(feature = "beos")]
fn bfs_attributes(image: &[u8]) -> Vec<(String, Vec<unretro::ExtendedAttribute>)> {
    let mut found = Vec::new();
    Loader::from_bytes(image.to_vec(), "be.img")
        .with_max_depth(1)
        .visit(EntryType::All, |e| {
            if let Some(list) = e.metadata.and_then(|m| m.extended_attributes.as_ref()) {
                found.push((e.path.to_string(), list.to_vec()));
            }
            Ok(VisitAction::Handled)
        })
        .unwrap();
    found
}

#[cfg(feature = "beos")]
#[test]
fn bfs_files_with_attributes_are_only_copied() {
    let bytes = image(include_bytes!("../testdata/bfs/bs4096.img.gz"));
    let mut tx = Loader::from_bytes(bytes.clone(), "be.img").edit().unwrap();
    for path in ["Attrs/typed.txt", "Attrs/large.bin"] {
        assert!(
            matches!(tx.replace(path, []), Err(unretro::Error::Edit(e)) if e.kind == unretro::EditErrorKind::UnsupportedMember)
        );
    }
    assert!(tx.commit_bytes().unwrap() == bytes);
}

#[cfg(feature = "beos")]
#[test]
fn replaces_contiguous_bfs_file() {
    let gz = include_bytes!("../testdata/bfs/bs4096.img.gz");
    let bytes = image(gz);
    let updated = replace(bytes.clone(), "be.img", "Docs/readme.txt");
    let before = bfs_attributes(&bytes);
    assert_eq!(before.len(), 4);
    assert_eq!(bfs_attributes(&updated), before);
    let mut dirty = bytes;
    dirty[512 + 96] ^= 1;
    assert!(Loader::from_bytes(dirty, "be.img").edit().is_err());
}

#[cfg(feature = "next")]
#[test]
fn ufs1_rejects_aliases_and_privileged_files() {
    let original = image(include_bytes!("../testdata/ufs/makefs-le-8k.img.gz"));
    let mut tx = Loader::from_bytes(original.clone(), "fs.img")
        .edit()
        .unwrap();
    for path in ["links/original.txt", "perms/mode-4755"] {
        assert!(
            matches!(tx.replace(path,[]),Err(unretro::Error::Edit(e)) if e.kind==unretro::EditErrorKind::UnsupportedMember)
        );
    }
    // Point the root directory's first block at its own inode table.
    let mut invalid = original;
    let fragment = u32::from_le_bytes(invalid[8192 + 52..8192 + 56].try_into().unwrap()) as usize;
    let iblkno = u32::from_le_bytes(invalid[8192 + 16..8192 + 20].try_into().unwrap());
    let direct = iblkno as usize * fragment + 2 * 128 + 40;
    invalid[direct..direct + 4].copy_from_slice(&iblkno.to_le_bytes());
    assert!(Loader::from_bytes(invalid, "fs.img").edit().is_err());
}

#[cfg(feature = "beos")]
#[test]
fn bfs_rejects_inconsistent_allocations_and_protected_files() {
    let original = image(include_bytes!("../testdata/bfs/bs4096.img.gz"));
    let mut tx = Loader::from_bytes(original.clone(), "fs.img")
        .edit()
        .unwrap();
    assert!(
        matches!(tx.replace("Attrs/empty-with-attr",[]),Err(unretro::Error::Edit(e)) if e.kind==unretro::EditErrorKind::UnsupportedMember)
    );
    // Free the block holding the live superblock.
    let mut invalid = original;
    invalid[4096] &= !1;
    assert!(Loader::from_bytes(invalid, "fs.img").edit().is_err());
}
