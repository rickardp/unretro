use super::*;
use crate::formats::common::crc32::crc32;

// Blocks worked through in `docs/cab/compression.md`.
const SHORT_STORED: &str = "\
    43 4B 01 33 00 5C 0D 0A 5C 48 31 42 5C 4C 25 2D 31 32 33 34 35 58 \
    40 50 4A 4C 20 45 4E 54 45 52 20 4C 41 4E 47 55 41 47 45 3D 50 4F \
    53 54 53 43 52 49 50 54 5C 30 0D 0A";
const FIXED: &str = "\
    43 4B B3 72 4A 2C 4E 55 28 4A 2C 2E 4E 2D 29 2D D0 CB C8 29 E0 E5 \
    B2 0A C9 2C C9 49 55 08 4A CD CD 2F 49 55 70 4C 4E 4E 2D 2E 56 08 \
    06 C9 2B 78 A4 82 15 78 E6 A5 A4 56 E0 54 60 8B 6C 1C 00";
const QUANTUM: &str = "\
    D6 06 69 0B CB 47 F0 2C 2A 3A 8F 2C AB BB 3C B9 33 01 8B D8 58 4B \
    7B 01 BA 6F 6D 51 6E 3A C3 67 42 4B EB 02 36 43 D6 66 56 CA 9E 72 \
    CC 30 00 00";
const LZX_VERBATIM: &str = "\
    00 10 22 01 00 00 00 00 00 00 20 00 07 01 FD DA DF F7 00 A8 00 00 \
    00 00 00 00 00 04 37 43 FF FF 00 D8 00 00 00 00 00 00 10 01 8C 85 \
    EF FB 90 BE 00 DE";
const LZX_ALIGNED: &str = "\
    00 80 32 00 00 30 30 00 01 00 00 00 01 00 00 00 01 00 00 00 61 62 \
    63 00 00 40 24 04 00 02 00 00 00 00 00 00 40 00 62 00 29 76 BE 4F \
    F7 7D 83 C1 00 20 00 00 00 00 00 02 20 02 FE 91 53 03 FF FF 80 FC \
    00 00 00 00 00 00 02 00 07 02 FF FF E4 FE AC 68 35 F1 30 7D 7E 43";
const LZX_RAW: &str = "\
    5B 80 80 8D 00 30 C0 01 01 00 00 00 01 00 00 00 01 00 00 00 63 63 \
    63 20 75 74 69 6C 69 74 79 20 33 32 62 69 74 20 69 6E 73 74 61 6C \
    6C 2E 0D 0A";

fn hex(text: &str) -> Vec<u8> {
    text.split_whitespace()
        .map(|byte| u8::from_str_radix(byte, 16).unwrap())
        .collect()
}

const DATE: u16 = (24 << 9) | (2 << 5) | 29;
const TIME: u16 = (12 << 11) | (34 << 5) | 28;

#[derive(Clone)]
struct Part {
    packed: Vec<u8>,
    size: usize,
    // Stored in place of the right one.
    checksum: Option<u32>,
}

fn block(packed: &[u8], size: usize) -> Part {
    Part {
        packed: packed.to_vec(),
        size,
        checksum: None,
    }
}

fn stored(data: &[u8]) -> Part {
    block(data, data.len())
}

#[derive(Clone, Default)]
struct Builder {
    // Type, blocks and stored count of blocks if not their number.
    folders: Vec<(u16, Vec<Part>, Option<u16>)>,
    // Name, size, offset, folder and attributes.
    files: Vec<(Vec<u8>, usize, usize, u16, u16)>,
    index: u16,
    previous: Option<&'static str>,
    next: Option<&'static str>,
    reserve: Option<(u16, u8, u8)>,
}

impl Builder {
    fn folder(mut self, kind: u16, blocks: &[Part]) -> Self {
        self.folders.push((kind, blocks.to_vec(), None));
        self
    }

    fn file(mut self, name: &str, size: usize, offset: usize, folder: u16) -> Self {
        self.files
            .push((name.as_bytes().to_vec(), size, offset, folder, 0));
        self
    }

    fn at(
        mut self,
        index: u16,
        previous: Option<&'static str>,
        next: Option<&'static str>,
    ) -> Self {
        self.index = index;
        self.previous = previous;
        self.next = next;
        self
    }

