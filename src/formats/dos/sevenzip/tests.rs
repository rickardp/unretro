use super::header::NO_MEMORY;
use super::*;
use crate::formats::common::bcj::{Arch, Bcj};
use crate::formats::common::bzip2::BunzipStream;
use crate::formats::common::lzma::Lzma2Stream;

const COPY: &[u8] = &[0x01, 0x00];

fn number(value: usize) -> Vec<u8> {
    if value < 0x80 {
        return vec![value as u8];
    }
    [&[0xFF][..], &(value as u64).to_le_bytes()].concat()
}

fn join(parts: &[&[u8]]) -> Vec<u8> {
    parts.concat()
}

pub(super) fn archive(packed: &[u8], header: &[u8]) -> Vec<u8> {
    let next = join(&[
        &(packed.len() as u64).to_le_bytes(),
        &(header.len() as u64).to_le_bytes(),
        &crc32(header).to_le_bytes(),
    ]);
    let digest = crc32(&next).to_le_bytes();
    join(&[&MAGIC, &[0, 4], &digest, &next, packed, header])
}

// Folders as stored, each with the sizes of its coders and its files.
pub(super) struct Block<'a> {
    pub(super) folder: &'a [u8],
    pub(super) sizes: &'a [usize],
    pub(super) files: &'a [&'a [u8]],
}

pub(super) fn header(packed: &[usize], blocks: &[Block<'_>]) -> Vec<u8> {
    let mut out = vec![0x01, 0x04, 0x06, 0];
    let numbers =
        |values: &mut dyn Iterator<Item = usize>| -> Vec<u8> { values.flat_map(number).collect() };
    out.extend(number(packed.len()));
    out.push(0x09);
    out.extend(numbers(&mut packed.iter().copied()));
    out.extend([0, 0x07, 0x0B]);
    out.extend(number(blocks.len()));
    out.push(0);
    blocks.iter().for_each(|block| out.extend(block.folder));
    out.push(0x0C);
    out.extend(numbers(&mut blocks.iter().flat_map(|it| it.sizes).copied()));
    out.extend([0, 0x08, 0x0D]);
    out.extend(numbers(&mut blocks.iter().map(|it| it.files.len())));
    out.push(0x09);
    out.extend(numbers(&mut blocks.iter().flat_map(|block| {
        let kept = block.files.len().saturating_sub(1);
        block.files[..kept].iter().map(|file| file.len())
    })));
    out.extend([0x0A, 1]);
    let files: Vec<_> = blocks.iter().flat_map(|it| it.files).collect();
    for file in &files {
        out.extend(crc32(file).to_le_bytes());
    }
    out.extend([0, 0, 0x05]);
    out.extend(number(files.len()));
    let mut names = vec![0];
    for index in 0..files.len() {
        let name = format!("f{index}\0");
        names.extend(name.encode_utf16().flat_map(u16::to_le_bytes));
    }
    out.push(0x11);
    out.extend(number(names.len()));
    out.extend(names);
    out.extend([0, 0]);
    out
}

fn stored(files: &[&[u8]]) -> Vec<u8> {
    let data = files.concat();
    let folder = [&[1][..], COPY].concat();
    let block = Block {
        folder: &folder,
        sizes: &[data.len()],
        files,
    };
    archive(&data, &header(&[data.len()], &[block]))
}

pub(super) fn open(data: &[u8]) -> Result<SevenZipContainer<'_>> {
    SevenZipContainer::from_bytes(data, "a.7z".into(), 1, false)
}

fn failure(data: &[u8]) -> String {
    open(data).err().expect("must be refused").to_string()
}

pub(super) fn contents(container: &dyn Container) -> Vec<(String, Vec<u8>)> {
    let mut found = Vec::new();
    container
        .visit(&mut |entry| {
            let name = entry.path.rsplit('/').next().unwrap();
            found.push((name.to_string(), entry.data.to_vec()));
            Ok(true)
        })
        .unwrap();
    found
}

// Repeats of short groups in no particular order.
pub(super) fn sample(len: usize) -> Vec<u8> {
    let mut state = 1u32;
    let mut out = Vec::new();
    while out.len() < len {
        state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        out.extend_from_slice(&(state >> 24).to_le_bytes()[..2]);
    }
    out.truncate(len);
    out
}

