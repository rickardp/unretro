//! Nullsoft (`NSIS`) installer reader.
//!
//! Written from the format description in `docs/nsis/`.

mod front;
mod items;
mod layout;
mod script;
mod strings;
mod uninstaller;

use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use super::listing::{OUTPUT_RATIO, le32_size, slice};
use crate::compat::{Box, Cow, FastMap, String, Vec, format};
use crate::error::{Error, Result};
use crate::formats::PathIndex;
use crate::limits::OutputBudget;
use crate::{Container, ContainerFormat, ContainerInfo, Entry, Metadata, Timestamp};

use front::{Front, Generation};
use items::{Chain, Items, Method, Separate, Solid};
use layout::Icons;

// Why members are left out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
enum Why {
    Damaged,
    Truncated,
    NoItem,
    Unsupported,
    Uninstaller,
    OverBudget,
    NoMemory,
}

impl Why {
    const ALL: [Self; 7] = [
        Self::Damaged,
        Self::Truncated,
        Self::NoItem,
        Self::Unsupported,
        Self::Uninstaller,
        Self::OverBudget,
        Self::NoMemory,
    ];

    const fn text(self) -> &'static str {
        match self {
            Self::Damaged => "has damaged compressed data",
            Self::Truncated => "extends past the end of its data",
            Self::NoItem => "refers to data that is not in the installer",
            Self::Unsupported => "uses an unsupported compression method",
            Self::Uninstaller => "cannot be put together from its parts",
            Self::OverBudget => "exceeds the size budget for this installer",
            Self::NoMemory => "is too large to hold in memory",
        }
    }
}

type Decoded<T> = core::result::Result<T, Why>;

fn copy_of(bytes: &[u8]) -> Decoded<Vec<u8>> {
    let mut copy = Vec::new();
    copy.try_reserve_exact(bytes.len())
        .map_err(|_| Why::NoMemory)?;
    copy.extend_from_slice(bytes);
    Ok(copy)
}

const MAX_SCRIPT: usize = 64 * 1024 * 1024;
// Items without a file name that are normal: the parts of an uninstaller,
// language tables and a picture or two.
const MAX_UNUSED: usize = 8;
// Items tried to find the method when the script header is damaged.
const MAX_PROBES: usize = 8;
// Bytes that lookups by name may decode, per byte of the installer and at
// least; counted in units, so that they fit an atomic.
const LOOKUP_RATIO: u64 = 16;
const LOOKUP_FLOOR: u64 = 1 << 30;
const LOOKUP_UNIT: u64 = 1024;
// Decoded files that a lookup in a solid installer keeps for later ones, with
// something for each: those of a set are mostly asked for in their order.
#[cfg(not(all(feature = "no_std", not(feature = "std"))))]
const MAX_KEPT: usize = 64 * 1024 * 1024;
#[cfg(not(all(feature = "no_std", not(feature = "std"))))]
const KEPT_CHARGE: usize = 64;

/// Check if data is an installer made with NSIS.
///
/// Its uninstallers do not count: they hold no files, except at times some
/// that they use themselves.
#[must_use]
pub fn is_nsis_installer(data: &[u8]) -> bool {
    Front::find(data).is_some_and(|front| !is_uninstaller(&front, || has_block_table(data, &front)))
}

// Until 2.0b3 flag 1 is that of a checksum and 2 that of an uninstaller; then
// 1 is that of an uninstaller and 2 that of a silent installer.
fn is_uninstaller(front: &Front, block_table: impl FnOnce() -> Option<bool>) -> bool {
    match front.flags & 3 {
        3 => true,
        0 => false,
        flags if front.generation != Generation::C => flags == 2,
        flags => block_table().is_some_and(|new| new == (flags == 1)),
    }
}

