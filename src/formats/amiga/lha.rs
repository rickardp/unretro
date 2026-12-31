//! LHA/LZH archive container support.
//!
//! Container glue over the reader in `lzh`, which is written from the format
//! specification in `docs/lha/`.

#[cfg(feature = "edit")]
pub(crate) mod edit;

use crate::compat::{String, ToString, Vec, format};
use crate::error::{Error, Result};
use crate::format::ContainerFormat;
use crate::limits::BUDGET_FLOOR;
use crate::sanitize_archive_path;
use crate::{Container, ContainerInfo, Entry, Metadata, Timestamp};

use super::lzh::{self, EntryKind};

// Bytes decoded per archive, as a multiple of the bytes its entries occupy,
// and at least `BUDGET_FLOOR`. All entries are held in memory at once, so
// this is also the memory amplification bound. The ratio is what `-lh5-`
// encoders reach on constant data such as a blank disk image (256 bytes per
// bit); the format itself can express far more (methods.md 8.20).
const BUDGET_RATIO: u64 = 2048;

/// Check if data starts with a valid LHA entry header.
#[must_use]
pub fn is_lha_archive(data: &[u8]) -> bool {
    lzh::detect(data)
}

/// Check for a self-extracting program of `LHarc` or `LHA` (DOS, Windows) or `LhA`
/// (Amiga) with its archive.
#[must_use]
pub fn is_lha_self_extractor(data: &[u8]) -> bool {
    lzh::detect_self_extractor(data)
}

#[cfg(feature = "dos")]
const MAX_PARTS: usize = 999;

// Larger than any header a real archive has; one that is still unreadable
// with this much behind it is no header cut by the end of a part.
#[cfg(feature = "dos")]
const MAX_CUT_HEADER: usize = 128 * 1024;

// "NAME.1" or "NAME.001": the base name, the number and its width.
#[cfg(feature = "dos")]
fn part_name(name: &str) -> Option<(&str, usize, usize)> {
    let (base, digits) = name.rsplit_once('.')?;
    let valid = !base.is_empty()
        && matches!(digits.len(), 1..=3)
        && digits.bytes().all(|byte| byte.is_ascii_digit());
    let number = valid.then(|| digits.parse().ok())??;
    Some((base, number, digits.len()))
}

/// Whether `name` can be the first part of an archive cut into pieces.
#[cfg(feature = "dos")]
#[must_use]
pub fn is_first_part(name: &str) -> bool {
    part_name(name).is_some_and(|(_, number, _)| number == 1)
}

/// Position of a later piece of a cut archive whose first piece exists.
#[cfg(feature = "dos")]
#[must_use]
pub fn volume_position(name: &str, data: &[u8], has_file: &dyn Fn(&str) -> bool) -> Option<usize> {
    let (base, number, width) = part_name(name)?;
    // A piece has no signature; compressed data at least is not text.
    let binary = data.iter().take(64).any(|&byte| byte >= 0x80);
    let is_part = number > 1 && binary && has_file(&format!("{base}.{:0width$}", 1));
    is_part.then(|| number - 1)
}

// The whole archive that `data`, the part called `name`, begins, and the names
// of the other parts. `None` unless the parts end where the archive does, so
// that files which only have a fitting name are left alone.
#[cfg(feature = "dos")]
fn join_parts(
    data: &[u8],
    name: &str,
    sibling: &dyn Fn(&str) -> Option<Vec<u8>>,
) -> Option<(Vec<u8>, Vec<String>)> {
    let (base, 1, width) = part_name(name)? else {
        return None;
    };
    let start = lzh::parse(data).ok()?.start;
    let (mut pos, mut end) = lzh::walk(data, start);
    let mut joined = Vec::new();
    let mut names = Vec::new();
    let mut whole = None;
    while end != lzh::ChainEnd::Marker && names.len() < MAX_PARTS {
        let name = format!("{base}.{:0width$}", names.len() + 2);
        let Some(part) = sibling(&name).filter(|part| !part.is_empty()) else {
            break;
        };
        if joined.is_empty() {
            joined.extend_from_slice(data);
        }
        joined.extend_from_slice(&part);
        names.push(name);
        (pos, end) = lzh::walk(&joined, pos);
        let rest = joined.get(pos..).unwrap_or(&[]);
        match end {
            lzh::ChainEnd::Unfinished => {
                let readable = lzh::has_header(rest);
                if !readable && rest.len() > MAX_CUT_HEADER {
                    break;
                }
            }
            lzh::ChainEnd::Marker if rest.iter().any(|&byte| byte != 0) => break,
            _ => whole = Some((joined.len(), names.len())),
        }
    }
    let (len, count) = whole?;
    joined.truncate(len);
    names.truncate(count);
    Some((joined, names))
}

