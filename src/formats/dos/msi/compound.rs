//! The compound file: sectors, chains and the directory.

use crate::compat::{Cow, String, Vec, vec};
use crate::formats::dos::listing::{le16, le32};

const SIGNATURE: [u8; 8] = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
const LITTLE_ENDIAN: u16 = 0xFFFE;
const MINI_SHIFT: u16 = 6;
const MINI_SECTOR: usize = 1 << MINI_SHIFT;
const MINI_CUTOFF: u32 = 4096;

const HEADER_FAT_FIELDS: usize = 109;
const FREE: u32 = 0xFFFF_FFFF;
const END_OF_CHAIN: u32 = 0xFFFF_FFFE;

const ENTRY_SIZE: usize = 128;
const MAX_NAME_BYTES: u16 = 64;
const TYPE_STORAGE: u8 = 1;
const TYPE_STREAM: u8 = 2;
const TYPE_ROOT: u8 = 5;

pub(super) type ClassId = [u8; 16];

struct Header {
    sector: usize,
    fat_sectors: u32,
    directory: u32,
    mini_fat: u32,
    difat: u32,
}

fn read_header(data: &[u8]) -> Option<Header> {
    if !data.starts_with(&SIGNATURE) {
        return None;
    }
    let sector = match (le16(data, 26)?, le16(data, 30)?) {
        (3, 9) => 512,
        (4, 12) => 4096,
        _ => return None,
    };
    let sound = le16(data, 28)? == LITTLE_ENDIAN
        && le16(data, 32)? == MINI_SHIFT
        && le32(data, 56)? == MINI_CUTOFF
        && data.len() > sector;
    sound.then_some(Header {
        sector,
        fat_sectors: le32(data, 44)?,
        directory: le32(data, 48)?,
        mini_fat: le32(data, 60)?,
        difat: le32(data, 68)?,
    })
}

// Class of the root, without following any chain.
pub(super) fn root_class(data: &[u8]) -> Option<ClassId> {
    let header = read_header(data)?;
    let at = offset_of(header.directory, header.sector)?;
    let root = Entry::read(data.get(at..at.checked_add(ENTRY_SIZE)?)?);
    (root.kind == TYPE_ROOT).then_some(root.class)
}

fn offset_of(sector: u32, size: usize) -> Option<usize> {
    usize::try_from(sector)
        .ok()?
        .checked_add(1)?
        .checked_mul(size)
}

pub(super) struct Entry {
    name: Vec<u16>,
    kind: u8,
    class: ClassId,
    left: u32,
    right: u32,
    child: u32,
    first: u32,
    size: u64,
}

impl Entry {
    // `raw` has 128 bytes.
    fn read(raw: &[u8]) -> Self {
        let word = |at| le16(raw, at).unwrap_or(0);
        let long = |at| le32(raw, at).unwrap_or(0);
        let units = usize::from(word(64).min(MAX_NAME_BYTES) / 2).saturating_sub(1);
        let mut class = ClassId::default();
        class.copy_from_slice(&raw[80..96]);
        Self {
            name: (0..units)
                .map(|index| word(index * 2))
                .take_while(|&unit| unit != 0)
                .collect(),
            kind: raw[66],
            class,
            left: long(68),
            right: long(72),
            child: long(76),
            first: long(116),
            size: u64::from(long(120)) | (u64::from(long(124)) << 32),
        }
    }
}

#[derive(Default)]
pub(super) struct Children {
    // Directory numbers of the streams, ascending.
    pub(super) streams: Vec<usize>,
    pub(super) storages: Vec<ClassId>,
    pub(super) damaged: bool,
}

pub(super) struct Stream<'a> {
    pub(super) data: Cow<'a, [u8]>,
    // False if the chain ends too early; `data` is what there is.
    pub(super) complete: bool,
}

// Ranges of the file, each a whole number of sectors but for the last sector
// of the file.
struct Chain {
    runs: Vec<core::ops::Range<usize>>,
    len: usize,
    complete: bool,
}

pub(super) struct Compound<'a> {
    data: &'a [u8],
    sector: usize,
    // Sectors of the file that hold the FAT.
    fat: Vec<u32>,
    mini_fat_start: u32,
    mini_fat: Cow<'a, [u8]>,
    mini_stream: Cow<'a, [u8]>,
    directory: Cow<'a, [u8]>,
    directory_complete: bool,
}

