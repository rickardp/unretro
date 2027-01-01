//! Empty ZIP and TAR folders in the command-line tool.
#![cfg(all(feature = "std", feature = "full"))]

use std::io::{Cursor, Write};
use std::path::Path;
use std::process::{Command, Output};

use serde_json::{Value, json};
use tempfile::TempDir;

/// Names ending in a slash are folders.
type Members<'a> = [(&'a str, &'a [u8])];

fn zip(members: &Members) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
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

fn tar(members: &Members) -> Vec<u8> {
    let mut builder = tar::Builder::new(Vec::new());
    for (name, data) in members {
        let mut header = tar::Header::new_ustar();
        header.set_entry_type(if name.ends_with('/') {
            tar::EntryType::Directory
        } else {
            tar::EntryType::Regular
        });
        header.set_size(data.len() as u64);
        header.set_mode(0o755);
        // `set_path` refuses `..`.
        header.as_ustar_mut().unwrap().name[..name.len()].copy_from_slice(name.as_bytes());
        header.set_cksum();
        builder.append(&header, *data).unwrap();
    }
    builder.into_inner().unwrap()
}

struct Case {
    dir: TempDir,
    name: &'static str,
}

impl Case {
    fn new(name: &'static str, archive: &[u8]) -> Self {
        let dir = TempDir::new().unwrap();
        std::fs::write(dir.path().join(name), archive).unwrap();
        std::fs::create_dir(dir.path().join("out")).unwrap();
        Self { dir, name }
    }

    fn both(members: &Members) -> [Self; 2] {
        [
            Self::new("a.zip", &zip(members)),
            Self::new("a.tar", &tar(members)),
        ]
    }

    fn out(&self) -> std::path::PathBuf {
        self.dir.path().join("out")
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_unretro"))
            .args(args)
            .current_dir(self.dir.path())
            .output()
            .unwrap()
    }

    /// Runs `x` into `out`; returns stdout and stderr.
    fn extract(&self, inner: &str, extra: &[&str]) -> (String, String) {
        let target = format!("{}{inner}", self.name);
        let mut args = vec!["xvf", &target, "-C", "out"];
        args.extend(extra);
        succeeded(&self.run(&args))
    }

    fn list(&self, format: &str, inner: &str) -> String {
        let target = format!("{}{inner}", self.name);
        let list = format!("--list={format}");
        let (stdout, stderr) = succeeded(&self.run(&[&list, "-f", &target]));
        assert_eq!(stderr, "");
        stdout
    }

    fn json(&self, inner: &str) -> Value {
        // The TAR writer sets a mode, the ZIP writer none.
        fn drop_metadata(node: &mut Value) {
            node.as_object_mut().unwrap().remove("metadata");
            if let Some(children) = node.get_mut("children") {
                children
                    .as_array_mut()
                    .unwrap()
                    .iter_mut()
                    .for_each(drop_metadata);
            }
        }
        let mut root = serde_json::from_str(&self.list("json", inner)).unwrap();
        drop_metadata(&mut root);
        root
    }

    /// Tree lines without the root line, whose size varies, and without modes.
    fn tree(&self, inner: &str) -> Vec<String> {
        let text = self.list("tree", inner);
        text.lines()
            .skip(1)
            .map(|line| {
                // The two archives store different modes.
                line.trim_end_matches(" [-rwxr-xr-x]")
                    .trim_end_matches(" [-rw-r--r--]")
                    .to_string()
            })
            .collect()
    }
}

fn succeeded(output: &Output) -> (String, String) {
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(output.status.success(), "{stdout}{stderr}");
    (stdout, stderr)
}

