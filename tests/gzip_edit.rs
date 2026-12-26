//! Whole-file transactions on single-member gzip streams.
#![cfg(all(feature = "common", feature = "edit"))]
use std::io::{Read, Write};

use flate2::{Compression, GzBuilder, read::GzDecoder};
use unretro::{EditErrorKind, EditLimits, Error, Loader};

fn gzip(payload: &[u8]) -> Vec<u8> {
    let mut enc = GzBuilder::new()
        .filename("original-name")
        .comment("original-comment")
        .mtime(12345)
        .write(Vec::new(), Compression::best());
    enc.write_all(payload).unwrap();
    enc.finish().unwrap()
}

#[test]
fn preserves_member_header_and_rebuilds_trailer() {
    let source = gzip(b"original");
    let mut tx = Loader::from_bytes(source.clone(), "hello.gz")
        .edit()
        .unwrap();
    assert!(tx.add("other", []).is_err());
    tx.replace("hello", []).unwrap();
    let result = tx.commit_bytes().unwrap();
    let header_len = 10 + b"original-name\0original-comment\0".len();
    assert_eq!(source[..header_len], result[..header_len]);
    let mut bytes = Vec::new();
    GzDecoder::new(&result[..]).read_to_end(&mut bytes).unwrap();
    assert!(bytes.is_empty());
}

#[test]
fn refuses_concatenation_trailing_data_bad_crc_extra_fields_and_expansion_above_budget() {
    let source = gzip(&[0; 65536]);
    let mut damaged = source.clone();
    let crc = damaged.len() - 8;
    damaged[crc] ^= 1;
    let mut extra = source.clone();
    extra[3] |= 4;
    extra.splice(10..10, [6, 0, b'B', b'C', 2, 0, 0, 0]);
    for invalid in [
        extra,
        damaged,
        [&source[..], &source].concat(),
        [&source[..], &[0]].concat(),
    ] {
        assert!(Loader::from_bytes(invalid, "a.gz").edit().is_err());
    }
    let limit = {
        let mut limits = EditLimits::default();
        limits.max_retained_bytes = 16;
        limits
    };
    assert!(
        matches!(Loader::from_bytes(source, "a.gz").edit_with_limits(limit), Err(Error::Edit(e)) if e.kind == EditErrorKind::ResourceLimit)
    );
}

fn sample_tar() -> Vec<u8> {
    let mut archive = tar::Builder::new(Vec::new());
    for (name, data) in [
        ("old.txt", b"before".as_slice()),
        ("kept.txt", b"untouched"),
    ] {
        let mut header = tar::Header::new_ustar();
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        archive.append_data(&mut header, name, data).unwrap();
    }
    archive.into_inner().unwrap()
}

#[test]
fn compressed_tar_batch_and_inspection() {
    let source = gzip(&sample_tar());
    let mut inspect = Loader::from_bytes(source.clone(), "release.tgz")
        .edit()
        .unwrap();
    inspect.container("release.tar").unwrap();
    assert_eq!(inspect.commit_bytes().unwrap(), source);

    let mut tx = Loader::from_bytes(source, "release.tar.gz").edit().unwrap();
    let mut tar = tx.container("release.tar").unwrap();
    tar.replace("old.txt", b"after").unwrap();
    tar.add("new.txt", b"added").unwrap();
    let encoded = tx.commit_bytes().unwrap();
    let mut archive = tar::Archive::new(GzDecoder::new(&encoded[..]));
    let entries: Vec<_> = archive
        .entries()
        .unwrap()
        .map(|e| {
            let mut entry = e.unwrap();
            let name = entry.path().unwrap().into_owned();
            let mut bytes = String::new();
            entry.read_to_string(&mut bytes).unwrap();
            (name, bytes)
        })
        .collect();
    assert_eq!(
        entries,
        [
            ("old.txt".into(), "after".into()),
            ("kept.txt".into(), "untouched".into()),
            ("new.txt".into(), "added".into())
        ]
    );
}

#[cfg(unix)]
#[test]
#[ignore = "requires system gzip and tar"]
fn system_tools_read_a_published_nested_batch() {
    use std::{fs, process::Command};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("release.tar.gz");
    fs::write(&path, gzip(&sample_tar())).unwrap();
    let mut tx = Loader::from_path(&path).edit().unwrap();
    let mut child = tx.container("release.tar").unwrap();
    child.replace("old.txt", b"after").unwrap();
    child.add("new.txt", b"added").unwrap();
    #[cfg(target_os = "linux")]
    tx.commit().unwrap();
    #[cfg(not(target_os = "linux"))]
    fs::write(&path, tx.commit_bytes().unwrap()).unwrap();
    assert!(
        Command::new("gzip")
            .arg("-t")
            .arg(&path)
            .status()
            .unwrap()
            .success()
    );
    for (name, expected) in [
        ("old.txt", "after"),
        ("new.txt", "added"),
        ("kept.txt", "untouched"),
    ] {
        let result = Command::new("tar")
            .arg("-xzOf")
            .arg(&path)
            .arg(name)
            .output()
            .unwrap();
        assert!(result.status.success());
        assert_eq!(result.stdout, expected.as_bytes());
    }
}
