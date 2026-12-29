//! Folders created for files added to StuffIt archives, checked with unar.
#![cfg(all(feature = "edit", feature = "macintosh"))]
use std::collections::BTreeMap;
use std::process::Command;
use unretro::{
    EditErrorKind, EditLimits, EditTransaction, EntryType, Error, FileAttributes, Loader,
    VisitAction,
};

const NAME: &str = "a.sit";
const CLASSIC: &[u8] = include_bytes!("../testdata/stuffit/classic-m13-both-forks.sit");
const SIT5: &[u8] = include_bytes!("../testdata/stuffit/sit5-m13-both-forks.sit");
const CLASSIC_TREE: &[u8] = include_bytes!("../testdata/stuffit/classic-m0-tree.sit");
const SIT5_TREE: &[u8] = include_bytes!("../testdata/stuffit/sit5-m0-tree.sit");

type Files = BTreeMap<String, Vec<u8>>;

fn edit(bytes: &[u8]) -> EditTransaction {
    Loader::from_bytes(bytes.to_vec(), NAME).edit().unwrap()
}

fn edit_limited(bytes: &[u8], set: impl FnOnce(&mut EditLimits)) -> EditTransaction {
    let mut limits = EditLimits::default();
    set(&mut limits);
    Loader::from_bytes(bytes.to_vec(), NAME)
        .edit_with_limits(limits)
        .unwrap()
}

fn kind<T>(result: unretro::Result<T>) -> EditErrorKind {
    match result.err().expect("expected an edit error") {
        Error::Edit(err) => err.kind,
        err => panic!("{err}"),
    }
}

fn files(bytes: &[u8]) -> Files {
    let mut seen = Files::new();
    let report = Loader::from_bytes(bytes.to_vec(), NAME)
        .with_max_depth(1)
        .visit_with_report(EntryType::All, |e| {
            let path = e.path.strip_prefix("a.sit/").unwrap().to_owned();
            assert!(seen.insert(path, e.data.to_vec()).is_none());
            Ok(VisitAction::Handled)
        })
        .unwrap();
    assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
    seen
}

fn be16(b: &[u8], at: usize) -> usize {
    usize::from(u16::from_be_bytes(b[at..at + 2].try_into().unwrap()))
}
fn be32(b: &[u8], at: usize) -> usize {
    u32::from_be_bytes(b[at..at + 4].try_into().unwrap()) as usize
}

fn crc16(bytes: &[u8]) -> usize {
    let crc = bytes.iter().fold(0u16, |crc, &byte| {
        (0..8).fold(crc ^ u16::from(byte), |v, _| {
            (v >> 1) ^ (0xa001 & 0u16.wrapping_sub(v & 1))
        })
    });
    usize::from(crc)
}

fn crc16_without(bytes: &[u8], field: usize) -> usize {
    let mut bytes = bytes.to_vec();
    bytes[field..field + 2].fill(0);
    crc16(&bytes)
}

#[derive(Default)]
struct Chain {
    count: usize,
    plain: usize,
    end: usize,
}

struct Walk<'a> {
    bytes: &'a [u8],
    sit5: bool,
    folders: Vec<String>,
}

