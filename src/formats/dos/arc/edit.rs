//! Edits of ARC family archives. Section numbers refer to `docs/arc/README.md`.

use super::codecs::encode::{Packed, encode};
use super::codecs::{self, Method};
use super::{
    FILE_TYPE_ARCHIVE, Header, INFORMATION, MARK, MAX_FOLDER_DEPTH, Next, OUTPUT_RATIO, PROBED_LEN,
    RISC_OS_EPOCH, has_own_extension, information, is_accepted, is_arc_archive, is_folder_data,
    is_known, is_named_pak, le32_size, methods, next, pak_records, probe, safe_name, slice,
};
use crate::edit::attributes::{AttributeEdits, FileAttributes, encode as fields, unsupported};
use crate::edit::{
    ArchiveEditor, MemberData, MemberName, Payload,
    budget::{Budget, limit_error},
};
use crate::formats::common::crc16;
use crate::formats::dos::arj::decode_cp437;
use crate::limits::OutputBudget;
use crate::{EditErrorKind, Error, Result, Timestamp};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::{self, Write};
use std::ops::Range;

const NAME_LEN: usize = 12;
const RISC_OS: u8 = 0x80;
const TYPE_DATA: u32 = 0xFFF_FFD;
const ROOT: usize = 0;

struct Member {
    path: String,
    parent: usize,
    // Into the folders, for a folder.
    folder: Option<usize>,
    start: usize,
    packed: Range<usize>,
    method: u8,
    risc_os: Option<(u32, u32)>,
    modified: Option<Timestamp>,
    unpacked: usize,
    crc: u16,
}

impl Member {
    // The width byte of data packed with method `FF`, unless it is damaged.
    fn width(&self, bytes: &[u8]) -> Option<u8> {
        let &width = bytes[self.packed.clone()].first()?;
        (9..=16).contains(&(width & 0x1F)).then_some(width)
    }
}

enum Child {
    // And the member it describes, if it does.
    Information(Range<usize>, Option<usize>),
    Member(usize),
}

#[derive(Default)]
struct Folder {
    children: Vec<Child>,
    // Where new members go: before items that would describe them.
    end: usize,
    // From the end mark on; empty in a Spark folder without contents.
    tail: Range<usize>,
}

// What follows the end mark.
enum Trailer {
    Other,
    // Section 5: type, member and place of each record.
    Pak(Vec<(u8, usize, Range<usize>)>),
    // Section 4.
    Comments { descriptor: usize, magic: usize },
}

pub(crate) struct ArcEditor {
    members: Vec<Member>,
    folders: Vec<Folder>,
    trailer: Trailer,
    // Method 10 of unknown kind is more likely crushed.
    crushed: bool,
    // What a new member is packed with, beside stored and packed.
    best: Method,
    // Largest code width of method `FF`.
    width: u8,
    is_sea: bool,
    is_risc_os: bool,
    name: String,
}

/// Whether `bytes` is an archive that lost its last member. Its name must tell.
pub(crate) fn is_empty_archive(name: &str, bytes: &[u8]) -> bool {
    matches!(bytes, [MARK, 0 | RISC_OS, ..]) && has_own_extension(name)
}

fn damaged(what: &str) -> Error {
    Error::invalid_format(format!("damaged ARC archive: {what}"))
}

fn number_of(method: Method) -> u8 {
    (1..=127)
        .find(|&number| number != 1 && methods(number, false).contains(&method))
        .unwrap_or(2)
}

struct Walk<'a> {
    bytes: &'a [u8],
    members: Vec<Member>,
    folders: Vec<Folder>,
    is_sea: bool,
}

impl Walk<'_> {
    fn chain(
        &mut self,
        range: Range<usize>,
        folder: usize,
        path: &str,
        level: usize,
        budget: &mut Budget,
    ) -> Result<()> {
        let data = &self.bytes[range.clone()];
        let mut at = 0;
        // The items about the next member, among the children.
        let mut pending = Vec::new();
        let mut long_name = None;
        loop {
            let (header, end) = match next(data, at) {
                Next::Member(header, _) if header.cut => {
                    return Err(damaged("a member is cut off"));
                }
                Next::Member(header, end) => (header, end),
                Next::End => break,
                Next::Broken => return Err(damaged("the chain of members is broken")),
            };
            let start = range.start + at;
            if INFORMATION.contains(&header.method) {
                self.is_sea = true;
                let children = &mut self.folders[folder].children;
                if header.method == 21 {
                    pending.push(children.len());
                    long_name = information(header.packed, 1).map(<[u8]>::to_vec);
                }
                children.push(Child::Information(start..range.start + end, None));
                at = end;
                continue;
            }
            let name = match long_name.take() {
                Some(name) => safe_name(&decode_cp437(&name)),
                None => header.name(),
            };
            let path = if path.is_empty() {
                name
            } else {
                format!("{path}/{name}")
            };
            budget.charge(1, path.len(), 0)?;
            let packed = range.start + end - header.packed.len()..range.start + end;
            let is_folder = header.is_folder();
            self.is_sea |= header.method == 30;
            let children = &mut self.folders[folder].children;
            for at in pending.drain(..) {
                if let Child::Information(_, owner) = &mut children[at] {
                    *owner = Some(self.members.len());
                }
            }
            children.push(Child::Member(self.members.len()));
            self.members.push(Member {
                parent: folder,
                folder: is_folder.then_some(self.folders.len()),
                start,
                packed: packed.clone(),
                method: self.bytes[start + 1] & 0x7F,
                risc_os: header.risc_os,
                modified: header.modified(),
                unpacked: header.unpacked_len,
                crc: header.crc,
                path: path.clone(),
            });
            at = end;
            if is_folder {
                if level == MAX_FOLDER_DEPTH {
                    return Err(Error::unsupported("ARC folders nested too deeply"));
                }
                self.folders.push(Folder {
                    children: Vec::new(),
                    end: 0,
                    tail: packed.end..packed.end,
                });
                if !packed.is_empty() {
                    let inner = self.folders.len() - 1;
                    self.chain(packed, inner, &path, level + 1, budget)?;
                }
            }
        }
        let children = self.folders[folder].children.len();
        self.folders[folder].end = pending.first().copied().unwrap_or(children);
        self.folders[folder].tail = range.start + at..range.end;
        Ok(())
    }
}

