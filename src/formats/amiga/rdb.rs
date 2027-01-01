//! Amiga hard disk images with a Rigid Disk Block (`RDSK`).
//!
//! The container lists the partitions and the file systems stored for them;
//! the loader detects what each partition holds. The format is specified in
//! `docs/rdb/rdb.md`.

use core::ops::Range;

use crate::compat::{FastMap, String, Vec, format};
use crate::error::{Error, Result};
use crate::format::ContainerFormat;
use crate::{Container, ContainerInfo, Entry};

// The block is looked for at these many multiples of 512 bytes.
const SEARCHED: usize = 16;
const SECTOR: usize = 512;
const NULL: u32 = u32::MAX;

const MAX_PARTITIONS: usize = 1024;
const MAX_HANDLERS: usize = 256;
const MAX_SEGMENTS: usize = 65_536;

// Offsets in all blocks, in longs.
const SUMMED: usize = 1;
const NEXT: usize = 4;

// Windows 95 writes a signature here into the first sector of a disk.
const DISK_SIGNATURE: usize = 0xDC / 4;

// Offsets in `RDSK`, in longs.
const BLOCK_BYTES: usize = 4;
const BAD_BLOCKS: usize = 6;
const PARTITIONS: usize = 7;
const FILE_SYSTEMS: usize = 8;

// Offsets in `PART`; the environment is a table of longs.
const DRIVE_NAME: usize = 36;
const MAX_DRIVE_NAME: usize = 31;
const ENVIRONMENT: usize = 32;
const SIZE_BLOCK: usize = 1;
const SURFACES: usize = 3;
const BLOCKS_PER_TRACK: usize = 5;
const LOW_CYLINDER: usize = 9;
const HIGH_CYLINDER: usize = 10;

// Offsets in `FSHD`, in longs, and where the contents of `LSEG` start.
const DOS_TYPE: usize = 8;
const SEGMENTS: usize = 18;
const SEGMENT_DATA: usize = 5;

fn long(block: &[u8], index: usize) -> u32 {
    let at = index * 4;
    u32::from_be_bytes([block[at], block[at + 1], block[at + 2], block[at + 3]])
}

fn sum(block: &[u8], longs: usize) -> u32 {
    (0..longs).fold(0, |sum: u32, index| sum.wrapping_add(long(block, index)))
}

struct Disk<'a> {
    data: &'a [u8],
    block_size: usize,
    root: &'a [u8],
    // Where the root is in the image.
    position: usize,
}

impl<'a> Disk<'a> {
    fn find(data: &'a [u8]) -> Option<Self> {
        (0..SEARCHED).find_map(|sector| {
            let block = data.get(sector * SECTOR..)?;
            let block = &block[..block.len().min(SECTOR)];
            if !(block.starts_with(b"RDSK") || block.starts_with(b"CDSK")) || block.len() < 256 {
                return None;
            }
            let longs = long(block, SUMMED) as usize;
            if !(64..=128).contains(&longs) || longs * 4 > block.len() {
                return None;
            }
            let sum = sum(block, longs);
            if sum != 0 && (sector != 0 || sum != long(block, DISK_SIGNATURE)) {
                return None;
            }
            let block_size = long(block, BLOCK_BYTES) as usize;
            is_block_size(block_size as u64).then_some(Self {
                data,
                block_size,
                root: block,
                position: sector * SECTOR,
            })
        })
    }

    // A block of a list. Its length in longs is right, and so is its sum.
    fn block(
        &self,
        number: u32,
        id: &[u8; 4],
        least: usize,
    ) -> core::result::Result<(&'a [u8], usize), &'static str> {
        let block = usize::try_from(number)
            .ok()
            .and_then(|number| number.checked_mul(self.block_size))
            .and_then(|start| self.data.get(start..start.checked_add(self.block_size)?))
            .ok_or("lies outside the image")?;
        if !block.starts_with(id) {
            return Err("is of another kind");
        }
        let longs = long(block, SUMMED) as usize;
        if !(least..=self.block_size / 4).contains(&longs) {
            return Err("has a wrong length");
        }
        if sum(block, longs) != 0 {
            return Err("has a wrong checksum");
        }
        Ok((block, longs))
    }

    // The blocks of a list up to the first one that cannot be trusted.
    fn list(
        &self,
        first: u32,
        id: &[u8; 4],
        limit: usize,
        what: &str,
        problems: &mut Problems,
    ) -> Vec<&'a [u8]> {
        let mut blocks = Vec::new();
        let mut seen = FastMap::<u32, ()>::default();
        let mut number = first;
        while number != NULL {
            if blocks.len() == limit {
                problems.add(|| format!("more than {limit} {what}s"));
                break;
            }
            if seen.insert(number, ()).is_some() {
                problems.add(|| format!("the {what} list returns to block {number}"));
                break;
            }
            match self.block(number, id, 64) {
                Ok((block, _)) => {
                    blocks.push(block);
                    number = long(block, NEXT);
                }
                Err(reason) => {
                    problems.add(|| format!("the {what} list ends early: block {number} {reason}"));
                    break;
                }
            }
        }
        blocks
    }