#[test]
fn numbers_of_all_lengths() {
    for (data, expected) in [
        (&[0x7F][..], 0x7F),
        (&[0x81, 2], 0x102),
        (&[0xC1, 2, 3], 0x1_0302),
        (&[0xFE, 1, 2, 3, 4, 5, 6, 7], 0x07_0605_0403_0201),
        (&[0xFF; 9], u64::MAX),
    ] {
        let mut reader = Reader::new(data);
        assert_eq!(reader.number(), Ok(expected));
        assert_eq!(reader.left(), 0);
        for len in 0..data.len() {
            assert!(Reader::new(&data[..len]).number().is_err());
        }
    }
}

#[test]
fn stored_files_are_visited_and_looked_up() {
    let data = stored(&[b"one", b"", b"three"]);
    let container = open(&data).unwrap();
    let names = ["f0", "f1", "f2"];
    let expected: Vec<_> = names
        .iter()
        .zip([&b"one"[..], b"", b"three"])
        .map(|(name, data)| (name.to_string(), data.to_vec()))
        .collect();
    assert_eq!(contents(&container), expected);
    assert!(matches!(
        container
            .read_file("a.7z/f2")
            .or_else(|| container.read_file("f2")),
        Some(Cow::Borrowed(b"three"))
    ));
    assert!(container.read_file("f3").is_none());
    assert!(container.skipped_entries().is_none());
}

#[test]
fn header_damage_is_refused_or_harmless() {
    let data = stored(&[b"one", b"two", b"three"]);
    let at = START_SIZE + 11;
    let header = &data[at..];
    for index in 0..header.len() {
        for value in [0, 1, 2, 0x7F, 0x80, 0xFF, header[index] ^ 1] {
            let mut bad = header.to_vec();
            bad[index] = value;
            if let Ok(container) = open(&archive(&data[START_SIZE..at], &bad)) {
                let total: usize = contents(&container).iter().map(|it| it.1.len()).sum();
                assert!(total <= 11);
            }
        }
        let cut = archive(&data[START_SIZE..at], &header[..index]);
        assert!(index == 0 || open(&cut).is_err());
    }
}

#[test]
fn counts_beyond_the_header_are_refused() {
    let huge = number(1 << 60);
    let cases = [
        join(&[&[1, 4, 6, 0], &huge, &[9, 0]]),
        join(&[&[1, 4, 7, 0x0B], &huge, &[0]]),
        join(&[&[1, 5], &huge, &[0, 0]]),
        // A folder with that many files.
        join(&[
            &[
                1, 4, 6, 0, 1, 9, 1, 0, 7, 0x0B, 1, 0, 1, 1, 0, 0x0C, 1, 0, 8, 0x0D,
            ],
            &huge,
            &[9, 1, 0, 0],
        ]),
    ];
    for case in cases {
        let message = failure(&archive(b"x", &case));
        assert!(
            message.contains("room for") || message.contains("files than contents"),
            "{message}"
        );
    }
}

#[test]
fn lists_are_held_to_a_memory_limit() {
    // Files without contents take a bit of the header each.
    let count = 40_000_000usize;
    let bits = vec![0xFF; count / 8];
    let size = number(bits.len());
    let header = join(&[&[1, 5], &number(count), &[0x0E], &size, &bits, &[0, 0]]);
    let message = failure(&archive(b"", &header));
    assert!(message.contains(NO_MEMORY), "{message}");
}

#[test]
fn coder_graphs_must_be_trees() {
    let graph = |folder: &[u8], coders: usize, packed: usize| {
        let sizes = vec![1; coders];
        let block = Block {
            folder,
            sizes: &sizes,
            files: &[b"x"],
        };
        archive(&[b'x'; 4][..packed], &header(&vec![1; packed], &[block]))
    };
    let chain = [&[2][..], COPY, COPY, &[0, 1]].concat();
    assert_eq!(contents(&open(&graph(&chain, 2, 1)).unwrap()).len(), 1);
    for (folder, coders) in [
        // One output twice, no such input or output.
        ([&[3][..], COPY, COPY, COPY, &[0, 1, 2, 1]].concat(), 3),
        ([&[2][..], COPY, COPY, &[2, 1]].concat(), 2),
        ([&[2][..], COPY, COPY, &[0, 2]].concat(), 2),
        (vec![0], 0),
    ] {
        let message = failure(&graph(&folder, coders, 1));
        assert!(message.contains("impossible way"), "{folder:?}: {message}");
    }
    // Itself, or each other. Other folders would still be good.
    for (folder, coders) in [
        ([&[2][..], COPY, COPY, &[0, 0]].concat(), 2),
        ([&[3][..], COPY, COPY, COPY, &[0, 1, 1, 0]].concat(), 3),
    ] {
        let data = graph(&folder, coders, 1);
        let container = open(&data).unwrap();
        assert!(contents(&container).is_empty());
        assert!(container.read_file("f0").is_none());
        let message = container.skipped_entries().unwrap();
        assert!(message.contains("wait for each other"), "{message}");
    }
    let many = [&[33][..], &COPY.repeat(33)].concat();
    assert!(failure(&graph(&many, 33, 1)).contains("unknown kind of coder"));
    // Two outputs.
    let old = [1, 0x11, 0, 1, 2, 0];
    assert!(failure(&graph(&old, 2, 1)).contains("unknown kind of coder"));
}

