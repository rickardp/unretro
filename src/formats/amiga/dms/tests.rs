use super::unpack::checksum;
use super::*;
use crate::compat::vec;
use crate::limits::BUDGET_FLOOR;

fn hex(text: &str) -> Vec<u8> {
    let digits: Vec<u8> = text.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    digits
        .chunks(2)
        .map(|pair| u8::from_str_radix(core::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}

fn packed<'a>(mode: u8, flags: u8, intermediate: usize, data: &'a [u8], out: &[u8]) -> Packed<'a> {
    Packed {
        mode,
        flags,
        intermediate,
        unpacked: out.len(),
        checksum: checksum(out),
        data,
    }
}

fn check(decoder: &mut Decoder, track: Packed<'_>, expected: &[u8]) {
    let unpacked = decoder.unpack(&track);
    assert_eq!(unpacked.problem, None, "mode {}", track.mode);
    assert!(unpacked.data == expected, "mode {}", track.mode);
}

// Section 18.1: mode, flags, packed, intermediate size, unpacked, checksum
// and data CRC.
const TRACKS: [(u8, u8, &str, usize, &str, u16, u16); 5] = [
    (
        1,
        0,
        "41 90 00 90 03 42 90 FF 43 00 05",
        11,
        "41 90 42 42 42 43 43 43 43 43",
        0x02E6,
        0xD0A3,
    ),
    (
        2,
        0,
        "A0 D0 90 08 09",
        8,
        "41 42 41 42 41 42 00 00",
        0x0189,
        0x327F,
    ),
    (
        3,
        0,
        "A0 D0 A8 60 00 84 40 60",
        10,
        "41 42 43 41 42 43 00 00 00 00",
        0x018C,
        0x9433,
    ),
    (
        4,
        0,
        "E6 E2 F3 B0 C6 00 18 D3 00",
        11,
        "41 41 42 41 42 41 42 00 00 00 00",
        0x01CA,
        0xECE1,
    ),
    (
        6,
        2,
        "00 40 00 00",
        9,
        "00 00 00 00 00 00 00 00 00",
        0,
        0xD401,
    ),
];

#[test]
fn single_tracks() {
    for (mode, flags, data, intermediate, out, sum, crc) in TRACKS {
        let (data, out) = (hex(data), hex(out));
        assert_eq!((checksum(&out), crc::update(0, &data)), (sum, crc));
        let track = packed(mode, flags, intermediate, &data, &out);
        check(&mut Decoder::new(), track, &out);
    }
}

#[test]
fn positions_advance_between_tracks() {
    // Section 17.2: distance 13 reaches the first byte of the track before.
    let mut decoder = Decoder::new();
    let first = hex("A0 D0 90 08 09");
    check(
        &mut decoder,
        packed(2, 1, 8, &first, b"ABABAB\0\0"),
        b"ABABAB\0\0",
    );
    // `0 01 00001100`: length 3, distance 13.
    let second = [0b0010_0001, 0b1000_0000];
    check(&mut decoder, packed(2, 0, 3, &second, b"ABA"), b"ABA");
    check(&mut decoder, packed(2, 0, 3, &second, &[0; 3]), &[0; 3]);
}

fn heavy_vector(tail: &str) -> Vec<u8> {
    let mut data = hex("80 80");
    data.resize(42, 0);
    data.push(0x42);
    data.resize(161, 0);
    data.extend(hex(tail));
    data
}

#[test]
fn heavy_tables_and_distances() {
    // Section 18.2.
    let out = hex("41 42 41 42 41 42 41 42 41 41 42 41");
    assert_eq!(checksum(&out), 0x0311);
    for (mode, tail, crc) in [
        (5, "05 C0 20 40 00 00 00 00 56 39 40", 0x43DD),
        (6, "05 E0 20 40 00 00 00 00 05 63 94", 0xC716),
    ] {
        let data = heavy_vector(tail);
        assert_eq!((data.len(), crc::update(0, &data)), (172, crc));
        check(&mut Decoder::new(), packed(mode, 2, 12, &data, &out), &out);
    }
}