    // The contents of a list of `LSEG` blocks. Blocks belong to one list only.
    fn segments(
        &self,
        first: u32,
        used: &mut FastMap<u32, ()>,
    ) -> core::result::Result<Vec<u8>, String> {
        let mut contents = Vec::new();
        let mut number = first;
        while number != NULL {
            if used.len() == MAX_SEGMENTS {
                return Err(format!("more than {MAX_SEGMENTS} blocks"));
            }
            if used.contains_key(&number) {
                return Err(format!("block {number} is used twice"));
            }
            let (block, longs) = self
                .block(number, b"LSEG", SEGMENT_DATA)
                .map_err(|reason| format!("block {number} {reason}"))?;
            used.insert(number, ());
            contents.extend_from_slice(&block[SEGMENT_DATA * 4..longs * 4]);
            number = long(block, NEXT);
        }
        Ok(contents)
    }
}

const fn is_block_size(size: u64) -> bool {
    size.is_power_of_two() && size >= 512 && size <= 32_768
}

// The bytes of a partition on the disk, which may not all be in the image.
fn partition_range(block: &[u8]) -> core::result::Result<(u64, u64), &'static str> {
    let entry = |index| u64::from(long(block, ENVIRONMENT + index));
    if (entry(0) as usize) < HIGH_CYLINDER {
        return Err("has no position");
    }
    let sector = entry(SIZE_BLOCK) * 4;
    if !is_block_size(sector) {
        return Err("has an unknown sector size");
    }
    let (low, high) = (entry(LOW_CYLINDER), entry(HIGH_CYLINDER));
    if high < low {
        return Err("ends before it starts");
    }
    let cylinder = entry(SURFACES) * entry(BLOCKS_PER_TRACK);
    if cylinder == 0 {
        return Err("has no tracks");
    }
    let range = cylinder
        .checked_mul(sector)
        .and_then(|cylinder| Some((low.checked_mul(cylinder)?, cylinder)))
        .and_then(|(start, cylinder)| Some((start, (high - low + 1).checked_mul(cylinder)?)));
    range.ok_or("has an impossible position")
}

/// What the lists of a disk say about whether it is still one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Evidence {
    /// Nothing that they list is in the image.
    Empty,
    /// They list a partition or a file system.
    Listed,
    /// A partition holds an Amiga volume.
    Volume,
}

/// The evidence for the disk in `data`, `None` without a Rigid Disk Block. A
/// disk formatted for another system can keep its block.
pub(crate) fn evidence(data: &[u8]) -> Option<Evidence> {
    let disk = Disk::find(data)?;
    let len = data.len() as u64;
    let mut ignored = Problems::default();
    let first = long(disk.root, PARTITIONS);
    let partitions: Vec<_> = disk
        .list(first, b"PART", MAX_PARTITIONS, "partition", &mut ignored)
        .into_iter()
        .filter_map(|block| partition_range(block).ok())
        .filter(|&(start, _)| start < len)
        .map(|(start, size)| start as usize..start.saturating_add(size).min(len) as usize)
        .collect();
    // Partitions that overlap are not searched over and over.
    let mut unsearched = data.len();
    let holds_volume = partitions
        .iter()
        .filter(|range| !range.contains(&disk.position))
        .filter(|range| {
            let left = unsearched.checked_sub(range.len());
            unsearched = left.unwrap_or(unsearched);
            left.is_some()
        })
        .map(|range| &data[range.clone()])
        .any(|data| {
            data.starts_with(b"PFS") || data.starts_with(b"SFS\0") || super::adf::is_adf_image(data)
        });
    if holds_volume {
        return Some(Evidence::Volume);
    }
    let first = long(disk.root, FILE_SYSTEMS);
    let listed = !partitions.is_empty()
        || disk
            .list(first, b"FSHD", MAX_HANDLERS, "file system", &mut ignored)
            .iter()
            .any(|block| {
                disk.block(long(block, SEGMENTS), b"LSEG", SEGMENT_DATA)
                    .is_ok()
            });
    Some(if listed {
        Evidence::Listed
    } else {
        Evidence::Empty
    })
}