    fn build(&self) -> Vec<u8> {
        let flags = u16::from(self.previous.is_some())
            | (u16::from(self.next.is_some()) << 1)
            | (u16::from(self.reserve.is_some()) << 2);
        let (header, folder, data) = self.reserve.unwrap_or_default();
        let mut optional = Vec::new();
        if self.reserve.is_some() {
            optional.extend_from_slice(&header.to_le_bytes());
            optional.extend_from_slice(&[folder, data]);
            optional.resize(4 + usize::from(header), 0);
        }
        for name in [self.previous, self.next].into_iter().flatten() {
            optional.extend_from_slice(name.as_bytes());
            optional.extend_from_slice(b"\0label\0");
        }
        let mut files = Vec::new();
        for (name, size, offset, folder, attributes) in &self.files {
            files.extend_from_slice(&(*size as u32).to_le_bytes());
            files.extend_from_slice(&(*offset as u32).to_le_bytes());
            for field in [*folder, DATE, TIME, *attributes] {
                files.extend_from_slice(&field.to_le_bytes());
            }
            files.extend_from_slice(name);
            files.push(0);
        }

        let files_at = 36 + optional.len() + self.folders.len() * (8 + usize::from(folder));
        let mut table = Vec::new();
        let mut blocks = Vec::new();
        for (kind, parts, count) in &self.folders {
            let start = files_at + files.len() + blocks.len();
            table.extend_from_slice(&(start as u32).to_le_bytes());
            table.extend_from_slice(&count.unwrap_or(parts.len() as u16).to_le_bytes());
            table.extend_from_slice(&kind.to_le_bytes());
            table.resize(table.len() + usize::from(folder), 0);
            for part in parts {
                let mut sizes = (part.packed.len() as u16).to_le_bytes().to_vec();
                sizes.extend_from_slice(&(part.size as u16).to_le_bytes());
                sizes.resize(4 + usize::from(data), 0);
                let sum = folder::checksum(folder::checksum(0, &part.packed), &sizes);
                blocks.extend_from_slice(&part.checksum.unwrap_or(sum).to_le_bytes());
                blocks.extend_from_slice(&sizes);
                blocks.extend_from_slice(&part.packed);
            }
        }

        let mut out = b"MSCF".to_vec();
        for field in [0, files_at + files.len() + blocks.len(), 0, files_at, 0] {
            out.extend_from_slice(&(field as u32).to_le_bytes());
        }
        out.extend_from_slice(&[3, 1]);
        for field in [
            self.folders.len() as u16,
            self.files.len() as u16,
            flags,
            7,
            self.index,
        ] {
            out.extend_from_slice(&field.to_le_bytes());
        }
        for piece in [optional, table, files, blocks] {
            out.extend_from_slice(&piece);
        }
        out
    }
}

type Files = Vec<(&'static str, Vec<u8>)>;

fn open_beside(data: &[u8], name: &str, files: &Files) -> Result<CabContainer> {
    CabContainer::from_bytes_with_siblings(data, "c".to_string(), 8, name, &|wanted| {
        files
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(wanted))
            .map(|(_, data)| data.clone())
    })
}

fn open(data: &[u8]) -> Result<CabContainer> {
    open_beside(data, "test.cab", &Vec::new())
}

fn members(container: &CabContainer) -> Vec<(String, Vec<u8>)> {
    let mut found = Vec::new();
    container
        .visit(&mut |entry| {
            let path = entry.path.strip_prefix("c/").unwrap();
            found.push((path.to_string(), entry.data.to_vec()));
            Ok(true)
        })
        .unwrap();
    found
}

fn paths(container: &CabContainer) -> Vec<String> {
    members(container)
        .into_iter()
        .map(|(path, _)| path)
        .collect()
}

fn pattern(len: usize, seed: u8) -> Vec<u8> {
    (0..len)
        .map(|at| (at as u8).wrapping_mul(31).wrapping_add((at >> 8) as u8) ^ seed)
        .collect()
}

// =============================================================================
// Decoders
// =============================================================================

// Type, block, size and CRC-32 of the output.
fn vectors() -> [(u16, Vec<u8>, usize, u32); 6] {
    [
        (1, hex(SHORT_STORED), 51, 0x5BE7_DBA3),
        (1, hex(FIXED), 97, 0x1A78_608A),
        (0x1222, hex(QUANTUM), 59, 0xE4CF_865D),
        (0x0F03, hex(LZX_VERBATIM), 18, 0xDC26_C004),
        (0x1003, hex(LZX_ALIGNED), 36, 0x4985_555A),
        (0x1503, hex(LZX_RAW), 28, 0x26A6_B112),
    ]
}

#[test]
fn documented_blocks_decode() {
    for (kind, packed, size, crc) in vectors() {
        let mut decoder = Method::from_kind(kind).unwrap().decoder();
        let mut out = Vec::new();
        decoder.block(&packed, size, &mut out).unwrap();
        assert_eq!((out.len(), crc32(&out)), (size, crc), "{kind:#x}");
    }
}

