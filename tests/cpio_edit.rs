//! Edits of cpio archives, read back by this crate and by other tools.
#![cfg(all(feature = "edit", feature = "common"))]

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};

use unretro::{
    EditErrorKind, EditLimits, EditTransaction, EntryType, Error, FileAttributes, Loader,
    Timestamp, VisitAction,
};

const NEWC: &[u8] = include_bytes!("../testdata/cpio/newc.cpio");
const ODC: &[u8] = include_bytes!("../testdata/cpio/odc.cpio");
const BIN: &[u8] = include_bytes!("../testdata/cpio/bin.cpio");
const ODD: &str = "docs/a&b <c> \u{e9}.txt";

type Files = BTreeMap<String, Vec<u8>>;

fn linked() -> Vec<u8> {
    b"linked data ".repeat(20)
}

fn edit(bytes: &[u8]) -> EditTransaction {
    Loader::from_bytes(bytes.to_vec(), "a.cpio").edit().unwrap()
}

#[track_caller]
fn kind<T>(result: unretro::Result<T>) -> EditErrorKind {
    match result.err().expect("expected an edit error") {
        Error::Edit(err) => err.kind,
        other => panic!("{other}"),
    }
}

fn read(bytes: &[u8]) -> Files {
    let mut files = Files::new();
    let report = Loader::from_bytes(bytes.to_vec(), "a.cpio")
        .with_max_depth(1)
        .visit_with_report(EntryType::All, |e| {
            let path = e.path.strip_prefix("a.cpio/").unwrap().to_owned();
            assert!(files.insert(path, e.data.to_vec()).is_none());
            Ok(VisitAction::Handled)
        })
        .unwrap();
    assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
    files
}

fn newc(magic: &str, name: &str, mode: u32, ino: u32, nlink: u32, data: &[u8]) -> Vec<u8> {
    let check = if magic == "070702" {
        data.iter().map(|&b| u32::from(b)).sum()
    } else {
        0
    };
    let mut out = format!(
        "{magic}{ino:08x}{mode:08x}{:016x}{nlink:08x}{:08x}{:08x}{:032x}{:08x}{check:08x}{name}\0",
        0,
        0,
        data.len(),
        0,
        name.len() + 1
    )
    .into_bytes();
    out.resize(out.len().next_multiple_of(4), 0);
    out.extend_from_slice(data);
    out.resize(out.len().next_multiple_of(4), 0);
    out
}

fn file(name: &str, data: &[u8]) -> Vec<u8> {
    newc("070701", name, 0o100_644, 1, 1, data)
}

fn end() -> Vec<u8> {
    newc("070701", "TRAILER!!!", 0, 0, 1, b"")
}

fn run(tool: &str, args: &[&str], dir: &Path, input: &[u8]) -> Option<Vec<u8>> {
    let child = Command::new(tool)
        .env("TZ", "UTC")
        .env("LC_ALL", "C.UTF-8")
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();
    let mut child = match child {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return None,
        child => child.unwrap(),
    };
    child.stdin.take().unwrap().write_all(input).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{tool}: {out:?}");
    Some(out.stdout)
}

#[test]
fn edits_are_staged_written_and_leave_other_records_alone() {
    for source in [NEWC, ODC, BIN] {
        let before = read(source);
        assert_eq!(before["docs/first"], linked());
        assert!(edit(source).commit_bytes().unwrap() == source);

        let mut tx = edit(source);
        for (path, data) in &before {
            assert_eq!(&tx.read(path).unwrap(), data);
        }
        tx.replace(ODD, b"longer than it was").unwrap();
        tx.add("new", b"odd").unwrap();
        tx.add("deep/new", b"").unwrap();
        tx.delete("empty").unwrap();
        assert_eq!(tx.read(ODD).unwrap(), b"longer than it was");
        assert_eq!(tx.read("new").unwrap(), b"odd");
        assert_eq!(kind(tx.read("empty")), EditErrorKind::NotFound);
        assert_eq!(kind(tx.add("App", b"")), EditErrorKind::AlreadyExists);
        let out = tx.commit_bytes().unwrap();
        assert_eq!(out.len() % 512, 0);

        let mut expected = before.clone();
        expected.remove("empty");
        expected.insert(ODD.into(), b"longer than it was".to_vec());
        expected.insert("new".into(), b"odd".to_vec());
        expected.insert("deep/new".into(), Vec::new());
        assert_eq!(read(&out), expected);
        // Everything in front of the replaced record is the same.
        let odd = |bytes: &[u8]| {
            let name = ODD.as_bytes();
            bytes.windows(name.len()).position(|w| w == name).unwrap()
        };
        let header_len = if source == NEWC {
            110
        } else if source == ODC {
            76
        } else {
            26
        };
        let header = odd(source) - header_len;
        assert!(out[..header] == source[..header]);

        // Undoing the edits gives the old members back.
        let mut tx = edit(&out);
        tx.replace(ODD, before[ODD].as_slice()).unwrap();
        tx.delete("new").unwrap();
        tx.delete("deep/new").unwrap();
        let back = tx.commit_bytes().unwrap();
        let mut tx = edit(source);
        tx.delete("empty").unwrap();
        assert!(back == tx.commit_bytes().unwrap());
    }
}