fn zero_runs(parts: &[(&str, usize)]) -> Vec<u8> {
    let mut data = Vec::new();
    for &(bytes, zeros) in parts {
        data.extend(hex(bytes));
        data.resize(data.len() + zeros, 0);
    }
    data
}

#[test]
fn heavy_tables_are_kept() {
    // Section 18.3.
    let first = zero_runs(&[
        ("81 0C", 17),
        ("08", 9),
        ("C0 00 10", 59),
        ("08", 68),
        ("01 8C 6F 00 01", 5),
        ("12 26 80", 0),
    ]);
    assert_eq!((first.len(), crc::update(0, &first)), (173, 0x1001));
    let mut decoder = Decoder::new();
    for (flags, data, size) in [
        (7, first, 11_264),
        (5, hex("30"), 11_264),
        (5, hex("BE F0"), 7472),
    ] {
        let out = vec![0; size];
        check(&mut decoder, packed(6, flags, 5, &data, &out), &out);
    }
}

fn archive_header(flags: u32, disk_type: u16, size: u32) -> Vec<u8> {
    let mut header = vec![0; HEADER_LEN];
    header[..4].copy_from_slice(SIGNATURE);
    header[8..12].copy_from_slice(&flags.to_be_bytes());
    header[24..28].copy_from_slice(&size.to_be_bytes());
    header[38..40].copy_from_slice(&disk_type.to_be_bytes());
    let crc = crc::update(0, &header[4..54]);
    header[54..].copy_from_slice(&crc.to_be_bytes());
    header
}

fn track(number: u16, track: &Packed<'_>) -> Vec<u8> {
    let mut out = b"TR".to_vec();
    out.extend(number.to_be_bytes());
    out.extend([0; 2]);
    out.extend((track.data.len() as u16).to_be_bytes());
    out.extend((track.intermediate as u16).to_be_bytes());
    out.extend((track.unpacked as u16).to_be_bytes());
    out.extend([track.flags, track.mode]);
    out.extend(track.checksum.to_be_bytes());
    out.extend(crc::update(0, track.data).to_be_bytes());
    out.extend(crc::update(0, &out).to_be_bytes());
    out.extend(track.data);
    out
}

fn zeros(number: u16, size: usize) -> Vec<u8> {
    let [high, low] = (size as u16).to_be_bytes();
    let data = [0x90, 0xFF, 0, high, low];
    track(number, &packed(1, 0, 5, &data, &vec![0; size]))
}

fn open(data: &[u8]) -> DmsContainer {
    DmsContainer::from_bytes(data, "a.dms".into(), "a", 1).unwrap()
}

fn listing(container: &DmsContainer) -> Vec<(&str, usize)> {
    let entries = container.entries.iter();
    entries
        .map(|entry| (entry.path.as_str(), entry.data.len()))
        .collect()
}

