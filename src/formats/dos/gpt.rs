#[cfg(test)]
use crate::compat::vec;
use crate::compat::{String, Vec, format};
use crate::error::{Error, Result};
use crate::format::ContainerFormat;
use crate::{Container, ContainerInfo, Entry};

const BOOT_SIGNATURE: [u8; 2] = [0x55, 0xAA];

const GPT_PROTECTIVE_TYPE: u8 = 0xEE;

const EFI_PART_MAGIC: &[u8; 8] = b"EFI PART";

const EMPTY_GUID: [u8; 16] = [0u8; 16];

#[must_use]
pub fn is_gpt_image(data: &[u8]) -> bool {
    if data.len() < 512 + 92 {
        return false;
    }

    // Check protective MBR signature
    if data[510] != BOOT_SIGNATURE[0] || data[511] != BOOT_SIGNATURE[1] {
        return false;
    }

    // Check for GPT protective partition type in MBR
    let mut has_protective = false;
    for i in 0..4 {
        let offset = 446 + i * 16;
        if data[offset + 4] == GPT_PROTECTIVE_TYPE {
            has_protective = true;
            break;
        }
    }
    if !has_protective {
        return false;
    }

    // Check "EFI PART" magic at LBA 1 (offset 512), then require at least
    // one usable partition so detection matches open-time validation.
    data[512..520] == *EFI_PART_MAGIC
        && parse_gpt_partitions(data).is_ok_and(|parts| !parts.is_empty())
}

struct GptPartition {
    index: usize,
    offset: usize,
    length: usize,
}

fn parse_gpt_partitions(data: &[u8]) -> Result<Vec<GptPartition>> {
    let mut partitions = Vec::new();

    if data.len() < 512 + 92 {
        return Err(Error::invalid_format("GPT header too small"));
    }

    // GPT header is at LBA 1 (offset 512)
    let hdr = &data[512..];

    // Partition entry start LBA (offset 72 in GPT header, 8 bytes LE)
    let partition_entry_lba = u64::from_le_bytes([
        hdr[72], hdr[73], hdr[74], hdr[75], hdr[76], hdr[77], hdr[78], hdr[79],
    ]);

    // Number of partition entries (offset 80, 4 bytes LE)
    let num_entries = u32::from_le_bytes([hdr[80], hdr[81], hdr[82], hdr[83]]);

    // Size of each partition entry (offset 84, 4 bytes LE)
    let entry_size = u32::from_le_bytes([hdr[84], hdr[85], hdr[86], hdr[87]]) as usize;

    if entry_size < 128 {
        return Err(Error::invalid_format("GPT partition entry size too small"));
    }

    let entries_offset = usize::try_from(partition_entry_lba)
        .ok()
        .and_then(|lba| lba.checked_mul(512))
        .ok_or_else(|| Error::invalid_format("GPT: partition entry LBA overflow"))?;

    // Cap at 128 entries to avoid absurd allocations from corrupt images
    let num_entries = num_entries.min(128) as usize;

    for i in 0..num_entries {
        let Some(entry) = i
            .checked_mul(entry_size)
            .and_then(|at| entries_offset.checked_add(at))
            .and_then(|at| data.get(at..at.checked_add(128)?))
        else {
            break;
        };

        // Partition type GUID (bytes 0-15)
        let type_guid = &entry[0..16];
        if type_guid == EMPTY_GUID {
            continue; // Empty/unused partition entry
        }

        // Starting LBA (bytes 32-39, 8 bytes LE)
        let start_lba = u64::from_le_bytes([
            entry[32], entry[33], entry[34], entry[35], entry[36], entry[37], entry[38], entry[39],
        ]);

        // Ending LBA (bytes 40-47, 8 bytes LE) — inclusive
        let end_lba = u64::from_le_bytes([
            entry[40], entry[41], entry[42], entry[43], entry[44], entry[45], entry[46], entry[47],
        ]);

        if start_lba == 0 || end_lba < start_lba {
            continue;
        }

        let bytes = |sectors: u64| usize::try_from(sectors).ok()?.checked_mul(512);
        let Some(offset) = bytes(start_lba) else {
            continue;
        };
        let Some(length) = (end_lba - start_lba).checked_add(1).and_then(bytes) else {
            continue;
        };
        let actual_end = offset.saturating_add(length).min(data.len());

        if offset < data.len() && actual_end > offset {
            partitions.push(GptPartition {
                index: i,
                offset,
                length: actual_end - offset,
            });
        }
    }

    Ok(partitions)
}

pub struct GptContainer {
    prefix: String,
    partitions: Vec<(String, Vec<u8>)>,
    skipped: usize,
}

