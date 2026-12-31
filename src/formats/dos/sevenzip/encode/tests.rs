use std::process::{Command, Stdio};

use super::super::header::Coder;
use super::super::input::testing::noise;
use super::super::tests::{Block, archive, contents, header, open, sample};
use super::*;
use crate::EditErrorKind;

const COPY: (u64, &[u8]) = (0, &[]);
const LZMA: (u64, &[u8]) = (0x03_0101, &[0x5D, 0, 0, 4, 0]);
const LZMA2: (u64, &[u8]) = (0x21, &[18]);
const PPMD: (u64, &[u8]) = (0x03_0401, &[6, 0, 0, 0, 1]);
const BZIP2: (u64, &[u8]) = (0x04_0202, &[]);
const DEFLATE: (u64, &[u8]) = (0x04_0108, &[]);
const DEFLATE64: (u64, &[u8]) = (0x04_0109, &[]);
const ZSTD: (u64, &[u8]) = (0x04F7_1101, &[1, 5, 3, 0, 0]);
const BCJ: (u64, &[u8]) = (0x0303_0103, &[]);
const BCJ2: (u64, &[u8]) = (0x0303_011B, &[]);
const DELTA4: (u64, &[u8]) = (3, &[3]);
const DELTA256: (u64, &[u8]) = (3, &[255]);
const SWAP2: (u64, &[u8]) = (0x02_0302, &[]);
const SWAP4: (u64, &[u8]) = (0x02_0304, &[]);

fn folder(coders: &[(u64, &[u8])], feeds: Vec<Feed>, main: usize) -> Folder {
    let mut inputs = 0;
    let coders = coders
        .iter()
        .map(|&(method, properties)| {
            let first = inputs;
            inputs += if method == BCJ2.0 { 4 } else { 1 };
            Coder {
                method,
                properties: properties.to_vec(),
                size: 0,
                inputs: first..inputs,
            }
        })
        .collect();
    assert_eq!(feeds.len(), inputs);
    Folder {
        coders,
        feeds,
        main,
        is_cyclic: false,
        first_packed: 0,
        digest: None,
        parts: 1,
    }
}

// The plain data passes through the coders from first to last. They are stored
// from last to first, as by 7-Zip.
fn chain(coders: &[(u64, &[u8])]) -> Folder {
    let mut stored = coders.to_vec();
    stored.reverse();
    let mut feeds = vec![Feed::Packed(0)];
    feeds.extend((1..coders.len() as u8).map(|index| Feed::Coder(index - 1)));
    folder(&stored, feeds, coders.len() - 1)
}

struct Case {
    encoded: Encoded,
    graph: Graph,
    packed: Vec<u8>,
}

fn pack(folder: &Folder, plain: &[u8]) -> Case {
    let graph = Graph::of(folder).unwrap();
    let mut packed = Vec::new();
    let size = plain.len() as u64;
    let encoded = encode(&graph, &mut &plain[..], size, u64::MAX, &mut packed).unwrap();
    assert_eq!(encoded.packed.iter().sum::<u64>(), packed.len() as u64);
    assert_eq!(encoded.sizes[folder.main], size);
    Case {
        encoded,
        graph,
        packed,
    }
}

fn unpack(folder: &mut Folder, case: &Case) -> (Vec<u8>, Option<String>) {
    let mut streams = Streams::default();
    let mut at = 0;
    for &size in &case.encoded.packed {
        streams.packed.push(at..at + size as usize);
        at += size as usize;
    }
    for (coder, &size) in folder.coders.iter_mut().zip(&case.encoded.sizes) {
        coder.size = size;
    }
    let data = Shared::new(&case.packed);
    read(folder.open(&data, &streams, &Meter::new(1 << 40)).unwrap())
}

fn read(mut stream: super::super::stream::Boxed<'_>) -> (Vec<u8>, Option<String>) {
    let (mut all, mut piece) = (Vec::new(), Vec::new());
    loop {
        match stream.next(&mut piece) {
            Ok(true) => all.extend_from_slice(&piece),
            end => return (all, end.err().map(|error| error.to_string())),
        }
    }
}

fn check(folder: &mut Folder, plain: &[u8], what: &str) -> Case {
    let case = pack(folder, plain);
    let (out, error) = unpack(folder, &case);
    let name = folder.method_name();
    assert_eq!(error, None, "{name}, {what}, {} bytes", plain.len());
    assert!(out == plain, "{name}, {what}, {} bytes", plain.len());
    case
}

