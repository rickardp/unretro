//! Microsoft cabinets: synthetic ones from `testdata/cab/` (see its README)
//! and the `cab` corpus of the unretro-samples repository.
//!
//! Expected contents come from the generator of the synthetic files and from
//! `cabextract` and `7zz`, not from this crate.
#![cfg(feature = "dos")]

mod common;

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use unretro::{
    ContainerFormat, EntryType, Loader, Timestamp, TraversalDiagnosticCode, VisitAction,
    VisitReport, detect_format,
};

fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(u32::MAX, |crc, &byte| {
        (0..8).fold(crc ^ u32::from(byte), |crc, _| {
            (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg())
        })
    })
}

struct Leaf {
    path: String,
    size: usize,
    crc: u32,
    method: Option<String>,
    modified: Option<Timestamp>,
}

fn visit(loader: Loader) -> (Vec<Leaf>, VisitReport) {
    let mut entries = Vec::new();
    let report = loader
        .visit_with_report(EntryType::All, |entry| {
            entries.push(Leaf {
                path: entry.path.to_string(),
                size: entry.data.len(),
                crc: crc32(entry.data),
                method: entry.metadata.and_then(|m| m.compression_method.clone()),
                modified: entry.metadata.and_then(|m| m.modified),
            });
            Ok(VisitAction::Continue)
        })
        .unwrap();
    (entries, report)
}

// Members of the cabinet at `path`, but not what is inside them.
fn listing(path: &Path) -> (Vec<Leaf>, VisitReport) {
    let (mut entries, report) = visit(Loader::from_path(path).with_max_depth(1));
    let prefix = format!("{}/", path.display());
    for entry in &mut entries {
        if let Some(relative) = entry.path.strip_prefix(&prefix) {
            entry.path = relative.to_string();
        }
    }
    (entries, report)
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("testdata/cab")
        .join(name)
}

// Member, size, CRC-32 and any further columns of a manifest, by cabinet.
type Manifest = BTreeMap<String, Vec<(String, usize, u32, Option<String>)>>;

fn manifest(directory: &Path) -> Manifest {
    let mut rows = Manifest::new();
    let text = std::fs::read_to_string(directory.join("MANIFEST.tsv")).unwrap();
    for line in text.lines().skip(1) {
        let fields: Vec<_> = line.split('\t').collect();
        let [cabinet, member, size, crc, ref method @ ..] = fields[..] else {
            panic!("manifest line {line:?}");
        };
        rows.entry(cabinet.to_string()).or_default().push((
            member.to_string(),
            size.parse().unwrap(),
            u32::from_str_radix(crc, 16).unwrap(),
            method.first().map(ToString::to_string),
        ));
    }
    assert!(!rows.is_empty());
    rows
}

// =============================================================================
// Synthetic cabinets
// =============================================================================

#[test]
fn synthetic_cabinets_match_their_manifest() {
    let directory = fixture("");
    for (cabinet, expected) in manifest(&directory) {
        let path = directory.join(&cabinet);
        let data = std::fs::read(&path).unwrap();
        for name in [cabinet.as_str(), "no-extension"] {
            assert_eq!(detect_format(name, Some(&data)), Some(ContainerFormat::Cab));
        }
        let (found, report) = listing(&path);
        assert!(
            report.diagnostics.is_empty(),
            "{cabinet}: {:?}",
            report.diagnostics
        );
        let found: Vec<_> = found
            .into_iter()
            .map(|leaf| {
                // 2004-02-29 12:34:56, without a time zone.
                assert_eq!(leaf.modified, Some(Timestamp::local(1_078_058_096)));
                (leaf.path, leaf.size, leaf.crc, leaf.method)
            })
            .collect();
        assert_eq!(found, expected, "{cabinet}");
    }
}

#[test]
fn a_set_in_a_directory_is_listed_once() {
    let directory = fixture("");
    let expected = manifest(&directory);
    let (found, report) = visit(Loader::from_path(&directory));
    assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
    let members = found.iter().filter(|leaf| leaf.method.is_some()).count();
    assert_eq!(members, expected.values().map(Vec::len).sum::<usize>());
    // The directory part has the separators of the platform.
    let listed = |name: &str| {
        found
            .iter()
            .any(|leaf| Path::new(&leaf.path).file_name() == Some(name.as_ref()))
    };
    assert!(listed("set-1.cab"));
    assert!(!listed("set-2.cab"));
}

