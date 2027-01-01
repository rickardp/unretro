//! Archives in compressed files that are too large to be held, through the
//! public API.
#![cfg(feature = "common")]

use std::collections::BTreeMap;

use unretro::{ContainerFormat, EntryType, Loader, VisitAction, VisitReport};

const FILES: usize = 6;
const SIZE: usize = 4 << 20;

fn data(i: usize) -> Vec<u8> {
    (0..SIZE).map(|at| ((at / 512) * (i + 1)) as u8).collect()
}

fn tgz() -> Vec<u8> {
    let mut out = tar::Builder::new(flate2::write::GzEncoder::new(
        Vec::new(),
        flate2::Compression::fast(),
    ));
    for i in 0..FILES {
        let mut header = tar::Header::new_ustar();
        header.set_size(SIZE as u64);
        header.set_mode(0o644);
        out.append_data(&mut header, format!("d/{}", FILES - i), &data(i)[..])
            .unwrap();
    }
    out.into_inner().unwrap().finish().unwrap()
}

type Files = BTreeMap<String, Vec<u8>>;

fn visit(loader: Loader, types: EntryType) -> (Files, Vec<(String, u64, usize)>, VisitReport) {
    let (mut files, mut archives) = (Files::new(), Vec::new());
    let report = loader
        .visit_with_report(types, |entry| {
            if entry.container_format.is_some() {
                assert_eq!(entry.container_format, Some(ContainerFormat::Tar));
                assert_eq!(
                    entry.metadata.unwrap().compression_method.as_deref(),
                    Some("deflate")
                );
                archives.push((entry.path.to_owned(), entry.size(), entry.data.len()));
            } else {
                assert_eq!(entry.size(), entry.data.len() as u64);
                files.insert(entry.path.to_owned(), entry.data.to_vec());
            }
            Ok(VisitAction::Continue)
        })
        .unwrap();
    (files, archives, report)
}

#[test]
fn a_large_archive_is_the_same_whole_announced_and_omitted() {
    let packed = tgz();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.tgz");
    std::fs::write(&path, &packed).unwrap();
    let path = path.to_str().unwrap();
    let load = || Loader::from_path(path);

    let (files, whole, report) = visit(load(), EntryType::All);
    assert_eq!(files.len(), FILES);
    assert_eq!(files[&format!("{path}/a.tar/d/6")], data(0));
    assert_eq!(whole.len(), 1);
    assert_eq!(whole[0].1, whole[0].2 as u64);

    let (announced_files, announced, other) =
        visit(load().announcing_wrapped_archives(), EntryType::All);
    assert!(announced_files == files);
    assert_eq!(announced, [(whole[0].0.clone(), whole[0].1, 0)]);
    assert_eq!(format!("{other:?}"), format!("{report:?}"));

    let (leaves, none, other) = visit(load(), EntryType::Leaves);
    assert!(leaves == files && none.is_empty());
    assert_eq!(other.diagnostics, report.diagnostics);

    // One level less, and the archive is a leaf with its data.
    for loader in [load(), load().announcing_wrapped_archives()] {
        let (files, archives, _) = visit(loader.with_max_depth(1), EntryType::All);
        assert!(files.is_empty());
        assert_eq!(archives, whole);
    }

    let one = format!("{path}/a.tar/d/2");
    let (found, _, _) = visit(Loader::from_virtual_path(&one), EntryType::Leaves);
    assert!(found == Files::from([(one, data(4))]));
}

#[test]
fn a_visitor_can_leave_an_announced_archive_closed() {
    let mut seen = 0;
    Loader::from_bytes(tgz(), "a.tgz")
        .announcing_wrapped_archives()
        .visit(EntryType::All, |_| {
            seen += 1;
            Ok(VisitAction::Handled)
        })
        .unwrap();
    assert_eq!(seen, 1);
}

#[test]
fn damage_rejects_a_large_file_in_every_mode() {
    let mut packed = tgz();
    let end = packed.len() - 8;
    packed[end] ^= 1;
    for types in [EntryType::All, EntryType::Leaves] {
        let (files, archives, report) = visit(Loader::from_bytes(packed.clone(), "a.tgz"), types);
        assert!(files.is_empty() && archives.is_empty());
        assert!(report.has_root_failures());
        assert!(report.diagnostics[0].message.contains("CRC-32 mismatch"));
    }
}

