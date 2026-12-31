//! CUE and NRG track replacement against independently decoded track layouts.
#![cfg(all(feature = "edit", feature = "common", feature = "dos"))]
use std::io::{Cursor, Read, Write};
use unretro::{EditErrorKind, EditLimits, Error, Loader};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};
const SHEET:&[u8]=b"FILE \"tracks.bin\" BINARY\nTRACK 01 MODE1/2048\nINDEX 01 00:00:00\nTRACK 02 AUDIO\nINDEX 00 00:00:01\nINDEX 01 00:00:02\n";
fn archive(sheet: &[u8]) -> Vec<u8> {
    let mut z = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in [
        ("cd/disc.cue", sheet),
        ("cd/alias.cue", sheet),
        ("cd/tracks.bin", &vec![1; 2048 + 2 * 2352]),
        ("cd/other", &b"untouched"[..]),
    ] {
        z.start_file(
            name,
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated),
        )
        .unwrap();
        z.write_all(data).unwrap();
    }
    z.finish().unwrap().into_inner()
}

// A WAVE file in the format of CD audio.
fn wave(samples: &[u8]) -> Vec<u8> {
    let mut file = b"RIFF".to_vec();
    file.extend((36 + samples.len() as u32).to_le_bytes());
    file.extend(b"WAVEfmt \x10\0\0\0\x01\0\x02\0");
    file.extend(44_100u32.to_le_bytes());
    file.extend(176_400u32.to_le_bytes());
    file.extend(b"\x04\0\x10\0data");
    file.extend((samples.len() as u32).to_le_bytes());
    file.extend(samples);
    file
}

#[test]
fn audio_tracks_are_read_and_replaced_as_wave_files() {
    let sheet = [
        &b"TITLE \"Album\"\n"[..],
        SHEET,
        b"TITLE \"One/Two\"\nPERFORMER Me\n",
    ]
    .concat();
    let src = archive(&sheet);
    let name = "track02 - One_Two.wav";
    let mut listed = Vec::new();
    Loader::from_bytes(src.clone(), "backup.zip")
        .visit(unretro::EntryType::All, |entry| {
            if entry.path.ends_with(&format!("disc.cue/{name}")) {
                listed = entry.data.to_vec();
            }
            Ok(unretro::VisitAction::Continue)
        })
        .unwrap();
    let mut tx = Loader::from_bytes(src, "backup.zip").edit().unwrap();
    let mut disc = tx.container("cd/disc.cue").unwrap();
    let read = disc.read(name).unwrap().to_vec();
    assert_eq!(read, listed);
    assert_eq!(read[44..44 + 2352], [1; 2352]);
    assert!(disc.container(name).is_err());
    let mut mono = wave(&[3; 2352]);
    mono[22] = 1;
    for bad in [
        vec![3; 2352],
        vec![3; 2352 + 44],
        wave(&[3; 2350]),
        wave(&[3; 4704]),
        mono,
    ] {
        assert!(disc.replace(name, bad).is_err());
    }
    // Other chunks before or after the samples do not end up on the disc.
    let mut tagged = read;
    tagged[44..44 + 2352].fill(3);
    disc.replace(name, tagged).unwrap();
    let mut result = ZipArchive::new(Cursor::new(tx.commit_bytes().unwrap())).unwrap();
    assert_eq!(
        get(&mut result, "cd/tracks.bin"),
        [vec![1; 2048 + 2352], vec![3; 2352]].concat()
    );
    assert_eq!(get(&mut result, "cd/disc.cue"), sheet);
}

