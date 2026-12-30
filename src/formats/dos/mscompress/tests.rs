use super::*;
use crate::compat::{ToString, vec};

// Vectors of `docs/mscompress/README.md`, section 8.
const TICK: &[u8] = b"     tick tock tick tock";
const SZDD_A: &str = "53 5A 44 44 88 F0 27 33 41 74 18 00 00 00 \
    FE ED F2 74 69 63 6B 20 74 6F 00 F7 F1 F6 F5";
const SZDD_B: &str = "53 5A 44 44 88 F0 27 33 42 00 18 00 00 00 \
    FE EB F2 74 69 63 6B 20 74 6F 00 F5 F1 F4 F5";
const SZ_WHOLE: &str = "53 5A 20 88 F0 27 33 D1 18 00 00 00 \
    FE EB F2 74 69 63 6B 20 74 6F 00 F5 F1 F4 F5";
const KWAJ_STORED: &str = "4B 57 41 4A 88 F0 27 D1 00 00 12 00 01 00 03 00 00 00 61 62 63";
const KWAJ_XOR: &str = "4B 57 41 4A 88 F0 27 D1 01 00 0E 00 00 00 9E 9D 9C";
const KWAJ_LZSS: &str = "4B 57 41 4A 88 F0 27 D1 02 00 17 00 18 00 \
    54 49 43 4B 00 54 58 54 00 FE EB F2 74 69 63 6B 20 74 6F 00 F5 F1 F4 F5";
const KWAJ_LZH: &str = "4B 57 41 4A 88 F0 27 D1 03 00 0E 00 00 00 \
    00 00 00 30 03 03 3A 34 B1 B5 90 3A 37 90 02 B0 05 7F";
const KWAJ_MSZIP: &str = "4B 57 41 4A 88 F0 27 D1 04 00 0E 00 00 00 \
    12 00 43 4B 53 50 00 82 92 CC E4 6C 85 92 7C 10 01 63 01 00 00 00";

const ALL: [&str; 8] = [
    SZDD_A,
    SZDD_B,
    SZ_WHOLE,
    KWAJ_STORED,
    KWAJ_XOR,
    KWAJ_LZSS,
    KWAJ_LZH,
    KWAJ_MSZIP,
];

fn hex(text: &str) -> Vec<u8> {
    text.split_whitespace()
        .map(|byte| u8::from_str_radix(byte, 16).unwrap())
        .collect()
}

fn open(data: &[u8], name: &str) -> MsCompressContainer {
    MsCompressContainer::from_bytes_with_siblings(data, "p".into(), 1, name, &|_| None).unwrap()
}

// Path, method and data of the file, or why it was left out.
fn unpack(data: &[u8], name: &str) -> core::result::Result<(String, String, Vec<u8>), String> {
    contents(&open(data, name))
}

fn contents(
    container: &MsCompressContainer,
) -> core::result::Result<(String, String, Vec<u8>), String> {
    let mut found = Vec::new();
    container
        .visit(&mut |entry| {
            let method = entry.metadata.unwrap().compression_method.clone().unwrap();
            found.push((entry.path.to_string(), method, entry.data.to_vec()));
            Ok(true)
        })
        .unwrap();
    assert_eq!(container.info().entry_count, Some(found.len()));
    match container.skipped_entries() {
        Some(why) => {
            assert!(found.is_empty());
            Err(why)
        }
        None => {
            assert_eq!(found.len(), 1);
            Ok(found.remove(0))
        }
    }
}

fn name_of(data: &[u8], outer: &str) -> String {
    Header::read(data).unwrap().inner_name(outer)
}

fn kwaj(method: u8, flags: u8, extensions: &[u8], data: &[u8]) -> Vec<u8> {
    let start = KWAJ_HEADER + extensions.len();
    let mut file = KWAJ.to_vec();
    file.extend([method, 0, start as u8, 0, flags, 0]);
    file.extend(extensions);
    file.extend(data);
    file
}

