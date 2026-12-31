//! Zstandard traversal and archive transactions.
#![cfg(feature = "common")]
use unretro::{ContainerFormat, EntryType, Loader, VisitAction, detect_format};

// zstd -c on "initial", with checksum and unknown content size.
const FRAME: &[u8] = b"\x28\xb5\x2f\xfd\x04\x58\x39\x00\x00initial\xc8\x20\x52\xb3";
const SKIP: &[u8] = b"\x50\x2a\x4d\x18\x03\0\0\0abc";

fn unpack(bytes: &[u8]) -> Vec<u8> {
    let mut seen = Vec::new();
    let report = Loader::from_bytes(bytes.to_vec(), "a.txt.zst")
        .visit_with_report(EntryType::Leaves, |entry| {
            assert_eq!(entry.path, "a.txt.zst/a.txt");
            assert_eq!(
                entry.metadata.unwrap().compression_method.as_deref(),
                Some("zstd")
            );
            seen.push(entry.data.to_vec());
            Ok(VisitAction::Continue)
        })
        .unwrap();
    assert!(report.diagnostics.is_empty(), "{report:?}");
    assert_eq!(seen.len(), 1);
    seen.pop().unwrap()
}

#[test]
fn huffman_literals_and_matches_from_reference_encoder() {
    // zstd -c on the sequence below, including compressed Huffman weights.
    let packed = &[
        0x28, 0xb5, 0x2f, 0xfd, 0x04, 0x58, 0xb5, 0x03, 0x00, 0x62, 0xc9, 0x19, 0x13, 0xa0, 0xa5,
        0x1d, 0x8c, 0x6c, 0xdb, 0x7e, 0x26, 0x7a, 0x0a, 0x57, 0xba, 0x91, 0xff, 0xff, 0xff, 0xff,
        0x14, 0x01, 0x03, 0x95, 0xeb, 0x92, 0x03, 0xdc, 0x27, 0x5b, 0x88, 0x44, 0x7e, 0x69, 0xc6,
        0x64, 0xc2, 0x21, 0x49, 0xcd, 0xf5, 0x7e, 0x8b, 0xf0, 0x05, 0x58, 0xf5, 0x1a, 0xb4, 0xf0,
        0xce, 0x67, 0x03, 0x9a, 0x99, 0xa9, 0x81, 0x3d, 0xec, 0x1f, 0x0c, 0xcd, 0x76, 0x19, 0x60,
        0x5d, 0x94, 0xfd, 0x53, 0x37, 0x4d, 0xe4, 0x04, 0x93, 0x90, 0x0f, 0xd9, 0x31, 0x74, 0x5d,
        0x3e, 0x05, 0xc2, 0x5a, 0xf2, 0x8b, 0x01, 0xe7, 0x15, 0x2b, 0x8e, 0xea, 0xcd, 0x72, 0x23,
        0x54, 0xf2, 0xe6, 0xf6, 0x54, 0x61, 0x5c, 0xc9, 0xed, 0x0a, 0x03, 0x00, 0xb8, 0x92, 0xac,
        0xf6, 0x4c, 0x85, 0x34, 0x2d, 0xf0, 0x05, 0x98, 0x2c, 0xe4, 0xb2,
    ];
    let expected: Vec<_> = (0..1024)
        .map(|i| b'a' + ((i * i / 7 + i * 19) % 23) as u8)
        .collect();
    assert_eq!(unpack(packed), expected);
    for end in 4..packed.len() {
        let report = Loader::from_bytes(packed[..end].to_vec(), "a.zst")
            .visit_with_report(EntryType::Leaves, |_| {
                panic!("truncated stream yielded data")
            })
            .unwrap();
        assert!(report.has_root_failures(), "cut at {end}");
    }
}

#[test]
fn detects_by_content_and_joins_frames() {
    let input = [SKIP, FRAME, SKIP, FRAME, SKIP].concat();
    assert_eq!(
        detect_format("unknown", Some(&input)),
        Some(ContainerFormat::Zstd)
    );
    assert_eq!(detect_format("a.zst", Some(b"plain")), None);
    assert_eq!(unpack(&input), b"initialinitial");
}

#[test]
fn rejects_damage_before_delivery() {
    let mut bad = FRAME.to_vec();
    *bad.last_mut().unwrap() ^= 1;
    for data in [
        [FRAME, &bad].concat(),
        FRAME[..FRAME.len() - 1].to_vec(),
        [FRAME, b"junk"].concat(),
        b"\x28\xb5\x2f\xfd\x20\x02\x09\0\0a".to_vec(),
        b"\x28\xb5\x2f\xfd\x01\x38\x01\x01\0\0".to_vec(),
        b"\x28\xb5\x2f\xfd\x00\xff\x01\0\0".to_vec(),
    ] {
        let report = Loader::from_bytes(data, "test.zst")
            .visit_with_report(EntryType::Leaves, |_| panic!("partial output"))
            .unwrap();
        assert!(report.has_root_failures(), "{report:?}");
    }
}

#[cfg(feature = "edit")]
mod edit {
    use super::*;
    use std::{io::Write, process::Command};
    use unretro::{EditErrorKind, EditLimits, Error};

