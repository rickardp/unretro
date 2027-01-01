use super::*;
use crate::compat::vec;

// A program whose sections end at 512, with `overlay` behind it.
fn program(overlay: &[u8]) -> Vec<u8> {
    let mut data = vec![0; 512];
    data[..2].copy_from_slice(b"MZ");
    data[60] = 64;
    data[64..68].copy_from_slice(b"PE\0\0");
    data[70] = 1;
    data[84] = 224;
    data[88..90].copy_from_slice(&[0x0B, 0x01]);
    data[88 + 92] = 16;
    let section = 88 + 224;
    data[section + 16..section + 20].copy_from_slice(&128u32.to_le_bytes());
    data[section + 20..section + 24].copy_from_slice(&384u32.to_le_bytes());
    data.extend_from_slice(overlay);
    data
}

fn table(count: u16, records: &[(&str, u32, u16, &[u8])]) -> Vec<u8> {
    let mut data = b"InstallShield\0".to_vec();
    data.extend_from_slice(&count.to_le_bytes());
    data.resize(TABLE_HEADER, 0);
    for (name, flags, zlib, stored) in records {
        let mut record = vec![0; TABLE_RECORD];
        record[..name.len()].copy_from_slice(name.as_bytes());
        record[260..264].copy_from_slice(&flags.to_le_bytes());
        record[268..272].copy_from_slice(&(stored.len() as u32).to_le_bytes());
        record[280..282].copy_from_slice(&zlib.to_le_bytes());
        data.extend_from_slice(&record);
        data.extend_from_slice(stored);
    }
    program(&data)
}

fn open(data: &[u8]) -> InstallShieldExeContainer {
    InstallShieldExeContainer::from_bytes_with_siblings(data, "p".into(), 1, "t.exe", &|_| None)
        .unwrap()
}

#[test]
fn names_make_the_key() {
    let encoded = [
        0x4E, 0x6E, 0x36, 0xBE, 0x3F, 0x9B, 0xD1, 0xC9, 0xBC, 0xED, 0x2C, 0x86, 0x0B, 0x5D, 0xAA,
        0x44,
    ];
    for flags in [2, 6, 0xFFFF_FFFF] {
        let mut data = encoded;
        decode_by_name(&mut data, b"Setup.ini", flags);
        assert_eq!(&data, b"[Info]\r\nName=INT");
    }
    for flags in [0, 4, 0xFFFF_FFFD] {
        let mut data = encoded;
        decode_by_name(&mut data, b"Setup.ini", flags);
        assert_eq!(data, encoded);
    }
}

#[test]
fn the_key_restarts_or_runs_on() {
    let restarting = [
        0x76, 0x9A, 0xFB, 0x68, 0xFA, 0xFB, 0x34, 0xDF, 0xDE, 0x78, 0x97, 0x1F, 0xF8, 0x69, 0x32,
        0x4E,
    ];
    let continuous = [
        0x42, 0x1B, 0x6E, 0x6C, 0x8A, 0x7D, 0xA2, 0x8B, 0x9B, 0x79, 0x77, 0x0F, 0xCE, 0x38, 0x5B,
        0xCD,
    ];
    for (flags, encoded, plain) in [
        (6, restarting, b"08=%s\r\n1150=Setu"),
        (2, continuous, b"s detected an in"),
    ] {
        let mut data = vec![0; 1016];
        data.extend_from_slice(&encoded);
        decode_by_name(&mut data, b"0x0409.ini", flags);
        assert_eq!(&data[1016..], plain, "flags {flags}");
    }
}

