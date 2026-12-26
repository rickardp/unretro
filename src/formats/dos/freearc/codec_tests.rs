use super::codec::{Decoded, Stream, UNSUPPORTED, open};
use super::work::Work;
use crate::compat::{String, Vec, vec};
use crate::formats::common::crc32::{crc32, crc32_update};
use std::path::PathBuf;

struct Vector {
    name: String,
    method: String,
    packed: Vec<u8>,
    size: u64,
    crc: u32,
}

fn directory() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("testdata/freearc-codecs")
}

// The README next to the streams lists what they decode to.
fn vectors() -> Vec<Vector> {
    let table = std::fs::read_to_string(directory().join("README.md")).unwrap();
    let vectors: Vec<Vector> = table
        .lines()
        .filter_map(|line| {
            let cells: Vec<&str> = line
                .split('|')
                .map(|cell| cell.trim().trim_matches('`'))
                .collect();
            let &[_, name, method, packed, _, size, crc, ..] = &cells[..] else {
                return None;
            };
            let size = size.replace(',', "").parse().ok()?;
            let data = std::fs::read(directory().join(name).with_extension("bin")).unwrap();
            assert_eq!(packed.replace(',', ""), data.len().to_string(), "{name}");
            Some(Vector {
                name: name.into(),
                method: method.into(),
                packed: data,
                size,
                crc: u32::from_str_radix(crc, 16).unwrap(),
            })
        })
        .collect();
    assert_eq!(vectors.len(), 67);
    vectors
}

fn vector(name: &str) -> Vector {
    vectors()
        .into_iter()
        .find(|vector| vector.name == name)
        .unwrap()
}

// Size and CRC-32 of the output; gives up once it is larger than `limit`.
fn drain(mut stream: Stream<'_>, limit: u64) -> Decoded<(u64, u32)> {
    let mut piece = Vec::new();
    let mut register = u32::MAX;
    let mut size = 0;
    while size <= limit && stream.next(&mut piece)? {
        size += piece.len() as u64;
        register = crc32_update(register, &piece);
    }
    Ok((size, !register))
}

fn decode(method: &str, packed: &[u8], limit: u64) -> Decoded<(u64, u32)> {
    drain(open(method, packed, limit, &Work::new(1 << 30))?, limit)
}

fn noise(seed: &mut u32) -> u32 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 17;
    *seed ^= *seed << 5;
    *seed
}

