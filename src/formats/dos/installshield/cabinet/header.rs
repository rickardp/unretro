// Directory data: the header file, and the headers of volumes.

use crate::compat::{FastMap, String, Vec, format, vec};
use crate::sanitize_path_component;

const SIGNATURE: [u8; 4] = *b"ISc(";
// The only version whose file records hold no MD5.
// Records of 5.0 (0x01000004) and 5.1 (0x01005100) have no MD5.
const FIRST_VERSION_WITH_MD5: u32 = 0x0100_5200;

const FLAG_INVALID: u16 = 8;
const LINK_PREVIOUS: u8 = 1;

const BUCKETS: u64 = 71;
const BUCKETS_AT: u64 = 0x3E;
const NODE_SIZE: usize = 12;
const V6_RECORD_SIZE: u64 = 0x57;

const MAX_HEADER_SIZE: u64 = 64 * 1024 * 1024;
const MAX_NAME_LEN: usize = 4096;
// Records may share strings, so names are bounded on their own.
const MAX_NAME_BYTES: usize = 64 * 1024 * 1024;

const WINDOWS_1252: [u16; 32] = [
    0x20AC, 0x0081, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021, 0x02C6, 0x2030, 0x0160, 0x2039,
    0x0152, 0x008D, 0x017D, 0x008F, 0x0090, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014,
    0x02DC, 0x2122, 0x0161, 0x203A, 0x0153, 0x009D, 0x017E, 0x0178,
];

fn bytes<const N: usize>(data: &[u8], at: u64) -> Option<[u8; N]> {
    let rest = data.get(usize::try_from(at).ok()?..)?;
    rest.first_chunk::<N>().copied()
}

fn le16(data: &[u8], at: u64) -> Option<u16> {
    bytes(data, at).map(u16::from_le_bytes)
}

fn le32(data: &[u8], at: u64) -> Option<u32> {
    bytes(data, at).map(u32::from_le_bytes)
}

fn le64(data: &[u8], at: u64) -> Option<u64> {
    bytes(data, at).map(u64::from_le_bytes)
}

// Fields that start every header file and every volume.
#[derive(Clone, Copy)]
pub(super) struct CommonHeader {
    pub version: u32,
    pub major: u32,
    flags: u32,
    descriptor: u64,
    pub has_descriptor: bool,
}

impl CommonHeader {
    pub(super) fn read(data: &[u8]) -> Option<Self> {
        if !data.starts_with(&SIGNATURE) {
            return None;
        }
        let version = le32(data, 4)?;
        Some(Self {
            version,
            major: major_version(version)?,
            flags: le32(data, 8)?,
            descriptor: u64::from(le32(data, 0x0C)?),
            has_descriptor: le32(data, 0x10)? != 0,
        })
    }
}

pub(super) fn major_version(word: u32) -> Option<u32> {
    let decimal = (word & 0xFFFF) / 100;
    let major = match word >> 24 {
        1 => (word >> 12) & 0xF,
        2 | 4 => decimal,
        _ => return (5..=99).contains(&decimal).then_some(decimal),
    };
    match major {
        0 => Some(5),
        1..=4 => None,
        _ => Some(major),
    }
}

// Offset and stored size of the piece of a split member in one volume.
#[derive(Clone, Copy)]
pub(super) struct Part {
    pub offset: u64,
    pub size: u64,
}

#[derive(Clone, Copy)]
pub(super) struct VolumeHeader {
    flags: u32,
    first_index: u32,
    last_index: u32,
    first_part: Part,
    last_part: Part,
}

impl VolumeHeader {
    // `major` is that of the set, which decides the layout.
    pub(super) fn read(data: &[u8], major: u32) -> Option<Self> {
        let common = CommonHeader::read(data)?;
        let part = |v5: u64, v6: u64| {
            Some(if major == 5 {
                Part {
                    offset: u64::from(le32(data, v5)?),
                    size: u64::from(le32(data, v5 + 8)?),
                }
            } else {
                Part {
                    offset: le64(data, v6)?,
                    size: le64(data, v6 + 16)?,
                }
            })
        };
        Some(Self {
            flags: common.flags,
            first_index: le32(data, 0x1C)?,
            last_index: le32(data, 0x20)?,
            first_part: part(0x24, 0x24)?,
            last_part: part(0x30, 0x3C)?,
        })
    }

