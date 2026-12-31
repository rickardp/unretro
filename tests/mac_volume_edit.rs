//! Fork replacement of the same size across Macintosh volumes.
#![cfg(all(feature = "edit", feature = "macintosh"))]
use flate2::read::GzDecoder;
use std::io::Read;
use unretro::Loader;

fn image(gzip: &[u8]) -> Vec<u8> {
    let mut v = Vec::new();
    GzDecoder::new(gzip).read_to_end(&mut v).unwrap();
    v
}
const MFS: &[u8] = include_bytes!("../testdata/mac-edit/mfs.img.gz");
#[test]
fn changes_only_existing_fork_bytes_on_four_mac_filesystems() {
    for (data, sensitive, resizes) in [
        (MFS, false, false),
        (
            include_bytes!("../testdata/mac-edit/classic.img.gz").as_slice(),
            false,
            true,
        ),
        (
            include_bytes!("../testdata/mac-edit/plus.img.gz").as_slice(),
            false,
            true,
        ),
        (
            include_bytes!("../testdata/mac-edit/hfsx.img.gz").as_slice(),
            true,
            true,
        ),
    ] {
        let source = image(data);
        let mut tx = Loader::from_bytes(source.clone(), "disk.img")
            .edit()
            .unwrap();
        if !resizes {
            assert!(tx.replace("Readme", b"larger than the extent").is_err());
            assert!(tx.add("new", b"").is_err());
            assert!(tx.add_directory("new").is_err());
            assert!(tx.delete("Readme").is_err());
        }
        if sensitive {
            assert!(tx.replace("readme", b"replaced").is_err());
        }
        tx.replace("Readme", b"replaced").unwrap();
        let out = tx.commit_bytes().unwrap();
        let p = source.windows(8).position(|w| w == b"original").unwrap();
        let mut expected = source;
        expected[p..p + 8].copy_from_slice(b"replaced");
        assert_eq!(out.len(), expected.len());
        assert!(out == expected);
    }
}
#[test]
fn locked_file_is_unsupported_rather_than_missing() {
    let mut bytes = image(MFS);
    let name = bytes.windows(6).position(|w| w == b"Readme").unwrap();
    bytes[name - 51] |= 1;
    let mut tx = Loader::from_bytes(bytes, "volume").edit().unwrap();
    let Err(unretro::Error::Edit(err)) = tx.replace("Readme", b"replaced") else {
        panic!("a locked file was replaced");
    };
    assert_eq!(err.kind, unretro::EditErrorKind::UnsupportedMember);
}
#[test]
fn rejects_dirty_hfs_and_invalid_mfs_allocation() {
    let mut bytes = image(include_bytes!("../testdata/mac-edit/plus.img.gz"));
    bytes[1024 + 6] &= !1;
    assert!(Loader::from_bytes(bytes, "volume").edit().is_err());
    let mut bytes = image(MFS);
    bytes[1088..1090].fill(0);
    assert!(Loader::from_bytes(bytes, "volume").edit().is_err());
}

#[test]
fn mfs_batch_updates_both_forks_and_preserves_the_allocation_map() {
    let source = image(MFS);
    let mut tx = Loader::from_bytes(source.clone(), "retro.img")
        .edit()
        .unwrap();
    tx.replace("Readme", b"replaced").unwrap();
    tx.replace("Readme/..namedfork/rsrc", b"new fork").unwrap();
    let out = tx.commit_bytes().unwrap();
    let mut expected = source;
    for (before, after) in [(b"original", b"replaced"), (b"Resource", b"new fork")] {
        let at = expected.windows(8).position(|s| s == before).unwrap();
        expected[at..at + 8].copy_from_slice(after);
    }
    assert!(out == expected);
}

#[test]
fn verified_udif_updates_its_checksums_and_limits_decoded_storage() {
    use unretro::{EditErrorKind, EditLimits, Error};
    let source = image(include_bytes!("../testdata/mac-edit/mfs-udco.dmg.gz"));
    let limited = {
        let mut limits = EditLimits::default();
        limits.max_retained_bytes = 512;
        limits
    };
    assert!(
        matches!(Loader::from_bytes(source.clone(),"disk.dmg").edit_with_limits(limited), Err(Error::Edit(e)) if e.kind == EditErrorKind::ResourceLimit)
    );
    let mut tx = Loader::from_bytes(source.clone(), "disk.dmg")
        .edit()
        .unwrap();
    tx.replace("Readme", b"modified").unwrap();
    let output = tx.commit_bytes().unwrap();
    // The editor revalidates the packed data, the expanded run and the master CRC.
    let mut tx = Loader::from_bytes(output, "disk.dmg").edit().unwrap();
    tx.replace("Readme", b"original").unwrap();
    let restored = tx.commit_bytes().unwrap();
    let trailer = restored.len() - 512;
    assert_eq!(
        &restored[trailer + 360..trailer + 364],
        &source[source.len() - 152..source.len() - 148]
    );
    for field in [0, trailer + 88, trailer + 360] {
        let mut damaged = restored.clone();
        damaged[field] ^= 1;
        assert!(Loader::from_bytes(damaged, "disk.dmg").edit().is_err());
    }
}