impl GptContainer {
    pub fn from_bytes(
        data: &[u8],
        prefix: String,
        depth: u32,
        numeric_identifiers: bool,
    ) -> Result<Self> {
        if depth == 0 {
            return Err(Error::MaxDepthExceeded);
        }

        let parts = parse_gpt_partitions(data)?;
        if parts.is_empty() {
            return Err(Error::invalid_format("No valid GPT partitions found"));
        }

        let mut ranges = Vec::<core::ops::Range<usize>>::new();
        let mut partitions = Vec::new();
        let mut skipped = 0;
        let mut budget = crate::limits::OutputBudget::for_input(data.len(), 1);
        for p in parts {
            let range = p.offset..p.offset + p.length;
            if ranges
                .iter()
                .any(|old| old.start < range.end && range.start < old.end)
                || budget.charge(p.length, "GPT").is_err()
            {
                skipped += 1;
                continue;
            }
            let part_data = &data[range.clone()];
            ranges.push(range);
            let name = partition_name(p.index, part_data, numeric_identifiers);
            partitions.push((name, part_data.to_vec()));
        }
        Ok(Self {
            prefix,
            partitions,
            skipped,
        })
    }
}

fn partition_name(index: usize, data: &[u8], numeric: bool) -> String {
    if !numeric {
        if let Some(label) = super::partition_label(data) {
            return crate::sanitize_path_component(&label);
        }
    }
    format!("p{index}.img")
}

impl Container for GptContainer {
    fn prefix(&self) -> &str {
        &self.prefix
    }

