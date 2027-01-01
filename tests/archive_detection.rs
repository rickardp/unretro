//! Recognition of ARC, ZOO, StuffIt X, PackIt and DiskDoubler files among the
//! formats that share their names, and joining of split DiskDoubler files.

#![cfg(any(feature = "dos", feature = "macintosh"))]

use unretro::{ContainerFormat, detect_format};

#[cfg(feature = "dos")]
mod dos {
    use super::*;

    fn arc() -> Vec<u8> {
        let mut archive = b"\x1A\x02A.TXT\0\0\0\0\0\0\0\0".to_vec();
        archive.extend_from_slice(&3u32.to_le_bytes());
        archive.extend_from_slice(&[0; 6]);
        archive.extend_from_slice(&3u32.to_le_bytes());
        archive.extend_from_slice(b"one\x1A\0");
        archive
    }

    fn zoo() -> Vec<u8> {
        let tag = [0xDC, 0xA7, 0xC4, 0xFD];
        let mut archive = b"ZOO 2.10 Archive.\x1A\0\0".to_vec();
        archive.extend_from_slice(&tag);
        archive.extend_from_slice(&34u32.to_le_bytes());
        archive.extend_from_slice(&34u32.wrapping_neg().to_le_bytes());
        archive.extend_from_slice(&[1, 0]);
        archive.extend_from_slice(&tag);
        archive.resize(85, 0);
        archive
    }

    fn program() -> Vec<u8> {
        let mut program = vec![0u8; 1000];
        program[..6].copy_from_slice(&[b'M', b'Z', 0xE8, 1, 2, 0]);
        program
    }

    #[test]
    fn found_by_content_under_any_name() {
        for name in ["x.arc", "x.ark", "x.sdn", "x.pak", "x.zoo", "x.sit", "x"] {
            assert_eq!(
                detect_format(name, Some(&arc())),
                Some(ContainerFormat::Arc),
                "{name}"
            );
            assert_eq!(
                detect_format(name, Some(&zoo())),
                Some(ContainerFormat::Zoo),
                "{name}"
            );
            let text = b"The archive x.arc was made with ARC, ZOO or PAK.\r\n".repeat(20);
            assert_eq!(detect_format(name, Some(&text)), None, "{name}");
        }
    }

    #[test]
    fn found_behind_programs() {
        let sfx = [program(), arc()].concat();
        assert_eq!(
            detect_format("x.exe", Some(&sfx)),
            Some(ContainerFormat::Arc)
        );
        let sfx = [program(), zoo()].concat();
        assert_eq!(
            detect_format("x.exe", Some(&sfx)),
            Some(ContainerFormat::Zoo)
        );
        let com = [&[0xE9, 0, 0][..], &arc()].concat();
        assert_eq!(
            detect_format("X.COM", Some(&com)),
            Some(ContainerFormat::Arc)
        );
        assert_eq!(detect_format("x.dat", Some(&com)), None);
        assert_eq!(detect_format("x.exe", Some(&program())), None);
    }

    #[test]
    fn a_cut_archive_needs_its_extension() {
        let archive = arc();
        let cut = &archive[..archive.len() - 2];
        assert_eq!(
            detect_format("d/x.arc", Some(cut)),
            Some(ContainerFormat::Arc)
        );
        assert_eq!(
            detect_format("d/x.PAK", Some(cut)),
            Some(ContainerFormat::Arc)
        );
        assert_eq!(detect_format("d.arc/x", Some(cut)), None);
    }

    #[cfg(feature = "game")]
    #[test]
    fn quake_files_keep_their_extension() {
        let mut quake = b"PACK".to_vec();
        quake.extend_from_slice(&12u32.to_le_bytes());
        quake.extend_from_slice(&0u32.to_le_bytes());
        assert_eq!(
            detect_format("pak0.pak", Some(&quake)),
            Some(ContainerFormat::Pak)
        );
    }
}

#[cfg(feature = "macintosh")]
mod macintosh {
    use super::*;
    use unretro::{EntryType, Loader, VisitAction, VisitReport};

    // Polynomial 1021, as MacBinary, PackIt and DiskDoubler use it.
    fn crc(data: &[u8]) -> [u8; 2] {
        data.iter()
            .fold(0u16, |mut crc, &byte| {
                crc ^= u16::from(byte) << 8;
                for _ in 0..8 {
                    crc = (crc << 1) ^ if crc & 0x8000 != 0 { 0x1021 } else { 0 };
                }
                crc
            })
            .to_be_bytes()
    }

