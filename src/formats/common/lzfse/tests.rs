use super::*;
use crate::compat::vec;

const RAW: &str = "62 76 78 2D 05 00 00 00 68 65 6C 6C 6F 62 76 78 24";

const LZVN_BLOCK: &str = "
    62 76 78 6E 2E 00 00 00 28 00 00 00 E9 74 68 65 20 63 61 74 20 73 00 04
    C8 0F 6F 6E 20 E4 6D 61 74 2C 10 09 68 18 72 F6 E3 63 61 74 06 00 00 00
    00 00 00 00 62 76 78 24";
const CAT: &[u8] = b"the cat sat on the mat, the rat sat on the cat";

const BARE: &str = "
    E4 61 62 63 64 48 04 58 A9 15 00 59 0E 57 05 00 5A 46 51 F2 F0 00
    E0 00 30 31 32 33 34 35 36 37 38 39 61 62 63 64 65 66 16 06 00 00 00 00 00 00 00";
const BARE_OUT: &[u8] = b"abcdXbcdXYbcdXYbcdZYbcdZQbcdZQbcdZQbcdZQbcdZQb0123456789abcdef";

const ACROSS_BLOCKS: &str = "
    62 76 78 2D 04 00 00 00 77 78 79 7A
    62 76 78 6E 08 00 00 00 0B 00 00 00 00 04 F5 06 00 00 00 00 00 00 00
    62 76 78 24";

// Apple's encoder, 4,096 times `A`.
const ONE_LITERAL: &str = "
    62 76 78 32 00 10 00 00 04 00 00 00 00 03 00 70 00 00 00 00 00 0C 00 50
    83 00 00 00 24 90 00 0C E7 D7 5C 03 00 00 00 5C 03 00 00 00 C0 4F F0 93
    7C 0F 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00
    00 00 00 00 00 00 00 00 00 C0 A3 0F 00 00 00 00 00 00 00 00 00 00 00 00
    00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00
    00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 34 56 FF 3F 62
    76 78 24";
const ONE_LITERAL_HEADER_LEN: usize = 131;

// Apple's encoder, `varied()`.
const VARIED: &str = "
    62 76 78 32 00 10 00 00 48 00 90 02 00 05 00 40 B6 A0 23 52 74 11 00 30
    AD 00 00 00 39 58 80 06 47 00 5C 5D 01 00 57 70 C5 15 C0 15 57 00 00 C0
    07 F0 1C FC 06 00 BF 01 00 BF 01 C0 6F 00 00 00 00 00 00 00 00 00 00 00
    00 0F CD D9 D9 D9 4F F0 13 FC 04 67 3F C1 13 F0 13 F0 21 70 76 F6 04 F0
    21 F0 04 9C C1 13 70 C6 D9 19 3F 01 67 70 F6 04 00 4F 00 67 70 06 67 9C
    01 67 00 9C 01 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00
    00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00
    00 00 00 00 00 00 80 2A D8 90 5D A8 A6 E4 27 B7 33 EB 1B D7 B0 8B 47 E8
    FA D0 7A 88 F5 0A DA 7B AB E3 DE 36 B4 36 C5 8F 09 A0 57 C1 FA 10 00 00
    00 00 00 00 00 00 40 3D 4D F0 FF 77 B2 13 02 62 76 78 24";

const PLAIN_START: &str = "
    62 76 78 31 00 10 00 00 0C 00 00 00 04 00 00 00 03 00 00 00 00 00 00 00 0C
    00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 FE FF FF FF 24 00 24 00 C0 00";

const LZVN_END: [u8; 8] = [6, 0, 0, 0, 0, 0, 0, 0];

fn hex(text: &str) -> Vec<u8> {
    text.split_whitespace()
        .map(|byte| u8::from_str_radix(byte, 16).unwrap())
        .collect()
}

fn varied() -> Vec<u8> {
    (0..4096u32).map(|i| ((i % 7) * (i % 11)) as u8).collect()
}

fn decode(stream: &[u8], len: usize) -> Result<Vec<u8>> {
    let mut out = vec![0; len];
    lzfse_decode_exact(stream, &mut out).map(|()| out)
}

fn decode_bare(stream: &[u8], len: usize) -> Result<Vec<u8>> {
    let mut out = vec![0; len];
    lzvn_decode_exact(stream, &mut out).map(|()| out)
}

