//! DMS archives from `testdata/dms/` and, with `UNRETRO_SAMPLES`, from
//! `corpus/dms` of the samples, against their manifests.
//!
//! The reader does not decrypt. What an encrypted archive holds is checked on
//! a copy that is decrypted here, as section 14 of `docs/dms/dms.md` says.
#![cfg(all(feature = "amiga", feature = "std"))]

mod common;

use std::collections::BTreeSet;
use std::io::Read;
use std::path::Path;

use unretro::{ContainerFormat, EntryType, Loader, VisitAction, detect_format};

struct Found {
    name: String,
    data: Vec<u8>,
}

fn fixtures() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/dms")
}

fn load(path: &Path) -> Vec<u8> {
    let data = std::fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    if path.extension().is_some_and(|ext| ext == "gz") {
        let mut out = Vec::new();
        flate2::read::GzDecoder::new(&data[..])
            .read_to_end(&mut out)
            .unwrap();
        return out;
    }
    data
}

// The entries of the archive itself and what is reported about it.
fn read(data: &[u8], name: &str) -> (Vec<Found>, String) {
    assert_eq!(detect_format(name, Some(data)), Some(ContainerFormat::Dms));
    assert_eq!(detect_format("x", Some(data)), Some(ContainerFormat::Dms));
    let mut found = Vec::new();
    let report = Loader::from_bytes(data.to_vec(), name)
        .visit_with_report(EntryType::All, |entry| {
            if entry.path != name {
                found.push(Found {
                    name: entry.relative_path().to_owned(),
                    data: entry.data.to_vec(),
                });
            }
            Ok(if entry.path == name {
                VisitAction::Continue
            } else {
                VisitAction::Handled
            })
        })
        .unwrap();
    let reported = report.diagnostics.iter().map(|d| d.message.as_str());
    (found, reported.collect::<Vec<_>>().join("\n"))
}

fn u16_at(data: &[u8], at: usize) -> usize {
    usize::from(u16::from_be_bytes([data[at], data[at + 1]]))
}

fn crc(data: &[u8]) -> u16 {
    data.iter().fold(0, |mut crc: u16, &byte| {
        crc ^= u16::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ if crc & 1 != 0 { 0xA001 } else { 0 };
        }
        crc
    })
}

fn decrypt(data: &[u8], password: &str) -> Vec<u8> {
    let mut data = data.to_vec();
    data[11] &= !2;
    let sum = crc(&data[4..54]).to_be_bytes();
    data[54..56].copy_from_slice(&sum);
    let mut key = crc(password.as_bytes());
    let mut at = 56;
    while data.get(at..at + 2) == Some(b"TR") {
        let start = at + 20;
        let end = start + u16_at(&data, at + 6);
        if u16_at(&data, at + 2) != 80 {
            for byte in &mut data[start..end] {
                let stored = *byte;
                *byte ^= key as u8;
                key = (key >> 1).wrapping_add(u16::from(stored));
            }
            let sum = crc(&data[start..end]).to_be_bytes();
            data[at + 16..at + 18].copy_from_slice(&sum);
            let sum = crc(&data[at..at + 18]).to_be_bytes();
            data[at + 18..at + 20].copy_from_slice(&sum);
        }
        at = end;
    }
    data
}

fn fnv1a(data: &[u8]) -> String {
    let hash = data.iter().fold(0xcbf2_9ce4_8422_2325, |hash: u64, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("{hash:016x}")
}

fn sha256(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut state: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let mut message = data.to_vec();
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend((data.len() as u64 * 8).to_be_bytes());
    for block in message.chunks_exact(64) {
        let mut w = [0u32; 64];
        for (word, bytes) in w.iter_mut().zip(block.chunks_exact(4)) {
            *word = u32::from_be_bytes(bytes.try_into().unwrap());
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let t1 = h
                .wrapping_add(s1)
                .wrapping_add((e & f) ^ (!e & g))
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let t2 = s0.wrapping_add((a & b) ^ (a & c) ^ (b & c));
            (h, g, f, e, d, c, b, a) = (g, f, e, d.wrapping_add(t1), c, b, a, t1.wrapping_add(t2));
        }
        for (word, add) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *word = word.wrapping_add(add);
        }
    }
    state.iter().map(|word| format!("{word:08x}")).collect()
}

