#[cfg(feature = "edit")]
pub(crate) mod edit;

use crate::compat::{Arc, String, Vec, format, vec};
use crate::error::{Error, Result};
use crate::format::ContainerFormat;
use crate::limits::OutputBudget;
use crate::sanitize_archive_path;
use crate::{Container, ContainerInfo, Entry, Metadata, Timestamp};

// =============================================================================
// Constants
// =============================================================================

const BLOCK_SIZE: usize = 512;

/// Hash table / block pointer table entries in a 512-byte block.
const TABLE_ENTRIES: usize = 72;

// Volumes on hard disks. The table fills the block up to the last 200 bytes.
const BLOCK_SIZES: [usize; 7] = [512, 1024, 2048, 4096, 8192, 16_384, 32_768];
const TABLE_OVERHEAD: usize = 56;

const T_HEADER: u32 = 2;
const T_DATA: u32 = 8;
const T_LIST: u32 = 16;

const ST_ROOT: i32 = 1;
const ST_USERDIR: i32 = 2;
const ST_SOFTLINK: i32 = 3;
const ST_LINKDIR: i32 = 4;
const ST_FILE: i32 = -3;
const ST_LINKFILE: i32 = -4;

// Block field offsets (big-endian longs), in 512-byte blocks. In larger ones
// the fields behind the table keep their distance from the end of the block.
const OFF_TYPE: usize = 0;
const OFF_HT_SIZE: usize = 12;
const OFF_TABLE: usize = 24;
// Data block pointers are stored backwards from the end of the table.
const OFF_TABLE_LAST: usize = OFF_TABLE + (TABLE_ENTRIES - 1) * 4;
#[cfg(any(test, feature = "edit"))]
const OFF_BYTE_SIZE: usize = 324;
const OFF_NAME_LEN: usize = 432;
#[cfg(any(test, feature = "edit"))]
const OFF_HASH_CHAIN: usize = 496;
#[cfg(any(test, feature = "edit"))]
const OFF_EXTENSION: usize = 504;
#[cfg(any(test, feature = "edit"))]
const OFF_SEC_TYPE: usize = 508;

const MAX_NAME_LEN: usize = 30;

/// OFS data blocks carry a 24-byte header before the payload.
const OFS_DATA_HEADER: usize = 24;

const DD_ROOT_BLOCK: u32 = 880;
const HD_ROOT_BLOCK: u32 = 1760;

const MAX_DIR_DEPTH: u32 = 32;
const MAX_HARD_DISK_DIR_DEPTH: u32 = 64;

// Distances from the end of a block.
const END_BITMAP: usize = 196;
const END_SIZE: usize = 188;
const END_LONG_NAME: usize = 184;
const END_DATE: usize = 92;
const END_NAME: usize = 80;
const END_LONG_DATE: usize = 60;
const END_REAL_ENTRY: usize = 44;
const END_CHAIN: usize = 16;
const END_PARENT: usize = 12;
const END_EXTENSION: usize = 8;

// Name and comment share 112 bytes, with a length byte each.
const MAX_LONG_NAME_LEN: usize = 110;

// Roots whose contents are compared with the volume.
const MAX_ROOT_CANDIDATES: usize = 64;

// Hard links repeat the contents of their target.
const HARD_DISK_BUDGET_RATIO: u64 = 2;

// =============================================================================
// Block helpers
// =============================================================================

fn block(data: &[u8], number: u32) -> Option<&[u8]> {
    let start = (number as usize).checked_mul(BLOCK_SIZE)?;
    data.get(start..start.checked_add(BLOCK_SIZE)?)
}

fn be32(block: &[u8], offset: usize) -> u32 {
    u32::from_be_bytes([
        block[offset],
        block[offset + 1],
        block[offset + 2],
        block[offset + 3],
    ])
}

/// The long that starts `distance` bytes before the end of the block.
fn from_end(block: &[u8], distance: usize) -> u32 {
    be32(block, block.len() - distance)
}

#[allow(clippy::cast_possible_wrap)]
fn sec_type(block: &[u8]) -> i32 {
    from_end(block, 4) as i32
}

/// All longs of a header block sum to zero.
fn checksum_ok(block: &[u8]) -> bool {
    block.chunks_exact(4).fold(0u32, |sum, c| {
        sum.wrapping_add(u32::from_be_bytes([c[0], c[1], c[2], c[3]]))
    }) == 0
}

fn block_count(data: &[u8]) -> u32 {
    u32::try_from(data.len() / BLOCK_SIZE).unwrap_or(u32::MAX)
}

fn is_root_block(data: &[u8], number: u32) -> bool {
    if number < 2 {
        return false;
    }
    block(data, number).is_some_and(|b| {
        be32(b, OFF_TYPE) == T_HEADER
            && sec_type(b) == ST_ROOT
            && be32(b, OFF_HT_SIZE) == TABLE_ENTRIES as u32
            && b[OFF_NAME_LEN] as usize <= MAX_NAME_LEN
            && checksum_ok(b)
    })
}

// The root of a floppy image, also of an over- or under-dumped one.
fn find_root_block(data: &[u8]) -> Option<u32> {
    if data.len() < 3 * BLOCK_SIZE || &data[..3] != b"DOS" || data[3] > 7 {
        return None;
    }
    let blocks = block_count(data);
    // Middle of the volume (two reserved blocks), then the boot block's own
    // pointer, then the floppy defaults for over- or under-dumped images.
    [
        blocks.div_ceil(2),
        blocks / 2,
        be32(data, 8),
        DD_ROOT_BLOCK,
        HD_ROOT_BLOCK,
    ]
    .into_iter()
    .find(|&candidate| is_root_block(data, candidate))
}

struct Volume<'a> {
    data: &'a [u8],
    block_size: usize,
    root: u32,
    // Read and edited as before hard disks were supported.
    floppy: bool,
}

fn block_of(data: &[u8], size: usize, number: u32) -> Option<&[u8]> {
    let start = usize::try_from(number).ok()?.checked_mul(size)?;
    data.get(start..start.checked_add(size)?)
}

fn is_dos_type(data: &[u8]) -> bool {
    match data.get(..4) {
        Some([b'D', b'O', b'S', kind]) => *kind <= 7,
        // Multi-user file system.
        Some([b'm', b'u', b'F', kind]) => *kind <= 5 || *kind == b'S',
        _ => false,
    }
}

const fn has_long_names(data: &[u8]) -> bool {
    data[0] == b'D' && data[3] >= 6
}

fn is_possible_root(block: &[u8]) -> bool {
    be32(block, OFF_TYPE) == T_HEADER
        && be32(block, OFF_HT_SIZE) as usize == block.len() / 4 - TABLE_OVERHEAD
        && sec_type(block) == ST_ROOT
        && (1..=MAX_NAME_LEN).contains(&usize::from(block[block.len() - END_NAME]))
        && checksum_ok(block)
}

impl<'a> Volume<'a> {
    fn find(data: &'a [u8]) -> Option<Self> {
        if !is_dos_type(data) {
            return None;
        }
        let floppy = |root| Self {
            data,
            block_size: BLOCK_SIZE,
            root,
            floppy: !has_long_names(data) && data[0] == b'D',
        };
        // 80 to 84 cylinders. Such an image counts as a floppy even if none of
        // its files is intact.
        let blocks = data.len() / BLOCK_SIZE;
        if matches!(blocks, 1760..=1848 | 3520..=3696) {
            if let Some(root) = find_root_block(data) {
                return Some(floppy(root));
            }
        }

        if let Some((block_size, root)) = near_middle(data).or_else(|| search(data)) {
            let is_floppy =
                block_size == BLOCK_SIZE && [DD_ROOT_BLOCK, HD_ROOT_BLOCK].contains(&root);
            return Some(if is_floppy {
                floppy(root)
            } else {
                Self {
                    data,
                    block_size,
                    root,
                    floppy: false,
                }
            });
        }

        // A floppy image that lost most of its files.
        if blocks < HD_ROOT_BLOCK as usize * 2 {
            return [DD_ROOT_BLOCK, HD_ROOT_BLOCK]
                .into_iter()
                .find(|&root| {
                    is_root_block(data, root) && root_entries(data, BLOCK_SIZE, root).0 > 0
                })
                .map(floppy);
        }
        None
    }

    fn block(&self, number: u32) -> Option<&'a [u8]> {
        block_of(self.data, self.block_size, number)
    }

    fn blocks(&self) -> u32 {
        u32::try_from(self.data.len() / self.block_size).unwrap_or(u32::MAX)
    }
}

