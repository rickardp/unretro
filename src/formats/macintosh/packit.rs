//! `PackIt` (`.pit`) archives.
//!
//! Written from the format specification in `docs/packit/`; section numbers
//! refer to it.

#[cfg(feature = "edit")]
pub(crate) mod edit;

use crate::Metadata;
use crate::compat::{String, Vec, format};
use crate::error::{Error, Result};
use crate::format::ContainerFormat;
use crate::formats::common::crc16;
use crate::formats::members::{Member, MemberList, Members};

use super::sit::huffman;
use super::{file_name, file_time};

const LABEL: &str = "PackIt";
// A byte takes at least one bit.
const BUDGET_RATIO: u64 = 8;

const MARKER_LEN: usize = 4;
const HEADER_LEN: usize = 94;
const CRC_LEN: usize = 2;

/// Whether `data` starts with a member whose header is sound, or is an archive
/// without members. Encrypted members cannot be checked: see
/// [`is_encrypted_packit_archive`].
#[must_use]
pub fn is_packit_archive(data: &[u8]) -> bool {
    data == b"PEnd" || first_header(data).is_some_and(|header| is_header(&header))
}

/// Whether `data` starts with the marker of an encrypted member. That is weak
/// evidence, for files with the name or Finder type of an archive only.
#[must_use]
pub fn is_encrypted_packit_archive(data: &[u8]) -> bool {
    data.starts_with(b"PMa5") || data.starts_with(b"PMa6")
}

fn first_header(data: &[u8]) -> Option<Vec<u8>> {
    let rest = data.get(MARKER_LEN..)?;
    match &data[..MARKER_LEN] {
        b"PMag" => Some(rest.get(..HEADER_LEN)?.to_vec()),
        b"PMa4" => {
            let mut stream = huffman::Stream::new(rest).ok()?;
            // No header is one repeated byte (section 8).
            if stream.is_constant() {
                return None;
            }
            stream.read(HEADER_LEN).ok()
        }
        _ => None,
    }
}

// Section 4.
fn is_header(header: &[u8]) -> bool {
    header.len() == HEADER_LEN
        && (1..=63).contains(&header[0])
        && crc16::xmodem(&header[..92]).to_be_bytes() == header[92..]
}

pub(crate) fn open(data: &[u8], prefix: String, depth: u32) -> Result<Members> {
    if depth == 0 {
        return Err(Error::MaxDepthExceeded);
    }
    if !is_packit_archive(data) && !is_encrypted_packit_archive(data) {
        return Err(Error::invalid_format("Not a PackIt archive"));
    }
    let mut list = MemberList::new(LABEL, data.len(), BUDGET_RATIO);
    read_members(data, &mut list);
    Ok(list.finish(prefix, ContainerFormat::PackIt))
}

const DAMAGED: &str = "a member is cut off or damaged";
const TOO_LARGE: &str = "output exceeds the size budget for this input";

// A length, or why no other member can be found.
type Step = core::result::Result<usize, &'static str>;

// Section 3.
fn read_members(mut rest: &[u8], list: &mut MemberList) {
    for number in 1u32.. {
        let Some((marker, body)) = rest.split_first_chunk::<MARKER_LEN>() else {
            return list.incomplete("the archive is cut off");
        };
        let used = match marker {
            b"PEnd" => return,
            b"PMag" => read_stored(body, list),
            b"PMa4" => read_coded(body, list),
            b"PMa5" | b"PMa6" => {
                list.skip(format!("encrypted member {number}"), "encrypted");
                Err("members behind an encrypted one cannot be found")
            }
            _ => Err("a member marker is damaged"),
        };
        match used {
            Ok(used) => rest = &body[used..],
            Err(why) => return list.incomplete(why),
        }
    }
}

fn be32(data: &[u8], at: usize) -> u32 {
    u32::from_be_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]])
}

