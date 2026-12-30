use super::*;
use crate::compat::vec;

fn unhex(text: &str) -> Vec<u8> {
    let digits: Vec<u32> = text.chars().filter_map(|c| c.to_digit(16)).collect();
    digits
        .chunks(2)
        .map(|pair| (pair[0] * 16 + pair[1]) as u8)
        .collect()
}

// A stream from groups of bits.
fn bits(marker: [u8; 4], groups: &str) -> Vec<u8> {
    let digits: Vec<u8> = groups
        .bytes()
        .filter(|b| matches!(b, b'0' | b'1'))
        .collect();
    let mut out = marker.to_vec();
    out.extend(digits.chunks(8).map(|byte| {
        byte.iter()
            .enumerate()
            .fold(0, |value, (at, bit)| value | ((bit - b'0') << (7 - at)))
    }));
    out
}

const GENERAL: [u8; 4] = [0, 1, 0, 0];
const TEXT: [u8; 4] = [0; 4];

fn raw(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for segment in data.chunks(65536) {
        out.extend_from_slice(&[1, 0x73, 0x73, 0x65]);
        out.extend_from_slice(segment);
    }
    out
}

#[derive(Clone, Default)]
struct Stored {
    size: u32,
    bytes: Vec<u8>,
    checksum: u32,
}

impl Stored {
    fn raw(data: &[u8]) -> Self {
        Self {
            size: data.len() as u32,
            bytes: raw(data),
            checksum: checksum(data),
        }
    }
}

fn file(name: &str, forks: [Stored; 2]) -> (Vec<u8>, Vec<Stored>, usize) {
    let mut record = vec![0xEE; RECORD];
    record[..6].copy_from_slice(&[0, 1, 0, 0, 0, 7]);
    record[6] = name.len() as u8;
    record[7..7 + name.len()].copy_from_slice(name.as_bytes());
    record[38..46].copy_from_slice(b"TEXTttxt");
    record[46..58].fill(0);
    record[58..60].copy_from_slice(&[0x20, 0]);
    (record, forks.to_vec(), 60)
}

fn resource(id: i16, name: &str, data: Stored) -> (Vec<u8>, Vec<Stored>, usize) {
    let mut record = vec![0xEE; RECORD];
    record[..6].copy_from_slice(&[0, 1, 0, 0, 0, 7]);
    record[6..8].copy_from_slice(&id.to_be_bytes());
    record[8..12].copy_from_slice(b"sfnt");
    record[12] = name.len() as u8;
    record[13..13 + name.len()].copy_from_slice(name.as_bytes());
    (record, vec![data], 78)
}

fn archive(kind: u8, members: Vec<(Vec<u8>, Vec<Stored>, usize)>) -> Vec<u8> {
    let mut body = Vec::new();
    let mut catalog = Vec::new();
    let base = HEADER + RECORD * members.len();
    let count = members.len() as u8;
    for (mut record, forks, mut at) in members {
        for fork in forks {
            let offset = if fork.size == 0 { 0 } else { base + body.len() };
            for value in [
                fork.size,
                offset as u32,
                fork.bytes.len() as u32,
                fork.checksum,
            ] {
                record[at..at + 4].copy_from_slice(&value.to_be_bytes());
                at += 4;
            }
            body.extend_from_slice(&fork.bytes);
        }
        catalog.extend_from_slice(&record);
    }
    let mut out = MAGIC.to_vec();
    out.extend_from_slice(&[0, kind, 0, 0, 0, 0, 0, 0, 0, 36, 0, count, 0, 0, 0, 7]);
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&catalog);
    out.extend_from_slice(&body);
    fix_catalog(&mut out);
    out
}

fn fix_catalog(data: &mut [u8]) {
    let covered = RECORD * usize::from(data[27]) + HEADER;
    if let Some(bytes) = data.get(HEADER..HEADER + covered) {
        let sum = checksum(bytes);
        data[18..22].copy_from_slice(&sum.to_be_bytes());
    }
}

