use super::*;

use crate::compat::{ToString, vec};
use crate::formats::common::crc32::crc32;
use std::path::Path;

struct Vector {
    name: String,
    method: Method,
    size: usize,
    crc: u32,
    packed: Vec<u8>,
}

fn vectors() -> Vec<Vector> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/stuffitx-codecs");
    let manifest = std::fs::read_to_string(dir.join("manifest.tsv")).unwrap();
    manifest
        .lines()
        .skip(1)
        .map(|line| {
            let columns: Vec<&str> = line.split('\t').collect();
            Vector {
                name: columns[0].to_string(),
                method: Method::from_key(Some(columns[1].parse().unwrap())),
                size: columns[2].parse().unwrap(),
                crc: u32::from_str_radix(columns[3], 16).unwrap(),
                packed: std::fs::read(dir.join(columns[0])).unwrap(),
            }
        })
        .collect()
}

fn vector(name: &str) -> Vector {
    vectors().into_iter().find(|v| v.name == name).unwrap()
}

fn decode(method: Method, packed: &[u8], limit: usize) -> Decoded {
    super::decode(method, packed, limit, &mut 0)
}

fn is_corrupt(result: &Decoded) -> bool {
    matches!(result, Err(CodecError::Corrupt(_)))
}

#[test]
fn vectors_decode() {
    let vectors = vectors();
    assert_eq!(vectors.len(), 26);
    for v in &vectors {
        // With the known length, and up to the end mark.
        for limit in [v.size, v.size + 1000] {
            let out = decode(v.method, &v.packed, limit).unwrap();
            assert_eq!((out.len(), crc32(&out)), (v.size, v.crc), "{}", v.name);
        }
    }
}

#[test]
fn the_limit_holds() {
    for v in vectors().iter().filter(|v| v.size > 0) {
        for limit in [0, 1, v.size - 1] {
            assert_eq!(
                decode(v.method, &v.packed, limit),
                Err(CodecError::Limit),
                "{} with {limit}",
                v.name
            );
        }
    }
}

#[test]
fn every_byte_is_needed() {
    // The scrambled store has no end mark.
    for v in vectors().iter().filter(|v| v.method != Method::Scrambled) {
        let mut made = 0;
        for len in 0..v.packed.len() {
            let before = made;
            let result = super::decode(v.method, &v.packed[..len], v.size + 1000, &mut made);
            assert!(is_corrupt(&result), "{} cut to {len}", v.name);
            assert!((before..=v.size).contains(&made), "{} cut to {len}", v.name);
        }
        // Nothing is taken from a stored block that is cut off.
        assert!(made >= v.size / 2 || v.name == "m3.bin", "{}", v.name);
    }
}

#[test]
fn a_missing_end_mark_is_forgiven() {
    for v in vectors().iter().filter(|v| v.size > 0) {
        // Neither has a stored block an end symbol.
        if v.method == Method::Scrambled || v.name == "m3.bin" {
            continue;
        }
        let packed = &v.packed[..v.packed.len() - 1];
        let out = decode(v.method, packed, v.size);
        assert_eq!(out.map(|out| crc32(&out)), Ok(v.crc), "{}", v.name);
    }
}

#[test]
fn damaged_streams_end() {
    for v in vectors() {
        let mut packed = v.packed.clone();
        for at in 0..packed.len() {
            for change in [0x01, 0x80, 0xFF] {
                packed[at] ^= change;
                if let Ok(out) = decode(v.method, &packed, 5000) {
                    assert!(out.len() <= 5000);
                }
                packed[at] ^= change;
            }
        }
    }
}

