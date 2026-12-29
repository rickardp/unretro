//! Empty folders added to and removed from ZIP and TAR, checked with
//! independent archive readers.
#![cfg(all(feature = "edit", feature = "common"))]

use std::io::{Cursor, Write};
use std::path::Path;
use std::process::Command;

use unretro::{EditErrorKind, EditLimits, EditTransaction, EntryType, Error, Loader, VisitAction};
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

type Files<'a> = &'a [(&'a str, &'a [u8])];

// Names that end in a slash are folders.
fn zip(members: Files<'_>) -> Vec<u8> {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    writer.set_comment("fixture comment");
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    for &(name, data) in members {
        if name.ends_with('/') {
            writer.add_directory(name, options).unwrap();
        } else {
            writer.start_file(name, options).unwrap();
            writer.write_all(data).unwrap();
        }
    }
    writer.finish().unwrap().into_inner()
}

fn tar_record(name: &str, kind: tar::EntryType, link: &str, data: &[u8]) -> Vec<u8> {
    let mut header = tar::Header::new_ustar();
    header.as_mut_bytes()[..name.len()].copy_from_slice(name.as_bytes());
    header.as_mut_bytes()[157..157 + link.len()].copy_from_slice(link.as_bytes());
    header.set_entry_type(kind);
    header.set_size(data.len() as u64);
    header.set_mode(0o750);
    header.set_cksum();
    let mut out = header.as_bytes().to_vec();
    out.extend_from_slice(data);
    out.resize(out.len().next_multiple_of(512), 0);
    out
}

fn tar_of(records: &[Vec<u8>]) -> Vec<u8> {
    let mut out = records.concat();
    out.resize(out.len() + 1024, 0);
    out
}

fn tar(members: Files<'_>) -> Vec<u8> {
    let records: Vec<_> = members
        .iter()
        .map(|&(name, data)| {
            let kind = if name.ends_with('/') {
                tar::EntryType::Directory
            } else {
                tar::EntryType::Regular
            };
            tar_record(name, kind, "", data)
        })
        .collect();
    tar_of(&records)
}

fn both(members: Files<'_>) -> [(&'static str, Vec<u8>); 2] {
    [("a.zip", zip(members)), ("a.tar", tar(members))]
}

fn edit(bytes: &[u8], name: &str) -> EditTransaction {
    Loader::from_bytes(bytes.to_vec(), name).edit().unwrap()
}

#[track_caller]
fn kind(result: unretro::Result<()>) -> EditErrorKind {
    match result.unwrap_err() {
        Error::Edit(err) => err.kind,
        other => panic!("{other}"),
    }
}

// Stored names in archive order.
fn names(bytes: &[u8], name: &str) -> Vec<String> {
    if name.ends_with(".tar") {
        let mut archive = tar::Archive::new(bytes);
        let entries = archive.entries().unwrap();
        entries
            .map(|e| String::from_utf8(e.unwrap().path_bytes().into_owned()).unwrap())
            .collect()
    } else {
        let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
        (0..archive.len())
            .map(|i| archive.by_index(i).unwrap().name().to_owned())
            .collect()
    }
}

fn empty_folders(bytes: &[u8], name: &str) -> Vec<String> {
    let report = Loader::from_bytes(bytes.to_vec(), name)
        .visit_with_report(EntryType::Leaves, |_| Ok(VisitAction::Continue))
        .unwrap();
    assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
    let mut folders: Vec<_> = report
        .empty_directories
        .iter()
        .map(|path| path.strip_prefix(&format!("{name}/")).unwrap().to_owned())
        .collect();
    folders.sort();
    folders
}