// Every link, count, size and checksum of containers.md 3.4 and 4.5 to 4.7,
// for the trailing layout that the writer uses.
impl Walk<'_> {
    fn chain(&mut self, mut at: usize, folder: usize, path: &str) -> Chain {
        let b = self.bytes;
        let mut chain = Chain::default();
        let mut previous = folder;
        loop {
            if folder == 0 && at == b.len() {
                chain.end = at;
                return chain;
            }
            let (links, name_at, name_len) = if self.sit5 {
                assert_eq!(b[at..at + 4], [0xa5; 4]);
                let size = be16(b, at + 6);
                let header = &b[at..at + size];
                assert_eq!(be16(b, at + 32), crc16_without(header, 32));
                (at + 18, at + 48, be16(b, at + 30))
            } else {
                assert_eq!(be16(b, at + 110), crc16(&b[at..at + 110]));
                (at + 50, at + 3, usize::from(b[at + 2]))
            };
            assert_eq!(be32(b, links), previous, "previous of {at}");
            assert_eq!(be32(b, links + 8), folder, "parent of {at}");
            let next = be32(b, links + 4);
            let marker = if self.sit5 {
                b[at + 9] == 0x40 && name_len == 0
            } else {
                b[at..at + 2] == [0x21; 2]
            };
            if marker {
                assert_ne!(folder, 0);
                assert_eq!(next, 0);
                if self.sit5 {
                    assert_eq!(be16(b, at + 6), 48);
                    assert_eq!(be32(b, at + 34), 0xffff_ffff);
                    assert_eq!(be32(b, at + 38), 0);
                }
                chain.end = at + if self.sit5 { 48 } else { 112 };
                return chain;
            }
            let name = String::from_utf8_lossy(&b[name_at..name_at + name_len]);
            let path = format!("{path}{name}");
            let is_folder = if self.sit5 {
                b[at + 9] & 0x40 != 0
            } else {
                assert_eq!(be16(b, at + 34), crc16(&b[at + 2..at + 34]));
                b[at..at + 2] == [0x20; 2]
            };
            let (body, plain) = if self.sit5 {
                let block = at + be16(b, at + 6);
                let fork = b[block + 1] & 1 != 0;
                let end = block + 36 + usize::from(fork) * 14;
                assert_eq!(be16(b, block + 2), crc16_without(&b[block..end], 2));
                let (resource, packed) = if fork {
                    (be32(b, block + 36), be32(b, block + 40))
                } else {
                    (0, 0)
                };
                if is_folder {
                    (end, 0)
                } else {
                    let end = end + packed + be32(b, at + 38);
                    (end, resource + be32(b, at + 34))
                }
            } else if is_folder {
                (at + 112, 0)
            } else {
                (
                    at + 112 + be32(b, at + 92) + be32(b, at + 96),
                    be32(b, at + 84) + be32(b, at + 88),
                )
            };
            let after = if is_folder {
                self.folders.push(path.clone());
                let inner = self.chain(body, at, &format!("{path}/"));
                let (count, first, total) = if self.sit5 {
                    (be16(b, at + 46), be32(b, at + 34), be32(b, at + 38))
                } else {
                    assert_eq!(be32(b, at + 96), inner.end - body, "size of {path}");
                    (be16(b, at + 48), be32(b, at + 62), be32(b, at + 88))
                };
                assert_eq!(count, inner.count, "count of {path}");
                assert_eq!(first, body, "first child of {path}");
                assert_eq!(total, inner.plain, "content of {path}");
                chain.plain += inner.plain;
                inner.end
            } else {
                chain.plain += plain;
                body
            };
            chain.count += 1;
            let last = folder == 0 && after == b.len();
            assert_eq!(next, if last { 0 } else { after }, "next of {path}");
            previous = at;
            at = after;
        }
    }
}

/// Check the structure and return the stored folders in order.
fn folders(bytes: &[u8]) -> Vec<String> {
    let sit5 = bytes[0..4] != *b"SIT!";
    let mut walk = Walk {
        bytes,
        sit5,
        folders: Vec::new(),
    };
    let root = if sit5 { 114 } else { 22 };
    let top = walk.chain(root, 0, "");
    let (size, count) = if sit5 { (84, 92) } else { (6, 4) };
    assert_eq!(be32(bytes, size), bytes.len());
    assert_eq!(be16(bytes, count), top.count);
    if sit5 {
        assert_eq!(be32(bytes, 88), 114);
        assert_eq!(be32(bytes, 94), 114);
        assert_eq!(be16(bytes, 98), crc16_without(&bytes[..114], 98));
    }
    walk.folders
}

fn sidecar_resource(sidecar: &[u8]) -> &[u8] {
    let entry = sidecar[26..]
        .chunks_exact(12)
        .take(be16(sidecar, 24))
        .find(|e| be32(e, 0) == 2)
        .unwrap();
    &sidecar[be32(entry, 4)..][..be32(entry, 8)]
}

/// Test all checksums and extract every file with The Unarchiver.
fn independent(bytes: &[u8]) {
    independent_forks(bytes, &[]);
}