struct LhaEntry {
    path: String,
    data: Vec<u8>,
    metadata: Option<Metadata>,
}

/// Container for LHA/LZH archives.
pub struct LhaContainer {
    prefix: String,
    entries: Vec<LhaEntry>,
    // Case-insensitive path index for sibling lookups.
    path_index: crate::formats::PathIndex,
    empty_directories: Vec<String>,
    skipped: Option<String>,
}

impl LhaContainer {
    /// Open the archive whose first part is `data`, called `name`; also returns
    /// the names of the other parts. `sibling` is asked for them by name, in
    /// the same directory as `name`. Without all parts, `data` is read alone.
    ///
    /// # Errors
    ///
    /// Fails if `data` does not begin an LHA archive.
    #[cfg(feature = "dos")]
    pub fn from_parts(
        data: &[u8],
        prefix: String,
        depth: u32,
        name: &str,
        sibling: &dyn Fn(&str) -> Option<Vec<u8>>,
    ) -> Result<(Self, Vec<String>)> {
        match join_parts(data, name, sibling) {
            Some((joined, names)) => Ok((Self::from_bytes(&joined, prefix, depth)?, names)),
            None => Ok((Self::from_bytes(data, prefix, depth)?, Vec::new())),
        }
    }

    /// Open an LHA archive from bytes.
    pub fn from_bytes(data: &[u8], prefix: String, _depth: u32) -> Result<Self> {
        let mut archive = lzh::parse(data)?;
        // Junk before the first header and bytes after the end marker buy
        // nothing.
        let covered = archive.end.saturating_sub(archive.start) as u64;
        let mut budget = lzh::Budget::new(covered.saturating_mul(BUDGET_RATIO).max(BUDGET_FLOOR));
        let mut entries = Vec::new();
        let mut skipped = Skipped::default();
        let listing_end = archive.incomplete.then(|| archive.findings.last().cloned());

        // Directories and symbolic links have no contents to visit.
        for entry in archive
            .entries
            .iter()
            .filter(|entry| entry.kind == EntryKind::File)
        {
            // An entry error delivers no contents and never stops the
            // reading of later entries (container.md 1.2).
            match lzh::read_entry(data, entry, &mut budget, &mut archive.findings) {
                Ok(data) => entries.push(LhaEntry {
                    path: escape_c1(&entry.path),
                    data,
                    metadata: entry_metadata(entry),
                }),
                Err(err) => skipped.entry(&entry.path, &err),
            }
        }

        // What an incomplete listing lacks may lie in any folder.
        let empty_directories = if archive.incomplete {
            Vec::new()
        } else {
            let paths = |folders: bool| {
                let entries = archive.entries.iter();
                entries
                    .filter(move |entry| (entry.kind == EntryKind::Directory) == folders)
                    .map(|entry| escape_c1(&entry.path))
                    .collect::<Vec<_>>()
            };
            let folders = paths(true);
            if folders.is_empty() {
                folders
            } else {
                let others = paths(false);
                crate::formats::empty_directories(&folders, others.iter().map(String::as_str))
            }
        };

        // Sort for consistent ordering
        entries.sort_by(|a, b| a.path.cmp(&b.path));

        let path_index = crate::formats::PathIndex::new(entries.iter().map(|e| e.path.as_str()));

        Ok(Self {
            prefix,
            entries,
            path_index,
            empty_directories,
            skipped: skipped.summary(listing_end),
        })
    }