#[test]
fn a_new_folder_is_staged_written_and_reported() {
    for (name, source) in both(&[("keep", b"untouched"), ("docs/readme", b"text")]) {
        let mut tx = edit(&source, name);
        tx.add_directory("hollow").unwrap();
        tx.add_directory("docs/new/deep").unwrap();
        tx.add_directory("used").unwrap();
        tx.add("used/file", b"data").unwrap();
        tx.add_directory("used/sub").unwrap();
        // Read, replace and enter want a file.
        assert!(matches!(tx.read("hollow"), Err(Error::Edit(e))
            if e.kind == EditErrorKind::UnsupportedMember));
        assert_eq!(
            kind(tx.replace("hollow", b"x")),
            EditErrorKind::UnsupportedMember
        );
        assert_eq!(
            kind(tx.set_attributes("hollow", &unretro::FileAttributes::new().with_mode(0o700))),
            EditErrorKind::UnsupportedMember
        );
        assert_eq!(
            kind(tx.container("hollow").map(|_| ())),
            EditErrorKind::UnsupportedMember
        );
        let out = tx.commit_bytes().unwrap();
        assert_eq!(
            names(&out, name),
            [
                "keep",
                "docs/readme",
                "hollow/",
                "docs/new/deep/",
                "used/",
                "used/file",
                "used/sub/"
            ],
            "{name}"
        );
        assert_eq!(
            empty_folders(&out, name),
            ["docs/new/deep", "hollow", "used/sub"]
        );
        // The old records come first and are the same bytes.
        let records = if name.ends_with(".tar") {
            source.len() - 1024
        } else {
            source.windows(4).position(|w| w == b"PK\x01\x02").unwrap()
        };
        assert_eq!(out[..records], source[..records], "{name}");

        // The folder can be edited like any other afterwards.
        let mut tx = edit(&out, name);
        tx.delete("hollow").unwrap();
        tx.add("docs/new/deep/file", b"x").unwrap();
        let out = tx.commit_bytes().unwrap();
        assert_eq!(empty_folders(&out, name), ["used/sub"]);
    }
}

#[test]
fn new_folder_records_have_the_usual_fields() {
    let mut tx = edit(&zip(&[]), "a.zip");
    tx.add_directory("høllow").unwrap();
    let out = tx.commit_bytes().unwrap();
    let mut archive = ZipArchive::new(Cursor::new(&out)).unwrap();
    let folder = archive.by_index(0).unwrap();
    assert_eq!(folder.name(), "høllow/");
    assert!(folder.is_dir());
    assert_eq!(folder.unix_mode(), Some(0o040755));
    assert_eq!((folder.size(), folder.compressed_size()), (0, 0));
    assert_eq!(folder.compression(), CompressionMethod::Stored);
    let central = out.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
    assert_eq!(out[central + 38], 0x10);

    // In the name field, split with the prefix, and in a pax header.
    let long = "n".repeat(99);
    let split = format!("{}/{long}", "p".repeat(120));
    for path in [
        "hollow".to_owned(),
        long,
        split,
        "x".repeat(100),
        "x".repeat(120),
        format!("{}/end", "ü".repeat(200)),
    ] {
        let mut tx = edit(&tar(&[]), "a.tar");
        tx.add_directory(&path).unwrap();
        let out = tx.commit_bytes().unwrap();
        let mut archive = tar::Archive::new(&out[..]);
        let entries: Vec<_> = archive.entries().unwrap().map(Result::unwrap).collect();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].path_bytes(), format!("{path}/").as_bytes());
        let header = entries[0].header();
        assert_eq!(header.entry_type(), tar::EntryType::Directory);
        assert_eq!(header.mode().unwrap(), 0o755);
        assert_eq!(header.size().unwrap(), 0);
        assert_eq!(header.mtime().unwrap(), 0);
        assert_ne!(header.as_bytes()[0], 0, "{path}");
        assert_eq!(empty_folders(&out, "a.tar"), [path]);
    }
}