fn independent_forks(bytes: &[u8], forks: &[(&str, &[u8])]) {
    let expected = files(bytes);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(NAME);
    std::fs::write(&path, bytes).unwrap();
    let run = |command: &mut Command| {
        let out = match command.output() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return false,
            out => out.unwrap(),
        };
        assert!(
            out.status.success(),
            "{} {}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        true
    };
    if !run(Command::new("lsar").arg("-t").arg(&path)) {
        return;
    }
    let out = dir.path().join("out");
    if !run(Command::new("unar")
        .args(["-D", "-nr", "-k", "visible", "-o"])
        .arg(&out)
        .arg(&path))
    {
        return;
    }
    for folder in folders(bytes) {
        assert!(out.join(&folder).is_dir(), "{folder}");
    }
    for (path, data) in expected {
        // unar leaves out the empty data fork of a file with a resource fork.
        if !data.is_empty() || !out.join(format!("{path}.rsrc")).exists() {
            assert_eq!(std::fs::read(out.join(&path)).unwrap(), data, "{path}");
        }
    }
    for (owner, fork) in forks {
        let sidecar = std::fs::read(out.join(format!("{owner}.rsrc"))).unwrap();
        assert_eq!(sidecar_resource(&sidecar), *fork, "{owner}");
    }
}

#[test]
fn new_folders_are_shared_and_keep_the_first_spelling() {
    for original in [CLASSIC, SIT5] {
        let mut tx = edit(original);
        tx.add("New/Sub/file", b"one").unwrap();
        tx.add("NEW/sub/other", b"two").unwrap();
        tx.add("new/leaf", b"three").unwrap();
        tx.add("new/Other/Deep/x", []).unwrap();
        tx.add("root", b"four").unwrap();
        assert_eq!(tx.read("new/SUB/FILE").unwrap(), b"one");
        let out = tx.commit_bytes().unwrap();
        assert_eq!(
            folders(&out),
            ["New", "New/Sub", "New/Other", "New/Other/Deep"]
        );
        let mut expected = files(original);
        for (path, data) in [
            ("New/Sub/file", b"one".as_slice()),
            ("New/Sub/other", b"two"),
            ("New/leaf", b"three"),
            ("New/Other/Deep/x", b""),
            ("root", b"four"),
        ] {
            expected.insert(path.to_owned(), data.to_vec());
        }
        assert_eq!(files(&out), expected);
        independent(&out);
    }
}

#[test]
fn new_folders_join_an_existing_tree_with_other_edits() {
    for original in [CLASSIC_TREE, SIT5_TREE] {
        let icon = "Top Folder/Middle/Deep/icon file";
        let mut tx = edit(original);
        tx.add("top folder/EMPTY folder/New/a", b"a").unwrap();
        tx.add("Top Folder/Middle/Added/b", b"b").unwrap();
        tx.add("Outside/c", b"c").unwrap();
        tx.replace(icon, b"changed").unwrap();
        tx.delete("Top Folder/alpha.txt").unwrap();
        let out = tx.commit_bytes().unwrap();
        let mut expected = files(original);
        expected.remove("Top Folder/alpha.txt").unwrap();
        for (path, data) in [
            (icon, b"changed".as_slice()),
            ("Top Folder/Empty Folder/New/a", b"a"),
            ("Top Folder/Middle/Added/b", b"b"),
            ("Outside/c", b"c"),
        ] {
            expected.insert(path.to_owned(), data.to_vec());
        }
        assert_eq!(files(&out), expected);
        let mut paths = folders(&edit_noop(original));
        paths.extend(
            [
                "Top Folder/Empty Folder/New",
                "Top Folder/Middle/Added",
                "Outside",
            ]
            .map(String::from),
        );
        paths.sort();
        let mut found = folders(&out);
        found.sort();
        assert_eq!(found, paths);
        independent(&out);

        // The created folders are ordinary ones to the next edit.
        let mut tx = edit(&out);
        tx.add("OUTSIDE/more/d", b"d").unwrap();
        tx.replace("Outside/c", b"c2").unwrap();
        tx.delete("Top Folder/Empty Folder/New/a").unwrap();
        let out = tx.commit_bytes().unwrap();
        expected.remove("Top Folder/Empty Folder/New/a").unwrap();
        expected.insert("Outside/more/d".into(), b"d".to_vec());
        expected.insert("Outside/c".into(), b"c2".to_vec());
        assert_eq!(files(&out), expected);
        let stored = folders(&out);
        assert!(stored.contains(&"Top Folder/Empty Folder/New".to_owned()));
        assert!(stored.contains(&"Outside/more".to_owned()));
        independent(&out);

        let mut tx = edit(&out);
        tx.add("Top Folder/Empty Folder/New/again", b"e").unwrap();
        let out = tx.commit_bytes().unwrap();
        assert_eq!(folders(&out), stored);
        independent(&out);
    }
}

// Rewrite the archive in the layout of the writer.
fn edit_noop(bytes: &[u8]) -> Vec<u8> {
    let mut tx = edit(bytes);
    tx.add("noop", []).unwrap();
    tx.commit_bytes().unwrap()
}

