use super::super::EARLIEST_FILE_TIME;
use super::super::edit_forks::{ForkNames, check_no_fork};
use super::super::encoding::encode_mac_roman;
use super::super::resource_fork::ResourceFork;
use super::codecs::{Fork, sum16, xor8};
use super::encode::{self, Variant, can_pack};
use super::{
    BUDGET_RATIO, DDA2_HEADER_LEN, DDA2_ROOT, DDAR_HEADER_LEN, DDAR_RECORD_LEN, FILE_HEADER_CRC,
    FILE_HEADER_LEN, FILE_MAGIC, MAX_FOLDER_DEPTH, be16, be32, copied_flags, dda2_shape, has_crc,
    is_compressed, is_compressed_file, is_diskdoubler_file, original_name, split, stored_fork,
    stored_name,
};
use crate::edit::attributes::{
    AttributeEdits, FileAttributes,
    encode::{self as fields, MacFields},
    unsupported,
};
use crate::edit::{
    ArchiveEditor, MemberData, MemberName, Payload,
    budget::{Budget, limit_error},
    with_output_limit,
};
use crate::formats::common::crc16;
use crate::limits::OutputBudget;
use crate::{EditErrorKind, Error, Result, sanitize_path_component};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Seek, Write};
use std::ops::Range;

const RESOURCE_SUFFIX: &str = "/..namedfork/rsrc";
// What HFS and `DDA2` allow. The field of `DDAR` would take 63.
const MAX_NAME: usize = 31;
const ROOT: usize = 0;
// Behind the record of a compressed file in `DDA2`, before its file header.
const DDA2_FILE: usize = 56;
const DDA2_PLAIN_LEN: usize = 90;
const DDA2_FOLDER_LEN: usize = 88;
// The marks of an end record, its table length and checksum, and 8 zero bytes.
const DDA2_END_LEN: usize = 22;

const FILE_FIELDS: MacFields = MacFields {
    type_code: 32,
    creator: 36,
    flags: 40,
    created: 28,
    modified: 24,
    local: true,
};
// Of an uncompressed file. Type and creator of a compressed one are those of
// `DiskDoubler`.
const DDAR_FIELDS: MacFields = MacFields {
    type_code: 90,
    creator: 94,
    flags: 98,
    created: 82,
    modified: 86,
    local: true,
};
const DDA2_FIELDS: MacFields = MacFields {
    type_code: 62,
    creator: 66,
    flags: 70,
    created: 54,
    modified: 58,
    local: true,
};

type FileHeader = [u8; FILE_HEADER_LEN];
// The data and the resource fork, and where they are.
type Forks = [(Fork, Range<usize>); 2];

#[derive(Clone, Copy, PartialEq)]
enum Layout {
    // One compressed file.
    Single,
    Ddar,
    Dda2,
}

struct File {
    names: ForkNames,
    addressable: bool,
    record: Range<usize>,
    // Where the file header is, or `None` if the file is stored without one.
    header: Option<usize>,
    forks: Forks,
    // Whether each fork has the checksum of its record.
    intact: [bool; 2],
}

struct Folder {
    path: String,
    addressable: bool,
    id: u32,
    record: Range<usize>,
    // Of `DDAR`.
    end: Range<usize>,
    // Whether that one repeats the record before it.
    repeats: bool,
    children: Vec<usize>,
}

enum Node {
    File(File),
    Folder(Folder),
}

pub(crate) struct Editor {
    layout: Layout,
    // The first one is the folder that holds everything, which is not a member.
    nodes: Vec<Node>,
    // Node and fork, if it is a file.
    members: Vec<(usize, Option<usize>)>,
    // By path in lower case, without the outermost.
    folders: BTreeMap<String, usize>,
    // New ones that the transaction counts, in lower case.
    staged: BTreeSet<String>,
    // What follows the archive.
    tail: Range<usize>,
    next_id: u32,
    fresh: Fresh,
    // Whether the reader can afford the archive as it is.
    is_readable: bool,
    limit: u64,
    budget: Budget,
}

// How new files are stored: like those that are there.
#[derive(Clone, Copy)]
struct Fresh {
    header: FileHeader,
    has_copy: bool,
    // Of their index.
    is_absolute: bool,
    type_code: [u8; 4],
}

impl Default for Fresh {
    fn default() -> Self {
        let mut header = [0; FILE_HEADER_LEN];
        header[..4].copy_from_slice(FILE_MAGIC);
        header[22] = 0x2A;
        Self {
            header,
            has_copy: false,
            is_absolute: false,
            type_code: *b"DDFL",
        }
    }
}

fn damaged(why: &str) -> Error {
    Error::invalid_format(format!("damaged DiskDoubler file: {why}"))
}

fn put16(record: &mut [u8], at: usize, value: u16) {
    record[at..at + 2].copy_from_slice(&value.to_be_bytes());
}

fn put32(record: &mut [u8], at: usize, value: usize) -> Result<()> {
    let value = u32::try_from(value).map_err(|_| limit_error("DiskDoubler length"))?;
    record[at..at + 4].copy_from_slice(&value.to_be_bytes());
    Ok(())
}

fn count16(value: usize) -> Result<u16> {
    u16::try_from(value).map_err(|_| limit_error("number of entries in a DiskDoubler archive"))
}

fn seal(record: &mut [u8], at: usize) {
    let crc = crc16::xmodem(&record[..at]);
    put16(record, at, crc);
}

// Only the bits that differ change: copies of the flags are not always equal.
fn patch_flags(record: &mut [u8], at: usize, old: u16, new: Option<u16>) {
    if let Some(new) = new {
        let changed = old ^ new;
        let flags = be16(record, at).unwrap_or(0);
        put16(record, at, (flags & !changed) | (new & changed));
    }
}

// Whether a resource fork, which other bytes may follow, holds a program.
pub(crate) fn has_program(resource_fork: &[u8]) -> bool {
    ResourceFork::parse(resource_fork).is_ok_and(|fork| {
        let mut resources = fork.resources.iter();
        resources.any(|resource| resource.resource_type == *b"CODE")
    })
}

pub(crate) fn self_expanding() -> Error {
    Error::unsupported("self-expanding DiskDoubler files are read-only")
}

// The forks behind a file header at `at`, and where they end.
fn packed_forks(bytes: &[u8], at: usize) -> Result<(Forks, usize)> {
    let cut = || damaged("a file is cut off");
    let header: &FileHeader = bytes[at..].first_chunk().ok_or_else(cut)?;
    let mut end = at + FILE_HEADER_LEN;
    let mut next = |index: usize| {
        let start = end;
        let len = be32(header, 8 + 8 * index).unwrap_or(0) as usize;
        let checked = start.checked_add(len).filter(|&end| end <= bytes.len());
        end = checked.ok_or_else(cut)?;
        Ok::<_, Error>((stored_fork(header, index), start..end))
    };
    let forks = [next(0)?, next(1)?];
    Ok((forks, end))
}

// The end of a folder in `DDAR` repeats the last record.
fn folder_end(last: &[u8]) -> Vec<u8> {
    let mut record = last.to_vec();
    if record.len() == DDAR_RECORD_LEN {
        record[72..74].copy_from_slice(&[0, 1]);
        seal(&mut record, DDAR_RECORD_LEN - 2);
    }
    record
}