// Whether the script header is one of 2.0b4 or later, from its start only;
// `None` if that cannot be decoded.
fn has_block_table(data: &[u8], front: &Front) -> Option<bool> {
    let end = usize::try_from(front.end).map_or(data.len(), |end| end.min(data.len()));
    let body = data.get(front.body..end)?;
    let len = front.script_len;
    let head = len.min(layout::TABLE_END);
    let first = le32_size(body, 0)?;
    if first == len {
        if let Some(script) = slice(body, 4, len) {
            return Some(layout::starts_block_table(&script[..head], len));
        }
    }
    let mut budget = OutputBudget::for_input(0, OUTPUT_RATIO);
    let solid = Method::candidates(front.generation, body).find_map(|method| {
        let mut stream = Solid::new(body, method).ok()?;
        let start = stream.head(4 + head, &mut budget).ok()?;
        (le32_size(start, 0) == Some(len)).then(|| layout::starts_block_table(&start[4..], len))
    });
    let stored_len = first & 0x7FFF_FFFF;
    solid.or_else(|| {
        let stored = slice(body, 4, stored_len).filter(|_| first != stored_len)?;
        Method::candidates(front.generation, stored).find_map(|method| {
            let mut stream = Solid::new(stored, method).ok()?;
            let script = stream.head(head, &mut budget).ok()?;
            Some(layout::starts_block_table(script, len))
        })
    })
}

/// Position of the file `name` in a set that another file, which `has_file`
/// finds, is read through; `None` for a file to be opened on its own.
#[must_use]
pub fn volume_position(
    _name: &str,
    _data: &[u8],
    _has_file: &dyn Fn(&str) -> bool,
) -> Option<usize> {
    None
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    File,
    Uninstaller(Icons),
}

#[derive(Debug)]
struct Member {
    path: String,
    // Of its item in the data area.
    offset: usize,
    kind: Kind,
    modified: Option<Timestamp>,
    // No other member has the same path.
    alone: bool,
}

