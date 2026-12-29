#[cfg(feature = "edit")]
pub(crate) mod edit;

use crate::compat::{FastMap, String, Vec, format};
use crate::error::{Error, Result};
use crate::format::ContainerFormat;
use crate::limits::OutputBudget;
use crate::sanitize_archive_path;
use crate::{Container, ContainerInfo, Entry, Metadata, Timestamp};

// =============================================================================
// Constants
// =============================================================================

const MIN_BOOT_SECTOR_SIZE: usize = 512;

const BOOT_SIGNATURE: [u8; 2] = [0x55, 0xAA];

const MAX_DIR_DEPTH: u32 = 16;
// Up to 255 UTF-16 units in 13-unit long-name slots.
const MAX_LFN_SLOTS: usize = 20;

/// Maximum total bytes allocated for directory reads across all recursion levels.
/// Prevents excessive memory use from deeply nested directories (16 MiB per dir * depth).
const MAX_TOTAL_DIR_BYTES: usize = 64 * 1024 * 1024; // 64 MiB

// =============================================================================
// FAT Type
// =============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FatType {
    Fat12,
    Fat16,
    Fat32,
}

impl FatType {
    const fn is_eof(self, entry: u32) -> bool {
        match self {
            Self::Fat12 => entry >= 0x0FF8,
            Self::Fat16 => entry >= 0xFFF8,
            Self::Fat32 => entry >= 0x0FFF_FFF8,
        }
    }
}

// =============================================================================
// BIOS Parameter Block
// =============================================================================

#[derive(Debug)]
struct Bpb {
    bytes_per_sector: u16,
    sectors_per_cluster: u8,
    reserved_sectors: u16,
    num_fats: u8,
    root_entry_count: u16,
    total_sectors_16: u16,
    sectors_per_fat_16: u16,
    total_sectors_32: u32,
    // FAT32 extended BPB
    sectors_per_fat_32: u32,
    root_cluster: u32,
}

impl Bpb {
    fn parse(data: &[u8]) -> Option<Self> {
        if data.len() < MIN_BOOT_SECTOR_SIZE {
            return None;
        }

        Some(Self {
            bytes_per_sector: u16::from_le_bytes([data[11], data[12]]),
            sectors_per_cluster: data[13],
            reserved_sectors: u16::from_le_bytes([data[14], data[15]]),
            num_fats: data[16],
            root_entry_count: u16::from_le_bytes([data[17], data[18]]),
            total_sectors_16: u16::from_le_bytes([data[19], data[20]]),
            sectors_per_fat_16: u16::from_le_bytes([data[22], data[23]]),
            total_sectors_32: u32::from_le_bytes([data[32], data[33], data[34], data[35]]),
            sectors_per_fat_32: u32::from_le_bytes([data[36], data[37], data[38], data[39]]),
            root_cluster: u32::from_le_bytes([data[44], data[45], data[46], data[47]]),
        })
    }

    fn total_sectors(&self) -> u32 {
        if self.total_sectors_16 != 0 {
            u32::from(self.total_sectors_16)
        } else {
            self.total_sectors_32
        }
    }

    fn sectors_per_fat(&self) -> u32 {
        if self.sectors_per_fat_16 != 0 {
            u32::from(self.sectors_per_fat_16)
        } else {
            self.sectors_per_fat_32
        }
    }
}

// =============================================================================
// Volume Geometry
// =============================================================================

#[derive(Debug)]
struct VolumeGeometry {
    fat_type: FatType,
    fat_offset: usize,
    root_dir_offset: usize,
    data_region_offset: usize,
    cluster_size: usize,
    total_data_clusters: u32,
    root_entry_count: u16,
    root_cluster: u32,
}

impl VolumeGeometry {
    fn from_bpb(bpb: &Bpb) -> Option<Self> {
        let bytes_per_sector = bpb.bytes_per_sector as usize;
        if bytes_per_sector == 0 {
            return None;
        }

        let fat_offset = (bpb.reserved_sectors as usize).checked_mul(bytes_per_sector)?;
        let fat_size = (bpb.sectors_per_fat() as usize).checked_mul(bytes_per_sector)?;
        let total_fat_size = (bpb.num_fats as usize).checked_mul(fat_size)?;
        let root_dir_offset = fat_offset.checked_add(total_fat_size)?;
        let root_dir_size = (bpb.root_entry_count as usize).checked_mul(32)?;
        // Round up to sector boundary
        let root_dir_sectors = root_dir_size
            .div_ceil(bytes_per_sector)
            .checked_mul(bytes_per_sector)?;
        let data_region_offset = root_dir_offset.checked_add(root_dir_sectors)?;
        let cluster_size = (bpb.sectors_per_cluster as usize).checked_mul(bytes_per_sector)?;

        if cluster_size == 0 {
            return None;
        }

        let total_sectors = bpb.total_sectors();
        let overhead = (bpb.reserved_sectors as usize)
            .checked_add((bpb.num_fats as usize).checked_mul(bpb.sectors_per_fat() as usize)?)?
            .checked_add(root_dir_size.div_ceil(bytes_per_sector))?;
        let data_sectors = (total_sectors as usize).checked_sub(overhead)?;
        #[allow(clippy::cast_possible_truncation)]
        let total_data_clusters = data_sectors.checked_mul(bytes_per_sector)? / cluster_size;
        let total_data_clusters = total_data_clusters as u32;

        let fat_type = if total_data_clusters < 4085 {
            FatType::Fat12
        } else if total_data_clusters < 65525 {
            FatType::Fat16
        } else {
            FatType::Fat32
        };

        Some(Self {
            fat_type,
            fat_offset,
            root_dir_offset,
            data_region_offset,
            cluster_size,
            total_data_clusters,
            root_entry_count: bpb.root_entry_count,
            root_cluster: bpb.root_cluster,
        })
    }

