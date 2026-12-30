//! The script: a stream of records without lengths, whose fields differ
//! between versions of Wise that it does not name.

use core::ops::Range;

use crate::compat::Vec;
use crate::formats::dos::listing::{le16, le32, slice};

const MAX_LANGUAGES: u8 = 64;
const MAX_RECORDS: usize = 1_000_000;

// The least start in the record of a file that is downloaded.
const WEB_START: u32 = 65536;

#[derive(Clone, Copy)]
pub(super) struct Layout {
    // Length of the fixed part.
    fixed: usize,
    // Header strings: how many, and unknown bytes after the first.
    strings: usize,
    gap: usize,
    // Bytes before the number of languages, and strings after it.
    middle: usize,
    empty: usize,
    // Texts per language.
    texts: usize,
    file: FileRecord,
    bitmap: BitmapRecord,
    old_dialog: bool,
    old_menu: bool,
    call_strings: usize,
    registry: usize,
    // Leading bytes of ops 0x17 and 0x18, strings of op 0x30.
    op_17: usize,
    op_18: usize,
    op_30: usize,
}

#[derive(Clone, Copy)]
struct FileRecord {
    flags: usize,
    version: bool,
    source: bool,
}

#[derive(Clone, Copy)]
struct BitmapRecord {
    flags: usize,
    name: bool,
}

const N: Layout = Layout {
    fixed: 37,
    strings: 4,
    gap: 5,
    middle: 6,
    empty: 7,
    texts: 55,
    file: FileRecord {
        flags: 2,
        version: true,
        source: true,
    },
    bitmap: BitmapRecord {
        flags: 2,
        name: true,
    },
    old_dialog: false,
    old_menu: false,
    call_strings: 4,
    registry: 2,
    op_17: 5,
    op_18: 6,
    op_30: 2,
};
const O: Layout = Layout { registry: 3, ..N };
const M: Layout = Layout { op_18: 0, ..N };
const L: Layout = Layout {
    texts: 53,
    bitmap: BitmapRecord {
        flags: 2,
        name: false,
    },
    op_30: 1,
    ..M
};
const K: Layout = Layout { gap: 0, ..L };
const J: Layout = Layout {
    fixed: 17,
    texts: 46,
    call_strings: 2,
    ..K
};
const I: Layout = Layout {
    fixed: 22,
    texts: 45,
    ..J
};
const H: Layout = Layout { empty: 6, ..I };
const G: Layout = Layout {
    fixed: 18,
    texts: 44,
    ..H
};
const F: Layout = Layout {
    fixed: 17,
    file: FileRecord {
        version: false,
        ..N.file
    },
    op_17: 1,
    ..G
};
const E: Layout = Layout {
    empty: 0,
    old_dialog: true,
    old_menu: true,
    ..F
};
const D: Layout = Layout {
    texts: 42,
    file: FileRecord {
        flags: 2,
        version: false,
        source: false,
    },
    ..E
};
const C: Layout = Layout { middle: 1, ..D };
const B: Layout = Layout {
    strings: 3,
    middle: 0,
    file: FileRecord {
        flags: 1,
        version: false,
        source: false,
    },
    bitmap: BitmapRecord {
        flags: 1,
        name: false,
    },
    ..D
};
const A: Layout = Layout { texts: 38, ..B };
// Not seen in real files.
const C_SHORT: Layout = Layout {
    texts: 38,
    file: B.file,
    bitmap: B.bitmap,
    ..C_WIDE
};
const C_WIDE: Layout = Layout { middle: 2, ..C };

pub(super) const FORM_13: [Layout; 1] = [A];
pub(super) const FORM_30: [Layout; 6] = [A, B, C, D, C_SHORT, C_WIDE];
pub(super) const FORM_34: [Layout; 1] = [E];
pub(super) const FORM_64: [Layout; 1] = [F];
pub(super) const FORM_72: [Layout; 2] = [G, H];
pub(super) const FORM_80: [Layout; 1] = [I];
pub(super) const FORM_81: [Layout; 3] = [J, K, L];
pub(super) const FORM_92: [Layout; 2] = [M, N];
pub(super) const FORM_100: [Layout; 1] = [O];