fn open(data: &[u8]) -> AppleTomeContainer {
    AppleTomeContainer::from_bytes_with_siblings(data, "t".into(), 1, "t", &|_| None).unwrap()
}

fn listing(container: &AppleTomeContainer) -> Vec<(String, Vec<u8>)> {
    let mut found = Vec::new();
    container
        .visit(&mut |entry| {
            found.push((entry.path.to_string(), entry.data.to_vec()));
            Ok(true)
        })
        .unwrap();
    found
}

fn two_files() -> Vec<u8> {
    archive(
        1,
        vec![
            file(
                "First",
                [
                    Stored::raw(b"the data fork of the first"),
                    Stored::raw(b"rsrc"),
                ],
            ),
            file(
                "Second",
                [Stored::raw(b"contents of the second"), Stored::default()],
            ),
        ],
    )
}

#[test]
fn checksum_vectors() {
    for (input, sum) in [
        (&[0x80][..], 0x0000_007F),
        (&[1, 0x80, 2], 0x0001_7F02),
        (&[0x81, 0x82, 0x83], 0x007E_7D7C),
        (&[1, 2, 3, 4, 5], 0xFDFC_FBFB),
        (b"123456789", 0xFBFB_F3C2),
    ] {
        assert_eq!(checksum(input), sum, "{input:02X?}");
    }
}

// The worked examples of the format description.
#[test]
fn documented_streams_decode() {
    let general = unhex(
        "00010000 26506C00 9EC3E943 68616E67 696E6720 74686520 776F726C 64206F6E
         6520696E 7374616C 6C206174 20612074 696D652E AF7A80",
    );
    let (bytes, compressed) = decode(&general, 85).unwrap();
    assert!(compressed);
    assert_eq!(checksum(&bytes), 0x5C59_503B);
    assert_eq!(&bytes[28..69], b"Changing the world one install at a time.");

    let text = unhex(
        "00000000 1F841A95 22CEA926 7CE7B06A 0D933A4D 47A361CF 9D1A4C77 A9A331AE
         C95CDA6F 58B11B4A 2D3A8F6D 0D9122F8 C1A02A69 6CE28A94 2468CE58 30896335
         69D262F4 94564F46 80",
    );
    let (bytes, _) = decode(&text, 96).unwrap();
    assert_eq!(checksum(&bytes), 0x84FC_CDDE);
    assert!(bytes.ends_with(b"\rUSR1=\rUSR2=\r"), "{bytes:?}");

    let long_copies = unhex(
        "00010000 3C00065D 484EAE85 840DEDC4 0E8D0CA4 0DE48E8E 440D0C2D CC85840C
         ED2ECCB5 88632C3C AC6CA584 0924EDA4 0DCDEE84 0E6EAE4C A40EED0C 2E8493C0
         C840C2C6 E8EAC2D8 D8F240E6 C2F25C41 FC7AF7FF FF795FFF FBDC2FFF FDEE17FE
         401D40",
    );
    let (bytes, _) = decode(&long_copies, 7000).unwrap();
    assert_eq!(checksum(&bytes), 0xA389_CAC1);
}

#[test]
fn literal_run_after_an_open_run_is_a_copy() {
    // 'A', then code 0: three bytes from distance 1.
    let stream = bits(GENERAL, "00 0 01000001  00 0");
    assert_eq!(decode(&stream, 4).unwrap().0, b"AAAA");
    // Not after a run of 63 bytes.
    let mut groups = "00 11111 11111".to_string();
    groups.push_str(&"01000001".repeat(63));
    groups.push_str("00 0 01000010");
    let (bytes, _) = decode(&bits(GENERAL, &groups), 64).unwrap();
    assert_eq!((bytes[62], bytes[63]), (b'A', b'B'));
}

