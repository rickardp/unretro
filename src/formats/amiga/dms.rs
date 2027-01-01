//! Reader for DMS archives (Disk Masher System) of floppy disks and files.
//!
//! Written from `docs/dms/dms.md`; section numbers below refer to it.

mod code;
#[cfg(test)]
mod tests;
mod unpack;

use crate::compat::{String, ToString, Vec, format};
use crate::error::{Error, Result};
use crate::format::ContainerFormat;
use crate::formats::{PathIndex, fold_path};
use crate::limits::OutputBudget;
use crate::{Container, ContainerInfo, Entry, Metadata, Timestamp};
use crate::{sanitize_archive_path, sanitize_path_component};

use super::lzh::crc;
use unpack::{Decoder, Packed, Problem, Unpacked};

#[cfg(all(feature = "no_std", not(feature = "std")))]
use alloc::collections::BTreeSet;
#[cfg(not(all(feature = "no_std", not(feature = "std"))))]
use std::collections::BTreeSet;

const SIGNATURE: &[u8] = b"DMS!";
const HEADER_LEN: usize = 56;
const TRACK_HEADER_LEN: usize = 20;

const FLAG_ENCRYPTED: u32 = 2;
const DISK_TYPE_FILES: u16 = 7;

const MAX_CYLINDER: u16 = 83;
const USUAL_CYLINDERS: usize = 80;
// Amiga double and high density, PC high and double density.
const CYLINDER_SIZES: [u16; 4] = [11_264, 22_528, 18_432, 9_216];

const DIZ_TRACK: u16 = 80;
const ADVERT_SIZE: u16 = 1024;
const NAME_TRACK: u16 = 999;
const FIRST_BANNER: u16 = 0x8000;

// Section 20. A track of 20 bytes can unpack to 65,535.
const MAX_RECORDS: usize = 65_536;
const MAX_TEXTS: usize = 1024;
const MAX_NOTES: usize = 32;
// A cylinder of zeros takes 25 bytes: 451 to 1 for double density disks and
// files, 902 to 1 for high density.
const OUTPUT_RATIO: u64 = 1024;
// The same for the dictionary stage, which is far slower than runs. Runs are
// taken out before it, so that whole disks stay well below this.
const DICTIONARY_RATIO: u64 = 64;
// The search for a last distance gets the budget of at most this much input:
// 256 MiB, enough for all distances if the track that fails comes early.
const MAX_SEARCH_INPUT: usize = 256 * 1024;

fn u16_at(data: &[u8], at: usize) -> u16 {
    u16::from_be_bytes([data[at], data[at + 1]])
}

fn u32_at(data: &[u8], at: usize) -> u32 {
    u32::from_be_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]])
}

fn has_signature(data: &[u8]) -> bool {
    data.len() >= HEADER_LEN && data.starts_with(SIGNATURE)
}

fn header_ok(data: &[u8]) -> bool {
    has_signature(data) && crc::update(0, &data[4..54]) == u16_at(data, 54)
}

fn has_track_signature(data: &[u8]) -> bool {
    data.len() >= TRACK_HEADER_LEN && data.starts_with(b"TR")
}

fn track_header_ok(data: &[u8]) -> bool {
    has_track_signature(data) && crc::update(0, &data[..18]) == u16_at(data, 18)
}

/// Check for the file header of a DMS archive.
///
/// If its check value is wrong, a valid track header must follow.
#[must_use]
pub fn is_dms_archive(data: &[u8]) -> bool {
    has_signature(data) && (header_ok(data) || track_header_ok(&data[HEADER_LEN..]))
}

#[derive(Clone, Copy)]
struct Track<'a> {
    number: u16,
    packed: Packed<'a>,
    crc_ok: bool,
    truncated: bool,
}

impl<'a> Track<'a> {
    // A track that is cut off is reported as such.
    const fn wrong_crc(&self) -> bool {
        !self.crc_ok && !self.truncated
    }