// The root is in the middle of the volume, give or take the reserved blocks
// and sectors behind the volume.
fn near_middle(data: &[u8]) -> Option<(usize, u32)> {
    for size in BLOCK_SIZES {
        let count = data.len() / size;
        for number in [
            count.div_ceil(2),
            count / 2,
            (count / 2).saturating_sub(1),
            count.div_ceil(2) + 1,
        ] {
            let Ok(number) = u32::try_from(number) else {
                continue;
            };
            if number > 0
                && block_of(data, size, number).is_some_and(is_possible_root)
                && is_root_in_use(data, size, number)
            {
                return Some((size, number));
            }
        }
    }
    None
}

// Any root in the volume, the one closest to the middle first.
fn search(data: &[u8]) -> Option<(usize, u32)> {
    let middle = data.len() / 2;
    let mut below = middle / BLOCK_SIZE;
    let mut above = below + 1;
    let last = data.len() / BLOCK_SIZE;
    let mut tested = 0;
    while (below > 0 || above < last) && tested < MAX_ROOT_CANDIDATES {
        let take_below = below > 0
            && (above >= last || middle - below * BLOCK_SIZE <= above * BLOCK_SIZE - middle);
        let sector = if take_below {
            below -= 1;
            below + 1
        } else {
            above += 1;
            above - 1
        };
        let start = sector * BLOCK_SIZE;
        let Some(head) = data.get(start..start + BLOCK_SIZE) else {
            continue;
        };
        if be32(head, OFF_TYPE) != T_HEADER {
            continue;
        }
        let entries = be32(head, OFF_HT_SIZE) as usize;
        let Some(size) = BLOCK_SIZES
            .into_iter()
            .find(|size| size / 4 - TABLE_OVERHEAD == entries && start % size == 0)
        else {
            continue;
        };
        let Ok(number) = u32::try_from(start / size) else {
            continue;
        };
        if block_of(data, size, number).is_some_and(is_possible_root) {
            tested += 1;
            if is_root_in_use(data, size, number) {
                return Some((size, number));
            }
        }
    }
    None
}

// How many entries of the root are headers of its files, and how many are not.
fn root_entries(data: &[u8], size: usize, root: u32) -> (usize, usize) {
    let Some(table) = block_of(data, size, root).and_then(|b| b.get(OFF_TABLE..size - 200)) else {
        return (0, 0);
    };
    let mut entries: Vec<u32> = table
        .chunks_exact(4)
        .map(|entry| be32(entry, 0))
        .filter(|&entry| entry != 0)
        .collect();
    // A repeated entry would make the check slow.
    entries.sort_unstable();
    entries.dedup();
    let good = entries
        .iter()
        .filter(|&&number| {
            block_of(data, size, number).is_some_and(|header| {
                be32(header, OFF_TYPE) == T_HEADER
                    && be32(header, 4) == number
                    && from_end(header, END_PARENT) == root
                    && checksum_ok(header)
            })
        })
        .count();
    (good, entries.len() - good)
}

// An earlier format of the disk can leave a root block behind.
fn is_root_in_use(data: &[u8], size: usize, root: u32) -> bool {
    match root_entries(data, size, root) {
        (0, 0) => {
            let bitmap = block_of(data, size, root).map_or(0, |b| from_end(b, END_BITMAP));
            bitmap != 0 && block_of(data, size, bitmap).is_some_and(checksum_ok)
        }
        (good, bad) => good > 0 && good >= bad,
    }
}

// =============================================================================
// Format Detection
// =============================================================================

#[must_use]
pub fn is_adf_image(data: &[u8]) -> bool {
    Volume::find(data).is_some()
}

// =============================================================================
// Volume walk
// =============================================================================

struct AdfFileEntry {
    path: String,
    // Shared by the hard links to a file.
    data: Arc<Vec<u8>>,
    modified: Option<Timestamp>,
}

struct HardLink {
    header: u32,
    target: u32,
    path: String,
    modified: Option<Timestamp>,
}

// Last change of a file header: days since 1978-01-01, minutes past
// midnight and ticks of 1/50 second, in zone-less local time.
pub(crate) const AMIGA_EPOCH_OFFSET: i64 = 252_460_800;
// 10000-01-01.
const END_OF_DAYS: u32 = 2_929_975;

fn header_time(header: &[u8], long_names: bool) -> Option<Timestamp> {
    let distance = if long_names { END_LONG_DATE } else { END_DATE };
    let (days, minutes, ticks) = (
        from_end(header, distance),
        from_end(header, distance - 4),
        from_end(header, distance - 8),
    );
    file_time(days, minutes, ticks)
}

pub(super) fn file_time(days: u32, minutes: u32, ticks: u32) -> Option<Timestamp> {
    (days < END_OF_DAYS && minutes < 24 * 60 && ticks < 60 * 50).then(|| {
        Timestamp::local(
            AMIGA_EPOCH_OFFSET
                + i64::from(days) * 86_400
                + i64::from(minutes) * 60
                + i64::from(ticks / 50),
        )
    })
}

struct Walk<'a> {
    volume: Volume<'a>,
    blocks: u32,
    table: usize,
    ffs: bool,
    long_names: bool,
    // One bit per block. Every metadata block is claimed at most once, which
    // bounds the walk and breaks hash-chain, extension and directory cycles.
    claimed: Vec<u8>,
    budget: OutputBudget,
    exhausted: bool,
    entries: Vec<AdfFileEntry>,
    // Header block and position in `entries` of every file.
    files: Vec<(u32, usize)>,
    hard_links: Vec<HardLink>,
    unlisted_links: usize,
    damage_count: usize,
    first_damage: Option<String>,
}

impl<'a> Walk<'a> {
    fn new(volume: Volume<'a>) -> Self {
        let data = volume.data;
        let blocks = volume.blocks();
        let ratio = if volume.floppy {
            1
        } else {
            HARD_DISK_BUDGET_RATIO
        };
        Self {
            blocks,
            table: volume.block_size / 4 - TABLE_OVERHEAD,
            ffs: data[3] & 1 != 0,
            long_names: has_long_names(data) && !has_short_headers(&volume),
            claimed: vec![0u8; blocks as usize / 8 + 1],
            // File data is copied verbatim, so a sane volume never yields
            // more than it holds; aliased data blocks would.
            budget: OutputBudget::for_input(data.len(), ratio),
            volume,
            exhausted: false,
            entries: Vec::new(),
            files: Vec::new(),
            hard_links: Vec::new(),
            unlisted_links: 0,
            damage_count: 0,
            first_damage: None,
        }
    }

    fn damage(&mut self, block: u32, what: &str) {
        self.damage_count += 1;
        if self.first_damage.is_none() {
            self.first_damage = Some(format!("block {block}: {what}"));
        }
    }

    fn is_claimed(&self, number: u32) -> bool {
        self.claimed[number as usize / 8] & (1 << (number % 8)) != 0
    }

    fn claim(&mut self, number: u32) {
        self.claimed[number as usize / 8] |= 1 << (number % 8);
    }

