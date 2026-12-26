//! `FreeArc` archives: synthetic ones from `testdata/freearc/` (see its
//! README) and the `freearc` corpus of the unretro-samples repository.
//!
//! Expected contents come from the original programs, not from this crate.
#![cfg(feature = "dos")]

mod common;

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use unretro::{ContainerFormat, EntryType, Loader, Timestamp, VisitAction, detect_format};

fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(u32::MAX, |crc, &byte| {
        (0..8).fold(crc ^ u32::from(byte), |crc, _| {
            (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg())
        })
    })
}

// What an archive lists, sorted by path, and the messages about the rest.
struct Listing {
    format: Option<ContainerFormat>,
    files: Vec<(String, usize, u32)>,
    times: Vec<Option<Timestamp>>,
    messages: Vec<String>,
}

fn listing(path: &Path) -> Listing {
    let prefix = format!("{}/", path.display()).replace('\\', "/");
    let mut files = Vec::new();
    let mut times = Vec::new();
    let report = Loader::from_path(path)
        .with_max_depth(1)
        .visit_with_report(EntryType::All, |entry| {
            let path = entry.path.replace('\\', "/");
            let relative = path.strip_prefix(&prefix).unwrap_or(&path);
            files.push((relative.to_string(), entry.data.len(), crc32(entry.data)));
            times.push(entry.metadata.and_then(|metadata| metadata.modified));
            Ok(VisitAction::Continue)
        })
        .unwrap();
    files.sort();
    Listing {
        format: report.root_format,
        files,
        times,
        messages: report
            .diagnostics
            .iter()
            .map(|diagnostic| diagnostic.message.clone())
            .collect(),
    }
}

fn archive(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("testdata/freearc/archives")
        .join(name)
}

// =============================================================================
// Synthetic archives
// =============================================================================

const CONTENTS: [(&str, usize, u32); 6] = [
    ("a.txt", 200, 0x7B54_CCD2),
    ("b.exe", 700, 0x7C3D_8F43),
    ("c.dat", 1209, 0x9445_89F7),
    ("sub/d.wav", 444, 0x5035_1856),
    ("sub/zero.txt", 0, 0),
    ("sub/é.txt", 5, 0x98AD_42B5),
];

#[test]
fn synthetic_archives_have_the_documented_contents() {
    let mut seen = 0;
    for entry in std::fs::read_dir(archive("")).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_str().unwrap();
        seen += 1;
        let found = listing(&path);
        if name == "v051-headers-encrypted.arc" {
            assert!(found.files.is_empty());
            assert!(found.messages[0].contains("encrypted"), "{name}");
            continue;
        }
        assert_eq!(found.format, Some(ContainerFormat::FreeArc), "{name}");
        // Without their data only empty files can be had.
        let reason = match name {
            "v051-data-encrypted.arc" => Some("is encrypted with aes-256/ctr"),
            "v051-no-data.arc" | "v051-crc-only.arc" => Some("is not stored in the archive"),
            _ => None,
        };
        let expected: Vec<_> = CONTENTS
            .iter()
            .filter(|(_, size, _)| reason.is_none() || *size == 0)
            .map(|&(path, size, crc)| (path.to_string(), size, crc))
            .collect();
        assert_eq!(found.files, expected, "{name}");
        assert!(
            found
                .times
                .iter()
                .all(|&time| time == Some(Timestamp::utc(0x4987_C272))),
            "{name}: {:?}",
            found.times
        );
        match reason {
            None => assert!(found.messages.is_empty(), "{name}: {:?}", found.messages),
            Some(reason) => {
                let message = found.messages.join("\n");
                assert!(message.contains(reason), "{name}: {message}");
                assert!(message.contains("(and 4 more)"), "{name}: {message}");
            }
        }
    }
    assert_eq!(seen, 16);
}

#[test]
fn damaged_archives_do_not_panic() {
    for name in [
        "v051-chain.arc",
        "v051-default.arc",
        "v051-recovery.arc",
        "v040-ucs4-comment.arc",
        "v060-4x4-lzma.arc",
        "v060-dict-lzma.arc",
        "v051-headers-encrypted.arc",
    ] {
        let data = std::fs::read(archive(name)).unwrap();
        let read = |bytes: Vec<u8>| {
            let mut total = 0;
            Loader::from_bytes(bytes, "damaged.arc")
                .with_max_depth(1)
                .visit(EntryType::All, |entry| {
                    total += entry.data.len();
                    Ok(VisitAction::Continue)
                })
                .unwrap();
            assert!(total <= 1 << 20, "{name}: {total}");
        };
        for len in (0..data.len()).step_by(7) {
            read(data[..len].to_vec());
        }
        for at in 0..data.len() {
            let mut bad = data.clone();
            bad[at] ^= 0x41;
            read(bad);
        }
    }
}