// Of the names of the linked file.
fn link_counts(archive: &[u8]) -> Vec<usize> {
    let names = ["docs/first\0", "docs/second\0", "docs/third\0"];
    let found = names.iter().filter_map(|name| {
        archive
            .windows(name.len())
            .position(|window| window == name.as_bytes())
    });
    found
        .map(|at| {
            let digits = |from: usize, len: usize, radix| {
                let digits = std::str::from_utf8(&archive[from..from + len]).unwrap();
                usize::from_str_radix(digits, radix).unwrap()
            };
            if archive.starts_with(b"070701") {
                digits(at - 110 + 38, 8, 16)
            } else if archive.starts_with(b"070707") {
                digits(at - 76 + 36, 6, 8)
            } else {
                usize::from(archive[at - 26 + 12])
            }
        })
        .collect()
}

#[test]
fn data_shared_by_links_outlives_any_of_them() {
    let names = ["docs/first", "docs/second", "docs/third"];
    for source in [NEWC, ODC, BIN] {
        for mask in 1..8 {
            let mut tx = edit(source);
            let mut expected = read(source);
            for (i, name) in names.iter().enumerate() {
                if mask & (1 << i) != 0 {
                    tx.delete(name).unwrap();
                    expected.remove(*name);
                }
            }
            for name in names.iter().filter(|name| expected.contains_key(**name)) {
                assert_eq!(tx.read(name).unwrap(), linked());
            }
            let out = tx.commit_bytes().unwrap();
            assert_eq!(read(&out), expected, "{mask}");
            let left = names.iter().filter(|name| expected.contains_key(**name));
            assert_eq!(link_counts(&out), vec![left.clone().count(); left.count()]);
            // Another edit starts from what is left.
            let mut tx = edit(&out);
            if let Some(name) = names.iter().find(|name| expected.contains_key(**name)) {
                tx.delete(name).unwrap();
                expected.remove(*name);
            }
            assert_eq!(read(&tx.commit_bytes().unwrap()), expected);
        }
        let mut tx = edit(source);
        for name in names {
            let mode = FileAttributes::new().with_mode(0o600);
            assert_eq!(
                kind(tx.replace(name, b"x")),
                EditErrorKind::UnsupportedMember
            );
            assert_eq!(
                kind(tx.set_attributes(name, &mode)),
                EditErrorKind::UnsupportedMember
            );
        }
        // The last name left is an ordinary file.
        tx.delete(names[0]).unwrap();
        tx.delete(names[2]).unwrap();
        let mut tx = edit(&tx.commit_bytes().unwrap());
        tx.replace(names[1], b"x").unwrap();
        assert_eq!(read(&tx.commit_bytes().unwrap())[names[1]], b"x");
    }
    // A count that is too low does not cut off the names left.
    let short = |name, data| newc("070701", name, 0o100_644, 7, 2, data);
    let source = [short("a", b""), short("b", b""), short("c", b"data"), end()].concat();
    let mut tx = edit(&source);
    tx.delete("a").unwrap();
    let files = read(&tx.commit_bytes().unwrap());
    assert_eq!(
        (&files["b"][..], &files["c"][..]),
        (&b"data"[..], &b"data"[..])
    );
    // More names than a count can hold.
    let mut source = Vec::new();
    for i in 0..0o1_000_002 {
        let name = format!("{i}\0");
        let head = format!(
            "070707{0:06o}{0:06o}{1:06o}{0:06o}{0:06o}{2:06o}{0:06o}{0:011o}{3:06o}{0:011o}",
            0,
            0o100_644,
            2,
            name.len()
        );
        source.extend(head.as_bytes());
        source.extend(name.as_bytes());
    }
    source.extend(
        format!(
            "070707{:035}1{:06}{:011}{:06o}{:011}TRAILER!!!\0",
            0, 0, 0, 11, 0
        )
        .as_bytes(),
    );
    let mut tx = edit(&source);
    tx.delete("0").unwrap();
    let out = tx.commit_bytes().unwrap();
    assert_eq!(&out[36..42], b"777777");
    // The data may come first.
    let link = |name, data| newc("070701", name, 0o100_644, 7, 2, data);
    let source = [link("a", b"data"), link("b", b""), end()].concat();
    let mut tx = edit(&source);
    tx.delete("a").unwrap();
    let files = read(&tx.commit_bytes().unwrap());
    assert_eq!(
        files.into_iter().collect::<Vec<_>>(),
        [("b".into(), b"data".to_vec())]
    );
}

