//! Inno Setup fixtures from `testdata/inno/` (see its README for how they were
//! made).
//!
//! Every row of `manifest.tsv` is checked through the public loader.
#![cfg(feature = "dos")]

use std::collections::BTreeMap;

use unretro::{
    ContainerFormat, EntryType, Loader, Timestamp, TraversalDiagnosticCode, VisitAction,
    VisitReport, detect_format,
};

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/testdata/inno");

// Fixtures with files that cannot be read, and what is said about them.
const REPORTED: [(&str, &[&str]); 3] = [
    ("bzip2-3.0.5.exe", &["'app/damaged.txt' has damaged"]),
    ("external-7.2.0-0.bin", &["'app/secret.txt' is encrypted"]),
    (
        "zstd-7.2.0.exe",
        &["'app/file.txt' uses an unsupported compression method"],
    ),
];

fn fnv1a(data: &[u8]) -> u64 {
    data.iter().fold(0xcbf2_9ce4_8422_2325, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

// Path, size, hash and method.
type Row = (String, usize, u64, String);

fn manifest() -> BTreeMap<String, Vec<Row>> {
    let text = std::fs::read_to_string(format!("{DIR}/manifest.tsv")).unwrap();
    let mut lines = text.lines();
    assert_eq!(lines.next(), Some("fixture\tpath\tsize\tfnv64\tmethod"));
    let mut fixtures = BTreeMap::<String, Vec<Row>>::new();
    for line in lines {
        let fields: Vec<&str> = line.split('\t').collect();
        let [fixture, path, size, hash, method] = fields[..] else {
            panic!("manifest row: {line:?}");
        };
        let rows = fixtures.entry(fixture.to_string()).or_default();
        if path != "-" {
            rows.push((
                path.to_string(),
                size.parse().unwrap(),
                u64::from_str_radix(hash, 16).unwrap(),
                method.to_string(),
            ));
        }
    }
    fixtures
}

// Members by path and size, with paths relative to `root`.
fn members(loader: Loader, root: &str) -> (Vec<Row>, VisitReport) {
    let mut found = Vec::new();
    let report = loader
        .visit_with_report(EntryType::Leaves, |entry| {
            let metadata = entry.metadata.unwrap();
            // 2004-02-29 12:34:56 in all of them.
            assert_eq!(
                metadata.modified.map(|time| time.seconds),
                Some(1_078_058_096)
            );
            let path = entry.path.strip_prefix(root).unwrap();
            found.push((
                path.replace('\\', "/").trim_start_matches('/').to_string(),
                entry.data.len(),
                fnv1a(entry.data),
                metadata.compression_method.clone().unwrap(),
            ));
            Ok(VisitAction::Continue)
        })
        .unwrap();
    found.sort();
    (found, report)
}

#[test]
fn members_match_the_manifest() {
    let fixtures = manifest();
    assert_eq!(fixtures.len(), 11);
    for (fixture, mut expected) in fixtures {
        let path = format!("{DIR}/{fixture}");
        let data = std::fs::read(&path).unwrap();
        for name in [fixture.as_str(), "no-extension"] {
            assert_eq!(
                detect_format(name, Some(&data)),
                Some(ContainerFormat::InnoSetup),
                "{fixture}"
            );
        }
        let (found, report) = members(Loader::from_path(&path), &path);
        expected.sort();
        assert_eq!(found, expected, "{fixture}");

        let reported = REPORTED
            .iter()
            .find(|(name, _)| *name == fixture)
            .map_or(&[][..], |(_, messages)| messages);
        assert_eq!(report.diagnostics.len(), reported.len(), "{fixture}");
        for (diagnostic, message) in report.diagnostics.iter().zip(reported) {
            assert_eq!(
                diagnostic.code,
                TraversalDiagnosticCode::ContainerEntriesSkipped
            );
            assert!(
                diagnostic.message.contains(message),
                "{fixture}: {diagnostic:?}"
            );
        }
    }
}

#[test]
fn slices_are_read_with_their_installer() {
    let directory = tempfile::tempdir().unwrap();
    let fixtures = manifest();
    for (set, sources) in [
        ("lzma-4.2.6.exe", 5),
        ("slices-1.2.10.exe", 4),
        ("external-7.2.0-0.bin", 4),
        ("is/SETUP.0", 2),
        ("i108/SETUP.0", 2),
        ("i109/SETUP.EXE", 3),
    ] {
        let root = directory.path().join(set.replace('/', "-"));
        std::fs::create_dir(&root).unwrap();
        let (from, start) = match set.split_once('/') {
            Some((folder, _)) => (format!("{DIR}/{folder}"), "SETUP"),
            None => (
                DIR.to_string(),
                set.trim_end_matches(".exe").trim_end_matches("-0.bin"),
            ),
        };
        let mut copied = 0;
        for file in std::fs::read_dir(from).unwrap() {
            let file = file.unwrap();
            if file.file_name().to_str().unwrap().starts_with(start) {
                std::fs::copy(file.path(), root.join(file.file_name())).unwrap();
                copied += 1;
            }
        }
        assert_eq!(copied, sources, "{set}");

        // Nothing of the set is listed on its own.
        let root = root.to_str().unwrap();
        let (mut found, _) = members(Loader::from_path(root), root);
        let name = set.rsplit('/').next().unwrap();
        for row in &mut found {
            row.0 = row.0.strip_prefix(&format!("{name}/")).unwrap().to_string();
        }
        found.sort();
        let mut expected = fixtures[set].clone();
        expected.sort();
        assert_eq!(found, expected, "{set}");
    }
}

#[test]
fn a_missing_slice_costs_only_its_files() {
    let directory = tempfile::tempdir().unwrap();
    for name in ["lzma-4.2.6.exe", "lzma-4.2.6-1.bin", "lzma-4.2.6-2.bin"] {
        std::fs::copy(format!("{DIR}/{name}"), directory.path().join(name)).unwrap();
    }
    let path = directory.path().join("lzma-4.2.6.exe");
    let path = path.to_str().unwrap();
    let (found, report) = members(Loader::from_path(path), path);
    let names: Vec<_> = found.iter().map(|row| row.0.as_str()).collect();
    assert_eq!(names, ["app/program.exe", "app/Пример.txt"]);
    let [diagnostic] = &report.diagnostics[..] else {
        panic!("{:?}", report.diagnostics);
    };
    assert!(
        diagnostic
            .message
            .contains("missing files of the set: 'lzma-4.2.6-3.bin'"),
        "{diagnostic:?}"
    );
}

#[test]
fn times_are_utc_only_where_the_installer_says_so() {
    for (fixture, local) in [
        ("zlib-1.2.5.exe", true),
        ("win16-1.2.10.exe", true),
        ("bzip2-3.0.5.exe", true),
        ("lzma2-5.6.0-unicode.exe", false),
    ] {
        Loader::from_path(format!("{DIR}/{fixture}"))
            .visit(EntryType::Leaves, |entry| {
                let expected = Timestamp {
                    seconds: 1_078_058_096,
                    local,
                };
                let modified = entry.metadata.and_then(|metadata| metadata.modified);
                assert_eq!(modified, Some(expected), "{fixture}");
                Ok(VisitAction::Continue)
            })
            .unwrap();
    }
}
