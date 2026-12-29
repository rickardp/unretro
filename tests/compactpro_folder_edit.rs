//! Folders created for files added to CompactPro archives, checked with unar.
#![cfg(all(feature = "edit", feature = "macintosh"))]
use std::collections::BTreeMap;
use std::process::Command;
use unretro::{
    EditErrorKind, EditLimits, EditTransaction, EntryType, Error, FileAttributes, Loader,
    VisitAction,
};

const CPT: &[u8] = include_bytes!("../testdata/compactpro/test-image.cpt");
const OWNER: &str = "Test Image.img";

fn open(bytes: &[u8]) -> EditTransaction {
    open_with(bytes, EditLimits::default()).unwrap()
}

fn open_with(bytes: &[u8], limits: EditLimits) -> unretro::Result<EditTransaction> {
    Loader::from_bytes(bytes.to_vec(), "a.cpt").edit_with_limits(limits)
}

fn kind<T: std::fmt::Debug>(result: unretro::Result<T>) -> EditErrorKind {
    match result.unwrap_err() {
        Error::Edit(err) => err.kind,
        err => panic!("{err}"),
    }
}

fn word(bytes: &[u8]) -> usize {
    bytes.iter().fold(0, |n, &b| (n << 8) | usize::from(b))
}

fn crc(bytes: &[u8]) -> u32 {
    bytes.iter().fold(u32::MAX, |crc, &byte| {
        (0..8).fold(crc ^ u32::from(byte), |crc, _| {
            (crc >> 1) ^ (0xedb8_8320 & 0u32.wrapping_sub(crc & 1))
        })
    })
}

// Replace the index of the sample; `records` may refer to its payload.
fn with_index(count: u16, records: &[u8]) -> Vec<u8> {
    let index = word(&CPT[4..8]);
    let mut table = count.to_be_bytes().to_vec();
    table.push(4);
    table.extend(b"note");
    table.extend(records);
    let mut bytes = CPT[..index].to_vec();
    bytes.extend(crc(&table).to_be_bytes());
    bytes.extend(table);
    bytes
}

fn sample_record() -> &'static [u8] {
    let index = word(&CPT[4..8]);
    &CPT[index + 7 + usize::from(CPT[index + 6])..]
}

// `Empty`, and `Top` holding `Deep` with the sample file.
fn tree() -> Vec<u8> {
    let mut records = b"\x85Empty\0\0\x83Top\0\x02\x84Deep\0\x01".to_vec();
    records.extend(sample_record());
    with_index(4, &records)
}

struct Record {
    path: String,
    // Records below a folder.
    folder: Option<usize>,
    raw: Vec<u8>,
}

// Walk the index without the crate's reader.
fn index(bytes: &[u8]) -> Vec<Record> {
    let start = word(&bytes[4..8]);
    let table = &bytes[start + 4..];
    assert_eq!(word(&bytes[start..start + 4]), crc(table) as usize);
    let count = word(&table[..2]);
    let mut at = 3 + usize::from(table[2]);
    let mut open: Vec<(String, usize)> = Vec::new();
    let mut records = Vec::new();
    for row in 0..count {
        while open.last().is_some_and(|(_, end)| *end == row) {
            open.pop();
        }
        let fields = at + 1 + usize::from(table[at] & 0x3f);
        let name = std::str::from_utf8(&table[at + 1..fields]).unwrap();
        let path = open
            .last()
            .map_or(name.to_owned(), |(parent, _)| format!("{parent}/{name}"));
        let folder = (table[at] & 0x80 != 0).then(|| word(&table[fields..fields + 2]));
        let end = fields + if folder.is_some() { 2 } else { 45 };
        if let Some(below) = folder {
            let until = row + 1 + below;
            assert!(until <= open.last().map_or(count, |(_, end)| *end));
            open.push((path.clone(), until));
        }
        records.push(Record {
            path,
            folder,
            raw: table[at..end].to_vec(),
        });
        at = end;
    }
    assert_eq!(at, table.len());
    records
}

fn layout(bytes: &[u8]) -> Vec<(String, Option<usize>)> {
    index(bytes)
        .into_iter()
        .map(|r| (r.path, r.folder))
        .collect()
}

fn expect(records: &[(&str, Option<usize>)]) -> Vec<(String, Option<usize>)> {
    records.iter().map(|(p, n)| (p.to_string(), *n)).collect()
}