// The name of the drive, if it can be a file name as it is.
fn drive_name(block: &[u8]) -> Option<String> {
    let len = usize::from(block[DRIVE_NAME]).min(MAX_DRIVE_NAME);
    let name: String = block[DRIVE_NAME + 1..][..len]
        .iter()
        .map(|&byte| char::from(byte))
        .collect();
    (!name.is_empty() && crate::sanitize_path_component(&name) == name).then_some(name)
}

fn numbered(index: usize) -> String {
    format!("p{index}.img")
}

// Drive names where they are usable and unique.
fn partition_names(blocks: &[&[u8]], numeric: bool) -> Vec<String> {
    let names: Vec<_> = blocks
        .iter()
        .map(|block| {
            let name = drive_name(block).filter(|_| !numeric)?;
            Some((name.to_lowercase(), name))
        })
        .collect();
    let mut count = FastMap::<&str, usize>::default();
    for (key, _) in names.iter().flatten() {
        *count.entry(key).or_default() += 1;
    }
    let mut chosen: Vec<_> = names
        .iter()
        .map(|name| name.as_ref().filter(|(key, _)| count[key.as_str()] == 1))
        .collect();

    // A number can be the name of another drive, which then loses it and gets
    // a number as well.
    let holders: FastMap<&str, usize> = chosen
        .iter()
        .enumerate()
        .filter_map(|(index, name)| Some((name.as_ref()?.0.as_str(), index)))
        .collect();
    let mut unsettled: Vec<usize> = (0..chosen.len())
        .filter(|&index| chosen[index].is_none())
        .collect();
    while let Some(index) = unsettled.pop() {
        if let Some(&holder) = holders.get(numbered(index).as_str()) {
            if holder != index && chosen[holder].take().is_some() {
                unsettled.push(holder);
            }
        }
    }
    chosen
        .iter()
        .enumerate()
        .map(|(index, name)| name.map_or_else(|| numbered(index), |(_, name)| name.clone()))
        .collect()
}

// `DOS3` for `DOS\3`.
fn handler_type(block: &[u8]) -> String {
    let mut name = String::new();
    for byte in long(block, DOS_TYPE).to_be_bytes() {
        match byte {
            0x21..=0x7E => name.push(char::from(byte)),
            0..=0x1F => name.push_str(&format!("{byte}")),
            _ => name.push_str(&format!("x{byte:02x}")),
        }
    }
    crate::sanitize_path_component(&name)
}

#[derive(Default)]
struct Problems {
    first: Vec<String>,
    count: usize,
}

impl Problems {
    fn add(&mut self, problem: impl FnOnce() -> String) {
        self.count += 1;
        if self.first.len() < 3 {
            self.first.push(problem());
        }
    }

    fn message(&self) -> Option<String> {
        let more = self.count - self.first.len();
        (self.count > 0).then(|| {
            let first = self.first.join("; ");
            if more == 0 {
                format!("RDB: {first}")
            } else {
                format!("RDB: {first} (and {more} more problems)")
            }
        })
    }
}

// Whether `entry` would open as something that can hold further disks as they
// are: a disk, a partition table or an archive.
fn opens_as_other_than_volume(entry: &Entry<'_>) -> bool {
    match crate::detect_format(entry.path, Some(entry.data)) {
        Some(ContainerFormat::Adf) => false,
        #[cfg(feature = "dos")]
        Some(ContainerFormat::Fat | ContainerFormat::Iso9660 | ContainerFormat::Udf) => false,
        #[cfg(feature = "macintosh")]
        Some(ContainerFormat::Hfs) => false,
        #[cfg(feature = "next")]
        Some(ContainerFormat::Ufs) => false,
        #[cfg(feature = "beos")]
        Some(ContainerFormat::Bfs) => false,
        None => false,
        Some(_) => true,
    }
}

