#[cfg(test)]
use crate::compat::vec;
use crate::compat::{String, Vec, format};
use crate::error::{Error, Result};
use crate::format::ContainerFormat;
use crate::{Container, ContainerInfo, Entry};

const BOOT_SIGNATURE: [u8; 2] = [0x55, 0xAA];

const GPT_PROTECTIVE_TYPE: u8 = 0xEE;

#[must_use]
pub fn is_mbr_image(data: &[u8]) -> bool {
    if data.len() < 512 {
        return false;
    }

    // Check boot signature
    if data[510] != BOOT_SIGNATURE[0] || data[511] != BOOT_SIGNATURE[1] {
        return false;
    }

    // Must NOT be a raw FAT boot sector (FAT is more specific)
    if super::fat::is_fat_boot_sector(data) {
        return false;
    }

    // Check partition table for at least one usable in-bounds entry, and no GPT
    // protective type. Keep this at least as strict as `parse_partitions()` so
    // arbitrary payloads with a coincidental 0x55AA trailer are not reported as
    // MBR containers and then rejected during open.
    let mut usable = false;
    for i in 0..4 {
        let offset = 446 + i * 16;
        let boot_flag = data[offset];
        let part_type = data[offset + 4];

        if !matches!(boot_flag, 0x00 | 0x80) {
            return false;
        }

        if part_type == GPT_PROTECTIVE_TYPE {
            return false; // This is a GPT disk, not plain MBR
        }

        if part_type != 0x00 {
            let lba_start = u32::from_le_bytes([
                data[offset + 8],
                data[offset + 9],
                data[offset + 10],
                data[offset + 11],
            ]);
            let sectors = u32::from_le_bytes([
                data[offset + 12],
                data[offset + 13],
                data[offset + 14],
                data[offset + 15],
            ]);
            if lba_start > 0 && sectors > 0 {
                let Some(byte_offset) = (lba_start as usize).checked_mul(512) else {
                    continue;
                };
                let Some(byte_len) = (sectors as usize).checked_mul(512) else {
                    continue;
                };
                if byte_offset < data.len()
                    && byte_offset
                        .checked_add(byte_len)
                        .is_some_and(|end| end <= data.len())
                {
                    usable = true;
                }
            }
        }
    }

    usable
}

struct MbrPartition {
    // Slot 0 to 3 of the partition table, or 4 and up for the logical drives.
    index: usize,
    offset: usize,
    length: usize,
}

const FIRST_LOGICAL: usize = 4;

// Boot records read along the chains of one disk.
const MAX_BOOT_RECORDS: usize = 256;

// An entry of a partition table, in sectors.
#[derive(Clone, Copy)]
struct Slot {
    kind: u8,
    start: u64,
    sectors: u64,
}

impl Slot {
    fn is_extended(self) -> bool {
        matches!(self.kind, 0x05 | 0x0F | 0x85)
    }

    // Bytes of the partition, for a table whose entries count from sector
    // `base`. They can lie outside the image.
    fn range(self, base: u64) -> core::ops::Range<u64> {
        let start = (base + self.start) * 512;
        start..start + self.sectors * 512
    }
}

fn slots(sector: &[u8]) -> [Slot; 4] {
    core::array::from_fn(|i| {
        let entry = &sector[446 + i * 16..462 + i * 16];
        let field = |at: usize| {
            u64::from(u32::from_le_bytes([
                entry[at],
                entry[at + 1],
                entry[at + 2],
                entry[at + 3],
            ]))
        };
        Slot {
            kind: entry[4],
            start: field(8),
            sectors: field(12),
        }
    })
}

// The two entries an extended boot record uses, if `lba` holds one.
fn boot_record(data: &[u8], lba: u64) -> Option<[Slot; 2]> {
    let start = usize::try_from(lba.checked_mul(512)?).ok()?;
    let sector = data.get(start..start.checked_add(512)?)?;
    let valid = sector[510..] == BOOT_SIGNATURE
        && matches!(sector[446], 0x00 | 0x80)
        && matches!(sector[462], 0x00 | 0x80);
    let [first, second, ..] = slots(sector);
    valid.then_some([first, second])
}