// Sections 4 and 5.
fn read_trailer(bytes: &[u8], from: usize) -> Result<Trailer> {
    const REACH: usize = 1024;
    let rest = &bytes[from..];
    if rest.first() == Some(&0xFE) {
        let mut records = Vec::new();
        let mut at = from;
        loop {
            let Some(&[0xFE, kind]) = bytes[at..].first_chunk() else {
                return Err(damaged("the PAK records have no end"));
            };
            if kind == 0 {
                return Ok(Trailer::Pak(records));
            }
            let head = &bytes[at..];
            let len = le32_size(head, 4)
                .filter(|&len| slice(head, 8, len).is_some())
                .ok_or_else(|| damaged("a PAK record is cut off"))?;
            match kind {
                1 | 2 => {}
                3 => {
                    return Err(Error::unsupported(
                        "PAK archive with a security envelope, which any edit would invalidate",
                    ));
                }
                _ => return Err(Error::unsupported("PAK archive with unknown records")),
            }
            let member = usize::from(u16::from_le_bytes([head[2], head[3]]));
            let end = at + 8 + len;
            records.push((kind, member, at..end));
            at = end;
        }
    }
    let first = rest.len().saturating_sub(REACH);
    let magic = rest[first..]
        .windows(8)
        .rposition(|window| window.starts_with(b"PK\xAAU"));
    let Some(magic) = magic.map(|at| from + first + at) else {
        return Ok(Trailer::Other);
    };
    let descriptor = le32_size(bytes, magic + 4)
        .filter(|&at| at >= from && at.checked_add(32).is_some_and(|end| end <= magic))
        .filter(|&at| bytes[at + 3] != 0 || at - from >= 32)
        .ok_or_else(|| damaged("the PKARC comments are not where their trailer says"))?;
    Ok(Trailer::Comments { descriptor, magic })
}

impl ArcEditor {
    pub(crate) fn open_limited(bytes: &[u8], name: &str, budget: &mut Budget) -> Result<Self> {
        let mut editor = Self::parse(bytes, name, budget)?;
        editor.survey(bytes, budget.remaining_retained())?;
        Ok(editor)
    }

    fn parse(bytes: &[u8], name: &str, budget: &mut Budget) -> Result<Self> {
        if !is_arc_archive(name, bytes) && !is_empty_archive(name, bytes) {
            return Err(Error::unsupported("self-extracting ARC archive"));
        }
        let mut walk = Walk {
            bytes,
            members: Vec::new(),
            folders: vec![Folder::default()],
            is_sea: false,
        };
        walk.chain(0..bytes.len(), ROOT, "", 0, budget)?;
        let Walk {
            mut members,
            folders,
            is_sea,
            ..
        } = walk;
        let mark = folders[ROOT].tail.start;
        let trailer = read_trailer(bytes, mark + 2)?;
        let (paths, has_records) = pak_records(&bytes[mark + 2..]);
        let top = members.iter_mut().filter(|member| member.parent == ROOT);
        for (at, member) in top.enumerate() {
            if let Some(folder) = paths.get(&(at + 1)).filter(|_| member.folder.is_none()) {
                budget.charge(0, folder.len() + 1, 0)?;
                member.path = format!("{folder}/{}", member.path);
            }
        }
        let distilled = members.iter().any(|member| member.method == 11);
        Ok(Self {
            crushed: !is_sea && (has_records || is_named_pak(name) || distilled),
            best: Method::Crunched,
            width: 12,
            is_sea,
            is_risc_os: match members.first() {
                Some(_) => members.iter().any(|member| member.risc_os.is_some()),
                None => bytes[mark + 1] & RISC_OS != 0,
            },
            members,
            folders,
            trailer,
            name: name.to_owned(),
        })
    }