#[test]
fn vectors_decode() {
    for (vector, name, path, method, data) in [
        (SZDD_A, "TICK.TX_", "p/TICK.TXT", "lzss", TICK),
        (SZDD_B, "tick.tx_", "p/tick.tx", "lzss", TICK),
        (SZ_WHOLE, "TICK.TX$", "p/TICK.TX", "lzss", TICK),
        (KWAJ_STORED, "abc", "p/abc", "stored", b"abc"),
        (KWAJ_XOR, "abc._", "p/abc", "xor", b"abc"),
        (KWAJ_LZSS, "x.xx_", "p/TICK.TXT", "lzss", TICK),
        (KWAJ_LZH, "t.tx_", "p/t.tx", "lz+huffman", TICK),
        (KWAJ_MSZIP, "t.tx_", "p/t.tx", "mszip", TICK),
    ] {
        let file = hex(vector);
        assert!(is_mscompress_file(&file));
        let expected = (path.to_string(), method.to_string(), data.to_vec());
        assert_eq!(unpack(&file, name), Ok(expected), "{vector}");
    }
}

#[test]
fn siblings_are_found_by_name() {
    let container = open(&hex(SZDD_A), "TICK.TX_");
    assert_eq!(container.get_file("tick.txt"), Some(TICK));
    assert!(container.has_file("TICK.TXT"));
    assert_eq!(container.read_file("TICK.TXT").as_deref(), Some(TICK));
    assert!(!container.has_file("TICK.TX_"));
}

#[test]
fn depth_is_checked() {
    let file = hex(SZDD_A);
    let opened =
        MsCompressContainer::from_bytes_with_siblings(&file, "p".into(), 0, "x", &|_| None);
    assert!(matches!(opened, Err(Error::MaxDepthExceeded)));
}

#[test]
fn missing_character_takes_the_case_of_the_name() {
    let mut file = hex(SZDD_A);
    for (missing, outer, name) in [
        (b't', "A.TX_", "A.TXT"),
        (b'T', "a.tx_", "a.txt"),
        (b'l', "Setup.dl_", "Setup.dll"),
        (b'l', "SETUP.DL$", "SETUP.DLL"),
        (b'6', "vfat.38_", "vfat.386"),
        (b'x', "12.3_", "12.3x"),
        (b't', "readme.txt", "readme.txt"),
        (0, "readme.txt", "readme.txt"),
        (0, "readme.tx_", "readme.tx"),
        (0, "README._", "README"),
        (0, "_", "_"),
        (b'/', "a.b_", "a.b_"),
        (0xE9, "CAF_", "CAF\u{C9}"),
        (0x07, "a.b_", "a.b"),
        (b'.', "._", "_"),
    ] {
        file[9] = missing;
        assert_eq!(name_of(&file, outer), name, "{missing} {outer}");
    }
}

#[test]
fn kwaj_names_take_what_is_missing_from_the_outer_one() {
    for (flags, extensions, outer, name) in [
        (8, &b"MSD\0"[..], "MSD.EX$", "MSD.EX"),
        (8, b"RAMDRIVE\0", "x", "RAMDRIVE"),
        (16, b"EXE\0", "msd.ex_", "msd.EXE"),
        (24, b"a\0b\0", "msd.ex_", "a.b"),
        (24, b"\0\0", "msd.ex_", "msd.ex"),
        (24, b"..\0\0", "msd", "__"),
        (24, b"a/b\0c:\\\0", "msd", "a_b.c__"),
        // Not terminated where it has to be.
        (8, b"RAMDRIVES\0", "msd.ex_", "msd.ex"),
        (16, b"EXEC\0", "msd.ex_", "msd.ex"),
        (8, b"MSD", "msd.ex_", "msd.ex"),
        (15, b"\0\0\0\0\0\0\x03\0abcA\0", "msd.ex_", "A.ex"),
        // Longer than the header.
        (12, b"\xFF\xFFabcA\0", "msd.ex_", "msd.ex"),
    ] {
        let file = kwaj(0, flags, extensions, b"");
        assert_eq!(name_of(&file, outer), name, "{extensions:?}");
    }
}

#[test]
fn foreign_data_is_not_detected() {
    for vector in ALL {
        let file = hex(vector);
        for byte in 0..7 {
            let mut other = file.clone();
            other[byte] ^= 1;
            assert!(!is_mscompress_file(&other));
        }
        let header = Header::read(&file).unwrap().start;
        for len in 0..header {
            assert!(!is_mscompress_file(&file[..len]), "{vector} {len}");
        }
    }
    for part in [0, 1, SZ_MAX_PART + 1, 0xD0, 0xFF] {
        let mut file = hex(SZ_WHOLE);
        file[7] = part;
        assert!(!is_mscompress_file(&file));
    }
    // Data that starts inside the header or after the end.
    for start in [0, 13, 0xFF] {
        let mut file = hex(KWAJ_XOR);
        file[10] = start;
        assert!(!is_mscompress_file(&file));
    }
}