fn plain_forks(start: usize, lens: [usize; 2]) -> Forks {
    let ends = [start + lens[0], start + lens[0] + lens[1]];
    [(start..ends[0], lens[0]), (ends[0]..ends[1], lens[1])].map(|(range, len)| {
        let fork = Fork {
            unpacked_len: len as u32,
            ..Fork::default()
        };
        (fork, range)
    })
}

// A single file has its name from outside, so only its forks are checked here.
struct Walk<'a> {
    bytes: &'a [u8],
    nodes: Vec<Node>,
    members: Vec<(usize, Option<usize>)>,
    folders: BTreeMap<String, usize>,
    // What the reader charges.
    cost: u64,
}

impl Walk<'_> {
    fn path(&mut self, parent: usize, name: &str) -> Result<(String, bool)> {
        let Node::Folder(folder) = &self.nodes[parent] else {
            return Err(damaged("a file is used as a folder"));
        };
        let path = join(&folder.path, name);
        self.cost += path_cost(&path);
        let addressable = folder.addressable && !name.eq_ignore_ascii_case("..namedfork");
        Ok((path, addressable))
    }

    fn push(&mut self, parent: usize, node: Node) -> usize {
        let at = self.nodes.len();
        self.nodes.push(node);
        if let Node::Folder(folder) = &mut self.nodes[parent] {
            folder.children.push(at);
        }
        at
    }

    fn folder(
        &mut self,
        parent: usize,
        name: &str,
        id: u32,
        record: Range<usize>,
        budget: &mut Budget,
    ) -> Result<usize> {
        let (path, addressable) = self.path(parent, name)?;
        if path.matches('/').count() >= MAX_FOLDER_DEPTH {
            return Err(Error::unsupported(
                "DiskDoubler folders are nested too deeply",
            ));
        }
        budget.charge(1, path.len(), 0)?;
        self.cost += path.len() as u64;
        let key = path.to_lowercase();
        let node = self.push(
            parent,
            Node::Folder(Folder {
                path,
                addressable,
                id,
                record,
                end: 0..0,
                repeats: false,
                children: Vec::new(),
            }),
        );
        self.folders.entry(key).or_insert(node);
        self.members.push((node, None));
        Ok(node)
    }

    fn file(
        &mut self,
        parent: usize,
        name: &str,
        record: Range<usize>,
        header: Option<usize>,
        (forks, intact): (Forks, [bool; 2]),
        budget: &mut Budget,
    ) -> Result<()> {
        let (path, addressable) = self.path(parent, name)?;
        self.cost += forks
            .iter()
            .map(|(fork, _)| u64::from(fork.unpacked_len))
            .sum::<u64>();
        let file = Node::File(File {
            names: ForkNames::new(&path, budget)?,
            addressable,
            record,
            header,
            forks,
            intact,
        });
        let node = self.push(parent, file);
        self.members.extend([(node, Some(0)), (node, Some(1))]);
        Ok(())
    }

    // Section 4. Returns the end of the archive.
    fn ddar(&mut self, budget: &mut Budget) -> Result<usize> {
        let bytes = self.bytes;
        let end = be32(bytes, 8).unwrap_or(0) as usize;
        if !(DDAR_HEADER_LEN..=bytes.len()).contains(&end) {
            return Err(damaged("the archive is cut off"));
        }
        let mut open = vec![ROOT];
        let mut at = DDAR_HEADER_LEN;
        let mut last: &[u8] = &[];
        while at < end {
            let rest = &bytes[at..end];
            if rest.starts_with(FILE_MAGIC) {
                return Err(Error::unsupported(
                    "DiskDoubler archive with bytes between its records",
                ));
            }
            if rest.len() < DDAR_RECORD_LEN
                || !rest.starts_with(b"DDAR")
                || !has_crc(rest, DDAR_RECORD_LEN - 2)
            {
                return Err(damaged("the chain of records is broken"));
            }
            let (record, body) = rest.split_at(DDAR_RECORD_LEN);
            let start = at;
            at += DDAR_RECORD_LEN;
            let before = std::mem::replace(&mut last, record);
            let unbalanced = || damaged("the ends of folders do not match their starts");
            let parent = *open.last().ok_or_else(unbalanced)?;
            if record[73] != 0 {
                if let (Node::Folder(folder), true) = (&mut self.nodes[parent], open.len() > 1) {
                    folder.end = start..at;
                    folder.repeats = folder_end(before) == record;
                    open.pop();
                    continue;
                }
                return Err(unbalanced());
            }
            let name = stored_name(record, 8, 63);
            if record[72] != 0 {
                open.push(self.folder(parent, &name, 0, start..at, budget)?);
                continue;
            }
            let [first, second] = [74, 78].map(|at| be32(record, at).unwrap_or(0) as usize);
            let len = first.checked_add(second).filter(|&len| len <= body.len());
            let len = len.ok_or_else(|| damaged("a file is cut off"))?;
            let (first_part, second_part) = body[..len].split_at(first);
            let sums = [(first_part, 118), (second_part, 120)];
            let intact = sums.map(|(part, at)| be16(record, at) == Some(sum16(part)));
            let file = if second == 0 && is_compressed(record, first_part) {
                let (forks, end) = packed_forks(&bytes[..at + first], at)?;
                if ![0, FILE_HEADER_LEN].contains(&(at + first - end)) {
                    return Err(Error::unsupported(
                        "DiskDoubler archive with unknown bytes behind a file",
                    ));
                }
                (Some(at), (forks, [intact[0]; 2]))
            } else {
                (None, (plain_forks(at, [first, second]), intact))
            };
            at += len;
            self.file(parent, &name, start..at, file.0, file.1, budget)?;
        }
        if open.len() > 1 {
            return Err(damaged("a folder has no end"));
        }
        Ok(end)
    }

    // Section 5. Returns the end of the archive and the largest folder id.
    fn dda2(&mut self, budget: &mut Budget) -> Result<(usize, u32)> {
        let bytes = self.bytes;
        let mut ids: BTreeMap<u32, usize> = BTreeMap::new();
        let mut at = DDA2_HEADER_LEN;
        let end = loop {
            let rest = &bytes[at..];
            if rest.starts_with(b"DDA2\xBB\xBB") {
                break at;
            }
            let short = |at| be16(rest, at);
            let long = |at| be32(rest, at).unwrap_or(0);
            let kind = short(4).ok_or_else(|| damaged("the archive is cut off"))?;
            let (crc_at, least) = dda2_shape(kind);
            let len = long(42) as usize;
            if rest.len() < least
                || !rest.starts_with(b"DDA2")
                || !has_crc(rest, crc_at)
                || len < least
                || len > rest.len()
            {
                return Err(damaged("the chain of records is broken"));
            }
            let name = stored_name(rest, 6, 31);
            let (parent, id) = (long(38), long(62));
            let record = at..at + len;
            let numbering = || damaged("the numbers of the folders are wrong");
            if kind >= 0x8000 {
                // The table of the end record marks folders by the highest bit.
                if len != DDA2_FOLDER_LEN || id >= 1 << 31 || ids.contains_key(&id) {
                    return Err(numbering());
                }
                let node = if ids.is_empty() {
                    let Node::Folder(root) = &mut self.nodes[ROOT] else {
                        return Err(numbering());
                    };
                    if parent != DDA2_ROOT {
                        return Err(numbering());
                    }
                    self.cost += path_cost(&name);
                    root.id = id;
                    root.record = record;
                    ROOT
                } else {
                    let &parent = ids.get(&parent).ok_or_else(numbering)?;
                    self.folder(parent, &name, id, record, budget)?
                };
                ids.insert(id, node);
                at += len;
                continue;
            }
            let &parent = ids.get(&parent).ok_or_else(numbering)?;
            let (header, forks) = if kind >= 0x4000 {
                let start = at + DDA2_FILE;
                if !is_compressed_file(&bytes[start..at + len]) {
                    return Err(damaged("a file header is damaged"));
                }
                let (forks, end) = packed_forks(&bytes[..at + len], start)?;
                if end != at + len {
                    return Err(Error::unsupported(
                        "DiskDoubler archive with unknown bytes behind a file",
                    ));
                }
                (Some(start), (forks, [true; 2]))
            } else {
                let lens = [78, 82].map(|at| long(at) as usize);
                if lens[0].checked_add(lens[1]) != Some(len - DDA2_PLAIN_LEN) {
                    return Err(damaged("a file is cut off"));
                }
                let forks = plain_forks(at + DDA2_PLAIN_LEN, lens);
                let intact = [0, 1].map(|slot| {
                    let range: &Range<usize> = &forks[slot].1;
                    xor8(&bytes[range.clone()]) == rest[86 + slot]
                });
                (None, (forks, intact))
            };
            self.file(parent, &name, record, header, forks, budget)?;
            at += len;
        };
        let last = &bytes[end..];
        let table_len = be32(last, 8).unwrap_or(0) as usize;
        let table = last
            .get(DDA2_END_LEN..)
            .and_then(|rest| rest.get(..table_len));
        let table = table.ok_or_else(|| damaged("the archive is cut off"))?;
        let mut expected = Vec::new();
        self.table(ROOT, &mut expected);
        if !last.starts_with(b"DDA2\xBB\xBB\xBE\xCD") || table != expected {
            return Err(Error::unsupported(
                "DiskDoubler archive whose table of contents does not match its records",
            ));
        }
        let largest = ids.last_key_value().map_or(1, |(&id, _)| id);
        Ok((end + DDA2_END_LEN + table_len, largest))
    }

    // Section 5.3.
    fn table(&self, node: usize, table: &mut Vec<u8>) {
        match &self.nodes[node] {
            Node::File(file) => put_place(table, file.record.start),
            Node::Folder(folder) => {
                table.extend_from_slice(&(folder.id | (1 << 31)).to_be_bytes());
                put_place(table, folder.record.start);
                for &child in &folder.children {
                    self.table(child, table);
                }
                table.extend_from_slice(&[0; 4]);
            }
        }
    }
}

