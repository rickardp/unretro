//! NSIS installers from `testdata/nsis/` (see its README for how they were
//! made).
//!
//! Every row of `manifest.tsv` is checked through the public loader. The
//! expected sizes and FNV-1a hashes are those of the packed files.
#![cfg(feature = "dos")]

use std::collections::BTreeMap;

use unretro::{ContainerFormat, EntryType, Loader, Timestamp, VisitAction, detect_format};

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/testdata/nsis");

fn fnv1a(data: &[u8]) -> u64 {
    data.iter().fold(0xcbf2_9ce4_8422_2325, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

type Row = (String, usize, u64);

fn manifest() -> BTreeMap<String, Vec<Row>> {
    let text = std::fs::read_to_string(format!("{DIR}/manifest.tsv")).unwrap();
    let mut lines = text.lines();
    assert_eq!(lines.next(), Some("fixture\tpath\tsize\tfnv64"));
    let mut fixtures = BTreeMap::<String, Vec<Row>>::new();
    for line in lines {
        let fields: Vec<&str> = line.split('\t').collect();
        let [fixture, path, size, hash] = fields[..] else {
            panic!("manifest row: {line:?}");
        };
        fixtures.entry(fixture.into()).or_default().push((
            path.into(),
            size.parse().unwrap(),
            u64::from_str_radix(hash, 16).unwrap(),
        ));
    }
    fixtures
}

struct Found {
    row: Row,
    method: String,
    modified: Option<Timestamp>,
}

// Members of the installer `data`, and the diagnostics.
fn members(data: Vec<u8>, depth: u32, entries: EntryType) -> (Vec<Found>, Vec<String>) {
    let mut found = Vec::new();
    let report = Loader::from_bytes(data, "setup.exe")
        .with_max_depth(depth)
        .visit_with_report(entries, |entry| {
            let path = entry.path.strip_prefix("setup.exe/").unwrap();
            let metadata = entry.metadata.cloned().unwrap_or_default();
            found.push(Found {
                row: (path.into(), entry.data.len(), fnv1a(entry.data)),
                method: metadata.compression_method.unwrap_or_default(),
                modified: metadata.modified,
            });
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

fn sorted(rows: impl Iterator<Item = Row>) -> Vec<Row> {
    let mut rows: Vec<Row> = rows.collect();
    rows.sort();
    rows
}

#[test]
fn fixtures_match_the_manifest() {
    let fixtures = manifest();
    assert_eq!(fixtures.len(), 10);
    for (name, want) in fixtures {
        let data = std::fs::read(format!("{DIR}/{name}")).unwrap();
        assert_eq!(
            detect_format("setup.exe", Some(&data)),
            Some(ContainerFormat::Nsis),
            "{name}"
        );
        let method = match name.split(['-', '.']).next() {
            Some("zlib") => "deflate",
            Some("bzip2") => "bzip2",
            Some("stored") => "stored",
            _ => "lzma",
        };
        // The uninstaller is a program like any other, not an installer.
        for (depth, entries) in [(1, EntryType::All), (32, EntryType::Leaves)] {
            let (found, diagnostics) = members(data.clone(), depth, entries);
            assert!(diagnostics.is_empty(), "{name}: {diagnostics:?}");
            for member in &found {
                let short = member.row.1 <= 1500;
                assert!(
                    member.method == method || (short && member.method == "stored"),
                    "{name}: {} is {}",
                    member.row.0,
                    member.method
                );
                let year = match member.row.0.as_str() {
                    "readme.txt" => 2001,
                    "noise.bin" => 2002,
                    "sub/deep/data.txt" => 2006,
                    "uninstall.exe" => {
                        assert_eq!(member.modified, None);
                        continue;
                    }
                    _ => continue,
                };
                let time = Timestamp::civil_seconds(year, 3, 14, 12, 34, 56);
                assert_eq!(member.modified, time.map(Timestamp::utc), "{name}");
            }
            let rows = sorted(found.into_iter().map(|member| member.row));
            assert_eq!(rows, sorted(want.iter().cloned()), "{name}");
        }
    }
}

// Whatever is cut off, the members in front of it are read and the loss is
// reported.
#[test]
fn truncated_installers() {
    for (name, want) in manifest() {
        if name.starts_with("uninstaller") {
            continue;
        }
        let data = std::fs::read(format!("{DIR}/{name}")).unwrap();
        let mut most = 0;
        for len in (1024 + 28..data.len()).step_by(97) {
            let (found, diagnostics) = members(data[..len].to_vec(), 1, EntryType::All);
            assert!(!diagnostics.is_empty(), "{name} {len}");
            let found: Vec<Row> = found.into_iter().map(|member| member.row).collect();
            for row in &found {
                assert!(want.contains(row), "{name} {len}: {row:?}");
            }
            most = most.max(found.len());
        }
        // The bzip2 stream is a single block.
        let block = name == "bzip2-solid.exe";
        assert!(most >= if block { 0 } else { 5 }, "{name}: {most}");
    }
}