    // Validated, not previously claimed metadata block of the given type.
    fn metadata_block(&mut self, number: u32, block_type: u32) -> Option<&'a [u8]> {
        let reserved = if self.volume.floppy { 2 } else { 1 };
        if number < reserved || number >= self.blocks {
            self.damage(number, "pointer outside the image");
            return None;
        }
        if self.is_claimed(number) {
            self.damage(number, "block referenced more than once");
            return None;
        }
        // On hard disks a wrong pointer does not take a sound block away.
        if self.volume.floppy {
            self.claim(number);
        }
        let b = self.volume.block(number)?;
        if be32(b, OFF_TYPE) != block_type {
            self.damage(number, "unexpected block type");
            return None;
        }
        if !self.volume.floppy && be32(b, 4) != number {
            self.damage(number, "block with the number of another one");
            return None;
        }
        if !checksum_ok(b) {
            self.damage(number, "bad checksum");
            return None;
        }
        self.claim(number);
        Some(b)
    }

    // Paths can be far longer than the names they are made of.
    fn charge_path(&mut self, number: u32, path: &str) -> bool {
        if self.volume.floppy || self.budget.charge(path.len(), "ADF").is_ok() {
            return true;
        }
        self.exhausted = true;
        self.damage(number, "paths exceed the size budget");
        false
    }

    fn name(&mut self, header: &[u8], number: u32) -> Option<String> {
        if self.volume.floppy {
            return entry_name(header);
        }
        let raw = raw_name(header, self.long_names);
        if raw.len() < stored_name_len(header, self.long_names) {
            self.damage(number, "entry name too long");
        }
        if raw.is_empty() {
            self.damage(number, "entry without a name");
            return Some(format!("{number}"));
        }
        Some(match raw {
            b"." => String::from("_"),
            _ => latin1_name(raw),
        })
    }

    fn walk(&mut self) {
        let root = self.volume.root;
        self.claim(root);
        let depth = if self.volume.floppy {
            MAX_DIR_DEPTH
        } else {
            MAX_HARD_DISK_DIR_DEPTH
        };
        let mut pending: Vec<(u32, String, u32)> = vec![(root, String::new(), depth)];

        while let Some((dir, dir_path, depth)) = pending.pop() {
            let Some(dir_block) = self.volume.block(dir) else {
                continue;
            };
            for slot in 0..self.table {
                let mut key = be32(dir_block, OFF_TABLE + slot * 4);
                while key != 0 && !self.exhausted {
                    let Some(header) = self.metadata_block(key, T_HEADER) else {
                        // The chain pointer of a rejected block is not trusted.
                        break;
                    };
                    let kind = sec_type(header);
                    if !self.volume.floppy
                        && !matches!(
                            kind,
                            ST_USERDIR | ST_FILE | ST_SOFTLINK | ST_LINKDIR | ST_LINKFILE
                        )
                    {
                        self.damage(key, "unknown entry type");
                        break;
                    }
                    self.entry(header, key, kind, dir, &dir_path, depth, &mut pending);
                    key = from_end(header, END_CHAIN);
                }
            }
        }
        self.resolve_hard_links();
    }

    #[allow(clippy::too_many_arguments)]
    fn entry(
        &mut self,
        header: &'a [u8],
        key: u32,
        kind: i32,
        dir: u32,
        dir_path: &str,
        depth: u32,
        pending: &mut Vec<(u32, String, u32)>,
    ) {
        if !self.volume.floppy && from_end(header, END_PARENT) != dir {
            self.damage(key, "wrong parent directory");
        }
        // Following a link to a directory could loop.
        let unlisted = matches!(kind, ST_SOFTLINK | ST_LINKDIR);
        if unlisted || (kind == ST_LINKFILE && self.volume.floppy) {
            if !self.volume.floppy {
                self.unlisted_links += 1;
            }
            return;
        }
        if !matches!(kind, ST_USERDIR | ST_FILE | ST_LINKFILE) {
            self.damage(key, "unknown entry type");
            return;
        }
        let Some(name) = self.name(header, key) else {
            self.damage(key, "invalid entry name");
            return;
        };
        let path = join_path(dir_path, &name);
        if !self.charge_path(key, &path) {
            return;
        }
        let modified = header_time(header, self.long_names);
        match kind {
            ST_USERDIR if depth > 1 => pending.push((key, path, depth - 1)),
            ST_USERDIR => self.damage(key, "directory nesting too deep"),
            ST_LINKFILE => self.hard_links.push(HardLink {
                header: key,
                target: from_end(header, END_REAL_ENTRY),
                path,
                modified,
            }),
            _ => {
                let data = if self.volume.floppy {
                    self.read_file(header, key)
                } else {
                    let Some(data) = self.read_whole_file(header, key) else {
                        return;
                    };
                    data
                };
                self.files.push((key, self.entries.len()));
                self.entries.push(AdfFileEntry {
                    path,
                    data: Arc::new(data),
                    modified,
                });
            }
        }
    }

    fn resolve_hard_links(&mut self) {
        self.files.sort_unstable();
        for link in core::mem::take(&mut self.hard_links) {
            if self.exhausted {
                break;
            }
            let known = self
                .files
                .binary_search_by_key(&link.target, |&(header, _)| header)
                .ok();
            let data = if let Some(index) = known {
                let data = self.entries[self.files[index].1].data.clone();
                // Every link is written out again.
                if self.budget.charge(data.len(), "ADF").is_err() {
                    self.exhausted = true;
                    self.damage(link.header, "file data exceeds the size budget");
                    break;
                }
                data
            } else {
                let Some(data) = self.unlisted_target(link.target) else {
                    self.damage(link.header, "hard link without a readable file");
                    continue;
                };
                let data = Arc::new(data);
                let position = self
                    .files
                    .partition_point(|&(header, _)| header < link.target);
                self.files
                    .insert(position, (link.target, self.entries.len()));
                data
            };
            self.entries.push(AdfFileEntry {
                path: link.path,
                data,
                modified: link.modified,
            });
        }
    }

    // The file of a hard link whose own name was lost.
    fn unlisted_target(&mut self, number: u32) -> Option<Vec<u8>> {
        if number == 0 || number >= self.blocks || self.is_claimed(number) {
            return None;
        }
        let header = self.metadata_block(number, T_HEADER)?;
        if sec_type(header) != ST_FILE {
            return None;
        }
        self.read_whole_file(header, number)
    }

    // The contents of a file on a hard disk, or nothing if a part is missing.
    fn read_whole_file(&mut self, header: &'a [u8], number: u32) -> Option<Vec<u8>> {
        let size = from_end(header, END_SIZE) as usize;
        if size > self.blocks as usize * self.volume.block_size {
            self.damage(number, "file larger than the volume");
            return None;
        }
        let skip = if self.ffs { 0 } else { OFS_DATA_HEADER };
        let mut out = Vec::new();
        let mut sequence = 0u32;
        let mut sound = true;
        let mut list = header;
        while out.len() < size {
            if sequence > 0 && sequence as usize % self.table == 0 {
                let extension = from_end(list, END_EXTENSION);
                let owned = self
                    .volume
                    .block(extension)
                    .is_some_and(|b| from_end(b, END_PARENT) == number);
                let Some(next) = owned
                    .then(|| self.metadata_block(extension, T_LIST))
                    .flatten()
                else {
                    self.damage(number, "file with a damaged block list");
                    return None;
                };
                list = next;
            }
            // The table is filled from its end.
            let slot = self.table - 1 - sequence as usize % self.table;
            sequence += 1;
            let pointer = be32(list, OFF_TABLE + slot * 4);
            let data_block = (pointer > 0 && pointer < self.blocks)
                .then(|| self.volume.block(pointer))
                .flatten();
            let Some(data_block) = data_block else {
                self.damage(number, "file with a data block outside the image");
                return None;
            };
            let payload = &data_block[skip..];
            let take = payload.len().min(size - out.len());
            if self.budget.charge(take, "ADF").is_err() {
                self.exhausted = true;
                self.damage(number, "file data exceeds the size budget");
                return None;
            }
            if out.try_reserve(take).is_err() {
                self.exhausted = true;
                self.damage(number, "cannot allocate file data");
                return None;
            }
            sound &= self.ffs
                || (be32(data_block, 0) == T_DATA
                    && be32(data_block, 4) == number
                    && be32(data_block, 8) == sequence
                    && checksum_ok(data_block));
            out.extend_from_slice(&payload[..take]);
        }
        if !sound {
            self.damage(number, "file with a damaged data block, read as stored");
        }
        Some(out)
    }

    // On floppies a damaged file is cut where the damage starts.
    fn read_file(&mut self, header: &'a [u8], header_block: u32) -> Vec<u8> {
        let size = from_end(header, END_SIZE) as usize;
        let mut out = Vec::new();
        let mut remaining = size;
        let mut list = header;

        'lists: while remaining > 0 {
            for index in 0..TABLE_ENTRIES {
                if remaining == 0 {
                    break 'lists;
                }
                let pointer = be32(list, OFF_TABLE_LAST - index * 4);
                if pointer == 0 {
                    break 'lists;
                }
                if pointer < 2 || pointer >= self.blocks {
                    self.damage(pointer, "data block outside the image");
                    return out;
                }
                let Some(data_block) = self.volume.block(pointer) else {
                    return out;
                };
                let payload = if self.ffs {
                    data_block
                } else {
                    &data_block[OFS_DATA_HEADER..]
                };
                let take = payload.len().min(remaining);
                if self.budget.charge(take, "ADF").is_err() {
                    self.exhausted = true;
                    self.damage(header_block, "file data exceeds the size budget");
                    return out;
                }
                if out.try_reserve(take).is_err() {
                    self.exhausted = true;
                    self.damage(header_block, "cannot allocate file data");
                    return out;
                }
                out.extend_from_slice(&payload[..take]);
                remaining -= take;
            }

            let extension = from_end(list, END_EXTENSION);
            if extension == 0 {
                break;
            }
            match self.metadata_block(extension, T_LIST) {
                Some(next) => list = next,
                None => return out,
            }
        }

        if remaining > 0 {
            self.damage(header_block, "file data shorter than its declared size");
        }
        out
    }
}