    // `data` starts with a track header.
    fn parse(data: &'a [u8]) -> Self {
        let size = usize::from(u16_at(data, 6));
        let rest = &data[TRACK_HEADER_LEN..];
        let packed = &rest[..size.min(rest.len())];
        Self {
            number: u16_at(data, 2),
            packed: Packed {
                mode: data[13],
                flags: data[12],
                intermediate: usize::from(u16_at(data, 8)),
                unpacked: usize::from(u16_at(data, 10)),
                checksum: u16_at(data, 14),
                data: packed,
            },
            crc_ok: crc::update(0, packed) == u16_at(data, 16),
            truncated: packed.len() < size,
        }
    }

    fn kind(&self, files: bool) -> Kind {
        let size = self.packed.unpacked;
        match self.number {
            0 if size == usize::from(ADVERT_SIZE) => Kind::Text(Text::Advert),
            0..=MAX_CYLINDER if !files && is_cylinder_size(size) => Kind::Cylinder,
            DIZ_TRACK => Kind::Text(Text::Diz),
            FIRST_BANNER.. => Kind::Text(Text::Banner),
            NAME_TRACK if files => Kind::Name,
            1000.. if files => Kind::Piece,
            _ => Kind::Unknown,
        }
    }
}

fn is_cylinder_size(size: usize) -> bool {
    CYLINDER_SIZES
        .iter()
        .any(|&known| usize::from(known) == size)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Cylinder,
    Text(Text),
    Name,
    Piece,
    Unknown,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Text {
    Banner,
    Advert,
    Diz,
}

impl Text {
    // Name and extension of the entry.
    const fn name(self) -> (&'static str, &'static str) {
        match self {
            Self::Banner => ("banner", "txt"),
            Self::Advert => ("advert", "txt"),
            Self::Diz => ("FILE_ID", "DIZ"),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Damage {
    problem: Problem,
    // Damaged after it was packed, then, and not by the packer.
    wrong_crc: bool,
}

impl Damage {
    fn new(track: &Track<'_>, problem: Problem) -> Self {
        Self {
            problem,
            wrong_crc: track.wrong_crc(),
        }
    }
}

impl core::fmt::Display for Damage {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        self.problem.fmt(f)?;
        if self.wrong_crc {
            f.write_str(", and the packed data has a wrong check value")?;
        }
        Ok(())
    }
}

enum Name {
    Image,
    Text(Text),
    File(String),
}

struct Item {
    name: Name,
    data: Vec<u8>,
    // The largest of the modes used: 0 and 1 replace the others where they
    // give a shorter result.
    mode: u8,
    modified: Option<Timestamp>,
}

// The state before the first heavy track that may use a last distance from
// before its section (section 13.6), and all main tracks since.
struct Snapshot<'a> {
    decoder: Decoder,
    file_len: usize,
    tracks: Vec<Track<'a>>,
}

// One file header with its tracks.
struct Section<'a> {
    files: bool,
    encrypted: bool,
    // For files: their size.
    size: usize,
    cylinder: usize,
    image: Vec<u8>,
    present: [bool; MAX_CYLINDER as usize + 1],
    damage: [Option<Damage>; MAX_CYLINDER as usize + 1],
    texts: Vec<Item>,
    texts_left_out: usize,
    encrypted_texts: usize,
    name: Option<(String, Option<Timestamp>)>,
    file: Vec<u8>,
    pieces: usize,
    file_problem: Option<String>,
    mode: u8,
    snapshot: Option<Snapshot<'a>>,
}

impl Section<'_> {
    fn new(header: &[u8]) -> Self {
        Self {
            files: u16_at(header, 38) == DISK_TYPE_FILES || u16_at(header, 50) == DISK_TYPE_FILES,
            encrypted: u32_at(header, 8) & FLAG_ENCRYPTED != 0,
            size: u32_at(header, 24) as usize,
            cylinder: 0,
            image: Vec::new(),
            present: [false; MAX_CYLINDER as usize + 1],
            damage: [None; MAX_CYLINDER as usize + 1],
            texts: Vec::new(),
            texts_left_out: 0,
            encrypted_texts: 0,
            name: None,
            file: Vec::new(),
            pieces: 0,
            file_problem: None,
            mode: 0,
            snapshot: None,
        }
    }

    fn cylinders(&self, wanted: impl Fn(usize) -> bool) -> String {
        ranges((0..self.present.len()).filter(|&number| wanted(number)))
    }
}