// The uninstaller read last. Several names can stand for it, and its items may
// be in a stream that does not go back.
struct Rebuilt {
    offset: usize,
    icons: Icons,
    program: Decoded<(Vec<u8>, &'static str)>,
}

// Where the items are.
#[derive(Clone, Copy)]
enum Area {
    // From `start` to `end` in the file.
    Separate {
        start: usize,
        end: usize,
        method: Option<Method>,
    },
    // In the stream from `start` to `end`, behind the script header.
    Solid {
        start: usize,
        end: usize,
        method: Method,
        script_len: usize,
    },
}

/// Read-only NSIS installer.
///
/// Members are decoded while the installer is visited, or again when one is
/// looked up.
pub struct NsisContainer {
    prefix: String,
    // The file up to the end of the installer.
    data: Vec<u8>,
    base: usize,
    area: Area,
    // The items, if they could be listed without decoding all of them.
    chain: Option<Chain>,
    // By offset.
    members: Vec<Member>,
    index: PathIndex,
    damage: Vec<String>,
    lookup_work: AtomicUsize,
    #[cfg(not(all(feature = "no_std", not(feature = "std"))))]
    kept: std::sync::Mutex<Kept>,
    // Outcome of the latest visit: members left out, and whose reason to give.
    skipped: AtomicUsize,
    first_skipped: AtomicUsize,
    first_reason: AtomicUsize,
    visited: AtomicBool,
}

// Files of a solid installer that lookups have decoded.
#[cfg(not(all(feature = "no_std", not(feature = "std"))))]
#[derive(Default)]
struct Kept {
    // By offset.
    files: FastMap<usize, Vec<u8>>,
    // Of the last file that had to be decoded.
    last: Option<usize>,
}

struct Opened {
    area: Area,
    script: Option<Vec<u8>>,
}

fn unsupported() -> Error {
    Error::unsupported("NSIS variant")
}

// Tells `Separate` from `Solid` data and finds the method.
fn open_area(data: &[u8], front: &Front, end: usize, budget: &mut OutputBudget) -> Result<Opened> {
    let body = data.get(front.body..end).unwrap_or_default();
    let len = front.script_len;
    let separate = |start: usize, end: usize, method| Area::Separate {
        start: front.body + start,
        end: front.body + end,
        method,
    };
    let unpack = |stored: &[u8], budget: &mut OutputBudget| {
        Method::candidates(front.generation, stored).find_map(|method| {
            let script = items::decompress(method, stored, len, budget).ok()?;
            (script.len() == len).then_some((method, script))
        })
    };
    match front.generation {
        Generation::A => {
            let stored = front.script_at;
            let area = separate(stored.min(body.len()), body.len(), Some(Method::Zlib));
            let script = body.get(..stored).and_then(|stored| {
                if len == 0 {
                    copy_of(stored).ok()
                } else {
                    unpack(stored, budget).map(|(_, script)| script)
                }
            });
            return Ok(Opened { area, script });
        }
        Generation::B => {
            let area = separate(0, front.script_at.min(body.len()), Some(Method::Zlib));
            let mut items = Separate::new(body, Some(Method::Zlib));
            let script = items
                .load(front.script_at, budget)
                .ok()
                .filter(|(script, ..)| script.len() == len)
                .and_then(|(script, ..)| copy_of(script).ok());
            return Ok(Opened { area, script });
        }
        Generation::C => {}
    }

    let first = le32_size(body, 0).ok_or_else(unsupported)?;
    if first == len {
        if let Some(script) = slice(body, 4, len) {
            // The other items may still be compressed.
            let start = 4 + len;
            let method = probe(&body[start..], budget);
            return Ok(Opened {
                area: separate(start, body.len(), method),
                script: copy_of(script).ok(),
            });
        }
    }
    let stored_len = first & 0x7FFF_FFFF;
    let compressed = slice(body, 4, stored_len).filter(|_| first != stored_len);
    if let Some((method, script)) = compressed.and_then(|stored| unpack(stored, budget)) {
        return Ok(Opened {
            area: separate(4 + stored_len, body.len(), Some(method)),
            script: Some(script),
        });
    }

    for method in Method::candidates(front.generation, body) {
        let Ok(mut solid) = Solid::new(body, method) else {
            continue;
        };
        if let Ok(script) = solid.script(len, budget) {
            return Ok(Opened {
                area: Area::Solid {
                    start: front.body,
                    end,
                    method,
                    script_len: len,
                },
                script: Some(script),
            });
        }
    }
    // A damaged script header in front of sound items.
    if compressed.is_some() {
        let start = 4 + stored_len;
        if let Some(method) = probe(&body[start..], budget) {
            return Ok(Opened {
                area: separate(start, body.len(), Some(method)),
                script: None,
            });
        }
    }
    Err(unsupported())
}

// The method of the first compressed item in `area` that can be decoded.
fn probe(area: &[u8], budget: &mut OutputBudget) -> Option<Method> {
    let mut at = 0;
    let mut probes = 0;
    while probes < MAX_PROBES {
        let prefix = le32_size(area, at)?;
        let stored = slice(area, at + 4, prefix & 0x7FFF_FFFF)?;
        at += 4 + stored.len();
        if prefix == stored.len() {
            probes += usize::from(stored.is_empty());
            continue;
        }
        probes += 1;
        let found = Method::candidates(Generation::C, stored)
            .find(|&method| items::decompress(method, stored, usize::MAX, budget).is_ok());
        if found.is_some() {
            return found;
        }
    }
    None
}

// The items between `start` and `end`, which may include a checksum.
fn separate_chain(data: &[u8], start: usize, end: usize, whole: bool) -> Chain {
    let mut chain = Chain::default();
    let shorter = end.checked_sub(4).filter(|&end| whole && end >= start);
    if let Some(end) = shorter {
        chain.walk(&data[start..end], 0);
        if !chain.is_broken() {
            return chain;
        }
    }
    let mut full = Chain::default();
    full.walk(&data[start..end], 0);
    if shorter.is_some() && full.is_broken() {
        chain
    } else {
        full
    }
}

impl NsisContainer {
    /// Open `data`, a file called `name`. `sibling` is asked for other files
    /// by name, in the same directory as `name`; NSIS has none.
    ///
    /// # Errors
    ///
    /// Fails if `data` is not in this format, if nothing in it can be made
    /// out, or if `depth` is zero.
    pub fn from_bytes_with_siblings(
        data: &[u8],
        prefix: String,
        depth: u32,
        _name: &str,
        _sibling: &dyn Fn(&str) -> Option<Vec<u8>>,
    ) -> Result<Self> {
        if depth == 0 {
            return Err(Error::MaxDepthExceeded);
        }
        let front =
            Front::find(data).ok_or_else(|| Error::invalid_format("Not an NSIS installer"))?;
        if front.script_len > MAX_SCRIPT {
            return Err(Error::unsupported("NSIS: the script header is too large"));
        }
        let mut damage = Vec::new();
        let end = usize::try_from(front.end)
            .ok()
            .filter(|&end| end <= data.len());
        let whole = end.is_some();
        if !whole {
            damage.push("the end of the installer is missing".into());
        }
        let end = end.unwrap_or(data.len());
        let data = &data[..end];
        let checksum = |present: bool| if present && whole { 4 } else { 0 };

        // Generation C may have a checksum there as well.
        let mut area_end = end;
        if front.generation != Generation::C {
            area_end = end
                .saturating_sub(checksum(front.flags & 1 != 0))
                .max(front.body);
        }
        let mut budget = OutputBudget::for_input(data.len(), OUTPUT_RATIO);
        let Opened { mut area, script } = open_area(data, &front, area_end, &mut budget)?;
        let block_table = || script.as_deref().map(layout::is_block_table);
        if is_uninstaller(&front, block_table) {
            return Err(Error::unsupported("NSIS uninstaller"));
        }

        let mut chain = None;
        if let Area::Separate { start, end, .. } = area {
            let known_end = front.generation != Generation::C;
            chain = Some(match script.as_deref().and_then(old_uninstaller(&front)) {
                Some(gap) if gap <= end - start => {
                    let mut chain = Chain::default();
                    chain.walk(&data[start..start + gap], 0);
                    if !chain.is_broken() && end - start - gap > 4 {
                        chain.walk(&data[start..end], gap + 4);
                    }
                    chain
                }
                _ => separate_chain(data, start, end, whole && !known_end),
            });
        }
        let mut layout = None;
        if let Some(script) = &script {
            if front.generation == Generation::C {
                layout = layout::block_table(script);
            }
            if layout.is_none() {
                // Few and small: these versions are from before 2004.
                let chain = chain.get_or_insert_with(|| {
                    let mut budget = OutputBudget::for_input(data.len(), OUTPUT_RATIO);
                    solid_chain(data, area, &mut budget)
                });
                layout = layout::compact(script, front.generation, front.flags, chain);
            }
        }

        let has_checksum = match (&layout, front.generation) {
            (Some(layout), Generation::C) if layout.new_flags() => front.flags & 4 == 0,
            (None, Generation::C) => match (area, &chain) {
                (Area::Separate { start, end, .. }, Some(chain)) => start + chain.stop() + 4 == end,
                _ => false,
            },
            _ => front.flags & 1 != 0,
        };
        if front.generation == Generation::C {
            let (Area::Separate { end, start, .. } | Area::Solid { end, start, .. }) = &mut area;
            *end = end.saturating_sub(checksum(has_checksum)).max(*start);
        }
        if has_checksum && whole && !front::checksum_matches(data, front.generation) {
            damage.push("the checksum of the installer is wrong".into());
        }

        let mut members = match (&layout, &script) {
            (Some(layout), Some(script)) => {
                let (members, complete) = script::members(script, layout);
                if !complete {
                    damage.push("the file list is too long and incomplete".into());
                }
                members
            }
            _ => {
                let chain = chain.get_or_insert_with(|| {
                    let mut budget = OutputBudget::for_input(data.len(), OUTPUT_RATIO);
                    solid_chain(data, area, &mut budget)
                });
                let members = unnamed(chain);
                if members.is_empty() {
                    return Err(unsupported());
                }
                damage.push("the script is not understood, so the files have no names".into());
                members
            }
        };
        if members.is_empty() {
            damage.push("the installer lists no files".into());
        }
        members.sort_by_key(|member| (member.offset, member.kind != Kind::File));
        if let Some(chain) = chain.as_ref().filter(|_| layout.is_some()) {
            let unused = unused_items(chain, &members);
            if unused > MAX_UNUSED {
                damage.push(format!("{unused} items belong to no file"));
            }
        }
        let mut counts = FastMap::<&str, usize>::default();
        for member in &members {
            *counts.entry(&member.path).or_default() += 1;
        }
        let alone: Vec<bool> = members
            .iter()
            .map(|member| counts.get(member.path.as_str()) == Some(&1))
            .collect();
        for (member, alone) in members.iter_mut().zip(alone) {
            member.alone = alone;
        }

        let work = (data.len() as u64)
            .saturating_mul(LOOKUP_RATIO)
            .max(LOOKUP_FLOOR)
            / LOOKUP_UNIT;
        Ok(Self {
            prefix,
            data: copy_of(data)
                .map_err(|_| Error::decompression("NSIS: cannot allocate a copy"))?,
            base: front.base,
            area,
            chain,
            index: PathIndex::new(members.iter().map(|member| member.path.as_str())),
            members,
            damage,
            lookup_work: AtomicUsize::new(usize::try_from(work).unwrap_or(usize::MAX)),
            #[cfg(not(all(feature = "no_std", not(feature = "std"))))]
            kept: std::sync::Mutex::default(),
            skipped: AtomicUsize::new(0),
            first_skipped: AtomicUsize::new(0),
            first_reason: AtomicUsize::new(0),
            visited: AtomicBool::new(false),
        })
    }

