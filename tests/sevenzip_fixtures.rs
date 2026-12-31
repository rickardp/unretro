//! `7z` archives from `testdata/7z/` (see its README). Expected contents are
//! those that were packed, not from this crate.
#![cfg(feature = "dos")]

use std::path::{Path, PathBuf};

use unretro::{
    ContainerFormat, EntryType, Loader, Metadata, Timestamp, VisitAction, VisitReport,
    detect_format,
};

const UNREADABLE: [(&str, &str); 7] = [
    ("damaged-truncated.7z", "truncated"),
    ("damaged-truncated-data.7z", "truncated"),
    ("damaged-header-crc.7z", "fails its CRC check"),
    (
        "damaged-start-header-crc.7z",
        "start of the archive is damaged",
    ),
    ("damaged-header-offset.7z", "truncated"),
    ("damaged-major-version.7z", "version 1"),
    ("damaged-file-count.7z", "the 7z header"),
];

fn fnv(data: &[u8]) -> u64 {
    data.iter().fold(0xCBF2_9CE4_8422_2325, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01B3)
    })
}

fn testdata() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/7z")
}

fn rows(table: &str) -> Vec<Vec<String>> {
    let text = std::fs::read_to_string(testdata().join(table)).unwrap();
    text.lines()
        .skip(1)
        .map(|line| line.split('\t').map(str::to_string).collect())
        .collect()
}

// Undoes the escapes of JSON; half a surrogate pair becomes U+FFFD.
fn unescape(path: &str) -> String {
    let mut out = String::new();
    let mut rest = path;
    while let Some(at) = rest.find('\\') {
        out.push_str(&rest[..at]);
        let code = &rest[at + 1..];
        let len = match code.as_bytes()[0] {
            b'u' => {
                let unit = u32::from_str_radix(&code[1..5], 16).unwrap();
                out.push(char::from_u32(unit).unwrap_or(char::REPLACEMENT_CHARACTER));
                5
            }
            b'n' => {
                out.push('\n');
                1
            }
            b't' => {
                out.push('\t');
                1
            }
            b'\\' => {
                out.push('\\');
                1
            }
            other => panic!("escape {other}"),
        };
        rest = &code[len..];
    }
    out + rest
}

// The path under which a file is offered.
fn safe(path: &str) -> String {
    let parts = path.split('/').map(|part| match part {
        "." => part.to_string(),
        ".." => "_".to_string(),
        _ => part.replace(|c: char| c.is_control() || r"\:".contains(c), "_"),
    });
    parts.collect::<Vec<_>>().join("/")
}

struct Found {
    path: String,
    size: usize,
    hash: u64,
    metadata: Metadata,
}

fn visit(loader: Loader, prefix: &str) -> (Vec<Found>, VisitReport, String) {
    let prefix = format!("{prefix}/").replace('\\', "/");
    let mut files = Vec::new();
    let report = loader
        .with_max_depth(1)
        .visit_with_report(EntryType::All, |entry| {
            let path = entry.path.replace('\\', "/");
            files.push(Found {
                path: path.strip_prefix(&prefix).unwrap_or(&path).to_string(),
                size: entry.data.len(),
                hash: fnv(entry.data),
                metadata: entry.metadata.cloned().unwrap_or_default(),
            });
            Ok(VisitAction::Continue)
        })
        .unwrap();
    let messages: Vec<_> = report
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.message.clone())
        .collect();
    let messages = messages.join("\n");
    (files, report, messages)
}

fn time(filetime: &str) -> Option<Timestamp> {
    let ticks: u64 = filetime.parse().ok()?;
    let seconds = (ticks / 10_000_000) as i64 - 11_644_473_600;
    (ticks != 0).then(|| Timestamp::utc(seconds))
}

fn check_metadata(found: &Found, row: &[String], name: &str) {
    let what = format!("{name}: {}", found.path);
    let metadata = &found.metadata;
    assert_eq!(metadata.modified, time(&row[5]), "{what}");
    assert_eq!(metadata.created, time(&row[6]), "{what}");
    let Ok(attributes) = u32::from_str_radix(&row[8], 16) else {
        assert_eq!(metadata.mode, None, "{what}");
        assert_eq!(metadata.dos_attributes, None, "{what}");
        return;
    };
    let mode = attributes >> 16;
    let text = "rwxrwxrwx".chars().enumerate().map(|(bit, symbol)| {
        let is_set = mode & (0o400 >> bit) != 0;
        let special = bit % 3 == 2 && mode & (0o4000 >> (bit / 3)) != 0;
        match (special, is_set) {
            (true, true) => ['s', 's', 't'][bit / 3],
            (true, false) => ['S', 'S', 'T'][bit / 3],
            (false, true) => symbol,
            (false, false) => '-',
        }
    });
    // Links have no mode of their own.
    let is_file = attributes & 0x8000 != 0 && mode >> 12 == 8;
    let expected = is_file.then(|| format!("-{}", text.collect::<String>()));
    assert_eq!(metadata.mode, expected, "{what}");
    let bits = (attributes & 0x8000 == 0).then_some(attributes as u8 & 0x27);
    assert_eq!(metadata.dos_attributes, bits, "{what}");
}

