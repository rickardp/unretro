#[cfg(feature = "edit")]
pub(crate) mod edit;

use crate::compat::{String, Vec, format, vec};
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

const T_HEADER: u32 = 2;
const T_LIST: u32 = 16;

const ST_ROOT: i32 = 1;
const ST_USERDIR: i32 = 2;
const ST_SOFTLINK: i32 = 3;
const ST_LINKDIR: i32 = 4;
const ST_FILE: i32 = -3;
const ST_LINKFILE: i32 = -4;

// Block field offsets (big-endian longs).
const OFF_TYPE: usize = 0;
const OFF_HT_SIZE: usize = 12;
const OFF_TABLE: usize = 24;
// Data block pointers are stored backwards from the end of the table.
const OFF_TABLE_LAST: usize = OFF_TABLE + (TABLE_ENTRIES - 1) * 4;
const OFF_BYTE_SIZE: usize = 324;
const OFF_NAME_LEN: usize = 432;
const OFF_HASH_CHAIN: usize = 496;
const OFF_EXTENSION: usize = 504;
const OFF_SEC_TYPE: usize = 508;

const MAX_NAME_LEN: usize = 30;

// Long name volumes (DOS\6, DOS\7) keep an entry's name and comment as two
// counted strings back to back in one 112-byte field.
const T_COMMENT: u32 = 64;
const OFF_LONG_NAME_LEN: usize = 328;
const LONG_NAME_FIELD: usize = 112;
const MAX_LONG_NAME_LEN: usize = LONG_NAME_FIELD - 2;
const MAX_COMMENT_LEN: usize = 79;
const OFF_COMMENT_BLOCK: usize = 440;
const OFF_LONG_DAYS: usize = 452;

/// OFS data blocks carry a 24-byte header before the payload.
const OFS_DATA_HEADER: usize = 24;

const DD_ROOT_BLOCK: u32 = 880;
const HD_ROOT_BLOCK: u32 = 1760;

const MAX_DIR_DEPTH: u32 = 32;

// Path bytes held per image byte. Names of at most 30 characters cannot reach
// this; long names in nested directories could.
const PATH_RATIO: u64 = 4;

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

#[allow(clippy::cast_possible_wrap)]
fn sec_type(block: &[u8]) -> i32 {
    be32(block, OFF_SEC_TYPE) as i32
}

/// All longs of a header block sum to zero.
fn checksum_ok(block: &[u8]) -> bool {
    block.chunks_exact(4).fold(0u32, |sum, c| {
        sum.wrapping_add(u32::from_be_bytes([c[0], c[1], c[2], c[3]]))
    }) == 0
}

/// `DOS\6` and `DOS\7`. The bits of these two types are not separate flags.
const fn has_long_names(dos_type: u8) -> bool {
    matches!(dos_type, 6 | 7)
}

/// The counted name of an entry block; `None` when empty or over-long.
fn raw_name(header: &[u8], long_names: bool) -> Option<&[u8]> {
    let (at, max) = if long_names {
        (OFF_LONG_NAME_LEN, MAX_LONG_NAME_LEN)
    } else {
        (OFF_NAME_LEN, MAX_NAME_LEN)
    };
    let len = usize::from(header[at]);
    (1..=max)
        .contains(&len)
        .then(|| &header[at + 1..at + 1 + len])
}

/// Length of the comment stored after a long name; `None` when it is invalid.
fn inline_comment_len(header: &[u8], name_len: usize) -> Option<usize> {
    let len = usize::from(header[OFF_LONG_NAME_LEN + 1 + name_len]);
    (len <= MAX_COMMENT_LEN && name_len + 2 + len <= LONG_NAME_FIELD).then_some(len)
}