    fn macbinary(name: &str, type_code: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut file = vec![0u8; 128];
        file[1] = name.len() as u8;
        file[2..2 + name.len()].copy_from_slice(name.as_bytes());
        file[65..69].copy_from_slice(type_code);
        file[69..73].copy_from_slice(type_code);
        file[83..87].copy_from_slice(&(data.len() as u32).to_be_bytes());
        file[122] = 129;
        file[123] = 129;
        let sum = crc(&file[..124]);
        file[124..126].copy_from_slice(&sum);
        file.extend_from_slice(data);
        file.resize(file.len().next_multiple_of(128), 0);
        file
    }

    fn split(whole: &[u8], sizes: &[usize]) -> Vec<Vec<u8>> {
        let mut rest = whole;
        sizes
            .iter()
            .enumerate()
            .map(|(index, &size)| {
                let (payload, left) = rest.split_at(size);
                rest = left;
                let mut part = vec![0u8; 94];
                part[..8].copy_from_slice(b"SPLTset1");
                part[8..12].copy_from_slice(&(whole.len() as u32).to_be_bytes());
                part[16..24].copy_from_slice(b"TEXTttxt");
                part[41] = sizes.len() as u8;
                part[43] = index as u8;
                part[44..48].copy_from_slice(&(size as u32).to_be_bytes());
                part[48..50].copy_from_slice(&crc(payload));
                part[90..94].copy_from_slice(b"SPLT");
                part.extend_from_slice(payload);
                part
            })
            .collect()
    }

    fn list(loader: Loader) -> (Vec<(String, Vec<u8>)>, VisitReport) {
        let mut entries = Vec::new();
        let report = loader
            .visit_with_report(EntryType::Leaves, |entry| {
                entries.push((entry.path.replace('\\', "/"), entry.data.to_vec()));
                Ok(VisitAction::Continue)
            })
            .unwrap();
        (entries, report)
    }

    #[test]
    fn encrypted_packit_needs_a_name_or_a_type() {
        let data = b"PMa6 no more is known about this file";
        assert_eq!(detect_format("x", Some(data)), None);
        assert_eq!(
            detect_format("x.PIT", Some(data)),
            Some(ContainerFormat::PackIt)
        );
        let (entries, report) = list(Loader::from_bytes(macbinary("x", b"PIT ", data), "f"));
        assert_eq!(entries, [("f/x".to_string(), data.to_vec())]);
        assert_eq!(report.diagnostics.len(), 1, "{:?}", report.diagnostics);
        let (entries, report) = list(Loader::from_bytes(macbinary("x", b"TEXT", data), "f"));
        assert_eq!(entries, [("f/x".to_string(), data.to_vec())]);
        assert!(report.diagnostics.is_empty());
    }

    #[test]
    fn disk_images_named_dd_are_not_diskdoubler_files() {
        assert_eq!(detect_format("disk.dd", Some(&[0xAB; 4096])), None);
        let mut damaged = vec![0u8; 200];
        damaged[..4].copy_from_slice(&[0xAB, 0xCD, 0, 0x54]);
        assert_eq!(detect_format("x.dd", Some(&damaged)), None);
        let part = &split(b"text", &[4])[0];
        assert_eq!(
            detect_format("x.1", Some(part)),
            Some(ContainerFormat::DiskDoubler)
        );
    }