fn wrap(case: &Case, plain: &[u8]) -> Vec<u8> {
    let sizes: Vec<_> = case.encoded.sizes.iter().map(|&n| n as usize).collect();
    let packed: Vec<_> = case.encoded.packed.iter().map(|&n| n as usize).collect();
    let block = Block {
        folder: &case.graph.record(),
        sizes: &sizes,
        files: &[plain],
    };
    archive(&case.packed, &header(&packed, &[block]))
}

// Text with some structure.
fn text(len: usize) -> Vec<u8> {
    let words = [
        "the ", "archive ", "of ", "retro ", "disks\n", "holds ", "0x1F, ", "a ",
    ];
    noise(5, len)
        .iter()
        .flat_map(|&byte| words[usize::from(byte >> 5)].bytes())
        .take(len)
        .collect()
}

// Calls and jumps among a few targets, and other opcodes of all architectures.
fn code(len: usize) -> Vec<u8> {
    let random = noise(9, len);
    let mut out: Vec<u8> = Vec::new();
    for word in random.chunks_exact(4) {
        let end = out.len() as u32 + 5;
        let near = (u32::from(word[1] & 15) * 977) % (len as u32 + 1);
        let distance = near.wrapping_sub(end).to_le_bytes();
        match word[0] % 8 {
            0 | 1 => out.extend([&[0xe8][..], &distance].concat()),
            2 => out.extend([&[0xe9][..], &distance].concat()),
            3 => out.extend([&[0x0f, 0x80 | word[2] & 15][..], &distance].concat()),
            4 => out.extend([0xe8, 0xe9, 0x0f, 0x0f, 0x85]),
            5 => out.extend([0x48, word[1] & 3, word[2], 1, 0x90, 0, 0, 0xb0]),
            6 => out.extend([word[1], word[2], 0, 0x94, 0x17, word[3], 0x01, 0]),
            _ => out.extend([0x8b, 0x45, word[1] & 0x1c, word[2] & 1, 0xeb]),
        }
    }
    out.resize(len, 0x90);
    out
}

fn small_data() -> Vec<(&'static str, Vec<u8>)> {
    let mut all = Vec::new();
    for len in [
        0, 1, 2, 3, 4, 5, 8, 9, 15, 16, 17, 255, 256, 257, 4095, 4097,
    ] {
        all.push(("code", code(len)));
        all.push(("noise", noise(len as u32, len)));
        all.push(("run", vec![0xe8; len]));
    }
    for len in [PIECE - 1, PIECE, PIECE + 1, PIECE + 5, 2 * PIECE + 3] {
        all.push(("code", code(len)));
    }
    all.push(("text", text(200_000)));
    all.push(("noise", noise(1, 200_000)));
    all.push(("run", vec![0; 200_000]));
    all.push(("sample", sample(100_000)));
    all
}

fn large_data() -> Vec<(&'static str, Vec<u8>)> {
    let noise = noise(2, 700_000);
    let mixed = [
        &text(900_000),
        &noise[..],
        &vec![0; 900_000],
        &code(700_000),
        &noise,
    ]
    .concat();
    vec![("mixed", mixed), ("run", vec![7; 2_500_000])]
}

fn folders() -> Vec<Folder> {
    let mut all = Vec::new();
    for coder in [
        COPY, LZMA, LZMA2, PPMD, BZIP2, DEFLATE, DEFLATE64, ZSTD, BCJ, DELTA4, DELTA256, SWAP2,
        SWAP4,
    ] {
        all.push(chain(&[coder]));
    }
    for id in [
        0x0A,
        0x0B,
        0x0303_0205,
        0x0303_0401,
        0x0303_0501,
        0x0303_0701,
        0x0303_0805,
    ] {
        all.push(chain(&[(id, &[])]));
        all.push(chain(&[(id, &[]), LZMA2]));
    }
    // Start offsets.
    all.push(chain(&[(0x0A, &[0, 0x10, 0, 0]), LZMA]));
    all.push(chain(&[(0x0B, &[2, 0x10, 0, 0]), LZMA]));
    // Properties of LZMA and PPMd.
    for first in [0, 8, 4 * 9 + 8, (4 * 5 + 4) * 9 + 8, (4 * 5 + 4) * 9, 224] {
        all.push(chain(&[(LZMA.0, &[first, 0, 16, 0, 0])]));
    }
    all.push(chain(&[(LZMA.0, &[0x5D, 1, 0, 0, 0])]));
    all.push(chain(&[(LZMA.0, &[0x5D, 0xff, 0xff, 0xff, 0xff])]));
    for dictionary in [0, 1, 8, 10, 40] {
        all.push(chain(&[(LZMA2.0, &[dictionary])]));
    }
    for ppmd in [
        [2, 0, 8, 0, 0],
        [64, 2, 8, 0, 0],
        [32, 1, 0, 1, 0],
        [16, 0, 0, 0, 1],
        [6, 0xdb, 0xff, 0xff, 0xff],
    ] {
        all.push(chain(&[(PPMD.0, &ppmd)]));
    }
    for coders in [
        &[BCJ, LZMA][..],
        &[BCJ, DELTA4, LZMA2],
        &[SWAP4, PPMD],
        &[COPY, DEFLATE64],
        &[LZMA, BZIP2],
        &[PPMD, LZMA2, DEFLATE],
        &[DEFLATE64, ZSTD, COPY],
        &[SWAP2, DELTA256, BCJ, DELTA4, SWAP4, COPY, BZIP2],
    ] {
        all.push(chain(coders));
    }
    all.extend(branched());
    all
}

