// The structure of a script header. Nothing in the file names it; see
// `docs/nsis/header.md`, sections 2 to 4.

use core::ops::Range;

use super::front::Generation;
use super::items::Chain;
use super::strings::{Encoding, block_encoding};
use crate::compat::vec;
use crate::formats::dos::listing::{le32, le32_size, slice};

const MAX_ENTRIES: usize = 1_000_000;
const MAX_SECTIONS: usize = 1_000;
const MAX_OPCODE: u32 = 80;
// Every candidate reads all entries, so compact headers have to be smaller.
const MAX_COMPACT: usize = 4 * 1024 * 1024;

// What a section says about the end of its code.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SectionEnd {
    Entry,
    Count,
}

struct Sections {
    // Word that counts them.
    count: usize,
    size: usize,
    // Words of the section with the first entry and the end; none if the
    // sections do not refer to entries.
    code: Option<(usize, SectionEnd)>,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Opcodes {
    pub folder: u32,
    pub file: u32,
    // Netscape plug-ins.
    pub plugin: Option<u32>,
    pub uninstaller: Option<u32>,
    pub assign: Option<u32>,
    // Parameter 2 of a folder instruction tells what it does.
    pub folder_flag: bool,
}

// How an uninstaller says where its icons go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Icons {
    // The item is the uninstaller itself.
    Complete,
    // The number at the data offset, which is not an item, is the position.
    InData,
    At { position: usize, len: usize },
    // A block with a count, and one that ends with an empty record.
    Counted { len: usize },
    Records { len: usize },
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Uninstaller {
    pub offset: usize,
    pub icons: Icons,
}

// Words of the fixed structure about the uninstaller.
#[derive(Clone, Copy)]
struct UninstallerWords {
    name: Option<usize>,
    offset: usize,
    icons: IconWords,
}

#[derive(Clone, Copy)]
enum IconWords {
    InData,
    Position(usize),
    PositionLen(usize, usize),
    Counted(usize),
    Records(usize),
}

struct Compact {
    generation: Generation,
    // Sizes of the fixed structure.
    fixed: (usize, usize),
    sections: Sections,
    // Word that counts the entries, and their size.
    entries: (usize, usize),
    pages: Option<usize>,
    opcodes: Opcodes,
    uninstaller: UninstallerWords,
    encoding: Encoding,
}

const PAGE_COUNT: usize = 4;

const fn opcodes(folder: u32, file: u32) -> Opcodes {
    Opcodes {
        folder,
        file,
        plugin: None,
        uninstaller: None,
        assign: None,
        folder_flag: true,
    }
}

const fn sections(count: usize, size: usize, code: usize, end: SectionEnd) -> Sections {
    Sections {
        count,
        size,
        code: Some((code, end)),
    }
}

const fn words(offset: usize, icons: IconWords) -> UninstallerWords {
    UninstallerWords {
        name: None,
        offset,
        icons,
    }
}

const fn named(name: usize, offset: usize, icons: IconWords) -> UninstallerWords {
    UninstallerWords {
        name: Some(name),
        offset,
        icons,
    }
}

const ICON_LEN: usize = 744;

const fn layout_1(entry: usize, opcodes: Opcodes) -> Compact {
    Compact {
        generation: Generation::B,
        fixed: (100, 200),
        sections: sections(19, 20, 2, SectionEnd::Entry),
        entries: (20, entry),
        pages: None,
        opcodes,
        uninstaller: named(21, 22, IconWords::Position(23)),
        encoding: Encoding::Text,
    }
}

const fn layout_196(opcodes: Opcodes, uninstaller: u32, section: usize) -> Compact {
    Compact {
        generation: Generation::C,
        fixed: (232, 244),
        sections: sections(56, section, 2, SectionEnd::Count),
        entries: (13, 24),
        pages: None,
        opcodes: Opcodes {
            uninstaller: Some(uninstaller),
            ..opcodes
        },
        uninstaller: words(52, IconWords::PositionLen(53, 54)),
        encoding: Encoding::V196,
    }
}

const fn layout_2(
    fixed: usize,
    entries: (usize, usize),
    pages: Option<usize>,
    opcodes: Opcodes,
    uninstaller: u32,
    encoding: Encoding,
) -> Compact {
    Compact {
        generation: Generation::C,
        fixed: (fixed, fixed),
        sections: sections(
            33,
            24,
            if pages.is_some() { 3 } else { 2 },
            SectionEnd::Count,
        ),
        entries,
        pages,
        opcodes: Opcodes {
            uninstaller: Some(uninstaller),
            ..opcodes
        },
        uninstaller: words(
            30,
            if pages.is_some() {
                IconWords::Records(31)
            } else {
                IconWords::Counted(31)
            },
        ),
        encoding,
    }
}

static COMPACT: [Compact; 15] = [
    // 1.1
    Compact {
        generation: Generation::A,
        fixed: (184, 184),
        sections: Sections {
            count: 44,
            size: 76,
            code: None,
        },
        entries: (45, 28),
        pages: None,
        opcodes: Opcodes {
            plugin: Some(7),
            folder_flag: false,
            ..opcodes(1, 3)
        },
        uninstaller: named(42, 43, IconWords::InData),
        encoding: Encoding::Text,
    },
    // 1.2
    layout_1(
        28,
        Opcodes {
            plugin: Some(9),
            folder_flag: false,
            ..opcodes(3, 5)
        },
    ),
    // 1.3
    layout_1(
        24,
        Opcodes {
            plugin: Some(9),
            folder_flag: false,
            ..opcodes(3, 5)
        },
    ),
    // 1.5
    layout_1(24, opcodes(3, 4)),
    // 1.7
    Compact {
        generation: Generation::C,
        fixed: (240, 252),
        sections: sections(59, 20, 2, SectionEnd::Entry),
        entries: (13, 24),
        pages: None,
        opcodes: opcodes(11, 17),
        uninstaller: named(55, 56, IconWords::Position(57)),
        encoding: Encoding::V170,
    },
    // 1.96
    layout_196(opcodes(13, 20), 60, 20),
    // 1.98
    layout_196(opcodes(14, 21), 61, 20),
    // 2.0a1
    layout_196(opcodes(14, 21), 61, 24),
    // 2.0a2
    Compact {
        fixed: (240, 248),
        sections: sections(57, 24, 2, SectionEnd::Count),
        uninstaller: words(54, IconWords::Counted(55)),
        ..layout_196(opcodes(14, 21), 62, 24)
    },
    // 2.0a3
    layout_2(148, (2, 24), None, opcodes(14, 21), 62, Encoding::V20a3),
    // 2.0a5, or 2.0a6
    layout_2(160, (1, 24), None, opcodes(14, 21), 62, Encoding::V20a5),
    // 2.0a7
    layout_2(152, (3, 24), None, opcodes(14, 21), 63, Encoding::V20a7),
    // 2.0b0
    layout_2(148, (2, 28), Some(24), opcodes(14, 21), 66, Encoding::V20a7),
    // 2.0b2
    layout_2(148, (2, 28), Some(28), opcodes(12, 20), 65, Encoding::V20a7),
    // 2.0b4p
    Compact {
        sections: sections(59, 24, 3, SectionEnd::Count),
        uninstaller: words(57, IconWords::Records(58)),
        ..layout_2(
            252,
            (2, 28),
            Some(28),
            opcodes(11, 20),
            63,
            Encoding::V20b4p,
        )
    },
];

fn word(script: &[u8], index: usize) -> Option<u32> {
    le32(script, index.checked_mul(4)?)
}

fn count(script: &[u8], index: usize) -> Option<usize> {
    usize::try_from(word(script, index)?).ok()
}

// Where everything is that the instructions need.
#[derive(Clone, Debug)]
pub(super) struct Script {
    pub entries: Range<usize>,
    pub entry_size: usize,
    pub strings: Range<usize>,
    // Position, size and number of the language tables.
    pub languages: Option<(usize, usize, usize)>,
    pub opcodes: Opcodes,
    // Files have the high half of their time first.
    pub high_first: bool,
    pub encoding: Encoding,
    // An uninstaller of a compact header, and its name if no entry has it.
    pub uninstaller: Option<Uninstaller>,
    pub uninstaller_name: Option<u32>,
    // `uninstaller` goes for all entries; they do not have the data offset.
    pub shared_uninstaller: bool,
    pub block_table: bool,
}

impl Script {
    // From 2.0b4 on the flags of the first header have other meanings.
    pub(super) fn new_flags(&self) -> bool {
        self.block_table || self.encoding == Encoding::V20b4p
    }