fn entries(bytes: &[u8]) -> BTreeMap<String, Vec<u8>> {
    let mut seen = BTreeMap::new();
    let report = Loader::from_bytes(bytes.to_vec(), "a.cpt")
        .with_max_depth(1)
        .visit_with_report(EntryType::All, |e| {
            let path = e.path.strip_prefix("a.cpt/").unwrap().to_owned();
            assert!(seen.insert(path, e.data.to_vec()).is_none());
            Ok(VisitAction::Handled)
        })
        .unwrap();
    assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
    seen
}

// Test and extract with unar, and compare all data forks and folders.
fn independent(bytes: &[u8]) {
    let dir = tempfile::tempdir().unwrap();
    let archive = dir.path().join("a.cpt");
    let out = dir.path().join("out");
    std::fs::write(&archive, bytes).unwrap();
    match Command::new("lsar").arg("-t").arg(&archive).output() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
        result => {
            let result = result.unwrap();
            let text = String::from_utf8_lossy(&result.stdout);
            assert!(result.status.success(), "{text}");
        }
    }
    let result = Command::new("unar")
        .args(["-D", "-nr", "-k", "visible", "-o"])
        .arg(&out)
        .arg(&archive)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&result.stdout);
    assert!(result.status.success(), "{text}");
    for record in index(bytes) {
        assert_eq!(out.join(&record.path).is_dir(), record.folder.is_some());
    }
    for (path, data) in entries(bytes) {
        match path.strip_suffix("/..namedfork/rsrc") {
            Some(owner) => {
                let sidecar = std::fs::read(out.join(format!("{owner}.rsrc"))).unwrap();
                assert!(sidecar.windows(data.len()).any(|part| part == data));
            }
            None => assert_eq!(std::fs::read(out.join(&path)).unwrap(), data, "{path}"),
        }
    }
}

#[test]
fn missing_folders_are_created_once_with_the_first_spelling() {
    let mut tx = open(CPT);
    tx.add("New/Sub/one", b"1").unwrap();
    tx.add("new/two", b"2").unwrap();
    tx.add("NEW/SUB/three", b"3").unwrap();
    tx.add("Other/four", b"4").unwrap();
    tx.add("root", b"5").unwrap();
    assert_eq!(
        kind(tx.add("new/sub/ONE", [])),
        EditErrorKind::AlreadyExists
    );
    assert_eq!(tx.read("NEW/sub/one").unwrap(), b"1");
    let out = tx.commit_bytes().unwrap();
    assert_eq!(
        layout(&out),
        expect(&[
            (OWNER, None),
            ("New", Some(4)),
            ("New/Sub", Some(2)),
            ("New/Sub/one", None),
            ("New/Sub/three", None),
            ("New/two", None),
            ("Other", Some(1)),
            ("Other/four", None),
            ("root", None),
        ])
    );
    let found = entries(&out);
    assert_eq!(found["New/Sub/three"], b"3");
    for (path, data) in entries(CPT) {
        assert_eq!(found[&path], data);
    }
    independent(&out);
}

#[test]
fn new_folders_nest_in_existing_ones_beside_other_edits() {
    let source = tree();
    let packed = word(&source[4..8]);
    let mut tx = open(&source);
    tx.add("empty/In/a", b"a").unwrap();
    tx.add("Top/deep/Down/b", b"b").unwrap();
    tx.add("top/Side/c", b"c").unwrap();
    let out = tx.commit_bytes().unwrap();
    assert_eq!(
        layout(&out),
        expect(&[
            ("Empty", Some(2)),
            ("Empty/In", Some(1)),
            ("Empty/In/a", None),
            ("Top", Some(6)),
            ("Top/Side", Some(1)),
            ("Top/Side/c", None),
            ("Top/Deep", Some(3)),
            ("Top/Deep/Down", Some(1)),
            ("Top/Deep/Down/b", None),
            ("Top/Deep/Test Image.img", None),
        ])
    );
    // The comment, the untouched payload and all but the position in its record.
    let start = word(&out[4..8]);
    assert_eq!(&out[start + 6..start + 11], b"\x04note");
    assert_eq!(out[start - (packed - 8)..start], source[8..packed]);
    let old = sample_record();
    let new = &index(&out).pop().unwrap().raw;
    let fields = 1 + OWNER.len();
    assert_eq!(new[..=fields], old[..=fields]);
    assert_eq!(new[fields + 5..], old[fields + 5..]);
    independent(&out);

    let mut tx = open(&out);
    tx.delete("Top/Deep/Test Image.img").unwrap();
    tx.replace("Empty/In/a", b"changed").unwrap();
    tx.add("Empty/In/Further/d", b"d").unwrap();
    tx.add("Top/deep/down/e", b"e").unwrap();
    tx.delete("Top/Side/c").unwrap();
    let out = tx.commit_bytes().unwrap();
    assert_eq!(
        layout(&out),
        expect(&[
            ("Empty", Some(4)),
            ("Empty/In", Some(3)),
            ("Empty/In/Further", Some(1)),
            ("Empty/In/Further/d", None),
            ("Empty/In/a", None),
            ("Top", Some(5)),
            ("Top/Side", Some(0)),
            ("Top/Deep", Some(3)),
            ("Top/Deep/Down", Some(2)),
            ("Top/Deep/Down/e", None),
            ("Top/Deep/Down/b", None),
        ])
    );
    assert_eq!(entries(&out)["Empty/In/a"], b"changed");
    independent(&out);
}

