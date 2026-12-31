//! Editing of `7z` archives. `7zz` reads the output if it is installed.
#![cfg(all(feature = "edit", feature = "dos"))]

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

use unretro::{
    EditErrorKind, EditLimits, EditTransaction, EntryType, Error, FileAttributes, Loader, Metadata,
    Timestamp, VisitAction,
};

const EMPTY: &[u8] =
    b"7z\xbc\xaf\x27\x1c\0\x04\x8d\x9b\xd5\x0f\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0";

// Archives of `testdata/7z` that cannot be edited, and why.
const REFUSED: &[(&str, &str)] = &[
    ("damaged-truncated.7z", "truncated"),
    ("damaged-truncated-data.7z", "truncated"),
    ("damaged-header-crc.7z", "fails its CRC check"),
    ("damaged-start-header-crc.7z", "start of the archive"),
    ("damaged-start-header-zero.7z", "not finished"),
    ("damaged-header-offset.7z", "truncated"),
    ("damaged-major-version.7z", "version 1"),
    ("damaged-file-count.7z", "without file names"),
    ("encrypted-bcj2.7z", "encrypted"),
    ("encrypted-copy.7z", "encrypted"),
    ("encrypted-headers.7z", "encrypted"),
    ("encrypted-lzma2.7z", "encrypted"),
    ("encrypted-some.7z", "encrypted"),
    ("encrypted-unicode-password.7z", "encrypted"),
    ("junk-after.7z", "with data after it"),
    ("layout-dummy-and-unknown.7z", "properties of its own"),
    ("layout-gaps.7z", "nothing refers to"),
    ("sfx-pe.exe", "self-extracting"),
    ("sfx-pe-config.exe", "self-extracting"),
    ("sfx-shell.run", "self-extracting"),
    ("split.7z.001", "volume"),
];

type Files = BTreeMap<String, (Vec<u8>, Metadata)>;

fn testdata() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/7z")
}

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(testdata().join(name)).unwrap()
}

// Kind and path of the entries of an archive, from the list of the fixtures.
fn listed(name: &str) -> Vec<(String, String)> {
    let manifest = std::fs::read_to_string(testdata().join("manifest.tsv")).unwrap();
    manifest
        .lines()
        .map(|line| line.split('\t').collect::<Vec<_>>())
        .filter(|fields| fields[0] == name && fields[2] != "-")
        .map(|fields| (fields[1].to_owned(), fields[2].to_owned()))
        .collect()
}

// As `7zz` shows them.
fn paths(bytes: &[u8]) -> Option<Vec<String>> {
    let (_, entries) = Seven::new(bytes).list()?;
    Some(entries.into_iter().map(|it| it["Path"].clone()).collect())
}

fn edit(bytes: &[u8]) -> EditTransaction {
    Loader::from_bytes(bytes.to_vec(), "a.7z").edit().unwrap()
}

fn kind<T>(result: unretro::Result<T>) -> EditErrorKind {
    match result.err().expect("expected an edit error") {
        Error::Edit(err) => err.kind,
        err => panic!("{err}"),
    }
}

// Files, empty folders and messages.
type Visited = (Vec<(String, Vec<u8>, Metadata)>, BTreeSet<String>, String);

fn visit(bytes: &[u8]) -> Visited {
    let inside = |path: &str| path.strip_prefix("a.7z/").unwrap().to_owned();
    let mut files = Vec::new();
    let report = Loader::from_bytes(bytes.to_vec(), "a.7z")
        .with_max_depth(1)
        .visit_with_report(EntryType::All, |entry| {
            let metadata = entry.metadata.cloned().unwrap_or_default();
            files.push((inside(entry.path), entry.data.to_vec(), metadata));
            Ok(VisitAction::Handled)
        })
        .unwrap();
    let folders = report.empty_directories.iter().map(|p| inside(p)).collect();
    let messages = report.diagnostics.iter().map(|it| it.message.as_str());
    (files, folders, messages.collect())
}

fn read(bytes: &[u8]) -> Files {
    let (files, _, messages) = visit(bytes);
    assert_eq!(messages, "");
    let count = files.len();
    let files: Files = files
        .into_iter()
        .map(|(path, data, metadata)| (path, (data, metadata)))
        .collect();
    assert_eq!(files.len(), count);
    files
}

fn contents(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
    let (files, _, messages) = visit(bytes);
    assert_eq!(messages, "");
    files.into_iter().map(|file| (file.0, file.1)).collect()
}

fn run(command: &mut Command) -> Option<Vec<u8>> {
    match command.output() {
        Ok(output) => {
            assert!(
                output.status.success(),
                "{command:?}: {} {}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            Some(output.stdout)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => panic!("{command:?}: {error}"),
    }
}

struct Seven {
    _directory: tempfile::TempDir,
    path: PathBuf,
}

impl Seven {
    fn new(bytes: &[u8]) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("a.7z");
        std::fs::write(&path, bytes).unwrap();
        Self {
            _directory: directory,
            path,
        }
    }

    // What the program shows about the archive and each entry.
    fn list(&self) -> Option<(String, Vec<BTreeMap<String, String>>)> {
        let out = run(Command::new("7zz").args(["l", "-slt"]).arg(&self.path))?;
        let text = String::from_utf8_lossy(&out).into_owned();
        assert!(!text.contains("WARNING"), "{text}");
        let (head, entries) = text.split_once("----------\n")?;
        let fields = |entry: &str| {
            entry
                .lines()
                .filter_map(|line| line.split_once(" = ").or(line.split_once(" =")))
                .map(|(name, value)| (name.to_owned(), value.to_owned()))
                .collect()
        };
        let entries = entries.trim_end().split("\n\n");
        let entries = entries.filter(|entry| !entry.is_empty()).map(fields);
        Some((head.to_owned(), entries.collect()))
    }

    fn test(&self) {
        if let Some(out) = run(Command::new("7zz").arg("t").arg(&self.path)) {
            let out = String::from_utf8_lossy(&out);
            assert!(out.contains("Everything is Ok"), "{out}");
            assert!(!out.contains("Warning"), "{out}");
        }
    }

    // All files after one another.
    fn extract(&self) -> Option<Vec<u8>> {
        run(Command::new("7zz").args(["x", "-so"]).arg(&self.path))
    }
}

// The other reader agrees with this one.
fn independent(bytes: &[u8]) {
    // 7-Zip knows Zstandard only by number.
    if methods(bytes).contains(&Some("zstd".to_owned())) {
        return;
    }
    let seven = Seven::new(bytes);
    seven.test();
    if let Some(out) = seven.extract() {
        let expected: Vec<u8> = contents(bytes)
            .into_iter()
            .flat_map(|file| file.1)
            .collect();
        assert_eq!(out, expected);
    }
}

fn text(size: usize, seed: usize) -> Vec<u8> {
    let words = ["alpha ", "beta ", "gamma ", "delta\n", "epsilon ", "zeta "];
    let mut state = seed as u64 + 1;
    let mut out = Vec::new();
    while out.len() < size {
        state = state.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(1);
        out.extend(words[(state >> 33) as usize % words.len()].as_bytes());
    }
    out.truncate(size);
    out
}

fn fixtures() -> Vec<(String, Vec<u8>)> {
    let mut names: Vec<_> = std::fs::read_dir(testdata())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.ends_with(".7z") && !REFUSED.iter().any(|it| it.0 == name))
        .collect();
    names.sort();
    names
        .into_iter()
        .map(|name| (name.clone(), fixture(&name)))
        .collect()
}