    // Refuses encrypted archives (section 9) and finds the method for new
    // members: the best one that the maker of this archive uses.
    fn survey(&mut self, bytes: &[u8], retained: u64) -> Result<()> {
        let has = |number| {
            self.members
                .iter()
                .any(|member| member.method == number && !member.packed.is_empty())
        };
        let mut budget = OutputBudget::for_input(bytes.len(), OUTPUT_RATIO);
        let retained = usize::try_from(retained).unwrap_or(usize::MAX);
        let mut readable = false;
        let mut suspect = false;
        let mut kind = None;
        let has_ten = has(10);
        for member in &self.members {
            if readable && (kind.is_some() || !has_ten) {
                break;
            }
            if member.packed.is_empty()
                || !is_known(member.method)
                || member.folder.is_some()
                || (readable && member.method != 10)
            {
                continue;
            }
            let allowance = usize::try_from(budget.remaining()).unwrap_or(usize::MAX);
            let limit = member.unpacked.min(allowance).min(retained);
            let mut work = 0;
            let found = self.decode(bytes, member, limit, &mut work);
            if found.is_none() {
                work += limit.min(allowance / 16);
            }
            budget.charge(work.min(allowance), "ARC")?;
            match found {
                Some((_, method)) => {
                    readable = true;
                    if member.method == 10 {
                        kind = Some(method);
                    }
                }
                // A checksum of 0 was often just not written.
                None => suspect |= limit == member.unpacked && member.crc != 0,
            }
        }
        if suspect && !readable {
            return Err(Error::unsupported(
                "encrypted or damaged ARC archive: no member can be read",
            ));
        }
        self.crushed = kind.map_or(self.crushed, |kind| kind == Method::Crushed);
        self.best = if self.is_risc_os {
            let mut spark = self.members.iter().filter(|member| member.method == 127);
            let width = spark.find_map(|member| member.width(bytes));
            self.width = width.map_or(self.width, |width| width & 0x1F);
            match width {
                Some(_) => Method::Compressed,
                None if has(9) && !has(8) => Method::Squashed,
                None => Method::Crunched,
            }
        } else if has(11) {
            Method::Distilled
        } else if let Some(kind) = kind {
            kind
        } else if has(9) {
            Method::Squashed
        } else if has(8) {
            // ARC 7 has an option for archives that older versions can read.
            Method::Crunched
        } else if self.is_sea {
            if self.is_made_by_arc_7(bytes) {
                Method::Trimmed
            } else {
                Method::Crunched
            }
        } else if let Some(&number) = [7, 6, 5, 4].iter().find(|&&number| has(number)) {
            methods(number, false)[0]
        } else {
            Method::Crunched
        };
        Ok(())
    }

    fn is_made_by_arc_7(&self, bytes: &[u8]) -> bool {
        self.folders[ROOT].children.iter().any(|child| match child {
            Child::Information(place, _) => matches!(
                next(&bytes[place.clone()], 0),
                Next::Member(Header { method: 20, packed, .. }, _)
                    if information(packed, 1).is_some_and(|text| text.starts_with(b"ARC 7"))
            ),
            Child::Member(_) => false,
        })
    }

    // The data, if it has the stored checksum. Fewer bytes than the header
    // says are possible.
    fn decode(
        &self,
        bytes: &[u8],
        member: &Member,
        limit: usize,
        work: &mut usize,
    ) -> Option<(Vec<u8>, Method)> {
        let packed = &bytes[member.packed.clone()];
        methods(member.method, self.crushed)
            .iter()
            .find_map(|&method| {
                let data = codecs::decode(method, packed, limit, work).ok()?;
                (crc16::arc(&data) == member.crc).then_some((data, method))
            })
    }

    fn has_paths(&self) -> bool {
        matches!(self.trailer, Trailer::Pak(_)) && !self.is_sea
    }

    fn check_name(&self, name: &str) -> core::result::Result<(), &'static str> {
        let raw = self.encode_name(name).ok_or(if self.is_risc_os {
            "RISC OS names in ARC archives are Latin-1 without spaces, `.` and other special characters"
        } else {
            "names in ARC archives use code page 437"
        })?;
        if raw.len() > NAME_LEN {
            return Err("names in ARC archives have at most 12 characters");
        }
        Ok(())
    }

    fn encode_name(&self, name: &str) -> Option<Vec<u8>> {
        let is_plain = |c: char| !c.is_control() && !matches!(c, '\\' | ':' | '*' | '?');
        name.chars()
            .map(|c| {
                if !is_plain(c) {
                    return None;
                }
                if self.is_risc_os {
                    let special =
                        matches!(c, '.' | '#' | '$' | '%' | '&' | '@' | '^' | '"' | '|' | ' ');
                    return u8::try_from(u32::from(c)).ok().filter(|_| !special);
                }
                (0x20..=0xFF).find(|&byte| decode_cp437(&[byte]).starts_with(c))
            })
            .collect()
    }

    fn key_of(path: &str) -> String {
        path.to_ascii_lowercase()
    }
}

// Part of the new archive.
enum Piece<'a> {
    Source(Range<usize>),
    New(Vec<u8>),
    Data(Payload<'a>),
}