#[test]
fn smallest_archive() {
    // Section 17.1.
    let mut data = hex("44 4D 53 21 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 4F
        00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 01 00 01 00 00 00 00 00 00 00 6F
        00 6F 00 01 00 01 55 A1");
    data.extend(hex(
        "54 52 00 00 00 00 00 05 00 05 2C 00 00 01 00 00 C9 EC 9D 8B",
    ));
    data.extend(hex("90 FF 00 2C 00"));
    assert_eq!(data.len(), 81);
    let container = open(&data);
    assert_eq!(listing(&container), [("a.adf", 901_120)]);
    assert!(container.entries[0].data.iter().all(|&byte| byte == 0));
    let problems = container.skipped_entries().unwrap();
    assert!(problems.contains("cylinder 1-79 is not"), "{problems}");

    for len in 0..HEADER_LEN {
        assert!(!is_dms_archive(&data[..len]));
    }
    // A wrong check value is tolerated before a track.
    data[20] = 1;
    assert!(is_dms_archive(&data));
    assert!(!is_dms_archive(&data[..75]));
    data[56] = 0;
    assert!(!is_dms_archive(&data));
}

#[test]
fn file_section_of_genuine_dms() {
    // Section 18.4.
    let mut data = hex("44 4D 53 21 46 49 4C 45 00 00 00 00 6B 36 8D 1A 00 00 00
        4F 00 00 00 B7 00 00 00 24 FF D0 FF FF 00 01 00 00 00 01 00 07 00 00
        00 00 00 00 00 C9 00 C8 00 00 00 06 FE 85");
    data.extend(hex(
        "54 52 03 E7 00 00 00 09 00 09 00 09 00 00 00 00 A3 13 1B CE",
    ));
    data.extend(b"hello.txt");
    data.extend(hex(
        "54 52 03 E8 00 00 00 B7 00 24 00 24 03 06 0D 22 2C 68 E0 D1",
    ));
    data.extend(zero_runs(&[
        ("8D 80", 5),
        ("03", 13),
        ("0C", 42),
        ("06 00 0C 00 00 80 01 80", 105),
        ("03 00 EC 0C FA 80", 0),
    ]));
    assert_eq!(data.len(), 288);
    let container = open(&data);
    assert_eq!(container.problems, None);
    assert_eq!(listing(&container), [("hello.txt", 36)]);
    let text = b"hello hello hello hello hello hello\n";
    assert_eq!(container.get_file("HELLO.TXT"), Some(&text[..]));
}

#[test]
fn name_records() {
    let named = |name: &[u8]| file_name(name).map(|(name, _)| name);
    assert_eq!(named(b"a/b").as_deref(), Some("a/b"));
    assert_eq!(named(b"ram:/a//../b").as_deref(), Some("a/b"));
    assert_eq!(named(b"a/.").as_deref(), Some("a/_"));
    assert_eq!(named(b"a:b:c\\d\x1B").as_deref(), Some("b_c_d_"));
    assert_eq!(named(b"df0:").as_deref(), Some("unnamed"));
    assert_eq!(named(b""), None);

    let mut record = hex("00000000 00000001 00000002 00000032");
    record.extend(b"\x04name");
    let time = Timestamp::local(252_460_800 + 86_400 + 121);
    assert_eq!(file_name(&record), Some(("name".into(), Some(time))));
    record[16] = 0x84;
    record.extend(b"\x05other");
    assert_eq!(file_name(&record), Some(("other".into(), Some(time))));
    for len in 0..record.len() {
        assert_eq!(file_name(&record[..len]), None, "{len}");
    }
}

#[test]
fn text_names_do_not_repeat_those_of_files() {
    let text = track(0xFFFF, &packed(0, 0, 0, b"hi", b"hi"));
    let mut data = archive_header(0, 7, 2);
    data.extend(&text);
    data.extend(track(999, &packed(0, 0, 0, b"Banner-2.TXT", b"")));
    data.extend(track(1000, &packed(0, 0, 0, b"hi", b"hi")));
    data.extend(&text);
    assert_eq!(
        listing(&open(&data)),
        [("banner.txt", 2), ("banner-3.txt", 2), ("Banner-2.TXT", 2)]
    );
}

#[test]
fn damaged_files_are_left_out() {
    let name = track(999, &packed(0, 0, 0, b"f", b""));
    let piece = |number| track(number, &packed(0, 0, 0, b"hi", b"hi"));
    let file = |size, parts: &[Vec<u8>]| {
        let mut data = archive_header(0, 7, size);
        data.extend(parts.concat());
        open(&data)
    };
    let whole = file(4, &[name.clone(), piece(1000), piece(1001)]);
    assert_eq!(listing(&whole), [("f", 4)]);
    for (size, parts, what) in [
        (4, [name.clone(), piece(1000), piece(1002)], "out of order"),
        (4, [name.clone(), piece(1000), piece(1000)], "out of order"),
        (
            5,
            [name.clone(), piece(1000), piece(1001)],
            "4 bytes instead of 5",
        ),
        (
            4,
            [
                name.clone(),
                piece(1000),
                track(1001, &packed(9, 0, 0, b"hi", b"hi")),
            ],
            "compression mode 9",
        ),
    ] {
        let container = file(size, &parts);
        assert!(container.entries.is_empty(), "{what}");
        let problems = container.problems.unwrap();
        assert!(problems.contains(what), "{problems}");
    }
    // The size may count the texts of the section or not.
    let text = track(80, &packed(0, 0, 0, b"text", b"text"));
    for size in [2, 6] {
        let container = file(size, &[name.clone(), piece(1000), text.clone()]);
        assert_eq!(listing(&container), [("FILE_ID.DIZ", 4), ("f", 2)]);
    }
    let nameless = file(2, &[piece(1000)]);
    assert_eq!(listing(&nameless), [("unnamed", 2)]);
}

#[test]
fn a_track_without_input_is_decoded() {
    // Section 8: tables of single symbols are reused, so no bits are needed.
    let mut data = archive_header(0, 1, 0);
    let out = vec![0; 11_264];
    data.extend(track(0, &packed(6, 3, 11_264, &hex("00 40 00 00"), &out)));
    data.extend(track(1, &packed(6, 1, 11_264, &[], &out)));
    let problems = open(&data).problems.unwrap();
    assert_eq!(
        problems,
        "DMS: cylinder 2-79 is not in the archive and is filled with zeros"
    );
}

#[test]
fn many_sections_stay_within_the_budget() {
    let section = [archive_header(0, 1, 0), zeros(0, 22_528)].concat();
    let container = open(&section.repeat(1000));
    let held: usize = container.entries.iter().map(|entry| entry.data.len()).sum();
    assert!(held as u64 <= (section.len() as u64 * 1000 * OUTPUT_RATIO).max(BUDGET_FLOOR));
    assert!(container.problems.unwrap().contains("size budget"));
}

#[test]
fn repeated_tracks_stay_within_the_budget() {
    // No input at all for 65,535 bytes of work.
    let mut data = archive_header(0, 1, 0);
    let first = packed(6, 3, 65_535, &hex("00 40 00 00"), &[]).data.to_vec();
    let mut big = packed(6, 3, 65_535, &first, &[0; 11_264]);
    data.extend(track(0, &big));
    big.data = &[];
    big.flags = 1;
    data.extend(track(0, &big).repeat(5000));
    let problems = open(&data).problems.unwrap();
    assert!(problems.contains("size budget"), "{problems}");
}

// 16 zeros take no more input than 65,535 (section 13.5).
fn free_matches(number: u16, intermediate: usize, size: usize) -> Vec<u8> {
    let mut data = hex("00 40 00 00");
    data.resize(80, 0);
    track(number, &packed(6, 2, intermediate, &data, &vec![0; size]))
}

#[test]
fn repeated_tracks_cannot_use_slow_modes_without_end() {
    let data = [
        archive_header(0, 1, 0),
        free_matches(0, 65_535, 11_264).repeat(400),
    ]
    .concat();
    // Within what the size of the output alone would allow.
    assert!(400 * 65_535 < data.len() as u64 * OUTPUT_RATIO);
    let container = open(&data);
    assert_eq!(listing(&container), [("a.adf", 901_120)]);
    let problems = container.problems.unwrap();
    assert!(problems.contains("size budget"), "{problems}");
}

#[test]
fn overwritten_disks_are_read_in_full() {
    let mut data = archive_header(0, 1, 0);
    for _ in 0..3 {
        for number in 0..=MAX_CYLINDER {
            data.extend(free_matches(number, 22_528, 22_528));
        }
    }
    let container = open(&data);
    assert_eq!(listing(&container), [("a.adf", 1_892_352)]);
    assert_eq!(container.problems, None);
}

#[test]
fn records_texts_and_problems_are_limited() {
    let text = track(0xFFFF, &packed(0, 0, 0, b"", b""));
    let mut data = archive_header(0, 1, 0);
    data.extend(text.repeat(MAX_RECORDS + 1));
    let container = open(&data);
    assert_eq!(container.entries.len(), MAX_TEXTS);
    let problems = container.problems.unwrap();
    assert!(problems.contains("too many tracks"), "{problems}");
    assert!(problems.contains("64512 more texts"), "{problems}");

    let mut data = archive_header(0, 1, 0);
    data.extend(track(500, &packed(0, 0, 0, b"", b"")).repeat(5000));
    let problems = open(&data).problems.unwrap();
    assert!(problems.contains("4968 more problems"), "{problems}");
    assert!(problems.len() < 4000);
}

#[test]
fn sizes_do_not_cause_allocations() {
    // The largest sizes, and nothing behind them.
    for mode in 0..=7 {
        let mut tr = track(0, &packed(mode, 7, 65_535, &[0], &[0; 22_528]));
        tr[6..8].copy_from_slice(&[0xFF; 2]);
        let crc = crc::update(0, &tr[..18]);
        tr[18..20].copy_from_slice(&crc.to_be_bytes());
        let mut data = archive_header(0, 1, u32::MAX);
        data.extend(tr);
        let container = open(&data);
        assert_eq!(listing(&container), [("a.adf", 1_802_240)]);
        let problems = container.problems.unwrap();
        assert!(problems.contains("ends inside track 0"), "{problems}");
        assert!(problems.contains("damaged cylinder 0"), "{problems}");
    }
}

#[test]
fn a_hopeless_search_is_bounded() {
    // Only matches at the last distance (`0 11`), all of zeros, so that no
    // start value can give the checksum.
    let mut bytes = heavy_vector("05 C0 20 40 00 00 00 00 4D");
    bytes.extend([0xB6, 0xDB, 0x6D].repeat(500));
    let mut wrong = packed(5, 2, 11_264, &bytes, &[0; 11_264]);
    wrong.checksum = 1;
    let data = [archive_header(0, 1, 0), track(0, &wrong)].concat();
    let mut reader = Reader::new(&data);
    reader.read(&data);
    assert!(reader.searched);
    // 4095 tries would take three times the budget.
    assert!(reader.search.remaining() < 11_264);
    let problems = reader.notes.join("; ");
    assert!(
        problems.contains("damaged cylinder 0 (wrong checksum)"),
        "{problems}"
    );
    assert!(!problems.contains("guessed"), "{problems}");
}

// The bits, given as text, with zeros up to a whole byte.
fn bits(text: &str) -> Vec<u8> {
    let bits: Vec<u8> = text.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    let byte =
        |bits: &[u8]| (0..8).fold(0, |sum, at| sum * 2 + (bits.get(at) == Some(&b'1')) as u8);
    bits.chunks(8).map(byte).collect()
}

// Code tables for mode 5 or 6, then the items. Codes: `0` a match of 3 bytes, `100`
// to `111` A to D; distances `00` v = 0, `01` v = 1, `10` v = 4 to 7 with two
// more bits, `11` the last distance.
fn heavy_data_for(mode: u8, items: &str) -> Vec<u8> {
    let distances = if mode == 5 { 14 } else { 15 };
    let mut text = format!("{:09b}", 257);
    for symbol in 0..257 {
        let length = match symbol {
            65..=68 => 3,
            256 => 1,
            _ => 0,
        };
        text += &format!("{length:05b}");
    }
    text += &format!("{distances:05b}");
    for symbol in 0..distances {
        let used = matches!(symbol, 0 | 1 | 3) || symbol == distances - 1;
        text += if used { "0010" } else { "0000" };
    }
    bits(&(text + items))
}

fn heavy_data(items: &str) -> Vec<u8> {
    heavy_data_for(6, items)
}

fn heavy<'a>(flags: u8, data: &'a [u8], out: &[u8]) -> Packed<'a> {
    packed(6, flags, out.len(), data, out)
}

