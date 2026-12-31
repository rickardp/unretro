//! `DiskDoubler` files through the public API, compared with fork lengths and
//! FNV-1a 64 hashes of what the independent `unar` tool extracts.
#![cfg(feature = "macintosh")]

use std::path::{Path, PathBuf};

use unretro::{ContainerFormat, EntryType, Loader, VisitAction, VisitReport, detect_format};

fn fnv1a64(data: &[u8]) -> u64 {
    data.iter().fold(0xcbf2_9ce4_8422_2325, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/diskdoubler")
}

// (path behind `root`, size, hash) of every file and resource fork.
fn list(loader: Loader, root: &str) -> (Vec<(String, usize, u64)>, VisitReport) {
    let mut found = Vec::new();
    let report = loader
        .visit_with_report(EntryType::All, |entry| {
            let path = entry.path.strip_prefix(root).unwrap();
            found.push((path.to_string(), entry.data.len(), fnv1a64(entry.data)));
            Ok(VisitAction::Continue)
        })
        .unwrap();
    assert!(
        report.diagnostics.is_empty(),
        "{root}: {:?}",
        report.diagnostics
    );
    (found, report)
}

#[test]
fn fixtures_match_the_reference_extraction() {
    let manifest = std::fs::read_to_string(fixtures().join("manifest.tsv")).unwrap();
    let mut rows: Vec<Vec<&str>> = manifest
        .lines()
        .skip(1)
        .map(|row| row.split('\t').collect())
        .collect();
    assert_eq!(rows.len(), 50);
    while let Some(fixture) = rows.first().map(|row| row[0]) {
        let path = fixtures().join(fixture);
        let root = path.to_str().unwrap();
        let (found, _) = list(Loader::from_path(&path), root);
        rows.retain(|row| {
            if row[0] != fixture {
                return true;
            }
            let end = format!("/{}", row[1]);
            let hash = u64::from_str_radix(row[3], 16).unwrap();
            let hits = found
                .iter()
                .filter(|(path, size, found)| {
                    path.ends_with(&end) && size.to_string() == row[2] && *found == hash
                })
                .count();
            assert_eq!(hits, 1, "{fixture} {}: {found:?}", row[1]);
            false
        });
    }
}

#[test]
fn a_split_archive_is_listed_once() {
    let (found, _) = list(
        Loader::from_path(fixtures().join("split.dd.2.hqx")),
        fixtures().join("split.dd.2.hqx").to_str().unwrap(),
    );
    let files = found
        .iter()
        .filter(|(path, ..)| path.ends_with("/testfile.txt"));
    assert_eq!(files.count(), 1);
}

// A compressed file keeps the name of its content, here that of an archive
// whose directory is found from its end.
#[test]
fn the_name_of_the_content_does_not_mislead() {
    let mut file = std::fs::read(fixtures().join("dda.dd")).unwrap();
    file.extend_from_slice(b"PK\x05\x06");
    file.extend_from_slice(&[0; 18]);
    for name in ["x.zip", "x.sit", "x.exe", "x"] {
        assert_eq!(
            detect_format(name, Some(&file)),
            Some(ContainerFormat::DiskDoubler),
            "{name}"
        );
    }
    let (found, _) = list(Loader::from_bytes(file, "x.txt"), "x.txt");
    assert_eq!(found[0].0, "/x.txt");
    assert_eq!(found[0].1, 12);
}