#[test]
fn an_archive_without_files_takes_folders() {
    let mut tx = open(CPT);
    tx.delete(OWNER).unwrap();
    let empty = tx.commit_bytes().unwrap();
    let mut tx = open(&empty);
    tx.add("New/Sub/file", b"data").unwrap();
    let out = tx.commit_bytes().unwrap();
    assert_eq!(
        layout(&out),
        expect(&[
            ("New", Some(2)),
            ("New/Sub", Some(1)),
            ("New/Sub/file", None),
        ])
    );
    independent(&out);
}

#[test]
fn forks_and_mac_attributes_work_in_new_folders() {
    let resource = entries(CPT)
        .remove(&format!("{OWNER}/..namedfork/rsrc"))
        .unwrap();
    let attributes = FileAttributes::new()
        .with_type_creator(*b"APPL", *b"TEST")
        .with_finder_flags(0x2100);
    let mut tx = open(CPT);
    // A fork alone does not create its owner or a folder.
    let fork = "New/Sub/app/..namedfork/rsrc";
    assert_eq!(kind(tx.add(fork, &resource[..])), EditErrorKind::NotFound);
    tx.add_with("New/Sub/app", b"data", &attributes).unwrap();
    tx.add("new/SUB/App/..namedfork/rsrc", &resource[..])
        .unwrap();
    // Taken back along with its folder.
    let mode = FileAttributes::new().with_mode(0o644);
    assert!(tx.add_with("Gone/file", [], &mode).is_err());
    let out = tx.commit_bytes().unwrap();
    let records = index(&out);
    assert_eq!(records.len(), 4);
    let fields = &records[3].raw[1 + "app".len()..];
    assert_eq!(&fields[5..13], b"APPLTEST");
    assert_eq!(fields[21..23], [0x21, 0]);
    assert_eq!(entries(&out)[fork], resource);
    independent(&out);
}

#[test]
fn refused_adds_stage_nothing() {
    let long = "x".repeat(32);
    let source = tree();
    let mut tx = open(&source);
    for path in [
        format!("{long}/a"),
        format!("New/{long}/a"),
        format!("New/{long}"),
        "Na\u{ef}ve/a".into(),
        "New//a".into(),
        "New/./a".into(),
        "New/../a".into(),
        "/New/a".into(),
        "New/".into(),
        "Ne:w/a".into(),
        "Ne\\w/a".into(),
        "Ne\nw/a".into(),
        "New/..namedfork/a".into(),
        "New/..NamedFork/rsrc/a".into(),
    ] {
        assert_eq!(
            kind(tx.add(&path, [])),
            EditErrorKind::InvalidPath,
            "{path}"
        );
    }
    assert_eq!(tx.commit_bytes().unwrap(), source);

    let mut tx = open(&source);
    tx.add(&format!("{}/a", &long[1..]), []).unwrap();
    let out = tx.commit_bytes().unwrap();
    assert_eq!(layout(&out).last().unwrap().0, format!("{}/a", &long[1..]));
    independent(&out);
}

#[test]
fn a_file_is_no_parent_and_a_folder_is_no_file() {
    let source = tree();
    let mut tx = open(&source);
    for path in ["Top/deep/test image.img/a", "Top/Deep/Test Image.img/New/a"] {
        assert_eq!(kind(tx.add(path, [])), EditErrorKind::Conflict, "{path}");
    }
    assert_eq!(kind(tx.add("empty", [])), EditErrorKind::AlreadyExists);
    tx.add("New/file", []).unwrap();
    assert_eq!(kind(tx.add("new/FILE/a", [])), EditErrorKind::Conflict);
    assert_eq!(kind(tx.add("new", [])), EditErrorKind::AlreadyExists);
    let out = tx.commit_bytes().unwrap();
    assert_eq!(layout(&out).len(), 6);
}