// "3", "2-79" or "0, 3-5".
fn ranges(numbers: impl Iterator<Item = usize>) -> String {
    let mut spans: Vec<(usize, usize)> = Vec::new();
    for number in numbers {
        match spans.last_mut() {
            Some((_, last)) if *last + 1 == number => *last = number,
            _ => spans.push((number, number)),
        }
    }
    let spans = spans.iter().map(|&(first, last)| {
        if first == last {
            first.to_string()
        } else {
            format!("{first}-{last}")
        }
    });
    spans.collect::<Vec<_>>().join(", ")
}

struct Reader<'a> {
    decoder: Decoder,
    // For texts, which have a state of their own.
    text_decoder: Decoder,
    // What is held, and what is decoded including repeated tracks.
    output: OutputBudget,
    work: OutputBudget,
    dictionary: OutputBudget,
    search: OutputBudget,
    searched: bool,
    // Whether any section has given a heavy distance.
    distance_given: bool,
    exhausted: bool,
    section: Section<'a>,
    images: usize,
    items: Vec<Item>,
    notes: Vec<String>,
    notes_left_out: usize,
}

const TOO_LARGE: &str = "the contents exceed the size budget; the rest is not read";

impl<'a> Reader<'a> {
    fn new(data: &'a [u8]) -> Self {
        let budget = || OutputBudget::for_input(data.len(), OUTPUT_RATIO);
        Self {
            decoder: Decoder::new(),
            text_decoder: Decoder::new(),
            output: budget(),
            work: budget(),
            dictionary: OutputBudget::for_input(data.len(), DICTIONARY_RATIO),
            search: OutputBudget::for_input(data.len().min(MAX_SEARCH_INPUT), OUTPUT_RATIO),
            searched: false,
            distance_given: false,
            exhausted: false,
            section: Section::new(data),
            images: 0,
            items: Vec::new(),
            notes: Vec::new(),
            notes_left_out: 0,
        }
    }

    fn note(&mut self, note: String) {
        if self.notes.len() < MAX_NOTES {
            self.notes.push(note);
        } else {
            self.notes_left_out += 1;
        }
    }

    // Why the rest is not read, which is told however much else there is.
    fn stop(&mut self, note: String) {
        self.notes.push(note);
    }

    fn read(&mut self, data: &'a [u8]) {
        if !header_ok(data) {
            self.note("the file header has a wrong check value".into());
        }
        let mut at = HEADER_LEN;
        let mut records = 0usize;
        while !self.exhausted {
            let rest = &data[at..];
            if rest.is_empty() {
                break;
            }
            let is_header = header_ok(rest);
            if is_header || track_header_ok(rest) {
                records += 1;
                if records > MAX_RECORDS {
                    self.stop(format!("too many tracks; not read from offset {at} on"));
                    break;
                }
            }
            if is_header {
                self.distance_given |= self.decoder.distance_given;
                self.end_section(false);
                self.section = Section::new(rest);
                self.decoder.start_section();
                at += HEADER_LEN;
            } else if track_header_ok(rest) {
                let track = Track::parse(rest);
                self.record(&track);
                at += TRACK_HEADER_LEN + track.packed.data.len();
                if track.truncated {
                    self.stop(format!("the archive ends inside track {}", track.number));
                    break;
                }
            } else if has_track_signature(rest) {
                self.stop(format!(
                    "the track header at offset {at} has a wrong check value; the rest is not read"
                ));
                break;
            } else {
                self.stop(format!("{} bytes of other data at offset {at}", rest.len()));
                break;
            }
        }
        self.end_section(self.exhausted);
    }

    fn exhaust(&mut self) {
        if !self.exhausted {
            self.exhausted = true;
            self.stop(TOO_LARGE.into());
        }
    }