    fn cluster_to_offset(&self, cluster: u32) -> Option<usize> {
        self.data_region_offset.checked_add(
            (cluster as usize)
                .checked_sub(2)?
                .checked_mul(self.cluster_size)?,
        )
    }
}

// =============================================================================
// Format Detection
// =============================================================================

#[must_use]
pub fn is_fat_image(data: &[u8]) -> bool {
    is_fat_boot_sector(data)
}

pub(crate) fn is_fat_boot_sector(data: &[u8]) -> bool {
    if data.len() < MIN_BOOT_SECTOR_SIZE {
        return false;
    }

    // Check jump instruction at offset 0
    let valid_jump = (data[0] == 0xEB && data[2] == 0x90) || data[0] == 0xE9;
    if !valid_jump {
        return false;
    }

    // Check boot signature
    if data[510] != BOOT_SIGNATURE[0] || data[511] != BOOT_SIGNATURE[1] {
        return false;
    }

    // Parse and validate BPB fields
    let Some(bpb) = Bpb::parse(data) else {
        return false;
    };

    // Validate bytes per sector (must be power of 2, 512-4096)
    if !matches!(bpb.bytes_per_sector, 512 | 1024 | 2048 | 4096) {
        return false;
    }

    // Validate sectors per cluster (must be power of 2, 1-128)
    if bpb.sectors_per_cluster == 0 || !bpb.sectors_per_cluster.is_power_of_two() {
        return false;
    }

    // Validate number of FATs (must be 1 or 2)
    if bpb.num_fats == 0 || bpb.num_fats > 2 {
        return false;
    }

    // Validate reserved sectors (must be >= 1)
    if bpb.reserved_sectors == 0 {
        return false;
    }

    // Validate media descriptor
    let media = data[21];
    if media != 0xF0 && !(0xF8..=0xFF).contains(&media) {
        return false;
    }

    // Must have at least one total sectors field nonzero
    if bpb.total_sectors_16 == 0 && bpb.total_sectors_32 == 0 {
        return false;
    }

    true
}

// =============================================================================
// FAT Volume
// =============================================================================

struct FatWalk {
    entries: Vec<FatFileEntry>,
    empty_directories: Vec<String>,
    visited: FastMap<u32, ()>,
    budget: OutputBudget,
    dir_bytes_left: usize,
    skipped: usize,
}

struct FatVolume<'a> {
    data: &'a [u8],
    geometry: VolumeGeometry,
}

impl<'a> FatVolume<'a> {
    fn parse(data: &'a [u8]) -> Result<Self> {
        let bpb =
            Bpb::parse(data).ok_or_else(|| Error::invalid_format("FAT boot sector too small"))?;

        let geometry = VolumeGeometry::from_bpb(&bpb)
            .ok_or_else(|| Error::invalid_format("Invalid FAT volume geometry"))?;

        Ok(Self { data, geometry })
    }

    fn read_fat_entry(&self, cluster: u32) -> u32 {
        match self.geometry.fat_type {
            FatType::Fat12 => {
                let byte_offset = self.geometry.fat_offset + (cluster as usize * 3 / 2);
                if byte_offset + 1 >= self.data.len() {
                    return 0x0FF8; // treat as EOF
                }
                let word = u16::from_le_bytes([self.data[byte_offset], self.data[byte_offset + 1]]);
                let entry = if cluster & 1 == 0 {
                    word & 0x0FFF
                } else {
                    word >> 4
                };
                u32::from(entry)
            }
            FatType::Fat16 => {
                let byte_offset = self.geometry.fat_offset + cluster as usize * 2;
                if byte_offset + 1 >= self.data.len() {
                    return 0xFFF8;
                }
                u32::from(u16::from_le_bytes([
                    self.data[byte_offset],
                    self.data[byte_offset + 1],
                ]))
            }
            FatType::Fat32 => {
                let byte_offset = self.geometry.fat_offset + cluster as usize * 4;
                if byte_offset + 3 >= self.data.len() {
                    return 0x0FFF_FFF8;
                }
                u32::from_le_bytes([
                    self.data[byte_offset],
                    self.data[byte_offset + 1],
                    self.data[byte_offset + 2],
                    self.data[byte_offset + 3],
                ]) & 0x0FFF_FFFF
            }
        }
    }

    // Whether the chain has an end marker right after `len` bytes.
    fn chain_ends(&self, start_cluster: u32, len: usize) -> bool {
        let cluster_size = self.geometry.cluster_size;
        if len == 0 || len % cluster_size != 0 {
            return false;
        }
        let last = (0..len / cluster_size).fold(start_cluster, |n, _| self.read_fat_entry(n));
        self.geometry.fat_type.is_eof(last)
    }