    fn entry_path(&self, entry_path: &str) -> String {
        format!("{}/{}", self.prefix, sanitize_archive_path(entry_path))
    }
}

#[derive(Default)]
struct Skipped {
    entries: usize,
    first: Option<String>,
}

impl Skipped {
    fn entry(&mut self, path: &str, err: &Error) {
        self.entries += 1;
        if self.first.is_none() {
            self.first = Some(format!("{path}: {err}"));
        }
    }

    // `listing_end`: the entry list is incomplete, with the reason if known.
    fn summary(self, listing_end: Option<Option<String>>) -> Option<String> {
        let entries = self.first.map(|first| {
            format!(
                "{} unreadable entries left out, first: {first}",
                self.entries
            )
        });
        let listing = listing_end.map(|reason| match reason {
            Some(reason) => {
                let reason = reason.strip_prefix("LHA: ").unwrap_or(&reason);
                format!("entry list is incomplete ({reason})")
            }
            None => "entry list is incomplete".to_string(),
        });
        match (listing, entries) {
            (Some(listing), Some(entries)) => Some(format!("LHA: {listing}; {entries}")),
            (Some(message), None) | (None, Some(message)) => Some(format!("LHA: {message}")),
            (None, None) => None,
        }
    }
}

// Bytes 80 to 9F of a name that is not UTF-8 arrive as the C1 control
// characters (DECISION 14), which the path sanitiser would all turn into
// "_". Written as "%XX" they stay apart.
fn escape_c1(path: &str) -> String {
    let mut escaped = String::with_capacity(path.len());
    for ch in path.chars() {
        if ('\u{80}'..='\u{9F}').contains(&ch) {
            escaped.push_str(&format!("%{:02X}", u32::from(ch)));
        } else {
            escaped.push(ch);
        }
    }
    escaped
}

// The three characters of a "-xxx-" identifier; nothing for stored data.
fn entry_metadata(entry: &lzh::LzhEntry) -> Option<Metadata> {
    let metadata = Metadata::new()
        .with_modified(entry.modified.map(|seconds| Timestamp {
            seconds,
            local: entry.modified_local,
        }))
        .with_dos_word(entry.dos_attributes.map(u32::from))
        .with_unix_mode(entry.mode.map(u32::from));
    if matches!(&entry.method_id, b"-lh0-" | b"-lz4-") {
        return (!metadata.is_empty()).then_some(metadata);
    }
    let name = String::from_utf8_lossy(&entry.method_id[1..4]).into_owned();
    Some(metadata.with_compression_method(name))
}

impl Container for LhaContainer {
    fn prefix(&self) -> &str {
        &self.prefix
    }