fn branched() -> Vec<Folder> {
    let packed = Feed::Packed;
    let coder = Feed::Coder;
    let small: (u64, &[u8]) = (LZMA.0, &[0x5A, 0, 0, 1, 0]);
    vec![
        folder(&[BCJ2], (0..4).map(packed).collect(), 0),
        // Packed streams in another order than the inputs.
        folder(&[BCJ2], vec![packed(3), packed(1), packed(0), packed(2)], 0),
        // As 7-Zip arranges them.
        folder(
            &[LZMA, small, small, BCJ2],
            vec![
                packed(0),
                packed(2),
                packed(1),
                coder(0),
                coder(2),
                coder(1),
                packed(3),
            ],
            3,
        ),
        folder(
            &[DELTA4, BCJ2, PPMD, LZMA2, DEFLATE64, BZIP2, SWAP2],
            vec![
                coder(1),
                coder(2),
                coder(3),
                coder(4),
                coder(5),
                packed(0),
                coder(6),
                packed(1),
                packed(3),
                packed(2),
            ],
            0,
        ),
        // Two of them.
        folder(
            &[BCJ2, BCJ2, LZMA],
            vec![
                coder(1),
                packed(0),
                packed(1),
                packed(2),
                coder(2),
                packed(3),
                packed(4),
                packed(5),
                packed(6),
            ],
            0,
        ),
    ]
}

#[test]
fn round_trips() {
    let data = small_data();
    for folder in &mut folders() {
        for (what, plain) in &data {
            check(folder, plain, what);
        }
    }
}

#[test]
fn large_round_trips() {
    let data = large_data();
    let mut folders = folders();
    std::thread::scope(|scope| {
        for part in folders.chunks_mut(16) {
            scope.spawn(|| {
                for folder in part {
                    for (what, plain) in &data {
                        check(folder, plain, what);
                    }
                }
            });
        }
    });
}

// The packed data depends only on the plain data, not on how it comes.
#[test]
fn pieces_do_not_matter() {
    let plain = code(150_000);
    for folder in &mut folders() {
        let whole = pack(folder, &plain);
        for cut in [1, 7, 65_537] {
            let mut packed = Vec::new();
            let mut writer =
                FolderWriter::new(&whole.graph, plain.len() as u64, u64::MAX, &mut packed).unwrap();
            for piece in plain.chunks(cut) {
                writer.write_all(piece).unwrap();
            }
            assert_eq!(writer.finish().unwrap(), whole.encoded);
            assert!(packed == whole.packed, "{} {cut}", folder.method_name());
        }
    }
}

#[test]
fn records_are_read_back() {
    let plain = code(5000);
    for folder in &mut folders() {
        let case = pack(folder, &plain);
        let data = wrap(&case, &plain);
        let container = open(&data).unwrap();
        assert_eq!(contents(&container)[0].1, plain);
        let read = Graph::of(&container.listing.streams.folders[0]).unwrap();
        assert_eq!(read.record(), case.graph.record());
        assert_eq!(
            (read.main, &read.feeds),
            (case.graph.main, &case.graph.feeds)
        );
    }
}