#[test]
fn damaged_blocks_never_panic() {
    for (kind, packed, size, _) in vectors() {
        let method = Method::from_kind(kind).unwrap();
        let run = |packed: &[u8], size: usize| {
            let mut out = Vec::new();
            let result = method.decoder().block(packed, size, &mut out);
            assert!(result.is_err() || out.len() == size);
            result
        };
        for len in 0..packed.len() {
            let _ = run(&packed[..len], size);
        }
        assert!(run(&packed[..packed.len() / 2], size).is_err());
        for at in 0..packed.len() {
            for flip in [0x01, 0x10, 0x80, 0xFF] {
                let mut changed = packed.clone();
                changed[at] ^= flip;
                let _ = run(&changed, size);
                let _ = run(&changed, 32768);
            }
        }
    }
}

#[test]
fn compression_types_are_checked() {
    assert_eq!(Method::from_kind(0xFFF0), Ok(Method::Stored));
    assert_eq!(Method::from_kind(0xFFF1), Ok(Method::Mszip));
    assert_eq!(Method::from_kind(0x1572), Ok(Method::Quantum(21)));
    assert_eq!(Method::from_kind(0x0F03), Ok(Method::Lzx(15)));
    for damaged in [0x0902, 0x1602, 0x0E03, 0x1603, 0x3503] {
        assert_eq!(Method::from_kind(damaged), Err(Reason::Damaged));
    }
    assert_eq!(Method::from_kind(4), Err(Reason::Unsupported));
}

// An uncompressed LZX block, without its pad byte. `flag` for the bit ahead
// of the first block of a folder.
fn raw_lzx(data: &[u8], flag: bool) -> Vec<u8> {
    let bits = (3u32 << 24) | data.len() as u32;
    let bits = if flag { bits << 4 } else { bits << 5 };
    let mut out = ((bits >> 16) as u16).to_le_bytes().to_vec();
    out.extend_from_slice(&(bits as u16).to_le_bytes());
    for _ in 0..3 {
        out.extend_from_slice(&1u32.to_le_bytes());
    }
    out.extend_from_slice(data);
    out
}

#[test]
fn lzx_pad_byte_may_open_the_next_frame() {
    let data = pattern(32768 + 5, 9);
    let mut first = raw_lzx(&data[..1], true);
    first.push(0);
    first.extend_from_slice(&raw_lzx(&data[1..32768], false));
    let last = raw_lzx(&data[32768..], false);

    for pad_first in [true, false] {
        let mut frames = [first.clone(), last.clone()];
        if pad_first {
            frames[0].push(0);
        } else {
            frames[1].insert(0, 0);
        }
        let mut decoder = Method::Lzx(15).decoder();
        let mut out = Vec::new();
        decoder.block(&frames[0], 32768, &mut out).unwrap();
        decoder.block(&frames[1], 5, &mut out).unwrap();
        assert!(out == data);
        // Nothing may follow a short frame.
        assert!(decoder.block(&raw_lzx(b"a", false), 1, &mut out).is_err());
    }
}

#[test]
fn lzx_translates_calls_up_to_the_last_ten_bytes() {
    // The flag and a size of 1000, then an uncompressed block.
    let mut data = vec![0x90u8; 40];
    data[5..10].copy_from_slice(&[0xE8, 105, 0, 0, 0]);
    data[12..17].copy_from_slice(&[0xE8, 0xF8, 0xFF, 0xFF, 0xFF]);
    data[20..25].copy_from_slice(&[0xE8, 0, 0, 1, 0]);
    data[30..35].copy_from_slice(&[0xE8, 105, 0, 0, 0]);
    let bits = (1u64 << 63) | (1000u64 << 31) | (3u64 << 28) | (40u64 << 4);
    let mut packed = Vec::new();
    for word in 0..4 {
        packed.extend_from_slice(&((bits >> (48 - 16 * word)) as u16).to_le_bytes());
    }
    packed.extend_from_slice(&[1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0]);
    packed.extend_from_slice(&data);

    let mut out = Vec::new();
    Method::Lzx(15)
        .decoder()
        .block(&packed, 40, &mut out)
        .unwrap();
    data[6] = 100;
    data[13..17].copy_from_slice(&992i32.to_le_bytes());
    assert_eq!(out, data);
}

#[test]
fn mszip_blocks_share_their_history() {
    // Fixed codes: a match of length 3 at distance 4, end of block.
    let mut decoder = Method::Mszip.decoder();
    let mut out = Vec::new();
    decoder.block(b"CK\x01\x04\x00wxyz", 4, &mut out).unwrap();
    decoder.block(b"CK\x03\x62\x00", 3, &mut out).unwrap();
    assert_eq!(out, b"wxyzwxy");
    assert!(decoder.block(b"KC\x03\x62\x00", 3, &mut out).is_err());
}

