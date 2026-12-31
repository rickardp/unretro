//! Titles, performers and codes of the tracks of a CD, from CD-TEXT packs or
//! the commands of a cue sheet. See `docs/cdtext/cdtext.md`.

use crate::compat::{Arc, String, Vec, format};
use crate::metadata::AudioTags;
use crate::{Metadata, sanitize_path_component};

const PACK: usize = 18;
// Eight blocks of 256 packs, a header and a closing zero byte.
pub(super) const MAX_PACK_FILE: usize = 8 * 256 * PACK + 5;
const MAX_TRACK: usize = 99;
// Album values are repeated for every track.
const MAX_CHARS: usize = 512;
const MAX_NAME_BYTES: usize = 120;

const GENRES: [&str; 26] = [
    "Adult Contemporary",
    "Alternative Rock",
    "Childrens Music",
    "Classical",
    "Contemporary Christian",
    "Country",
    "Dance",
    "Easy Listening",
    "Erotic",
    "Folk",
    "Gospel",
    "Hip Hop",
    "Jazz",
    "Latin",
    "Musical",
    "New Age",
    "Opera",
    "Operetta",
    "Pop Music",
    "Rap",
    "Reggae",
    "Rock Music",
    "Rhythm & Blues",
    "Sound Effects",
    "Spoken Word",
    "World Music",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Field {
    Title,
    Performer,
    Songwriter,
    Composer,
    Arranger,
    Message,
    // Catalogue number of the disc, ISRC of a track.
    Code,
    Genre,
    Date,
}

const FIELDS: usize = 9;

/// The texts of a disc. Track 0 stands for the disc itself.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct DiscText {
    tracks: Vec<[Option<String>; FIELDS]>,
}

impl DiscText {
    fn get(&self, track: usize, field: Field) -> Option<&String> {
        self.tracks.get(track)?[field as usize].as_ref()
    }

    /// Records a value unless there is one already or it is empty or, for a
    /// code, malformed.
    pub(super) fn set(&mut self, track: usize, field: Field, value: &str) {
        let value: String = value
            .chars()
            .filter(|c| !c.is_control())
            .take(MAX_CHARS)
            .collect();
        let value = value.trim();
        let valid = match field {
            Field::Code if track == 0 => {
                value.len() == 13
                    && value.bytes().all(|b| b.is_ascii_digit())
                    && value.bytes().any(|b| b != b'0')
            }
            Field::Code => value.len() == 12 && value.bytes().all(|b| b.is_ascii_alphanumeric()),
            _ => !value.is_empty(),
        };
        if track > MAX_TRACK || !valid {
            return;
        }
        if self.tracks.len() <= track {
            self.tracks.resize_with(track + 1, Default::default);
        }
        self.tracks[track][field as usize].get_or_insert_with(|| value.into());
    }

    /// Takes over the values of `other` that are not set yet.
    pub(super) fn fill_from(&mut self, other: &Self) {
        const ALL: [Field; FIELDS] = [
            Field::Title,
            Field::Performer,
            Field::Songwriter,
            Field::Composer,
            Field::Arranger,
            Field::Message,
            Field::Code,
            Field::Genre,
            Field::Date,
        ];
        for track in 0..other.tracks.len() {
            for field in ALL {
                if let Some(value) = other.get(track, field) {
                    self.set(track, field, value);
                }
            }
        }
    }

    /// The texts of an audio track; `None` when the disc has none for it.
    pub(super) fn tags(&self, number: u8) -> Option<AudioTags> {
        let track = usize::from(number);
        let own = |field| self.get(track, field).cloned();
        let disc = |field| self.get(0, field).cloned();
        let tags = AudioTags {
            track_number: None,
            title: own(Field::Title),
            performer: own(Field::Performer),
            songwriter: own(Field::Songwriter).or_else(|| disc(Field::Songwriter)),
            composer: own(Field::Composer).or_else(|| disc(Field::Composer)),
            arranger: own(Field::Arranger).or_else(|| disc(Field::Arranger)),
            message: own(Field::Message),
            isrc: own(Field::Code),
            album: disc(Field::Title),
            album_performer: disc(Field::Performer),
            catalog: disc(Field::Code),
            genre: own(Field::Genre).or_else(|| disc(Field::Genre)),
            date: own(Field::Date).or_else(|| disc(Field::Date)),
        };
        (tags != AudioTags::default()).then_some(AudioTags {
            track_number: Some(number),
            ..tags
        })
    }
}

