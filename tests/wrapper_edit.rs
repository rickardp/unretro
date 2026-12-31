//! Editing bzip2, XZ, and legacy LZMA wrappers.
#![cfg(all(feature = "edit", feature = "common", feature = "xz"))]
use std::io::Write;
use std::process::Command;
use unretro::{EditErrorKind, EditLimits, EntryType, Error, Loader, VisitAction};

// Independent fixtures generated with Python's bz2 and lzma modules.
const BZ: &[u8] = &[
    0x42, 0x5a, 0x68, 0x31, 0x31, 0x41, 0x59, 0x26, 0x53, 0x59, 0xf0, 0x68, 0x9a, 0x91, 0x00, 0x00,
    0x01, 0x01, 0x80, 0x20, 0x25, 0x04, 0x00, 0x20, 0x00, 0x30, 0xcd, 0x00, 0xc1, 0xa4, 0x30, 0x0b,
    0x8b, 0xb9, 0x22, 0x9c, 0x28, 0x48, 0x78, 0x34, 0x4d, 0x48, 0x80,
];
const XZ: &[u8] = &[
    0xfd, 0x37, 0x7a, 0x58, 0x5a, 0x00, 0x00, 0x0a, 0xe1, 0xfb, 0x0c, 0xa1, 0x02, 0x00, 0x21, 0x01,
    0x16, 0x00, 0x00, 0x00, 0x74, 0x2f, 0xe5, 0xa3, 0x01, 0x00, 0x06, 0x69, 0x6e, 0x69, 0x74, 0x69,
    0x61, 0x6c, 0x00, 0x00, 0xac, 0x1b, 0x5c, 0x09, 0x61, 0xa7, 0x26, 0x9b, 0x6a, 0x05, 0x3e, 0xe6,
    0x42, 0x76, 0xed, 0x0e, 0x20, 0xa7, 0xf4, 0x8a, 0xef, 0xb9, 0xf6, 0x75, 0x19, 0x53, 0x9d, 0x23,
    0xaa, 0xf1, 0x01, 0x49, 0x00, 0x01, 0x37, 0x07, 0xbc, 0x80, 0xe5, 0x2e, 0x18, 0x9b, 0x4b, 0x9a,
    0x01, 0x00, 0x00, 0x00, 0x00, 0x0a, 0x59, 0x5a,
];
const ALONE: &[u8] = &[
    0x5d, 0x00, 0x00, 0x80, 0x00, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x00, 0x34, 0x9b,
    0x89, 0x62, 0x44, 0x5d, 0x8f, 0xf9, 0x7f, 0xcb, 0xf6, 0xff, 0xfd, 0xc3, 0x70, 0x00,
];