#[test]
fn nested_archives_get_folders_of_their_own() {
    let mut tx = open(CPT);
    tx.add("New/inner.cpt", tree()).unwrap();
    let outer = tx.commit_bytes().unwrap();
    let mut tx = open(&outer);
    tx.add("Beside/x", b"x").unwrap();
    let mut inner = tx.container("new/INNER.cpt").unwrap();
    inner.add("Empty/Sub/y", b"y").unwrap();
    assert!(inner.add("Bad:/z", []).is_err());
    let out = tx.commit_bytes().unwrap();
    independent(&out);
    let inner = &entries(&out)["New/inner.cpt"];
    assert_eq!(entries(inner)["Empty/Sub/y"], b"y");
    assert_eq!(layout(inner).len(), 6);
    independent(inner);
}

#[test]
fn folders_count_toward_transaction_limits() {
    let mut limits = EditLimits::default();
    // Both forks of the sample, then two folders and a file.
    limits.max_members = 4;
    let mut tx = open_with(CPT, limits).unwrap();
    let refused = tx.add("New/Sub/a", []);
    assert_eq!(kind(refused), EditErrorKind::ResourceLimit);
    assert_eq!(tx.commit_bytes().unwrap(), CPT);
    limits.max_members = 5;
    let mut tx = open_with(CPT, limits).unwrap();
    tx.add("New/Sub/a", []).unwrap();
    let out = tx.commit_bytes().unwrap();

    // Folders staged by earlier adds are counted when writing.
    let two = |limits| {
        let mut tx = open_with(CPT, limits).unwrap();
        tx.add("A/a", []).unwrap();
        tx.add("B/b", []).unwrap();
        tx.commit_bytes()
    };
    assert_eq!(kind(two(limits)), EditErrorKind::ResourceLimit);
    limits.max_members = 6;
    two(limits).unwrap();

    let sized = |max| {
        let mut limits = EditLimits::default();
        limits.max_output_bytes = max;
        let mut tx = open_with(CPT, limits).unwrap();
        tx.add("New/Sub/a", []).unwrap();
        tx.commit_bytes()
    };
    assert_eq!(sized(out.len() as u64).unwrap(), out);
    let short = sized(out.len() as u64 - 1);
    assert_eq!(kind(short), EditErrorKind::ResourceLimit);
}

#[test]
fn record_count_limits_depth() {
    let mut limits = EditLimits::default();
    limits.max_name_bytes = 512 * 1024 * 1024;
    let path = |folders| "d/".repeat(folders) + "file";

    // By default the names of so many folders exceed the name limit.
    let mut tx = open(CPT);
    let refused = tx.add(&path(9_998), []);
    assert_eq!(kind(refused), EditErrorKind::ResourceLimit);

    let mut tx = open_with(CPT, limits).unwrap();
    let refused = tx.add(&path(10_000), []);
    assert_eq!(kind(refused), EditErrorKind::ResourceLimit);
    let refused = tx.add(&path(70_000), []);
    assert_eq!(kind(refused), EditErrorKind::ResourceLimit);
    tx.add(&path(9_998), b"deep").unwrap();
    let out = tx.commit_bytes().unwrap();
    let start = word(&out[4..8]);
    assert_eq!(word(&out[start + 4..start + 6]), 10_000);
    assert_eq!(entries(&out)[&path(9_998)], b"deep");

    // The archive is full until a file goes.
    let mut tx = open_with(&out, limits).unwrap();
    tx.add("d/more", []).unwrap();
    assert_eq!(kind(tx.commit_bytes()), EditErrorKind::ResourceLimit);
    let mut tx = open_with(&out, limits).unwrap();
    tx.delete(OWNER).unwrap();
    tx.add("d/more", []).unwrap();
    let out = tx.commit_bytes().unwrap();
    assert_eq!(layout(&out)[0], ("d".to_owned(), Some(9_999)));

    // A single record too many beside the existing file.
    let mut tx = open_with(CPT, limits).unwrap();
    tx.add(&path(9_999), []).unwrap();
    assert_eq!(kind(tx.commit_bytes()), EditErrorKind::ResourceLimit);
}