fn failed(output: &Output) -> String {
    assert_eq!(output.status.code(), Some(1));
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// Everything below `root`, sorted, folders with a trailing slash.
fn paths(root: &Path) -> Vec<String> {
    fn walk(dir: &Path, prefix: &str, out: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let path = format!("{prefix}{}", entry.file_name().to_str().unwrap());
            if entry.file_type().unwrap().is_dir() {
                walk(&entry.path(), &format!("{path}/"), out);
                out.push(format!("{path}/"));
            } else {
                out.push(path);
            }
        }
    }
    let mut out = Vec::new();
    walk(root, "", &mut out);
    out.sort();
    out
}

const MEMBERS: &Members = &[
    ("used/file", b"x"),
    ("hollow/", b""),
    ("used/deep/er/", b""),
];

#[test]
fn extraction_creates_empty_folders_every_time() {
    for case in Case::both(MEMBERS) {
        for _ in 0..2 {
            let (stdout, stderr) = case.extract("", &[]);
            assert_eq!(stderr, "");
            let mut printed: Vec<_> = stdout.lines().map(|l| l.replace('\\', "/")).collect();
            printed.sort();
            assert_eq!(printed, ["out/hollow", "out/used/deep/er", "out/used/file"]);
            assert_eq!(
                paths(&case.out()),
                [
                    "hollow/",
                    "used/",
                    "used/deep/",
                    "used/deep/er/",
                    "used/file"
                ]
            );
        }
    }
}

#[test]
fn extraction_without_an_output_option_uses_the_current_folder() {
    for case in Case::both(&[("hollow/", b"")]) {
        let (stdout, _) = succeeded(&case.run(&["xf", case.name]));
        assert_eq!(stdout, "");
        assert!(case.dir.path().join("hollow").is_dir());
    }
}

#[test]
fn nested_archives_keep_their_empty_folders() {
    let inner = zip(&[("kept/file", b"x"), ("hollow/", b"")]);
    for case in Case::both(&[("sub/in.zip", &inner)]) {
        case.extract("", &[]);
        assert!(case.out().join("sub/in.zip/hollow").is_dir());
    }
    for case in Case::both(&[("sub/in.zip", &inner)]) {
        case.extract("/sub/in.zip", &[]);
        assert_eq!(paths(&case.out()), ["hollow/", "kept/", "kept/file"]);
    }
}

#[test]
fn an_empty_folder_can_be_the_target() {
    for case in Case::both(MEMBERS) {
        case.extract("/hollow", &[]);
        case.extract("/used/deep/er", &[]);
        assert_eq!(paths(&case.out()), ["er/", "hollow/"]);
        case.extract("/used", &[]);
        assert_eq!(
            paths(&case.out()),
            ["deep/", "deep/er/", "er/", "file", "hollow/"]
        );
    }
}

#[test]
fn stripped_components_apply_to_empty_folders() {
    for case in Case::both(MEMBERS) {
        let (_, stderr) = case.extract("", &["--strip-components=1"]);
        assert_eq!(stderr, "");
        assert_eq!(paths(&case.out()), ["deep/", "deep/er/", "file"]);
    }
}

#[test]
fn a_parent_reference_in_a_folder_name_cannot_leave_the_output() {
    for case in Case::both(&[("../../escaped/", b""), ("fine/", b"")]) {
        case.extract("", &[]);
        assert!(case.out().join("fine").is_dir());
        let above = paths(case.dir.path());
        assert!(!above.contains(&"escaped/".to_string()), "{above:?}");
        assert!(!case.dir.path().parent().unwrap().join("escaped").exists());
    }
}

// The ZIP and TAR readers replace unsafe characters; a folder on disk above the
// archive can still have an unsafe name.
#[cfg(unix)]
#[test]
fn an_unsafe_folder_name_is_reported() {
    for case in Case::both(&[("hollow/", b"")]) {
        let source = case.dir.path().join("source");
        std::fs::create_dir_all(source.join("C:")).unwrap();
        let archive = case.dir.path().join(case.name);
        std::fs::copy(&archive, source.join("C:").join(case.name)).unwrap();
        std::fs::copy(&archive, source.join(case.name)).unwrap();
        let stderr = failed(&case.run(&["xf", "source", "-C", "out"]));
        assert!(stderr.contains("Error: 1 item(s) not written"), "{stderr}");
        assert!(stderr.contains("1 non-fatal issue(s)"), "{stderr}");
        assert!(
            stderr.contains("skipped unsafe entry path 'C:/"),
            "{stderr}"
        );
        assert!(case.out().join(case.name).join("hollow").is_dir());
        assert_eq!(paths(&case.out()).len(), 2);
    }
}