/// Entry name of an audio track: its number and, when known, its title.
pub(super) fn audio_name(number: u8, tags: Option<&AudioTags>) -> String {
    let Some(title) = tags.and_then(|tags| tags.title.as_deref()) else {
        return format!("track{number:02}.wav");
    };
    let mut end = title.len().min(MAX_NAME_BYTES);
    while !title.is_char_boundary(end) {
        end -= 1;
    }
    // Titles are full of characters that Windows does not allow in names.
    let title = sanitize_path_component(title[..end].trim_end())
        .replace(['"', '*', '?', '<', '>', '|'], "_");
    format!("track{number:02} - {title}.wav")
}

pub(super) fn metadata(tags: Option<&AudioTags>) -> Option<Metadata> {
    let mut metadata = Metadata::new();
    metadata.audio = Some(Arc::new(tags?.clone()));
    Some(metadata)
}

fn checksum(bytes: &[u8]) -> u16 {
    !bytes.iter().fold(0u16, |crc, &byte| {
        (0..8).fold(crc ^ (u16::from(byte) << 8), |crc, _| {
            (crc << 1) ^ if crc & 0x8000 == 0 { 0 } else { 0x1021 }
        })
    })
}

/// The packs of a `CDTEXTFILE`: as they are, or behind the four-byte header a
/// drive returns them with; either may be followed by a zero byte.
pub(super) fn packs_of_file(data: &[u8]) -> Option<&[u8]> {
    let (start, tail) = match data.len() % PACK {
        0 => (0, 0),
        1 => (0, 1),
        4 => (4, 0),
        5 => (4, 1),
        _ => return None,
    };
    if data.len() > MAX_PACK_FILE || data[data.len() - tail..].iter().any(|&b| b != 0) {
        return None;
    }
    let packs = data.get(start..data.len() - tail)?;
    // Without this, any file of a fitting size would do.
    matches!(packs.first(), Some(0x80..=0x8F)).then_some(packs)
}

/// The texts of the first language block that uses a single-byte character
/// set. Packs with a wrong checksum are left out.
pub(super) fn parse(packs: &[u8]) -> DiscText {
    let packs: Vec<&[u8]> = packs
        .chunks_exact(PACK)
        .take(8 * 256)
        .filter(|pack| checksum(&pack[..16]).to_be_bytes() == pack[16..])
        .collect();
    for block in 0..8 {
        let block: Vec<&[u8]> = packs
            .iter()
            .copied()
            .filter(|pack| (pack[3] >> 4) & 7 == block)
            .collect();
        // First byte of the size information: 0 is ISO 8859-1, 1 ASCII.
        let charset = block
            .iter()
            .find(|pack| pack[0] == 0x8F && pack[1] == 0)
            .map_or(0, |pack| pack[4]);
        let double_byte = block
            .iter()
            .any(|pack| (0x80..=0x85).contains(&pack[0]) && pack[3] & 0x80 != 0);
        if charset > 1 || double_byte {
            continue;
        }
        let text = parse_block(&block);
        if text != DiscText::default() {
            return text;
        }
    }
    DiscText::default()
}

fn parse_block(packs: &[&[u8]]) -> DiscText {
    let mut disc = DiscText::default();
    for (kind, field) in [
        (0x80, Field::Title),
        (0x81, Field::Performer),
        (0x82, Field::Songwriter),
        (0x83, Field::Composer),
        (0x84, Field::Arranger),
        (0x85, Field::Message),
        (0x8E, Field::Code),
    ] {
        strings(packs, kind, field, &mut disc);
    }
    genre(packs, &mut disc);
    disc
}

fn latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|&byte| char::from(byte)).collect()
}