#[track_caller]
fn rejects(result: Result<Vec<u8>>, message: &str) {
    let error = result.unwrap_err().to_string();
    assert!(error.contains(message), "{error}");
}

fn patched(vector: &str, offset: usize, bytes: &[u8]) -> Vec<u8> {
    let mut stream = hex(vector);
    stream[offset..offset + bytes.len()].copy_from_slice(bytes);
    stream
}

// Changes `width` bits of the 64-bit field at `offset`.
fn with_field(vector: &str, offset: usize, at: u32, width: u32, value: u64) -> Vec<u8> {
    let stream = hex(vector);
    let word = u64::from_le_bytes(stream[offset..offset + 8].try_into().unwrap());
    let mask = ((1u64 << width) - 1) << at;
    patched(
        vector,
        offset,
        &((word & !mask) | (value << at)).to_le_bytes(),
    )
}

fn plain() -> Vec<u8> {
    let packed = hex(ONE_LITERAL);
    let frequencies = unpack_frequencies(&packed[32..ONE_LITERAL_HEADER_LEN]).unwrap();
    let mut stream = hex(PLAIN_START);
    stream.extend(frequencies.iter().flat_map(|f| f.to_le_bytes()));
    stream.extend([0, 0]);
    stream.extend(&packed[ONE_LITERAL_HEADER_LEN..]);
    stream
}

fn raw_block(data: &[u8]) -> Vec<u8> {
    let mut block = BLOCK_RAW.to_vec();
    block.extend((data.len() as u32).to_le_bytes());
    block.extend(data);
    block
}

fn lzvn_block(unpacked: u32, opcodes: &[u8]) -> Vec<u8> {
    let mut block = BLOCK_LZVN.to_vec();
    block.extend(unpacked.to_le_bytes());
    block.extend((opcodes.len() as u32 + 8).to_le_bytes());
    block.extend(opcodes);
    block.extend(LZVN_END);
    block
}

fn without_end(mut stream: Vec<u8>) -> Vec<u8> {
    stream.truncate(stream.len() - 4);
    stream
}

fn stream_of(blocks: &[Vec<u8>]) -> Vec<u8> {
    let mut stream = blocks.concat();
    stream.extend(BLOCK_END);
    stream
}

#[test]
fn decodes_spec_vectors() {
    assert_eq!(decode(&hex(RAW), 5).unwrap(), b"hello");
    assert_eq!(decode(&hex(LZVN_BLOCK), CAT.len()).unwrap(), CAT);
    assert_eq!(decode_bare(&hex(BARE), 62).unwrap(), BARE_OUT);
    assert_eq!(decode(&hex(ACROSS_BLOCKS), 12).unwrap(), b"wxyzwxyzwxyz");
    assert_eq!(decode(&hex(ONE_LITERAL), 4096).unwrap(), [b'A'; 4096]);
    assert_eq!(decode(&hex(VARIED), 4096).unwrap(), varied());
    assert_eq!(plain().len(), 788);
    assert_eq!(decode(&plain(), 4096).unwrap(), [b'A'; 4096]);
}

#[test]
fn decodes_empty_streams() {
    assert_eq!(decode(b"bvx$", 0).unwrap(), b"");
    assert_eq!(decode(&stream_of(&[raw_block(b"")]), 0).unwrap(), b"");
    assert_eq!(decode_bare(&LZVN_END, 0).unwrap(), b"");

    // A packed block without frequencies, literals and triplets.
    let mut block = b"bvx2\0\0\0\0".to_vec();
    block.extend((7u64 << 60).to_le_bytes());
    block.extend((7u64 << 60).to_le_bytes());
    block.extend(32u64.to_le_bytes());
    assert_eq!(decode(&stream_of(&[block.clone()]), 0).unwrap(), b"");

    // Padding bits in an empty payload.
    block[15] = 0x60;
    rejects(decode(&stream_of(&[block.clone()]), 0), "exhausted");
    block[15] = 0x70;
    block[23] = 0x60;
    rejects(decode(&stream_of(&[block]), 0), "exhausted");
}

