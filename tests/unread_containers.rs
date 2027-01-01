//! Nested containers that cannot be read are kept as the files they are.
#![cfg(all(feature = "std", feature = "full"))]

use std::collections::BTreeMap;
use std::io::{Cursor, Write};
use std::path::Path;
use std::process::{Command, Output};

use tempfile::TempDir;
use unretro::{EntryType, Loader, VisitAction, VisitReport};

type Files = BTreeMap<String, Vec<u8>>;

fn fixture(name: &str) -> Vec<u8> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata");
    std::fs::read(root.join(name)).unwrap()
}

/// Names ending in a slash are folders.
fn zip(members: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Stored)
        .unix_permissions(0o751);
    for (name, data) in members {
        if name.ends_with('/') {
            writer.add_directory(*name, options).unwrap();
        } else {
            writer.start_file(*name, options).unwrap();
            writer.write_all(data).unwrap();
        }
    }
    writer.finish().unwrap().into_inner()
}

struct Extraction {
    dir: TempDir,
    output: Output,
}

impl Extraction {
    fn of(archive: &[u8], args: &[&str]) -> Self {
        Self::below(archive, "", args)
    }

    fn below(archive: &[u8], target: &str, args: &[&str]) -> Self {
        let dir = TempDir::new().unwrap();
        std::fs::write(dir.path().join("a.zip"), archive).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_unretro"))
            .args(["-x", "-f", &format!("a.zip{target}"), "-C", "out"])
            .args(args)
            .current_dir(dir.path())
            .output()
            .unwrap();
        Self { dir, output }
    }

    fn errors(&self) -> String {
        String::from_utf8_lossy(&self.output.stderr).into_owned()
    }

    fn files(&self) -> Files {
        fn add(folder: &Path, prefix: &str, files: &mut Files) {
            for entry in std::fs::read_dir(folder).unwrap() {
                let entry = entry.unwrap();
                let name = format!("{prefix}{}", entry.file_name().to_str().unwrap());
                if entry.path().is_dir() {
                    add(&entry.path(), &format!("{name}/"), files);
                } else {
                    files.insert(name, std::fs::read(entry.path()).unwrap());
                }
            }
        }
        let mut files = Files::new();
        add(&self.dir.path().join("out"), "", &mut files);
        files
    }
}

fn expected(files: &[(&str, &[u8])]) -> Files {
    files
        .iter()
        .map(|(name, data)| (name.to_string(), data.to_vec()))
        .collect()
}

fn leaves(loader: Loader) -> (Vec<(String, Vec<u8>, bool)>, VisitReport) {
    let mut found = Vec::new();
    let report = loader
        .visit_with_report(EntryType::Leaves, |entry| {
            let is_container = entry.container_format.is_some();
            found.push((entry.path.to_string(), entry.data.to_vec(), is_container));
            Ok(VisitAction::Continue)
        })
        .unwrap();
    (found, report)
}

#[test]
fn containers_that_give_nothing_are_extracted_whole() {
    let headers = fixture("7z/encrypted-headers.7z");
    // Opens, but everything in it is encrypted.
    let password = fixture("7z/encrypted-unicode-password.7z");
    let dms = fixture("dms/encrypted.dms");
    let some = fixture("7z/encrypted-some.7z");
    let damaged = [b"Rar!\x1a\x07\x01\x00".as_slice(), &[0x55; 60]].concat();
    let good = zip(&[("text", b"good")]);
    let empty = zip(&[]);
    let inner = zip(&[("x.7z", &headers)]);
    let archive = zip(&[
        ("d/headers.7z", &headers),
        ("d/password.7z", &password),
        ("d/disk.dms", &dms),
        ("d/damaged.rar", &damaged),
        ("e/damaged.rar", &damaged),
        ("d/some.7z", &some),
        ("d/empty.zip", &empty),
        ("d/good.zip", &good),
        ("d/inner.zip", &inner),
        ("d/last", b"last"),
    ]);

    let run = Extraction::of(&archive, &["--strip-components=1"]);
    assert!(run.output.status.success(), "{}", run.errors());
    let mut files = run.files();
    // Its readable files only.
    let partial: Vec<String> = files
        .keys()
        .filter(|name| name.starts_with("some.7z/"))
        .cloned()
        .collect();
    assert!(!partial.is_empty());
    for name in partial {
        files.remove(&name);
    }
    assert_eq!(
        files,
        expected(&[
            ("headers.7z", &headers),
            ("password.7z", &password),
            ("disk.dms", &dms),
            ("damaged.rar", &damaged),
            ("damaged.2.rar", &damaged),
            ("good.zip/text", b"good"),
            ("inner.zip/x.7z", &headers),
            ("last", b"last"),
        ])
    );
    let errors = run.errors();
    assert!(errors.contains("7 recoverable issue(s)"), "{errors}");
    assert!(errors.contains("... and 2 more"), "{errors}");
    assert!(!errors.contains("e/damaged.rar"), "{errors}");

    let run = Extraction::of(&archive, &["--verbose"]);
    let errors = run.errors();
    assert!(errors.contains("e/damaged.rar"), "{errors}");
    assert!(!errors.contains(" more"), "{errors}");
}

