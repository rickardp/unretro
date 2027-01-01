//! HFS Plus and HFSX volumes.
use super::{
    Allocation, MacFields, big,
    btree::{Keys, Tree},
    format::{ForkFields, Format, Header, Names},
    invalid, long,
    space::Geometry,
    unicode, unsupported, word,
};
use crate::{Error, Result, edit::budget::Budget};
use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet},
    ops::Range,
};

pub(super) const ALLOCATION_ID: u32 = 6;
pub(super) const STARTUP_ID: u32 = 7;
pub(super) const ATTRIBUTES_ID: u32 = 8;
pub(super) const ALLOCATION: ForkFields = fork(112);
pub(super) const ATTRIBUTES: ForkFields = fork(352);
pub(super) const STARTUP: ForkFields = fork(432);

const JOURNALED: usize = 0x2000;
const CONTENT_PROTECTED: usize = 0x4000_0000;

// Flags of catalog records. Those from `HAS_ATTRIBUTES` on are newer than
// TN1150, and as seen on volumes made by macOS.
const LOCKED: usize = 1;
const HAS_THREAD: usize = 2;
const HAS_ATTRIBUTES: usize = 4;
const COUNTS_FOLDERS: usize = 0x10;
const HAS_DATE_ADDED: usize = 0x80;
// Bits of both the administrator's and the owner's flags: files that cannot
// change, and those that can only grow.
const IMMUTABLE: u8 = 2 | 4;
// Among the owner's.
const COMPRESSED: u8 = 0x20;

// Hard links to files and to directories.
const LINK_TYPES: &[[u8; 4]] = &[*b"hlnk", *b"fdrp"];

/// Where a folder keeps the number of folders in it, if it does.
pub(super) const SUBFOLDERS: usize = 84;

const fn fork(at: usize) -> ForkFields {
    ForkFields {
        size: at,
        allocated: Some(at + 12),
        first: None,
        extents: at + 16,
    }
}

const fn format(order: fn(&[u8], &[u8]) -> Ordering, fold: fn(&str) -> String) -> Format {
    Format {
        wide: true,
        catalog: Keys {
            wide: true,
            padded: false,
            max: 516,
            order,
        },
        extents: Keys {
            wide: true,
            padded: true,
            max: 10,
            order: |a, b| {
                let fork = |key: &[u8]| (key.get(4..8).map(<[u8]>::to_vec), key.get(2).copied());
                let order = fork(a).cmp(&fork(b));
                order.then_with(|| a.get(8..12).cmp(&b.get(8..12)))
            },
        },
        inline: 8,
        header: Header {
            size: 512,
            files: 32,
            folders: 36,
            free: 48,
            next_id: 64,
            root: None,
            startup: 80..104,
            fixed: &[0..4, 40..48],
            catalog: fork(272),
            catalog_clump: 280,
            extents: fork(192),
            extents_clump: 200,
        },
        names: Names {
            encode: unicode::encode,
            decode: unicode::decode,
            fold,
            rule: "expected names of up to 255 UTF-16 units without a colon, \
                   in characters that HFS Plus knows how to store",
            max_path: 1024,
        },
        folder_size: 88,
        folder_id: 8,
        file_size: 248,
        file_id: 8,
        forks: [fork(88), fork(168)],
        fields: MacFields {
            type_code: 48,
            creator: 52,
            flags: 56,
            created: 12,
            modified: 16,
            local: false,
        },
        max_fork: isize::MAX as usize,
        link_types: LINK_TYPES,
    }
}

static FOLDING: Format = format(
    |a, b| {
        let parents = a.get(2..6).cmp(&b.get(2..6));
        parents.then_with(|| unicode::order(name(a), name(b)))
    },
    unicode::fold_path,
);
static EXACT: Format = format(
    |a, b| {
        let parents = a.get(2..6).cmp(&b.get(2..6));
        parents.then_with(|| name(a).cmp(name(b)))
    },
    unicode::exact_path,
);
fn name(key: &[u8]) -> &[u8] {
    key.get(8..).unwrap_or_default()
}

/// The rules of a volume, and whether the order of its names is known.
pub(super) fn format_of(volume: &[u8], header: &[u8]) -> Result<(&'static Format, bool)> {
    let hfsx = &header[..2] == b"HX";
    if word(header, 2) != if hfsx { 5 } else { 4 } {
        return Err(unsupported());
    }
    // The catalog's header node says how HFSX compares names.
    let catalog = long(header, 288)
        .checked_mul(long(header, 40))
        .and_then(|at| volume.get(at..)?.get(51));
    Ok(match catalog {
        Some(0xbc) if hfsx => (&EXACT, true),
        Some(&byte) => (&FOLDING, !hfsx || byte == 0xcf),
        None => return Err(invalid()),
    })
}