fn file_section(size: usize, parts: &[Vec<u8>]) -> Vec<u8> {
    let name = track(999, &packed(0, 0, 0, b"f", b""));
    [archive_header(0, 7, size as u32), name, parts.concat()].concat()
}

#[test]
fn the_surplus_of_a_match_reaches_the_dictionary() {
    // Section 9.2.
    let mut decoder = Decoder::new();
    let first = heavy_data("100 101 0 01");
    check(&mut decoder, heavy(3, &first, b"ABAB"), b"ABAB");
    check(&mut decoder, heavy(1, &bits("0 01"), b"BAB"), b"BAB");
}

#[test]
fn heavy_modes_share_a_position() {
    // Section 9.2: mode 5 wraps at 4,096, but its position goes on, and mode 6
    // looks at a part of the buffer that mode 5 never writes.
    let mut decoder = Decoder::new();
    let first = heavy_data_for(5, &format!("100 {}", "0 00".repeat(1667)));
    let out = [b'A'; 5000];
    check(&mut decoder, packed(5, 3, 5000, &first, &out), &out);
    let next = heavy_data("0 01 100 0 01");
    let out = b"\0\0\0A\0A\0";
    check(&mut decoder, heavy(3, &next, out), out);
    let back = heavy_data_for(5, "0 00");
    check(&mut decoder, packed(5, 3, 3, &back, b"AAA"), b"AAA");
}

