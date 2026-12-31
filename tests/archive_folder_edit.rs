//! Empty folders in the archives and volumes that store folder records.
#![cfg(all(
    feature = "edit",
    feature = "amiga",
    feature = "dos",
    feature = "macintosh"
))]

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::process::Command;

use unretro::{EditErrorKind, EditLimits, EditTransaction, EntryType, Error, Loader, VisitAction};

const RAR4: &[u8] = b"Rar!\x1a\x07\0\xcf\x90\x73\0\0\x0d\0\0\0\0\0\0\0\xc4\x3d\x7b\0\x40\x07\0";
const RAR5: &[u8] = b"Rar!\x1a\x07\x01\0\xc5\x1a\x33\x32\x03\x01\0\0\x19\xb2\x3a\x35\x03\x05\0\0";

type Files = BTreeMap<String, Vec<u8>>;

fn edit(bytes: &[u8], name: &str) -> EditTransaction {
    Loader::from_bytes(bytes.to_vec(), name).edit().unwrap()
}

fn kind<T>(result: unretro::Result<T>) -> EditErrorKind {
    match result.err().expect("expected an edit error") {
        Error::Edit(err) => err.kind,
        err => panic!("{err}"),
    }
}

fn read(bytes: &[u8], name: &str) -> (Files, BTreeSet<String>) {
    let inside = |path: &str| path.strip_prefix(&format!("{name}/")).unwrap().to_owned();
    let mut files = Files::new();
    // Only its name tells what an LHA archive without members is.
    if bytes == [0] {
        return Default::default();
    }
    let report = Loader::from_bytes(bytes.to_vec(), name)
        .with_max_depth(1)
        .visit_with_report(EntryType::All, |e| {
            assert!(files.insert(inside(e.path), e.data.to_vec()).is_none());
            Ok(VisitAction::Handled)
        })
        .unwrap();
    assert!(
        report.diagnostics.is_empty(),
        "{name}: {:?}",
        report.diagnostics
    );
    let folders: BTreeSet<_> = report.empty_directories.iter().map(|p| inside(p)).collect();
    assert_eq!(folders.len(), report.empty_directories.len());
    (files, folders)
}

fn empty_folders(bytes: &[u8], name: &str) -> Vec<String> {
    read(bytes, name).1.into_iter().collect()
}

// Without any members.
fn formats() -> Vec<(&'static str, Vec<u8>)> {
    let mut volume = Vec::new();
    flate2::read::GzDecoder::new(&include_bytes!("../testdata/fat/notes-16.img.gz")[..])
        .read_to_end(&mut volume)
        .unwrap();
    [
        ("a.lha", vec![0]),
        (
            "a.arj",
            include_bytes!("../testdata/arj/m0.arj").to_vec(),
        ),
        ("old.rar", b"RE~^\x07\0\0".to_vec()),
        ("four.rar", RAR4.to_vec()),
        (
            "a.7z",
            include_bytes!("../testdata/7z/solid-on.7z").to_vec(),
        ),
        ("five.rar", RAR5.to_vec()),
        (
            "classic.sit",
            include_bytes!("../testdata/stuffit/classic-m0-tree.sit").to_vec(),
        ),
        (
            "five.sit",
            include_bytes!("../testdata/stuffit/sit5-m0-tree.sit").to_vec(),
        ),
        (
            "a.cpt",
            include_bytes!("../testdata/compactpro/test-image.cpt").to_vec(),
        ),
        (
            "new.cpio",
            include_bytes!("../testdata/cpio/newc.cpio").to_vec(),
        ),
        (
            "odc.cpio",
            include_bytes!("../testdata/cpio/odc.cpio").to_vec(),
        ),
        (
            "bin.cpio",
            include_bytes!("../testdata/cpio/bin.cpio").to_vec(),
        ),
        (
            "a.xar",
            include_bytes!("../testdata/xar/gzip.xar").to_vec(),
        ),
        ("a.img", volume),
    ]
    .map(|(name, bytes)| {
        let mut tx = edit(&bytes, name);
        let (files, mut parents) = read(&bytes, name);
        // The resource fork goes along.
        let files: BTreeSet<_> = files
            .keys()
            .map(|path| path.split("/..namedfork").next().unwrap().to_owned())
            .collect();
        for path in &files {
            tx.delete(path).unwrap();
        }
        // A symbolic link, which is not listed.
        if name.ends_with(".cpio") || name.ends_with(".xar") {
            tx.delete("docs/link").unwrap();
        }
        for path in files.iter().chain(&parents.clone()) {
            for (at, _) in path.match_indices('/') {
                parents.insert(path[..at].to_owned());
            }
        }
        // Folders without a record of their own go with their files.
        for path in parents.iter().rev() {
            if let Err(error) = tx.delete(path) {
                let implied = matches!(&error, Error::Edit(e)
                    if matches!(e.kind, EditErrorKind::UnsupportedMember | EditErrorKind::NotFound));
                assert!(implied, "{name}: {path}: {error}");
            }
        }
        let bytes = tx.commit_bytes().unwrap();
        let (files, folders) = read(&bytes, name);
        assert!(files.is_empty() && folders.is_empty(), "{name}");
        (name, bytes)
    })
    .into()
}