#[test]
fn forks_and_attributes_are_stored_in_new_folders() {
    for original in [CLASSIC, SIT5] {
        let mut tx = edit(original);
        let attributes = FileAttributes::new().with_type_creator(*b"APPL", *b"TEST");
        tx.add_with("Apps/Tools/App", b"data", &attributes).unwrap();
        tx.add("apps/tools/app/..namedfork/rsrc", b"resource")
            .unwrap();
        assert_eq!(
            kind(tx.add("Lone/file/..namedfork/rsrc", b"x")),
            EditErrorKind::NotFound
        );
        let out = tx.commit_bytes().unwrap();
        assert_eq!(folders(&out), ["Apps", "Apps/Tools"]);
        let fork = edit(&out).read("Apps/Tools/App/..namedfork/rsrc").unwrap();
        assert_eq!(fork, b"resource");
        let mut found = None;
        Loader::from_bytes(out.clone(), NAME)
            .with_max_depth(1)
            .visit(EntryType::All, |e| {
                if e.path == "a.sit/Apps/Tools/App" {
                    found = e.metadata.map(|m| (m.type_code, m.creator_code));
                }
                Ok(VisitAction::Handled)
            })
            .unwrap();
        assert_eq!(found, Some((Some(*b"APPL"), Some(*b"TEST"))));
        independent_forks(&out, &[("Apps/Tools/App", b"resource")]);
    }
}

#[test]
fn refused_additions_stage_nothing() {
    for original in [CLASSIC, SIT5] {
        let mut tx = edit(original);
        for path in [
            "New/../file",
            "New//file",
            "New/./file",
            "New/a:b/file",
            "New/..namedfork/file",
            "both forks/..namedfork/other",
        ] {
            assert_eq!(kind(tx.add(path, [])), EditErrorKind::InvalidPath, "{path}");
        }
        let long = "n".repeat(32);
        if original == CLASSIC {
            for path in [format!("{long}/f"), format!("New/{long}/f"), "Né/f".into()] {
                assert_eq!(kind(tx.add(&path, [])), EditErrorKind::InvalidPath);
            }
        } else {
            let path = format!("{}/f", "n".repeat(65_488));
            assert_eq!(kind(tx.add(&path, [])), EditErrorKind::InvalidPath);
        }
        assert_eq!(
            kind(tx.add("Both Forks/child", [])),
            EditErrorKind::Conflict
        );
        tx.add("added", []).unwrap();
        assert_eq!(kind(tx.add("Added/child", [])), EditErrorKind::Conflict);
        tx.add("Folder/f", []).unwrap();
        assert_eq!(kind(tx.add("folder", [])), EditErrorKind::AlreadyExists);
        assert_eq!(kind(tx.add("folder/F", [])), EditErrorKind::AlreadyExists);
        let out = tx.commit_bytes().unwrap();
        assert_eq!(folders(&out), ["Folder"]);
        assert_eq!(files(&out).len(), files(original).len() + 2);
    }
}

#[test]
fn stuffit5_folders_store_utf8_names() {
    let name = "Długi folder ".repeat(4) + "é";
    let mut tx = edit(SIT5);
    tx.add(&format!("{name}/plik"), b"x").unwrap();
    let out = tx.commit_bytes().unwrap();
    assert_eq!(folders(&out), [name.as_str()]);
    assert_eq!(files(&out)[&format!("{name}/plik")], b"x");
    independent(&out);
}

#[test]
fn folders_nest_as_deeply_as_the_reader_allows() {
    for (original, deepest) in [(CLASSIC, 64), (SIT5, 63)] {
        let path = "d/".repeat(deepest) + "f";
        let mut tx = edit(original);
        assert_eq!(
            kind(tx.add(&format!("d/{path}"), [])),
            EditErrorKind::InvalidPath
        );
        tx.add(&path, b"deep").unwrap();
        let out = tx.commit_bytes().unwrap();
        assert_eq!(folders(&out).len(), deepest);
        assert_eq!(files(&out)[&path], b"deep");
        independent(&out);
        assert_eq!(
            kind(edit(&out).add(&format!("d/{path}"), [])),
            EditErrorKind::InvalidPath
        );
    }
}