fn exercise_udif_codecs(mut verify: impl FnMut(&str, &[u8], &[u8])) {
    let mut expected = image(MFS);
    let at = expected.windows(8).position(|w| w == b"original").unwrap();
    expected[4 * 512 + 24..4 * 512 + 28].copy_from_slice(&1024u32.to_be_bytes());
    expected.resize(2 * 1024 * 1024, 0);
    let original = expected[at..at + 1024].to_vec();
    let mut state = 1u32;
    let noise: Vec<u8> = (0..1024)
        .map(|_| {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            (state >> 24) as u8
        })
        .collect();
    // Each hdiutil-generated fixture has two 1 MiB runs. The untouched second
    // run has a known packed size, recorded here from its original blkx.
    for (method, fixture, untouched_size) in [
        (
            "ZLIB",
            include_bytes!("../testdata/mac-edit/mfs-udzo.dmg.gz").as_slice(),
            4596,
        ),
        (
            "BZip2",
            include_bytes!("../testdata/mac-edit/mfs-udbz.dmg.gz").as_slice(),
            45,
        ),
        (
            "XZ",
            include_bytes!("../testdata/mac-edit/mfs-ulmo.dmg.gz").as_slice(),
            280,
        ),
    ] {
        let mut source = image(fixture);
        let stored_tail = |bytes: &[u8]| {
            let trailer = bytes.len() - 512;
            let end = usize::try_from(u64::from_be_bytes(
                bytes[trailer + 32..trailer + 40].try_into().unwrap(),
            ))
            .unwrap();
            end - untouched_size..end
        };
        let untouched = source[stored_tail(&source)].to_vec();
        let mut grown = 0;
        for (i, data) in [&noise, &original].into_iter().enumerate() {
            let mut tx = Loader::from_bytes(source, "disk.dmg").edit().unwrap();
            tx.replace("Readme", data.as_slice()).unwrap();
            source = tx.commit_bytes().unwrap();
            assert_eq!(&source[stored_tail(&source)], untouched, "{method}");
            assert_eq!(
                Loader::from_bytes(source.clone(), "disk.dmg")
                    .edit()
                    .unwrap()
                    .read("Readme")
                    .unwrap(),
                *data
            );
            expected[at..at + data.len()].copy_from_slice(data);
            verify(method, &source, &expected);
            if i == 0 {
                grown = source.len();
            } else {
                assert!(source.len() < grown, "{method}: packed size must change");
            }
        }
    }
}

// The same volume in zlib chunks, which can be edited, and in LZFSE ones.
#[test]
fn lzfse_udif_is_readable_but_not_editable() {
    let zlib = image(include_bytes!("../testdata/mac-edit/mfs-udzo.dmg.gz"));
    let lzfse = image(include_bytes!("../testdata/mac-edit/mfs-ulfo.dmg.gz"));
    let entries = |data: &[u8]| {
        let mut entries = Vec::new();
        Loader::from_bytes(data.to_vec(), "mfs.dmg")
            .visit(unretro::EntryType::Leaves, |entry| {
                entries.push((entry.path.to_owned(), entry.data.to_vec()));
                Ok(unretro::VisitAction::Continue)
            })
            .unwrap();
        entries
    };
    assert!(!entries(&zlib).is_empty());
    assert_eq!(entries(&lzfse), entries(&zlib));
    assert!(Loader::from_bytes(zlib, "mfs.dmg").edit().is_ok());
    assert!(Loader::from_bytes(lzfse, "mfs.dmg").edit().is_err());
}

#[test]
fn udif_relocates_untouched_runs_and_reopens_after_recompression() {
    exercise_udif_codecs(|_, _, _| {});
}

const UDBZ_THRESHOLD: &[u8] = include_bytes!("../testdata/mac-edit/mfs-udbz-threshold.dmg.gz");

