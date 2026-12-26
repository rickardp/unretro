//! Exact-length replacements in single-view cooked optical images.
#![cfg(all(feature = "edit", feature = "dos"))]
use std::io::Read;
use std::process::Command;
use unretro::Loader;

fn inflate(gz: &[u8]) -> Vec<u8> {
    let mut b = Vec::new();
    flate2::read::GzDecoder::new(gz)
        .read_to_end(&mut b)
        .unwrap();
    b
}
fn checked(program: &str, args: &[&str]) -> Option<Vec<u8>> {
    match Command::new(program).args(args).output() {
        Ok(o) => {
            assert!(
                o.status.success(),
                "{program}: {} {}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            );
            Some(o.stdout)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => panic!("{program}: {e}"),
    }
}
#[test]
fn optical_records_keep_positions_and_reopen_in_an_independent_reader() {
    for (kind, key, original, updated) in [
        (
            "iso",
            "docs/note.txt",
            include_bytes!("../testdata/optical-edit/plain.iso.gz").as_slice(),
            b"modified".as_slice(),
        ),
        (
            "udf",
            "tiny.txt",
            include_bytes!("../testdata/udf/udf-only-102.iso.gz").as_slice(),
            b"other".as_slice(),
        ),
    ] {
        let b = inflate(original);
        let mut tx = Loader::from_bytes(b.clone(), "files.iso")
            .edit()
            .unwrap_or_else(|e| panic!("{kind}: {e}"));
        assert!(tx.replace(key, []).is_err());
        assert!(tx.add("new", []).is_err());
        tx.replace(key, updated).unwrap();
        let new = tx.commit_bytes().unwrap();
        assert_eq!(b.len(), new.len());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("new.iso");
        std::fs::write(&path, new.clone()).unwrap();
        Loader::from_bytes(new, "files.iso").edit().unwrap();
        let name = if kind == "iso" { "DOCS/NOTE.TXT" } else { key };
        if let Some(actual) = checked(
            "7z",
            &[
                "e",
                &format!("-t{kind}"),
                "-so",
                path.to_str().unwrap(),
                name,
            ],
        ) {
            assert_eq!(actual, updated);
        }
        if kind == "iso" {
            let extracted = dir.path().join("note");
            if checked(
                "xorriso",
                &[
                    "-osirrox",
                    "on",
                    "-indev",
                    path.to_str().unwrap(),
                    "-extract",
                    "/DOCS/NOTE.TXT",
                    extracted.to_str().unwrap(),
                ],
            )
            .is_some()
            {
                assert_eq!(std::fs::read(extracted).unwrap(), updated);
            }
        } else {
            checked("fsck_udf", &["-n", "-f", path.to_str().unwrap()]);
        }
    }
}
#[test]
fn rejects_bridged_multisession_boot_and_virtual_volume_images() {
    for fixture in [
        include_bytes!("../testdata/udf/bridge.iso.gz").as_slice(),
        include_bytes!("../testdata/iso/ms-grown.iso.gz").as_slice(),
        include_bytes!("../testdata/iso/et-floppy.iso.gz").as_slice(),
        include_bytes!("../testdata/udf/empty-150-vat.img.gz").as_slice(),
    ] {
        assert!(
            Loader::from_bytes(inflate(fixture), "unsupported.iso")
                .edit()
                .is_err()
        );
    }
}

#[test]
fn rejects_file_extent_pointing_into_the_directory() {
    let mut iso = inflate(include_bytes!("../testdata/optical-edit/plain.iso.gz"));
    let name = iso.windows(10).position(|w| w == b"NOTE.TXT;1").unwrap();
    let record = name - 33;
    let directory = (record / 2048) as u32;
    iso[record + 2..record + 6].copy_from_slice(&directory.to_le_bytes());
    iso[record + 6..record + 10].copy_from_slice(&directory.to_be_bytes());
    assert!(Loader::from_bytes(iso, "alias.iso").edit().is_err());
}

#[test]
fn rejects_checksum_correct_udf_extent_alias() {
    let mut bytes = inflate(include_bytes!("../testdata/udf/udf-only-102.iso.gz"));
    let word = |b: &[u8]| u32::from_le_bytes(b[..4].try_into().unwrap()) as usize;
    let partition = word(&bytes[22 * 2048 + 188..]);
    let fid = bytes.windows(9).position(|w| w == b"\x08tiny.txt").unwrap() - 38;
    let file = word(&bytes[fid + 24..]);
    let dir = word(&bytes[fid + 12..]);
    let fe = &mut bytes[(partition + file) * 2048..(partition + file + 1) * 2048];
    let at = 176 + word(&fe[168..]) + 4;
    fe[at..at + 4].copy_from_slice(&(dir as u32).to_le_bytes());
    let count = u16::from_le_bytes(fe[10..12].try_into().unwrap()) as usize;
    let mut crc = 0u16;
    for b in &fe[16..16 + count] {
        crc ^= u16::from(*b) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 {
                (crc << 1) ^ 0x1021
            } else {
                crc << 1
            };
        }
    }
    fe[8..10].copy_from_slice(&crc.to_le_bytes());
    fe[4] = 0;
    fe[4] = fe[..16].iter().fold(0u8, |n, b| n.wrapping_add(*b));
    assert!(Loader::from_bytes(bytes, "alias.udf").edit().is_err());
}