fn comment_block_ok(b: &[u8], number: u32, entry: u32) -> bool {
    be32(b, OFF_TYPE) == T_COMMENT
        && checksum_ok(b)
        && be32(b, 4) == number
        && be32(b, 8) == entry
        && usize::from(b[OFF_TABLE]) <= MAX_COMMENT_LEN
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

// =============================================================================
// Format Detection
// =============================================================================

#[must_use]
pub fn is_adf_image(data: &[u8]) -> bool {
    find_root_block(data).is_some()
}

// =============================================================================
// Volume walk
// =============================================================================

struct AdfFileEntry {
    path: String,
    data: Vec<u8>,
    modified: Option<Timestamp>,
}

// Last change of a file header: days since 1978-01-01, minutes past
// midnight and ticks of 1/50 second, in zone-less local time.
const OFF_DAYS: usize = 420;
pub(crate) const AMIGA_EPOCH_OFFSET: i64 = 252_460_800;

fn header_time(header: &[u8], long_names: bool) -> Option<Timestamp> {
    let at = if long_names { OFF_LONG_DAYS } else { OFF_DAYS };
    let (days, minutes, ticks) = (be32(header, at), be32(header, at + 4), be32(header, at + 8));
    (minutes < 24 * 60 && ticks < 60 * 50).then(|| {
        Timestamp::local(
            AMIGA_EPOCH_OFFSET
                + i64::from(days) * 86_400
                + i64::from(minutes) * 60
                + i64::from(ticks / 50),
        )
    })
}

struct Walk<'a> {
    data: &'a [u8],
    blocks: u32,
    ffs: bool,
    long_names: bool,
    // One bit per block. Every metadata block is claimed at most once, which
    // bounds the walk and breaks hash-chain, extension and directory cycles.
    claimed: Vec<u8>,
    budget: OutputBudget,
    path_budget: OutputBudget,
    exhausted: bool,
    entries: Vec<AdfFileEntry>,
    damage_count: usize,
    first_damage: Option<String>,
}

