//! Linux directory generation publication.
#![cfg(all(target_os = "linux", feature = "std", feature = "common"))]
use std::{
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt},
};
use unretro::{EditErrorKind, EditLimits, Error, Loader};
fn root() -> (tempfile::TempDir, std::path::PathBuf) {
    let base = tempfile::tempdir_in(
        std::env::var_os("UNRETRO_TEST_TMPDIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(std::env::temp_dir),
    )
    .unwrap();
    let sets = base.path().join("release");
    fs::create_dir(&sets).unwrap();
    fs::write(sets.join("a"), b"original").unwrap();
    fs::write(sets.join("side"), b"metadata").unwrap();
    (base, sets)
}
#[test]
fn publishes_whole_set_and_skips_clean_exchange() {
    let (_base, dir) = root();
    let mode = fs::Permissions::from_mode(0o640);
    fs::set_permissions(dir.join("side"), mode).unwrap();
    let before = dir.metadata().unwrap().ino();
    Loader::from_path(&dir).edit().unwrap().commit().unwrap();
    assert_eq!(before, dir.metadata().unwrap().ino());
    let mut tx = Loader::from_path(&dir).edit().unwrap();
    tx.replace("a", b"new file").unwrap();
    tx.replace("side", b"new metadata").unwrap();
    tx.add("third", b"three").unwrap();
    tx.commit().unwrap();
    assert_ne!(before, dir.metadata().unwrap().ino());
    assert_eq!(fs::read(dir.join("a")).unwrap(), b"new file");
    assert_eq!(fs::read(dir.join("side")).unwrap(), b"new metadata");
    assert_eq!(fs::read(dir.join("third")).unwrap(), b"three");
    assert_eq!(dir.join("side").metadata().unwrap().mode() & 0o777, 0o640);
}
#[test]
fn output_limit_and_concurrent_update_preserve_originals() {
    let (_base, dir) = root();
    let mut tx = Loader::from_path(&dir)
        .edit_with_limits(EditLimits {
            max_output_bytes: 16,
            ..EditLimits::default()
        })
        .unwrap();
    tx.add("third", b"three").unwrap();
    let err = tx.commit().unwrap_err();
    assert!(matches!(err.error(),Error::Edit(e) if e.kind==EditErrorKind::ResourceLimit));
    drop(err);
    assert!(!dir.join("third").exists());
    assert_eq!(fs::read(dir.join("a")).unwrap(), b"original");
    let mut tx = Loader::from_path(&dir).edit().unwrap();
    tx.replace("a", b"stale").unwrap();
    fs::write(dir.join("side"), b"updated externally").unwrap();
    assert!(
        matches!(tx.commit().unwrap_err().error(),Error::Edit(e) if e.kind==EditErrorKind::SourceChanged)
    );
    assert_eq!(fs::read(dir.join("a")).unwrap(), b"original");
    assert_eq!(fs::read(dir.join("side")).unwrap(), b"updated externally");
}
#[test]
fn refuses_links_and_nested_directories() {
    let (_base, dir) = root();
    std::os::unix::fs::symlink("a", dir.join("alias")).unwrap();
    assert!(Loader::from_path(&dir).edit().is_err());
    fs::remove_file(dir.join("alias")).unwrap();
    fs::hard_link(dir.join("a"), dir.join("alias")).unwrap();
    assert!(Loader::from_path(&dir).edit().is_err());
    fs::remove_file(dir.join("alias")).unwrap();
    fs::create_dir(dir.join("folder")).unwrap();
    assert!(Loader::from_path(&dir).edit().is_err());
}

#[test]
#[ignore = "requires mount permission in a private mount namespace"]
fn refuses_same_device_bind_mount() {
    use std::process::Command;
    let (base, dir) = root();
    let source = base.path().join("mounted");
    let child = dir.join("a");
    fs::write(&source, b"bound content").unwrap();
    assert!(
        Command::new("mount")
            .arg("--bind")
            .arg(&source)
            .arg(&child)
            .status()
            .unwrap()
            .success()
    );
    let same_device = dir.metadata().unwrap().dev() == child.metadata().unwrap().dev();
    let result = Loader::from_path(&dir).edit();
    assert!(
        Command::new("umount")
            .arg(child)
            .status()
            .unwrap()
            .success()
    );
    assert!(same_device);
    assert!(matches!(result, Err(Error::UnsupportedFormat { .. })));
}

#[test]
fn deletion_and_replacement_publish_in_one_directory_exchange() {
    let (_base, dir) = root();
    let mut edit = Loader::from_path(&dir).edit().unwrap();
    edit.delete("side").unwrap();
    edit.replace("a", b"updated").unwrap();
    edit.add("new", b"added").unwrap();
    assert!(dir.join("side").exists());
    edit.commit().unwrap();
    assert!(!dir.join("side").exists());
    assert_eq!(fs::read(dir.join("a")).unwrap(), b"updated");
    assert_eq!(fs::read(dir.join("new")).unwrap(), b"added");
}