// =============================================================================
// Sets of files inside an archive
// =============================================================================

fn number(value: usize) -> Vec<u8> {
    let extra = (0..8).find(|extra| value < 1 << (7 * (extra + 1))).unwrap();
    let raw = ((value as u64) << (extra + 1)) | ((1 << extra) - 1);
    raw.to_le_bytes()[..=extra].to_vec()
}

fn control(kind: usize, body: &[u8], distance: Option<usize>) -> Vec<u8> {
    [
        number(kind),
        b"storing\0".to_vec(),
        distance.map(number).unwrap_or_default(),
        number(body.len()),
        number(body.len()),
        crc32(body).to_le_bytes().to_vec(),
    ]
    .concat()
}

fn with_descriptor(kind: usize, body: &[u8]) -> Vec<u8> {
    let descriptor = [&b"ArC\x01"[..], &control(kind, body, None)].concat();
    let crc = crc32(&descriptor).to_le_bytes();
    [body, &descriptor, &crc].concat()
}

// One solid block in the folder `disk`, by `method`.
fn packed(files: &[(String, Vec<u8>)], method: &str) -> Vec<u8> {
    let plain: Vec<u8> = files.iter().flat_map(|file| file.1.clone()).collect();
    let word = |value: usize| (value as u32).to_le_bytes();
    let block = if method == "rep" {
        [
            &word(1 << 20)[..],
            &word(plain.len() + 8),
            &word(0),
            &word(plain.len()),
            &plain,
            &word(0),
        ]
        .concat()
    } else {
        plain
    };
    let mut directory = [
        number(1),
        number(files.len()),
        format!("{method}\0").into_bytes(),
        number(block.len()),
        number(block.len()),
        number(1),
        b"disk\0".to_vec(),
    ]
    .concat();
    for (name, _) in files {
        directory.extend([name.as_bytes(), &[0]].concat());
    }
    directory.extend(vec![0; files.len()]);
    for (_, data) in files {
        directory.extend(number(data.len()));
    }
    directory.extend(vec![0; files.len() * 5]);
    for (_, data) in files {
        directory.extend(crc32(data).to_le_bytes());
    }
    directory.push(0);

    let end = with_descriptor(3, &directory);
    let footer = [
        number(1),
        control(3, &directory, Some(end.len())),
        vec![0; 4],
    ]
    .concat();
    [
        with_descriptor(1, b"ArC\x01\0\0\x06\x07"),
        block,
        end,
        with_descriptor(4, &footer),
    ]
    .concat()
}

#[test]
fn installshield_sets_in_an_archive_are_listed_once() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/installshield-cabinet");
    let manifest = std::fs::read_to_string(root.join("MANIFEST.tsv")).unwrap();
    for set in ["v50", "v52", "v6", "v17"] {
        let mut files: Vec<_> = std::fs::read_dir(root.join(set))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .map(|path| {
                let name = path.file_name().unwrap().to_str().unwrap().to_string();
                (name, std::fs::read(&path).unwrap())
            })
            .collect();
        files.sort();
        let mut expected: Vec<_> = manifest
            .lines()
            .map(|line| line.split('\t').collect::<Vec<_>>())
            .filter(|fields| fields[0] == set)
            .map(|fields| {
                (
                    fields[1].to_string(),
                    fields[2].parse::<usize>().unwrap(),
                    u32::from_str_radix(fields[3], 16).unwrap(),
                )
            })
            .collect();
        expected.sort();
        assert!(!expected.is_empty());
        for method in ["storing", "rep"] {
            for reverse in [false, true] {
                let mut files = files.clone();
                if reverse {
                    files.reverse();
                }
                let mut found = Vec::new();
                let report = Loader::from_bytes(packed(&files, method), "setup.bin")
                    .visit_with_report(EntryType::Leaves, |entry| {
                        let path = entry.path.strip_prefix("setup.bin/disk/").unwrap();
                        let (_, member) = path.split_once('/').unwrap_or(("", path));
                        found.push((member.to_string(), entry.data.len(), crc32(entry.data)));
                        Ok(VisitAction::Continue)
                    })
                    .unwrap();
                found.sort();
                assert_eq!(found, expected, "{set} {method} {reverse}");
                assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
            }
        }
    }
}

// AppleDouble file with a type and creator only.
#[cfg(feature = "macintosh")]
fn sidecar() -> Vec<u8> {
    let mut data = vec![0, 5, 0x16, 7, 0, 2, 0, 0];
    data.extend([0; 16]);
    data.extend([0, 1, 0, 0, 0, 9, 0, 0, 0, 38, 0, 0, 0, 32]);
    data.extend(b"TEXTttxt");
    data.extend([0; 24]);
    data
}