// Data without meaning behind every plausible header.
#[test]
fn random_streams_end() {
    let mut seed = 1u32;
    let mut noise = |len: usize| -> Vec<u8> {
        (0..len)
            .map(|_| {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                (seed >> 16) as u8
            })
            .collect()
    };
    let headers: [(Method, &[u8]); 9] = [
        (Method::Brimstone, &[12, 2]),
        (Method::Brimstone, &[13, 255]),
        (Method::Brimstone, &[16, 16]),
        (
            Method::Cyanide,
            &[20, 0x77, 0, 0, 0x40, 0, 0, 0, 0x30, 0, 0xFF],
        ),
        (Method::Darkhorse, &[20, 0]),
        (Method::Blend, &[0x77, 1, 0, 0, 2, 0, 20, 0]),
        // Blocks of 16,383 bytes with each transform and ranking.
        (
            Method::Iron,
            &[0xEC, 0x7B, 0x59, 0xF3, 0x9E, 0x6B, 0x06, 0, 0, 1, 1, 0],
        ),
        (
            Method::Iron,
            &[0xEE, 0x7B, 0x59, 0xF3, 0x9E, 0x6B, 0x06, 0, 0, 1, 1, 0],
        ),
        (
            Method::Iron,
            &[0xED, 0x7B, 0x59, 0xF3, 0x9E, 0x6B, 0x06, 0, 0, 1, 1, 0],
        ),
    ];
    for (method, header) in headers {
        for _ in 0..200 {
            let packed = [header, &noise(4000)].concat();
            let _ = decode(method, &packed, 100_000);
        }
    }
}

// codec-vectors.md 4.
#[test]
fn rejected_streams() {
    let with = |name: &str, at: usize, value: u8| {
        let mut v = vector(name);
        v.packed[at] = value;
        decode(v.method, &v.packed, v.size + 1000)
    };
    assert!(is_corrupt(&with("b1.bin", 1, 1)));
    assert!(is_corrupt(&with("c1.bin", 9, 11)));
    assert!(is_corrupt(&with("c1.bin", 1, 0x78)));
    assert_eq!(with("c1.bin", 2, 0xFF), Err(CodecError::Limit));
    assert!(is_corrupt(&with("d1.bin", 0, 31)));
    assert!(is_corrupt(&with("x1.bin", 1, 4)));
    assert!(is_corrupt(&with("x1.bin", 5, 201)));
    assert!(is_corrupt(&with("x1.bin", 5, 0)));
    // A plain size of 0 in the raw block, and limits beyond all reason.
    assert!(is_corrupt(&decode(
        Method::Iron,
        &[0xEC, 0x7B, 0x59, 0xF3, 0x9E, 0x6B, 0x06, 0x0C, 0x01],
        99
    )));
    assert!(is_corrupt(&decode(Method::Iron, &[0, 0, 0, 0, 0, 1], 99)));
}

#[test]
fn stored_data_is_copied_up_to_the_limit() {
    assert_eq!(decode(Method::Stored, b"abc", 3).unwrap(), b"abc");
    assert_eq!(decode(Method::Stored, b"abc", 9).unwrap(), b"abc");
    assert_eq!(decode(Method::Stored, b"abc", 2), Err(CodecError::Limit));
}

#[test]
fn keys_without_a_decoder_are_unsupported() {
    for key in [7, 8, 11, u64::MAX] {
        assert!(matches!(
            decode(Method::from_key(Some(key)), b"abc", 3),
            Err(CodecError::Unsupported(_))
        ));
    }
    assert_eq!(Method::from_key(None), Method::Stored);
}

// Before anything is decoded, as the work memory is several times the block.
#[test]
fn sorted_blocks_are_limited() {
    let len = sorting::MAX_BLOCK as u32 + 1;
    let mut cyanide = b"\x16w".to_vec();
    cyanide.extend(len.to_be_bytes());
    cyanide.extend([0; 5]);
    // Two flags and nine parameters of 0 up to bit 20. From bit 24: a block, its
    // length + 1 as two bits of 27, coded, and its start row 0.
    let mut iron = vec![0; 12];
    for at in (3..20).step_by(2).chain([25, 27 + 1, 27 + 26, 56]) {
        iron[at / 8] |= 1 << (at % 8);
    }
    iron.extend([0; 40]);
    for (method, packed) in [(Method::Cyanide, cyanide), (Method::Iron, iron)] {
        for (limit, error) in [
            (len as usize - 1, CodecError::Limit),
            (1 << 28, sorting::TOO_LARGE),
        ] {
            assert_eq!(decode(method, &packed, limit), Err(error), "{method:?}");
        }
    }
}

#[cfg(feature = "edit")]
const METHODS: [Method; 8] = [
    Method::Stored,
    Method::Brimstone,
    Method::Cyanide,
    Method::Darkhorse,
    Method::Deflate,
    Method::Blend,
    Method::Scrambled,
    Method::Iron,
];