    #[test]
    fn a_split_file_is_joined_from_a_folder() {
        let whole = b"The parts of this text are joined.";
        let parts = split(whole, &[10, 12, 12]);
        for wrapped in [false, true] {
            let folder = tempfile::tempdir().unwrap();
            for (index, part) in parts.iter().enumerate() {
                let name = format!("Text.{}", index + 1);
                let part = if wrapped {
                    macbinary(&name, b"DDSP", part)
                } else {
                    part.clone()
                };
                std::fs::write(folder.path().join(name), part).unwrap();
            }
            let root = folder.path().to_str().unwrap().replace('\\', "/");

            let (entries, report) = list(Loader::from_path(folder.path()));
            assert_eq!(entries, [(format!("{root}/Text.1/Text"), whole.to_vec())]);
            assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);

            let (entries, report) = list(Loader::from_path(folder.path().join("Text.3")));
            assert_eq!(entries, [(format!("{root}/Text.3/Text"), whole.to_vec())]);
            assert_eq!(report.root_format, Some(ContainerFormat::DiskDoubler));

            std::fs::remove_file(folder.path().join("Text.2")).unwrap();
            // The others stay as they are, to be joined later.
            let (entries, report) = list(Loader::from_path(folder.path()));
            let expected = [1, 3].map(|number| {
                let name = format!("{root}/Text.{number}");
                let path = if wrapped {
                    format!("{name}/Text.{number}")
                } else {
                    name
                };
                (path, parts[number - 1].clone())
            });
            assert_eq!(entries, expected);
            assert_eq!(report.diagnostics.len(), 1, "{:?}", report.diagnostics);
            assert!(report.diagnostics[0].message.contains("part 2 of 3"));

            let (entries, report) = list(Loader::from_path(folder.path().join("Text.3")));
            assert_eq!(report.diagnostics.len(), 1, "{:?}", report.diagnostics);
            assert!(report.diagnostics[0].message.contains("part 2 of 3"));
            if wrapped {
                let path = format!("{root}/Text.3/Text.3");
                assert_eq!(entries, [(path, parts[2].clone())]);
                assert_eq!(report.root_format, Some(ContainerFormat::MacBinary));
            } else {
                assert!(entries.is_empty());
            }
        }
    }

    #[test]
    fn a_split_file_with_padded_numbers_is_joined() {
        let whole = b"eleven part";
        let parts = split(whole, &[1; 11]);
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().to_str().unwrap().replace('\\', "/");
        let path = |number: usize| folder.path().join(format!("Big.{number:02}"));
        for (index, part) in parts.iter().enumerate() {
            std::fs::write(path(index + 1), part).unwrap();
        }
        let (entries, report) = list(Loader::from_path(folder.path()));
        assert_eq!(entries, [(format!("{root}/Big.01/Big"), whole.to_vec())]);
        assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
        let (entries, _) = list(Loader::from_path(path(10)));
        assert_eq!(entries, [(format!("{root}/Big.10/Big"), whole.to_vec())]);

        // Another file with the unpadded name does not get in the way.
        let other = folder.path().join("Big.1");
        std::fs::write(&other, "a manual page").unwrap();
        let (entries, report) = list(Loader::from_path(folder.path()));
        let joined = (format!("{root}/Big.01/Big"), whole.to_vec());
        let plain = (format!("{root}/Big.1"), b"a manual page".to_vec());
        assert_eq!(entries.len(), 2, "{entries:?}");
        assert!(entries.contains(&joined) && entries.contains(&plain));
        assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
        std::fs::remove_file(other).unwrap();

        std::fs::remove_file(path(1)).unwrap();
        let (entries, report) = list(Loader::from_path(folder.path()));
        assert_eq!(entries.len(), 10);
        assert_eq!(report.diagnostics.len(), 1, "{:?}", report.diagnostics);
        assert!(report.diagnostics[0].message.contains("part 1 of 11"));
    }

    #[test]
    fn a_part_beyond_the_last_is_listed_and_reported() {
        let parts = split(b"two parts", &[4, 5]);
        let mut extra = parts[1].clone();
        extra[43] = 2;
        let folder = tempfile::tempdir().unwrap();
        for (number, part) in (1..).zip([&parts[0], &parts[1], &extra]) {
            std::fs::write(folder.path().join(format!("Big.{number}")), part).unwrap();
        }
        let root = folder.path().to_str().unwrap().replace('\\', "/");
        let (entries, report) = list(Loader::from_path(folder.path()));
        assert_eq!(
            entries,
            [
                (format!("{root}/Big.1/Big"), b"two parts".to_vec()),
                (format!("{root}/Big.3"), extra),
            ]
        );
        assert_eq!(report.diagnostics.len(), 1, "{:?}", report.diagnostics);
        assert!(report.diagnostics[0].message.contains("part 3 of only 2"));
    }

    #[cfg(feature = "common")]
    #[test]
    fn a_split_file_is_joined_from_an_archive() {
        let whole = b"The parts of this text are joined.";
        let mut builder = tar::Builder::new(Vec::new());
        // The later part comes first and another set has the same names.
        for (folder, sizes) in [("a", [20, 14]), ("b", [4, 30])] {
            for (index, part) in split(whole, &sizes).iter().enumerate().rev() {
                let mut header = tar::Header::new_gnu();
                header.set_size(part.len() as u64);
                header.set_mode(0o644);
                header.set_cksum();
                let name = format!("{folder}/Text.dd.{}", index + 1);
                builder
                    .append_data(&mut header, name, part.as_slice())
                    .unwrap();
            }
        }
        let archive = builder.into_inner().unwrap();
        let (entries, report) = list(Loader::from_bytes(archive, "x.tar"));
        assert_eq!(
            entries,
            [
                ("x.tar/a/Text.dd.1/Text.dd".to_string(), whole.to_vec()),
                ("x.tar/b/Text.dd.1/Text.dd".to_string(), whole.to_vec()),
            ]
        );
        assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
    }

    #[cfg(any(feature = "common", feature = "dos"))]
    fn fixture(path: &str) -> Vec<u8> {
        let testdata = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata");
        std::fs::read(testdata.join(path)).unwrap()
    }

    #[cfg(feature = "common")]
    fn stored_zip(files: &[(&str, &[u8])]) -> Vec<u8> {
        use std::io::{Cursor, Write};
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        for (name, data) in files {
            writer.start_file(*name, options).unwrap();
            writer.write_all(data).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    #[cfg(any(feature = "common", feature = "dos"))]
    fn program(archive: &[u8]) -> Vec<u8> {
        let mut program = vec![0u8; 1024];
        program[..2].copy_from_slice(b"MZ");
        program.extend_from_slice(archive);
        program
    }

    #[cfg(feature = "common")]
    #[test]
    fn a_part_without_its_set_can_be_unwrapped() {
        let part = &split(b"The parts of this text are joined.", &[20, 14])[1];
        let wrapped = macbinary("Text.2", b"DDSP", part);
        for data in [&wrapped, part] {
            let archive = stored_zip(&[("a", b"text"), ("mac.2", data)]);
            let (entries, report) = list(Loader::from_bytes(archive, "x.zip"));
            assert_eq!(entries[0], ("x.zip/a".to_string(), b"text".to_vec()));
            let path = if data == part {
                "x.zip/mac.2"
            } else {
                "x.zip/mac.2/Text.2"
            };
            assert_eq!(entries[1], (path.to_string(), part.clone()));
            assert_eq!(entries.len(), 2);
            assert_eq!(report.diagnostics.len(), 1, "{:?}", report.diagnostics);
            assert!(
                report.diagnostics[0]
                    .message
                    .contains("part 1 of 2 is missing")
            );
        }
        let (entries, report) = list(Loader::from_bytes(wrapped, "x"));
        assert_eq!(entries, [("x/Text.2".to_string(), part.clone())]);
        assert_eq!(report.diagnostics.len(), 1, "{:?}", report.diagnostics);
    }

    // A stored member may look like the archive behind a program.
    #[cfg(feature = "common")]
    #[test]
    fn stored_members_do_not_hide_the_archive_of_a_program() {
        let sitx = fixture("stuffitx/solid.sitx");
        let files: [(&str, &[u8]); 3] = [("a", b"1"), ("b.sitx", &sitx), ("c", b"2")];
        let data = program(&stored_zip(&files));
        for name in ["x.exe", "x"] {
            assert_eq!(detect_format(name, Some(&data)), Some(ContainerFormat::Zip));
        }
        let (entries, _) = list(Loader::from_bytes(data, "x"));
        assert!(
            ["x/a", "x/c"]
                .iter()
                .all(|path| entries.iter().any(|e| e.0 == *path))
        );
        assert_eq!(
            detect_format("x.exe", Some(&program(&sitx))),
            Some(ContainerFormat::StuffItX)
        );

        let hqx = fixture("diskdoubler/ddar.dd.hqx");
        let text = b"line\r\n".repeat(600);
        let data = program(&stored_zip(&[("a", &text), ("b.hqx", &hqx)]));
        assert_eq!(detect_format("x", Some(&data)), Some(ContainerFormat::Zip));
        let mail = [&text[..], &hqx].concat();
        assert_eq!(
            detect_format("x", Some(&mail)),
            Some(ContainerFormat::BinHex)
        );
    }

    #[cfg(all(feature = "common", feature = "dos"))]
    #[test]
    fn a_first_stored_member_is_not_the_archive_of_a_program() {
        // The size of the image: two blocks.
        let program = |archive: &[u8]| {
            let mut program = program(archive);
            program[4] = 2;
            program
        };
        let text = b"text".repeat(20);
        for (path, format) in [
            ("arc/small.arc", ContainerFormat::Arc),
            ("zoo/type2.zoo", ContainerFormat::Zoo),
        ] {
            let inner = fixture(path);
            let zip = stored_zip(&[("X.OLD", &inner), ("b", &text)]);
            let data = program(&zip);
            assert_eq!(
                detect_format("x.exe", Some(&data)),
                Some(ContainerFormat::Zip)
            );
            let (entries, _) = list(Loader::from_bytes(data, "x.exe"));
            assert!(entries.contains(&("x.exe/b".to_string(), text.clone())));
            let com = [&[0xE9; 900][..], &zip].concat();
            assert_eq!(
                detect_format("x.com", Some(&com)),
                Some(ContainerFormat::Zip)
            );

            // A 7z archive starts with its header and the first stored file.
            let header = fixture("7z/method-copy.7z")[..32].to_vec();
            let data = program(&[header, inner.clone()].concat());
            assert_ne!(detect_format("x.exe", Some(&data)), Some(format));
            assert_eq!(detect_format("x.exe", Some(&program(&inner))), Some(format));
        }
    }

    #[cfg(feature = "dos")]
    #[test]
    fn a_sevenzip_program_is_not_taken_for_its_stuffit_x_member() {
        let sitx = fixture("stuffitx/solid.sitx");
        let data = [program(&fixture("7z/method-copy.7z")), sitx].concat();
        assert_eq!(
            detect_format("x.exe", Some(&data)),
            Some(ContainerFormat::SevenZip)
        );
    }
}
