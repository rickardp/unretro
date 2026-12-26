use super::codec::{NO_BUDGET, Stream, open};
use super::*;
use crate::compat::vec;
use crate::{EntryType, Loader, VisitAction, detect_format};

// The footer block of a real archive and its descriptor: raw LZMA, checked
// with the alternate polynomial.
const REAL_FOOTER: [u8; 110] = [
    0x00, 0x02, 0x00, 0x9E, 0x01, 0x0A, 0x91, 0x59, 0xBC, 0xDD, 0x91, 0x81, 0xFB, 0x51, 0x7B, 0x81,
    0xD0, 0x80, 0xAE, 0x2F, 0x3E, 0xE9, 0xB4, 0x3C, 0x1A, 0x87, 0xC0, 0x89, 0xC6, 0xA9, 0xA2, 0x35,
    0x16, 0xC8, 0x6F, 0x92, 0x2C, 0x7E, 0x86, 0x5C, 0x9B, 0x4D, 0xF9, 0x10, 0x25, 0xB3, 0xF9, 0x79,
    0xA1, 0x5D, 0xED, 0x66, 0x36, 0x7A, 0x2C, 0x37, 0x0A, 0x11, 0x15, 0xD6, 0xD1, 0x95, 0xA1, 0xCA,
    0xED, 0xD4, 0xBF, 0xFF, 0x26, 0xBB, 0x80, 0x00, 0x41, 0x72, 0x43, 0x01, 0x08, 0x6C, 0x7A, 0x6D,
    0x61, 0x3A, 0x31, 0x6D, 0x62, 0x3A, 0x6E, 0x6F, 0x72, 0x6D, 0x61, 0x6C, 0x3A, 0x62, 0x74, 0x34,
    0x3A, 0x33, 0x32, 0x00, 0x78, 0x90, 0xA1, 0xEF, 0x90, 0xB1, 0x92, 0x07, 0xC3, 0x6F,
];

fn number(value: u64) -> Vec<u8> {
    for extra in 0..8u32 {
        if value < 1 << (7 * (extra + 1)) {
            let raw = (value << (extra + 1)) | ((1 << extra) - 1);
            return raw.to_le_bytes()[..=extra as usize].to_vec();
        }
    }
    let mut out = vec![0xFF];
    out.extend_from_slice(&value.to_le_bytes());
    out
}

fn string(text: &str) -> Vec<u8> {
    [text.as_bytes(), &[0]].concat()
}

fn words(values: &[usize]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|&value| (value as u32).to_le_bytes())
        .collect()
}

fn block_info(kind: u64, offset: Option<u64>, body: &[u8], tables: &CrcTables) -> Vec<u8> {
    let len = number(body.len() as u64);
    let offset = offset.map(number).unwrap_or_default();
    let crc = checksum(tables, body).to_le_bytes();
    [
        &number(kind)[..],
        &string("storing"),
        &offset,
        &len,
        &len,
        &crc,
    ]
    .concat()
}

fn control(kind: u64, body: &[u8], tables: &CrcTables) -> Vec<u8> {
    let descriptor = [&MAGIC[..], &block_info(kind, None, body, tables)].concat();
    let crc = checksum(tables, &descriptor).to_le_bytes();
    [body, &descriptor, &crc].concat()
}

#[derive(Clone, Copy)]
struct File<'a> {
    folder: usize,
    name: &'a str,
    data: &'a [u8],
    // Size to list if not that of `data`.
    claimed: u64,
    is_directory: bool,
}

const fn file<'a>(folder: usize, name: &'a str, data: &'a [u8]) -> File<'a> {
    File {
        folder,
        name,
        data,
        claimed: data.len() as u64,
        is_directory: false,
    }
}

struct Packed<'a> {
    method: &'a str,
    body: Vec<u8>,
    files: Vec<File<'a>>,
}