/// Latin-1 entry name; `None` when empty or over-long.
fn entry_name(header: &[u8]) -> Option<String> {
    let len = stored_name_len(header, false);
    (1..=MAX_NAME_LEN)
        .contains(&len)
        .then(|| latin1_name(raw_name(header, false)))
}

fn name_position(header: &[u8], long_names: bool) -> (usize, usize) {
    if long_names {
        (header.len() - END_LONG_NAME, MAX_LONG_NAME_LEN)
    } else {
        (header.len() - END_NAME, MAX_NAME_LEN)
    }
}

fn stored_name_len(header: &[u8], long_names: bool) -> usize {
    usize::from(header[name_position(header, long_names).0])
}

// The name, cut to the longest that the layout has room for.
fn raw_name(header: &[u8], long_names: bool) -> &[u8] {
    let (at, max) = name_position(header, long_names);
    &header[at + 1..][..stored_name_len(header, long_names).min(max)]
}

fn latin1_name(raw: &[u8]) -> String {
    raw.iter()
        .map(|&b| if b == b'/' { '_' } else { char::from(b) })
        .collect()
}

// The slot of a name in the international variants.
fn hash_slot(name: &[u8], table: usize) -> usize {
    let hash = name.iter().fold(name.len(), |hash, &byte| {
        let upper = match byte {
            b'a'..=b'z' | 224..=246 | 248..=254 => byte - 32,
            _ => byte,
        };
        (hash * 13 + usize::from(upper)) & 0x7ff
    });
    hash % table
}

// `DOS\6` was used for something else before long names existed. The root of a
// volume with long names repeats the type; otherwise the names have to tell.
fn has_short_headers(volume: &Volume<'_>) -> bool {
    const SAMPLE: usize = 16;
    let Some(root) = volume.block(volume.root) else {
        return false;
    };
    if matches!(from_end(root, END_CHAIN), 0x444F_5306 | 0x444F_5307) {
        return false;
    }
    let table = volume.block_size / 4 - TABLE_OVERHEAD;
    let (mut seen, mut short, mut long) = (0, 0, 0);
    'slots: for slot in 0..table {
        let mut key = be32(root, OFF_TABLE + slot * 4);
        while key != 0 {
            if seen == SAMPLE {
                break 'slots;
            }
            let Some(header) = volume
                .block(key)
                .filter(|b| be32(b, OFF_TYPE) == T_HEADER && be32(b, 4) == key && checksum_ok(b))
            else {
                break;
            };
            seen += 1;
            let fits = |long_names| {
                let name = raw_name(header, long_names);
                usize::from(!name.is_empty() && hash_slot(name, table) == slot)
            };
            short += fits(false);
            long += fits(true);
            key = from_end(header, END_CHAIN);
        }
    }
    short > long
}

fn join_path(parent: &str, name: &str) -> String {
    if parent.is_empty() {
        String::from(name)
    } else {
        format!("{parent}/{name}")
    }
}

// =============================================================================
// Container
// =============================================================================

pub struct AdfContainer {
    prefix: String,
    entries: Vec<AdfFileEntry>,
    name_index: crate::formats::PathIndex,
    // Summary of blocks skipped and links left out while reading.
    damage: Option<String>,
}

impl AdfContainer {
    pub fn from_bytes(data: &[u8], prefix: String, depth: u32) -> Result<Self> {
        if depth == 0 {
            return Err(Error::MaxDepthExceeded);
        }

        let volume = Volume::find(data)
            .ok_or_else(|| Error::invalid_format("No AmigaDOS filesystem found"))?;
        let floppy = volume.floppy;

        let mut walk = Walk::new(volume);
        walk.walk();

        let damage = walk.first_damage.take().map(|first| {
            let count = walk.damage_count;
            if floppy {
                format!("ADF: skipped {count} damaged item(s), first: {first}")
            } else {
                format!("ADF: {count} damaged item(s), first: {first}")
            }
        });
        let links = (walk.unlisted_links > 0).then(|| {
            format!(
                "ADF: {} soft link(s) and link(s) to directories not listed",
                walk.unlisted_links
            )
        });
        let damage = match (damage, links) {
            (Some(damage), Some(links)) => Some(format!("{damage}; {links}")),
            (damage, links) => damage.or(links),
        };
        let mut entries = walk.entries;

        // Sort for consistent ordering
        entries.sort_by(|a, b| a.path.cmp(&b.path));

        let name_index = crate::formats::PathIndex::new(entries.iter().map(|e| e.path.as_str()));

        Ok(Self {
            prefix,
            entries,
            name_index,
            damage,
        })
    }
}

impl Container for AdfContainer {
    fn prefix(&self) -> &str {
        &self.prefix
    }

    fn visit(&self, visitor: &mut dyn FnMut(&Entry<'_>) -> Result<bool>) -> Result<()> {
        for entry in &self.entries {
            let path = format!("{}/{}", self.prefix, sanitize_archive_path(&entry.path));
            let metadata = Metadata::new().with_modified(entry.modified);
            let e = Entry::new(&path, &self.prefix, &entry.data);
            let e = if entry.modified.is_some() {
                e.with_metadata(&metadata)
            } else {
                e
            };

            if !visitor(&e)? {
                return Ok(());
            }
        }
        Ok(())
    }

    fn skipped_entries(&self) -> Option<String> {
        self.damage.clone()
    }

    fn info(&self) -> ContainerInfo {
        ContainerInfo {
            path: self.prefix.clone(),
            format: ContainerFormat::Adf,
            entry_count: Some(self.entries.len()),
        }
    }

    fn get_file(&self, path: &str) -> Option<&[u8]> {
        self.name_index
            .find(path)
            .map(|idx| self.entries[idx].data.as_slice())
    }

    #[cfg(any(feature = "macintosh", feature = "dos"))]
    fn sibling_key(&self, path: &str) -> String {
        self.name_index.key(path)
    }
}

// =============================================================================
// Tests
// =============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    const DD_BLOCKS: u32 = 1760;
    const HD_BLOCKS: u32 = 3520;

    const OFS: u8 = 0;
    const FFS: u8 = 1;
    const FFS_INTL: u8 = 3;
    const FFS_DIRCACHE: u8 = 5;

    struct Builder {
        image: Vec<u8>,
        next: u32,
        root: u32,
        flags: u8,
    }

    impl Builder {
        fn new(flags: u8, blocks: u32) -> Self {
            let mut image = vec![0u8; blocks as usize * BLOCK_SIZE];
            image[..3].copy_from_slice(b"DOS");
            image[3] = flags;
            let root = blocks / 2;
            let mut b = Self {
                image,
                next: 2,
                root,
                flags,
            };
            b.put(root, OFF_TYPE, T_HEADER);
            b.put(root, OFF_HT_SIZE, TABLE_ENTRIES as u32);
            b.put(root, OFF_SEC_TYPE, ST_ROOT as u32);
            b.set_name(root, b"Test");
            b.seal(root);
            b
        }

        fn ffs(&self) -> bool {
            self.flags & 1 != 0
        }

        fn put(&mut self, block: u32, offset: usize, value: u32) {
            let at = block as usize * BLOCK_SIZE + offset;
            self.image[at..at + 4].copy_from_slice(&value.to_be_bytes());
        }

        fn get(&self, block: u32, offset: usize) -> u32 {
            be32(&self.image[block as usize * BLOCK_SIZE..], offset)
        }

        fn set_name(&mut self, block: u32, name: &[u8]) {
            let at = block as usize * BLOCK_SIZE + OFF_NAME_LEN;
            self.image[at] = name.len() as u8;
            self.image[at + 1..at + 1 + name.len()].copy_from_slice(name);
        }

        fn alloc(&mut self) -> u32 {
            if self.next == self.root {
                self.next += 1;
            }
            self.next += 1;
            self.next - 1
        }

        fn seal(&mut self, block: u32) {
            self.put(block, 20, 0);
            let at = block as usize * BLOCK_SIZE;
            let sum = self.image[at..at + BLOCK_SIZE]
                .chunks_exact(4)
                .fold(0u32, |s, c| {
                    s.wrapping_add(u32::from_be_bytes([c[0], c[1], c[2], c[3]]))
                });
            self.put(block, 20, 0u32.wrapping_sub(sum));
        }