// =============================================================================
// Listings
// =============================================================================

#[test]
fn documented_checksums_match() {
    for (packed, sizes, expected) in [
        (hex(FIXED), [63, 0, 97, 0], 0x4DA7_E1C8),
        (hex(LZX_RAW), [48, 0, 28, 0], 0x8148_9B4D),
        (vec![0x31], [1, 0, 1, 0], 0x0001_0030),
    ] {
        let sum = folder::checksum(folder::checksum(0, &packed), &sizes);
        assert_eq!(sum, expected);
    }
}

#[test]
fn members_of_every_method_are_listed() {
    let mut builder = Builder {
        reserve: Some((20, 3, 5)),
        ..Builder::default()
    };
    for (at, (kind, packed, size, _)) in vectors().into_iter().enumerate() {
        builder = builder.folder(kind, &[block(&packed, size)]).file(
            &format!("dir\\{at}"),
            size,
            0,
            at as u16,
        );
    }
    let data = builder.build();
    assert!(is_cab_archive(&data));
    let container = open(&data).unwrap();
    let mut seen = Vec::new();
    container
        .visit(&mut |entry| {
            let metadata = entry.metadata.unwrap();
            assert_eq!(metadata.modified, Timestamp::from_dos(DATE, TIME));
            seen.push((
                entry.path.to_string(),
                crc32(entry.data),
                metadata.compression_method.clone().unwrap(),
            ));
            Ok(true)
        })
        .unwrap();
    let methods = ["mszip", "mszip", "quantum:18", "lzx:15", "lzx:16", "lzx:21"];
    for (at, (_, _, _, crc)) in vectors().into_iter().enumerate() {
        assert_eq!(
            seen[at],
            (format!("c/dir/{at}"), crc, methods[at].to_string())
        );
    }
    assert_eq!(container.skipped_entries(), None);

    let mut stops = 0;
    container
        .visit(&mut |_| {
            stops += 1;
            Ok(false)
        })
        .unwrap();
    assert_eq!(stops, 1);
}

#[test]
fn dos_attributes_leave_out_the_cabinet_bits() {
    let mut builder = Builder::default().folder(0, &[]);
    for (name, attributes) in [("plain", 0), ("all", 0xe7)] {
        builder.files.push((name.into(), 0, 0, 0, attributes));
    }
    let mut seen = Vec::new();
    open(&builder.build())
        .unwrap()
        .visit(&mut |entry| {
            seen.push(entry.metadata.unwrap().dos_attributes);
            Ok(true)
        })
        .unwrap();
    assert_eq!(seen, [Some(0), Some(0x27)]);
}

#[test]
fn names_are_decoded_and_made_harmless() {
    let names: [(&[u8], u16, &str); 10] = [
        (b"a\\b/c", 0, "a/b/c"),
        (b"\x80\xE4\x9F", 0, "€äŸ"),
        ("Ü\\€.txt".as_bytes(), 0x80, "Ü/€.txt"),
        // U+10400 as itself and as a pair of surrogates.
        (b"\xF0\x90\x90\x80", 0x80, "\u{10400}"),
        (b"\xED\xA0\x81\xED\xB0\x80", 0x80, "\u{10400}"),
        (b"a\xED\xB0\x80b\xFF", 0x80, "a\u{FFFD}b\u{FFFD}"),
        (b"\xED\xA0\x81", 0x80, "\u{FFFD}"),
        (b"\\\\server\\x", 0, "server/x"),
        (b"..\\..\\C:\\x", 0, "_/_/C_/x"),
        (b"\\", 0, "_"),
    ];
    let mut builder = Builder::default().folder(0, &[]);
    for (name, attributes, _) in names {
        builder.files.push((name.to_vec(), 0, 0, 0, attributes));
    }
    let expected: Vec<_> = names.iter().map(|(.., path)| path.to_string()).collect();
    assert_eq!(paths(&open(&builder.build()).unwrap()), expected);
}

