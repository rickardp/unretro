// The `SVCT` container: `docs/vise/README.md`.

use super::parts::{Block, MAX_PARTS, Part, Parts, Sibling, copy_of};
use super::stream::{DEFLATE_RATIO, inflate, restore};
use super::{Archive, Codec, FinderInfo, Fork, Member, Name, Outline, be16, be32, be32_size, tag};
use crate::compat::{Cow, String, Vec, format};
use crate::error::{Error, Result};

const TABLE_HEADER: usize = 20;
const LONG_TABLE_HEADER: usize = 100;
// Far more than 65535 records take.
const MAX_TABLE: usize = 64 * 1024 * 1024;

const ACTION: u32 = 0x0800_0000;
const IN_BLOCK: u32 = 0x1000_0000;
const MAX_NAME: usize = 63;

pub(super) struct Header {
    pub part: u32,
    set: u32,
    version: u32,
    parts: u32,
    table: usize,
    len: usize,
}

pub(super) enum Kind {
    Archive,
    LaterPart,
    // Of a Mac OS X bundle; the program has the table.
    DataHalf,
}

impl Header {
    pub(super) fn read(data: &[u8]) -> Option<(Self, Kind)> {
        if data.len() < 44 || !data.starts_with(b"SVCT") {
            return None;
        }
        let version = be32(data, 16)?;
        let header = Self {
            part: be32(data, 4)?,
            set: be32(data, 12)?,
            version,
            parts: be32(data, 20)?,
            table: be32_size(data, 36)?,
            len: if version == 1 { 40 } else { 44 },
        };
        if version != 1 && version >> 16 != 0x8001 {
            return None;
        }
        if header.parts == 0 && header.table == 0 && (2..=MAX_PARTS).contains(&header.part) {
            return Some((header, Kind::LaterPart));
        }
        if header.parts == 0 && header.part == 1 && header.is_bundle() {
            return Some((header, Kind::DataHalf));
        }
        let found = be32(data, 24) == Some(0)
            && header.part <= 1
            && header.table >= header.len
            && data.len() - TABLE_HEADER >= header.table
            && data[header.table..].starts_with(b"CVCT");
        found.then_some((header, Kind::Archive))
    }

    fn is_bundle(&self) -> bool {
        matches!(self.version >> 8, 0x80_010A | 0x80_010B)
    }

    fn is_same_set(&self, other: &Self) -> bool {
        self.set == other.set && self.version == other.version
    }
}

// Where the fields that moved are.
struct Layout {
    file_name: usize,
    folder_name: usize,
    // The length of a file's name; that of a folder's is 42 before it.
    name_len: usize,
    long_header: bool,
    long_names: bool,
    // How those are encoded; other names are in MacRoman.
    utf8: bool,
}

impl Layout {
    fn of(version: u32) -> Option<Self> {
        let (file_name, folder_name) = match version {
            1 | 0x8001_0101 | 0x8001_0201 | 0x8001_0202 => (124, 82),
            0x8001_0300..=0x8001_0303 => (124, 88),
            0x8001_0304 => (140, 104),
            0x8001_0305 => (184, 148),
            0x8001_0306 | 0x8001_0307 => (186, 148),
            0x8001_0308 | 0x8001_030A | 0x8001_030B => (190, 152),
            0x8001_030C | 0x8001_030D => (198, 160),
            0x8001_030E => (198, 164),
            0x8001_0A00 | 0x8001_0A50 | 0x8001_0B00 => (212, 178),
            _ => return None,
        };
        Some(Self {
            file_name,
            folder_name,
            name_len: if version >= 0x8001_0A00 { 124 } else { 122 },
            long_header: version >= 0x8001_0305,
            long_names: version >= 0x8001_030E,
            utf8: version >= 0x8001_0A00,
        })
    }
}

fn starts_record(data: &[u8]) -> bool {
    data.starts_with(b"FVCT") || data.starts_with(b"DVCT")
}

struct Record<'a> {
    is_folder: bool,
    fields: &'a [u8],
    name: Name<'a>,
    end: usize,
}