// What a partition table lists, and what could not be read of it.
#[derive(Default)]
struct Partitions {
    listed: Vec<MbrPartition>,
    problems: Vec<String>,
}

impl Partitions {
    // `data` is at least one sector.
    fn parse(data: &[u8]) -> Self {
        let mut found = Self::default();
        let slots = slots(data);
        for (index, slot) in slots.into_iter().enumerate() {
            if slot.kind == 0 || slot.is_extended() || slot.start == 0 || slot.sectors == 0 {
                continue;
            }
            let range = slot.range(0);
            let Some((offset, length)) = clamped(data, &range) else {
                found
                    .problems
                    .push(format!("p{index}.img starts behind the end of the image"));
                continue;
            };
            found.check_end(index, offset + length, &range);
            found.listed.push(MbrPartition {
                index,
                offset,
                length,
            });
        }

        let mut walk = Walk {
            next_index: FIRST_LOGICAL,
            seen: Vec::new(),
        };
        // An extended partition stored on its own starts with a boot record
        // like the others of its chain.
        let alone = slots[0].is_extended() != slots[1].is_extended()
            && slots[2..].iter().all(|slot| slot.kind == 0);
        for slot in slots {
            if slot.is_extended() && slot.start > 0 {
                walk.chain(data, slot, alone, &mut found);
            }
        }
        for at in walk.seen {
            let start = at as usize * 512;
            let holder = found
                .listed
                .iter()
                .find(|part| part.offset < start + 512 && start < part.offset + part.length);
            if let Some(part) = holder {
                found.problems.push(format!(
                    "p{}.img runs over the extended boot record at sector {at}",
                    part.index
                ));
            }
        }
        found
    }

    fn check_end(&mut self, index: usize, end: usize, range: &core::ops::Range<u64>) {
        if end as u64 != range.end {
            self.problems
                .push(format!("p{index}.img is cut off by the end of the image"));
        }
    }

    fn summary(&self) -> Option<String> {
        let first = self.problems.first()?;
        Some(match self.problems.len() - 1 {
            0 => format!("MBR: {first}"),
            more => format!("MBR: {first} (and {more} more problems)"),
        })
    }
}

// The part of `range` that the image holds, as offset and length.
fn clamped(data: &[u8], range: &core::ops::Range<u64>) -> Option<(usize, usize)> {
    let end = usize::try_from(range.end.min(data.len() as u64)).ok()?;
    let start = usize::try_from(range.start).ok()?;
    (start < end).then(|| (start, end - start))
}

struct Walk {
    next_index: usize,
    // Sectors of the boot records read so far.
    seen: Vec<u64>,
}

impl Walk {
    // Lists the logical drives of an extended partition. A drive counts from
    // its own boot record, a link to the next record from the first one,
    // whichever record holds it.
    fn chain(&mut self, data: &[u8], extended: Slot, alone: bool, found: &mut Partitions) {
        let first = extended.start;
        let mut base = first;
        let mut at = first;
        loop {
            let problem = if self.seen.contains(&at) {
                Some("leads back to an earlier one")
            } else if self.seen.len() == MAX_BOOT_RECORDS {
                Some("follows too many others")
            } else {
                None
            };
            if let Some(problem) = problem {
                found.problems.push(format!(
                    "the extended boot record at sector {at} {problem}; the logical drives behind it are not listed"
                ));
                return;
            }
            let Some(slots) = boot_record(data, at) else {
                found.problems.push(format!(
                    "there is no extended boot record at sector {at}; the logical drives behind it are not listed"
                ));
                return;
            };
            self.seen.push(at);

            for slot in slots {
                if slot.kind != 0 && !slot.is_extended() && slot.start > 0 && slot.sectors > 0 {
                    self.logical(data, &slot.range(at), found);
                }
            }
            let Some(link) = slots
                .into_iter()
                .find(|slot| slot.is_extended() && (slot.start > 0 || slot.sectors > 0))
            else {
                return;
            };
            // In an extended partition stored on its own, `first` is already
            // the second record and links count from the start of the image. The
            // slot covers only the second drive there, so the link leaves it;
            // links of a whole disk stay inside.
            if alone
                && at == first
                && link.start > 0
                && boot_record(data, link.start)
                    .is_some_and(|slots| slots.iter().any(|slot| slot.kind != 0))
                && (link.start >= extended.sectors
                    || boot_record(data, first + link.start).is_none())
            {
                base = 0;
            }
            at = base + link.start;
        }
    }