    // NSIS has no sets of files.
    pub(crate) const fn consumed_siblings(&self) -> &[String] {
        &[]
    }

    // Keeps `data`, that of `member`, which `items` gave last. If lookups go
    // forward, keeps the files behind it as well.
    #[cfg(not(all(feature = "no_std", not(feature = "std"))))]
    fn keep(&self, member: &Member, data: &[u8], items: &mut Items<'_>, budget: &mut OutputBudget) {
        let (Items::Solid(solid), Ok(mut kept)) = (items, self.kept.lock()) else {
            return;
        };
        let forward = kept
            .last
            .replace(member.offset)
            .is_some_and(|last| last < member.offset);
        kept.files.clear();
        let mut left = MAX_KEPT;
        let mut keep = |offset: usize, data: &[u8]| {
            let room = left.checked_sub(data.len().saturating_add(KEPT_CHARGE));
            let copy = room.and_then(|_| copy_of(data).ok());
            if let (Some(room), Some(copy)) = (room, copy) {
                left = room;
                kept.files.insert(offset, copy);
            }
            left
        };
        let mut left = keep(member.offset, data);
        if !forward {
            return;
        }
        let from = self
            .members
            .partition_point(|other| other.offset <= member.offset);
        let mut last = member.offset;
        for next in &self.members[from..] {
            if next.kind != Kind::File || next.offset == last {
                continue;
            }
            last = next.offset;
            let fits = solid
                .seek(next.offset, budget)
                .is_ok_and(|len| len.saturating_add(KEPT_CHARGE) <= left);
            if !fits {
                return;
            }
            let Ok((data, ..)) = solid.load(next.offset, budget) else {
                return;
            };
            left = keep(next.offset, data);
        }
    }