#[test]
fn attributes_use_the_header_fields() {
    for source in [NEWC, ODC, BIN] {
        let wanted = FileAttributes::new()
            .with_mode(0o751)
            .with_modified(Timestamp::utc(1_000_000_000));
        let mut tx = edit(source);
        tx.set_attributes("App", &wanted).unwrap();
        tx.add_with("new", b"1", &wanted).unwrap();
        for seconds in [-1, 1 << 33] {
            let time = FileAttributes::new().with_modified(Timestamp::utc(seconds));
            assert_eq!(
                kind(tx.set_attributes("App", &time)),
                EditErrorKind::UnsupportedMetadata
            );
        }
        let out = tx.commit_bytes().unwrap();
        let mut seen = 0;
        Loader::from_bytes(out, "a.cpio")
            .visit(EntryType::All, |e| {
                if e.path == "a.cpio/App" || e.path == "a.cpio/new" {
                    let metadata = e.metadata.unwrap();
                    assert_eq!(metadata.mode.as_deref(), Some("-rwxr-x--x"));
                    assert_eq!(metadata.modified, Some(Timestamp::utc(1_000_000_000)));
                    seen += 1;
                }
                Ok(VisitAction::Handled)
            })
            .unwrap();
        assert_eq!(seen, 2);
    }
}

#[test]
fn checksums_follow_the_data() {
    let crc = |name, ino, nlink, data| newc("070702", name, 0o100_644, ino, nlink, data);
    let trailer = newc("070702", "TRAILER!!!", 0, 0, 1, b"");
    let source = [
        crc("a", 1, 1, b"data"),
        crc("b", 2, 2, b"shared"),
        crc("c", 2, 2, b""),
        trailer.clone(),
    ]
    .concat();
    let mut tx = edit(&source);
    tx.replace("a", b"other").unwrap();
    tx.delete("b").unwrap();
    tx.add("d", b"new").unwrap();
    let out = tx.commit_bytes().unwrap();
    // The reader verifies them.
    let expected = [("a", "other"), ("c", "shared"), ("d", "new")]
        .map(|(name, data)| (name.to_owned(), data.as_bytes().to_vec()));
    assert_eq!(read(&out).into_iter().collect::<Vec<_>>(), expected);

    let mut bad = crc("a", 1, 1, b"data");
    let at = bad.len() - 1;
    bad[at] ^= 1;
    let mut tx = edit(&[bad, trailer].concat());
    assert!(tx.read("a").is_err());
    tx.replace("a", b"mended").unwrap();
    assert_eq!(read(&tx.commit_bytes().unwrap())["a"], b"mended");
}

#[test]
fn layouts_that_cannot_be_kept_are_refused() {
    let open = |bytes: Vec<u8>| Loader::from_bytes(bytes, "a.cpio").edit().map(|_| ());
    // One archive after another, as in an initramfs.
    assert!(open([file("a", b"1"), end(), file("b", b"2"), end()].concat()).is_err());
    assert!(open([file("a", b"1"), end(), b"\x1f\x8b\x08".to_vec()].concat()).is_err());
    let crc = newc("070702", "b", 0o100_644, 2, 1, b"2");
    assert!(open([file("a", b"1"), crc, end()].concat()).is_err());
    assert!(open(file("a", b"1")).is_err());
    for len in 0..NEWC.len() - 512 {
        assert!(open(NEWC[..len].to_vec()).is_err(), "{len}");
    }

    let source = [newc("070701", "su", 0o104_755, 1, 1, b"1"), end()].concat();
    let mut tx = edit(&source);
    assert_eq!(
        kind(tx.replace("su", b"2")),
        EditErrorKind::UnsupportedMember
    );
    assert_eq!(kind(tx.add("TRAILER!!!", b"")), EditErrorKind::InvalidPath);
    assert_eq!(
        kind(tx.add_directory("TRAILER!!!")),
        EditErrorKind::InvalidPath
    );
    let mut tx = edit(NEWC);
    assert_eq!(
        kind(tx.replace("docs/link", b"")),
        EditErrorKind::UnsupportedMember
    );
}