pub(super) struct File {
    pub start: u32,
    pub end: u32,
    pub date: u16,
    pub time: u16,
    pub size: u32,
    // 0 if not known.
    pub crc: u32,
    path: Range<usize>,
    // Turns an older version of the file into this one.
    pub is_patch: bool,
}

pub(super) struct Script {
    bytes: Vec<u8>,
    pub files: Vec<File>,
    // Whether files are missing because they are downloaded.
    pub web: bool,
    // Length of the data area, if the script makes sense.
    pub extent: Option<u32>,
    // The ranges cover the data area.
    pub complete: bool,
}

struct Records {
    files: Vec<File>,
    // Of dialogs and bitmaps.
    others: Vec<(u32, u32)>,
    web: bool,
    extent: Option<u32>,
}

struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn skip(&mut self, len: usize) -> Option<&'a [u8]> {
        let bytes = slice(self.data, self.at, len)?;
        self.at += len;
        Some(bytes)
    }

    fn byte(&mut self) -> Option<u8> {
        self.skip(1)?.first().copied()
    }

    fn word(&mut self) -> Option<u16> {
        le16(self.skip(2)?, 0)
    }

    fn dword(&mut self) -> Option<u32> {
        le32(self.skip(4)?, 0)
    }

    fn string(&mut self) -> Option<&'a [u8]> {
        let rest = &self.data[self.at..];
        let len = rest.iter().position(|&byte| byte == 0)?;
        self.at += len + 1;
        Some(&rest[..len])
    }

    fn strings(&mut self, count: usize) -> Option<()> {
        for _ in 0..count {
            self.string()?;
        }
        Some(())
    }
}

impl Script {
    pub(super) fn parse(bytes: Vec<u8>, layouts: &[Layout]) -> Option<Self> {
        let mut first = None;
        for layout in layouts {
            let Some(records) = Records::parse(&bytes, layout).filter(Records::is_ordered) else {
                continue;
            };
            let complete = records.cover_the_data();
            if complete || first.is_none() {
                first = Some((records, complete));
            }
            if complete {
                break;
            }
        }
        let (records, complete) = first?;
        Some(Self {
            bytes,
            files: records.files,
            web: records.web,
            extent: records.extent,
            complete,
        })
    }

    pub(super) fn path(&self, file: &File) -> &[u8] {
        &self.bytes[file.path.clone()]
    }

    // Whether the file may be one that is downloaded.
    pub(super) const fn may_be_remote(&self, file: &File) -> bool {
        self.web && file.start >= WEB_START
    }
}

impl Records {
    fn parse(script: &[u8], layout: &Layout) -> Option<Self> {
        let total = le32(script, 5)?;
        let mut reader = Reader {
            data: script,
            at: layout.fixed,
        };
        if script.len() < layout.fixed {
            return None;
        }
        reader.string()?;
        reader.skip(layout.gap)?;
        let web = !reader.string()?.is_empty();
        reader.strings(layout.strings - 2)?;
        reader.skip(layout.middle)?;
        let languages = reader
            .byte()
            .filter(|count| (1..=MAX_LANGUAGES).contains(count))?;
        let languages = usize::from(languages);
        reader.strings(layout.empty)?;
        reader.strings(if languages > 1 { 2 + 2 * languages } else { 1 })?;
        reader.strings(layout.texts * languages)?;

        let mut records = Self {
            files: Vec::new(),
            others: Vec::new(),
            web,
            extent: None,
        };
        let mut external = 0u64;
        for _ in 0..MAX_RECORDS {
            let Some(op) = reader.byte() else {
                records.extent = u64::from(total)
                    .checked_sub(external)
                    .and_then(|extent| u32::try_from(extent).ok());
                return Some(records);
            };
            match op {
                0x00 => {
                    let file = records.file(&mut reader, layout, languages)?;
                    records.files.push(file);
                }
                0x12 => {
                    let size = file_fields(&mut reader, layout)?.size;
                    external = external.saturating_add(u64::from(size));
                    let source = usize::from(layout.file.source);
                    reader.strings(1 + source + languages + 1)?;
                }
                _ => records.other(op, &mut reader, layout, languages)?,
            }
        }
        None
    }

    fn file(&self, reader: &mut Reader<'_>, layout: &Layout, languages: usize) -> Option<File> {
        let mut file = file_fields(reader, layout)?;
        let start = reader.at;
        file.path = start..start + reader.string()?.len();
        reader.strings(languages)?;
        file.is_patch = layout.file.source && !reader.string()?.is_empty();
        Some(file)
    }

