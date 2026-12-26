//! Whole-file TAR and ZIP transactions verified with independent archive readers.
#![cfg(all(feature = "edit", feature = "common"))]

use std::io::{Cursor, Read, Write};

use unretro::Loader;
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

fn tar_files(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut builder = tar::Builder::new(Vec::new());
    for &(path, data) in files {
        let mut header = tar::Header::new_ustar();
        header.set_mode(0o640);
        header.set_uid(42);
        header.set_gid(17);
        header.set_mtime(12345);
        header.set_size(data.len() as u64);
        builder.append_data(&mut header, path, data).unwrap();
    }
    builder.into_inner().unwrap()
}

fn zip_files(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    writer.set_comment("fixture comment");
    for &(path, data) in files {
        writer
            .start_file(
                path,
                SimpleFileOptions::default()
                    .compression_method(CompressionMethod::Deflated)
                    .unix_permissions(0o640),
            )
            .unwrap();
        writer.write_all(data).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

fn tar_member(bytes: &[u8], path: &str) -> (Vec<u8>, tar::Header) {
    let mut archive = tar::Archive::new(bytes);
    let mut file = archive
        .entries()
        .unwrap()
        .map(Result::unwrap)
        .find(|file| file.path().unwrap().to_str() == Some(path))
        .unwrap();
    let mut payload = Vec::new();
    file.read_to_end(&mut payload).unwrap();
    (payload, file.header().clone())
}

fn zip_member(bytes: &[u8], path: &str) -> Vec<u8> {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut payload = Vec::new();
    archive
        .by_name(path)
        .unwrap()
        .read_to_end(&mut payload)
        .unwrap();
    payload
}

fn compressed_member(bytes: &[u8], index: usize) -> Vec<u8> {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut raw = archive.by_index_raw(index).unwrap();
    let mut payload = Vec::new();
    raw.read_to_end(&mut payload).unwrap();
    payload
}

#[test]
fn zip_in_tar_round_trip_preserves_untouched_compressed_members() {
    let original_zip = zip_files(&[("README", b"short"), ("unchanged", &[77; 4096])]);
    let original = tar_files(&[("dir/inner.zip", &original_zip), ("outer", b"old")]);
    let mut tx = Loader::from_bytes(original, "bundle.tar").edit().unwrap();
    let mut inner = tx.container("dir/inner.zip").unwrap();
    inner.replace("README", b"longer replacement").unwrap();
    inner.add("new/empty", []).unwrap();
    tx.replace("outer", b"larger outer").unwrap();
    tx.add("added", [5; 1000]).unwrap();
    let result = tx.commit_bytes().unwrap();

    let (edited_zip, header) = tar_member(&result, "dir/inner.zip");
    assert_eq!(header.size().unwrap(), edited_zip.len() as u64);
    assert_eq!(header.mode().unwrap(), 0o640);
    assert_eq!(header.mtime().unwrap(), 12345);
    assert_eq!(header.uid().unwrap(), 42);
    assert_eq!(header.gid().unwrap(), 17);
    assert_eq!(tar_member(&result, "added").0, [5; 1000]);
    assert_eq!(tar_member(&result, "outer").0, b"larger outer");
    assert_eq!(zip_member(&edited_zip, "README"), b"longer replacement");
    let mut zip = ZipArchive::new(Cursor::new(&edited_zip)).unwrap();
    assert_eq!(
        zip.by_name("README").unwrap().compression(),
        CompressionMethod::Deflated
    );
    assert_eq!(
        zip.by_name("new/empty").unwrap().compression(),
        CompressionMethod::Stored
    );
    let mut second = Loader::from_bytes(edited_zip.clone(), "again.zip")
        .edit()
        .unwrap();
    second.replace("new/empty", b"still stored").unwrap();
    let mut result = ZipArchive::new(Cursor::new(second.commit_bytes().unwrap())).unwrap();
    assert_eq!(
        result.by_name("new/empty").unwrap().compression(),
        CompressionMethod::Stored
    );
    assert!(zip_member(&edited_zip, "new/empty").is_empty());
    assert_eq!(zip_member(&edited_zip, "unchanged"), [77; 4096]);
    assert_eq!(
        compressed_member(&original_zip, 1),
        compressed_member(&edited_zip, 1)
    );
    assert_eq!(
        ZipArchive::new(Cursor::new(edited_zip)).unwrap().comment(),
        b"fixture comment"
    );
}

#[cfg(feature = "game")]
#[test]
fn zip_tar_pak_transaction() {
    let empty_pak = b"PACK\x0c\0\0\0\0\0\0\0";
    let nested_tar = tar_files(&[("game.pak", empty_pak), ("maps/keep", b"untouched")]);
    let root = zip_files(&[("pack.tar", &nested_tar)]);
    let mut tx = Loader::from_bytes(root, "game.zip").edit().unwrap();
    let mut tar = tx.container("pack.tar").unwrap();
    tar.container("game.pak")
        .unwrap()
        .add("demo", b"abc")
        .unwrap();
    tar.add("map", b"new").unwrap();
    let edited = tx.commit_bytes().unwrap();

    let tar = zip_member(&edited, "pack.tar");
    assert_eq!(tar_member(&tar, "maps/keep").0, b"untouched");
    assert_eq!(tar_member(&tar, "map").0, b"new");
    let pak = tar_member(&tar, "game.pak").0;
    assert_eq!(&pak[..4], b"PACK");
    let directory = u32::from_le_bytes(pak[4..8].try_into().unwrap()) as usize;
    assert_eq!(&pak[directory..directory + 5], b"demo\0");
    let offset =
        u32::from_le_bytes(pak[directory + 56..directory + 60].try_into().unwrap()) as usize;
    assert_eq!(&pak[offset..offset + 3], b"abc");
}

#[test]
fn conflicts_do_not_stage_partial_changes() {
    for (name, bytes) in [
        (
            "root.tar",
            tar_files(&[("child", &zip_files(&[("a", b"1")]))]),
        ),
        (
            "root.zip",
            zip_files(&[("child", &tar_files(&[("a", b"1")]))]),
        ),
    ] {
        let mut tx = Loader::from_bytes(bytes.clone(), name).edit().unwrap();
        assert!(tx.add("child", []).is_err());
        assert!(tx.replace("missing", []).is_err());
        assert!(tx.add("../bad", []).is_err());
        assert_eq!(tx.commit_bytes().unwrap(), bytes);

        let mut tx = Loader::from_bytes(bytes, name).edit().unwrap();
        tx.container("child")
            .unwrap()
            .replace("a", b"accepted")
            .unwrap();
        assert!(tx.replace("child", b"overlap").is_err());
        assert!(
            tx.container("child")
                .unwrap()
                .replace("a", b"duplicate")
                .is_err()
        );
        let edited = tx.commit_bytes().unwrap();
        let value = if name.ends_with(".tar") {
            zip_member(&tar_member(&edited, "child").0, "a")
        } else {
            tar_member(&zip_member(&edited, "child"), "a").0
        };
        assert_eq!(value, b"accepted");
    }
}

#[cfg(target_os = "linux")]
#[test]
fn linux_path_commit_and_abort_for_both_roots() {
    use std::fs;
    let dir = std::path::Path::new("/dev/shm")
        .join(format!("unretro-common-edit-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    for (name, original) in [
        ("root.tar", tar_files(&[("old", b"before")])),
        ("root.zip", zip_files(&[("old", b"before")])),
    ] {
        let path = dir.join(name);
        fs::write(&path, &original).unwrap();
        let mut reader = fs::File::open(&path).unwrap();
        let mut aborted = Loader::from_path(&path).edit().unwrap();
        aborted.add("discarded", b"unused").unwrap();
        drop(aborted);
        assert_eq!(fs::read(&path).unwrap(), original);

        let mut tx = Loader::from_path(&path).edit().unwrap();
        tx.replace("old", b"after").unwrap();
        tx.add("new", b"added").unwrap();
        assert_eq!(fs::read(&path).unwrap(), original);
        tx.commit().unwrap();
        let mut held = Vec::new();
        reader.read_to_end(&mut held).unwrap();
        assert_eq!(held, original);

        let result = fs::read(&path).unwrap();
        for (member, expected) in [("old", b"after"), ("new", b"added")] {
            let bytes = if name.ends_with(".tar") {
                tar_member(&result, member).0
            } else {
                zip_member(&result, member)
            };
            assert_eq!(bytes, expected);
        }
        fs::remove_file(path).unwrap();
    }
    fs::remove_dir(dir).unwrap();
}

#[test]
fn empty_archives_accept_distinct_case_sensitive_names() {
    for (name, source) in [("empty.tar", tar_files(&[])), ("empty.zip", zip_files(&[]))] {
        let mut tx = Loader::from_bytes(source, name).edit().unwrap();
        tx.add("Music", b"upper").unwrap();
        tx.add("music", b"lower").unwrap();
        let edited = tx.commit_bytes().unwrap();
        for (member, expected) in [("Music", b"upper"), ("music", b"lower")] {
            let data = if name.ends_with(".tar") {
                tar_member(&edited, member).0
            } else {
                zip_member(&edited, member)
            };
            assert_eq!(data, expected);
        }
    }
}

#[test]
fn failed_publication_returns_staged_transaction() {
    let bytes = zip_files(&[("notes", b"old")]);
    let mut tx = Loader::from_bytes(bytes, "notes.zip").edit().unwrap();
    tx.replace("notes", b"new").unwrap();
    let (cause, tx) = tx.commit().unwrap_err().into_parts();
    let tx = tx.expect("unpublished edits");
    assert!(
        matches!(cause, unretro::Error::Edit(e) if e.kind == unretro::EditErrorKind::UnsupportedPublication)
    );
    assert_eq!(zip_member(&tx.commit_bytes().unwrap(), "notes"), b"new");
}

#[test]
fn nested_edit_errors_identify_the_archive_chain() {
    let bytes = zip_files(&[("assets.tar", &tar_files(&[("map", b"old")]))]);
    let mut tx = Loader::from_bytes(bytes, "release.zip").edit().unwrap();
    let mut inner = tx.container("assets.tar").unwrap();
    let error = inner.replace("absent", []).unwrap_err();
    let unretro::Error::Edit(error) = error else {
        panic!("expected a typed edit error");
    };
    assert_eq!(error.kind, unretro::EditErrorKind::NotFound);
    assert_eq!(error.containers, ["release.zip", "assets.tar"]);
    assert_eq!(error.path, "absent");
    inner.replace("map", b"modified").unwrap();
    assert!(
        matches!(inner.replace("map", b"again"), Err(unretro::Error::Edit(e)) if e.kind == unretro::EditErrorKind::Conflict)
    );
}

#[test]
fn tar_additions_respect_the_extraction_namespace() {
    let mut builder = tar::Builder::new(Vec::new());
    for (path, kind) in [
        ("./", tar::EntryType::Directory),
        ("./readme", tar::EntryType::Regular),
        ("./assets/icon", tar::EntryType::Regular),
        ("lib", tar::EntryType::Symlink),
        ("has:colon", tar::EntryType::Regular),
        ("legacy", tar::EntryType::Directory),
    ] {
        let mut header = tar::Header::new_ustar();
        header.as_mut_bytes()[..path.len()].copy_from_slice(path.as_bytes());
        if kind.is_symlink() {
            header.set_link_name("assets").unwrap();
        }
        header.set_entry_type(kind);
        header.set_mode(0o755);
        header.set_size(0);
        header.set_cksum();
        builder.append(&header, &[][..]).unwrap();
    }
    let mut tx = Loader::from_bytes(builder.into_inner().unwrap(), "root.tar")
        .edit()
        .unwrap();
    for path in ["readme", "assets", "readme/child", "lib/child", "has_colon"] {
        assert!(tx.add(path, []).is_err(), "{path}");
    }
    assert!(tx.replace("has_colon", []).is_err());
    tx.replace("readme", b"new").unwrap();
    tx.add("legacy/new", []).unwrap();
    assert!(tx.add("legacy/new/child", []).is_err());
    tx.add("implicit/child", []).unwrap();
    assert!(tx.add("implicit", []).is_err());
    let result = tx.commit_bytes().unwrap();
    let mut archive = tar::Archive::new(&result[..]);
    let mut readmes = 0;
    for entry in archive.entries().unwrap() {
        let mut entry = entry.unwrap();
        if entry.header().path_bytes().as_ref() == b"./readme" {
            let mut data = Vec::new();
            entry.read_to_end(&mut data).unwrap();
            assert_eq!(data, b"new");
            readmes += 1;
        }
    }
    assert_eq!(readmes, 1);
}

#[test]
fn traversal_visits_added_empty_files_in_all_writable_formats() {
    let archives = [
        ("archive.tar", tar_files(&[])),
        ("archive.zip", zip_files(&[])),
        #[cfg(feature = "game")]
        ("archive.pak", b"PACK\x0c\0\0\0\0\0\0\0".to_vec()),
    ];
    for (name, bytes) in archives {
        let mut tx = Loader::from_bytes(bytes, name).edit().unwrap();
        tx.add("empty", []).unwrap();
        let mut paths = Vec::new();
        Loader::from_bytes(tx.commit_bytes().unwrap(), name)
            .visit(unretro::EntryType::Leaves, |entry| {
                assert!(entry.data.is_empty());
                paths.push(entry.relative_path().to_owned());
                Ok(unretro::VisitAction::Continue)
            })
            .unwrap();
        assert_eq!(paths, ["empty"], "{name}");
    }
}

#[test]
fn read_add_replace_and_delete_across_three_levels_in_one_commit() {
    let inner = zip_files(&[("change", b"old"), ("remove", b"old"), ("keep", b"keep")]);
    let middle = tar_files(&[("dir/inner.zip", &inner), ("remove", b"middle")]);
    let source = zip_files(&[("middle.tar", &middle), ("remove", b"root")]);
    let mut tx = Loader::from_bytes(source, "root.zip").edit().unwrap();
    tx.delete("remove").unwrap();
    tx.add("added", b"root").unwrap();
    assert_eq!(tx.read("added").unwrap(), b"root");
    let mut nested = tx.container_at(&["middle.tar", "dir/inner.zip"]).unwrap();
    assert_eq!(nested.read("change").unwrap(), b"old");
    nested.replace("change", b"new").unwrap();
    nested.add("added", b"deep").unwrap();
    nested.delete("remove").unwrap();
    assert!(nested.read("remove").is_err());
    assert_eq!(nested.read("change").unwrap(), b"new");
    assert!(tx.delete("middle.tar").is_err());
    tx.container("middle.tar")
        .unwrap()
        .delete("remove")
        .unwrap();
    let staged = tx.read("middle.tar").unwrap();
    let result = tx.commit_bytes().unwrap();
    assert!(
        ZipArchive::new(Cursor::new(&result))
            .unwrap()
            .by_name("remove")
            .is_err()
    );
    assert_eq!(zip_member(&result, "added"), b"root");
    let middle = zip_member(&result, "middle.tar");
    assert_eq!(middle, staged);
    assert_eq!(tar::Archive::new(&middle[..]).entries().unwrap().count(), 1);
    let (deep, _) = tar_member(&middle, "dir/inner.zip");
    assert_eq!(zip_member(&deep, "added"), b"deep");
    assert_eq!(zip_member(&deep, "change"), b"new");
    assert_eq!(zip_member(&deep, "keep"), b"keep");
    assert!(
        ZipArchive::new(Cursor::new(&deep))
            .unwrap()
            .by_name("remove")
            .is_err()
    );
}

#[test]
fn delete_replace_and_add_across_two_nested_zip_directories_and_tar() {
    let inner = zip_files(&[
        ("gone", b"remove"),
        ("keep", b"original"),
        ("untouched", b"same"),
    ]);
    let middle = tar_files(&[("in.zip", &inner), ("remove.txt", b"x")]);
    let outer = zip_files(&[("tree.tar", &middle), ("root.txt", b"x")]);
    let mut tx = Loader::from_bytes(outer, "outer.zip").edit().unwrap();
    tx.delete("root.txt").unwrap();
    let mut mid = tx.container("tree.tar").unwrap();
    mid.delete("remove.txt").unwrap();
    mid.add("tar-add", b"created").unwrap();
    let mut leaf = mid.container("in.zip").unwrap();
    leaf.delete("gone").unwrap();
    leaf.replace("keep", b"updated").unwrap();
    leaf.add("zip-add", b"new").unwrap();
    let out = tx.commit_bytes().unwrap();
    assert_eq!(ZipArchive::new(Cursor::new(&out)).unwrap().len(), 1);
    let tar = zip_member(&out, "tree.tar");
    let names = tar::Archive::new(tar.as_slice())
        .entries()
        .unwrap()
        .map(|e| e.unwrap().path().unwrap().into_owned())
        .collect::<Vec<_>>();
    assert_eq!(names, ["in.zip", "tar-add"].map(std::path::PathBuf::from));
    let (zip, _) = tar_member(&tar, "in.zip");
    assert_eq!(
        ZipArchive::new(Cursor::new(&zip))
            .unwrap()
            .file_names()
            .collect::<std::collections::BTreeSet<_>>(),
        ["keep", "untouched", "zip-add"].into_iter().collect()
    );
    assert_eq!(zip_member(&zip, "keep"), b"updated");
    assert_eq!(zip_member(&zip, "zip-add"), b"new");
    assert_eq!(zip_member(&zip, "untouched"), b"same");
}
