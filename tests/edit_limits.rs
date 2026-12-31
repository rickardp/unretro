//! Transaction-wide archive writer limits.
#![cfg(all(feature = "edit", feature = "common"))]

use std::io::{Cursor, Write};
use unretro::{EditErrorKind, EditLimits, Error, Loader};
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

fn zip(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    for &(name, data) in files {
        writer
            .start_file(
                name,
                SimpleFileOptions::default().compression_method(CompressionMethod::Deflated),
            )
            .unwrap();
        writer.write_all(data).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

fn limited<T>(result: unretro::Result<T>) {
    assert!(matches!(result, Err(Error::Edit(e)) if e.kind == EditErrorKind::ResourceLimit));
}

#[test]
fn root_and_index_limits_apply_before_staging() {
    let root = zip(&[("one", b""), ("two", b"")]);
    for limits in [
        {
            let mut limits = EditLimits::default();
            limits.max_input_bytes = root.len() as u64 - 1;
            limits
        },
        {
            let mut limits = EditLimits::default();
            limits.max_members = 1;
            limits
        },
        {
            let mut limits = EditLimits::default();
            limits.max_name_bytes = 5;
            limits
        },
    ] {
        limited(Loader::from_bytes(root.clone(), "outer.zip").edit_with_limits(limits));
    }
}

#[test]
fn decoded_and_staged_bytes_share_one_allowance() {
    let child = zip(&[("record", &[7; 100])]);
    let root = zip(&[("first", &child), ("second", &child), ("unrelated", b"")]);
    let limits = {
        let mut limits = EditLimits::default();
        limits.max_retained_bytes = child.len() as u64 * 2 - 1;
        limits
    };
    let mut tx = Loader::from_bytes(root, "outer.zip")
        .edit_with_limits(limits)
        .unwrap();
    tx.container("first").unwrap();
    limited(tx.container("second"));
    // A failed attempt to enter another child leaves the shared budget usable.
    tx.replace("unrelated", b"ok").unwrap();
    let bytes = tx.commit_bytes().unwrap();
    let archive = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    assert_eq!(archive.len(), 3);
}

#[test]
fn rejected_payload_capacity_does_not_stage_a_name() {
    let mut tx = Loader::from_bytes(zip(&[]), "root.zip")
        .edit_with_limits({
            let mut limits = EditLimits::default();
            limits.max_retained_bytes = 8;
            limits
        })
        .unwrap();
    let mut input = Vec::with_capacity(4096);
    input.push(1);
    limited(tx.add("new", input));
    tx.add("new", [1; 8]).unwrap();
    limited(tx.add("more", [1]));
}

#[test]
fn nested_encoding_consumes_the_commit_wide_allowance() {
    let original = zip(&[("child", &zip(&[("x", b"old")]))]);
    let stage = |limits| {
        let mut tx = Loader::from_bytes(original.clone(), "root.zip")
            .edit_with_limits(limits)
            .unwrap();
        tx.container("child")
            .unwrap()
            .replace("x", [0u8; 8192])
            .unwrap();
        tx
    };
    let length = stage(EditLimits::default()).commit_bytes().unwrap().len();
    let Err(Error::Edit(err)) = stage({
        let mut limits = EditLimits::default();
        limits.max_output_bytes = 1;
        limits
    })
    .commit_bytes() else {
        panic!("expected the child archive to exceed the output limit")
    };
    assert_eq!(err.kind, EditErrorKind::ResourceLimit);
    assert_eq!(err.path, "child");
    assert_eq!(err.containers, ["root.zip"]);
    // Both archives individually fit. Writing both exceeds the aggregate allowance.
    limited(
        stage({
            let mut limits = EditLimits::default();
            limits.max_output_bytes = length as u64;
            limits
        })
        .commit_bytes(),
    );
}

#[cfg(feature = "dos")]
#[test]
fn a_nested_solid_archive_shares_the_allowances() {
    let source = include_bytes!("../testdata/7z/solid-on.7z");
    let mut paths = Vec::new();
    Loader::from_bytes(source.to_vec(), "solid.7z")
        .with_max_depth(1)
        .visit(unretro::EntryType::All, |entry| {
            paths.push(entry.path["solid.7z/".len()..].to_owned());
            Ok(unretro::VisitAction::Handled)
        })
        .unwrap();
    let root = zip(&[("solid.7z", source), ("beside", b"")]);
    let stage = |limits| {
        let mut tx = Loader::from_bytes(root.clone(), "root.zip").edit_with_limits(limits)?;
        let mut child = tx.container("solid.7z")?;
        child.replace(&paths[0], [7; 2000])?;
        tx.commit_bytes()
    };
    let length = stage(EditLimits::default()).unwrap().len();
    let mut limits = EditLimits::default();
    limits.max_output_bytes = length as u64;
    limited(stage(limits));
    let mut limits = EditLimits::default();
    limits.max_members = 2 + paths.len();
    limits.max_name_bytes = 1 << 10;
    stage(limits).unwrap();
    limits.max_members -= 1;
    limited(stage(limits));
    let mut limits = EditLimits::default();
    limits.max_retained_bytes = source.len() as u64 + 1000;
    limited(stage(limits));
}

#[test]
fn spilled_siblings_reopen_with_distinct_payloads_and_valid_checksums() {
    use std::io::Read;
    let child = zip(&[("leaf", b"old")]);
    let source = zip(&[("first.zip", &child), ("second.zip", &child)]);
    let mut tx = Loader::from_bytes(source, "outer.zip").edit().unwrap();
    for (name, value) in [("first.zip", 1), ("second.zip", 2)] {
        tx.container(name)
            .unwrap()
            .replace("leaf", vec![value; 128 * 1024])
            .unwrap();
    }
    let mut outer = zip::ZipArchive::new(Cursor::new(tx.commit_bytes().unwrap())).unwrap();
    for (name, value) in [("first.zip", 1), ("second.zip", 2)] {
        let mut archive = Vec::new();
        outer
            .by_name(name)
            .unwrap()
            .read_to_end(&mut archive)
            .unwrap();
        let mut child = zip::ZipArchive::new(Cursor::new(archive)).unwrap();
        let mut bytes = Vec::new();
        child
            .by_name("leaf")
            .unwrap()
            .read_to_end(&mut bytes)
            .unwrap();
        assert_eq!(bytes, vec![value; 128 * 1024]);
    }
}

#[test]
fn clean_byte_export_reuses_the_root_snapshot() {
    let source = zip(&[("child.zip", &zip(&[]))]);
    let ptr = source.as_ptr();
    let mut tx = Loader::from_bytes(source, "outer.zip").edit().unwrap();
    tx.container("child.zip").unwrap();
    let unchanged = tx.commit_bytes().unwrap();
    assert_eq!(unchanged.as_ptr(), ptr);
}

#[test]
fn replacing_an_inspected_child_reuses_its_allowance() {
    let child = zip(&[("data", b"original")]);
    let root = zip(&[("child", &child)]);
    let mut tx = Loader::from_bytes(root, "root.zip")
        .edit_with_limits({
            let mut limits = EditLimits::default();
            limits.max_retained_bytes = child.len() as u64;
            limits
        })
        .unwrap();
    tx.container("child").unwrap();
    limited(tx.replace("child", vec![1; child.len() + 1]));
    tx.container("child").unwrap();
    tx.replace("child", vec![2; child.len()]).unwrap();
    assert!(tx.commit_bytes().is_ok());
}

#[test]
fn nested_context_uses_the_indexed_name_and_root_limits_identify_the_source() {
    let bytes = zip(&[("inner", &zip(&[]))]);
    let mut tx = Loader::from_bytes(bytes.clone(), "root.zip")
        .edit()
        .unwrap();
    let mut child = tx.container("./././inner").unwrap();
    let Error::Edit(err) = child.replace("missing", []).unwrap_err() else {
        panic!()
    };
    assert_eq!(err.containers, ["root.zip", "inner"]);

    let limits = {
        let mut limits = EditLimits::default();
        limits.max_output_bytes = 1;
        limits
    };
    let err = Loader::from_bytes(bytes.clone(), "root.zip")
        .edit_with_limits(limits)
        .unwrap()
        .commit_bytes()
        .unwrap_err();
    assert_eq!(err.path(), Some("root.zip"));
    let limits = {
        let mut limits = EditLimits::default();
        limits.max_input_bytes = 1;
        limits
    };
    assert!(
        matches!(Loader::from_bytes(bytes,"root.zip").edit_with_limits(limits), Err(Error::Edit(e)) if e.path == "root.zip")
    );
}

#[cfg(not(target_os = "linux"))]
#[test]
fn directory_edit_is_unsupported_publication() {
    let dir = tempfile::tempdir().unwrap();
    let result = Loader::from_path(dir.path()).edit();
    assert!(
        matches!(result, Err(Error::Edit(e)) if e.kind == EditErrorKind::UnsupportedPublication)
    );
}
