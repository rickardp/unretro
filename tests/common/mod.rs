//! Where integration tests find real data: the `unretro-samples` repository,
//! whose `data` directory `UNRETRO_SAMPLES` names. No test reads anything
//! else that is not in this repository.
#![allow(dead_code)]

use std::path::PathBuf;

pub fn samples_dir() -> Option<PathBuf> {
    std::env::var_os("UNRETRO_SAMPLES")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// `corpus/<family>` of the samples: archives or images with a manifest of
/// what other tools found in them. `None`, with a notice, when the samples
/// or the family are absent.
pub fn corpus(family: &str) -> Option<PathBuf> {
    use std::io::Write;
    let dir = samples_dir().map(|samples| samples.join("corpus").join(family));
    let found = dir.filter(|dir| dir.is_dir());
    if found.is_none() {
        // Written to the stream itself: the harness captures `eprintln!` of a
        // passing test, and a skipped check must not look like a run one.
        let _ = writeln!(
            std::io::stderr(),
            "no corpus/{family} under UNRETRO_SAMPLES, skipping the checks against real {family} data"
        );
    }
    found
}

/// The samples of a CD audio track listed as a WAVE file; any other entry as
/// it is.
pub fn track_payload<'a>(path: &str, data: &'a [u8]) -> &'a [u8] {
    let name = path.rsplit(['/', '\\']).next().unwrap();
    if !name.starts_with("track") || !name.ends_with(".wav") {
        return data;
    }
    let number = |at: usize| u32::from_le_bytes(data[at..at + 4].try_into().unwrap()) as usize;
    assert_eq!(&data[..4], b"RIFF", "{path}");
    assert_eq!(number(4), data.len() - 8, "{path}");
    // PCM, stereo, 44.1 kHz, 16 bits.
    let format = b"WAVEfmt \x10\0\0\0\x01\0\x02\0\x44\xac\0\0\x10\xb1\x02\0\x04\0\x10\0data";
    assert_eq!(&data[8..40], format, "{path}");
    &data[44..44 + number(40)]
}

/// `path` with the title left out of a CD audio track's name; the manifests
/// give numbers only.
pub fn untitled(path: &str) -> String {
    let (directory, name) = path.rsplit_once('/').unwrap_or(("", path));
    match name.split_once(" - ") {
        Some((track, _)) if track.len() == 7 && track.starts_with("track") => {
            format!("{directory}/{track}.wav")
        }
        _ => path.to_string(),
    }
}