/// The allocation blocks of the volume in this part of `bytes`.
pub(super) fn space(bytes: &[u8], volume: &Range<usize>, header: &[u8]) -> Result<Allocation> {
    let (block, count) = (long(header, 40), long(header, 44));
    let mut space = Allocation::new(volume.start, block, count, bytes.len().min(volume.end))?;
    if !block.is_power_of_two() || count != volume.len() / block {
        return Err(invalid());
    }
    space.claim(0, 1536usize.div_ceil(block))?;
    let back = 1024usize.div_ceil(block);
    space.claim(count.checked_sub(back).ok_or_else(invalid)?, back)?;
    Ok(space)
}
pub(super) fn geometry(header: &[u8], start: usize) -> Geometry {
    Geometry {
        start,
        block: long(header, 40),
        count: long(header, 44),
    }
}

/// Blocks in which the parts of the journal start. Edits leave an empty journal
/// as it is, which is valid; replaying another one would undo parts of them.
pub(super) fn journal(volume: &[u8], header: &[u8]) -> Result<Vec<u32>> {
    if long(header, 4) & JOURNALED == 0 {
        return Ok(Vec::new());
    }
    let block = long(header, 40);
    let info = long(header, 12);
    let at = info.checked_mul(block).ok_or_else(invalid)?;
    let info_block = volume.get(at..).and_then(|b| b.get(..52));
    let info_block = info_block.ok_or_else(invalid)?;
    let (flags, at) = (long(info_block, 0), big(info_block, 36)?);
    // It has to be on the volume. One that was never set up holds nothing.
    let journal = volume.get(at..).and_then(|b| b.get(..44));
    let empty = flags & 3 == 1
        && (flags & 4 != 0
            || journal.is_some_and(|b| {
                // The computer that wrote it chose the byte order.
                let known =
                    b[..8] == *b"JNLx\x12\x34\x56\x78" || b[..8] == *b"xLNJ\x78\x56\x34\x12";
                known && b[8..16] == b[16..24]
            }));
    if !empty {
        return Err(Error::unsupported(
            "editing a Macintosh volume whose journal is not empty",
        ));
    }
    Ok(vec![info as u32, (at / block) as u32])
}

/// Whether the volume encrypts its files.
pub(super) fn is_protected(header: &[u8]) -> bool {
    long(header, 4) & CONTENT_PROTECTED != 0
}

/// Whether a tree has the kinds of keys that all volumes have.
pub(super) fn has_known_keys(tree: &Tree<'_>, padded: bool) -> bool {
    long(tree.bytes(), 52) & 6 == if padded { 2 } else { 6 }
}

/// Mark the header as changed by this software.
pub(super) fn stamp(header: &mut [u8]) {
    // Systems take the journal of a volume that another signature marks as
    // out of date.
    if long(header, 4) & JOURNALED == 0 {
        header[8..12].copy_from_slice(b"unrt");
    }
    let count = (long(header, 68) as u32).wrapping_add(1);
    header[68..72].copy_from_slice(&count.to_be_bytes());
    // New names have the encoding 0.
    header[79] |= 1;
}

/// Attributes by the file or folder that has them.
#[derive(Default)]
pub(super) struct Attributes {
    /// The key of each record, and the extents it holds.
    pub records: HashMap<u32, Vec<Attribute>>,
    pub compressed: HashSet<u32>,
    /// Whether all records are of a known kind.
    pub known: bool,
}
type Attribute = (Vec<u8>, Vec<(u32, u32)>);

pub(super) const ATTRIBUTE_KEYS: Keys = Keys {
    wide: true,
    padded: false,
    max: 266,
    order: |a, b| {
        let owner = |key: &[u8]| key.get(4..8).map(<[u8]>::to_vec);
        let name = |key: &[u8]| key.get(14..).map(<[u8]>::to_vec);
        (owner(a).cmp(&owner(b)))
            .then_with(|| name(a).cmp(&name(b)))
            .then_with(|| a.get(8..12).cmp(&b.get(8..12)))
    },
};

