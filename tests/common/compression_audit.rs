// Helpers for the opt-in compression audit.
use std::{collections::BTreeMap, fs, path::Path, process::Command};
use unretro::{EntryType, Loader, VisitAction};

fn contents(data: &[u8], name: &str) -> BTreeMap<String, Vec<u8>> {
    let mut files = BTreeMap::new();
    let prefix = format!("{name}/");
    let report = Loader::from_bytes(data.to_vec(), name)
        .with_max_depth(1)
        .visit_with_report(EntryType::All, |e| {
            let path = e.path.strip_prefix(&prefix).unwrap().to_owned();
            assert!(
                files.insert(path, e.data.to_vec()).is_none(),
                "duplicate path in fixture"
            );
            Ok(VisitAction::Handled)
        })
        .unwrap();
    assert!(
        report.diagnostics.is_empty(),
        "{name}: {:?}",
        report.diagnostics
    );
    files
}

pub fn run(cmd: &mut Command) -> Vec<u8> {
    let result = cmd.output().unwrap_or_else(|e| panic!("{cmd:?}: {e}"));
    assert!(
        result.status.success(),
        "{cmd:?}: {} {}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    result.stdout
}

const RESOURCE: &str = "/..namedfork/rsrc";

fn method(archive: &Path, member: &str) -> String {
    if archive.extension().and_then(|s| s.to_str()) == Some("lha") {
        let out = run(Command::new("lha").arg("vv").arg(archive));
        let listing = std::str::from_utf8(&out).unwrap();
        let mut lines = listing.lines();
        while let Some(name) = lines.next() {
            if name.eq_ignore_ascii_case(member) {
                let fields = lines.next().unwrap();
                let method = fields
                    .split_whitespace()
                    .find(|m| m.len() == 5 && m.starts_with('-') && m.ends_with('-'))
                    .unwrap();
                let level = fields.split_whitespace().last().unwrap();
                return format!("{method} {level}");
            }
        }
        panic!("missing LHA fixture member {member}");
    }
    if archive.extension().and_then(|s| s.to_str()) == Some("7z") {
        let out = run(Command::new("7zz")
            .args(["l", "-slt"])
            .arg(archive)
            .arg(member));
        let listing = std::str::from_utf8(&out).unwrap();
        let (_, members) = listing.split_once("----------").unwrap();
        return members
            .lines()
            .find_map(|line| line.strip_prefix("Method = "))
            .unwrap()
            .to_owned();
    }
    let output = run(Command::new("lsar").arg("-json").arg(archive));
    let listing: serde_json::Value = serde_json::from_slice(&output).unwrap();
    let entry = listing["lsarContents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| {
            e["XADFileName"] == member.strip_suffix(RESOURCE).unwrap_or(member)
                && e["XADIsResourceFork"].as_bool().unwrap_or(false) == member.ends_with(RESOURCE)
        })
        .unwrap_or_else(|| panic!("missing {member}: {listing}"));
    for key in [
        "StuffItCompressionMethod",
        "ARJMethod",
        "ZipCompressionMethod",
        "XADCompressionName",
    ] {
        if !entry[key].is_null() {
            return entry[key].to_string();
        }
    }
    panic!("no compression method for {member}: {entry}");
}

fn extract_mac(directory: &Path, input: &Path, member: &str) -> Vec<u8> {
    run(Command::new("unar")
        .args(["-D", "-nr", "-k", "visible", "-o"])
        .arg(directory)
        .arg(input));
    if let Some(owner) = member.strip_suffix(RESOURCE) {
        let sidecar = fs::read(directory.join(format!("{owner}.rsrc"))).unwrap();
        // unar's visible fork is an AppleDouble file. Entry ID 2 is the resource fork.
        assert_eq!(&sidecar[..4], &0x00051607u32.to_be_bytes());
        let fields = u16::from_be_bytes(sidecar[24..26].try_into().unwrap());
        let record = sidecar[26..]
            .chunks_exact(12)
            .take(usize::from(fields))
            .find(|r| r[..4] == 2u32.to_be_bytes())
            .unwrap();
        let offset = u32::from_be_bytes(record[4..8].try_into().unwrap()) as usize;
        let length = u32::from_be_bytes(record[8..12].try_into().unwrap()) as usize;
        sidecar[offset..offset + length].to_vec()
    } else {
        fs::read(directory.join(member)).unwrap()
    }
}

pub fn audit(label: &str, name: &str, bytes: &[u8], member: &str) {
    let mut expected = contents(bytes, name);
    let replacement = b"new archive-authoring payload\0\xff\x81\x82".repeat(17);
    let work = tempfile::tempdir().unwrap();
    let file = work.path().join(name);
    fs::write(&file, bytes).unwrap();
    if member.ends_with(RESOURCE) {
        // Traversal only exposes resource forks that contain a valid resource map.
        // The edit API also accepts opaque fork bytes; inspect those independently.
        let before = tempfile::tempdir().unwrap();
        assert_ne!(extract_mac(before.path(), &file, member), replacement);
        expected.remove(member);
    } else {
        let original = expected
            .get_mut(member)
            .unwrap_or_else(|| panic!("{label}: missing {member}"));
        assert_ne!(original, &replacement);
        original.clone_from(&replacement);
    }
    let output = Loader::from_bytes(bytes.to_vec(), name)
        .edit()
        .and_then(|mut tx| {
            tx.replace(member, replacement.as_slice())?;
            tx.commit_bytes()
        })
        .unwrap_or_else(|e| panic!("{label}: edit failed: {e}"));
    let original_method = method(&file, member);
    assert_eq!(
        contents(&output, name),
        expected,
        "{label}: edited archive contents"
    );
    fs::write(&file, output).unwrap();
    let output_method = method(&file, member);
    let extracted = if name.ends_with(".sit") || name.ends_with(".cpt") {
        extract_mac(work.path(), &file, member)
    } else if name.ends_with(".lha") {
        run(Command::new("lha")
            .arg("pq")
            .arg(&file)
            .arg(member.to_ascii_lowercase()))
    } else {
        run(Command::new("7zz")
            .args(["x", "-so"])
            .arg(&file)
            .arg(member))
    };
    assert_eq!(extracted, replacement, "{label}: independent extraction");
    assert_eq!(original_method, output_method, "{label}: method changed");
    println!("{label}: {original_method} preserved");
}
