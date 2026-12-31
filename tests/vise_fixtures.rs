//! Synthetic Installer VISE archives read through the public API, compared
//! with sizes and FNV-1a 64 hashes of the data they were made from.
#![cfg(feature = "macintosh")]

use unretro::{ContainerFormat, EntryType, Loader, VisitAction, VisitReport};

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/testdata/vise");
const MANIFEST: &str = include_str!("../testdata/vise/manifest.tsv");

type Rows = Vec<(String, usize, u64)>;

fn fnv1a64(data: &[u8]) -> u64 {
    data.iter().fold(0xcbf2_9ce4_8422_2325, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

fn expected(archive: &str) -> Rows {
    let rows = MANIFEST.lines().filter_map(|line| {
        let fields: Vec<_> = line.split('\t').collect();
        let &[name, path, size, hash] = fields.as_slice() else {
            return None;
        };
        (name == archive).then(|| {
            let hash = u64::from_str_radix(hash, 16).unwrap();
            (path.to_string(), size.parse().unwrap(), hash)
        })
    });
    let rows: Rows = rows.collect();
    assert!(!rows.is_empty(), "{archive} is not in the manifest");
    rows
}

// The entries below `root`, and the report.
fn entries(loader: Loader, root: &str, depth: u32) -> (Rows, VisitReport) {
    let mut found = Vec::new();
    let report = loader
        .with_max_depth(depth)
        .visit_with_report(EntryType::All, |entry| {
            let path = entry.path.strip_prefix(root).unwrap();
            found.push((
                path.replace('\\', "/").trim_start_matches('/').to_string(),
                entry.data.len(),
                fnv1a64(entry.data),
            ));
            Ok(VisitAction::Continue)
        })
        .expect("visitor does not fail");
    (found, report)
}

fn read(archive: &str) -> (Rows, VisitReport) {
    let path = format!("{FIXTURES}/{archive}");
    let (found, report) = entries(Loader::from_path(&path), &path, 1);
    assert_eq!(report.root_format, Some(ContainerFormat::InstallerVise));
    (found, report)
}

fn messages(report: &VisitReport) -> Vec<&str> {
    let diagnostics = report.diagnostics.iter();
    diagnostics.map(|d| d.message.as_str()).collect()
}

#[test]
fn archives_match_their_sources() {
    for archive in [
        "long-names.vis",
        "split/Install",
        "solid.vct",
        "version2.vct",
        "Index.1",
    ] {
        let (found, report) = read(archive);
        assert_eq!(found, expected(archive), "{archive}");
        assert_eq!(messages(&report), [""; 0], "{archive}");
        assert!(report.empty_directories.is_empty());
    }
}

#[test]
fn files_outside_the_archive_and_empty_folders_are_reported() {
    let (found, report) = read("plain.vis");
    assert_eq!(found, expected("plain.vis"));
    let messages = messages(&report);
    assert_eq!(messages.len(), 1);
    assert!(messages[0].ends_with("outside the archive, namely 'Docs/On the CD'"));
    let empty = format!("{FIXTURES}/plain.vis/Nothing in here");
    assert_eq!(report.empty_directories, [empty]);
}

#[test]
fn metadata_is_kept() {
    let mut seen = 0;
    Loader::from_path(format!("{FIXTURES}/solid.vct"))
        .with_max_depth(1)
        .visit(EntryType::All, |entry| {
            if let Some(metadata) = entry.metadata {
                assert_eq!(metadata.type_code, Some(*b"TEXT"));
                assert_eq!(metadata.creator_code, Some(*b"ttxt"));
                assert_eq!(metadata.finder_flags, Some(0x100));
                assert_eq!(metadata.compression_method.as_deref(), Some("lz77+huff"));
                assert!(metadata.created.is_some() && metadata.created != metadata.modified);
                seen += 1;
            }
            Ok(VisitAction::Continue)
        })
        .unwrap();
    assert_eq!(seen, 2);
}

#[test]
fn a_missing_part_leaves_the_others_readable() {
    let path = format!("{FIXTURES}/split/Install");
    let data = std::fs::read(&path).unwrap();
    let (found, report) = entries(Loader::from_bytes(data, "Install"), "Install", 1);
    let all = expected("split/Install");
    assert!(!found.is_empty() && found.len() < all.len());
    assert!(all.starts_with(&found));
    let messages = messages(&report);
    assert_eq!(messages.len(), 1);
    assert!(messages[0].contains("part 2 to 3 of 3 is not available"));
}

// Without the first part, a later one is a file like any other.
#[test]
fn a_part_alone_is_no_archive() {
    let path = format!("{FIXTURES}/split/Segment.2");
    let data = std::fs::read(&path).unwrap();
    assert_eq!(unretro::detect_format(&path, Some(&data)), None);
    let folder = std::env::temp_dir().join(format!("unretro-vise-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("Segment.2"), &data).unwrap();
    let mut found = Vec::new();
    let report = Loader::from_path(&folder)
        .visit_with_report(EntryType::Leaves, |entry| {
            found.push(entry.data.len());
            Ok(VisitAction::Continue)
        })
        .unwrap();
    std::fs::remove_dir_all(&folder).unwrap();
    assert_eq!(found, [data.len()]);
    assert_eq!(messages(&report), [""; 0]);
}

// Later parts need no listing of their own.
#[cfg(feature = "dos")]
#[test]
fn a_folder_with_a_set_lists_it_once() {
    let folder = format!("{FIXTURES}/split");
    let (found, report) = entries(Loader::from_path(&folder), &folder, 2);
    let (tops, members): (Rows, Rows) = found
        .into_iter()
        .partition(|(path, ..)| !path.contains('/'));
    assert_eq!(tops.len(), 1);
    let expected = expected("split/Install").into_iter();
    let expected: Rows = expected
        .map(|(path, size, hash)| (format!("Install/{path}"), size, hash))
        .collect();
    assert_eq!(members, expected);
    assert_eq!(messages(&report), [""; 0]);
}

// The data of a Mac OS X bundle is in another folder than its table.
#[test]
fn a_bundle_is_read_through_its_application() {
    let path = "Demo.app/Contents/MacOSClassic/Demo";
    let (found, report) = read(path);
    assert_eq!(found, expected(path));
    assert_eq!(messages(&report), [""; 0]);
}

#[cfg(feature = "dos")]
#[test]
fn a_bundle_in_a_folder_is_listed_once() {
    let folder = format!("{FIXTURES}/Demo.app");
    let (found, report) = entries(Loader::from_path(&folder), &folder, 3);
    assert!(found[0].0.ends_with("MacOSClassic/Demo"), "{found:?}");
    assert!(found.iter().all(|(path, ..)| path.contains("MacOSClassic")));
    assert_eq!(messages(&report), [""; 0]);
}

// Other files of a set are not followed out of the folder, nor waited for.
#[cfg(unix)]
#[test]
fn parts_are_regular_files() {
    let folder = tempfile::tempdir().unwrap();
    let copy = |name: &str| {
        std::fs::copy(format!("{FIXTURES}/split/{name}"), folder.path().join(name)).unwrap();
    };
    copy("Install");
    copy("Segment.3");
    let install = folder.path().join("Install");
    let part = folder.path().join("Segment.2");
    let missing = || {
        let root = install.to_str().unwrap();
        let (found, report) = entries(Loader::from_path(&install), root, 1);
        assert!(found.len() < expected("split/Install").len());
        assert!(messages(&report)[0].contains("is not available"));
    };
    std::os::unix::fs::symlink(format!("{FIXTURES}/split/Segment.2"), &part).unwrap();
    missing();
    std::fs::remove_file(&part).unwrap();
    let made = std::process::Command::new("mkfifo").arg(&part).status();
    assert!(made.unwrap().success());
    missing();
}