// Archives have at most 4 GiB.
fn put_place(table: &mut Vec<u8>, at: usize) {
    table.extend_from_slice(&(at as u32).to_be_bytes());
}

fn join(parent: &str, name: &str) -> String {
    if parent.is_empty() {
        name.to_owned()
    } else {
        format!("{parent}/{name}")
    }
}

// What `MemberList::join` charges, with room for a separator.
fn path_cost(path: &str) -> u64 {
    256 + 1 + path.len() as u64
}

impl Editor {
    pub(crate) fn open(bytes: &[u8], name: &str, budget: &mut Budget) -> Result<Self> {
        if bytes.starts_with(split::MAGIC) {
            return Err(Error::unsupported(
                "parts of files split by DiskDoubler are read-only",
            ));
        }
        if !is_diskdoubler_file(bytes) {
            return Err(Error::invalid_format("Not a DiskDoubler file"));
        }
        let top = Folder {
            path: String::new(),
            addressable: true,
            id: 0,
            record: 0..0,
            end: 0..0,
            repeats: false,
            children: Vec::new(),
        };
        let mut walk = Walk {
            bytes,
            nodes: vec![Node::Folder(top)],
            members: Vec::new(),
            folders: BTreeMap::new(),
            cost: 0,
        };
        let mut next_id = 0;
        let (layout, end) = match &bytes[..4] {
            b"DDAR" => (Layout::Ddar, walk.ddar(budget)?),
            b"DDA2" => {
                let (end, largest) = walk.dda2(budget)?;
                let stored = be32(bytes, 12).unwrap_or(0);
                next_id = stored.max(largest + 1);
                (Layout::Dda2, end)
            }
            _ => {
                let (forks, end) = packed_forks(bytes, 0)?;
                let name = name.rsplit(['/', '\\']).next().unwrap_or(name);
                let name = sanitize_path_component(original_name(name));
                let forks = (forks, [true; 2]);
                walk.file(ROOT, &name, 0..end, Some(0), forks, budget)?;
                (Layout::Single, end)
            }
        };
        let tail = end..bytes.len();
        // A data fork may come with the resource fork behind it (section 2). The
        // copy of the file header is first.
        let mut behind = &bytes[tail.clone()];
        if behind.starts_with(FILE_MAGIC) {
            behind = behind.get(FILE_HEADER_LEN..).unwrap_or_default();
        }
        if has_program(behind) {
            return Err(self_expanding());
        }
        let mut editor = Self {
            layout,
            is_readable: walk.cost <= allowance(bytes.len()),
            nodes: walk.nodes,
            members: walk.members,
            folders: walk.folders,
            staged: BTreeSet::new(),
            tail,
            next_id,
            fresh: Fresh::default(),
            limit: budget.max_output_bytes().min(u64::from(u32::MAX)),
            budget: budget.child(),
        };
        editor.fresh = editor.survey(bytes);
        Ok(editor)
    }

    fn files(&self) -> impl Iterator<Item = &File> {
        self.nodes.iter().filter_map(|node| match node {
            Node::File(file) => Some(file),
            Node::Folder(_) => None,
        })
    }

    // The method that most forks have, and the first file with it.
    fn survey(&self, bytes: &[u8]) -> Fresh {
        let mut methods: BTreeMap<u8, (usize, usize, &File)> = BTreeMap::new();
        for file in self.files() {
            let Some(header) = file.header else { continue };
            for (fork, _) in &file.forks {
                if fork.unpacked_len > 0 && fork.method > 0 && can_pack(fork.method) {
                    let entry = methods.entry(fork.method).or_insert((0, header, file));
                    entry.0 += 1;
                }
            }
        }
        let mut fresh = Fresh::default();
        let best = methods.into_iter().max_by_key(|(_, (count, ..))| *count);
        if let Some((method, (_, header, file))) = best {
            fresh.header[20..22].fill(method);
            // The level of method 10.
            fresh.header[62..64].copy_from_slice(&bytes[header + 62..header + 64]);
            fresh.is_absolute = (0..2).any(|slot| {
                let packed = &bytes[file.forks[slot].1.clone()];
                file.forks[slot].0.method == method && is_absolute_index(file, slot, header, packed)
            });
            if self.layout == Layout::Ddar {
                fresh.has_copy = file.forks[1].1.end != file.record.end;
                let record = &bytes[file.record.clone()];
                fresh.type_code.copy_from_slice(&record[90..94]);
            }
        }
        fresh
    }