#[test]
fn replace_roundtrips_and_preserves_stream_metadata() {
    let padded = [XZ, &[0u8; 16]].concat();
    for (source, file, tool, args, header) in [
        (BZ, "file.bz2", "bzip2", &["-dc"][..], 4),
        (&padded, "file.xz", "xz", &["-dc"][..], 12),
        (ALONE, "file.lzma", "xz", &["--format=lzma", "-dc"][..], 13),
    ] {
        for payload in [&b""[..], &[37; 131072][..]] {
            let mut tx = Loader::from_bytes(source.to_vec(), file).edit().unwrap();
            assert!(tx.add("extra", []).is_err());
            tx.replace("file", payload).unwrap();
            let result = tx.commit_bytes().unwrap();
            assert_eq!(&result[..header], &source[..header]);
            if file == "file.xz" {
                assert!(result.ends_with(&[0; 16]));
            }
            let mut visits = 0;
            Loader::from_bytes(result.clone(), file)
                .visit(EntryType::Leaves, |entry| {
                    assert_eq!(entry.data, payload);
                    visits += 1;
                    Ok(VisitAction::Continue)
                })
                .unwrap();
            assert_eq!(visits, 1, "{file} size {}", payload.len());
            let mut input = tempfile::NamedTempFile::new().unwrap();
            input.write_all(&result).unwrap();
            match Command::new(tool)
                .args(args)
                .stdin(input.reopen().unwrap())
                .output()
            {
                Ok(output) => {
                    assert!(
                        output.status.success(),
                        "{file}: {}",
                        String::from_utf8_lossy(&output.stderr)
                    );
                    assert_eq!(output.stdout, payload);
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => panic!("{e}"),
            }
        }
    }
}

#[test]
fn wrapper_validates_every_stream_and_the_total_decoded_size() {
    for (source, name) in [(BZ, "file.bz2"), (XZ, "file.xz"), (ALONE, "file.lzma")] {
        let joined = [source, source].concat();
        if name == "file.lzma" {
            assert!(Loader::from_bytes(joined.clone(), name).edit().is_err());
        } else {
            let tx = Loader::from_bytes(joined.clone(), name).edit().unwrap();
            assert_eq!(tx.read("file").unwrap(), b"initialinitial");
            assert_eq!(tx.commit_bytes().unwrap(), joined);
            let limited = Loader::from_bytes(joined.clone(), name).edit_with_limits({
                let mut limits = EditLimits::default();
                limits.max_retained_bytes = 13;
                limits
            });
            assert!(
                matches!(limited, Err(Error::Edit(err)) if err.kind == EditErrorKind::ResourceLimit)
            );
        }
        for invalid in [
            [source, b"suffix"].concat(),
            joined[..joined.len() - 1].to_vec(),
        ] {
            assert!(Loader::from_bytes(invalid, name).edit().is_err());
        }
        let result = Loader::from_bytes(source.to_vec(), name).edit_with_limits({
            let mut limits = EditLimits::default();
            limits.max_retained_bytes = 6;
            limits
        });
        assert!(matches!(result,Err(Error::Edit(err)) if err.kind == EditErrorKind::ResourceLimit));
        assert_eq!(
            Loader::from_bytes(source.to_vec(), name)
                .edit()
                .unwrap()
                .commit_bytes()
                .unwrap(),
            source
        );
    }
}

#[test]
fn empty_xz_keeps_every_check_type() {
    // XZ stream with a zero-record index from xz -c </dev/null. Only the
    // flags and their header/footer checksums depend on the check type.
    for check in [0, 1, 4, 10] {
        let flags = [0, check];
        let footer = [1, 0, 0, 0, 0, check];
        let mut empty = b"\xfd7zXZ\0".to_vec();
        empty.extend(flags);
        empty.extend(flate2_crc(&flags));
        empty.extend([0; 4]);
        empty.extend(flate2_crc(&[0; 4]));
        empty.extend(flate2_crc(&footer));
        empty.extend(footer);
        empty.extend(b"YZ");
        let mut tx = Loader::from_bytes(empty.clone(), "a.xz").edit().unwrap();
        tx.replace("a", []).unwrap();
        assert_eq!(tx.commit_bytes().unwrap(), empty);
    }
}

fn flate2_crc(bytes: &[u8]) -> [u8; 4] {
    let mut crc = flate2::Crc::new();
    crc.update(bytes);
    crc.sum().to_le_bytes()
}

fn wrap(fixture: &[u8], name: &str, inner_name: &str, payload: &[u8]) -> Vec<u8> {
    let mut tx = Loader::from_bytes(fixture.to_vec(), name).edit().unwrap();
    tx.replace(inner_name, payload).unwrap();
    tx.commit_bytes().unwrap()
}

#[test]
fn mixed_wrappers_support_nested_batch_edits() {
    let mut tar = tar::Builder::new(Vec::new());
    let mut header = tar::Header::new_ustar();
    header.set_size(3);
    header.set_cksum();
    tar.append_data(&mut header, "old", &b"one"[..]).unwrap();
    let raw = tar.into_inner().unwrap();
    let alone = wrap(ALONE, "a.tlz", "a.tar", &raw);
    // Both compressed wrappers split their child across two streams.
    let xz: Vec<u8> = alone
        .chunks(alone.len().div_ceil(2))
        .flat_map(|part| wrap(XZ, "a.tlz.xz", "a.tlz", part))
        .collect();
    let bz: Vec<u8> = xz
        .chunks(xz.len().div_ceil(2))
        .flat_map(|part| wrap(BZ, "a.tlz.xz.bz2", "a.tlz.xz", part))
        .collect();
    let mut tx = Loader::from_bytes(bz, "a.tlz.xz.bz2").edit().unwrap();
    let mut outer = tx.container("a.tlz.xz").unwrap();
    let mut middle = outer.container("a.tlz").unwrap();
    let mut child = middle.container("a.tar").unwrap();
    child.replace("old", b"two").unwrap();
    child.add("new", b"three").unwrap();
    let rebuilt = tx.commit_bytes().unwrap();
    let mut files = Vec::new();
    Loader::from_bytes(rebuilt, "a.tlz.xz.bz2")
        .visit(EntryType::Leaves, |entry| {
            files.push((
                entry.path.rsplit('/').next().unwrap().to_owned(),
                entry.data.to_vec(),
            ));
            Ok(VisitAction::Continue)
        })
        .unwrap();
    files.sort();
    assert_eq!(
        files,
        [
            ("new".to_string(), b"three".to_vec()),
            ("old".to_string(), b"two".to_vec())
        ]
    );
}

// Bytes that are mostly parts of branch instructions.
fn code(len: usize) -> Vec<u8> {
    const OPCODES: &[u8; 16] = b"\xE8\xE9\x00\xFF\xEB\x94\x90\x17\xEF\x48\x01\x40\x7F\xF0\xF8\x97";
    let mut state = 1u32;
    (0..len)
        .map(|_| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            match state >> 24 {
                byte @ 0..=31 => byte as u8,
                byte => OPCODES[byte as usize % 16],
            }
        })
        .collect()
}