// The header of set-1.cab names set-2.cab in lower case.
#[test]
fn a_set_in_a_directory_is_joined_whatever_the_case_of_its_names() {
    let scratch = tempfile::tempdir().unwrap();
    for (from, to) in [("set-1.cab", "SET-1.CAB"), ("set-2.cab", "Set-2.Cab")] {
        std::fs::copy(fixture(from), scratch.path().join(to)).unwrap();
    }
    let expected = manifest(&fixture(""))["set-1.cab"].len();
    for path in [scratch.path().join("SET-1.CAB"), scratch.path().into()] {
        let (found, report) = visit(Loader::from_path(&path));
        assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
        let members = found.iter().filter(|leaf| leaf.method.is_some()).count();
        assert_eq!(members, expected);
    }
}

// A cabinet with one folder of uncompressed files.
fn cabinet_of(files: &[(String, Vec<u8>)]) -> Vec<u8> {
    let contents: Vec<u8> = files.iter().flat_map(|(_, data)| data.clone()).collect();
    let mut table = Vec::new();
    let mut offset = 0;
    for (name, data) in files {
        for field in [data.len() as u32, offset] {
            table.extend_from_slice(&field.to_le_bytes());
        }
        // Folder 0, 2004-02-29 12:34:56, no attributes.
        for field in [0u16, 0x305D, 0x645C, 0] {
            table.extend_from_slice(&field.to_le_bytes());
        }
        table.extend_from_slice(name.replace('/', "\\").as_bytes());
        table.push(0);
        offset += data.len() as u32;
    }
    let mut blocks = Vec::new();
    for block in contents.chunks(32768) {
        // No checksum.
        blocks.extend_from_slice(&0u32.to_le_bytes());
        blocks.extend_from_slice(&(block.len() as u16).to_le_bytes());
        blocks.extend_from_slice(&(block.len() as u16).to_le_bytes());
        blocks.extend_from_slice(block);
    }

    let blocks_at = 36 + 8 + table.len();
    let mut out = b"MSCF".to_vec();
    for field in [0, blocks_at + blocks.len(), 0, 36 + 8, 0] {
        out.extend_from_slice(&(field as u32).to_le_bytes());
    }
    out.extend_from_slice(&[3, 1]);
    for field in [1, files.len() as u16, 0, 0, 0] {
        out.extend_from_slice(&field.to_le_bytes());
    }
    out.extend_from_slice(&(blocks_at as u32).to_le_bytes());
    out.extend_from_slice(&(contents.len().div_ceil(32768) as u16).to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&table);
    out.extend_from_slice(&blocks);
    out
}

// Lists `files` from inside a cabinet: what `through` holds must be
// `expected`, and no other file may be listed.
#[track_caller]
fn assert_nested_set(
    files: &[(String, Vec<u8>)],
    through: &str,
    expected: &[(String, usize, u32)],
) {
    let (found, report) = visit(Loader::from_bytes(cabinet_of(files), "outer.cab"));
    assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
    let set = format!("outer.cab/{through}");
    let mut members = Vec::new();
    for leaf in &found {
        if let Some(member) = leaf.path.strip_prefix(&format!("{set}/")) {
            members.push((member.to_string(), leaf.size, leaf.crc));
        } else {
            assert_eq!(leaf.path, set);
        }
    }
    let mut expected = expected.to_vec();
    expected.sort();
    members.sort();
    assert_eq!(members, expected);
}

#[test]
fn a_cabinet_set_inside_a_cabinet_is_listed_once() {
    let expected: Vec<_> = manifest(&fixture(""))["set-1.cab"]
        .iter()
        .map(|(member, size, crc, _)| (member.clone(), *size, *crc))
        .collect();
    let mut files = ["set-1.cab", "set-2.cab"].map(|name| {
        let data = std::fs::read(fixture(name)).unwrap();
        (format!("Disk/{name}"), data)
    });
    assert_nested_set(&files, "Disk/set-1.cab", &expected);
    files.reverse();
    assert_nested_set(&files, "Disk/set-1.cab", &expected);
}

#[test]
fn an_installshield_set_inside_a_cabinet_is_listed_once() {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/installshield-cabinet");
    let expected: Vec<_> = manifest(&directory)["v6"]
        .iter()
        .map(|(member, size, crc, _)| (member.clone(), *size, *crc))
        .collect();
    let mut files: Vec<_> = std::fs::read_dir(directory.join("v6"))
        .unwrap()
        .map(|file| {
            let file = file.unwrap();
            let name = file.file_name().into_string().unwrap();
            (name, std::fs::read(file.path()).unwrap())
        })
        .collect();
    files.sort();
    assert_nested_set(&files, "data1.hdr", &expected);
    files.reverse();
    assert_nested_set(&files, "data1.hdr", &expected);
}