#[test]
fn leaves_include_containers_that_give_nothing() {
    let headers = fixture("7z/encrypted-headers.7z");
    let dms = fixture("dms/encrypted.dms");
    let archive = zip(&[
        ("headers.7z", &headers),
        ("disk.dms", &dms),
        ("empty.zip", &zip(&[])),
        ("good.zip", &zip(&[("text", b"good")])),
    ]);
    let (found, report) = leaves(Loader::from_bytes(archive.clone(), "a.zip"));
    assert_eq!(
        found,
        [
            ("a.zip/disk.dms".to_string(), dms, true),
            ("a.zip/good.zip/text".to_string(), b"good".to_vec(), false),
            ("a.zip/headers.7z".to_string(), headers, true),
        ]
    );
    assert_eq!(report.diagnostics.len(), 2);
    assert_eq!(report.visited_entries, 3);

    // By default `All` gives each container once, with its data.
    let mut names = Vec::new();
    Loader::from_bytes(archive, "a.zip")
        .visit(EntryType::All, |entry| {
            names.push(entry.path.to_string());
            Ok(VisitAction::Continue)
        })
        .unwrap();
    assert_eq!(names.len(), 5, "{names:?}");
}

#[test]
fn a_path_below_an_unreadable_container_does_not_match_it() {
    let headers = fixture("7z/encrypted-headers.7z");
    let archive = zip(&[("x.7z", &headers), ("y", b"y")]);
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("a.zip");
    std::fs::write(&path, &archive).unwrap();
    let path = path.to_str().unwrap();
    let (found, _) = leaves(Loader::from_virtual_path(format!("{path}/x.7z/file")));
    assert!(found.is_empty());
    let (found, _) = leaves(Loader::from_virtual_path(format!("{path}/x.7z")));
    assert_eq!(found.len(), 1);

    let run = Extraction::below(&archive, "/x.7z", &[]);
    assert_eq!(run.files(), expected(&[("x.7z", &headers)]));
}

#[test]
fn containers_below_the_maximum_depth_are_extracted_whole() {
    let mut archive = zip(&[("text", b"deep")]);
    let innermost = archive.clone();
    for _ in 0..32 {
        archive = zip(&[("z", &archive)]);
    }
    let files = Extraction::of(&archive, &[]).files();
    assert_eq!(files, expected(&[(&["z"; 32].join("/"), &innermost)]));
}

#[test]
fn every_file_of_an_unreadable_set_is_extracted() {
    // Compact Pro segments, of which the last one holds the damaged index.
    let segment = |number: u8, offset: u32, data: &[u8]| {
        let mut segment = vec![1, number, 0x12, 0x34];
        segment.extend(offset.to_be_bytes());
        segment.extend(data);
        segment
    };
    let first = segment(1, 0, &[1; 200]);
    let last = segment(2, 300, &[2; 200]);
    let parts: &[(&str, &[u8])] = &[("image.cpt.#1", &first), ("image.cpt.#2", &last)];
    assert_eq!(Extraction::of(&zip(parts), &[]).files(), expected(parts));

    // ARJ volumes in which all files are damaged.
    let names = ["split.arj", "split.a01", "split.a02", "split.a03"];
    let mut volumes = names.map(|name| fixture(&format!("arj/{name}")));
    // In the first file of each volume, and in the last file of the third.
    for volume in &mut volumes {
        volume[122] ^= 0x55;
    }
    volumes[2][8000] ^= 0x55;
    let mut parts: Vec<(&str, &[u8])> = names
        .into_iter()
        .zip(volumes.iter().map(Vec::as_slice))
        .collect();
    assert_eq!(Extraction::of(&zip(&parts), &[]).files(), expected(&parts));

    // The set is read once only. In the second order the other volumes wait
    // for the first one.
    parts.sort();
    for order in [[3, 0, 1, 2], [0, 1, 2, 3]] {
        let members = order.map(|index| parts[index]);
        let (found, report) = leaves(Loader::from_bytes(zip(&members), "a.zip"));
        let found: Vec<(&str, &[u8])> = found
            .iter()
            .map(|(path, data, _)| (&path[6..], data.as_slice()))
            .collect();
        assert_eq!(found, [3, 0, 1, 2].map(|index| parts[index]));
        assert_eq!(report.diagnostics.len(), 1, "{:?}", report.diagnostics);
        assert_eq!(report.diagnostics[0].path, "a.zip/split.arj");
    }
}

