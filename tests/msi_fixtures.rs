//! Windows Installer packages: the synthetic fixtures in `testdata/msi/`.
//!
//! Expected paths and contents come from the script that made the packages,
//! not from this crate; see the README there.
#![cfg(all(feature = "std", feature = "dos"))]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use unretro::{
    ContainerFormat, EntryType, Loader, Timestamp, VisitAction, VisitReport, detect_format,
};

fn fnv1a(data: &[u8]) -> u64 {
    data.iter().fold(0xcbf2_9ce4_8422_2325, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

type Row = (String, usize, u64);

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("testdata/msi")
        .join(name)
}

fn manifest() -> BTreeMap<String, Vec<Row>> {
    let text = std::fs::read_to_string(fixture("manifest.tsv")).unwrap();
    let mut packages = BTreeMap::<String, Vec<Row>>::new();
    for line in text.lines().skip(1) {
        let fields: Vec<_> = line.split('\t').collect();
        let [package, path, size, hash] = fields[..] else {
            panic!("bad manifest line {line:?}");
        };
        packages.entry(package.to_string()).or_default().push((
            path.to_string(),
            size.parse().unwrap(),
            u64::from_str_radix(hash, 16).unwrap(),
        ));
    }
    packages
}

// Sorted rows; each checked to have a method, and those of cabinets a time.
fn listing(loader: Loader, prefix: &str) -> (Vec<Row>, VisitReport) {
    let prefix = format!("{}/", prefix.replace('\\', "/"));
    let mut rows = Vec::new();
    let report = loader
        .visit_with_report(EntryType::All, |entry| {
            let path = entry.path.replace('\\', "/");
            let path = path.strip_prefix(&prefix).unwrap().to_string();
            let metadata = entry.metadata.unwrap();
            let method = metadata.compression_method.as_deref().unwrap();
            // 2004-02-29 12:34:56, without a time zone.
            let written = Some(Timestamp::local(1_078_058_096));
            let is_plain = path.starts_with("_Package/") || path.ends_with("loose file.txt");
            if is_plain {
                assert_eq!((method, metadata.modified), ("stored", None), "{path}");
            } else {
                assert!(matches!(method, "stored" | "mszip"), "{path}");
                assert_eq!(metadata.modified, written, "{path}");
            }
            rows.push((path, entry.data.len(), fnv1a(entry.data)));
            Ok(VisitAction::Continue)
        })
        .unwrap();
    rows.sort();
    (rows, report)
}

fn members(name: &str) -> (Vec<Row>, VisitReport) {
    let path = fixture(name);
    let prefix = path.display().to_string();
    listing(Loader::from_path(path).with_max_depth(1), &prefix)
}

#[test]
fn packages_match_the_manifest() {
    let packages = manifest();
    assert_eq!(packages.len(), 4);
    for (package, mut expected) in packages {
        let data = std::fs::read(fixture(&package)).unwrap();
        for name in [package.as_str(), "no-extension"] {
            assert_eq!(detect_format(name, Some(&data)), Some(ContainerFormat::Msi));
        }
        expected.sort();
        let (found, report) = members(&package);
        assert_eq!(report.root_format, Some(ContainerFormat::Msi));
        assert_eq!(found, expected, "{package}");
        let messages: Vec<_> = report.diagnostics.iter().map(|d| &d.message).collect();
        if package == "package.msi" {
            // `gone.txt` is in no cabinet and not beside the package.
            assert_eq!(
                messages,
                ["Windows Installer package: files stored outside the package: 1"]
            );
        } else {
            assert!(messages.is_empty(), "{package}: {messages:?}");
        }
    }
}

#[test]
fn a_package_without_its_companions() {
    let data = std::fs::read(fixture("package.msi")).unwrap();
    let (found, report) = listing(Loader::from_bytes(data, "a.msi").with_max_depth(1), "a.msi");
    let mut expected = manifest().remove("package.msi").unwrap();
    expected.retain(|(path, ..)| {
        !["extra data.txt", "common.txt", "loose file.txt"]
            .iter()
            .any(|name| path.ends_with(name))
    });
    expected.sort();
    assert_eq!(found, expected);
    let [diagnostic] = &report.diagnostics[..] else {
        panic!("{report:?}");
    };
    assert_eq!(
        diagnostic.message,
        "Windows Installer package: cabinets not available: 'EXTRA.cab'; \
         files stored outside the package: 2; \
         files in cabinets that are not available: 2"
    );
}

#[test]
fn a_virtual_path_leads_to_one_file() {
    let path = fixture("module.msm").join("Windows/System32/Drivers/driver file.sys");
    let mut found = Vec::new();
    Loader::from_virtual_path(path.display().to_string())
        .visit(EntryType::All, |entry| {
            found.push(entry.data.len());
            Ok(VisitAction::Continue)
        })
        .unwrap();
    assert_eq!(found, [720]);
}

// Cut or altered copies: any outcome but a panic will do.
#[test]
fn damaged_packages_are_survived() {
    for package in manifest().into_keys() {
        let good = std::fs::read(fixture(&package)).unwrap();
        let read = |data: Vec<u8>| {
            let _ = Loader::from_bytes(data, "a.msi")
                .visit_with_report(EntryType::All, |_| Ok(VisitAction::Continue));
        };
        for len in (0..good.len()).step_by(509) {
            read(good[..len].to_vec());
        }
        for at in (0..good.len()).step_by(61) {
            let mut bad = good.clone();
            bad[at] ^= 0x41;
            read(bad);
        }
    }
}