#[test]
fn many_files_in_new_folders_reach_the_record_limit() {
    let commit = |files| {
        let mut tx = open(CPT);
        for i in 0..files {
            tx.add(&format!("New/{}/{i}", i % 7), []).unwrap();
        }
        tx.commit_bytes()
    };
    let out = commit(9_991).unwrap();
    assert_eq!(layout(&out)[1], ("New".to_owned(), Some(9_998)));
    assert_eq!(entries(&out).len(), 9_991 + 2);
    assert_eq!(kind(commit(9_992)), EditErrorKind::ResourceLimit);
}

// The reader would leave out files past its allowance for paths.
#[test]
fn paths_the_reader_would_skip_are_refused() {
    let folder = format!("{}/", "x".repeat(31)).repeat(600);
    let commit = |files| {
        let mut tx = open(CPT);
        for i in 0..files {
            tx.add(&format!("{folder}{i}"), []).unwrap();
        }
        tx.commit_bytes()
    };
    assert_eq!(entries(&commit(800).unwrap()).len(), 802);
    assert_eq!(kind(commit(900)), EditErrorKind::ResourceLimit);
}

#[test]
fn a_file_and_its_new_folders_must_fit_the_name_limit_together() {
    let mut limits = EditLimits::default();
    limits.max_name_bytes = (0..)
        .find(|&max| {
            limits.max_name_bytes = max;
            open_with(CPT, limits).is_ok()
        })
        .unwrap();
    // `aa`, `aa/bb` and `aa/bb/c`.
    limits.max_name_bytes += 2 + 5 + 7;
    let mut tx = open_with(CPT, limits).unwrap();
    let refused = tx.add("aa/bb/cc", []);
    assert_eq!(kind(refused), EditErrorKind::ResourceLimit);
    tx.add("aa/bb/c", []).unwrap();
    tx.commit_bytes().unwrap();
}

#[test]
fn empty_folders_get_records_of_their_own() {
    let mut tx = open(&tree());
    tx.add_directory("top/Hollow").unwrap();
    tx.add_directory("New/Sub").unwrap();
    tx.add_directory("Next").unwrap();
    tx.add("next/a", b"a").unwrap();
    tx.delete("empty").unwrap();
    assert_eq!(kind(tx.delete("Top")), EditErrorKind::Conflict);
    let out = tx.commit_bytes().unwrap();
    let file = format!("Top/Deep/{OWNER}");
    let expected = [
        ("Top", Some(3)),
        ("Top/Hollow", Some(0)),
        ("Top/Deep", Some(1)),
        (file.as_str(), None),
        ("New", Some(1)),
        ("New/Sub", Some(0)),
        ("Next", Some(1)),
        ("Next/a", None),
    ];
    assert_eq!(layout(&out), expect(&expected));
    independent(&out);

    let mut tx = open(&out);
    // New files beside deleted folders.
    for path in ["Top/Hollow", "New/Sub", "New"] {
        tx.delete(path).unwrap();
    }
    for i in 0..9 {
        tx.add(&format!("f{i}"), b"new").unwrap();
    }
    let out = tx.commit_bytes().unwrap();
    assert_eq!(entries(&out).len(), 9 + 1 + 2);
    assert_eq!(layout(&out).len(), 9 + 5);
    independent(&out);
}

#[test]
fn empty_folders_reach_the_record_limit() {
    let commit = |folders| {
        let mut tx = open(CPT);
        for i in 0..folders {
            tx.add_directory(&format!("{i}")).unwrap();
        }
        tx.commit_bytes()
    };
    let out = commit(9_999).unwrap();
    assert_eq!(layout(&out).len(), 10_000);
    assert_eq!(kind(commit(10_000)), EditErrorKind::ResourceLimit);
    // One goes for one that comes.
    let mut tx = open(&out);
    tx.delete("17").unwrap();
    tx.add_directory("new").unwrap();
    assert_eq!(layout(&tx.commit_bytes().unwrap()).len(), 10_000);
}

#[test]
fn an_index_that_ends_early_is_reported() {
    for (count, records) in [(2, sample_record().to_vec()), (2, b"\x81d\0\0".to_vec())] {
        let report = Loader::from_bytes(with_index(count, &records), "a.cpt")
            .visit_with_report(EntryType::All, |_| Ok(VisitAction::Handled))
            .unwrap();
        assert!(report.empty_directories.is_empty());
        let message = &report.diagnostics[0].message;
        assert!(message.contains("the index is truncated"), "{message}");
    }
}
