//! Audio CDs and mixed-mode discs: WAVE tracks, CD-TEXT and hybrid data tracks.
#![cfg(all(feature = "dos", feature = "macintosh"))]

mod common;

use std::io::Read;

use unretro::{AudioTags, ContainerFormat, EntryType, Loader, VisitAction};

struct Seen {
    path: String,
    format: Option<ContainerFormat>,
    audio: Option<AudioTags>,
    data: Vec<u8>,
}

fn walk(loader: Loader) -> Vec<Seen> {
    let mut seen = Vec::new();
    let report = loader
        .visit_with_report(EntryType::All, |entry| {
            seen.push(Seen {
                path: entry.path.replace('\\', "/"),
                format: entry.container_format,
                audio: entry.metadata.and_then(|m| m.audio.as_deref()).cloned(),
                data: entry.data.to_vec(),
            });
            Ok(VisitAction::Continue)
        })
        .unwrap();
    assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
    seen
}

fn find<'a>(seen: &'a [Seen], suffix: &str) -> &'a Seen {
    seen.iter()
        .find(|entry| entry.path.ends_with(suffix))
        .unwrap_or_else(|| {
            let paths: Vec<_> = seen.iter().map(|entry| &entry.path).collect();
            panic!("no {suffix} in {paths:?}")
        })
}

fn text(value: &Option<String>) -> &str {
    value.as_deref().unwrap_or("-")
}

fn gunzip(path: &str) -> Vec<u8> {
    let path = format!("{}/testdata/{path}", env!("CARGO_MANIFEST_DIR"));
    let mut data = Vec::new();
    flate2::read::GzDecoder::new(std::fs::File::open(path).unwrap())
        .read_to_end(&mut data)
        .unwrap();
    data
}

// CD-TEXT packs: payloads of (type, track, position, text) in sequence.
fn packs(parts: &[(u8, u8, u8, &[u8])]) -> Vec<u8> {
    let mut packs = Vec::new();
    for (sequence, (kind, track, position, payload)) in (0u8..).zip(parts) {
        let mut pack = vec![*kind, *track, sequence, *position];
        pack.extend_from_slice(payload);
        pack.resize(16, 0);
        let mut crc = 0u16;
        for bit in pack
            .iter()
            .flat_map(|b| (0..8).rev().map(move |n| (b >> n) & 1))
        {
            let high = (crc >> 15) as u8 ^ bit;
            crc = (crc << 1) ^ if high == 1 { 0x1021 } else { 0 };
        }
        pack.extend((!crc).to_be_bytes());
        packs.extend(pack);
    }
    packs
}

// Raw Mode 1 sectors of `volume`, then two audio tracks of three sectors.
fn mixed_mode(volume: &[u8]) -> (Vec<u8>, usize) {
    let mut disc = Vec::new();
    for body in volume.chunks(2048) {
        disc.push(0);
        disc.extend([0xFF; 10]);
        disc.extend([0, 0, 2, 0, 1]);
        disc.extend(body);
        disc.resize(disc.len().div_ceil(2352) * 2352, 0);
    }
    let sectors = disc.len() / 2352;
    disc.extend([0x11; 3 * 2352]);
    disc.extend([0x22; 3 * 2352]);
    (disc, sectors)
}

fn time(frame: usize) -> String {
    format!(
        "{:02}:{:02}:{:02}",
        frame / 4500,
        frame / 75 % 60,
        frame % 75
    )
}