// Of a method that is not supported.
fn is_foreign(archive: &str) -> bool {
    archive.contains("-other-") && archive != "method-other-zstd.7z"
}

#[test]
fn archives_have_the_documented_contents() {
    let manifest = rows("manifest.tsv");
    let archives = rows("archives.tsv");
    assert_eq!(archives.len(), 146);
    for archive in archives {
        let name = &archive[0];
        let path = testdata().join(name);
        let (files, report, messages) =
            visit(Loader::from_path(&path), &path.display().to_string());
        let mut messages = messages;
        let entries: Vec<_> = manifest.iter().filter(|row| row[0] == *name).collect();
        assert!(!entries.is_empty(), "{name}");
        if let Some((_, why)) = UNREADABLE.iter().find(|(of, _)| of == name) {
            assert_eq!(entries[0][1], "unreadable", "{name}");
            assert!(files.is_empty(), "{name}");
            assert!(messages.contains(why), "{name}: {messages}");
            continue;
        }
        if name == "encrypted-headers.7z" {
            assert!(files.is_empty(), "{name}");
            assert!(messages.contains("encrypted 7z archive"), "{messages}");
            continue;
        }
        assert_eq!(
            report.root_format,
            Some(ContainerFormat::SevenZip),
            "{name}"
        );

        let mut found = files.iter();
        let mut next = found.next();
        let mut missing = 0;
        let mut directories = Vec::new();
        for row in &entries {
            match row[1].as_str() {
                "file" | "symlink" => {}
                "dir" => {
                    directories.push(safe(&unescape(&row[2])));
                    continue;
                }
                "anti" | "anti-dir" | "empty" => continue,
                other => panic!("{name}: {other}"),
            }
            let mut path = safe(&unescape(&row[2]));
            if path.is_empty() {
                path = "names-hostile~13".to_string();
            }
            let size: usize = row[3].parse().unwrap();
            let is_encrypted = name.starts_with("encrypted-") && path != "open.txt" && size > 0;
            // Nothing shows it before the last file: they have one CRC.
            let state = if is_foreign(name) {
                "unsupported"
            } else if is_encrypted {
                "encrypted"
            } else {
                &row[9]
            };
            let Some(file) = next.filter(|file| file.path == path) else {
                assert!(
                    state != "ok",
                    "{name}: {path:?} is missing, next is {:?}; {messages}",
                    next.map(|file| &file.path)
                );
                missing += 1;
                continue;
            };
            assert_eq!(state, "ok", "{name}: {path}");
            assert_eq!(file.size, size, "{name}: {path}");
            assert_eq!(format!("{:016x}", file.hash), row[4], "{name}: {path}");
            check_metadata(file, row, name);
            next = found.next();
        }
        assert!(next.is_none(), "{name}: {:?}", next.map(|file| &file.path));

        if missing > 0 {
            let reason = if name.starts_with("encrypted-") {
                "is encrypted with aes-256"
            } else if name == "damaged-unknown-method.7z" || is_foreign(name) {
                "uses unsupported compression method"
            } else {
                "'"
            };
            assert!(messages.contains(reason), "{name}: {messages}");
            if missing > 1 {
                let more = format!("(and {} more)", missing - 1);
                assert!(messages.contains(&more), "{name}: {messages}");
            }
        } else if name == "damaged-start-header-zero.7z" {
            assert!(messages.contains("was not finished"), "{messages}");
        } else {
            messages.clear();
            assert!(
                report.diagnostics.is_empty(),
                "{name}: {:?}",
                report.diagnostics
            );
        }

        // Those with nothing below them.
        let prefix = format!("{}/", path.display());
        let mut empty: Vec<_> = report
            .empty_directories
            .iter()
            .map(|path| path.strip_prefix(&prefix).unwrap_or(path).to_string())
            .collect();
        empty.sort();
        let is_below = |path: &str, directory: &str| {
            path.strip_prefix(directory)
                .is_some_and(|rest| rest.starts_with('/') && rest.len() > 1)
        };
        directories.iter_mut().for_each(|path| {
            path.truncate(path.trim_end_matches('/').len());
        });
        directories.sort();
        directories.dedup();
        let all: Vec<_> = entries
            .iter()
            .filter(|row| !row[1].starts_with("anti"))
            .map(|row| unescape(&row[2]))
            .collect();
        let expected: Vec<_> = directories
            .iter()
            .filter(|directory| !all.iter().any(|path| is_below(path, directory)))
            .filter(|directory| !(name == "names-duplicate.7z" && *directory == "both"))
            .cloned()
            .collect();
        assert_eq!(empty, expected, "{name}");
    }
}