    fn cluster_chain(
        &self,
        start_cluster: u32,
        max_bytes: usize,
    ) -> impl Iterator<Item = &'a [u8]> + '_ {
        let mut cluster = start_cluster;
        let mut remaining = max_bytes;
        let physical_max = self.data.len() / self.geometry.cluster_size + 1;
        let mut steps = (self.geometry.total_data_clusters as usize)
            .saturating_add(2)
            .min(physical_max);
        core::iter::from_fn(move || {
            if steps == 0 || remaining == 0 || cluster < 2 || self.geometry.fat_type.is_eof(cluster)
            {
                return None;
            }
            let offset = self.geometry.cluster_to_offset(cluster)?;
            let tail = self.data.get(offset..)?;
            let len = remaining.min(self.geometry.cluster_size).min(tail.len());
            if len == 0 {
                return None;
            }
            remaining -= len;
            steps -= 1;
            if len < self.geometry.cluster_size {
                steps = 0;
            } else {
                cluster = self.read_fat_entry(cluster);
            }
            Some(&tail[..len])
        })
    }

    fn read_cluster_chain(&self, cluster: u32, size: usize) -> Vec<u8> {
        let mut data = Vec::new();
        for part in self.cluster_chain(cluster, size) {
            data.extend_from_slice(part);
        }
        data
    }

    fn read_root_directory(&self) -> Vec<u8> {
        match self.geometry.fat_type {
            FatType::Fat12 | FatType::Fat16 => {
                let size = self.geometry.root_entry_count as usize * 32;
                let offset = self.geometry.root_dir_offset;
                let end = offset.saturating_add(size).min(self.data.len());
                if offset < self.data.len() {
                    self.data[offset..end].to_vec()
                } else {
                    Vec::new()
                }
            }
            FatType::Fat32 => {
                // Root directory is a cluster chain
                self.read_cluster_chain(self.geometry.root_cluster, 16 * 1024 * 1024)
            }
        }
    }

    fn extract_files(&self, walk: &mut FatWalk) {
        let root_data = self.read_root_directory();
        if self.geometry.fat_type == FatType::Fat32 {
            walk.visited.insert(self.geometry.root_cluster, ());
        }
        walk.dir_bytes_left = walk.dir_bytes_left.saturating_sub(root_data.len());
        self.parse_directory(&root_data, "", walk, MAX_DIR_DEPTH);
    }

    // Whether the directory holds anything, also if it is left out.
    fn parse_directory(
        &self,
        dir_data: &[u8],
        parent_path: &str,
        walk: &mut FatWalk,
        depth: u32,
    ) -> bool {
        if depth == 0 {
            return true;
        }
        let mut occupied = false;

        let mut lfn_fragments: Vec<(u8, String)> = Vec::new();
        let mut offset = 0;

        while offset + 32 <= dir_data.len() {
            let entry = &dir_data[offset..offset + 32];
            offset += 32;

            let first_byte = entry[0];

            // End of directory
            if first_byte == 0x00 {
                break;
            }

            // Deleted entry
            if first_byte == 0xE5 {
                lfn_fragments.clear();
                continue;
            }

            let attributes = entry[11];

            // LFN entry
            if attributes == 0x0F {
                // Keep one extra slot to mark an invalid run.
                if lfn_fragments.len() <= MAX_LFN_SLOTS {
                    collect_lfn_fragment(entry, &mut lfn_fragments);
                }
                continue;
            }

            // Skip volume label
            if attributes & 0x08 != 0 {
                lfn_fragments.clear();
                continue;
            }

            // Parse short name
            let short_name = parse_short_name(entry);

            // Use LFN if available, otherwise short name
            let name = if (1..=MAX_LFN_SLOTS).contains(&lfn_fragments.len()) {
                assemble_lfn(&mut lfn_fragments)
            } else {
                short_name
            };
            lfn_fragments.clear();

            // Skip . and .. entries
            if name == "." || name == ".." {
                continue;
            }
            occupied = true;

            let is_directory = attributes & 0x10 != 0;
            let first_cluster_low = u16::from_le_bytes([entry[26], entry[27]]);
            let first_cluster_high = u16::from_le_bytes([entry[20], entry[21]]);
            let first_cluster =
                (u32::from(first_cluster_high) << 16) | u32::from(first_cluster_low);
            let file_size =
                u32::from_le_bytes([entry[28], entry[29], entry[30], entry[31]]) as usize;

            // An empty file has no cluster.
            if first_cluster < 2 && (is_directory || file_size > 0) {
                continue;
            }
            if is_directory
                && (depth == 1
                    || walk.dir_bytes_left == 0
                    || walk.visited.contains_key(&first_cluster))
            {
                walk.skipped += 1;
                continue;
            }
            let path_len = parent_path.len() + usize::from(!parent_path.is_empty()) + name.len();
            let payload = if is_directory { 0 } else { file_size as u64 };
            if path_len as u64 + payload > walk.budget.remaining()
                || walk.budget.charge(path_len, "FAT").is_err()
            {
                walk.skipped += 1;
                continue;
            }
            let full_path = if parent_path.is_empty() {
                name
            } else {
                format!("{parent_path}/{name}")
            };

            if is_directory {
                walk.visited.insert(first_cluster, ());
                let mut sub_data = Vec::new();
                let mut cut = false;
                for chunk in self.cluster_chain(first_cluster, 16 * 1024 * 1024) {
                    if chunk.len() > walk.dir_bytes_left {
                        walk.skipped += 1;
                        cut = true;
                        break;
                    }
                    walk.dir_bytes_left -= chunk.len();
                    sub_data.extend_from_slice(chunk);
                }
                let occupied = self.parse_directory(&sub_data, &full_path, walk, depth - 1);
                if !occupied && !cut {
                    // Entries may follow a chain that breaks off.
                    if sub_data.chunks_exact(32).any(|entry| entry[0] == 0)
                        || self.chain_ends(first_cluster, sub_data.len())
                    {
                        walk.empty_directories.push(full_path);
                    } else {
                        walk.skipped += 1;
                    }
                }
            } else {
                let mut data = Vec::new();
                for chunk in self.cluster_chain(first_cluster, file_size) {
                    if walk.budget.charge(chunk.len(), "FAT").is_err() {
                        walk.skipped += 1;
                        data.clear();
                        break;
                    }
                    data.extend_from_slice(chunk);
                }
                if !data.is_empty() || file_size == 0 {
                    walk.entries.push(FatFileEntry {
                        path: full_path,
                        data,
                        // Last write time at 22 and date at 24, zone-less.
                        modified: Timestamp::from_dos(
                            u16::from_le_bytes([entry[24], entry[25]]),
                            u16::from_le_bytes([entry[22], entry[23]]),
                        ),
                        created: creation_time(entry),
                        attributes,
                    });
                }
            }
        }
        occupied
    }
}