// The two volumes of vector V1 in docs/rar/rar4-container.md, section 18.1.
const RAR4_V1_PART1: &[u8] = &[
    0x52, 0x61, 0x72, 0x21, 0x1a, 0x07, 0x00, 0x5a, 0x6e, 0x73, 0x11, 0x01, 0x0d, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x4c, 0x51, 0x74, 0x00, 0x80, 0x25, 0x00, 0x12, 0x00, 0x00, 0x00, 0x12,
    0x00, 0x00, 0x00, 0x00, 0x3b, 0x7c, 0x8a, 0xdf, 0xa3, 0x20, 0x43, 0x2a, 0x14, 0x30, 0x05, 0x00,
    0x20, 0x00, 0x00, 0x00, 0x41, 0x2e, 0x54, 0x58, 0x54, 0x68, 0x65, 0x6c, 0x6c, 0x6f, 0x20, 0x68,
    0x65, 0x6c, 0x6c, 0x6f, 0x20, 0x68, 0x65, 0x6c, 0x6c, 0x6f, 0x0a, 0xd4, 0x02, 0x74, 0x02, 0x80,
    0x27, 0x00, 0x19, 0x00, 0x00, 0x00, 0x28, 0x00, 0x00, 0x00, 0x00, 0x37, 0xd4, 0xa7, 0xa5, 0xa3,
    0x20, 0x43, 0x2a, 0x14, 0x30, 0x07, 0x00, 0x20, 0x00, 0x00, 0x00, 0x42, 0x49, 0x47, 0x2e, 0x42,
    0x49, 0x4e, 0x03, 0x0a, 0x11, 0x18, 0x1f, 0x26, 0x2d, 0x34, 0x3b, 0x42, 0x49, 0x50, 0x57, 0x5e,
    0x65, 0x6c, 0x73, 0x7a, 0x81, 0x88, 0x8f, 0x96, 0x9d, 0xa4, 0xab, 0x1b, 0x04, 0x7b, 0x0b, 0x40,
    0x0d, 0x00, 0xdd, 0xff, 0x03, 0xc6, 0x00, 0x00,
];

const RAR4_V1_PART2: &[u8] = &[
    0x52, 0x61, 0x72, 0x21, 0x1a, 0x07, 0x00, 0x19, 0x7a, 0x73, 0x11, 0x00, 0x0d, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x48, 0x66, 0x74, 0x01, 0x80, 0x27, 0x00, 0x0f, 0x00, 0x00, 0x00, 0x28,
    0x00, 0x00, 0x00, 0x00, 0xea, 0xb7, 0x30, 0xe7, 0xa3, 0x20, 0x43, 0x2a, 0x14, 0x30, 0x07, 0x00,
    0x20, 0x00, 0x00, 0x00, 0x42, 0x49, 0x47, 0x2e, 0x42, 0x49, 0x4e, 0xb2, 0xb9, 0xc0, 0xc7, 0xce,
    0xd5, 0xdc, 0xe3, 0xea, 0xf1, 0xf8, 0xff, 0x06, 0x0d, 0x14, 0xe6, 0x36, 0x74, 0x00, 0x80, 0x25,
    0x00, 0x0c, 0x00, 0x00, 0x00, 0x0c, 0x00, 0x00, 0x00, 0x00, 0x82, 0xff, 0x72, 0xe4, 0xa3, 0x20,
    0x43, 0x2a, 0x14, 0x30, 0x05, 0x00, 0x20, 0x00, 0x00, 0x00, 0x42, 0x2e, 0x54, 0x58, 0x54, 0x73,
    0x65, 0x63, 0x6f, 0x6e, 0x64, 0x20, 0x66, 0x69, 0x6c, 0x65, 0x0a, 0xfd, 0x3b, 0x7b, 0x0a, 0x40,
    0x0d, 0x00, 0xbe, 0xa8, 0x24, 0x3d, 0x01, 0x00,
];

// Checked with `unrar` and `7zz` on the volumes that `cabextract` and `7zz`
// take out of such a cabinet.
#[test]
fn a_rar_set_inside_a_cabinet_is_listed_once() {
    let expected = [
        ("A.TXT".to_string(), 18, 0xDF8A_7C3B),
        ("BIG.BIN".to_string(), 40, 0xE730_B7EA),
        ("B.TXT".to_string(), 12, 0xE472_FF82),
    ];
    let mut files = [
        ("Disk/v1.part1.rar".to_string(), RAR4_V1_PART1.to_vec()),
        ("Disk/v1.part2.rar".to_string(), RAR4_V1_PART2.to_vec()),
    ];
    assert_nested_set(&files, "Disk/v1.part1.rar", &expected);
    files.reverse();
    assert_nested_set(&files, "Disk/v1.part1.rar", &expected);
}

// Sizes and CRC-32 from what `7zz` extracts from each volume.
#[test]
fn an_arj_set_inside_a_cabinet_is_listed_once() {
    let expected = [
        ("plain.txt".to_string(), 13, 0xF016_0B7D),
        ("split.bin".to_string(), 30000, 0x40FB_12DC),
        ("text.txt".to_string(), 3903, 0xE71F_C594),
    ];
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/arj");
    let mut files = ["split.arj", "split.a01", "split.a02", "split.a03"].map(|name| {
        let data = std::fs::read(directory.join(name)).unwrap();
        (format!("Disk/{name}"), data)
    });
    assert_nested_set(&files, "Disk/split.arj", &expected);
    files.reverse();
    assert_nested_set(&files, "Disk/split.arj", &expected);
}