#[test]
fn what_cannot_be_kept_is_refused() {
    for (name, why) in REFUSED {
        let error = Loader::from_bytes(fixture(name), *name).edit().err();
        let error = error.unwrap_or_else(|| panic!("{name} opened")).to_string();
        assert!(error.contains(why), "{name}: {error}");
    }
}

fn number(value: u64) -> Vec<u8> {
    let mut out = vec![0xff];
    out.extend(value.to_le_bytes());
    out
}

fn property(id: u8, data: &[u8]) -> Vec<u8> {
    [vec![id], number(data.len() as u64), data.to_vec()].concat()
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = flate2::Crc::new();
    crc.update(bytes);
    crc.sum()
}

fn archive(data: &[u8], header: &[u8]) -> Vec<u8> {
    let mut place = (data.len() as u64).to_le_bytes().to_vec();
    place.extend((header.len() as u64).to_le_bytes());
    place.extend(crc32(header).to_le_bytes());
    let mut out = EMPTY[..8].to_vec();
    out.extend(crc32(&place).to_le_bytes());
    out.extend(place);
    out.extend(data);
    out.extend(header);
    out
}

// Two stored files, `a` and `b`, with more properties.
fn with_files(more: &[u8]) -> Vec<u8> {
    let names = property(0x11, b"\0a\0\0\0b\0\0\0");
    let header = [
        b"\x01\x04\x06\0\x01\x09\x06\0\x07\x0b\x01\0\x01\x01\0\x0c\x06\0".as_slice(),
        b"\x08\x0d\x02\x09\x02\0\0\x05\x02",
        &names,
        more,
        b"\0\0",
    ];
    archive(b"aabbbb", &header.concat())
}

#[test]
fn unknown_parts_are_refused_and_padding_is_not() {
    let source = with_files(&[]);
    assert_eq!(contents(&source)[1], ("b".to_owned(), b"bbbb".to_vec()));
    edit(&with_files(&property(0x19, &[0; 9])))
        .delete("a")
        .unwrap();
    for (more, why) in [
        (property(0x19, &[0, 1]), "unknown properties"),
        (property(0x16, b"comment"), "unknown properties"),
        (property(0x30, b""), "unknown properties"),
        (property(0x11, b"\0a\0\0\0b\0\0\0"), "repeated"),
    ] {
        let source = with_files(&more);
        assert_eq!(visit(&source).0.len(), 2);
        let error = Loader::from_bytes(source, "a.7z").edit().err().unwrap();
        assert!(error.to_string().contains(why), "{error}");
    }
    // Files stored in part keep their position, which new contents would not fit.
    let start = [&b"\0\x40\0"[..], &7u64.to_le_bytes()].concat();
    let source = with_files(&property(0x18, &start));
    let mut tx = edit(&source);
    assert_eq!(
        kind(tx.replace("b", b"x")),
        EditErrorKind::UnsupportedMember
    );
    tx.replace("a", b"new").unwrap();
    let out = tx.commit_bytes().unwrap();
    assert!(out.windows(11).any(|w| w == start), "{out:x?}");
    assert_eq!(contents(&out)[0].1, b"new");
    // Neither has a digest, and none is made up.
    assert!(!out[out.len() - 80..].windows(2).any(|w| w == [0x0a, 0x01]));
}

// A folder of the given method with the files `a`, `e` (which is empty and has
// `digest`) and `b`, and one with the stored file `c`.
fn with_empty_file(method: &[u8], digest: u32) -> Vec<u8> {
    let names: Vec<u8> = "a\0e\0b\0c\0"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    let header = [
        b"\x01\x04\x06\0\x02\x09\x06\x02\0\x07\x0b\x02\0".as_slice(),
        method,
        b"\x01\x01\0\x0c\x06\x02\0",
        b"\x08\x0d\x03\x01\x09\x02\0\x0a\0\x40",
        &digest.to_le_bytes(),
        b"\0\0\x05\x04",
        &property(0x11, &[&[0][..], &names].concat()),
        b"\0\0",
    ];
    archive(b"aabbbbcc", &header.concat())
}

#[test]
fn empty_files_in_a_block_have_to_be_intact() {
    let source = with_empty_file(b"\x01\x01\0", 0);
    assert_eq!(contents(&source).len(), 4);
    let mut tx = edit(&source);
    assert_eq!(tx.read("e").unwrap(), b"");
    tx.replace("a", b"new").unwrap();
    assert_eq!(contents(&tx.commit_bytes().unwrap())[1].1, b"");

    let source = with_empty_file(b"\x01\x01\0", 1);
    assert_eq!(visit(&source).2, "'e' fails its CRC check");
    let failed = |result: unretro::Result<Vec<u8>>| {
        let error = result.unwrap_err().to_string();
        assert!(error.contains("'e' fails its CRC check"), "{error}");
    };
    let mut tx = edit(&source);
    failed(tx.read("e"));
    tx.replace("a", b"new").unwrap();
    failed(tx.commit_bytes());
    // It is copied, replaced or deleted.
    let mut tx = edit(&source);
    tx.replace("c", b"new").unwrap();
    assert_eq!(
        visit(&tx.commit_bytes().unwrap()).2,
        "'e' fails its CRC check"
    );
    for data in ["", "full"] {
        let mut tx = edit(&source);
        tx.replace("a", b"new").unwrap();
        tx.replace("e", data).unwrap();
        let out = tx.commit_bytes().unwrap();
        assert_eq!(contents(&out)[1].1, data.as_bytes());
    }
    let mut tx = edit(&source);
    tx.delete("e").unwrap();
    assert_eq!(contents(&tx.commit_bytes().unwrap()).len(), 3);
}

#[test]
fn unknown_methods_are_not_written() {
    let names: Vec<u8> = "a\0e\0b\0z\0c\0"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    let header = [
        b"\x01\x04\x06\0\x02\x09\x06\x02\0\x07\x0b\x02\0".as_slice(),
        // Brotli.
        b"\x01\x04\x04\xf7\x11\x02\x01\x01\0\x0c\x06\x02\0",
        b"\x08\x0d\x02\x01\x09\x02\0\0\x05\x05",
        // `e` and `z` are empty files without a place in a block.
        b"\x0e\x01\x50\x0f\x01\xc0",
        &property(0x11, &[&[0][..], &names].concat()),
        b"\0\0",
    ];
    let source = archive(b"aabbbbcc", &header.concat());
    let mut tx = edit(&source);
    // This one would join the block.
    let error = tx.replace("e", b"full").unwrap_err().to_string();
    assert!(
        error.contains("e: uses") && error.contains("'brotli'"),
        "{error}"
    );
    assert_eq!(
        kind(tx.replace("a", b"new")),
        EditErrorKind::UnsupportedMember
    );
    tx.replace("z", b"between").unwrap();
    // Takes the method of the smaller block, which is known.
    tx.add("new", b"added").unwrap();
    let files = visit(&tx.commit_bytes().unwrap()).0;
    let files: Vec<_> = files
        .iter()
        .map(|file| {
            (
                file.0.as_str(),
                file.1.as_slice(),
                &file.2.compression_method,
            )
        })
        .collect();
    let stored = Some("stored".to_owned());
    assert!(files.contains(&("z", b"between", &stored)), "{files:?}");
    assert!(files.contains(&("new", b"added", &stored)), "{files:?}");
}