#[cfg(feature = "edit")]
fn contents() -> Vec<Vec<u8>> {
    let mut state = 1u32;
    let mut noise = |len: usize, bits: u32| -> Vec<u8> {
        let next = |_| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> (32 - bits)) as u8
        };
        (0..len).map(next).collect()
    };
    let source = include_bytes!("brimstone.rs").to_vec();
    let mut mixed = source.clone();
    mixed.extend(noise(20_000, 8));
    mixed.extend(vec![0; 70_000]);
    mixed.extend(noise(30_000, 2));
    mixed.extend_from_slice(&source);
    vec![
        b"\0".to_vec(),
        b"\xFF".to_vec(),
        b"ab".to_vec(),
        b"\0\0\0".to_vec(),
        b"abracadabra".to_vec(),
        (0..=255).rev().collect(),
        vec![0; 300_000],
        vec![0xE8; 1000],
        noise(70_000, 8),
        noise(50_000, 1),
        source,
        mixed,
    ]
}

#[test]
#[cfg(feature = "edit")]
fn encoded_data_decodes() {
    for plain in contents() {
        for method in METHODS {
            let name = method.name();
            let packed = encode(method, &[], &plain).unwrap();
            // Up to the end mark, which is the last byte.
            let limit = plain.len() + 1000;
            assert!(decode(method, &packed, limit).unwrap() == plain, "{name}");
            if !matches!(method, Method::Stored | Method::Scrambled) {
                assert!(is_corrupt(&decode(
                    method,
                    &packed[..packed.len() - 1],
                    limit
                )));
            }
            // Data that does not get smaller hardly grows.
            assert!(
                packed.len() <= plain.len() + plain.len() / 16 + 200,
                "{name}"
            );
        }
    }
}

// Bytes that do not repeat.
#[cfg(feature = "edit")]
fn code_like(len: u32) -> Vec<u8> {
    let mut state = 1u32;
    let mut next = || {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (state >> 24) as u8
    };
    (0..len).map(|_| next()).collect()
}

#[test]
#[cfg(feature = "edit")]
fn parameters_are_kept() {
    let plain = &contents()[10];
    for v in vectors() {
        let packed = encode(v.method, &v.packed, plain).unwrap();
        assert!(
            decode(v.method, &packed, plain.len() + 1).unwrap() == *plain,
            "{}",
            v.name
        );
        let same = match v.method {
            // Iron always ranks in the plain way.
            Method::Iron => packed[0] & 1 == v.packed[0] & 1,
            Method::Scrambled => packed[..3] == v.packed[..3],
            _ => true,
        };
        assert!(same, "{}", v.name);
    }
    let packed = encode(Method::Brimstone, &[23, 6, 9, 9], plain).unwrap();
    assert_eq!(packed[..2], [23, 6]);
    let packed = encode(Method::Brimstone, &[28, 255, 9, 9], plain).unwrap();
    assert_eq!(packed[..2], BRIMSTONE);
    // One real archive has 17.
    let far = [&code_like(1 << 17)[..], &[0; 9], &code_like(1 << 17)].concat();
    for bits in [0, 17, 20, 23, 24, 25] {
        let packed = encode(Method::Darkhorse, &[bits, 0], &far).unwrap();
        assert_eq!(packed[0], if bits > 24 { WINDOW_BITS } else { bits });
        assert!(decode(Method::Darkhorse, &packed, far.len() + 1).unwrap() == far);
        // The repetition is too far back for the window that is stated.
        assert_eq!(packed.len() > 3 << 16, bits <= 17, "{bits}");
    }
}

// The vectors come from an encoder of its own.
#[test]
#[cfg(feature = "edit")]
fn brimstone_makes_the_same_choices() {
    for v in vectors().iter().filter(|v| v.method == Method::Brimstone) {
        let plain = decode(v.method, &v.packed, v.size).unwrap();
        let mut packed = Vec::new();
        brimstone::encode([v.packed[0], v.packed[1]], &plain, &mut packed).unwrap();
        assert!(packed == v.packed, "{}", v.name);
    }
}

#[test]
#[cfg(feature = "edit")]
fn unknown_methods_are_not_encoded() {
    for key in [7, 11, 99] {
        let method = Method::from_key(Some(key));
        assert!(matches!(
            encode(method, &[], b"x"),
            Err(CodecError::Unsupported(_))
        ));
    }
}
