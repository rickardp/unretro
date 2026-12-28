// Members by name, decoded on demand: volumes of a set stored in the archive
// and AppleDouble files are asked for while the archive is being visited.

#[cfg(not(all(feature = "no_std", not(feature = "std"))))]
use std::sync::Mutex;

use super::codec::{self, Obstacle};
use super::work::Work;
use super::{
    BAD_CRC, Block, CUT_SHORT, CrcTables, Member, OVER_BUDGET, Solid, TOO_LARGE, checksum,
};
use crate::compat::{Cow, FastMap, String, Vec};
use crate::limits::max_decompressed_size;

// Whether decoded members can be kept. Containers are shared between threads,
// so without a mutex nothing is.
const KEEPS: bool = cfg!(not(all(feature = "no_std", not(feature = "std"))));
// Bytes kept of the volumes that one lookup decoded along the way, and of
// AppleDouble files.
const KEPT: u64 = 256 << 20;
const KEPT_SIDECARS: u64 = 64 << 20;
// Unit of the work counter, so that it fits a 32-bit `usize`.
const UNIT: u64 = 1024;
// Output that all lookups together may decode, relative to the archive's.
const WORK_RATIO: u64 = 8;
const WORK_FLOOR: u64 = 64 << 20;
// Work of looking at a member of the block.
const MEMBER_WORK: u64 = 16;
// Names tried that have the same hash.
const MAX_CANDIDATES: usize = 16;

#[derive(Clone, Copy)]
pub(super) struct Named {
    block: usize,
    member: usize,
    // No other member has the same name.
    pub(super) alone: bool,
    #[cfg_attr(not(feature = "macintosh"), allow(dead_code))]
    pub(super) exact: bool,
}

fn lower(text: &str) -> impl Iterator<Item = char> + '_ {
    text.chars().flat_map(char::to_lowercase)
}

// FNV-1a over lowercase characters.
fn hash(state: u64, text: &str) -> u64 {
    lower(text).fold(state, |state, c| {
        (state ^ u64::from(c)).wrapping_mul(0x0100_0000_01b3)
    })
}

const HASH_START: u64 = 0xcbf2_9ce4_8422_2325;

// Hash of the path, block and member, sorted. Paths would repeat the folders.
#[derive(Default)]
pub(super) struct Names(Vec<(u64, u32, u32)>);

impl Names {
    pub(super) const ENTRY: usize = size_of::<(u64, u32, u32)>();

    // `None` if it does not fit in memory.
    pub(super) fn new(blocks: &[Block], directories: &[String]) -> Option<Self> {
        let mut starts = Vec::new();
        starts.try_reserve_exact(directories.len()).ok()?;
        starts.extend(directories.iter().map(|directory| {
            if directory.is_empty() {
                HASH_START
            } else {
                hash(hash(HASH_START, directory), "/")
            }
        }));
        let mut names = Vec::new();
        let count = blocks.iter().map(|block| block.members.len()).sum();
        names.try_reserve_exact(count).ok()?;
        for (block, held) in (0..).zip(blocks) {
            if matches!(
                codec::obstacle(&held.method),
                Some((_, Obstacle::Encrypted | Obstacle::NoData))
            ) {
                continue;
            }
            for (member, file) in (0..).zip(&held.members) {
                if !file.is_directory {
                    let start = starts[file.directory as usize];
                    names.push((hash(start, &file.name), block, member));
                }
            }
        }
        names.sort_unstable();
        Some(Self(names))
    }

    pub(super) fn find(
        &self,
        path: &str,
        blocks: &[Block],
        directories: &[String],
    ) -> Option<Named> {
        let wanted = hash(HASH_START, path);
        let first = self.0.partition_point(|&(hash, ..)| hash < wanted);
        let equal = || self.0[first..].iter().take_while(|entry| entry.0 == wanted);
        let alone = equal().take(2).count() == 1;
        let mut folded = None;
        for &(_, block, member) in equal().take(MAX_CANDIDATES) {
            let (block, member) = (block as usize, member as usize);
            let file = &blocks[block].members[member];
            let directory = &directories[file.directory as usize];
            let slash = if directory.is_empty() { "" } else { "/" };
            let parts = [directory.as_str(), slash, file.name.as_str()];
            let exact = path.chars().eq(parts.iter().flat_map(|part| part.chars()));
            if !exact && (folded.is_some() || !lower(path).eq(parts.into_iter().flat_map(lower))) {
                continue;
            }
            let named = Named {
                block,
                member,
                alone,
                exact,
            };
            if exact {
                return Some(named);
            }
            folded = Some(named);
        }
        folded
    }
}

#[derive(Default)]
struct Kept {
    // What the latest lookup decoded of its set: block, member and contents.
    volumes: Vec<(usize, usize, Vec<u8>)>,
    // AppleDouble files by block and member, `None` if damaged.
    sidecars: FastMap<(usize, usize), Option<Vec<u8>>>,
    sidecar_bytes: u64,
}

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

