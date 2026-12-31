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
