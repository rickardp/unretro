//! Edits of xar archives, read back by this crate and by other tools.
#![cfg(all(feature = "edit", feature = "macintosh", feature = "xz"))]

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::Path;
use std::process::Command;

use unretro::{
    EditErrorKind, EditLimits, EditTransaction, EntryType, Error, FileAttributes, Loader, Metadata,
    Timestamp, VisitAction,
};

const GZIP: &[u8] = include_bytes!("../testdata/xar/gzip.xar");
const BZIP2: &[u8] = include_bytes!("../testdata/xar/bzip2.xar");
const NONE: &[u8] = include_bytes!("../testdata/xar/none.xar");
// "initial", generated with Python's lzma module.
const XZ: &[u8] = &[
    0xfd, 0x37, 0x7a, 0x58, 0x5a, 0x00, 0x00, 0x0a, 0xe1, 0xfb, 0x0c, 0xa1, 0x02, 0x00, 0x21, 0x01,
    0x16, 0x00, 0x00, 0x00, 0x74, 0x2f, 0xe5, 0xa3, 0x01, 0x00, 0x06, 0x69, 0x6e, 0x69, 0x74, 0x69,
    0x61, 0x6c, 0x00, 0x00, 0xac, 0x1b, 0x5c, 0x09, 0x61, 0xa7, 0x26, 0x9b, 0x6a, 0x05, 0x3e, 0xe6,
    0x42, 0x76, 0xed, 0x0e, 0x20, 0xa7, 0xf4, 0x8a, 0xef, 0xb9, 0xf6, 0x75, 0x19, 0x53, 0x9d, 0x23,
    0xaa, 0xf1, 0x01, 0x49, 0x00, 0x01, 0x37, 0x07, 0xbc, 0x80, 0xe5, 0x2e, 0x18, 0x9b, 0x4b, 0x9a,
    0x01, 0x00, 0x00, 0x00, 0x00, 0x0a, 0x59, 0x5a,
];
const ODD: &str = "docs/a&b <c> \u{e9}.txt";
const FORK: &str = "App/..namedfork/rsrc";

type Files = BTreeMap<String, (Vec<u8>, Metadata)>;

fn linked() -> Vec<u8> {
    b"linked data ".repeat(20)
}

fn edit(bytes: &[u8]) -> EditTransaction {
    Loader::from_bytes(bytes.to_vec(), "a.xar").edit().unwrap()
}

#[track_caller]
fn kind<T>(result: unretro::Result<T>) -> EditErrorKind {
    match result.err().expect("expected an edit error") {
        Error::Edit(err) => err.kind,
        other => panic!("{other}"),
    }
}

// The reader verifies every checksum on the way.
fn read(bytes: &[u8]) -> Files {
    let mut files = Files::new();
    let report = Loader::from_bytes(bytes.to_vec(), "a.xar")
        .with_max_depth(1)
        .visit_with_report(EntryType::All, |e| {
            let path = e.path.strip_prefix("a.xar/").unwrap().to_owned();
            let metadata = e.metadata.cloned().unwrap_or_default();
            assert!(files.insert(path, (e.data.to_vec(), metadata)).is_none());
            Ok(VisitAction::Handled)
        })
        .unwrap();
    assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
    files
}

fn split(archive: &[u8]) -> (String, &[u8]) {
    let len = u64::from_be_bytes(archive[8..16].try_into().unwrap()) as usize;
    let (packed, heap) = archive[28..].split_at(len);
    let mut text = String::new();
    flate2::read::ZlibDecoder::new(packed)
        .read_to_string(&mut text)
        .unwrap();
    assert_eq!(
        text.len() as u64,
        u64::from_be_bytes(archive[16..24].try_into().unwrap())
    );
    (text, heap)
}

fn build(text: &str, heap: &[u8]) -> Vec<u8> {
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(text.as_bytes()).unwrap();
    let packed = encoder.finish().unwrap();
    let mut out = b"xar!\0\x1c\0\x01".to_vec();
    out.extend((packed.len() as u64).to_be_bytes());
    out.extend((text.len() as u64).to_be_bytes());
    out.extend([0; 4]);
    out.extend(packed);
    out.extend(heap);
    out
}