#[test]
fn a_new_folder_needs_a_free_valid_name() {
    for (name, source) in both(&[
        ("file", b"x"),
        ("stored/", b""),
        ("implied/member", b"x"),
        ("a:b/", b""),
    ]) {
        let mut tx = edit(&source, name);
        for path in ["file", "stored", "implied", "a_b"] {
            assert_eq!(
                kind(tx.add_directory(path)),
                EditErrorKind::AlreadyExists,
                "{path}"
            );
        }
        assert_eq!(
            kind(tx.add_directory("file/below")),
            EditErrorKind::Conflict
        );
        for path in ["", "/", "new/", "/new", "./new", "a//b", "../new", "new/."] {
            assert_eq!(
                kind(tx.add_directory(path)),
                EditErrorKind::InvalidPath,
                "{path}"
            );
        }
        assert_eq!(tx.commit_bytes().unwrap(), source);

        // Staged members take their names too, and stay staged.
        let mut tx = edit(&source, name);
        tx.add_directory("new").unwrap();
        tx.add("staged/file", b"x").unwrap();
        for path in ["new", "staged"] {
            assert_eq!(kind(tx.add_directory(path)), EditErrorKind::AlreadyExists);
            assert_eq!(kind(tx.add(path, b"x")), EditErrorKind::AlreadyExists);
        }
        assert_eq!(
            kind(tx.add_directory("staged/file/x")),
            EditErrorKind::Conflict
        );
        assert_eq!(kind(tx.delete("new")), EditErrorKind::Conflict);
        // As after deleting a file, the name is free after the commit.
        tx.delete("stored").unwrap();
        tx.delete("file").unwrap();
        for path in ["stored", "file"] {
            assert_eq!(kind(tx.add_directory(path)), EditErrorKind::AlreadyExists);
            assert_eq!(
                kind(tx.add(&format!("{path}/x"), b"x")),
                EditErrorKind::Conflict
            );
            assert_eq!(kind(tx.delete(path)), EditErrorKind::NotFound);
        }
        let out = tx.commit_bytes().unwrap();
        assert_eq!(empty_folders(&out, name), ["a_b", "new"]);
        edit(&out, name).add_directory("stored").unwrap();
    }
}

#[test]
fn only_folders_empty_in_the_staged_state_are_deleted() {
    for (name, source) in both(&[
        ("top/", b""),
        ("top/one", b"1"),
        ("top/sub/", b""),
        ("top/sub/two", b"2"),
        ("topper", b"sibling"),
        ("implied/file", b"x"),
        ("kept/", b""),
        ("odd/", b""),
        ("odd/a:b", b"cannot be addressed"),
    ]) {
        let mut tx = edit(&source, name);
        for path in ["top", "top/sub", "odd"] {
            assert_eq!(kind(tx.delete(path)), EditErrorKind::Conflict, "{path}");
        }
        assert_eq!(kind(tx.delete("implied")), EditErrorKind::UnsupportedMember);
        assert_eq!(kind(tx.delete("top/")), EditErrorKind::InvalidPath);
        assert_eq!(tx.commit_bytes().unwrap(), source);

        let mut tx = edit(&source, name);
        tx.delete("top/one").unwrap();
        tx.delete("top/sub/two").unwrap();
        // The record of the subfolder still counts.
        let Err(Error::Edit(error)) = tx.delete("top") else {
            panic!("deleted a folder with a subfolder");
        };
        assert_eq!(error.kind, EditErrorKind::Conflict);
        assert_eq!(error.path, "top");
        assert!(error.to_string().contains("not empty"), "{error}");
        tx.delete("./top/sub").unwrap();
        tx.delete("top").unwrap();
        tx.add("kept/new", b"x").unwrap();
        assert_eq!(kind(tx.delete("kept")), EditErrorKind::Conflict);
        tx.delete("implied/file").unwrap();
        assert_eq!(kind(tx.delete("implied")), EditErrorKind::UnsupportedMember);
        let out = tx.commit_bytes().unwrap();
        assert_eq!(
            names(&out, name),
            ["topper", "kept/", "odd/", "odd/a:b", "kept/new"]
        );
        assert!(empty_folders(&out, name).is_empty());

        let mut tx = edit(&out, name);
        tx.delete("kept/new").unwrap();
        let out = tx.commit_bytes().unwrap();
        assert_eq!(empty_folders(&out, name), ["kept"]);

        // A staged subfolder is content as well.
        let mut tx = edit(&out, name);
        tx.add_directory("kept/sub").unwrap();
        assert_eq!(kind(tx.delete("kept")), EditErrorKind::Conflict);
    }
}