#[test]
fn ignores_bytes_after_the_end() {
    for (vector, len) in [(RAW, 5), (VARIED, 4096)] {
        let mut stream = hex(vector);
        stream.extend(b"trailing");
        assert!(decode(&stream, len).is_ok());
    }
    let mut stream = hex(BARE);
    stream.extend(b"trailing");
    assert_eq!(decode_bare(&stream, 62).unwrap(), BARE_OUT);
}

#[test]
fn mixes_blocks() {
    let blocks = [
        raw_block(b"wxyz"),
        without_end(hex(VARIED)),
        // Distance 4,100: back to the raw block over the packed one.
        lzvn_block(7, &[0x07, 0x04, 0x10, 0xF4]),
        raw_block(b""),
        without_end(plain()),
        without_end(hex(LZVN_BLOCK)),
        without_end(hex(ONE_LITERAL)),
    ];
    let mut expected = b"wxyz".to_vec();
    expected.extend(varied());
    expected.extend_from_within(..7);
    expected.extend([b'A'; 4096]);
    expected.extend(CAT);
    expected.extend([b'A'; 4096]);
    assert_eq!(
        decode(&stream_of(&blocks), expected.len()).unwrap(),
        expected
    );
}

#[test]
fn lzfse_match_reaches_earlier_block() {
    // Turns D symbol 1 into symbol 3, which makes every distance 3.
    let mut block = without_end(plain());
    let d = 130;
    block.copy_within(d + 2..d + 4, d + 6);
    block[d + 2..d + 4].fill(0);

    let stream = stream_of(&[raw_block(b"xy"), block.clone()]);
    let mut expected = b"xyA".repeat(1365);
    expected.truncate(2 + 4093);
    expected.extend(b"AAA");
    assert_eq!(decode(&stream, 4098).unwrap(), expected);

    let stream = stream_of(&[raw_block(b"y"), block]);
    rejects(decode(&stream, 4097), "distance");
}

#[test]
fn previous_distance_does_not_cross_blocks() {
    let blocks = [
        lzvn_block(6, &[0xE3, 1, 2, 3, 0x00, 3]),
        lzvn_block(1, &[0xF1]),
    ];
    rejects(decode(&stream_of(&blocks), 7), "distance");
}

#[test]
fn rejects_malformed_raw_and_framing() {
    rejects(
        decode(&hex("62 76 78 2D 09 00 00 00 61 62 63"), 9),
        "unexpected end",
    );
    rejects(
        decode(&hex("62 76 78 2D 01 00 00 00 61"), 1),
        "unexpected end",
    );
    rejects(decode(b"", 0), "unexpected end");
    rejects(decode(b"bvx3\0\0\0\0", 0), "signature");
    rejects(decode(&patched(RAW, 4, &[0xFF; 4]), 5), "expected size");
}

#[test]
fn rejects_malformed_lzvn() {
    let block = "62 76 78 6E 0D 00 00 00 0E 00 00 00
        E3 61 62 63 38 03 06 00 00 00 00 00 00 00 62 76 78 24";
    assert_eq!(decode(&hex(block), 13).unwrap(), b"abcabcabcabca");
    rejects(decode(&patched(block, 4, &[12]), 12), "exceeds");
    rejects(decode(&patched(block, 4, &[14]), 14), "shorter");
    let mut trailing = patched(block, 8, &[0x0F]);
    trailing.insert(26, 0);
    rejects(decode(&trailing, 13), "after the LZVN end marker");
    // The payload ends inside the end marker although the input goes on.
    rejects(decode(&patched(block, 8, &[0x0D]), 13), "unexpected end");
    rejects(
        decode(&stream_of(&[lzvn_block(8, b"\xE3abc\xF5")]), 8),
        "distance",
    );

    for (stream, len, message) in [
        ("E1 61 00 02 06 00 00 00 00 00 00 00", 4, "distance"),
        ("E1 61 00 00 06 00 00 00 00 00 00 00", 4, "distance"),
        ("E1 61 1E 06 00 00 00 00 00 00 00", 1, "undefined"),
        ("E3 61 62 63 38 03 06 00 00 00 00", 13, "unexpected end"),
        ("E3 61 62 63 F6 06 00 00 00 00 00 00 00", 9, "distance"),
        ("E3 61 62 63 0E 38 03", 13, "unexpected end"),
    ] {
        rejects(decode_bare(&hex(stream), len), message);
    }
}