#[test]
fn bad_streams_are_errors() {
    let literal = "00 0 01000001";
    for (stream, size, reason) in [
        // Cut inside the marker, a raw segment, and an item.
        (vec![0, 1, 0], 1, Reason::Truncated),
        (vec![1, 0, 0, 0, 9], 2, Reason::Truncated),
        (bits(GENERAL, "00 0 010"), 1, Reason::Truncated),
        (bits(GENERAL, ""), 1, Reason::Truncated),
        // Markers.
        (vec![2, 0, 0, 0, 9], 1, Reason::Damaged),
        (vec![0, 2, 0, 0, 9], 1, Reason::Damaged),
        // A copy before there is anything, by all three ranges.
        (bits(GENERAL, "100 0"), 4, Reason::Damaged),
        (
            bits(GENERAL, &format!("{literal} 00 10 00")),
            4,
            Reason::Damaged,
        ),
        (
            bits(GENERAL, &format!("{literal} 00 11 0")),
            4,
            Reason::Damaged,
        ),
        // A run and a copy past the end.
        (
            bits(GENERAL, "00 100 01000001 01000001"),
            1,
            Reason::Damaged,
        ),
        (
            bits(GENERAL, &format!("{literal} 00 0")),
            3,
            Reason::Damaged,
        ),
        (Vec::new(), 1, Reason::Truncated),
    ] {
        assert_eq!(decode(&stream, size).err(), Some(reason), "{stream:02X?}");
    }
}

// The longest length code of the text variant does not occur in known files.
#[test]
fn longest_text_copy() {
    // 'A', then 1028 + 1023 + 3 bytes from distance 1.
    let stream = bits(TEXT, "000 0 1000001  1111111111 1111111111 0");
    let (bytes, _) = decode(&stream, 2055).unwrap();
    assert!(bytes.iter().all(|&byte| byte == b'A'));
}

#[test]
fn detection_is_strict() {
    let good = two_files();
    assert!(is_apple_tome(&good));
    for len in 0..HEADER + 2 * RECORD {
        assert!(!is_apple_tome(&good[..len]), "{len}");
    }
    assert!(is_apple_tome(&good[..HEADER + 2 * RECORD]));
    let bad = [
        (3, 2),
        (11, 0xFB),
        (17, 0),
        (17, 3),
        (25, 37),
        (27, 0),
        (35, 1),
        (37, 0),
        (42, 32),
    ];
    for (at, value) in bad {
        let mut data = good.clone();
        data[at] = value;
        assert!(!is_apple_tome(&data), "{at}");
    }
    let long = "n".repeat(MAX_RESOURCE_NAME);
    let mut fonts = archive(2, vec![resource(1, &long, Stored::raw(b"x"))]);
    assert!(is_apple_tome(&fonts));
    fonts[HEADER + 12] += 1;
    assert!(!is_apple_tome(&fonts));
}

#[test]
fn files_are_listed_with_their_forks() {
    let container = open(&two_files());
    let found = listing(&container);
    let paths: Vec<&str> = found.iter().map(|(path, _)| path.as_str()).collect();
    assert_eq!(paths, ["t/First", "t/First/..namedfork/rsrc", "t/Second"]);
    assert_eq!(found[1].1, b"rsrc");
    assert_eq!(container.skipped_entries(), None);
    assert_eq!(container.info().entry_count, Some(2));

    container
        .visit(&mut |entry| {
            let metadata = entry.metadata.unwrap();
            assert_eq!(metadata.type_code, Some(*b"TEXT"));
            assert_eq!(metadata.finder_flags, Some(0x2000));
            assert_eq!(metadata.compression_method.as_deref(), Some("stored"));
            assert_eq!(metadata.modified, None);
            // Ends the visit.
            Ok(false)
        })
        .unwrap();
}

