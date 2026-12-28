//! Cabinet headers and file tables.

use core::ops::Range;

use crate::compat::{String, Vec};

const SIGNATURE: [u8; 4] = *b"MSCF";
const HEADER_SIZE: usize = 36;
const VERSION: [u8; 2] = [3, 1];

const FLAG_PREVIOUS: u16 = 1;
const FLAG_NEXT: u16 = 2;
const FLAG_RESERVE: u16 = 4;

const FOLDER_SIZE: usize = 8;
const FILE_SIZE: usize = 16;
const MAX_STRING: usize = 255;

const FROM_PREVIOUS: u16 = 0xFFFD;
const TO_NEXT: u16 = 0xFFFE;
const PREVIOUS_AND_NEXT: u16 = 0xFFFF;

const ATTRIBUTE_UTF8: u16 = 0x80;

// How far from the start of a file other than a program the first cabinet
// may be.
const LEADING_JUNK: usize = 64;
// How far after a program, or after the cabinet before, one may be.
const ALIGNMENT_GAP: usize = 16;

pub(super) fn le16(data: &[u8], at: usize) -> Option<u16> {
    let bytes = data.get(at..)?.first_chunk::<2>()?;
    Some(u16::from_le_bytes(*bytes))
}

pub(super) fn le32(data: &[u8], at: usize) -> Option<u32> {
    let bytes = data.get(at..)?.first_chunk::<4>()?;
    Some(u32::from_le_bytes(*bytes))
}

pub(super) struct Folder {
    pub(super) start: usize,
    pub(super) blocks: u16,
    pub(super) kind: u16,
}

pub(super) struct File {
    pub(super) size: u32,
    pub(super) offset: u32,
    folder: u16,
    pub(super) date: u16,
    pub(super) time: u16,
    pub(super) attributes: u16,
    pub(super) name: Range<usize>,
}

impl File {
    // Whether its folder began in the previous cabinet.
    pub(super) fn is_continued(&self) -> bool {
        matches!(self.folder, FROM_PREVIOUS | PREVIOUS_AND_NEXT)
    }

    fn continues(&self) -> bool {
        matches!(self.folder, TO_NEXT | PREVIOUS_AND_NEXT)
    }
}

pub(super) struct Listing {
    // End of the cabinet, or of the data if that comes first.
    pub(super) end: usize,
    pub(super) set: u16,
    pub(super) index: u16,
    pub(super) data_reserve: usize,
    pub(super) previous: Option<String>,
    pub(super) next: Option<String>,
    declared_folders: usize,
    pub(super) folders: Vec<Folder>,
    // In ascending order.
    folder_starts: Vec<usize>,
    pub(super) files: Vec<File>,
    // Part of the tables is missing.
    pub(super) incomplete: bool,
}

// The fixed header, up to the optional part.
struct Header {
    size: usize,
    files_at: usize,
    folders: u16,
    files: u16,
    flags: u16,
}

fn read_header(data: &[u8]) -> Option<Header> {
    if !data.starts_with(&SIGNATURE) || data.get(24..26)? != VERSION {
        return None;
    }
    let header = Header {
        size: usize::try_from(le32(data, 8)?).ok()?,
        files_at: usize::try_from(le32(data, 16)?).ok()?,
        folders: le16(data, 26)?,
        files: le16(data, 28)?,
        flags: le16(data, 30)?,
    };
    // The last field of the fixed part.
    le16(data, 34)?;
    let sound = header.size >= HEADER_SIZE
        && (HEADER_SIZE..header.size).contains(&header.files_at)
        && header.folders > 0
        && header.files > 0;
    sound.then_some(header)
}

fn read_string(data: &[u8], pos: &mut usize) -> Option<Range<usize>> {
    let rest = data.get(*pos..)?;
    let len = rest.iter().take(MAX_STRING + 1).position(|&b| b == 0)?;
    let start = *pos;
    *pos = start + len + 1;
    Some(start..start + len)
}