#[test]
fn deleting_a_folder_copies_the_other_records() {
    let folder = tar_record("gone/", tar::EntryType::Directory, "", b"");
    let kept = [
        tar_record("first", tar::EntryType::Regular, "", b"1"),
        tar_record("link", tar::EntryType::Link, "gone", b""),
        tar_record("last/", tar::EntryType::Directory, "", b""),
    ];
    let mut records = kept.to_vec();
    records.insert(1, folder);
    let mut tx = edit(&tar_of(&records), "a.tar");
    tx.delete("gone").unwrap();
    assert_eq!(tx.commit_bytes().unwrap(), tar_of(&kept));

    let source = zip(&[("first", b"1"), ("gone/", b""), ("last/", b"")]);
    let mut tx = edit(&source, "a.zip");
    tx.delete("gone").unwrap();
    let out = tx.commit_bytes().unwrap();
    assert_eq!(names(&out, "a.zip"), ["first", "last/"]);
    let end = |bytes: &[u8]| {
        let at = |i: usize| {
            bytes
                .windows(4)
                .enumerate()
                .filter(|(_, w)| w == b"PK\x03\x04" || w == b"PK\x01\x02")
                .nth(i)
                .unwrap()
                .0
        };
        (at(1), at(0))
    };
    assert_eq!(out[..end(&out).0], source[..end(&source).0]);
    assert_eq!(
        ZipArchive::new(Cursor::new(out)).unwrap().comment(),
        b"fixture comment"
    );
}

#[test]
fn every_record_of_a_repeated_folder_goes() {
    let folder = |name| tar_record(name, tar::EntryType::Directory, "", b"");
    let old_style = tar_record("d/", tar::EntryType::Regular, "", b"");
    let file = |name| tar_record(name, tar::EntryType::Regular, "", b"x");
    let records = [
        folder("d/"),
        folder("./d"),
        file("d/x"),
        old_style,
        file("after"),
    ];
    let mut tx = edit(&tar_of(&records), "a.tar");
    assert_eq!(kind(tx.delete("d")), EditErrorKind::Conflict);
    tx.delete("d/x").unwrap();
    tx.delete("d").unwrap();
    assert_eq!(tx.commit_bytes().unwrap(), tar_of(&[file("after")]));

    // One of the records cannot go, so none does.
    let with_data = tar_record("d/", tar::EntryType::Regular, "", b"hidden");
    let source = tar_of(&[folder("d/"), with_data]);
    let mut tx = edit(&source, "a.tar");
    assert_eq!(kind(tx.delete("d")), EditErrorKind::UnsupportedMember);
    assert_eq!(tx.commit_bytes().unwrap(), source);

    // Is it a file or a folder?
    let source = tar_of(&[folder("d/"), file("d")]);
    let mut tx = edit(&source, "a.tar");
    assert_eq!(kind(tx.delete("d")), EditErrorKind::Ambiguous);
}

#[test]
fn a_zip_folder_record_with_contents_stays() {
    // `Zz` differs from `d/` until patched, so the writer makes a file.
    let mut source = zip(&[("Zz", b"hidden"), ("plain", b"")]);
    while let Some(at) = source.windows(2).position(|w| w == b"Zz") {
        source[at..at + 2].copy_from_slice(b"d/");
    }
    let central = source.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
    source[central + 38..central + 42].copy_from_slice(&(0o040755u32 << 16).to_le_bytes());
    let mut tx = edit(&source, "a.zip");
    assert_eq!(kind(tx.delete("d")), EditErrorKind::UnsupportedMember);
    assert_eq!(tx.commit_bytes().unwrap(), source);

    // Marked as a folder by its mode alone, which readers list as a file.
    let mut source = zip(&[("d", b""), ("plain", b"")]);
    let central = source.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
    source[central + 38..central + 42].copy_from_slice(&(0o040755u32 << 16).to_le_bytes());
    let mut tx = edit(&source, "a.zip");
    assert_eq!(kind(tx.delete("d")), EditErrorKind::UnsupportedMember);
}