        fn hash(&self, name: &[u8]) -> usize {
            let intl = self.flags & 6 != 0;
            let mut hash = name.len() as u32;
            for &c in name {
                let upper = if c.is_ascii_lowercase() || (intl && c >= 224 && c != 247) {
                    c - 32
                } else {
                    c
                };
                hash = (hash.wrapping_mul(13) + u32::from(upper)) & 0x7ff;
            }
            hash as usize % TABLE_ENTRIES
        }

        fn header(&mut self, parent: u32, name: &[u8], kind: i32) -> u32 {
            let block = self.alloc();
            self.put(block, OFF_TYPE, T_HEADER);
            self.put(block, 4, block);
            self.set_name(block, name);
            self.put(block, 500, parent);
            self.put(block, OFF_SEC_TYPE, kind as u32);
            self.seal(block);

            let slot = OFF_TABLE + self.hash(name) * 4;
            let head = self.get(parent, slot);
            if head == 0 {
                self.put(parent, slot, block);
                self.seal(parent);
            } else {
                let mut tail = head;
                while self.get(tail, OFF_HASH_CHAIN) != 0 {
                    tail = self.get(tail, OFF_HASH_CHAIN);
                }
                self.put(tail, OFF_HASH_CHAIN, block);
                self.seal(tail);
            }
            block
        }

        fn dir(&mut self, parent: u32, name: &[u8]) -> u32 {
            let block = self.header(parent, name, ST_USERDIR);
            if self.flags & 4 != 0 {
                // Directory cache block, which readers may ignore.
                let cache = self.alloc();
                self.put(cache, OFF_TYPE, 33);
                self.put(cache, 4, cache);
                self.put(cache, 8, block);
                self.seal(cache);
                self.put(block, OFF_EXTENSION, cache);
                self.seal(block);
            }
            block
        }

        fn file(&mut self, parent: u32, name: &[u8], content: &[u8]) -> u32 {
            let header = self.header(parent, name, ST_FILE);
            self.put(header, OFF_BYTE_SIZE, content.len() as u32);
            let payload = if self.ffs() {
                BLOCK_SIZE
            } else {
                BLOCK_SIZE - OFS_DATA_HEADER
            };

            let mut list = header;
            let mut used = 0usize;
            let mut previous = 0u32;
            for (index, chunk) in content.chunks(payload).enumerate() {
                if used == TABLE_ENTRIES {
                    let ext = self.alloc();
                    self.put(ext, OFF_TYPE, T_LIST);
                    self.put(ext, 4, ext);
                    self.put(ext, 500, header);
                    self.put(ext, OFF_SEC_TYPE, ST_FILE as u32);
                    self.put(list, OFF_EXTENSION, ext);
                    self.put(list, 8, used as u32);
                    self.seal(list);
                    list = ext;
                    used = 0;
                }
                let data = self.alloc();
                let at = data as usize * BLOCK_SIZE;
                if self.ffs() {
                    self.image[at..at + chunk.len()].copy_from_slice(chunk);
                } else {
                    self.put(data, OFF_TYPE, 8);
                    self.put(data, 4, header);
                    self.put(data, 8, index as u32 + 1);
                    self.put(data, 12, chunk.len() as u32);
                    self.image[at + OFS_DATA_HEADER..at + OFS_DATA_HEADER + chunk.len()]
                        .copy_from_slice(chunk);
                    self.seal(data);
                    if previous != 0 {
                        self.put(previous, 16, data);
                        self.seal(previous);
                    }
                    previous = data;
                }
                if index == 0 {
                    self.put(header, 16, data);
                }
                self.put(list, OFF_TABLE_LAST - used * 4, data);
                used += 1;
            }
            self.put(list, 8, used as u32);
            self.seal(list);
            self.seal(header);
            header
        }
    }