#[test]
fn defines_219_lzvn_opcodes() {
    let defined = (0..=255u8).filter(|&op| {
        let mut stream = vec![0xE1, b'a', 0x00, 1, op];
        stream.resize(400, 0);
        !decode_bare(&stream, 4).is_err_and(|error| error.to_string().contains("undefined"))
    });
    assert_eq!(defined.count(), 219);
}

#[test]
fn rejects_malformed_packed_blocks() {
    let decode = |stream: Vec<u8>| decode(&stream, 4096);

    rejects(decode(patched(ONE_LITERAL, 32, &[0xF7])), "add up");
    rejects(decode(patched(ONE_LITERAL, 32, &[0xD7])), "add up");
    rejects(decode(patched(ONE_LITERAL, 142, &[0x7F])), "padding");
    let short = hex(ONE_LITERAL);
    rejects(decode(short[..short.len() - 5].to_vec()), "unexpected end");
    let small = patched(ONE_LITERAL, 5, &[0x0F]);
    rejects(super::tests::decode(&small, 0x0F00), "unpacked size");
    let large = patched(ONE_LITERAL, 5, &[0x11]);
    rejects(super::tests::decode(&large, 0x1100), "shorter");

    // Header size below the minimum, and off by one either way.
    rejects(decode(patched(ONE_LITERAL, 24, &[31])), "too small");
    rejects(decode(patched(ONE_LITERAL, 24, &[32])), "add up");
    rejects(decode(patched(ONE_LITERAL, 24, &[130])), "truncated freq");
    rejects(decode(patched(ONE_LITERAL, 24, &[132])), "header size");
    rejects(
        decode(patched(ONE_LITERAL, 24, &[0xFF; 4])),
        "unexpected end",
    );

    let (a, b, c) = (8, 16, 24);
    for (offset, at, width, value, message) in [
        (a, 0, 20, 40_004, "too many"),
        (a, 40, 20, 10_001, "too many"),
        (a, 0, 20, 3, "multiple of 4"),
        // Fewer literals than the triplets use.
        (a, 0, 20, 0, "literals are exhausted"),
        (a, 20, 20, 0xF_FFFF, "unexpected end"),
        (b, 40, 20, 0xF_FFFF, "unexpected end"),
        // Padding without a literal payload.
        (a, 60, 3, 6, "bit stream"),
        (c, 32, 10, 64, "state"),
        (c, 42, 10, 64, "state"),
        (c, 52, 10, 256, "state"),
        // D symbol 0 in the first triplet.
        (c, 52, 10, 0, "distance"),
    ] {
        rejects(
            decode(with_field(ONE_LITERAL, offset, at, width, value)),
            message,
        );
    }
    // Unused bits are ignored.
    assert!(decode(with_field(ONE_LITERAL, a, 63, 1, 1)).is_ok());
    assert!(decode(with_field(ONE_LITERAL, b, 63, 1, 1)).is_ok());
    assert!(decode(with_field(ONE_LITERAL, c, 62, 2, 3)).is_ok());
    // No literals need no literal table reads, but one that is present counts.
    assert!(decode(with_field(ONE_LITERAL, a, 0, 20, 40_000)).is_ok());

    // One byte less of either payload, moved to the other.
    let mut stream = with_field(VARIED, a, 20, 20, 40);
    stream.remove(173);
    rejects(decode(stream), "bit stream");
}

// The encoder's eight spare bytes are not needed.
#[test]
fn accepts_lmd_payload_without_spare_bytes() {
    let mut stream = with_field(ONE_LITERAL, 16, 40, 20, 4);
    stream.drain(ONE_LITERAL_HEADER_LEN..ONE_LITERAL_HEADER_LEN + 8);
    assert_eq!(decode(&stream, 4096).unwrap(), [b'A'; 4096]);
    let mut stream = with_field(ONE_LITERAL, 16, 40, 20, 3);
    stream.drain(ONE_LITERAL_HEADER_LEN..ONE_LITERAL_HEADER_LEN + 9);
    rejects(decode(&stream, 4096), "bit stream");
}