#[test]
fn tables_that_fail_replace_the_old_ones() {
    // Section 16.
    let mut decoder = Decoder::new();
    let good = heavy_data("100");
    check(&mut decoder, heavy(3, &good, b"A"), b"A");
    let failed = decoder.unpack(&heavy(3, &bits("111111111"), b"A"));
    assert_eq!(
        failed.problem,
        Some(Problem::Tables("a code table is too long"))
    );
    let next = bits("100");
    let unpacked = decoder.unpack(&heavy(1, &next, b"A"));
    assert!(matches!(unpacked.problem, Some(Problem::Tables(_))));
    assert!(unpacked.data.is_empty());
}

#[test]
fn tables_and_distance_stay_for_the_next_section() {
    // Sections 9.3 and 13.6.
    let first = heavy_data("100 101 110 111 100 101 0 10 01");
    let out = b"ABCDABABC";
    let next = bits("100 101 110 111 100 101 0 11");
    let data = [
        file_section(9, &[track(1000, &heavy(2, &first, out))]),
        file_section(9, &[track(1000, &heavy(0, &next, out))]),
    ]
    .concat();
    let container = open(&data);
    assert_eq!(container.problems, None);
    let held: Vec<_> = container.entries.iter().map(|entry| &entry.data).collect();
    assert_eq!(held, [out, out]);
}

