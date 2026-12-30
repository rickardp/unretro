//! Wise installers: the synthetic fixtures in `testdata/wise/`.
//!
//! Expected contents were not taken from this crate; see the README there.
#![cfg(all(feature = "std", feature = "dos"))]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use unretro::{ContainerFormat, EntryType, Loader, Timestamp, VisitAction, VisitReport};

fn fnv1a(data: &[u8]) -> u64 {
    data.iter().fold(0xcbf2_9ce4_8422_2325, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

#[derive(Debug, PartialEq, Eq)]
struct Row {
    path: String,
    size: usize,
    hash: u64,
    method: String,
    modified: Option<Timestamp>,
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/wise")
}

fn listing(loader: Loader, prefix: &str) -> (Vec<Row>, VisitReport) {
    let prefix = prefix.replace('\\', "/");
    let mut rows = Vec::new();
    let report = loader
        .visit_with_report(EntryType::All, |entry| {
            let path = entry.path.replace('\\', "/");
            let path = path
                .strip_prefix(&prefix)
                .and_then(|path| path.strip_prefix('/'))
                .unwrap_or_else(|| panic!("{path} is not below {prefix}"));
            let metadata = entry.metadata.cloned().unwrap_or_default();
            rows.push(Row {
                path: path.to_string(),
                size: entry.data.len(),
                hash: fnv1a(entry.data),
                method: metadata.compression_method.unwrap_or_default(),
                modified: metadata.modified,
            });
            Ok(VisitAction::Continue)
        })
        .unwrap();
    (rows, report)
}

fn open(name: &str) -> (Vec<Row>, VisitReport) {
    let file = root().join(name);
    listing(
        Loader::from_path(&file).with_max_depth(1),
        &file.display().to_string(),
    )
}

fn manifest() -> BTreeMap<String, Vec<Row>> {
    let text = std::fs::read_to_string(root().join("manifest.tsv")).unwrap();
    let mut installers = BTreeMap::<String, Vec<Row>>::new();
    for line in text.lines().skip(1) {
        let fields: Vec<&str> = line.split('\t').collect();
        let [installer, path, size, hash, method, modified] = fields[..] else {
            panic!("bad manifest line {line:?}");
        };
        installers.entry(installer.into()).or_default().push(Row {
            path: path.into(),
            size: size.parse().unwrap(),
            hash: u64::from_str_radix(hash, 16).unwrap(),
            method: method.into(),
            modified: modified.parse().ok().map(Timestamp::local),
        });
    }
    installers
}

fn message(report: &VisitReport) -> &str {
    assert_eq!(report.diagnostics.len(), 1, "{:?}", report.diagnostics);
    &report.diagnostics[0].message
}

#[test]
fn fixtures_match_the_manifest() {
    let expected = manifest();
    let mut installers: Vec<_> = std::fs::read_dir(root())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.ends_with(".exe"))
        .collect();
    installers.sort();
    assert_eq!(installers, expected.keys().cloned().collect::<Vec<_>>());

    for (installer, want) in &expected {
        let (found, report) = open(installer);
        assert_eq!(report.root_format, Some(ContainerFormat::Wise));
        assert_eq!(&found, want, "{installer}");
        let is_sound = !matches!(
            installer.as_str(),
            "damaged.exe" | "unknown-op.exe" | "web.exe"
        );
        assert_eq!(
            report.diagnostics.is_empty(),
            is_sound,
            "{installer}: {:?}",
            report.diagnostics
        );
    }
}

#[test]
fn what_is_left_out_is_reported() {
    let (_, report) = open("damaged.exe");
    let text = message(&report);
    assert!(
        text.contains("'%MAINDIR%/bad.txt' fails its CRC-32"),
        "{text}"
    );
    let (_, report) = open("web.exe");
    let text = message(&report);
    assert!(text.contains("remote0.dat") && text.contains("downloads it (and 2 more)"));
    let (_, report) = open("unknown-op.exe");
    let text = message(&report);
    assert!(text.contains("the script cannot be read"), "{text}");
}

#[test]
fn a_set_is_listed_once_in_a_directory() {
    let directory = tempfile::tempdir().unwrap();
    // Named so that a later part comes first.
    for (from, to) in [
        ("set.exe", "SETUP.EXE"),
        ("set.w02", "SETUP.W02"),
        ("set.w03", "SETUP.W03"),
    ] {
        std::fs::copy(root().join(from), directory.path().join(to)).unwrap();
    }
    let prefix = directory.path().display().to_string();
    let (found, report) = listing(
        Loader::from_path(directory.path()).with_max_depth(2),
        &prefix,
    );
    assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
    let paths: Vec<_> = found.iter().map(|row| row.path.as_str()).collect();
    assert_eq!(
        paths,
        [
            "SETUP.EXE",
            "SETUP.EXE/%MAINDIR%/one.txt",
            "SETUP.EXE/%MAINDIR%/two.bin",
            "SETUP.EXE/%MAINDIR%/three.txt"
        ]
    );
}

#[test]
fn a_missing_part_leaves_out_what_it_holds() {
    let directory = tempfile::tempdir().unwrap();
    let setup = directory.path().join("set.exe");
    std::fs::copy(root().join("set.exe"), &setup).unwrap();
    std::fs::copy(root().join("set.w03"), directory.path().join("set.w03")).unwrap();
    let prefix = setup.display().to_string();
    let (found, report) = listing(Loader::from_path(&setup).with_max_depth(1), &prefix);
    assert!(found.is_empty());
    let text = message(&report);
    assert!(
        text.contains("part 2") && text.contains("(and 2 more)"),
        "{text}"
    );

    std::fs::copy(root().join("set.w02"), directory.path().join("set.w02")).unwrap();
    std::fs::remove_file(directory.path().join("set.w03")).unwrap();
    let (found, report) = listing(Loader::from_path(&setup).with_max_depth(1), &prefix);
    assert_eq!(found, manifest()["set.exe"][..1]);
    assert!(message(&report).contains("part 3"));
}