    fn record(&mut self, track: &Track<'a>) {
        let kind = track.kind(self.section.files);
        let size = track.packed.unpacked;
        let wrong_size =
            kind == Kind::Cylinder && self.section.cylinder != 0 && self.section.cylinder != size;
        if kind == Kind::Unknown || wrong_size {
            self.note(format!(
                "skipped track {} of {size} bytes, which is neither disk contents nor a text",
                track.number
            ));
            return;
        }
        if self.section.encrypted && kind != Kind::Text(Text::Diz) {
            match kind {
                Kind::Cylinder => {
                    self.section.cylinder = size;
                    self.section.present[usize::from(track.number)] = true;
                }
                Kind::Text(_) => self.section.encrypted_texts += 1,
                _ => self.section.pieces += 1,
            }
            if track.wrong_crc() {
                self.note(format!(
                    "the packed data of track {} has a wrong check value",
                    track.number
                ));
            }
            return;
        }
        let dictionary = track.packed.dictionary_work();
        if self.work.charge(track.packed.work(), "DMS").is_err()
            || self.dictionary.charge(dictionary, "DMS").is_err()
        {
            if self.section.files {
                self.section.file_problem = Some("it is not read in full".into());
            }
            self.exhaust();
            return;
        }
        match kind {
            Kind::Text(text) => self.text(track, text),
            Kind::Name => self.file_name(track),
            Kind::Cylinder => {
                self.section.cylinder = size;
                self.main_track(track);
            }
            Kind::Piece => {
                if usize::from(track.number) != 1000 + self.section.pieces {
                    let problem = format!("piece {} is out of order", track.number);
                    self.section.file_problem.get_or_insert(problem);
                }
                self.section.pieces += 1;
                self.main_track(track);
            }
            Kind::Unknown => {}
        }
    }

    // A wrong check value over good data does no harm.
    fn check_data(&mut self, track: &Track<'_>, problem: Option<Problem>) {
        if track.wrong_crc() && problem.is_none() {
            self.note(format!(
                "the packed data of track {} has a wrong check value, but its contents are intact",
                track.number
            ));
        }
    }

    fn text(&mut self, track: &Track<'_>, text: Text) {
        if self.section.texts.len() >= MAX_TEXTS {
            self.section.texts_left_out += 1;
            return;
        }
        self.text_decoder.clear();
        let Unpacked { data, problem } = self.text_decoder.unpack(&track.packed);
        self.check_data(track, problem);
        if let Some(problem) = problem {
            let (name, extension) = text.name();
            let damage = Damage::new(track, problem);
            self.note(format!("skipped a damaged {name}.{extension}: {damage}"));
            return;
        }
        if self.output.charge(data.len(), "DMS").is_err() {
            self.exhaust();
            return;
        }
        self.section.texts.push(Item {
            name: Name::Text(text),
            data,
            mode: track.packed.mode,
            modified: None,
        });
    }

    fn file_name(&mut self, track: &Track<'_>) {
        // The checksum in the header of a name is not its own, so that only the
        // check value of the packed data covers it.
        let name = file_name(track.packed.data);
        if !track.crc_ok {
            self.note("a file name record is damaged, and the name may be wrong".into());
        } else if self.section.name.is_some() || name.is_none() {
            self.note("a file name record is damaged".into());
        }
        if self.section.name.is_none() {
            self.section.name = name;
        }
    }

    fn main_track(&mut self, track: &Track<'a>) {
        let decoder = &mut self.decoder;
        let section = &mut self.section;
        if track.packed.is_heavy() && !decoder.distance_given && section.snapshot.is_none() {
            section.snapshot = Some(Snapshot {
                decoder: decoder.clone(),
                file_len: section.file.len(),
                tracks: Vec::new(),
            });
        }
        if let Some(snapshot) = &mut section.snapshot {
            snapshot.tracks.push(*track);
        }
        let unpacked = decoder.unpack(&track.packed);
        self.distance_given |= decoder.distance_given && !decoder.inherited_used;
        if !decoder.inherited_used {
            section.snapshot = None;
        } else if unpacked.problem.is_some_and(Problem::is_content) {
            if let Some(snapshot) = section.snapshot.take() {
                if self.recover(&snapshot) {
                    return;
                }
            }
        }
        self.check_data(track, unpacked.problem);
        self.place(track, unpacked);
    }