    // Drives keep their number when one before them cannot be listed. Those
    // that are listed share no bytes, so together they fit the image.
    fn logical(&mut self, data: &[u8], range: &core::ops::Range<u64>, found: &mut Partitions) {
        let index = self.next_index;
        self.next_index += 1;
        let Some((offset, length)) = clamped(data, range) else {
            found
                .problems
                .push(format!("p{index}.img starts behind the end of the image"));
            return;
        };
        if found
            .listed
            .iter()
            .any(|other| offset < other.offset + other.length && other.offset < offset + length)
        {
            found.problems.push(format!(
                "p{index}.img overlaps another partition and is not listed"
            ));
            return;
        }
        found.check_end(index, offset + length, range);
        found.listed.push(MbrPartition {
            index,
            offset,
            length,
        });
    }
}

pub struct MbrContainer {
    prefix: String,
    partitions: Vec<(String, Vec<u8>)>,
    // Why some partitions are missing or incomplete, if any are.
    skipped: Option<String>,
}

impl MbrContainer {
    pub fn from_bytes(
        data: &[u8],
        prefix: String,
        depth: u32,
        numeric_identifiers: bool,
    ) -> Result<Self> {
        if depth == 0 {
            return Err(Error::MaxDepthExceeded);
        }
        if !is_mbr_image(data) {
            return Err(Error::invalid_format("No valid MBR partitions found"));
        }

        let found = Partitions::parse(data);
        let skipped = found.summary();
        let mut partitions = Vec::<(String, Vec<u8>)>::with_capacity(found.listed.len());
        for p in found.listed {
            let part_data = data[p.offset..p.offset + p.length].to_vec();
            let mut name = partition_name(p.index, &part_data, numeric_identifiers);
            // Another volume with the same label would be out of reach.
            if partitions
                .iter()
                .any(|(other, _)| other.eq_ignore_ascii_case(&name))
            {
                name = numbered_name(p.index);
            }
            partitions.push((name, part_data));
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
        let label =
            super::partition_label(data).map(|label| crate::sanitize_path_component(&label));
        if let Some(label) = label.filter(|label| !is_numbered_name(label)) {
            return label;
        }
    }
    numbered_name(index)
}

fn numbered_name(index: usize) -> String {
    format!("p{index}.img")
}

// Whether a label looks like the name of a partition without one.
fn is_numbered_name(label: &str) -> bool {
    let label = label.to_ascii_lowercase();
    label
        .strip_prefix('p')
        .and_then(|rest| rest.strip_suffix(".img"))
        .is_some_and(|number| number.bytes().all(|byte| byte.is_ascii_digit()))
}

impl Container for MbrContainer {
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
        self.skipped.clone()
    }

