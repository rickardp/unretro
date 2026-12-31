//! RIFF WAVE files around the samples of CD audio tracks: 44.1 kHz, 16-bit,
//! stereo. See `docs/cdtext/wav.md`.

use crate::compat::{String, Vec};
use crate::metadata::AudioTags;

pub(super) const HEADER: usize = 44;
// Leaves room for the header and the texts in the 32-bit RIFF size.
pub(super) const MAX_SAMPLES: u64 = u32::MAX as u64 - 0x1_0000;

// PCM, two channels, 44100 Hz, 176400 bytes/s, 4 bytes per frame, 16 bits.
const FORMAT: [u8; 16] = [1, 0, 2, 0, 0x44, 0xAC, 0, 0, 0x10, 0xB1, 2, 0, 4, 0, 16, 0];

fn size(len: usize) -> [u8; 4] {
    u32::try_from(len).unwrap_or(u32::MAX).to_le_bytes()
}

/// What precedes `samples` bytes of samples that `trailer` follows.
pub(crate) fn header(samples: usize, trailer: &[u8]) -> [u8; HEADER] {
    let mut header = [0; HEADER];
    header[..4].copy_from_slice(b"RIFF");
    header[4..8].copy_from_slice(&size(HEADER - 8 + samples + trailer.len()));
    header[8..16].copy_from_slice(b"WAVEfmt ");
    header[16..20].copy_from_slice(&size(FORMAT.len()));
    header[20..36].copy_from_slice(&FORMAT);
    header[36..40].copy_from_slice(b"data");
    header[40..].copy_from_slice(&size(samples));
    header
}

/// The `LIST` chunk with the texts of a track; empty when there are none.
pub(super) fn trailer(tags: Option<&AudioTags>) -> Vec<u8> {
    let Some(tags) = tags else {
        return Vec::new();
    };
    let mut items = b"INFO".to_vec();
    let mut item = |id: &[u8; 4], value: Option<&str>| {
        if let Some(value) = value {
            items.extend_from_slice(id);
            items.extend_from_slice(&size(value.len() + 1));
            items.extend_from_slice(value.as_bytes());
            // A terminator, and padding to an even size.
            items.resize(items.len() + 1 + (value.len() + 1) % 2, 0);
        }
    };
    let performer = tags.performer.as_ref().or(tags.album_performer.as_ref());
    item(b"INAM", tags.title.as_deref());
    item(b"IART", performer.map(String::as_str));
    item(b"IPRD", tags.album.as_deref());
    item(b"IGNR", tags.genre.as_deref());
    item(b"ICRD", tags.date.as_deref());
    item(b"ICMT", tags.message.as_deref());
    if items.len() == 4 {
        return Vec::new();
    }
    if let Some(number) = tags.track_number {
        items.extend_from_slice(b"ITRK\x03\0\0\0");
        items.extend_from_slice(&[b'0' + number / 10 % 10, b'0' + number % 10, 0, 0]);
    }
    let mut chunk = b"LIST".to_vec();
    chunk.extend_from_slice(&size(items.len()));
    chunk.append(&mut items);
    chunk
}

/// Where the samples of a WAVE file in the format of CD audio are.
#[cfg(feature = "edit")]
pub(crate) fn samples(file: &[u8]) -> Option<core::ops::Range<usize>> {
    let number = |at: usize| {
        let bytes = file.get(at..at + 4)?;
        usize::try_from(u32::from_le_bytes(bytes.try_into().ok()?)).ok()
    };
    if file.get(..4)? != b"RIFF" || file.get(8..12)? != b"WAVE" {
        return None;
    }
    let mut at = 12usize;
    let mut format = false;
    loop {
        let id = file.get(at..at + 4)?;
        let start = at + 8;
        let end = start.checked_add(number(at + 4)?)?;
        let body = file.get(start..end)?;
        match id {
            b"fmt " => {
                // WAVE_FORMAT_EXTENSIBLE names PCM in its sub-format.
                let extensible = body.len() >= 26
                    && body[..2] == [0xFE, 0xFF]
                    && body[2..16] == FORMAT[2..]
                    && body[24..26] == [1, 0];
                if !extensible && body.get(..16)? != FORMAT {
                    return None;
                }
                format = true;
            }
            b"data" => return format.then_some(start..end),
            _ => {}
        }
        at = end.checked_add(end % 2)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_and_texts_have_the_documented_layout() {
        let tags = AudioTags {
            track_number: Some(12),
            title: Some("Odd".into()),
            album_performer: Some("Even".into()),
            ..AudioTags::default()
        };
        let trailer = trailer(Some(&tags));
        assert_eq!(
            trailer,
            b"LIST\x2a\0\0\0INFOINAM\x04\0\0\0Odd\0IART\x05\0\0\0Even\0\0ITRK\x03\0\0\x0012\0\0"
        );
        let header = header(8, &trailer);
        assert_eq!(header[4..8], (36 + 8 + 50u32).to_le_bytes());
        assert_eq!(header[40..], 8u32.to_le_bytes());
        // Only codes: nothing a WAVE file has a place for.
        let codes = AudioTags {
            isrc: Some("USABC1234567".into()),
            ..AudioTags::default()
        };
        assert!(super::trailer(Some(&codes)).is_empty());
    }

    #[test]
    #[cfg(feature = "edit")]
    fn samples_are_found_behind_other_chunks_only_in_cd_format() {
        let mut file = header(4, &[]).to_vec();
        file.extend([1, 2, 3, 4]);
        assert_eq!(samples(&file), Some(44..48));
        let mut odd = file[..36].to_vec();
        odd.extend(b"junk\x01\0\0\0x\0");
        odd.extend(&file[36..]);
        assert_eq!(samples(&odd), Some(54..58));
        for (at, value) in [(0, b'X'), (20, 3), (22, 1), (25, 0), (34, 24), (40, 5)] {
            let mut bad = file.clone();
            bad[at] = value;
            assert_eq!(samples(&bad), None, "{at}");
        }
        for end in 0..file.len() {
            assert_eq!(samples(&file[..end]), None, "{end}");
        }
    }
}