// =============================================================================
// Directory Entry Parsing
// =============================================================================

struct FatFileEntry {
    path: String,
    data: Vec<u8>,
    modified: Option<Timestamp>,
    created: Option<Timestamp>,
    attributes: u8,
}

// Creation time at 14 and date at 16, zero before MS-DOS 7. Byte 13 adds 0 to
// 199 units of 10 ms to the two-second resolution of the time.
fn creation_time(entry: &[u8]) -> Option<Timestamp> {
    let time = u16::from_le_bytes([entry[14], entry[15]]);
    let mut created = Timestamp::from_dos(u16::from_le_bytes([entry[16], entry[17]]), time)?;
    // `from_dos` clamps the two-second fields 30 and 31 to 59 seconds.
    if (100..200).contains(&entry[13]) && time & 0x1F < 30 {
        created.seconds += 1;
    }
    Some(created)
}

fn parse_short_name(entry: &[u8]) -> String {
    let name_part = &entry[0..8];
    let ext_part = &entry[8..11];

    // Handle 0x05 → 0xE5 substitution for Kanji
    let mut name_bytes = [0u8; 8];
    name_bytes.copy_from_slice(name_part);
    if name_bytes[0] == 0x05 {
        name_bytes[0] = 0xE5;
    }

    // Trim trailing spaces
    let name_raw = String::from_utf8_lossy(&name_bytes);
    let name_trimmed = name_raw.trim_end();

    let ext_raw = String::from_utf8_lossy(ext_part);
    let ext_trimmed = ext_raw.trim_end();

    // Apply NT case bits for short names.
    // If NT case bit is set, the component is definitively lowercase.
    // Otherwise, DOS names are uppercase — we still present them as lowercase
    // for consistency, since mixed case is only possible via LFN.
    let name = name_trimmed.to_lowercase();
    let ext = ext_trimmed.to_lowercase();

    if ext.is_empty() {
        name
    } else {
        format!("{name}.{ext}")
    }
}

fn collect_lfn_fragment(entry: &[u8], fragments: &mut Vec<(u8, String)>) {
    let seq = entry[0];
    let order = seq & 0x3F;

    let mut chars = Vec::with_capacity(13);

    // Characters 1-5 (offsets 1-10, UCS-2 LE)
    for i in 0..5 {
        let off = 1 + i * 2;
        let ch = u16::from_le_bytes([entry[off], entry[off + 1]]);
        if ch == 0x0000 || ch == 0xFFFF {
            break;
        }
        chars.push(ch);
    }

    // Characters 6-11 (offsets 14-25)
    for i in 0..6 {
        let off = 14 + i * 2;
        let ch = u16::from_le_bytes([entry[off], entry[off + 1]]);
        if ch == 0x0000 || ch == 0xFFFF {
            break;
        }
        chars.push(ch);
    }

    // Characters 12-13 (offsets 28-31)
    for i in 0..2 {
        let off = 28 + i * 2;
        let ch = u16::from_le_bytes([entry[off], entry[off + 1]]);
        if ch == 0x0000 || ch == 0xFFFF {
            break;
        }
        chars.push(ch);
    }

    let fragment = String::from_utf16_lossy(&chars);
    fragments.push((order, fragment));
}

fn assemble_lfn(fragments: &mut [(u8, String)]) -> String {
    fragments.sort_by_key(|(order, _)| *order);
    fragments.iter().map(|(_, s)| s.as_str()).collect()
}

