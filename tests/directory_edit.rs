//! Linux directory generation publication.
#![cfg(all(target_os = "linux", feature = "edit", feature = "common"))]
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
        .edit_with_limits({
            let mut limits = EditLimits::default();
            limits.max_output_bytes = 16;
            limits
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

// Root bypasses the permission check, so this passes trivially there.
#[test]
fn failed_exchange_of_a_read_only_directory_leaves_no_staged_copy() {
    let (base, dir) = root();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o555)).unwrap();
    let mut tx = Loader::from_path(&dir).edit().unwrap();
    tx.replace("a", b"updated").unwrap();
    let result = tx.commit();
    let names: Vec<_> = fs::read_dir(base.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    let mode = dir.metadata().unwrap().mode() & 0o777;
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(names, ["release"]);
    assert_eq!(mode, 0o555);
    let expected: &[u8] = match result {
        Ok(()) => b"updated",
        Err(error) => {
            assert!(error.into_parts().1.is_some());
            b"original"
        }
    };
    assert_eq!(fs::read(dir.join("a")).unwrap(), expected);
}

#[test]
fn limit_errors_identify_the_directory_and_member() {
    let (_base, dir) = root();
    let source = dir.canonicalize().unwrap().to_string_lossy().into_owned();
    let located = |error: &Error, member: bool| {
        let Error::Edit(e) = error else {
            panic!("{error}")
        };
        assert_eq!(e.kind, EditErrorKind::ResourceLimit);
        if member {
            assert_eq!(e.containers, std::slice::from_ref(&source));
            assert!(matches!(e.path.as_str(), "a" | "side"), "{}", e.path);
        } else {
            assert_eq!(e.path, source);
        }
    };
    let limits = |change: fn(&mut EditLimits)| {
        let mut limits = EditLimits::default();
        change(&mut limits);
        Loader::from_path(&dir).edit_with_limits(limits)
    };
    located(&limits(|l| l.max_members = 1).err().unwrap(), true);
    located(&limits(|l| l.max_input_bytes = 9).err().unwrap(), true);
    located(&limits(|l| l.max_name_bytes = 1).err().unwrap(), false);
    let mut tx = limits(|l| l.max_output_bytes = 9).unwrap();
    tx.replace("a", b"updated").unwrap();
    located(tx.commit().unwrap_err().error(), true);
}

#[test]
#[cfg(feature = "macintosh")]
fn mac_attributes_publish_as_a_sidecar_file() {
    let (_base, dir) = root();
    let mut tx = Loader::from_path(&dir).edit().unwrap();
    let attributes = unretro::FileAttributes::new().with_type_creator(*b"TEXT", *b"ttxt");
    tx.set_attributes("a", &attributes).unwrap();
    tx.add_with("new", b"added", &attributes).unwrap();
    let time = attributes.with_modified(unretro::Timestamp::utc(1_000_000_000));
    match tx.set_attributes("side", &time) {
        Err(Error::Edit(error)) => assert_eq!(error.kind, EditErrorKind::UnsupportedMetadata),
        other => panic!("{other:?}"),
    }
    tx.commit().unwrap();
    assert!(!dir.join("._side").exists());
    assert_eq!(fs::read(dir.join("a")).unwrap(), b"original");
    for name in ["._a", "._new"] {
        let sidecar = fs::read(dir.join(name)).unwrap();
        assert!(sidecar.windows(8).any(|w| w == b"TEXTttxt"), "{name}");
    }
}