    fn file(&self, index: usize) -> Result<(&File, usize)> {
        match self.members[index] {
            (node, Some(slot)) => match &self.nodes[node] {
                Node::File(file) => Ok((file, slot)),
                Node::Folder(_) => Err(Error::unsupported("DiskDoubler folder")),
            },
            _ => Err(Error::unsupported("DiskDoubler folder")),
        }
    }

    fn missing_folders<'a>(&self, path: &'a str) -> impl Iterator<Item = &'a str> {
        parents(path).filter(|folder| !self.folders.contains_key(&folder.to_lowercase()))
    }

    // Whether a new checksum of the record would hide damage to `slots`.
    fn can_rewrite(&self, index: usize, slots: &[usize]) -> Result<()> {
        let (file, slot) = self.file(index)?;
        if slots.iter().all(|&slot| file.intact[slot]) {
            return Ok(());
        }
        let path = [&file.names.data, &file.names.resource][slot];
        Err(Error::edit(
            EditErrorKind::UnsupportedMember,
            path,
            "this file fails the checksum of its record",
        ))
    }
}

fn allowance(len: usize) -> u64 {
    OutputBudget::for_input(len, BUDGET_RATIO).remaining()
}

// Folder paths leading to `path`, outermost first.
fn parents(path: &str) -> impl Iterator<Item = &str> {
    path.match_indices('/').map(|(end, _)| &path[..end])
}

fn last_name(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, name)| name)
}

fn encode_name(name: &str) -> Result<Vec<u8>> {
    encode_mac_roman(name)
        .filter(|raw| {
            (1..=MAX_NAME).contains(&raw.len())
                && !name.eq_ignore_ascii_case("..namedfork")
                && sanitize_path_component(name) == name
        })
        .ok_or_else(|| {
            Error::edit(
                EditErrorKind::InvalidPath,
                name,
                "expected a name of 1 to 31 Mac Roman characters",
            )
        })
}

// The sums that records hold for a part of their body.
#[derive(Default)]
struct Sums {
    sum: u16,
    xor: u8,
}

impl Write for Sums {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.sum = self.sum.wrapping_add(sum16(bytes));
        self.xor ^= xor8(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn sums(payload: &Payload<'_>) -> Result<Sums> {
    let mut sums = Sums::default();
    payload.write_to(&mut sums)?;
    Ok(sums)
}

// A folder or file to write.
enum Item<'a> {
    Old(usize),
    NewFolder { name: &'a str, children: Vec<usize> },
    NewFile { path: &'a str, forks: [&'a [u8]; 2] },
}

// What the records add up to, behind the archive header.
struct Output<'o> {
    out: &'o mut dyn Write,
    at: usize,
    files: usize,
    folders: usize,
    next_id: u32,
    plain: u64,
    cost: u64,
    table: Vec<u8>,
    // The last record of `DDAR`.
    last: Vec<u8>,
}

impl Output<'_> {
    fn put(&mut self, bytes: &[u8]) -> Result<()> {
        self.out.write_all(bytes)?;
        self.at += bytes.len();
        Ok(())
    }

    fn put_payload(&mut self, payload: &Payload<'_>) -> Result<()> {
        payload.write_to(self.out)?;
        self.at += payload.len();
        Ok(())
    }
}

// The file header, its forks and the copy behind them.
struct Compressed<'a> {
    header: FileHeader,
    forks: [Packed<'a>; 2],
    copy: Option<FileHeader>,
    // The Finder flags that a reader showed before.
    shown: u16,
}

enum Packed<'a> {
    Same(Payload<'a>),
    New(Vec<u8>),
}

impl Packed<'_> {
    fn payload(&self) -> Payload<'_> {
        match self {
            Self::Same(payload) => payload.clone(),
            Self::New(bytes) => Payload::Slice(bytes),
        }
    }
}

impl Compressed<'_> {
    fn parts(&self) -> [Payload<'_>; 4] {
        let copy = self.copy.as_ref().map_or(&[][..], |copy| copy);
        let [data, resource] = &self.forks;
        [
            Payload::Slice(&self.header),
            data.payload(),
            resource.payload(),
            Payload::Slice(copy),
        ]
    }

    fn len(&self) -> usize {
        self.parts().iter().map(Payload::len).sum()
    }
}

// What a file is made of: its header and forks, and what they become.
struct Source<'a> {
    header: FileHeader,
    // Where the file header was and will be. Some indexes of methods 6 and 9
    // count from the start of the archive (10.5).
    moves: (usize, usize),
    // For a new file: whether its indexes do.
    is_absolute: bool,
    // Where the forks are now; none for a new file.
    old: Option<(&'a File, &'a [u8])>,
    copy: Option<&'a [u8]>,
    new: [Option<Payload<'a>>; 2],
}

fn compress<'a>(source: Source<'a>, attributes: &FileAttributes) -> Result<Compressed<'a>> {
    let Source {
        mut header,
        moves: (old_place, place),
        is_absolute,
        old,
        copy,
        new,
    } = source;
    let too_long = || limit_error("DiskDoubler fork size");
    // Old versions store no checksum.
    let is_unsealed =
        old.is_some() && header[82..84] == [0, 0] && !has_crc(&header, FILE_HEADER_CRC);
    let old_flags = be16(&header, 40).unwrap_or(0);
    let copy_flags = copy.and_then(|copy| copied_flags(&header, copy));
    let is_copy_unsealed = old.is_some()
        && copy.is_some_and(|copy| copy[82..84] == [0, 0] && !has_crc(copy, FILE_HEADER_CRC));
    let old_forks = [0, 1].map(|slot| stored_fork(&header, slot));
    let packed = |slot: usize| match old {
        Some((file, bytes)) => &bytes[file.forks[slot].1.clone()],
        None => &[][..],
    };
    let has_absolute = [0, 1].map(|slot| match old {
        Some((file, _)) => is_absolute_index(file, slot, old_place, packed(slot)),
        None => is_absolute,
    });
    let mut base = FILE_HEADER_LEN;
    let mut old_base = FILE_HEADER_LEN;
    let mut forks = Vec::with_capacity(2);
    for (slot, new) in new.into_iter().enumerate() {
        let kept = packed(slot);
        let result = if let Some(plain) = new {
            let mut fork = old_forks[slot];
            fork.unpacked_len = u32::try_from(plain.len()).map_err(|_| too_long())?;
            let mut variant = Variant::of(&fork, kept);
            let mut is_absolute = has_absolute[slot];
            if old_forks[slot].unpacked_len == 0 {
                // The method of an empty fork may be left at 0.
                fork.delta = 0;
                let other = old_forks[1 - slot];
                fork.method = [fork.method, other.method]
                    .into_iter()
                    .find(|&method| method > 0 && can_pack(method))
                    .unwrap_or(0);
                if other.method == fork.method && other.unpacked_len > 0 {
                    variant = Variant::of(&other, packed(1 - slot));
                    is_absolute = has_absolute[1 - slot];
                }
            }
            let bytes = if plain.len() == 0 {
                fork.checksum = 0;
                fork.delta = 0;
                if fork.second_checksum.is_some() {
                    fork.second_checksum = Some(0);
                }
                Packed::New(Vec::new())
            } else if fork.method == 0 && fork.delta == 0 && fork.second_checksum.is_none() {
                fork.checksum = 0;
                Packed::Same(plain)
            } else {
                let plain_bytes = plain.bytes()?;
                let start = base + if is_absolute { place } else { 0 };
                let packed = encode::pack(&plain_bytes, &mut fork, variant, start)?;
                if old.is_none() && packed.len() >= plain.len() {
                    fork.method = 0;
                    fork.checksum = 0;
                    drop(plain_bytes);
                    Packed::Same(plain)
                } else {
                    Packed::New(packed)
                }
            };
            header[20 + slot] = fork.method | (u8::from(fork.delta != 0) << 7);
            put32(&mut header, 4 + 8 * slot, plain_len(&fork))?;
            put32(&mut header, 8 + 8 * slot, bytes.payload().len())?;
            put16(&mut header, 48 + 2 * slot, fork.checksum);
            put16(&mut header, 54 + 2 * slot, fork.delta);
            if let Some(checksum) = fork.second_checksum {
                put16(&mut header, 78 + 2 * slot, checksum);
            }
            bytes
        } else {
            let (from, to) = if has_absolute[slot] {
                (old_place + old_base, place + base)
            } else {
                (old_base, base)
            };
            let moved = (from != to)
                .then(|| encode::moved(&old_forks[slot], kept, from, to))
                .flatten();
            moved.map_or(Packed::Same(Payload::Slice(kept)), Packed::New)
        };
        base += result.payload().len();
        old_base += kept.len();
        forks.push(result);
    }

    // `unar` runs the method of a file without any data, and fails.
    if old.is_none() && header[4..8] == [0; 4] && header[12..16] == [0; 4] {
        header[20..22].fill(0);
    }

    let codes = FileAttributes {
        finder_flags: None,
        ..attributes.clone()
    };
    FILE_FIELDS.patch(&mut header, &codes)?;
    let shown = copy_flags.unwrap_or(old_flags);
    let mut copied = header;
    put16(&mut copied, 40, shown);
    for header in [&mut header, &mut copied] {
        patch_flags(header, 40, shown, attributes.finder_flags);
        seal(header, FILE_HEADER_CRC);
    }
    if is_unsealed {
        header[82..84].fill(0);
    }
    if is_copy_unsealed {
        copied[82..84].fill(0);
    }
    let mut forks = forks.into_iter();
    let forks = [forks.next(), forks.next()].map(|fork| fork.unwrap_or(Packed::New(Vec::new())));
    Ok(Compressed {
        header,
        forks,
        copy: copy.map(|_| copied),
        shown,
    })
}