#[test]
fn damage_stays_within_a_folder() {
    let data = pattern(3 * 32768, 1);
    let mut blocks: Vec<_> = data.chunks(32768).map(stored).collect();
    blocks[1].checksum = Some(1);
    let cabinet = Builder::default()
        .folder(0, &blocks)
        .folder(0, &[stored(b"other")])
        .folder(5, &[stored(b"method")])
        .file("late", 10, 70000, 0)
        .file("before", 1000, 0, 0)
        .file("across", 40000, 1000, 0)
        .file("empty", 0, 50000, 0)
        .file("other", 5, 0, 1)
        .file("beyond", 6, 0, 1)
        .file("nowhere", 6, 0, 9)
        .file("unknown", 6, 0, 2)
        .build();
    let container = open(&cabinet).unwrap();
    let found = members(&container);
    let names: Vec<_> = found.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(names, ["before", "empty", "other"]);
    assert_eq!(found[0].1, data[..1000]);
    let report = container.skipped_entries().unwrap();
    assert!(
        report.contains("'across' fails its checksum (and 3 more"),
        "{report}"
    );
    assert!(report.contains("belong to no folder: 1"), "{report}");
}

#[test]
fn a_block_without_a_checksum_is_accepted() {
    let mut part = stored(b"data");
    part.checksum = Some(0);
    let cabinet = Builder::default()
        .folder(0, &[part])
        .file("a", 4, 0, 0)
        .build();
    assert_eq!(members(&open(&cabinet).unwrap())[0].1, b"data");
}

#[test]
fn members_may_overlap() {
    let data = pattern(50000, 3);
    let blocks: Vec<_> = data.chunks(20000).map(stored).collect();
    let mut builder = Builder::default().folder(0, &blocks);
    let ranges = [(0, 50000), (0, 50000), (10, 1), (30000, 20000), (19999, 2)];
    for (at, (offset, size)) in ranges.into_iter().enumerate() {
        builder = builder.file(&at.to_string(), size, offset, 0);
    }
    let container = open(&builder.build()).unwrap();
    let found = members(&container);
    assert_eq!(found.len(), ranges.len());
    for (name, contents) in found {
        let (offset, size) = ranges[name.parse::<usize>().unwrap()];
        assert!(contents == data[offset..offset + size], "{name}");
    }
}

#[test]
fn shared_data_is_charged_for() {
    // 1000 members of 1 MiB each, all the same.
    let zeros = [0u8; 32768];
    let mut builder = Builder::default().folder(0, &vec![stored(&zeros); 32]);
    for at in 0..5000 {
        builder = builder.file(&at.to_string(), 1 << 20, 0, 0);
    }
    let container = open(&builder.build()).unwrap();
    let mut delivered = 0;
    container
        .visit(&mut |entry| {
            delivered += entry.data.len();
            Ok(true)
        })
        .unwrap();
    assert!(delivered <= 1200 << 20, "{delivered}");
    assert!(container.skipped_entries().unwrap().contains("budget"));
}

#[test]
fn folders_sharing_blocks_are_charged_for() {
    let mut builder = Builder::default().folder(0, &vec![stored(&[7; 1000]); 100]);
    for _ in 1..2000 {
        builder = builder.folder(0, &[]);
    }
    for folder in 0..2000 {
        builder = builder.file("a", 100_000, 0, folder);
    }
    let mut cabinet = builder.build();
    let first = cabinet[36..44].to_vec();
    for folder in 0..2000 {
        cabinet[36 + folder * 8..][..8].copy_from_slice(&first);
    }
    let container = open(&cabinet).unwrap();
    assert!((1..10).contains(&members(&container).len()));
    assert!(container.skipped_entries().unwrap().contains("budget"));
}

#[test]
fn more_blocks_than_counted_are_read() {
    let data = pattern(3 * 32768 + 10, 5);
    let blocks: Vec<_> = data.chunks(32768).map(stored).collect();
    let mut builder = Builder::default()
        .folder(0, &blocks)
        .folder(0, &[stored(b"next")])
        .file("all", data.len(), 0, 0)
        .file("next", 4, 0, 1);
    builder.folders[0].2 = Some(2);
    let found = members(&open(&builder.build()).unwrap());
    assert!(found[0].1 == data);
    // The next folder is not part of this one.
    builder.files[0].1 += 4;
    assert_eq!(paths(&open(&builder.build()).unwrap()), ["next"]);
}

#[test]
fn truncated_and_altered_cabinets_never_panic() {
    let mut builder = Builder {
        reserve: Some((4, 1, 2)),
        ..Builder::default()
    }
    .at(1, Some("before.cab"), Some("after.cab"));
    for (at, (kind, packed, size, _)) in vectors().into_iter().enumerate() {
        builder =
            builder
                .folder(kind, &[block(&packed, size)])
                .file(&at.to_string(), size, 0, at as u16);
    }
    let cabinet = builder.build();
    let whole = members(&open(&cabinet).unwrap());
    assert_eq!(whole.len(), 6);

    for len in 0..cabinet.len() {
        let Ok(container) = open(&cabinet[..len]) else {
            continue;
        };
        let found = members(&container);
        assert!(found.iter().all(|member| whole.contains(member)), "{len}");
        assert!(container.skipped_entries().is_some(), "{len}");
    }
    for at in 0..cabinet.len() {
        for flip in [0x01, 0x80, 0xFF] {
            let mut changed = cabinet.clone();
            changed[at] ^= flip;
            let _ = is_cab_archive(&changed);
            if let Ok(container) = open_beside(&changed, "x", &vec![("after.cab", cabinet.clone())])
            {
                members(&container);
                container.skipped_entries();
            }
        }
    }
}