#[test]
fn rejects_malformed_plain_blocks() {
    for (offset, bytes, message) in [
        (8, &[13u8, 0, 0, 0][..], "payload sizes"),
        (20, &[0xFF; 4], "payload sizes"),
        (12, &[0xFF; 4], "too many"),
        (28, &[1, 0, 0, 0], "bit count"),
        (28, &[0xF8, 0xFF, 0xFF, 0xFF], "bit count"),
        (40, &[0, 0, 0, 0x80], "bit count"),
        (38, &[0, 4], "state"),
        (44, &[64, 0], "state"),
        (770 - 2, &[1, 0], "add up"),
        (50, &[0xFF, 0xFF], "add up"),
    ] {
        let mut stream = plain();
        stream[offset..offset + bytes.len()].copy_from_slice(bytes);
        rejects(decode(&stream, 4096), message);
    }
    let mut stream = plain();
    stream[770] = 1;
    assert!(decode(&stream, 4096).is_ok());
}

#[test]
fn next_states_cover_the_table_once() {
    // Frequencies 1, 2, ... with the remainder last, and one symbol alone.
    for states in [64usize, 256, 1024] {
        let mut frequencies = Vec::new();
        let mut left = states;
        while left > frequencies.len() + 1 {
            frequencies.push(frequencies.len() as u16 + 1);
            left -= frequencies.len();
        }
        frequencies.push(left as u16);
        for frequencies in [frequencies, vec![states as u16]] {
            let mut seen = vec![vec![0u8; states]; frequencies.len()];
            let mut emitted = 0;
            for_each_state(&frequencies, states, |state, symbol, bits, base| {
                assert_eq!(state, emitted);
                emitted += 1;
                let base = usize::from(base);
                for next in &mut seen[symbol][base..base + (1 << bits)] {
                    *next += 1;
                }
            });
            assert_eq!(emitted, states);
            assert!(seen.iter().flatten().all(|&count| count == 1));
        }
    }
}

#[test]
fn value_tables_match_the_spec() {
    let d: [ValueEntry; 64] = value_table(&[1; 64], |symbol| (symbol / 4) as u8);
    assert_eq!((d[4].value, d[4].extra_bits), (4, 1));
    assert_eq!((d[37].value, d[37].extra_bits), (2556, 9));
    assert_eq!((d[63].value, d[63].extra_bits), (229_372, 15));
}

#[test]
fn rejects_output_size_mismatch() {
    for (stream, len) in [
        (hex(RAW), 5),
        (hex(LZVN_BLOCK), 46),
        (hex(VARIED), 4096),
        (plain(), 4096),
    ] {
        for wrong in [0, len - 1, len + 1] {
            assert!(decode(&stream, wrong).is_err());
        }
    }
    assert!(decode_bare(&hex(BARE), 61).is_err());
    assert!(decode_bare(&hex(BARE), 63).is_err());
}

#[test]
fn rejects_every_truncation() {
    for (stream, len) in [
        (hex(RAW), 5),
        (hex(LZVN_BLOCK), 46),
        (hex(ACROSS_BLOCKS), 12),
        (hex(ONE_LITERAL), 4096),
        (hex(VARIED), 4096),
        (plain(), 4096),
    ] {
        for cut in 0..stream.len() {
            assert!(decode(&stream[..cut], len).is_err(), "cut at {cut}");
        }
    }
    let bare = hex(BARE);
    for cut in 0..bare.len() {
        assert!(decode_bare(&bare[..cut], 62).is_err(), "cut at {cut}");
    }
}

#[test]
fn survives_bit_flips() {
    for (stream, len) in [
        (hex(LZVN_BLOCK), 46),
        (hex(ACROSS_BLOCKS), 12),
        (hex(ONE_LITERAL), 4096),
        (hex(VARIED), 4096),
        (plain(), 4096),
    ] {
        for bit in 0..stream.len() * 8 {
            let mut damaged = stream.clone();
            damaged[bit / 8] ^= 1 << (bit % 8);
            let _ = decode(&damaged, len);
            // A second flip elsewhere gets past the first check more often.
            let other = (bit * 7919 + 13) % (stream.len() * 8);
            damaged[other / 8] ^= 1 << (other % 8);
            let _ = decode(&damaged, len);
        }
    }
    let bare = hex(BARE);
    for index in 0..bare.len() {
        for value in 0..=255 {
            let mut damaged = bare.clone();
            damaged[index] = value;
            let _ = decode_bare(&damaged, 62);
        }
    }
}