// =============================================================================
// Container
// =============================================================================

pub struct FatContainer {
    prefix: String,
    entries: Vec<FatFileEntry>,
    name_index: crate::formats::PathIndex,
    empty_directories: Vec<String>,
    skipped: usize,
}

impl FatContainer {
    pub fn from_bytes(data: &[u8], prefix: String, depth: u32) -> Result<Self> {
        if depth == 0 {
            return Err(Error::MaxDepthExceeded);
        }

        let mut walk = FatWalk {
            entries: Vec::new(),
            empty_directories: Vec::new(),
            visited: FastMap::new(),
            budget: OutputBudget::for_input(data.len(), 2),
            dir_bytes_left: MAX_TOTAL_DIR_BYTES,
            skipped: 0,
        };

        let volume =
            FatVolume::parse(data).map_err(|_| Error::invalid_format("No FAT filesystem found"))?;
        volume.extract_files(&mut walk);
        let mut all_entries = walk.entries;

        // Sort for consistent ordering
        all_entries.sort_by(|a, b| a.path.cmp(&b.path));

        let empty_directories = crate::formats::empty_directories(
            &walk.empty_directories,
            all_entries.iter().map(|e| e.path.as_str()),
        );

        // Build case-insensitive lookup (with full prefix paths)
        let name_index =
            crate::formats::PathIndex::new(all_entries.iter().map(|e| e.path.as_str()));

        Ok(Self {
            prefix,
            entries: all_entries,
            name_index,
            empty_directories,
            skipped: walk.skipped,
        })
    }
}

impl Container for FatContainer {
    fn prefix(&self) -> &str {
        &self.prefix
    }