#[test]
fn packed_data_must_be_in_the_archive() {
    let folder = [&[1][..], COPY].concat();
    for size in [2, 1 << 40, usize::MAX] {
        let block = Block {
            folder: &folder,
            sizes: &[1],
            files: &[b"x"],
        };
        let message = failure(&archive(b"x", &header(&[size], &[block])));
        assert!(message.contains("outside the archive"), "{message}");
    }
    // Positions that wrap around.
    let mut bad = stored(&[b"x"]).split_off(START_SIZE + 1);
    bad.splice(3..4, number(usize::MAX));
    let message = failure(&archive(b"x", &bad));
    assert!(message.contains("outside the archive"), "{message}");
}

#[test]
fn files_must_fit_in_their_folder() {
    let folder = [&[1][..], COPY].concat();
    let block = Block {
        folder: &folder,
        sizes: &[3],
        files: &[b"four", b""],
    };
    let message = failure(&archive(b"abc", &header(&[3], &[block])));
    assert!(message.contains("larger than the data"), "{message}");
}

#[test]
fn claimed_sizes_are_not_believed() {
    let folder = [&[1][..], COPY].concat();
    for claimed in [5, 1 << 40, usize::MAX] {
        let block = Block {
            folder: &folder,
            sizes: &[claimed],
            files: &[b"a", b"?"],
        };
        let data = archive(b"abc", &header(&[3], &[block]));
        let container = open(&data).unwrap();
        assert_eq!(contents(&container), [("f0".to_string(), b"a".to_vec())]);
        let message = container.skipped_entries().unwrap();
        assert!(message.starts_with("'f1' "), "{message}");
    }
}

#[test]
fn inner_coders_have_a_budget() {
    let folder = [&[2][..], COPY, COPY, &[0, 1]].concat();
    let block = Block {
        folder: &folder,
        sizes: &[1, usize::MAX],
        files: &[b"x"],
    };
    let data = archive(b"x", &header(&[1], &[block]));
    let container = open(&data).unwrap();
    assert!(contents(&container).is_empty());
    let message = container.skipped_entries().unwrap();
    assert!(message.contains("output budget"), "{message}");
}

#[test]
fn many_folders_of_expanding_data_run_out_of_budget() {
    // About 1000 to 1.
    let plain = vec![0u8; 4 << 20];
    let packed = deflated(&plain);
    // Each goes through several coders, of which only the last is seen.
    let mut folder = [&[9][..], &COPY.repeat(8), &[3, 4, 1, 8]].concat();
    for coder in 0..8 {
        folder.extend([coder, coder + 1]);
    }
    let sizes = vec![plain.len(); 9];
    let files = [&plain[..]];
    let blocks: Vec<_> = (0..16)
        .map(|_| Block {
            folder: &folder,
            sizes: &sizes,
            files: &files,
        })
        .collect();
    let data = archive(&packed.repeat(16), &header(&[packed.len(); 16], &blocks));
    let container = open(&data).unwrap();
    let found = contents(&container);
    assert!(!found.is_empty());
    assert!(found.iter().all(|(_, data)| *data == plain));
}