#[test]
fn sizes_of_copied_blocks_are_not_believed() {
    let with_size = |size: u64| {
        let names = property(0x11, b"\0a\0\0\0b\0\0\0");
        let header = [
            b"\x01\x04\x06\0\x02\x09\x02\x04\0".as_slice(),
            b"\x07\x0b\x02\0\x01\x01\0\x01\x01\0\x0c\x02",
            &number(size),
            b"\0\0\x05\x02",
            &names,
            b"\0\0",
        ];
        archive(b"aabbbb", &header.concat())
    };
    for size in [4, 1 << 33, 1 << 43, 1 << 62] {
        let source = with_size(size);
        let mut tx = edit(&source);
        tx.replace("a", b"xy").unwrap();
        let out = tx.commit_bytes().unwrap();
        // The least that the reader allows for any archive.
        assert!(out.len() <= source.len() + 2100, "{size}: {}", out.len());
        assert_eq!(visit(&out).0[0].1, b"xy");
        assert_eq!(visit(&out).2, visit(&source).2);
    }
}

#[test]
fn every_fixture_takes_another_file() {
    for (name, source) in fixtures() {
        let (before, folders, messages) = visit(&source);
        let mut tx = edit(&source);
        if name == "names-hostile.7z" {
            // One has no name, so readers could take it for any folder.
            assert_eq!(kind(tx.add("new", b"x")), EditErrorKind::Conflict);
            continue;
        }
        tx.add("added/new.txt", text(3000, 1)).unwrap();
        tx.add("added/empty", b"").unwrap();
        tx.add_directory("hollow").unwrap();
        let out = tx.commit_bytes().unwrap_or_else(|e| panic!("{name}: {e}"));
        let (mut after, mut new_folders, new_messages) = visit(&out);
        assert_eq!(new_messages, messages, "{name}");
        assert!(new_folders.remove("hollow"), "{name}");
        assert_eq!(new_folders, folders, "{name}");
        assert_eq!(after.pop().unwrap().0, "added/empty", "{name}");
        let added = after.pop().unwrap();
        assert_eq!((added.0, added.1), ("added/new.txt".into(), text(3000, 1)));
        assert_eq!(after, before, "{name}");

        // Packed data in front of a header that is not packed is a plain copy.
        let packed = u64::from_le_bytes(source[12..20].try_into().unwrap()) as usize;
        if source.get(32 + packed) == Some(&1) {
            assert_eq!(out[32..32 + packed], source[32..32 + packed], "{name}");
        }
        assert_eq!(out[..8], source[..8], "{name}");

        let (seven, old) = (Seven::new(&out), Seven::new(&source));
        if messages.is_empty() && !name.contains("zstd") {
            seven.test();
        }
        let refused = ["empty-header-without-files.7z", "layout-empty-folder.7z"];
        if name.contains("other") || refused.contains(&name.as_str()) {
            continue;
        }
        let (Some((_, new)), Some((_, old))) = (seven.list(), old.list()) else {
            continue;
        };
        assert_eq!(new.len(), old.len() + 3, "{name}");
        for (new, mut old) in new.into_iter().zip(old) {
            for field in ["Packed Size", "Block"] {
                old.remove(field);
            }
            for (field, value) in old {
                assert_eq!(new.get(&field), Some(&value), "{name}: {field}");
            }
        }
    }
}

// Whether all blocks can be packed again.
fn is_whole(name: &str) -> bool {
    !(name.starts_with("damaged")
        || name.starts_with("names-hostile")
        || name.starts_with("names-duplicate")
        || name.contains("other"))
}

// Files that a transaction may replace.
fn replaceable(source: &[u8]) -> Vec<String> {
    contents(source)
        .into_iter()
        .map(|file| file.0)
        .filter(|path| edit(source).replace(path, b"").is_ok())
        .collect()
}

fn methods(bytes: &[u8]) -> Vec<Option<String>> {
    let files = visit(bytes).0;
    files
        .into_iter()
        .map(|file| file.2.compression_method)
        .collect()
}

#[test]
fn every_fixture_takes_new_contents() {
    for (name, source) in fixtures().into_iter().filter(|it| is_whole(&it.0)) {
        let before = contents(&source);
        for path in replaceable(&source) {
            let at = before.iter().position(|file| file.0 == path).unwrap();
            for data in [text(5000, at), b"x".to_vec(), Vec::new()] {
                let mut expected = before.clone();
                expected[at].1.clone_from(&data);
                let mut tx = edit(&source);
                tx.replace(&path, data.clone()).unwrap();
                assert_eq!(tx.read(&path).unwrap(), data);
                let out = tx
                    .commit_bytes()
                    .unwrap_or_else(|e| panic!("{name}: {path}: {e}"));
                assert_eq!(contents(&out), expected, "{name}: {path}");
                let has_gaps = name == "layout-zero-size-stream.7z";
                if !before[at].1.is_empty() && !data.is_empty() && !has_gaps {
                    assert_eq!(methods(&out), methods(&source), "{name}: {path}");
                }
                if data.len() > 1 && at == 0 {
                    independent(&out);
                }
            }
        }
    }
}

#[test]
fn every_fixture_loses_files() {
    for (name, source) in fixtures().into_iter().filter(|it| is_whole(&it.0)) {
        let before = contents(&source);
        for at in 0..before.len() {
            let mut expected = before.clone();
            let (path, _) = expected.remove(at);
            let mut tx = edit(&source);
            tx.delete(&path).unwrap();
            assert_eq!(kind(tx.read(&path)), EditErrorKind::NotFound);
            let out = tx
                .commit_bytes()
                .unwrap_or_else(|e| panic!("{name}: {path}: {e}"));
            assert_eq!(contents(&out), expected, "{name}: {path}");
            if at == before.len() / 2 {
                independent(&out);
            }
        }
    }
}

#[test]
fn an_archive_can_lose_everything() {
    for (name, source) in fixtures() {
        if ["names-hostile.7z", "names-duplicate.7z", "anti-items.7z"].contains(&name.as_str())
            || (name.contains("other") || name == "damaged-unknown-method.7z")
        {
            continue;
        }
        let mut tx = edit(&source);
        let (_, mut folders, _) = visit(&source);
        let mut names: BTreeSet<_> = listed(&name).into_iter().map(|it| it.1).collect();
        if let Some(paths) = paths(&source) {
            assert_eq!(names, paths.into_iter().collect(), "{name}");
        }
        names.append(&mut folders);
        for path in names.iter().rev() {
            tx.delete(path)
                .unwrap_or_else(|e| panic!("{name}: {path}: {e}"));
        }
        let out = tx.commit_bytes().unwrap();
        // A block without files is not one of them.
        if name != "layout-empty-folder.7z" && !names.is_empty() {
            assert_eq!(out[..6], EMPTY[..6]);
            assert_eq!(out[8..], EMPTY[8..], "{name}");
        }
        let mut tx = edit(&out);
        tx.add("again", b"one more").unwrap();
        let out = tx.commit_bytes().unwrap();
        assert_eq!(contents(&out), [("again".to_owned(), b"one more".to_vec())]);
    }
}