// Section 4. The result is the length of both forks and their checksum.
fn body_len(header: &[u8]) -> Step {
    if !is_header(header) {
        return Err("the header of a member is damaged");
    }
    let long = |at| be32(header, at);
    let len = u64::from(long(76)) + u64::from(long(80)) + CRC_LEN as u64;
    crate::limits::checked_output_size(len, LABEL).map_err(|_| TOO_LARGE)
}

// The result of both readers is the number of bytes used.
fn read_stored(body: &[u8], list: &mut MemberList) -> Step {
    let header = body.get(..HEADER_LEN).ok_or(DAMAGED)?;
    let len = body_len(header)?;
    let plain = body[HEADER_LEN..].get(..len).ok_or(DAMAGED)?;
    list.charge(plain.len()).map_err(|_| TOO_LARGE)?;
    add(list, header, plain.to_vec(), "stored");
    Ok(HEADER_LEN + len)
}

// Section 5: the marker is followed by one stream for the whole member.
fn read_coded(body: &[u8], list: &mut MemberList) -> Step {
    let mut stream = huffman::Stream::new(body).map_err(|_| DAMAGED)?;
    if stream.is_constant() {
        return Err(DAMAGED);
    }
    let header = stream.read(HEADER_LEN).map_err(|_| DAMAGED)?;
    let len = body_len(&header)?;
    // Every byte takes at least one bit.
    if len as u64 > (body.len() - stream.consumed() + 1) as u64 * 8 {
        return Err(DAMAGED);
    }
    list.charge(len).map_err(|_| TOO_LARGE)?;
    let plain = stream.read(len).map_err(|_| DAMAGED)?;
    add(list, &header, plain, "huffman");
    Ok(stream.consumed())
}