#[cfg(feature = "macintosh")]
#[test]
fn every_file_of_a_solid_block_gets_its_mac_metadata() {
    let mut files = Vec::new();
    for index in 0..100u8 {
        // No common stem, or they would be taken for a set.
        let name: String = format!("{index}")
            .bytes()
            .map(|b| (b - b'0' + b'a') as char)
            .collect();
        files.push((format!("{name}.txt"), vec![index; 40_000]));
        files.push((format!("._{name}.txt"), sidecar()));
    }
    let mut found = 0;
    let report = Loader::from_bytes(packed(&files, "rep"), "mac.arc")
        .visit_with_report(EntryType::All, |entry| {
            let metadata = entry.metadata.unwrap();
            assert_eq!(metadata.creator_code, Some(*b"ttxt"), "{}", entry.path);
            found += 1;
            Ok(VisitAction::Continue)
        })
        .unwrap();
    assert_eq!(found, 100);
    assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
}

// =============================================================================
// Corpus
// =============================================================================

struct Row<'a> {
    path: String,
    size: u64,
    crc: u32,
    method: &'a str,
}

fn is_encrypted(archive: &str) -> bool {
    archive.contains("-enc-")
}

#[test]
fn corpus_matches_its_manifest() {
    let Some(corpus) = common::corpus("freearc") else {
        return;
    };
    let manifest = std::fs::read_to_string(corpus.join("MANIFEST.tsv")).unwrap();
    let mut expected = BTreeMap::<&str, Vec<Row<'_>>>::new();
    for line in manifest.lines().skip(1) {
        let fields: Vec<_> = line.split('\t').collect();
        let [archive, _, _, path, size, crc, method, _] = fields[..] else {
            panic!("manifest line {line:?}");
        };
        let rows = expected.entry(archive).or_default();
        if path != "(no files)" {
            rows.push(Row {
                // The library does not let a path leave its archive.
                path: path.replace("../", "_/"),
                size: size.parse().unwrap(),
                crc: u32::from_str_radix(crc, 16).unwrap(),
                method,
            });
        }
    }
    assert!(expected.len() > 60, "{} archives", expected.len());

    let mut problems = String::new();
    let (mut read, mut refused) = (0, 0);
    for (archive, rows) in expected {
        let found = listing(&corpus.join(archive));
        if archive.starts_with("synth-fanext-") {
            // FreeArc'Next is another format.
            if found.format.is_some() || !found.files.is_empty() {
                writeln!(problems, "{archive}: opened as {:?}", found.format).unwrap();
            }
            continue;
        }
        let headers_encrypted = archive.contains("-enc-hp");
        if found.format != Some(ContainerFormat::FreeArc) && !headers_encrypted {
            writeln!(problems, "{archive}: opened as {:?}", found.format).unwrap();
        }
        let mut readable = 0;
        for row in &rows {
            let stored = !is_encrypted(archive) && !matches!(row.method, "fake" | "crc");
            if !stored && (row.size > 0 || headers_encrypted) {
                refused += 1;
                continue;
            }
            readable += 1;
            if !found.files.iter().any(|(path, size, crc)| {
                *path == row.path && *size as u64 == row.size && *crc == row.crc
            }) {
                writeln!(problems, "{archive}: {} ({})", row.path, row.method).unwrap();
            }
        }
        read += readable;
        if found.files.len() != readable {
            let paths: Vec<_> = found.files.iter().map(|file| &file.0).collect();
            writeln!(problems, "{archive}: {readable} expected, {paths:?}").unwrap();
        }
        if found.messages.is_empty() != (readable == rows.len()) {
            writeln!(problems, "{archive}: {:?}", found.messages).unwrap();
        }
    }
    println!("{read} files read, {refused} without readable data");
    assert!(problems.is_empty(), "{problems}");
}

#[test]
fn corpus_self_extractors_are_detected_and_other_programs_are_not() {
    let Some(corpus) = common::corpus("freearc") else {
        return;
    };
    let mut seen = 0;
    for entry in std::fs::read_dir(&corpus).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_str().unwrap();
        if !name.contains("sfx") {
            continue;
        }
        seen += 1;
        let data = std::fs::read(&path).unwrap();
        assert_eq!(
            detect_format(name, Some(&data)),
            Some(ContainerFormat::FreeArc),
            "{name}"
        );
        // The stub alone is a program that has the signature as data.
        let end = data.len() - 40;
        assert_ne!(
            detect_format(name, Some(&data[..end])),
            Some(ContainerFormat::FreeArc),
            "{name}"
        );
    }
    assert_eq!(seen, 8);
}
