//! Amiga hard disk fixtures from `testdata/rdb/` (see its README for how they
//! were made), and with `UNRETRO_SAMPLES` the images of `corpus/rdb`.
//!
//! Expected paths, sizes, hashes and dates come from the manifests beside the
//! images, which were not written with this crate.
#![cfg(feature = "amiga")]

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;

use unretro::{
    ContainerFormat, EntryType, Loader, Timestamp, VisitAction, VisitReport, detect_format,
    sanitize_path_component,
};

const MANIFEST: &str = include_str!("../testdata/rdb/manifest.tsv");

fn packed_at(image: &str) -> Vec<u8> {
    let path = format!("{}/testdata/{image}.gz", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn fixture(image: &str) -> Vec<u8> {
    fixture_at(&format!("rdb/{image}"))
}

fn fixture_at(image: &str) -> Vec<u8> {
    let mut data = Vec::new();
    flate2::read::GzDecoder::new(&packed_at(image)[..])
        .read_to_end(&mut data)
        .unwrap();
    data
}

fn fnv1a(data: &[u8]) -> u64 {
    data.iter().fold(0xcbf2_9ce4_8422_2325, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

#[derive(Debug, PartialEq, Eq)]
struct Seen {
    data: Vec<u8>,
    modified: Option<Timestamp>,
    format: Option<ContainerFormat>,
}

// Every entry below `name`, by its path without that.
fn entries(loader: Loader, name: &str) -> (BTreeMap<String, Seen>, VisitReport) {
    let mut seen = BTreeMap::new();
    let report = loader
        .visit_with_report(EntryType::All, |entry| {
            let path = entry.path.strip_prefix(name).unwrap();
            let entry = Seen {
                data: entry.data.to_vec(),
                modified: entry.metadata.and_then(|metadata| metadata.modified),
                format: entry.container_format,
            };
            let old = seen.insert(path[1..].to_string(), entry);
            assert!(old.is_none(), "{path} twice");
            Ok(VisitAction::Continue)
        })
        .unwrap();
    (seen, report)
}

fn open(image: &str) -> (BTreeMap<String, Seen>, VisitReport) {
    entries(Loader::from_bytes(fixture(image), image), image)
}

fn sanitized(path: &str) -> String {
    path.split('/')
        .map(sanitize_path_component)
        .collect::<Vec<_>>()
        .join("/")
}

fn time(text: &str) -> Timestamp {
    let field = |range: std::ops::Range<usize>| text[range].parse::<u32>().unwrap();
    Timestamp::local(
        Timestamp::civil_seconds(
            field(0..4).into(),
            field(5..7),
            field(8..10),
            field(11..13),
            field(14..16),
            field(17..19),
        )
        .unwrap(),
    )
}

#[test]
fn every_manifest_row_holds() {
    let mut rows = BTreeMap::<&str, Vec<Vec<&str>>>::new();
    for line in MANIFEST.lines().skip(1) {
        let cells: Vec<_> = line.split('\t').collect();
        assert_eq!(cells.len(), 7, "{line}");
        rows.entry(cells[0]).or_default().push(cells);
    }
    assert_eq!(rows.len(), 40);

    for (image, rows) in rows {
        if rows[0][1] == "reject" {
            let data = fixture(image);
            assert_eq!(detect_format(image, Some(&data)), None, "{image}");
            let (seen, report) = entries(Loader::from_bytes(data, image), image);
            assert!(seen.is_empty() && report.has_root_failures(), "{image}");
            continue;
        }
        if image == "mbr-type76.hdf" && !cfg!(feature = "dos") {
            continue;
        }

        let (mut seen, report) = open(image);
        assert!(!report.has_root_failures(), "{image}: {report:?}");
        let mut quiet = true;
        let mut volumes = BTreeSet::new();
        for row in &rows {
            let [_, kind, path, size, hash, mtime, detail] = row[..] else {
                unreachable!()
            };
            let label = format!("{image}/{path}");
            let path = sanitized(path);
            match kind {
                "partition" | "handler" | "file" | "empty" | "hard" => {
                    let entry = seen.remove(&path).unwrap_or_else(|| panic!("no {label}"));
                    assert_eq!(entry.data.len(), size.parse::<usize>().unwrap(), "{label}");
                    let hash = u64::from_str_radix(hash, 16).unwrap();
                    assert_eq!(fnv1a(&entry.data), hash, "{label}");
                    let modified = (!mtime.is_empty()).then(|| time(mtime));
                    assert_eq!(entry.modified, modified, "{label}");
                    if kind == "partition" {
                        volumes.extend(entry.format.is_some().then_some(path));
                    } else {
                        assert_eq!(entry.format, None, "{label}");
                    }
                }
                "dir" | "damaged" | "softlink" | "dirlink" => {
                    assert!(!seen.contains_key(&path), "{label}");
                    quiet &= kind == "dir";
                }
                "warning" => {
                    quiet = false;
                    let number = path.strip_prefix("handler ");
                    let known = report.diagnostics.iter().any(|diagnostic| {
                        let at = diagnostic.path.strip_prefix(image).unwrap();
                        let at = at.trim_start_matches('/');
                        at == path
                            || match number {
                                Some(number) => diagnostic
                                    .message
                                    .contains(&format!("file system {number} ")),
                                // Only the first three are spelled out.
                                None => {
                                    diagnostic.message.contains(&path)
                                        || diagnostic.message.contains("more problems")
                                }
                            }
                    });
                    assert!(known, "{label} ({detail}): {:?}", report.diagnostics);
                }
                "container" => assert!(seen.is_empty(), "{label}"),
                other => panic!("manifest kind {other}"),
            }
        }
        assert!(seen.is_empty(), "{image}: also {:?}", seen.keys());
        assert_eq!(report.diagnostics.is_empty(), quiet, "{image}: {report:?}");

        // A partition opens if the manifest has something in it.
        for row in rows.iter().filter(|row| row[1] == "partition") {
            let below = format!("{}/", row[2]);
            let holds = rows.iter().any(|other| other[2].starts_with(&below));
            assert_eq!(volumes.contains(row[2]), holds, "{image}/{}", row[2]);
        }
    }
}

#[test]
fn problems_name_what_is_wrong() {
    let message = |image, at: &str| {
        let (_, report) = open(image);
        let path = format!("{image}{at}");
        let found = report.diagnostics.iter().find(|d| d.path == path);
        found
            .unwrap_or_else(|| panic!("{path}: {report:?}"))
            .message
            .clone()
    };
    for (image, at, expected) in [
        (
            "part-loop.hdf",
            "",
            "RDB: the partition list returns to block 1",
        ),
        (
            "part-badsum.hdf",
            "",
            "RDB: the partition list ends early: block 2 has a wrong checksum",
        ),
        (
            "short.hdf",
            "",
            "RDB: partition 1 (B) is truncated, 24676 of 49152 bytes present; \
             partition 2 (C) lies outside the image",
        ),
        ("damaged.hdf", "/LINKS", "hard link without a readable file"),
        ("damaged.hdf", "/CHAIN", "block referenced more than once"),
        ("damaged.hdf", "/EXT", "block referenced more than once"),
        ("damaged.hdf", "/SIZE", "file larger than the volume"),
        ("damaged.hdf", "/DATA", "file with a damaged data block"),
        ("damaged.hdf", "/HEADER", "bad checksum"),
        ("damaged.hdf", "/CUTPTR", "data block outside the image"),
        ("damaged.hdf", "/PARENT", "wrong parent directory"),
        (
            "dostypes.hdf",
            "/T1",
            "ADF: 3 soft link(s) and link(s) to directories not listed",
        ),
    ] {
        let message = message(image, at);
        assert!(message.contains(expected), "{image}{at}: {message}");
    }
    let geometry = message("geometry.hdf", "");
    assert!(geometry.ends_with("(and 6 more problems)"), "{geometry}");
}

#[test]
fn formats_and_names() {
    let image = fixture("dostypes.hdf");
    for name in ["dostypes.hdf", "dostypes", "dostypes.adf", "dostypes.img"] {
        assert_eq!(
            detect_format(name, Some(&image)),
            Some(ContainerFormat::Rdb)
        );
    }
    let info = Loader::from_bytes(image.clone(), "disk.hdf")
        .info()
        .unwrap();
    assert_eq!(
        (info.format, info.entry_count),
        (ContainerFormat::Rdb, Some(8))
    );
    let volume = fixture("bare-ffs4096.hdf");
    assert_eq!(
        detect_format("volume.hdf", Some(&volume)),
        Some(ContainerFormat::Adf)
    );
    assert_eq!(
        ContainerFormat::from_extension("HDF"),
        Some(ContainerFormat::Rdb)
    );
    assert!(ContainerFormat::Rdb.is_multi_file());

    let loader = Loader::from_bytes(image, "disk").with_numeric_identifiers(true);
    let (seen, _) = entries(loader, "disk");
    assert!(seen.contains_key("p7.img/Docs/Notes/deep.txt"));
    assert!(!seen.contains_key("T7"));
}

#[cfg(feature = "common")]
#[test]
fn hdz_opens_through_gzip() {
    let data = packed_at("rdb/rdsk-block5.hdf");
    assert_eq!(
        ContainerFormat::from_extension("hdz"),
        Some(ContainerFormat::Gzip)
    );
    let (seen, report) = entries(Loader::from_bytes(data, "disk.hdz"), "disk.hdz");
    assert_eq!(seen["disk"].format, Some(ContainerFormat::Rdb));
    assert!(seen.contains_key("disk/A/hello.txt"));
    assert!(report.diagnostics.is_empty());
}

// The first data block of a volume is at 1024, where HFS has its signature.
#[test]
fn file_data_is_no_hfs_signature() {
    for signature in [&b"BD"[..], b"\xD2\xD7", b"H+\0\x04", b"HX\0\x05"] {
        let mut volume = fixture("bare-ofs.hdf");
        let (whole, _) = entries(Loader::from_bytes(volume.clone(), "v.hdf"), "v.hdf");
        volume[1024..][..signature.len()].copy_from_slice(signature);
        for name in ["v.hdf", "v", "DH0", "p0.img", "v.iso", "v.dsk"] {
            assert_eq!(
                detect_format(name, Some(&volume)),
                Some(ContainerFormat::Adf),
                "{name} {signature:?}"
            );
        }
        let (seen, _) = entries(Loader::from_bytes(volume, "DH0"), "DH0");
        assert!(seen.keys().eq(whole.keys()));

        let mut disk = fixture("dostypes.hdf");
        let (whole, _) = entries(Loader::from_bytes(disk.clone(), "disk"), "disk");
        let start = disk
            .chunks_exact(512)
            .position(|block| block.starts_with(b"DOS\x01"))
            .unwrap()
            * 512;
        disk[start + 1024..][..signature.len()].copy_from_slice(signature);
        let (seen, _) = entries(Loader::from_bytes(disk, "disk"), "disk");
        assert_eq!(seen["T1"].format, Some(ContainerFormat::Adf));
        assert!(seen.keys().eq(whole.keys()));
    }
}

#[cfg(feature = "common")]
#[test]
fn hdz_with_an_hfs_signature_opens() {
    use std::io::Write;
    let mut volume = fixture("bare-ofs.hdf");
    volume[1024..1026].copy_from_slice(b"BD");
    let mut packed = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    packed.write_all(&volume).unwrap();
    let data = packed.finish().unwrap();
    let (seen, _) = entries(Loader::from_bytes(data, "v.hdz"), "v.hdz");
    assert_eq!(seen["v"].format, Some(ContainerFormat::Adf));
    assert!(seen.len() > 100);
}

// A disk formatted for another system keeps what that does not write over.
#[cfg(all(
    feature = "dos",
    feature = "next",
    feature = "beos",
    feature = "macintosh"
))]
#[test]
fn left_over_partition_tables_do_not_hide_volumes() {
    let empty = fixture("empty-table.hdf");
    // Eight partitions, whose places now hold something else.
    let full = &fixture("dostypes.hdf")[..16 * 512];
    for (image, format) in [
        ("ufs/makefs-be-4k.img", ContainerFormat::Ufs),
        ("bfs/bs1024.img", ContainerFormat::Bfs),
        ("fat/notes-32.img", ContainerFormat::Fat),
        ("iso/nested.iso", ContainerFormat::Iso9660),
        ("udf/empty-201.img", ContainerFormat::Udf),
        ("mac-edit/classic.img", ContainerFormat::Hfs),
        ("hfsplus/apm.img", ContainerFormat::Apm),
    ] {
        let data = fixture_at(image);
        assert_eq!(detect_format("x", Some(&data)), Some(format), "{image}");
        let free = (0..16)
            .find(|sector| data[sector * 512..][..512].iter().all(|&byte| byte == 0))
            .unwrap();
        for name in ["x", "x.hdf", "x.iso"] {
            let mut data = data.clone();
            data[free * 512..][..512].copy_from_slice(&empty[..512]);
            assert_eq!(detect_format(name, Some(&data)), Some(format), "{image}");
            if data[..8192].iter().skip(1024).all(|&byte| byte == 0) && free == 0 {
                data[..8192].copy_from_slice(full);
                assert_eq!(detect_format(name, Some(&data)), Some(format), "{image}");
            }
        }
    }

    // A partition with files proves that the disk is an Amiga one.
    let mut disk = fixture("rdsk-block5.hdf");
    disk[..512].copy_from_slice(&fixture_at("fat/notes-12.img")[..512]);
    assert_eq!(detect_format("x", Some(&disk)), Some(ContainerFormat::Rdb));
    // As do its own lists where nothing else claims the data.
    let disk = fixture("table-only.hdf");
    assert_eq!(detect_format("x", Some(&disk)), Some(ContainerFormat::Rdb));
}

// A dump of a partition table as the first file of a volume.
#[test]
fn partition_tables_in_files_are_no_disks() {
    let mut volume = fixture("bare-ofs.hdf");
    volume[1024..1536].copy_from_slice(&fixture("dostypes.hdf")[..512]);
    for name in ["v", "v.hdf", "v.adf"] {
        assert_eq!(
            detect_format(name, Some(&volume)),
            Some(ContainerFormat::Adf)
        );
    }
}

// Sixteen partitions from byte 0 would hold each other again and again.
#[test]
fn partitions_around_the_table_are_not_opened() {
    let (seen, _) = open("part-around.hdf");
    assert!(seen["ALL"].format.is_none() && seen["SOME"].format.is_none());

    let long = |block: &mut [u8], index: usize, value: u32| {
        block[index * 4..][..4].copy_from_slice(&value.to_be_bytes());
    };
    let mut disk = fixture("part-around.hdf");
    let part = disk
        .chunks_exact(512)
        .find(|block| block.starts_with(b"PART"))
        .unwrap()
        .to_vec();
    disk[512..].fill(0);
    let blocks: Vec<_> = (1..=16).collect();
    long(&mut disk, 7, 1);
    for &number in &blocks {
        let block = &mut disk[number * 512..][..512];
        block.copy_from_slice(&part);
        block[36] = 0;
        long(
            block,
            4,
            if number == 16 {
                u32::MAX
            } else {
                number as u32 + 1
            },
        );
        // Surfaces, blocks per track, cylinders.
        for (index, value) in [(35, 1), (37, 1), (41, 0), (42, number as u32 + 17)] {
            long(block, index, value);
        }
    }
    for number in 0..=16 {
        let block = &mut disk[number * 512..][..512];
        long(block, 2, 0);
        let sum = block[..256].chunks_exact(4).fold(0u32, |sum, long| {
            sum.wrapping_add(u32::from_be_bytes(long.try_into().unwrap()))
        });
        long(block, 2, sum.wrapping_neg());
    }
    let (seen, report) = entries(Loader::from_bytes(disk, "disk"), "disk");
    assert_eq!(seen.len(), 16);
    assert!(report.diagnostics.is_empty());
}

#[test]
fn cut_images_do_not_panic() {
    for image in ["dostypes.hdf", "handler-errors.hdf", "bare-long2048.hdf"] {
        let whole = fixture(image);
        for len in (0..whole.len()).step_by(whole.len() / 40 + 7) {
            entries(Loader::from_bytes(whole[..len].to_vec(), image), image);
        }
    }
}

// Every long of the blocks that describe the disk, and of root and headers.
#[test]
fn changed_longs_do_not_panic() {
    for (image, blocks) in [("handlers.hdf", 0..6), ("bare-long2048.hdf", 128..160)] {
        let whole = fixture(image);
        for block in blocks {
            let block = block * 512..block * 512 + 512;
            for at in block.clone().step_by(4) {
                for value in [0u32, 1, 0x7FFF_FFFF, u32::MAX] {
                    let mut data = whole.clone();
                    data[at..at + 4].copy_from_slice(&value.to_be_bytes());
                    let sum = data[block.clone()][..256]
                        .chunks_exact(4)
                        .fold(0u32, |sum, long| {
                            sum.wrapping_add(u32::from_be_bytes(long.try_into().unwrap()))
                        });
                    if image == "handlers.hdf" && at != block.start + 8 {
                        let at = block.start + 8;
                        let old = u32::from_be_bytes(data[at..at + 4].try_into().unwrap());
                        data[at..at + 4].copy_from_slice(&old.wrapping_sub(sum).to_be_bytes());
                    }
                    entries(Loader::from_bytes(data, image), image);
                }
            }
        }
    }
}

#[cfg(feature = "edit")]
#[test]
fn edits_are_refused() {
    for image in [
        "dostypes.hdf",
        "bare-ffs4096.hdf",
        "bare-long2048.hdf",
        "bare-muf3.hdf",
    ] {
        let edit = Loader::from_bytes(fixture(image), image).edit();
        let error = edit.err().expect(image).to_string();
        assert!(
            error.contains("cannot edit archive")
                || error.contains("this kind of Amiga hard disk volume"),
            "{image}: {error}"
        );
    }
}

// Bare volumes with blocks of 512 bytes.
#[cfg(feature = "edit")]
#[test]
fn hard_disk_volumes_can_be_edited() {
    for image in ["bare-ofs.hdf", "bare-stale-root.hdf"] {
        let expected = open(image).0;
        let mut edit = Loader::from_bytes(fixture(image), image).edit().unwrap();
        edit.add("new", vec![7; 3000]).unwrap();
        let edited = edit.commit_bytes().unwrap();
        let mut found = entries(Loader::from_bytes(edited, image), image).0;
        assert_eq!(found.remove("new").unwrap().data, vec![7; 3000], "{image}");
        assert_eq!(found.len(), expected.len(), "{image}");
        for (path, old) in &expected {
            let new = &found[path];
            assert!(new.data == old.data, "{image}: {path}");
            assert_eq!(new.modified, old.modified, "{image}: {path}");
        }
    }
}

#[cfg(feature = "xz")]
fn sha256(data: &[u8]) -> String {
    // Fractional bits of the roots of the first primes, as the standard
    // defines the constants.
    let primes: Vec<u32> = (2u32..)
        .filter(|n| (2..*n).take_while(|d| d * d <= *n).all(|d| n % d != 0))
        .take(64)
        .collect();
    let fraction = |root: f64| ((root - root.floor()) * 4_294_967_296.0) as u32;
    let k: Vec<u32> = primes
        .iter()
        .map(|&p| fraction(f64::from(p).cbrt()))
        .collect();
    let mut state: Vec<u32> = primes[..8]
        .iter()
        .map(|&p| fraction(f64::from(p).sqrt()))
        .collect();

    let mut message = data.to_vec();
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&(data.len() as u64 * 8).to_be_bytes());

    for chunk in message.chunks_exact(64) {
        let mut w = [0u32; 64];
        for (word, bytes) in w.iter_mut().zip(chunk.chunks_exact(4)) {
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
        let mut v: [u32; 8] = state[..].try_into().unwrap();
        for i in 0..64 {
            let [a, b, c, d, e, f, g, h] = v;
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let t1 = h
                .wrapping_add(s1)
                .wrapping_add((e & f) ^ (!e & g))
                .wrapping_add(k[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let t2 = s0.wrapping_add((a & b) ^ (a & c) ^ (b & c));
            v = [t1.wrapping_add(t2), a, b, c, d.wrapping_add(t1), e, f, g];
        }
        for (word, add) in state.iter_mut().zip(v) {
            *word = word.wrapping_add(add);
        }
    }
    state.iter().map(|word| format!("{word:08x}")).collect()
}

// Entry paths and contents of every image, and which partitions it has.
#[cfg(feature = "xz")]
#[test]
fn corpus_images_match_their_manifest() {
    let Some(corpus) = common::corpus("rdb") else {
        return;
    };
    let manifest = std::fs::read_to_string(corpus.join("manifest.tsv")).unwrap();
    let mut rows = BTreeMap::<&str, Vec<Vec<&str>>>::new();
    for line in manifest.lines().skip(1) {
        let cells: Vec<_> = line.split('\t').collect();
        rows.entry(cells[0]).or_default().push(cells);
    }
    assert!(rows.len() >= 11);
    for (image, rows) in rows {
        let packed = std::fs::read(corpus.join(format!("{image}.xz"))).unwrap();
        let (mut unpacked, _) = {
            let mut whole = None;
            Loader::from_bytes(packed, "x.xz")
                .visit_with_report(EntryType::All, |entry| {
                    whole = Some(entry.data.to_vec());
                    Ok(VisitAction::Handled)
                })
                .map(|report| (whole, report))
                .unwrap()
        };
        let data = unpacked.take().unwrap();
        assert_eq!(sha256(&data), rows[0][1], "{image}");
        let len = data.len();
        let (mut seen, report) = entries(Loader::from_bytes(data.clone(), image), image);
        assert_eq!(report.root_format, Some(ContainerFormat::Rdb));
        let mut quiet = true;
        for row in &rows {
            let [_, _, partition, start, bytes, kind, path, size, hash, ..] = row[..] else {
                panic!("{row:?}");
            };
            let path = sanitized(&format!("{partition}/{path}"));
            match kind {
                "partition" => {
                    let start: usize = start.parse().unwrap();
                    let entry = seen.remove(partition);
                    if start >= len {
                        assert!(entry.is_none(), "{image}/{partition}");
                        quiet = false;
                        continue;
                    }
                    let end = start + bytes.parse::<usize>().unwrap();
                    assert!(
                        entry.unwrap().data == data[start..end],
                        "{image}/{partition}"
                    );
                }
                "file" | "hardlink" => {
                    let entry = seen
                        .remove(&path)
                        .unwrap_or_else(|| panic!("{image}/{path}"));
                    assert_eq!(entry.data.len(), size.parse().unwrap(), "{image}/{path}");
                    assert_eq!(sha256(&entry.data), hash, "{image}/{path}");
                }
                "dir" | "softlink" => {
                    assert!(!seen.contains_key(&path), "{image}/{path}");
                    quiet &= kind == "dir";
                }
                other => panic!("manifest kind {other}"),
            }
        }
        seen.retain(|path, _| !path.starts_with("FileSystem-"));
        assert!(seen.is_empty(), "{image}: also {:?}", seen.keys());
        // The table of the cut image has a second partition.
        if image != "toaster-wb2.min.hdf" {
            assert_eq!(report.diagnostics.is_empty(), quiet, "{image}: {report:?}");
        }
    }
}