fn rows(manifest: &Path) -> Vec<Vec<String>> {
    let text = std::fs::read_to_string(manifest).unwrap();
    text.lines()
        .skip(1)
        .map(|line| line.split('\t').map(str::to_owned).collect())
        .collect()
}

fn stem(name: &str) -> &str {
    name.rsplit_once('.').unwrap().0
}

// The names of the texts and images: the second one gets a 2, and so on.
fn numbered(name: &str, extension: &str, number: usize) -> String {
    match number {
        1 => format!("{name}.{extension}"),
        _ => format!("{name}-{number}.{extension}"),
    }
}

#[derive(Default)]
struct Counts {
    images: usize,
    banners: usize,
    adverts: usize,
    texts: usize,
}

impl Counts {
    fn name(&mut self, archive: &str, kind: &str) -> String {
        let (count, name, extension) = match kind {
            "image" => (&mut self.images, stem(archive), "adf"),
            "banner" => (&mut self.banners, "banner", "txt"),
            "advert" => (&mut self.adverts, "advert", "txt"),
            "diz" => (&mut self.texts, "FILE_ID", "DIZ"),
            _ => panic!("{kind}"),
        };
        *count += 1;
        numbered(name, extension, *count)
    }
}

// Stored names that are not used as they are.
fn safe_name(stored: &str) -> &str {
    match stored {
        "ram:../../escape" => "escape",
        "/up" => "up",
        "dir//x" => "dir/x",
        "." => "_",
        name => name,
    }
}

#[test]
fn fixtures_match_their_manifest() {
    let rows = rows(&fixtures().join("manifest.tsv"));
    let listed: BTreeSet<&str> = rows.iter().map(|row| row[0].as_str()).collect();
    let present: BTreeSet<String> = std::fs::read_dir(fixtures())
        .unwrap()
        .map(|item| item.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.contains(".dms") || name.contains(".fms"))
        .collect();
    assert!(
        present
            .iter()
            .map(String::as_str)
            .eq(listed.iter().copied())
    );

    for fixture in listed {
        let name = fixture.trim_end_matches(".gz");
        let mut data = load(&fixtures().join(fixture));
        let rows: Vec<_> = rows.iter().filter(|row| row[0] == fixture).collect();
        if let Some(row) = rows.iter().find(|row| row[1] == "encrypted") {
            let (found, reported) = read(&data, name);
            assert!(reported.contains("encrypted"), "{fixture}: {reported}");
            assert!(reported.contains("cylinders 0-79"), "{fixture}: {reported}");
            // Only this text is stored as it is.
            assert!(found.iter().all(|entry| entry.name == "FILE_ID.DIZ"));
            let texts = rows.iter().filter(|row| row[1] == "diz").count();
            assert_eq!(found.len(), texts, "{fixture}");
            data = decrypt(&data, row[6].strip_prefix("password ").unwrap());
        }

        let (found, reported) = read(&data, name);
        let mut found = found.into_iter();
        let mut counts = Counts::default();
        let mut problems = 0;
        for row in &rows {
            let (kind, note) = (row[1].as_str(), row[6].as_str());
            let expect = |text: &str| {
                assert!(reported.contains(text), "{fixture}: {text}: {reported}");
            };
            match kind {
                "image" | "banner" | "advert" | "diz" | "file" => {
                    let entry = found
                        .next()
                        .unwrap_or_else(|| panic!("{fixture}: no {kind}"));
                    let expected = if kind == "file" {
                        safe_name(&row[2]).to_owned()
                    } else {
                        counts.name(name, kind)
                    };
                    assert_eq!(entry.name, expected, "{fixture}");
                    assert_eq!(entry.data.len().to_string(), row[3], "{fixture} {expected}");
                    assert_eq!(fnv1a(&entry.data), row[4], "{fixture} {expected}");
                    if let Some(missing) = note.strip_prefix("missing ") {
                        problems += 1;
                        let missing = missing.replace(',', ", ");
                        expect(&format!("cylinder {missing} is not in the archive"));
                    }
                    continue;
                }
                "encrypted" => continue,
                // It is recovered.
                "damaged" if note.contains("unless recovered") => {
                    expect("track 0 needs a match distance");
                    expect("5 was guessed");
                    assert!(!reported.contains("damaged"), "{fixture}: {reported}");
                }
                "damaged" if fixture == "bad-short-runs.dms" => {
                    expect("damaged cylinder 0-1 (the run-length data ends early)");
                }
                "damaged" => expect(&format!("damaged {} (", row[2])),
                "header-crc" => expect("the file header has a wrong check value"),
                "track-header-crc" => expect(&format!("the track header at {note} has a wrong")),
                "data-crc" => expect(&format!("the packed data of {note} has a wrong")),
                "trailing" => {
                    let (offset, length) = note.split_once(" length ").unwrap();
                    expect(&format!("{length} bytes of other data at {offset}"));
                }
                "skipped" => expect(&format!("skipped {}", note.replace(',', " of"))),
                _ => panic!("{fixture}: {kind}"),
            }
            problems += 1;
        }
        assert_eq!(found.next().map(|entry| entry.name), None, "{fixture}");
        assert_eq!(reported.is_empty(), problems == 0, "{fixture}: {reported}");
    }
}