#[test]
fn nothing_changes_without_an_edit() {
    for (name, source) in fixtures() {
        assert_eq!(edit(&source).commit_bytes().unwrap(), source, "{name}");
        if !is_whole(&name) {
            continue;
        }
        let mut tx = edit(&source);
        for (path, _, metadata) in visit(&source).0 {
            let _ = tx.set_attributes(&path, &FileAttributes::from(&metadata));
            let _ = tx.set_attributes(&path, &FileAttributes::new());
        }
        assert_eq!(tx.commit_bytes().unwrap(), source, "{name}");
    }
}

fn built(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut tx = edit(EMPTY);
    for (path, data) in files {
        tx.add(path, *data).unwrap();
    }
    tx.commit_bytes().unwrap()
}

#[test]
fn an_empty_archive_grows() {
    let files = [("one", text(4000, 1)), ("two", text(100, 2))];
    let out = built(&[("one", &files[0].1), ("void", b""), ("two", &files[1].1)]);
    assert!(out.len() < 2500, "{}", out.len());
    assert_eq!(methods(&out)[0].as_deref(), Some("lzma2"));
    independent(&out);
    if let Some((head, entries)) = Seven::new(&out).list() {
        assert!(head.contains("Blocks = 1"), "{head}");
        assert!(head.contains("Method = LZMA2:6k"), "{head}");
        assert!(entries[0]["Attributes"].contains("-rw-r--r--"));
    }
    // In one step or in two, the first file stays as it is.
    let mut tx = edit(&out);
    tx.add("three", b"3").unwrap();
    let more = tx.commit_bytes().unwrap();
    let mut tx = edit(&more);
    tx.delete("three").unwrap();
    assert_eq!(tx.commit_bytes().unwrap(), out);
}

#[test]
fn added_files_follow_the_archive() {
    let add = |name: &str, size: usize| {
        let mut tx = edit(&fixture(name));
        tx.add("new/1", text(size, 1)).unwrap();
        tx.add("new/2", text(size, 2)).unwrap();
        let out = tx.commit_bytes().unwrap();
        if !name.contains("other") {
            independent(&out);
        }
        let files = visit(&out).0;
        let find = |path| files.iter().find(|file| file.0 == path).unwrap();
        let methods = ["new/1", "new/2"].map(|path| find(path).2.compression_method.clone());
        assert_eq!(methods[0], methods[1]);
        let blocks = Seven::new(&out).list().map(|(_, entries)| {
            let last = &entries[entries.len() - 2..];
            last[0]["Block"] == last[1]["Block"]
        });
        (methods[0].clone().unwrap(), blocks)
    };
    for (name, method) in [
        ("method-copy.7z", "stored"),
        ("filter-bcj-copy.7z", "stored"),
        ("method-lzma.7z", "lzma"),
        ("filter-bcj2-lzma.7z", "lzma"),
        ("chain-bcj-delta-lzma2.7z", "lzma2"),
        ("chain-swap4-ppmd.7z", "ppmd"),
        ("method-bzip2.7z", "bzip2"),
        ("method-deflate.7z", "deflate"),
        ("method-deflate64.7z", "deflate64"),
        ("method-zstd-libarchive.7z", "zstd"),
        ("method-other-brotli.7z", "lzma2"),
        ("only-empty-files.7z", "lzma2"),
    ] {
        // Two files in one block, unless all have blocks of their own.
        let is_solid = name != "method-copy.7z";
        let (added, shares) = add(name, 700);
        assert_eq!(added, method, "{name}");
        assert_eq!(shares.unwrap_or(is_solid), is_solid, "{name}");
    }
    // Each file has a block of its own, and keeps to that.
    assert_ne!(add("solid-off.7z", 700).1, Some(true));
    // More than what the other files made the dictionary for.
    let mut tx = edit(&fixture("method-lzma-small-dictionary.7z"));
    let half = (0..300_000u32)
        .map(|n| (n.wrapping_mul(2_654_435_761) >> 13) as u8)
        .collect::<Vec<_>>();
    tx.add("twice", half.repeat(2)).unwrap();
    assert!(tx.commit_bytes().unwrap().len() < 400_000);
}

// The checksums are right, so that every part of the header is used.
#[test]
fn malformed_headers_do_not_panic() {
    for name in [
        "header-plain.7z",
        "filter-bcj2-copy.7z",
        "anti-items.7z",
        "layout-folder-crcs.7z",
        "layout-zero-size-stream.7z",
        "times-and-attributes-partial.7z",
        "solid-4-files.7z",
        "additional",
    ] {
        let source = if name == "additional" {
            with_additional_streams(&[], false)
        } else {
            fixture(name)
        };
        let split = 32 + u64::from_le_bytes(source[12..20].try_into().unwrap()) as usize;
        let (data, header) = (&source[32..split], &source[split..]);
        for at in 0..header.len() {
            for value in [header[at] ^ 1, header[at] ^ 0x80, 0xff, 0] {
                let mut header = header.to_vec();
                header[at] = value;
                let bad = archive(data, &header);
                let Ok(mut tx) = Loader::from_bytes(bad.clone(), name).edit() else {
                    continue;
                };
                let mut paths = Vec::new();
                let _ = Loader::from_bytes(bad, name).with_max_depth(1).visit(
                    EntryType::All,
                    |entry| {
                        paths.push(entry.path[name.len() + 1..].to_owned());
                        Ok(VisitAction::Handled)
                    },
                );
                for (index, path) in paths.iter().enumerate() {
                    let _ = match index % 3 {
                        0 => tx.replace(path, b"replaced"),
                        1 => tx.delete(path),
                        _ => tx.read(path).map(drop),
                    };
                }
                let _ = tx.add("one more", b"x");
                if let Ok(out) = tx.commit_bytes() {
                    let read = Loader::from_bytes(out, name).with_max_depth(1);
                    read.visit(EntryType::All, |_| Ok(VisitAction::Handled))
                        .unwrap_or_else(|e| panic!("{name}: {at} {value:x}: {e}"));
                }
            }
        }
    }
}

