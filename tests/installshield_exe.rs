//! `InstallShield` self-extracting installers: the synthetic fixtures in
//! `testdata/installshield-exe/` and, with `UNRETRO_SAMPLES`, real ones.
//!
//! Expected sizes and CRC-32s were not taken from this crate; see the READMEs.
#![cfg(all(feature = "std", feature = "dos"))]

mod common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use unretro::{ContainerFormat, EntryType, Loader, Timestamp, VisitAction, VisitReport};

fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(u32::MAX, |crc, &byte| {
        (0..8).fold(crc ^ u32::from(byte), |crc, _| {
            (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg())
        })
    })
}

type Row = (String, usize, u32);

struct Found {
    path: String,
    size: usize,
    crc: u32,
    method: String,
    modified: Option<Timestamp>,
}

impl Found {
    fn row(&self) -> Row {
        (self.path.clone(), self.size, self.crc)
    }
}

fn listing(loader: Loader, prefix: &str) -> (Vec<Found>, VisitReport) {
    let prefix = prefix.replace('\\', "/");
    let mut found = Vec::new();
    let report = loader
        .visit_with_report(EntryType::All, |entry| {
            let path = entry.path.replace('\\', "/");
            let path = path
                .strip_prefix(&prefix)
                .and_then(|path| path.strip_prefix('/'))
                .unwrap_or_else(|| panic!("{path} is not below {prefix}"));
            let metadata = entry.metadata.cloned().unwrap_or_default();
            found.push(Found {
                path: path.to_string(),
                size: entry.data.len(),
                crc: crc32(entry.data),
                method: metadata.compression_method.unwrap_or_default(),
                modified: metadata.modified,
            });
            Ok(VisitAction::Continue)
        })
        .unwrap();
    (found, report)
}

fn members(file: &Path) -> (Vec<Found>, VisitReport) {
    let prefix = file.display().to_string();
    listing(Loader::from_path(file).with_max_depth(1), &prefix)
}

// Members by archive, each with the last column.
fn manifest(root: &Path) -> BTreeMap<String, Vec<(Row, String)>> {
    let path = root.join("MANIFEST.tsv");
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let mut archives = BTreeMap::<String, Vec<(Row, String)>>::new();
    for line in text.lines().skip(1) {
        let fields: Vec<&str> = line.split('\t').collect();
        let [archive, path, size, crc, storage] = fields[..] else {
            panic!("bad manifest line {line:?}");
        };
        let members = archives.entry(archive.to_string()).or_default();
        if size != "-" {
            let crc = u32::from_str_radix(crc, 16).unwrap();
            let row = (path.to_string(), size.parse().unwrap(), crc);
            members.push((row, storage.to_string()));
        }
    }
    archives
}

#[test]
fn corpus_matches_the_manifest() {
    let Some(corpus) = common::corpus("installshield") else {
        return;
    };
    let root = corpus.join("exe");
    let expected = manifest(&root);
    let mut checked = 0;
    for (archive, want) in &expected {
        let (found, report) = members(&root.join(archive));
        assert_eq!(
            report.root_format,
            Some(ContainerFormat::InstallShieldExe),
            "{archive}"
        );
        let mut want: Vec<Row> = want
            .iter()
            .map(|((path, size, crc), _)| {
                // 16-bit archives hold full paths, of which the name is kept.
                let name = if archive.starts_with("ne/") {
                    path.rsplit('\\').next().unwrap()
                } else {
                    path
                };
                (name.to_string(), *size, *crc)
            })
            .collect();
        let mut rows: Vec<Row> = found.iter().map(Found::row).collect();
        // The manifest is not in the order of the archives.
        rows.sort();
        want.sort();
        assert_eq!(rows, want, "{archive}");
        if want.is_empty() {
            assert!(report.diagnostics[0].message.contains("encrypted"));
        } else {
            assert!(report.diagnostics.is_empty(), "{archive}: {report:?}");
        }
        checked += want.len();
    }
    assert_eq!((expected.len(), checked), (21, 66));
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/installshield-exe")
}

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(fixtures().join(name)).unwrap()
}

#[test]
fn fixtures_match_the_manifest() {
    let expected = manifest(&fixtures());
    let written = Timestamp::civil_seconds(1999, 3, 14, 12, 34, 56).map(Timestamp::local);
    for (archive, want) in &expected {
        let (found, report) = members(&fixtures().join(archive));
        assert_eq!(report.root_format, Some(ContainerFormat::InstallShieldExe));
        assert!(report.diagnostics.is_empty(), "{archive}: {report:?}");
        let rows: Vec<Row> = found.iter().map(Found::row).collect();
        let wanted: Vec<Row> = want.iter().map(|(row, _)| row.clone()).collect();
        assert_eq!(rows, wanted, "{archive}");
        for (found, (_, how)) in found.iter().zip(want) {
            let (method, dated) = how
                .split_once(' ')
                .map_or((how.as_str(), false), |(m, _)| (m, true));
            assert_eq!(found.method, method, "{archive} {}", found.path);
            assert_eq!(found.modified, written.filter(|_| dated), "{archive}");
        }
    }
    assert_eq!(expected.len(), 9);
}

