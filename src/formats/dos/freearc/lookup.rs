// Members by name, decoded on demand: volumes of a set stored in the archive
// are asked for while one of them is being visited.

#[cfg(not(all(feature = "no_std", not(feature = "std"))))]
use std::sync::Mutex;

use super::codec::{self, Obstacle};
use super::{Block, CrcTables, Member, Solid, checksum};
use crate::compat::{Cow, FastMap, String, Vec};
use crate::limits::max_decompressed_size;

// Bytes kept of the volumes that one lookup decoded along the way. Containers
// are shared between threads, so without a mutex nothing is kept.
const KEPT: usize = if cfg!(all(feature = "no_std", not(feature = "std"))) {
    0
} else {
    256 << 20
};
// Unit of the work counter, so that it fits a 32-bit `usize`.
const UNIT: u64 = 1024;
// Output that all lookups together may decode, relative to the archive's.
const WORK_RATIO: u64 = 8;
const WORK_FLOOR: u64 = 64 << 20;

#[derive(Clone, Copy)]
pub(super) struct Named {
    block: usize,
    member: usize,
    // No other member has the same name.
    pub(super) alone: bool,
}

#[derive(Default)]
pub(super) struct Names(FastMap<String, Named>);

impl Names {
    pub(super) fn new(blocks: &[Block], path: impl Fn(&Member) -> String) -> Self {
        let mut names = FastMap::<String, Named>::default();
        for (block, held) in blocks.iter().enumerate() {
            let unreadable = matches!(
                codec::obstacle(&held.method),
                Some((_, Obstacle::Encrypted | Obstacle::NoData))
            );
            for (member, file) in held.members.iter().enumerate() {
                if file.is_directory || unreadable {
                    continue;
                }
                names
                    .entry(path(file).to_lowercase())
                    .and_modify(|named| named.alone = false)
                    .or_insert(Named {
                        block,
                        member,
                        alone: true,
                    });
            }
        }
        Self(names)
    }

    pub(super) fn find(&self, path: &str) -> Option<Named> {
        self.0.get(&path.to_lowercase()).copied()
    }
}

// (block, member) and contents.
type Kept = Vec<(usize, usize, Vec<u8>)>;

// What the latest lookup decoded of its set.
#[derive(Default)]
pub(super) struct Cache {
    #[cfg(not(all(feature = "no_std", not(feature = "std"))))]
    kept: Mutex<Kept>,
}

impl Cache {
    // `None` if it is in use, which only costs decoding again.
    #[cfg(not(all(feature = "no_std", not(feature = "std"))))]
    fn with<T>(&self, action: impl FnOnce(&mut Kept) -> T) -> Option<T> {
        Some(action(&mut *self.kept.try_lock().ok()?))
    }

    #[cfg(all(feature = "no_std", not(feature = "std")))]
    #[allow(clippy::unused_self)]
    fn with<T>(&self, _action: impl FnOnce(&mut Kept) -> T) -> Option<T> {
        None
    }
}

// Work allowed for all lookups, in units of `UNIT`.
pub(super) fn work(blocks: &[Block], visit_budget: u64) -> usize {
    let listed = blocks
        .iter()
        .flat_map(|block| &block.members)
        .fold(0u64, |sum, member| sum.saturating_add(member.size));
    let work = listed
        .saturating_mul(WORK_RATIO)
        .saturating_add(WORK_FLOOR)
        .min(visit_budget);
    usize::try_from(work / UNIT).unwrap_or(usize::MAX)
}

pub(super) const fn bytes(units: usize) -> u64 {
    (units as u64).saturating_mul(UNIT)
}

pub(super) fn units(bytes: u64) -> usize {
    usize::try_from(bytes.div_ceil(UNIT)).unwrap_or(usize::MAX)
}

// The part of a file name that the volumes of a set share: no extension, no
// `.part` number and no number at the end.
fn set_name(member: &Member) -> String {
    let name = member.name.to_lowercase();
    let stem = name
        .rsplit_once('.')
        .map_or(name.as_str(), |(stem, _)| stem);
    let stem = stem.trim_end_matches(|c: char| c.is_ascii_digit());
    String::from(stem.strip_suffix(".part").unwrap_or(stem))
}

pub(super) struct Lookup<'a> {
    pub(super) archive: &'a [u8],
    pub(super) blocks: &'a [Block],
    pub(super) tables: &'static CrcTables,
    pub(super) cache: &'a Cache,
}

impl<'a> Lookup<'a> {
    pub(super) fn size(&self, named: Named) -> u64 {
        self.blocks[named.block].members[named.member].size
    }

    fn intact(&self, member: &Member, data: &[u8]) -> bool {
        checksum(self.tables, data) == member.crc
    }

    // Contents of a member, taking what it decodes off `work` bytes.
    pub(super) fn read(&self, named: Named, work: &mut u64) -> Option<Cow<'a, [u8]>> {
        let block = &self.blocks[named.block];
        let wanted = &block.members[named.member];
        let size = usize::try_from(wanted.size)
            .ok()
            .filter(|&size| size <= max_decompressed_size())?;
        if block.method == "storing" {
            let before = block.members[..named.member]
                .iter()
                .try_fold(0u64, |sum, member| sum.checked_add(member.size))?;
            let start = block.start.checked_add(usize::try_from(before).ok()?)?;
            let end = start
                .checked_add(size)
                .filter(|&end| end <= block.start + block.packed)?;
            *work = work.checked_sub(wanted.size)?;
            let data = &self.archive[start..end];
            return self.intact(wanted, data).then_some(Cow::Borrowed(data));
        }

        let place = (named.block, named.member);
        let kept = self.cache.with(|kept| {
            kept.iter()
                .find(|(block, member, _)| (*block, *member) == place)
                .map(|(_, _, data)| data.clone())
        });
        if let Some(data) = kept.flatten() {
            *work = work.checked_sub(wanted.size)?;
            return Some(Cow::Owned(data));
        }

        // Later volumes in the same block are decoded in the same go.
        let set = set_name(wanted);
        let mut room = KEPT.saturating_sub(size) as u64;
        let mut picked = Vec::new();
        for (index, member) in block.members.iter().enumerate().skip(named.member + 1) {
            if member.is_directory
                || member.directory != wanted.directory
                || set_name(member) != set
            {
                continue;
            }
            let Some(left) = room.checked_sub(member.size) else {
                break;
            };
            room = left;
            picked.push(index);
        }
        // Old contents go first, so that both are never held.
        self.cache.with(Vec::clear);
        let mut solid = Solid::open(block, self.archive);
        for member in &block.members[..named.member] {
            solid.member(member.size, None, work).ok()?;
        }
        let mut data = Vec::new();
        solid.member(wanted.size, Some(&mut data), work).ok()?;
        if !self.intact(wanted, &data) {
            return None;
        }

        let mut kept = Kept::new();
        let mut at = named.member + 1;
        for index in picked {
            let mut volume = Vec::new();
            let read = block.members[at..index]
                .iter()
                .try_for_each(|member| solid.member(member.size, None, work))
                .and_then(|()| solid.member(block.members[index].size, Some(&mut volume), work));
            if read.is_err() {
                break;
            }
            if self.intact(&block.members[index], &volume) {
                kept.push((named.block, index, volume));
            }
            at = index + 1;
        }
        if !kept.is_empty() {
            self.cache.with(|cache| *cache = kept);
        }
        Some(Cow::Owned(data))
    }
}