    fn range(&mut self, reader: &mut Reader<'_>) -> Option<()> {
        let range = (reader.dword()?, reader.dword()?);
        reader.dword()?;
        self.others.push(range);
        Some(())
    }

    fn other(
        &mut self,
        op: u8,
        reader: &mut Reader<'_>,
        layout: &Layout,
        languages: usize,
    ) -> Option<()> {
        // Leading bytes and strings.
        let (bytes, strings) = match op {
            0x03 => (1, 2 * languages),
            0x04 if layout.old_menu => (0, 1),
            0x04 => (1, languages),
            0x05 => (0, 3),
            0x06 => {
                reader.skip(layout.bitmap.flags + 4)?;
                for _ in 0..languages {
                    self.range(reader)?;
                }
                (0, usize::from(layout.bitmap.name))
            }
            0x07 | 0x19 => (1, 3),
            0x08 => (1, 0),
            0x09 => {
                reader.skip(1)?;
                reader.string()?;
                let side_bitmap = reader.string()?.eq_ignore_ascii_case(b"f31");
                reader.strings(layout.call_strings - 2)?;
                for _ in 0..languages {
                    let argument = reader.string()?;
                    if side_bitmap {
                        self.others.extend(hidden_range(argument));
                    }
                }
                (0, 0)
            }
            0x0A => (layout.registry, 3),
            0x0B | 0x1E => (1, 1),
            0x0C | 0x15 | 0x1A | 0x23 => (1, 2),
            0x0D | 0x0F | 0x10 | 0x1B | 0x24 | 0x25 => (0, 0),
            0x11 | 0x16 | 0x1C => (0, 1),
            0x14 => {
                reader.skip(usize::from(layout.old_dialog))?;
                self.range(reader)?;
                (0, if layout.old_dialog { 0 } else { 2 })
            }
            0x17 => (layout.op_17, 1),
            0x18 => (layout.op_18, 0),
            0x1D => (0, 2),
            0x30 => (1, layout.op_30),
            _ => return None,
        };
        reader.skip(bytes)?;
        reader.strings(strings)
    }

    fn is_ordered(&self) -> bool {
        self.web
            || (self.files.iter().all(|file| file.start <= file.end)
                && self.others.iter().all(|(start, end)| start <= end))
    }

    fn cover_the_data(&self) -> bool {
        let Some(extent) = self.extent else {
            return false;
        };
        let is_absent = |file: &File| file.start > file.end || file.end > extent;
        let covered = |without: &dyn Fn(&File) -> bool| {
            let files = self
                .files
                .iter()
                .filter(|file| !(self.web && file.start >= WEB_START && without(file)))
                .map(|file| (file.start, file.end));
            let mut ranges: Vec<_> = files
                .chain(self.others.iter().copied())
                .filter(|(start, end)| start != end)
                .collect();
            ranges.sort_unstable();
            ranges.dedup();
            let mut at = 0;
            for (start, end) in ranges {
                if start != at || end < start {
                    return false;
                }
                at = end;
            }
            at == extent
        };
        covered(&is_absent) || (self.web && covered(&|_| true))
    }
}

fn file_fields(reader: &mut Reader<'_>, layout: &Layout) -> Option<File> {
    reader.skip(layout.file.flags)?;
    let mut file = File {
        start: reader.dword()?,
        end: reader.dword()?,
        date: reader.word()?,
        time: reader.word()?,
        size: reader.dword()?,
        crc: 0,
        path: 0..0,
        is_patch: false,
    };
    if layout.file.version {
        reader.skip(20)?;
        file.crc = reader.dword()?;
    }
    Some(file)
}

// The bitmap beside a dialog, among the arguments of a call.
fn hidden_range(argument: &[u8]) -> Option<(u32, u32)> {
    let mut fields = argument.split(|&byte| byte == 0x7F).skip(6);
    let mut number = || {
        core::str::from_utf8(fields.next()?)
            .ok()?
            .trim()
            .parse::<u32>()
            .ok()
    };
    let start = number()?;
    let len = number().filter(|&len| len > 0)?;
    Some((start, start.checked_add(len)?))
}