    fn pattern(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i * 7 + i / 251) as u8).collect()
    }

    fn open(image: &[u8]) -> AdfContainer {
        AdfContainer::from_bytes(image, "disk.adf".to_string(), 32).unwrap()
    }

    fn paths(container: &AdfContainer) -> Vec<&str> {
        container.entries.iter().map(|e| e.path.as_str()).collect()
    }

    // Visits everything; returns the visited paths and the trailing error.
    fn visit_all(container: &AdfContainer) -> (Vec<String>, Option<String>) {
        let mut visited = Vec::new();
        let result = container.visit(&mut |entry| {
            visited.push(entry.path.to_string());
            Ok(true)
        });
        let error = result.err().map(|e| e.to_string());
        (visited, error.or_else(|| container.skipped_entries()))
    }

    #[test]
    fn detects_dd_and_hd_images() {
        for (flags, blocks) in [(OFS, DD_BLOCKS), (FFS, DD_BLOCKS), (FFS, HD_BLOCKS)] {
            let b = Builder::new(flags, blocks);
            assert_eq!(find_root_block(&b.image), Some(blocks / 2));
            assert!(is_adf_image(&b.image));
        }
    }

    #[test]
    fn detects_other_sizes_by_root_block() {
        let b = Builder::new(FFS, 4096);
        assert_eq!(find_root_block(&b.image), Some(2048));

        // Overdumped floppy: root block stays at 880.
        let mut image = Builder::new(OFS, DD_BLOCKS).image;
        image.extend_from_slice(&[0u8; 44 * BLOCK_SIZE]);
        assert_eq!(find_root_block(&image), Some(DD_ROOT_BLOCK));
    }

    #[test]
    fn rejects_non_adf_data() {
        assert!(!is_adf_image(b""));
        assert!(!is_adf_image(b"DOS\0"));
        assert!(!is_adf_image(&vec![0u8; DD_BLOCKS as usize * BLOCK_SIZE]));

        // DOS signature without a root block (trackloader disk).
        let mut ndos = vec![0xA5u8; DD_BLOCKS as usize * BLOCK_SIZE];
        ndos[..4].copy_from_slice(b"DOS\0");
        assert!(!is_adf_image(&ndos));

        let mut image = Builder::new(OFS, DD_BLOCKS).image;
        image[..4].copy_from_slice(b"NDOS");
        assert!(!is_adf_image(&image));

        let mut image = Builder::new(OFS, DD_BLOCKS).image;
        image[3] = 8;
        assert!(!is_adf_image(&image));
    }

    #[test]
    fn rejects_root_block_with_bad_checksum_or_type() {
        let mut b = Builder::new(OFS, DD_BLOCKS);
        b.put(b.root, 20, 0x1234_5678);
        assert!(!is_adf_image(&b.image));

        let mut b = Builder::new(OFS, DD_BLOCKS);
        b.put(b.root, OFF_SEC_TYPE, ST_USERDIR as u32);
        b.seal(b.root);
        assert!(!is_adf_image(&b.image));
    }

    #[test]
    fn reads_files_and_nested_directories() {
        for flags in [OFS, FFS, FFS_INTL, FFS_DIRCACHE] {
            let mut b = Builder::new(flags, DD_BLOCKS);
            let root = b.root;
            b.file(root, b"readme", b"hello amiga");
            b.file(root, b"empty", b"");
            let s = b.dir(root, b"S");
            b.file(s, b"startup-sequence", b"echo hi\n");
            let deep = b.dir(s, b"deep");
            b.file(deep, b"data.bin", &pattern(1000));

            let c = open(&b.image);
            assert_eq!(
                paths(&c),
                ["S/deep/data.bin", "S/startup-sequence", "empty", "readme"],
                "flags {flags}"
            );
            assert_eq!(c.get_file("README"), Some(b"hello amiga".as_slice()));
            assert_eq!(c.get_file("empty"), Some(b"".as_slice()));
            assert_eq!(
                c.get_file("s/DEEP/data.bin"),
                Some(pattern(1000).as_slice())
            );
            assert_eq!(visit_all(&c).1, None);
        }
    }

    #[test]
    fn follows_hash_chains() {
        let mut b = Builder::new(FFS, DD_BLOCKS);
        let root = b.root;
        // More entries than hash slots guarantees chained headers.
        for i in 0..200 {
            let name = format!("file{i:03}");
            b.file(root, name.as_bytes(), name.as_bytes());
        }
        let chained = (2..b.next)
            .filter(|&n| n != root && b.get(n, OFF_HASH_CHAIN) != 0)
            .count();
        assert!(chained >= 200 - TABLE_ENTRIES);

        let c = open(&b.image);
        assert_eq!(c.entries.len(), 200);
        for entry in &c.entries {
            assert_eq!(*entry.data, entry.path.as_bytes());
        }
    }

    #[test]
    fn reads_files_spanning_extension_blocks() {
        for flags in [OFS, FFS] {
            let mut b = Builder::new(flags, DD_BLOCKS);
            let root = b.root;
            // Needs two extension blocks in either filesystem.
            let content = pattern(80_001);
            let header = b.file(root, b"big", &content);
            assert_ne!(b.get(header, OFF_EXTENSION), 0);
            b.file(root, b"small", b"x");

            let c = open(&b.image);
            assert_eq!(c.get_file("big"), Some(content.as_slice()), "flags {flags}");
            assert_eq!(c.get_file("small"), Some(b"x".as_slice()));
        }
    }

    #[test]
    fn converts_latin1_names_to_utf8() {
        let mut b = Builder::new(FFS_INTL, DD_BLOCKS);
        let root = b.root;
        let dir = b.dir(root, b"Gr\xfc\xdfe");
        b.file(dir, b"caf\xe9.txt", b"data");
        b.file(root, b"a/b", b"slash");

        let c = open(&b.image);
        assert_eq!(paths(&c), ["Grüße/café.txt", "a_b"]);
        let (visited, _) = visit_all(&c);
        assert_eq!(visited[0], "disk.adf/Grüße/café.txt");
    }

    #[test]
    fn skips_links() {
        let mut b = Builder::new(FFS, DD_BLOCKS);
        let root = b.root;
        let target = b.file(root, b"real", b"content");
        for (name, kind) in [
            (&b"hard"[..], ST_LINKFILE),
            (b"dirlink", ST_LINKDIR),
            (b"soft", ST_SOFTLINK),
        ] {
            let link = b.header(root, name, kind);
            b.put(link, 468, target);
            b.seal(link);
        }

        let c = open(&b.image);
        assert_eq!(paths(&c), ["real"]);
        assert_eq!(visit_all(&c).1, None);
    }

    #[test]
    fn bad_header_checksum_skips_entry_and_reports() {
        let mut b = Builder::new(OFS, DD_BLOCKS);
        let root = b.root;
        b.file(root, b"good", b"good data");
        let bad = b.file(root, b"zzz-bad", b"bad data");
        b.put(bad, 20, b.get(bad, 20) ^ 1);

        let c = open(&b.image);
        assert_eq!(paths(&c), ["good"]);
        let (visited, error) = visit_all(&c);
        assert_eq!(visited, ["disk.adf/good"]);
        let error = error.expect("damage must be reported");
        assert!(error.contains("bad checksum"), "{error}");
        assert!(error.contains(&format!("block {bad}")), "{error}");
    }

    #[test]
    fn early_stop_does_not_report_damage() {
        let mut b = Builder::new(OFS, DD_BLOCKS);
        let root = b.root;
        b.file(root, b"a", b"1");
        b.file(root, b"b", b"2");
        let bad = b.file(root, b"c", b"3");
        b.put(bad, 20, 0);

        let c = open(&b.image);
        let mut count = 0;
        c.visit(&mut |_| {
            count += 1;
            Ok(false)
        })
        .unwrap();
        assert_eq!(count, 1);
    }

    #[test]
    fn hash_chain_loop_terminates() {
        let mut b = Builder::new(FFS, DD_BLOCKS);
        let root = b.root;
        let a = b.file(root, b"a", b"aaa");
        b.put(a, OFF_HASH_CHAIN, a);
        b.seal(a);
        b.file(root, b"other", b"ooo");

        let c = open(&b.image);
        assert_eq!(paths(&c), ["a", "other"]);
        assert!(visit_all(&c).1.unwrap().contains("more than once"));
    }

    #[test]
    fn directory_cycle_terminates() {
        let mut b = Builder::new(FFS, DD_BLOCKS);
        let root = b.root;
        let outer = b.dir(root, b"outer");
        let inner = b.dir(outer, b"inner");
        b.file(inner, b"leaf", b"leaf");
        // inner lists both its parent and the root as children.
        b.put(inner, OFF_TABLE, outer);
        b.put(inner, OFF_TABLE + 4, root);
        b.seal(inner);

        let c = open(&b.image);
        assert_eq!(paths(&c), ["outer/inner/leaf"]);
        assert!(c.damage.is_some());
    }

    #[test]
    fn directory_depth_is_limited() {
        let mut b = Builder::new(FFS, DD_BLOCKS);
        let mut dir = b.root;
        for _ in 0..MAX_DIR_DEPTH + 8 {
            dir = b.dir(dir, b"d");
            b.file(dir, b"f", b"x");
        }

        let c = open(&b.image);
        assert_eq!(c.entries.len(), MAX_DIR_DEPTH as usize - 1);
        assert!(c.damage.as_deref().unwrap().contains("too deep"));
    }

    #[test]
    fn extension_chain_loop_terminates() {
        for flags in [OFS, FFS] {
            let mut b = Builder::new(flags, DD_BLOCKS);
            let root = b.root;
            let content = pattern(80_001);
            let header = b.file(root, b"big", &content);
            let ext = b.get(header, OFF_EXTENSION);
            b.put(ext, OFF_EXTENSION, ext);
            b.seal(ext);

            let c = open(&b.image);
            let data = c.get_file("big").unwrap();
            assert!(data.len() < content.len());
            assert_eq!(data, &content[..data.len()]);
            assert!(c.damage.is_some());
        }
    }

    #[test]
    fn out_of_range_pointers_are_skipped() {
        let mut b = Builder::new(FFS, DD_BLOCKS);
        let root = b.root;
        b.file(root, b"ok", b"fine");
        let broken = b.file(root, b"broken", &pattern(2000));
        b.put(broken, OFF_TABLE_LAST - 4, 0xFFFF_FFF0);
        b.seal(broken);
        let dir = b.dir(root, b"dir");
        b.put(dir, OFF_TABLE + 8, DD_BLOCKS);
        b.put(dir, OFF_TABLE + 12, 1);
        b.put(dir, OFF_TABLE + 16, u32::MAX);
        b.seal(dir);
        let ext = b.file(root, b"ext", b"e");
        b.put(ext, OFF_BYTE_SIZE, 100_000);
        b.put(ext, OFF_EXTENSION, 0x7FFF_FFFF);
        b.seal(ext);

        let c = open(&b.image);
        assert_eq!(paths(&c), ["broken", "ext", "ok"]);
        assert_eq!(c.get_file("broken"), Some(&pattern(2000)[..BLOCK_SIZE]));
        assert_eq!(c.get_file("ok"), Some(b"fine".as_slice()));
        assert!(c.damage.is_some());
    }

    #[test]
    fn absurd_file_size_does_not_drive_allocation() {
        let mut b = Builder::new(FFS, DD_BLOCKS);
        let root = b.root;
        let header = b.file(root, b"huge", b"tiny");
        b.put(header, OFF_BYTE_SIZE, u32::MAX);
        b.seal(header);

        let c = open(&b.image);
        let entry = &c.entries[0];
        assert_eq!(entry.data.len(), BLOCK_SIZE);
        assert!(entry.data.capacity() <= crate::limits::PREALLOC_LIMIT);
        assert!(c.damage.as_deref().unwrap().contains("shorter"));
    }

    #[test]
    fn empty_damaged_files_do_not_retain_declared_capacity() {
        let mut b = Builder::new(FFS, DD_BLOCKS);
        let root = b.root;
        for index in 0..128 {
            let header = b.file(root, format!("f{index}").as_bytes(), b"");
            b.put(header, OFF_BYTE_SIZE, u32::MAX);
            b.seal(header);
        }
        let c = open(&b.image);
        assert_eq!(c.entries.len(), 128);
        assert!(c.entries.iter().all(|entry| entry.data.capacity() == 0));
        assert!(c.damage.as_deref().unwrap().contains("shorter"));
    }

    #[test]
    fn aliased_data_blocks_are_bounded_by_budget() {
        let mut b = Builder::new(FFS, DD_BLOCKS);
        let root = b.root;
        let shared = b.alloc();
        // Every header claims a full table of the same data block.
        for i in 0..600 {
            let name = format!("alias{i}");
            let header = b.header(root, name.as_bytes(), ST_FILE);
            b.put(header, OFF_BYTE_SIZE, (TABLE_ENTRIES * BLOCK_SIZE) as u32);
            for slot in 0..TABLE_ENTRIES {
                b.put(header, OFF_TABLE + slot * 4, shared);
            }
            b.seal(header);
        }

        let c = open(&b.image);
        let total: usize = c.entries.iter().map(|e| e.data.len()).sum();
        assert!(total as u64 <= crate::limits::BUDGET_FLOOR);
        assert!(c.entries.len() < 600);
        assert!(c.damage.as_deref().unwrap().contains("budget"));
    }

    // Larger than a floppy, so that the rules for hard disks apply.
    const DISK_BLOCKS: u32 = 4096;

    #[test]
    fn hard_disks_list_hard_links_to_files() {
        let mut b = Builder::new(FFS, DISK_BLOCKS);
        let root = b.root;
        let target = b.file(root, b"real", b"content");
        let dir = b.dir(root, b"dir");
        for (name, kind, to) in [
            (&b"hard"[..], ST_LINKFILE, target),
            (b"to-dir", ST_LINKFILE, dir),
            (b"nowhere", ST_LINKFILE, u32::MAX),
            (b"dirlink", ST_LINKDIR, root),
            (b"soft", ST_SOFTLINK, 0),
        ] {
            let link = b.header(dir, name, kind);
            b.put(link, 468, to);
            b.seal(link);
        }

        let c = open(&b.image);
        assert_eq!(paths(&c), ["dir/hard", "real"]);
        assert_eq!(c.get_file("dir/hard"), Some(&b"content"[..]));
        let report = c.skipped_entries().unwrap();
        assert!(report.contains("ADF: 2 damaged item(s)"), "{report}");
        assert!(report.contains("ADF: 2 soft link(s)"), "{report}");
    }

    #[test]
    fn hard_link_to_a_file_without_a_name_is_read() {
        let mut b = Builder::new(FFS, DISK_BLOCKS);
        let root = b.root;
        b.file(root, b"kept", b"k");
        let target = b.file(root, b"gone", b"content");
        for name in [&b"a"[..], b"b"] {
            let link = b.header(root, name, ST_LINKFILE);
            b.put(link, 468, target);
            b.seal(link);
        }
        b.put(root, OFF_TABLE + b.hash(b"gone") * 4, 0);
        b.seal(root);

        let c = open(&b.image);
        assert_eq!(paths(&c), ["a", "b", "kept"]);
        assert_eq!(c.get_file("a"), Some(&b"content"[..]));
        assert_eq!(c.get_file("b"), Some(&b"content"[..]));
        assert_eq!(c.skipped_entries(), None);
    }

    #[test]
    fn hard_link_floods_are_bounded_by_the_budget() {
        let mut b = Builder::new(FFS, DISK_BLOCKS);
        let root = b.root;
        let content = pattern(400_000);
        let target = b.file(root, b"big", &content);
        for index in 0..200 {
            let link = b.header(root, format!("link{index}").as_bytes(), ST_LINKFILE);
            b.put(link, 468, target);
            b.seal(link);
        }
        let c = open(&b.image);
        let total: usize = c.entries.iter().map(|e| e.data.len()).sum();
        assert!(c.entries.len() > 1 && total as u64 <= crate::limits::BUDGET_FLOOR);
        assert!(c.skipped_entries().unwrap().contains("budget"));
    }

    #[test]
    fn hard_disks_do_not_yield_cut_files() {
        let mut b = Builder::new(OFS, DISK_BLOCKS);
        let root = b.root;
        b.file(root, b"ok", b"fine");
        let broken = b.file(root, b"broken", &pattern(2000));
        b.put(broken, OFF_TABLE_LAST - 4, 0);
        b.seal(broken);
        let huge = b.file(root, b"huge", b"tiny");
        b.put(huge, OFF_BYTE_SIZE, u32::MAX);
        b.seal(huge);
        let long = b.file(root, b"long", &pattern(80_001));
        let extension = b.get(long, OFF_EXTENSION);
        b.put(extension, OFF_EXTENSION, extension);
        b.seal(extension);
        let changed = b.file(root, b"changed", b"data");
        let data = b.get(changed, 16);
        b.put(data, OFS_DATA_HEADER, u32::from_be_bytes(*b"DATA"));

        let c = open(&b.image);
        assert_eq!(paths(&c), ["changed", "ok"]);
        assert_eq!(c.get_file("changed"), Some(&b"DATA"[..]));
        let report = c.skipped_entries().unwrap();
        // The loop is reported at the block and at the file.
        assert!(report.contains("ADF: 5 damaged item(s)"), "{report}");
    }

    // A header of one file as extension block of another keeps its own file.
    #[test]
    fn wrong_pointers_do_not_take_blocks_away() {
        let mut b = Builder::new(FFS, DISK_BLOCKS);
        let root = b.root;
        let long = b.file(root, b"long", &pattern(80_001));
        let other = b.file(root, b"other", &pattern(80_001));
        b.put(long, OFF_EXTENSION, b.get(other, OFF_EXTENSION));
        b.seal(long);
        let c = open(&b.image);
        assert_eq!(paths(&c), ["other"]);
        assert_eq!(c.get_file("other"), Some(&pattern(80_001)[..]));
    }

    #[test]
    fn hard_disk_directories_may_be_deeper() {
        let mut b = Builder::new(FFS, DISK_BLOCKS);
        let mut dir = b.root;
        for _ in 0..MAX_HARD_DISK_DIR_DEPTH + 8 {
            dir = b.dir(dir, b"d");
            b.file(dir, b"f", b"x");
        }
        let c = open(&b.image);
        assert_eq!(c.entries.len(), MAX_HARD_DISK_DIR_DEPTH as usize - 1);
        assert!(c.skipped_entries().unwrap().contains("too deep"));
    }

    #[test]
    fn long_name_types_with_short_headers() {
        for blocks in [DD_BLOCKS, DISK_BLOCKS] {
            let mut b = Builder::new(6, blocks);
            let root = b.root;
            b.file(root, b"fran\xe7ais", b"oui");
            let dir = b.dir(root, b"dir");
            b.file(dir, b"MOON.GIF", &pattern(1000));
            let c = open(&b.image);
            assert_eq!(paths(&c), ["dir/MOON.GIF", "français"]);
            assert_eq!(visit_all(&c).1, None);
        }
    }

    #[test]
    fn overlong_and_empty_names_are_reported() {
        let mut b = Builder::new(FFS, DISK_BLOCKS);
        let root = b.root;
        let long = b.file(root, b"x", b"1");
        b.put(long, OFF_NAME_LEN, 0xFF41_4141);
        b.seal(long);
        let empty = b.file(root, b"y", b"2");
        b.put(empty, OFF_NAME_LEN, 0);
        b.seal(empty);
        let dot = b.file(root, b".", b"3");
        assert_ne!(dot, 0);
        let c = open(&b.image);
        let mut expected = vec![
            format!("AAA{}", "\0".repeat(27)),
            format!("{empty}"),
            "_".to_string(),
        ];
        expected.sort();
        assert_eq!(paths(&c), expected);
        assert!(c.skipped_entries().unwrap().contains("2 damaged"));
        // No room for the length of the comment, and no end of the name.
        for len in [110, 111, 255] {
            let mut header = vec![b'n'; 512];
            header[512 - END_LONG_NAME] = len;
            assert_eq!(raw_name(&header, true).len(), 110);
        }
    }

    // Every block that can be a root is one, and none is in use.
    #[test]
    fn root_search_is_bounded() {
        let mut b = Builder::new(FFS, 8000);
        let stale = b.root as usize * BLOCK_SIZE;
        b.put(b.root, OFF_TABLE, 7);
        b.seal(b.root);
        let root = b.image[stale..stale + BLOCK_SIZE].to_vec();
        for block in b.image.chunks_exact_mut(BLOCK_SIZE).skip(1) {
            block.copy_from_slice(&root);
        }
        assert!(!is_adf_image(&b.image));
        assert!(AdfContainer::from_bytes(&b.image, "t".into(), 32).is_err());

        // Copies of the root at both sides of the middle, then a good root.
        let found = |stale: u32| {
            let mut b = Builder::new(FFS, 8000);
            let middle = b.root;
            let good = middle - 1000;
            b.put(middle, OFF_TABLE, 7);
            b.seal(middle);
            let from = middle as usize * BLOCK_SIZE;
            for block in 1..stale {
                let to = (middle + block) as usize * BLOCK_SIZE;
                b.image.copy_within(from..from + BLOCK_SIZE, to);
            }
            b.image
                .copy_within(from..from + BLOCK_SIZE, good as usize * BLOCK_SIZE);
            b.put(good, OFF_TABLE, 0);
            b.seal(good);
            b.file(good, b"f", b"x");
            Volume::find(&b.image).map(|volume| volume.root)
        };
        let most = MAX_ROOT_CANDIDATES as u32;
        assert_eq!(found(most - 1), Some(3000));
        assert_eq!(found(most), None);
    }

    #[test]
    fn roots_need_good_entries() {
        // A good entry, and bad ones by their number, parent and position.
        let accepts = |good: u32, number: u32, parent: u32, outside: u32| {
            let mut b = Builder::new(FFS, DISK_BLOCKS);
            let root = b.root;
            let mut slot = 0;
            for (count, wrong) in [(good, 0), (number, 4), (parent, 500)] {
                for _ in 0..count {
                    let header = b.alloc();
                    b.put(header, OFF_TYPE, T_HEADER);
                    b.put(header, 4, header);
                    b.put(header, 500, root);
                    if wrong != 0 {
                        b.put(header, wrong, 1);
                    }
                    b.seal(header);
                    b.put(root, OFF_TABLE + slot * 4, header);
                    slot += 1;
                }
            }
            for index in 0..outside {
                b.put(root, OFF_TABLE + slot * 4, DISK_BLOCKS + index);
                slot += 1;
            }
            b.seal(root);
            is_adf_image(&b.image)
        };
        assert!(accepts(1, 0, 0, 0));
        assert!(accepts(1, 0, 0, 1) && !accepts(1, 0, 0, 2));
        assert!(accepts(1, 1, 0, 0) && !accepts(1, 2, 0, 0));
        assert!(accepts(1, 0, 1, 0) && !accepts(1, 0, 2, 0));
        assert!(!accepts(0, 1, 0, 0) && !accepts(0, 0, 1, 0));
    }

    #[test]
    fn known_types() {
        for (kind, known) in [
            (*b"DOS\x07", true),
            (*b"DOS\x08", false),
            (*b"muF\x05", true),
            (*b"muF\x06", false),
            (*b"muFS", true),
            (*b"muFT", false),
        ] {
            let mut b = Builder::new(FFS, DISK_BLOCKS);
            let root = b.root;
            b.file(root, b"f", b"x");
            b.image[..4].copy_from_slice(&kind);
            assert_eq!(is_adf_image(&b.image), known, "{kind:?}");
        }
    }

    #[test]
    fn headers_under_another_number_are_refused() {
        let mut b = Builder::new(FFS, DISK_BLOCKS);
        let root = b.root;
        b.file(root, b"good", b"x");
        let moved = b.file(root, b"moved", b"y");
        b.put(moved, 4, moved + 1);
        b.seal(moved);
        let c = open(&b.image);
        assert_eq!(paths(&c), ["good"]);
        assert!(c.skipped_entries().unwrap().contains("another one"));
    }

    // Only one block can be reserved.
    #[test]
    fn hard_disk_headers_may_be_in_block_1() {
        let mut b = Builder::new(FFS, DISK_BLOCKS);
        b.next = 1;
        let root = b.root;
        assert_eq!(b.file(root, b"first", b"x"), 1);
        let c = open(&b.image);
        assert_eq!(paths(&c), ["first"]);
        assert_eq!(c.skipped_entries(), None);
    }

    #[test]
    fn ofs_block_headers_are_compared() {
        // Header of the file, position in the file.
        for field in [4, 8] {
            let mut b = Builder::new(OFS, DISK_BLOCKS);
            let root = b.root;
            let file = b.file(root, b"f", b"data");
            assert_eq!(open(&b.image).skipped_entries(), None);
            let data = b.get(file, 16);
            b.put(data, field, b.get(data, field) + 1);
            b.seal(data);
            let c = open(&b.image);
            assert_eq!(c.get_file("f"), Some(&b"data"[..]));
            let report = c.skipped_entries().unwrap();
            assert!(report.contains("damaged data block"), "{field}: {report}");
        }
    }

    #[test]
    fn dates_end_with_year_9999() {
        let mut header = [0u8; BLOCK_SIZE];
        let at = BLOCK_SIZE - END_DATE;
        header[at..at + 4].copy_from_slice(&(END_OF_DAYS - 1).to_be_bytes());
        let last = Timestamp::civil_seconds(9999, 12, 31, 0, 0, 0).unwrap();
        assert_eq!(header_time(&header, false), Some(Timestamp::local(last)));
        header[at..at + 4].copy_from_slice(&END_OF_DAYS.to_be_bytes());
        assert_eq!(header_time(&header, false), None);
    }

    #[test]
    fn paths_are_bounded_by_the_budget() {
        let mut b = Builder::new(FFS, 9400);
        let mut dir = b.root;
        for _ in 1..MAX_HARD_DISK_DIR_DEPTH {
            dir = b.dir(dir, &[b'd'; MAX_NAME_LEN]);
        }
        for index in 0..9200 {
            b.file(dir, format!("{index:030}").as_bytes(), b"");
        }
        let c = open(&b.image);
        let total: usize = c.entries.iter().map(|entry| entry.path.len()).sum();
        assert!(total as u64 <= crate::limits::BUDGET_FLOOR);
        assert!(c.skipped_entries().unwrap().contains("paths exceed"));
    }

    #[test]
    fn root_search_prefers_the_middle() {
        let mut b = Builder::new(FFS, 6000);
        let root = b.root;
        let file = b.file(root, b"f", b"x");
        // Copies of the root whose files point back to them.
        let copy = |b: &mut Builder, to: u32| {
            let header = b.alloc();
            for (from, to) in [(file, header), (root, to)] {
                let from = from as usize * BLOCK_SIZE;
                let to = to as usize * BLOCK_SIZE;
                b.image.copy_within(from..from + BLOCK_SIZE, to);
            }
            b.put(header, 4, header);
            b.put(header, 500, to);
            b.seal(header);
            for slot in 0..TABLE_ENTRIES {
                if b.get(to, OFF_TABLE + slot * 4) != 0 {
                    b.put(to, OFF_TABLE + slot * 4, header);
                }
            }
            b.seal(to);
        };
        copy(&mut b, 2900);
        copy(&mut b, 3200);
        let found =
            |b: &Builder| Volume::find(&b.image).map(|volume| (volume.block_size, volume.root));
        assert_eq!(found(&b), Some((BLOCK_SIZE, root)));
        b.put(root, 20, 1);
        assert_eq!(found(&b), Some((BLOCK_SIZE, 2900)));
        b.put(2900, 20, 1);
        assert_eq!(found(&b), Some((BLOCK_SIZE, 3200)));
        b.put(3200, 20, 1);
        assert_eq!(found(&b), None);
    }

    // The files that are left on a cut floppy are read as before.
    #[test]
    fn cut_floppies_stay_floppies() {
        let mut b = Builder::new(FFS, DD_BLOCKS);
        let root = b.root;
        b.file(root, b"file", b"content");
        b.header(root, b"link", ST_LINKFILE);
        for (slot, lost) in (0..8).map(|index| (index * 9, 1700 + index as u32)) {
            if b.get(root, OFF_TABLE + slot * 4) == 0 {
                b.put(root, OFF_TABLE + slot * 4, lost);
            }
        }
        b.seal(root);
        let c = open(&b.image[..1000 * BLOCK_SIZE]);
        assert_eq!(paths(&c), ["file"]);
        assert!(c.skipped_entries().unwrap().starts_with("ADF: skipped"));
    }

    #[test]
    fn truncated_image_does_not_panic() {
        let mut b = Builder::new(OFS, DD_BLOCKS);
        let root = b.root;
        b.file(root, b"file", &pattern(5000));
        for len in [0, 3, 4, 511, 512, 1024, 881 * BLOCK_SIZE - 1] {
            assert!(!is_adf_image(&b.image[..len]));
            assert!(AdfContainer::from_bytes(&b.image[..len], "t".to_string(), 32).is_err());
        }
    }

    #[test]
    fn container_info_and_depth() {
        let mut b = Builder::new(OFS, DD_BLOCKS);
        let root = b.root;
        b.file(root, b"f", b"x");
        let info = open(&b.image).info();
        assert_eq!(info.format, ContainerFormat::Adf);
        assert_eq!(info.entry_count, Some(1));
        assert!(AdfContainer::from_bytes(&b.image, "disk.adf".to_string(), 0).is_err());
    }
}