fn run(program: &str, args: &[&str]) -> Option<String> {
    match Command::new(program).args(args).output() {
        Ok(o) => {
            let out = String::from_utf8_lossy(&o.stdout).into_owned();
            let err = String::from_utf8_lossy(&o.stderr);
            assert!(o.status.success(), "{program} {args:?}: {out} {err}");
            Some(out)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => panic!("{program}: {e}"),
    }
}

fn tree(root: &std::path::Path, below: &str, files: &mut Files, folders: &mut BTreeSet<String>) {
    let mut empty = true;
    for entry in std::fs::read_dir(root.join(below)).unwrap() {
        empty = false;
        let name = entry.unwrap().file_name().into_string().unwrap();
        let path = if below.is_empty() {
            name
        } else {
            format!("{below}/{name}")
        };
        if root.join(&path).is_dir() {
            tree(root, &path, files, folders);
        } else {
            files.insert(path.clone(), std::fs::read(root.join(path)).unwrap());
        }
    }
    if empty && !below.is_empty() {
        folders.insert(below.to_owned());
    }
}

// Every tool that reads the format extracts the same tree as this crate.
fn independent(bytes: &[u8], name: &str) {
    let expected = read(bytes, name);
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join(name);
    std::fs::write(&path, bytes).unwrap();
    let path = path.to_str().unwrap();
    let tools: &[&str] = match name {
        "a.lha" => &["7zz", "unar", "lha", "bsdtar"],
        "a.arj" | "a.img" => &["7zz"],
        "a.7z" => &["7zz", "unar", "bsdtar"],
        "four.rar" | "five.rar" => &["7zz", "unar", "unrar", "bsdtar"],
        "old.rar" => &["unrar"],
        "a.xar" => &["xar", "bsdtar"],
        name if name.ends_with(".cpio") => &["7zz", "bsdtar"],
        _ => &["unar"],
    };
    for (i, tool) in tools.iter().enumerate() {
        let out = temp.path().join(format!("out{i}"));
        std::fs::create_dir(&out).unwrap();
        let to = out.to_str().unwrap();
        let ran = match *tool {
            "7zz" => run(tool, &["x", "-y", &format!("-o{to}"), path]),
            "unar" => run(tool, &["-D", "-nr", "-o", to, path]),
            "xar" => run(tool, &["-xf", path, "-C", to]),
            "lha" => run(tool, &[&format!("xfw={to}"), path]),
            "unrar" => run(tool, &["x", "-y", path, &format!("{to}/")]),
            _ => run(tool, &["-xf", path, "-C", to]),
        };
        if ran.is_some() {
            let (mut files, mut folders) = Default::default();
            tree(&out, "", &mut files, &mut folders);
            assert_eq!((files, folders), expected, "{tool}: {name}");
        }
    }
}

#[test]
fn folders_are_added_reported_and_deleted() {
    for (name, source) in formats() {
        let mut tx = edit(&source, name);
        tx.add("keep", b"untouched").unwrap();
        tx.add_directory("hollow").unwrap();
        tx.add_directory("docs/new/deep").unwrap();
        tx.add_directory("used").unwrap();
        tx.add("used/file", b"data").unwrap();
        tx.add_directory("used/A longer name").unwrap();
        assert_eq!(
            kind(tx.add_directory("hollow")),
            EditErrorKind::AlreadyExists
        );
        assert_eq!(kind(tx.add_directory("used")), EditErrorKind::AlreadyExists);
        assert_eq!(kind(tx.add_directory("docs")), EditErrorKind::AlreadyExists);
        assert_eq!(kind(tx.add_directory("keep/x")), EditErrorKind::Conflict);
        assert_eq!(kind(tx.delete("hollow")), EditErrorKind::Conflict);
        for path in ["", "/", "new/", "/new", "./new", "a//b", "../new", "new/."] {
            assert_eq!(
                kind(tx.add_directory(path)),
                EditErrorKind::InvalidPath,
                "{name}: {path}"
            );
        }
        let out = tx.commit_bytes().unwrap();
        assert_eq!(
            empty_folders(&out, name),
            ["docs/new/deep", "hollow", "used/A longer name"],
            "{name}"
        );
        independent(&out, name);

        let mut tx = edit(&out, name);
        assert_eq!(kind(tx.delete("used")), EditErrorKind::Conflict);
        tx.delete("used/file").unwrap();
        assert_eq!(kind(tx.delete("used")), EditErrorKind::Conflict);
        tx.delete("used/A longer name").unwrap();
        tx.delete("used").unwrap();
        assert_eq!(kind(tx.delete("used")), EditErrorKind::NotFound);
        assert_eq!(kind(tx.add("used/x", b"")), EditErrorKind::Conflict);
        tx.add("docs/new/deep/file", b"x").unwrap();
        assert_eq!(kind(tx.delete("docs/new/deep")), EditErrorKind::Conflict);
        tx.delete("hollow").unwrap();
        let out = tx.commit_bytes().unwrap();
        let (files, folders) = read(&out, name);
        assert!(folders.is_empty(), "{name}: {folders:?}");
        assert_eq!(
            files.into_iter().collect::<Vec<_>>(),
            [
                ("docs/new/deep/file".to_owned(), b"x".to_vec()),
                ("keep".to_owned(), b"untouched".to_vec())
            ]
        );
        independent(&out, name);
        // Its name is free again.
        edit(&out, name).add_directory("used").unwrap();
    }
}

#[test]
fn adding_and_deleting_a_folder_restores_the_archive() {
    for (name, source) in formats() {
        let mut tx = edit(&source, name);
        tx.add("keep", b"untouched").unwrap();
        let source = tx.commit_bytes().unwrap();
        let mut tx = edit(&source, name);
        tx.add_directory("a folder with a long name").unwrap();
        let added = tx.commit_bytes().unwrap();
        assert_ne!(added, source);
        let mut tx = edit(&added, name);
        tx.delete("a folder with a long name").unwrap();
        let out = tx.commit_bytes().unwrap();
        // A volume keeps the cleared slots and clusters.
        if name != "a.img" {
            assert_eq!(out, source, "{name}");
        }
    }
}

#[test]
fn a_staged_folder_counts_once_towards_the_limits() {
    for (name, source) in formats() {
        let with = |change: &dyn Fn(&mut EditLimits)| {
            let mut limits = EditLimits::default();
            change(&mut limits);
            Loader::from_bytes(source.clone(), name).edit_with_limits(limits)
        };
        // The volume itself may count.
        let base = (0..99)
            .find(|&n| with(&|l| l.max_members = n).is_ok())
            .unwrap();
        let mut tx = with(&|l| l.max_members = base + 1).unwrap();
        tx.add_directory("d").unwrap();
        assert_eq!(kind(tx.add_directory("e")), EditErrorKind::ResourceLimit);
        assert_eq!(empty_folders(&tx.commit_bytes().unwrap(), name), ["d"]);

        let base = (0..99)
            .find(|&n| with(&|l| l.max_name_bytes = n).is_ok())
            .unwrap();
        let mut tx = with(&|l| l.max_name_bytes = base + 3).unwrap();
        assert_eq!(kind(tx.add_directory("ddd")), EditErrorKind::ResourceLimit);
        tx.add_directory("dd").unwrap();
        assert_eq!(empty_folders(&tx.commit_bytes().unwrap(), name), ["dd"]);
    }
}

#[test]
fn folder_paths_keep_to_the_limits_of_the_format() {
    let long = |n| "n".repeat(n);
    for (name, source) in formats() {
        let longest = match name {
            "a.lha" => long(232),
            "a.arj" => long(2568),
            "old.rar" | "a.img" => long(255),
            "four.rar" | "five.rar" => long(65503),
            "classic.sit" => long(31),
            "a.cpt" => long(31),
            _ => continue,
        };
        let mut tx = edit(&source, name);
        assert_eq!(
            kind(tx.add_directory(&format!("{longest}n"))),
            EditErrorKind::InvalidPath,
            "{name}"
        );
        assert_eq!(
            kind(tx.add_directory("bl\u{fc}")),
            EditErrorKind::InvalidPath
        );
        tx.add_directory(&longest)
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        let out = tx.commit_bytes().unwrap();
        assert_eq!(empty_folders(&out, name), [longest], "{name}");
    }
    // Reserved for the forks of a file.
    for (name, source) in formats() {
        if [".sit", ".cpt", ".xar"]
            .iter()
            .any(|end| name.ends_with(end))
        {
            let mut tx = edit(&source, name);
            tx.add("file", b"").unwrap();
            for path in ["..namedfork", "x/..namedfork/rsrc", "file/..namedfork/rsrc"] {
                assert_eq!(kind(tx.add_directory(path)), EditErrorKind::InvalidPath);
            }
        }
    }
}

struct Rng(u64);
impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 16) as usize % n
    }
}