    fn replace(data: &[u8]) -> Vec<u8> {
        let mut tx = Loader::from_bytes(FRAME.to_vec(), "a.txt.zst")
            .edit()
            .unwrap();
        assert_eq!(tx.read("a.txt").unwrap(), b"initial");
        tx.replace("a.txt", data).unwrap();
        assert_eq!(tx.read("a.txt").unwrap(), data);
        tx.commit_bytes().unwrap()
    }

    #[test]
    fn staged_and_reopened_frames() {
        for data in [
            vec![],
            vec![42; 300000],
            b"repeated text".repeat(22000),
            (0..=255).collect(),
        ] {
            let packed = replace(&data);
            assert_eq!(packed[..6], FRAME[..6]);
            assert_eq!(unpack(&packed), data);
        }
        let joined = [FRAME, FRAME].concat();
        let mut tx = Loader::from_bytes(joined.clone(), "a.txt.zst")
            .edit()
            .unwrap();
        assert_eq!(tx.read("a.txt").unwrap(), b"initialinitial");
        tx.replace("a.txt", b"new").unwrap();
        let packed = tx.commit_bytes().unwrap();
        assert_eq!(packed.windows(4).filter(|w| *w == &FRAME[..4]).count(), 2);
        assert_eq!(unpack(&packed), b"new");
        let tx = Loader::from_bytes(joined.clone(), "a.txt.zst")
            .edit()
            .unwrap();
        assert_eq!(tx.commit_bytes().unwrap(), joined);
    }

    #[test]
    fn rejects_unpreservable_layouts_and_limits() {
        for data in [
            [SKIP, FRAME].concat(),
            [FRAME, SKIP].concat(),
            [FRAME, b"x"].concat(),
            FRAME[..FRAME.len() - 1].to_vec(),
        ] {
            assert!(Loader::from_bytes(data, "a.zst").edit().is_err());
        }
        for members in [true, false] {
            let mut limits = EditLimits::default();
            if members {
                limits.max_members = 1
            } else {
                limits.max_retained_bytes = 13
            }
            let result =
                Loader::from_bytes([FRAME, FRAME].concat(), "a.zst").edit_with_limits(limits);
            assert!(
                matches!(result,Err(Error::Edit(err)) if err.kind==EditErrorKind::ResourceLimit)
            );
        }
    }

    #[test]
    fn large_tar_streams_and_accepts_nested_edits() {
        let mut tar = tar::Builder::new(Vec::new());
        let data = b"abcdefghi".repeat(1 << 19);
        for i in 0..4 {
            let mut h = tar::Header::new_ustar();
            h.set_size(data.len() as u64);
            h.set_mode(0o644);
            tar.append_data(&mut h, format!("file{i}"), data.as_slice())
                .unwrap();
        }
        let raw = tar.into_inner().unwrap();
        let packed = replace(&raw);
        assert!(packed.len() < raw.len() / 10);
        let mut seen = 0;
        Loader::from_bytes(packed.clone(), "a.tzst")
            .announcing_wrapped_archives()
            .visit(EntryType::All, |e| {
                if seen == 0 {
                    assert_eq!(e.path, "a.tzst/a.tar");
                    assert!(e.data.is_empty());
                    assert_eq!(e.size(), raw.len() as u64);
                } else {
                    assert!(e.data == data)
                }
                seen += 1;
                Ok(VisitAction::Continue)
            })
            .unwrap();
        assert_eq!(seen, 5);
        let mut tx = Loader::from_bytes(packed, "a.tar.zst").edit().unwrap();
        tx.container("a.tar")
            .unwrap()
            .replace("file2", b"updated")
            .unwrap();
        let mut reopened = Loader::from_bytes(tx.commit_bytes().unwrap(), "a.tar.zst")
            .edit()
            .unwrap();
        assert_eq!(
            reopened.container("a.tar").unwrap().read("file2").unwrap(),
            b"updated"
        );
    }

    #[test]
    #[ignore = "requires system zstd"]
    fn interoperates_with_zstd() {
        let data = include_bytes!("../docs/USAGE.md").repeat(5);
        for input in [vec![], vec![0; 200000], data] {
            let mut source = tempfile::NamedTempFile::new().unwrap();
            source.write_all(&input).unwrap();
            for level in ["-1", "-3", "-9", "-19"] {
                let output = Command::new("zstd")
                    .args(["-qc", level])
                    .arg(source.path())
                    .output()
                    .unwrap();
                assert!(output.status.success());
                assert!(unpack(&output.stdout) == input);
                let mut tx = Loader::from_bytes(output.stdout, "a.zst").edit().unwrap();
                let mut replacement = input.clone();
                replacement.extend_from_slice(b"edited");
                tx.replace("a", replacement.clone()).unwrap();
                let mut packed = tempfile::NamedTempFile::new().unwrap();
                packed.write_all(&tx.commit_bytes().unwrap()).unwrap();
                let decoded = Command::new("zstd")
                    .arg("-dc")
                    .arg(packed.path())
                    .output()
                    .unwrap();
                assert!(
                    decoded.status.success(),
                    "{}",
                    String::from_utf8_lossy(&decoded.stderr)
                );
                assert!(decoded.stdout == replacement);
            }
        }
    }
}