// Whether the index of a fork counts from the start of the archive, with the
// file header at `at`.
fn is_absolute_index(file: &File, slot: usize, at: usize, packed: &[u8]) -> bool {
    let (fork, range) = &file.forks[slot];
    at != 0 && encode::moved(fork, packed, range.start, range.start).is_some()
}

const fn plain_len(fork: &Fork) -> usize {
    fork.unpacked_len as usize
}

struct Changes<'a> {
    bytes: &'a [u8],
    changes: &'a BTreeMap<usize, Payload<'a>>,
    deleted: &'a BTreeSet<usize>,
}

impl Editor {
    // The first of the members of a node.
    fn member_of(&self, node: usize) -> Option<usize> {
        // Members have the order of the nodes.
        let at = self.members.partition_point(|&(other, _)| other < node);
        (self.members.get(at)?.0 == node).then_some(at)
    }

    fn is_deleted(&self, node: usize, deleted: &BTreeSet<usize>) -> bool {
        self.member_of(node)
            .is_some_and(|member| deleted.contains(&member))
    }

    // New contents of an old file; `None` for a fork that stays.
    fn new_forks<'a>(&self, node: usize, edit: &Changes<'a>) -> [Option<Payload<'a>>; 2] {
        let Some(first) = self.member_of(node) else {
            return [None, None];
        };
        [first, first + 1].map(|member| {
            let gone = edit
                .deleted
                .contains(&member)
                .then_some(Payload::Slice(&[]));
            edit.changes.get(&member).cloned().or(gone)
        })
    }

    // The record of a file that stays as it is, to be written at `place`. Only
    // indexes that count from the start of the archive differ.
    fn copied<'a>(&self, file: &File, bytes: &'a [u8], place: usize) -> Result<Cow<'a, [u8]>> {
        let start = file.record.start;
        let mut record = Cow::Borrowed(&bytes[file.record.clone()]);
        let (Some(header), true) = (file.header, file.intact == [true; 2]) else {
            return Ok(record);
        };
        if place == start {
            return Ok(record);
        }
        for (slot, (fork, range)) in file.forks.iter().enumerate() {
            let packed = &bytes[range.clone()];
            if !is_absolute_index(file, slot, header, packed) {
                continue;
            }
            let at = range.start - start;
            if let Some(moved) = encode::moved(fork, packed, range.start, place + at) {
                record.to_mut()[at..at + moved.len()].copy_from_slice(&moved);
            }
        }
        if let (Cow::Owned(record), Layout::Ddar) = (&mut record, self.layout) {
            let sum = sum16(&record[DDAR_RECORD_LEN..]);
            put16(record, 118, sum);
            seal(record, DDAR_RECORD_LEN - 2);
        }
        Ok(record)
    }

    fn rewrite<'a>(
        &self,
        file: &'a File,
        at: usize,
        place: usize,
        edit: &'a Changes<'a>,
        new: [Option<Payload<'a>>; 2],
        attributes: &FileAttributes,
    ) -> Result<Compressed<'a>> {
        let mut header = [0; FILE_HEADER_LEN];
        header.copy_from_slice(&edit.bytes[at..at + FILE_HEADER_LEN]);
        let behind = match self.layout {
            Layout::Single => &edit.bytes[self.tail.clone()],
            _ => &edit.bytes[file.forks[1].1.end..file.record.end],
        };
        let copy = behind
            .get(..FILE_HEADER_LEN)
            .filter(|copy| copy[..40] == header[..40] && copy[42..82] == header[42..82]);
        if copy.is_none() && self.layout != Layout::Single && !behind.is_empty() {
            return Err(Error::unsupported(
                "DiskDoubler file with unknown bytes behind it",
            ));
        }
        let source = Source {
            header,
            moves: (at, place),
            is_absolute: false,
            old: Some((file, edit.bytes)),
            copy,
            new,
        };
        compress(source, attributes)
    }

    fn encode(
        &self,
        bytes: &[u8],
        changes: &BTreeMap<usize, Payload<'_>>,
        additions: &[(String, Vec<u8>)],
        deleted: &BTreeSet<usize>,
        mut edits: AttributeEdits,
        out: &mut dyn Write,
    ) -> Result<()> {
        let edit = Changes {
            bytes,
            changes,
            deleted,
        };
        if self.layout == Layout::Single {
            return self.encode_single(&edit, edits, out);
        }
        let mut items: Vec<_> = (0..self.nodes.len()).map(Item::Old).collect();
        // Of the folders that are there, with new entries last.
        let mut children: Vec<Vec<usize>> = self
            .nodes
            .iter()
            .map(|node| match node {
                Node::Folder(folder) => {
                    let mut children = folder.children.clone();
                    children.retain(|&child| !self.is_deleted(child, deleted));
                    children
                }
                Node::File(_) => Vec::new(),
            })
            .collect();
        let _charge = self.place(additions, &mut items, &mut children)?;

        let header_len = match self.layout {
            Layout::Dda2 => DDA2_HEADER_LEN,
            _ => DDAR_HEADER_LEN,
        };
        let mut spool = tempfile::spooled_tempfile(64 * 1024);
        let mut header = bytes[..header_len].to_vec();
        let mut left = self.limit.saturating_sub(header_len as u64);
        with_output_limit(&mut spool, &mut left, |writer| {
            let mut output = Output {
                out: writer,
                at: header_len,
                files: 0,
                folders: 0,
                next_id: self.next_id,
                plain: 0,
                cost: 0,
                table: Vec::new(),
                last: Vec::new(),
            };
            let mut writer = Writer {
                editor: self,
                edit: &edit,
                items: &items,
                children: &children,
                edits: &mut edits,
                output: &mut output,
            };
            if self.layout == Layout::Dda2 {
                writer.item(ROOT, DDA2_ROOT, "")?;
                let end = writer.output.at;
                writer.output.put_end()?;
                put16(&mut header, 8, count16(output.files)?);
                put16(&mut header, 10, count16(output.folders - 1)?);
                header[12..16].copy_from_slice(&output.next_id.to_be_bytes());
                let plain = usize::try_from(output.plain).unwrap_or(usize::MAX);
                put32(&mut header, 28, plain)?;
                put32(&mut header, 36, output.at)?;
                put32(&mut header, 40, end)?;
            } else {
                for &child in &children[ROOT] {
                    writer.item(child, 0, "")?;
                }
                put16(&mut header, 6, count16(output.files)?);
                put32(&mut header, 8, output.at)?;
            }
            seal(&mut header, header_len - 2);
            self.check_cost(output.cost, output.at + self.tail.len())
        })?;
        edits.finish()?;
        out.write_all(&header)?;
        spool.rewind()?;
        io::copy(&mut spool, out)?;
        out.write_all(&bytes[self.tail.clone()])?;
        Ok(())
    }

    // An archive that the reader could not afford before may stay so.
    fn check_cost(&self, cost: u64, len: usize) -> Result<()> {
        if self.is_readable && cost > allowance(len) {
            return Err(limit_error("decoded DiskDoubler archive"));
        }
        Ok(())
    }

    fn encode_single(
        &self,
        edit: &Changes<'_>,
        mut edits: AttributeEdits,
        out: &mut dyn Write,
    ) -> Result<()> {
        const FILE: usize = 1;
        let Some(Node::File(file)) = self.nodes.get(FILE) else {
            return Err(damaged("no file"));
        };
        let attributes = edits.take(self, &file.names.data).unwrap_or_default();
        edits.finish()?;
        let new = self.new_forks(FILE, edit);
        let plain: u64 = (0..2)
            .map(|slot| match &new[slot] {
                Some(new) => new.len() as u64,
                None => u64::from(file.forks[slot].0.unpacked_len),
            })
            .sum();
        let packed = self.rewrite(file, 0, 0, edit, new, &attributes)?;
        for part in packed.parts() {
            part.write_to(out)?;
        }
        let copy_len = packed.copy.map_or(0, |copy| copy.len());
        let rest = &edit.bytes[self.tail.start + copy_len..];
        out.write_all(rest)?;
        self.check_cost(
            plain + path_cost(&file.names.data),
            packed.len() + rest.len(),
        )
    }

    // Puts new files and the missing folders on the way to them into the tree.
    fn place<'a>(
        &self,
        additions: &'a [(String, Vec<u8>)],
        items: &mut Vec<Item<'a>>,
        children: &mut [Vec<usize>],
    ) -> Result<Budget> {
        let resources: BTreeMap<_, _> = additions
            .iter()
            .filter_map(|(path, data)| Some((path.strip_suffix(RESOURCE_SUFFIX)?, data)))
            .map(|(owner, data)| (self.key(owner), data.as_slice()))
            .collect();
        let mut created: BTreeMap<String, usize> = BTreeMap::new();
        // Without folders staged on their own, which the transaction counts.
        let (mut implied, mut names) = (0usize, 0usize);
        for (path, data) in additions {
            if path.ends_with(RESOURCE_SUFFIX) {
                continue;
            }
            let mut parent = ROOT;
            for folder in parents(path) {
                let key = folder.to_lowercase();
                if let Some(&node) = self.folders.get(&key).or_else(|| created.get(&key)) {
                    parent = node;
                    continue;
                }
                implied += 1;
                names += folder.len();
                let node = items.len();
                items.push(Item::NewFolder {
                    name: last_name(folder),
                    children: Vec::new(),
                });
                created.insert(key, node);
                add_child(items, children, parent, node);
                parent = node;
            }
            if let Some(folder) = path.strip_suffix('/') {
                implied = implied.saturating_sub(1);
                names = names.saturating_sub(folder.len());
                continue;
            }
            let resource = resources.get(&self.key(path)).copied().unwrap_or_default();
            let node = items.len();
            items.push(Item::NewFile {
                path,
                forks: [data, resource],
            });
            add_child(items, children, parent, node);
        }
        let mut charge = self.budget.child();
        charge.charge(implied, names, 0)?;
        Ok(charge)
    }
}