impl<'a> Walk<'a> {
    fn new(data: &'a [u8], dos_type: u8) -> Self {
        let blocks = block_count(data);
        Self {
            data,
            blocks,
            ffs: dos_type & 1 != 0,
            long_names: has_long_names(dos_type),
            claimed: vec![0u8; blocks as usize / 8 + 1],
            // File data is copied verbatim, so a sane volume never yields
            // more than it holds; aliased data blocks would.
            budget: OutputBudget::for_input(data.len(), 1),
            path_budget: OutputBudget::for_input(data.len(), PATH_RATIO),
            exhausted: false,
            entries: Vec::new(),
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

    fn claim(&mut self, number: u32) -> bool {
        let (byte, bit) = (number as usize / 8, 1u8 << (number % 8));
        let fresh = self.claimed[byte] & bit == 0;
        self.claimed[byte] |= bit;
        fresh
    }

    // Validated, not previously claimed metadata block of the given type.
    fn metadata_block(&mut self, number: u32, block_type: u32) -> Option<&'a [u8]> {
        if number < 2 || number >= self.blocks {
            self.damage(number, "pointer outside the image");
            return None;
        }
        if !self.claim(number) {
            self.damage(number, "block referenced more than once");
            return None;
        }
        let b = block(self.data, number)?;
        if be32(b, OFF_TYPE) != block_type {
            self.damage(number, "unexpected block type");
            return None;
        }
        if !checksum_ok(b) {
            self.damage(number, "bad checksum");
            return None;
        }
        Some(b)
    }

    fn walk(&mut self, root: u32) {
        self.claim(root);
        let mut pending: Vec<(u32, String, u32)> = vec![(root, String::new(), MAX_DIR_DEPTH)];

        while let Some((dir, dir_path, depth)) = pending.pop() {
            let Some(dir_block) = block(self.data, dir) else {
                continue;
            };
            for slot in 0..TABLE_ENTRIES {
                let mut key = be32(dir_block, OFF_TABLE + slot * 4);
                while key != 0 && !self.exhausted {
                    let Some(header) = self.metadata_block(key, T_HEADER) else {
                        // The chain pointer of a rejected block is not trusted.
                        break;
                    };
                    let next = be32(header, OFF_HASH_CHAIN);
                    let kind = sec_type(header);

                    match (kind, raw_name(header, self.long_names)) {
                        // Links alias other headers; following them could loop.
                        (ST_SOFTLINK | ST_LINKDIR | ST_LINKFILE, _) => {}
                        (ST_USERDIR | ST_FILE, None) => self.damage(key, "invalid entry name"),
                        (ST_USERDIR, Some(name)) => {
                            self.check_comment(header, key, name.len());
                            if depth <= 1 {
                                self.damage(key, "directory nesting too deep");
                            } else if let Some(path) = self.entry_path(&dir_path, name, key) {
                                pending.push((key, path, depth - 1));
                            }
                        }
                        (ST_FILE, Some(name)) => {
                            self.check_comment(header, key, name.len());
                            if let Some(path) = self.entry_path(&dir_path, name, key) {
                                let data = self.read_file(header, key);
                                self.entries.push(AdfFileEntry {
                                    path,
                                    data,
                                    modified: header_time(header, self.long_names),
                                });
                            }
                        }
                        _ => self.damage(key, "unknown entry type"),
                    }
                    key = next;
                }
            }
        }
    }

    fn entry_path(&mut self, parent: &str, name: &[u8], key: u32) -> Option<String> {
        let name = latin1_name(name);
        let len = parent.len() + 1 + name.len();
        if self.path_budget.charge(len, "ADF").is_err() {
            self.exhausted = true;
            self.damage(key, "paths exceed the size budget");
            return None;
        }
        Some(join_path(parent, &name))
    }

    // Comments are not surfaced, so a bad one is only reported. The block is
    // not claimed: a wrong pointer must not hide the entry it points at, and
    // the back pointer already ties a comment block to one entry.
    fn check_comment(&mut self, header: &[u8], key: u32, name_len: usize) {
        if !self.long_names {
            return;
        }
        let number = be32(header, OFF_COMMENT_BLOCK);
        match inline_comment_len(header, name_len) {
            None => self.damage(key, "invalid comment length"),
            Some(0) if number != 0 => {
                let valid = number >= 2
                    && number < self.blocks
                    && block(self.data, number).is_some_and(|b| comment_block_ok(b, number, key));
                if !valid {
                    self.damage(number, "invalid comment block");
                }
            }
            Some(_) => {}
        }
    }

    fn read_file(&mut self, header: &'a [u8], header_block: u32) -> Vec<u8> {
        let size = be32(header, OFF_BYTE_SIZE) as usize;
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
                let Some(data_block) = block(self.data, pointer) else {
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

            let extension = be32(list, OFF_EXTENSION);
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

fn latin1_name(raw: &[u8]) -> String {
    raw.iter()
        .map(|&b| if b == b'/' { '_' } else { char::from(b) })
        .collect()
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
    // Summary of blocks skipped while reading.
    damage: Option<String>,
}

impl AdfContainer {
    pub fn from_bytes(data: &[u8], prefix: String, depth: u32) -> Result<Self> {
        if depth == 0 {
            return Err(Error::MaxDepthExceeded);
        }

        let root = find_root_block(data)
            .ok_or_else(|| Error::invalid_format("No AmigaDOS filesystem found"))?;

        let mut walk = Walk::new(data, data[3]);
        walk.walk(root);

        let damage = walk.first_damage.take().map(|first| {
            format!(
                "ADF: skipped {} damaged item(s), first: {first}",
                walk.damage_count
            )
        });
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
    const OFS_LONG: u8 = 6;
    const FFS_LONG: u8 = 7;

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
            let offset = if has_long_names(self.flags) && block != self.root {
                OFF_LONG_NAME_LEN
            } else {
                OFF_NAME_LEN
            };
            let at = block as usize * BLOCK_SIZE + offset;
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
            if matches!(self.flags, 4 | 5) {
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

        // Long name volumes only. Returns the comment block, if one is needed.
        fn comment(&mut self, entry: u32, text: &[u8]) -> Option<u32> {
            let at = entry as usize * BLOCK_SIZE + OFF_LONG_NAME_LEN;
            let name_len = self.image[at] as usize;
            let (at, own) = if name_len + text.len() <= MAX_LONG_NAME_LEN {
                (at + 1 + name_len, None)
            } else {
                let own = self.alloc();
                self.put(own, OFF_TYPE, T_COMMENT);
                self.put(own, 4, own);
                self.put(own, 8, entry);
                self.put(entry, OFF_COMMENT_BLOCK, own);
                (own as usize * BLOCK_SIZE + OFF_TABLE, Some(own))
            };
            self.image[at] = text.len() as u8;
            self.image[at + 1..at + 1 + text.len()].copy_from_slice(text);
            if let Some(own) = own {
                self.seal(own);
            }
            self.seal(entry);
            own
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
        for flags in [OFS, FFS, FFS_INTL, FFS_DIRCACHE, OFS_LONG, FFS_LONG] {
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
            assert_eq!(entry.data, entry.path.as_bytes());
        }
    }

    #[test]
    fn reads_files_spanning_extension_blocks() {
        for flags in [OFS, FFS, OFS_LONG, FFS_LONG] {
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
        for flags in [FFS, FFS_LONG] {
            let mut b = Builder::new(flags, DD_BLOCKS);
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
        for flags in [OFS, FFS, OFS_LONG, FFS_LONG] {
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

    #[test]
    fn hash_slots_of_long_names_match_the_specification() {
        let b = Builder::new(FFS_LONG, DD_BLOCKS);
        let digits = "0123456789".repeat(10);
        for (name, slot) in [
            ("A name that is longer than thirty characters.txt", 51),
            ("docs", 25),
            ("12345678901234567890123456789012345678901234567890.txt", 1),
            (&format!("{}.txt", "1234567890".repeat(10)), 64),
            (&format!("xxxx{digits}012"), 56),
        ] {
            assert_eq!(b.hash(name.as_bytes()), slot, "{name}");
        }
    }

    #[test]
    fn reads_long_names_dates_and_comments_of_every_length() {
        for flags in [OFS_LONG, FFS_LONG] {
            let mut b = Builder::new(flags, DD_BLOCKS);
            let mut dir = b.root;
            let mut parent = String::new();
            let mut expected = Vec::new();
            for len in [1, 30, 31, 60, 107, 110] {
                let name = "n".repeat(len - 1) + "\u{e9}";
                let raw: Vec<u8> = name.chars().map(|c| c as u8).collect();
                for comment in [0, 1, 49, 50, 51, 79] {
                    let mut file_raw = raw.clone();
                    file_raw[0] = b'A' + (comment % 26) as u8;
                    let file = b.file(dir, &file_raw, &file_raw);
                    b.put(file, OFF_LONG_DAYS, 16_369);
                    b.put(file, OFF_LONG_DAYS + 4, 825);
                    b.put(file, OFF_LONG_DAYS + 8, 682);
                    b.seal(file);
                    let own = b.comment(file, &vec![b'c'; comment]);
                    assert_eq!(own.is_some(), len + comment > 110);
                    expected.push((format!("{parent}{}", latin1_name(&file_raw)), file_raw));
                }
                let next = b.dir(dir, &raw);
                b.comment(next, &[b'c'; 79]);
                parent = format!("{parent}{name}/");
                dir = next;
            }

            let c = open(&b.image);
            assert_eq!(visit_all(&c).1, None);
            assert_eq!(c.entries.len(), expected.len());
            for (path, data) in &expected {
                assert_eq!(c.get_file(path), Some(data.as_slice()), "{path}");
            }
            // 2022-10-26 13:45:13
            let time = Some(Timestamp::local(1_666_791_913));
            assert!(c.entries.iter().all(|e| e.modified == time));
        }
    }

    // The complete example of docs/adf/lnfs.md, section 9.1.
    #[test]
    fn reads_the_worked_example_of_the_specification() {
        let name = b"A name that is longer than thirty characters.txt";
        let comment =
            b"This comment does not fit beside the name, so it is kept in a block of its own.";
        let mut image = vec![0u8; DD_BLOCKS as usize * BLOCK_SIZE];
        image[..4].copy_from_slice(b"DOS\x07");
        let mut bytes = |block: usize, offset: usize, bytes: &[u8]| {
            let at = block * BLOCK_SIZE + offset;
            image[at..at + bytes.len()].copy_from_slice(bytes);
        };
        let date = [0, 0, 0x45, 0xE1, 0, 0, 4, 0x56, 0, 0, 3, 7];
        for (offset, long) in [
            (0, 2),
            (4, 0x362),
            (8, 1),
            (16, 0x363),
            (20, 0x0356_747D),
            (308, 0x363),
            (324, 12),
            (440, 0x364),
            (500, 0x370),
            (508, 0xFFFF_FFFD),
        ] {
            bytes(866, offset, &u32::to_be_bytes(long));
        }
        bytes(866, 328, &[48]);
        bytes(866, 329, name);
        bytes(866, 452, &date);
        bytes(867, 0, b"hello world\n");
        for (offset, long) in [(0, 64), (4, 0x364), (8, 0x362), (20, 0x7E41_65CD)] {
            bytes(868, offset, &u32::to_be_bytes(long));
        }
        bytes(868, 24, &[79]);
        bytes(868, 25, comment);
        for (offset, long) in [
            (0, 2),
            (4, 0x365),
            (20, 0x1923_551E),
            (500, 0x370),
            (508, 2),
        ] {
            bytes(869, offset, &u32::to_be_bytes(long));
        }
        bytes(869, 328, b"\x04docs\x05short");
        bytes(869, 452, &date);
        for (offset, long) in [
            (0, 2),
            (12, 72),
            (20, 0x46F9_D3D5),
            (124, 0x365),
            (228, 0x362),
            (312, u32::MAX),
            (316, 0x371),
            (468, 6),
            (496, 0x444F_5307),
            (508, 1),
        ] {
            bytes(880, offset, &u32::to_be_bytes(long));
        }
        for offset in [420, 472, 484] {
            bytes(
                880,
                offset,
                &[0, 0, 0x45, 0xE8, 0, 0, 2, 0x92, 0, 0, 5, 0x78],
            );
        }
        bytes(880, 432, b"\x07Example");

        let c = open(&image);
        assert_eq!(visit_all(&c).1, None);
        assert_eq!(paths(&c), [core::str::from_utf8(name).unwrap()]);
        assert_eq!(c.entries[0].data, b"hello world\n");
        // 2026-12-24 18:30:15
        assert_eq!(c.entries[0].modified, Some(Timestamp::local(1_798_137_015)));
    }

    // Damages a volume, given the header and the comment block of a file.
    type Change<'a> = &'a dyn Fn(&mut Builder, u32, u32);

    #[test]
    fn damaged_comments_are_reported_and_keep_the_file() {
        let name = [b'n'; 100];
        let build = |change: Change<'_>| {
            let mut b = Builder::new(FFS_LONG, DD_BLOCKS);
            let root = b.root;
            let file = b.file(root, &name, b"data");
            let comment = b.comment(file, b"eleven char").unwrap();
            b.file(root, b"other", b"other");
            change(&mut b, file, comment);
            let c = open(&b.image);
            assert_eq!(c.entries.len(), 2);
            assert_eq!(c.entries[0].data, b"data");
            visit_all(&c).1
        };
        let point = |b: &mut Builder, file: u32, to: u32| {
            b.put(file, OFF_COMMENT_BLOCK, to);
            b.seal(file);
        };
        assert_eq!(build(&|_, _, _| {}), None);
        let bad: [Change<'_>; 8] = [
            &|b, _, c| b.put(c, 20, 1),
            &|b, _, c| {
                b.put(c, OFF_TYPE, T_HEADER);
                b.seal(c);
            },
            &|b, _, c| {
                b.put(c, 4, c + 1);
                b.seal(c);
            },
            &|b, _, c| {
                b.put(c, 8, c);
                b.seal(c);
            },
            &|b, _, c| {
                b.put(c, OFF_TABLE, 80 << 24);
                b.seal(c);
            },
            // The header of the other file must stay readable.
            &|b, f, c| point(b, f, c + 1),
            &|b, f, _| point(b, f, u32::MAX),
            &|b, f, _| point(b, f, 1),
        ];
        for change in bad {
            assert!(build(change).unwrap().contains("invalid comment block"));
        }
        // 100 + 2 + 11 is one byte more than the field holds.
        let error = build(&|b, f, _| {
            b.image[f as usize * BLOCK_SIZE + OFF_LONG_NAME_LEN + 101] = 11;
            b.seal(f);
        });
        assert!(error.unwrap().contains("invalid comment length"));
        // A comment beside the name wins over the block number.
        assert_eq!(
            build(&|b, f, c| {
                b.image[f as usize * BLOCK_SIZE + OFF_LONG_NAME_LEN + 101] = 10;
                b.put(c, 20, 1);
                b.seal(f);
            }),
            None
        );
    }

    #[test]
    fn invalid_long_name_lengths_skip_the_entry() {
        for len in [0, 111, 255] {
            let mut b = Builder::new(FFS_LONG, DD_BLOCKS);
            let root = b.root;
            b.file(root, b"good", b"good");
            let bad = b.file(root, b"bad", b"bad");
            b.image[bad as usize * BLOCK_SIZE + OFF_LONG_NAME_LEN] = len;
            b.seal(bad);
            let c = open(&b.image);
            assert_eq!(paths(&c), ["good"]);
            assert!(visit_all(&c).1.unwrap().contains("invalid entry name"));
        }
    }

    #[test]
    fn nested_long_names_are_bounded_by_the_path_budget() {
        // 30 nested directories of 110 two-byte characters give paths of 6,850
        // bytes, 13 times the size of the block that names each file.
        let mut b = Builder::new(FFS_LONG, 8192);
        let mut dir = b.root;
        for _ in 0..30 {
            dir = b.dir(dir, &[0xE9; 110]);
        }
        let mut previous = 0;
        for index in 0..4000 {
            let file = b.alloc();
            b.put(file, OFF_TYPE, T_HEADER);
            b.set_name(file, format!("{index:0110}").as_bytes());
            b.put(file, OFF_SEC_TYPE, ST_FILE as u32);
            b.put(file, OFF_HASH_CHAIN, previous);
            b.seal(file);
            previous = file;
        }
        b.put(dir, OFF_TABLE, previous);
        b.seal(dir);

        let c = open(&b.image);
        let held: usize = c.entries.iter().map(|e| e.path.len()).sum();
        assert!(held as u64 <= crate::limits::BUDGET_FLOOR);
        assert!(!c.entries.is_empty() && c.entries.len() < 4000);
        assert!(c.damage.as_deref().unwrap().contains("paths exceed"));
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