    fn visit(&self, visitor: &mut dyn FnMut(&Entry<'_>) -> Result<bool>) -> Result<()> {
        for entry in &self.entries {
            let path = format!("{}/{}", self.prefix, sanitize_archive_path(&entry.path));
            let metadata = Metadata::new()
                .with_modified(entry.modified)
                .with_created(entry.created)
                .with_dos_word(Some(u32::from(entry.attributes)));
            let e = Entry::new(&path, &self.prefix, &entry.data).with_metadata(&metadata);

            if !visitor(&e)? {
                break;
            }
        }
        Ok(())
    }

    fn empty_directories(&self) -> &[String] {
        &self.empty_directories
    }

    fn skipped_entries(&self) -> Option<String> {
        (self.skipped > 0).then(|| {
            format!(
                "FAT: {} repeated directories or entries beyond traversal limits omitted",
                self.skipped
            )
        })
    }

    fn info(&self) -> ContainerInfo {
        ContainerInfo {
            path: self.prefix.clone(),
            format: ContainerFormat::Fat,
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

    fn create_fat12_boot_sector() -> Vec<u8> {
        let mut data = vec![0u8; 512];
        // Jump instruction
        data[0] = 0xEB;
        data[1] = 0x3C;
        data[2] = 0x90;
        // OEM name
        data[3..11].copy_from_slice(b"MSDOS5.0");
        // Bytes per sector: 512
        data[11..13].copy_from_slice(&512u16.to_le_bytes());
        // Sectors per cluster: 1
        data[13] = 1;
        // Reserved sectors: 1
        data[14..16].copy_from_slice(&1u16.to_le_bytes());
        // Number of FATs: 2
        data[16] = 2;
        // Root entry count: 112 (standard for 360K floppy)
        data[17..19].copy_from_slice(&112u16.to_le_bytes());
        // Total sectors 16-bit: 720 (360K floppy)
        data[19..21].copy_from_slice(&720u16.to_le_bytes());
        // Media descriptor: 0xFD (360K floppy)
        data[21] = 0xFD;
        // Sectors per FAT: 2
        data[22..24].copy_from_slice(&2u16.to_le_bytes());
        // Boot signature
        data[510] = 0x55;
        data[511] = 0xAA;
        data
    }

    fn create_fat12_image(files: &[(&str, &[u8])]) -> Vec<u8> {
        // Layout for a tiny FAT12 image:
        // Sector 0: Boot sector
        // Sector 1-2: FAT1 (2 sectors)
        // Sector 3-4: FAT2 (2 sectors)
        // Sector 5-11: Root directory (7 sectors = 112 entries)
        // Sector 12+: Data region (cluster 2 starts here)
        let bytes_per_sector: usize = 512;
        let sectors_per_fat: usize = 2;
        let root_entry_count: usize = 112;
        let root_dir_sectors = (root_entry_count * 32).div_ceil(bytes_per_sector);
        let data_start_sector = 1 + 2 * sectors_per_fat + root_dir_sectors;

        // Calculate total size needed
        let mut data_sectors_needed = 0;
        for &(_, content) in files {
            let clusters = content.len().div_ceil(bytes_per_sector);
            data_sectors_needed += clusters.max(1);
        }
        let total_sectors = data_start_sector + data_sectors_needed + 2; // +2 for padding

        let mut image = vec![0u8; total_sectors * bytes_per_sector];

        // Write boot sector
        image[0] = 0xEB;
        image[1] = 0x3C;
        image[2] = 0x90;
        image[3..11].copy_from_slice(b"MSDOS5.0");
        image[11..13].copy_from_slice(&(bytes_per_sector as u16).to_le_bytes());
        image[13] = 1; // sectors per cluster
        image[14..16].copy_from_slice(&1u16.to_le_bytes()); // reserved sectors
        image[16] = 2; // num FATs
        image[17..19].copy_from_slice(&(root_entry_count as u16).to_le_bytes());
        image[19..21].copy_from_slice(&(total_sectors as u16).to_le_bytes());
        image[21] = 0xF0; // media descriptor
        image[22..24].copy_from_slice(&(sectors_per_fat as u16).to_le_bytes());
        image[510] = 0x55;
        image[511] = 0xAA;

        // Initialize FAT (first two entries are reserved)
        let fat1_offset = bytes_per_sector; // sector 1
        // FAT12: first 3 bytes are media descriptor + 0xFF 0xFF
        image[fat1_offset] = 0xF0;
        image[fat1_offset + 1] = 0xFF;
        image[fat1_offset + 2] = 0xFF;

        // Write files
        let root_dir_offset = bytes_per_sector * (1 + 2 * sectors_per_fat);
        let mut next_cluster: u16 = 2;
        let mut dir_entry_offset = root_dir_offset;

        for &(name, content) in files {
            // Parse name into 8.3 format
            let (base, ext) = if let Some(dot_pos) = name.rfind('.') {
                (&name[..dot_pos], &name[dot_pos + 1..])
            } else {
                (name, "")
            };

            let mut short_name = [0x20u8; 11]; // space-padded
            for (i, c) in base.to_uppercase().bytes().enumerate().take(8) {
                short_name[i] = c;
            }
            for (i, c) in ext.to_uppercase().bytes().enumerate().take(3) {
                short_name[8 + i] = c;
            }

            // Write directory entry
            image[dir_entry_offset..dir_entry_offset + 11].copy_from_slice(&short_name);
            image[dir_entry_offset + 11] = 0x20; // archive attribute
            image[dir_entry_offset + 26..dir_entry_offset + 28]
                .copy_from_slice(&next_cluster.to_le_bytes());
            image[dir_entry_offset + 28..dir_entry_offset + 32]
                .copy_from_slice(&(content.len() as u32).to_le_bytes());
            dir_entry_offset += 32;

            // Write file data
            let clusters_needed = content.len().div_ceil(bytes_per_sector);
            let clusters_needed = clusters_needed.max(1);
            let data_offset = data_start_sector * bytes_per_sector
                + (next_cluster as usize - 2) * bytes_per_sector;
            let copy_len = content.len().min(image.len() - data_offset);
            image[data_offset..data_offset + copy_len].copy_from_slice(&content[..copy_len]);

            // Write FAT chain
            for c in 0..clusters_needed {
                let cluster = next_cluster + c as u16;
                let is_last = c == clusters_needed - 1;
                let value: u16 = if is_last {
                    0x0FFF // EOF for FAT12
                } else {
                    cluster + 1
                };
                write_fat12_entry(&mut image, fat1_offset, cluster, value);
            }

            next_cluster += clusters_needed as u16;
        }

        // Copy FAT1 to FAT2
        let fat2_offset = fat1_offset + sectors_per_fat * bytes_per_sector;
        let fat_size = sectors_per_fat * bytes_per_sector;
        let fat1_data: Vec<u8> = image[fat1_offset..fat1_offset + fat_size].to_vec();
        image[fat2_offset..fat2_offset + fat_size].copy_from_slice(&fat1_data);

        image
    }

    #[test]
    fn file_aliases_share_one_output_budget() {
        let mut image = create_fat12_image(&[("one", b"hello"), ("two", b"other"), ("end", b"!")]);
        let root = 5 * 512;
        image.copy_within(root + 26..root + 28, root + 32 + 26);
        let mut budget = OutputBudget::for_input(image.len(), 2);
        budget
            .charge(budget.remaining() as usize - 12, "test")
            .unwrap();
        let mut walk = FatWalk {
            entries: Vec::new(),
            empty_directories: Vec::new(),
            visited: FastMap::new(),
            budget,
            dir_bytes_left: MAX_TOTAL_DIR_BYTES,
            skipped: 0,
        };
        FatVolume::parse(&image).unwrap().extract_files(&mut walk);
        assert_eq!(walk.entries.len(), 2);
        assert_eq!(walk.entries[0].data, b"hello");
        assert_eq!(walk.entries[1].data, b"!");
        assert_eq!(walk.skipped, 1);
    }

    #[test]
    fn aliased_directories_are_read_once_and_reported() {
        let mut image = create_fat12_image(&[("dir", &[0; 512]), ("alias", b"x"), ("keep", b"k")]);
        let root = 5 * 512;
        image[root + 11] = 0x10;
        image[root + 32 + 11] = 0x10;
        image.copy_within(root + 26..root + 28, root + 32 + 26);
        image.copy_within(root + 64..root + 96, 12 * 512);
        let disk = FatContainer::from_bytes(&image, "disk".into(), 8).unwrap();
        assert_eq!(disk.get_file("dir/keep"), Some(&b"k"[..]));
        assert_eq!(disk.get_file("keep"), Some(&b"k"[..]));
        assert!(disk.get_file("alias/keep").is_none());
        assert!(disk.skipped_entries().is_some());
    }

    #[test]
    fn a_broken_chain_does_not_make_a_folder_empty() {
        // The only cluster of `dir` holds deleted entries.
        let mut image = create_fat12_image(&[("dir", &[0xe5; 512])]);
        let root = 5 * 512;
        image[root + 11] = 0x10;
        let cluster = u16::from_le_bytes([image[root + 26], image[root + 27]]);
        let listed = |image: &[u8]| {
            let disk = FatContainer::from_bytes(image, "disk".into(), 8).unwrap();
            let folders = disk.empty_directories().len();
            assert_eq!(disk.skipped_entries().is_some(), folders == 0);
            folders
        };
        assert_eq!(listed(&image), 1);
        for next in [0, 1, 0xff7, 0xff0] {
            let mut broken = image.clone();
            write_fat12_entry(&mut broken, 512, cluster, next);
            assert_eq!(listed(&broken), 0, "{next:#x}");
            // An end marker comes first.
            broken[12 * 512..][32..64].fill(0);
            assert_eq!(listed(&broken), 1);
        }
        // It lies outside the volume.
        image[root + 27] = 0x0f;
        assert_eq!(listed(&image), 0);
    }

    #[test]
    fn overlong_lfn_run_uses_the_short_name() {
        let mut image = create_fat12_image(&[("safe.txt", b"ok")]);
        let root = 5 * 512;
        let slots = MAX_LFN_SLOTS + 1;
        image.copy_within(root..root + 32, root + 32 * slots);
        for slot in image[root..root + 32 * slots].chunks_exact_mut(32) {
            slot.fill(0);
            slot[0] = 1;
            slot[1] = b'x';
            slot[11] = 0x0F;
        }
        let disk = FatContainer::from_bytes(&image, "disk".into(), 8).unwrap();
        assert_eq!(disk.entries.len(), 1);
        assert_eq!(disk.entries[0].path, "safe.txt");
    }

    fn write_fat12_entry(image: &mut [u8], fat_offset: usize, cluster: u16, value: u16) {
        let byte_offset = fat_offset + (cluster as usize * 3 / 2);
        if cluster & 1 == 0 {
            image[byte_offset] = (value & 0xFF) as u8;
            image[byte_offset + 1] = (image[byte_offset + 1] & 0xF0) | ((value >> 8) & 0x0F) as u8;
        } else {
            image[byte_offset] = (image[byte_offset] & 0x0F) | ((value << 4) & 0xF0) as u8;
            image[byte_offset + 1] = ((value >> 4) & 0xFF) as u8;
        }
    }

    #[test]
    fn test_is_fat_boot_sector_valid() {
        let data = create_fat12_boot_sector();
        assert!(is_fat_boot_sector(&data));
    }

    #[test]
    fn test_is_fat_boot_sector_invalid() {
        // Too small
        assert!(!is_fat_boot_sector(&[0u8; 100]));
        // No jump instruction
        let mut data = create_fat12_boot_sector();
        data[0] = 0x00;
        assert!(!is_fat_boot_sector(&data));
        // No boot signature
        let mut data = create_fat12_boot_sector();
        data[510] = 0x00;
        assert!(!is_fat_boot_sector(&data));
        // Invalid bytes per sector
        let mut data = create_fat12_boot_sector();
        data[11..13].copy_from_slice(&100u16.to_le_bytes());
        assert!(!is_fat_boot_sector(&data));
    }

    #[test]
    fn test_is_fat_image_not_fat() {
        assert!(!is_fat_image(b""));
        assert!(!is_fat_image(b"PK\x03\x04"));
        assert!(!is_fat_image(&[0u8; 1024]));
    }

    #[test]
    fn test_fat_type_determination() {
        // FAT12: < 4085 clusters
        let image = create_fat12_image(&[]);
        let volume = FatVolume::parse(&image).unwrap();
        assert_eq!(volume.geometry.fat_type, FatType::Fat12);
    }

    #[test]
    fn test_parse_short_name_basic() {
        let mut entry = [0x20u8; 32];
        entry[0..8].copy_from_slice(b"HELLO   ");
        entry[8..11].copy_from_slice(b"TXT");
        assert_eq!(parse_short_name(&entry), "hello.txt");
    }

    #[test]
    fn test_parse_short_name_no_extension() {
        let mut entry = [0x20u8; 32];
        entry[0..8].copy_from_slice(b"README  ");
        entry[8..11].copy_from_slice(b"   ");
        assert_eq!(parse_short_name(&entry), "readme");
    }

    #[test]
    fn test_parse_short_name_0x05_substitution() {
        let mut entry = [0x20u8; 32];
        entry[0] = 0x05;
        entry[1..8].copy_from_slice(b"EST    ");
        entry[8..11].copy_from_slice(b"   ");
        let name = parse_short_name(&entry);
        // 0xE5 is a valid byte — exact rendering depends on encoding
        assert!(name.starts_with('\u{00E5}') || name.contains('\u{FFFD}'));
    }

    #[test]
    fn test_lfn_assembly() {
        let mut fragments = vec![(2, "orld.txt".to_string()), (1, "Hello W".to_string())];
        let result = assemble_lfn(&mut fragments);
        assert_eq!(result, "Hello World.txt");
    }

    #[test]
    fn test_fat12_entry_reading() {
        let image = create_fat12_image(&[("test.txt", b"Hello, FAT12!")]);
        let volume = FatVolume::parse(&image).unwrap();

        // Cluster 2 should contain data (first file)
        let entry = volume.read_fat_entry(2);
        // Should be EOF (0xFFF for FAT12) since file fits in one cluster
        assert!(FatType::Fat12.is_eof(entry), "Expected EOF, got {entry:#x}");
    }

    #[test]
    fn test_fat_container_from_image() {
        let image =
            create_fat12_image(&[("hello.txt", b"Hello, World!"), ("readme.md", b"# README")]);

        let container = FatContainer::from_bytes(&image, "test.img".to_string(), 32).unwrap();
        assert_eq!(container.entries.len(), 2);

        // Verify file contents via get_file (case-insensitive)
        assert_eq!(
            container.get_file("hello.txt"),
            Some(b"Hello, World!".as_slice())
        );
        assert_eq!(
            container.get_file("HELLO.TXT"),
            Some(b"Hello, World!".as_slice())
        );
        assert_eq!(
            container.get_file("readme.md"),
            Some(b"# README".as_slice())
        );
    }

    #[test]
    fn test_fat_container_visit() {
        let image = create_fat12_image(&[("file.dat", b"data")]);

        let container = FatContainer::from_bytes(&image, "disk.img".to_string(), 32).unwrap();

        let mut visited = Vec::new();
        container
            .visit(&mut |entry| {
                visited.push(entry.path.to_string());
                Ok(true)
            })
            .unwrap();

        assert_eq!(visited.len(), 1);
        assert!(visited[0].contains("file.dat"));
    }

    #[test]
    fn empty_files_and_creation_times_are_listed() {
        let mut image = create_fat12_image(&[("empty.txt", b""), ("full.txt", b"x")]);
        // DOS writes cluster zero for an empty file.
        let root = 512 * 5;
        image[root + 26..root + 28].fill(0);
        // 1996-07-04 12:30:42.
        let date = (16u16 << 9) | (7 << 5) | 4;
        let time = (12u16 << 11) | (30 << 5) | 21;
        image[root + 14..root + 16].copy_from_slice(&time.to_le_bytes());
        image[root + 16..root + 18].copy_from_slice(&date.to_le_bytes());

        let container = FatContainer::from_bytes(&image, "d".to_string(), 32).unwrap();
        let mut seen = Vec::new();
        container
            .visit(&mut |e| {
                let created = e.metadata.and_then(|m| m.created);
                seen.push((e.path.to_string(), e.data.len(), created));
                Ok(true)
            })
            .unwrap();
        assert_eq!(
            seen,
            [
                (
                    "d/empty.txt".to_string(),
                    0,
                    Timestamp::from_dos(date, time)
                ),
                ("d/full.txt".to_string(), 1, None),
            ]
        );
    }

    #[test]
    fn creation_times_count_the_odd_second() {
        let created = |date: u16, time: u16, centiseconds: u8| {
            let mut image = create_fat12_image(&[("a.txt", b"x")]);
            let root = 512 * 5;
            image[root + 13] = centiseconds;
            image[root + 14..root + 16].copy_from_slice(&time.to_le_bytes());
            image[root + 16..root + 18].copy_from_slice(&date.to_le_bytes());
            let container = FatContainer::from_bytes(&image, "d".to_string(), 32).unwrap();
            container.entries[0].created
        };
        let date = 0x5021;
        let midnight = 1_577_836_800;
        for (time, centiseconds, seconds) in [
            (0, 0, 0),
            (0, 99, 0),
            (0, 100, 1),
            (0, 199, 1),
            (0, 200, 0),
            (0, 255, 0),
            (29, 99, 58),
            (29, 100, 59),
            (30, 100, 59),
            (31, 199, 59),
        ] {
            assert_eq!(
                created(date, time, centiseconds),
                Some(Timestamp::local(midnight + seconds)),
                "{time} {centiseconds}"
            );
        }
        assert_eq!(created(0, 0, 100), None);
    }

    #[test]
    fn test_fat_container_visit_early_stop() {
        let image = create_fat12_image(&[("a.txt", b"aaa"), ("b.txt", b"bbb")]);

        let container = FatContainer::from_bytes(&image, "test.img".to_string(), 32).unwrap();

        let mut count = 0;
        container
            .visit(&mut |_| {
                count += 1;
                Ok(false) // Stop after first
            })
            .unwrap();

        assert_eq!(count, 1);
    }

    #[test]
    fn test_fat_container_info() {
        let image = create_fat12_image(&[("test.txt", b"data")]);
        let container = FatContainer::from_bytes(&image, "test.img".to_string(), 32).unwrap();
        let info = container.info();
        assert_eq!(info.format, ContainerFormat::Fat);
        assert_eq!(info.entry_count, Some(1));
    }

    #[test]
    fn test_fat_container_depth_exceeded() {
        let image = create_fat12_image(&[]);
        let result = FatContainer::from_bytes(&image, "test.img".to_string(), 0);
        assert!(result.is_err());
    }
}