#[test]
#[ignore = "independent XZ branch filter audit requires xz"]
fn audit_xz_branch_filters() {
    use std::fs;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("payload.xz");
    let plain = dir.path().join("payload");
    let run = |cmd: &mut Command| {
        let result = cmd.output().unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        result.stdout
    };
    let chains = || {
        let listing = run(Command::new("xz").args(["--robot", "-lvv"]).arg(&path));
        String::from_utf8(listing)
            .unwrap()
            .lines()
            .filter(|line| line.starts_with("block\t"))
            .map(|line| line.rsplit('\t').next().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let source = code(300_001);
    let replacement = code(400_000)[99_990..].to_vec();
    for filters in [
        &["--x86"][..],
        &["--x86=start=4294950913"],
        &["--powerpc"],
        &["--powerpc=start=4294950912"],
        &["--ia64"],
        &["--ia64=start=4294950912"],
        &["--arm"],
        &["--arm=start=4294950912"],
        &["--armthumb"],
        &["--armthumb=start=4294950914"],
        &["--sparc"],
        &["--sparc=start=4294950912"],
        &["--arm64"],
        &["--arm64=start=4294950912"],
        &["--riscv"],
        &["--riscv=start=4294950914"],
        &["--delta=dist=4", "--x86=start=7"],
        &["--riscv=start=2", "--delta=dist=3"],
        &["--x86", "--arm=start=4096", "--x86=start=16"],
        &["--ia64=start=16", "--delta=dist=256", "--armthumb"],
    ] {
        fs::write(&plain, &source).unwrap();
        // Several blocks: the position starts again in each.
        let packed = run(Command::new("xz")
            .args(["-c", "-T1", "--block-size=100001"])
            .args(filters)
            .arg("--lzma2=preset=0")
            .arg(&plain));
        fs::write(&path, &packed).unwrap();
        let expected = chains();
        assert_eq!(expected.len(), 3);
        for chain in &expected {
            // Some start offsets are listed in KiB, so only the names count.
            let names = |chain: &str| {
                chain
                    .split(' ')
                    .map(|filter| filter.split('=').next().unwrap().to_owned())
                    .collect::<Vec<_>>()
            };
            let given = [&filters.join(" "), "--lzma2"].join(" ");
            assert_eq!(names(chain), names(&given));
        }
        for contents in [&replacement[..], &replacement[..100_013], b"\xE8", b""] {
            let mut tx = Loader::from_bytes(packed.clone(), "payload.xz")
                .edit()
                .unwrap();
            assert!(tx.read("payload").unwrap() == source, "{filters:?}");
            tx.replace("payload", contents).unwrap();
            fs::write(&path, tx.commit_bytes().unwrap()).unwrap();
            let unpacked = run(Command::new("xz").arg("-dc").arg(&path));
            assert!(unpacked == contents, "{filters:?}, {}", contents.len());
            assert_eq!(chains(), expected);
        }
    }
}

#[test]
#[ignore = "independent XZ filter audit requires xz"]
fn audit_xz_filters() {
    use std::fs;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("payload.xz");
    let plain = dir.path().join("payload");
    fs::write(&plain, b"original data".repeat(512)).unwrap();
    let run = |cmd: &mut Command| {
        let result = cmd.output().unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        result.stdout
    };
    let list = || {
        let bytes = run(Command::new("xz").args(["--robot", "-lvv"]).arg(&path));
        String::from_utf8(bytes).unwrap()
    };
    for delta in [false, true] {
        let mut cmd = Command::new("xz");
        cmd.arg("-c");
        if delta {
            cmd.arg("--delta=dist=4");
        }
        let encoded = run(cmd.arg("--lzma2").arg(&plain));
        fs::write(&path, &encoded).unwrap();
        assert_eq!(list().contains("--delta=dist=4"), delta);
        let replacement = b"replacement bytes".repeat(1024);
        let mut tx = Loader::from_bytes(encoded, "payload.xz").edit().unwrap();
        tx.replace("payload", &replacement[..]).unwrap();
        fs::write(&path, tx.commit_bytes().unwrap()).unwrap();
        assert_eq!(run(Command::new("xz").arg("-dc").arg(&path)), replacement);
        let after = list();
        assert!(after.contains("--lzma2"));
        assert_eq!(after.contains("--delta=dist=4"), delta);
        println!(
            "XZ Delta={delta}: output Delta={}",
            after.contains("--delta=dist=4")
        );
    }
    // Each block can declare an independent filter chain and dictionary.
    let original = run(Command::new("xz")
        .args([
            "-c",
            "--filters1=delta:dist=4 lzma2:dict=64KiB",
            "--filters2=delta:dist=2 delta:dist=8 lzma2:dict=256KiB",
            "--block-list=1:200,2:0",
        ])
        .arg(&plain));
    fs::write(&path, &original).unwrap();
    let chains = |listing: String| {
        listing
            .lines()
            .filter(|line| line.starts_with("block\t"))
            .map(|line| line.rsplit('\t').next().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let expected = chains(list());
    let replacement = b"changed two-block XZ".repeat(563);
    let mut tx = Loader::from_bytes(original, "payload.xz").edit().unwrap();
    tx.replace("payload", &replacement[..]).unwrap();
    fs::write(&path, tx.commit_bytes().unwrap()).unwrap();
    assert_eq!(run(Command::new("xz").arg("-dc").arg(&path)), replacement);
    assert_eq!(chains(list()), expected);
    for contents in [b"".as_slice(), b"regrown"] {
        let mut tx = Loader::from_bytes(fs::read(&path).unwrap(), "payload.xz")
            .edit()
            .unwrap();
        tx.replace("payload", contents).unwrap();
        fs::write(&path, tx.commit_bytes().unwrap()).unwrap();
        assert_eq!(run(Command::new("xz").arg("-dc").arg(&path)), contents);
        assert_eq!(chains(list()), expected);
    }
}