#[test]
fn problems_name_their_cause() {
    for (fixture, expected) in [
        ("bad-checksum.dms", "wrong checksum"),
        ("bad-mode.dms", "unsupported compression mode 7"),
        ("bad-no-tables.dms", "no code table yet"),
        ("bad-short-input.dms", "the packed data ends early"),
        ("bad-table-count.dms", "too long"),
        ("bad-table-distance-count.dms", "too long"),
        ("bad-table-incomplete.dms", "not complete"),
        ("bad-table-oversubscribed.dms", "not complete"),
        ("bad-table-symbol.dms", "unknown symbol"),
        ("truncated-data.dms", "the archive ends inside track 1"),
    ] {
        let (_, reported) = read(&load(&fixtures().join(fixture)), fixture);
        assert!(reported.contains(expected), "{fixture}: {reported}");
    }
}

fn paths(data: Vec<u8>, name: &str) -> Vec<String> {
    let mut paths = Vec::new();
    let report = Loader::from_bytes(data, name)
        .visit_with_report(EntryType::Leaves, |entry| {
            paths.push(entry.path.to_owned());
            Ok(VisitAction::Continue)
        })
        .unwrap();
    assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
    paths
}

#[test]
fn disks_open_down_to_their_files() {
    for fixture in ["quick.dms", "heavy1.dms", "amiga-hd.dms"] {
        let paths = paths(load(&fixtures().join(fixture)), fixture);
        let prefix = format!("{fixture}/{}.adf/", stem(fixture));
        assert!(paths.len() > 1, "{fixture}");
        assert!(paths.iter().all(|path| path.starts_with(&prefix)));
    }
    #[cfg(feature = "dos")]
    for fixture in ["pc-hd.dms", "pc-dd.dms"] {
        let paths = paths(load(&fixtures().join(fixture)), fixture);
        let prefix = format!("{fixture}/{}.adf/", stem(fixture));
        assert!(paths.iter().all(|path| path.starts_with(&prefix)));
        assert!(!paths.is_empty());
    }
}

#[test]
fn files_have_the_time_that_newer_versions_store() {
    let mut times = Vec::new();
    for fixture in ["files-203.fms", "files-204.fms"] {
        Loader::from_bytes(load(&fixtures().join(fixture)), fixture)
            .visit(EntryType::Leaves, |entry| {
                times.push(entry.metadata.and_then(|metadata| metadata.modified));
                Ok(VisitAction::Continue)
            })
            .unwrap();
    }
    let (old, new) = times.split_at(3);
    assert!(old.iter().all(Option::is_none));
    assert_eq!(new.len(), 3);
    assert!(new.iter().all(|time| time.is_some_and(|time| time.local)));
}