/// Stored, with a checksum that does not match.
fn damaged_member(archive: &mut [u8], data: &[u8]) {
    let at = archive.windows(data.len()).position(|it| it == data);
    archive[at.unwrap()] ^= 1;
}

#[test]
fn empty_files_do_not_make_up_for_lost_ones() {
    let mut inner = zip(&[("empty", b""), ("lost", b"to be damaged")]);
    damaged_member(&mut inner, b"to be damaged");
    let hollow = zip(&[("empty", b"")]);
    let archive = zip(&[("x.zip", &inner), ("y.zip", &hollow)]);
    let run = Extraction::of(&archive, &[]);
    assert!(run.output.status.success(), "{}", run.errors());
    let files = [
        ("x.zip/empty", b"".as_slice()),
        ("x.2.zip", &inner),
        ("y.zip/empty", b""),
    ];
    assert_eq!(run.files(), expected(&files));
    let (found, _) = leaves(Loader::from_bytes(archive, "a.zip"));
    let paths: Vec<&str> = found.iter().map(|(path, ..)| &path[6..]).collect();
    assert_eq!(paths, ["x.zip/empty", "x.zip", "y.zip/empty"]);
}

#[test]
fn a_container_extracted_whole_makes_way_for_a_folder() {
    let damaged = [b"Rar!\x1a\x07\x01\x00".as_slice(), &[0x55; 60]].concat();
    let good = zip(&[("text", b"good")]);
    let archive = zip(&[
        ("1/a.rar", &damaged),
        ("2/a.rar", &good),
        ("2/a.rar/more/file", b"file"),
        ("3/a.rar", &damaged),
        ("4/b", &damaged),
        ("5/b/c", &damaged),
        ("6/b/c/file", b"file"),
        ("7/d", &damaged),
        ("7/d/", b""),
    ]);
    let run = Extraction::of(&archive, &["--strip-components=1"]);
    assert!(run.output.status.success(), "{}", run.errors());
    assert_eq!(
        run.files(),
        expected(&[
            ("a.rar/text", b"good"),
            ("a.rar/more/file", b"file"),
            ("a.2.rar", &damaged),
            ("a.3.rar", &damaged),
            ("b.2", &damaged),
            ("b/c.2", &damaged),
            ("b/c/file", b"file"),
            ("d.2", &damaged),
        ])
    );
    assert!(run.dir.path().join("out/d").is_dir());

    // One folder or two, as the file system has it.
    let archive = zip(&[("X.rar", &damaged), ("x.rar", &good)]);
    let run = Extraction::of(&archive, &[]);
    assert!(run.output.status.success(), "{}", run.errors());
    let files = run.files();
    assert_eq!(files["x.rar/text"], b"good");
    assert_eq!(files.len(), 2);
    assert!(files.values().any(|data| *data == damaged));
}

#[cfg(unix)]
#[test]
fn a_container_extracted_whole_keeps_its_mode() {
    use std::os::unix::fs::PermissionsExt;
    let archive = zip(&[("x.7z", &fixture("7z/encrypted-headers.7z"))]);
    let run = Extraction::of(&archive, &["--preserve-permissions"]);
    let metadata = std::fs::metadata(run.dir.path().join("out/x.7z")).unwrap();
    assert_eq!(metadata.permissions().mode() & 0o777, 0o751);
}