#[test]
fn texts_do_not_depend_on_each_other() {
    // Section 9.3.
    let quick = hex("A0 D0 90 08 09");
    // Distance 13, which would reach the first byte of the text before.
    let far = [0b0010_0001, 0b1000_0000];
    let tables = heavy_data("100");
    let data = [
        archive_header(0, 1, 0),
        track(0xFFFF, &packed(2, 1, 8, &quick, b"ABABAB\0\0")),
        track(0xFFFF, &packed(2, 1, 3, &far, &[0; 3])),
        track(0xFFFF, &heavy(3, &tables, b"A")),
        track(0xFFFF, &heavy(1, &bits("100"), b"A")),
    ]
    .concat();
    let container = open(&data);
    assert_eq!(
        listing(&container),
        [("banner.txt", 8), ("banner-2.txt", 3), ("banner-3.txt", 1)]
    );
    assert_eq!(container.entries[1].data, [0; 3]);
    let problems = container.problems.unwrap();
    assert!(problems.contains("skipped a damaged banner.txt: there is no code table"));
}

#[test]
fn the_last_of_repeated_tracks_counts_even_if_damaged() {
    // Section 7.
    let size = 11_264;
    let full = vec![0x55; size];
    let good = track(0, &packed(0, 0, 0, &full, &full));
    let short = track(0, &packed(0, 0, 0, &[1; 100], &full));
    let of = |tracks: [&Vec<u8>; 2]| {
        let container = open(
            &[&archive_header(0, 1, 0), tracks[0], tracks[1]]
                .map(|part| &part[..])
                .concat(),
        );
        (
            container.entries[0].data[..size].to_vec(),
            container.problems.unwrap(),
        )
    };
    let (data, problems) = of([&good, &short]);
    assert!(data[..100].iter().all(|&byte| byte == 1));
    assert!(data[100..].iter().all(|&byte| byte == 0));
    assert!(problems.contains("damaged cylinder 0 (the packed data ends early)"));
    let (data, problems) = of([&short, &good]);
    assert!(data == full);
    assert!(!problems.contains("damaged"), "{problems}");
}

