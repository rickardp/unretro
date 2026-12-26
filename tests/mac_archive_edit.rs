//! Classic Macintosh archive fork edits checked with unar.
#![cfg(all(feature = "edit", feature = "macintosh"))]
use std::process::Command;
use unretro::{EntryType, Loader, VisitAction};

const CPT: &[u8] = include_bytes!("../testdata/compactpro/test-image.cpt");
const SIT: &[u8] = include_bytes!("../testdata/stuffit/classic-m1-both-forks.sit");

fn entries(bytes: &[u8], name: &str) -> Vec<(String, Vec<u8>)> {
    let mut seen = Vec::new();
    let report = Loader::from_bytes(bytes.to_vec(), name)
        .with_max_depth(1)
        .visit_with_report(EntryType::All, |e| {
            seen.push((e.path.to_string(), e.data.to_vec()));
            Ok(VisitAction::Handled)
        })
        .unwrap();
    assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
    seen
}

fn sidecar_resource(sidecar: &[u8]) -> &[u8] {
    assert_eq!(&sidecar[..4], &0x0005_1607u32.to_be_bytes());
    let count = usize::from(u16::from_be_bytes(sidecar[24..26].try_into().unwrap()));
    let entry = sidecar[26..]
        .chunks_exact(12)
        .take(count)
        .find(|e| e[..4] == 2u32.to_be_bytes())
        .unwrap();
    let offset = u32::from_be_bytes(entry[4..8].try_into().unwrap()) as usize;
    let length = u32::from_be_bytes(entry[8..12].try_into().unwrap()) as usize;
    &sidecar[offset..offset + length]
}

fn independent(data: &[u8], original: &[u8], name: &str, owner: &str, expected: &[u8]) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(name);
    std::fs::write(&path, data).unwrap();
    let out = match Command::new("unar")
        .args(["-D", "-nr", "-k", "visible", "-o"])
        .arg(dir.path())
        .arg(path)
        .output()
    {
        Ok(out) => out,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
        Err(e) => panic!("{e}"),
    };
    assert!(
        out.status.success(),
        "{} {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(std::fs::read(dir.path().join(owner)).unwrap(), expected);
    assert_eq!(std::fs::read(dir.path().join("more")).unwrap(), [2]);
    let previous = dir.path().join("original");
    std::fs::create_dir(&previous).unwrap();
    let source = previous.join(name);
    std::fs::write(&source, original).unwrap();
    let result = Command::new("unar")
        .args(["-D", "-nr", "-k", "visible", "-o"])
        .arg(&previous)
        .arg(&source)
        .output()
        .unwrap();
    assert!(result.status.success());
    let sidecar = format!("{owner}.rsrc");
    assert_eq!(
        std::fs::read(dir.path().join(&sidecar)).unwrap(),
        std::fs::read(previous.join(sidecar)).unwrap()
    );
}

#[test]
fn replace_data_preserves_resource_and_mac_metadata() {
    for (sample, name, owner) in [
        (CPT, "archive.cpt", "Test Image.img"),
        (SIT, "archive.sit", "both forks"),
        (
            include_bytes!("../testdata/stuffit/sit5-m0-both-forks.sit").as_slice(),
            "stored.sit",
            "both forks",
        ),
        (
            include_bytes!("../testdata/stuffit/sit5-m13-both-forks.sit").as_slice(),
            "compressed.sit",
            "both forks",
        ),
    ] {
        let before = entries(sample, name);
        let mut tx = Loader::from_bytes(sample.to_vec(), name).edit().unwrap();
        tx.replace(owner, [0x81, 0x81, 0x82, 255, 0x81, 0x82, 0])
            .unwrap();
        tx.add("more", [2]).unwrap();
        let changed = tx.commit_bytes().unwrap();
        independent(
            &changed,
            sample,
            name,
            owner,
            &[0x81, 0x81, 0x82, 255, 0x81, 0x82, 0],
        );
        let after = entries(&changed, name);
        for (path, payload) in before.iter().filter(|(p, _)| p.ends_with("/rsrc")) {
            assert_eq!(after.iter().find(|(p, _)| p == path).unwrap().1, *payload);
        }
        let mut tx = Loader::from_bytes(changed, name).edit().unwrap();
        tx.replace(&format!("{owner}/..namedfork/rsrc"), [])
            .unwrap();
        let after = entries(&tx.commit_bytes().unwrap(), name);
        assert_eq!(after.len(), 2);
    }
}