#[test]
fn empty_files_and_contents_trade_places() {
    let (a, b, c) = (text(900, 1), text(800, 2), text(700, 3));
    let source = built(&[("a", &a), ("e", b""), ("b", &b), ("c", &c), ("z", b"")]);
    // Between two files of a block it joins them, at the end it gets another.
    let mut tx = edit(&source);
    tx.replace("e", b"now full").unwrap();
    tx.replace("z", b"at the end").unwrap();
    tx.replace("b", b"").unwrap();
    let out = tx.commit_bytes().unwrap();
    let expected: Vec<(String, Vec<u8>)> = [
        ("a", a.clone()),
        ("e", b"now full".to_vec()),
        ("b", Vec::new()),
        ("c", c.clone()),
        ("z", b"at the end".to_vec()),
    ]
    .map(|(path, data)| (path.to_owned(), data))
    .into();
    assert_eq!(contents(&out), expected);
    independent(&out);
    if let Some((head, _)) = Seven::new(&out).list() {
        assert!(head.contains("Blocks = 2"), "{head}");
    }
    let mut tx = edit(&out);
    for path in ["a", "c", "e"] {
        tx.replace(path, b"").unwrap();
    }
    let out = tx.commit_bytes().unwrap();
    assert_eq!(contents(&out)[4].1, b"at the end");
    independent(&out);

    // An empty file that has a place in a block leaves it when that is packed.
    let source = fixture("layout-zero-size-stream.7z");
    let mut tx = edit(&source);
    let last = contents(&source).pop().unwrap().0;
    tx.replace("zero.txt", b"0").unwrap();
    tx.delete(&last).unwrap();
    let out = tx.commit_bytes().unwrap();
    assert_eq!(contents(&out)[1], ("zero.txt".to_owned(), b"0".to_vec()));
    independent(&out);
}

#[test]
fn links_and_deletions_are_kept() {
    let source = fixture("symlinks.7z");
    let entries = listed("symlinks.7z");
    let links: Vec<_> = entries.iter().filter(|it| it.0 == "symlink").collect();
    assert_eq!(links.len(), 7);
    let before = visit(&source).0;
    for (_, link) in links {
        let mut tx = edit(&source);
        assert_eq!(
            kind(tx.replace(link, b"x")),
            EditErrorKind::UnsupportedMember
        );
        let time = FileAttributes::new().with_modified(Timestamp::utc(5));
        assert_eq!(
            kind(tx.set_attributes(link, &time)),
            EditErrorKind::UnsupportedMember
        );
        tx.delete(link).unwrap();
        let out = tx.commit_bytes().unwrap();
        let mut expected = before.clone();
        expected.retain(|file| file.0 != *link);
        assert_eq!(visit(&out).0, expected);
        if let Some(left) = paths(&out) {
            assert_eq!(left.len(), entries.len() - 1);
            assert!(!left.contains(link));
        }
    }

    let source = fixture("anti-items.7z");
    let entries = listed("anti-items.7z");
    let anti = entries.iter().filter(|it| it.0.starts_with("anti"));
    assert_eq!(anti.clone().count(), 4);
    for (_, path) in anti {
        let mut tx = edit(&source);
        assert!(tx.read(path).is_err());
        assert!(tx.replace(path, b"x").is_err());
        assert_eq!(kind(tx.add(path, b"x")), EditErrorKind::AlreadyExists);
        let inside = format!("{path}/");
        if entries.iter().any(|it| it.1.starts_with(&inside)) {
            assert_eq!(kind(tx.delete(path)), EditErrorKind::Conflict);
            continue;
        }
        tx.delete(path).unwrap();
        let out = tx.commit_bytes().unwrap();
        assert_eq!(visit(&out).0, visit(&source).0);
        assert_eq!(kind(edit(&out).delete(path)), EditErrorKind::NotFound);
        if let Some(left) = paths(&out) {
            assert_eq!(left.len(), entries.len() - 1);
        }
    }
}

#[test]
fn blocks_of_unknown_methods_are_only_copied() {
    for name in ["method-other-brotli.7z", "damaged-unknown-method.7z"] {
        let source = fixture(name);
        let mut refused = 0;
        for (_, path) in listed(name) {
            let mut tx = edit(&source);
            if tx.read(&path).is_ok() {
                continue;
            }
            refused += 1;
            let error = tx.replace(&path, b"x").unwrap_err();
            assert!(
                error.to_string().contains("unsupported compression method"),
                "{error}"
            );
            // A date is not in the block.
            let time = FileAttributes::new().with_modified(Timestamp::utc(5));
            tx.set_attributes(&path, &time).unwrap();
            let out = tx.commit_bytes().unwrap();
            let shared = source.iter().zip(&out).skip(32).take_while(|(a, b)| a == b);
            assert!(shared.count() > 100, "{name}");
        }
        assert_eq!(refused, 1, "{name}");
    }
}

#[test]
fn damage_shows_before_anything_is_written() {
    for name in [
        "damaged-lzma-stream.7z",
        "damaged-short-stream.7z",
        "damaged-one-file-of-solid.7z",
        "damaged-wrong-crc.7z",
    ] {
        let source = fixture(name);
        let entries = listed(name);
        let mut failed = 0;
        for (_, path) in &entries {
            let mut tx = edit(&source);
            tx.delete(path).unwrap();
            match tx.commit_bytes() {
                Ok(out) => {
                    let (files, ..) = visit(&out);
                    assert!(files.iter().all(|file| file.0 != *path));
                }
                Err(error) => {
                    failed += 1;
                    let known = ["CRC", "damaged", "truncated"];
                    let error = error.to_string();
                    assert!(known.iter().any(|it| error.contains(it)), "{name}: {error}");
                }
            }
        }
        assert!(failed > 0, "{name}: {}", entries.len());
    }
    // Only the block as a whole has a digest.
    let mut source = fixture("layout-folder-crc-of-solid.7z");
    let at = source.windows(2).rposition(|w| w == [0x0a, 0x01]).unwrap();
    source[at + 3] ^= 1;
    let size = u64::from_le_bytes(source[20..28].try_into().unwrap()) as usize;
    let offset = u64::from_le_bytes(source[12..20].try_into().unwrap()) as usize;
    let (data, header) = (
        source[32..32 + offset].to_vec(),
        source[32 + offset..].to_vec(),
    );
    assert_eq!(header.len(), size);
    let bad = archive(&data, &header);
    let last = contents(&fixture("layout-folder-crc-of-solid.7z"))
        .pop()
        .unwrap()
        .0;
    let mut tx = edit(&bad);
    tx.delete(&last).unwrap();
    let error = tx.commit_bytes().unwrap_err().to_string();
    assert!(error.contains("CRC"), "{error}");
}