#[test]
fn created_folders_count_towards_the_limits() {
    for original in [CLASSIC, SIT5] {
        // The sample is one file with two forks.
        let members = |n| edit_limited(original, |l| l.max_members = n);
        let mut tx = members(4);
        assert_eq!(kind(tx.add("a/b/f", [])), EditErrorKind::ResourceLimit);
        tx.add("a/f", []).unwrap();
        let out = tx.commit_bytes().unwrap();
        assert_eq!(folders(&out), ["a"]);

        // Sharing a folder does not count it twice.
        let mut tx = members(5);
        tx.add("a/f", []).unwrap();
        tx.add("A/g", []).unwrap();
        tx.commit_bytes().unwrap();
        let mut tx = members(5);
        tx.add("a/f", []).unwrap();
        tx.add("b/g", []).unwrap();
        assert_eq!(kind(tx.commit_bytes()), EditErrorKind::ResourceLimit);

        let build = |max: u64| {
            let mut tx = edit_limited(original, |l| l.max_output_bytes = max);
            tx.add("a/b/f", b"data").map(|()| tx.commit_bytes())
        };
        let size = build(u64::MAX).unwrap().unwrap().len() as u64;
        assert_eq!(build(size).unwrap().unwrap().len() as u64, size);
        assert_eq!(kind(build(size - 1).unwrap()), EditErrorKind::ResourceLimit);
        // Too small for the new records alone.
        assert_eq!(kind(build(400)), EditErrorKind::ResourceLimit);
    }
}

#[test]
fn names_of_created_folders_count_towards_the_limit() {
    for original in [CLASSIC, SIT5] {
        let open = |names| {
            let mut limits = EditLimits::default();
            limits.max_name_bytes = names;
            Loader::from_bytes(original.to_vec(), NAME).edit_with_limits(limits)
        };
        let base = (0..1000).find(|&names| open(names).is_ok()).unwrap();
        let path = "Folder/Sub/f";
        let folders_only = "Folder".len() + "Folder/Sub".len();
        let all = folders_only + path.len();
        // Too little for the folders, and for the file besides them.
        for names in [folders_only - 1, all - 1] {
            let mut tx = open(base + names).unwrap();
            assert_eq!(kind(tx.add(path, [])), EditErrorKind::ResourceLimit);
            tx.add("A/f", b"kept").unwrap();
            let out = tx.commit_bytes().unwrap();
            assert_eq!(folders(&out), ["A"]);
            assert_eq!(files(&out)["A/f"], b"kept");
        }
        let mut tx = open(base + all).unwrap();
        tx.add(path, []).unwrap();
        let out = tx.commit_bytes().unwrap();
        assert_eq!(folders(&out), ["Folder", "Folder/Sub"]);

        // Folders staged by earlier adds are counted when writing.
        let mut tx = open(base + 7).unwrap();
        tx.add("A/f", []).unwrap();
        tx.add("B/f", []).unwrap();
        assert_eq!(kind(tx.commit_bytes()), EditErrorKind::ResourceLimit);
        let mut tx = open(base + 7).unwrap();
        tx.add("A/f", []).unwrap();
        tx.add("a/g", []).unwrap();
        tx.commit_bytes().unwrap();
    }
}

#[test]
fn limits_of_nested_archives_are_shared() {
    for original in [CLASSIC, SIT5] {
        let mut tx = edit(original);
        tx.add("in/one.sit", original).unwrap();
        tx.add("in/two.sit", original).unwrap();
        let outer = tx.commit_bytes().unwrap();
        // One folder and three files outside, one file in each child, then
        // two new files in one new folder each.
        for (limit, fits) in [
            (1 + 3 * 2 + 2 * 2 + 4, true),
            (1 + 3 * 2 + 2 * 2 + 3, false),
        ] {
            let mut tx = edit_limited(&outer, |l| l.max_members = limit);
            for child in ["in/one.sit", "in/two.sit"] {
                let mut child = tx.container(child).unwrap();
                child.add("New/f", b"nested").unwrap();
            }
            if !fits {
                assert_eq!(kind(tx.commit_bytes()), EditErrorKind::ResourceLimit);
                continue;
            }
            // Reading encodes the child, which must not count its folder twice.
            tx.read("in/one.sit").unwrap();
            let out = tx.commit_bytes().unwrap();
            independent(&out);
            let stored = files(&out);
            for child in ["in/one.sit", "in/two.sit"] {
                assert_eq!(folders(&stored[child]), ["New"]);
                assert_eq!(files(&stored[child])["New/f"], b"nested");
                independent(&stored[child]);
            }
        }
    }
}