#[test]
fn lookups_have_a_budget() {
    let folder = [&[2][..], COPY, COPY, &[0, 1]].concat();
    let big = sample(1 << 20);
    let small = sample(1000);
    let block = Block {
        folder: &folder,
        sizes: &[big.len() + small.len(); 2],
        files: &[&small, &big],
    };
    let plain = [&small[..], &big].concat();
    let data = archive(&plain, &header(&[plain.len()], &[block]));
    let container = open(&data).unwrap();
    assert_eq!(container.read_file("f0").as_deref(), Some(&small[..]));
    assert_eq!(container.read_file("f1").as_deref(), Some(&big[..]));
    assert_eq!(container.read_file("f0").as_deref(), Some(&small[..]));
    let mut answered = 0;
    while container.read_file("f1").is_some() {
        answered += 1;
        assert!(answered < 1000);
    }
    assert!(answered > 16);
    let message = container.skipped_entries().unwrap();
    assert!(message.contains("lookups"), "{message}");
    // Not at the expense of a visit.
    assert_eq!(contents(&container).len(), 2);
}

fn deflated(data: &[u8]) -> Vec<u8> {
    let mut packed = Vec::new();
    let mut encoder = flate2::write::DeflateEncoder::new(&mut packed, flate2::Compression::best());
    std::io::Write::write_all(&mut encoder, data).unwrap();
    drop(encoder);
    packed
}

// Deflate data with a multiple of 8 blocks that are empty but have tables, and
// the byte `A`; deflated once more.
fn empty_blocks(count: usize) -> (usize, Vec<u8>) {
    let mut bits = vec![0, 0, 1];
    // 257 and 1 codes; lengths of 18 code length codes, of which 18 and 1 have
    // one bit.
    bits.extend([0; 10]);
    bits.extend([0, 1, 1, 1]);
    for index in 0..18 {
        bits.extend([u8::from(index == 2 || index == 17), 0, 0]);
    }
    // 255 zeros, then a one for 255, 256 and the distance.
    for zeros in [138, 117] {
        bits.push(1);
        bits.extend((0..7).map(|bit| (((zeros - 11) >> bit) & 1) as u8));
    }
    bits.extend([0, 0, 0, 1]);
    let bytes: Vec<u8> = bits
        .repeat(8)
        .chunks(8)
        .map(|byte| byte.iter().rev().fold(0, |sum, bit| (sum << 1) | bit))
        .collect();
    let mut inner = bytes.repeat(count / 8);
    inner.extend([1, 1, 0, 0xFE, 0xFF, b'A']);
    (inner.len(), deflated(&inner))
}

const TWICE_DEFLATED: [u8; 11] = [2, 3, 4, 1, 8, 3, 4, 1, 8, 0, 1];

#[test]
fn blocks_without_output_are_paid_for() {
    for (count, is_read) in [(16_000, true), (40_000, false)] {
        let (inner, packed) = empty_blocks(count);
        let block = Block {
            folder: &TWICE_DEFLATED,
            sizes: &[1, inner],
            files: &[b"A"],
        };
        let data = archive(&packed, &header(&[packed.len()], &[block]));
        let container = open(&data).unwrap();
        assert_eq!(contents(&container).len(), usize::from(is_read));
        assert_eq!(container.read_file("f0").is_some(), is_read);
        if !is_read {
            let message = container.skipped_entries().unwrap();
            assert!(message.contains("output budget"), "{message}");
        }
    }
}

#[test]
fn additional_streams_share_a_budget() {
    let (inner, packed) = empty_blocks(16_000);
    for (count, is_read) in [(1, true), (3, false)] {
        let sizes: Vec<u8> = (0..count).flat_map(|_| number(packed.len())).collect();
        let coders: Vec<u8> = (0..count)
            .flat_map(|_| [vec![1], number(inner)].concat())
            .collect();
        let header = join(&[
            &[1, 3, 6, 0, count, 9],
            &sizes,
            &[0, 7, 0x0B, count, 0],
            &TWICE_DEFLATED.repeat(usize::from(count)),
            &[0x0C],
            &coders,
            &[0, 0, 0],
        ]);
        let data = archive(&packed.repeat(usize::from(count)), &header);
        if is_read {
            assert!(contents(&open(&data).unwrap()).is_empty());
        } else {
            let message = failure(&data);
            assert!(message.contains("larger than the limit"), "{message}");
        }
    }
}

// How often `f{file}` can be looked up in turn with `f0`.
fn lookups(data: &[u8], file: usize) -> usize {
    let container = open(data).unwrap();
    let names = [format!("f{file}"), "f0".to_string()];
    let answered = (0..100_000)
        .take_while(|index| container.read_file(&names[index % 2]).is_some())
        .count();
    let message = container.skipped_entries().unwrap();
    assert!(message.contains("lookups"), "{message}");
    answered
}