#[test]
fn a_file_in_the_way_is_kept_and_reported() {
    for case in Case::both(&[
        ("other", b"x"),
        ("name/", b""),
        ("up/below/", b""),
        ("z/", b""),
    ]) {
        std::fs::write(case.out().join("name"), b"kept").unwrap();
        std::fs::write(case.out().join("up"), b"kept").unwrap();
        let stderr = failed(&case.run(&["xf", case.name, "-C", "out"]));
        assert!(stderr.contains("Error: 2 item(s) not written"), "{stderr}");
        assert!(stderr.contains("2 non-fatal issue(s)"), "{stderr}");
        assert!(stderr.contains("skipped empty folder 'name'"), "{stderr}");
        assert!(
            stderr.contains("skipped empty folder 'up/below'"),
            "{stderr}"
        );
        assert_eq!(paths(&case.out()), ["name", "other", "up", "z/"]);
        for name in ["name", "up"] {
            assert_eq!(std::fs::read(case.out().join(name)).unwrap(), b"kept");
        }
    }
}

#[cfg(unix)]
#[test]
fn a_link_out_of_the_output_fails() {
    for link in ["link", "link/below"] {
        for case in Case::both(&[(&format!("{link}/"), b"")]) {
            let outside = case.dir.path().join("outside");
            std::fs::create_dir(&outside).unwrap();
            std::os::unix::fs::symlink("../outside", case.out().join("link")).unwrap();
            let output = case.run(&["xf", case.name, "-C", "out"]);
            assert_eq!(output.status.code(), Some(1));
            assert!(output.stderr.starts_with(b"Error: "));
            assert_eq!(paths(&outside), [""; 0]);
        }
    }
}

#[cfg(unix)]
#[test]
fn a_link_within_the_output_is_followed() {
    for case in Case::both(&[("link/", b""), ("link/below/", b"")]) {
        std::fs::create_dir(case.out().join("real")).unwrap();
        std::os::unix::fs::symlink("real", case.out().join("link")).unwrap();
        case.extract("", &[]);
        assert!(case.out().join("real/below").is_dir());
    }
}

#[test]
fn the_tree_shows_empty_folders_in_place() {
    let inner = zip(&[("kept/file", b"x"), ("not/kept/", b"")]);
    for case in Case::both(&[
        ("used/file", b"x"),
        ("used/in.zip", &inner),
        ("hollow/", b""),
        ("used/deep/er/", b""),
    ]) {
        let size = inner.len();
        assert_eq!(
            case.tree(""),
            [
                "├─ used/ - 0 B",
                "│  ├─ file - 1 B",
                &format!("│  ├─ in.zip/ - {size} B (ZIP)"),
                "│  │  ├─ kept/file - 1 B",
                "│  │  └─ not/kept/ - 0 B",
                "│  └─ deep/ - 0 B",
                "│     └─ er/ - 0 B",
                "└─ hollow/ - 0 B",
            ]
        );
        assert_eq!(case.tree("/hollow"), ["└─ hollow/ - 0 B"]);
    }
}