#[test]
fn replaced_forks_keep_their_methods_across_blocks_and_code_widths() {
    let cpt_flags = |b: &[u8]| {
        let index = u32::from_be_bytes(b[4..8].try_into().unwrap()) as usize;
        let record = index + 7 + usize::from(b[index + 6]);
        let flags = record + 1 + usize::from(b[record]) + 27;
        u16::from_be_bytes(b[flags..flags + 2].try_into().unwrap())
    };
    let lzw = include_bytes!("../testdata/stuffit/classic-m2-both-forks.sit");
    let mut data = vec![0x90; 4096];
    let mut state = 1u32;
    for _ in 0..160_000 {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        data.push((state >> 24) as u8);
    }
    data.extend_from_slice(&[0x81, 0x82, 0, 0x81]);
    for (original, name, owner) in [
        (CPT, "test.cpt", "Test Image.img"),
        (SIT, "rle.sit", "both forks"),
        (lzw.as_slice(), "lzw.sit", "both forks"),
    ] {
        let mut tx = Loader::from_bytes(original.to_vec(), name).edit().unwrap();
        tx.replace(owner, &data[..]).unwrap();
        tx.add("more", [2]).unwrap();
        let changed = tx.commit_bytes().unwrap();
        if name.ends_with(".cpt") {
            assert_eq!(cpt_flags(original), 6);
            assert_eq!(cpt_flags(&changed), cpt_flags(original));
        } else {
            assert_eq!(&changed[22..24], &original[22..24]);
        }
        independent(&changed, original, name, owner, &data);
        assert!(
            entries(&changed, name)
                .iter()
                .any(|(_, bytes)| bytes == &data)
        );
    }
}

#[test]
fn unsupported_variants_leave_input_unchanged() {
    let mut segmented = CPT.to_vec();
    segmented[1] = 2;
    assert!(Loader::from_bytes(segmented, "a.cpt").edit().is_err());
    let mut corrupt = CPT.to_vec();
    let at = u32::from_be_bytes(CPT[4..8].try_into().unwrap()) as usize;
    corrupt[at] ^= 1;
    assert!(Loader::from_bytes(corrupt, "a.cpt").edit().is_err());
    let mut truncated = include_bytes!("../testdata/stuffit/sit5-m0-tree.sit").to_vec();
    truncated.pop();
    assert!(Loader::from_bytes(truncated, "a.sit").edit().is_err());
}

#[test]
fn nested_replacements_and_additions_keep_siblings_and_forks() {
    for original in [
        include_bytes!("../testdata/stuffit/sit5-m0-tree.sit").as_slice(),
        include_bytes!("../testdata/stuffit/classic-m0-tree.sit").as_slice(),
    ] {
        check_tree(original);
    }
}