impl Attributes {
    pub fn read(tree: &Tree<'_>, space: &mut Allocation, budget: &mut Budget) -> Result<Self> {
        let mut found = Self {
            known: true,
            ..Self::default()
        };
        tree.walk(|row| {
            let (key, data) = ATTRIBUTE_KEYS.split(&tree.bytes()[row])?;
            if key.len() < 14 || data.len() < 16 {
                return Err(unsupported());
            }
            budget.charge(1, key.len(), 0)?;
            let id = long(key, 4) as u32;
            let extents = match long(data, 0) {
                0x10 => Vec::new(),
                0x20 => FOLDING.read_extents(data.get(24..).ok_or_else(invalid)?)?,
                0x30 => FOLDING.read_extents(&data[8..])?,
                _ => {
                    found.known = false;
                    Vec::new()
                }
            };
            for &(start, len) in &extents {
                space.claim(start as usize, len as usize)?;
            }
            if unicode::decode(&key[14..]).as_deref() == Some("com.apple.decmpfs") {
                found.compressed.insert(id);
            }
            let records = found.records.entry(id).or_default();
            records.push((key.to_vec(), extents));
            Ok(())
        })?;
        Ok(found)
    }
}

/// What edits of a file or folder have to respect.
#[derive(Clone, Copy, Default)]
pub(super) struct Limits {
    /// Why it can neither change nor go.
    pub kept: Option<&'static str>,
    /// Why its contents cannot change on their own.
    pub opaque: Option<&'static str>,
    /// Why its forks are not what readers show.
    pub unread: Option<&'static str>,
}

const STAYS: &str = "the file or folder is locked";

pub(super) fn file_limits(record: &[u8], compressed: bool) -> Limits {
    let flags = word(record, 2);
    let (admin, owner) = (record[40], record[41]);
    let mode = word(record, 42);
    let is_link = LINK_TYPES.iter().any(|code| record[48..52] == *code);
    let kept = if is_link {
        Some("the file is a hard link")
    } else if flags & LOCKED != 0 || (admin | owner) & IMMUTABLE != 0 {
        Some(STAYS)
    } else if !matches!(mode & 0o170_000, 0 | 0o100_000) {
        Some("the file is a symbolic link or a device")
    } else if flags & !(HAS_THREAD | HAS_ATTRIBUTES | HAS_DATE_ADDED) != 0
        || admin & !1 != 0
        || owner & !(0x81 | COMPRESSED) != 0
    {
        Some("the file has unknown flags")
    } else {
        None
    };
    let compressed = compressed || owner & COMPRESSED != 0;
    let opaque = if compressed {
        Some("the file is stored compressed")
    } else if mode & 0o6000 != 0 {
        Some("the file runs with the rights of its owner")
    } else {
        None
    };
    Limits {
        kept,
        opaque,
        unread: if is_link {
            kept
        } else {
            opaque.filter(|_| compressed)
        },
    }
}

/// The limits of a folder, whether they extend to what is in it, and whether
/// it counts its folders.
pub(super) fn folder_limits(record: &[u8]) -> (Limits, bool, bool) {
    let flags = word(record, 2);
    let locked = (record[40] | record[41]) & IMMUTABLE != 0;
    let unknown = flags & !(HAS_ATTRIBUTES | COUNTS_FOLDERS | HAS_DATE_ADDED) != 0
        || record[40] & !7 != 0
        || record[41] & !0x8f != 0;
    let limits = Limits {
        kept: if locked {
            Some(STAYS)
        } else {
            unknown.then_some("the folder has unknown flags")
        },
        ..Limits::default()
    };
    (limits, locked, flags & COUNTS_FOLDERS != 0)
}

/// Fill in the flags of a new record.
pub(super) fn set_flags(record: &mut [u8], folder: bool, counts: bool) {
    record[3] = match (folder, counts) {
        (true, true) => COUNTS_FOLDERS as u8,
        (true, false) => 0,
        (false, _) => HAS_THREAD as u8,
    };
}

/// Folders at the root that hold the targets of hard links.
pub(super) fn is_private(parent: u32, name: &[u8]) -> bool {
    parent == 2
        && unicode::decode(name).is_some_and(|name| {
            name.starts_with("\0\0\0\0HFS+ Private Data")
                || name == ".HFS+ Private Directory Data\r"
        })
}

/// Whether readers take this file for a part of the journal by its name.
pub(super) fn is_journal(parent: u32, name: &[u8]) -> bool {
    parent == 2
        && unicode::decode(name)
            .is_some_and(|name| matches!(name.as_str(), ".journal" | ".journal_info_block"))
}