fn add_child(items: &mut [Item<'_>], old: &mut [Vec<usize>], parent: usize, child: usize) {
    if let Item::NewFolder { children, .. } = &mut items[parent] {
        children.push(child);
    } else {
        old[parent].push(child);
    }
}

impl Output<'_> {
    // Section 5.3.
    fn put_end(&mut self) -> Result<()> {
        let mut record = [0; DDA2_END_LEN];
        record[..8].copy_from_slice(b"DDA2\xBB\xBB\xBE\xCD");
        put32(&mut record, 8, self.table.len())?;
        put16(&mut record, 12, crc16::xmodem(&self.table));
        self.put(&record)?;
        let table = std::mem::take(&mut self.table);
        self.put(&table)
    }
}

struct Writer<'w, 'a, 'o> {
    editor: &'w Editor,
    edit: &'w Changes<'a>,
    items: &'w [Item<'a>],
    children: &'w [Vec<usize>],
    edits: &'w mut AttributeEdits,
    output: &'w mut Output<'o>,
}

impl<'a> Writer<'_, 'a, '_> {
    // `parent` is the number of the folder in `DDA2`.
    fn item(&mut self, item: usize, parent: u32, parent_path: &str) -> Result<()> {
        let items = self.items;
        match &items[item] {
            Item::Old(node) => match &self.editor.nodes[*node] {
                Node::Folder(folder) => self.old_folder(folder, *node),
                Node::File(file) => {
                    self.begin_file(&file.names.data);
                    self.old_file(*node, file)
                }
            },
            Item::NewFolder { name, children } => {
                self.new_folder(name, children, parent, parent_path)
            }
            Item::NewFile { path, forks } => {
                self.begin_file(&join(parent_path, last_name(path)));
                self.new_file(path, *forks, parent)
            }
        }
    }

    fn begin_file(&mut self, path: &str) {
        self.output.files += 1;
        self.output.cost += path_cost(path);
        put_place(&mut self.output.table, self.output.at);
    }