// Folders that were added on their own stay until they are deleted.
#[test]
fn random_edits_match_a_model() {
    for (seed, (name, mut bytes)) in formats().into_iter().enumerate() {
        let mut rng = Rng(0x9e37_79b9 + seed as u64);
        let mut files = Files::new();
        let mut folders = BTreeSet::<String>::new();
        // These formats create a record for every parent.
        let records = !matches!(name, "a.lha" | "a.arj" | "a.7z")
            && ![".rar", ".cpio"].iter().any(|end| name.ends_with(end));
        let below = |path: &str, files: &Files, folders: &BTreeSet<String>| {
            let prefix = format!("{path}/");
            files.keys().chain(folders).any(|p| p.starts_with(&prefix))
        };
        for round in 0..12 {
            let mut tx = edit(&bytes, name);
            let mut gone = BTreeSet::<String>::new();
            for path in files.keys().cloned().collect::<Vec<_>>() {
                if rng.below(3) == 0 {
                    tx.delete(&path).unwrap();
                    files.remove(&path);
                    gone.insert(path);
                }
            }
            for path in folders.iter().rev().cloned().collect::<Vec<_>>() {
                if rng.below(2) == 0 {
                    if below(&path, &files, &folders) {
                        assert_eq!(kind(tx.delete(&path)), EditErrorKind::Conflict, "{name}");
                    } else {
                        tx.delete(&path)
                            .unwrap_or_else(|e| panic!("{name}: {path}: {e}"));
                        folders.remove(&path);
                        gone.insert(path);
                    }
                }
            }
            for i in 0..8 {
                let mut path = String::new();
                for _ in 0..rng.below(3) {
                    path += ["Alpha", "a longer folder", "Gamma.Dir"][rng.below(3)];
                    path.push('/');
                }
                path += &format!("{} {round} {i}", ["f", "a long file name"][rng.below(2)]);
                if gone.iter().any(|g| path.starts_with(&format!("{g}/"))) {
                    assert_eq!(kind(tx.add_directory(&path)), EditErrorKind::Conflict);
                    continue;
                }
                if records {
                    for (at, _) in path.match_indices('/') {
                        folders.insert(path[..at].to_owned());
                    }
                }
                if rng.below(2) == 0 {
                    tx.add_directory(&path).unwrap();
                    folders.insert(path);
                } else {
                    tx.add(&path, path.as_bytes()).unwrap();
                    files.insert(path.clone(), path.into_bytes());
                }
            }
            bytes = tx.commit_bytes().unwrap();
            let empty: BTreeSet<_> = folders
                .iter()
                .filter(|path| !below(path, &files, &folders))
                .cloned()
                .collect();
            assert_eq!(read(&bytes, name), (files.clone(), empty), "{name} {round}");
            independent(&bytes, name);
        }
    }
}