fn shrink_udif_at_expansion_limit(max_output_bytes: u64) -> unretro::Result<Vec<u8>> {
    let source = image(UDBZ_THRESHOLD);
    let limits = {
        let mut limits = unretro::EditLimits::default();
        limits.max_output_bytes = max_output_bytes;
        limits
    };
    let mut tx = Loader::from_bytes(source, "disk.dmg").edit_with_limits(limits)?;
    tx.replace("Readme", [0; 1024])?;
    tx.commit_bytes()
}

#[test]
fn shortened_udif_run_keeps_the_whole_volume_readable_within_the_output_limit() {
    use unretro::{EditErrorKind, EntryType, Error, VisitAction};
    let min_image = (17u64 * 1024 * 1024).div_ceil(1032);
    let output = shrink_udif_at_expansion_limit(min_image).unwrap();
    let source = image(UDBZ_THRESHOLD);
    assert_eq!(source.len() as u64, min_image);
    assert_eq!(output.len(), source.len());
    let xml_length = |bytes: &[u8]| {
        let field = bytes.len() - 512 + 224;
        u64::from_be_bytes(bytes[field..field + 8].try_into().unwrap())
    };
    assert!(xml_length(&output) > xml_length(&source));
    let mut found = false;
    let report = Loader::from_bytes(output, "disk.dmg")
        .with_max_depth(1)
        .visit_with_report(EntryType::All, |entry| {
            if entry.path == "disk.dmg/Readme" {
                assert_eq!(entry.data, &[0; 1024]);
                found = true;
            }
            Ok(VisitAction::Handled)
        })
        .unwrap();
    assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
    assert!(found);
    assert!(matches!(shrink_udif_at_expansion_limit(min_image - 1),
        Err(Error::Edit(error)) if error.kind == EditErrorKind::ResourceLimit));
}

#[test]
#[ignore = "requires 7zz and, on macOS, hdiutil"]
fn audit_udif_compression_methods() {
    use std::{fs, process::Command};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("disk.dmg");
    let verify = |method: &str, bytes: &[u8], expected: &[u8]| {
        fs::write(&path, bytes).unwrap();
        let run = |program: &str, args: &[&str]| {
            let result = Command::new(program)
                .args(args)
                .arg(&path)
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "{program}: {}",
                String::from_utf8_lossy(&result.stderr)
            );
            result.stdout
        };
        #[cfg(target_os = "macos")]
        run("hdiutil", &["verify"]);
        let list = run("7zz", &["l", "-slt", "-tDmg"]);
        assert!(
            String::from_utf8(list)
                .unwrap()
                .lines()
                .any(|line| line == format!("Method = {method} CRC"))
        );
        assert!(
            run("7zz", &["x", "-so", "-tDmg"]) == expected,
            "{method}: independently extracted whole disk"
        );
    };
    exercise_udif_codecs(verify);
    let mut expected = image(MFS);
    let at = expected.windows(8).position(|w| w == b"original").unwrap();
    expected[4 * 512 + 24..4 * 512 + 28].copy_from_slice(&1024u32.to_be_bytes());
    expected[at..at + 1024].fill(0);
    expected.resize(17 * 1024 * 1024, 0);
    verify(
        "BZip2",
        &shrink_udif_at_expansion_limit(u64::MAX).unwrap(),
        &expected,
    );
}