    fn visit(&self, visitor: &mut dyn FnMut(&Entry<'_>) -> Result<bool>) -> Result<()> {
        for entry in &self.entries {
            let full_path = self.entry_path(&entry.path);
            let e = match &entry.metadata {
                Some(meta) => Entry::new(&full_path, &self.prefix, &entry.data).with_metadata(meta),
                None => Entry::new(&full_path, &self.prefix, &entry.data),
            };
            visitor(&e)?;
        }
        Ok(())
    }

    fn empty_directories(&self) -> &[String] {
        &self.empty_directories
    }

    fn skipped_entries(&self) -> Option<String> {
        self.skipped.clone()
    }

    fn info(&self) -> ContainerInfo {
        ContainerInfo {
            path: self.prefix.clone(),
            format: ContainerFormat::Lha,
            entry_count: Some(self.entries.len()),
        }
    }

    fn get_file(&self, path: &str) -> Option<&[u8]> {
        self.path_index
            .find(path)
            .map(|idx| self.entries[idx].data.as_slice())
    }

    #[cfg(any(feature = "macintosh", feature = "dos"))]
    fn sibling_key(&self, path: &str) -> String {
        self.path_index.key(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::limits::PREALLOC_LIMIT;

    fn crc16_arc(data: &[u8]) -> u16 {
        let mut crc = 0u16;
        for &byte in data {
            crc ^= u16::from(byte);
            for _ in 0..8 {
                crc = if crc & 1 != 0 {
                    (crc >> 1) ^ 0xA001
                } else {
                    crc >> 1
                };
            }
        }
        crc
    }

    // Level-0 header and data of one entry.
    fn entry(method: &[u8; 5], name: &[u8], packed: &[u8], unpacked: u32, crc: u16) -> Vec<u8> {
        let mut header = Vec::new();
        header.extend_from_slice(method);
        header.extend_from_slice(&(packed.len() as u32).to_le_bytes());
        header.extend_from_slice(&unpacked.to_le_bytes());
        header.extend_from_slice(&[0; 4]); // timestamp
        header.push(0x20); // attribute
        header.push(0); // header level
        header.push(name.len() as u8);
        header.extend_from_slice(name);
        header.extend_from_slice(&crc.to_le_bytes());

        let checksum = header.iter().fold(0u8, |sum, &b| sum.wrapping_add(b));
        let mut entry = vec![header.len() as u8, checksum];
        entry.extend_from_slice(&header);
        entry.extend_from_slice(packed);
        entry
    }

    // One stored (-lh0-) entry, then the end-of-archive byte.
    fn stored_archive(name: &[u8], data: &[u8], declared_size: u32) -> Vec<u8> {
        let mut archive = entry(b"-lh0-", name, data, declared_size, crc16_arc(data));
        archive.push(0);
        archive
    }

    // "-lh5-" entry of `blocks` blocks, each 65,535 matches of length 256
    // at distance 1 with all tables in the single-symbol form: 16,776,960
    // spaces from seven bytes (methods.md 4.4 to 4.6, 8.20).
    fn run_entry(name: &[u8], blocks: usize, unpacked: u32, fill: u8) -> Vec<u8> {
        let block = ((0xFFFFu64 << 40) | (509 << 12)).to_be_bytes();
        let packed = block[1..].repeat(blocks);
        let crc = crc16_arc(&vec![fill; unpacked as usize]);
        entry(b"-lh5-", name, &packed, unpacked, crc)
    }

    fn open(archive: &[u8]) -> LhaContainer {
        LhaContainer::from_bytes(archive, "a.lha".into(), 0).unwrap()
    }

    fn paths(container: &LhaContainer) -> Vec<&str> {
        container.entries.iter().map(|e| e.path.as_str()).collect()
    }

    #[test]
    fn extracts_stored_entry() {
        let data = b"hello lha";
        let archive = stored_archive(b"hello.txt", data, data.len() as u32);
        let container = open(&archive);
        assert_eq!(container.entries.len(), 1);
        assert_eq!(container.entries[0].path, "hello.txt");
        assert_eq!(container.entries[0].data, data);
    }

    #[test]
    fn extracts_entry_larger_than_prealloc_limit() {
        let data: Vec<u8> = (0..PREALLOC_LIMIT + 4096).map(|i| i as u8).collect();
        let archive = stored_archive(b"big.bin", &data, data.len() as u32);
        let container = open(&archive);
        assert_eq!(container.entries[0].data, data);
    }

    #[test]
    fn huge_declared_size_does_not_drive_allocation() {
        // 4 GiB claimed, 4 bytes present: more than stored data can hold.
        let archive = stored_archive(b"bomb.bin", b"tiny", u32::MAX);
        let container = open(&archive);
        assert!(container.entries.is_empty());
        let message = container.skipped_entries().unwrap();
        assert!(message.contains("1 unreadable entries"), "{message}");
        assert!(message.contains("bomb.bin"), "{message}");
    }

    #[test]
    fn unreadable_entries_do_not_hide_the_others() {
        let mut archive = stored_archive(b"first.txt", b"one", 3);
        archive.pop();
        // "-lh2-" is unsupported; the header sum changes with the identifier.
        let mut unsupported = stored_archive(b"second.bin", b"two", 3);
        unsupported.pop();
        unsupported[5] = b'2';
        unsupported[1] = unsupported[1].wrapping_add(2);
        archive.extend_from_slice(&unsupported);
        let mut damaged = stored_archive(b"third.txt", b"three", 5);
        damaged.pop();
        *damaged.last_mut().unwrap() ^= 1;
        archive.extend_from_slice(&damaged);
        archive.extend_from_slice(&stored_archive(b"last.txt", b"four", 4));

        let container = open(&archive);
        let paths: Vec<&str> = container.entries.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(paths, ["first.txt", "last.txt"]);
        assert_eq!(container.get_file("LAST.TXT"), Some(&b"four"[..]));
        assert_eq!(container.get_file("second.bin"), None);
        let message = container.skipped_entries().unwrap();
        assert!(message.contains("2 unreadable entries"), "{message}");
        assert!(message.contains("second.bin"), "{message}");
        assert!(message.contains("unsupported method -lh2-"), "{message}");
    }

    #[test]
    fn unreadable_tail_is_reported() {
        let mut archive = stored_archive(b"a.txt", b"data", 4);
        archive.pop();
        archive.extend_from_slice(&[0x1A; 40]);
        let container = open(&archive);
        assert_eq!(container.entries.len(), 1);
        let message = container.skipped_entries().unwrap();
        assert!(message.contains("incomplete"), "{message}");
    }

    // An MZ program whose load image is `len` bytes.
    fn dos_program(len: usize, text: &[u8]) -> Vec<u8> {
        let mut program = vec![0x90; len];
        program[..2].copy_from_slice(b"MZ");
        program[2..4].copy_from_slice(&((len % 512) as u16).to_le_bytes());
        program[4..6].copy_from_slice(&(len.div_ceil(512) as u16).to_le_bytes());
        program[36..36 + text.len()].copy_from_slice(text);
        program
    }

    fn assert_opens(program: &[u8], gap: usize) {
        let archive = stored_archive(b"a.txt", b"data", 4);
        let whole = [program, &vec![0; gap], &archive].concat();
        assert!(is_lha_self_extractor(&whole));
        assert_eq!(paths(&open(&whole)), ["a.txt"]);
    }

    #[test]
    fn self_extractors_are_detected() {
        // LHA 2.x and LHarc 1.13L: behind the load image.
        for len in [1024, 1636, 1945] {
            assert_opens(&dos_program(len, b""), 0);
        }
        assert_opens(&dos_program(1869, b""), 6);

        // Small LHarc programs: no usable image size, known by their name.
        let mut small = vec![0x90; 1263];
        small[..6].copy_from_slice(b"\xEB\x60\x01\x06 $");
        for name in [
            &b"LHarc's SFX 1.13S"[..],
            b"LHARC SFX  v1.14",
            b"LH's SFX 2.05 S",
        ] {
            small[6..6 + name.len()].copy_from_slice(name);
            assert_opens(&small, 0);
        }
        // The same inside an MZ whose image covers the archive as well.
        let mut wrapped = dos_program(1295, b"  LHarc's SFX 1.13S");
        wrapped[4] = 0xFF;
        assert_opens(&wrapped, 0);

        // Amiga LhA.
        let mut hunk = vec![0; 5352];
        hunk[2..4].copy_from_slice(&[3, 0xF3]);
        hunk[44..48].copy_from_slice(b"SFX!");
        assert_opens(&hunk, 0);
    }

    #[test]
    fn windows_self_extractors_are_detected() {
        use crate::formats::common::program::tests::{ne_program, pe_program};

        for program in [pe_program(19456), ne_program()] {
            assert_opens(&program, 0);
            assert!(!is_lha_self_extractor(&program));

            // An archive further behind, or among the data of the program.
            let archive = stored_archive(b"a.txt", b"data", 4);
            let far = [&program[..], &[0x55; 17], &archive].concat();
            assert!(!is_lha_self_extractor(&far));
            let mut inside = program.clone();
            let at = inside.len() - archive.len();
            inside[at..].copy_from_slice(&archive);
            assert!(!is_lha_self_extractor(&inside));
        }
    }

    #[test]
    fn programs_with_an_archive_elsewhere_are_not_claimed() {
        let archive = stored_archive(b"a.txt", b"data", 4);
        let far = [&dos_program(1636, b"")[..], &[0x55; 17], &archive].concat();
        assert!(!is_lha_self_extractor(&far));
        let mut inside = dos_program(1636, b"");
        inside[600..600 + archive.len()].copy_from_slice(&archive);
        assert!(!is_lha_self_extractor(&inside));
        let named = dos_program(1636, b"LHA's SFX 2.13S");
        assert!(!is_lha_self_extractor(&named));
        for len in 0..64 {
            assert!(!is_lha_self_extractor(&named[..len]));
        }
        let mut hunk = vec![0, 0, 3, 0xF3];
        hunk.extend_from_slice(&[0; 2000]);
        hunk.extend_from_slice(&archive);
        assert!(!is_lha_self_extractor(&hunk));
    }

    #[test]
    fn truncated_first_file_is_reported() {
        let archive = stored_archive(b"a.txt", b"0123456789", 10);
        let mut whole = dos_program(1636, b"LHA's SFX 2.13S");
        whole.extend_from_slice(&archive[..archive.len() - 5]);
        assert!(is_lha_self_extractor(&whole));
        let container = open(&whole);
        assert!(container.entries.is_empty());
        assert!(container.skipped_entries().unwrap().contains("incomplete"));
    }

    #[cfg(feature = "dos")]
    mod parts {
        use super::*;

        fn read(parts: &[Vec<u8>], first: &str) -> (LhaContainer, Vec<String>) {
            let (base, _, width) = part_name(first).unwrap();
            LhaContainer::from_parts(&parts[0], "set".into(), 1, first, &|name| {
                let (other, number, w) = part_name(name).unwrap();
                assert_eq!((other, w.max(width)), (base, w));
                parts.get(number - 1).cloned()
            })
            .unwrap()
        }

        fn sample() -> Vec<u8> {
            let mut one = stored_archive(b"a.bin", &[0xA5; 90], 90);
            one.pop();
            let two = stored_archive(b"b.bin", &[0x5A; 70], 70);
            [&dos_program(1636, b"LHA's SFX 2.13L")[..], &one, &two].concat()
        }

        #[test]
        fn cut_anywhere() {
            let whole = sample();
            for size in [1700, 1753, 1760, 1800, whole.len() - 1] {
                let mut parts = vec![whole[..size].to_vec()];
                parts.extend(whole[size..].chunks(40).map(<[u8]>::to_vec));
                let (container, names) = read(&parts, "SET.1");
                assert_eq!(paths(&container), ["a.bin", "b.bin"], "{size}");
                assert!(container.skipped_entries().is_none());
                assert_eq!(names.len(), parts.len() - 1, "{size}");
                assert_eq!(names[0], "SET.2");
            }
            let parts = [whole[..1700].to_vec(), whole[1700..].to_vec()];
            assert_eq!(read(&parts, "SET.001").1, ["SET.002"]);
        }

        #[test]
        fn unrelated_or_missing_parts_are_left_alone() {
            let whole = sample();
            // Complete: nothing else is asked for.
            let (container, names) = read(&[whole.clone(), vec![0xFF; 50]], "SET.1");
            assert_eq!((container.entries.len(), names.len()), (2, 0));
            // Cut, but the next file does not end the archive.
            for next in [vec![], vec![0xFF; 20], vec![0; 200], vec![0xFF; 200]] {
                let mut next = next;
                next.extend_from_slice(b"text");
                let (container, names) = read(&[whole[..1800].to_vec(), next], "SET.1");
                assert_eq!(paths(&container), ["a.bin"]);
                assert!(container.skipped_entries().unwrap().contains("incomplete"));
                assert!(names.is_empty());
            }
        }

        #[test]
        fn names() {
            assert!(is_first_part("A.1") && is_first_part("a.b.001"));
            for name in ["1", ".1", "a.2", "a.0001", "a.+1", "a.", "a.10"] {
                assert!(!is_first_part(name), "{name}");
            }
            let exists = |name: &str| name == "a.1" || name == "b.001";
            assert_eq!(volume_position("a.3", &[0x80], &exists), Some(2));
            assert_eq!(volume_position("b.012", &[0x80], &exists), Some(11));
            assert_eq!(volume_position("a.3", b"text", &exists), None);
            assert_eq!(volume_position("a.0", &[0x80], &exists), None);
            assert_eq!(volume_position("a.1", &[0x80], &exists), None);
            assert_eq!(volume_position("c.2", &[0x80], &exists), None);
        }
    }

    #[test]
    fn detection_needs_a_valid_header_at_the_start() {
        let archive = stored_archive(b"a.txt", b"data", 4);
        assert!(is_lha_archive(&archive));
        // The method identifier alone is not enough.
        let mut bad_sum = archive.clone();
        bad_sum[1] ^= 1;
        assert!(!is_lha_archive(&bad_sum));
        assert!(!is_lha_archive(b"xx-lh5-"));
        // Leading junk is not sniffed, but an explicit open finds the start.
        let prefixed = [&[0x55; 300][..], &archive].concat();
        assert!(!is_lha_archive(&prefixed));
        let container = LhaContainer::from_bytes(&prefixed, "a.exe".into(), 0).unwrap();
        assert_eq!(container.entries[0].data, b"data");
        assert_eq!(container.skipped_entries(), None);
    }

    #[test]
    fn failed_entry_does_not_use_up_the_allowance() {
        // Claims far more than it can deliver and fails in its first table.
        let mut archive = entry(b"-lh5-", b"BAD.BIN", &[0xFF; 40], 60_000, 0);
        archive.extend_from_slice(&stored_archive(b"GOOD.TXT", b"good", 4));
        let container = open(&archive);
        assert_eq!(paths(&container), ["GOOD.TXT"]);
        let message = container.skipped_entries().unwrap();
        assert!(message.contains("1 unreadable entries"), "{message}");
        assert!(message.contains("BAD.BIN"), "{message}");
        assert!(message.contains("corrupt"), "{message}");

        // The same with a claim above the allowance: refused, not charged.
        let mut archive = entry(b"-lh5-", b"BAD.BIN", &[0xFF; 40], (16 << 20) + 1, 0);
        archive.extend_from_slice(&stored_archive(b"GOOD.TXT", b"good", 4));
        let container = open(&archive);
        assert_eq!(paths(&container), ["GOOD.TXT"]);
        let message = container.skipped_entries().unwrap();
        assert!(message.contains("output limit"), "{message}");
    }

    #[test]
    fn allowance_follows_the_archive_length_above_the_floor() {
        // A blank disk image: 39 bytes that unpack to just under 16 MiB.
        let mut blank = run_entry(b"B", 1, 0xFFFF * 256, b' ');
        blank.push(0);
        assert!(blank.len() < 40);
        let container = open(&blank);
        assert_eq!(container.entries[0].data.len(), 0xFFFF * 256);
        assert_eq!(container.skipped_entries(), None);

        // 46 bytes that would unpack to twice that.
        let mut bomb = run_entry(b"B", 2, 2 * 0xFFFF * 256, b' ');
        bomb.push(0);
        assert!(bomb.len() < 48);
        let container = open(&bomb);
        assert!(container.entries.is_empty());
        let message = container.skipped_entries().unwrap();
        assert!(message.contains("output limit"), "{message}");

        // Bytes behind the end marker and in front of the archive are not
        // part of it and buy nothing.
        let padded = [&[0x55; 4096][..], &bomb, &[0x55; 1 << 20]].concat();
        assert!(open(&padded).entries.is_empty());

        // What fits is delivered.
        let mut small = run_entry(b"S", 1, 32 * 1024, b' ');
        small.push(0);
        assert_eq!(open(&small).entries[0].data, vec![b' '; 32 * 1024]);
    }

    #[test]
    fn allowance_covers_all_entries_together() {
        // 64 entries of 600,000 bytes each from seven packed bytes.
        const EACH: u32 = 600_000;
        let mut archive = Vec::new();
        for index in 0..64u8 {
            archive.extend_from_slice(&run_entry(&[b'A' + index], 1, EACH, b' '));
        }
        archive.push(0);
        let allowance = ((archive.len() as u64 - 1) * BUDGET_RATIO).max(BUDGET_FLOOR);
        let container = open(&archive);
        let total: u64 = container.entries.iter().map(|e| e.data.len() as u64).sum();
        assert!(total <= allowance, "{total}");
        assert_eq!(total, allowance / u64::from(EACH) * u64::from(EACH));
        let skipped = 64 - container.entries.len();
        assert!(skipped > 0);
        let message = container.skipped_entries().unwrap();
        assert!(
            message.contains(&format!("{skipped} unreadable entries")),
            "{message}"
        );

        // Entries that decode in full and fail their CRC use it up as well:
        // the work is bounded even when nothing is delivered. Each takes
        // two passes (the zero-window retry).
        let mut archive = Vec::new();
        for index in 0..64u8 {
            let mut bad = run_entry(&[b'A' + index], 1, EACH, b' ');
            let crc_at = bad.len() - 7 - 2;
            bad[crc_at] ^= 0x55;
            bad[1] = bad[1]
                .wrapping_add(bad[crc_at])
                .wrapping_sub(bad[crc_at] ^ 0x55);
            archive.extend_from_slice(&bad);
        }
        archive.extend_from_slice(&stored_archive(b"last.txt", b"four", 4));
        let container = open(&archive);
        // The stored entry needs four bytes of what is left.
        assert_eq!(paths(&container), ["last.txt"]);
        let message = container.skipped_entries().unwrap();
        assert!(message.contains("64 unreadable entries"), "{message}");
    }

    #[test]
    fn zero_window_retry_delivers_without_a_diagnostic() {
        let mut archive = run_entry(b"Z", 1, 600, 0);
        archive.push(0);
        let container = open(&archive);
        assert_eq!(container.entries[0].data, vec![0; 600]);
        assert_eq!(container.skipped_entries(), None);
    }

    #[test]
    fn c1_characters_stay_distinct() {
        let mut archive = entry(b"-lh0-", b"\x81.TXT", b"one", 3, crc16_arc(b"one"));
        archive.extend_from_slice(&stored_archive(b"\x82.TXT", b"two", 3));
        let container = open(&archive);
        assert_eq!(paths(&container), ["%81.TXT", "%82.TXT"]);
        let mut visited = Vec::new();
        container
            .visit(&mut |entry| {
                visited.push((entry.path.to_string(), entry.data.to_vec()));
                Ok(true)
            })
            .unwrap();
        assert_eq!(
            visited,
            [
                ("a.lha/%81.TXT".to_string(), b"one".to_vec()),
                ("a.lha/%82.TXT".to_string(), b"two".to_vec()),
            ]
        );
        assert_eq!(container.get_file("%82.txt"), Some(&b"two"[..]));
        // Well-formed UTF-8 and ISO 8859-1 letters are left alone.
        assert_eq!(
            escape_c1("d\u{e9}j\u{e0}/\u{a0}x"),
            "d\u{e9}j\u{e0}/\u{a0}x"
        );
        assert_eq!(escape_c1("\u{80}\u{9f}\u{7f}"), "%80%9F\u{7f}");
    }
}