fn built(name: &str, source: &[u8], folders: &[&str], files: &[&str]) -> Vec<u8> {
    let mut tx = edit(source, name);
    for path in folders {
        tx.add_directory(path).unwrap();
    }
    for path in files {
        tx.add(path, path.as_bytes()).unwrap();
    }
    tx.commit_bytes().unwrap()
}

#[test]
fn a_folder_with_lost_contents_is_not_called_empty() {
    let mut damaged = 0;
    for (name, source) in formats() {
        if name == "a.img" {
            continue;
        }
        let bytes = built(name, &source, &["one", "two"], &["two/file", "last"]);
        assert_eq!(empty_folders(&bytes, name), ["one"]);
        for end in 0..bytes.len() {
            let report = Loader::from_bytes(bytes[..end].to_vec(), name)
                .with_max_depth(1)
                .visit_with_report(EntryType::All, |_| Ok(VisitAction::Handled));
            let Ok(report) = report else { continue };
            // Cut between two records, it may look complete.
            if !report.diagnostics.is_empty() {
                damaged += 1;
                let known = [format!("{name}/one")];
                assert!(
                    report.empty_directories.iter().all(|p| known.contains(p)),
                    "{name} cut at {end}: {report:?}"
                );
            }
        }
    }
    assert!(damaged > 1000);
}

