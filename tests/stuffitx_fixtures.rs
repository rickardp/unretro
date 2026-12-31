//! `StuffIt X` archives read through the public API: the synthetic fixtures in
//! `testdata/stuffitx/` and those made with `StuffIt`. Expected sizes and hashes
//! are those of the data they were made from, not of what this crate decoded.
#![cfg(all(feature = "std", feature = "macintosh"))]

use std::path::{Path, PathBuf};

use unretro::{
    ContainerFormat, EntryType, Loader, Metadata, Timestamp, TraversalDiagnosticCode, VisitAction,
    VisitReport,
};

fn fnv1a64(data: &[u8]) -> u64 {
    data.iter().fold(0xcbf2_9ce4_8422_2325, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/stuffitx")
}

type Row = (String, usize, u64);

fn manifest(archive: &str) -> Vec<Row> {
    let text = std::fs::read_to_string(fixtures().join("manifest.tsv")).unwrap();
    text.lines()
        .skip(1)
        .filter_map(|line| {
            let fields: Vec<&str> = line.split('\t').collect();
            let [name, path, size, hash] = fields[..] else {
                panic!("bad manifest line {line:?}");
            };
            let hash = u64::from_str_radix(hash, 16).unwrap();
            (name == archive).then(|| (path.to_string(), size.parse().unwrap(), hash))
        })
        .collect()
}

fn visit(loader: Loader, prefix: &str) -> (Vec<(Row, Metadata)>, VisitReport) {
    let prefix = prefix.replace('\\', "/");
    let mut found = Vec::new();
    let report = loader
        .with_max_depth(1)
        .visit_with_report(EntryType::All, |entry| {
            let path = entry.path.replace('\\', "/");
            let path = path.strip_prefix(&prefix).unwrap();
            found.push((
                (
                    path.trim_start_matches('/').to_string(),
                    entry.data.len(),
                    fnv1a64(entry.data),
                ),
                entry.metadata.cloned().unwrap_or_default(),
            ));
            Ok(VisitAction::Continue)
        })
        .unwrap();
    (found, report)
}

fn read(archive: &str) -> (Vec<(Row, Metadata)>, VisitReport) {
    let path = fixtures().join(archive);
    visit(Loader::from_path(&path), &path.display().to_string())
}

fn rows(found: &[(Row, Metadata)]) -> Vec<Row> {
    found.iter().map(|(row, _)| row.clone()).collect()
}

#[test]
fn archives_match_the_manifest() {
    for archive in [
        "solid.sitx",
        "sections.sitx",
        "program.exe",
        "mac9.sitx",
        "win2010-compatible.sitx",
        "win2010-basic.sitx",
    ] {
        let (found, report) = read(archive);
        assert_eq!(report.root_format, Some(ContainerFormat::StuffItX));
        assert!(report.diagnostics.is_empty(), "{archive}: {report:?}");
        assert_eq!(rows(&found), manifest(archive), "{archive}");
    }
}

#[test]
fn unsupported_members_are_named() {
    for (archive, reason) in [
        ("win2009.sitx", "unsupported: JPEG recompression"),
        ("win2009-aes.sitx", "encrypted (AES)"),
    ] {
        let (found, report) = read(archive);
        assert_eq!(rows(&found), manifest(archive), "{archive}");
        let [diagnostic] = &report.diagnostics[..] else {
            panic!("{report:?}");
        };
        assert_eq!(
            diagnostic.code,
            TraversalDiagnosticCode::ContainerEntriesSkipped
        );
        assert!(diagnostic.message.contains("sources/testfile.jpg"));
        assert!(diagnostic.message.contains(reason), "{diagnostic:?}");
    }
}

#[test]
fn metadata_and_empty_folders_are_reported() {
    let (found, report) = read("solid.sitx");
    let [empty] = &report.empty_directories[..] else {
        panic!("{report:?}");
    };
    assert!(empty.ends_with("solid.sitx/Folder/Empty"));
    let metadata = |name: &str| {
        let member = found.iter().find(|((path, ..), _)| path == name);
        &member.unwrap().1
    };
    let first = metadata("Folder/Read me");
    assert_eq!(first.type_code, Some(*b"TEXT"));
    assert_eq!(first.creator_code, Some(*b"ttxt"));
    assert_eq!(first.finder_flags, Some(0x0100));
    assert_eq!(first.modified, Some(Timestamp::utc(1_100_000_000)));
    assert_eq!(first.created, Some(Timestamp::utc(1_050_000_000)));
    assert_eq!(first.mode.as_deref(), Some("-rw-r--r--"));
    assert_eq!(first.compression_method.as_deref(), Some("stored"));
    let second = metadata("Copy");
    assert_eq!(second.type_code, None);
    assert_eq!(second.created, None);
    assert_eq!(second.mode.as_deref(), Some("-rw-rw-rw-"));
}

#[test]
fn damage_leaves_out_only_what_it_hits() {
    let whole = std::fs::read(fixtures().join("solid.sitx")).unwrap();
    // The last bytes are in the stream of three of the files.
    let mut damaged = whole.clone();
    let at = damaged.len() - 40;
    damaged[at] ^= 1;
    for data in [damaged, whole[..whole.len() - 40].to_vec()] {
        let (found, report) = visit(Loader::from_bytes(data, "x"), "x");
        assert_eq!(rows(&found), manifest("solid.sitx")[4..]);
        let [diagnostic] = &report.diagnostics[..] else {
            panic!("{report:?}");
        };
        assert_eq!(
            diagnostic.code,
            TraversalDiagnosticCode::ContainerEntriesSkipped
        );
    }
}