// Without a checksum for the table of contents.
fn toc(files: &str) -> String {
    format!("<?xml version=\"1.0\"?>\n<xar>\n <toc>\n{files}\n </toc>\n</xar>\n")
}

fn run(tool: &str, args: &[&str], dir: &Path) -> Option<String> {
    match Command::new(tool)
        .env("TZ", "UTC")
        .args(args)
        .current_dir(dir)
        .output()
    {
        Ok(out) => {
            assert!(out.status.success(), "{tool}: {out:?}");
            Some(String::from_utf8_lossy(&out.stdout).into_owned())
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        Err(err) => panic!("{err}"),
    }
}

#[test]
fn edits_are_staged_written_and_leave_other_files_alone() {
    for source in [GZIP, BZIP2, NONE] {
        let before = read(source);
        assert!(edit(source).commit_bytes().unwrap() == source);

        let mut tx = edit(source);
        for (path, (data, _)) in &before {
            assert_eq!(&tx.read(path).unwrap(), data, "{path}");
        }
        assert_eq!(tx.read(FORK).unwrap(), before[FORK].0);
        tx.replace(ODD, b"replaced ".repeat(99)).unwrap();
        tx.replace("empty", b"no longer").unwrap();
        tx.replace("App", b"").unwrap();
        tx.add("docs/x<&>\"'", b"in a stored folder").unwrap();
        tx.add("new/deep/file", b"in a new one").unwrap();
        tx.add("hollow/file", b"in an empty one").unwrap();
        tx.add("top", b"").unwrap();
        assert_eq!(tx.read("App").unwrap(), b"");
        assert_eq!(tx.read("top").unwrap(), b"");
        assert_eq!(kind(tx.add("empty", b"")), EditErrorKind::AlreadyExists);
        let out = tx.commit_bytes().unwrap();

        let after = read(&out);
        let data = |path: &str| after[path].0.clone();
        assert_eq!(data(ODD), b"replaced ".repeat(99));
        assert_eq!(data("empty"), b"no longer");
        assert_eq!(data("App"), b"");
        assert_eq!(data("docs/x<&>\"'"), b"in a stored folder");
        assert_eq!(data("new/deep/file"), b"in a new one");
        assert_eq!(data("hollow/file"), b"in an empty one");
        assert_eq!(data("top"), b"");
        assert_eq!(after.len(), before.len() + 4);
        for (path, (data, metadata)) in &before {
            assert_eq!(&after[path].1, metadata, "{path}");
            if !["App", "empty", ODD].contains(&path.as_str()) {
                assert_eq!(&after[path].0, data, "{path}");
            }
        }
        // What this crate does not list is still there.
        let (text, _) = split(&out);
        let (old, _) = split(source);
        for kept in [
            "<name>link</name>",
            "com.apple.provenance",
            "<creation-time>",
        ] {
            assert_eq!(text.matches(kept).count(), old.matches(kept).count());
        }
    }
}

#[test]
fn undone_edits_restore_the_contents_and_the_heap() {
    for source in [GZIP, BZIP2, NONE] {
        let mut tx = edit(source);
        tx.add("docs/new", b"data").unwrap();
        tx.add_directory("one/two").unwrap();
        let mut tx = edit(&tx.commit_bytes().unwrap());
        tx.delete("docs/new").unwrap();
        tx.delete("one/two").unwrap();
        tx.delete("one").unwrap();
        let out = tx.commit_bytes().unwrap();
        let ((old, old_heap), (new, new_heap)) = (split(source), split(&out));
        assert_eq!(old, new);
        // Only the checksum of the compressed text may differ.
        assert_eq!(old_heap.len(), new_heap.len());
        assert_eq!(old_heap[64..], new_heap[64..]);
    }
}

#[test]
fn data_shared_by_links_outlives_any_of_them() {
    let names = ["docs/first", "docs/second", "docs/third"];
    for mask in 1..8 {
        let mut tx = edit(GZIP);
        let mut expected = read(GZIP);
        for (i, name) in names.iter().enumerate() {
            if mask & (1 << i) != 0 {
                tx.delete(name).unwrap();
                expected.remove(*name);
            }
        }
        for name in names.iter().filter(|name| expected.contains_key(**name)) {
            assert_eq!(tx.read(name).unwrap(), linked());
        }
        // Along with a change to the heap before and behind it.
        tx.replace("App", b"moves everything after it").unwrap();
        expected.get_mut("App").unwrap().0 = b"moves everything after it".to_vec();
        let out = tx.commit_bytes().unwrap();
        assert_eq!(read(&out), expected, "{mask}");
        let mut tx = edit(&out);
        if let Some(name) = names.iter().find(|name| expected.contains_key(**name)) {
            tx.delete(name).unwrap();
            expected.remove(*name);
        }
        assert_eq!(read(&tx.commit_bytes().unwrap()), expected);
    }
    let mut tx = edit(GZIP);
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
}

// The ID of the name that takes over the data must lead to it alone.
#[test]
fn a_first_name_stays_if_its_heir_shares_an_id() {
    let data = "<data><offset>0</offset><length>1</length><size>1</size></data>";
    let other = "<data><offset>1</offset><length>1</length><size>1</size></data>";
    let archive = |last: u32| {
        let files = format!(
            "<file id=\"1\"><name>a</name><type link=\"original\">hardlink</type>{data}</file>\
             <file id=\"2\"><name>b</name><type link=\"1\">hardlink</type></file>\
             <file id=\"3\"><name>c</name><type link=\"1\">hardlink</type></file>\
             <file id=\"{last}\"><name>x</name><type link=\"original\">hardlink</type>{other}</file>\
             <file id=\"5\"><name>y</name><type link=\"{last}\">hardlink</type></file>"
        );
        build(&toc(&files), b"12")
    };
    let mut tx = edit(&archive(4));
    tx.delete("a").unwrap();
    assert_eq!(read(&tx.commit_bytes().unwrap()).len(), 4);

    let repeated = archive(2);
    let mut expected = read(&repeated);
    let mut tx = edit(&repeated);
    assert_eq!(kind(tx.delete("a")), EditErrorKind::UnsupportedMember);
    tx.delete("b").unwrap();
    expected.remove("b");
    assert_eq!(read(&tx.commit_bytes().unwrap()), expected);
}

#[test]
fn new_files_get_ids_that_nothing_refers_to() {
    let dangling = |target: u64| {
        build(
            &toc(&format!(
                "<file id=\"1\"><name>a</name><type>file</type></file>\
                 <file id=\"2\"><name>b</name><type link=\"{target}\">hardlink</type></file>"
            )),
            b"",
        )
    };
    for (target, ids) in [
        (3, [4, 5]),
        (u64::MAX - 1, [u64::MAX, 3]),
        (u64::MAX, [3, 4]),
    ] {
        let mut tx = edit(&dangling(target));
        tx.add("new", b"new".to_vec()).unwrap();
        tx.add("newer", b"newer".to_vec()).unwrap();
        let (text, _) = split(&tx.commit_bytes().unwrap());
        for (name, id) in ["new", "newer"].into_iter().zip(ids) {
            let file = format!("<file id=\"{id}\"><name>{name}</name>");
            assert!(text.contains(&file), "{text}");
        }
    }
}

#[test]
fn heap_data_that_several_files_use_is_kept() {
    let file = |id: u32, name: &str, offset: u32, len: u32| {
        format!(
            "<file id=\"{id}\"><name>{name}</name><type>file</type><data><offset>{offset}</offset>\
             <length>{len}</length><size>{len}</size></data></file>"
        )
    };
    let files = [
        file(1, "a", 0, 4),
        file(2, "b", 2, 4),
        file(3, "c", 6, 2),
        file(4, "d", 0, 4),
    ];
    let source = build(&toc(&files.concat()), b"01234567 unused");
    let mut tx = edit(&source);
    tx.delete("a").unwrap();
    tx.replace("c", b"new").unwrap();
    let out = tx.commit_bytes().unwrap();
    // Only the data of `c` goes. What no element mentions stays.
    assert_eq!(split(&out).1, b"012345 unusednew");
    let mut tx = edit(&out);
    tx.delete("d").unwrap();
    let out = tx.commit_bytes().unwrap();
    let files = read(&out);
    assert_eq!(files["b"].0, b"2345");
    assert_eq!(files["c"].0, b"new");
    assert_eq!(files.len(), 2);
}

#[test]
fn empty_data_does_not_outlive_its_place() {
    let file = |id: u32, name: &str, offset: u32, len: u32| {
        format!(
            "<file id=\"{id}\"><name>{name}</name><type>file</type><data><offset>{offset}</offset>\
             <length>{len}</length><size>{len}</size></data></file>"
        )
    };
    let files = [file(1, "a", 0, 8), file(2, "nothing", 6, 0)];
    let mut tx = edit(&build(&toc(&files.concat()), b"01234567"));
    tx.delete("a").unwrap();
    let files = read(&tx.commit_bytes().unwrap());
    assert_eq!(files.len(), 1);
    assert_eq!(files["nothing"].0, b"");
}

#[test]
fn attributes_and_forks_are_native() {
    let wanted = FileAttributes::new()
        .with_mode(0o751)
        .with_modified(Timestamp::utc(-5))
        .with_type_creator(*b"TEXT", *b"ttxt")
        .with_finder_flags(0x4000);
    for source in [GZIP, BZIP2, NONE] {
        let fork = read(source)[FORK].0.clone();
        let mut tx = edit(source);
        for path in ["App", "empty"] {
            tx.set_attributes(path, &wanted).unwrap();
        }
        tx.add_with("new", b"data", &wanted).unwrap();
        tx.add("new/..namedfork/rsrc", fork.clone()).unwrap();
        tx.add("empty/..namedfork/rsrc", fork.clone()).unwrap();
        assert_eq!(tx.read("new/..namedfork/rsrc").unwrap(), fork);
        let out = tx.commit_bytes().unwrap();
        let files = read(&out);
        for path in ["App", "empty", "new"] {
            let metadata = &files[path].1;
            assert_eq!(metadata.mode.as_deref(), Some("-rwxr-x--x"));
            assert_eq!(metadata.modified, Some(Timestamp::utc(-5)));
            assert_eq!(metadata.type_code, Some(*b"TEXT"));
            assert_eq!(metadata.creator_code, Some(*b"ttxt"));
            assert_eq!(metadata.finder_flags, Some(0x4000));
            assert_eq!(files[&format!("{path}/..namedfork/rsrc")].0, fork);
        }
        let mut tx = edit(&out);
        tx.delete(FORK).unwrap();
        tx.delete("new").unwrap();
        let files = read(&tx.commit_bytes().unwrap());
        assert!(!files.contains_key(FORK));
        assert!(files.contains_key("App"));
        assert!(!files.keys().any(|path| path.starts_with("new")));
    }
    let mut tx = edit(GZIP);
    for refused in [
        FileAttributes::new().with_created(Timestamp::utc(5)),
        FileAttributes::new().with_dos_attributes(1),
        FileAttributes::new().with_modified(Timestamp::utc(1 << 40)),
    ] {
        assert_eq!(
            kind(tx.set_attributes("App", &refused)),
            EditErrorKind::UnsupportedMetadata
        );
    }
    // Leap days, and the ends of the range.
    for seconds in [951_782_400, 1_709_164_800, -62_167_219_200, 253_402_300_799] {
        let time = Timestamp::utc(seconds);
        let mut tx = edit(GZIP);
        tx.set_attributes("App", &FileAttributes::new().with_modified(time))
            .unwrap();
        let files = read(&tx.commit_bytes().unwrap());
        assert_eq!(files["App"].1.modified, Some(time));
    }
}

#[test]
fn layouts_that_cannot_be_kept_are_refused() {
    let open = |bytes: Vec<u8>| Loader::from_bytes(bytes, "a.xar").edit().map(|_| ());
    let (text, heap) = split(NONE);
    let with = |tag: &str| text.replacen("<file ", &format!("{tag}<file "), 1);
    let message = |text: &str| {
        // Without the checksum element, which would no longer match.
        let (start, end) = (
            text.find("<checksum").unwrap(),
            text.find("</checksum>").unwrap() + 11,
        );
        let text = [&text[..start], &text[end..]].concat();
        open(build(&text, heap)).map_err(|e| e.to_string())
    };
    assert_eq!(message(&text), Ok(()));
    for name in ["signature", "x-signature"] {
        let signature = format!("<{name} style=\"RSA\"><offset>0</offset><size>9</size></{name}>");
        assert!(message(&with(&signature)).unwrap_err().contains("signed"));
    }
    let foreign = "<other><offset>0</offset><length>9</length></other>";
    assert!(
        message(&with(foreign))
            .unwrap_err()
            .contains("unknown references")
    );
    let mut damaged = NONE.to_vec();
    damaged[40] ^= 1;
    assert!(open(damaged).is_err());

    let file = |data: &str, mode: &str| {
        let files = format!(
            "<file id=\"1\"><name>f</name><type>file</type><mode>{mode}</mode><data>\
             <offset>0</offset><length>1</length><size>1</size>{data}</data></file>"
        );
        edit(&build(&toc(&files), b"1"))
    };
    for (data, mode) in [
        ("", "4755"),
        ("<encoding style=\"application/x-new\"/>", "0644"),
        (
            "<extracted-checksum style=\"new\">00</extracted-checksum>",
            "0644",
        ),
        ("<other/>", "0644"),
    ] {
        let mut tx = file(data, mode);
        assert_eq!(
            kind(tx.replace("f", b"2")),
            EditErrorKind::UnsupportedMember,
            "{data}"
        );
        tx.delete("f").unwrap();
        assert!(read(&tx.commit_bytes().unwrap()).is_empty());
    }
    let mut tx = file("", "0644");
    for name in ["a\u{1}b", "a\nb", "a\u{ffff}"] {
        assert_eq!(kind(tx.add(name, b"")), EditErrorKind::InvalidPath);
    }
    tx.replace("f", b"22").unwrap();
    assert_eq!(read(&tx.commit_bytes().unwrap())["f"].0, b"22");

    let mut tx = edit(GZIP);
    assert_eq!(
        kind(tx.replace("docs/link", b"")),
        EditErrorKind::UnsupportedMember
    );
    assert_eq!(kind(tx.delete("docs")), EditErrorKind::Conflict);
}

#[test]
fn xz_data_is_replaced_in_kind() {
    let files = format!(
        "<file id=\"1\"><name>f</name><type>file</type><data><encoding style=\"application/x-lzma\"/>\
         <offset>0</offset><length>{}</length><size>7</size></data></file>",
        XZ.len()
    );
    let mut tx = edit(&build(&toc(&files), XZ));
    assert_eq!(tx.read("f").unwrap(), b"initial");
    tx.replace("f", b"new data").unwrap();
    let out = tx.commit_bytes().unwrap();
    assert!(split(&out).1.starts_with(b"\xfd7zXZ\0"));
    assert_eq!(read(&out)["f"].0, b"new data");
}

#[test]
fn the_number_of_files_is_bounded_by_the_archive_size() {
    let files = |count: usize, heap: &[u8]| {
        let bytes = build(&toc(&"<file><name>a</name></file>".repeat(count)), heap);
        let loader = Loader::from_bytes(bytes, "a.xar").with_max_depth(1);
        let mut files = 0;
        let report = loader
            .visit_with_report(EntryType::All, |_| {
                files += 1;
                Ok(VisitAction::Handled)
            })
            .unwrap();
        let problems: Vec<_> = report.diagnostics.iter().map(|d| &d.message).collect();
        (files, format!("{problems:?}"))
    };
    assert_eq!(files(65_536, b""), (65_536, "[]".into()));
    let (none, problem) = files(65_537, b"");
    assert!(none == 0 && problem.contains("too many files"), "{problem}");
    assert_eq!(files(70_000, &[0; 70_000]), (70_000, "[]".into()));
}

#[test]
fn limits_apply_to_members_and_data() {
    let open = |change: &dyn Fn(&mut EditLimits)| {
        let mut limits = EditLimits::default();
        change(&mut limits);
        Loader::from_bytes(GZIP.to_vec(), "a.xar").edit_with_limits(limits)
    };
    let least = |change: &dyn Fn(&mut EditLimits, usize)| {
        (0..99_999)
            .find(|&n| open(&|l| change(l, n)).is_ok())
            .unwrap()
    };
    let members = least(&|l, n| l.max_members = n);
    let mut tx = open(&|l| l.max_members = members + 1).unwrap();
    tx.add("a", b"").unwrap();
    assert_eq!(kind(tx.add("b", b"")), EditErrorKind::ResourceLimit);
    let names = least(&|l, n| l.max_name_bytes = n);
    let mut tx = open(&|l| l.max_name_bytes = names + 1).unwrap();
    assert_eq!(kind(tx.add("ab", b"")), EditErrorKind::ResourceLimit);
}

#[test]
fn package_payloads_are_edited_in_place() {
    let cpio = include_bytes!("../testdata/cpio/odc.cpio");
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(cpio).unwrap();
    let mut tx = Loader::from_bytes(NONE.to_vec(), "a.pkg").edit().unwrap();
    tx.add("part.pkg/Payload", encoder.finish().unwrap())
        .unwrap();
    let package = tx.commit_bytes().unwrap();

    let mut payload = Vec::new();
    Loader::from_bytes(package.clone(), "a.pkg")
        .visit(EntryType::Leaves, |e| {
            if let Some((_, path)) = e.path.split_once("Payload/") {
                payload.push(path.to_owned());
            }
            Ok(VisitAction::Continue)
        })
        .unwrap();
    assert!(
        payload.iter().any(|path| path.ends_with("/App")),
        "{payload:?}"
    );
    let inner = payload[0].split('/').next().unwrap().to_owned();

    let mut tx = Loader::from_bytes(package, "a.pkg").edit().unwrap();
    let mut view = tx.container_at(&["part.pkg/Payload", &inner]).unwrap();
    view.replace("App", b"patched").unwrap();
    let out = tx.commit_bytes().unwrap();
    let tx = Loader::from_bytes(out, "a.pkg").edit().unwrap();
    let mut plain = Vec::new();
    flate2::read::GzDecoder::new(tx.read("part.pkg/Payload").unwrap().as_slice())
        .read_to_end(&mut plain)
        .unwrap();
    let tx = Loader::from_bytes(plain, "a.cpio").edit().unwrap();
    assert_eq!(tx.read("App").unwrap(), b"patched");
}

#[test]
fn other_tools_read_the_edited_archives() {
    for source in [GZIP, BZIP2, NONE] {
        let fork = read(source)[FORK].0.clone();
        let mut tx = edit(source);
        tx.replace(ODD, b"replaced ".repeat(99)).unwrap();
        tx.replace("empty", b"no longer").unwrap();
        tx.delete("docs/first").unwrap();
        tx.add_with(
            "new/x<&>'",
            b"added",
            &FileAttributes::new()
                .with_mode(0o751)
                .with_modified(Timestamp::utc(1_000_000_000))
                .with_type_creator(*b"TEXT", *b"ttxt"),
        )
        .unwrap();
        tx.add("new/x<&>'/..namedfork/rsrc", fork.clone()).unwrap();
        tx.add_directory("new/hollow").unwrap();
        let out = tx.commit_bytes().unwrap();
        let expected = read(&out);
        let linked = ["docs/second", "docs/third"];
        let temp = tempfile::tempdir().unwrap();
        let stored = temp.path().join("a.xar");
        std::fs::write(&stored, &out).unwrap();
        let stored = stored.to_str().unwrap();
        for (tool, args) in [
            ("xar", ["-xf", stored]),
            ("bsdtar", ["-xf", stored]),
            ("7zz", ["x", stored]),
        ] {
            // It knows no checksums but SHA-1 and MD5.
            if tool == "bsdtar" && source != GZIP {
                continue;
            }
            let dir = temp.path().join(tool);
            std::fs::create_dir(&dir).unwrap();
            if run(tool, &args, &dir).is_none() {
                continue;
            }
            for (path, (data, _)) in &expected {
                // Hard links are empty in what 7-Zip extracts.
                if path.ends_with("/rsrc") || (tool == "7zz" && linked.contains(&path.as_str())) {
                    continue;
                }
                let found = std::fs::read(dir.join(path)).unwrap();
                assert_eq!(&found, data, "{tool}: {path}");
            }
            assert!(dir.join("new/hollow").is_dir(), "{tool}");
            assert!(!dir.join("docs/first").exists());
            #[cfg(target_os = "macos")]
            if tool == "xar" {
                use std::os::unix::fs::MetadataExt;
                let new = dir.join("new/x<&>'");
                let meta = std::fs::metadata(&new).unwrap();
                assert_eq!(meta.mtime(), 1_000_000_000);
                assert_eq!(meta.mode() & 0o777, 0o751);
                let rsrc = std::fs::read(new.join("..namedfork/rsrc")).unwrap();
                assert_eq!(rsrc, fork);
            }
        }
    }
}