    fn begin_folder(&mut self, id: u32, path: &str) {
        let output = &mut *self.output;
        output.folders += 1;
        output.cost += path_cost(path) + path.len() as u64;
        output
            .table
            .extend_from_slice(&(id | (1 << 31)).to_be_bytes());
        put_place(&mut output.table, output.at);
    }

    // Counts the unpacked forks.
    fn charge(&mut self, lens: [u64; 2]) {
        let len = lens[0] + lens[1];
        self.output.plain += len;
        self.output.cost += len;
    }

    fn put_record(&mut self, record: &[u8]) -> Result<()> {
        self.output.last = record.to_vec();
        self.output.put(record)
    }

    fn old_folder(&mut self, folder: &Folder, node: usize) -> Result<()> {
        let bytes = self.edit.bytes;
        self.begin_folder(folder.id, &folder.path);
        self.put_record(&bytes[folder.record.clone()])?;
        let children = self.children;
        for &child in &children[node] {
            self.item(child, folder.id, &folder.path)?;
        }
        let end = &bytes[folder.end.clone()];
        self.end_folder((!folder.repeats).then_some(end))
    }

    fn end_folder(&mut self, end: Option<&[u8]>) -> Result<()> {
        if self.editor.layout == Layout::Dda2 {
            self.output.table.extend_from_slice(&[0; 4]);
            return Ok(());
        }
        let end = end.map_or_else(|| folder_end(&self.output.last), <[u8]>::to_vec);
        self.put_record(&end)
    }

    fn new_folder(
        &mut self,
        name: &str,
        children: &[usize],
        parent: u32,
        parent_path: &str,
    ) -> Result<()> {
        let path = join(parent_path, name);
        let id = self.output.next_id;
        self.begin_folder(id, &path);
        let name = encode_name(name)?;
        if self.editor.layout == Layout::Dda2 {
            self.output.next_id = id
                .checked_add(1)
                .filter(|&next| next < 1 << 31)
                .ok_or_else(|| limit_error("number of folders in a DiskDoubler archive"))?;
            let mut record = dda2_record(0x8000, &name, parent, DDA2_FOLDER_LEN)?;
            record.resize(DDA2_FOLDER_LEN, 0);
            record[62..66].copy_from_slice(&id.to_be_bytes());
            seal(&mut record, DDA2_FOLDER_LEN - 2);
            self.put_record(&record)?;
        } else {
            let mut record = ddar_record(&name);
            record[72] = 1;
            seal(&mut record, DDAR_RECORD_LEN - 2);
            self.put_record(&record)?;
        }
        for &child in children {
            self.item(child, id, &path)?;
        }
        self.end_folder(None)
    }

    fn old_file(&mut self, node: usize, file: &File) -> Result<()> {
        let bytes = self.edit.bytes;
        let new = self.editor.new_forks(node, self.edit);
        self.charge([0, 1].map(|slot| match &new[slot] {
            Some(new) => new.len() as u64,
            None => u64::from(file.forks[slot].0.unpacked_len),
        }));
        let attributes = self.edits.take(self.editor, &file.names.data);
        let is_archive = self.editor.layout == Layout::Ddar;
        if attributes.is_none() && new.iter().all(Option::is_none) {
            let record = self.editor.copied(file, bytes, self.output.at)?;
            if is_archive {
                self.output.last = record[..DDAR_RECORD_LEN].to_vec();
            }
            return self.output.put(&record);
        }
        let attributes = attributes.unwrap_or_default();
        if let Some(at) = file.header {
            let place = self.output.at + at - file.record.start;
            let rewritten = self
                .editor
                .rewrite(file, at, place, self.edit, new, &attributes);
            let packed = rewritten?;
            let mut record = bytes[file.record.start..at].to_vec();
            if is_archive {
                DDAR_FIELDS.patch_dates(&mut record, &attributes)?;
                patch_flags(&mut record, 98, packed.shown, attributes.finder_flags);
            }
            return self.put_compressed(record, &packed);
        }
        self.put_plain(file, new, &attributes)
    }

    // `record` lacks the length and checksums.
    fn put_compressed(&mut self, mut record: Vec<u8>, packed: &Compressed<'_>) -> Result<()> {
        let parts = packed.parts();
        if self.editor.layout == Layout::Ddar {
            put32(&mut record, 74, packed.len())?;
            let mut sum = Sums::default();
            for part in &parts {
                part.write_to(&mut sum)?;
            }
            put16(&mut record, 118, sum.sum);
            seal(&mut record, DDAR_RECORD_LEN - 2);
        } else {
            put32(&mut record, 42, DDA2_FILE + packed.len())?;
            seal(&mut record, DDA2_FILE - 2);
        }
        self.put_record(&record)?;
        for part in &parts {
            self.output.put_payload(part)?;
        }
        Ok(())
    }