#[test]
fn siblings_are_found_by_name() {
    let container = open(&two_files());
    assert!(container.has_file("second"));
    assert!(container.has_file("First/..namedfork/rsrc"));
    // The second file has no resource fork, and the first one no valid one.
    assert!(!container.has_file("Second/..namedfork/rsrc"));
    assert!(!container.has_resource_fork("First"));
    assert!(!container.has_file("Third"));
    assert_eq!(
        container.read_file("SECOND").unwrap(),
        &b"contents of the second"[..]
    );
    assert_eq!(
        container.read_file("First/..namedfork/rsrc").unwrap(),
        &b"rsrc"[..]
    );
    // Lookups share one allowance.
    container.lookup_work.store(1, Ordering::Relaxed);
    assert!(container.read_file("Second").is_some());
    assert!(container.read_file("Second").is_none());
    assert_eq!(listing(&container).len(), 3);
}

#[test]
fn equal_names_are_both_listed() {
    let one = |data: &[u8]| file("Same", [Stored::raw(data), Stored::default()]);
    let container = open(&archive(
        1,
        vec![one(b"one, which is long enough"), one(b"two")],
    ));
    let found = listing(&container);
    assert_eq!(found[0].0, found[1].0);
    assert_ne!(found[0].1, found[1].1);
    assert!(!container.names["same"].alone);
}

#[test]
fn resources_are_named_like_those_of_a_fork() {
    let data = archive(
        2,
        vec![
            resource(-3, "", Stored::raw(b"unnamed, but not empty at all")),
            resource(5466, "A/B", Stored::raw(b"named")),
        ],
    );
    let paths = |container: &AppleTomeContainer| {
        let found = listing(container);
        found.into_iter().map(|(path, _)| path).collect::<Vec<_>>()
    };
    let container = open(&data);
    assert_eq!(paths(&container), ["t/sfnt/#-3", "t/sfnt/A_B"]);
    let container = container.with_numeric_identifiers(true);
    assert_eq!(paths(&container), ["t/sfnt/#-3", "t/sfnt/#5466"]);
    assert!(container.has_file("sfnt/#5466"));
}

#[test]
fn names_cannot_leave_the_archive() {
    let one = |name| file(name, [Stored::raw(&[7; 40]), Stored::default()]);
    let container = open(&archive(
        1,
        vec![one(".."), one("../../x"), one(""), one(".")],
    ));
    let found = listing(&container);
    let paths: Vec<&str> = found.iter().map(|(path, _)| path.as_str()).collect();
    assert_eq!(paths, ["t/__", "t/.._.._x", "t/_", "t/_"]);
}

#[test]
fn damage_is_confined_to_one_fork() {
    let good = two_files();
    let patched = |at: usize, value: u32| {
        let mut data = good.clone();
        data[at..at + 4].copy_from_slice(&value.to_be_bytes());
        fix_catalog(&mut data);
        let container = open(&data);
        let found = listing(&container);
        let paths: Vec<String> = found.into_iter().map(|(path, _)| path).collect();
        (paths, container.skipped_entries().unwrap())
    };
    let without_data = ["t/First/..namedfork/rsrc", "t/Second"];
    for (field, value, reason) in [
        (60, u32::MAX, "impossible size"),
        (60, 27, "incomplete"),
        (64, u32::MAX, "outside"),
        (64, 0, "outside"),
        (68, u32::MAX, "outside"),
        (72, 0, "checksum"),
    ] {
        let (paths, message) = patched(HEADER + field, value);
        assert_eq!(paths, without_data, "{field}");
        assert!(message.contains(reason), "{message}");
        assert!(message.contains("'First'"), "{message}");
    }
    let (paths, message) = patched(HEADER + 88, 0);
    assert_eq!(paths, ["t/First", "t/Second"]);
    assert!(message.contains("resource fork of 'First'"), "{message}");

    let mut data = good.clone();
    data[HEADER + RECORD + 1] = 4;
    fix_catalog(&mut data);
    let container = open(&data);
    assert_eq!(listing(&container).len(), 2);
    let message = container.skipped_entries().unwrap();
    assert!(
        message.contains("member 2 has a damaged record"),
        "{message}"
    );
}