impl<'a> Compound<'a> {
    pub(super) fn open(data: &'a [u8]) -> Option<Self> {
        let header = read_header(data)?;
        let mut compound = Self {
            data,
            sector: header.sector,
            fat: Vec::new(),
            mini_fat_start: header.mini_fat,
            mini_fat: Cow::Borrowed(&[]),
            mini_stream: Cow::Borrowed(&[]),
            directory: Cow::Borrowed(&[]),
            directory_complete: false,
        };
        compound.fat = compound.fat_sectors(&header)?;
        let directory = compound.read_chain(header.directory, None)?;
        compound.directory = directory.data;
        compound.directory_complete = directory.complete;
        (compound.entry(0)?.kind == TYPE_ROOT).then_some(compound)
    }

    // Small streams cannot be read before this.
    pub(super) fn load_mini_stream(&mut self) -> Option<()> {
        let root = self.entry(0)?;
        if root.size == 0 {
            return Some(());
        }
        self.mini_fat = self.read_chain(self.mini_fat_start, None)?.data;
        self.mini_stream = self.read_chain(root.first, Some(self.size_of(&root)))?.data;
        Some(())
    }

    fn fat_sectors(&self, header: &Header) -> Option<Vec<u32>> {
        let wanted = usize::try_from(header.fat_sectors).ok()?;
        let mut found = Vec::new();
        let used = |number: &u32| *number != FREE;
        found.extend(
            (0..HEADER_FAT_FIELDS)
                .filter_map(|index| le32(self.data, 76 + index * 4))
                .filter(used),
        );
        let links = self.sector / 4 - 1;
        let mut next = header.difat;
        let mut steps = self.sector_count();
        while found.len() < wanted {
            steps = steps.checked_sub(1)?;
            let at = self.sector_range(next)?.start;
            found.extend(
                (0..links)
                    .map(|index| self.word(at + index * 4))
                    .filter(used),
            );
            next = self.word(at + links * 4);
        }
        found.truncate(wanted);
        Some(found)
    }

    // Sectors after the header, the last perhaps cut short.
    fn sector_count(&self) -> usize {
        self.data.len().div_ceil(self.sector).saturating_sub(1)
    }

    fn sector_range(&self, number: u32) -> Option<core::ops::Range<usize>> {
        let start = offset_of(number, self.sector).filter(|&start| start < self.data.len())?;
        Some(start..start.saturating_add(self.sector).min(self.data.len()))
    }

    // What the file is too short for is zero.
    fn word(&self, at: usize) -> u32 {
        padded_word(self.data, at)
    }

    fn next(&self, number: u32) -> Option<u32> {
        let index = usize::try_from(number).ok()?;
        let links = self.sector / 4;
        let at = self.sector_range(*self.fat.get(index / links)?)?.start;
        Some(self.word(at + index % links * 4))
    }

    // Follows a chain for `wanted` bytes, or to its end.
    fn chain(&self, first: u32, wanted: Option<usize>) -> Chain {
        let mut chain = Chain {
            runs: Vec::new(),
            len: 0,
            complete: false,
        };
        let mut at = Some(first);
        let mut steps = self.sector_count();
        while wanted.is_none_or(|wanted| chain.len < wanted) {
            if at == Some(END_OF_CHAIN) {
                chain.complete = wanted.is_none();
                return chain;
            }
            // The other special values are beyond the end of any file.
            let Some((number, range)) = at.and_then(|at| Some((at, self.sector_range(at)?))) else {
                return chain;
            };
            if steps == 0 {
                return chain;
            }
            steps -= 1;
            chain.len += self.sector;
            match chain.runs.last_mut() {
                Some(run) if run.end == range.start => run.end = range.end,
                _ => chain.runs.push(range),
            }
            if wanted.is_none_or(|wanted| chain.len < wanted) {
                at = self.next(number);
            }
        }
        chain.complete = true;
        chain
    }