#[test]
fn missing_volumes_are_reported() {
    let folder = tempfile::tempdir().unwrap();
    let first = folder.path().join("split.7z.001");
    std::fs::copy(testdata().join("split.7z.001"), &first).unwrap();
    std::fs::copy(
        testdata().join("split.7z.003"),
        folder.path().join("split.7z.003"),
    )
    .unwrap();
    let (files, _, messages) = visit(Loader::from_path(&first), "");
    assert!(files.is_empty());
    assert!(messages.contains("split.7z.002"), "{messages}");
}

#[test]
fn volumes_in_a_folder_are_one_archive() {
    let folder = tempfile::tempdir().unwrap();
    for number in 1..=3 {
        let name = format!("split.7z.{number:03}");
        std::fs::copy(testdata().join(&name), folder.path().join(&name)).unwrap();
    }
    let mut paths = Vec::new();
    let report = Loader::from_path(folder.path())
        .visit_with_report(EntryType::All, |entry| {
            let path = entry.path.replace('\\', "/");
            // The first volume itself is a file of the folder.
            if !path.ends_with(".001") {
                paths.push(path);
            }
            Ok(VisitAction::Continue)
        })
        .unwrap();
    let expected = rows("manifest.tsv")
        .iter()
        .filter(|row| row[0] == "split.7z.001" && row[1] == "file")
        .count();
    assert_eq!(paths.len(), expected, "{paths:?}");
    assert!(paths.iter().all(|path| path.contains("split.7z.001/")));
    assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
}

#[test]
fn archives_inside_are_opened() {
    let path = testdata().join("nested.7z");
    let mut inner = Vec::new();
    let report = Loader::from_path(&path)
        .visit_with_report(EntryType::All, |entry| {
            let path = entry.path.replace('\\', "/");
            let (_, inside) = path.split_once("nested.7z/").unwrap();
            inner.push(inside.to_string());
            Ok(VisitAction::Continue)
        })
        .unwrap();
    assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
    for name in ["a.txt", "b.txt", "c.txt"] {
        assert!(inner.contains(&format!("inner.7z/{name}")), "{inner:?}");
    }
    #[cfg(feature = "common")]
    assert!(
        inner.iter().any(|path| path.starts_with("sub/inner.tar/")),
        "{inner:?}"
    );
}

#[test]
fn archives_are_found_by_contents() {
    for (file, name, expected) in [
        ("method-lzma.7z", "noname", Some(ContainerFormat::SevenZip)),
        ("sfx-pe.exe", "setup.exe", Some(ContainerFormat::SevenZip)),
        ("sfx-pe-config.exe", "x", Some(ContainerFormat::SevenZip)),
        ("sfx-pe-decoy.exe", "x.exe", Some(ContainerFormat::SevenZip)),
        ("sfx-shell.run", "x.run", Some(ContainerFormat::SevenZip)),
    ] {
        let data = std::fs::read(testdata().join(file)).unwrap();
        assert_eq!(detect_format(name, Some(&data)), expected, "{file}");
    }
    let decoy = std::fs::read(testdata().join("sfx-pe-decoy.exe")).unwrap();
    assert_ne!(
        detect_format("x.exe", Some(&decoy[..1024])),
        Some(ContainerFormat::SevenZip)
    );
}

#[test]
fn damaged_archives_do_not_panic() {
    for name in [
        "header-packed.7z",
        "layout-40-folders.7z",
        "layout-dummy-and-unknown.7z",
        "header-plain.7z",
        "filter-bcj2-copy.7z",
        "filter-bcj2-lzma.7z",
        "filter-delta4-copy.7z",
        "chain-swap4-ppmd.7z",
        "method-deflate64.7z",
        "times-and-attributes-partial.7z",
        "method-lzma2-blocks.7z",
        "method-zstd-libarchive.7z",
        "filter-bcj-copy.7z",
        "filter-riscv-offset.7z",
        "sfx-pe-config.exe",
    ] {
        let data = std::fs::read(testdata().join(name)).unwrap();
        let read = |bytes: Vec<u8>| {
            let mut total = 0;
            let _ =
                Loader::from_bytes(bytes, name)
                    .with_max_depth(1)
                    .visit(EntryType::All, |entry| {
                        total += entry.data.len();
                        Ok(VisitAction::Continue)
                    });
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