    #[cfg(not(all(feature = "no_std", not(feature = "std"))))]
    fn kept(&self, member: &Member) -> Option<Vec<u8>> {
        let kept = self.kept.lock().ok()?;
        let data = kept.files.get(&member.offset);
        copy_of(data.filter(|_| member.kind == Kind::File)?).ok()
    }

    // `member` out of `items`, which have to be used in ascending order.
    fn load<'a>(
        &self,
        member: &Member,
        items: &'a mut Items<'_>,
        rebuilt: &'a mut Option<Rebuilt>,
        budget: &mut OutputBudget,
    ) -> Decoded<(&'a [u8], &'static str)> {
        let bare = member.kind == Kind::Uninstaller(Icons::InData);
        if let Some(chain) = self.chain.as_ref().filter(|_| !bare) {
            if chain.position(member.offset).is_none() {
                return Err(if chain.may_hold(member.offset) {
                    Why::Truncated
                } else {
                    Why::NoItem
                });
            }
        }
        match member.kind {
            Kind::File => {
                let (data, _, method) = items.load(member.offset, budget)?;
                Ok((data, method))
            }
            Kind::Uninstaller(icons) => {
                let known = rebuilt
                    .take()
                    .filter(|known| (known.offset, known.icons) == (member.offset, icons));
                let known = rebuilt.insert(known.unwrap_or_else(|| {
                    let area = match self.area {
                        Area::Separate { start, end, .. } => &self.data[start..end],
                        Area::Solid { .. } => &[],
                    };
                    let stub = &self.data[..self.base];
                    let offset = member.offset;
                    Rebuilt {
                        offset,
                        icons,
                        program: uninstaller::rebuild(stub, items, area, offset, icons, budget),
                    }
                }));
                match &known.program {
                    Ok((data, method)) => Ok((data, method)),
                    Err(why) => Err(*why),
                }
            }
        }
    }

