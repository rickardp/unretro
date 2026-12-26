//! `InstallShield` 1 to 3 libraries, `TSComp` and `_INST*.EX_`: the synthetic
//! fixtures in `testdata/installshield-z/` and, with `UNRETRO_SAMPLES`, real
//! ones.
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

type Row = (String, usize, u32, Option<Timestamp>);

fn listing(loader: Loader, prefix: &str) -> (Vec<Row>, VisitReport) {
    let prefix = prefix.replace('\\', "/");
    let mut found = Vec::new();
    let report = loader
        .visit_with_report(EntryType::All, |entry| {
            let path = entry.path.replace('\\', "/");
            let path = path
                .strip_prefix(&prefix)
                .and_then(|path| path.strip_prefix('/'))
                .unwrap_or_else(|| panic!("{path} is not below {prefix}"));
            found.push((
                path.to_string(),
                entry.data.len(),
                crc32(entry.data),
                entry.metadata.and_then(|metadata| metadata.modified),
            ));
            Ok(VisitAction::Continue)
        })
        .unwrap();
    (found, report)
}

fn members(file: &Path) -> (Vec<Row>, VisitReport) {
    let prefix = file.display().to_string();
    listing(Loader::from_path(file).with_max_depth(1), &prefix)
}

// `2001-02-03 04:05:06`, or `-` for none.
fn local_time(text: &str) -> Option<Timestamp> {
    let fields: Vec<u32> = text
        .split(['-', ' ', ':'])
        .filter_map(|field| field.parse().ok())
        .collect();
    let [year, month, day, hour, minute, second] = fields[..] else {
        assert_eq!(text, "-");
        return None;
    };
    let seconds =
        Timestamp::civil_seconds(i64::from(year), month, day, hour, minute, second).unwrap();
    Some(Timestamp::local(seconds))
}

// Members by archive.
fn manifest(root: &Path) -> BTreeMap<String, Vec<Row>> {
    let path = root.join("MANIFEST.tsv");
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let mut archives = BTreeMap::<String, Vec<Row>>::new();
    for line in text.lines().skip(1) {
        let fields: Vec<&str> = line.split('\t').collect();
        let [archive, path, size, crc, time, ..] = fields[..] else {
            panic!("bad manifest line {line:?}");
        };
        archives.entry(archive.to_string()).or_default().push((
            path.to_string(),
            size.parse().unwrap(),
            u32::from_str_radix(crc, 16).unwrap(),
            local_time(time),
        ));
    }
    archives
}

// The manifests give no times for formats that their tool does not date.
fn compare(found: &[Row], want: &[Row], what: &str) {
    let dated: Vec<Row> = want
        .iter()
        .zip(found)
        .map(|(want, found)| {
            let mut want = want.clone();
            want.3 = want.3.or(found.3);
            want
        })
        .collect();
    assert_eq!(found, dated, "{what}");
    assert_eq!(found.len(), want.len(), "{what}");
}

// The other volumes of the set that `file` starts.
fn later_volumes(file: &Path) -> Vec<PathBuf> {
    (2..)
        .map(|number| file.with_extension(number.to_string()))
        .take_while(|path| file.extension().is_some_and(|e| e == "1") && path.exists())
        .collect()
}

// Checks every archive below `root`, giving their number and that of members.
fn check(root: &Path) -> (usize, usize) {
    let expected = manifest(root);
    let mut checked = 0;
    for (archive, want) in &expected {
        let file = root.join(archive);
        for opener in std::iter::once(&file).chain(&later_volumes(&file)) {
            let (found, report) = members(opener);
            compare(&found, want, &opener.display().to_string());
            assert_eq!(report.root_format, Some(ContainerFormat::InstallShieldZ));
            assert!(report.diagnostics.is_empty(), "{archive}: {report:?}");
        }
        checked += want.len();

        // Its directory lists the archive or set once.
        let directory = file.parent().unwrap();
        if directory != root {
            let (found, _) = listing(
                Loader::from_path(directory).with_max_depth(2),
                &directory.display().to_string(),
            );
            let name = file.file_name().unwrap().to_string_lossy();
            let outer: Vec<&str> = found
                .iter()
                .map(|(path, ..)| path.as_str())
                .filter(|path| !path.contains('/'))
                .collect();
            assert_eq!(outer, [name], "{archive}");
            assert_eq!(found.len(), want.len() + 1, "{archive}");
        }
    }
    (expected.len(), checked)
}

#[test]
fn corpus_matches_the_manifest() {
    let Some(corpus) = common::corpus("installshield") else {
        return;
    };
    assert_eq!(check(&corpus.join("z")), (28, 86));
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/installshield-z")
}

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(fixtures().join(name)).unwrap()
}

#[test]
fn fixtures_match_the_manifest() {
    assert_eq!(check(&fixtures()), (4, 16));
}

#[cfg(feature = "common")]
fn volumes() -> Vec<(String, Vec<u8>)> {
    (1..=4)
        .map(|number| {
            let name = format!("DATA.{number}");
            let data = fixture(&format!("split/{name}"));
            (name, data)
        })
        .collect()
}