// =============================================================================
// Lookups
// =============================================================================

fn lookup_cabinet() -> (Vec<u8>, Vec<u8>) {
    let data = pattern(3 * 32768, 2);
    let mut blocks: Vec<_> = data.chunks(32768).map(stored).collect();
    blocks[2].checksum = Some(1);
    let cabinet = Builder::default()
        .folder(0, &blocks)
        .folder(0, &[stored(b"other")])
        .file("Dir\\Late.bin", 10, 40000, 0)
        .file("early", 5, 3, 0)
        .file("broken", 5, 70000, 0)
        .file("empty", 0, 70000, 0)
        .file("twice", 1, 0, 1)
        .file("TWICE", 1, 1, 1)
        .file("dir\\x.cue", 1, 2, 1)
        .build();
    (cabinet, data)
}

#[test]
fn members_are_found_by_name() {
    let (cabinet, data) = lookup_cabinet();
    let container = open(&cabinet).unwrap();
    let read = |path: &str| container.read_file(path).map(Cow::into_owned);
    assert_eq!(read("dir/late.BIN").unwrap(), data[40000..40010]);
    assert_eq!(read("early").unwrap(), data[3..8]);
    assert_eq!(read("Twice").unwrap(), b"o");
    assert_eq!(read("early").unwrap(), data[3..8]);
    assert_eq!(read("empty").unwrap(), b"");
    assert_eq!(read("broken"), None);
    assert!(container.has_file("BROKEN"));
    assert!(!container.has_file("dir"));

    assert!(container.replay_matches("dir/late.bin", b""));
    assert!(!container.replay_matches("twice", b""));
    assert!(!container.replay_matches("absent", b""));

    let track = |limit| container.read_cue_file("dir/x.cue", "LATE.BIN", limit);
    assert_eq!(track(10).unwrap()[..], data[40000..40010]);
    assert_eq!(track(9), None);
}

#[test]
fn lookups_share_a_budget() {
    let (cabinet, _) = lookup_cabinet();
    let container = open(&cabinet).unwrap();
    let whole = container.lookup_work.load(Ordering::Relaxed);
    assert_eq!(container.read_file("absent"), None);
    assert_eq!(container.lookup_work.load(Ordering::Relaxed), whole);

    container.read_file("early").unwrap();
    let decoded = container.lookup_work.load(Ordering::Relaxed);
    assert!(decoded + 64 < whole);
    // The folder is still there, damaged as it is.
    container.read_file("dir/late.bin").unwrap();
    container.read_file("broken");
    assert!(container.lookup_work.load(Ordering::Relaxed) + 4 > decoded);

    container.lookup_work.store(0, Ordering::Relaxed);
    assert_eq!(container.read_file("twice"), None);
}

// =============================================================================
// Sets
// =============================================================================

// Three cabinets. The middle one holds nothing but part of a split block.
fn set() -> (Files, Vec<(String, Vec<u8>)>) {
    let data = pattern(300, 7);
    let one = Builder::default()
        .folder(0, &[stored(b"alone")])
        .folder(0, &[stored(&data[..100]), block(&data[100..120], 0)])
        .file("alone", 5, 0, 0)
        .file("whole", 100, 0, 1)
        .file("split", 200, 100, 0xFFFE)
        .at(0, None, Some("TWO.CAB"));
    let two = Builder::default()
        .folder(0, &[block(&data[120..250], 0)])
        .file("split", 200, 100, 0xFFFF)
        .at(1, Some("one.cab"), Some("three.cab"));
    // Names the cabinet its first member began in, not the one before it.
    let three = Builder::default()
        .folder(0, &[block(&data[250..300], 200)])
        .folder(0, &[stored(b"last")])
        .file("split", 200, 100, 0xFFFD)
        .file("last", 4, 0, 1)
        .at(2, Some("one.cab"), None);
    let files = vec![
        ("one.cab", one.build()),
        ("two.cab", two.build()),
        ("three.cab", three.build()),
    ];
    let expected = [
        ("alone", b"alone".to_vec()),
        ("whole", data[..100].to_vec()),
        ("split", data[100..].to_vec()),
        ("last", b"last".to_vec()),
    ];
    (
        files,
        expected
            .map(|(name, data)| (name.to_string(), data))
            .to_vec(),
    )
}