#[test]
fn compressed_cue_sibling_is_charged_to_the_transaction() {
    let src = archive(SHEET);
    let mut tx = Loader::from_bytes(src.clone(), "backup.zip")
        .edit_with_limits({
            let mut limits = EditLimits::default();
            limits.max_retained_bytes = 4096;
            limits
        })
        .unwrap();
    assert!(
        matches!(tx.container("cd/disc.cue"), Err(Error::Edit(e)) if e.kind == EditErrorKind::ResourceLimit)
    );
    tx.replace("cd/tracks.bin", vec![7; 4096]).unwrap();
    let mut out = ZipArchive::new(Cursor::new(tx.commit_bytes().unwrap())).unwrap();
    assert_eq!(get(&mut out, "cd/tracks.bin"), vec![7; 4096]);
}
fn get(z: &mut ZipArchive<Cursor<Vec<u8>>>, name: &str) -> Vec<u8> {
    let mut b = Vec::new();
    z.by_name(name).unwrap().read_to_end(&mut b).unwrap();
    b
}
#[test]
fn nested_cue_edits_only_bin_tracks_and_reserves_sheet_and_sibling() {
    let src = archive(SHEET);
    let mut tx = Loader::from_bytes(src.clone(), "backup.zip")
        .edit()
        .unwrap();
    tx.container("cd/disc.cue").unwrap();
    assert_eq!(tx.commit_bytes().unwrap(), src);
    let mut tx = Loader::from_bytes(src, "backup.zip").edit().unwrap();
    let mut disc = tx.container("cd/disc.cue").unwrap();
    assert!(disc.replace("track01.img", b"short").is_err());
    disc.replace("track01.img", vec![2; 2048]).unwrap();
    disc.replace("track02.wav", wave(&[3; 2352])).unwrap();
    assert!(tx.replace("cd/tracks.bin", []).is_err());
    assert!(tx.replace("cd/disc.cue", []).is_err());
    assert!(tx.container("cd/alias.cue").is_err());
    let mut result = ZipArchive::new(Cursor::new(tx.commit_bytes().unwrap())).unwrap();
    assert_eq!(get(&mut result, "cd/disc.cue"), SHEET);
    assert_eq!(
        get(&mut result, "cd/tracks.bin"),
        [vec![2; 2048], vec![1; 2352], vec![3; 2352]].concat()
    );
    assert_eq!(get(&mut result, "cd/other"), b"untouched");
}
#[test]
fn clean_cue_inspection_allows_replacing_the_bin_and_rejects_unsafe_references() {
    let mut tx = Loader::from_bytes(archive(SHEET), "backup.zip")
        .edit()
        .unwrap();
    tx.container("cd/disc.cue").unwrap();
    tx.replace("cd/tracks.bin", b"complete replacement")
        .unwrap();
    assert!(tx.container("cd/disc.cue").is_err());
    for file in ["../tracks.bin", "/tracks.bin", "missing.bin"] {
        let sheet = format!("FILE \"{file}\" BINARY\nTRACK 01 AUDIO\nINDEX 01 00:00:00\n");
        let mut tx = Loader::from_bytes(archive(sheet.as_bytes()), "backup.zip")
            .edit()
            .unwrap();
        assert!(tx.container("cd/disc.cue").is_err());
    }
}

#[test]
fn unicode_cue_sheet_cannot_hide_another_file_after_dos_eof() {
    let text = format!(
        "{}\u{1a}FILE other.bin BINARY\n",
        std::str::from_utf8(SHEET).unwrap()
    );
    let mut sheets = vec![[&[0xef, 0xbb, 0xbf][..], text.as_bytes()].concat()];
    let mut utf16 = vec![0xff, 0xfe];
    utf16.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
    sheets.push(utf16);
    for sheet in sheets {
        let mut tx = Loader::from_bytes(archive(&sheet), "backup.zip")
            .edit()
            .unwrap();
        assert!(tx.container("cd/disc.cue").is_err());
    }
}