fn check_tree(original: &[u8]) {
    let name = "tree.sit";
    let owner = "Top Folder/Middle/Deep/icon file";
    let leaf = "Top Folder/Middle/Deep/Deepest/leaf.bin";
    let new_member = "Top Folder/Empty Folder/first";
    let before = entries(original, name);
    let resource = format!("{owner}/..namedfork/rsrc");
    let changed_resource = b"resource edit";
    let mut tx = Loader::from_bytes(original.to_vec(), name).edit().unwrap();
    tx.replace(&resource, changed_resource.as_slice()).unwrap();
    tx.replace(leaf, b"leaf replacement").unwrap();
    tx.add(new_member, b"first child").unwrap();
    assert!(tx.add("missing/child", []).is_err());
    let changed = tx.commit_bytes().unwrap();
    let mut expected: std::collections::BTreeMap<_, _> = before.into_iter().collect();
    expected.remove(&format!("{name}/{resource}"));
    expected.insert(format!("{name}/{leaf}"), b"leaf replacement".to_vec());
    expected.insert(format!("{name}/{new_member}"), b"first child".to_vec());
    assert_eq!(
        entries(&changed, name)
            .into_iter()
            .collect::<std::collections::BTreeMap<_, _>>(),
        expected
    );
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(name);
    std::fs::write(&path, changed).unwrap();
    let output = match Command::new("lsar").arg("-t").arg(&path).output() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
        other => other.unwrap(),
    };
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    let output = Command::new("unar")
        .args(["-D", "-nr", "-k", "visible", "-o"])
        .arg(dir.path())
        .arg(&path)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert_eq!(
        std::fs::read(dir.path().join(new_member)).unwrap(),
        b"first child"
    );
    assert_eq!(
        std::fs::read(dir.path().join(leaf)).unwrap(),
        b"leaf replacement"
    );
    let sidecar = std::fs::read(dir.path().join(format!("{owner}.rsrc"))).unwrap();
    assert_eq!(sidecar_resource(&sidecar), b"resource edit");
}

#[test]
fn sit5_resource_replacement_keeps_existing_method_and_can_create_a_missing_fork() {
    let stored = include_bytes!("../testdata/stuffit/sit5-m0-both-forks.sit");
    let compressed = include_bytes!("../testdata/stuffit/sit5-m13-both-forks.sit");
    let data_only = include_bytes!("../testdata/stuffit/sit5-m0-text.sit");
    for (source, method) in [
        (stored.as_slice(), 0),
        (compressed.as_slice(), 13),
        (data_only.as_slice(), 0),
    ] {
        let first = u32::from_be_bytes(source[94..98].try_into().unwrap()) as usize;
        let name_len =
            u16::from_be_bytes(source[first + 30..first + 32].try_into().unwrap()) as usize;
        let owner = std::str::from_utf8(&source[first + 48..first + 48 + name_len]).unwrap();
        let original_data = entries(source, "a.sit")[0].1.clone();
        let path = format!("{owner}/..namedfork/rsrc");
        let replacement = b"changed resource bytes".repeat(15);
        let mut tx = Loader::from_bytes(source.to_vec(), "a.sit").edit().unwrap();
        tx.replace(&path, replacement.as_slice()).unwrap();
        let result = tx.commit_bytes().unwrap();
        assert_eq!(entries(&result, "a.sit")[0].1, original_data);
        let block = first
            + usize::from(u16::from_be_bytes(
                result[first + 6..first + 8].try_into().unwrap(),
            ));
        assert_eq!(result[block + 1] & 1, 1);
        let desc = block + 36;
        assert_eq!(result[desc + 12], method);
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("a.sit");
        std::fs::write(&archive, result).unwrap();
        let output = match Command::new("unar")
            .args(["-D", "-nr", "-k", "visible", "-o"])
            .arg(dir.path())
            .arg(archive)
            .output()
        {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            other => other.unwrap(),
        };
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
        let sidecar = std::fs::read(dir.path().join(format!("{owner}.rsrc"))).unwrap();
        assert_eq!(sidecar_resource(&sidecar), replacement);
    }
}

fn crc16(bytes: &[u8]) -> u16 {
    bytes.iter().fold(0, |crc, &byte| {
        (0..8).fold(crc ^ u16::from(byte), |v, _| {
            if v & 1 == 1 {
                (v >> 1) ^ 0xa001
            } else {
                v >> 1
            }
        })
    })
}