    // Looks for the last distance that an archive or a section inherited from
    // one made before it (section 13.6). Each try decodes from the first
    // track that used it to the one that failed.
    fn recover(&mut self, snapshot: &Snapshot<'a>) -> bool {
        let tracks = &snapshot.tracks;
        if tracks.iter().any(|track| !track.crc_ok) {
            return false;
        }
        let values = if snapshot.decoder.last != 0 {
            0..1
        } else if self.searched || self.distance_given {
            return false;
        } else {
            self.searched = true;
            let window = if tracks[0].packed.mode == 5 {
                4096
            } else {
                8192
            };
            1..window
        };
        'values: for last in values {
            let mut decoder = snapshot.decoder.clone();
            decoder.last = last;
            for track in tracks {
                if self
                    .search
                    .charge(track.packed.search_work(), "DMS")
                    .is_err()
                {
                    return false;
                }
                if decoder.unpack(&track.packed).problem.is_some() {
                    continue 'values;
                }
            }
            self.decoder = snapshot.decoder.clone();
            self.decoder.last = last;
            self.section.file.truncate(snapshot.file_len);
            for track in tracks {
                let unpacked = self.decoder.unpack(&track.packed);
                self.place(track, unpacked);
            }
            self.note(format!(
                "track {} needs a match distance from an archive made before this one; \
                 {} was guessed and fits the checksums",
                tracks[0].number,
                last + 1
            ));
            return true;
        }
        false
    }

    fn place(&mut self, track: &Track<'_>, unpacked: Unpacked) {
        let Unpacked { data, problem } = unpacked;
        let section = &mut self.section;
        section.mode = section.mode.max(track.packed.mode.min(6));
        if section.files {
            if let Some(problem) = problem {
                let damage = Damage::new(track, problem);
                let problem = format!("piece {}: {damage}", track.number);
                section.file_problem.get_or_insert(problem);
            }
            if section.file_problem.is_some() {
                section.file = Vec::new();
            } else if self.output.charge(data.len(), "DMS").is_err()
                || section.file.try_reserve(data.len()).is_err()
            {
                section.file_problem = Some("it is not read in full".into());
                self.exhaust();
            } else {
                section.file.extend_from_slice(&data);
            }
            return;
        }
        let number = usize::from(track.number);
        let size = (number + 1).max(USUAL_CYLINDERS) * section.cylinder;
        if let Some(more) = size.checked_sub(section.image.len()).filter(|&n| n > 0) {
            if self.output.charge(more, "DMS").is_err() || section.image.try_reserve(more).is_err()
            {
                self.exhaust();
                return;
            }
            section.image.resize(size, 0);
        }
        // The last of several tracks for a cylinder counts.
        let start = number * section.cylinder;
        let (contents, rest) =
            section.image[start..start + section.cylinder].split_at_mut(data.len());
        contents.copy_from_slice(&data);
        rest.fill(0);
        section.present[number] = true;
        section.damage[number] = problem.map(|problem| Damage::new(track, problem));
    }

    fn end_section(&mut self, cut: bool) {
        // What a file header would hold here is never looked at.
        let empty = Section::new(&[0; HEADER_LEN]);
        let mut section = core::mem::replace(&mut self.section, empty);
        if section.encrypted {
            let mut contents = Vec::new();
            let cylinders = section.cylinders(|number| section.present[number]);
            if !cylinders.is_empty() {
                contents.push(format!("cylinders {cylinders}"));
            }
            if section.pieces > 0 {
                contents.push("a file".into());
            }
            match section.encrypted_texts {
                0 => {}
                1 => contents.push("1 text".into()),
                count => contents.push(format!("{count} texts")),
            }
            if contents.is_empty() {
                contents.push("it".into());
            }
            self.note(format!(
                "encrypted; a password is needed to read {}",
                contents.join(" and ")
            ));
        } else if !section.image.is_empty() {
            self.end_image(&mut section, cut);
        }
        if section.texts_left_out > 0 {
            self.note(format!("left out {} more texts", section.texts_left_out));
        }
        let texts = section.texts.iter().map(|text| text.data.len()).sum();
        self.items.append(&mut section.texts);
        if section.files && !section.encrypted && (section.name.is_some() || section.pieces > 0) {
            self.end_file(section, texts);
        }
    }

    fn end_image(&mut self, section: &mut Section<'_>, cut: bool) {
        self.images += 1;
        let prefix = match self.images {
            1 => String::new(),
            number => format!("disk {number}: "),
        };
        for (first, &damage) in section.damage.iter().enumerate() {
            let Some(cause) = damage else { continue };
            if !section.damage[..first].contains(&damage) {
                let damaged = section.cylinders(|number| section.damage[number] == damage);
                self.note(format!("{prefix}damaged cylinder {damaged} ({cause})"));
            }
        }
        let count = section.image.len() / section.cylinder;
        let missing = section.cylinders(|number| number < count && !section.present[number]);
        if !missing.is_empty() && !cut {
            self.note(format!(
                "{prefix}cylinder {missing} is not in the archive and is filled with zeros"
            ));
        }
        self.items.push(Item {
            name: Name::Image,
            data: core::mem::take(&mut section.image),
            mode: section.mode,
            modified: None,
        });
    }

    // `texts` is the size of the texts in the section.
    fn end_file(&mut self, section: Section<'_>, texts: usize) {
        let (name, modified) = section.name.unwrap_or_else(|| ("unnamed".into(), None));
        let problem = section.file_problem.or_else(|| {
            let size = section.file.len();
            // The size may include the texts, as it does for disks.
            (size != section.size && size + texts != section.size)
                .then(|| format!("it has {size} bytes instead of {}", section.size))
        });
        if let Some(problem) = problem {
            let name = sanitize_archive_path(&name);
            self.note(format!("skipped {name}: {problem}"));
            return;
        }
        self.items.push(Item {
            name: Name::File(name),
            data: section.file,
            mode: section.mode,
            modified,
        });
    }
}