#[test]
fn unknown_methods_are_reported() {
    let mut file = hex(SZDD_A);
    file[8] = b'C';
    let why = unpack(&file, "a.tx_").unwrap_err();
    assert_eq!(why, format!("'a.txt' {UNSUPPORTED}"));
    let why = unpack(&kwaj(5, 0, b"", b""), "a").unwrap_err();
    assert_eq!(why, format!("'a' {UNSUPPORTED}"));
}

#[test]
fn cut_files_are_reported() {
    // Without a size, the end of LZSS and unpacked data goes unseen.
    for vector in [SZDD_A, SZDD_B, SZ_WHOLE, KWAJ_STORED, KWAJ_LZH, KWAJ_MSZIP] {
        let file = hex(vector);
        let start = Header::read(&file).unwrap().start;
        let last = if vector == KWAJ_MSZIP { 2 } else { 0 };
        for len in start..file.len() - last {
            // The header and the first match end at the end of a byte.
            if vector == KWAJ_LZH && [3, 5].contains(&(len - start)) {
                continue;
            }
            assert!(unpack(&file[..len], "a").is_err(), "{vector} {len}");
        }
    }
}

#[test]
fn data_after_the_last_byte_is_ignored() {
    for vector in [SZDD_A, SZDD_B, SZ_WHOLE, KWAJ_STORED, KWAJ_MSZIP] {
        let mut file = hex(vector);
        let expected = unpack(&file, "a").unwrap();
        file.extend([0x1A; 40]);
        assert_eq!(unpack(&file, "a"), Ok(expected), "{vector}");
    }
}

#[test]
fn declared_sizes_allocate_nothing() {
    for (vector, at) in [(SZDD_A, 10), (SZ_WHOLE, 8), (KWAJ_STORED, 14)] {
        let mut file = hex(vector);
        file[at..at + 4].fill(0xFF);
        assert!(unpack(&file, "a").unwrap_err().contains("budget"));
        file[at + 3] = 0;
        assert!(unpack(&file, "a").unwrap_err().contains(TRUNCATED));
    }
    let mut file = hex(SZDD_A);
    file[10..14].fill(0);
    assert_eq!(unpack(&file, "a").unwrap().2, b"");
}

#[test]
fn output_stays_within_the_budget() {
    // One match of 18 bytes for every two bytes.
    let data = [&[0][..], &[0, 0x0F].repeat(8)].concat().repeat(100);
    let all = lzss::decode(&data, 0, None, usize::MAX).unwrap();
    assert_eq!(all, vec![b' '; 8 * 18 * 100]);
    assert_eq!(
        lzss::decode(&data, 0, None, all.len()).as_ref(),
        Ok(&all),
        "exactly the budget"
    );
    let over = lzss::decode(&data, 0, None, all.len() - 1);
    assert_eq!(over, Err(OVER_BUDGET));

    let lzh = &hex(KWAJ_LZH)[KWAJ_HEADER..];
    assert_eq!(lzh::decode(lzh, None, TICK.len()).unwrap(), TICK);
    assert_eq!(lzh::decode(lzh, None, TICK.len() - 1), Err(OVER_BUDGET));
    let mszip = &hex(KWAJ_MSZIP)[KWAJ_HEADER..];
    assert_eq!(mszip::decode(mszip, None, TICK.len()), Err(OVER_BUDGET));
}

// Packs `(value, bits)` fields, first bit first, and fills up with ones.
fn bits(fields: &[(u32, u32)]) -> Vec<u8> {
    let mut all: Vec<bool> = Vec::new();
    for &(value, len) in fields {
        all.extend((0..len).rev().map(|bit| (value >> bit) & 1 != 0));
    }
    all.resize(all.len().next_multiple_of(8), true);
    all.chunks(8)
        .map(|byte| {
            byte.iter()
                .fold(0, |byte, &bit| (byte << 1) | u8::from(bit))
        })
        .collect()
}