    fn put_plain(
        &mut self,
        file: &File,
        new: [Option<Payload<'a>>; 2],
        attributes: &FileAttributes,
    ) -> Result<()> {
        let bytes = self.edit.bytes;
        let mut record = bytes[file.record.start..file.forks[0].1.start].to_vec();
        let is_archive = self.editor.layout == Layout::Ddar;
        let (fields, len_at) = if is_archive {
            (DDAR_FIELDS, 74)
        } else {
            (DDA2_FIELDS, 78)
        };
        fields.patch(&mut record, attributes)?;
        for (slot, new) in new.iter().enumerate() {
            let Some(new) = new else { continue };
            put32(&mut record, len_at + 4 * slot, new.len())?;
            let sums = sums(new)?;
            if is_archive {
                put16(&mut record, 118 + 2 * slot, sums.sum);
            } else {
                record[86 + slot] = sums.xor;
            }
        }
        let mut slot = 0;
        let forks = new.map(|new| {
            let old = file.forks[slot].1.clone();
            slot += 1;
            new.unwrap_or(Payload::Slice(&bytes[old]))
        });
        if is_archive {
            if forks[1].len() == 0 && record[94..98] == *b"DDAP" {
                let body = forks[0].bytes()?;
                if is_compressed(&record, &body) {
                    return Err(Error::edit(
                        EditErrorKind::UnsupportedMember,
                        &file.names.data,
                        "this archive stores the file as it is, and would take it for one of its own compressed files",
                    ));
                }
            }
        } else {
            let len = forks[0].len().checked_add(forks[1].len());
            let len = len.and_then(|len| len.checked_add(DDA2_PLAIN_LEN));
            put32(&mut record, 42, len.unwrap_or(usize::MAX))?;
        }
        let crc_at = record.len() - 2;
        seal(&mut record, crc_at);
        self.put_record(&record)?;
        for fork in &forks {
            self.output.put_payload(fork)?;
        }
        Ok(())
    }

    fn new_file(&mut self, path: &str, forks: [&[u8]; 2], parent: u32) -> Result<()> {
        self.charge(forks.map(|fork| fork.len() as u64));
        let attributes = self.edits.take(self.editor, path).unwrap_or_default();
        let fresh = self.editor.fresh;
        let record_len = match self.editor.layout {
            Layout::Dda2 => DDA2_FILE,
            _ => DDAR_RECORD_LEN,
        };
        let source = Source {
            header: fresh.header,
            moves: (0, self.output.at + record_len),
            is_absolute: fresh.is_absolute,
            old: None,
            copy: fresh.has_copy.then_some(&fresh.header[..]),
            new: forks.map(|fork| Some(Payload::Slice(fork))),
        };
        let packed = compress(source, &attributes)?;
        let name = encode_name(last_name(path))?;
        let record = if self.editor.layout == Layout::Ddar {
            let mut record = ddar_record(&name);
            record[90..94].copy_from_slice(&fresh.type_code);
            record[94..98].copy_from_slice(b"DDAP");
            DDAR_FIELDS.patch_dates(&mut record, &attributes)?;
            patch_flags(&mut record, 98, 0, attributes.finder_flags);
            record
        } else {
            let mut record = dda2_record(0x4000, &name, parent, 0)?;
            record.resize(DDA2_FILE, 0);
            record
        };
        self.put_compressed(record, &packed)
    }
}

fn ddar_record(name: &[u8]) -> Vec<u8> {
    let mut record = vec![0; DDAR_RECORD_LEN];
    record[..4].copy_from_slice(b"DDAR");
    record[8] = name.len() as u8;
    record[9..9 + name.len()].copy_from_slice(name);
    record
}

// The fields that all records have.
fn dda2_record(kind: u16, name: &[u8], parent: u32, len: usize) -> Result<Vec<u8>> {
    let mut record = vec![0; 54];
    record[..4].copy_from_slice(b"DDA2");
    put16(&mut record, 4, kind);
    record[6] = name.len() as u8;
    record[7..7 + name.len()].copy_from_slice(name);
    record[38..42].copy_from_slice(&parent.to_be_bytes());
    put32(&mut record, 42, len)?;
    Ok(record)
}

impl ArchiveEditor for Editor {
    fn has_resource_forks(&self) -> bool {
        true
    }
    fn key(&self, path: &str) -> String {
        path.to_lowercase()
    }
    fn members(&self) -> Box<dyn Iterator<Item = MemberName<'_>> + '_> {
        Box::new(self.members.iter().map(|&(node, slot)| {
            let (path, addressable) = match &self.nodes[node] {
                Node::Folder(folder) => (&folder.path, folder.addressable),
                Node::File(file) if slot == Some(1) => (&file.names.resource, file.addressable),
                Node::File(file) => (&file.names.data, file.addressable),
            };
            MemberName {
                path,
                alternate: None,
                directory: slot.is_none(),
                lossless: addressable,
            }
        }))
    }
    fn validate_add(&self, path: &str) -> Result<()> {
        if self.layout == Layout::Single {
            return Err(Error::edit(
                EditErrorKind::UnsupportedMember,
                path,
                "a file compressed by DiskDoubler holds exactly one file",
            ));
        }
        let file = path.strip_suffix(RESOURCE_SUFFIX).unwrap_or(path);
        let (mut count, mut names) = (1, path.len());
        for folder in self.missing_folders(file) {
            encode_name(last_name(folder))?;
            if !self.staged.contains(&folder.to_lowercase()) {
                count += 1;
                names += folder.len();
            }
        }
        encode_name(last_name(file))?;
        if file.matches('/').count() > MAX_FOLDER_DEPTH {
            return Err(limit_error("depth of DiskDoubler folders"));
        }
        // `write` checks the totals of the transaction.
        self.budget.child().charge(count, names, 0)
    }
    fn validate_add_directory(&self, path: &str) -> Result<()> {
        check_no_fork(path)?;
        if path.matches('/').count() >= MAX_FOLDER_DEPTH {
            return Err(limit_error("depth of DiskDoubler folders"));
        }
        Ok(())
    }
    fn directory_staged(&mut self, path: &str) {
        self.staged.insert(path.to_lowercase());
    }
    fn can_delete_directory(&self, _: usize) -> Result<()> {
        Ok(())
    }
    fn allows_fork_add(&self) -> bool {
        true
    }
    fn check_attributes(
        &self,
        _: &[u8],
        _: Option<usize>,
        attributes: &FileAttributes,
    ) -> Result<FileAttributes> {
        for time in attributes.modified.iter().chain(&attributes.created) {
            let stored = u32::from_be_bytes(fields::mac(*time, true)?);
            if stored < EARLIEST_FILE_TIME {
                return Err(unsupported(
                    "readers take a DiskDoubler time before 1984 for a clock that was not set",
                ));
            }
        }
        fields::check_mac(attributes, true)
    }
    fn can_set_attributes(&self, index: usize) -> Result<()> {
        let (file, _) = self.file(index)?;
        match file.header {
            Some(_) => self.can_rewrite(index, &[0, 1]),
            // Each fork has its own checksum, which stays.
            None => Ok(()),
        }
    }
    fn can_delete(&self, index: usize) -> Result<()> {
        let (file, slot) = self.file(index)?;
        if slot == 1 {
            return self.can_set_attributes(index);
        }
        if self.layout == Layout::Single {
            return Err(Error::edit(
                EditErrorKind::UnsupportedMember,
                &file.names.data,
                "a file compressed by DiskDoubler holds exactly one file",
            ));
        }
        Ok(())
    }
    fn delete_covers(&self, index: usize) -> Option<usize> {
        (self.members[index].1 == Some(0)).then_some(index + 1)
    }
    fn can_replace(&self, index: usize) -> Result<()> {
        self.can_set_attributes(index)?;
        let (file, slot) = self.file(index)?;
        let fork = &file.forks[slot].0;
        if fork.unpacked_len == 0 || can_pack(fork.method) && fork.delta <= 2 {
            return Ok(());
        }
        let path = [&file.names.data, &file.names.resource][slot];
        Err(Error::edit(
            EditErrorKind::UnsupportedMember,
            path,
            format!("cannot write forks with DiskDoubler method {}", fork.method),
        ))
    }
    fn member(&self, bytes: &[u8], index: usize, limit: u64) -> Result<MemberData> {
        let (file, slot) = self.file(index)?;
        self.can_rewrite(index, &[slot])?;
        let (fork, range) = &file.forks[slot];
        let len = plain_len(fork);
        if len == 0 {
            return Ok(MemberData::Range(range.start..range.start));
        }
        if fork.method == 0 && fork.delta == 0 && fork.second_checksum.is_none() {
            if len > range.len() {
                return Err(damaged("a fork is cut off"));
            }
            return Ok(MemberData::Range(range.start..range.start + len));
        }
        if len as u64 > limit {
            return Err(limit_error("decoded DiskDoubler fork"));
        }
        let plain = fork.unpack(&bytes[range.clone()]);
        plain.map(MemberData::Owned).map_err(damaged)
    }
    // A header is part of what the checksum of its record covers.
    fn patches_while_writing(&self) -> bool {
        true
    }
    fn write_patched(
        &self,
        bytes: &[u8],
        changes: &BTreeMap<usize, Payload<'_>>,
        additions: &[(String, Vec<u8>)],
        deleted: &BTreeSet<usize>,
        edits: AttributeEdits,
        out: &mut dyn Write,
    ) -> Result<()> {
        self.encode(bytes, changes, additions, deleted, edits, out)
    }
    fn write(
        &self,
        bytes: &[u8],
        changes: &BTreeMap<usize, Payload<'_>>,
        additions: &[(String, Vec<u8>)],
        deleted: &BTreeSet<usize>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let edits = AttributeEdits::default();
        self.encode(bytes, changes, additions, deleted, edits, out)
    }
}
