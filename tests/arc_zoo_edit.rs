//! Edits of ARC, PAK, Spark and ZOO archives through the public API.
#![cfg(all(feature = "edit", feature = "dos"))]

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Command;

use unretro::{
    ContainerFormat, EditErrorKind, EditLimits, EditTransaction, EntryType, Error, FileAttributes,
    Loader, Metadata, Timestamp, VisitAction,
};

mod common;

// 1993-01-01 12:00:00, the time of everything in the fixtures.
const NOON: i64 = 725_889_600;
// 2001-02-03 04:05:06.
const DAY: i64 = 981_173_106;

const ARC: [(&str, &str); 8] = [
    ("arc", "small.arc"),
    ("arc", "small.pak"),
    ("arc", "small7.arc"),
    ("arc", "small.spk"),
    ("arc", "crunched.arc"),
    ("arc", "crushed.pak"),
    ("arc", "distilled.pak"),
    ("arc", "trimmed.arc"),
];
const ZOO: [(&str, &str); 3] = [
    ("zoo", "type1.zoo"),
    ("zoo", "type2.zoo"),
    ("zoo", "large.zoo"),
];

#[derive(Clone, Debug, PartialEq)]
struct File {
    data: Vec<u8>,
    metadata: Metadata,
}

impl File {
    fn method(&self) -> &str {
        self.metadata.compression_method.as_deref().unwrap()
    }
}

#[derive(Debug, PartialEq)]
struct Listing {
    files: BTreeMap<String, File>,
    folders: BTreeSet<String>,
    problems: usize,
}

fn fixture((set, name): (&str, &str)) -> Vec<u8> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata");
    std::fs::read(root.join(set).join(name)).unwrap()
}

fn list(bytes: &[u8], name: &str) -> Listing {
    let inside = |path: &str| path.strip_prefix(&format!("{name}/")).unwrap().to_owned();
    let mut files = BTreeMap::new();
    let report = Loader::from_bytes(bytes.to_vec(), name)
        .with_max_depth(1)
        .visit_with_report(EntryType::All, |entry| {
            let file = File {
                data: entry.data.to_vec(),
                metadata: entry.metadata.cloned().unwrap_or_default(),
            };
            files.insert(inside(entry.path), file);
            Ok(VisitAction::Handled)
        })
        .unwrap();
    assert!(
        matches!(
            report.root_format,
            Some(ContainerFormat::Arc | ContainerFormat::Zoo)
        ),
        "{name}"
    );
    Listing {
        files,
        folders: report.empty_directories.iter().map(|p| inside(p)).collect(),
        problems: report.diagnostics.len(),
    }
}

fn edit(bytes: &[u8], name: &str) -> EditTransaction {
    Loader::from_bytes(bytes.to_vec(), name).edit().unwrap()
}

fn kind<T>(result: unretro::Result<T>) -> EditErrorKind {
    match result.err().expect("expected an edit error") {
        Error::Edit(err) => err.kind,
        err => panic!("{err}"),
    }
}

fn refusal(bytes: &[u8], name: &str) -> String {
    let result = Loader::from_bytes(bytes.to_vec(), name).edit();
    result.err().expect("expected a refusal").to_string()
}

fn words(len: usize, mut seed: u32) -> Vec<u8> {
    let mut out = Vec::new();
    while out.len() < len {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
        out.extend_from_slice(format!("line {} of the text\r\n", seed >> 24).as_bytes());
        if seed & 0x3F_0000 == 0 {
            out.extend(vec![b'='; 200]);
        }
    }
    out
}

fn noise(len: usize) -> Vec<u8> {
    let mut seed = 0x9E37_79B9u32;
    (0..len)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as u8
        })
        .collect()
}

fn position(bytes: &[u8], needle: &[u8]) -> usize {
    bytes
        .windows(needle.len())
        .position(|window| window == needle)
        .unwrap()
}

fn has(bytes: &[u8], needle: &[u8]) -> bool {
    bytes.windows(needle.len()).any(|window| window == needle)
}

// Replaces the last member of every method, deletes one, adds one, and compares
// everything else. Returns the archives written.
fn round_trip(original: &[u8], name: &str) -> Vec<Vec<u8>> {
    let before = list(original, name);
    assert_eq!(edit(original, name).commit_bytes().unwrap(), original);
    let new = ["NEWFILE.TXT", "NewFile"]
        .into_iter()
        .find(|new| edit(original, name).add(new, *b"x").is_ok())
        .unwrap();

    let mut tx = edit(original, name);
    tx.add(new, words(20_000, 3)).unwrap();
    let longer = tx.commit_bytes().unwrap();
    let mut tx = edit(&longer, name);
    tx.delete(new).unwrap();
    assert_eq!(tx.commit_bytes().unwrap(), original, "{name}");

    let methods: BTreeSet<_> = before.files.values().map(File::method).collect();
    let mut written = Vec::new();
    for method in methods {
        for data in [words(70_000, 1), b"tiny".to_vec(), noise(9000), vec![]] {
            let mut tx = edit(original, name);
            let mut expected = before.files.clone();
            let target = before
                .files
                .iter()
                .rev()
                .filter(|(_, file)| file.method() == method)
                .map(|(path, _)| path)
                .find(|path| tx.replace(path, data.clone()).is_ok())
                .unwrap_or_else(|| panic!("{name}: nothing {method} can be replaced"));
            expected.get_mut(target).unwrap().data = data.clone();
            let gone = before
                .files
                .keys()
                .find(|&path| path != target && tx.delete(path).is_ok());
            if let Some(gone) = gone {
                expected.remove(gone);
                assert_eq!(kind(tx.read(gone)), EditErrorKind::NotFound);
            }
            let added = words(5000, 2);
            tx.add(new, added.clone()).unwrap();
            for (path, file) in &expected {
                assert_eq!(tx.read(path).unwrap(), file.data, "{name}: {path}");
            }
            assert_eq!(tx.read(new).unwrap(), added);

            let bytes = tx.commit_bytes().unwrap();
            let mut after = list(&bytes, name);
            assert_eq!(after.files.remove(new).unwrap().data, added);
            assert!(after.files == expected, "{name}: {method} {}", data.len());
            assert!(after.folders.is_superset(&before.folders), "{name}");
            assert!(after.problems <= before.problems, "{name}");
            written.push(bytes);
        }
    }
    written
}