#[test]
fn huffman_code_lengths_are_checked() {
    let with = |encodings: [u32; 5], lengths: &[(u32, u32)]| {
        let mut fields: Vec<_> = encodings.iter().map(|&of| (of, 4)).collect();
        fields.push((0, 4));
        fields.extend(lengths);
        // Runs of one literal.
        fields.extend([(0, 17); 4]);
        lzh::decode(&bits(&fields), None, 1 << 20)
    };
    assert!(with([0; 5], &[]).is_ok());
    // Encodings from 4 on.
    assert_eq!(with([4, 0, 0, 0, 0], &[]), Err(DAMAGED));
    assert_eq!(with([0, 0, 0, 0, 15], &[]), Err(DAMAGED));
    // Three codes of one bit.
    let three = [(1, 4), (1, 4), (1, 4)];
    assert_eq!(with([3, 0, 0, 0, 0], &three), Err(DAMAGED));
    // Length 16 and -1.
    assert_eq!(with([1, 0, 0, 0, 0], &[(15, 4), (0b10, 2)]), Err(DAMAGED));
    assert_eq!(with([2, 0, 0, 0, 0], &[(15, 4), (2, 2)]), Err(DAMAGED));
    assert_eq!(with([2, 0, 0, 0, 0], &[(0, 4), (0, 2)]), Err(DAMAGED));
    // No code at all in the table used first.
    let none = [(0, 4); 16];
    assert_eq!(with([3, 0, 0, 0, 0], &none), Err(DAMAGED));
}

#[test]
fn a_long_run_is_followed_by_the_first_match_table() {
    // Tables of matches with the codes 0 = 0 and 1 = 1, and the other way
    // round for lengths 3 and 4 after a short run.
    let mut fields = vec![(3, 4), (3, 4), (0, 4), (0, 4), (0, 4), (0, 4)];
    fields.extend([(1, 4), (1, 4)]);
    fields.extend([(0, 4); 14]);
    fields.extend([(0, 4), (1, 4), (1, 4)]);
    fields.extend([(0, 4); 13]);
    let run = |fields: &mut Vec<(u32, u32)>, len: u32| {
        fields.extend([(0, 1), (len - 1, 5)]);
        fields.extend((0..len).map(|_| (u32::from(b'x'), 8)));
    };
    run(&mut fields, 32);
    // Length code 1: three bytes from a distance of 1.
    fields.extend([(1, 1), (0, 6), (1, 6)]);
    run(&mut fields, 31);
    // Length code 2 of the second table: four bytes.
    fields.extend([(1, 1), (0, 6), (1, 6)]);
    let out = lzh::decode(&bits(&fields), None, 1 << 20).unwrap();
    assert_eq!(out, vec![b'x'; 32 + 3 + 31 + 4]);
}

fn mszip_blocks(blocks: &[&[u8]]) -> Vec<u8> {
    let mut data = Vec::new();
    for block in blocks {
        data.extend((block.len() as u16 + 2).to_le_bytes());
        data.extend(b"CK");
        data.extend(*block);
    }
    data
}

#[test]
fn mszip_blocks_are_checked() {
    let mut full = vec![1, 0, 0x80, 0xFF, 0x7F];
    full.extend(vec![b'x'; 32768]);
    let short: &[u8] = &[1, 2, 0, 0xFD, 0xFF, b'y', b'z'];
    let end = [0, 0];

    let two = mszip_blocks(&[&full, short]);
    let marked = [&two[..], &end].concat();
    let out = mszip::decode(&marked, None, 1 << 20).unwrap();
    assert_eq!((out.len(), &out[32767..]), (32770, &b"xyz"[..]));
    // A short block is the last one, with or without the end mark.
    assert_eq!(mszip::decode(&two, None, 1 << 20).as_ref(), Ok(&out));
    assert_eq!(mszip::decode(&two, Some(32770), 1 << 20), Ok(out));
    assert_eq!(mszip::decode(&two, Some(32771), 1 << 20), Err(DAMAGED));
    let marked_twice = mszip::decode(&marked, Some(65537), 1 << 20);
    assert_eq!(marked_twice, Err(DAMAGED));

    let one = mszip_blocks(&[&full]);
    assert_eq!(mszip::decode(&one, None, 1 << 20), Err(TRUNCATED));
    assert_eq!(
        mszip::decode(&one, Some(32768), 1 << 20).unwrap().len(),
        32768
    );
    assert_eq!(mszip::decode(&one, Some(32769), 1 << 20), Err(TRUNCATED));
    assert_eq!(mszip::decode(&end, None, 1 << 20), Ok(Vec::new()));
    // A short block before the last one.
    let early = mszip_blocks(&[short, short]);
    assert_eq!(mszip::decode(&early, None, 1 << 20), Err(DAMAGED));
    // No `CK`.
    let mut unsigned = marked;
    unsigned[2] = b'c';
    assert_eq!(mszip::decode(&unsigned, None, 1 << 20), Err(DAMAGED));
}