#[test]
fn vectors_decode() {
    let mut failures = Vec::new();
    for vector in vectors() {
        let got = decode(&vector.method, &vector.packed, vector.size);
        if got != Ok((vector.size, vector.crc)) {
            failures.push((vector.name, got));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
fn chained_codecs() {
    // Three stages, the outer two with stored blocks.
    let abra = vector("ppmd-abra");
    let stored = [&(-11i32).to_le_bytes()[..], b"abracadabra"].concat();
    let expected = Ok((11, crc32(b"abracadabra")));
    assert_eq!(decode("lzp:8mb:64:h18", &stored, 11), expected);
    let twice = [&(-15i32).to_le_bytes()[..], &stored].concat();
    assert_eq!(decode("lzp+lzp", &twice, 11), expected);
    assert_eq!(decode("lzp,lzp", &twice, 11), expected);
    let level0 = [&[0; 4][..], &abra.packed].concat();
    assert_eq!(decode("ppmd:4:1mb+tta", &level0, 11), expected);
    let blocks = [&(-16i32).to_le_bytes()[..], &level0].concat();
    assert_eq!(decode("ppmd:4:1mb+tta+lzp", &blocks, 11), expected);

    let inner = vector("lzp-text");
    let header = [
        inner.packed.len() as i32,
        -1,
        0,
        0,
        inner.packed.len() as i32,
        0,
        0,
    ];
    let mut packed: Vec<u8> = header.iter().flat_map(|x| x.to_le_bytes()).collect();
    packed.extend_from_slice(&inner.packed);
    assert_eq!(
        decode(&[&inner.method, "+grzip"].concat(), &packed, inner.size),
        Ok((inner.size, inner.crc))
    );
}

#[test]
fn method_parameters() {
    let abra = vector("ppmd-abra");
    let expected = Ok((abra.size, abra.crc));
    for method in ["ppmd:o4:m20", "ppmd:=4:mem1024k", "ppmd:9:1mb:4:c0"] {
        assert_eq!(decode(method, &abra.packed, 11), expected, "{method}");
    }
    let text = vector("lzp-text");
    for method in ["lzp:b64kb:5:h=12", "lzp:64kb:90%:5:h12:d2gb:s32"] {
        assert_eq!(
            decode(method, &text.packed, text.size),
            Ok((text.size, text.crc)),
            "{method}"
        );
    }
    for method in [
        "ppmd:1:1mb",
        "ppmd:129:1mb",
        "ppmd:4:2047b",
        "ppmd:4:2gb",
        "ppmd:4:99999999999999999999gb",
        "ppmd:4:64^",
        "ppmd:4:2063b:r",
        "ppmd:4:1mb:r3",
        "ppmd:4:1mb:x",
        "ppmd:4:é",
        "lzp:h0",
        "lzp:h25",
        "lzp:0",
        "lzp:s0",
        "lzp:s",
        "delta-x",
    ] {
        assert_eq!(
            decode(method, &abra.packed, 11),
            Err(UNSUPPORTED),
            "{method}"
        );
    }
}

#[test]
fn truncated_streams_are_rejected() {
    for vector in vectors() {
        // Cut at the end of a block, these formats have no way to tell.
        let blocks = ["grzip", "lzp", "tta"]
            .iter()
            .any(|name| vector.method.starts_with(name));
        let packed = &vector.packed;
        let steps = if vector.size > 1 << 20 { 5 } else { 25 };
        let step = packed.len().div_ceil(steps);
        let near_end = packed.len().saturating_sub(6)..packed.len();
        for len in (0..packed.len()).step_by(step).chain(near_end) {
            match decode(&vector.method, &packed[..len], vector.size) {
                Err(_) => {}
                Ok((size, _)) => {
                    assert!(blocks && size < vector.size, "{} at {len}", vector.name);
                }
            }
        }
        let longer = [&packed[..], &[0]].concat();
        let got = decode(&vector.method, &longer, vector.size);
        assert!(
            got.is_err() || vector.name == "tta-stored",
            "{}",
            vector.name
        );
    }
}

#[test]
fn damaged_streams_do_not_panic() {
    let mut seed = 0x1234_5678;
    for vector in vectors() {
        let rounds = if vector.size > 100_000 { 4 } else { 40 };
        for round in 0..rounds {
            let mut packed = vector.packed.clone();
            // Headers more often than the rest.
            let range = if round % 2 == 0 { 40 } else { packed.len() };
            let at = noise(&mut seed) as usize % range.min(packed.len());
            packed[at] ^= 1 << (noise(&mut seed) % 8);
            if round % 3 == 0 {
                let at = noise(&mut seed) as usize % packed.len();
                packed[at] = noise(&mut seed) as u8;
            }
            let _ = decode(&vector.method, &packed, 2 * vector.size);
        }
    }
}

#[test]
fn random_data_does_not_panic() {
    let mut seed = 0x9E37_79B9;
    let headers: [(&str, &[u8]); 15] = [
        ("ppmd:3:2kb", &[]),
        ("ppmd:128:2064b:r", &[]),
        ("ppmd:6:9001b:r", &[]),
        ("ppmd:16:4kb:r2", &[]),
        ("tor", &[1, 0, 0, 0, 1, 0]),
        ("tor", &[2, 0, 0, 0, 1, 0]),
        ("tor", &[3, 2, 0, 0, 1, 0]),
        ("tor", &[4, 255, 0, 0, 1, 0, 0]),
        ("lzp:4kb:1:h1:s1", &[0xFF, 7, 0, 0]),
        ("lzp:4kb:l1:h1", &[0xFF, 7, 0, 0]),
        (
            "tta",
            &[3, 0, 2, 16, 0, 0, 0, 0, 0, 16, 0, 0, 0xF0, 7, 0, 0],
        ),
        (
            "tta",
            &[3, 1, 255, 32, 0, 0, 0, 0, 0, 16, 0, 0, 0xF0, 7, 0, 0],
        ),
        ("tta", &[2, 2, 1, 8, 0, 0, 0, 0, 0, 1, 0, 0]),
        (
            "grzip",
            &[
                0, 16, 0, 0, 1, 1, 1, 0, 0, 1, 0, 0, 9, 0, 0, 0, 0xE4, 7, 0, 0, 0, 0, 0, 0, 0, 0,
                0, 0,
            ],
        ),
        (
            "grzip",
            &[
                0, 16, 0, 0, 0xFF, 0xFF, 0xFF, 0xFF, 0, 8, 2, 0, 0, 0, 0, 0, 0xE4, 7, 0, 0, 0, 0,
                0, 0, 0, 0, 0, 0,
            ],
        ),
    ];
    for (method, header) in headers {
        for round in 0..20 {
            let mut packed = header.to_vec();
            // Skewed towards small values in some rounds.
            packed.extend((0..2048).map(|_| (noise(&mut seed) >> (8 + round % 12)) as u8));
            let _ = decode(method, &packed, 1 << 18);
        }
    }
}

#[test]
fn wrong_parameters_and_noise_terminate() {
    // Other parameters than the encoder's keep the model consistent but
    // fill it differently; noise mostly decodes too. Neither may panic.
    let mut seed = 0xDEAD_BEEF;
    let streams = [
        vector("ppmd-default").packed,
        vector("ppmd-cutoff-deep").packed,
        (0..20_000).map(|_| noise(&mut seed) as u8).collect(),
    ];
    for method in [
        "ppmd:2:2kb",
        "ppmd:5:12kb",
        "ppmd:5:40kb:r",
        "ppmd:32:30kb:r",
        "ppmd:12:3000b:r",
        "ppmd:6:40kb:r2",
        "ppmd:64:20kb:r2",
    ] {
        for packed in &streams {
            let _ = decode(method, packed, 1 << 20);
        }
    }
}

#[test]
fn oversized_requests_are_refused() {
    let block = |fields: [i32; 7]| -> Vec<u8> {
        fields
            .iter()
            .flat_map(|field| field.to_le_bytes())
            .collect()
    };
    let cases: [(&str, Vec<u8>); 9] = [
        ("tor", vec![1, 4, 0xFF, 0xFF, 0xFF, 0xFF, 0, 0, 0, 0]),
        ("tor", vec![0, 4, 0, 0, 1, 0]),
        ("grzip", block([1 << 30, -1, 0, 0, 1 << 30, 0, 0])),
        ("grzip", block([-1, -1, 0, 0, 0, 0, 0])),
        ("grzip", block([28, -2, 1, 0, 28, 0, 0])),
        ("lzp:1mb", (2i32 << 20).to_le_bytes().to_vec()),
        ("lzp:4gb", i32::MIN.to_le_bytes().to_vec()),
        ("lzp", vec![0; 4]),
        (
            "tta",
            vec![
                1, 0, 1, 16, 0, 0, 0, 0, 0xFF, 0xFF, 0xFF, 0xFF, 1, 0, 0, 0, 0,
            ],
        ),
    ];
    for (method, packed) in cases {
        assert!(
            decode(method, &packed, 1 << 20).is_err(),
            "{method} {packed:?}"
        );
    }

    // A record filter within a record filter.
    let inner = block([0, -2, 1, 0, 0, 0, 0]);
    let empty = block([0; 7]);
    let nested = [&block([0, -2, 1, 0, 56, 0, 0])[..], &inner, &empty].concat();
    assert!(decode("grzip", &nested, 0).is_err());
}