#[test]
fn lookups_of_stored_files_have_a_budget() {
    let answered = lookups(&stored(&[&sample(1 << 20), b"x"]), 0);
    assert!((64..100).contains(&answered), "{answered}");
}

#[test]
fn lookups_pay_for_files_that_they_pass_over() {
    let mut files = vec![&b""[..]; 100_002];
    (files[0], files[100_001]) = (b"x", b"y");
    let folder = [&[2][..], COPY, COPY, &[0, 1]].concat();
    let block = Block {
        folder: &folder,
        sizes: &[2; 2],
        files: &files,
    };
    let data = archive(b"xy", &header(&[2], &[block]));
    let answered = lookups(&data, 100_001);
    assert!((1000..6000).contains(&answered), "{answered}");
}

#[test]
fn zstandard_frames_that_are_not_supported() {
    // A window of 256 MiB, and a dictionary.
    for frame in [&[0, 0x90, 9, 0, 0, b'x'][..], &[1, 0, 7, 9, 0, 0, b'x']] {
        let frame = [&[0x28, 0xB5, 0x2F, 0xFD], frame].concat();
        let block = Block {
            folder: &[1, 4, 4, 0xF7, 0x11, 1],
            sizes: &[1],
            files: &[b"x"],
        };
        let data = archive(&frame, &header(&[frame.len()], &[block]));
        let container = open(&data).unwrap();
        assert!(contents(&container).is_empty());
        let message = container.skipped_entries().unwrap();
        assert!(message.contains("window or dictionary"), "{message}");
    }
}

#[cfg(feature = "common")]
#[test]
fn starting_over_does_not_read_the_header_again() {
    use super::wrapped::Decoded;
    use crate::formats::common::pieces::Pieces;
    let mut data = stored(&[b"contents"]);
    let listing = Decoded::start(&data).origin().unwrap();
    data[..START_SIZE].fill(0);
    let mut again = Decoded::resume(&data, &listing).unwrap();
    assert_eq!(again.next().unwrap(), Some(&b"contents"[..]));
    assert_eq!(again.next().unwrap(), None);
}

#[test]
fn headers_packed_in_headers() {
    let plain = stored(&[b"one"]);
    let mut data = plain[START_SIZE..].to_vec();
    let mut size = data.len() - 3;
    for level in 0..5 {
        let start = data.len() - size;
        let mut next = join(&[&[0x17, 6], &number(start), &[1, 9], &number(size)]);
        next.extend([0, 7, 0x0B, 1, 0, 1, 1, 0, 0x0C]);
        next.extend(number(size));
        next.extend([0x0A, 1]);
        next.extend(crc32(&data[start..]).to_le_bytes());
        next.extend([0, 0]);
        let whole = archive(&data, &next);
        if level < 4 {
            assert_eq!(contents(&open(&whole).unwrap()).len(), 1, "{level}");
        } else {
            assert!(failure(&whole).contains("too many times"));
        }
        size = next.len();
        data.extend(next);
    }
}

#[test]
fn empty_archives() {
    let data = archive(b"", b"");
    // The digest of nothing is zero.
    assert!(contents(&open(&data).unwrap()).is_empty());
    assert!(failure(&data[..20]).contains("truncated"));
}

#[test]
fn volumes_are_joined_in_order() {
    let data = stored(&[b"one", b"two"]);
    let files: Vec<_> = data.chunks(20).map(<[u8]>::to_vec).collect();
    let sibling = |name: &str| -> Option<Vec<u8>> {
        let number: usize = name.strip_prefix("x.7z.")?.parse().ok()?;
        files.get(number.checked_sub(1)?).cloned()
    };
    let (joined, volumes) = join_volumes(&files[0], "x.7z.001", &sibling)
        .unwrap()
        .unwrap();
    assert_eq!(joined, data);
    assert_eq!(volumes.len(), files.len() - 1);
    let gap = |name: &str| sibling(name).filter(|_| name != "x.7z.002");
    let error = join_volumes(&files[0], "x.7z.001", &gap).unwrap_err();
    assert!(error.to_string().contains("x.7z.002"), "{error}");
}