#[test]
fn json_shows_empty_folders_in_their_container() {
    let inner = zip(&[("kept/file", b"x"), ("not/kept/", b"")]);
    for case in Case::both(&[
        ("used/file", b"x"),
        ("used/in.zip", &inner),
        ("hollow/", b""),
        ("used/deep/er/", b""),
    ]) {
        assert_eq!(
            case.json("")["children"],
            json!([
                {"name": "file", "size": 1},
                {"name": "in.zip", "size": inner.len(), "format": "Zip", "children": [
                    {"name": "file", "size": 1},
                    {"name": "kept", "size": 0, "children": []},
                ]},
                {"name": "hollow", "size": 0, "children": []},
                {"name": "er", "size": 0, "children": []},
            ])
        );
        assert_eq!(
            case.json("/used/in.zip")["children"],
            json!([
                {"name": "file", "size": 1},
                {"name": "kept", "size": 0, "children": []},
            ])
        );
    }
}

#[test]
fn listings_of_nothing_but_empty_folders() {
    for case in Case::both(&[("x/y/", b"")]) {
        assert_eq!(case.tree(""), ["└─ x/ - 0 B", "   └─ y/ - 0 B"]);
        assert_eq!(
            case.json("")["children"],
            json!([{"name": "y", "size": 0, "children": []}])
        );
        assert_eq!(case.list("tsv", ""), "path\tsize\tformat\tmetadata\n");
    }
}

#[test]
fn a_very_deep_empty_folder_can_be_listed() {
    let name = "a/".repeat(30_000);
    let case = Case::new("a.zip", &zip(&[(&name, b"")]));
    assert_eq!(case.tree(""), [format!("└─ {name} - 0 B")]);
    assert_eq!(
        case.json("")["children"],
        json!([{"name": "a", "size": 0, "children": []}])
    );
}

#[test]
fn tsv_lists_files_only() {
    let with = Case::new("a.zip", &zip(MEMBERS));
    let without = Case::new("a.zip", &zip(&[("used/file", b"x")]));
    let listing = with.list("tsv", "");
    assert_eq!(listing, without.list("tsv", ""));
    let paths: Vec<_> = listing
        .lines()
        .map(|line| line.split('\t').next().unwrap())
        .collect();
    assert_eq!(paths, ["path", "used/file"]);
}

// --exec runs its command through `sh`.
#[cfg(unix)]
#[test]
fn exec_ignores_empty_folders() {
    for case in Case::both(&[("file", b"x"), ("hollow/", b"")]) {
        let (stdout, stderr) = succeeded(&case.run(&["-x", "--exec=echo {}", "-f", case.name]));
        assert_eq!(stdout, "file\n");
        assert_eq!(stderr, "");
        assert_eq!(paths(case.dir.path()), [case.name, "out/"]);
    }
}

// More data than a pipe holds, so that writing it always fails.
#[cfg(unix)]
#[test]
fn exec_command_may_ignore_its_input() {
    let data = vec![b'x'; 4 << 20];
    let case = Case::new("a.zip", &zip(&[("file", &data)]));
    let (stdout, stderr) = succeeded(&case.run(&["-x", "--exec=echo {}", "-f", case.name]));
    assert_eq!(stdout, "file\n");
    assert_eq!(stderr, "");

    let (_, stderr) = succeeded(&case.run(&["-x", "--exec=exit 3", "-f", case.name]));
    assert!(stderr.contains("exit status: 3"), "{stderr}");
}

#[test]
fn a_file_that_cannot_be_created_does_not_stop_the_others() {
    let long = "n".repeat(300);
    let case = Case::new(
        "a.zip",
        &zip(&[
            ("d", b"file"),
            ("d/e", b"below a file"),
            (&long, b"long"),
            ("way", b"in the way"),
            ("z", b"last"),
            (&format!("{long}/"), b""),
        ]),
    );
    std::fs::create_dir(case.out().join("way")).unwrap();
    let output = case.run(&["xf", "a.zip", "-C", "out"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains("'d/e' not written"), "{stderr}");
    assert!(stderr.contains("'way' not written"), "{stderr}");
    assert!(stderr.contains("Error: 4 item(s) not written"), "{stderr}");
    assert_eq!(paths(&case.out()), ["d", "way/", "z"]);
    assert_eq!(std::fs::read(case.out().join("d")).unwrap(), b"file");
}
