//! pbzx payloads of macOS installer packages, through the public API.
#![cfg(all(feature = "common", feature = "macintosh"))]

use unretro::{ContainerFormat, EntryType, Loader, VisitAction};

const PAYLOAD: &[u8] = include_bytes!("../testdata/pbzx/payload.pbzx");

fn listing(data: &[u8], name: &str) -> Vec<(String, Vec<u8>)> {
    let mut files = Vec::new();
    let report = Loader::from_bytes(data.to_vec(), name)
        .visit_with_report(EntryType::Leaves, |e| {
            files.push((e.path.to_owned(), e.data.to_vec()));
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

#[test]
fn a_payload_opens_down_to_its_files() {
    assert_eq!(
        unretro::detect_format("Payload", Some(PAYLOAD)),
        Some(ContainerFormat::Pbzx)
    );
    assert!(!ContainerFormat::Pbzx.is_multi_file());
    let files = listing(PAYLOAD, "Payload");
    for (path, data) in [
        ("Payload/Payload/./App", b"app data\n".to_vec()),
        ("Payload/Payload/./docs/readme", readme()),
    ] {
        assert!(files.contains(&(path.to_owned(), data)), "{path}");
    }
}

// The same files whether or not the payload is delivered as an entry as well.
#[test]
fn a_payload_is_the_same_as_a_whole_and_in_pieces() {
    const BLOCKS: &[u8] = include_bytes!("../testdata/pbzx/blocks.pbzx");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Payload");
    for data in [PAYLOAD, BLOCKS] {
        std::fs::write(&path, data).unwrap();
        for depth in 0..4 {
            let visit = |types, filter: Option<&str>| {
                let mut files = Vec::new();
                let mut loader = Loader::from_bytes(data.to_vec(), "Payload").with_max_depth(depth);
                if let Some(filter) = filter {
                    let path = path.to_str().unwrap();
                    loader =
                        Loader::from_virtual_path(format!("{path}/{filter}")).with_max_depth(depth);
                }
                let report = loader
                    .visit_with_report(types, |e| {
                        if e.container_format.is_none() {
                            files.push((e.path.to_owned(), e.data.to_vec()));
                        }
                        Ok(VisitAction::Continue)
                    })
                    .unwrap();
                files.sort();
                (files, report.empty_directories, report.diagnostics)
            };
            for filter in [None, Some("elsewhere")] {
                let whole = visit(EntryType::All, filter);
                assert_eq!(
                    visit(EntryType::Leaves, filter),
                    whole,
                    "{depth} {filter:?}"
                );
                if data == PAYLOAD {
                    assert_eq!(whole.0.is_empty(), depth < 2 || filter.is_some());
                }
            }
        }
    }
}

#[cfg(feature = "edit")]
#[test]
fn a_package_with_such_a_payload_is_read_and_the_payload_kept() {
    let empty = include_bytes!("../testdata/xar/none.xar");
    let mut tx = Loader::from_bytes(empty.to_vec(), "a.pkg").edit().unwrap();
    tx.add("part.pkg/Payload", PAYLOAD).unwrap();
    let package = tx.commit_bytes().unwrap();
    let path = "a.pkg/part.pkg/Payload/Payload/./docs/readme";
    assert!(listing(&package, "a.pkg").contains(&(path.to_owned(), readme())));

    let mut tx = Loader::from_bytes(package, "a.pkg").edit().unwrap();
    // There is no writer.
    assert!(tx.container("part.pkg/Payload").is_err());
    assert_eq!(tx.read("part.pkg/Payload").unwrap(), PAYLOAD);
    tx.replace("App", b"new".as_slice()).unwrap();
    let package = tx.commit_bytes().unwrap();
    assert!(listing(&package, "a.pkg").contains(&(path.to_owned(), readme())));
}