impl Piece<'_> {
    fn len(&self) -> usize {
        match self {
            Self::Source(range) => range.len(),
            Self::New(data) => data.len(),
            Self::Data(payload) => payload.len(),
        }
    }

    fn write_to(&self, bytes: &[u8], out: &mut dyn Write) -> io::Result<()> {
        match self {
            Self::Source(range) => out.write_all(&bytes[range.clone()]),
            Self::New(data) => out.write_all(data),
            Self::Data(payload) => payload.write_to(out),
        }
    }
}

struct Checksum(u16);

impl Write for Checksum {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 = crc16::arc_update(self.0, bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn checksum(payload: &Payload<'_>) -> io::Result<u16> {
    let mut crc = Checksum(0);
    payload.write_to(&mut crc)?;
    Ok(crc.0)
}

fn size_field(size: usize) -> Result<[u8; 4]> {
    u32::try_from(size)
        .map(u32::to_le_bytes)
        .map_err(|_| limit_error("ARC member size"))
}

fn set_sizes(header: &mut [u8], packed: usize, unpacked: usize) -> Result<()> {
    header[15..19].copy_from_slice(&size_field(packed)?);
    if header[1] & 0x7F != 1 {
        header[25..29].copy_from_slice(&size_field(unpacked)?);
    }
    Ok(())
}

#[derive(Default)]
struct NewFolder<'a> {
    files: Vec<(&'a str, &'a [u8])>,
    folders: Vec<(&'a str, usize)>,
}

struct Plan<'a> {
    bytes: &'a [u8],
    changes: &'a BTreeMap<usize, Payload<'a>>,
    deleted: &'a BTreeSet<usize>,
    // The existing folders come first, with the same indexes.
    folders: Vec<NewFolder<'a>>,
    // What a reader decodes of the new data.
    work: usize,
    untouched: Vec<usize>,
}

#[derive(Default)]
struct Sizes {
    packed: usize,
    // Growth of all unpacked sizes together.
    growth: i64,
    changed: bool,
}

impl ArcEditor {
    fn plan<'a>(
        &self,
        bytes: &'a [u8],
        changes: &'a BTreeMap<usize, Payload<'a>>,
        additions: &'a [(String, Vec<u8>)],
        deleted: &'a BTreeSet<usize>,
    ) -> Plan<'a> {
        let mut folders: Vec<NewFolder<'a>> = Vec::new();
        folders.resize_with(self.folders.len(), NewFolder::default);
        let mut known: HashMap<String, usize> = HashMap::new();
        for (index, member) in self.members.iter().enumerate() {
            if let Some(folder) = member.folder.filter(|_| !deleted.contains(&index)) {
                known.entry(Self::key_of(&member.path)).or_insert(folder);
            }
        }
        for (path, data) in additions {
            let (path, is_folder) = match path.strip_suffix('/') {
                Some(path) => (path, true),
                None => (path.as_str(), false),
            };
            let mut inside = ROOT;
            let mut from = 0;
            if !self.has_paths() {
                let ends = path.match_indices('/').map(|(at, _)| at);
                for end in ends.chain(is_folder.then_some(path.len())) {
                    let next = folders.len();
                    let folder = *known.entry(Self::key_of(&path[..end])).or_insert(next);
                    if folder == next {
                        folders[inside].folders.push((&path[from..end], next));
                        folders.push(NewFolder::default());
                    }
                    inside = folder;
                    from = end + 1;
                }
            }
            if !is_folder {
                folders[inside].files.push((&path[from..], data));
            }
        }
        Plan {
            bytes,
            changes,
            deleted,
            folders,
            work: 0,
            untouched: Vec::new(),
        }
    }

    fn emit_folder<'a>(
        &self,
        plan: &mut Plan<'a>,
        folder: usize,
        out: &mut Vec<Piece<'a>>,
    ) -> Result<Sizes> {
        let first = out.len();
        let mut sizes = Sizes::default();
        let (children, trailing) = self
            .folders
            .get(folder)
            .map_or((&[][..], &[][..]), |f| f.children.split_at(f.end));
        for child in children {
            match child {
                Child::Information(_, Some(owner)) if plan.deleted.contains(owner) => {}
                Child::Information(place, _) => out.push(Piece::Source(place.clone())),
                &Child::Member(index) if plan.deleted.contains(&index) => {
                    sizes.growth -= self.members[index].unpacked as i64;
                    sizes.changed = true;
                }
                &Child::Member(index) => {
                    let (growth, changed) = self.emit_member(plan, index, out)?;
                    sizes.growth += growth;
                    sizes.changed |= changed;
                }
            }
        }
        let new = std::mem::take(&mut plan.folders[folder]);
        sizes.changed |= !new.files.is_empty() || !new.folders.is_empty();
        for (path, data) in new.files {
            let name = path.rsplit('/').next().unwrap_or(path);
            let name = if self.has_paths() { name } else { path };
            sizes.growth += data.len() as i64;
            self.emit_new_file(plan, name, data, out)?;
        }
        for (name, inner) in new.folders {
            let at = out.len();
            out.push(Piece::New(Vec::new()));
            let content = self.emit_folder(plan, inner, out)?;
            let kind = if self.is_risc_os { 2 } else { 30 };
            let mut header = self.new_header(name, kind, FILE_TYPE_ARCHIVE);
            let mut unpacked = content.growth as usize;
            if self.is_risc_os {
                unpacked = content.packed;
                self.seal_folder(plan.bytes, &mut header, &out[at + 1..])?;
            }
            sizes.growth += unpacked as i64;
            set_sizes(&mut header, content.packed, unpacked)?;
            out[at] = Piece::New(header);
        }
        for child in trailing {
            if let Child::Information(place, _) = child {
                out.push(Piece::Source(place.clone()));
            }
        }
        let tail = self.folders.get(folder).map_or(0..0, |f| f.tail.clone());
        if folder == ROOT {
            // Up to the end mark; the rest is not data of a folder.
            out.push(Piece::Source(tail.start..tail.start + 2));
        } else if tail.is_empty() {
            if sizes.changed || self.folders.get(folder).is_none() {
                let mark = if self.is_risc_os { RISC_OS } else { 31 };
                out.push(Piece::New(vec![MARK, mark]));
            }
        } else {
            out.push(Piece::Source(tail));
        }
        sizes.packed = out[first..]
            .iter()
            .try_fold(0usize, |sum, piece| sum.checked_add(piece.len()))
            .ok_or_else(|| limit_error("ARC folder size"))?;
        Ok(sizes)
    }

    fn seal_folder(&self, bytes: &[u8], header: &mut [u8], pieces: &[Piece<'_>]) -> Result<()> {
        let mut crc = Checksum(0);
        for piece in pieces {
            piece.write_to(bytes, &mut crc)?;
        }
        header[23..25].copy_from_slice(&crc.0.to_le_bytes());
        Ok(())
    }

    // Growth of the unpacked size, and whether anything changed.
    fn emit_member<'a>(
        &self,
        plan: &mut Plan<'a>,
        index: usize,
        out: &mut Vec<Piece<'a>>,
    ) -> Result<(i64, bool)> {
        let member = &self.members[index];
        let start = member.start;
        if let Some(folder) = member.folder {
            let at = out.len();
            out.push(Piece::New(Vec::new()));
            let content = self.emit_folder(plan, folder, out)?;
            if !content.changed {
                out[at] = Piece::Source(start..member.packed.start);
                return Ok((0, false));
            }
            let mut header = plan.bytes[start..member.packed.start].to_vec();
            let unpacked = if member.risc_os.is_some() {
                // Many programs leave the checksum of a folder at 0.
                if member.crc != 0 {
                    self.seal_folder(plan.bytes, &mut header, &out[at + 1..])?;
                }
                content.packed
            } else {
                usize::try_from(member.unpacked as i64 + content.growth)
                    .map_err(|_| damaged("the size of a folder is wrong"))?
            };
            set_sizes(&mut header, content.packed, unpacked)?;
            out[at] = Piece::New(header);
            return Ok((unpacked as i64 - member.unpacked as i64, true));
        }
        let Some(payload) = plan.changes.get(&index) else {
            if is_known(member.method) {
                plan.untouched.push(index);
            }
            out.push(Piece::Source(start..member.packed.end));
            return Ok((0, false));
        };
        let mut header = plan.bytes[start..member.packed.start].to_vec();
        let method = match methods(member.method, self.crushed) {
            &[first, _] => {
                let most = OutputBudget::for_input(plan.bytes.len(), OUTPUT_RATIO).remaining();
                let limit = member
                    .unpacked
                    .min(usize::try_from(most).unwrap_or(usize::MAX));
                self.decode(plan.bytes, member, limit, &mut 0)
                    .map_or(first, |(_, method)| method)
            }
            other => other[0],
        };
        let width = match member.method {
            127 => member.width(plan.bytes).unwrap_or(self.width),
            _ => self.width,
        };
        let packed = if method == Method::Stored {
            None
        } else {
            Some(encode(method, width, &payload.bytes()?)?)
        };
        header[23..25].copy_from_slice(&checksum(payload)?.to_le_bytes());
        let len = packed
            .as_ref()
            .map_or(payload.len(), |packed| packed.data.len());
        set_sizes(&mut header, len, payload.len())?;
        let work = packed.as_ref().map_or(payload.len(), |packed| packed.work);
        plan.work = plan.work.saturating_add(work);
        out.push(Piece::New(header));
        out.push(match packed {
            Some(packed) => Piece::New(packed.data),
            None => Piece::Data(payload.clone()),
        });
        Ok((payload.len() as i64 - member.unpacked as i64, true))
    }

    fn new_header(&self, name: &str, method: u8, file_type: u32) -> Vec<u8> {
        let mut header = vec![MARK, method];
        header.extend(self.encode_name(name).unwrap_or_default());
        header.resize(29, 0);
        if self.is_risc_os {
            header[1] |= RISC_OS;
            header.extend_from_slice(&(file_type << 8).to_le_bytes());
            header.extend_from_slice(&[0; 4]);
            // The owner may read and write.
            header.extend_from_slice(&3u32.to_le_bytes());
        }
        header
    }

    fn emit_new_file<'a>(
        &self,
        plan: &mut Plan<'a>,
        name: &str,
        data: &'a [u8],
        out: &mut Vec<Piece<'a>>,
    ) -> Result<()> {
        let mut choice: Option<(u8, Packed)> = None;
        for method in [Method::Packed, self.best] {
            let packed = encode(method, self.width, data)?;
            let shortest = choice
                .as_ref()
                .map_or(data.len(), |(_, packed)| packed.data.len());
            if packed.data.len() < shortest {
                choice = Some((number_of(method), packed));
            }
        }
        let method = choice.as_ref().map_or(2, |(method, _)| *method);
        let mut header = self.new_header(name, method, TYPE_DATA);
        header[23..25].copy_from_slice(&crc16::arc(data).to_le_bytes());
        let len = choice
            .as_ref()
            .map_or(data.len(), |(_, packed)| packed.data.len());
        set_sizes(&mut header, len, data.len())?;
        out.push(Piece::New(header));
        let work = choice
            .as_ref()
            .map_or(data.len(), |(_, packed)| packed.work);
        plan.work = plan.work.saturating_add(work);
        out.push(match choice {
            Some((_, packed)) => Piece::New(packed.data),
            None => Piece::Data(Payload::Slice(data)),
        });
        Ok(())
    }

    // `end` is where the end mark ends in the new archive.
    fn emit_trailer(
        &self,
        bytes: &[u8],
        additions: &[(String, Vec<u8>)],
        deleted: &BTreeSet<usize>,
        end: usize,
        out: &mut Vec<Piece<'_>>,
    ) -> Result<()> {
        let tail = self.folders[ROOT].tail.clone();
        let from = tail.start + 2;
        // Which members outside of folders stay.
        let kept: Vec<bool> = self
            .members
            .iter()
            .enumerate()
            .filter(|(_, member)| member.parent == ROOT)
            .map(|(index, _)| !deleted.contains(&index))
            .collect();
        match &self.trailer {
            Trailer::Other => out.push(Piece::Source(from..tail.end)),
            Trailer::Pak(records) => {
                let mut numbers = Vec::with_capacity(kept.len());
                let mut count = 0;
                for &kept in &kept {
                    count += usize::from(kept);
                    numbers.push(kept.then_some(count));
                }
                for (_, member, place) in records {
                    let mut record = bytes[place.clone()].to_vec();
                    if let Some(at) = member.checked_sub(1) {
                        match numbers.get(at) {
                            Some(&Some(number)) => {
                                record[2..4].copy_from_slice(&(number as u16).to_le_bytes());
                            }
                            // Belongs to a deleted member.
                            Some(None) => continue,
                            None if deleted.is_empty() && additions.is_empty() => {}
                            None => return Err(damaged("a PAK record belongs to no member")),
                        }
                    }
                    out.push(Piece::New(record));
                }
                let all_have_paths = records.iter().any(|(kind, ..)| *kind == 2);
                for (path, _) in additions.iter().filter(|_| self.has_paths()) {
                    count += 1;
                    let folder = path.rsplit_once('/').map(|(folder, _)| folder);
                    if folder.is_none() && !all_have_paths {
                        continue;
                    }
                    let mut text = Vec::new();
                    for part in folder.into_iter().flat_map(|folder| folder.split('/')) {
                        text.push(b'\\');
                        text.extend(self.encode_name(part).unwrap_or_default());
                    }
                    if folder.is_some() {
                        text.push(b'\\');
                    }
                    let number = u16::try_from(count).map_err(|_| limit_error("PAK members"))?;
                    let mut record = vec![0xFE, 2];
                    record.extend_from_slice(&number.to_le_bytes());
                    record.extend_from_slice(&size_field(text.len())?);
                    record.extend(text);
                    out.push(Piece::New(record));
                }
                let end = records.last().map_or(from, |(.., place)| place.end);
                out.push(Piece::Source(end..tail.end));
            }
            &Trailer::Comments { descriptor, magic } => {
                let mut comments = descriptor + 32;
                out.push(Piece::Source(from..comments));
                if bytes[descriptor] == 1 {
                    let stored = ((magic - comments) / 32).min(kept.len());
                    for &kept in &kept[..stored] {
                        if kept {
                            out.push(Piece::Source(comments..comments + 32));
                        }
                        comments += 32;
                    }
                    if stored == kept.len() {
                        out.push(Piece::New(vec![b' '; 32 * additions.len()]));
                    }
                }
                let moved = size_field(end + (descriptor - from))?;
                out.push(Piece::Source(comments..magic + 4));
                out.push(Piece::New(moved.to_vec()));
                out.push(Piece::Source(magic + 8..tail.end));
            }
        }
        Ok(())
    }

    // Readers limit all output together, which can fail once well-packed
    // members lose the poorly packed ones beside them.
    fn check_expansion(&self, plan: &Plan<'_>, len: usize) -> Result<()> {
        const ENTRY: usize = 512;
        let names =
            self.members.len() * ENTRY + self.members.iter().map(|m| m.path.len()).sum::<usize>();
        let allowed = OutputBudget::for_input(len, OUTPUT_RATIO).remaining();
        let over = || limit_error("archive reader output budget");
        let new = plan.work.saturating_add(names) as u64;
        let left = allowed.checked_sub(new).ok_or_else(over)?;
        let mut left = usize::try_from(left).unwrap_or(usize::MAX);
        let sizes = plan
            .untouched
            .iter()
            .map(|&index| self.members[index].unpacked);
        // At most two bytes of the first step for each byte of the result.
        let most = sizes.fold(0usize, |sum, size| {
            sum.saturating_add(size.saturating_mul(3))
        });
        if most <= left {
            return Ok(());
        }
        for &index in &plan.untouched {
            let member = &self.members[index];
            let limit = member.unpacked.min(left);
            let mut work = 0;
            if self.decode(plan.bytes, member, limit, &mut work).is_none() {
                if limit < member.unpacked {
                    return Err(over());
                }
                // What readers charge for a damaged one.
                work += limit.min(left / 16);
            }
            left = left.checked_sub(work).ok_or_else(over)?;
        }
        Ok(())
    }

    // Readers look at the first members of the chain. An edit can bring one that
    // they do not accept closer to the start.
    fn check_detection(&self, bytes: &[u8], pieces: &[Piece<'_>], len: usize) -> Result<()> {
        let ends: Vec<usize> = pieces
            .iter()
            .scan(0, |end, piece| {
                *end += piece.len();
                Some(*end)
            })
            .collect();
        let head = |at: usize| {
            let mut head = Vec::with_capacity(PROBED_LEN);
            let first = ends.partition_point(|&end| end <= at);
            for (piece, end) in pieces[first..].iter().zip(&ends[first..]) {
                let from = (at + head.len()).saturating_sub(end - piece.len());
                let to = piece.len().min(from + PROBED_LEN - head.len());
                match piece {
                    Piece::Source(range) => head.extend(&bytes[range.clone()][from..to]),
                    Piece::New(data) => head.extend(&data[from..to]),
                    // Stored, so of any content.
                    Piece::Data(_) => head.resize(head.len() + to - from, 0),
                }
                if head.len() == PROBED_LEN {
                    break;
                }
            }
            head
        };
        let is_emptied = matches!(head(0)[..], [MARK, 0 | RISC_OS, ..]);
        if is_emptied && has_own_extension(&self.name)
            || is_accepted(&self.name, probe(len, false, head))
        {
            return Ok(());
        }
        Err(Error::unsupported(if is_emptied {
            "nothing but the name can tell an empty ARC archive, and this name does not"
        } else {
            "readers would not recognize the ARC archive after this edit"
        }))
    }

    fn patch_time(header: &mut [u8], member: &Member, time: Timestamp) -> Result<()> {
        if member.modified == Some(time) {
            return Ok(());
        }
        let (date, dos_time) = match dated_load(member.risc_os) {
            Some(load) => {
                let (load, execution) = risc_os_time(load, time)?;
                // Method 1 has no unpacked size before these.
                let at = if member.method == 1 { 25 } else { 29 };
                header[at..at + 4].copy_from_slice(&load.to_le_bytes());
                header[at + 4..at + 8].copy_from_slice(&execution.to_le_bytes());
                // The same clock, as far as it goes.
                fields::dos(Timestamp::local(time.seconds)).unwrap_or_default()
            }
            None => fields::dos(time)?,
        };
        header[19..21].copy_from_slice(&date.to_le_bytes());
        header[21..23].copy_from_slice(&dos_time.to_le_bytes());
        Ok(())
    }
}