#[test]
fn a_set_is_read_through_any_of_its_cabinets() {
    let (files, expected) = set();
    for (at, (name, data)) in files.iter().enumerate() {
        let container = open_beside(data, name, &files).unwrap();
        assert!(members(&container) == expected, "{name}");
        assert_eq!(container.skipped_entries(), None, "{name}");
        assert_eq!(container.consumed_siblings().len(), 2, "{name}");

        let has_file = |wanted: &str| files.iter().any(|(name, _)| *name == wanted);
        let position = volume_position(name, data, &has_file);
        assert_eq!(position, (at > 0).then_some(at));
        assert_eq!(volume_position(name, data, &|_| false), None);
    }
}

// Kept, since lookups would otherwise go through all members each time.
#[test]
fn folders_know_how_far_their_members_reach() {
    let (files, _) = set();
    let container = open_beside(&files[1].1, "two.cab", &files).unwrap();
    let needed: Vec<_> = container.folders.iter().map(|f| f.needed).collect();
    assert_eq!(needed, [5, 300, 4]);
}

#[test]
fn missing_cabinets_leave_out_only_what_needs_them() {
    let (files, expected) = set();
    let first = open(&files[0].1).unwrap();
    assert!(members(&first) == expected[..2]);
    let report = first.skipped_entries().unwrap();
    assert!(report.contains("'TWO.CAB' is not available"), "{report}");
    assert!(report.contains("'split' continues in a later"), "{report}");

    let last = open(&files[2].1).unwrap();
    assert!(members(&last) == expected[3..]);
    let report = last.skipped_entries().unwrap();
    assert!(report.contains("'split' starts in an earlier"), "{report}");

    // Without the middle one, the first is another matter.
    let gap = vec![files[0].clone(), files[2].clone()];
    let last = open_beside(&files[2].1, "three.cab", &gap).unwrap();
    assert!(members(&last) == expected[3..]);
    assert!(last.consumed_siblings().is_empty());
}

#[test]
fn stale_and_circular_names_end() {
    // Not continued: nothing is opened.
    let data = Builder::default()
        .folder(0, &[stored(b"a")])
        .file("a", 1, 0, 0)
        .at(0, Some("self.cab"), Some("self.cab"))
        .build();
    let container =
        CabContainer::from_bytes_with_siblings(&data, String::new(), 1, "self.cab", &|_| {
            panic!("opened another file")
        })
        .unwrap();
    assert_eq!(container.skipped_entries(), None);

    // Continued, but every name leads back to the same two files.
    let looped = |index, previous, next| {
        Builder::default()
            .folder(0, &[block(b"a", 0)])
            .file("a", 9, 0, 0xFFFF)
            .at(index, Some(previous), Some(next))
            .build()
    };
    let files = vec![
        ("a.cab", looped(3, "b.cab", "b.cab")),
        ("b.cab", looped(4, "a.cab", "a.cab")),
        ("own.cab", looped(5, "own.cab", "own.cab")),
    ];
    for (name, data) in &files {
        let container = open_beside(data, name, &files).unwrap();
        assert!(members(&container).is_empty());
        assert!(container.skipped_entries().is_some());
    }
}

#[test]
fn a_cabinet_of_another_set_is_not_joined() {
    let (mut files, expected) = set();
    files[1].1[32] = 99;
    let container = open_beside(&files[0].1, "one.cab", &files).unwrap();
    assert!(members(&container) == expected[..2]);
    assert!(container.consumed_siblings().is_empty());
}

// =============================================================================
// Cabinets inside programs
// =============================================================================

fn small(name: &str) -> Vec<u8> {
    Builder::default()
        .folder(0, &[stored(b"data")])
        .file(name, 4, 0, 0)
        .build()
}

fn dos_program() -> Vec<u8> {
    let mut stub = vec![0; 512];
    stub[..6].copy_from_slice(b"MZ\0\0\x01\0");
    // Programs that read cabinets contain the signature.
    stub[0x80..0x84].copy_from_slice(b"MSCF");
    stub
}

// With one section, from 512 to `end`.
fn windows_program(end: u32) -> Vec<u8> {
    let mut stub = dos_program();
    stub[0x3C] = 0x90;
    stub[0x90..0x98].copy_from_slice(b"PE\0\0\0\0\x01\0");
    stub[0x90 + 24 + 16..][..4].copy_from_slice(&(end - 512).to_le_bytes());
    stub[0x90 + 24 + 20..][..4].copy_from_slice(&512u32.to_le_bytes());
    stub
}