#[test]
fn mixed_mode_cue_opens_both_sides_of_a_hybrid_and_titles_the_audio() {
    let volume = gunzip("toast/hybrid-concat.toast.gz");
    let (disc, sectors) = mixed_mode(&volume);
    let sheet = format!(
        "REM GENRE Rock\nREM DATE 1996\nCATALOG 0123456789012\nCDTEXTFILE \"disc.cdt\"\n\
         PERFORMER \"The Band\"\nTITLE \"Hybrid\"\nFILE \"disc.bin\" BINARY\n\
         TRACK 01 MODE1/2352\nTITLE \"Data\"\nINDEX 01 00:00:00\n\
         TRACK 02 AUDIO\nTITLE \"First: \"\"A\"\"\"\nISRC USABC9600001\nINDEX 01 {}\n\
         TRACK 03 AUDIO\nPERFORMER \"Guest\"\nINDEX 01 {}\n",
        time(sectors),
        time(sectors + 3)
    );
    let cdt = packs(&[(0x80, 0, 0, b"Wrng\0\0Bad\0Th"), (0x80, 3, 2, b"ird\0")]);
    let dir = std::env::temp_dir().join(format!("unretro-cd-audio-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("disc.cue"), &sheet).unwrap();
    std::fs::write(dir.join("disc.bin"), &disc).unwrap();
    std::fs::write(dir.join("disc.cdt"), &cdt).unwrap();
    let seen = walk(Loader::from_path(dir.join("disc.cue")));
    std::fs::remove_dir_all(&dir).unwrap();

    // The hybrid lists the same below the data track as on its own.
    let alone = walk(Loader::from_bytes(volume.clone(), "x"));
    assert!(
        alone
            .iter()
            .any(|entry| entry.path.contains("iso9660.img/"))
    );
    let track = find(&seen, "disc.cue/track01.img");
    assert!(track.format.is_some() && track.audio.is_none());
    assert_eq!(track.data, volume);
    for entry in &alone {
        let inside = entry.path.strip_prefix("x").unwrap();
        let nested = find(&seen, &format!("disc.cue/track01.img{inside}"));
        assert_eq!(nested.data, entry.data, "{inside}");
    }

    let first = find(&seen, "/track02 - First_ __A__.wav");
    assert_eq!(first.format, None);
    assert_eq!(
        common::track_payload(&first.path, &first.data),
        [0x11; 7056]
    );
    let tags = first.audio.as_ref().unwrap();
    assert_eq!(tags.track_number, Some(2));
    assert_eq!(text(&tags.title), "First: \"\"A\"\"");
    assert_eq!(text(&tags.performer), "-");
    assert_eq!(text(&tags.album), "Hybrid");
    assert_eq!(text(&tags.album_performer), "The Band");
    assert_eq!(text(&tags.catalog), "0123456789012");
    assert_eq!(text(&tags.isrc), "USABC9600001");
    assert_eq!(text(&tags.genre), "Rock");
    assert_eq!(text(&tags.date), "1996");
    // Only the file has a title for this one.
    let second = find(&seen, "/track03 - Third.wav");
    assert_eq!(
        common::track_payload(&second.path, &second.data),
        [0x22; 7056]
    );
    assert_eq!(text(&second.audio.as_ref().unwrap().performer), "Guest");
    for expected in [&b"INAM\x06\0\0\0Third\0"[..], b"IART\x06\0\0\0Guest\0"] {
        assert!(second.data.windows(expected.len()).any(|w| w == expected));
    }
}

#[test]
fn nrg_titles_come_from_its_cd_text_chunk() {
    let mut image = gunzip("nrg/audio.nrg.gz");
    let chain = u64::from_be_bytes(image[image.len() - 8..].try_into().unwrap()) as usize;
    let content = packs(&[
        (0x80, 0, 0, b"LP\0Uno\0Dos\0"),
        (0x81, 0, 0, b"Duo\0\t\0\t\0"),
    ]);
    let mut chunk = b"CDTX".to_vec();
    chunk.extend((content.len() as u32).to_be_bytes());
    chunk.extend(content);
    image.splice(chain..chain, chunk);

    let seen = walk(Loader::from_bytes(image, "audio.nrg"));
    let names: Vec<_> = seen.iter().map(|entry| entry.path.as_str()).collect();
    assert_eq!(
        names,
        ["audio.nrg/track01 - Uno.wav", "audio.nrg/track02 - Dos.wav"]
    );
    let tags = seen[1].audio.as_ref().unwrap();
    assert_eq!((text(&tags.album), text(&tags.performer)), ("LP", "Duo"));
}