#[test]
fn replaced_files_keep_their_method() {
    for file in ARC.into_iter().chain(ZOO) {
        assert!(!round_trip(&fixture(file), file.1).is_empty());
    }
}

#[test]
fn sizes_grow_and_shrink() {
    for (file, path) in [
        (("arc", "crunched.arc"), "M5.BIN"),
        (("arc", "crunched.arc"), "M7.BIN"),
        (("arc", "small.arc"), "M4.BIN"),
        (("arc", "small.arc"), "M8.BIN"),
        (("arc", "crushed.pak"), "BIG.BIN"),
        (("arc", "distilled.pak"), "TEXT.TXT"),
        (("arc", "trimmed.arc"), "TEXT.TXT"),
        (("zoo", "large.zoo"), "BIG.BIN"),
        (("zoo", "large.zoo"), "TEXT.TXT"),
    ] {
        let original = fixture(file);
        // Packed with the longest codes, these would shrink more than readers
        // accept.
        let zeros = vec![0; 30 << 20];
        for data in [zeros, words(1 << 20, 9), noise(200_000), b"A".to_vec()] {
            let mut tx = edit(&original, file.1);
            tx.replace(path, data.clone()).unwrap();
            let bytes = tx.commit_bytes().unwrap();
            let after = list(&bytes, file.1);
            assert!(after.files[path].data == data, "{file:?} {path}");
        }
    }
}

