//! `COMPRESS.EXE` fixtures from `testdata/mscompress/` (see its README for how
//! they were made).
//!
//! Every row of `manifest.tsv` is checked through the public loader. The
//! expected sizes and FNV-1a hashes come from another decoder.
#![cfg(feature = "dos")]

use std::collections::BTreeSet;

use unretro::{ContainerFormat, EntryType, Loader, VisitAction, detect_format};

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/testdata/mscompress");

fn fnv1a(data: &[u8]) -> u64 {
    data.iter().fold(0xcbf2_9ce4_8422_2325, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

struct Row {
    fixture: String,
    // Path below the fixture, size and hash; `None` for one that is left out.
    content: Option<(String, usize, u64)>,
}

fn manifest() -> Vec<Row> {
    let text = std::fs::read_to_string(format!("{DIR}/manifest.tsv")).unwrap();
    let mut lines = text.lines();
    assert_eq!(lines.next(), Some("fixture\tpath\tsize\tfnv64"));
    lines
        .map(|line| {
            let fields: Vec<&str> = line.split('\t').collect();
            let [fixture, path, size, hash] = fields[..] else {
                panic!("manifest row: {line:?}");
            };
            Row {
                fixture: fixture.to_string(),
                content: (path != "-").then(|| {
                    (
                        path.to_string(),
                        size.parse().unwrap(),
                        u64::from_str_radix(hash, 16).unwrap(),
                    )
                }),
            }
        })
        .collect()
}

fn slashes(path: &str) -> String {
    path.replace('\\', "/")
}

// Paths (with "/" also on Windows) and data below `loader`'s source, and the diagnostics.
fn entries(loader: Loader) -> (Vec<(String, usize, u64)>, Vec<String>) {
    let mut found = Vec::new();
    let report = loader
        .visit_with_report(EntryType::Leaves, |entry| {
            // A file that could not be expanded.
            if entry.container_format.is_some() {
                return Ok(VisitAction::Continue);
            }
            let method = entry
                .metadata
                .and_then(|metadata| metadata.compression_method.clone());
            assert!(method.is_some() || !entry.path.ends_with('_'));
            found.push((slashes(entry.path), entry.data.len(), fnv1a(entry.data)));
            Ok(VisitAction::Continue)
        })
        .unwrap();
    let diagnostics = report
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.message.clone())
        .collect();
    (found, diagnostics)
}

#[test]
fn fixtures_opened_one_by_one() {
    for row in manifest() {
        let path = format!("{DIR}/{}", row.fixture);
        let data = std::fs::read(&path).unwrap();
        assert_eq!(
            detect_format(&row.fixture, Some(&data)),
            Some(ContainerFormat::MsCompress),
            "{}",
            row.fixture
        );
        let (found, diagnostics) = entries(Loader::from_path(&path));
        match row.content {
            Some((name, size, hash)) => {
                assert_eq!(found, [(slashes(&format!("{path}/{name}")), size, hash)]);
                assert!(diagnostics.is_empty(), "{diagnostics:?}");
            }
            None => {
                assert!(found.is_empty(), "{}", row.fixture);
                assert_eq!(diagnostics.len(), 1, "{}", row.fixture);
            }
        }
    }
}

#[test]
fn a_directory_lists_split_files_once() {
    let (found, diagnostics) = entries(Loader::from_path(DIR));
    let mut expected: BTreeSet<_> = manifest()
        .into_iter()
        .filter_map(|row| {
            let (name, size, hash) = row.content?;
            let path = slashes(&format!("{DIR}/{}/{name}", row.fixture));
            Some((path, size, hash))
        })
        .collect();
    for (path, size, hash) in found {
        if path.ends_with("README.md") || path.ends_with("manifest.tsv") {
            continue;
        }
        assert!(expected.remove(&(path.clone(), size, hash)), "{path}");
    }
    assert!(expected.is_empty(), "{expected:?}");
    // cut.tx_, damaged.tx_, mode.tx_ and LOST.TX2
    assert_eq!(diagnostics.len(), 4, "{diagnostics:?}");
}

#[test]
fn a_part_without_the_others_is_reported() {
    let data = std::fs::read(format!("{DIR}/SPLIT.TX$")).unwrap();
    let (found, diagnostics) = entries(Loader::from_bytes(data, "SPLIT.TX$"));
    assert!(found.is_empty());
    assert_eq!(diagnostics.len(), 1);
}

#[test]
fn every_fixture_is_in_the_manifest() {
    let listed: BTreeSet<String> = manifest().into_iter().map(|row| row.fixture).collect();
    let present: BTreeSet<String> = std::fs::read_dir(DIR)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name != "README.md" && name != "manifest.tsv")
        .collect();
    assert_eq!(listed, present);
}