#[test]
fn archives_of_other_tools_have_their_empty_folders_listed() {
    for (name, bytes, expected) in [
        (
            "multi.arj",
            &include_bytes!("../testdata/arj/multi.arj")[..],
            "hollow/inner",
        ),
        (
            "single-dir.lha",
            include_bytes!("../testdata/lha/single-dir.lha"),
            "only/dir",
        ),
        (
            "classic-m0-tree.sit",
            include_bytes!("../testdata/stuffit/classic-m0-tree.sit"),
            "Top Folder/Empty Folder",
        ),
        (
            "sit5-m0-tree.sit",
            include_bytes!("../testdata/stuffit/sit5-m0-tree.sit"),
            "Top Folder/Empty Folder",
        ),
    ] {
        assert_eq!(empty_folders(bytes, name), [expected]);
        if name != "multi.arj" {
            let mut tx = edit(bytes, name);
            tx.delete(expected).unwrap();
            let out = tx.commit_bytes().unwrap();
            if name == "single-dir.lha" {
                assert_eq!(out, [0]);
            } else {
                assert!(empty_folders(&out, name).is_empty());
                assert_eq!(read(&out, name).0, read(bytes, name).0);
            }
        }
    }
    // The multi.arj fixture needs `rar` for a counterpart.
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("in/top/hollow")).unwrap();
    std::fs::write(dir.path().join("in/top/file"), b"text").unwrap();
    let made = Command::new("rar")
        .current_dir(dir.path().join("in"))
        .args(["a", "-r", "-inul", "../made.rar", "top"])
        .status();
    if made.is_ok_and(|status| status.success()) {
        let bytes = std::fs::read(dir.path().join("made.rar")).unwrap();
        assert_eq!(empty_folders(&bytes, "made.rar"), ["top/hollow"]);
    }
}

fn u16_at(b: &[u8], at: usize) -> usize {
    usize::from(u16::from_le_bytes([b[at], b[at + 1]]))
}