    // Opcode and parameters.
    pub(super) fn entries<'a>(&self, script: &'a [u8]) -> impl Iterator<Item = [u32; 7]> + use<'a> {
        script[self.entries.clone()]
            .chunks_exact(self.entry_size)
            .map(|entry| {
                let mut words = [0; 7];
                for (word, bytes) in words.iter_mut().zip(entry.chunks_exact(4)) {
                    *word = le32(bytes, 0).unwrap_or(0);
                }
                words
            })
    }
}

fn table(start: usize, count: usize, size: usize, len: usize) -> Option<usize> {
    start
        .checked_add(count.checked_mul(size)?)
        .filter(|&end| end <= len)
}

// =============================================================================
// Block table
// =============================================================================

// Bytes of a script header that tell whether it has a block table.
pub(super) const TABLE_END: usize = 4 + 6 * 12;

// The offsets of the first six blocks. `head` is the start of a script header
// of `len` bytes.
fn block_offsets(head: &[u8], len: usize, pair: usize) -> Option<[usize; 6]> {
    let mut offsets = [0; 6];
    let mut last = 0;
    for (index, slot) in offsets.iter_mut().enumerate() {
        let at = 4 + index * pair;
        *slot = le32_size(head, at)?;
        if *slot < last || *slot > len || (pair == 12 && le32(head, at + 4)? != 0) {
            return None;
        }
        last = *slot;
    }
    let [pages, sections, entries, strings, ..] = offsets;
    let entry_count = block_count(head, pair, 2)?;
    let fits = pages >= 4 + 7 * pair
        && table(pages, block_count(head, pair, 0)?, 64, len) == Some(sections)
        && table(entries, entry_count, 28, len) == Some(strings)
        && entry_count <= MAX_ENTRIES;
    fits.then_some(offsets)
}