#[cfg(feature = "common")]
fn zipped(files: &[(String, Vec<u8>)]) -> Vec<u8> {
    use std::io::Write;
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, data) in files {
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file(format!("disk/{name}"), options).unwrap();
        zip.write_all(data).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

#[cfg(feature = "common")]
#[test]
fn sets_in_an_archive_are_listed_once_in_any_order() {
    let mut files = volumes();
    for _ in 0..files.len() {
        files.rotate_left(1);
        let (found, report) = listing(Loader::from_bytes(zipped(&files), "a.zip"), "a.zip");
        assert!(report.diagnostics.is_empty(), "{report:?}");
        let paths: Vec<&str> = found.iter().map(|(path, ..)| path.as_str()).collect();
        assert_eq!(
            paths,
            [
                "disk/DATA.1",
                "disk/DATA.1/group/first.txt",
                "disk/DATA.1/group/long.bin",
                "disk/DATA.1/other/last.bin",
            ]
        );
    }
}

#[cfg(feature = "common")]
#[test]
fn only_files_in_missing_volumes_are_left_out() {
    let without = |missing: usize| {
        let mut files = volumes();
        files.remove(missing - 1);
        let (found, report) = listing(Loader::from_bytes(zipped(&files), "a.zip"), "a.zip");
        assert_eq!(report.diagnostics.len(), 1, "{report:?}");
        let paths: Vec<String> = found.into_iter().map(|(path, ..)| path).collect();
        (paths, report.diagnostics[0].message.clone())
    };
    let (paths, message) = without(3);
    assert_eq!(
        paths,
        [
            "disk/DATA.1",
            "disk/DATA.1/group/first.txt",
            "disk/DATA.1/other/last.bin"
        ]
    );
    assert!(
        message.contains("'group/long.bin' is in a volume"),
        "{message}"
    );
    // The first volume there is stands in for volume 1.
    let (paths, message) = without(1);
    assert_eq!(paths, ["disk/DATA.2", "disk/DATA.2/other/last.bin"]);
    assert!(message.contains("(and 1 more)"), "{message}");
}

#[cfg(feature = "common")]
#[test]
fn volumes_of_another_set_are_left_alone() {
    let mut files = volumes();
    files.truncate(2);
    files[0].1 = fixture("single/PLAIN.Z");
    let (found, _) = listing(Loader::from_bytes(zipped(&files), "a.zip"), "a.zip");
    let count = |start: &str| {
        let inside = found.iter().filter(|(path, ..)| path.starts_with(start));
        inside.count()
    };
    assert_eq!((count("disk/DATA.1/"), count("disk/DATA.2")), (8, 1));
}

#[cfg(feature = "common")]
#[test]
fn unix_compress_keeps_its_z() {
    // "a", as written by compress.
    let data = [0x1F, 0x9D, 0x90, 0x61, 0x00];
    let (found, report) = listing(Loader::from_bytes(data, "FILE.Z"), "FILE.Z");
    assert_eq!(report.root_format, Some(ContainerFormat::Compress));
    assert_eq!(found[0].1, 1);
}

const FILES: [&str; 4] = [
    "single/PLAIN.Z",
    "split/DATA.1",
    "tscomp/SAMPLE.LI$",
    "engine/_INST32I.EX_",
];

fn open(data: Vec<u8>) -> Option<(Vec<Row>, VisitReport)> {
    let mut found = Vec::new();
    let report = Loader::from_bytes(data, "t.bin")
        .with_max_depth(1)
        .visit_with_report(EntryType::All, |entry| {
            let path = entry.path.strip_prefix("t.bin/").unwrap_or(entry.path);
            assert!(
                !path.starts_with('/') && !path.contains(['\\', '\0']),
                "{path}"
            );
            assert!(path.split('/').all(|part| part != ".."), "{path}");
            found.push((path.to_string(), entry.data.len(), crc32(entry.data), None));
            Ok(VisitAction::Continue)
        })
        .ok()?;
    Some((found, report))
}

#[test]
fn truncated_files_yield_only_whole_members() {
    for name in FILES {
        let data = fixture(name);
        let (whole, _) = open(data.clone()).unwrap();
        for len in 0..data.len() {
            let Some((found, report)) = open(data[..len].to_vec()) else {
                continue;
            };
            if report.root_format != Some(ContainerFormat::InstallShieldZ) {
                continue;
            }
            assert!(
                found.iter().all(|row| whole.contains(row)),
                "{name} at {len}"
            );
            assert!(!report.diagnostics.is_empty(), "{name} at {len}");
        }
    }
}

#[test]
fn damaged_files_are_survived() {
    for name in FILES {
        let data = fixture(name);
        for at in 0..data.len() {
            for flip in [0x01, 0x80, 0xFF] {
                let mut bad = data.clone();
                bad[at] ^= flip;
                open(bad);
            }
        }
    }
}