#[test]
fn folders_change_in_nested_archives() {
    let inner = zip(&[("gone/", b""), ("file", b"x")]);
    let middle = tar(&[("in.zip", &inner), ("old/", b"")]);
    let outer = zip(&[("middle.tar", &middle)]);
    let mut tx = edit(&outer, "a.zip");
    let mut tar_view = tx.container("middle.tar").unwrap();
    tar_view.delete("old").unwrap();
    tar_view.add_directory("tar-new").unwrap();
    let mut zip_view = tar_view.container("in.zip").unwrap();
    zip_view.delete("gone").unwrap();
    zip_view.add_directory("zip-new").unwrap();
    let Err(Error::Edit(error)) = zip_view.add_directory("zip-new") else {
        panic!("added a folder twice");
    };
    assert_eq!(error.containers, ["a.zip", "middle.tar", "in.zip"]);
    assert_eq!(error.path, "zip-new");
    assert_eq!(
        kind(tx.replace("middle.tar", b"x")),
        EditErrorKind::Conflict
    );
    let staged = tx.read("middle.tar").unwrap();
    assert_eq!(names(&staged, "middle.tar"), ["in.zip", "tar-new/"]);
    let out = tx.commit_bytes().unwrap();
    assert_eq!(
        empty_folders(&out, "a.zip"),
        ["middle.tar/in.zip/zip-new", "middle.tar/tar-new"]
    );
}

#[test]
fn limits_apply_to_new_folders() {
    let limited = |result| assert_eq!(kind(result), EditErrorKind::ResourceLimit);
    for (name, source) in both(&[("in", b"x")]) {
        let with = |change: fn(&mut EditLimits)| {
            let mut limits = EditLimits::default();
            change(&mut limits);
            Loader::from_bytes(source.clone(), name)
                .edit_with_limits(limits)
                .unwrap()
        };
        let mut tx = with(|l| l.max_members = 2);
        tx.add_directory("d").unwrap();
        limited(tx.add_directory("e"));
        limited(tx.add("d/x", b""));
        // `a.zip`, `in` and `dd/`.
        let mut tx = with(|l| l.max_name_bytes = 10);
        limited(tx.add_directory("ddd"));
        tx.add_directory("dd").unwrap();
        limited(tx.add_directory("e"));
        assert_eq!(empty_folders(&tx.commit_bytes().unwrap(), name), ["dd"]);
        let mut tx = with(|l| l.max_output_bytes = 60);
        tx.add_directory("d").unwrap();
        limited(tx.commit_bytes().map(drop));
    }
    let longest = "n".repeat(usize::from(u16::MAX) - 1);
    let mut tx = edit(&zip(&[]), "a.zip");
    assert_eq!(
        kind(tx.add_directory(&format!("{longest}n"))),
        EditErrorKind::InvalidPath
    );
    tx.add_directory(&longest).unwrap();
    assert_eq!(names(&tx.commit_bytes().unwrap(), "a.zip")[0].len(), 65535);
}

#[test]
fn other_formats_take_no_folders() {
    let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gzip.write_all(b"text").unwrap();
    #[allow(unused_mut)] // Depends on the features.
    let mut archives = vec![("a.txt.gz", gzip.finish().unwrap())];
    #[cfg(feature = "game")]
    archives.push(("a.pak", b"PACK\x0c\0\0\0\0\0\0\0".to_vec()));
    #[cfg(feature = "amiga")]
    archives.push(("a.lha", vec![0]));
    #[cfg(feature = "dos")]
    archives.push(("a.arj", include_bytes!("../testdata/arj/m0.arj").to_vec()));
    for (name, source) in archives {
        let mut tx = edit(&source, name);
        assert_eq!(
            kind(tx.add_directory("new")),
            EditErrorKind::UnsupportedMember,
            "{name}"
        );
        assert_eq!(tx.commit_bytes().unwrap(), source);
    }
}