#[test]
fn text_ciphers_decode() {
    let zeros = [0xCA, 0xDA, 0x7A, 0x5B, 0x4A, 0x76, 0x3E, 0xA0];
    assert_eq!(decode_ne_text(&zeros.repeat(2)), [0; 16]);
    let name = [
        0xE8, 0x54, 0xF1, 0x4F, 0xC8, 0x4B, 0xA6, 0xEC, 0x6D, 0xCD, 0x53, 0xBF, 0xD0, 0x27, 0xBC,
        0xEC, 0xF5, 0x96, 0xF1, 0x3E, 0xC3, 0xCE, 0x5E, 0xF5, 0x63, 0xCD, 0x10, 0x0F, 0xE8, 0x23,
        0x9E, 0x8E, 0xE2, 0x08, 0x92,
    ];
    assert_eq!(
        decode_ne_text(&name),
        b"D:\\APOLLO\\INSTAL~1\\V1.0US\\SETUP.PKG"
    );
    assert_eq!(
        decode_settings(&[0xDC, 0xED, 0xBD, 0xA9], false),
        b"SCG\x01"
    );
    // From the Descent 3 demo.
    assert_eq!(
        decode_settings(
            &[0x32, 0x21, 0x24, 0x65, 0x38, 0xA3, 0xF6, 0x69, 0xFE, 0x6B],
            true
        ),
        b"SCG\x01\x5D\xC5\x91\x01\x97\x01"
    );
}

#[test]
fn source_paths_are_removed_from_names() {
    let source = b"..\\Out\\";
    assert_eq!(ne_name(b"..\\OUT\\sub\\a.txt", source), b"sub\\a.txt");
    assert_eq!(ne_name(b"C:\\else\\a.txt", source), b"a.txt");
    assert_eq!(ne_name(b"C:\\else\\a.txt", b""), b"a.txt");
    assert_eq!(ne_name(b"a.txt", b""), b"a.txt");
}

#[test]
fn zlib_streams_are_checked() {
    // A stored block with "abc".
    let stream = [
        0x78, 0x01, 0x01, 0x03, 0x00, 0xFC, 0xFF, b'a', b'b', b'c', 0x02, 0x4D, 0x01, 0x27, 0xEE,
    ];
    assert_eq!(unzlib(&stream, 3).unwrap(), b"abc");
    assert_eq!(unzlib(&stream, 2), Err(OVER_BUDGET));
    for len in 0..14 {
        assert!(unzlib(&stream[..len], 99).is_err(), "at {len}");
    }
    // Byte 2 has five unused bits.
    for at in (0..14).filter(|&at| at != 2) {
        let mut bad = stream;
        bad[at] ^= 0x20;
        assert!(unzlib(&bad, 99).is_err(), "at {at}");
    }
}

#[test]
fn damaged_records_are_reported() {
    let good = ("a.txt", 0, 0, &b"abc"[..]);
    let data = table(4, &[good, ("", 2, 0, b"x"), ("z", 0, 1, b"no"), good]);
    let container = open(&data);
    assert_eq!(container.info().entry_count, Some(2));
    assert_eq!(container.get_file("A.TXT"), Some(&b"abc"[..]));
    assert_eq!(
        container.skipped_entries().as_deref(),
        Some("'_' has no name (and 1 more)")
    );

    let container = open(&table(9, &[good]));
    assert_eq!(container.info().entry_count, Some(1));
    assert_eq!(
        container.skipped_entries().as_deref(),
        Some("the last 8 files of the installer are missing")
    );

    let data = table(1, &[good]);
    let container = open(&data[..data.len() - 1]);
    assert_eq!(container.info().entry_count, Some(0));
    assert!(container.skipped_entries().unwrap().starts_with("'a.txt'"));
}

#[test]
fn ordinary_programs_are_not_claimed() {
    for overlay in [
        &b""[..],
        b"\0\0\0\0\0\0\0\0",
        b"NullsoftInst and more",
        b"MSCF\0\0\0\0",
        b"Smart Install Maker\x0012\x0034\0",
        b"NB10\0\0\0\0\0\0\0\0\0\0\0\0C:\\a.pdb\0\0\0\0\0",
        b"\xFF\xFE[\0G\0e\0n\0e\0r\0a\0l\0",
        // Text records that break a rule each.
        b"a.txt\0b\\c.txt\x001.0\x001\0x",
        b"a.txt\0ba.txt\x001.0\x001\0x",
        b"a.txt\0a.txt\x00v1\x001\0x",
        b"a.txt\0a.txt\x001.0\x002\0x",
        b"a.txt\0a.txt\x001.0\0\0x",
    ] {
        assert!(!is_installshield_exe(&program(overlay)), "{overlay:?}");
    }
    assert!(is_installshield_exe(&program(
        b"a.txt\0b\\a.txt\x001.0\x001\0x"
    )));
    assert!(!is_installshield_exe(b"MZ"));
    assert!(!is_installshield_exe(b"InstallShield\0"));
}