#[test]
fn new_folder_records_have_the_usual_fields() {
    let sources: BTreeMap<_, _> = formats().into_iter().collect();
    let add = |name: &str| {
        let source = &sources[name];
        let out = built(name, source, &["top/new"], &[]);
        let start = (0..source.len())
            .find(|&at| out[at] != source[at])
            .unwrap_or(0);
        (out, start)
    };

    let (out, _) = add("a.lha");
    let mut expected = b"\x1e\0-lhd-\0\0\0\0\0\0\0\0\0\0\0\0\x10\0\x08top\\new\\\0\0\0".to_vec();
    expected[1] = expected[2..32].iter().fold(0, |n, b| n + u32::from(*b)) as u8;
    assert_eq!(out, expected);

    // File type, position of the last name, attributes and name.
    let (out, _) = add("a.arj");
    let main = 10 + u16_at(&out, 2);
    let body = &out[main + 4..][..u16_at(&out, main + 2)];
    assert_eq!((body[5], body[6]), (0, 3));
    assert_eq!((u16_at(body, 24), u16_at(body, 26)), (4, 0x10));
    assert_eq!(&body[30..], b"top/new\0\0");
    assert_eq!(body[8..24], [0; 16]);

    let (out, _) = add("old.rar");
    let mut header = vec![0; 21];
    header[10] = 28;
    header[16] = 0x10;
    header[18] = 2;
    header[19] = 7;
    header.extend(b"top\\new");
    assert_eq!(out[7..], header);

    let (out, _) = add("four.rar");
    let header = &out[20..out.len() - 7];
    assert_eq!((header.len(), header[2]), (39, 0x74));
    assert_eq!(u16_at(header, 3), 0x80e0);
    assert_eq!(header[7..15], [0; 8]);
    assert_eq!(header[28..32], [0x10, 0, 0, 0]);
    assert_eq!(&header[32..], b"top\\new");

    let (out, _) = add("five.rar");
    let header = &out[16 + 5..out.len() - 8];
    assert_eq!(header, b"\x02\x02\0\x01\0\x10\0\0\x07top/new");
}

#[test]
fn a_folder_record_with_contents_stays() {
    let sources: BTreeMap<_, _> = formats().into_iter().collect();
    // Turn a file with contents into a folder.
    let lha = {
        let mut bytes = built("a.lha", &sources["a.lha"], &[], &["d", "keep"]);
        bytes[2..7].copy_from_slice(b"-lhd-");
        bytes[1] = bytes[2..25].iter().fold(0, |n, b| n + u32::from(*b)) as u8;
        bytes
    };
    let old = {
        let mut bytes = built("old.rar", &sources["old.rar"], &[], &["d", "keep"]);
        bytes[7 + 16] = 0x10;
        bytes
    };
    let arj = {
        let mut bytes = built("a.arj", &sources["a.arj"], &[], &["d", "keep"]);
        let at = 10 + u16_at(&bytes, 2) + 4;
        let len = u16_at(&bytes, at - 2);
        bytes[at + 6] = 3;
        let mut crc = flate2::Crc::new();
        crc.update(&bytes[at..at + len]);
        bytes[at + len..][..4].copy_from_slice(&crc.sum().to_le_bytes());
        bytes
    };
    for (name, bytes) in [("a.lha", lha), ("old.rar", old), ("a.arj", arj)] {
        let mut tx = edit(&bytes, name);
        assert_eq!(
            kind(tx.delete("d")),
            EditErrorKind::UnsupportedMember,
            "{name}"
        );
        assert_eq!(tx.commit_bytes().unwrap(), bytes);
    }
}

#[test]
fn folders_change_in_nested_archives() {
    for (name, source) in formats() {
        let inner = built(name, &source, &["gone"], &["file"]);
        for (outer, bytes) in formats() {
            if name == outer || (name == "a.img" && outer == "a.img") {
                continue;
            }
            let mut tx = edit(&bytes, outer);
            tx.add(name, inner.clone()).unwrap();
            let bytes = tx.commit_bytes().unwrap();
            let mut tx = edit(&bytes, outer);
            let mut view = tx.container(name).unwrap();
            view.delete("gone").unwrap();
            view.add_directory("new").unwrap();
            let Err(Error::Edit(error)) = view.add_directory("new") else {
                panic!("added a folder twice");
            };
            assert_eq!(error.containers, [outer, name]);
            assert_eq!(error.path, "new");
            let staged = tx.read(name).unwrap();
            assert_eq!(empty_folders(&staged, name), ["new"]);
            let out = tx.commit_bytes();
            // The small volume may lack the space for another one.
            if outer == "a.img" && out.is_err() {
                continue;
            }
            let nested = &read(&out.unwrap(), outer).0[name];
            assert_eq!(empty_folders(nested, name), ["new"]);
        }
    }
}

