//! Apple Installer tomes read through the public API: the synthetic fixtures
//! in `testdata/tome/`. Expected sizes and hashes are those of the data they
//! were made from, not of anything this crate decoded.
#![cfg(all(feature = "std", feature = "macintosh"))]

use std::path::{Path, PathBuf};

use unretro::{
    ContainerFormat, EntryType, Loader, Metadata, Timestamp, TraversalDiagnosticCode, VisitAction,
    VisitReport,
};

fn fnv1a64(data: &[u8]) -> u64 {
    data.iter().fold(0xcbf2_9ce4_8422_2325, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/tome")
}

type Row = (String, usize, u64);

fn manifest(archive: &str) -> Vec<Row> {
    let text = std::fs::read_to_string(fixtures().join("manifest.tsv")).unwrap();
    text.lines()
        .skip(1)
        .filter_map(|line| {
            let fields: Vec<&str> = line.split('\t').collect();
            let [name, path, size, hash] = fields[..] else {
                panic!("bad manifest line {line:?}");
            };
            let hash = u64::from_str_radix(hash, 16).unwrap();
            (name == archive).then(|| (path.to_string(), size.parse().unwrap(), hash))
        })
        .collect()
}

fn visit(loader: Loader, prefix: &str) -> (Vec<(Row, Metadata)>, VisitReport) {
    let prefix = prefix.replace('\\', "/");
    let mut found = Vec::new();
    let report = loader
        .visit_with_report(EntryType::All, |entry| {
            let path = entry.path.replace('\\', "/");
            let path = path.strip_prefix(&prefix).unwrap();
            found.push((
                (
                    path.trim_start_matches('/').to_string(),
                    entry.data.len(),
                    fnv1a64(entry.data),
                ),
                entry.metadata.cloned().unwrap_or_default(),
            ));
            Ok(VisitAction::Continue)
        })
        .unwrap();
    (found, report)
}

fn read(archive: &str, depth: u32) -> (Vec<(Row, Metadata)>, VisitReport) {
    let path = fixtures().join(archive);
    let prefix = path.display().to_string();
    visit(Loader::from_path(&path).with_max_depth(depth), &prefix)
}

fn rows(found: &[(Row, Metadata)]) -> Vec<Row> {
    found.iter().map(|(row, _)| row.clone()).collect()
}

#[test]
fn file_archives_match_the_manifest() {
    for archive in ["files.tome", "flags5.tome"] {
        let (found, report) = read(archive, 1);
        assert_eq!(report.root_format, Some(ContainerFormat::AppleTome));
        assert!(report.diagnostics.is_empty(), "{archive}: {report:?}");
        assert_eq!(rows(&found), manifest(archive), "{archive}");
    }
}

#[test]
fn metadata_is_reported() {
    let (found, _) = read("files.tome", 1);
    let metadata = |name: &str| {
        let member = found.iter().find(|((path, ..), _)| path == name);
        &member.unwrap().1
    };
    let modified = Timestamp::civil_seconds(1999, 3, 14, 12, 34, 56).map(Timestamp::local);
    let created = Timestamp::civil_seconds(1996, 2, 3, 4, 5, 6).map(Timestamp::local);
    let first = metadata("Read Me");
    assert_eq!(first.type_code, Some(*b"TEXT"));
    assert_eq!(first.creator_code, Some(*b"ttxt"));
    assert_eq!(first.finder_flags, Some(0x0100));
    assert_eq!((first.modified, first.created), (modified, created));
    assert!(modified.is_some());
    assert_eq!(first.compression_method.as_deref(), Some("instacompone"));
    // The packer writes 0 for an unknown time.
    assert_eq!(metadata("A_B_ Mañana_").modified, None);
    assert_eq!(metadata("Empty").created, None);
    for (name, method) in [("A_B_ Mañana_", "stored"), ("Mixed", "instacompone")] {
        assert_eq!(metadata(name).compression_method.as_deref(), Some(method));
    }
}

#[test]
fn resource_archives_are_read_inside_a_resource_fork() {
    let (found, report) = read("resources.rsrc", 3);
    assert!(report.diagnostics.is_empty(), "{report:?}");
    let is_outer = |path: &str| {
        path.ends_with("rsrc") || path.contains("part/#20") && path.matches('/').count() == 3
    };
    let inner: Vec<Row> = rows(&found)
        .into_iter()
        .filter(|(path, ..)| !is_outer(path))
        .collect();
    assert_eq!(inner, manifest("resources.rsrc"));
}

#[test]
fn numeric_identifiers_apply_to_resource_archives() {
    let path = fixtures().join("resources.rsrc");
    let loader = Loader::from_path(&path)
        .with_max_depth(3)
        .with_numeric_identifiers(true);
    let (found, _) = visit(loader, &path.display().to_string());
    let named = "..namedfork/rsrc/part/#202/sfnt/#5466";
    assert!(found.iter().any(|((path, ..), _)| path == named));
}

#[test]
fn split_pieces_are_listed_and_reported() {
    for archive in ["split-1.tome", "split-2.tome"] {
        let (found, report) = read(archive, 1);
        assert_eq!(rows(&found), manifest(archive), "{archive}");
        let [diagnostic] = &report.diagnostics[..] else {
            panic!("{report:?}");
        };
        assert_eq!(
            diagnostic.code,
            TraversalDiagnosticCode::ContainerEntriesSkipped
        );
        assert!(diagnostic.message.contains("split"), "{diagnostic:?}");
    }
}

#[test]
fn damage_leaves_out_only_what_it_hits() {
    let whole = std::fs::read(fixtures().join("files.tome")).unwrap();
    let expected = manifest("files.tome");
    let load = |data: Vec<u8>| visit(Loader::from_bytes(data, "damaged"), "damaged");

    // The last stored fork is that of `Mixed`.
    let (found, report) = load(whole[..whole.len() - 1].to_vec());
    let found = rows(&found);
    assert!(
        expected
            .iter()
            .filter(|row| row.0 != "Mixed")
            .all(|row| found.contains(row))
    );
    assert!(found.iter().all(|row| row.0 != "Mixed"));
    assert_eq!(report.diagnostics.len(), 1, "{report:?}");
    assert!(report.diagnostics[0].message.contains("'Mixed'"));

    // A raw byte near the end, which only the checksum can tell.
    let mut flipped = whole.clone();
    let at = whole.len() - 5000;
    flipped[at] ^= 0x10;
    let (found, report) = load(flipped);
    assert!(rows(&found).iter().all(|row| row.0 != "Mixed"));
    let message = &report.diagnostics[0].message;
    assert!(message.contains("'Mixed'"), "{message}");
}