    // `None` if there is no memory for it.
    fn read_chain(&self, first: u32, wanted: Option<usize>) -> Option<Stream<'a>> {
        let chain = self.chain(first, wanted);
        let len = wanted.map_or(chain.len, |wanted| wanted.min(chain.len));
        let whole = match &chain.runs[..] {
            [] => Some(&[][..]),
            [run] => self.data[run.clone()].get(..len),
            _ => None,
        };
        let data = if let Some(whole) = whole {
            Cow::Borrowed(whole)
        } else {
            let mut copy = Vec::new();
            copy.try_reserve_exact(chain.len).ok()?;
            for run in chain.runs {
                copy.extend_from_slice(&self.data[run]);
                copy.resize(copy.len().next_multiple_of(self.sector), 0);
            }
            copy.truncate(len);
            Cow::Owned(copy)
        };
        Some(Stream {
            data,
            complete: chain.complete,
        })
    }

    fn read_mini(&self, first: u32, wanted: usize) -> Stream<'a> {
        let mut data = Vec::new();
        let mut at = first;
        while data.len() < wanted {
            let start = usize::try_from(at)
                .ok()
                .and_then(|at| at.checked_mul(MINI_SECTOR))
                .filter(|&start| start < self.mini_stream.len());
            let Some(start) = start else {
                break;
            };
            let end = (start + MINI_SECTOR).min(self.mini_stream.len());
            data.extend_from_slice(&self.mini_stream[start..end]);
            if end - start < MINI_SECTOR {
                break;
            }
            // Inside the mini stream, so the number is small.
            let link = start / MINI_SECTOR * 4;
            if link >= self.mini_fat.len() {
                break;
            }
            at = padded_word(&self.mini_fat, link);
        }
        let complete = data.len() >= wanted;
        data.truncate(wanted);
        Stream {
            data: Cow::Owned(data),
            complete,
        }
    }

    fn size_of(&self, entry: &Entry) -> usize {
        // The upper half has no meaning with small sectors.
        let size = match self.sector {
            512 => entry.size & 0xFFFF_FFFF,
            _ => entry.size,
        };
        usize::try_from(size).unwrap_or(usize::MAX)
    }

    fn entry(&self, number: usize) -> Option<Entry> {
        let at = number.checked_mul(ENTRY_SIZE)?;
        let raw = self.directory.get(at..at.checked_add(ENTRY_SIZE)?)?;
        Some(Entry::read(raw))
    }

    pub(super) fn children(&self) -> Children {
        let mut children = Children {
            damaged: !self.directory_complete,
            ..Children::default()
        };
        let mut seen = vec![false; self.directory.len() / ENTRY_SIZE];
        let mut pending = Vec::new();
        if let Some(root) = self.entry(0) {
            pending.push(root.child);
            seen[0] = true;
        }
        while let Some(number) = pending.pop() {
            if number == FREE {
                continue;
            }
            let index = usize::try_from(number).unwrap_or(usize::MAX);
            let entry = match (seen.get_mut(index), self.entry(index)) {
                (Some(seen), Some(entry)) if !*seen => {
                    *seen = true;
                    entry
                }
                _ => {
                    children.damaged = true;
                    continue;
                }
            };
            pending.extend([entry.left, entry.right]);
            match entry.kind {
                TYPE_STREAM => children.streams.push(index),
                TYPE_STORAGE => children.storages.push(entry.class),
                _ => children.damaged = true,
            }
        }
        children.streams.sort_unstable();
        children
    }

    // The name of an entry, and whether it is marked as that of a table.
    pub(super) fn name_of(&self, number: usize) -> (String, bool) {
        self.entry(number)
            .map_or_else(Default::default, |entry| decode_name(&entry.name))
    }

    pub(super) fn stream_size(&self, number: usize) -> usize {
        self.entry(number).map_or(0, |entry| self.size_of(&entry))
    }

    pub(super) fn read_stream(&self, number: usize) -> Option<Stream<'a>> {
        let entry = self.entry(number)?;
        let size = self.size_of(&entry);
        if size as u64 >= u64::from(MINI_CUTOFF) {
            self.read_chain(entry.first, Some(size))
        } else {
            Some(self.read_mini(entry.first, size))
        }
    }
}

fn padded_word(data: &[u8], at: usize) -> u32 {
    let mut bytes = [0; 4];
    let rest = data.get(at..).unwrap_or_default();
    let len = rest.len().min(4);
    bytes[..len].copy_from_slice(&rest[..len]);
    u32::from_le_bytes(bytes)
}

// =============================================================================
// Stream names
// =============================================================================

const PACKED: [u8; 64] = *b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz._";
const TABLE_MARK: u16 = 0x4840;

pub(super) fn decode_name(units: &[u16]) -> (String, bool) {
    let packed = |value: u16| char::from(PACKED[usize::from(value & 0x3F)]);
    let (units, is_table) = match units {
        [TABLE_MARK, rest @ ..] => (rest, true),
        _ => (units, false),
    };
    let mut name = String::new();
    for unit in char::decode_utf16(units.iter().copied()) {
        let unit = unit.unwrap_or(char::REPLACEMENT_CHARACTER);
        match u16::try_from(u32::from(unit)) {
            Ok(unit @ 0x3800..=0x47FF) => {
                name.push(packed(unit - 0x3800));
                name.push(packed((unit - 0x3800) >> 6));
            }
            Ok(unit @ 0x4800..=0x483F) => name.push(packed(unit - 0x4800)),
            _ => name.push(unit),
        }
    }
    (name, is_table)
}