// `plain` has the forks and their checksum.
fn add(list: &mut MemberList, header: &[u8], mut plain: Vec<u8>, method: &str) {
    let long = |at| be32(header, at);
    let code = |at| long(at).to_be_bytes();
    let path = file_name(&header[1..=usize::from(header[0])]);
    let crc = plain.split_off(plain.len() - CRC_LEN);
    if crc16::xmodem(&plain).to_be_bytes() != crc[..] {
        return list.skip(path, "wrong checksum");
    }
    let resource_fork = plain.split_off(long(76) as usize);
    list.add(Member {
        path,
        data: plain,
        resource_fork,
        metadata: Metadata::new()
            .with_type_creator(code(64), code(68))
            .with_finder_flags(u16::from_be_bytes([header[72], header[73]]))
            .with_created(file_time(long(84)))
            .with_modified(file_time(long(88)))
            .with_compression_method(method),
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Container;

    // Section 7: a stored and a coded member.
    const VECTOR: &[u8] = include_bytes!("../../../testdata/packit/two-members.pit");

    fn read(data: &[u8]) -> Members {
        open(data, "p".into(), 1).unwrap()
    }

    // The two bytes of the vector are no resource fork.
    const CLEAN: &str =
        "PackIt: 'a.txt' has a resource fork without a resource map, which is left out";

    fn problem(members: &Members) -> String {
        members.skipped_entries().unwrap_or_default()
    }

    #[test]
    fn detects_both_kinds_of_members() {
        let archive = VECTOR;
        assert_eq!(archive.len(), 162);
        assert!(is_packit_archive(archive));
        assert!(is_packit_archive(&archive[107..]));
        for cut in 0..98 {
            assert!(!is_packit_archive(&archive[..cut]));
        }
        for at in [0, 4, 10, 80, 96] {
            let mut damaged = archive.to_vec();
            damaged[at] ^= 1;
            assert!(!is_packit_archive(&damaged), "{at}");
        }
        let mut damaged = archive[107..].to_vec();
        damaged[20] ^= 0x10;
        assert!(!is_packit_archive(&damaged));
        assert!(!is_packit_archive(b"PEnd "));
        assert!(!is_packit_archive(&[&b"PMa4"[..], &[0xFF; 200]].concat()));
        assert!(!is_packit_archive(b"PMa5 whatever"));
        assert!(is_encrypted_packit_archive(b"PMa5 whatever"));
    }

    #[test]
    fn reads_both_kinds_of_members() {
        for archive in [VECTOR.to_vec(), [VECTOR, b"tail"].concat()] {
            let members = read(&archive);
            assert_eq!(problem(&members), CLEAN);
            assert_eq!(members.info().entry_count, Some(2));
            assert_eq!(members.get_file("a.txt"), Some(&b"hello"[..]));
            let fork = members.get_file("a.txt/..namedfork/rsrc");
            assert_eq!(fork, Some(&[1, 2][..]));
            assert_eq!(members.get_file("b"), Some(&b"aaaabbc"[..]));
        }
        let mut methods = Vec::new();
        read(VECTOR)
            .visit(&mut |entry| {
                let metadata = entry.metadata.unwrap();
                assert_eq!(metadata.type_code, Some(*b"TEXT"));
                assert_eq!(metadata.creator_code, Some(*b"ttxt"));
                assert_eq!(metadata.finder_flags, Some(0x0100));
                assert_eq!(metadata.created, file_time(0xA000_0001));
                assert_eq!(metadata.modified, file_time(0xA000_0002));
                methods.push(metadata.compression_method.clone().unwrap());
                Ok(true)
            })
            .unwrap();
        assert_eq!(methods, ["stored", "huffman"]);
    }

    #[test]
    fn an_archive_without_members() {
        assert!(is_packit_archive(b"PEnd"));
        let members = read(b"PEnd");
        assert_eq!(problem(&members), "");
        assert_eq!(members.info().entry_count, Some(0));
    }

    #[test]
    fn damaged_members() {
        // Any damage behind the first header, or a cut, is reported, and what
        // is left is right. The low bits of byte 157 are unused.
        for at in (98..VECTOR.len()).filter(|&at| at != 157) {
            let mut damaged = VECTOR.to_vec();
            damaged[at] ^= 1;
            for data in [&damaged[..], &VECTOR[..at]] {
                let members = read(data);
                assert_ne!(problem(&members), CLEAN, "{at}");
                for (path, plain) in [("a.txt", &b"hello"[..]), ("b", b"aaaabbc")] {
                    let read = members.get_file(path);
                    assert!(read.is_none_or(|data| data == plain), "{at}");
                }
            }
        }
        // The checksum of the forks is wrong; the next member is still found.
        let mut damaged = VECTOR.to_vec();
        damaged[98] ^= 1;
        let members = read(&damaged);
        assert_eq!(problem(&members), "PackIt: 'a.txt': wrong checksum");
        assert_eq!(members.get_file("b"), Some(&b"aaaabbc"[..]));
        // No end marker.
        let members = read(&VECTOR[107..158]);
        assert!(problem(&members).contains("cut off"));
        assert_eq!(members.info().entry_count, Some(1));
    }

    #[test]
    fn declared_lengths_are_checked() {
        for len in [100u32, 1 << 20, u32::MAX] {
            let mut archive = VECTOR.to_vec();
            archive[80..84].copy_from_slice(&len.to_be_bytes());
            let crc = crc16::xmodem(&archive[4..96]).to_be_bytes();
            archive[96..98].copy_from_slice(&crc);
            let members = read(&archive);
            assert_eq!(members.info().entry_count, Some(0));
            assert!(problem(&members).contains("the listing is incomplete"));
        }
    }

    #[test]
    fn encrypted_members_end_the_listing() {
        let archive = [&VECTOR[107..158], b"PMa5 unknown"].concat();
        let members = read(&archive);
        assert_eq!(members.info().entry_count, Some(1));
        assert_eq!(
            problem(&members),
            "PackIt: 'encrypted member 2': encrypted (and 1 more)"
        );
    }
}