// Files that look like the volumes of several sets are read a second time,
// without going back and forth between the sets.
#[cfg(all(feature = "dos", feature = "edit"))]
#[test]
fn many_small_volumes_in_a_large_archive_are_all_listed() {
    let mut seed = 1_u32;
    let filler: Vec<u8> = core::iter::repeat_with(|| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 24) as u8
    })
    .take(6 << 20)
    .collect();
    for (sets, volumes, interleaved) in [(2, 300, false), (200, 3, true)] {
        let encoder = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::best());
        let mut out = tar::Builder::new(encoder);
        let mut add = |name: String, data: &[u8]| {
            let mut header = tar::Header::new_ustar();
            header.set_size(data.len() as u64);
            header.set_mode(0o644);
            out.append_data(&mut header, name, data).unwrap();
        };
        let (outer, inner) = if interleaved {
            (volumes, sets)
        } else {
            (sets, volumes)
        };
        add("filler".into(), &filler);
        for a in 0..outer {
            for b in 0..inner {
                let (set, volume) = if interleaved { (b, a) } else { (a, b) };
                add(format!("v{set}.7z.{volume:03}"), b"small");
            }
            add(format!("filler{a}"), &filler);
        }
        let packed = out.into_inner().unwrap().finish().unwrap();
        let (files, _, _) = visit(Loader::from_bytes(packed, "a.tar.bz2"), EntryType::Leaves);
        assert_eq!(files.len(), sets * volumes + outer + 1);
    }
}

// A 7z archive with one stored file.
#[cfg(feature = "dos")]
fn seven(name: &str, data: &[u8]) -> Vec<u8> {
    let crc = |data: &[u8]| {
        let mut crc = flate2::Crc::new();
        crc.update(data);
        crc.sum().to_le_bytes()
    };
    let size = [&[0xFF][..], &(data.len() as u64).to_le_bytes()].concat();
    let name: Vec<u8> = format!("{name}\0")
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    let header = [
        &[1, 4, 6, 0, 1, 9][..],
        &size,
        &[0, 7, 0x0B, 1, 0, 1, 1, 0, 0x0C],
        &size,
        &[0x0A, 1],
        &crc(data),
        &[0, 0, 5, 1, 0x11, name.len() as u8 + 1, 0],
        &name,
        &[0, 0],
    ]
    .concat();
    let next = [
        &(data.len() as u64).to_le_bytes()[..],
        &(header.len() as u64).to_le_bytes(),
        &crc(&header),
    ]
    .concat();
    let mut out = b"7z\xBC\xAF\x27\x1C\0\x04".to_vec();
    out.extend(crc(&next));
    out.extend([&next[..], data, &header].concat());
    out
}

#[cfg(feature = "dos")]
#[test]
fn a_large_archive_in_a_7z_archive() {
    let mut plain = Vec::new();
    std::io::Read::read_to_end(&mut flate2::read::GzDecoder::new(&tgz()[..]), &mut plain).unwrap();
    let packed = seven("d/a.tar", &plain);
    let load = |data: &[u8]| Loader::from_bytes(data.to_vec(), "a.7z");
    let visit = |loader: Loader, types| {
        let (mut files, mut archives) = (Files::new(), Vec::new());
        let report = loader
            .visit_with_report(types, |entry| {
                if entry.container_format == Some(ContainerFormat::Tar) {
                    let method = entry.metadata.unwrap().compression_method.clone();
                    assert_eq!(method.as_deref(), Some("stored"));
                    archives.push((entry.size(), entry.data.len()));
                } else {
                    files.insert(entry.path.to_owned(), entry.data.to_vec());
                }
                Ok(VisitAction::Continue)
            })
            .unwrap();
        (files, archives, report)
    };

    let (files, whole, report) = visit(load(&packed), EntryType::All);
    assert_eq!(files.len(), FILES);
    assert!(files["a.7z/d/a.tar/d/6"] == data(0));
    assert_eq!(whole, [(plain.len() as u64, plain.len())]);
    assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
    // No data shows that it is read in pieces.
    let announced = visit(load(&packed).announcing_wrapped_archives(), EntryType::All);
    assert!(announced.0 == files);
    assert_eq!(announced.1, [(plain.len() as u64, 0)]);
    assert_eq!(format!("{:?}", announced.2), format!("{report:?}"));
    let (leaves, none, _) = visit(load(&packed), EntryType::Leaves);
    assert!(leaves == files && none.is_empty());

    let mut damaged = packed;
    damaged[32 + plain.len() / 2] ^= 1;
    for types in [EntryType::All, EntryType::Leaves] {
        let loader = load(&damaged).announcing_wrapped_archives();
        let (files, archives, report) = visit(loader, types);
        assert!(files.is_empty() && archives.is_empty());
        let message = &report.diagnostics[0].message;
        assert!(message.contains("fails its CRC check"), "{message}");
    }
}