#[test]
fn a_folder_is_not_deleted_along_with_one_in_another_case() {
    // LHA, ARJ and RAR fold names alike; this one has no header checksums.
    for (name, source) in formats() {
        if name != "old.rar" {
            continue;
        }
        let mut bytes = built(name, &source, &["folder-a", "folder-b"], &[]);
        let at = bytes.windows(8).position(|w| w == b"folder-b").unwrap();
        bytes[at..at + 8].copy_from_slice(b"FOLDER-A");
        assert_eq!(empty_folders(&bytes, name), ["FOLDER-A", "folder-a"]);
        let mut tx = edit(&bytes, name);
        for path in ["folder-a", "FOLDER-A"] {
            assert_eq!(kind(tx.delete(path)), EditErrorKind::Ambiguous);
        }
        tx.add("folder-a/file", b"x").unwrap();
        // Records of the same name still go together.
        bytes[at..at + 8].copy_from_slice(b"folder-a");
        let mut tx = edit(&bytes, name);
        tx.delete("folder-a").unwrap();
        assert!(empty_folders(&tx.commit_bytes().unwrap(), name).is_empty());
    }
}

#[test]
fn files_in_staged_folders_need_no_extra_members() {
    for (name, source) in formats() {
        let commit = |members: usize, names: usize, folders: &[&str]| {
            let mut limits = EditLimits::default();
            limits.max_members = members;
            limits.max_name_bytes = names;
            let loader = Loader::from_bytes(source.clone(), name);
            let mut tx = loader.edit_with_limits(limits)?;
            for folder in folders {
                tx.add_directory(folder)?;
            }
            tx.add("a/b/f", b"x")?;
            tx.commit_bytes()
        };
        let all = ["a", "a/b"];
        let least = |folders: &[&str]| {
            let names = 1 << 20;
            let members = (0..99).find(|&n| commit(n, names, folders).is_ok());
            let bytes = (0..999).find(|&n| commit(99, n, folders).is_ok());
            (members.unwrap(), bytes.unwrap())
        };
        let (members, names) = least(&all);
        if name.ends_with(".sit") || name.ends_with(".cpt") || matches!(name, "a.img" | "a.xar") {
            // The same records, whoever asks for them. A staged name ends in `/`.
            assert_eq!(least(&[]), (members, names - 2), "{name}");
            assert_eq!(least(&all[1..]), (members, names - 1), "{name}");
        }
    }
}

#[test]
fn appledouble_names_mean_nothing_beside_native_forks() {
    let mut double = 0x0005_1607u32.to_be_bytes().to_vec();
    double.extend(0x0002_0000u32.to_be_bytes());
    double.extend([0; 16]);
    double.extend([0, 1, 0, 0, 0, 9, 0, 0, 0, 38, 0, 0, 0, 32]);
    double.extend([0; 32]);
    for (name, source) in formats() {
        let mut tx = edit(&source, name);
        tx.add("._x", double.clone()).unwrap();
        let bytes = tx.commit_bytes().unwrap();
        let mut tx = edit(&bytes, name);
        if [".sit", ".cpt", ".xar"]
            .iter()
            .any(|end| name.ends_with(end))
        {
            tx.add_directory("x").unwrap();
            let mut tx = edit(&tx.commit_bytes().unwrap(), name);
            tx.delete("x").unwrap();
            assert_eq!(tx.commit_bytes().unwrap(), bytes);
        } else {
            assert_eq!(kind(tx.add_directory("x")), EditErrorKind::Conflict);
        }
    }
}

#[test]
fn a_rar5_archive_without_an_end_lists_no_empty_folders() {
    let bytes = built("five.rar", RAR5, &["docs"], &["z"]);
    assert_eq!(empty_folders(&bytes, "five.rar"), ["docs"]);
    let report = Loader::from_bytes(bytes[..bytes.len() - 8].to_vec(), "five.rar")
        .visit_with_report(EntryType::All, |_| Ok(VisitAction::Handled))
        .unwrap();
    assert!(report.empty_directories.is_empty());
    assert_eq!(report.diagnostics.len(), 1);
}