fn raw_deflate_fixture(source: &[u8], sit5: bool) -> Vec<u8> {
    use std::io::Write;
    let mut encoder = flate2::write::DeflateEncoder::new(Vec::new(), Default::default());
    encoder.write_all(&source[source.len() - 1..]).unwrap();
    let packed = encoder.finish().unwrap();
    let mut bytes = source[..source.len() - 1].to_vec();
    bytes.extend_from_slice(&packed);
    let len = (bytes.len() as u32).to_be_bytes();
    let packed_len = (packed.len() as u32).to_be_bytes();
    if sit5 {
        bytes[84..88].copy_from_slice(&len);
        bytes[98..100].fill(0);
        let crc = crc16(&bytes[..114]);
        bytes[98..100].copy_from_slice(&crc.to_be_bytes());
        let h = &mut bytes[114..];
        let hs = usize::from(u16::from_be_bytes(h[6..8].try_into().unwrap()));
        h[46] = 14;
        h[38..42].copy_from_slice(&packed_len);
        h[32..34].fill(0);
        let crc = crc16(&h[..hs]);
        h[32..34].copy_from_slice(&crc.to_be_bytes());
    } else {
        bytes[6..10].copy_from_slice(&len);
        let h = &mut bytes[22..134];
        h[1] = 14;
        h[96..100].copy_from_slice(&packed_len);
        let crc = crc16(&h[..110]);
        h[110..112].copy_from_slice(&crc.to_be_bytes());
    }
    bytes
}

#[test]
fn method14_replacements_require_an_original_raw_deflate_stream() {
    for (source, sit5) in [
        (
            include_bytes!("../testdata/stuffit/classic-m0-onebyte.sit").as_slice(),
            false,
        ),
        (
            include_bytes!("../testdata/stuffit/sit5-m0-onebyte.sit").as_slice(),
            true,
        ),
    ] {
        let source = raw_deflate_fixture(source, sit5);
        let packed = if sit5 {
            114 + usize::from(u16::from_be_bytes(source[120..122].try_into().unwrap())) + 36
        } else {
            134
        };
        let mut invalid = source.clone();
        invalid[packed..].fill(0xff);
        let mut tx = Loader::from_bytes(invalid, "a.sit").edit().unwrap();
        tx.replace("one byte", b"changed").unwrap();
        assert!(tx.commit_bytes().is_err());
        let mut tx = Loader::from_bytes(source, "a.sit").edit().unwrap();
        tx.replace("one byte", b"changed").unwrap();
        let out = tx.commit_bytes().unwrap();
        assert_eq!(out[if sit5 { 114 + 46 } else { 23 }], 14);
        assert_eq!(entries(&out, "a.sit")[0].1, b"changed");
        let mut tx = Loader::from_bytes(out, "a.sit").edit().unwrap();
        tx.replace("one byte", &[][..]).unwrap();
        let mut tx = Loader::from_bytes(tx.commit_bytes().unwrap(), "a.sit")
            .edit()
            .unwrap();
        tx.replace("one byte", b"regrown").unwrap();
        let out = tx.commit_bytes().unwrap();
        assert_eq!(out[if sit5 { 114 + 46 } else { 23 }], 14);
        assert_eq!(entries(&out, "a.sit")[0].1, b"regrown");
    }
}

#[test]
fn highly_compressible_arsenic_fork_reopens_with_reader_limits() {
    let original = include_bytes!("../testdata/stuffit/sit5-m15-vectors.sit");
    let replacement = vec![b'X'; 17 * 1024 * 1024];
    let owner = "s13 worked example";
    let mut tx = Loader::from_bytes(original.to_vec(), "a.sit")
        .edit()
        .unwrap();
    tx.replace(owner, replacement.as_slice()).unwrap();
    let bytes = tx.commit_bytes().unwrap();
    assert_eq!(bytes[114 + 46], 15);
    assert_eq!(entries(&bytes, "a.sit")[0].1, replacement);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.sit");
    std::fs::write(&path, bytes).unwrap();
    let output = match Command::new("unar")
        .args(["-D", "-nr", "-o"])
        .arg(dir.path())
        .arg(path)
        .arg(owner)
        .output()
    {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
        other => other.unwrap(),
    };
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert_eq!(std::fs::read(dir.path().join(owner)).unwrap(), replacement);
}