#[test]
fn a_whole_archive_is_not_the_first_of_several() {
    let archive = stored(&[b"one"]);
    let program = [&b"#!/bin/sh\nexit\n"[..], &archive].concat();
    for data in [&archive, &program] {
        for name in ["x.01", "x.001", "x.exe.001"] {
            assert!(join_volumes(data, name, &|_| None).unwrap().is_none());
            let container =
                SevenZipContainer::from_bytes(&data[..], name.into(), 1, false).unwrap();
            assert_eq!(contents(&container).len(), 1, "{name}");
        }
    }
}

// A field of 2, 4 or 8 bytes in either order.
fn put(out: &mut [u8], at: usize, len: usize, value: u64, big: bool) {
    let field = &mut out[at..at + len];
    if big {
        field.copy_from_slice(&value.to_be_bytes()[8 - len..]);
    } else {
        field.copy_from_slice(&value.to_le_bytes()[..len]);
    }
}

// One segment that ends at `end`, behind which nothing else is.
fn elf(wide: bool, big: bool, end: u64) -> Vec<u8> {
    let mut out = vec![0; 256];
    out[..4].copy_from_slice(b"\x7FELF");
    (out[4], out[5]) = (1 + u8::from(wide), 1 + u8::from(big));
    let (word, segments, sections, sizes) = if wide {
        (8, 32, 40, 54)
    } else {
        (4, 28, 32, 42)
    };
    put(&mut out, segments, word, 64, big);
    put(&mut out, sections, word, 128, big);
    // Size and number of segments, then of sections.
    for (index, value) in [64, 1, 40, 2].into_iter().enumerate() {
        put(&mut out, sizes + 2 * index, 2, value, big);
    }
    put(&mut out, 64 + word, word, 0, big);
    put(&mut out, 64 + 4 * word, word, end, big);
    out
}

fn mach(wide: bool, end: u64) -> Vec<u8> {
    let mut out = vec![0; 256];
    out[..4].copy_from_slice(&[0xCE + u8::from(wide), 0xFA, 0xED, 0xFE]);
    put(&mut out, 16, 4, 2, false);
    // Another command, then a segment.
    let at = if wide { 32 } else { 28 };
    put(&mut out, at, 4, 2, false);
    put(&mut out, at + 4, 4, 24, false);
    let at = at + 24;
    let (kind, first, word) = if wide { (0x19, 40, 8) } else { (1, 32, 4) };
    put(&mut out, at, 4, kind, false);
    put(&mut out, at + 4, 4, 72, false);
    put(&mut out, at + first, word, 16, false);
    put(&mut out, at + first + word, word, end - 16, false);
    out
}

fn mach_parts(wide: bool, count: u64, end: u64) -> Vec<u8> {
    let mut out = vec![0; 256];
    out[..4].copy_from_slice(&[0xCA, 0xFE, 0xBA, 0xBE + u8::from(wide)]);
    put(&mut out, 4, 4, count, true);
    let (each, word) = if wide { (32, 8) } else { (20, 4) };
    for index in 0..count.min(4) as usize {
        let at = 8 + each * index + 8;
        let end = if index == 0 { end } else { 100 };
        put(&mut out, at, word, 64, true);
        put(&mut out, at + word, word, end - 64, true);
    }
    out
}

#[test]
fn archives_behind_programs_of_all_kinds() {
    let archive = stored(&[b"one"]);
    let programs = |end| {
        let mut all = vec![mach(false, end), mach(true, end)];
        all.extend([mach_parts(false, 2, end), mach_parts(true, 2, end)]);
        for (wide, big) in [(false, false), (false, true), (true, false), (true, true)] {
            all.push(elf(wide, big, end));
        }
        all
    };
    for (index, program) in programs(256).into_iter().enumerate() {
        let data = [&program[..], &archive].concat();
        assert!(is_sevenzip_self_extractor(&data), "{index}");
        let config = b";!@Install@!UTF-8!\r\nTitle=\"x\"\r\n;!@InstallEnd@!\r\n";
        let data = [&program[..], config, &archive].concat();
        assert!(is_sevenzip_self_extractor(&data), "{index}");
        assert_eq!(contents(&open(&data).unwrap()).len(), 1, "{index}");
        // Not directly behind it.
        let data = [&program[..], b"junk", &archive].concat();
        assert!(!is_sevenzip_self_extractor(&data), "{index}");
        assert!(is_embedded_sevenzip_archive(&data), "{index}");
        for len in 0..program.len() {
            assert!(!is_embedded_sevenzip_archive(&program[..len]));
        }
    }
    // Sizes beyond the file or the address space.
    for end in [300, u64::from(u32::MAX), u64::MAX] {
        for program in programs(end) {
            assert!(!is_sevenzip_self_extractor(&program));
        }
    }
    // Java classes have a version where the count would be.
    let class = [&mach_parts(false, 52, 256)[..], &archive].concat();
    assert!(!is_embedded_sevenzip_archive(&class));
    let mut endless = mach(false, 256);
    put(&mut endless, 16, 4, u64::MAX, false);
    put(&mut endless, 32, 4, 0xFFFF_FFE0, false);
    assert!(!is_embedded_sevenzip_archive(&endless));
    put(&mut endless, 32, 4, 0, false);
    assert!(!is_embedded_sevenzip_archive(&endless));
}