#[cfg(feature = "lisa")]
#[test]
#[ignore = "requires the external UNRETRO_SAMPLES corpus"]
fn audit_compressed_disk_images() {
    use std::{env, fs, path::PathBuf, process::Command};
    use unretro::{EntryType, VisitAction};
    fn files(name: &str, bytes: Vec<u8>) -> std::collections::BTreeMap<String, Vec<u8>> {
        let mut files = std::collections::BTreeMap::new();
        let prefix = format!("{name}/");
        let report = Loader::from_bytes(bytes, name)
            .with_max_depth(1)
            .visit_with_report(EntryType::All, |e| {
                assert!(
                    files
                        .insert(
                            e.path.strip_prefix(&prefix).unwrap().to_owned(),
                            e.data.to_vec()
                        )
                        .is_none()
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
    fn run(command: &mut Command) -> Vec<u8> {
        let result = command.output().unwrap();
        assert!(
            result.status.success(),
            "{command:?} {}",
            String::from_utf8_lossy(&result.stderr)
        );
        result.stdout
    }
    fn disk(
        name: &str,
        bytes: &[u8],
        dir: &std::path::Path,
    ) -> (Vec<u8>, Vec<std::ops::Range<usize>>, Vec<bool>) {
        if name.ends_with(".dmg") {
            let path = dir.join(name);
            fs::write(&path, bytes).unwrap();
            #[cfg(target_os = "macos")]
            run(Command::new("hdiutil").arg("verify").arg(&path));
            let listing = run(Command::new("7zz").args(["l", "-slt", "-tDmg"]).arg(&path));
            assert!(String::from_utf8(listing).unwrap().contains("ADC"));
            return (
                run(Command::new("7zz").args(["x", "-so", "-tDmg"]).arg(path)),
                vec![],
                vec![],
            );
        }
        // The two DART Best floppies use LH1 streams. Supply an LHA level-0
        // header for unar. Historical chunks may reference the initial DART
        // zero window, which ordinary LH1 readers initialize with spaces.
        // Check passthrough bytes on those tracks and recover the rewritten fork.
        assert_eq!(bytes[0], 1);
        let count = usize::from(u16::from_be_bytes([bytes[2], bytes[3]])) / 20;
        let mut pos = if count == 72 { 148 } else { 84 };
        let (mut data, mut ranges, mut methods) = (Vec::new(), Vec::new(), Vec::new());
        for entry in bytes[4..4 + 2 * count].chunks_exact(2) {
            let n = i16::from_be_bytes(entry.try_into().unwrap());
            methods.push(n != -1);
            let len = if n == -1 {
                20960
            } else {
                usize::try_from(n).unwrap()
            };
            let packed = &bytes[pos..pos + len];
            let plain = if n == -1 {
                packed.to_vec()
            } else {
                let mut header = b"-lh1-".to_vec();
                header.extend_from_slice(&(len as u32).to_le_bytes());
                header.extend_from_slice(&20960u32.to_le_bytes());
                header.extend_from_slice(&[0, 0, 0, 0, 32, 0, 1, b'x']);
                let mut lha = vec![
                    header.len() as u8,
                    header.iter().fold(0u8, |a, b| a.wrapping_add(*b)),
                ];
                lha.extend(header);
                lha.extend(packed);
                lha.push(0);
                let path = dir.join("track.lzh");
                fs::write(&path, lha).unwrap();
                run(Command::new("unar").args(["-q", "-o", "-"]).arg(path))
            };
            assert_eq!(plain.len(), 20960);
            data.extend_from_slice(&plain[..20480]);
            ranges.push(pos..pos + len);
            pos += len;
        }
        (data, ranges, methods)
    }

    let root = PathBuf::from(env::var_os("UNRETRO_SAMPLES").expect("set UNRETRO_SAMPLES"))
        .join("mac-classic");
    let dir = tempfile::tempdir().unwrap();
    for (name, member) in [
        ("dart-hfs-hypercard-2.1.dart", "Home"),
        ("dart-mfs-migration-tools.dart", "System"),
        ("music-udco.dmg", "Music"),
    ] {
        let source = fs::read(root.join(name)).unwrap();
        let mut expected = files(name, source.clone());
        let original = expected.get(member).unwrap().clone();
        let replacement = expected.get_mut(member).unwrap();
        for (i, b) in replacement.iter_mut().enumerate() {
            *b = ((i % 37) as u8).wrapping_add(0x81);
        }
        let mut tx = Loader::from_bytes(source.clone(), name)
            .edit()
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        tx.replace(member, replacement.as_slice())
            .unwrap_or_else(|e| panic!("{name}/{member}: {e}"));
        let output = tx.commit_bytes().unwrap();
        let (before, ranges, methods) = disk(name, &source, dir.path());
        let (after, out_ranges, out_methods) = disk(name, &output, dir.path());
        assert_eq!(methods, out_methods, "{name}: compression method per track");
        assert_eq!(before.len(), after.len());
        let offset = after
            .windows(replacement.len())
            .position(|w| w == replacement)
            .expect("independent extraction of replacement");
        if name.ends_with(".dmg") {
            assert_eq!(&before[offset..offset + original.len()], original);
            let mut changed = before;
            changed[offset..offset + replacement.len()].copy_from_slice(replacement);
            assert!(
                changed == after,
                "{name}: independent whole-volume extraction"
            );
        }
        if !ranges.is_empty() {
            assert_eq!(&source[..4], &output[..4]);
            let tail = ranges.last().unwrap().end;
            let out_tail = out_ranges.last().unwrap().end;
            assert_eq!(&source[tail..], &output[out_tail..]);
            for (i, (a, b)) in ranges.into_iter().zip(out_ranges).enumerate() {
                if (i + 1) * 20480 <= offset || i * 20480 >= offset + replacement.len() {
                    assert_eq!(&source[a], &output[b], "{name}: unchanged track {i}");
                }
            }
        }
        assert!(files(name, output) == expected, "{name}: all visible forks");
        println!("{name}: preserved compression and verified {member}");
    }
}