fn is_sidecar(member: &Member) -> bool {
    !member.is_directory && member.name.starts_with("._")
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

    // Contents of a member, or why there are none. Decoded bytes are taken
    // off `budget`, what the stages of the method produce off `work`.
    pub(super) fn read(
        &self,
        named: Named,
        budget: &mut u64,
        work: &Work,
    ) -> Result<Cow<'a, [u8]>, usize> {
        let block = &self.blocks[named.block];
        let wanted = &block.members[named.member];
        if wanted.size > max_decompressed_size() as u64 {
            return Err(TOO_LARGE);
        }
        let mut spend = |bytes: u64| -> Result<(), usize> {
            *budget = budget.checked_sub(bytes).ok_or(OVER_BUDGET)?;
            Ok(())
        };
        if block.method == "storing" {
            let end = wanted
                .offset
                .checked_add(wanted.size)
                .filter(|&end| end <= block.packed as u64)
                .ok_or(CUT_SHORT)?;
            spend(wanted.size)?;
            // Both are at most `packed`.
            let range = block.start + wanted.offset as usize..block.start + end as usize;
            let data = &self.archive[range];
            return if self.intact(wanted, data) {
                Ok(Cow::Borrowed(data))
            } else {
                Err(BAD_CRC)
            };
        }

        let sidecar = is_sidecar(wanted);
        let kept = self.cache.with(|kept| {
            if sidecar {
                return kept.sidecars.get(&(named.block, named.member)).cloned();
            }
            kept.volumes
                .iter()
                .find(|(block, member, _)| (*block, *member) == (named.block, named.member))
                .map(|(_, _, data)| Some(data.clone()))
        });
        if let Some(data) = kept.flatten() {
            spend(wanted.size)?;
            return data.map(Cow::Owned).ok_or(BAD_CRC);
        }

        work.charge(block.members.len() as u64 * MEMBER_WORK)
            .map_err(|_| OVER_BUDGET)?;
        let picked = if !KEEPS {
            Vec::from([named.member])
        } else if sidecar {
            Self::sidecars(block, named.member)
        } else {
            Self::volumes(block, named.member)
        };
        // Old contents go first, so that both are never held.
        let bytes = picked.iter().fold(0u64, |sum, &index| {
            sum.saturating_add(block.members[index].size)
        });
        self.cache.with(|kept| {
            if !sidecar {
                kept.volumes = Vec::new();
            } else if kept.sidecar_bytes.saturating_add(bytes) > KEPT_SIDECARS {
                kept.sidecars = FastMap::default();
                kept.sidecar_bytes = 0;
            }
        });

        let mut solid = Solid::open(block, self.archive, *budget, work);
        let mut found = None;
        let mut at = 0;
        for index in picked {
            let member = &block.members[index];
            let mut data = Vec::new();
            let read = block.members[at..index]
                .iter()
                .try_for_each(|member| solid.member(member.size, None, budget))
                .and_then(|()| solid.member(member.size, Some(&mut data), budget));
            if let Err(why) = read {
                return found.unwrap_or(Err(why));
            }
            at = index + 1;
            let data = self.intact(member, &data).then_some(data);
            if index == named.member {
                if !sidecar {
                    found = Some(Ok(Cow::Owned(data.ok_or(BAD_CRC)?)));
                    continue;
                }
                found = Some(data.clone().map(Cow::Owned).ok_or(BAD_CRC));
            }
            self.cache.with(|kept| {
                if sidecar && member.size <= KEPT_SIDECARS {
                    kept.sidecar_bytes += member.size;
                    kept.sidecars.insert((named.block, index), data);
                } else if let Some(data) = data.filter(|_| !sidecar) {
                    kept.volumes.push((named.block, index, data));
                }
            });
        }
        found.unwrap_or(Err(CUT_SHORT))
    }

    // `wanted` and later volumes, to be decoded in the same go.
    fn volumes(block: &Block, wanted: usize) -> Vec<usize> {
        let first = &block.members[wanted];
        let set = set_name(first);
        let mut room = KEPT.saturating_sub(first.size);
        let mut picked = Vec::from([wanted]);
        for (index, member) in block.members.iter().enumerate().skip(wanted + 1) {
            if member.is_directory || member.directory != first.directory || set_name(member) != set
            {
                continue;
            }
            let Some(left) = room.checked_sub(member.size) else {
                break;
            };
            room = left;
            picked.push(index);
        }
        picked
    }

    // All AppleDouble files of the block, or `wanted` and those after it if
    // there are too many: every file of the archive may have one.
    fn sidecars(block: &Block, wanted: usize) -> Vec<usize> {
        let from = |start: usize| {
            let members = block.members.iter().enumerate().skip(start);
            members.filter(|(_, member)| is_sidecar(member))
        };
        let total = from(0).fold(0u64, |sum, (_, member)| sum.saturating_add(member.size));
        let start = if total <= KEPT_SIDECARS { 0 } else { wanted };
        let mut room = KEPT_SIDECARS;
        from(start)
            .take_while(|&(index, member)| {
                let left = room.checked_sub(member.size);
                room = left.unwrap_or(0);
                index == wanted || left.is_some()
            })
            .map(|(index, _)| index)
            .collect()
    }
}
