//! Linux publication metadata and recovery tests.
#![cfg(all(target_os = "linux", feature = "edit", feature = "game"))]

use std::fs::{self, File};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use unretro::{EditErrorKind, Error, Loader};
use xattr::FileExt;

const EMPTY: &[u8] = b"PACK\x0c\0\0\0\0\0\0\0";

struct Fixture {
    dir: PathBuf,
    path: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        static ID: AtomicUsize = AtomicUsize::new(0);
        let parent = std::env::var_os("UNRETRO_TEST_TMPDIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/dev/shm"));
        let dir = parent.join(format!(
            "unretro-publish-{}-{}",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("root.pak");
        let mut tx = Loader::from_bytes(EMPTY, "root").edit().unwrap();
        tx.add("inner.pak", EMPTY).unwrap();
        fs::write(&path, tx.commit_bytes().unwrap()).unwrap();
        Self { dir, path }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.dir).unwrap();
    }
}

// Linux POSIX ACL xattr v2: ACL_USER_OBJ, ACL_USER, ACL_GROUP_OBJ, ACL_MASK, ACL_OTHER.
fn access_acl(named_uid: u32) -> Vec<u8> {
    let mut bytes = 2u32.to_le_bytes().to_vec();
    for (tag, perm, uid) in [
        (1u16, 6u16, u32::MAX),
        (2, 4, named_uid),
        (4, 0, u32::MAX),
        (16, 4, u32::MAX),
        (32, 0, u32::MAX),
    ] {
        bytes.extend_from_slice(&tag.to_le_bytes());
        bytes.extend_from_slice(&perm.to_le_bytes());
        bytes.extend_from_slice(&uid.to_le_bytes());
    }
    bytes
}

#[test]
fn inspection_preserves_inode_hardlinks_and_attributes() {
    let f = Fixture::new();
    let file = File::open(&f.path).unwrap();
    file.set_xattr("user.unretro-test", b"original").unwrap();
    let alias = f.dir.join("alias");
    fs::hard_link(&f.path, &alias).unwrap();
    let before = file.metadata().unwrap();
    let mut tx = Loader::from_path(&f.path).edit().unwrap();
    tx.container("inner.pak").unwrap();
    tx.commit().unwrap();
    let after = fs::metadata(&f.path).unwrap();
    assert_eq!(after.ino(), before.ino());
    assert_eq!(after.nlink(), 2);
    assert_eq!(after.ctime_nsec(), before.ctime_nsec());
    assert_eq!(after.ctime(), before.ctime());
    assert_eq!(fs::metadata(alias).unwrap().ino(), after.ino());
    assert_eq!(
        file.get_xattr("user.unretro-test").unwrap().unwrap(),
        b"original"
    );
}

#[test]
fn changed_file_preserves_acl_and_user_xattr() {
    let f = Fixture::new();
    let file = File::open(&f.path).unwrap();
    let acl = access_acl(12345);
    file.set_xattr("system.posix_acl_access", &acl).unwrap();
    file.set_xattr("user.unretro-test", b"owner tag").unwrap();
    let before = file.metadata().unwrap();
    assert_eq!(before.mode() & 0o777, 0o640);
    let mut tx = Loader::from_path(&f.path).edit().unwrap();
    tx.add("new", b"replacement").unwrap();
    tx.commit().unwrap();
    let result = File::open(&f.path).unwrap();
    let after = result.metadata().unwrap();
    assert_ne!(before.ino(), after.ino());
    assert_eq!(
        (before.uid(), before.gid(), before.mode()),
        (after.uid(), after.gid(), after.mode())
    );
    assert_eq!(
        result.get_xattr("system.posix_acl_access").unwrap(),
        Some(acl)
    );
    assert_eq!(
        result.get_xattr("user.unretro-test").unwrap().unwrap(),
        b"owner tag"
    );
}

#[test]
fn inherited_acl_is_removed_when_source_has_none() {
    let f = Fixture::new();
    let source = File::open(&f.path).unwrap();
    assert!(
        source
            .get_xattr("system.posix_acl_access")
            .unwrap()
            .is_none()
    );
    File::open(&f.dir)
        .unwrap()
        .set_xattr("system.posix_acl_default", &access_acl(12345))
        .unwrap();
    let mut tx = Loader::from_path(&f.path).edit().unwrap();
    tx.add("new", []).unwrap();
    tx.commit().unwrap();
    let result = File::open(&f.path).unwrap();
    assert!(
        result
            .get_xattr("system.posix_acl_access")
            .unwrap()
            .is_none()
    );
    assert_eq!(
        result.metadata().unwrap().mode(),
        source.metadata().unwrap().mode()
    );
}

#[test]
fn protected_metadata_failure_returns_complete_staged_edits() {
    let f = Fixture::new();
    let original = fs::read(&f.path).unwrap();
    fs::set_permissions(&f.path, fs::Permissions::from_mode(0o4755)).unwrap();
    let mut tx = Loader::from_path(&f.path).edit().unwrap();
    tx.add("new", b"replacement").unwrap();
    let (error, tx) = tx.commit().unwrap_err().into_parts();
    let tx = tx.expect("unpublished edits");
    assert!(matches!(error, Error::Edit(e) if e.kind == EditErrorKind::UnsupportedMetadata));
    assert_eq!(fs::read(&f.path).unwrap(), original);
    assert_eq!(fs::read_dir(&f.dir).unwrap().count(), 1);
    let edited = tx.commit_bytes().unwrap();
    assert_ne!(edited, original);
}

#[test]
fn same_inode_content_change_is_detected() {
    let f = Fixture::new();
    let mut tx = Loader::from_path(&f.path).edit().unwrap();
    tx.add("new", []).unwrap();
    fs::write(&f.path, b"outside writer").unwrap();
    let (error, _) = tx.commit().unwrap_err().into_parts();
    assert!(matches!(error, Error::Edit(e) if e.kind == EditErrorKind::SourceChanged));
    assert_eq!(fs::read(&f.path).unwrap(), b"outside writer");
}

#[test]
fn attributes_over_the_initial_read_buffer_survive_commit() {
    let long_names: Vec<_> = (0..60)
        .map(|i| (format!("user.{}{i}", "n".repeat(100)), b"v".to_vec()))
        .collect();
    let large_value = vec![("user.large".to_owned(), vec![b'v'; 5000])];
    for attributes in [large_value, long_names] {
        let f = Fixture::new();
        let source = File::open(&f.path).unwrap();
        for (name, value) in &attributes {
            if let Err(error) = source.set_xattr(name, value) {
                // Some filesystems cap a value or the whole list at one block.
                assert!(
                    matches!(
                        error.raw_os_error(),
                        Some(libc::ENOSPC | libc::E2BIG | libc::ERANGE | libc::EOPNOTSUPP)
                    ),
                    "{error}"
                );
                return;
            }
        }
        let mut tx = Loader::from_path(&f.path).edit().unwrap();
        tx.add("new", b"replacement").unwrap();
        tx.commit().unwrap();
        let result = File::open(&f.path).unwrap();
        assert_ne!(
            source.metadata().unwrap().ino(),
            result.metadata().unwrap().ino()
        );
        assert_eq!(result.list_xattr().unwrap().count(), attributes.len());
        for (name, value) in attributes {
            assert_eq!(result.get_xattr(&name).unwrap(), Some(value), "{name}");
        }
    }
}