fn block_count(head: &[u8], pair: usize, block: usize) -> Option<usize> {
    le32_size(head, block * pair + pair)
}

// Whether a script header of `len` bytes that starts with `head` has one.
pub(super) fn starts_block_table(head: &[u8], len: usize) -> bool {
    [8, 12]
        .iter()
        .any(|&pair| block_offsets(head, len, pair).is_some())
}

pub(super) fn is_block_table(script: &[u8]) -> bool {
    starts_block_table(script, script.len())
}

fn block_table_with(script: &[u8], pair: usize) -> Option<Script> {
    let [pages, sections, entries, strings, languages, colours] =
        block_offsets(script, script.len(), pair)?;
    let section_count = block_count(script, pair, 1)?;
    let table_count = block_count(script, pair, 4)?;
    let table_size = (colours - languages).checked_div(table_count).unwrap_or(0);
    let encoding = block_encoding(&script[strings..languages]);
    let uninstaller = if encoding == Encoding::Fork { 64 } else { 62 };
    // Sections are longer after 2.0. Strings without variables do not tell
    // 2.0b4 from the versions up to there, which have the place in the entry.
    let in_entry = || {
        let mut entries = script[entries..strings].chunks_exact(28);
        entries.any(|entry| {
            le32(entry, 0) == Some(uninstaller) && entry[8..16].iter().any(|&byte| byte != 0)
        })
    };
    let first = encoding == Encoding::V20b4
        || (section_count > 0 && (entries - sections) / section_count == 24 && !in_entry());
    let last_words = || {
        let offset = le32_size(script, pages - 8)?;
        let len = le32_size(script, pages - 4)?;
        Some(Uninstaller {
            offset,
            icons: Icons::Records { len },
        })
    };
    Some(Script {
        entries: entries..strings,
        entry_size: 28,
        strings: strings..languages,
        languages: (table_size >= 14).then_some((languages, table_size, table_count)),
        opcodes: Opcodes {
            uninstaller: Some(uninstaller),
            assign: Some(25),
            ..opcodes(11, 20)
        },
        high_first: false,
        encoding,
        uninstaller: first.then(last_words).flatten(),
        uninstaller_name: None,
        shared_uninstaller: first,
        block_table: true,
    })
}

pub(super) fn block_table(script: &[u8]) -> Option<Script> {
    block_table_with(script, 8).or_else(|| block_table_with(script, 12))
}

// =============================================================================
// Compact layouts
// =============================================================================

impl Compact {
    fn uninstaller(&self, script: &[u8]) -> Option<Uninstaller> {
        let words = self.uninstaller;
        let offset = word(script, words.offset).filter(|&offset| offset != u32::MAX)?;
        let icons = match words.icons {
            IconWords::InData => Icons::InData,
            IconWords::Position(at) => Icons::At {
                position: count(script, at)?,
                len: ICON_LEN,
            },
            IconWords::PositionLen(at, len) => Icons::At {
                position: count(script, at)?,
                len: count(script, len)?,
            },
            IconWords::Counted(len) => Icons::Counted {
                len: count(script, len)?,
            },
            IconWords::Records(len) => Icons::Records {
                len: count(script, len)?,
            },
        };
        Some(Uninstaller {
            offset: usize::try_from(offset).ok()?,
            icons,
        })
    }