    fn visit(&self, visitor: &mut dyn FnMut(&Entry<'_>) -> Result<bool>) -> Result<()> {
        for (name, data) in &self.partitions {
            let path = format!("{}/{name}", self.prefix);
            let e = Entry::new(&path, &self.prefix, data);
            if !visitor(&e)? {
                break;
            }
        }
        Ok(())
    }

    fn skipped_entries(&self) -> Option<String> {
        (self.skipped > 0).then(|| {
            format!(
                "GPT: {} overlapping or over-budget partition(s) omitted",
                self.skipped
            )
        })
    }

    fn info(&self) -> ContainerInfo {
        ContainerInfo {
            path: self.prefix.clone(),
            format: ContainerFormat::Gpt,
            entry_count: Some(self.partitions.len()),
        }
    }

    fn get_file(&self, path: &str) -> Option<&[u8]> {
        let lower = path.to_lowercase();
        self.partitions
            .iter()
            .find(|(name, _)| name.to_lowercase() == lower)
            .map(|(_, data)| data.as_slice())
    }
}

// =============================================================================
// Tests
// =============================================================================

#[cfg(feature = "edit")]
pub(crate) fn editor(
    bytes: &[u8],
    budget: &mut crate::edit::budget::Budget,
) -> Result<crate::edit::fixed::FixedEditor> {
    use crate::formats::common::crc32::crc32;
    let invalid = || Error::invalid_format("invalid or inconsistent GPT metadata");
    let u32at = |slice: &[u8], at: usize| u32::from_le_bytes(slice[at..at + 4].try_into().unwrap());
    let u64at = |slice: &[u8], at: usize| u64::from_le_bytes(slice[at..at + 8].try_into().unwrap());
    if bytes.len() % 512 != 0
        || bytes.len() < 4 * 512
        || bytes[446..510]
            .chunks_exact(16)
            .filter(|e| e[4] != 0)
            .count()
            != 1
    {
        return Err(invalid());
    }
    let sectors = bytes.len() / 512;
    let mut table = None;
    for (lba, other) in [(1, sectors - 1), (sectors - 1, 1)] {
        let h = &bytes[lba * 512..][..512];
        if &h[..8] != b"EFI PART"
            || u32at(h, 8) != 0x10000
            || u32at(h, 12) != 92
            || u64at(h, 24) != lba as u64
            || u64at(h, 32) != other as u64
        {
            return Err(invalid());
        }
        let mut header: [u8; 92] = h[..92].try_into().unwrap();
        header[16..20].fill(0);
        if crc32(&header) != u32at(h, 16) {
            return Err(invalid());
        }
        let first = u64at(h, 40);
        let last = u64at(h, 48);
        let table_lba = u64at(h, 72);
        let count = u32at(h, 80) as usize;
        let size = u32at(h, 84) as usize;
        if count == 0
            || count > 128
            || size != 128
            || first > last
            || last >= sectors as u64 - 1
            || table_lba >= sectors as u64
        {
            return Err(invalid());
        }
        let end = table_lba + (count * size).div_ceil(512) as u64;
        if (lba == 1 && (table_lba < 2 || end > first))
            || (lba != 1 && (table_lba <= last || end > lba as u64))
        {
            return Err(invalid());
        }
        let offset = table_lba as usize * 512;
        let entries = bytes
            .get(offset..offset + count * size)
            .ok_or_else(invalid)?;
        if crc32(entries) != u32at(h, 88) {
            return Err(invalid());
        }
        if lba == 1 {
            table = Some((entries, first, last));
        } else if table != Some((entries, first, last)) || h[56..72] != bytes[568..584] {
            return Err(invalid());
        }
    }
    let (entries, first, last) = table.ok_or_else(invalid)?;
    let mut parts = Vec::new();
    for (i, e) in entries.chunks_exact(128).enumerate() {
        if e[..16] == EMPTY_GUID {
            continue;
        }
        let start = u64at(e, 32);
        let end = u64at(e, 40);
        if start < first || end > last || start > end {
            return Err(invalid());
        }
        if u64at(e, 48) & (1 << 60) != 0 {
            return Err(Error::unsupported("read-only GPT partition"));
        }
        parts.push((start as usize * 512, (end as usize + 1) * 512, i));
    }
    parts.sort_unstable();
    let mut editor = crate::edit::fixed::FixedEditor::new(0);
    for (start, end, i) in parts {
        editor.push(format!("p{i}.img"), start..end, budget)?;
    }
    Ok(editor)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn create_gpt_image(partition_data: &[u8]) -> Vec<u8> {
        // Layout:
        // LBA 0: Protective MBR (512 bytes)
        // LBA 1: GPT Header (512 bytes)
        // LBA 2: Partition entries (512 bytes, fits 4 entries at 128 bytes each)
        // LBA 3+: Partition data
        let partition_start_lba: u64 = 3;
        let partition_sectors = partition_data.len().div_ceil(512);
        let total_size = (partition_start_lba as usize + partition_sectors + 1) * 512;
        let mut image = vec![0u8; total_size];

        // Protective MBR
        image[510] = 0x55;
        image[511] = 0xAA;
        // Partition entry 0: type 0xEE (GPT protective)
        image[446 + 4] = GPT_PROTECTIVE_TYPE;
        image[446 + 8..446 + 12].copy_from_slice(&1u32.to_le_bytes()); // LBA start
        let total_sectors_u32 = (total_size / 512 - 1) as u32;
        image[446 + 12..446 + 16].copy_from_slice(&total_sectors_u32.to_le_bytes());

        // GPT Header at LBA 1
        let hdr_offset = 512;
        image[hdr_offset..hdr_offset + 8].copy_from_slice(EFI_PART_MAGIC);
        // Revision 1.0
        image[hdr_offset + 8..hdr_offset + 12].copy_from_slice(&0x0001_0000u32.to_le_bytes());
        // Header size: 92
        image[hdr_offset + 12..hdr_offset + 16].copy_from_slice(&92u32.to_le_bytes());
        // My LBA: 1
        image[hdr_offset + 24..hdr_offset + 32].copy_from_slice(&1u64.to_le_bytes());
        // Partition entry start LBA: 2
        image[hdr_offset + 72..hdr_offset + 80].copy_from_slice(&2u64.to_le_bytes());
        // Number of partition entries: 1
        image[hdr_offset + 80..hdr_offset + 84].copy_from_slice(&1u32.to_le_bytes());
        // Size of each partition entry: 128
        image[hdr_offset + 84..hdr_offset + 88].copy_from_slice(&128u32.to_le_bytes());

        // Partition entry at LBA 2
        let entry_offset = 2 * 512;
        // Type GUID: Microsoft Basic Data (mixed-endian on-disk representation)
        let basic_data_guid: [u8; 16] = [
            0xA2, 0xA0, 0xD0, 0xEB, 0xE5, 0xB9, 0x33, 0x44, 0x87, 0xC0, 0x68, 0xB6, 0xB7, 0x26,
            0x99, 0xC7,
        ];
        image[entry_offset..entry_offset + 16].copy_from_slice(&basic_data_guid);
        // Unique partition GUID (arbitrary non-zero)
        image[entry_offset + 16] = 0x01;
        // Starting LBA
        image[entry_offset + 32..entry_offset + 40]
            .copy_from_slice(&partition_start_lba.to_le_bytes());
        // Ending LBA (inclusive)
        let end_lba = partition_start_lba + partition_sectors as u64 - 1;
        image[entry_offset + 40..entry_offset + 48].copy_from_slice(&end_lba.to_le_bytes());

        // Write partition data
        let data_offset = partition_start_lba as usize * 512;
        let copy_len = partition_data.len().min(image.len() - data_offset);
        image[data_offset..data_offset + copy_len].copy_from_slice(&partition_data[..copy_len]);

        image
    }

    #[test]
    fn partition_spanning_every_lba_is_skipped() {
        let mut image = create_gpt_image(&[0x55; 1024]);
        let entry_offset = 2 * 512;
        image[entry_offset + 32..entry_offset + 40].copy_from_slice(&0u64.to_le_bytes());
        image[entry_offset + 40..entry_offset + 48].copy_from_slice(&u64::MAX.to_le_bytes());
        assert!(parse_gpt_partitions(&image).is_ok_and(|found| found.is_empty()));
    }

    #[test]
    fn overlapping_partition_does_not_hide_a_later_disjoint_one() {
        let mut image = create_gpt_image(&[0x55; 512]);
        image[592..596].copy_from_slice(&3u32.to_le_bytes());
        image.copy_within(1024..1152, 1152);
        image.copy_within(1024..1152, 1280);
        image[1312..1320].copy_from_slice(&4u64.to_le_bytes());
        image[1320..1328].copy_from_slice(&4u64.to_le_bytes());
        let disk = GptContainer::from_bytes(&image, "disk".into(), 8, true).unwrap();
        assert_eq!(disk.partitions.len(), 2);
        assert!(disk.has_file("p2.img"));
        assert!(disk.skipped_entries().is_some());
    }

    #[test]
    fn test_is_gpt_image_valid() {
        let image = create_gpt_image(&[0u8; 512]);
        assert!(is_gpt_image(&image));
    }

    #[test]
    fn test_is_gpt_image_rejects_plain_mbr() {
        let mut image = vec![0u8; 1024];
        image[510] = 0x55;
        image[511] = 0xAA;
        image[446 + 4] = 0x06; // FAT16, not GPT protective
        image[446 + 8..446 + 12].copy_from_slice(&1u32.to_le_bytes());
        image[446 + 12..446 + 16].copy_from_slice(&100u32.to_le_bytes());
        assert!(!is_gpt_image(&image));
    }

    #[test]
    fn test_is_gpt_image_rejects_too_small() {
        assert!(!is_gpt_image(&[0u8; 100]));
    }

    #[test]
    fn test_is_gpt_image_rejects_header_without_partitions() {
        let mut image = vec![0u8; 1024];
        image[510] = 0x55;
        image[511] = 0xAA;
        image[446 + 4] = GPT_PROTECTIVE_TYPE;
        image[446 + 8..446 + 12].copy_from_slice(&1u32.to_le_bytes());
        image[446 + 12..446 + 16].copy_from_slice(&1u32.to_le_bytes());
        image[512..520].copy_from_slice(EFI_PART_MAGIC);
        image[512 + 72..512 + 80].copy_from_slice(&2u64.to_le_bytes());
        image[512 + 80..512 + 84].copy_from_slice(&1u32.to_le_bytes());
        image[512 + 84..512 + 88].copy_from_slice(&128u32.to_le_bytes());
        assert!(!is_gpt_image(&image));
    }

    #[test]
    fn test_gpt_container_single_partition() {
        let part_data = vec![0xABu8; 1024];
        let image = create_gpt_image(&part_data);

        let container =
            GptContainer::from_bytes(&image, "disk.img".to_string(), 32, false).unwrap();
        assert_eq!(container.partitions.len(), 1);
        assert_eq!(container.partitions[0].0, "p0.img");
        // Partition data should start with our test pattern
        assert!(container.partitions[0].1.starts_with(&[0xAB, 0xAB]));
    }

    #[test]
    fn test_gpt_container_visit() {
        let image = create_gpt_image(&[0u8; 512]);

        let container =
            GptContainer::from_bytes(&image, "disk.img".to_string(), 32, false).unwrap();

        let mut visited = Vec::new();
        container
            .visit(&mut |entry| {
                visited.push(entry.path.to_string());
                Ok(true)
            })
            .unwrap();

        assert_eq!(visited.len(), 1);
        assert_eq!(visited[0], "disk.img/p0.img");
    }

    #[test]
    fn test_gpt_container_info() {
        let image = create_gpt_image(&[0u8; 512]);

        let container =
            GptContainer::from_bytes(&image, "disk.img".to_string(), 32, false).unwrap();
        let info = container.info();
        assert_eq!(info.format, ContainerFormat::Gpt);
        assert_eq!(info.entry_count, Some(1));
    }

    #[test]
    fn test_gpt_container_depth_exceeded() {
        let image = create_gpt_image(&[0u8; 512]);
        let result = GptContainer::from_bytes(&image, "disk.img".to_string(), 0, false);
        assert!(result.is_err());
    }
}