#[test]
fn attributes_are_stored() {
    let day = 981_173_106;
    let mut tx = edit(EMPTY);
    let times = FileAttributes::new()
        .with_modified(Timestamp::utc(day))
        .with_created(Timestamp::utc(day - 5));
    tx.add_with("unix", b"u", &times.clone().with_mode(0o750))
        .unwrap();
    tx.add_with("dos", b"d", &times.clone().with_dos_attributes(0x23))
        .unwrap();
    tx.add("plain", b"p").unwrap();
    let both = FileAttributes::new()
        .with_mode(0o600)
        .with_dos_attributes(1);
    assert_eq!(
        kind(tx.add_with("both", b"", &both)),
        EditErrorKind::UnsupportedMetadata
    );
    let local = FileAttributes::new().with_modified(Timestamp::local(day));
    assert_eq!(
        kind(tx.set_attributes("plain", &local)),
        EditErrorKind::UnsupportedMetadata
    );
    for far in [
        -11_644_473_600,
        -20_000_000_000,
        i64::MAX,
        922_337_203_686 - 11_644_473_600,
    ] {
        let far = FileAttributes::new().with_created(Timestamp::utc(far));
        assert_eq!(
            kind(tx.set_attributes("plain", &far)),
            EditErrorKind::UnsupportedMetadata
        );
    }
    let out = tx.commit_bytes().unwrap();
    let files = read(&out);
    let unix = &files["unix"].1;
    assert_eq!(unix.mode.as_deref(), Some("-rwxr-x---"));
    assert_eq!(unix.modified, Some(Timestamp::utc(day)));
    assert_eq!(unix.created, Some(Timestamp::utc(day - 5)));
    let dos = &files["dos"].1;
    assert_eq!(
        (dos.dos_attributes, dos.mode.as_deref()),
        (Some(0x23), None)
    );
    let plain = &files["plain"].1;
    assert_eq!(
        (plain.modified, plain.mode.as_deref()),
        (None, Some("-rw-r--r--"))
    );
    if let Some((_, entries)) = Seven::new(&out).list() {
        let shown = |field: &str| [0, 1, 2].map(|index| entries[index][field].clone());
        assert_eq!(shown("Attributes"), ["A -rwxr-x---", "RHA", "A -rw-r--r--"]);
    }

    // Existing entries take what their system has.
    let mut tx = edit(&out);
    assert_eq!(
        kind(tx.set_attributes("unix", &FileAttributes::new().with_dos_attributes(1))),
        EditErrorKind::UnsupportedMetadata
    );
    assert_eq!(
        kind(tx.set_attributes("dos", &FileAttributes::new().with_mode(0o600))),
        EditErrorKind::UnsupportedMetadata
    );
    tx.set_attributes("unix", &FileAttributes::new().with_mode(0))
        .unwrap();
    tx.set_attributes("dos", &FileAttributes::new().with_dos_attributes(0))
        .unwrap();
    tx.replace("dos", b"new").unwrap();
    let files = read(&tx.commit_bytes().unwrap());
    assert_eq!(files["unix"].1.mode.as_deref(), Some("----------"));
    assert_eq!(files["dos"].1.dos_attributes, Some(0));
    assert_eq!(files["dos"].1.modified, Some(Timestamp::utc(day)));
    assert_eq!(files["dos"].0, b"new");
}

#[test]
fn fixtures_take_attributes() {
    for (name, source) in fixtures().into_iter().filter(|it| is_whole(&it.0)) {
        let before = visit(&source).0;
        let Some(path) = replaceable(&source).pop() else {
            continue;
        };
        let at = before.iter().position(|file| file.0 == path).unwrap();
        let old = &before[at].2;
        let mut wanted = FileAttributes::new().with_modified(Timestamp::utc(1_000_000_001));
        wanted = if old.dos_attributes.is_some() {
            wanted.with_dos_attributes(0x03)
        } else {
            wanted.with_mode(0o741)
        };
        let mut tx = edit(&source);
        tx.set_attributes(&path, &wanted).unwrap();
        let out = tx.commit_bytes().unwrap();
        let after = visit(&out).0;
        for (index, (new, old)) in after.iter().zip(&before).enumerate() {
            assert_eq!(new.1, old.1, "{name}");
            if index != at {
                assert_eq!(new, old, "{name}");
            }
        }
        assert_eq!(after[at].2.modified, wanted.modified);
        assert_eq!(after[at].2.created, old.created);
        assert_eq!(after[at].2.dos_attributes, wanted.dos_attributes);
        if wanted.mode.is_some() {
            assert_eq!(after[at].2.mode.as_deref(), Some("-rwxr----x"));
        }
        independent(&out);
    }
}

fn bsdtar_lists(bytes: &[u8]) -> Option<String> {
    let out = run(Command::new("bsdtar")
        .arg("-tf")
        .arg(Seven::new(bytes).path))?;
    Some(String::from_utf8(out).unwrap())
}

// Libarchive reads no archive where only some entries have them.
#[test]
fn archives_without_attributes_get_none() {
    let mut tx = edit(&fixture("attributes-none.7z"));
    tx.add("new", b"one\n").unwrap();
    tx.add_directory("hollow").unwrap();
    let time = FileAttributes::new().with_modified(Timestamp::utc(5));
    tx.add_with("dated", b"two\n", &time).unwrap();
    let out = tx.commit_bytes().unwrap();
    let (files, folders, messages) = visit(&out);
    assert_eq!(messages, "");
    assert!(folders.contains("hollow"));
    assert!(files.iter().all(|file| file.2.mode.is_none()));
    assert!(files.iter().all(|file| file.2.dos_attributes.is_none()));
    if let Some(list) = bsdtar_lists(&out) {
        assert_eq!(list.lines().count(), 5, "{list}");
    }
    independent(&out);

    let mut tx = edit(&out);
    let mode = FileAttributes::new().with_mode(0o640);
    tx.add_with("set", b"three\n", &mode).unwrap();
    let files = read(&tx.commit_bytes().unwrap());
    assert_eq!(files["set"].1.mode.as_deref(), Some("-rw-r-----"));
    assert_eq!(files["new"].1.mode, None);
}

#[test]
fn modes_set_the_read_only_attribute() {
    let mut source = edit(EMPTY);
    let with = |mode| FileAttributes::new().with_mode(mode);
    for (path, mode) in [("a", 0o444), ("b", 0o644), ("c", 0o464)] {
        source.add_with(path, b"x", &with(mode)).unwrap();
    }
    let source = source.commit_bytes().unwrap();
    let mut tx = edit(&source);
    tx.set_attributes("a", &with(0o644)).unwrap();
    tx.set_attributes("b", &with(0o555)).unwrap();
    let out = tx.commit_bytes().unwrap();
    let has = |bytes: &[u8], attributes: [u32; 3]| {
        let column = attributes.map(u32::to_le_bytes).concat();
        // Neither header is packed.
        assert!(bytes.windows(12).any(|it| it == column), "{attributes:x?}");
    };
    has(&source, [0x8124_8021, 0x81a4_8020, 0x8134_8020]);
    has(&out, [0x81a4_8020, 0x816d_8021, 0x8134_8020]);
}

#[cfg(feature = "macintosh")]
#[test]
fn mac_metadata_goes_beside_the_file() {
    let mut tx = edit(&fixture("method-copy.7z"));
    let attributes = FileAttributes::new().with_type_creator(*b"TEXT", *b"ttxt");
    tx.add_with("dir/App", b"data", &attributes).unwrap();
    let out = tx.commit_bytes().unwrap();
    let files = read(&out);
    assert_eq!(files["dir/App"].1.type_code, Some(*b"TEXT"));
    if let Some((_, entries)) = Seven::new(&out).list() {
        assert!(entries.iter().any(|entry| entry["Path"] == "dir/._App"));
    }
}