#[test]
fn settings_of_the_packed_data_are_kept() {
    let plain = text(300_000);
    let mut folder = chain(&[ZSTD, BZIP2]);
    let mut graph = Graph::of(&folder).unwrap();
    graph.coders[1].has_checksum = true;
    graph.coders[0].bzip2_level = 1;
    let mut packed = Vec::new();
    let encoded = encode(&graph, &mut &plain[..], 0, u64::MAX, &mut packed).unwrap();
    assert_eq!(packed[..4], *b"BZh1");
    let case = Case {
        encoded,
        graph,
        packed,
    };
    assert_eq!(unpack(&mut folder, &case), (plain.clone(), None));
    let mut streams = Streams::default();
    streams.packed.push(0..case.packed.len());
    let data = Shared::new(&case.packed);
    let graph = Graph::like(&folder, &data, &streams, &Meter::new(1 << 40)).unwrap();
    let mut again = Vec::new();
    encode(&graph, &mut &plain[..], 0, u64::MAX, &mut again).unwrap();
    assert!(again == case.packed);
}

#[test]
fn refusals() {
    let mut cyclic = chain(&[LZMA, BCJ]);
    cyclic.is_cyclic = true;
    for folder in [
        cyclic,
        chain(&[(0x06F1_0701, &[]), LZMA]),
        chain(&[(0x04F7_1104, &[])]),
        chain(&[(LZMA.0, &[225, 0, 0, 1, 0])]),
        chain(&[(BCJ.0, &[0, 0, 0, 0])]),
    ] {
        assert!(matches!(
            Graph::of(&folder),
            Err(Error::UnsupportedFormat { .. })
        ));
    }
    let large: (u64, &[u8]) = (PPMD.0, &[6, 0xdb, 0xff, 0xff, 0xff]);
    let large = Graph::of(&chain(&[large; 2])).unwrap();
    assert!(FolderWriter::new(&large, 1, u64::MAX, &mut Vec::new()).is_err());
}

struct Full(usize);

