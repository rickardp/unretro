//! `InstallShield` cabinets: the synthetic fixtures in
//! `testdata/installshield-cabinet/` and, with `UNRETRO_SAMPLES`, real sets.
//!
//! Expected sizes and CRC-32s were not taken from this crate; see the READMEs.
#![cfg(all(feature = "std", feature = "dos"))]

mod common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use unretro::{ContainerFormat, EntryType, Loader, VisitAction, VisitReport};

fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(u32::MAX, |crc, &byte| {
        (0..8).fold(crc ^ u32::from(byte), |crc, _| {
            (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg())
        })
    })
}

type Listing = Vec<(String, usize, u32)>;

fn listing(loader: Loader, prefix: &str) -> (Listing, VisitReport) {
    let mut found = Vec::new();
    let report = loader
        .visit_with_report(EntryType::All, |entry| {
            let path = entry.path.replace('\\', "/");
            let path = path
                .strip_prefix(&prefix.replace('\\', "/"))
                .and_then(|path| path.strip_prefix('/'))
                .unwrap_or_else(|| panic!("{path} is not below {prefix}"))
                .to_string();
            found.push((path, entry.data.len(), crc32(entry.data)));
            Ok(VisitAction::Continue)
        })
        .unwrap();
    (found, report)
}

// Members of the set opened through `file`, without what is inside them.
fn members(file: &Path) -> (Listing, VisitReport) {
    let prefix = file.display().to_string();
    listing(Loader::from_path(file).with_max_depth(1), &prefix)
}

fn manifest(path: &Path) -> BTreeMap<String, Listing> {
    let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let mut sets = BTreeMap::<String, Listing>::new();
    for line in text.lines().skip(1) {
        let fields: Vec<&str> = line.split('\t').collect();
        let [set, path, size, crc] = fields[..] else {
            panic!("bad manifest line {line:?}");
        };
        sets.entry(set.to_string()).or_default().push((
            path.to_string(),
            size.parse().unwrap(),
            u32::from_str_radix(crc, 16).unwrap(),
        ));
    }
    sets
}

fn files(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .map(|entry| entry.unwrap().path())
        .collect();
    files.sort();
    files
}

fn lower_name(path: &Path) -> String {
    path.file_name().unwrap().to_string_lossy().to_lowercase()
}

// The files through which a set can be opened, the listed one first.
fn openers(dir: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = files(dir)
        .into_iter()
        .filter(|path| {
            ["1.hdr", "1.cab"]
                .iter()
                .any(|end| lower_name(path).ends_with(end))
        })
        .collect();
    found.sort_by_key(|path| !lower_name(path).ends_with(".hdr"));
    assert!(!found.is_empty(), "{}", dir.display());
    found
}

// Checks every set below `root`, giving the number of sets and of members.
fn check_sets(root: &Path) -> (usize, usize) {
    let expected = manifest(&root.join("MANIFEST.tsv"));
    let mut checked = 0;
    let mut sets = 0;
    for dir in files(root).into_iter().filter(|path| path.is_dir()) {
        let set = dir.file_name().unwrap().to_string_lossy().into_owned();
        let want = expected.get(&set).cloned().unwrap_or_default();
        let openers = openers(&dir);
        for file in &openers {
            let (found, report) = members(file);
            assert_eq!(found, want, "{}", file.display());
            assert_eq!(
                report.root_format,
                Some(ContainerFormat::InstallShieldCab),
                "{set}"
            );
            if want.is_empty() {
                assert_eq!(report.diagnostics.len(), 1, "{set}: {report:?}");
            } else {
                assert!(report.diagnostics.is_empty(), "{set}: {report:?}");
            }
        }

        // The set as a whole is listed once, through its header.
        let name = openers[0].file_name().unwrap().to_string_lossy();
        let want: Listing = want
            .into_iter()
            .map(|(path, size, crc)| (format!("{name}/{path}"), size, crc))
            .collect();
        let prefix = dir.display().to_string();
        let (found, _) = listing(Loader::from_path(&dir).with_max_depth(2), &prefix);
        let (outer, inner): (Listing, Listing) = found
            .into_iter()
            .partition(|(path, ..)| !path.contains('/'));
        assert_eq!(outer.len(), 1, "directory {set}");
        assert_eq!(inner, want, "directory {set}");
        checked += want.len();
        sets += 1;
    }
    (sets, checked)
}