#[test]
fn limits_apply_to_members_and_names() {
    let open = |members, names| {
        let mut limits = EditLimits::default();
        limits.max_members = members;
        limits.max_name_bytes = names;
        Loader::from_bytes(NEWC.to_vec(), "a.cpio").edit_with_limits(limits)
    };
    let members = (0..99).find(|&n| open(n, 1 << 20).is_ok()).unwrap();
    assert_eq!(members, 9);
    assert_eq!(kind(open(8, 1 << 20)), EditErrorKind::ResourceLimit);
    let names = (0..999).find(|&n| open(99, n).is_ok()).unwrap();
    let mut tx = open(members + 1, names + 1).unwrap();
    assert_eq!(kind(tx.add("ab", b"")), EditErrorKind::ResourceLimit);
    tx.add("a", b"").unwrap();
    assert_eq!(kind(tx.add("b", b"")), EditErrorKind::ResourceLimit);
}

// The file with the icon of a Mac folder.
#[cfg(feature = "macintosh")]
#[test]
fn icon_files_get_their_finder_info() {
    let mut double = b"\0\x05\x16\x07\0\x02\0\0".to_vec();
    double.extend([0; 16]);
    double.extend([0, 1, 0, 0, 0, 9, 0, 0, 0, 38, 0, 0, 0, 32]);
    double.extend(b"iconMACS\x40\0");
    double.resize(70, 0);
    // The name also has to do for the first file.
    let archive = [file("._Icon\r", &double), file("Icon\r", b""), end()].concat();
    let mut found = Vec::new();
    Loader::from_bytes(archive, "a.cpio")
        .visit(EntryType::All, |e| {
            let metadata = e.metadata.unwrap();
            found.push((e.path.to_owned(), metadata.type_code, metadata.finder_flags));
            Ok(VisitAction::Continue)
        })
        .unwrap();
    let expected = ("a.cpio/Icon_".to_owned(), Some(*b"icon"), Some(0x4000));
    assert_eq!(found, [expected]);
}

#[test]
fn compressed_archives_are_edited_in_place() {
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(ODC).unwrap();
    let source = encoder.finish().unwrap();
    for (outer, inner) in [("a.cpgz", "a.cpio"), ("a.cpio.gz", "a.cpio")] {
        let mut tx = Loader::from_bytes(source.clone(), outer).edit().unwrap();
        let mut view = tx.container(inner).unwrap();
        view.replace("App", b"new").unwrap();
        view.add("added", b"1").unwrap();
        let out = tx.commit_bytes().unwrap();
        let mut plain = Vec::new();
        flate2::read::GzDecoder::new(out.as_slice())
            .read_to_end(&mut plain)
            .unwrap();
        let files = read(&plain);
        assert_eq!(files["App"], b"new");
        assert_eq!(files["added"], b"1");
        assert_eq!(files.len(), 7);
    }
}

#[test]
fn other_tools_read_the_edited_archives() {
    for source in [NEWC, ODC, BIN] {
        let mut tx = edit(source);
        tx.replace(ODD, b"replaced").unwrap();
        // It carries the data in some formats.
        tx.delete("docs/third").unwrap();
        tx.delete("empty").unwrap();
        tx.add_with(
            "new/file",
            b"added",
            &FileAttributes::new()
                .with_mode(0o751)
                .with_modified(Timestamp::utc(1_000_000_000)),
        )
        .unwrap();
        tx.add_directory("new/hollow").unwrap();
        let out = tx.commit_bytes().unwrap();
        let expected = read(&out);
        let temp = tempfile::tempdir().unwrap();
        let stored = temp.path().join("a.cpio");
        std::fs::write(&stored, &out).unwrap();
        let stored = stored.to_str().unwrap();
        for (tool, args) in [
            ("cpio", &["-idm"][..]),
            ("bsdtar", &["-xf", stored]),
            ("7zz", &["x", "-y", stored]),
            ("ditto", &["-x", stored, "."]),
        ] {
            let dir = temp.path().join(tool);
            std::fs::create_dir(&dir).unwrap();
            // ditto wants the format it writes itself.
            if tool == "ditto" && source != ODC {
                continue;
            }
            if run(tool, args, &dir, &out).is_none() {
                continue;
            }
            for (path, data) in &expected {
                // 7-Zip leaves a link without data empty.
                if tool == "7zz" && path == "docs/first" {
                    continue;
                }
                let found = std::fs::read(dir.join(path)).unwrap();
                assert_eq!(&found, data, "{tool}: {path}");
            }
            assert!(dir.join("new/hollow").is_dir(), "{tool}");
            assert!(!dir.join("empty").exists());
            assert!(!dir.join("docs/third").exists());
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                let meta = std::fs::metadata(dir.join("new/file")).unwrap();
                assert_eq!(meta.mtime(), 1_000_000_000, "{tool}");
                if tool != "7zz" {
                    assert_eq!(meta.mode() & 0o777, 0o751, "{tool}");
                }
            }
        }
    }
}