struct Optional {
    folder_reserve: usize,
    data_reserve: usize,
    previous: Option<Range<usize>>,
    next: Option<Range<usize>>,
    folders_at: usize,
}

fn read_optional(data: &[u8], flags: u16) -> Option<Optional> {
    let mut pos = HEADER_SIZE;
    let mut optional = Optional {
        folder_reserve: 0,
        data_reserve: 0,
        previous: None,
        next: None,
        folders_at: 0,
    };
    if flags & FLAG_RESERVE != 0 {
        let header_reserve = usize::from(le16(data, pos)?);
        optional.folder_reserve = usize::from(*data.get(pos + 2)?);
        optional.data_reserve = usize::from(*data.get(pos + 3)?);
        pos += 4 + header_reserve;
    }
    // Each file name is followed by a disk label.
    if flags & FLAG_PREVIOUS != 0 {
        optional.previous = Some(read_string(data, &mut pos)?);
        read_string(data, &mut pos)?;
    }
    if flags & FLAG_NEXT != 0 {
        optional.next = Some(read_string(data, &mut pos)?);
        read_string(data, &mut pos)?;
    }
    optional.folders_at = pos;
    Some(optional)
}

fn read_file(data: &[u8], pos: &mut usize) -> Option<File> {
    let at = *pos;
    let mut name_at = at.checked_add(FILE_SIZE)?;
    let file = File {
        size: le32(data, at)?,
        offset: le32(data, at + 4)?,
        folder: le16(data, at + 8)?,
        date: le16(data, at + 10)?,
        time: le16(data, at + 12)?,
        attributes: le16(data, at + 14)?,
        name: read_string(data, &mut name_at)?,
    };
    *pos = name_at;
    Some(file)
}

impl Listing {
    // The cabinet at the start of `data`, which may be cut short.
    pub(super) fn read(data: &[u8]) -> Option<Self> {
        let header = read_header(data)?;
        let end = header.size.min(data.len());
        let data = &data[..end];
        let optional = read_optional(data, header.flags)?;
        let name =
            |range: Option<Range<usize>>| range.map(|range| decode_name(&data[range], false));

        let stride = FOLDER_SIZE + optional.folder_reserve;
        let folders: Vec<_> = (0..usize::from(header.folders))
            .map_while(|index| {
                let at = optional.folders_at + index * stride;
                Some(Folder {
                    start: usize::try_from(le32(data, at)?).ok()?,
                    blocks: le16(data, at + 4)?,
                    kind: le16(data, at + 6)?,
                })
            })
            .collect();
        let mut folder_starts: Vec<_> = folders.iter().map(|folder| folder.start).collect();
        folder_starts.sort_unstable();
        let mut pos = header.files_at;
        let files: Vec<_> = (0..header.files)
            .map_while(|_| read_file(data, &mut pos))
            .collect();

        Some(Self {
            end,
            set: le16(data, 32)?,
            index: le16(data, 34)?,
            data_reserve: optional.data_reserve,
            previous: name(optional.previous),
            next: name(optional.next),
            declared_folders: usize::from(header.folders),
            incomplete: folders.len() < usize::from(header.folders)
                || files.len() < usize::from(header.files),
            folders,
            folder_starts,
            files,
        })
    }

    // Where the data of the folder after the one at `start` begins, or the
    // cabinet ends.
    pub(super) fn next_folder_after(&self, start: usize) -> usize {
        let next = self.folder_starts.partition_point(|&other| other <= start);
        self.folder_starts
            .get(next)
            .map_or(self.end, |&other| other.min(self.end))
    }

    pub(super) fn folder_of(&self, file: &File) -> Option<usize> {
        let index = match file.folder {
            FROM_PREVIOUS => 0,
            TO_NEXT => self.declared_folders - 1,
            PREVIOUS_AND_NEXT if self.declared_folders == 1 => 0,
            index => usize::from(index),
        };
        (index < self.folders.len()).then_some(index)
    }