    fn visit_members(
        &self,
        note: &mut dyn FnMut(usize, Why),
        visitor: &mut dyn FnMut(&Entry<'_>) -> Result<bool>,
    ) -> Result<()> {
        let mut budget = OutputBudget::for_input(self.data.len(), OUTPUT_RATIO);
        let mut items = items_of(&self.data, self.area, &mut budget);
        let mut rebuilt = None;
        for (number, member) in self.members.iter().enumerate() {
            let loaded = match &mut items {
                Ok(items) => self.load(member, items, &mut rebuilt, &mut budget),
                Err(why) => Err(*why),
            };
            // An item that several names share is not decoded again.
            let shared = number > 0 && self.members[number - 1].offset == member.offset;
            let loaded = loaded.and_then(|(data, method)| {
                if shared || method == "stored" {
                    budget.charge(data.len(), "").map_err(|_| Why::OverBudget)?;
                }
                Ok((data, method))
            });
            let (data, method) = match loaded {
                Ok(loaded) => loaded,
                Err(why) => {
                    note(number, why);
                    continue;
                }
            };
            let path = format!("{}/{}", self.prefix, member.path);
            let metadata = Metadata::new()
                .with_compression_method(method)
                .with_modified(member.modified);
            let entry = Entry::new(&path, &self.prefix, data).with_metadata(&metadata);
            if !visitor(&entry)? {
                break;
            }
        }
        Ok(())
    }

    fn find(&self, path: &str) -> Option<&Member> {
        self.members.get(self.index.find(path)?)
    }
}

// The offset of the bare number in front of the icon in generation A.
fn old_uninstaller(front: &Front) -> impl Fn(&[u8]) -> Option<usize> + use<> {
    const WORD: usize = 43;
    let applies = front.generation == Generation::A;
    move |script| le32_size(script, WORD * 4).filter(|&at| applies && at != u32::MAX as usize)
}

fn items_of<'a>(data: &'a [u8], area: Area, budget: &mut OutputBudget) -> Decoded<Items<'a>> {
    match area {
        Area::Separate { start, end, method } => {
            Ok(Items::Separate(Separate::new(&data[start..end], method)))
        }
        Area::Solid {
            start,
            end,
            method,
            script_len,
        } => {
            let mut solid = Solid::new(&data[start..end], method)?;
            solid.skip_script(script_len, budget)?;
            Ok(Items::Solid(Box::new(solid)))
        }
    }
}

fn solid_chain(data: &[u8], area: Area, budget: &mut OutputBudget) -> Chain {
    match items_of(data, area, budget) {
        Ok(Items::Solid(mut solid)) => solid.chain(budget),
        _ => Chain::default(),
    }
}

// Every item that is not empty, under a number.
fn unnamed(chain: &Chain) -> Vec<Member> {
    let starts = chain.starts();
    let ends = starts.iter().skip(1).copied().chain([chain.stop()]);
    starts
        .iter()
        .zip(ends)
        .enumerate()
        .filter(|(_, (start, end))| end.saturating_sub(**start) > 4)
        .map(|(index, (&offset, _))| Member {
            path: format!("data/{:04}.bin", index + 1),
            offset,
            kind: Kind::File,
            modified: None,
            alone: true,
        })
        .collect()
}

// Items that no member uses. `members` are sorted by offset.
fn unused_items(chain: &Chain, members: &[Member]) -> usize {
    let mut used: Vec<usize> = members.iter().map(|member| member.offset).collect();
    used.dedup();
    chain
        .starts()
        .iter()
        .filter(|start| used.binary_search(start).is_err())
        .count()
}