#[test]
fn a_guessed_distance_replaces_what_was_decoded_with_a_wrong_one() {
    // The first piece is right with every distance, the second only with v = 3.
    let first = heavy_data("0 11 100 101 110 111");
    let second = bits("0 11 111");
    let out = b"\0\0\0ABCDABCD";
    let pieces = [
        track(1000, &heavy(3, &first, &out[..7])),
        track(1001, &heavy(0, &second, &out[7..])),
    ];
    let container = open(&file_section(11, &pieces));
    assert_eq!(container.get_file("f"), Some(&out[..]));
    assert_eq!(
        container.problems.as_deref(),
        Some(
            "DMS: track 1000 needs a match distance from an archive made before this one; \
             4 was guessed and fits the checksums"
        )
    );

    // Not if the packed data is known to be damaged.
    let mut damaged = file_section(11, &pieces);
    let at = damaged.len() - second.len() - TRACK_HEADER_LEN;
    damaged[at + 16] ^= 1;
    fix_check_values(&mut damaged);
    let container = open(&damaged);
    assert!(container.entries.is_empty());
    assert_eq!(
        container.problems.as_deref(),
        Some(
            "DMS: skipped f: piece 1001: wrong checksum, and the packed data has a wrong check value"
        )
    );
}

#[test]
fn a_later_section_may_have_started_with_distance_1() {
    // Section 13.6: v = 5 from the section before fails, 0 does not.
    let first = heavy_data("100 101 110 111 100 101 0 10 01");
    let second = bits("100 101 110 111 0 11");
    let data = [
        file_section(9, &[track(1000, &heavy(2, &first, b"ABCDABABC"))]),
        file_section(7, &[track(1000, &heavy(0, &second, b"ABCDDDD"))]),
    ]
    .concat();
    let container = open(&data);
    assert_eq!(listing(&container), [("f", 9), ("f", 7)]);
    assert_eq!(container.entries[1].data, b"ABCDDDD");
    assert!(container.problems.unwrap().contains("1 was guessed"));
}

#[test]
fn no_search_if_an_earlier_section_has_given_a_distance() {
    // It gives v = 0; the second one would need v = 3.
    let first = heavy_data("100 0 00");
    let second = bits("100 101 110 111 0 11");
    let data = [
        file_section(4, &[track(1000, &heavy(2, &first, b"AAAA"))]),
        file_section(7, &[track(1000, &heavy(0, &second, b"ABCDABC"))]),
    ]
    .concat();
    let mut reader = Reader::new(&data);
    reader.read(&data);
    assert!(!reader.searched);
    assert_eq!(reader.items.len(), 1);
    assert_eq!(reader.notes, ["skipped f: piece 1000: wrong checksum"]);
}

#[test]
fn a_search_over_empty_tracks_is_bounded() {
    let first = heavy_data("0 11");
    let empty = track(1001, &heavy(2, &first, b""));
    let mut wrong = heavy(2, &first, &[0; 3]);
    wrong.checksum = 1;
    let parts = [
        track(1000, &heavy(2, &first, &[0; 3])),
        empty.repeat(400),
        track(1002, &wrong),
    ];
    let data = file_section(6, &parts);
    let mut reader = Reader::new(&data);
    reader.read(&data);
    assert!(reader.searched);
    assert!(reader.search.remaining() < 2 * 4096);
}

