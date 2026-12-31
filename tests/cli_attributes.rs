//! BeOS attributes in the command-line tool.
#![cfg(all(feature = "std", feature = "full"))]

use std::path::Path;
use std::process::Command;

use tempfile::TempDir;

fn unretro(args: &[&str], dir: &Path) -> String {
    let image = concat!(env!("CARGO_MANIFEST_DIR"), "/testdata/bfs/bs1024.img.gz");
    let output = Command::new(env!("CARGO_BIN_EXE_unretro"))
        .args(args)
        .arg(format!("{image}/bs1024.img/Attrs"))
        .current_dir(dir)
        .output()
        .unwrap();
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{errors}");
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn json_lists_attributes_without_their_values() {
    let dir = TempDir::new().unwrap();
    let json = unretro(&["--list=json", "-f"], dir.path());
    for item in [
        r#"{"name": "BEOS:TYPE", "type_code": "MIMS", "size": 11}"#,
        r#"{"name": "demo:utf8 名前", "type_code": "CSTR", "size": 8}"#,
        r#"{"name": "demo:blob", "type_code": "RAWT", "size": 3589}"#,
    ] {
        assert!(json.contains(item), "{item} in {json}");
    }
    assert_eq!(json.matches("\"extended_attributes\": [").count(), 4);
    assert!(!json.contains("text/plain"));
    for list in ["--list=tree", "--list=tsv"] {
        assert!(!unretro(&[list, "-f"], dir.path()).contains("BEOS:TYPE"));
    }
}

// A name that is too long to store, with control characters.
#[test]
fn a_refused_attribute_neither_fails_the_extraction_nor_reaches_the_terminal_raw() {
    let mut image = Vec::new();
    unretro::Loader::from_path(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/testdata/bfs/tiny.img.gz"
    ))
    .with_max_depth(1)
    .visit(unretro::EntryType::All, |entry| {
        image = entry.data.to_vec();
        Ok(unretro::VisitAction::Handled)
    })
    .unwrap();
    let mut item = vec![0; 8];
    item[4] = 250;
    item.extend(b"\x1b[2J\nfake");
    item.resize(8 + 250 + 4, b'n');
    item[8 + 250..].fill(0);
    let known = b"BEOS:TYPE\0\0\0text/plain\0\0";
    // The log area holds older copies of the i-node.
    let copies: Vec<usize> = (0..image.len() - known.len())
        .filter(|&at| image[at..].starts_with(known))
        .collect();
    assert!(!copies.is_empty());
    for at in copies {
        let end = at + known.len();
        assert!(image[end..end + item.len()].iter().all(|&byte| byte == 0));
        image[end..end + item.len()].copy_from_slice(&item);
    }

    let dir = TempDir::new().unwrap();
    std::fs::write(dir.path().join("v.img"), image).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_unretro"))
        .args(["-x", "--preserve-attributes", "-C", "out", "-f", "v.img"])
        .current_dir(dir.path())
        .output()
        .unwrap();
    let errors = String::from_utf8(output.stderr).unwrap();
    assert!(output.status.success(), "{errors}");
    assert!(
        errors.contains("extended attribute(s) not stored"),
        "{errors}"
    );
    assert!(
        !errors.contains('\x1b') && !errors.contains("\nfake"),
        "{errors}"
    );
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn extraction_stores_attributes_below_a_prefix_when_asked() {
    let dir = TempDir::new().unwrap();
    // Some temporary file systems hold no extended attributes.
    let probe = dir.path().join("probe");
    std::fs::write(&probe, "").unwrap();
    let supported = xattr::set(&probe, "user.unretro.probe", b"1").is_ok();

    let ours = |name: &str| -> Vec<String> {
        let mut names: Vec<String> = xattr::list(dir.path().join(name))
            .unwrap()
            .filter_map(|name| name.into_string().ok())
            .filter(|name| name.contains("BEOS") || name.contains("demo"))
            .collect();
        names.sort();
        names
    };
    unretro(&["-x", "-f"], dir.path());
    assert!(ours("typed.txt").is_empty());

    unretro(&["-x", "--preserve-attributes", "-f"], dir.path());
    assert!(dir.path().join("typed.txt").exists());
    if !supported {
        return;
    }
    assert_eq!(
        ours("typed.txt"),
        [
            "BEOS:TYPE",
            "demo:bool",
            "demo:int32",
            "demo:int64",
            "demo:string",
            "demo:utf8 名前"
        ]
        .map(|name| format!("user.unretro.{name}"))
    );
    let value = xattr::get(dir.path().join("typed.txt"), "user.unretro.BEOS:TYPE").unwrap();
    assert_eq!(value.as_deref(), Some(&b"text/plain\0"[..]));
}