// The load address of a RISC OS member that has a time stamp in it.
fn dated_load(risc_os: Option<(u32, u32)>) -> Option<u32> {
    risc_os
        .map(|(load, _)| load)
        .filter(|load| load >> 20 == 0xFFF)
}

// Section 7.
fn risc_os_time(load: u32, time: Timestamp) -> Result<(u32, u32)> {
    if time.local {
        return Err(unsupported(
            "expected a UTC time, got a zone-less local one",
        ));
    }
    let centiseconds = time
        .seconds
        .checked_add(RISC_OS_EPOCH)
        .and_then(|seconds| seconds.checked_mul(100))
        .and_then(|count| u64::try_from(count).ok())
        .filter(|&count| count != 0 && count >> 40 == 0)
        .ok_or_else(|| unsupported("time is outside the range the format can store"))?;
    Ok((
        (load & 0xFFFF_FF00) | (centiseconds >> 32) as u32,
        centiseconds as u32,
    ))
}

impl ArchiveEditor for ArcEditor {
    fn members(&self) -> Box<dyn Iterator<Item = MemberName<'_>> + '_> {
        // Paths are those that readers show: `/` in a name, common on RISC OS,
        // is no separator, and becomes `_`.
        Box::new(self.members.iter().map(|member| MemberName {
            path: &member.path,
            alternate: None,
            directory: member.folder.is_some(),
            lossless: true,
        }))
    }
    fn key(&self, path: &str) -> String {
        Self::key_of(path)
    }
    fn validate_add(&self, path: &str) -> Result<()> {
        let refuse = |why| Err(Error::edit(EditErrorKind::InvalidPath, path, why));
        let depth = path.matches('/').count();
        if depth > 0 && !self.is_sea && !self.is_risc_os && !self.has_paths() {
            return refuse("this kind of ARC archive has no folders");
        }
        if depth >= MAX_FOLDER_DEPTH {
            return refuse("too many folders in each other");
        }
        match path.split('/').find_map(|name| self.check_name(name).err()) {
            Some(why) => refuse(why),
            None => Ok(()),
        }
    }
    fn validate_add_directory(&self, path: &str) -> Result<()> {
        if self.is_sea || self.is_risc_os {
            return Ok(());
        }
        Err(Error::edit(
            EditErrorKind::UnsupportedMember,
            path,
            "only ARC 6, ARC 7 and Spark archives store empty folders",
        ))
    }
    fn can_delete_directory(&self, index: usize) -> Result<()> {
        let folder = self.members[index].folder.map(|at| &self.folders[at]);
        let bare = folder.is_none_or(|folder| {
            folder.tail.len() <= 2
                && folder
                    .children
                    .iter()
                    .all(|child| !matches!(child, Child::Information(_, None)))
        });
        if !bare {
            return Err(Error::unsupported("folder with information of its own"));
        }
        Ok(())
    }
    fn can_delete(&self, index: usize) -> Result<()> {
        let member = &self.members[index];
        if member.folder.is_some() {
            return Err(Error::edit(
                EditErrorKind::UnsupportedMember,
                &member.path,
                "expected a file",
            ));
        }
        Ok(())
    }