#[test]
fn unknown_stream_types_are_refused() {
    let mut data = b"ISSetupStream\0".to_vec();
    data.resize(TABLE_HEADER, 0);
    data[16] = 5;
    let opened = InstallShieldExeContainer::from_bytes_with_siblings(
        &program(&data),
        "p".into(),
        1,
        "t.exe",
        &|_| None,
    );
    assert!(opened.is_err());
}

#[test]
fn web_settings_must_add_up() {
    let mut settings = b"SCG\x01\0\0\0\0\x97\x01\x01\x02\0hi".to_vec();
    assert!(read_settings(&settings).is_some_and(|found| !found.password));
    settings.extend_from_slice(b"\x12\x04\x03\x02\x01");
    assert_eq!(read_settings(&settings).unwrap().crc, Some(0x0102_0304));
    settings.pop();
    assert!(read_settings(&settings).is_none());
    settings.truncate(15);
    settings.extend_from_slice(b"\x0C\x01\0x");
    assert!(read_settings(&settings).unwrap().password);
}

#[test]
fn a_stored_archive_does_not_hide_the_installer() {
    let rar = b"Rar!\x1A\x07\x00\xCF\x90\x73\x00\x00\x0D\x00\x00\x00\x00\x00\x00\x00";
    let data = table(
        2,
        &[("inner.rar", 0, 0, rar), ("readme.txt", 0, 0, b"text")],
    );
    assert!(crate::formats::dos::rar::is_rar_archive(&data));
    assert!(is_installshield_exe(&data));
    assert_eq!(
        crate::detect_format("setup.exe", Some(&data)),
        Some(crate::ContainerFormat::InstallShieldExe)
    );
}

#[test]
fn early_web_installers_that_fail_are_searched() {
    let web = include_bytes!("../../../../../testdata/installshield-exe/web.exe");
    let at = web.windows(4).position(|bytes| bytes == b"MSCF").unwrap();
    let cabinet = &web[at..];
    let with_cabinet = |overlay: &[u8]| {
        let mut data = program(b"");
        data.truncate(384);
        data.extend_from_slice(cabinet);
        data[88 + 224 + 16..][..4].copy_from_slice(&(cabinet.len() as u32).to_le_bytes());
        data.extend_from_slice(overlay);
        data
    };
    let count = open(web).info().entry_count;
    assert!(count > Some(0));

    for (item, size, why) in [
        (&b"\x0C\x01\0x"[..], cabinet.len(), "encrypted"),
        (b"\x12\x01\x02\x03\x04", cabinet.len(), "CRC"),
        (b"\x01\x09\0", cabinet.len(), "damaged settings"),
        (b"\x97\x01", cabinet.len() + 1, "truncated"),
    ] {
        for old in [true, false] {
            let mut settings = b"SCG\x01".to_vec();
            settings.extend_from_slice(&(size as u32).to_le_bytes());
            settings.extend_from_slice(item);
            let mut settings = decode_settings(&settings, true);
            if !old {
                for byte in &mut settings {
                    *byte = !byte.rotate_left(4);
                }
            }
            let len = (settings.len() as u32).to_le_bytes();
            // Near enough to the program for a search to find it.
            let overlay = [&len[..], &settings, cabinet].concat();

            let container = open(&with_cabinet(&overlay));
            let problem = container.skipped_entries().unwrap();
            assert!(problem.contains(why), "{problem}");
            let found = container.info().entry_count;
            match (old, why) {
                (false, _) => assert_eq!(found, Some(0), "{why}"),
                (true, "encrypted" | "CRC") => assert_eq!(found, count, "{why}"),
                (true, _) => assert!(found >= count, "{why}"),
            }

            if matches!(why, "encrypted" | "CRC") {
                let container = open(&program(&overlay));
                assert_eq!(container.info().entry_count, Some(0), "{why}");
                assert!(container.skipped_entries().unwrap().contains(why));
            }
        }
    }
}