#[cfg(feature = "macintosh")]
#[test]
fn a_folder_is_not_parted_from_its_appledouble_file() {
    let mut double = 0x0005_1607u32.to_be_bytes().to_vec();
    double.extend(0x0002_0000u32.to_be_bytes());
    double.extend([0; 16]);
    double.extend([0, 1, 0, 0, 0, 9, 0, 0, 0, 38, 0, 0, 0, 32]);
    double.extend([0; 32]);
    for sidecar in ["._d", "__MACOSX/._d"] {
        for (name, source) in both(&[(sidecar, &double), ("d/", b"")]) {
            let mut tx = edit(&source, name);
            assert_eq!(kind(tx.delete("d")), EditErrorKind::Conflict, "{sidecar}");
            tx.delete(sidecar).unwrap();
            tx.delete("d").unwrap();
            assert!(names(&tx.commit_bytes().unwrap(), name).is_empty());
        }
        for (name, source) in both(&[(sidecar, &double)]) {
            // It may describe something else that is gone.
            let mut tx = edit(&source, name);
            assert_eq!(kind(tx.add_directory("d")), EditErrorKind::Conflict);
            tx.delete(sidecar).unwrap();
            tx.add_directory("d").unwrap();
            assert_eq!(names(&tx.commit_bytes().unwrap(), name), ["d/"]);
        }
    }
    // A file with such a name, or the companion of a file.
    for (name, source) in both(&[
        ("._d", b"notes"),
        ("d/", b""),
        ("E", b"x"),
        ("._E", &double),
    ]) {
        let mut tx = edit(&source, name);
        tx.delete("d").unwrap();
        tx.add_directory("e").unwrap();
        let out = tx.commit_bytes().unwrap();
        assert_eq!(names(&out, name), ["._d", "E", "._E", "e/"]);
    }
    // The companion of a folder whose name differs in case.
    for (name, source) in both(&[("D/", b""), ("._D", &double), ("d/", b"")]) {
        let mut tx = edit(&source, name);
        assert_eq!(kind(tx.delete("D")), EditErrorKind::Conflict);
        tx.delete("d").unwrap();
        let out = tx.commit_bytes().unwrap();
        assert_eq!(names(&out, name), ["D/", "._D"]);
        let mut tx = edit(&out, name);
        tx.add_directory("d").unwrap();
        let out = tx.commit_bytes().unwrap();
        assert_eq!(names(&out, name), ["D/", "._D", "d/"]);
    }
    // Both places, each for another folder.
    let members: Files<'_> = &[
        ("D/", b""),
        ("._D", &double),
        ("d/", b""),
        ("__MACOSX/._d", &double),
    ];
    for (name, source) in both(members) {
        let mut tx = edit(&source, name);
        assert_eq!(kind(tx.delete("d")), EditErrorKind::Conflict);
        tx.delete("__MACOSX/._d").unwrap();
        tx.delete("d").unwrap();
        let out = tx.commit_bytes().unwrap();
        assert_eq!(names(&out, name), ["D/", "._D"]);
    }
    // An emptied folder keeps its own.
    for sidecar in ["._logs", "__MACOSX/._logs"] {
        for (name, source) in both(&[(sidecar, &double), ("logs/a", b"x")]) {
            let mut tx = edit(&source, name);
            tx.delete("logs/a").unwrap();
            tx.add_directory("logs").unwrap();
            let out = tx.commit_bytes().unwrap();
            assert_eq!(names(&out, name), [sidecar, "logs/"]);
        }
    }
    // One staged for the new folder. macOS wants it first in a TAR.
    let mut tx = edit(&tar(&[]), "a.tar");
    tx.add_directory("d").unwrap();
    tx.add("._d", double).unwrap();
    let out = tx.commit_bytes().unwrap();
    assert_eq!(names(&out, "a.tar"), ["._d", "d/"]);
}

