//! Transactional edits of concatenated BZIP2 streams.
#![cfg(all(feature = "edit", feature = "common"))]

use bzip2::{Compression, bufread::BzDecoder, write::BzEncoder};
use std::io::{Read, Write};
use std::process::Command;
use unretro::{EditErrorKind, EditLimits, Error, Loader};

fn compress(level: u8, bytes: &[u8]) -> Vec<u8> {
    let mut writer = BzEncoder::new(Vec::new(), Compression::new(level.into()));
    writer.write_all(bytes).unwrap();
    writer.finish().unwrap()
}

fn streams(mut bytes: &[u8]) -> Vec<(u8, Vec<u8>)> {
    let mut parts = Vec::new();
    while !bytes.is_empty() {
        let level = bytes[3] - b'0';
        let mut decoder = BzDecoder::new(bytes);
        let mut decoded = Vec::new();
        decoder.read_to_end(&mut decoded).unwrap();
        parts.push((level, decoded));
        bytes = decoder.into_inner();
    }
    parts
}

fn source() -> Vec<u8> {
    [
        compress(1, b"abc"),
        compress(7, b""),
        compress(4, b"defgh"),
        compress(9, b"ij"),
    ]
    .concat()
}

#[test]
fn growth_shrinkage_and_empty_keep_stream_levels_and_boundaries() {
    for payload in [&b"0123456789abc"[..], b"01234", b"012", b""] {
        let mut tx = Loader::from_bytes(source(), "item.bz2").edit().unwrap();
        tx.replace("item", payload).unwrap();
        let encoded = tx.commit_bytes().unwrap();
        let first = payload.len().min(3);
        let third = payload.len().min(8);
        assert_eq!(
            streams(&encoded),
            [
                (1, payload[..first].to_vec()),
                (7, vec![]),
                (4, payload[first..third].to_vec()),
                (9, payload[third..].to_vec()),
            ]
        );
    }
    assert_eq!(
        Loader::from_bytes(source(), "item.bz2")
            .edit()
            .unwrap()
            .commit_bytes()
            .unwrap(),
        source()
    );
}

#[test]
fn validates_later_streams_trailing_bytes_and_aggregate_limits() {
    let original = source();
    let mut broken = original.clone();
    broken.truncate(broken.len() - 3);
    for invalid in [broken, [original.as_slice(), b"trailer"].concat()] {
        assert!(Loader::from_bytes(invalid, "item.bz2").edit().is_err());
    }
    for limits in [
        {
            let mut limits = EditLimits::default();
            limits.max_members = 3;
            limits
        },
        {
            let mut limits = EditLimits::default();
            limits.max_retained_bytes = 9;
            limits
        },
    ] {
        assert!(matches!(
            Loader::from_bytes(original.clone(), "item.bz2").edit_with_limits(limits),
            Err(Error::Edit(err)) if err.kind == EditErrorKind::ResourceLimit
        ));
    }
}

#[test]
fn nested_tar_grows_across_preserved_stream_boundaries() {
    let mut tar = tar::Builder::new(Vec::new());
    let mut header = tar::Header::new_ustar();
    header.set_size(3);
    header.set_cksum();
    tar.append_data(&mut header, "member", &b"old"[..]).unwrap();
    let original = tar.into_inner().unwrap();
    let source = [compress(2, &original[..599]), compress(6, &original[599..])].concat();
    let mut tx = Loader::from_bytes(source, "disk.tar.bz2").edit().unwrap();
    let replacement = b"new contents".repeat(950);
    tx.container("disk.tar")
        .unwrap()
        .replace("member", replacement.as_slice())
        .unwrap();
    let encoded = tx.commit_bytes().unwrap();
    let parts = streams(&encoded);
    assert_eq!(parts.len(), 2);
    assert_eq!((parts[0].0, parts[0].1.len(), parts[1].0), (2, 599, 6));

    let decoded = [parts[0].1.as_slice(), parts[1].1.as_slice()].concat();
    let mut tar = tar::Archive::new(decoded.as_slice());
    let mut entries = tar.entries().unwrap();
    let mut member = entries.next().unwrap().unwrap();
    assert_eq!(member.path().unwrap().to_str(), Some("member"));
    let mut contents = Vec::new();
    member.read_to_end(&mut contents).unwrap();
    assert_eq!(contents, replacement);
    assert!(entries.next().is_none());

    let mut input = tempfile::NamedTempFile::new().unwrap();
    input.write_all(&encoded).unwrap();
    match Command::new("bzip2")
        .arg("-dc")
        .stdin(input.reopen().unwrap())
        .output()
    {
        Ok(output) => {
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert_eq!(output.stdout, decoded);
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => panic!("{err}"),
    }
}