#[test]
fn corpus_matches_the_manifest() {
    let Some(corpus) = common::corpus("installshield") else {
        return;
    };
    assert_eq!(check_sets(&corpus.join("cabinet")), (42, 582));
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/installshield-cabinet")
}

#[test]
fn fixtures_match_the_manifest() {
    assert_eq!(check_sets(&fixtures()), (4, 21));
}

// The files of fixture `set`, by name.
fn fixture(set: &str) -> Vec<(String, Vec<u8>)> {
    files(&fixtures().join(set))
        .iter()
        .map(|path| {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            (name, std::fs::read(path).unwrap())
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
fn sets_in_an_archive_are_listed_once() {
    let expected = manifest(&fixtures().join("MANIFEST.tsv"));
    for (set, want) in expected {
        let archive = zipped(&fixture(&set));
        let (found, report) = listing(Loader::from_bytes(archive, "a.zip"), "a.zip");
        assert!(report.diagnostics.is_empty(), "{set}: {report:?}");
        let (outer, inner): (Listing, Listing) = found
            .into_iter()
            .partition(|(path, ..)| path.matches('/').count() == 1);
        assert_eq!(outer.len(), 1, "{set}: {outer:?}");
        let want: Listing = want
            .into_iter()
            .map(|(path, size, crc)| (format!("{}/{path}", outer[0].0), size, crc))
            .collect();
        assert_eq!(inner, want, "{set}");
    }
}

#[cfg(feature = "common")]
#[test]
fn only_files_in_a_missing_or_damaged_volume_are_left_out() {
    let leaves = |files: &[(String, Vec<u8>)]| {
        let (found, report) = listing(Loader::from_bytes(zipped(files), "a.zip"), "a.zip");
        let names: Vec<String> = found
            .iter()
            .filter_map(|(path, ..)| Some(path.strip_prefix("disk/data1.hdr/")?.to_string()))
            .collect();
        assert_eq!(report.diagnostics.len(), 1, "{report:?}");
        let diagnostic = &report.diagnostics[0];
        assert_eq!(
            diagnostic.code,
            unretro::TraversalDiagnosticCode::ContainerEntriesSkipped
        );
        (names, diagnostic.message.clone())
    };

    let mut files = fixture("v6");
    files.retain(|(name, _)| name != "data3.cab");
    let (names, message) = leaves(&files);
    assert_eq!(
        names,
        [
            "Main_Program_Files_1/stored.bin",
            "Main_Program_Files_1/long.txt",
            "Main_Program_Files_1/hidden.txt",
            "Main_Program_Files_1/sub/deep/hidden.bin",
            "More/empty.dat",
        ]
    );
    assert!(message.contains("volume 3"), "{message}");

    let mut files = fixture("v52");
    let last = files
        .iter_mut()
        .find(|(name, _)| name == "data2.cab")
        .unwrap();
    // The last byte belongs to `last.txt`.
    *last.1.last_mut().unwrap() ^= 0xFF;
    let (names, message) = leaves(&files);
    assert_eq!(names.len(), 4, "{names:?}");
    assert!(message.starts_with("'Late/images/last.txt' "), "{message}");
}

#[test]
fn later_volumes_alone_say_what_is_missing() {
    let volume = fixture("v6")
        .into_iter()
        .find(|(name, _)| name == "data2.cab");
    let (name, data) = volume.unwrap();
    let mut listed = 0;
    let report = Loader::from_bytes(data, name)
        .visit_with_report(EntryType::Leaves, |_| {
            listed += 1;
            Ok(VisitAction::Continue)
        })
        .unwrap();
    assert_eq!(listed, 0);
    assert!(report.has_root_failures());
    assert!(report.diagnostics[0].message.contains("'data1.hdr'"));
}
