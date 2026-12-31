//! ARC and ZOO archives read through the public API: the synthetic fixtures
//! in `testdata/arc/` and `testdata/zoo/`. Expected sizes and checksums are
//! those of the data they were made from.
#![cfg(all(feature = "std", feature = "dos"))]

use std::path::{Path, PathBuf};

use unretro::{ContainerFormat, EntryType, Loader, VisitAction};

fn fixtures(set: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("testdata")
        .join(set)
}

fn crc16(data: &[u8]) -> u16 {
    data.iter().fold(0, |crc, &byte| {
        (0..8).fold(crc ^ u16::from(byte), |crc, _| {
            (crc >> 1) ^ if crc & 1 != 0 { 0xA001 } else { 0 }
        })
    })
}

fn check(set: &str, format: ContainerFormat) {
    let manifest = std::fs::read_to_string(fixtures(set).join("manifest.tsv")).unwrap();
    let mut archives = Vec::new();
    let mut expected = Vec::new();
    for line in manifest.lines().skip(1) {
        let fields: Vec<&str> = line.split('\t').collect();
        let [archive, ..] = fields[..] else {
            panic!("bad manifest line {line:?}");
        };
        if !archives.iter().any(|name| name == archive) {
            archives.push(archive.to_string());
        }
        expected.push(line.to_string());
    }
    let mut found = Vec::new();
    for archive in &archives {
        let path = fixtures(set).join(archive);
        let prefix = path.display().to_string();
        let report = Loader::from_path(&path)
            .visit_with_report(EntryType::Leaves, |entry| {
                let name = entry.path.strip_prefix(&prefix).unwrap();
                let name = name.replace('\\', "/");
                let method = entry.metadata.unwrap().compression_method.as_ref().unwrap();
                found.push(format!(
                    "{archive}\t{}\t{method}\t{}\t{:04X}",
                    name.trim_start_matches('/'),
                    entry.data.len(),
                    crc16(entry.data)
                ));
                Ok(VisitAction::Continue)
            })
            .unwrap();
        assert_eq!(report.root_format, Some(format), "{archive}");
        assert!(report.diagnostics.is_empty(), "{archive}: {report:?}");
    }
    assert_eq!(found, expected);
}

#[test]
fn arc_fixtures_match_the_manifest() {
    check("arc", ContainerFormat::Arc);
}

#[test]
fn zoo_fixtures_match_the_manifest() {
    check("zoo", ContainerFormat::Zoo);
}
