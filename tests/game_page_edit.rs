//! Fixed-layout game page and speech transactions.
#![cfg(all(feature = "edit", feature = "game"))]
use unretro::Loader;

fn vswap() -> Vec<u8> {
    // 100 slots: 30 wall pages, 50 sprite pages, and 20 sound pages.
    let mut bytes = vec![0u8; 606];
    bytes[..6].copy_from_slice(&[100, 0, 30, 0, 80, 0]);
    for i in 0..100 {
        if i == 60 {
            continue;
        }
        let length = if i < 30 { 4096u16 } else { 16u16 };
        let start = bytes.len() as u32;
        bytes[6 + 4 * i..10 + 4 * i].copy_from_slice(&start.to_le_bytes());
        bytes[406 + 2 * i..408 + 2 * i].copy_from_slice(&length.to_le_bytes());
        bytes.resize(bytes.len() + length as usize, i as u8);
    }
    bytes
}

#[test]
fn vswap_preserves_engine_page_numbers_and_sound_directory() {
    let bytes = vswap();
    let mut tx = Loader::from_bytes(bytes.clone(), "VSWAP.WL6")
        .edit()
        .unwrap();
    assert!(tx.replace("wall_0001", []).is_err());
    assert!(tx.replace("sound_0019", [0u8; 16]).is_err());
    assert!(tx.add("wall_0030", []).is_err());
    tx.replace("wall_0001", vec![3; 4096]).unwrap();
    tx.replace("sprite_0000", vec![77; 16]).unwrap();
    let mut expected = bytes.clone();
    for (i, value, len) in [(1, 3, 4096), (30, 77, 16)] {
        let offset = u32::from_le_bytes(bytes[6 + i * 4..10 + i * 4].try_into().unwrap()) as usize;
        expected[offset..offset + len].fill(value);
    }
    let actual = tx.commit_bytes().unwrap();
    assert_eq!(actual, expected);
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("VSWAP.WL6"), &actual).unwrap();
    match std::process::Command::new("wolf3dextract")
        .args(["-ext", "WL6", "-tex", "1"])
        .current_dir(dir.path())
        .output()
    {
        Ok(result) => {
            assert!(result.status.success());
            assert_eq!(result.stdout, [&[64, 0, 64, 0][..], &[3; 4096]].concat());
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => panic!("{e}"),
    }
    let mut alias = bytes.clone();
    alias[10..14].copy_from_slice(&bytes[6..10]);
    assert!(Loader::from_bytes(alias, "VSWAP.WL6").edit().is_err());
}

fn voc(samples: &[u8]) -> Vec<u8> {
    let mut data = b"Creative Voice File\x1a".to_vec();
    data.extend([26, 0, 10, 1, 41, 17]);
    data.push(1);
    data.extend(&((samples.len() + 2) as u32).to_le_bytes()[..3]);
    data.extend([131, 0]);
    data.extend(samples);
    data.push(0);
    data
}

#[test]
fn speech_keeps_lipsync_and_all_clip_offsets() {
    let first = voc(b"abcde");
    let second = voc(b"hello");
    let vctl = b"VCTL\0\0\0\x0a\x0f\xff";
    let bytes = [b"SOU \0\0\0\0", vctl.as_slice(), &first, vctl, &second].concat();
    let mut tx = Loader::from_bytes(bytes.clone(), "MONSTER.SOU")
        .edit()
        .unwrap();
    assert_eq!(tx.read("speech_0000.voc").unwrap(), first);
    assert!(tx.container("speech_0000.voc").is_err());
    assert!(tx.add("speech_0002.voc", &first[..]).is_err());
    assert!(tx.replace("speech_0000.voc", voc(b"wrong-size")).is_err());
    let mut invalid = first.clone();
    invalid[26] = 0;
    assert!(tx.replace("speech_0000.voc", invalid).is_err());
    tx.replace("speech_0000.voc", &second[..]).unwrap();
    assert_eq!(tx.read("speech_0000.voc").unwrap(), second);
    tx.replace("speech_0001.voc", &first[..]).unwrap();
    let expected = [b"SOU \0\0\0\0", vctl.as_slice(), &second, vctl, &first].concat();
    assert_eq!(tx.commit_bytes().unwrap(), expected);
    let corrupt = [bytes.as_slice(), b"VCTL"].concat();
    assert!(Loader::from_bytes(corrupt, "MONSTER.SOU").edit().is_err());
}

#[test]
fn corpus_voc_remains_decodable_after_edit() {
    let Some(root) = std::env::var_os("UNRETRO_SAMPLES") else {
        return;
    };
    let path = std::path::PathBuf::from(root).join("game/MONSTER.SOU");
    if !path.exists() {
        return;
    }
    let original = std::fs::read(path).unwrap();
    let start = 8 + u32::from_be_bytes(original[12..16].try_into().unwrap()) as usize;
    let mut end =
        start + u16::from_le_bytes(original[start + 20..start + 22].try_into().unwrap()) as usize;
    let mut first_sample = None;
    while original[end] != 0 {
        let len = u32::from_le_bytes([original[end + 1], original[end + 2], original[end + 3], 0])
            as usize;
        if original[end] == 1 && len > 2 {
            first_sample.get_or_insert(end + 6);
        }
        end += 4 + len;
    }
    end += 1;
    let mut wanted = original.clone();
    wanted[first_sample.unwrap()] ^= 1;
    let mut tx = Loader::from_bytes(original, "MONSTER.SOU").edit().unwrap();
    tx.replace("speech_0000.voc", &wanted[start..end]).unwrap();
    let actual = tx.commit_bytes().unwrap();
    assert_eq!(actual, wanted);
    use std::{io::Write, process::Command};
    let mut clip = tempfile::NamedTempFile::new().unwrap();
    clip.write_all(&actual[start..end]).unwrap();
    match Command::new("ffmpeg")
        .args(["-v", "error", "-f", "voc", "-i"])
        .arg(clip.path())
        .args(["-f", "null", "-"])
        .output()
    {
        Ok(result) => assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        ),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => panic!("{e}"),
    }
}