impl Write for Full {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0 = self
            .0
            .checked_sub(data.len())
            .ok_or_else(|| io::Error::other("full"))?;
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn write_errors_come_through() {
    let plain = noise(3, 400_000);
    for folder in folders() {
        let graph = Graph::of(&folder).unwrap();
        for room in [0, 100_000] {
            let error =
                encode(&graph, &mut &plain[..], 400_000, u64::MAX, &mut Full(room)).unwrap_err();
            assert!(error.to_string().contains("full"), "{error}");
        }
    }
}

// Streams that wait for the first one count as well, and stop the coders early.
#[test]
fn packed_streams_share_the_room() {
    // Calls whose targets do not repeat, so that most of the data is one of the
    // later streams.
    let plain: Vec<u8> = noise(6, 6 << 20)
        .chunks_exact(4)
        .enumerate()
        .flat_map(|(index, it)| {
            let target = u32::from_le_bytes([it[0], it[1], it[2] & 0x3f, 0]);
            let end = 5 * index as u32 + 5;
            let distance = target.wrapping_sub(end).to_le_bytes();
            [0xe8, distance[0], distance[1], distance[2], distance[3]]
        })
        .collect();
    let folder = &branched()[2];
    let whole = pack(folder, &plain);
    let total = whole.packed.len() as u64;
    assert!(whole.encoded.packed[0] < total / 50);
    let run = |room| {
        let mut data = &plain[..];
        let (mut out, size) = (Vec::new(), plain.len() as u64);
        let result = encode(&whole.graph, &mut data, size, room, &mut out);
        (result, plain.len() - data.len(), out.len() as u64)
    };
    assert_eq!(run(total).0.unwrap(), whole.encoded);
    for room in [0, total / 8, total - 1] {
        let (result, read, written) = run(room);
        assert!(matches!(
            result.unwrap_err(),
            Error::Edit(error) if error.kind == EditErrorKind::ResourceLimit
        ));
        assert!(written <= room);
        if room == total / 8 {
            assert!(read < plain.len() / 2, "{read}");
        }
    }
}

#[test]
fn dictionaries_share_what_there_is() {
    const M: u32 = 1 << 20;
    let sizes = |wanted: &[u32], size| {
        let properties: Vec<_> = wanted
            .iter()
            .map(|it| [&[0x5D][..], &it.to_le_bytes()].concat())
            .collect();
        let coders: Vec<_> = properties.iter().map(|it| (LZMA.0, &it[..])).collect();
        let mut coders = coders;
        // `chain` stores them the other way round.
        coders.reverse();
        dictionaries(&Graph::of(&chain(&coders)).unwrap(), size)
    };
    let large = 1 << 40;
    assert_eq!(sizes(&[6 * M, M, M], large), [6 * M, M, M]);
    assert_eq!(sizes(&[M, 64 * M, M], large), [M, 6 * M, M]);
    assert_eq!(
        sizes(&[64 * M, 32 * M, 2 * M], large),
        [3 * M, 3 * M, 2 * M]
    );
    assert_eq!(sizes(&[64 * M], large), [8 * M]);
    assert_eq!(sizes(&[64 * M, 64 * M], 5000), [5000, 5000]);
    assert_eq!(sizes(&[0, 1], large), [4096, 4096]);
}

// 11.2 and 11.1 of the document: the vectors of other encoders.
#[test]
fn vectors() {
    use super::super::input::testing::hex;
    let p1 = pack(
        &chain(&[(PPMD.0, &[4, 0, 0, 16, 0])]),
        b"abracadabra abracadabra",
    );
    let want = "00 61 03 7c 3b 10 5f ee 10 33 f6 d0 cf 00 00";
    assert_eq!(p1.packed, hex(want));
    let plain = b"adcabbafcdfcfeafcfcefcfdaeafefacddcaccfdaceaabfbbdbedcabdada";
    let p2 = pack(&chain(&[(PPMD.0, &[64, 2, 8, 0, 0])]), plain);
    let want = "00 61 05 63 41 1f 8d db d4 b8 3e 29 dd 72 b6 59 16 75 01 e1 a9 7e 41 12 9e 83 ad 5e \
        21 b7 f7 fe 0c 75 4d ec 9a 9f 53 f3 27 63 90 78 4a 00";
    assert_eq!(p2.packed, hex(want));
    let plain = "90 e8 14 00 00 00 0f 84 fa ff ff ff e9 0a 00 00 00 55 e8 ea ff ff ff 0f e8 90 90 \
        90 90 e9";
    let b1 = pack(&branched()[0], &hex(plain));
    let want = "90 e8 0f 84 e9 55 e8 0f e8 90 90 90 90 e9 00 00 00 1a 00 00 00 01 00 00 00 06 \
        00 00 00 1b 00 ef ff fc 00";
    assert_eq!(b1.packed, hex(want));
}

// Output of a program that is given a file with `data`, if it succeeds.
fn run(program: &str, arguments: &[&str], data: &[u8]) -> Option<Vec<u8>> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a");
    std::fs::write(&path, data).unwrap();
    let output = Command::new(program)
        .args(arguments)
        .arg(&path)
        .stdin(Stdio::null())
        .output()
        .unwrap_or_else(|error| panic!("{program}: {error}"));
    output.status.success().then_some(output.stdout)
}

// Libarchive has a part of the methods. Its versions up to 3.8 also fail on some
// PPMd and x86 data of 7-Zip itself.
fn is_for_libarchive(folder: &Folder) -> bool {
    let is_simple = |coder: &Coder| match coder.method {
        0 | 0x21 | 0x04_0108 | 0x04_0202 => true,
        0x03_0101 => matches!(coder.properties[0], 0 | 0x5D | 180),
        _ => false,
    };
    folder.coders.len() == 1 && is_simple(&folder.coders[0])
}

#[test]
#[ignore = "runs 7zz, bsdtar and zstd"]
fn other_programs_read_all() {
    let mut data = small_data();
    data.retain(|(_, plain)| {
        plain.len() > 4097 || matches!(plain.len(), 0 | 1 | 4 | 5 | 17 | 256 | 4097)
    });
    data.extend(large_data());
    let folders = folders();
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                while let Some(folder) =
                    folders.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
                {
                    let has_zstd = folder.coders.iter().any(|coder| coder.method == ZSTD.0);
                    for (what, plain) in &data {
                        let case = pack(folder, plain);
                        let archive = wrap(&case, plain);
                        let check = |program, arguments: &[&str], data: &[u8]| {
                            assert!(
                                run(program, arguments, data).as_ref() == Some(plain),
                                "{program}: {}, {what}, {} bytes",
                                folder.method_name(),
                                plain.len()
                            );
                        };
                        if !has_zstd {
                            check("7zz", &["x", "-t7z", "-so"], &archive);
                        } else if folder.coders.len() == 1 {
                            check("zstd", &["-dc"], &case.packed);
                        }
                        if is_for_libarchive(folder) {
                            check("bsdtar", &["-xOf"], &archive);
                        }
                    }
                }
            });
        }
    });
}