enum Contents {
    Partition(Range<usize>),
    Handler(Vec<u8>),
}

struct Item {
    name: String,
    contents: Contents,
    // A partition with bytes of an earlier one.
    overlaps: bool,
    // A partition with exactly the bytes of an earlier one.
    repeats: bool,
}

/// Whether `data` is the image of an Amiga hard disk with a Rigid Disk Block.
#[must_use]
pub fn is_rdb_image(data: &[u8]) -> bool {
    Disk::find(data).is_some()
}

/// Container listing the partitions of an Amiga hard disk.
pub struct RdbContainer<D> {
    data: D,
    prefix: String,
    items: Vec<Item>,
    index: crate::formats::PathIndex,
    problems: Option<String>,
    // Where the partition table is in `data`.
    root: usize,
}

impl<D: AsRef<[u8]>> RdbContainer<D> {
    /// Read the partition table of `data`.
    ///
    /// # Errors
    ///
    /// Fails when `depth` is zero or there is no valid Rigid Disk Block.
    pub fn from_bytes(
        data: D,
        prefix: String,
        depth: u32,
        numeric_identifiers: bool,
    ) -> Result<Self> {
        if depth == 0 {
            return Err(Error::MaxDepthExceeded);
        }
        let disk = Disk::find(data.as_ref())
            .ok_or_else(|| Error::invalid_format("No Rigid Disk Block found"))?;
        let mut problems = Problems::default();
        if long(disk.root, BAD_BLOCKS) != NULL {
            problems.add(|| "the list of bad blocks is not applied".into());
        }
        let mut items = read_partitions(&disk, numeric_identifiers, &mut problems);
        read_handlers(&disk, &mut items, &mut problems);

        let root = disk.position;
        let index = crate::formats::PathIndex::new(items.iter().map(|item| item.name.as_str()));
        Ok(Self {
            data,
            prefix,
            items,
            index,
            problems: problems.message(),
            root,
        })
    }

    fn contents<'a>(&'a self, item: &'a Item) -> &'a [u8] {
        match &item.contents {
            Contents::Partition(range) => &self.data.as_ref()[range.clone()],
            Contents::Handler(data) => data,
        }
    }
}

fn read_partitions(disk: &Disk<'_>, numeric: bool, problems: &mut Problems) -> Vec<Item> {
    let first = long(disk.root, PARTITIONS);
    let blocks = disk.list(first, b"PART", MAX_PARTITIONS, "partition", problems);
    let names = partition_names(&blocks, numeric);
    let len = disk.data.len() as u64;
    let mut items = Vec::new();
    for (index, (block, name)) in blocks.iter().zip(names).enumerate() {
        let shown = || match drive_name(block) {
            Some(drive) => format!("partition {index} ({drive})"),
            None => format!("partition {index}"),
        };
        let (start, size) = match partition_range(block) {
            Ok(range) => range,
            Err(reason) => {
                problems.add(|| format!("{} {reason}", shown()));
                continue;
            }
        };
        if start >= len {
            problems.add(|| format!("{} lies outside the image", shown()));
            continue;
        }
        let end = start.saturating_add(size);
        if end > len {
            let present = len - start;
            problems.add(|| {
                format!(
                    "{} is truncated, {present} of {size} bytes present",
                    shown()
                )
            });
        }
        let range = start as usize..end.min(len) as usize;
        let repeats = items.iter().any(
            |item: &Item| matches!(&item.contents, Contents::Partition(earlier) if *earlier == range),
        );
        let overlaps = items.iter().any(|item: &Item| {
            matches!(&item.contents, Contents::Partition(earlier)
                if earlier.start < range.end && range.start < earlier.end)
        });
        items.push(Item {
            name,
            contents: Contents::Partition(range),
            overlaps,
            repeats,
        });
    }
    items
}