impl Container for NsisContainer {
    fn prefix(&self) -> &str {
        &self.prefix
    }

    fn visit(&self, visitor: &mut dyn FnMut(&Entry<'_>) -> Result<bool>) -> Result<()> {
        let mut skipped = 0;
        let mut first = (0, Why::Damaged);
        let result = self.visit_members(
            &mut |number, why| {
                if skipped == 0 {
                    first = (number, why);
                }
                skipped += 1;
            },
            visitor,
        );
        self.skipped.store(skipped, Ordering::Relaxed);
        self.first_skipped.store(first.0, Ordering::Relaxed);
        self.first_reason.store(first.1 as usize, Ordering::Relaxed);
        self.visited.store(true, Ordering::Release);
        result
    }

    // Damage to members is only known once they have been visited.
    fn skipped_entries(&self) -> Option<String> {
        let mut parts = self.damage.clone();
        let skipped = self.skipped.load(Ordering::Relaxed);
        if self.visited.load(Ordering::Acquire) && skipped > 0 {
            let member = self.members.get(self.first_skipped.load(Ordering::Relaxed));
            let why = Why::ALL.get(self.first_reason.load(Ordering::Relaxed));
            if let (Some(member), Some(why)) = (member, why) {
                let more = match skipped - 1 {
                    0 => String::new(),
                    others => format!(" (and {others} more files were left out)"),
                };
                parts.push(format!("'{}' {}{more}", member.path, why.text()));
            }
        }
        (!parts.is_empty()).then(|| format!("NSIS: {}", parts.join("; ")))
    }

    fn info(&self) -> ContainerInfo {
        ContainerInfo {
            path: self.prefix.clone(),
            format: ContainerFormat::Nsis,
            entry_count: Some(self.members.len()),
        }
    }

    fn read_file(&self, path: &str) -> Option<Cow<'_, [u8]>> {
        let member = self.find(path)?;
        #[cfg(not(all(feature = "no_std", not(feature = "std"))))]
        if let Some(data) = self.kept(member) {
            return Some(Cow::Owned(data));
        }
        let work = self.lookup_work.load(Ordering::Relaxed);
        let mut budget = OutputBudget::for_input(self.data.len(), OUTPUT_RATIO);
        let allowed = (work as u64).saturating_mul(LOOKUP_UNIT);
        let reserved = budget.remaining().saturating_sub(allowed);
        budget.charge(usize::try_from(reserved).ok()?, "").ok()?;

        let before = budget.remaining();
        let mut rebuilt = None;
        let data = items_of(&self.data, self.area, &mut budget).and_then(|mut items| {
            let (data, _) = self.load(member, &mut items, &mut rebuilt, &mut budget)?;
            let data = copy_of(data)?;
            #[cfg(not(all(feature = "no_std", not(feature = "std"))))]
            if member.kind == Kind::File {
                self.keep(member, &data, &mut items, &mut budget);
            }
            Ok(data)
        });
        let spent = (before - budget.remaining()).div_ceil(LOOKUP_UNIT);
        // An update lost to another thread only makes the bound looser.
        self.lookup_work.store(
            work.saturating_sub(usize::try_from(spent).unwrap_or(usize::MAX)),
            Ordering::Relaxed,
        );
        data.ok().map(Cow::Owned)
    }

    fn has_file(&self, path: &str) -> bool {
        self.find(path).is_some()
    }

    fn read_cue_file(&self, sheet: &str, name: &str, limit: u64) -> Option<Cow<'_, [u8]>> {
        let path = match sheet.rsplit_once('/') {
            Some((directory, _)) => format!("{directory}/{name}"),
            None => name.into(),
        };
        self.read_file(&path)
            .filter(|data| data.len() as u64 <= limit)
    }

    fn sibling_key(&self, path: &str) -> String {
        self.index.key(path)
    }

    // Members are not kept, so a name must lead back to the entry it is of.
    fn replay_matches(&self, path: &str, _data: &[u8]) -> bool {
        self.find(path).is_some_and(|member| member.alone)
    }
}

#[cfg(test)]
mod tests;