#[test]
fn bad_catalog_checksum_is_only_reported() {
    let mut data = two_files();
    data[18] ^= 1;
    let container = open(&data);
    assert_eq!(listing(&container).len(), 3);
    assert!(container.skipped_entries().unwrap().contains("catalog"));
}

#[test]
fn split_pieces_are_reported_and_not_joined() {
    let mut data = two_files();
    data[HEADER + 38..HEADER + 46].copy_from_slice(b"spltheyu");
    fix_catalog(&mut data);
    let container = open(&data);
    assert_eq!(listing(&container).len(), 3);
    assert!(container.skipped_entries().unwrap().contains("split"));
}

// A piece of a resource fork at the path of a whole one would be opened as
// one, and lost when only files are asked for.
#[test]
fn pieces_of_resource_forks_are_plain_files() {
    let mut data = two_files();
    data[HEADER + 38..HEADER + 46].copy_from_slice(b"spltheyu");
    fix_catalog(&mut data);
    let mut found = Vec::new();
    let report = crate::Loader::from_bytes(data.clone(), "t")
        .visit_with_report(crate::EntryType::Leaves, |entry| {
            found.push((entry.path.to_string(), entry.data.to_vec()));
            Ok(crate::VisitAction::Continue)
        })
        .unwrap();
    assert_eq!(found[1], ("t/First.rsrc".to_string(), b"rsrc".to_vec()));
    assert_eq!(found.len(), 3);
    assert_eq!(report.diagnostics.len(), 1, "{report:?}");

    let container = open(&data);
    assert_eq!(
        container.read_file("first.rsrc").as_deref(),
        Some(&b"rsrc"[..])
    );
    assert!(!container.has_file("Second.rsrc"));
    assert!(!open(&two_files()).has_file("First.rsrc"));
}

#[test]
fn shared_data_is_charged_each_time() {
    let container = open(&two_files());
    let extent = container.member(0).unwrap().data;
    let mut budget = OutputBudget::for_input(0, 1);
    let all = usize::try_from(budget.remaining()).unwrap();
    budget.charge(all - 30, "").unwrap();
    assert!(container.read(&extent, &mut budget).is_ok());
    assert_eq!(
        container.read(&extent, &mut budget).err(),
        Some(Reason::OverBudget)
    );
}

#[test]
fn zero_depth_is_refused() {
    let opened =
        AppleTomeContainer::from_bytes_with_siblings(&two_files(), "t".into(), 0, "t", &|_| None);
    assert!(matches!(opened, Err(Error::MaxDepthExceeded)));
}

fn visit_if_accepted(data: &[u8]) {
    if is_apple_tome(data) {
        let container = open(data);
        listing(&container);
        container.skipped_entries();
        container.read_file("First");
    }
}

#[test]
fn damaged_archives_do_not_panic() {
    let packed = unhex("00010000 3C00065D 484EAE85 840DEDC4 0E8D0CA4 0DE48E8E 440D0C2D");
    let forks = [
        Stored {
            size: 20,
            bytes: packed.clone(),
            checksum: 0,
        },
        Stored {
            size: 20_000,
            bytes: packed,
            checksum: 0,
        },
    ];
    let good = archive(1, vec![file("First", forks)]);
    for len in 0..good.len() {
        visit_if_accepted(&good[..len]);
    }
    for at in 0..good.len() {
        for value in [0, 1, 0x7F, 0x80, 0xFF] {
            let mut data = good.clone();
            data[at] = value;
            visit_if_accepted(&data);
        }
    }
    // Any bits after a good marker.
    let mut state = 0x9E37_79B9_7F4A_7C15_u64;
    for round in 0..4000 {
        let mut stream = if round % 2 == 0 { GENERAL } else { TEXT }.to_vec();
        for _ in 0..64 {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            stream.extend_from_slice(&state.to_le_bytes());
        }
        let size = 1 + (state >> 40) as usize % 200_000;
        if let Ok((bytes, _)) = decode(&stream, size) {
            assert_eq!(bytes.len(), size);
        }
    }
}
