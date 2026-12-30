//! Every layout of NeXT and Apple installer packages, through the public API.
#![cfg(all(feature = "common", feature = "macintosh"))]

use std::collections::BTreeMap;
use unretro::{EntryType, Loader, VisitAction};

const BUNDLES: &[u8] = include_bytes!("../testdata/pkg/bundles.tar.gz");
const FLAT: &[u8] = include_bytes!("../testdata/pkg/flat.pkg");

type Files = BTreeMap<String, Vec<u8>>;

fn listing(loader: Loader) -> Files {
    let mut files = Files::new();
    let report = loader
        .visit_with_report(EntryType::Leaves, |e| {
            files.insert(e.path.replace("/./", "/"), e.data.to_vec());
            Ok(VisitAction::Continue)
        })
        .unwrap();
    assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
    files
}

fn readme() -> Vec<u8> {
    (0..400)
        .flat_map(|i| format!("line {i}\n").into_bytes())
        .collect()
}

#[track_caller]
fn assert_payload(files: &Files, at: &str) {
    assert_eq!(files.get(&format!("{at}/App")).unwrap(), b"app data\n");
    assert_eq!(files.get(&format!("{at}/docs/readme")), Some(&readme()));
}

#[test]
fn package_folders() {
    let files = listing(Loader::from_bytes(BUNDLES.to_vec(), "b.tar.gz"));
    for payload in [
        "Next.pkg/Next.tar.Z/Next.tar",
        "Cheetah.pkg/Cheetah.pax.gz/Cheetah.pax",
        "Jaguar.pkg/Contents/Resources/Jaguar.pax.gz/Jaguar.pax",
        "Leopard.pkg/Contents/Archive.pax.gz/Archive.pax",
        "Plain.pkg/Contents/Archive.pax",
        "Meta.mpkg/Contents/Packages/Part.pkg/Contents/Archive.pax.gz/Archive.pax",
    ] {
        assert_payload(&files, &format!("b.tar.gz/b.tar/{payload}"));
    }
    let deep = format!(
        "b.tar.gz/b.tar/Next.pkg/Next.tar.Z/Next.tar/docs/{}/deep",
        "n".repeat(120)
    );
    assert_eq!(files[&deep], b"deep\n");
}

#[test]
fn flat_packages() {
    let files = listing(Loader::from_bytes(FLAT.to_vec(), "f.pkg"));
    assert_payload(&files, "f.pkg/legacy.pkg/Payload/Payload");
    assert_payload(
        &files,
        "f.pkg/large.pkg/LargeSegmentedPayload/LargeSegmentedPayload",
    );
    assert!(files.contains_key("f.pkg/large.pkg/Scripts/Scripts/postinstall"));
    assert!(files.contains_key("f.pkg/Distribution"));
}

#[cfg(feature = "dos")]
mod split {
    use super::*;

    fn parts() -> [Vec<u8>; 2] {
        let mut parts = [Vec::new(), Vec::new()];
        Loader::from_bytes(BUNDLES.to_vec(), "b.tar.gz")
            .with_max_depth(2)
            .visit(EntryType::All, |e| {
                for (part, number) in parts.iter_mut().zip(1..) {
                    if e.path.ends_with(&format!("/Split.tar.Z.{number}")) {
                        *part = e.data.to_vec();
                    }
                }
                Ok(VisitAction::Continue)
            })
            .unwrap();
        assert_eq!(parts.each_ref().map(Vec::len), [1000, 277]);
        parts
    }

    #[test]
    fn parts_in_one_folder_are_joined() {
        let files = listing(Loader::from_bytes(BUNDLES.to_vec(), "b.tar.gz"));
        assert_payload(&files, "b.tar.gz/b.tar/Split.pkg/Split.tar.Z.1/Split.tar");
        assert!(!files.keys().any(|path| path.ends_with(".Z.2")));

        let dir = tempfile::tempdir().unwrap();
        for (part, number) in parts().iter().zip(1..) {
            std::fs::write(dir.path().join(format!("S.tar.Z.{number}")), part).unwrap();
        }
        let first = dir.path().join("S.tar.Z.1");
        let opened = first.to_str().unwrap();
        assert_payload(
            &listing(Loader::from_path(&first)),
            &format!("{opened}/S.tar"),
        );
        assert_payload(
            &listing(Loader::from_path(dir.path())),
            &format!("{opened}/S.tar"),
        );
    }

    #[test]
    fn a_first_part_alone_yields_its_complete_files() {
        let [first, _] = parts();
        let mut names = Vec::new();
        let report = Loader::from_bytes(first.clone(), "S.tar.Z.1")
            .visit_with_report(EntryType::Leaves, |e| {
                names.push(e.path.to_owned());
                Ok(VisitAction::Continue)
            })
            .unwrap();
        assert!(names.contains(&"S.tar.Z.1/S.tar/./App".to_owned()));
        assert!(!report.diagnostics.is_empty());

        #[cfg(feature = "edit")]
        {
            let error = Loader::from_bytes(first, "S.tar.Z.1").edit().err().unwrap();
            assert!(error.to_string().contains("split"), "{error}");
        }
    }
}