fn read_handlers(disk: &Disk<'_>, items: &mut Vec<Item>, problems: &mut Problems) {
    let first = long(disk.root, FILE_SYSTEMS);
    let blocks = disk.list(first, b"FSHD", MAX_HANDLERS, "file system", problems);
    let mut taken: FastMap<String, ()> = items
        .iter()
        .map(|item| (item.name.to_lowercase(), ()))
        .collect();
    let mut used = FastMap::default();
    for (index, block) in blocks.into_iter().enumerate() {
        let segments = long(block, SEGMENTS);
        if segments == NULL {
            continue;
        }
        let kind = handler_type(block);
        let contents = match disk.segments(segments, &mut used) {
            Ok(contents) => contents,
            Err(reason) => {
                problems.add(|| format!("file system {index} ({kind}) is incomplete: {reason}"));
                continue;
            }
        };
        let mut name = format!("FileSystem-{kind}");
        while taken.contains_key(&name.to_lowercase()) {
            name.push_str(&format!("-{index}"));
        }
        taken.insert(name.to_lowercase(), ());
        items.push(Item {
            name,
            contents: Contents::Handler(contents),
            overlaps: false,
            repeats: false,
        });
    }
}

impl<D: AsRef<[u8]> + Send + Sync> Container for RdbContainer<D> {
    fn prefix(&self) -> &str {
        &self.prefix
    }