#[test]
fn password_protected_installers_say_so() {
    let (found, report) = members(&fixtures().join("web-password.exe"));
    assert!(found.is_empty());
    assert_eq!(report.root_format, Some(ContainerFormat::InstallShieldExe));
    assert!(
        report.diagnostics[0].message.contains("encrypted"),
        "{report:?}"
    );
}

// Early versions wrote the same settings with a simpler cipher.
#[test]
fn web_installers_of_early_versions_open() {
    let mut data = fixture("web.exe");
    let at = data
        .windows(4)
        .position(|bytes| bytes == [0xDC, 0xED, 0xBD, 0xA9])
        .unwrap();
    let len = u32::from_le_bytes(*data[at - 4..].first_chunk().unwrap()) as usize;
    let whole = open(data.clone()).unwrap();
    for byte in &mut data[at..at + len] {
        *byte = !byte.rotate_left(4);
    }
    assert_eq!(data[at..at + 4], [0x32, 0x21, 0x24, 0x65]);
    let early = open(data.clone()).unwrap();
    assert_eq!(early.1.root_format, Some(ContainerFormat::InstallShieldExe));
    assert!(early.1.diagnostics.is_empty() && !early.0.is_empty());
    assert_eq!(early.0, whole.0);

    // The mark counts only in its place.
    data.insert(at - 4, 0);
    let format = open(data).and_then(|(_, report)| report.root_format);
    assert_ne!(format, Some(ContainerFormat::InstallShieldExe));
}

#[test]
fn sets_inside_an_installer_open_once() {
    let (found, report) = listing(Loader::from_bytes(fixture("plain.exe"), "p.exe"), "p.exe");
    assert!(report.diagnostics.is_empty(), "{report:?}");
    let paths: Vec<&str> = found.iter().map(|found| found.path.as_str()).collect();
    let outer: Vec<&str> = paths
        .iter()
        .copied()
        .filter(|path| path.matches('/').count() == 1)
        .collect();
    assert_eq!(
        outer,
        ["Disk1/setup.ini", "Disk1/data1.hdr", "Disk1/DATA.1"]
    );
    assert!(paths.contains(&"Disk1/DATA.1/group/long.bin"), "{paths:?}");
    assert!(
        paths
            .iter()
            .filter(|p| p.starts_with("Disk1/data1.hdr/"))
            .count()
            > 1
    );
}

const FILES: [&str; 10] = [
    "ne-v4.exe",
    "ne-v6.exe",
    "plain-utf16.exe",
    "plain.exe",
    "stream-type4-x64.exe",
    "stream.exe",
    "table-debug-signed.exe",
    "table.exe",
    "web-password.exe",
    "web.exe",
];

fn open(data: Vec<u8>) -> Option<(Vec<Row>, VisitReport)> {
    let mut found = Vec::new();
    let report = Loader::from_bytes(data, "t.exe")
        .with_max_depth(1)
        .visit_with_report(EntryType::All, |entry| {
            let path = entry.path.strip_prefix("t.exe/").unwrap_or(entry.path);
            assert!(
                !path.starts_with('/') && !path.contains(['\\', '\0']),
                "{path}"
            );
            assert!(path.split('/').all(|part| part != ".."), "{path}");
            found.push((path.to_string(), entry.data.len(), crc32(entry.data)));
            Ok(VisitAction::Continue)
        })
        .ok()?;
    Some((found, report))
}

#[test]
fn truncated_installers_yield_only_whole_members() {
    for name in FILES {
        let data = fixture(name);
        let (whole, _) = open(data.clone()).unwrap();
        for len in 0..data.len() {
            let Some((found, report)) = open(data[..len].to_vec()) else {
                continue;
            };
            if report.root_format != Some(ContainerFormat::InstallShieldExe) {
                continue;
            }
            assert!(
                found.iter().all(|row| whole.contains(row)),
                "{name} at {len}"
            );
            // A plain table has no end mark or count.
            assert!(
                found.len() == whole.len() || name == "plain.exe" || !report.diagnostics.is_empty(),
                "{name} at {len}"
            );
        }
    }
}

#[test]
fn damaged_installers_are_survived() {
    for name in FILES {
        let data = fixture(name);
        for at in 0..data.len() {
            let mut bad = data.clone();
            bad[at] ^= [0x01, 0x80, 0xFF][at % 3];
            open(bad);
        }
    }
}