#[test]
fn archives_are_edited_in_archives() {
    let inner = built(&[("leaf", b"old"), ("other", b"stays")]);
    let source = built(&[("inner.7z", &inner), ("beside", b"b")]);
    let mut tx = edit(&source);
    tx.container("inner.7z")
        .unwrap()
        .replace("leaf", b"new")
        .unwrap();
    let staged = tx.read("inner.7z").unwrap();
    assert_eq!(read(&staged)["leaf"].0, b"new");
    let out = tx.commit_bytes().unwrap();
    let files = read(&out);
    assert_eq!(files["inner.7z"].0, staged);
    assert_eq!(files["beside"].0, b"b");
    independent(&out);

    // The inner one is stored in blocks of two methods.
    let mut tx = edit(&fixture("nested.7z"));
    let paths = replaceable(&tx.read("inner.7z").unwrap());
    let mut inner = tx.container("inner.7z").unwrap();
    inner.replace(&paths[0], b"changed").unwrap();
    let inner = &read(&tx.commit_bytes().unwrap())["inner.7z"].0;
    assert_eq!(read(inner)[&paths[0]].0, b"changed");
}

#[test]
fn highly_packed_files_stay_readable() {
    // More than the reader allows for so few bytes.
    let zeros = vec![0; 80 << 20];
    for name in ["method-bzip2.7z", "method-lzma2.7z", "method-ppmd-o2.7z"] {
        let source = fixture(name);
        let path = replaceable(&source).remove(0);
        let mut tx = edit(&source);
        tx.replace(&path, zeros.clone()).unwrap();
        let out = tx.commit_bytes().unwrap();
        assert!(out.len() < 100_000, "{name}: {}", out.len());
        assert_eq!(read(&out)[&path].0.len(), zeros.len(), "{name}");
        Seven::new(&out).test();
        // Its padding goes with it.
        let mut tx = edit(&out);
        tx.replace(&path, b"small").unwrap();
        let small = tx.commit_bytes().unwrap();
        assert!(small.len() <= source.len() + 100, "{name}");
    }
}

#[test]
fn limits_hold() {
    let limited = |result: unretro::Result<Vec<u8>>| {
        assert_eq!(kind(result), EditErrorKind::ResourceLimit);
    };
    let source = built(&[("a", &text(50_000, 1)), ("b", &text(50_000, 2))]);
    let with = |change: &dyn Fn(&mut EditLimits)| {
        let mut limits = EditLimits::default();
        change(&mut limits);
        Loader::from_bytes(source.clone(), "a.7z").edit_with_limits(limits)
    };
    assert!(with(&|limits| limits.max_members = 1).is_err());
    assert!(with(&|limits| limits.max_members = 2).is_ok());
    let tx = with(&|limits| limits.max_retained_bytes = 40_000).unwrap();
    limited(tx.read("a"));
    let mut tx = with(&|limits| limits.max_output_bytes = 3000).unwrap();
    tx.delete("a").unwrap();
    limited(tx.commit_bytes());
}

#[test]
fn names_are_stored_as_given() {
    let mut tx = edit(&fixture("names-unicode-and-long.7z"));
    let names = ["bl\u{fc}/\u{1f600}", "Name", "name"];
    for name in names {
        tx.add(name, name.as_bytes()).unwrap();
    }
    assert_eq!(kind(tx.add("nul\0", b"")), EditErrorKind::InvalidPath);
    let out = tx.commit_bytes().unwrap();
    let files = read(&out);
    for name in names {
        assert_eq!(files[name].0, name.as_bytes());
    }
    independent(&out);

    // Duplicates are not addressable, but stay.
    let source = fixture("names-duplicate.7z");
    let before = visit(&source).0;
    let mut seen = BTreeSet::new();
    let twice = before.iter().find(|file| !seen.insert(&file.0)).unwrap();
    let mut tx = edit(&source);
    assert_eq!(kind(tx.delete(&twice.0)), EditErrorKind::Ambiguous);
    tx.add("more", b"m").unwrap();
    let after = visit(&tx.commit_bytes().unwrap()).0;
    assert_eq!(after[..before.len()], before);
}

type Listed = BTreeMap<String, String>;

// Without the fields that an edit elsewhere in the archive may change. Empty
// ones are only shown if another entry has them.
fn without_place(mut entry: Listed) -> Listed {
    entry.retain(|field, value| {
        !["Packed Size", "Block"].contains(&field.as_str())
            && !value.is_empty()
            && (field, value.as_str()) != (&"Attributes".to_owned(), "D")
    });
    entry
}

// Makes each kind of change, and all together, and compares what both readers
// see with what was there. Returns whether the archive could be edited.
fn survives_edits(name: &str, source: &[u8]) -> bool {
    let mut opened = match Loader::from_bytes(source.to_vec(), "a.7z").edit() {
        Ok(opened) => opened,
        Err(error) => {
            let error = error.to_string();
            assert!(error.contains("self-extracting"), "{name}: {error}");
            return false;
        }
    };
    // A file of 0 bytes in a block is stored without one when that is repacked.
    let visit = |bytes: &[u8]| {
        let mut all = visit(bytes);
        for file in all.0.iter_mut().filter(|file| file.1.is_empty()) {
            file.2.compression_method = None;
        }
        all
    };
    let before = visit(source);
    let usable: Vec<usize> = (0..before.0.len())
        .filter(|&at| !before.0[at].1.is_empty() && opened.replace(&before.0[at].0, b"x").is_ok())
        .collect();
    let (Some(&first), Some(&last)) = (usable.first(), usable.last()) else {
        println!("{name}: nothing to change");
        return true;
    };
    let middle = usable[usable.len() / 2];
    let old_list = Seven::new(source).list().map(|list| list.1);
    let time = Timestamp::utc(1_000_000_001);
    // (replace, grow, shrink, delete, add, time)
    let all = [Some(first), None, Some(middle), Some(last)];
    let mut plans = vec![
        ("replace", [Some(middle), None, None, None], false, None),
        ("grow", [None, Some(first), None, None], false, None),
        ("shrink", [None, None, Some(last), None], false, None),
        ("delete", [None, None, None, Some(middle)], false, None),
        ("add", [None; 4], true, None),
        ("time", [None; 4], false, Some(middle)),
    ];
    if first < middle && middle < last {
        plans.push(("all", all, true, Some(first)));
    }
    for (what, [replace, grow, shrink, delete], adds, dated) in plans {
        let label = format!("{name}: {what}");
        let mut tx = edit(source);
        let mut files = before.0.clone();
        let mut list = old_list.clone();
        let mut dirty = BTreeSet::new();
        for (at, data) in [
            replace.map(|at| (at, text(70_000, at))),
            grow.map(|at| {
                let old = &files[at].1;
                (at, [old, &text(9000, 3)[..], old].concat())
            }),
            shrink.map(|at| (at, files[at].1[..files[at].1.len().div_ceil(2)].to_vec())),
        ]
        .into_iter()
        .flatten()
        {
            tx.replace(&files[at].0, data.clone()).unwrap();
            files[at].1 = data;
            dirty.insert(files[at].0.clone());
        }
        if let Some(at) = dated {
            let new = FileAttributes::new().with_modified(time);
            tx.set_attributes(&files[at].0, &new).unwrap();
            files[at].2.modified = Some(time);
            dirty.insert(files[at].0.clone());
        }
        if let Some(at) = delete {
            let (path, ..) = files.remove(at);
            tx.delete(&path).unwrap();
            if let Some(list) = &mut list {
                let count = list.len();
                list.retain(|entry| entry["Path"] != path);
                assert_eq!(list.len() + 1, count, "{label}");
            }
        }
        if adds {
            tx.add("added/new.txt", text(3000, 1)).unwrap();
        }
        let out = tx
            .commit_bytes()
            .unwrap_or_else(|error| panic!("{label}: {error}"));

        let mut after = visit(&out);
        assert_eq!(after.2, before.2, "{label}");
        // A folder that lost its only file is now an empty one.
        let gone = delete.map_or("", |at| &before.0[at].0);
        let mut folders = after.1.clone();
        folders.retain(|path| before.1.contains(path) || !gone.starts_with(&format!("{path}/")));
        assert_eq!(folders, before.1, "{label}");
        if adds {
            let added = after.0.pop().unwrap();
            assert_eq!((added.0, added.1), ("added/new.txt".into(), text(3000, 1)));
        }
        assert_eq!(after.0.len(), files.len(), "{label}");
        for (new, old) in after.0.iter().zip(&files) {
            assert!(new == old, "{label}: {}: {:?} {:?}", new.0, new.2, old.2);
        }
        if !is_whole(name) || name.contains("zstd") {
            continue;
        }

        independent(&out);
        let (Some(list), Some((_, mut new_list))) = (list, Seven::new(&out).list()) else {
            continue;
        };
        if adds {
            new_list.pop();
        }
        assert_eq!(new_list.len(), list.len(), "{label}");
        for (new, old) in new_list.into_iter().zip(list) {
            let (mut new, mut old) = (without_place(new), without_place(old));
            if old.get("Size").is_some_and(|size| size == "0") {
                for field in ["Method", "CRC"] {
                    new.remove(field);
                    old.remove(field);
                }
            }
            if dirty.contains(&old["Path"]) {
                let is_dated = dated.is_some_and(|at| before.0[at].0 == old["Path"]);
                for entry in [&mut new, &mut old] {
                    entry.remove("Size");
                    entry.remove("CRC");
                    if is_dated {
                        entry.remove("Modified");
                    }
                }
            }
            assert_eq!(new, old, "{label}");
        }
    }
    true
}