impl<'a> Record<'a> {
    fn read(table: &'a [u8], at: usize, layout: &Layout) -> Option<Self> {
        let rest = table.get(at..)?;
        if !starts_record(rest) {
            return None;
        }
        let is_folder = rest[0] == b'D';
        let (name_at, len_at, long_len_at) = if is_folder {
            (
                layout.folder_name,
                layout.name_len - 42,
                layout.name_len - 43,
            )
        } else {
            (layout.file_name, layout.name_len, layout.name_len + 63)
        };
        let fields = rest.get(..name_at)?;
        let len_of = |at: usize| usize::from(fields[at]);
        let short_end = name_at + len_of(len_at);
        let long_len = if layout.long_names {
            len_of(long_len_at)
        } else {
            0
        };
        let end = short_end + long_len;
        let name = if long_len == 0 {
            Name::MacRoman(rest.get(name_at..end)?)
        } else if layout.utf8 {
            Name::Utf8(rest.get(short_end..end)?)
        } else {
            Name::MacRoman(rest.get(short_end..end)?)
        };
        Some(Self {
            is_folder,
            fields,
            name,
            end: at + end,
        })
    }

    fn u32(&self, at: usize) -> u32 {
        be32(self.fields, at).unwrap_or(0)
    }

    fn size(&self, at: usize) -> usize {
        be32_size(self.fields, at).unwrap_or(usize::MAX)
    }

    fn u16(&self, at: usize) -> u16 {
        be16(self.fields, at).unwrap_or(0)
    }

    fn is_action(&self) -> bool {
        !self.is_folder && self.u32(12) & ACTION != 0
    }

    fn depth(&self) -> usize {
        usize::from(self.u16(if self.is_folder { 72 } else { 96 }))
    }

    // Whether this may be one, when it is found by its tag alone.
    fn is_plausible(&self, layout: &Layout, open_folders: usize) -> bool {
        let at = layout.name_len - if self.is_folder { 42 } else { 0 };
        let name_len = usize::from(self.fields[at]);
        name_len <= MAX_NAME && (name_len > 0 || self.is_action()) && self.depth() <= open_folders
    }

    // `start` is where the data of a part starts.
    fn member(&self, path: String, start: usize) -> Member {
        let part = usize::from(self.u16(98));
        let offset = self.size(100);
        let block = |skip: Option<usize>, stored, size| Block {
            part: part.wrapping_sub(1),
            // An offset into the header is as wrong as one past the end.
            skip: skip.unwrap_or(usize::MAX),
            stored,
            size,
        };
        let skip = offset.checked_sub(start);
        let (stored, size) = (self.size(68), self.size(72));
        let (rsrc_stored, rsrc_size) = (self.size(76), self.size(80));
        let (data, rsrc) = if self.u32(12) & IN_BLOCK != 0 {
            let block = block(skip, stored, rsrc_stored);
            let fork = |at, size| Fork { block, at, size };
            (fork(self.size(104), size), fork(self.size(108), rsrc_size))
        } else {
            let fork = |skip, stored, size| Fork {
                block: block(skip, stored, size),
                at: 0,
                size,
            };
            let behind = skip.and_then(|skip| skip.checked_add(stored));
            (
                fork(skip, stored, size),
                fork(behind, rsrc_stored, rsrc_size),
            )
        };
        Member {
            path,
            data,
            rsrc,
            crc: Some(self.u32(84)),
            is_outside: part == 0,
            finder: FinderInfo {
                file_type: tag(self.fields, 44),
                creator: tag(self.fields, 48),
                flags: self.u16(52),
                created: self.u32(60),
                modified: self.u32(64),
            },
        }
    }
}

// The records, and their number according to the table.
fn read_table<'a>(
    data: &'a [u8],
    layout: &Layout,
    damage: &mut Vec<String>,
) -> Result<(Cow<'a, [u8]>, usize)> {
    let invalid = || Error::invalid_format("Damaged Installer VISE file table");
    let count = usize::from(be16(data, 16).ok_or_else(invalid)?);
    let mut start = TABLE_HEADER;
    if layout.long_header {
        if !data[TABLE_HEADER..].starts_with(b"PACK") {
            return Err(invalid());
        }
        start = LONG_TABLE_HEADER;
    }
    let records = data.get(start..).ok_or_else(invalid)?;
    if be32(data, 8) != Some(1) {
        return Ok((Cow::Borrowed(records), count));
    }
    let stored = be32_size(data, 4).unwrap_or(usize::MAX);
    let mut stream = copy_of(&records[..records.len().min(stored)])?;
    restore(&mut stream, false);
    let limit = stream.len().saturating_mul(DEFLATE_RATIO).min(MAX_TABLE);
    let table = inflate(&stream, stream.len().saturating_mul(4), limit);
    if table.fault.is_some() {
        damage.push("the file table is damaged".into());
    }
    Ok((Cow::Owned(table.data), count))
}