#[test]
fn damage_is_reported_by_cause() {
    let size = 11_264;
    let zeros = [0x90, 0xFF, 0, 0x2C, 0];
    let mut wrong = packed(1, 0, 5, &zeros, &vec![0; size]);
    wrong.checksum = 9;
    let mode = packed(7, 0, 5, &zeros, &vec![0; size]);
    let mut data = archive_header(0, 1, 0);
    data.extend(track(0, &mode));
    data.extend(track(1, &wrong));
    data.extend(track(2, &mode));
    let at = data.len();
    data.extend(track(3, &wrong));
    data[at + 16] ^= 1;
    fix_check_values(&mut data);
    assert_eq!(
        open(&data).problems.as_deref(),
        Some(
            "DMS: damaged cylinder 0, 2 (unsupported compression mode 7); \
             damaged cylinder 1 (wrong checksum); \
             damaged cylinder 3 (wrong checksum, and the packed data has a wrong check value); \
             cylinder 4-79 is not in the archive and is filled with zeros"
        )
    );
}

#[test]
fn a_wrong_check_value_makes_a_name_doubtful() {
    let mut data = file_section(2, &[track(1000, &packed(0, 0, 0, b"hi", b"hi"))]);
    // The name itself.
    data[HEADER_LEN + TRACK_HEADER_LEN] = b'g';
    let container = open(&data);
    assert_eq!(listing(&container), [("g", 2)]);
    assert_eq!(
        container.problems.as_deref(),
        Some("DMS: a file name record is damaged, and the name may be wrong")
    );
}

#[test]
fn encrypted_archives_tell_what_they_hold() {
    let text = track(0xFFFF, &packed(0, 0, 0, b"hi", b"hi"));
    let mut disk = [archive_header(2, 1, 0), zeros(0, 11_264), text.clone()].concat();
    let problems = |data: &[u8]| {
        let container = open(data);
        assert!(container.entries.is_empty());
        container.problems.unwrap()
    };
    let start = "DMS: encrypted; a password is needed to read";
    assert_eq!(problems(&disk), format!("{start} cylinders 0 and 1 text"));
    let texts = [archive_header(2, 1, 0), text.repeat(2)].concat();
    assert_eq!(problems(&texts), format!("{start} 2 texts"));
    let name = track(999, &packed(0, 0, 0, b"f", b""));
    let file = [archive_header(2, 7, 0), name].concat();
    assert_eq!(problems(&file), format!("{start} a file"));
    assert_eq!(problems(&archive_header(2, 1, 0)), format!("{start} it"));
    *disk.last_mut().unwrap() = 0;
    assert!(problems(&disk).contains("track 65535 has a wrong check value"));
}

// Damage anywhere must end in a report, whatever the check values say.
#[test]
fn damaged_input_never_panics() {
    let mut seed = 0x2545_F491_4F6C_DD1Du64;
    let mut random = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed as usize
    };
    let samples: [&[u8]; 6] = [
        include_bytes!("../../../../testdata/dms/shared-buffer.dms"),
        include_bytes!("../../../../testdata/dms/files-203.fms"),
        include_bytes!("../../../../testdata/dms/disk-and-file.dms"),
        include_bytes!("../../../../testdata/dms/inherited-distance.dms"),
        include_bytes!("../../../../testdata/dms/two-disks.dms"),
        include_bytes!("../../../../testdata/dms/order-repeats.dms"),
    ];
    for sample in samples {
        for round in 0..40 {
            let mut data = sample.to_vec();
            for _ in 0..=round % 4 {
                let at = random() % data.len();
                data[at] = random() as u8;
            }
            if round % 5 == 0 {
                data.truncate(random() % data.len());
            }
            fix_check_values(&mut data);
            if is_dms_archive(&data) {
                open(&data);
            }
        }
    }
}

fn fix_check_values(data: &mut [u8]) {
    let mut at = 0;
    while at + TRACK_HEADER_LEN <= data.len() {
        let rest = &mut data[at..];
        if has_signature(rest) {
            let crc = crc::update(0, &rest[4..54]);
            rest[54..56].copy_from_slice(&crc.to_be_bytes());
            at += HEADER_LEN;
        } else if has_track_signature(rest) {
            let crc = crc::update(0, &rest[..18]);
            rest[18..20].copy_from_slice(&crc.to_be_bytes());
            at += TRACK_HEADER_LEN + usize::from(u16_at(rest, 6));
        } else {
            break;
        }
    }
}