    // The layout with a fixed structure of `fixed` bytes, if it is possible.
    fn read(&self, script: &[u8], fixed: usize) -> Option<Script> {
        let len = script.len();
        let section_count = count(script, self.sections.count)?;
        if section_count > MAX_SECTIONS || fixed > len {
            return None;
        }
        let sections = fixed;
        let mut at = table(sections, section_count, self.sections.size, len)?;
        if let Some(size) = self.pages {
            at = table(at, count(script, PAGE_COUNT)?, size, len)?;
        }
        let entry_count = count(script, self.entries.0)?;
        let strings = table(at, entry_count, self.entries.1, len)?;
        if entry_count > MAX_ENTRIES || (entry_count > 0 && script.last() != Some(&0)) {
            return None;
        }
        if let Some((code, end)) = self.sections.code {
            let table = slice(script, sections, section_count * self.sections.size)?;
            let sound = table.chunks_exact(self.sections.size).all(|section| {
                let (Some(first), Some(last)) = (count(section, code), count(section, code + 1))
                else {
                    return false;
                };
                let last = match end {
                    SectionEnd::Entry => Some(last),
                    SectionEnd::Count => first.checked_add(last),
                };
                first <= entry_count && last.is_some_and(|last| last <= entry_count)
            });
            if !sound {
                return None;
            }
        }
        Some(Script {
            entries: at..strings,
            entry_size: self.entries.1,
            strings: strings..len,
            languages: None,
            opcodes: self.opcodes,
            high_first: self.generation != Generation::C,
            encoding: self.encoding,
            uninstaller: self.uninstaller(script),
            uninstaller_name: self.uninstaller.name.and_then(|at| word(script, at)),
            shared_uninstaller: true,
            block_table: false,
        })
    }
}

// How many items the files of `layout` refer to, and how many of their names
// begin where a string does; `None` if it does not fit. Endings of strings can
// be shared, so the second number is only a hint.
fn coverage(
    script: &[u8],
    layout: &Script,
    chain: &Chain,
    seen: &mut [bool],
) -> Option<(usize, usize)> {
    let strings = &script[layout.strings.clone()];
    let in_strings =
        |offset: u32| usize::try_from(offset).is_ok_and(|offset| offset < strings.len());
    seen.fill(false);
    let mut covered = 0;
    let mut whole = 0;
    for [opcode, first, name, offset, ..] in layout.entries(script) {
        if opcode > MAX_OPCODE {
            return None;
        }
        if opcode == layout.opcodes.folder && !in_strings(first) && first != u32::MAX {
            return None;
        }
        if opcode != layout.opcodes.file {
            continue;
        }
        let offset = usize::try_from(offset).ok()?;
        if name == 0 || !in_strings(name) {
            return None;
        }
        let start = strings.get(name as usize - 1..=name as usize);
        whole += usize::from(start.is_some_and(|ends| ends[0] == 0 && ends[1] != 0));
        match chain.position(offset) {
            Some(index) => {
                let new = !core::mem::replace(seen.get_mut(index)?, true);
                covered += usize::from(new);
            }
            None if chain.may_hold(offset) => {}
            None => return None,
        }
    }
    Some((covered, whole))
}

// The compact layout of `script` whose files use the most items.
pub(super) fn compact(
    script: &[u8],
    generation: Generation,
    flags: u32,
    chain: &Chain,
) -> Option<Script> {
    if script.len() > MAX_COMPACT {
        return None;
    }
    let mut seen = vec![false; chain.len()];
    let mut best: Option<((usize, usize), Script)> = None;
    // In 2.0b4p, which has the flags of later versions, 1 is an uninstaller.
    let fitting = COMPACT.iter().filter(|layout| {
        layout.generation == generation && (layout.encoding != Encoding::V20b4p || flags & 1 == 0)
    });
    for layout in fitting {
        let (from, to) = layout.fixed;
        for fixed in (from..=to).step_by(4) {
            let Some(read) = layout.read(script, fixed) else {
                continue;
            };
            let Some(score) = coverage(script, &read, chain, &mut seen) else {
                continue;
            };
            if best.as_ref().is_none_or(|(most, _)| score > *most) {
                best = Some((score, read));
            }
        }
    }
    let mut script_layout = best?.1;
    if script_layout.encoding == Encoding::V20a5 && is_20a6(script, &script_layout) {
        script_layout.encoding = Encoding::V20a6;
    }
    Some(script_layout)
}

// 2.0a5 and 2.0a6 have one layout, but other codes for variables; F1 is
// `$INSTDIR` in the later.
fn is_20a6(script: &[u8], layout: &Script) -> bool {
    let strings = &script[layout.strings.clone()];
    layout.entries(script).any(|[opcode, folder, ..]| {
        opcode == layout.opcodes.folder
            && usize::try_from(folder).is_ok_and(|at| strings.get(at) == Some(&0xF1))
    })
}