// `SZ_WHOLE` cut into parts of `lens` bytes of compressed data, and the rest.
fn split(lens: &[usize]) -> Vec<Vec<u8>> {
    let whole = hex(SZ_WHOLE);
    let (header, mut rest) = whole.split_at(SZ_HEADER);
    let mut parts = Vec::new();
    for index in 0..=lens.len() {
        let len = lens.get(index).copied().unwrap_or(rest.len());
        let mut part = if index == 0 {
            header.to_vec()
        } else {
            let mut part = SZ.to_vec();
            part.push(index as u8 + 1);
            part
        };
        part.extend(&rest[..len]);
        rest = &rest[len..];
        parts.push(part);
    }
    parts
}

fn open_set(parts: &[Vec<u8>], first: &str) -> MsCompressContainer {
    let find = |name: &str| {
        let number: usize = name.strip_prefix("A.TX")?.parse().ok()?;
        parts.get(number - 1).cloned()
    };
    MsCompressContainer::from_bytes_with_siblings(&parts[0], "p".into(), 1, first, &find).unwrap()
}

#[test]
fn split_files_are_joined_wherever_they_are_cut() {
    for first in 0..15 {
        for second in 0..15 - first {
            let set = open_set(&split(&[first, second]), "A.TX$");
            assert_eq!(set.consumed_siblings(), ["A.TX2", "A.TX3"]);
            assert_eq!(contents(&set).unwrap().2, TICK, "{first} {second}");
        }
    }
    let set = open_set(&split(&[1; 8]), "A.TX_");
    assert_eq!(set.consumed_siblings().len(), 8);
    assert_eq!(contents(&set).unwrap().2, TICK);
}

#[test]
fn incomplete_sets_are_reported() {
    let mut parts = split(&[5, 5]);
    let last = parts.pop().unwrap();
    assert!(contents(&open_set(&parts, "A.TX$")).is_err());
    // No place for the number.
    assert!(contents(&open_set(&parts, "A.TXT")).is_err());
    // A wrong number.
    parts[1][7] = 3;
    let set = open_set(&parts, "A.TX$");
    assert!(contents(&set).is_err() && set.consumed_siblings().is_empty());
    assert!(unpack(&last, "A.TX3").unwrap_err().contains(LATER_PART));
    // Nothing is asked for when the first file is whole.
    let whole = MsCompressContainer::from_bytes_with_siblings(
        &hex(SZ_WHOLE),
        "p".into(),
        1,
        "A.TX$",
        &|_| panic!(),
    );
    assert!(contents(&whole.unwrap()).is_ok());
}

#[test]
fn later_parts_are_left_to_the_first() {
    let parts = split(&[5, 5]);
    let has = |name: &str| name == "A.TX$";
    assert_eq!(volume_position("A.TX$", &parts[0], &has), None);
    assert_eq!(volume_position("A.TX2", &parts[1], &has), Some(1));
    assert_eq!(volume_position("A.TX3", &parts[2], &has), Some(2));
    assert_eq!(volume_position("A.TX3", &parts[1], &has), None);
    assert_eq!(volume_position("B.TX2", &parts[1], &has), None);
    assert_eq!(volume_position("A.TX2", b"SZ \x88\xF0\x27\x33", &has), None);
    assert_eq!(volume_position("A.TX2", &hex(SZDD_A), &has), None);
}

#[test]
fn damaged_files_do_not_panic() {
    let mut state = 0x9E37_79B9u32;
    let mut random = || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        state
    };
    for vector in ALL {
        let file = hex(vector);
        for round in 0..3000 {
            let mut damaged = file.clone();
            for _ in 0..=round % 4 {
                let at = 8 + random() as usize % (damaged.len() - 8);
                damaged[at] = random() as u8;
            }
            if round % 5 == 0 {
                damaged.extend((0..random() % 300).map(|index| (index * 37 % 251) as u8));
            }
            if is_mscompress_file(&damaged) {
                let _ = unpack(&damaged, "a.b_");
            }
        }
    }
    // Noise behind each KWAJ header.
    for method in 0..5 {
        for _ in 0..2000 {
            let noise: Vec<u8> = (0..random() % 400).map(|_| random() as u8).collect();
            let _ = unpack(&kwaj(method, 0, b"", &noise), "a.b_");
            // Valid encodings of the code lengths.
            let tame: Vec<u8> = noise.iter().map(|byte| byte & 0x33).collect();
            let _ = unpack(&kwaj(method, 0, b"", &tame), "a.b_");
        }
    }
}