// Not all of these can be tested by it, see `docs/arc/README.md`.
#[test]
fn lsar_accepts_the_results() {
    if Command::new("lsar").arg("-v").output().is_err() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("unretro-arc-zoo-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for (file, replaced) in [
        (("arc", "small.arc"), "M8.BIN"),
        (("arc", "small.arc"), "M9.BIN"),
        (("arc", "small.arc"), "M4.BIN"),
        (("zoo", "type1.zoo"), "LZW.BIN"),
        (("zoo", "type2.zoo"), "sub/dir/a_long_name.text"),
        (("zoo", "large.zoo"), "BIG.BIN"),
    ] {
        let mut tx = edit(&fixture(file), file.1);
        tx.replace(replaced, words(100_000, 4)).unwrap();
        tx.add("NEW.TXT", words(30_000, 5)).unwrap();
        let path = dir.join(file.1);
        std::fs::write(&path, tx.commit_bytes().unwrap()).unwrap();
        let out = Command::new("lsar").arg("-t").arg(&path).output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(text.contains(" 0 failed."), "{file:?}: {text}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

/// The round trip over real archives: every file in `dos/arc` and
/// `dos/zoo` of the samples.
#[test]
fn real_archives_survive_edits() {
    let Some(samples) = common::samples_dir() else {
        eprintln!("skipped: set UNRETRO_SAMPLES to check real archives");
        return;
    };
    for family in ["arc", "zoo"] {
        let dir = samples.join("dos").join(family);
        let mut edited = 0;
        let mut paths: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.is_file())
            .collect();
        paths.sort();
        for path in paths {
            let name = path.file_name().unwrap().to_str().unwrap();
            let Ok(bytes) = std::fs::read(&path) else {
                continue;
            };
            let mut format = None;
            let report = Loader::from_bytes(bytes.clone(), name)
                .with_max_depth(1)
                .visit_with_report(EntryType::All, |_| Ok(VisitAction::Handled));
            if let Ok(report) = report {
                format = report.root_format;
            }
            if !matches!(format, Some(ContainerFormat::Arc | ContainerFormat::Zoo)) {
                continue;
            }
            match Loader::from_bytes(bytes.clone(), name).edit() {
                Ok(_) => {
                    round_trip(&bytes, name);
                    edited += 1;
                }
                Err(err) => {
                    let why = err.to_string();
                    let known = ["self-extracting", "encrypted", "envelope", "damaged"];
                    assert!(known.iter().any(|word| why.contains(word)), "{name}: {why}");
                }
            }
        }
        assert!(edited > 0, "no {family} archive could be edited");
    }
}

// ---- What new files are packed with ----

#[test]
fn new_files_use_what_the_maker_of_the_archive_had() {
    let data = words(40_000, 6);
    for (file, new, method) in [
        (("arc", "small.arc"), "NEW.TXT", "squashed"),
        (("arc", "small.pak"), "NEW.TXT", "distilled"),
        (("arc", "crushed.pak"), "NEW.TXT", "crushed"),
        (("arc", "small7.arc"), "NEW.TXT", "trimmed"),
        (("arc", "trimmed.arc"), "NEW.TXT", "trimmed"),
        (("arc", "small.spk"), "New", "compressed"),
        (("zoo", "type1.zoo"), "NEW.TXT", "lzw"),
        (("zoo", "type2.zoo"), "NEW.TXT", "lzh"),
    ] {
        let mut tx = edit(&fixture(file), file.1);
        tx.add(new, data.clone()).unwrap();
        let after = list(&tx.commit_bytes().unwrap(), file.1);
        assert_eq!(after.files[new].method(), method, "{file:?}");
        assert!(after.files[new].data == data);

        let mut tx = edit(&fixture(file), file.1);
        tx.add(new, noise(3000)).unwrap();
        let after = list(&tx.commit_bytes().unwrap(), file.1);
        assert_eq!(after.files[new].method(), "stored", "{file:?}");
    }
    // An archive of ARC 5 before version 5.10 has nothing newer than method 7.
    let mut tx = edit(&fixture(("arc", "crunched.arc")), "crunched.arc");
    tx.add("NEW.TXT", data).unwrap();
    let bytes = tx.commit_bytes().unwrap();
    assert_eq!(bytes[position(&bytes, b"NEW.TXT\0") - 1], 7);
}

// ---- ARC ----

#[test]
fn folders_of_arc_7_have_the_right_sizes() {
    let original = fixture(("arc", "small7.arc"));
    let mut tx = edit(&original, "small7.arc");
    tx.replace("DIR/INNER.TXT", vec![b'x'; 1000]).unwrap();
    tx.add("DIR/MORE.TXT", *b"more").unwrap();
    tx.add("A/B/C.TXT", *b"deep").unwrap();
    tx.add_directory("EMPTY").unwrap();
    let bytes = tx.commit_bytes().unwrap();
    let word = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
    for (name, unpacked) in [("DIR", 1004), ("A", 4), ("B", 4), ("EMPTY", 0)] {
        let at = position(&bytes, format!("\x1a\x1e{name}\0").as_bytes());
        let end = at + 29 + word(at + 15);
        assert_eq!(bytes[end - 2..end], [0x1A, 31], "{name}");
        assert_eq!(word(at + 25), unpacked, "{name}");
        assert_eq!(bytes[at + 23..at + 25], [0; 2]);
    }
    let after = list(&bytes, "small7.arc");
    assert_eq!(after.problems, 0);
    assert_eq!(after.files["A/B/C.TXT"].data, b"deep");
    assert!(after.folders.contains("EMPTY"));

    // Undone, it is the original again.
    let mut tx = edit(&bytes, "small7.arc");
    let inner = list(&original, "small7.arc").files["DIR/INNER.TXT"].clone();
    tx.replace("DIR/INNER.TXT", inner.data).unwrap();
    tx.delete("DIR/MORE.TXT").unwrap();
    tx.delete("A/B/C.TXT").unwrap();
    for folder in ["A/B", "A", "EMPTY"] {
        tx.delete(folder).unwrap();
    }
    assert_eq!(
        list(&tx.commit_bytes().unwrap(), "small7.arc"),
        list(&original, "small7.arc")
    );
}

#[test]
fn information_goes_with_its_member() {
    let original = fixture(("arc", "small7.arc"));
    let mut tx = edit(&original, "small7.arc");
    tx.delete("Trimmed member.bin").unwrap();
    let bytes = tx.commit_bytes().unwrap();
    assert!(!has(&bytes, b"Trimmed member.bin") && !has(&bytes, b"TRIMMED.BIN"));
    assert!(has(&bytes, b"test archive"));
    let mut tx = edit(&original, "small7.arc");
    tx.replace("Trimmed member.bin", *b"other").unwrap();
    let bytes = tx.commit_bytes().unwrap();
    assert!(has(&bytes, b"Trimmed member.bin"));
}

// The header of method 81 is four bytes shorter.
#[test]
fn spark_dates_change_in_both_headers() {
    let original = fixture(("arc", "small.spk"));
    let time = Timestamp::utc(DAY);
    for (name, fields) in [("Old", 25), ("Dir/Text", 29)] {
        let mut tx = edit(&original, "small.spk");
        tx.set_attributes(name, &FileAttributes::new().with_modified(time))
            .unwrap();
        let bytes = tx.commit_bytes().unwrap();
        let after = list(&bytes, "small.spk");
        assert_eq!(after.problems, 0);
        assert_eq!(after.files[name].metadata.modified, Some(time), "{name}");

        let stored = [name.rsplit('/').next().unwrap().as_bytes(), b"\0"].concat();
        let start = position(&original, &stored) - 2;
        // The DOS date, and the two addresses except for the file type.
        let changed = [19..23, fields..fields + 1, fields + 4..fields + 8];
        for (at, (old, new)) in original.iter().zip(&bytes).enumerate() {
            let may_change = changed
                .iter()
                .any(|range| range.contains(&(at - start.min(at))));
            assert!(old == new || (at >= start && may_change), "{name}: {at}");
        }
        assert_eq!(bytes.len(), original.len());
    }
}

#[test]
fn spark_folders_and_fields_are_kept() {
    let original = fixture(("arc", "small.spk"));
    let mut tx = edit(&original, "small.spk");
    tx.replace("Dir/Text", words(3000, 1)).unwrap();
    tx.add("Dir/Sub/New", words(3000, 2)).unwrap();
    tx.add_directory("Empty").unwrap();
    let bytes = tx.commit_bytes().unwrap();
    let after = list(&bytes, "small.spk");
    assert_eq!(after.problems, 0);
    assert_eq!(after.files["Dir/Sub/New"].method(), "compressed");
    assert!(after.folders.contains("Empty"));
    // Load address, execution address and attributes.
    let fields = |bytes: &[u8], name: &[u8]| {
        let at = position(bytes, name) + 27;
        bytes[at..at + 12].to_vec()
    };
    for name in [&b"Text\0"[..], b"Data\0", b"Old\0"] {
        assert_eq!(fields(&bytes, name), fields(&original, name));
    }
    assert_eq!(fields(&bytes, b"Sub\0")[..4], [0, 0xDC, 0xFD, 0xFF]);
    assert_eq!(fields(&bytes, b"New\0")[..4], [0, 0xFD, 0xFF, 0xFF]);
    assert_eq!(*bytes.last().unwrap(), 0x80);
    let at = position(&bytes, b"\x1a\x82Empty\0");
    assert_eq!(bytes[at + 41..at + 43], [0x1A, 0x80]);
}

#[test]
fn pak_records_follow_their_members() {
    let original = fixture(("arc", "small.pak"));
    let end = position(&original, b"\x1a\0\xfe\x01");
    assert_eq!(
        original[end + 2..],
        *b"\xfe\x01\0\0\x05\0\0\0HELLO\xfe\x02\x02\0\x05\0\0\0\\DIR\\\xfe\0"
    );

    // Another member before it goes.
    let mut tx = edit(&original, "small.pak");
    tx.delete("CRUSHED.BIN").unwrap();
    tx.add("A/B/NEW.TXT", *b"new").unwrap();
    let bytes = tx.commit_bytes().unwrap();
    assert!(bytes.ends_with(
        b"\x1a\0\xfe\x01\0\0\x05\0\0\0HELLO\xfe\x02\x01\0\x05\0\0\0\\DIR\\\
          \xfe\x02\x03\0\x05\0\0\0\\A\\B\\\xfe\0"
    ));
    let after = list(&bytes, "small.pak");
    assert_eq!(after.files["A/B/NEW.TXT"].data, b"new");
    assert!(after.files.contains_key("DIR/DISTILL.TXT"));

    // The member goes, and its record with it.
    let mut tx = edit(&original, "small.pak");
    tx.delete("DIR/DISTILL.TXT").unwrap();
    let bytes = tx.commit_bytes().unwrap();
    assert!(bytes.ends_with(b"\x1a\0\xfe\x01\0\0\x05\0\0\0HELLO\xfe\0"));
    // A path is all there is of a folder.
    let mut tx = edit(&original, "small.pak");
    assert_eq!(
        kind(tx.add_directory("EMPTY")),
        EditErrorKind::UnsupportedMember
    );
}

#[test]
fn pak_envelopes_and_unknown_records_are_refused() {
    let original = fixture(("arc", "small.pak"));
    let end = original.len() - 2;
    for (record, why) in [
        (&b"\xfe\x03\0\0\x04\0\0\0seal"[..], "security envelope"),
        (b"\xfe\x04\0\0\x04\0\0\0code", "unknown records"),
        (b"\xfe\x02\x01\0\xff\0\0\0", "cut off"),
        (b"\xfe\x01\x01\0\x01\0\0\0AB", "no end"),
    ] {
        let mut bytes = original.clone();
        bytes.splice(end..end, record.iter().copied());
        let text = refusal(&bytes, "small.pak");
        assert!(text.contains(why), "{text}");
    }
}

// An archive comment, a comment for each of the nine members, and padding.
fn with_comments() -> Vec<u8> {
    let mut bytes = fixture(("arc", "small.arc"));
    let pad = |text: String| format!("{text:<32}").into_bytes();
    bytes.extend(pad("About all of it".into()));
    let descriptor = bytes.len() as u32;
    bytes.extend_from_slice(&[1, 0x16, 0x50, 0]);
    bytes.extend_from_slice(&[b' '; 28]);
    for number in 1..=9 {
        bytes.extend(pad(format!("Comment {number}")));
    }
    bytes.extend_from_slice(b"PK\xAAU");
    bytes.extend_from_slice(&descriptor.to_le_bytes());
    bytes.extend_from_slice(&[0; 5]);
    bytes
}

#[test]
fn pkarc_comments_follow_their_members() {
    let original = with_comments();
    round_trip(&original, "small.arc");
    let mut tx = edit(&original, "small.arc");
    tx.delete("M2.TXT").unwrap();
    tx.replace("M3.BIN", words(500, 1)).unwrap();
    tx.add("NEW.TXT", *b"new").unwrap();
    let bytes = tx.commit_bytes().unwrap();
    let end = bytes.len() - 13;
    assert_eq!(bytes[end..end + 4], *b"PK\xAAU");
    let descriptor = u32::from_le_bytes(bytes[end + 4..end + 8].try_into().unwrap()) as usize;
    let text = |range: std::ops::Range<usize>| String::from_utf8(bytes[range].to_vec()).unwrap();
    assert_eq!(bytes[descriptor - 34..descriptor - 32], [0x1A, 0]);
    assert_eq!(
        text(descriptor - 32..descriptor).trim_end(),
        "About all of it"
    );
    let comments: Vec<_> = (descriptor + 32..end)
        .step_by(32)
        .map(|at| text(at..at + 32).trim_end().to_owned())
        .collect();
    let kept = [1, 3, 4, 5, 6, 7, 8, 9].map(|number| format!("Comment {number}"));
    assert_eq!(comments[..8], kept);
    assert_eq!(comments[8..], [""]);
    assert!(bytes.ends_with(&[0; 5]));

    let mut wrong = original;
    let at = wrong.len() - 9;
    wrong[at..at + 4].copy_from_slice(&7u32.to_le_bytes());
    assert!(refusal(&wrong, "small.arc").contains("comments"));
}

#[test]
fn names_that_an_archive_cannot_hold_are_refused() {
    for (file, bad, good) in [
        (
            ("arc", "small.arc"),
            &["A/B.TXT", "THIRTEEN.CHRS", "\u{4e00}", "A:B", "m1.txt"][..],
            &["\u{e4}.TXT", "TWELVE.CHARS"][..],
        ),
        (
            ("arc", "small.spk"),
            &[
                "a.b",
                "a b",
                "Dir/a.b",
                "ThirteenChars",
                "\u{4e00}",
                "dir/text",
            ],
            &["Dir/\u{e4}", "\u{fc}ber"],
        ),
        (("arc", "small7.arc"), &["LONGFOLDERNAME/A"], &["A/B"]),
        (
            ("arc", "small.pak"),
            &["LONGFOLDERNAME/A", "dir/distill.txt"],
            &["DIR/A"],
        ),
        (
            ("zoo", "type1.zoo"),
            &["A/B.TXT", "THIRTEEN.CHRS", "\u{4e00}"],
            &["TWELVE.CHARS"],
        ),
        (
            ("zoo", "type2.zoo"),
            &["a;1", "\u{4e00}", "SUB/dir/A_long_name.text"],
            &["any/folder/and a long name.with.dots"],
        ),
    ] {
        for path in bad {
            let mut tx = edit(&fixture(file), file.1);
            let kind = kind(tx.add(path, *b"x"));
            assert!(
                matches!(
                    kind,
                    EditErrorKind::InvalidPath
                        | EditErrorKind::AlreadyExists
                        | EditErrorKind::Conflict
                ),
                "{file:?} {path}: {kind:?}"
            );
        }
        for path in good {
            let mut tx = edit(&fixture(file), file.1);
            tx.add(path, *b"x").unwrap();
            let after = list(&tx.commit_bytes().unwrap(), file.1);
            assert_eq!(after.files[*path].data, b"x", "{file:?}");
        }
    }
    for file in [
        ("arc", "small.arc"),
        ("zoo", "type1.zoo"),
        ("zoo", "type2.zoo"),
    ] {
        let mut tx = edit(&fixture(file), file.1);
        assert_eq!(
            kind(tx.add_directory("EMPTY")),
            EditErrorKind::UnsupportedMember
        );
    }
}

#[test]
fn unsafe_layouts_are_refused() {
    let arc = fixture(("arc", "small.arc"));
    let zoo = fixture(("zoo", "type1.zoo"));
    let mut program = b"MZ".to_vec();
    program.resize(0x200, 0);
    program[2..6].copy_from_slice(&[0, 0, 1, 0]);
    program[8..10].copy_from_slice(&[4, 0]);
    for (bytes, name) in [(&arc, "small.exe"), (&zoo, "zoo.exe")] {
        let extractor = [&program[..], bytes].concat();
        let text = refusal(&extractor, name);
        assert!(text.contains("self-extract"), "{text}");
    }

    // Every member garbled.
    let mut garbled = fixture(("arc", "crunched.arc"));
    let len = garbled.len();
    let mut at = 0;
    while garbled[at + 1] != 0 {
        let size = u32::from_le_bytes(garbled[at + 15..at + 19].try_into().unwrap()) as usize;
        for (index, byte) in garbled[at + 29..at + 29 + size].iter_mut().enumerate() {
            *byte ^= b"KEY"[index % 3];
        }
        at += 29 + size;
    }
    assert_eq!(at + 2, len);
    let text = refusal(&garbled, "crunched.arc");
    assert!(text.contains("encrypted"), "{text}");

    assert!(refusal(&arc[..arc.len() - 8], "small.arc").contains("cut off"));
    let mut broken = arc.clone();
    let member = position(&broken, b"M7.BIN") - 2;
    broken[member] = b'?';
    let text = refusal(&broken, "small.arc");
    assert!(text.contains("broken"), "{text}");

    let mut broken = zoo.clone();
    broken[137] = 0;
    assert!(refusal(&broken, "type1.zoo").contains("broken"));
    // The first entry points back to itself, and data lies outside.
    for (at, value, why) in [
        (40, 34u32, "usual order"),
        (44, 180, "usual order"),
        (58, 100_000, "outside"),
    ] {
        let mut broken = zoo.clone();
        broken[at..at + 4].copy_from_slice(&value.to_le_bytes());
        let text = refusal(&broken, "type1.zoo");
        assert!(text.contains(why), "{at}: {text}");
    }
}

#[test]
fn a_damaged_member_is_copied_as_it_is() {
    for (file, path, data) in [
        (("arc", "small.arc"), "M8.BIN", &b"M8.BIN"[..]),
        (("zoo", "type1.zoo"), "LZW.BIN", b"@)#(\0\0\x83"),
    ] {
        let mut bytes = fixture(file);
        // In the packed data.
        let at = position(&bytes, data) + if file.0 == "arc" { 30 } else { 7 };
        bytes[at] ^= 0x55;
        let mut tx = edit(&bytes, file.1);
        assert!(tx.read(path).is_err());
        tx.add("NEW.TXT", *b"new").unwrap();
        let after = tx.commit_bytes().unwrap();
        let mut tx = edit(&after, file.1);
        tx.delete("NEW.TXT").unwrap();
        assert_eq!(tx.commit_bytes().unwrap(), bytes);
    }
}

// The first byte of Spark's method `FF` is a code width, which new data must not
// take over from damaged data.
#[test]
fn a_damaged_code_width_is_not_used_again() {
    for width in [0, 8, 17, 31] {
        let mut original = fixture(("arc", "small.spk"));
        let at = position(&original, b"Text\0") + 39;
        assert_eq!(original[at], 16);
        original[at] = width;
        assert_eq!(list(&original, "small.spk").problems, 1);
        let data = words(5000, 1);
        let mut tx = edit(&original, "small.spk");
        tx.add("New", data.clone()).unwrap();
        let after = list(&tx.commit_bytes().unwrap(), "small.spk");
        assert_eq!(after.files["New"].data, data);
        // Nothing but the damaged file is lost.
        assert_eq!(after.problems, 1);

        let mut tx = edit(&original, "small.spk");
        tx.replace("Dir/Text", data.clone()).unwrap();
        let after = list(&tx.commit_bytes().unwrap(), "small.spk");
        assert_eq!(after.files["Dir/Text"].data, data);
        assert_eq!(after.problems, 0);
    }
}

#[test]
fn an_archive_can_lose_its_last_file() {
    for file in ARC.into_iter().chain(ZOO) {
        let original = fixture(file);
        let mut tx = edit(&original, file.1);
        for path in list(&original, file.1).files.keys() {
            tx.delete(path).unwrap();
        }
        let empty = tx.commit_bytes().unwrap();
        let new = if file.1.ends_with("spk") {
            "New"
        } else {
            "NEW.TXT"
        };
        let mut tx = edit(&empty, file.1);
        tx.add(new, words(3000, 8)).unwrap();
        let after = list(&tx.commit_bytes().unwrap(), file.1);
        assert_eq!(after.files[new].data, words(3000, 8), "{file:?}");
    }
    // Only the name tells what the two bytes are.
    let two = b"\x1a\0".to_vec();
    assert!(Loader::from_bytes(two.clone(), "a.arc").edit().is_ok());
    assert!(Loader::from_bytes(two, "a.bin").edit().is_err());
}

// A member as `ARC` writes it, or `Spark` with a load address.
fn member(method: u8, name: &str, data: &[u8], load: Option<u32>) -> Vec<u8> {
    let len = (data.len() as u32).to_le_bytes();
    let mut out = vec![0x1A, method];
    out.extend_from_slice(name.as_bytes());
    out.resize(15, 0);
    out.extend_from_slice(&len);
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&crc16(data).to_le_bytes());
    out.extend_from_slice(&len);
    if let Some(load) = load {
        out[1] |= 0x80;
        out.extend_from_slice(&load.to_le_bytes());
        out.extend_from_slice(&[0; 8]);
    }
    out.extend_from_slice(data);
    out
}

fn arc(members: &[Vec<u8>]) -> Vec<u8> {
    [&members.concat()[..], &[0x1A, 0]].concat()
}

fn stored(name: &str, data: &[u8]) -> Vec<u8> {
    member(2, name, data, None)
}

fn long_name(name: &str) -> Vec<u8> {
    let mut item = vec![name.len() as u8 + 4, 0, 1];
    item.extend_from_slice(name.as_bytes());
    item.push(0);
    member(21, "ITEM", &item, None)
}

#[test]
fn an_edit_must_leave_an_archive_that_readers_recognize() {
    let first = stored("A.TXT", b"a");
    let second = stored("B.TXT", b"b");
    let odd = member(12, "ODD", b"odd", None);
    let last = stored("C.TXT", b"c");
    let whole = arc(&[first, second, odd.clone(), last.clone()]);
    for (name, path) in [("a.arc", "A.TXT"), ("a.arc", "B.TXT")] {
        let mut tx = edit(&whole, name);
        tx.delete(path).unwrap();
        let text = tx.commit_bytes().unwrap_err().to_string();
        assert!(text.contains("recognize"), "{text}");
    }
    let mut tx = edit(&whole, "a.arc");
    tx.delete("C.TXT").unwrap();
    assert_eq!(list(&tx.commit_bytes().unwrap(), "a.arc").files.len(), 2);

    // Readers look at 64 members when the name says nothing.
    let mut many: Vec<_> = (0..64).map(|n| stored(&format!("F{n}"), b"x")).collect();
    many.extend([odd, last]);
    let mut tx = edit(&arc(&many), "many");
    tx.delete("F0").unwrap();
    assert!(tx.commit_bytes().is_err());
    let mut tx = edit(&arc(&many), "many");
    tx.replace("F0", noise(100)).unwrap();
    assert_eq!(list(&tx.commit_bytes().unwrap(), "many").files.len(), 65);

    // Nothing is left to tell by.
    let one = arc(&[stored("A.TXT", b"a")]);
    let mut tx = edit(&one, "one.bin");
    tx.delete("A.TXT").unwrap();
    assert!(tx.commit_bytes().is_err());
}

#[test]
fn a_spark_file_with_the_type_of_a_folder_stays_a_file() {
    let whole = arc(&[
        member(2, "Pic", b"PK zip data", Some(0xFFFD_DC00)),
        member(2, "Text", b"text", Some(0xFFFF_FD00)),
    ]);
    let nested = arc(&[member(2, "In", b"in", Some(0xFFFF_FD00))]);
    for data in [&b""[..], b"\x1a\0", b"\x1a\x80", &nested] {
        let mut tx = edit(&whole, "a.arc");
        assert_eq!(
            kind(tx.replace("Pic", data)),
            EditErrorKind::UnsupportedMember
        );
        tx.replace("Text", data).unwrap();
        let after = list(&tx.commit_bytes().unwrap(), "a.arc");
        assert_eq!(after.files["Text"].data, data);
    }
    let mut tx = edit(&whole, "a.arc");
    tx.replace("Pic", *b"\x1a other").unwrap();
    let after = list(&tx.commit_bytes().unwrap(), "a.arc");
    assert_eq!(after.files["Pic"].data, b"\x1a other");
}

#[test]
fn a_long_name_stays_with_its_file() {
    // A comment on the archive stands between.
    let note = member(20, "", b"\x07\0\0note", None);
    let whole = arc(&[
        long_name("LongNameOfA"),
        note.clone(),
        stored("A", b"aaa"),
        stored("B", b"bbb"),
    ]);
    let names = |bytes: &[u8]| {
        let files = list(bytes, "a.arc").files;
        files.into_keys().collect::<Vec<_>>()
    };
    assert_eq!(names(&whole), ["B", "LongNameOfA"]);
    let mut tx = edit(&whole, "a.arc");
    tx.delete("LongNameOfA").unwrap();
    let bytes = tx.commit_bytes().unwrap();
    assert_eq!(bytes, arc(&[note, stored("B", b"bbb")]));

    // One that describes nothing does not get to describe a new file.
    let whole = arc(&[stored("A", b"aaa"), long_name("LongNameOfC")]);
    let mut tx = edit(&whole, "a.arc");
    tx.add("NEW", *b"new").unwrap();
    tx.add("DIR/NEW", *b"new").unwrap();
    let bytes = tx.commit_bytes().unwrap();
    assert_eq!(names(&bytes), ["A", "DIR/NEW", "NEW"]);
    let mut tx = edit(&bytes, "a.arc");
    for path in ["NEW", "DIR/NEW", "DIR"] {
        tx.delete(path).unwrap();
    }
    assert_eq!(tx.commit_bytes().unwrap(), whole);
}

#[test]
fn dates_can_be_set_beside_damaged_files_only() {
    let mut bad = stored("BAD.TXT", b"bad");
    bad[23] ^= 1;
    let mut tx = edit(&arc(&[stored("A.TXT", b"a"), bad]), "a.arc");
    tx.delete("A.TXT").unwrap();
    tx.add_with("N", *b"", &at(Timestamp::local(DAY))).unwrap();
    let after = list(&tx.commit_bytes().unwrap(), "a.arc");
    assert_eq!(
        after.files["N"].metadata.modified,
        Some(Timestamp::local(DAY))
    );
}

#[test]
fn a_size_that_is_too_large_does_not_block_edits() {
    let mut tx = edit(&arc(&[stored("A", b"a")]), "a.arc");
    tx.add("ZEROS", vec![0; 14 << 20]).unwrap();
    let mut bytes = tx.commit_bytes().unwrap();
    let header = position(&bytes, b"ZEROS\0") - 2;
    assert_eq!(bytes[header + 1], 8);
    // Readers unpack what is there, within their own limit.
    bytes[header + 25..header + 29].copy_from_slice(&(1u32 << 30).to_le_bytes());
    let mut tx = edit(&bytes, "a.arc");
    tx.add("N", *b"new").unwrap();
    let after = list(&tx.commit_bytes().unwrap(), "a.arc");
    assert_eq!(after.files["ZEROS"].data.len(), 14 << 20);
}

// ---- ZOO ----

// Follows the chain and checks what a strict reader would.
fn check_chain(bytes: &[u8]) -> Vec<(String, u8)> {
    let word = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
    let half = |at: usize| u16::from_le_bytes([bytes[at], bytes[at + 1]]);
    assert_eq!(word(24), word(28).wrapping_neg() as u32 as usize);
    let mut found = Vec::new();
    let mut at = word(24);
    loop {
        assert_eq!(bytes[at..at + 4], [0xDC, 0xA7, 0xC4, 0xFD]);
        if bytes[at + 4] == 2 {
            let len = 56 + usize::from(half(at + 51));
            let mut header = bytes[at..at + len].to_vec();
            header[54..56].fill(0);
            assert_eq!(crc16(&header), half(at + 54), "header CRC at {at}");
        }
        if word(at + 6) == 0 {
            return found;
        }
        assert_eq!(bytes[word(at + 10) - 5..word(at + 10)], *b"@)#(\0");
        assert!(word(at + 10) + word(at + 24) <= word(at + 6));
        let name = bytes[at + 38..at + 51].split(|&byte| byte == 0).next();
        let name = String::from_utf8(name.unwrap().to_vec()).unwrap();
        found.push((name, bytes[at + 30]));
        at = word(at + 6);
    }
}

fn crc16(data: &[u8]) -> u16 {
    data.iter().fold(0, |crc, &byte| {
        (0..8).fold(crc ^ u16::from(byte), |crc, _| {
            (crc >> 1) ^ if crc & 1 != 0 { 0xA001 } else { 0 }
        })
    })
}

#[test]
fn zoo_offsets_checksums_and_comments_are_right() {
    let original = fixture(("zoo", "type2.zoo"));
    let before = list(&original, "type2.zoo");
    let path = "sub/dir/a_long_name.text";
    let mut tx = edit(&original, "type2.zoo");
    tx.replace("STORED.TXT", words(2000, 1)).unwrap();
    tx.replace(path, words(9000, 1)).unwrap();
    tx.add("deep/er/Another long name", *b"new").unwrap();
    let bytes = tx.commit_bytes().unwrap();
    // The deleted entry and the older generation are still there.
    assert_eq!(
        check_chain(&bytes),
        [
            ("STORED.TXT".into(), 0),
            ("a_long_n.txt".into(), 0),
            ("GONE.BIN".into(), 1),
            ("gen.txt".into(), 0),
            ("gen.txt".into(), 0),
            ("Another_.lon".into(), 0),
        ]
    );
    let after = list(&bytes, "type2.zoo");
    let comment = |at: usize| {
        let word = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
        &bytes[word(at)..word(at) + usize::from(bytes[at + 4])]
    };
    assert_eq!(comment(35), b"archive comment\n");
    let entry = position(&bytes, b"a_long_n.txt") - 38;
    assert_eq!(comment(entry + 32), b"member comment\n");
    assert_eq!(after.files[path].metadata, before.files[path].metadata);
    assert_eq!(after.files["deep/er/Another long name"].data, b"new");
    for file in ZOO {
        for bytes in round_trip(&fixture(file), file.1) {
            check_chain(&bytes);
        }
    }
}

#[test]
fn an_older_generation_shows_once_the_current_one_is_deleted() {
    let original = fixture(("zoo", "type2.zoo"));
    let mut tx = edit(&original, "type2.zoo");
    tx.delete("gen.txt").unwrap();
    let bytes = tx.commit_bytes().unwrap();
    let after = list(&bytes, "type2.zoo");
    let older: Vec<_> = after
        .files
        .keys()
        .filter(|path| path.starts_with("gen.txt;"))
        .collect();
    assert_eq!(older.len(), 1);
    assert_eq!(after.files[older[0]].data, b"one");

    // A new current one gets the next number.
    let mut tx = edit(&bytes, "type2.zoo");
    tx.add("gen.txt", *b"three").unwrap();
    let bytes = tx.commit_bytes().unwrap();
    let after = list(&bytes, "type2.zoo");
    assert_eq!(after.files["gen.txt"].data, b"three");
    assert!(!after.files.keys().any(|path| path.contains(';')));
    let at = bytes.windows(8).rposition(|w| w == b"gen.txt\0").unwrap() - 38;
    assert_eq!(bytes[at + 63..at + 66], [0xC0, 2, 0]);
}

// One wrong field must not block edits of the other files.
#[test]
fn a_zoo_size_that_is_too_large_does_not_block_edits() {
    for damaged in [false, true] {
        let mut original = fixture(("zoo", "type1.zoo"));
        // The last byte of the unpacked size of `LZW.BIN`, and its data.
        original[137 + 23] = 0x7F;
        if damaged {
            original[194] ^= 0xFF;
        }
        let before = list(&original, "type1.zoo");
        assert_eq!(before.problems, usize::from(damaged));
        let mut tx = edit(&original, "type1.zoo");
        tx.replace("STORED.TXT", *b"new").unwrap();
        let mut after = list(&tx.commit_bytes().unwrap(), "type1.zoo");
        assert_eq!(after.files.remove("STORED.TXT").unwrap().data, b"new");
        assert_eq!(after.problems, before.problems);
        assert_eq!(after.files.get("LZW.BIN"), before.files.get("LZW.BIN"));
    }
}

// ---- Attributes ----

fn at(time: Timestamp) -> FileAttributes {
    FileAttributes::new().with_modified(time)
}

#[test]
fn times_are_stored_as_each_archive_does() {
    let local = Timestamp::local(DAY);
    let utc = Timestamp::utc(DAY);
    for (file, path, time) in [
        (("arc", "small.arc"), "M8.BIN", local),
        (("arc", "small.pak"), "DIR/DISTILL.TXT", local),
        (("arc", "small7.arc"), "DIR/INNER.TXT", local),
        (("arc", "small.spk"), "Dir/Text", utc),
        (("arc", "small.spk"), "Data", utc),
        (("zoo", "type1.zoo"), "LZW.BIN", local),
        (("zoo", "type2.zoo"), "STORED.TXT", utc),
        (("zoo", "type2.zoo"), "gen.txt", local),
    ] {
        let original = fixture(file);
        let before = list(&original, file.1);
        let mut tx = edit(&original, file.1);
        tx.set_attributes(path, &at(time)).unwrap();
        let bytes = tx.commit_bytes().unwrap();
        assert_eq!(bytes.len(), original.len());
        let after = list(&bytes, file.1);
        assert_eq!(after.files[path].metadata.modified, Some(time), "{file:?}");
        for (other, file) in &before.files {
            assert!(other == path || after.files[other] == *file);
        }
        // Back again.
        let mut tx = edit(&bytes, file.1);
        let old = before.files[path].metadata.modified.unwrap();
        tx.set_attributes(path, &at(old)).unwrap();
        assert_eq!(tx.commit_bytes().unwrap(), original, "{file:?} {path}");

        // The other clock, and a time out of range.
        let other = match time.local {
            true => utc,
            false => local,
        };
        let far = Timestamp {
            seconds: 1 << 40,
            ..time
        };
        for wrong in [other, far] {
            let mut tx = edit(&original, file.1);
            assert_eq!(
                kind(tx.set_attributes(path, &at(wrong))),
                EditErrorKind::UnsupportedMetadata,
                "{file:?} {path}"
            );
        }
        if file.0 == "arc" || path != "STORED.TXT" {
            let mut tx = edit(&original, file.1);
            let mode = FileAttributes::new().with_mode(0o644);
            let result = tx.set_attributes(path, &mode);
            // Every entry of `type2.zoo` has the field.
            assert_eq!(result.is_ok(), file.1 == "type2.zoo", "{file:?}");
        }
    }
    let stored = &list(&fixture(("zoo", "type2.zoo")), "type2.zoo").files["STORED.TXT"];
    assert_eq!(
        stored.metadata.modified,
        Some(Timestamp::utc(NOON + 20 * 900))
    );
}

#[test]
fn new_files_take_attributes() {
    let local = Timestamp::local(DAY);
    let utc = Timestamp::utc(DAY);
    for (file, time) in [
        (("arc", "small.arc"), local),
        (("arc", "small.spk"), utc),
        (("zoo", "type1.zoo"), local),
        (("zoo", "type2.zoo"), local),
        (("zoo", "type2.zoo"), utc),
    ] {
        let mut tx = edit(&fixture(file), file.1);
        tx.add_with("New", *b"new", &at(time)).unwrap();
        let bytes = tx.commit_bytes().unwrap();
        let after = list(&bytes, file.1);
        assert_eq!(after.files["New"].metadata.modified, Some(time), "{file:?}");
        if file.0 == "zoo" {
            check_chain(&bytes);
        }
    }
    let mut tx = edit(&fixture(("zoo", "type2.zoo")), "type2.zoo");
    let mode = FileAttributes::new().with_mode(0o750);
    tx.add_with("New", *b"new", &mode).unwrap();
    tx.set_attributes("sub/dir/a_long_name.text", &mode)
        .unwrap();
    let bytes = tx.commit_bytes().unwrap();
    check_chain(&bytes);
    let after = list(&bytes, "type2.zoo");
    for path in ["New", "sub/dir/a_long_name.text"] {
        let mode = after.files[path].metadata.mode.clone().unwrap();
        assert_eq!(mode, "-rwxr-x---");
    }
}

// ---- Limits and nesting ----

fn limited(change: impl Fn(&mut EditLimits)) -> EditLimits {
    let mut limits = EditLimits::default();
    change(&mut limits);
    limits
}

#[test]
fn limits_are_kept() {
    for (file, path) in [
        (("arc", "crunched.arc"), "M6.BIN"),
        (("arc", "distilled.pak"), "TEXT.TXT"),
        (("zoo", "large.zoo"), "BIG.BIN"),
    ] {
        let original = fixture(file);
        let open = |limits| Loader::from_bytes(original.clone(), file.1).edit_with_limits(limits);
        let input = original.len() as u64;
        for limits in [
            limited(|l| l.max_input_bytes = input - 1),
            limited(|l| l.max_members = 0),
            limited(|l| l.max_name_bytes = 3),
        ] {
            assert_eq!(kind(open(limits)), EditErrorKind::ResourceLimit);
        }
        let tx = open(limited(|l| l.max_retained_bytes = 1000)).unwrap();
        assert_eq!(kind(tx.read(path)), EditErrorKind::ResourceLimit);
        let mut tx = open(limited(|l| l.max_retained_bytes = 1000)).unwrap();
        assert_eq!(
            kind(tx.replace(path, vec![0; 2000])),
            EditErrorKind::ResourceLimit
        );
        let mut tx = open(limited(|l| l.max_output_bytes = input)).unwrap();
        tx.add("NEW.BIN", noise(5000)).unwrap();
        assert_eq!(kind(tx.commit_bytes()), EditErrorKind::ResourceLimit);
    }
}

#[test]
fn archives_inside_each_other_are_edited() {
    let inner = fixture(("zoo", "type2.zoo"));
    let mut tx = edit(&fixture(("arc", "small.arc")), "small.arc");
    tx.add("INNER.ZOO", inner).unwrap();
    let outer = tx.commit_bytes().unwrap();
    let mut tx = edit(&outer, "small.arc");
    tx.container("INNER.ZOO")
        .unwrap()
        .replace("gen.txt", words(4000, 1))
        .unwrap();
    let bytes = tx.commit_bytes().unwrap();
    let after = list(&bytes, "small.arc");
    let inner = list(&after.files["INNER.ZOO"].data, "inner.zoo");
    assert_eq!(inner.files["gen.txt"].data, words(4000, 1));
    assert_eq!(
        after.files["M4.BIN"],
        list(&outer, "small.arc").files["M4.BIN"]
    );
}

#[test]
fn damage_never_panics() {
    for file in [
        ("arc", "small.arc"),
        ("arc", "small.pak"),
        ("arc", "small7.arc"),
        ("arc", "small.spk"),
        ("zoo", "type1.zoo"),
        ("zoo", "type2.zoo"),
    ] {
        let original = fixture(file);
        for at in 0..original.len() {
            for value in [0, 0xFF, original[at] ^ 1] {
                let mut bytes = original.clone();
                bytes[at] = value;
                let Ok(mut tx) = Loader::from_bytes(bytes, file.1).edit() else {
                    continue;
                };
                for path in ["M3.BIN", "Data", "SPACES.TXT", "DIR/INNER.TXT", "LZW.BIN"] {
                    let _ = tx.replace(path, *b"other");
                }
                let _ = tx.delete("gen.txt");
                let _ = tx.add("New", *b"new");
                let _ = tx.commit_bytes();
            }
        }
    }
}