    fn visit(&self, visitor: &mut dyn FnMut(&Entry<'_>) -> Result<bool>) -> Result<()> {
        for item in &self.items {
            let path = format!("{}/{}", self.prefix, item.name);
            let entry = Entry::new(&path, &self.prefix, self.contents(item));
            if !visitor(&entry)? {
                break;
            }
        }
        Ok(())
    }

    fn skipped_entries(&self) -> Option<String> {
        self.problems.clone()
    }

    // A partition around the table would open as the same disk again, and with
    // several of them the paths multiply at every level. So they do if several
    // share another disk, perhaps inside a PC partition, an archive or a volume.
    fn is_opaque(&self, entry: &Entry<'_>) -> bool {
        let root = &self.data.as_ref()[self.root];
        let name = entry
            .path
            .strip_prefix(&self.prefix)
            .and_then(|path| path.strip_prefix('/'));
        let item = name.and_then(|name| self.index.find(name));
        entry
            .data
            .as_ptr_range()
            .contains(&core::ptr::from_ref(root))
            || item.is_some_and(|at| {
                let item = &self.items[at];
                item.repeats || item.overlaps && opens_as_other_than_volume(entry)
            })
    }

    fn info(&self) -> ContainerInfo {
        ContainerInfo {
            path: self.prefix.clone(),
            format: ContainerFormat::Rdb,
            entry_count: Some(self.items.len()),
        }
    }

    fn get_file(&self, path: &str) -> Option<&[u8]> {
        let index = self.index.find(path)?;
        Some(self.contents(&self.items[index]))
    }

    #[cfg(any(feature = "macintosh", feature = "dos"))]
    fn sibling_key(&self, path: &str) -> String {
        self.index.key(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Builder(Vec<u8>);

    impl Builder {
        fn new(sectors: usize) -> Self {
            let mut disk = Self(vec![0; sectors * SECTOR]);
            disk.block(0, b"RDSK", 64, 512);
            for list in [BAD_BLOCKS, PARTITIONS, FILE_SYSTEMS] {
                disk.put(0, list, NULL);
            }
            disk
        }

        // Sets a long and corrects the checksum.
        fn put(&mut self, sector: usize, index: usize, value: u32) {
            let at = sector * SECTOR + index * 4;
            self.0[at..at + 4].copy_from_slice(&value.to_be_bytes());
            let block = &self.0[sector * SECTOR..];
            let longs = long(block, SUMMED).min(128) as usize;
            let checksum = long(block, 2).wrapping_sub(sum(block, longs));
            let at = sector * SECTOR + 8;
            self.0[at..at + 4].copy_from_slice(&checksum.to_be_bytes());
        }

        fn block(&mut self, sector: usize, id: &[u8; 4], longs: u32, next: u32) {
            self.0[sector * SECTOR..][..4].copy_from_slice(id);
            self.put(sector, SUMMED, longs);
            self.put(sector, NEXT, next);
        }

        // One sector per cylinder.
        fn partition(&mut self, sector: usize, next: u32, name: &[u8], cylinders: [u32; 2]) {
            self.block(sector, b"PART", 64, next);
            let at = sector * SECTOR + DRIVE_NAME;
            self.0[at] = name.len() as u8;
            self.0[at + 1..][..name.len()].copy_from_slice(name);
            for (index, value) in [
                (0, 16),
                (SIZE_BLOCK, 128),
                (SURFACES, 1),
                (BLOCKS_PER_TRACK, 1),
                (LOW_CYLINDER, cylinders[0]),
                (HIGH_CYLINDER, cylinders[1]),
            ] {
                self.put(sector, ENVIRONMENT + index, value);
            }
        }

        fn open(&self) -> RdbContainer<&[u8]> {
            RdbContainer::from_bytes(&self.0[..], "disk".into(), 32, false).unwrap()
        }
    }

    fn names<D>(disk: &RdbContainer<D>) -> Vec<&str> {
        disk.items.iter().map(|item| item.name.as_str()).collect()
    }

    fn named(drives: &[&[u8]]) -> Vec<String> {
        let mut disk = Builder::new(64);
        disk.put(0, PARTITIONS, 1);
        for (index, name) in drives.iter().enumerate() {
            let next = if index + 1 == drives.len() {
                NULL
            } else {
                index as u32 + 2
            };
            disk.partition(index + 1, next, name, [40, 41]);
        }
        names(&disk.open()).into_iter().map(String::from).collect()
    }

    #[test]
    fn partitions_borrow_the_image() {
        let mut disk = Builder::new(20);
        disk.put(0, PARTITIONS, 1);
        disk.partition(1, NULL, b"DH0", [18, 18]);
        let image = &disk.0[..];
        let opened = disk.open();
        let data = opened.get_file("dh0").unwrap();
        assert!(core::ptr::eq(data, &image[18 * SECTOR..19 * SECTOR]));
        assert_eq!(opened.skipped_entries(), None);
        assert!(RdbContainer::from_bytes(image, "disk".into(), 0, false).is_err());
    }

    #[test]
    fn names_settle() {
        assert_eq!(
            named(&[b"DH0", b"dh0", b"DH1"]),
            ["p0.img", "p1.img", "DH1"]
        );
        // Every number is the name of the next drive.
        assert_eq!(
            named(&[b"", b"p0.img", b"P1.img", b"p2.img", b"p3.IMG"]),
            ["p0.img", "p1.img", "p2.img", "p3.img", "p4.img"]
        );
        assert_eq!(named(&[b"p0.img", b"x"]), ["p0.img", "x"]);
        assert_eq!(named(&[b"p5.img", b"."]), ["p5.img", "p1.img"]);
        assert_eq!(named(&[b"\x85", b"\xC4"]), ["p0.img", "Ä"]);
    }

    #[test]
    fn long_partition_lists_are_cut() {
        let sectors = MAX_PARTITIONS + 40;
        let mut disk = Builder::new(sectors);
        disk.put(0, PARTITIONS, 1);
        for index in 1..sectors - 1 {
            disk.partition(index, index as u32 + 1, b"", [1, 2]);
        }
        let opened = disk.open();
        assert_eq!(opened.items.len(), MAX_PARTITIONS);
        assert_eq!(
            opened.skipped_entries().unwrap(),
            "RDB: more than 1024 partitions"
        );
    }

    #[test]
    fn extreme_positions_are_refused() {
        for (values, reason) in [
            ([u32::MAX, u32::MAX, u32::MAX, 1, u32::MAX], "sector size"),
            ([128, u32::MAX, u32::MAX, 1, u32::MAX], "impossible"),
            ([8192, 1 << 31, 1 << 31, 0, 0], "impossible"),
            ([128, 1, 0, 1, 1], "no tracks"),
            ([128, 1, 1, 2, 1], "ends before"),
        ] {
            let mut disk = Builder::new(4);
            disk.put(0, PARTITIONS, 1);
            disk.partition(1, NULL, b"DH0", [0, 1]);
            for (index, value) in [
                SIZE_BLOCK,
                SURFACES,
                BLOCKS_PER_TRACK,
                LOW_CYLINDER,
                HIGH_CYLINDER,
            ]
            .into_iter()
            .zip(values)
            {
                disk.put(1, ENVIRONMENT + index, value);
            }
            let opened = disk.open();
            assert!(opened.items.is_empty());
            let report = opened.skipped_entries().unwrap();
            assert!(report.contains(reason), "{report}");
        }
        // The largest start that fits.
        let mut disk = Builder::new(4);
        disk.put(0, PARTITIONS, 1);
        disk.partition(1, NULL, b"DH0", [1, 1]);
        disk.put(1, ENVIRONMENT + SURFACES, 1 << 31);
        disk.put(1, ENVIRONMENT + BLOCKS_PER_TRACK, 1 << 23);
        let report = disk.open().skipped_entries().unwrap();
        assert!(report.contains("lies outside the image"), "{report}");
    }

    #[test]
    fn handlers_do_not_share_blocks() {
        let mut disk = Builder::new(64);
        disk.put(0, FILE_SYSTEMS, 1);
        for index in 1..=20 {
            let next = if index == 20 { NULL } else { index + 1 };
            disk.block(index as usize, b"FSHD", 64, next);
            disk.put(index as usize, DOS_TYPE, 0x444F_5303);
            // The first starts at the end of the list, the others before it.
            let first = if index == 1 { 60 } else { 41 + index };
            disk.put(index as usize, SEGMENTS, first);
        }
        for index in 42..=60 {
            let next = if index == 60 { NULL } else { index + 1 };
            disk.block(index as usize, b"LSEG", 128, next);
        }
        let opened = disk.open();
        assert_eq!(names(&opened), ["FileSystem-DOS3"]);
        assert_eq!(opened.contents(&opened.items[0]).len(), 492);
        let report = opened.skipped_entries().unwrap();
        assert!(report.contains("is used twice"), "{report}");
        assert!(report.ends_with("(and 16 more problems)"), "{report}");
    }

    #[test]
    fn handler_names() {
        let mut disk = Builder::new(64);
        disk.put(0, PARTITIONS, 1);
        disk.partition(1, NULL, b"filesystem-DOS3", [40, 41]);
        disk.put(0, FILE_SYSTEMS, 2);
        for (index, kind) in [*b"DOS\x03", *b"a/b\xFF", *b"DOS\x03"].iter().enumerate() {
            let sector = index + 2;
            let next = if index == 2 { NULL } else { sector as u32 + 1 };
            disk.block(sector, b"FSHD", 64, next);
            disk.put(sector, DOS_TYPE, u32::from_be_bytes(*kind));
            disk.put(sector, SEGMENTS, sector as u32 + 10);
            disk.block(sector + 10, b"LSEG", 5, NULL);
        }
        let opened = disk.open();
        assert_eq!(
            names(&opened),
            [
                "filesystem-DOS3",
                "FileSystem-DOS3-0",
                "FileSystem-a_bxff",
                "FileSystem-DOS3-2"
            ]
        );
        assert_eq!(opened.skipped_entries(), None);
    }

    #[test]
    fn bad_block_list_is_reported() {
        let mut disk = Builder::new(4);
        disk.put(0, BAD_BLOCKS, 2);
        let report = disk.open().skipped_entries().unwrap();
        assert_eq!(report, "RDB: the list of bad blocks is not applied");
    }

    #[test]
    fn partitions_around_the_table_are_opaque() {
        let mut disk = Builder::new(64);
        let table = disk.0[..SECTOR].to_vec();
        disk.0[5 * SECTOR..6 * SECTOR].copy_from_slice(&table);
        disk.0[..SECTOR].fill(0);
        disk.put(5, PARTITIONS, 6);
        let ranges = [[0, 63], [0, 20], [5, 40], [4, 4], [6, 63], [0, 4], [0, 5]];
        for (index, range) in ranges.into_iter().enumerate() {
            let next = if index == 6 { NULL } else { index as u32 + 7 };
            disk.partition(index + 6, next, b"", range);
        }
        let opened = disk.open();
        let mut opaque = Vec::new();
        opened
            .visit(&mut |entry| {
                opaque.push(opened.is_opaque(entry));
                Ok(true)
            })
            .unwrap();
        assert_eq!(opaque, [true, true, true, false, false, false, true]);
    }

    #[test]
    fn overlapping_partitions_only_open_as_volumes() {
        let mut disk = Builder::new(4096);
        disk.put(0, PARTITIONS, 1);
        let volume = 2000;
        let ranges = [
            [20, 60],
            [20, 60],
            [30, 50],
            [61, 99],
            [100, volume],
            [volume, 4000],
            [volume, 4000],
        ];
        for (index, range) in ranges.into_iter().enumerate() {
            let next = if index == 6 { NULL } else { index as u32 + 2 };
            disk.partition(index + 1, next, b"", range);
        }
        let table = Builder::new(1).0;
        for sector in [20, 30, 61] {
            disk.0[sector * SECTOR..][..SECTOR].copy_from_slice(&table);
        }
        // An empty volume: 1760 blocks with the root in the middle.
        let start = volume as usize * SECTOR;
        disk.0[start..][..4].copy_from_slice(b"DOS\0");
        let root = &mut disk.0[start + 880 * SECTOR..][..SECTOR];
        for (index, value) in [(0, 2), (3, 72), (127, 1)] {
            root[index * 4..][..4].copy_from_slice(&u32::to_be_bytes(value));
        }
        let checksum = 0u32.wrapping_sub(sum(root, 128));
        root[20..24].copy_from_slice(&checksum.to_be_bytes());

        let opened = disk.open();
        let mut opaque = Vec::new();
        opened
            .visit(&mut |entry| {
                opaque.push(opened.is_opaque(entry));
                Ok(true)
            })
            .unwrap();
        // The third has the block of its own disk, the last two a volume.
        assert_eq!(opaque, [false, true, true, false, false, false, true]);
        assert_eq!(opened.skipped_entries(), None);
    }

    #[test]
    fn segments_of_all_handlers_are_limited() {
        let mut disk = Builder::new(MAX_SEGMENTS + 4);
        disk.put(0, FILE_SYSTEMS, 1);
        disk.block(1, b"FSHD", 64, NULL);
        disk.put(1, SEGMENTS, 2);
        let last = MAX_SEGMENTS + 2;
        for index in 2..=last {
            let next = if index == last {
                NULL
            } else {
                index as u32 + 1
            };
            disk.block(index, b"LSEG", 5, next);
        }
        let opened = disk.open();
        assert!(opened.items.is_empty());
        let report = opened.skipped_entries().unwrap();
        assert!(report.contains("more than 65536 blocks"), "{report}");

        disk.put(last - 1, NEXT, NULL);
        assert_eq!(disk.open().items.len(), 1);
    }

    #[test]
    fn disk_signatures_belong_to_the_first_sector() {
        let mut disk = Builder::new(1);
        disk.0[DISK_SIGNATURE * 4..][..4].copy_from_slice(b"\x12\x34\x56\x78");
        assert!(is_rdb_image(&disk.0));
        assert!(!is_rdb_image(&[&[0; SECTOR][..], &disk.0].concat()));
    }

    #[test]
    fn evidence_comes_from_the_image() {
        let mut disk = Builder::new(20);
        assert_eq!(evidence(&disk.0), Some(Evidence::Empty));
        assert_eq!(evidence(&disk.0[SECTOR..]), None);
        disk.put(0, PARTITIONS, 1);
        disk.partition(1, NULL, b"DH0", [30, 40]);
        assert_eq!(evidence(&disk.0), Some(Evidence::Empty));
        disk.partition(1, NULL, b"DH0", [18, 40]);
        assert_eq!(evidence(&disk.0), Some(Evidence::Listed));
        disk.0[18 * SECTOR..][..4].copy_from_slice(b"PFS\x01");
        assert_eq!(evidence(&disk.0), Some(Evidence::Volume));

        // A partition around the table is the image itself.
        let mut disk = Builder::new(20);
        disk.put(0, PARTITIONS, 6);
        disk.partition(6, NULL, b"DH0", [0, 19]);
        let table = disk.0[..SECTOR].to_vec();
        disk.0[5 * SECTOR..6 * SECTOR].copy_from_slice(&table);
        disk.0[..4].copy_from_slice(b"PFS\x01");
        assert_eq!(evidence(&disk.0), Some(Evidence::Listed));

        let mut disk = Builder::new(20);
        disk.put(0, FILE_SYSTEMS, 1);
        disk.block(1, b"FSHD", 64, NULL);
        disk.put(1, SEGMENTS, 2);
        assert_eq!(evidence(&disk.0), Some(Evidence::Empty));
        disk.block(2, b"LSEG", 5, NULL);
        assert_eq!(evidence(&disk.0), Some(Evidence::Listed));
    }

    #[test]
    fn short_data_is_no_disk() {
        let disk = Builder::new(1);
        for len in 0..256 {
            assert!(!is_rdb_image(&disk.0[..len]));
        }
        assert!(is_rdb_image(&disk.0[..256]));
        assert!(is_rdb_image(&[&[0; 15 * SECTOR][..], &disk.0].concat()));
        assert!(!is_rdb_image(&[&[0; 16 * SECTOR][..], &disk.0].concat()));
    }
}