// A wrong size changes which branches BCJ2 takes out, and nothing else.
#[test]
#[ignore = "runs 7zz"]
fn any_choice_of_branches_is_valid() {
    let plain = [code(300_000), noise(8, 100_000)].concat();
    let folder = &mut branched()[0];
    let mut taken_out = Vec::new();
    for size in [0, 1 << 32, 5000] {
        let graph = Graph::of(folder).unwrap();
        let mut packed = Vec::new();
        let encoded = encode(&graph, &mut &plain[..], size, u64::MAX, &mut packed).unwrap();
        taken_out.push(encoded.packed[1]);
        let case = Case {
            encoded,
            graph,
            packed,
        };
        assert!(unpack(folder, &case) == (plain.clone(), None));
        let archive = wrap(&case, &plain);
        assert!(run("7zz", &["x", "-t7z", "-so"], &archive).as_ref() == Some(&plain));
    }
    assert!(taken_out[0] == 0 && taken_out[1] > taken_out[2]);
}

// Nothing in PPMd is up to the encoder.
#[test]
#[ignore = "runs 7zz"]
fn ppmd_data_is_that_of_7zip() {
    let mut data = large_data();
    data.push(("text", text(200_000)));
    data.push(("noise", noise(1, 200_000)));
    for (what, plain) in &data {
        for method in [
            "o=2:mem=20",
            "o=6:mem=24",
            "o=16:mem=22",
            "o=32:mem=16",
            "o=32:mem=65540b",
        ] {
            let dir = tempfile::tempdir().unwrap();
            let [file, path] = ["plain", "a.7z"].map(|name| dir.path().join(name));
            std::fs::write(&file, plain).unwrap();
            let output = Command::new("7zz")
                .args(["a", &format!("-m0=PPMd:{method}")])
                .args([&path, &file])
                .output()
                .unwrap();
            assert!(output.status.success());
            let theirs = std::fs::read(&path).unwrap();
            let container = open(&theirs).unwrap();
            let streams = &container.listing.streams;
            let ours = pack(&streams.folders[0], plain);
            assert!(
                ours.packed == theirs[streams.packed[0].clone()],
                "{what} {method}"
            );
        }
    }
}

#[test]
fn deflate64_uses_its_long_matches() {
    let folder = &mut chain(&[DEFLATE64]);
    // Over the whole window, and not further.
    let far = noise(4, 65_536);
    let case = check(folder, &[&far[..], &far[..]].concat(), "far");
    assert!(case.packed.len() < 65_700, "{}", case.packed.len());
    let further = noise(4, 65_537);
    check(folder, &further.repeat(3), "further");
    let case = check(folder, &[7; 1 << 20], "run");
    assert!(case.packed.len() < 100, "{}", case.packed.len());
    for len in (255..262).chain(65_536..65_544) {
        check(folder, &vec![7; len], "run");
    }
}

// Every folder that the reader has a specimen of.
#[test]
fn specimens_are_packed_again() {
    let mut folders = 0;
    for entry in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/testdata/7z")).unwrap() {
        let path = entry.unwrap().path();
        let data = std::fs::read(&path).unwrap();
        if path.extension().is_none_or(|extension| extension != "7z") {
            continue;
        }
        let Ok(container) = open(&data) else { continue };
        let streams = &container.listing.streams;
        let shared = Shared::new(&data);
        for folder in &streams.folders {
            if folder.obstacle().is_some() {
                assert!(Graph::of(folder).is_err());
                continue;
            }
            let meter = Meter::new(1 << 40);
            let (plain, error) = read(folder.open(&shared, streams, &meter).unwrap());
            if error.is_some() {
                continue;
            }
            let graph = Graph::like(folder, &shared, streams, &meter).unwrap();
            let mut packed = Vec::new();
            let size = plain.len() as u64;
            let encoded = encode(&graph, &mut &plain[..], size, u64::MAX, &mut packed).unwrap();
            let mut again = chain(&[COPY]);
            again.coders = folder.coders.clone();
            again.feeds.clone_from(&folder.feeds);
            again.main = folder.main;
            let case = Case {
                encoded,
                graph,
                packed,
            };
            let name = path.display();
            assert!(unpack(&mut again, &case) == (plain, None), "{name}");
            folders += 1;
        }
    }
    assert!(folders > 100, "{folders}");
}