// Zero-terminated strings running through the packs of one type, one for the
// disc and one for every track.
fn strings(packs: &[&[u8]], kind: u8, field: Field, disc: &mut DiscText) {
    let mut text: Vec<u8> = Vec::new();
    let mut track = 0usize;
    // Sequence number the next pack has when none is missing.
    let mut expected = None;
    // In a string whose start is lost.
    let mut partial = false;
    // What a lone TAB stands for: the string before it, if it is known.
    let mut previous: Option<(usize, String)> = None;
    for pack in packs.iter().filter(|pack| pack[0] == kind) {
        let first = usize::from(pack[1]);
        if expected != Some(pack[2]) || first != track {
            text.clear();
            track = first;
            partial = pack[3] & 0x0F != 0;
        }
        expected = Some(pack[2].wrapping_add(1));
        for &byte in &pack[4..16] {
            if byte != 0 {
                text.push(byte);
                continue;
            }
            if !partial && track <= MAX_TRACK {
                let value = if text == b"\t" {
                    previous
                        .take()
                        .filter(|(before, _)| before + 1 == track)
                        .map(|(_, value)| value)
                        .unwrap_or_default()
                } else {
                    latin1(&text)
                };
                disc.set(track, field, &value);
                previous = Some((track, value));
            }
            partial = false;
            text.clear();
            track += 1;
        }
    }
}