    pub(super) const fn covers(&self, index: u32) -> bool {
        self.first_index <= index && index <= self.last_index
    }

    // The piece of member `index` that goes on in the next volume.
    pub(super) fn continued(&self, index: u32) -> Option<Part> {
        (self.flags & 2 != 0 && self.last_index == index).then_some(self.last_part)
    }

    // The last piece of member `index`, begun in an earlier volume.
    pub(super) fn ending(&self, index: u32) -> Option<Part> {
        (self.flags & 1 != 0 && self.first_index == index).then_some(self.first_part)
    }
}

// Where the data of a member is and how it is stored.
#[derive(Clone, Copy)]
pub(super) struct Content {
    // The record that holds the data; not the member's own one for an alias.
    pub index: u32,
    // `None` in version 5, where the volumes' index ranges tell.
    pub volume: Option<u16>,
    pub flags: u16,
    pub size: u64,
    pub packed: u64,
    pub offset: u64,
    pub md5: Option<[u8; 16]>,
}

pub(super) struct Member {
    pub path: String,
    pub date: u16,
    pub time: u16,
    // `None` if the link to the data is damaged.
    pub content: Option<Content>,
}

#[derive(Default)]
pub(super) struct Notes {
    first: Option<String>,
    more: usize,
}

impl Notes {
    pub(super) fn add(&mut self, note: impl FnOnce() -> String) {
        if self.first.is_none() {
            self.first = Some(note());
        } else {
            self.more += 1;
        }
    }

    pub(super) fn message(&self) -> Option<String> {
        let first = self.first.as_ref()?;
        Some(match self.more {
            0 => first.clone(),
            more => format!("{first} (and {more} more)"),
        })
    }
}

pub(super) struct Directory {
    pub members: Vec<Member>,
    // Files kept beside the cabinet instead of inside it.
    pub external: usize,
    pub notes: Notes,
}

struct Record {
    name: u32,
    directory: u16,
    date: u16,
    time: u16,
    link: Option<u32>,
    content: Content,
}

fn md5_field(data: &[u8], at: u64) -> Option<Option<[u8; 16]>> {
    let md5 = bytes::<16>(data, at)?;
    Some((md5 != [0; 16]).then_some(md5))
}

fn read_v5_record(data: &[u8], at: u64, index: u32, has_md5: bool) -> Option<Record> {
    Some(Record {
        name: le32(data, at)?,
        directory: le16(data, at + 4)?,
        date: le16(data, at + 0x16)?,
        time: le16(data, at + 0x1A)?,
        link: None,
        content: Content {
            index,
            volume: None,
            flags: le16(data, at + 8)?,
            size: u64::from(le32(data, at + 0x0A)?),
            packed: u64::from(le32(data, at + 0x0E)?),
            offset: u64::from(le32(data, at + 0x26)?),
            md5: if has_md5 {
                md5_field(data, at + 0x2A)?
            } else {
                None
            },
        },
    })
}

fn read_v6_record(data: &[u8], at: u64, index: u32) -> Option<Record> {
    let linked = bytes::<1>(data, at + 0x54)?[0] & LINK_PREVIOUS != 0;
    let previous = le32(data, at + 0x4C)?;
    Some(Record {
        name: le32(data, at + 0x3A)?,
        directory: le16(data, at + 0x3E)?,
        date: le16(data, at + 0x44)?,
        time: le16(data, at + 0x46)?,
        link: linked.then_some(previous),
        content: Content {
            index,
            volume: Some(le16(data, at + 0x55)?),
            flags: le16(data, at)?,
            size: le64(data, at + 2)?,
            packed: le64(data, at + 0x0A)?,
            offset: le64(data, at + 0x12)?,
            md5: md5_field(data, at + 0x1A)?,
        },
    })
}

enum NameError {
    Damaged,
    OverBudget,
}

struct Names<'a> {
    data: &'a [u8],
    wide: bool,
    left: usize,
}