    // Whether folder 0 began in the previous cabinet.
    pub(super) fn starts_inside_folder(&self) -> bool {
        self.files
            .iter()
            .any(|file| file.is_continued() && self.folder_of(file).is_some())
    }

    // Whether the last folder continues in the next cabinet.
    pub(super) fn ends_inside_folder(&self) -> bool {
        self.files
            .iter()
            .any(|file| file.continues() && self.folder_of(file).is_some())
    }

    pub(super) fn path_of(&self, file: &File, data: &[u8]) -> String {
        decode_name(
            &data[file.name.clone()],
            file.attributes & ATTRIBUTE_UTF8 != 0,
        )
    }
}

// =============================================================================
// Names
// =============================================================================

// Windows-1252 for 0x80 to 0x9F, the only bytes that differ from Latin-1.
const CP1252_C1: [char; 32] = [
    '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž', '\u{8f}',
    '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}', 'ž', 'Ÿ',
];

fn decode_name(raw: &[u8], utf8: bool) -> String {
    if utf8 {
        return decode_utf8(raw);
    }
    raw.iter()
        .map(|&byte| match byte {
            0x80..=0x9F => CP1252_C1[usize::from(byte - 0x80)],
            _ => char::from(byte),
        })
        .collect()
}

// A surrogate in the three-byte form that UTF-8 proper does not have.
fn surrogate(raw: &[u8]) -> Option<u32> {
    match *raw.first_chunk::<3>()? {
        [0xED, second @ 0xA0..=0xBF, third @ 0x80..=0xBF] => {
            Some(0xD000 | (u32::from(second & 0x3F) << 6) | u32::from(third & 0x3F))
        }
        _ => None,
    }
}

// Writers that follow the SDK know no four-byte forms and store a surrogate
// pair as two three-byte ones.
fn decode_utf8(mut raw: &[u8]) -> String {
    let mut text = String::new();
    while !raw.is_empty() {
        let (valid, bad) = match core::str::from_utf8(raw) {
            Ok(all) => (all, 0),
            Err(error) => {
                let valid = core::str::from_utf8(&raw[..error.valid_up_to()]).unwrap_or_default();
                (valid, error.error_len().unwrap_or(raw.len() - valid.len()))
            }
        };
        text.push_str(valid);
        raw = &raw[valid.len()..];
        if bad == 0 {
            break;
        }
        let Some(first) = surrogate(raw) else {
            text.push(char::REPLACEMENT_CHARACTER);
            raw = &raw[bad..];
            continue;
        };
        let second = surrogate(&raw[3..]).filter(|_| first < 0xDC00);
        match second.filter(|&low| low >= 0xDC00) {
            Some(low) => {
                let code = 0x10000 + ((first - 0xD800) << 10) + (low - 0xDC00);
                text.push(char::from_u32(code).unwrap_or(char::REPLACEMENT_CHARACTER));
                raw = &raw[6..];
            }
            None => {
                text.push(char::REPLACEMENT_CHARACTER);
                raw = &raw[3..];
            }
        }
    }
    text
}

// =============================================================================
// Cabinets inside other files
// =============================================================================

fn find_signature(data: &[u8], mut at: usize) -> Option<usize> {
    // Moves on by what the byte at the end of the window rules out.
    loop {
        at += match data.get(at + 3)? {
            b'F' if data[at..].starts_with(&SIGNATURE) => return Some(at),
            b'M' => 3,
            b'S' => 2,
            b'C' => 1,
            _ => 4,
        };
    }
}