#[test]
#[cfg(feature = "common")]
fn a_zip_archive_at_the_end_of_a_7z_archive() {
    use crate::detect_format;
    // One empty file.
    let mut zip = b"PK\x03\x04".to_vec();
    zip.resize(30, 0);
    zip[26] = 1;
    zip.push(b'z');
    let directory = zip.len() as u8;
    zip.extend(b"PK\x01\x02");
    zip.resize(zip.len() + 42, 0);
    zip[usize::from(directory) + 28] = 1;
    zip.push(b'z');
    zip.extend(b"PK\x05\x06\0\0\0\0\x01\0\x01\0");
    zip.extend([47, 0, 0, 0, directory, 0, 0, 0, 0, 0]);
    let script = b"#!/bin/sh\nexit\n";
    let outer = [&script[..], &stored(&[b"one", &zip])].concat();
    let expected = Some(ContainerFormat::SevenZip);
    assert_eq!(detect_format("x.run", Some(&outer)), expected);
    assert_eq!(contents(&open(&outer).unwrap()).len(), 2);
    // One that comes after a 7z archive is not part of it.
    let outer = [&script[..], &stored(&[b"one"]), &zip].concat();
    let expected = Some(ContainerFormat::Zip);
    assert_eq!(detect_format("x.run", Some(&outer)), expected);
}

// The self-extractors of ARJ and LHA are looked for first.
#[test]
fn programs_with_a_7z_archive_that_holds_other_archives() {
    use crate::detect_format;
    use crate::formats::common::program::tests::{dos_program, pe_program};
    let arj = include_bytes!("../../../../testdata/arj/m1.arj");
    let lha = include_bytes!("../../../../testdata/lha/h-lh5.lha");
    let archive = stored(&[arj, lha]);
    for program in [dos_program(5777), pe_program(2048)] {
        for config in [&b""[..], b";!@Install@!UTF-8!\r\n;!@InstallEnd@!\r\n"] {
            let data = [&program[..], config, &archive].concat();
            let expected = Some(ContainerFormat::SevenZip);
            assert_eq!(detect_format("setup.exe", Some(&data)), expected);
        }
    }
}

#[test]
fn streams_report_the_end_of_their_input() {
    let mut out = Vec::new();
    assert!(BunzipStream::new().next(b"BZh9", &mut out).is_err());
    let mut stream = Lzma2Stream::new(4096);
    assert!(stream.next(&[1, 0, 9, 1, 2], &mut out).is_err());
    let mut stream = Lzma2Stream::new(4096);
    assert_eq!(stream.next(&[1, 0, 1, 5, 6, 0], &mut out).unwrap(), 5);
    assert_eq!(out, [5, 6]);
}

fn branch_archive(method: u8, properties: &[u8], data: &[u8], plain: &[u8]) -> Vec<u8> {
    let flags = if properties.is_empty() { 1 } else { 0x21 };
    let mut folder = vec![1, flags, method];
    if !properties.is_empty() {
        folder.push(properties.len() as u8);
        folder.extend(properties);
    }
    let block = Block {
        folder: &folder,
        sizes: &[data.len()],
        files: &[plain],
    };
    archive(data, &header(&[data.len()], &[block]))
}

#[test]
fn branch_filters_start_at_an_aligned_offset() {
    // `bl` at address 0x1000 to itself.
    let arm64 = (0x9400_0400u32.to_le_bytes(), 0x9400_0000u32.to_le_bytes());
    for (start, is_read) in [(0x1000u32, true), (0x1001, false), (0x1002, false)] {
        let data = branch_archive(0x0A, &start.to_le_bytes(), &arm64.0, &arm64.1);
        let container = open(&data).unwrap();
        let found = contents(&container);
        assert_eq!(found.len(), usize::from(is_read), "{start:x}");
        assert!(!is_read || found[0].1 == arm64.1);
        assert_eq!(container.skipped_entries().is_none(), is_read);
    }
    for (properties, is_read) in [
        (&[][..], true),
        (&[2, 0, 0, 0], true),
        (&[1, 0, 0, 0], false),
        (&[0, 0], false),
    ] {
        let data = branch_archive(0x0B, properties, b"data", b"data");
        assert_eq!(contents(&open(&data).unwrap()).len(), usize::from(is_read));
    }
}