impl Names<'_> {
    fn read(&mut self, at: u64) -> Result<String, NameError> {
        let rest = usize::try_from(at)
            .ok()
            .and_then(|at| self.data.get(at..))
            .ok_or(NameError::Damaged)?;
        let unit = if self.wide { 2 } else { 1 };
        let len = rest
            .chunks_exact(unit)
            .take(MAX_NAME_LEN + 1)
            .position(|unit| unit.iter().all(|&byte| byte == 0));
        self.left = self
            .left
            .checked_sub(len.unwrap_or(MAX_NAME_LEN) * unit)
            .ok_or(NameError::OverBudget)?;
        let raw = &rest[..len.ok_or(NameError::Damaged)? * unit];
        Ok(if self.wide {
            let units = raw
                .chunks_exact(2)
                .map(|unit| u16::from_le_bytes([unit[0], unit[1]]));
            char::decode_utf16(units)
                .map(|unit| unit.unwrap_or(char::REPLACEMENT_CHARACTER))
                .collect()
        } else {
            decode_narrow(raw)
        })
    }
}

// The code page is not recorded; Windows-1252 maps every byte.
pub(super) fn decode_narrow(raw: &[u8]) -> String {
    if let Ok(text) = core::str::from_utf8(raw) {
        return String::from(text);
    }
    raw.iter()
        .map(|&byte| match byte {
            0x80..=0x9F => {
                char::from_u32(u32::from(WINDOWS_1252[usize::from(byte - 0x80)])).unwrap_or('_')
            }
            _ => char::from(byte),
        })
        .collect()
}

struct Group {
    name: u64,
    first: u32,
    last: u32,
}

// File groups in bucket order.
fn read_groups(data: &[u8], base: u64, major: u32, files: u32, notes: &mut Notes) -> Vec<Group> {
    let (first_at, last_at) = if major == 5 {
        (0x4C, 0x50)
    } else {
        (0x16, 0x1A)
    };
    let mut groups = Vec::new();
    let mut seen = FastMap::<u32, ()>::default();
    for bucket in 0..BUCKETS {
        let mut next = le32(data, base + BUCKETS_AT + 4 * bucket).unwrap_or(0);
        while next != 0 {
            let node = base + u64::from(next);
            if seen.len() >= data.len() / NODE_SIZE || seen.insert(next, ()).is_some() {
                notes.add(|| String::from("a list of file groups is damaged"));
                break;
            }
            let (Some(descriptor), Some(following)) = (le32(data, node + 4), le32(data, node + 8))
            else {
                notes.add(|| String::from("a list of file groups is damaged"));
                break;
            };
            next = following;
            let at = base + u64::from(descriptor);
            let group = || {
                Some(Group {
                    name: base + u64::from(le32(data, at)?),
                    first: le32(data, at + first_at)?,
                    last: le32(data, at + last_at)?,
                })
            };
            match group().filter(|group| group.first <= group.last && group.last < files) {
                Some(group) => groups.push(group),
                None => notes.add(|| String::from("a file group is damaged")),
            }
        }
    }
    groups
}

const NO_GROUP: u32 = u32::MAX;

// Index into `groups` for every file. The first group with a file keeps it.
fn assign_groups(groups: &[Group], files: usize) -> Vec<u32> {
    let mut owner = vec![NO_GROUP; files];
    // `skip[i]` leads to the first unassigned file from `i` on.
    let mut skip: Vec<u32> = (0..=files as u32).collect();
    for (number, group) in groups.iter().enumerate() {
        let mut at = group.first as usize;
        loop {
            while skip[at] as usize != at {
                skip[at] = skip[skip[at] as usize];
                at = skip[at] as usize;
            }
            if at > group.last as usize {
                break;
            }
            owner[at] = number as u32;
            skip[at] = at as u32 + 1;
        }
    }
    owner
}