#[test]
fn delete_owner_and_resource_fork_preserve_siblings_and_empty_archives_reopen() {
    for (input, name, owner) in [
        (CPT, "a.cpt", "Test Image.img"),
        (SIT, "classic.sit", "both forks"),
        (
            include_bytes!("../testdata/stuffit/sit5-m13-both-forks.sit").as_slice(),
            "a.sit",
            "both forks",
        ),
    ] {
        let fork = format!("{owner}/..namedfork/rsrc");
        let mut tx = Loader::from_bytes(input.to_vec(), name).edit().unwrap();
        tx.delete(&fork).unwrap();
        tx.replace(owner, b"owner").unwrap();
        tx.add("keep", b"sibling").unwrap();
        let output = tx.commit_bytes().unwrap();
        let mut tx = Loader::from_bytes(output, name).edit().unwrap();
        assert_eq!(tx.read(owner).unwrap(), b"owner");
        assert!(tx.read(&fork).unwrap().is_empty());
        tx.delete(owner).unwrap();
        assert!(tx.read(&fork).is_err());
        tx.delete("keep").unwrap();
        let empty = tx.commit_bytes().unwrap();
        let mut tx = Loader::from_bytes(empty, name).edit().unwrap();
        tx.add("again", b"new data").unwrap();
        let result = tx.commit_bytes().unwrap();
        assert_eq!(
            entries(&result, name),
            [(format!("{name}/again"), b"new data".to_vec())]
        );
    }
}

#[test]
fn compactpro_subtrees_recount_nested_records_and_reopen() {
    let index = u32::from_be_bytes(CPT[4..8].try_into().unwrap()) as usize;
    let mut table = vec![0, 3, 0];
    table.extend(b"\x83top\0\x02\x84deep\0\x01");
    table.extend(&CPT[index + 7..]);
    let mut bytes = CPT[..index].to_vec();
    bytes.extend(
        (table.iter().fold(u32::MAX, |crc, &byte| {
            (0..8).fold(crc ^ u32::from(byte), |crc, _| {
                (crc >> 1) ^ (0xedb88320 & 0u32.wrapping_sub(crc & 1))
            })
        }))
        .to_be_bytes(),
    );
    bytes.extend(table);
    let mut tx = Loader::from_bytes(bytes, "a.cpt").edit().unwrap();
    tx.delete("top/deep/Test Image.img").unwrap();
    tx.add("top/deep/leaf", b"deep file").unwrap();
    tx.add("top/sibling", b"sibling").unwrap();
    tx.add("outside", b"root").unwrap();
    let out = tx.commit_bytes().unwrap();
    let mut found = entries(&out, "a.cpt");
    found.sort();
    assert_eq!(
        found,
        [
            ("a.cpt/outside".to_owned(), b"root".to_vec()),
            ("a.cpt/top/deep/leaf".to_owned(), b"deep file".to_vec()),
            ("a.cpt/top/sibling".to_owned(), b"sibling".to_vec()),
        ]
    );
    let tx = Loader::from_bytes(out.clone(), "a.cpt").edit().unwrap();
    assert_eq!(tx.read("top/deep/leaf").unwrap(), b"deep file");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.cpt");
    std::fs::write(&path, out).unwrap();
    match Command::new("unar")
        .args(["-D", "-nr", "-o"])
        .arg(dir.path())
        .arg(path)
        .output()
    {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
        result => {
            let result = result.unwrap();
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stdout)
            );
            for (member, data) in found {
                assert_eq!(
                    std::fs::read(dir.path().join(member.strip_prefix("a.cpt/").unwrap())).unwrap(),
                    data
                );
            }
        }
    }
}