fn archive_with(folders: &[&str], blocks: &[Packed<'_>], tables: &CrcTables) -> Vec<u8> {
    let mut out = control(BLOCK_HEADER, b"ArC\x01\0\0\x06\x07", tables);
    let starts: Vec<usize> = blocks
        .iter()
        .map(|block| {
            let start = out.len();
            out.extend_from_slice(&block.body);
            start
        })
        .collect();
    let at = out.len();
    let files = || blocks.iter().flat_map(|block| &block.files);

    let mut directory = number(blocks.len() as u64);
    let mut add = |bytes: Vec<u8>| directory.extend_from_slice(&bytes);
    blocks
        .iter()
        .for_each(|b| add(number(b.files.len() as u64)));
    blocks.iter().for_each(|b| add(string(b.method)));
    starts.iter().for_each(|s| add(number((at - s) as u64)));
    blocks.iter().for_each(|b| add(number(b.body.len() as u64)));
    add(number(folders.len() as u64));
    folders.iter().for_each(|f| add(string(f)));
    files().for_each(|f| add(string(f.name)));
    files().for_each(|f| add(number(f.folder as u64)));
    files().for_each(|f| add(number(f.claimed)));
    files().for_each(|_| add(1_498_076_432u32.to_le_bytes().to_vec()));
    files().for_each(|f| add(vec![u8::from(f.is_directory)]));
    files().for_each(|f| add(checksum(tables, f.data).to_le_bytes().to_vec()));
    add(vec![0]);

    out.extend_from_slice(&control(BLOCK_DIRECTORY, &directory, tables));
    let end = out.len();
    let records = [
        number(1),
        block_info(BLOCK_DIRECTORY, Some((end - at) as u64), &directory, tables),
        vec![0; 4],
    ]
    .concat();
    out.extend_from_slice(&control(BLOCK_FOOTER, &records, tables));
    out
}

fn archive(blocks: &[Packed<'_>]) -> Vec<u8> {
    archive_with(&["", "Dir/Sub"], blocks, &IEEE_TABLES)
}

fn stored(files: Vec<File<'_>>) -> Packed<'_> {
    Packed {
        method: "storing",
        body: files.iter().flat_map(|f| f.data.to_vec()).collect(),
        files,
    }
}

fn container(data: &[u8]) -> FreeArcContainer {
    FreeArcContainer::from_bytes(data, "t.arc".to_string(), 8).unwrap()
}

fn listing(container: &FreeArcContainer) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    container
        .visit(&mut |entry| {
            out.push((entry.path.to_string(), entry.data.to_vec()));
            Ok(true)
        })
        .unwrap();
    out
}

fn frame_stored(data: &[u8]) -> Vec<u8> {
    [&words(&[u32::MAX as usize, data.len()])[..], data].concat()
}

fn frame_lz4(size: usize, block: &[u8]) -> Vec<u8> {
    [&words(&[size, block.len() + 1])[..], &[1], block].concat()
}

fn frames(list: &[Vec<u8>]) -> Vec<u8> {
    [words(&[0]), list.concat()].concat()
}

// (match length, distance) records with N + 1 literal runs.
fn chunk(matches: &[(usize, usize)], literals: &[&[u8]]) -> Vec<u8> {
    let mut body = words(&[matches.len()]);
    body.extend(words(&matches.iter().map(|m| m.0).collect::<Vec<_>>()));
    body.extend(words(&matches.iter().map(|m| m.1).collect::<Vec<_>>()));
    body.extend(words(&literals.iter().map(|l| l.len()).collect::<Vec<_>>()));
    body.extend(literals.concat());
    [words(&[body.len()]), body].concat()
}

fn rep(window: usize, chunks: &[Vec<u8>]) -> Vec<u8> {
    [words(&[window]), chunks.concat(), words(&[0])].concat()
}

fn drain(mut stream: Stream<'_>) -> Decoded<Vec<u8>> {
    let mut out = Vec::new();
    let mut piece = Vec::new();
    while stream.next(&mut piece)? {
        out.extend_from_slice(&piece);
    }
    Ok(out)
}

fn decode(method: &str, packed: &[u8]) -> Decoded<Vec<u8>> {
    decode_sized(method, packed, 0)
}

const REP: &str = "rep:64mb:h28:a99+4x4:lz4";

#[test]
fn real_lzma_footer_decodes() {
    let at = REAL_FOOTER.windows(4).position(|w| w == MAGIC).unwrap();
    let footer = footer_at(&REAL_FOOTER, at, &ALTERNATE_TABLES, &Work::new(FOOTER_WORK)).unwrap();
    assert_eq!(footer.start, 0);
    let records = footer.controls;
    let summary: Vec<_> = records
        .iter()
        .map(|(c, offset)| (c.kind, c.method.as_str(), *offset, c.original, c.packed))
        .collect();
    assert_eq!(
        summary,
        [
            (BLOCK_HEADER, "storing", 14_985_018_691, 8, 8),
            (
                BLOCK_DIRECTORY,
                "lzma:1mb:normal:bt4:32",
                8626,
                25_890,
                8585
            ),
        ]
    );
    assert_eq!(records[0].0.crc, 0xA3DE_C8D7);
    assert_eq!(
        checksum(&ALTERNATE_TABLES, b"ArC\x01\0\0\x06\x07"),
        0xA3DE_C8D7
    );
    assert!(footer_at(&REAL_FOOTER, at, &IEEE_TABLES, &Work::new(FOOTER_WORK)).is_err());
}

#[test]
fn numbers_round_trip() {
    for value in [
        0,
        1,
        127,
        128,
        25_890,
        14_985_010_034,
        1 << 55,
        1 << 56,
        u64::MAX,
    ] {
        let bytes = number(value);
        let mut reader = Reader::new(&bytes);
        assert_eq!(reader.number(), Ok(value));
        assert_eq!(reader.pos, bytes.len());
        assert!(Reader::new(&bytes[..bytes.len() - 1]).number().is_err());
    }
}

#[test]
fn lists_files_and_skips_folders_with_either_polynomial() {
    for tables in [&IEEE_TABLES, &ALTERNATE_TABLES] {
        let mut folder = file(0, "Dir", b"");
        folder.is_directory = true;
        let blocks = [
            stored(vec![folder]),
            stored(vec![
                file(0, "a.txt", b"hello"),
                file(1, "empty", b""),
                file(1, "..\\b", b"world"),
            ]),
        ];
        let data = archive_with(&["", "Dir/Sub"], &blocks, tables);
        assert_eq!(
            detect_format("x.bin", Some(&data)),
            Some(ContainerFormat::FreeArc)
        );
        let opened = container(&data);
        assert_eq!(opened.info().entry_count, Some(3));
        let found = listing(&opened);
        assert_eq!(found[0], ("t.arc/a.txt".to_string(), b"hello".to_vec()));
        assert_eq!(found[1], ("t.arc/Dir/Sub/empty".to_string(), Vec::new()));
        assert_eq!(found[2].1, b"world");
        assert!(!found[2].0.contains('\\'));
        assert_eq!(opened.skipped_entries(), None);
        // Visiting again starts over.
        assert_eq!(listing(&opened), found);
    }
}

#[test]
fn metadata_has_method_and_utc_time() {
    let opened = container(&archive(&[stored(vec![file(0, "a", b"1")])]));
    opened
        .visit(&mut |entry| {
            let metadata = entry.metadata.unwrap();
            assert_eq!(metadata.compression_method.as_deref(), Some("storing"));
            assert_eq!(metadata.modified, Some(Timestamp::utc(1_498_076_432)));
            Ok(true)
        })
        .unwrap();
}

#[test]
fn rep_over_frames_spans_frames_chunks_and_members() {
    let packed = rep(
        8,
        &[
            // "abcd", 6 from 4 back (overlapping), "xy".
            chunk(&[(6, 4)], &[b"abcd", b"xy"]),
            // Reaches into the previous chunk, after the window has wrapped.
            chunk(&[(3, 8), (5, 1)], &[b"", b"z", b""]),
        ],
    );
    let plain = b"abcdabcdabxyabczzzzzz";
    let (head, tail) = packed.split_at(13);
    let body = frames(&[frame_stored(head), frame_stored(tail)]);
    assert_eq!(decode(REP, &body).unwrap(), plain);

    let opened = container(&archive(&[Packed {
        method: REP,
        body,
        files: vec![file(0, "one", &plain[..7]), file(0, "two", &plain[7..])],
    }]));
    let found: Vec<_> = listing(&opened).into_iter().map(|f| f.1).collect();
    assert_eq!(found, [plain[..7].to_vec(), plain[7..].to_vec()]);
}

#[test]
fn rep_matches_a_plain_copy_for_every_distance() {
    let literal: Vec<u8> = (0..40u8).collect();
    for window in [40, 41, 64] {
        for distance in 1..=40 {
            let packed = rep(window, &[chunk(&[(100, distance)], &[&literal, b"!"])]);
            let mut want = literal.clone();
            for _ in 0..100 {
                want.push(want[want.len() - distance]);
            }
            want.push(b'!');
            assert_eq!(decode("rep+storing", &packed).unwrap(), want);
        }
    }
}

#[test]
fn lz4_frames_decode() {
    // 1 literal, 19 + 1 bytes from 1 back, then 2 last literals.
    let block = [0x1F, b'a', 1, 0, 1, 0x20, b'b', b'c'];
    let plain = [&[b'a'; 21][..], b"bc"].concat();
    let body = frames(&[frame_lz4(23, &block), frame_stored(b"raw")]);
    assert_eq!(
        decode("4x4:lz4", &body).unwrap(),
        [&plain[..], b"raw"].concat()
    );
    // 15 + 5 literals.
    let long = [&[0xF0, 5][..], &[7; 20]].concat();
    assert_eq!(
        decode("4x4:lz4", &frames(&[frame_lz4(20, &long)])).unwrap(),
        [7; 20]
    );
}

#[test]
fn damaged_streams_are_errors() {
    for bad in [
        frames(&[frame_lz4(9, &[0x10, b'a'])]),       // wrong size
        frames(&[frame_lz4(5, &[0x10, b'a', 0, 0])]), // zero distance
        frames(&[frame_lz4(5, &[0x10, b'a', 2, 0])]), // before the start
        frames(&[frame_lz4(3, &[0x10, b'a', 1, 0])]), // too long
        frames(&[frame_lz4(1, &[0xF0, 255])]),        // length cut off
        frames(&[[&words(&[1, 3])[..], &[2, 0x10, b'a']].concat()]), // lead byte
        frames(&[words(&[1, 0])]),
        frames(&[words(&[u32::MAX as usize, 9])]),
        words(&[7]),
        vec![0, 0],
    ] {
        assert!(decode("4x4:lz4", &bad).is_err(), "{bad:?}");
    }
    for bad in [
        rep(0, &[]),
        rep(8, &[chunk(&[(1, 0)], &[b"a", b""])]),
        rep(8, &[chunk(&[(1, 2)], &[b"a", b""])]),
        rep(8, &[chunk(&[(1, 9)], &[b"0123456789", b""])]),
        rep(8, &[words(&[4, 0])]),
        rep(8, &[words(&[8, 9, 0])]),
        rep(8, &[words(&[8, 0, 5])]),
        rep(8, &[words(&[u32::MAX as usize])]),
        words(&[8]),
        [rep(8, &[]), vec![0]].concat(),
    ] {
        assert!(decode("rep+storing", &bad).is_err(), "{bad:?}");
    }
}

#[test]
fn unsupported_blocks_are_reported_and_others_read() {
    for (method, why) in [
        (
            "rep:1mb+srep:m3f",
            "uses unsupported compression method 'srep:m3f'",
        ),
        (
            "4x4:b1mb:lpaq8:7",
            "uses unsupported compression method 'lpaq8:7'",
        ),
        ("", "uses unsupported compression method ''"),
        (
            "lzma+aes-256/ctr:n1000:s00ff",
            "is encrypted with aes-256/ctr",
        ),
        ("srep+blowfish-448", "is encrypted with blowfish-448"),
        ("fake", "is not stored in the archive"),
        ("crc", "is not stored in the archive"),
        ("lzma", "has damaged compressed data"),
        ("rep", "has damaged compressed data"),
        ("lzma:lc9", "has damaged compressed data"),
    ] {
        let opened = container(&archive(&[
            Packed {
                method,
                body: b"??".to_vec(),
                files: vec![file(0, "x", b"1"), file(1, "none", b""), file(0, "y", b"2")],
            },
            stored(vec![file(0, "z", b"3")]),
        ]));
        assert_eq!(
            listing(&opened),
            [
                ("t.arc/Dir/Sub/none".to_string(), Vec::new()),
                ("t.arc/z".to_string(), b"3".to_vec())
            ]
        );
        assert_eq!(
            opened.skipped_entries().unwrap(),
            format!("'x' {why} (and 1 more)")
        );
    }
}

#[test]
fn data_an_external_program_left_alone_is_read() {
    let member = || vec![file(0, "x", b"data")];
    let open = |method, body: &[u8]| {
        container(&archive(&[Packed {
            method,
            body: body.to_vec(),
            files: member(),
        }]))
    };
    assert_eq!(listing(&open("srep:m3f", b"\0data"))[0].1, b"data");
    assert_eq!(listing(&open("srep+storing", b"\0data"))[0].1, b"data");
    for body in [&b"\x01data"[..], b"\0dat", b"\0dato"] {
        let opened = open("srep", body);
        assert!(listing(&opened).is_empty());
        assert_eq!(
            opened.skipped_entries().unwrap(),
            "'x' uses unsupported compression method 'srep'"
        );
    }
}

#[test]
fn damage_spares_the_members_before_it_in_the_same_piece() {
    let packed = rep(8, &[chunk(&[(3, 1), (3, 9)], &[b"abc", b"d", b""])]);
    let opened = container(&archive(&[Packed {
        method: "rep",
        body: packed,
        files: vec![file(0, "x", b"abcccc"), file(0, "y", b"dddd")],
    }]));
    assert_eq!(listing(&opened).len(), 1);
    assert_eq!(
        opened.skipped_entries().unwrap(),
        "'y' has damaged compressed data"
    );
}

#[test]
fn a_bad_checksum_leaves_out_one_member() {
    let mut data = archive(&[stored(vec![
        file(0, "x", b"first"),
        file(1, "y", b"second"),
        file(0, "z", b"third"),
    ])]);
    let at = data.windows(6).position(|w| w == b"second").unwrap();
    data[at] ^= 1;
    let opened = container(&data);
    let found: Vec<_> = listing(&opened).into_iter().map(|f| f.0).collect();
    assert_eq!(found, ["t.arc/x", "t.arc/z"]);
    assert_eq!(
        opened.skipped_entries().unwrap(),
        "'Dir/Sub/y' fails its CRC check"
    );
}

#[test]
fn a_short_block_keeps_the_members_before_the_end() {
    let mut block = stored(vec![file(0, "x", b"first"), file(0, "y", b"second")]);
    block.body.truncate(8);
    let opened = container(&archive(&[block]));
    assert_eq!(listing(&opened).len(), 1);
    assert_eq!(opened.skipped_entries().unwrap(), "'y' is truncated");
}

#[test]
fn a_repeated_match_cannot_exceed_the_budget() {
    let size = 64 << 20;
    let zeros = vec![0; size];
    let opened = container(&archive(&[Packed {
        method: "rep+storing",
        body: rep(1 << 20, &[chunk(&[(size - 1, 1)], &[&[0], b""])]),
        files: vec![file(0, "bomb", &zeros)],
    }]));
    assert!(listing(&opened).is_empty());
    assert_eq!(
        opened.skipped_entries().unwrap(),
        "'bomb' exceeds the output budget of the archive"
    );
}

#[test]
fn hostile_archives_fail_without_panicking() {
    let data = archive(&[
        stored(vec![file(1, "a", b"hello")]),
        Packed {
            method: REP,
            body: frames(&[frame_stored(&rep(8, &[chunk(&[(6, 4)], &[b"abcd", b""])]))]),
            files: vec![file(0, "b", b"abcdabcdab")],
        },
    ]);
    assert_eq!(listing(&container(&data)).len(), 2);
    for len in 0..data.len() {
        assert!(FreeArcContainer::from_bytes(&data[..len], String::new(), 8).is_err());
    }
    for at in 0..data.len() {
        for flip in [1, 0x80, 0xFF] {
            let mut bad = data.clone();
            bad[at] ^= flip;
            if let Ok(opened) = FreeArcContainer::from_bytes(&bad, String::new(), 8) {
                listing(&opened);
            }
        }
    }
    // A damaged directory whose checksums are right.
    let directory = [number(1), number(1 << 40), string("storing")].concat();
    let mut memory = Memory(1 << 60);
    let listed = read_directory(
        &directory,
        100,
        &mut Vec::new(),
        &mut Vec::new(),
        &mut memory,
    );
    assert!(listed.is_err());
}

#[test]
fn appended_bytes_do_not_hide_the_footer() {
    let mut data = archive(&[stored(vec![file(0, "a", b"1")])]);
    data.extend_from_slice(&[0; 300]);
    assert_eq!(listing(&container(&data)).len(), 1);
}

#[test]
fn self_extractors_are_found_from_their_end() {
    let inner = archive(&[stored(vec![file(0, "a", b"1")])]);
    // The stub has the signature, and even a whole header, as data.
    let stub = [b"MZ", &[0x90; 70][..], &MAGIC, &inner[..31], &[0; 50]].concat();
    let mut data = [&stub[..], &inner].concat();
    // `archive` leaves the header out of its footer; such files are not taken.
    assert!(!is_freearc_archive(&data));

    let real = std::fs::read(testdata("archives/v051-chain.arc")).unwrap();
    for (magic, claimed) in [(&b"MZ"[..], true), (b"\x7FELF", true), (b"XX", false)] {
        data = [magic, &stub[4..], &real].concat();
        assert_eq!(is_freearc_archive(&data), claimed);
        assert_eq!(
            detect_format("setup.exe", Some(&data)) == Some(ContainerFormat::FreeArc),
            claimed
        );
    }
    data = [&stub[..], &real].concat();
    assert_eq!(listing(&container(&data)), listing(&container(&real)));
    data.extend_from_slice(&[0; 100]);
    assert!(is_freearc_archive(&data));
    // Without its footer nothing leads to the archive.
    data.truncate(data.len() - 140);
    assert!(!is_freearc_archive(&data));

    let locked = std::fs::read(testdata("archives/v051-headers-encrypted.arc")).unwrap();
    assert!(is_freearc_archive(&[&stub[..], &locked].concat()));
}

#[test]
fn the_footer_of_a_stored_archive_is_not_taken() {
    let inner = std::fs::read(testdata("archives/v051-stored.arc")).unwrap();
    let mut data = archive(&[stored(vec![file(0, "inner.arc", &inner)])]);
    assert_eq!(listing(&container(&data)).len(), 1);
    data.truncate(data.len() - 1);
    assert!(FreeArcContainer::from_bytes(&data, String::new(), 8).is_err());
}

#[test]
fn encrypted_headers_are_an_error() {
    let data = std::fs::read(testdata("archives/v051-headers-encrypted.arc")).unwrap();
    assert!(is_freearc_archive(&data));
    let error = FreeArcContainer::from_bytes(&data, String::new(), 8).err();
    assert!(matches!(error, Some(Error::UnsupportedFormat { .. })));
    assert!(error.unwrap().to_string().contains("encrypted"));
}

fn testdata(name: &str) -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("testdata/freearc")
        .join(name)
}

// (method, packed, plain) from the table in `testdata/freearc/README.md`.
fn vectors() -> Vec<(String, Vec<u8>, Vec<u8>)> {
    let table = std::fs::read_to_string(testdata("README.md")).unwrap();
    let found: Vec<_> = table
        .lines()
        .filter(|line| line.starts_with("| `streams/"))
        .map(|line| {
            let cells: Vec<_> = line
                .split('|')
                .map(|cell| cell.trim().trim_matches('`'))
                .collect();
            let read = |name| std::fs::read(testdata(name)).unwrap();
            let (packed, plain) = (read(cells[1]), read(cells[4]));
            assert_eq!(packed.len().to_string(), cells[3]);
            assert_eq!(plain.len().to_string(), cells[5]);
            assert_eq!(format!("{:08X}", checksum(&IEEE_TABLES, &plain)), cells[6]);
            (cells[2].to_string(), packed, plain)
        })
        .collect();
    assert_eq!(
        found.len(),
        std::fs::read_dir(testdata("streams")).unwrap().count()
    );
    found
}

fn decode_sized(method: &str, packed: &[u8], size: usize) -> Decoded<Vec<u8>> {
    let work = Work::new(1 << 30);
    drain(open(method, packed, size as u64, &work)?)
}

#[test]
fn vectors_decode() {
    for (method, packed, plain) in vectors() {
        let decoded = decode_sized(&method, &packed, plain.len());
        assert!(decoded.as_ref() == Ok(&plain), "{method}: {decoded:?}");
        // As the inner method of a frame, and behind another link.
        let framed = frames(&[
            [&words(&[plain.len(), packed.len()])[..], &packed].concat(),
            frame_stored(b"end"),
        ]);
        let inner = method.split('+').count() == 1 && !method.starts_with("4x4");
        // LZ4 frames have another layout than its streams.
        if inner && !method.starts_with("lz4") {
            let method = format!("4x4:b1mb:t2:{method}");
            let decoded = decode_sized(&method, &framed, plain.len() + 3);
            assert_eq!(decoded, Ok([&plain[..], b"end"].concat()), "{method}");
        }
    }
}

#[test]
fn damaged_vectors_do_not_panic() {
    for (method, packed, plain) in vectors() {
        let limit = plain.len();
        for len in 0..packed.len() {
            let _ = decode_sized(&method, &packed[..len], limit);
        }
        for at in 0..packed.len() {
            for flip in [0x01, 0x80, 0xFF] {
                let mut bad = packed.clone();
                bad[at] ^= flip;
                if let Ok(mut stream) = open(&method, &bad, limit as u64, &Work::new(1 << 24)) {
                    let mut piece = Vec::new();
                    let mut total = 0;
                    // The reader stops as soon as it has the block's size.
                    while total <= limit && stream.next(&mut piece) == Ok(true) {
                        total += piece.len();
                    }
                }
            }
        }
    }
}

#[test]
fn method_strings_are_read_in_every_form() {
    let packed = std::fs::read(testdata("streams/lzma-lc1-lp2-pb1.bin")).unwrap();
    let plain = std::fs::read(testdata("plain/text.txt")).unwrap();
    for method in [
        "lzma:64k:lc1:lp2:pb1",
        "lzma:64kb:h64mb:max:bt4:128:mc16:pb1:lc1:lp2",
        "lzma:pb=1:lp=2:lc=1:d16",
        "lzma:d64kb:pb1:lc1:lp2",
        "lzma:96mb:ultra:hc4:32:pb1:lc1:lp2",
        "copy+lzma:pb1:lc1:lp2+storing",
    ] {
        let decoded = decode_sized(method, &packed, plain.len());
        assert_eq!(decoded.as_ref(), Ok(&plain), "{method}");
    }
    for method in ["lzma:lc", "lzma:lc9:lp2:pb1", "lzma:lc300", "lzma"] {
        assert_ne!(
            decode_sized(method, &packed, plain.len()),
            Ok(plain.clone())
        );
    }
    for method in ["4x4:4x4:lz4", "4x4:b1kb:4x4:b1kb:lzma"] {
        assert!(decode(method, &frames(&[])).is_err(), "{method}");
    }
    let branches = std::fs::read(testdata("streams/exe.bin")).unwrap();
    assert_eq!(decode("bcj", &branches), decode("exe", &branches));
}

#[test]
fn lzma_that_is_not_the_first_link_ends_at_its_marker() {
    let packed = std::fs::read(testdata("streams/lzma.bin")).unwrap();
    let plain = std::fs::read(testdata("plain/text.txt")).unwrap();
    let empty = std::fs::read(testdata("streams/lzma-empty.bin")).unwrap();
    for method in ["mm+lzma", "tta+lzma", "rep+lzma", "dict+lzma:1mb"] {
        assert_eq!(decode(method, &empty), Ok(Vec::new()), "{method}");
        assert!(decode(method, &empty[..9]).is_err(), "{method}");
        let trailing = [&empty[..], &[0]].concat();
        assert!(decode(method, &trailing).is_err(), "{method}");
    }
    // More or less output than the block has.
    assert!(decode_sized("lzma", &packed, plain.len() - 1).is_err());
    assert!(decode_sized("lzma", &packed, plain.len() + 1).is_err());
}

#[test]
fn lz4_distances_may_be_byte_swapped() {
    // 200 literals, 60 from 150 back, 5 literals.
    let block = |distance: [u8; 2]| {
        let literals: Vec<u8> = (0..200).collect();
        [
            &[0xFF, 185][..],
            &literals,
            &distance,
            &[41, 0x50],
            b"tail!",
        ]
        .concat()
    };
    let mut plain: Vec<u8> = (0..200).collect();
    plain.extend_from_within(50..110);
    plain.extend_from_slice(b"tail!");
    for distance in [[150, 0], [0, 150]] {
        let block = block(distance);
        let body = frames(&[frame_lz4(plain.len(), &block)]);
        assert_eq!(decode("4x4:lz4", &body).as_ref(), Ok(&plain));
        let body = [&[1][..], &words(&[block.len()]), &block].concat();
        assert_eq!(decode("lz4", &body).as_ref(), Ok(&plain));
    }
}

#[test]
fn exe_leaves_the_tail_the_original_leaves() {
    // (stream length, position of the opcode, whether it is converted)
    for (len, at, converted) in [
        (5, 0, false),
        (6, 1, true),
        (6, 0, true),
        (262_144, 262_139, true),
        (262_145, 262_140, false),
        (262_146, 262_141, true),
        (524_285, 524_280, false),
        (524_286, 524_281, true),
    ] {
        let mut data = vec![0x11; len];
        data[at] = 0xE8;
        data[at + 1..at + 5].copy_from_slice(&(at as u32 + 5 + 0x1234).to_le_bytes());
        let mut want = data.clone();
        if converted {
            want[at + 1..at + 5].copy_from_slice(&0x1234u32.to_le_bytes());
        }
        // Compared by value only: the data is long.
        assert!(decode("exe", &data) == Ok(want), "{len} {at}");
    }
}

#[test]
fn intermediate_stages_cannot_explode() {
    let work = Work::new(4 << 20);
    let error = drain(open("delta+rep", &zeros(8 << 20), 0, &work).unwrap()).unwrap_err();
    assert_eq!(error, NO_BUDGET);
    assert_eq!(work.left(), 0);

    // However large the archive says its files are, and shared by all blocks.
    let mut huge = file(0, "huge", b"");
    huge.claimed = 1 << 40;
    let bomb = || Packed {
        method: "delta+rep",
        body: zeros(1 << 30),
        files: vec![huge],
    };
    let opened = container(&archive(&[
        bomb(),
        bomb(),
        stored(vec![file(0, "after", b"x")]),
        stored(vec![file(0, "empty", b"")]),
    ]));
    assert_eq!(listing(&opened), []);
    assert_eq!(
        opened.skipped_entries().unwrap(),
        "'huge' exceeds the output budget of the archive (and 3 more)"
    );
}

// `rep` data for `size` zero bytes, which `delta` makes nothing of.
fn zeros(size: usize) -> Vec<u8> {
    rep(1 << 20, &[chunk(&[(size - 1, 1)], &[&[0], b""])])
}

#[test]
fn a_block_over_the_budget_ends_the_visit() {
    let bomb = Packed {
        method: "lz4:b256mb",
        body: {
            // A literal, then 40 MiB from 1 back.
            let mut block = vec![0x1F, 0, 1, 0];
            block.extend(vec![255; (40 << 20) / 255]);
            block.push(0);
            [&[1][..], &words(&[block.len()]), &block].concat()
        },
        files: vec![file(0, "x", b"1")],
    };
    let packed = bomb.body.len() as u64;
    let block = Block {
        method: "lz4:b256mb".to_string(),
        start: 0,
        packed: bomb.body.len(),
        members: Vec::new(),
    };
    let (mut budget, work) = (OUTPUT_FLOOR, Work::new(packed * 2));
    let mut solid = Solid::open(&block, &bomb.body, budget, &work);
    assert_eq!(solid.member(1, None, &mut budget), Err(OVER_BUDGET));
    assert_eq!(budget, 0);
    let mut stored = Solid::open(&block, &bomb.body, budget, &work);
    assert_eq!(stored.member(1, None, &mut budget), Err(OVER_BUDGET));
}

#[test]
fn footer_candidates_share_a_budget() {
    let payload = zeros(1 << 20);
    let mut data = [b"MZ", &payload[..]].concat();
    for _ in 0..200 {
        let mut descriptor = MAGIC.to_vec();
        descriptor.extend(number(BLOCK_FOOTER));
        descriptor.extend(string("delta+rep"));
        descriptor.extend(number(100));
        descriptor.extend(number(data.len() as u64 - 2));
        descriptor.extend([0; 4]);
        let crc = checksum(&IEEE_TABLES, &descriptor).to_le_bytes();
        data.extend([&descriptor[..], &crc].concat());
    }
    // Each fails after a decoded megabyte.
    let work = Work::new(FOOTER_WORK);
    let read = read_footer(&data, &IEEE_TABLES, false, &work);
    assert_eq!(read.err(), Some(NO_BUDGET));
    assert_eq!(work.left(), 0);
    assert!(!is_freearc_archive(&data));
}

#[test]
fn damaged_directories_use_up_memory_for_the_rest() {
    let mut out = control(BLOCK_HEADER, b"ArC\x01\0\0\x06\x07", &IEEE_TABLES);
    let start = out.len();
    let bomb = zeros(LISTING_FLOOR as usize - 100);
    out.extend_from_slice(&bomb);
    let good = out.len();
    // No blocks and no folders.
    let directory = vec![0; 3];
    out.extend_from_slice(&control(BLOCK_DIRECTORY, &directory, &IEEE_TABLES));
    let end = out.len();
    let bad = [
        number(BLOCK_DIRECTORY),
        string("rep"),
        number((end - start) as u64),
        number(LISTING_FLOOR - 1),
        number(bomb.len() as u64),
        vec![0; 4],
    ]
    .concat();
    let records = |bad: &[u8]| {
        [
            &number(2)[..],
            bad,
            &block_info(
                BLOCK_DIRECTORY,
                Some((end - good) as u64),
                &directory,
                &IEEE_TABLES,
            ),
            &[0; 4],
        ]
        .concat()
    };
    let archive = [
        &out[..],
        &control(BLOCK_FOOTER, &records(&bad), &IEEE_TABLES),
    ]
    .concat();
    assert!(FreeArcContainer::from_bytes(&archive, String::new(), 8).is_err());
}

#[test]
fn listings_are_charged_for_the_memory_they_take() {
    let read = |directory: &[u8], memory: u64| {
        let (mut folders, mut blocks) = (Vec::new(), Vec::new());
        read_directory(directory, 0, &mut folders, &mut blocks, &mut Memory(memory))
    };
    // Items of a byte or a few in the archive.
    let folders = [&number(0)[..], &number(10_000), &[0; 10_000], &[0]].concat();
    let blocks = [&number(10_000)[..], &[0; 40_000], &[0; 2]].concat();
    for directory in [folders, blocks] {
        assert_eq!(read(&directory, 10 << 20), Ok(()));
        assert!(read(&directory, 100_000).is_err());
    }
}

#[test]
fn long_folder_names_are_not_repeated_for_every_file() {
    let folder = "f".repeat(1 << 20);
    let names: Vec<_> = (0..400).map(|index| format!("File{index}")).collect();
    let files = names.iter().map(|name| file(1, name, b"")).collect();
    let plain = archive_with(&["", &folder], &[stored(files)], &IEEE_TABLES);
    // The same with the folder name packed, so that the archive is small.
    let (header, rest) = plain.split_at(31);
    let run = rest.windows(9).position(|w| w == b"fffffffff").unwrap() + 1;
    let after = run + folder.len() - 1;
    let len = after + rest[after..].windows(4).position(|w| w == MAGIC).unwrap();
    let matches = [(folder.len() - 1, 1)];
    let body = rep(
        1 << 20,
        &[chunk(&matches, &[&rest[..run], &rest[after..len]])],
    );
    let info = |offset: Option<usize>| {
        [
            number(BLOCK_DIRECTORY),
            string("rep"),
            offset.map(|at| number(at as u64)).unwrap_or_default(),
            number(len as u64),
            number(body.len() as u64),
            checksum(&IEEE_TABLES, &rest[..len]).to_le_bytes().to_vec(),
        ]
        .concat()
    };
    let descriptor = [&MAGIC[..], &info(None)].concat();
    let crc = checksum(&IEEE_TABLES, &descriptor).to_le_bytes();
    let block = [&body[..], &descriptor, &crc].concat();
    let records = [number(1), info(Some(block.len())), vec![0; 4]].concat();
    let footer = control(BLOCK_FOOTER, &records, &IEEE_TABLES);
    let data = [header, &block, &footer].concat();
    let opened = container(&data);
    let path = format!("{folder}/file399").to_uppercase();
    assert!(opened.find(&path).is_some_and(|named| named.alone));
    assert!(!opened.has_file("file399"));
    // The paths of all files are more than the visit may produce.
    let mut seen = 0;
    opened
        .visit(&mut |_| {
            seen += 1;
            Ok(true)
        })
        .unwrap();
    assert!((50..100).contains(&seen), "{seen}");
    let message = opened.skipped_entries().unwrap();
    assert!(message.ends_with(&format!("(and {} more)", 400 - seen - 1)));
}

#[test]
fn many_files_are_counted_and_found_without_a_scan() {
    let names: Vec<_> = (0..60_000).map(|index| format!("{index}")).collect();
    let files = names.iter().map(|name| file(0, name, b"1")).collect();
    let opened = container(&archive(&[stored(files)]));
    // Billions of steps if each call went through the files.
    let start = std::time::Instant::now();
    for name in &names {
        assert_eq!(opened.info().entry_count, Some(60_000));
        assert_eq!(opened.read_file(name).as_deref(), Some(&b"1"[..]));
    }
    assert!(start.elapsed().as_secs() < 20);
}

#[test]
fn sidecars_of_a_block_are_decoded_together() {
    let plain = b"onetwothree";
    let opened = container(&archive(&[Packed {
        method: "rep",
        body: rep(64, &[chunk(&[], &[plain])]),
        files: vec![
            file(0, "._a.x", &plain[..3]),
            file(0, "a.x", &plain[3..6]),
            file(1, "._b.y", b"THREE"),
        ],
    }]));
    let read = |path| opened.read_file(path).map(Cow::into_owned);
    assert_eq!(read("._a.x").unwrap(), b"one");
    // Room for what is kept, but not to decode the block again.
    opened.lookup_work.store(2, Ordering::Relaxed);
    assert_eq!(read("dir/sub/._B.y"), None);
    assert_eq!(opened.skipped_entries(), None);
    assert_eq!(read("._a.x").unwrap(), b"one");
    assert_eq!(read("._a.x"), None);
    assert!(opened.skipped_entries().unwrap().contains("1 lookups"));
}

#[test]
fn depth_zero_and_foreign_data_are_rejected() {
    let data = archive(&[]);
    assert!(matches!(
        FreeArcContainer::from_bytes(&data, String::new(), 0),
        Err(Error::MaxDepthExceeded)
    ));
    assert!(!is_freearc_archive(b"ArC\x01"));
    assert!(!is_freearc_archive(&[0; 64]));
    assert!(FreeArcContainer::from_bytes(&[0; 64], String::new(), 8).is_err());
}

#[test]
fn loader_reads_paths_and_nested_archives() {
    let inner = archive(&[stored(vec![file(1, "deep.txt", b"deep")])]);
    let outer = archive(&[stored(vec![
        file(0, "inner.arc", &inner),
        file(0, "top.txt", b"top"),
    ])]);
    let directory = std::env::temp_dir().join(format!("unretro-freearc-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join("setup-1.bin");
    std::fs::write(&path, &outer).unwrap();
    for loader in [
        Loader::from_path(&path),
        Loader::from_bytes(outer, "setup-1.bin"),
    ] {
        let mut found = Vec::new();
        loader
            .visit(EntryType::Leaves, |entry| {
                let name = entry.path.rsplit_once("setup-1.bin/").unwrap().1;
                found.push((name.to_string(), entry.data.to_vec()));
                Ok(VisitAction::Continue)
            })
            .unwrap();
        assert_eq!(
            found,
            [
                ("inner.arc/Dir/Sub/deep.txt".to_string(), b"deep".to_vec()),
                ("top.txt".to_string(), b"top".to_vec()),
            ]
        );
    }
    std::fs::remove_dir_all(&directory).unwrap();
}

#[test]
fn members_are_read_by_name() {
    let method = "rep";
    let plain = b"onetwothreefour";
    let packed = rep(64, &[chunk(&[], &[plain])]);
    let mut bad = file(1, "Set3.CAB", b"three");
    bad.data = b"THREE";
    let opened = container(&archive(&[
        stored(vec![file(0, "a.txt", b"stored"), file(1, "b", b"second")]),
        Packed {
            method,
            body: packed,
            files: vec![
                file(0, "Set1.CAB", &plain[..3]),
                file(1, "Set2.CAB", &plain[3..6]),
                bad,
                file(1, "set4.cab", &plain[11..]),
            ],
        },
        Packed {
            method: "fake",
            body: Vec::new(),
            files: vec![file(0, "gone", b"?")],
        },
        stored(vec![file(0, "twice", b"1"), file(0, "TWICE", b"2")]),
    ]));
    let read = |path| opened.read_file(path).map(Cow::into_owned);
    assert_eq!(read("A.TXT").unwrap(), b"stored");
    assert_eq!(read("dir/sub/B").unwrap(), b"second");
    for _ in 0..3 {
        assert_eq!(read("set1.cab").unwrap(), b"one");
        assert_eq!(read("Dir/Sub/set2.cab").unwrap(), b"two");
        assert_eq!(read("Dir/Sub/set3.cab"), None);
        assert_eq!(read("Dir/Sub/set4.cab").unwrap(), b"four");
    }
    assert!(!opened.has_file("gone"));
    assert!(opened.has_file("twice") && !opened.replay_matches("twice", b""));
    assert!(opened.replay_matches("a.txt", b""));
    let limited = |limit| opened.read_cue_file("Dir/Sub/x.cue", "SET2.CAB", limit);
    assert!(limited(3).is_some() && limited(2).is_none());

    // Looking for a name that is not there costs nothing; decoding does.
    let before = opened.lookup_work.load(Ordering::Relaxed);
    assert_eq!(read("Dir/Sub/set5.cab"), None);
    assert_eq!(opened.lookup_work.load(Ordering::Relaxed), before);
    opened.lookup_work.store(1, Ordering::Relaxed);
    assert!(read("a.txt").is_some());
    assert_eq!(read("a.txt"), None);
    assert_eq!(listing(&opened).len(), 7);
}