#[test]
fn every_fixture_keeps_what_was_not_edited() {
    for (name, source) in fixtures() {
        if name.starts_with("damaged") {
            continue;
        }
        assert!(survives_edits(&name, &source), "{name}");
    }
}

// Stored folders with these contents.
fn stored_streams(at: usize, contents: &[&[u8]], folders: &[u8]) -> Vec<u8> {
    let sizes: Vec<u8> = contents
        .iter()
        .flat_map(|it| number(it.len() as u64))
        .collect();
    let digests: Vec<u8> = contents
        .iter()
        .flat_map(|it| crc32(it).to_le_bytes())
        .collect();
    let count = contents.len() as u8;
    [
        &[6][..],
        &number(at as u64),
        &[count, 9],
        &sizes,
        &[0, 7, 0x0B, count],
        folders,
        &[0x0C],
        &sizes,
        &[0x0A, 1],
        &digests,
        &[0, 0],
    ]
    .concat()
}

const STORED_FOLDER: &[u8] = &[1, 1, 0];

// Two files with folder list, names, times and attributes in additional
// streams, as archives of 2001 and 2002 have the last three.
fn with_additional_streams(more: &[&[u8]], packs_header: bool) -> Vec<u8> {
    let files = [text(5000, 1), text(300, 2)];
    let names: Vec<u8> = "one.txt\0dir/two.txt\0"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    let times: Vec<u8> = [0x01C2_0000_1234_5678u64, 0x01C2_0000_0000_0001]
        .into_iter()
        .flat_map(u64::to_le_bytes)
        .collect();
    // Only the second file has any.
    let attributes = 0x21u32.to_le_bytes();
    let mut streams: Vec<&[u8]> = vec![&attributes, &names];
    let folders = STORED_FOLDER.repeat(2);
    streams.extend([&times[..], &folders]);
    streams.extend(more);
    let mut data = files.concat();
    let list = [&[0], &STORED_FOLDER.repeat(streams.len())[..]].concat();
    let mut main = stored_streams(0, &[&files[0], &files[1]], &[1, 3]);
    // One file for each folder, which 7zz only takes the digest of if told so.
    main.splice(main.len() - 1.., [8, 0, 0]);
    let header = [
        &[1, 3][..],
        &stored_streams(data.len(), &streams, &list),
        &[4],
        &main,
        &[5, 2],
        &property(0x11, &[1, 1]),
        &property(0x14, &[1, 1, 2]),
        &property(0x15, &[0, 0x40, 1, 0]),
        &[0, 0],
    ]
    .concat();
    data.extend(streams.concat());
    if !packs_header {
        return archive(&data, &header);
    }
    let list = [&[0], STORED_FOLDER].concat();
    let next = [&[0x17], &stored_streams(data.len(), &[&header], &list)[..]].concat();
    data.extend(header);
    archive(&data, &next)
}

#[test]
fn additional_streams_are_kept() {
    for packs_header in [false, true] {
        let source = with_additional_streams(&[], packs_header);
        let before = visit(&source).0;
        assert_eq!(before[1].0, "dir/two.txt");
        assert_eq!(before[1].1, text(300, 2));
        assert!(before[1].2.modified.is_some());
        assert!(survives_edits("additional", &source));

        let mut tx = edit(&source);
        tx.delete("one.txt").unwrap();
        let out = tx.commit_bytes().unwrap();
        // One each for attributes, names and times.
        let additional = [1, 3, 6, 0x81, 0x2C, 3, 9, 4, 24, 8];
        assert!(out.windows(additional.len()).any(|it| it == additional));
        let mut tx = edit(&out);
        tx.delete("dir/two.txt").unwrap();
        assert_eq!(tx.commit_bytes().unwrap(), EMPTY);

        // Without attributes there is nothing to store in a stream.
        let mut tx = edit(&source);
        tx.delete("dir/two.txt").unwrap();
        let out = tx.commit_bytes().unwrap();
        independent(&out);
        assert_eq!(visit(&out).0, before[..1]);
    }
}

#[test]
fn additional_streams_have_to_be_known_and_intact() {
    let refusal = |bytes: Vec<u8>| {
        let opened = Loader::from_bytes(bytes, "a.7z").edit();
        opened.err().unwrap().to_string()
    };
    let unused = refusal(with_additional_streams(&[b"?"], false));
    assert!(unused.contains("unknown use"), "{unused}");
    let mut damaged = with_additional_streams(&[], false);
    // Of the names.
    damaged[32 + 5300 + 4] ^= 1;
    let damaged = refusal(damaged);
    assert!(damaged.contains("CRC"), "{damaged}");
}

#[test]
#[ignore = "requires UNRETRO_SEVENZIP_SPECIMENS"]
fn specimens_keep_what_was_not_edited() {
    let folder = std::env::var_os("UNRETRO_SEVENZIP_SPECIMENS").unwrap();
    let (mut edited, mut refused) = (0, 0);
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        let source = std::fs::read(&path).unwrap();
        let name = path.file_name().unwrap().to_string_lossy();
        if source.windows(6).any(|bytes| bytes == &EMPTY[..6]) {
            if survives_edits(&name, &source) {
                edited += 1;
            } else {
                refused += 1;
            }
        }
    }
    println!("{edited} edited, {refused} refused");
}