    fn info(&self) -> ContainerInfo {
        ContainerInfo {
            path: self.prefix.clone(),
            format: ContainerFormat::Mbr,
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
    let mut editor = crate::edit::fixed::FixedEditor::new(0);
    for slot in slots(bytes) {
        if slot.kind == GPT_PROTECTIVE_TYPE {
            return Err(Error::unsupported("protective MBR"));
        }
        if slot.kind != 0 && !slot.is_extended() {
            let range = slot.range(0);
            if slot.start == 0 || range.is_empty() || range.end > bytes.len() as u64 {
                return Err(Error::invalid_format("invalid MBR partition range"));
            }
        }
    }
    let found = Partitions::parse(bytes);
    if let Some(problem) = found.summary() {
        return Err(Error::invalid_format(problem));
    }
    let mut parts: Vec<_> = found
        .listed
        .iter()
        .map(|part| (part.offset, part.offset + part.length, part.index))
        .collect();
    parts.sort_unstable();
    for (start, end, i) in parts {
        editor.push(format!("p{i}.img"), start..end, budget)?;
    }
    Ok(editor)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn create_fat12_boot_sector() -> Vec<u8> {
        let mut data = vec![0u8; 512];
        data[0] = 0xEB;
        data[1] = 0x3C;
        data[2] = 0x90;
        data[3..11].copy_from_slice(b"MSDOS5.0");
        data[11..13].copy_from_slice(&512u16.to_le_bytes());
        data[13] = 1;
        data[14..16].copy_from_slice(&1u16.to_le_bytes());
        data[16] = 2;
        data[17..19].copy_from_slice(&112u16.to_le_bytes());
        data[19..21].copy_from_slice(&720u16.to_le_bytes());
        data[21] = 0xFD;
        data[22..24].copy_from_slice(&2u16.to_le_bytes());
        data[510] = 0x55;
        data[511] = 0xAA;
        data
    }

    fn create_mbr_image(partitions: &[(u8, u32, &[u8])]) -> Vec<u8> {
        // partitions: (type, lba_start, partition_data)
        let max_end = partitions
            .iter()
            .map(|(_, lba, data)| *lba as usize * 512 + data.len())
            .max()
            .unwrap_or(512);
        let mut image = vec![0u8; max_end];

        // MBR signature
        image[510] = 0x55;
        image[511] = 0xAA;

        for (i, (ptype, lba_start, pdata)) in partitions.iter().enumerate() {
            let entry_offset = 446 + i * 16;
            image[entry_offset + 4] = *ptype;
            image[entry_offset + 8..entry_offset + 12].copy_from_slice(&lba_start.to_le_bytes());
            let sectors = (pdata.len() / 512) as u32;
            image[entry_offset + 12..entry_offset + 16].copy_from_slice(&sectors.to_le_bytes());

            let offset = *lba_start as usize * 512;
            image[offset..offset + pdata.len()].copy_from_slice(pdata);
        }

        image
    }

    #[test]
    fn later_invalid_slots_veto_an_earlier_usable_partition() {
        let mut disk = create_mbr_image(&[(0x06, 1, &[0; 512])]);
        disk[462 + 4] = GPT_PROTECTIVE_TYPE;
        assert!(!is_mbr_image(&disk));
        assert!(MbrContainer::from_bytes(&disk, "disk.img".into(), 8, true).is_err());
        disk[462 + 4] = 0;
        disk[462] = 0x7f;
        assert!(!is_mbr_image(&disk));
        assert!(MbrContainer::from_bytes(&disk, "disk.img".into(), 8, true).is_err());
    }

    #[test]
    fn test_is_mbr_image_valid() {
        let fat = create_fat12_boot_sector();
        let image = create_mbr_image(&[(0x06, 1, &fat)]);
        assert!(is_mbr_image(&image));
    }

    #[test]
    fn test_is_mbr_image_rejects_raw_fat() {
        let fat = create_fat12_boot_sector();
        assert!(!is_mbr_image(&fat));
    }

    #[test]
    fn test_is_mbr_image_rejects_gpt() {
        // GPT protective MBR
        let mut image = vec![0u8; 1024];
        image[510] = 0x55;
        image[511] = 0xAA;
        image[446 + 4] = 0xEE; // GPT protective partition type
        image[446 + 8..446 + 12].copy_from_slice(&1u32.to_le_bytes());
        image[446 + 12..446 + 16].copy_from_slice(&100u32.to_le_bytes());
        assert!(!is_mbr_image(&image));
    }

    #[test]
    fn test_is_mbr_image_rejects_empty() {
        // MBR signature but no partitions
        let mut image = vec![0u8; 512];
        image[510] = 0x55;
        image[511] = 0xAA;
        assert!(!is_mbr_image(&image));
    }

    #[test]
    fn test_is_mbr_image_rejects_out_of_bounds_partition() {
        let mut image = vec![0u8; 600];
        image[510] = 0x55;
        image[511] = 0xAA;
        image[446 + 4] = 0x06;
        image[446 + 8..446 + 12].copy_from_slice(&1u32.to_le_bytes());
        image[446 + 12..446 + 16].copy_from_slice(&100u32.to_le_bytes());
        assert!(!is_mbr_image(&image));
    }

    #[test]
    fn test_mbr_container_partitions() {
        let fat = create_fat12_boot_sector();
        let image = create_mbr_image(&[(0x06, 1, &fat)]);

        let container =
            MbrContainer::from_bytes(&image, "disk.img".to_string(), 32, false).unwrap();
        assert_eq!(container.partitions.len(), 1);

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
    fn test_mbr_container_info() {
        let fat = create_fat12_boot_sector();
        let image = create_mbr_image(&[(0x06, 1, &fat)]);

        let container =
            MbrContainer::from_bytes(&image, "disk.img".to_string(), 32, false).unwrap();
        let info = container.info();
        assert_eq!(info.format, ContainerFormat::Mbr);
        assert_eq!(info.entry_count, Some(1));
    }

    #[test]
    fn test_mbr_container_depth_exceeded() {
        let fat = create_fat12_boot_sector();
        let image = create_mbr_image(&[(0x06, 1, &fat)]);
        let result = MbrContainer::from_bytes(&image, "disk.img".to_string(), 0, false);
        assert!(result.is_err());
    }

    // Writes `entries` (slot, type, start, sectors) into the table at `lba`.
    fn put_table(disk: &mut [u8], lba: usize, entries: &[(usize, u8, u32, u32)]) {
        let sector = &mut disk[lba * 512..][..512];
        sector[510..].copy_from_slice(&BOOT_SIGNATURE);
        for &(slot, kind, start, sectors) in entries {
            let entry = &mut sector[446 + slot * 16..][..16];
            entry[4] = kind;
            entry[8..12].copy_from_slice(&start.to_le_bytes());
            entry[12..16].copy_from_slice(&sectors.to_le_bytes());
        }
    }

    // A primary partition at sector 2, an extended one at 10 to 63 with four
    // logical drives, a primary one at 64. Data sectors hold their number.
    fn extended_disk(kind: u8) -> Vec<u8> {
        let mut disk: Vec<u8> = (0..70u8).flat_map(|lba| [lba; 512]).collect();
        for lba in [0, 10, 20, 32, 40] {
            disk[lba * 512..][..512].fill(0);
        }
        put_table(
            &mut disk,
            0,
            &[(0, 0x06, 2, 8), (1, kind, 10, 54), (3, 0x83, 64, 4)],
        );
        put_table(&mut disk, 10, &[(0, 0x06, 1, 5), (1, 0x05, 10, 12)]);
        put_table(&mut disk, 20, &[(0, 0x06, 2, 6), (1, 0x05, 22, 8)]);
        // Entries in the other order.
        put_table(&mut disk, 32, &[(1, 0x82, 1, 3), (0, 0x05, 30, 10)]);
        put_table(&mut disk, 40, &[(0, 0x07, 1, 9)]);
        disk
    }

    // Name, first sector and number of sectors of each entry.
    fn contents(disk: &[u8]) -> (Vec<(String, u8, usize)>, Option<String>) {
        let disk = MbrContainer::from_bytes(disk, "disk".into(), 8, true).unwrap();
        let listed = disk
            .partitions
            .iter()
            .map(|(name, data)| (name.clone(), data[0], data.len() / 512))
            .collect();
        (listed, disk.skipped_entries())
    }

    fn listed(all: &[(&str, u8, usize)]) -> Vec<(String, u8, usize)> {
        all.iter()
            .map(|&(name, first, len)| (name.into(), first, len))
            .collect()
    }

    #[test]
    fn logical_drives_follow_the_primaries() {
        for kind in [0x05, 0x0F, 0x85] {
            let (found, problems) = contents(&extended_disk(kind));
            assert_eq!(
                found,
                listed(&[
                    ("p0.img", 2, 8),
                    ("p3.img", 64, 4),
                    ("p4.img", 11, 5),
                    ("p5.img", 22, 6),
                    ("p6.img", 33, 3),
                    ("p7.img", 41, 9),
                ])
            );
            assert_eq!(problems, None);
        }
    }

    // The second boot record is a partition of the first one, whose links
    // count from the start of the image.
    #[test]
    fn an_extended_partition_opens_on_its_own() {
        let disk = extended_disk(0x05);
        let (found, problems) = contents(&disk[10 * 512..64 * 512]);
        assert_eq!(
            found,
            listed(&[
                ("p0.img", 11, 5),
                ("p4.img", 22, 6),
                ("p5.img", 33, 3),
                ("p6.img", 41, 9),
            ])
        );
        assert_eq!(problems, None);
    }

    // Drives of one size, whose links lead to a record from either start.
    #[test]
    fn an_extended_partition_of_equal_drives_opens_on_its_own() {
        // Also when the chain is not in the order of the disk.
        for order in [
            [0, 1, 2, 3, 4, 5, 6],
            [0, 1, 6, 5, 4, 3, 2],
            [0, 6, 5, 4, 3, 2, 1],
        ] {
            let mut disk = vec![0; 80 * 512];
            // Extended partition at sector 5, records every 10 sectors.
            put_table(&mut disk, 0, &[(0, 6, 1, 4), (1, 5, 5, 70)]);
            for (i, record) in order.iter().enumerate() {
                let at = 5 + *record as usize * 10;
                disk[(at + 1) * 512..(at + 10) * 512].fill(i as u8 + 1);
                put_table(&mut disk, at, &[(0, 6, 1, 9)]);
                if let Some(next) = order.get(i + 1) {
                    put_table(&mut disk, at, &[(1, 5, *next * 10, 10)]);
                }
            }
            let (whole, problems) = contents(&disk);
            assert_eq!(problems, None);
            assert_eq!(whole.len(), 8);
            let (alone, problems) = contents(&disk[5 * 512..75 * 512]);
            assert_eq!(problems, None);
            let numbers = |found: &[(String, u8, usize)]| -> Vec<_> {
                found.iter().map(|&(_, first, len)| (first, len)).collect()
            };
            assert_eq!(numbers(&alone), numbers(&whole[1..]));
        }
    }

    #[test]
    fn a_label_names_one_partition_only() {
        let with_label = |label: &[u8; 11]| {
            let mut fat = create_fat12_boot_sector();
            fat[38] = 0x29;
            fat[43..54].copy_from_slice(label);
            fat
        };
        let mut disk = extended_disk(0x05);
        for (lba, label) in [
            (2, b"DATA       "),
            (11, b"Data       "),
            (33, b"P4.IMG     "),
            (41, b"OTHER      "),
        ] {
            disk[lba * 512..][..512].copy_from_slice(&with_label(label));
        }
        let disk = MbrContainer::from_bytes(&disk, "disk".into(), 8, false).unwrap();
        let names: Vec<_> = disk
            .partitions
            .iter()
            .map(|(name, _)| name.as_str())
            .collect();
        assert_eq!(
            names,
            ["DATA", "p3.img", "p4.img", "p5.img", "p6.img", "OTHER"]
        );
        assert_eq!(disk.get_file("p4.img").unwrap().len(), 5 * 512);
    }

    #[test]
    fn logical_drives_are_named_by_their_label() {
        let mut fat = create_fat12_boot_sector();
        fat[38] = 0x29;
        fat[43..54].copy_from_slice(b"GAMES      ");
        let mut disk = extended_disk(0x05);
        disk[22 * 512..23 * 512].copy_from_slice(&fat);
        let open = |numeric| {
            let disk = MbrContainer::from_bytes(&disk, "disk".into(), 8, numeric).unwrap();
            disk.partitions[3].0.clone()
        };
        assert_eq!(open(false), "GAMES");
        assert_eq!(open(true), "p5.img");
    }

    #[test]
    fn an_extended_partition_without_drives_leaves_the_rest_readable() {
        let good = listed(&[("p0.img", 2, 8), ("p3.img", 64, 4)]);
        // Nothing but zeros: no boot record.
        let mut disk = extended_disk(0x05);
        disk[10 * 512..11 * 512].fill(0);
        let (found, problems) = contents(&disk);
        assert_eq!(found, good);
        assert!(problems.unwrap().contains("no extended boot record"));

        // A boot record without entries is a valid empty chain.
        put_table(&mut disk, 10, &[]);
        assert_eq!(contents(&disk), (good, None));

        // Also when the disk holds nothing else.
        put_table(&mut disk, 0, &[(0, 0, 0, 0), (3, 0, 0, 0)]);
        assert!(is_mbr_image(&disk));
        assert_eq!(contents(&disk), (Vec::new(), None));
    }

    #[test]
    fn damaged_chains_end_with_a_report() {
        let first = &[("p0.img", 2, 8), ("p3.img", 64, 4), ("p4.img", 11, 5)];
        let second = &[&first[..], &[("p5.img", 22, 6)]].concat();
        for (link, expected, problem) in [
            // Back to the first record, to the record itself, out of the image,
            // and to a sector of a drive.
            (0, second, "leads back to an earlier one"),
            (10, second, "leads back to an earlier one"),
            (1000, second, "no extended boot record at sector 1010"),
            (u32::MAX, second, "no extended boot record"),
            (12, second, "no extended boot record at sector 22"),
        ] {
            let mut disk = extended_disk(0x05);
            put_table(&mut disk, 20, &[(1, 0x05, link, 8)]);
            let (found, problems) = contents(&disk);
            assert_eq!(found, listed(expected), "{link}");
            let problems = problems.unwrap();
            assert!(problems.contains(problem), "{problems}");
        }
    }

    #[test]
    fn drives_that_cannot_be_listed_keep_their_number() {
        for (start, sectors, problem) in [
            (1, 50, "p5.img overlaps"),
            (u32::MAX, u32::MAX, "p5.img starts behind the end"),
        ] {
            let mut disk = extended_disk(0x05);
            put_table(&mut disk, 20, &[(0, 0x06, start, sectors)]);
            let (found, problems) = contents(&disk);
            let names: Vec<_> = found.iter().map(|(name, ..)| name.as_str()).collect();
            assert_eq!(names, ["p0.img", "p3.img", "p4.img", "p6.img", "p7.img"]);
            let problems = problems.unwrap();
            assert!(problems.contains(problem), "{problems}");
        }

        let mut disk = extended_disk(0x05);
        put_table(&mut disk, 40, &[(0, 0x07, 28, 30)]);
        let (found, problems) = contents(&disk);
        assert_eq!(found.last().unwrap(), &("p7.img".into(), 68, 2));
        assert!(problems.unwrap().contains("p7.img is cut off"));
    }

    #[test]
    fn partitions_over_a_boot_record_are_reported() {
        let mut disk = extended_disk(0x05);
        put_table(&mut disk, 0, &[(0, 0x06, 2, 9)]);
        let (found, problems) = contents(&disk);
        assert_eq!(found.len(), 6);
        assert_eq!(
            problems.as_deref(),
            Some("MBR: p0.img runs over the extended boot record at sector 10")
        );
        #[cfg(feature = "edit")]
        assert!(
            editor(
                &disk,
                &mut crate::edit::budget::Budget::new(crate::EditLimits::default())
            )
            .is_err()
        );
    }

    #[test]
    fn a_long_chain_is_bounded() {
        let count = MAX_BOOT_RECORDS + 10;
        let mut disk = vec![0; (count * 2 + 1) * 512];
        put_table(&mut disk, 0, &[(0, 0x05, 1, count as u32 * 2)]);
        for i in 0..count {
            let next = (i as u32 + 1) * 2;
            put_table(&mut disk, 1 + i * 2, &[(0, 6, 1, 1), (1, 5, next, 2)]);
        }
        let (found, problems) = contents(&disk);
        assert_eq!(found.len(), MAX_BOOT_RECORDS);
        assert!(problems.unwrap().contains("follows too many others"));
    }

    #[test]
    fn primaries_outside_the_image_are_reported() {
        let mut disk = extended_disk(0x05);
        put_table(&mut disk, 0, &[(3, 0x83, 70, 4)]);
        let (found, problems) = contents(&disk);
        assert_eq!(found.len(), 5);
        assert!(problems.unwrap().contains("p3.img starts behind the end"));

        put_table(&mut disk, 0, &[(3, 0x83, 64, 20)]);
        let (found, problems) = contents(&disk);
        assert!(found.contains(&("p3.img".into(), 64, 6)));
        assert!(problems.unwrap().contains("p3.img is cut off"));
    }
}