#[test]
fn half_a_set_gives_what_it_holds() {
    for (name, expected, missing) in [
        ("set-1.cab", &["alone.txt"][..], "set-2.cab"),
        ("set-2.cab", &["last.txt"][..], "SET-1.CAB"),
    ] {
        let data = std::fs::read(fixture(name)).unwrap();
        let (found, report) = visit(Loader::from_bytes(data, name));
        let found: Vec<_> = found.iter().map(|leaf| leaf.path.as_str()).collect();
        let expected: Vec<_> = expected
            .iter()
            .map(|path| format!("{name}/{path}"))
            .collect();
        assert_eq!(found, expected);
        let [skipped] = &report.diagnostics[..] else {
            panic!("{:?}", report.diagnostics);
        };
        assert_eq!(
            skipped.code,
            TraversalDiagnosticCode::ContainerEntriesSkipped
        );
        assert!(skipped.message.contains(missing), "{}", skipped.message);
    }
}

#[test]
fn damaged_cabinets_never_panic() {
    let read = |data: &[u8]| visit(Loader::from_bytes(data.to_vec(), "x.cab").with_max_depth(1));
    for name in [
        "methods.cab",
        "set-2.cab",
        "program.exe",
        "lzx-pad.cab",
        "reserve.cab",
    ] {
        let data = std::fs::read(fixture(name)).unwrap();
        let (whole, _) = read(&data);
        let step = data.len() / 97;
        for at in (0..data.len()).step_by(step) {
            let (found, _) = read(&data[..at]);
            for leaf in &found {
                assert!(
                    whole
                        .iter()
                        .any(|other| (&other.path, other.crc) == (&leaf.path, leaf.crc)),
                    "{name} cut at {at}: {}",
                    leaf.path
                );
            }
            let mut changed = data.clone();
            changed[at] ^= 1 << (at % 8);
            read(&changed);
        }
    }
}

// =============================================================================
// Corpus
// =============================================================================

#[test]
fn corpus_matches_its_manifest() {
    let Some(corpus) = common::corpus("cab") else {
        return;
    };
    let mut problems = String::new();
    for (cabinet, members) in manifest(&corpus) {
        let path = corpus.join(&cabinet);
        let (found, report) = listing(&path);
        for (member, size, crc, _) in &members {
            if !found
                .iter()
                .any(|leaf| leaf.path == *member && leaf.size == *size && leaf.crc == *crc)
            {
                let near: Vec<_> = found
                    .iter()
                    .filter(|leaf| leaf.path == *member)
                    .map(|leaf| (leaf.size, leaf.crc))
                    .collect();
                writeln!(problems, "{cabinet}: {member} not found, have {near:x?}").unwrap();
            }
        }
        // Several cabinets of one file can have members of the same name.
        for leaf in &found {
            if !members.iter().any(|(member, ..)| leaf.path == *member) {
                writeln!(problems, "{cabinet}: {} is not in the manifest", leaf.path).unwrap();
            }
        }
        let skipped: Vec<_> = report.diagnostics.iter().map(|d| &d.message).collect();
        if skipped.is_empty() == (cabinet == "sets/last/IENT_5.CAB") {
            writeln!(problems, "{cabinet}: diagnostics {skipped:?}").unwrap();
        }
    }
    assert!(problems.is_empty(), "{problems}");
}

#[test]
fn corpus_sets_are_listed_once() {
    let Some(corpus) = common::corpus("cab") else {
        return;
    };
    for (set, members) in [
        ("basic", 3),
        ("split", 6),
        ("resplit-lzx", 7),
        ("resplit-qtm", 4),
        ("win95", 3),
    ] {
        let directory = corpus.join("sets").join(set);
        let (found, report) = visit(Loader::from_path(&directory).with_max_depth(2));
        assert!(
            report.diagnostics.is_empty(),
            "{set}: {:?}",
            report.diagnostics
        );
        let inside = found.iter().filter(|leaf| leaf.method.is_some()).count();
        assert_eq!(inside, members, "{set}");
    }
}

#[test]
fn malformed_corpus_files_fail_or_are_reported() {
    let Some(corpus) = common::corpus("cab") else {
        return;
    };
    for file in std::fs::read_dir(corpus.join("bad")).unwrap() {
        let path = file.unwrap().path();
        let (_, report) = listing(&path);
        assert!(!report.diagnostics.is_empty(), "{}", path.display());
    }
}