#[test]
fn a_folder_holds_at_most_65535_children() {
    for original in [CLASSIC, SIT5] {
        let mut tx = edit(original);
        for i in 0..65_535 {
            tx.add(&format!("full/{i}"), []).unwrap();
        }
        let out = tx.commit_bytes().unwrap();
        assert_eq!(files(&out).len(), files(original).len() + 65_535);
        let mut tx = edit(&out);
        tx.add("full/new/f", []).unwrap();
        assert_eq!(kind(tx.commit_bytes()), EditErrorKind::ResourceLimit);
    }
}

#[test]
fn paths_too_long_for_the_reader_are_not_written() {
    let name = "n".repeat(60_000);
    let add = |count: usize| {
        let mut tx = edit(SIT5);
        for i in 0..count {
            tx.add(&format!("{name}/{i}"), []).unwrap();
        }
        tx.commit_bytes()
    };
    assert_eq!(files(&add(10).unwrap()).len(), files(SIT5).len() + 10);
    assert_eq!(kind(add(40)), EditErrorKind::ResourceLimit);
}

#[test]
fn shrinking_an_archive_keeps_its_paths_readable() {
    let folder = "n".repeat(60_000);
    let mut tx = edit(SIT5);
    for i in 0..30 {
        tx.add(&format!("{folder}/{i}"), []).unwrap();
    }
    // The reader allows 16 path bytes per archive byte.
    tx.add("filler", vec![0; 100_000]).unwrap();
    let source = tx.commit_bytes().unwrap();
    let count = files(&source).len();

    let mut tx = edit(&source);
    tx.delete("filler").unwrap();
    assert_eq!(kind(tx.commit_bytes()), EditErrorKind::ResourceLimit);
    let mut tx = edit(&source);
    tx.replace("filler", []).unwrap();
    assert_eq!(kind(tx.commit_bytes()), EditErrorKind::ResourceLimit);

    // Fewer long paths make the same deletion possible.
    let mut tx = edit(&source);
    tx.delete("filler").unwrap();
    for i in 0..20 {
        tx.delete(&format!("{folder}/{i}")).unwrap();
    }
    assert_eq!(files(&tx.commit_bytes().unwrap()).len(), count - 21);
}

#[test]
fn empty_folders_get_records_of_their_own() {
    for original in [CLASSIC_TREE, SIT5_TREE] {
        let mut tx = edit(original);
        tx.add_directory("New/Sub").unwrap();
        tx.add_directory("top folder/MIDDLE/Hollow").unwrap();
        tx.add("new/sub/later", b"x").unwrap();
        assert_eq!(kind(tx.add_directory("NEW")), EditErrorKind::AlreadyExists);
        tx.delete("top folder/empty folder").unwrap();
        let out = tx.commit_bytes().unwrap();
        let mut expected = folders(&edit_noop(original));
        expected.retain(|path| path != "Top Folder/Empty Folder");
        expected.extend(["New", "New/Sub", "Top Folder/Middle/Hollow"].map(String::from));
        expected.sort();
        let mut found = folders(&out);
        found.sort();
        assert_eq!(found, expected);
        independent(&out);

        // A whole tree goes in one transaction.
        let mut tx = edit(&out);
        for path in files(&out).keys() {
            if !path.contains("/..namedfork") {
                tx.delete(path).unwrap();
            }
        }
        for folder in found.iter().rev() {
            tx.delete(folder).unwrap();
        }
        let out = tx.commit_bytes().unwrap();
        let count = if original == SIT5_TREE { 92 } else { 4 };
        assert_eq!(be16(&out, count), 0);
        assert!(files(&out).is_empty());
    }
}

#[test]
fn empty_folders_nest_as_deeply_as_a_parent_may() {
    for (original, deepest) in [(CLASSIC, 64), (SIT5, 63)] {
        let path = |n: usize| vec!["d"; n].join("/");
        let mut tx = edit(original);
        assert_eq!(
            kind(tx.add_directory(&path(deepest + 1))),
            EditErrorKind::InvalidPath
        );
        tx.add_directory(&path(deepest)).unwrap();
        let out = tx.commit_bytes().unwrap();
        assert_eq!(folders(&out).len(), deepest);
        independent(&out);
        // It takes a file.
        let mut tx = edit(&out);
        tx.add(&format!("{}/f", path(deepest)), b"x").unwrap();
        independent(&tx.commit_bytes().unwrap());
    }
}