    fn check_attributes(
        &self,
        _: &[u8],
        index: Option<usize>,
        attributes: &FileAttributes,
    ) -> Result<FileAttributes> {
        let load = match index {
            Some(index) => dated_load(self.members[index].risc_os),
            None => self.is_risc_os.then_some(TYPE_DATA << 8),
        };
        fields::check_modified(attributes, |time| match load {
            Some(load) => risc_os_time(load, time).map(|_| ()),
            None => fields::dos(time).map(|_| ()),
        })
    }
    fn set_attributes(
        &self,
        mut archive: Vec<u8>,
        mut edits: AttributeEdits,
        budget: &mut Budget,
    ) -> Result<Vec<u8>> {
        // Whether it can be read was settled before.
        let written = Self::parse(&archive, &self.name, budget)?;
        for member in &written.members {
            if member.folder.is_some() {
                continue;
            }
            let Some(attributes) = edits.take(&written, &member.path) else {
                continue;
            };
            if let Some(time) = attributes.modified {
                Self::patch_time(&mut archive[member.start..], member, time)?;
            }
        }
        edits.finish()?;
        Ok(archive)
    }

    fn can_replace(&self, index: usize) -> Result<()> {
        let member = &self.members[index];
        if member.folder.is_some() || !is_known(member.method) {
            return Err(Error::edit(
                EditErrorKind::UnsupportedMember,
                &member.path,
                "unknown ARC compression method",
            ));
        }
        Ok(())
    }
    fn validate_data(&self, index: usize, bytes: &[u8]) -> Result<()> {
        let member = &self.members[index];
        let has_folder_type = member
            .risc_os
            .is_some_and(|(load, _)| load >> 8 == FILE_TYPE_ARCHIVE);
        if member.method == 2 && has_folder_type && is_folder_data(bytes) {
            return Err(Error::edit(
                EditErrorKind::UnsupportedMember,
                &member.path,
                "with this data, readers would take the file for a folder",
            ));
        }
        Ok(())
    }
    fn member(&self, bytes: &[u8], index: usize, limit: u64) -> Result<MemberData> {
        self.can_replace(index)?;
        let member = &self.members[index];
        let packed = &bytes[member.packed.clone()];
        if matches!(member.method, 1 | 2) && crc16::arc(packed) == member.crc {
            return Ok(MemberData::Range(member.packed.clone()));
        }
        if member.unpacked as u64 > limit {
            return Err(limit_error("decoded ARC member"));
        }
        match self.decode(bytes, member, member.unpacked, &mut 0) {
            Some((data, _)) => Ok(MemberData::Owned(data)),
            None => Err(Error::invalid_format("damaged or encrypted ARC member")),
        }
    }
    fn write(
        &self,
        bytes: &[u8],
        changes: &BTreeMap<usize, Payload<'_>>,
        additions: &[(String, Vec<u8>)],
        deleted: &BTreeSet<usize>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let mut plan = self.plan(bytes, changes, additions, deleted);
        let mut pieces = Vec::new();
        let end = self.emit_folder(&mut plan, ROOT, &mut pieces)?.packed;
        self.emit_trailer(bytes, additions, deleted, end, &mut pieces)?;
        let len = pieces.iter().map(Piece::len).sum();
        self.check_expansion(&plan, len)?;
        self.check_detection(bytes, &pieces, len)?;
        for piece in pieces {
            piece.write_to(bytes, out)?;
        }
        Ok(())
    }
}