#[test]
fn cabinets_after_a_dos_program_are_found() {
    let mut data = dos_program();
    assert!(!is_cab_archive(&data));
    data.extend_from_slice(&small("a"));
    data.extend_from_slice(b"\0\0");
    data.extend_from_slice(&small("b"));
    data.extend_from_slice(b"trailer");
    assert!(is_cab_archive(&data));
    assert_eq!(paths(&open(&data).unwrap()), ["a", "b"]);
    // A cut one is only accepted at the start of a file.
    assert!(!is_cab_archive(&data[..512 + 60]));
    assert!(is_cab_archive(&data[512..512 + 60]));
}

#[test]
fn the_cabinets_of_a_program_share_no_other_file() {
    let part = |index, folder, data: &[u8], size| {
        Builder::default()
            .folder(0, &[block(data, size)])
            .file("a", 2, 0, folder)
            .at(index, (index > 0).then_some("x.exe"), Some("next.cab"))
            .build()
    };
    let mut data = dos_program();
    for _ in 0..50 {
        data.extend_from_slice(&part(0, 0xFFFE, b"a", 0));
    }
    let next = part(1, 0xFFFD, b"b", 2);
    let reads = AtomicUsize::new(0);
    let container = CabContainer::from_bytes_with_siblings(&data, "c".into(), 1, "x.exe", &|_| {
        reads.fetch_add(1, Ordering::Relaxed);
        Some(next.clone())
    })
    .unwrap();
    assert_eq!(reads.load(Ordering::Relaxed), 1);
    assert_eq!(container.cabinets.len(), 51);
    assert_eq!(container.consumed_siblings(), ["next.cab"]);
    assert_eq!(members(&container).len(), 1);
    let report = container.skipped_entries().unwrap();
    assert!(report.contains("33 more problems"), "{report}");
}

#[test]
fn the_cabinets_of_a_program_are_limited_in_number() {
    let mut data = dos_program();
    for _ in 0..=MAX_EMBEDDED {
        data.extend_from_slice(&small("a"));
    }
    let container = open(&data).unwrap();
    assert_eq!(container.cabinets.len(), MAX_EMBEDDED);
    let report = container.skipped_entries().unwrap();
    assert!(report.contains("only the first 1024"), "{report}");
    // Cabinets after a plain one are not looked at.
    assert_eq!(open(&data[512..]).unwrap().skipped_entries(), None);
}

#[test]
fn cabinets_in_a_section_are_found() {
    let mut data = windows_program(2048);
    data.resize(1000, 0x55);
    data.extend_from_slice(&small("a"));
    data.resize(2048, 0x55);
    assert!(is_cab_archive(&data));
    data.extend_from_slice(&small("b"));
    assert_eq!(paths(&open(&data).unwrap()), ["a", "b"]);
}

#[test]
fn other_self_extractors_are_left_alone() {
    // An archive after the program, with a cabinet stored in it.
    for mut data in [dos_program(), windows_program(512)] {
        data.extend_from_slice(b"PK\x03\x04");
        data.extend_from_slice(&[0; 60]);
        data.extend_from_slice(&small("a"));
        assert!(!is_cab_archive(&data));
    }
    let mut data = vec![0; 1000];
    data.extend_from_slice(&small("a"));
    assert!(!is_cab_archive(&data));
}

#[test]
fn resources_of_a_windows_3_program_are_searched() {
    let mut data = dos_program();
    data[0x3C] = 0x90;
    let header = &mut data[0x90..];
    header[..2].copy_from_slice(b"NE");
    header[0x24] = 0x40;
    header[0x26] = 0x60;
    // Alignment 16, then a type with one resource of 0x40 units at 0x40.
    header[0x40..0x50].copy_from_slice(&[4, 0, 10, 0x80, 1, 0, 0, 0, 0, 0, 0x40, 0, 0x40, 0, 0, 0]);
    data.resize(1100, 0x55);
    data.extend_from_slice(&small("a"));
    assert!(is_cab_archive(&data));
    data[0x90 + 0x4C] = 1;
    assert!(!is_cab_archive(&data));
}

#[test]
fn headers_are_checked() {
    let good = small("a");
    for (at, value) in [
        (0, b'm'),
        (24, 4),
        (25, 2),
        (26, 0),
        (28, 0),
        (16, 10),
        (8, 20),
    ] {
        let mut bad = good.clone();
        bad[at] = value;
        assert!(!is_cab_archive(&bad), "{at}");
        assert!(open(&bad).is_err(), "{at}");
    }
    assert!(matches!(
        CabContainer::from_bytes_with_siblings(&good, String::new(), 0, "a", &|_| None),
        Err(Error::MaxDepthExceeded)
    ));
}