// The sidecars are read by name while their files are visited.
#[cfg(feature = "macintosh")]
#[test]
fn sidecars_in_a_large_archive_are_applied() {
    use std::io::Write;

    let mut sidecar = vec![0, 5, 0x16, 7, 0, 2, 0, 0];
    sidecar.extend([0; 16]);
    sidecar.extend([0, 1, 0, 0, 0, 9, 0, 0, 0, 38, 0, 0, 0, 32]);
    sidecar.extend(b"TEXTttxt");
    sidecar.extend([0; 24]);
    let mut out = tar::Builder::new(Vec::new());
    for i in 0..FILES {
        for (name, data) in [
            (format!("._{i}"), sidecar.clone()),
            (i.to_string(), data(i)),
        ] {
            let mut header = tar::Header::new_ustar();
            header.set_size(data.len() as u64);
            out.append_data(&mut header, name, &data[..]).unwrap();
        }
    }
    let mut packed = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    packed.write_all(&out.into_inner().unwrap()).unwrap();
    let packed = packed.finish().unwrap();
    for types in [EntryType::All, EntryType::Leaves] {
        let mut kinds = 0;
        let mut files = 0;
        Loader::from_bytes(packed.clone(), "a.tgz")
            .visit(types, |entry| {
                if entry.container_format.is_none() {
                    files += 1;
                    let metadata = entry.metadata.unwrap().to_string();
                    kinds += usize::from(metadata.contains("TEXT"));
                }
                Ok(VisitAction::Continue)
            })
            .unwrap();
        assert_eq!((files, kinds), (FILES, FILES));
    }
}

// Files in front of the damage are extracted, but the command fails.
#[cfg(all(feature = "edit", feature = "full"))]
#[test]
fn damage_in_a_file_that_is_decoded_once_fails_the_command() {
    use std::io::{Read, Write};
    use std::process::Command;
    let mut archive = Vec::new();
    flate2::read::GzDecoder::new(&tgz()[..])
        .read_to_end(&mut archive)
        .unwrap();
    let mut out = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::fast());
    out.write_all(&archive).unwrap();
    let mut packed = out.finish().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.tar.bz2");
    let run = |packed: &[u8], action: &str| {
        std::fs::write(&path, packed).unwrap();
        Command::new(env!("CARGO_BIN_EXE_unretro"))
            .args([action, path.to_str().unwrap(), "-C"])
            .arg(dir.path().join("out"))
            .output()
            .unwrap()
    };
    let listed = run(&packed, "-tf");
    let stdout = String::from_utf8_lossy(&listed.stdout);
    assert!(listed.status.success());
    assert!(stdout.contains("a.tar/ - 24.0 MiB"), "{stdout}");

    let at = packed.len() - 100;
    packed[at] ^= 0x10;
    let result = run(&packed, "-xf");
    assert_eq!(result.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&result.stderr).contains("CRC mismatch"));
    let first = dir.path().join(format!("out/a.tar/d/{FILES}"));
    assert_eq!(std::fs::read(first).unwrap(), data(0));
    assert!(!dir.path().join("out/a.tar/d/1").exists());
}