fn read_records(
    table: &[u8],
    count: usize,
    layout: &Layout,
    start: usize,
    outline: &mut Outline,
) -> Vec<Member> {
    let mut members = Vec::new();
    let mut at = 0;
    for index in 0..count {
        let Some(record) = Record::read(table, at, layout) else {
            outline.records_missing(count - index);
            break;
        };
        at = record.end;
        outline.close_to(record.depth());
        if record.is_folder {
            outline.open(record.name);
        } else if !record.is_action() {
            let Some(path) = outline.file(record.name) else {
                outline.records_missing(count - index);
                break;
            };
            members.push(record.member(path, start));
        } else if index + 1 < count {
            // Text of unknown length follows. Without another record, the one
            // read next is missing.
            let is_last = index + 2 == count;
            let is_record = |at: &usize| {
                Record::read(table, *at, layout).is_some_and(|next| {
                    next.is_plausible(layout, outline.open_folders())
                        && (is_last || next.is_action() || starts_record(&table[next.end..]))
                })
            };
            at = (at..table.len())
                .filter(|&at| starts_record(&table[at..]))
                .find(is_record)
                .unwrap_or(table.len());
        }
    }
    members
}

// Whether any file of the archive has its data here or in another part. Web
// installers and project files hold none, and then the file itself is all there
// is to give.
pub(super) fn has_files(data: &[u8], header: &Header) -> bool {
    let Some(layout) = Layout::of(header.version) else {
        return false;
    };
    let table = read_table(&data[header.table..], &layout, &mut Vec::new());
    table.is_ok_and(|(table, count)| {
        let mut outline = Outline::new(data.len());
        read_records(&table, count, &layout, header.len, &mut outline)
            .iter()
            .any(|member| !member.is_outside)
    })
}

pub(super) fn open(
    data: &[u8],
    header: &Header,
    name: &str,
    folder: &str,
    sibling: Sibling<'_>,
) -> Result<Archive> {
    let layout = Layout::of(header.version).ok_or_else(|| {
        Error::unsupported(format!(
            "Installer VISE archive of version {:08X}",
            header.version
        ))
    })?;
    let mut outline = Outline::new(data.len());
    let mut damage = Vec::new();
    let (table, count) = read_table(&data[header.table..], &layout, &mut damage)?;
    let members = read_records(&table, count, &layout, header.len, &mut outline);
    drop(table);

    let mut consumed = Vec::new();
    let mut parts = Parts::default();
    let first_offset = members
        .iter()
        .filter(|member| !member.is_outside && member.data.block.stored > 0)
        .map(|member| member.data.block.skip)
        .min();
    // Aligned to 16 bytes.
    let is_program = data[48..].starts_with(b"Joy!peff");
    if header.is_bundle() && is_program && first_offset == Some(0) {
        let found = [
            "../InstallerData/Installer.data",
            "../../InstallerData/Installer.data",
        ]
        .into_iter()
        .find_map(|name| {
            let data = sibling(name)?;
            let (half, kind) = Header::read(&data)?;
            let fits = matches!(kind, Kind::DataHalf) && half.is_same_set(header);
            fits.then_some((name, data))
        });
        if let Some((name, data)) = found {
            consumed.push(name.into());
            parts.0.push(Some(Part {
                start: header.len,
                end: data.len(),
                data,
            }));
        } else {
            damage.push("the data file 'InstallerData/Installer.data' is not available".into());
            parts.0.push(None);
        }
    } else {
        parts.0.push(Some(Part {
            start: header.len,
            end: header.table,
            data: copy_of(&data[..header.table])?,
        }));
        let accepts = |data: &[u8], number| {
            Header::read(data).is_some_and(|(part, kind)| {
                matches!(kind, Kind::LaterPart) && part.part == number && part.is_same_set(header)
            })
        };
        consumed = parts.find_later(
            header.parts.min(MAX_PARTS),
            header.len,
            (name, folder),
            sibling,
            &accepts,
        );
        if let Some(missing) = parts.missing() {
            damage.push(format!(
                "part {missing} of {} is not available",
                header.parts
            ));
        }
    }
    Ok(Archive {
        parts,
        codec: Codec::Deflate,
        members,
        damage,
        consumed,
        outline,
    })
}