// A number and, optionally, a text that says more.
fn genre(packs: &[&[u8]], disc: &mut DiscText) {
    let mut packs = packs.iter().filter(|pack| pack[0] == 0x87 && pack[1] == 0);
    let Some(first) = packs.next() else {
        return;
    };
    let code = &first[4..6];
    let mut text = first[6..16].to_vec();
    for pack in packs {
        if text.contains(&0) {
            break;
        }
        // The number may be repeated.
        text.extend_from_slice(pack[4..16].strip_prefix(code).unwrap_or(&pack[4..16]));
    }
    let end = text.iter().position(|&b| b == 0).unwrap_or(text.len());
    disc.set(0, Field::Genre, &latin1(&text[..end]));
    let known = usize::from(u16::from_be_bytes([code[0], code[1]]))
        .checked_sub(2)
        .and_then(|index| GENRES.get(index));
    if let Some(name) = known {
        disc.set(0, Field::Genre, name);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pack(kind: u8, track: u8, sequence: u8, position: u8, payload: &[u8]) -> Vec<u8> {
        let mut pack = vec![kind, track, sequence, position];
        pack.extend_from_slice(payload);
        pack.resize(16, 0);
        let sum = checksum(&pack);
        pack.extend(sum.to_be_bytes());
        pack
    }

    fn title(disc: &DiscText, track: usize) -> Option<&str> {
        disc.get(track, Field::Title).map(String::as_str)
    }

    // Published packs: libburn's description of CD-TEXT, from a Sony sample.
    #[test]
    fn checksum_matches_published_packs() {
        for pack in [
            [
                0x88, 0, 0x23, 0, 1, 0x0e, 0, 0x3f, 2, 0x12, 0, 0, 0, 0, 0, 0, 0x12, 0,
            ],
            [
                0x88, 1, 0x24, 0, 0, 2, 0, 4, 0x0b, 0x19, 8, 2, 0x32, 0x0b, 0x2f, 0x3e, 0x67, 0x2d,
            ],
            [
                0x8f, 0, 0x2a, 0, 1, 1, 3, 0, 6, 5, 4, 5, 7, 6, 1, 2, 0x48, 0x65,
            ],
        ] {
            assert_eq!(checksum(&pack[..16]).to_be_bytes(), pack[16..]);
        }
    }

    fn cats() -> Vec<Vec<u8>> {
        vec![
            pack(0x80, 0, 0, 0, b"Joyful Night"),
            pack(0x80, 0, 1, 12, b"s\0Song of Jo"),
            pack(0x80, 1, 2, 10, b"y\0Humpty Dum"),
            pack(0x80, 2, 3, 10, b"py\0Mee Owwww"),
            pack(0x80, 3, 4, 9, b"w"),
        ]
    }

    #[test]
    fn strings_run_across_packs() {
        assert_eq!(cats()[0][16..], [0xf0, 0xf7]);
        let disc = parse(&cats().concat());
        assert_eq!(title(&disc, 0), Some("Joyful Nights"));
        assert_eq!(title(&disc, 1), Some("Song of Joy"));
        assert_eq!(title(&disc, 2), Some("Humpty Dumpy"));
        assert_eq!(title(&disc, 3), Some("Mee Owwwww"));
        assert_eq!(title(&disc, 4), None);
    }

    #[test]
    fn a_damaged_pack_loses_only_the_strings_it_holds() {
        let mut packs = cats();
        packs[2][6] ^= 1;
        let disc = parse(&packs.concat());
        assert_eq!(title(&disc, 0), Some("Joyful Nights"));
        assert_eq!(title(&disc, 1), None);
        assert_eq!(title(&disc, 2), None);
        assert_eq!(title(&disc, 3), Some("Mee Owwwww"));
    }

    #[test]
    fn a_tab_repeats_the_string_before() {
        let disc = parse(&pack(0x81, 0, 0, 0, b"Bob\0\t\0\t\0X\0\t\0"));
        let performers: Vec<_> = (0..6).map(|n| disc.get(n, Field::Performer)).collect();
        assert_eq!(performers[..3], [Some(&"Bob".into()); 3]);
        assert_eq!(performers[3..5], [Some(&"X".into()); 2]);
        assert_eq!(performers[5], None);
    }

    #[test]
    fn a_double_byte_block_gives_way_to_the_next() {
        let packs = [
            pack(0x80, 0, 0, 0x80, &[0x83, 0x65, 0, 0]),
            pack(0x8F, 0, 1, 0, &[0x80, 1, 1]),
            pack(0x80, 0, 0, 0x10, b"Caf\xe9\0Un\0"),
            pack(0x87, 0, 1, 0x10, &[0, 0x0e]),
            pack(0x8E, 0, 2, 0x10, b"123456789012"),
            pack(0x8E, 0, 3, 0x1C, b"3\0USABC12345"),
            pack(0x8E, 1, 4, 0x1A, b"67"),
            pack(0x8F, 0, 5, 0x10, &[0, 1, 1]),
        ]
        .concat();
        let disc = parse(&packs);
        let tags = disc.tags(1).unwrap();
        assert_eq!(tags.album.as_deref(), Some("Café"));
        assert_eq!(tags.title.as_deref(), Some("Un"));
        assert_eq!(tags.genre.as_deref(), Some("Jazz"));
        assert_eq!(tags.catalog.as_deref(), Some("1234567890123"));
        assert_eq!(tags.isrc.as_deref(), Some("USABC1234567"));
        assert_eq!(parse(&packs[..36]), DiscText::default());
    }

    #[test]
    fn pack_files_may_have_a_header_and_a_closing_zero() {
        let packs = cats().concat();
        let header = [&[0, 92, 0, 0][..], &packs].concat();
        for data in [&packs, &header] {
            assert_eq!(packs_of_file(data), Some(&packs[..]));
            assert_eq!(packs_of_file(&[data, &[0][..]].concat()), Some(&packs[..]));
            assert_eq!(packs_of_file(&[data, &[1][..]].concat()), None);
        }
        for bad in [&[][..], &[0], &[0; 4], &[0; 18], &packs[..20]] {
            assert_eq!(packs_of_file(bad), None);
        }
    }

    #[test]
    fn names_are_safe_and_bounded() {
        let named = |title: &str| {
            let mut disc = DiscText::default();
            disc.set(7, Field::Title, title);
            audio_name(7, disc.tags(7).as_ref())
        };
        assert_eq!(named(""), "track07.wav");
        assert_eq!(named("AC/DC: ..\\\0x"), "track07 - AC_DC_ .._x.wav");
        assert_eq!(named("Why? \"<|*>"), "track07 - Why_ _____.wav");
        assert_eq!(named(".."), "track07 - __.wav");
        let long = named(&"é".repeat(400));
        assert!(long.len() <= 140 && long.ends_with("é.wav"), "{long}");
    }

    #[test]
    fn arbitrary_packs_do_not_panic() {
        let mut state = 1u32;
        for _ in 0..2000 {
            let mut packs = Vec::new();
            for _ in 0..12 {
                let mut bytes = [0u8; 16];
                for byte in &mut bytes {
                    state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                    *byte = (state >> 16) as u8 & if state & 0x4000 == 0 { 0x0F } else { 0xFF };
                }
                packs.extend(pack(
                    0x80 | bytes[0] & 0x0F,
                    bytes[1],
                    bytes[2],
                    bytes[3],
                    &bytes[4..],
                ));
            }
            for number in 0..=255 {
                audio_name(number, parse(&packs).tags(number).as_ref());
                if number == 3 {
                    break;
                }
            }
        }
    }
}
