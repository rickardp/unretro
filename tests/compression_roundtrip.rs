//! Cross-tool audit of compression methods on actual member replacements.
#![cfg(all(
    feature = "edit",
    feature = "common",
    feature = "xz",
    feature = "amiga"
))]
#[path = "common/compression_audit.rs"]
mod audit;
use audit::{audit, run};
use std::{fs, path::Path, process::Command};
use unretro::Loader;

fn fixture(path: &str) -> Vec<u8> {
    fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("testdata")
            .join(path),
    )
    .unwrap()
}

#[test]
#[ignore = "independent LHA verification requires Lhasa"]
fn audit_lha_methods() {
    for m in [
        "lh0", "lh1", "lh4", "lh5", "lh6", "lh7", "lz4", "lz5", "lzs",
    ] {
        for level in 0..=3 {
            let label = format!("LHA {m} level {level}");
            let data = fixture(&format!("lha/m-{m}-l{level}.lha"));
            audit(&label, "test.lha", &data, "TEXT.TXT");
        }
    }
}

#[cfg(feature = "dos")]
#[test]
#[ignore = "requires lsar and 7zz"]
fn audit_arj_methods() {
    for m in 0..=4 {
        let data = fixture(&format!("arj/m{m}.arj"));
        audit(&format!("ARJ {m}"), "test.arj", &data, "text.txt");
    }
}

#[cfg(feature = "dos")]
#[test]
#[ignore = "requires 7zz"]
fn audit_sevenzip_methods() {
    let mut names: Vec<_> = fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/7z"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| {
            let kinds = ["method-", "filter-", "chain-"];
            // 7zz does not read these.
            kinds.iter().any(|kind| name.starts_with(kind))
                && !name.starts_with("method-other-")
                && !name.starts_with("method-zstd-")
        })
        .collect();
    names.sort();
    println!("{} cases", names.len());
    for name in names {
        let data = fixture(&format!("7z/{name}"));
        let mut member = None;
        Loader::from_bytes(data.clone(), "test.7z")
            .with_max_depth(1)
            .visit(unretro::EntryType::All, |entry| {
                let path = entry.path.strip_prefix("test.7z/").unwrap();
                if member.is_none() && !entry.data.is_empty() {
                    member = Some(path.to_owned());
                }
                Ok(unretro::VisitAction::Continue)
            })
            .unwrap();
        audit(&name, "test.7z", &data, &member.unwrap());
    }
}

#[cfg(feature = "macintosh")]
#[test]
#[ignore = "requires unar and lsar"]
fn audit_stuffit_methods() {
    for m in [0, 1, 2, 3, 13, 15] {
        let data = fixture(&format!("stuffit/classic-m{m}-both-forks.sit"));
        let name = std::str::from_utf8(&data[25..25 + usize::from(data[24])]).unwrap();
        for suffix in ["", "/..namedfork/rsrc"] {
            audit(
                &format!("classic StuffIt {m}{suffix}"),
                "test.sit",
                &data,
                &format!("{name}{suffix}"),
            );
        }
    }
    for (m, f, name) in [
        (0, "both-forks", "both forks"),
        (13, "both-forks", "both forks"),
        (15, "vectors", "s13 worked example"),
    ] {
        audit(
            &format!("StuffIt 5 method {m}"),
            "test.sit",
            &fixture(&format!("stuffit/sit5-m{m}-{f}.sit")),
            name,
        );
    }
}

#[cfg(feature = "macintosh")]
#[test]
#[ignore = "requires unar and lsar"]
fn audit_compactpro_methods() {
    let cpt = fixture("compactpro/test-image.cpt");
    audit("CompactPro RLE+LZH", "test.cpt", &cpt, "Test Image.img");
    audit(
        "CompactPro RLE+LZH resource fork",
        "test.cpt",
        &cpt,
        "Test Image.img/..namedfork/rsrc",
    );
    let mut tx = Loader::from_bytes(cpt, "test.cpt").edit().unwrap();
    tx.add("plain", b"old").unwrap();
    audit(
        "CompactPro RLE",
        "test.cpt",
        &tx.commit_bytes().unwrap(),
        "plain",
    );
}

#[test]
#[ignore = "requires 7zz and lsar"]
fn audit_zip_methods() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("text"), b"source payload ".repeat(8192)).unwrap();
    for (m, id) in [
        ("Copy", 0u16),
        ("Deflate", 8),
        ("BZip2", 12),
        ("LZMA", 14),
        ("XZ", 95),
    ] {
        let name = format!("{m}.zip");
        run(Command::new("7zz")
            .current_dir(dir.path())
            .args(["a", "-tzip"])
            .arg(format!("-mm={m}"))
            .arg(&name)
            .arg("text"));
        let data = fs::read(dir.path().join(&name)).unwrap();
        assert_eq!(u16::from_le_bytes(data[8..10].try_into().unwrap()), id);
        audit(&format!("ZIP {m}"), "test.zip", &data, "text");
    }
}

#[test]
#[ignore = "requires gzip, bzip2, xz, compress, uncompress and bsdtar"]
fn audit_tar_inside_each_wrapper() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("data.tar");
    let mut tar = tar::Builder::new(fs::File::create(&source).unwrap());
    for (name, data) in [
        ("changed", b"original".as_slice()),
        ("sibling", b"unchanged"),
    ] {
        let mut header = tar::Header::new_ustar();
        header.set_mode(0o644);
        header.set_size(data.len() as u64);
        tar.append_data(&mut header, name, data).unwrap();
    }
    tar.into_inner().unwrap();
    for (ext, tool, format, decoder) in [
        ("gz", "gzip", None, "gzip"),
        ("bz2", "bzip2", None, "bzip2"),
        ("xz", "xz", None, "xz"),
        ("lzma", "xz", Some("--format=lzma"), "xz"),
        ("Z", "compress", None, "uncompress"),
    ] {
        let mut cmd = Command::new(tool);
        cmd.args(format).args(["-c"]).arg(&source);
        let encoded = run(&mut cmd);
        let name = format!("data.tar.{ext}");
        let mut tx = Loader::from_bytes(encoded, &name).edit().unwrap();
        tx.container("data.tar")
            .unwrap()
            .replace("changed", b"different length")
            .unwrap();
        let file = dir.path().join(&name);
        fs::write(&file, tx.commit_bytes().unwrap()).unwrap();
        let mut decode = Command::new(decoder);
        decode
            .args(format)
            .arg(if ext == "Z" { "-c" } else { "-dc" })
            .arg(file);
        let result = dir.path().join("verified.tar");
        fs::write(&result, run(&mut decode)).unwrap();
        for (member, expected) in [
            ("changed", b"different length".as_slice()),
            ("sibling", b"unchanged"),
        ] {
            assert_eq!(
                run(Command::new("bsdtar").arg("-xOf").arg(&result).arg(member)),
                expected
            );
        }
        println!("TAR + {ext}: preserved and independently extracted");
    }
}