// The path and time of a name record (section 15.1).
fn file_name(record: &[u8]) -> Option<(String, Option<Timestamp>)> {
    if *record.first()? != 0 {
        return Some((relative_path(record), None));
    }
    let (head, rest) = record.split_at_checked(16)?;
    let (&length, rest) = rest.split_first()?;
    let (mut name, rest) = rest.split_at_checked(usize::from(length & 0x7F))?;
    if length & 0x80 != 0 {
        let (&length, rest) = rest.split_first()?;
        name = rest.get(..usize::from(length))?;
    }
    if name.is_empty() {
        return None;
    }
    let modified = super::adf::file_time(u32_at(head, 4), u32_at(head, 8), u32_at(head, 12));
    Some((relative_path(name), modified))
}

// Without the volume and all parent references: an empty part is one too.
fn relative_path(name: &[u8]) -> String {
    let volume = name.iter().position(|&byte| byte == b':');
    let name = &name[volume.map_or(0, |at| at + 1)..];
    let parts = name
        .split(|&byte| byte == b'/')
        .filter(|part| !matches!(*part, b"" | b".."))
        .map(|part| {
            let part: String = part.iter().map(|&byte| char::from(byte)).collect();
            sanitize_path_component(&part)
        })
        .collect::<Vec<_>>();
    if parts.is_empty() {
        "unnamed".into()
    } else {
        parts.join("/")
    }
}

// Names for the entries that have none, apart from those of the files.
struct Names {
    taken: BTreeSet<String>,
}