// Whether a cabinet lies whole at the start of `data`. The signature alone
// means little: programs that read cabinets contain it.
fn embedded_size(data: &[u8]) -> Option<usize> {
    let header = read_header(data)?;
    let data = data.get(..header.size)?;
    let reserved = [4, 12, 20].map(|at| le32(data, at));
    if reserved != [Some(0); 3] || header.flags > FLAG_PREVIOUS | FLAG_NEXT | FLAG_RESERVE {
        return None;
    }
    let optional = read_optional(data, header.flags)?;
    let folders = usize::from(header.folders);
    let table = folders * (FOLDER_SIZE + optional.folder_reserve);
    data.get(optional.folders_at..)?.get(..table)?;
    let file = read_file(data, &mut { header.files_at })?;
    let sound = match file.folder {
        FROM_PREVIOUS | TO_NEXT => true,
        PREVIOUS_AND_NEXT => folders == 1,
        index => usize::from(index) < folders,
    };
    sound.then_some(header.size)
}

// End of what a DOS or Windows program declares of its file.
fn program_end(data: &[u8]) -> Option<usize> {
    if !data.starts_with(b"MZ") {
        return None;
    }
    let extended = le32(data, 0x3C).and_then(|at| data.get(usize::try_from(at).ok()?..));
    match extended {
        Some(header) if header.starts_with(b"PE\0\0") => Some(portable_end(header)),
        Some(header) if header.starts_with(b"NE") => Some(new_executable_end(header)),
        _ => {
            let last_page = usize::from(le16(data, 2)?);
            let pages = usize::from(le16(data, 4)?) * 512;
            Some(match last_page {
                1..=511 => (pages + last_page).saturating_sub(512),
                _ => pages,
            })
        }
    }
}

fn portable_end(header: &[u8]) -> usize {
    let sections = usize::from(le16(header, 6).unwrap_or(0));
    let table = 24 + usize::from(le16(header, 20).unwrap_or(0));
    (0..sections)
        .map_while(|index| {
            let at = table + index * 40;
            let size = le32(header, at + 16)? as usize;
            let start = le32(header, at + 20)? as usize;
            Some(start.saturating_add(size))
        })
        .max()
        .unwrap_or(0)
}

// Segments and resources; offsets of both are in units of their alignment.
fn new_executable_end(header: &[u8]) -> usize {
    let field = |at| usize::from(le16(header, at).unwrap_or(0));
    let extent = |at: usize, shift: usize, unit: usize| {
        let start = usize::from(le16(header, at)?) << shift.min(15);
        Some(start + (usize::from(le16(header, at + 2)?) << unit.min(15)))
    };
    let mut end = 0;
    let segments = field(0x22);
    for index in 0..field(0x1C) {
        end = end.max(extent(segments + index * 8, field(0x32), 0).unwrap_or(0));
    }
    let resources = field(0x24);
    if resources < field(0x26) {
        let shift = field(resources);
        let mut at = resources + 2;
        while field(at) != 0 {
            let count = field(at + 2);
            at += 8;
            for index in 0..count {
                end = end.max(extent(at + index * 12, shift, shift).unwrap_or(0));
            }
            at += count * 12;
        }
    }
    end
}

// Cabinets that lie whole inside `data`, none of them inside another.
//
// In a program they are among its sections or directly after them. Anything
// else that follows a program belongs to some other format, which may well
// have cabinets stored in it.
pub(super) fn embedded_cabinets(data: &[u8]) -> impl Iterator<Item = Range<usize>> + '_ {
    let program = program_end(data);
    let mut limit = match program {
        Some(end) => end.saturating_add(ALIGNMENT_GAP),
        None => LEADING_JUNK,
    };
    let mut at = 0;
    core::iter::from_fn(move || {
        loop {
            let searched = &data[..limit.saturating_add(SIGNATURE.len()).min(data.len())];
            let start = find_signature(searched, at)?;
            let Some(size) = embedded_size(&data[start..]) else {
                at = start + SIGNATURE.len();
                continue;
            };
            at = start + size;
            limit = match program {
                Some(_) => limit.max(at.saturating_add(ALIGNMENT_GAP)),
                None => data.len(),
            };
            return Some(start..at);
        }
    })
}

// Whether `data` starts as a cabinet, perhaps one cut short.
pub(super) fn starts_cabinet(data: &[u8]) -> bool {
    read_header(data).is_some()
}