#[test]
fn nrg_dao_track_matches_both_indexes_and_the_session_count() {
    let mut src = Vec::new();
    flate2::read::GzDecoder::new(&include_bytes!("../testdata/nrg/dao-v2.nrg.gz")[..])
        .read_to_end(&mut src)
        .unwrap();
    let chunk = |tag: &[u8; 4]| src.windows(4).rposition(|window| window == tag).unwrap() + 8;
    let cue = chunk(b"CUEX");
    let dao = chunk(b"DAOX");
    let sinf = chunk(b"SINF");
    let first = u64::from_be_bytes(src[dao + 48..dao + 56].try_into().unwrap()) as usize;
    let last = u64::from_be_bytes(src[dao + 56..dao + 64].try_into().unwrap()) as usize;
    let mut tx = Loader::from_bytes(src.clone(), "disc.nrg").edit().unwrap();
    tx.replace("track01.img", vec![5; last - first]).unwrap();
    let out = tx.commit_bytes().unwrap();
    assert_eq!(&out[..first], &src[..first]);
    assert!(out[first..last].iter().all(|b| *b == 5));
    assert_eq!(&out[last..], &src[last..]);
    for (at, wrong) in [
        (sinf + 3, 2),
        (dao + 21, 2),
        (dao + 22 + 14, 5),
        (cue + 23, 1),
    ] {
        let mut bad = src.clone();
        bad[at] = wrong;
        assert!(Loader::from_bytes(bad, "disc.nrg").edit().is_err());
    }
}
#[test]
fn nrg_track_with_raw_sectors_is_unsupported_rather_than_missing() {
    let mut src = Vec::new();
    flate2::read::GzDecoder::new(&include_bytes!("../testdata/nrg/dao-xa.nrg.gz")[..])
        .read_to_end(&mut src)
        .unwrap();
    let mut listed = Vec::new();
    Loader::from_bytes(src.clone(), "disc.nrg")
        .visit(unretro::EntryType::All, |entry| {
            listed.push(entry.relative_path().to_owned());
            Ok(unretro::VisitAction::Handled)
        })
        .unwrap();
    let mut tx = Loader::from_bytes(src.clone(), "disc.nrg").edit().unwrap();
    let kind = |error: Error| match error {
        Error::Edit(e) => e.kind,
        error => panic!("{error}"),
    };
    assert!(listed.iter().any(|name| name == "track01.img"));
    for name in &listed {
        if let Err(error) = tx.read(name) {
            assert_eq!(kind(error), EditErrorKind::UnsupportedMember, "{name}");
        }
    }
    let unsupported = EditErrorKind::UnsupportedMember;
    assert_eq!(kind(tx.read("track01.img").unwrap_err()), unsupported);
    assert_eq!(
        kind(tx.replace("track01.img", []).unwrap_err()),
        unsupported
    );
    assert_eq!(
        kind(tx.container("track01.img").err().unwrap()),
        unsupported
    );
    assert_eq!(
        kind(tx.read("track99.img").unwrap_err()),
        EditErrorKind::NotFound
    );
    assert_eq!(tx.commit_bytes().unwrap(), src);
}
#[test]
fn nrg_keeps_pregap_and_chunk_metadata_intact() {
    let mut in_bytes = vec![1; 2048 + 2352];
    let start = in_bytes.len();
    in_bytes.extend(b"ETNF");
    in_bytes.extend(40u32.to_be_bytes());
    for row in [[0u32, 2048, 0, 0, 0], [2048, 2352, 7, 1, 0]] {
        for n in row {
            in_bytes.extend(n.to_be_bytes());
        }
    }
    in_bytes.extend(b"END!\0\0\0\0NERO");
    in_bytes.extend((start as u32).to_be_bytes());
    let mut tx = Loader::from_bytes(in_bytes.clone(), "disc.nrg")
        .edit()
        .unwrap();
    tx.replace("track02.wav", wave(&[2; 2352])).unwrap();
    let out = tx.commit_bytes().unwrap();
    assert_eq!(&out[..2048], &in_bytes[..2048]);
    assert_eq!(&out[2048..start], &vec![2; 2352]);
    assert_eq!(&out[start..], &in_bytes[start..]);
}

#[cfg(target_os = "linux")]
#[test]
fn publishes_loose_sheet_and_bin_as_one_directory() {
    use std::fs;
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("cd");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("disc.cue"), SHEET).unwrap();
    fs::write(dir.join("tracks.bin"), vec![1; 2048 + 2 * 2352]).unwrap();
    let mut tx = Loader::from_path(&dir).edit().unwrap();
    tx.container("disc.cue")
        .unwrap()
        .replace("track02.wav", wave(&[4; 2352]))
        .unwrap();
    tx.add("note", b"new release").unwrap();
    tx.commit().unwrap();
    assert_eq!(fs::read(dir.join("disc.cue")).unwrap(), SHEET);
    assert_eq!(
        fs::read(dir.join("tracks.bin")).unwrap(),
        [vec![1; 2048 + 2352], vec![4; 2352]].concat()
    );
    assert_eq!(fs::read(dir.join("note")).unwrap(), b"new release");
}