// `group/directory/file`, each part of which stays inside its parent.
fn build_path(group: &str, directory: &str, file: &str) -> String {
    let mut path = String::new();
    let folders = directory.split(['\\', '/']);
    for part in core::iter::once(group)
        .chain(folders)
        .filter(|part| !part.is_empty())
    {
        path.push_str(&sanitize_path_component(part));
        path.push('/');
    }
    path.push_str(&sanitize_path_component(if file.is_empty() {
        "_"
    } else {
        file
    }));
    path
}

pub(super) fn read_directory(data: &[u8]) -> Result<Directory, &'static str> {
    const TRUNCATED: &str = "the header is truncated";

    let common = CommonHeader::read(data).ok_or("not an InstallShield cabinet")?;
    let base = common.descriptor;
    let field = |at: u64| le32(data, base + at).map(u64::from).ok_or(TRUNCATED);
    let table = base + field(0x0C)?;
    let directories = field(0x1C)?;
    let files = field(0x28)?;
    let records = table + field(0x2C)?;

    let v5 = common.major == 5;
    let has_md5 = common.version >= FIRST_VERSION_WITH_MD5;
    let v5_record_size = if has_md5 { 0x3A } else { 0x2A };
    let pointers = 4 * (directories + files);
    let end = (data.len() as u64).min(table.saturating_add(MAX_HEADER_SIZE));
    // Genuine records do not overlap, so this holds for version 5 too.
    let fits = if v5 {
        table + pointers + files * v5_record_size <= end
    } else {
        table + pointers <= end && records + files * V6_RECORD_SIZE <= end
    };
    if !fits {
        return Err(TRUNCATED);
    }
    let files = u32::try_from(files).map_err(|_| TRUNCATED)?;

    let mut notes = Notes::default();
    let groups = read_groups(data, base, common.major, files, &mut notes);
    let group_of = assign_groups(&groups, files as usize);

    let mut names = Names {
        data,
        wide: common.major >= 17,
        left: MAX_NAME_BYTES,
    };
    let mut members = Vec::new();
    let mut external = 0;
    // What earlier records resolve to, for the links of later ones.
    let mut contents: Vec<Option<Content>> = Vec::with_capacity(files as usize);
    for index in 0..files {
        let record = if v5 {
            le32(data, table + 4 * (directories + u64::from(index))).and_then(|pointer| {
                read_v5_record(data, table + u64::from(pointer), index, has_md5)
            })
        } else {
            read_v6_record(data, records + V6_RECORD_SIZE * u64::from(index), index)
        };
        let Some(record) = record else {
            notes.add(|| format!("the record of file {index} is damaged"));
            contents.push(None);
            continue;
        };
        if record.content.flags & FLAG_INVALID != 0 {
            contents.push(None);
            continue;
        }
        // Links lead to lower indexes only, which rules out cycles.
        let content = match record.link {
            None => Some(record.content),
            Some(previous) => contents.get(previous as usize).copied().flatten(),
        };
        contents.push(content);
        if content.is_some_and(|content| content.offset == 0) {
            external += 1;
            continue;
        }
        if record.name == 0 {
            notes.add(|| format!("file {index} has no name"));
            continue;
        }

        let file = names.read(table + u64::from(record.name));
        let directory = if u64::from(record.directory) < directories {
            le32(data, table + 4 * u64::from(record.directory))
                .ok_or(NameError::Damaged)
                .and_then(|name| names.read(table + u64::from(name)))
        } else {
            Err(NameError::Damaged)
        };
        let group = groups
            .get(group_of[index as usize] as usize)
            .map_or(Ok(String::new()), |group| names.read(group.name));
        if [&file, &directory, &group]
            .iter()
            .any(|name| matches!(name, Err(NameError::OverBudget)))
        {
            notes.add(|| format!("the names from file {index} on exceed the size limit"));
            break;
        }
        let Ok(file) = file else {
            notes.add(|| format!("the name of file {index} is damaged"));
            continue;
        };
        if directory.is_err() || group.is_err() {
            notes.add(|| format!("the folder of '{file}' is damaged"));
        }
        members.push(Member {
            path: build_path(
                &group.unwrap_or_default(),
                &directory.unwrap_or_default(),
                &file,
            ),
            date: record.date,
            time: record.time,
            content,
        });
    }
    Ok(Directory {
        members,
        external,
        notes,
    })
}