#[test]
fn branch_filters_take_pieces_of_any_size() {
    use super::input::testing::{drain, pieces};
    // Opcodes of all filters, at all alignments.
    let mut data = sample(600);
    for (index, group) in data.chunks_exact_mut(7).enumerate() {
        let opcodes = [
            [0xE8, 1, 2, 0],
            [0x48, 0, 1, 1],
            [0, 1, 0, 0x94],
            [0, 1, 0, 0xEB],
            [0, 0xF0, 1, 0xF8],
            [0x40, 0, 1, 1],
            [0xEF, 0, 1, 0],
            [0x17, 0x31, 0x71, 0x02],
        ];
        group[..4].copy_from_slice(&opcodes[index % opcodes.len()]);
    }
    for arch in [
        Arch::X86,
        Arch::PowerPc,
        Arch::Ia64,
        Arch::Arm,
        Arch::ArmThumb,
        Arch::Sparc,
        Arch::Arm64,
        Arch::RiscV,
    ] {
        let mut whole = data.clone();
        Bcj::decoder(arch, 0).run(&mut whole);
        for cut in (1..40).chain([599, 600]) {
            let mut filter = Bcj::decoder(arch, 0);
            let stream = in_place::in_place(pieces(&data, cut), move |data| filter.run(data));
            assert_eq!(drain(stream), (whole.clone(), None), "{arch:?} {cut}");
        }
    }
}

#[test]
fn digests_are_listed_once() {
    let data = b"abc";
    let digest = crc32(data).to_le_bytes();
    // The folder has the digest, so a list of the others takes two bytes.
    let with = |lists: usize| {
        let header = join(&[
            &[0x01, 0x04, 0x06, 0, 1, 0x09, 3, 0, 0x07, 0x0B, 1, 0, 1],
            COPY,
            &[0x0C, 3, 0x0A, 1],
            &digest,
            &[0, 0x08],
            &[0x0A, 1].repeat(lists),
            &[0, 0, 0],
        ]);
        archive(data, &header)
    };
    assert!(open(&with(0)).is_ok());
    assert!(open(&with(1)).is_ok());
    assert!(failure(&with(2)).contains("repeats a part"));
}

#[cfg(feature = "edit")]
#[test]
fn files_beside_one_over_the_limit_are_not_blamed() {
    use std::io::Write;

    // 4 GiB and 2 MiB of zeros, and a small file. Only the folder has a digest.
    const CHUNKS: usize = 2049;
    const DIGEST: u32 = 0xdd67_2483;
    let options = lzma_rust2::Lzma2Options::with_preset(0);
    let mut encoder = lzma_rust2::Lzma2Writer::new(Vec::new(), options);
    encoder.write_all(&vec![0; 1 << 21]).unwrap();
    encoder.flush().unwrap();
    let packed = join(&[&encoder.into_inner().repeat(CHUNKS), &[1, 0, 0, b'x', 0]]);
    let zeros = CHUNKS << 21;
    let names: Vec<_> = "big\0small\0"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    let header = join(&[
        &[0x01, 0x04, 0x06, 0, 1, 0x09],
        &number(packed.len()),
        &[0, 0x07, 0x0B, 1, 0, 1, 0x21, 0x21, 1, 12, 0x0C],
        &number(zeros + 1),
        &[0x0A, 1],
        &DIGEST.to_le_bytes(),
        &[0, 0x08, 0x0D, 2, 0x09],
        &number(zeros),
        &[0, 0, 0x05, 2, 0x11],
        &number(names.len() + 1),
        &[0],
        &names,
        &[0, 0],
    ]);
    let data = archive(&packed, &header);
    let container = open(&data).unwrap();
    assert_eq!(contents(&container), [("small".to_string(), b"x".to_vec())]);
    assert_eq!(
        container.skipped_entries().unwrap(),
        "'big' exceeds the size limit"
    );
}