impl Names {
    fn choose(&mut self, count: &mut usize, name: &str, extension: &str) -> String {
        loop {
            *count += 1;
            let path = match *count {
                1 => format!("{name}.{extension}"),
                number => format!("{name}-{number}.{extension}"),
            };
            if self.taken.insert(fold_path(&path)) {
                return path;
            }
        }
    }
}

struct DmsEntry {
    path: String,
    data: Vec<u8>,
    metadata: Metadata,
}

/// Container for a DMS archive: disk images, texts and files.
pub struct DmsContainer {
    prefix: String,
    entries: Vec<DmsEntry>,
    name_index: PathIndex,
    problems: Option<String>,
}

impl DmsContainer {
    /// Open a DMS archive. The image of its disk is called `stem`.adf.
    ///
    /// # Errors
    ///
    /// Fails if `data` does not begin with the header of a DMS archive.
    pub fn from_bytes(data: &[u8], prefix: String, stem: &str, depth: u32) -> Result<Self> {
        if depth == 0 {
            return Err(Error::MaxDepthExceeded);
        }
        if !is_dms_archive(data) {
            return Err(Error::invalid_format("Not a DMS archive"));
        }
        let mut reader = Reader::new(data);
        reader.read(data);

        let mut names = Names {
            taken: BTreeSet::new(),
        };
        for item in &reader.items {
            if let Name::File(path) = &item.name {
                names.taken.insert(fold_path(path));
            }
        }
        let stem = sanitize_path_component(stem);
        let (mut images, mut texts) = (0, [0; 3]);
        let entries: Vec<_> = reader
            .items
            .into_iter()
            .map(|item| {
                let path = match item.name {
                    Name::Image => names.choose(&mut images, &stem, "adf"),
                    Name::Text(text) => {
                        let (name, extension) = text.name();
                        names.choose(&mut texts[text as usize], name, extension)
                    }
                    Name::File(path) => path,
                };
                let mut metadata = Metadata::new().with_modified(item.modified);
                if let Some(method) = method_name(item.mode) {
                    metadata = metadata.with_compression_method(method);
                }
                DmsEntry {
                    path,
                    data: item.data,
                    metadata,
                }
            })
            .collect();

        if reader.notes_left_out > 0 {
            let more = format!("and {} more problems", reader.notes_left_out);
            reader.notes.push(more);
        }
        let problems =
            (!reader.notes.is_empty()).then(|| format!("DMS: {}", reader.notes.join("; ")));
        let name_index = PathIndex::new(entries.iter().map(|entry| entry.path.as_str()));
        Ok(Self {
            prefix,
            entries,
            name_index,
            problems,
        })
    }
}

const fn method_name(mode: u8) -> Option<&'static str> {
    Some(match mode {
        1 => "simple",
        2 => "quick",
        3 => "medium",
        4 => "deep",
        5 => "heavy1",
        6 => "heavy2",
        _ => return None,
    })
}

impl Container for DmsContainer {
    fn prefix(&self) -> &str {
        &self.prefix
    }

    fn visit(&self, visitor: &mut dyn FnMut(&Entry<'_>) -> Result<bool>) -> Result<()> {
        for entry in &self.entries {
            let path = format!("{}/{}", self.prefix, entry.path);
            let shown = Entry::new(&path, &self.prefix, &entry.data);
            let shown = if entry.metadata.is_empty() {
                shown
            } else {
                shown.with_metadata(&entry.metadata)
            };
            if !visitor(&shown)? {
                return Ok(());
            }
        }
        Ok(())
    }

    fn skipped_entries(&self) -> Option<String> {
        self.problems.clone()
    }

    fn info(&self) -> ContainerInfo {
        ContainerInfo {
            path: self.prefix.clone(),
            format: ContainerFormat::Dms,
            entry_count: Some(self.entries.len()),
        }
    }

    fn get_file(&self, path: &str) -> Option<&[u8]> {
        let index = self.name_index.find(path)?;
        Some(self.entries[index].data.as_slice())
    }

    #[cfg(any(feature = "macintosh", feature = "dos"))]
    fn sibling_key(&self, path: &str) -> String {
        self.name_index.key(path)
    }
}