#[test]
fn the_formats_are_named() {
    for ext in ["dms", "DMS", "fms"] {
        assert_eq!(
            ContainerFormat::from_extension(ext),
            Some(ContainerFormat::Dms)
        );
    }
    assert!(ContainerFormat::Dms.is_multi_file());
    assert_eq!(ContainerFormat::Dms.name(), "DMS Archive");
}

#[cfg(all(feature = "edit", feature = "common"))]
#[test]
fn archives_are_read_only() {
    let data = load(&fixtures().join("simple.dms"));
    let Err(error) = Loader::from_bytes(data, "simple.dms").edit() else {
        panic!("a transaction was opened");
    };
    assert!(error.to_string().contains("simple.dms"), "{error}");

    // In another archive they are kept or replaced as a whole.
    let stored = load(&fixtures().join("partial.dms"));
    let mut tx = Loader::from_bytes(vec![0; 1024], "a.tar").edit().unwrap();
    tx.add("partial.dms", stored.clone()).unwrap();
    let outer = tx.commit_bytes().unwrap();
    let mut tx = Loader::from_bytes(outer, "a.tar").edit().unwrap();
    assert!(tx.container("partial.dms").is_err());
    assert!(tx.container("partial.dms/partial.adf").is_err());
    assert_eq!(tx.read("partial.dms").unwrap(), stored);
}

#[test]
fn corpus_matches_its_manifest() {
    let Some(dir) = common::corpus("dms") else {
        return;
    };
    let rows = rows(&dir.join("MANIFEST.tsv"));
    let archives: BTreeSet<&str> = rows.iter().map(|row| row[0].as_str()).collect();
    assert!(!archives.is_empty());
    for archive in archives {
        let mut data = load(&dir.join(archive));
        let rows: Vec<_> = rows.iter().filter(|row| row[0] == archive).collect();
        let notes: String = rows.iter().filter_map(|row| row.get(6).cloned()).collect();
        if let Some(password) = notes.strip_prefix("password ") {
            let (found, reported) = read(&data, archive);
            assert!(found.is_empty() && reported.contains("encrypted; "));
            data = decrypt(&data, password);
        }
        let (found, reported) = read(&data, archive);
        let mut counts = Counts::default();
        assert_eq!(found.len(), rows.len(), "{archive}: {reported}");
        for row in &rows {
            let expected = match (row[1].as_str(), row[2].as_str()) {
                ("text", "track 65535") => counts.name(archive, "banner"),
                ("text", "track 0") => counts.name(archive, "advert"),
                ("text", "track 80") => counts.name(archive, "diz"),
                ("image", _) => counts.name(archive, "image"),
                (_, name) => name.to_owned(),
            };
            let entry = found.iter().find(|entry| entry.name == expected);
            let entry = entry.unwrap_or_else(|| panic!("{archive}: no {expected}"));
            assert_eq!(entry.data.len().to_string(), row[3], "{archive} {expected}");
            assert_eq!(sha256(&entry.data), row[4], "{archive} {expected}");
        }
        for (note, expected) in [
            (
                "track 8 mode 6 rle input",
                "damaged cylinder 8 (the run-length",
            ),
            ("RECOVERED last=4", "; 5 was guessed"),
            ("RECOVERED last=7", "; 8 was guessed"),
            (
                "trailing at 18380 len 3631",
                "3631 bytes of other data at offset 18380",
            ),
        ] {
            assert_eq!(
                notes.contains(note),
                reported.contains(expected),
                "{archive}: {reported}"
            );
        }
        // The same number of cylinders as listed is not reported as missing.
        let partial = rows
            .iter()
            .any(|row| row[1] == "image" && !matches!(row[5].as_str(), "0-79" | "0-81"));
        assert_eq!(
            reported.contains("is not in the archive"),
            partial,
            "{archive}: {reported}"
        );
    }
}