fn run(tool: &str, args: &[&Path]) -> Option<String> {
    match Command::new(tool).env("TZ", "UTC").args(args).output() {
        Ok(out) => {
            assert!(out.status.success(), "{tool}: {out:?}");
            Some(String::from_utf8_lossy(&out.stdout).into_owned())
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        Err(err) => panic!("{err}"),
    }
}

#[test]
fn system_tools_extract_the_edited_folders() {
    let long = format!("{}/{}", "a".repeat(110), "b".repeat(110));
    for (name, source) in both(&[("gone/", b""), ("gone/file", b"x"), ("keep", b"untouched")]) {
        let mut tx = edit(&source, name);
        tx.delete("gone/file").unwrap();
        tx.delete("gone").unwrap();
        tx.add_directory("hollow").unwrap();
        tx.add_directory(&long).unwrap();
        tx.add_directory("used").unwrap();
        tx.add("used/file", b"data").unwrap();
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join(name);
        std::fs::write(&archive, tx.commit_bytes().unwrap()).unwrap();
        let out = dir.path().join("out");
        std::fs::create_dir(&out).unwrap();
        let extracted = if name.ends_with(".tar") {
            run("tar", &["-xf".as_ref(), &archive, "-C".as_ref(), &out])
        } else {
            let Some(listing) = run("zipinfo", &["-l".as_ref(), &archive]) else {
                continue;
            };
            let row = listing.lines().find(|l| l.ends_with(" hollow/")).unwrap();
            assert!(row.starts_with("drwxr-xr-x"), "{row}");
            assert!(row.contains("stor 80-Jan-01"), "{row}");
            run("unzip", &["-tq".as_ref(), &archive]);
            run("unzip", &["-q".as_ref(), &archive, "-d".as_ref(), &out])
        };
        if extracted.is_none() {
            continue;
        }
        for folder in ["hollow", &long] {
            let path = out.join(folder);
            assert!(path.is_dir(), "{name}");
            assert_eq!(std::fs::read_dir(&path).unwrap().count(), 0);
        }
        assert!(!out.join("gone").exists());
        assert_eq!(std::fs::read(out.join("keep")).unwrap(), b"untouched");
        assert_eq!(std::fs::read(out.join("used/file")).unwrap(), b"data");
    }
}

#[test]
fn an_emptied_implied_folder_can_be_kept() {
    for (name, bytes) in both(&[("logs/a", b"x"), ("logs/sub/b", b"y"), ("k", b"z")]) {
        let mut tx = edit(&bytes, name);
        tx.delete("logs/a").unwrap();
        assert_eq!(kind(tx.add_directory("logs")), EditErrorKind::AlreadyExists);
        tx.delete("logs/sub/b").unwrap();
        assert_eq!(kind(tx.add("logs", b"x")), EditErrorKind::AlreadyExists);
        tx.add_directory("logs").unwrap();
        assert_eq!(kind(tx.add_directory("logs")), EditErrorKind::AlreadyExists);
        let empty = tx.commit_bytes().unwrap();
        assert_eq!(empty_folders(&empty, name), ["logs"]);

        let mut tx = edit(&bytes, name);
        tx.delete("logs/a").unwrap();
        tx.delete("logs/sub/b").unwrap();
        tx.add_directory("logs").unwrap();
        tx.add("logs/new", b"n").unwrap();
        assert_eq!(tx.read("logs/new").unwrap(), b"n");
        let filled = tx.commit_bytes().unwrap();
        assert!(empty_folders(&filled, name).is_empty(), "{name}");
        let tx = edit(&filled, name);
        assert_eq!(tx.read("logs/new").unwrap(), b"n");
        assert_eq!(tx.read("k").unwrap(), b"z");
    }
}
