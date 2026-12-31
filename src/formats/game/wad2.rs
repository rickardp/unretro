use super::flat::{FlatArchive, Listing, MAX_DIRECTORY_END, le32, until_nul};
use crate::compat::{String, format};
use crate::error::{Error, Result};
use crate::format::ContainerFormat;

const WAD2_MAGIC: &[u8; 4] = b"WAD2";
const WAD3_MAGIC: &[u8; 4] = b"WAD3";

const HEADER_SIZE: usize = 12;
const DIR_ENTRY_SIZE: usize = 32;

struct Header {
    count: usize,
    directory: usize,
}

impl Header {
    fn parse(data: &[u8]) -> Option<Self> {
        if !data.starts_with(WAD2_MAGIC) && !data.starts_with(WAD3_MAGIC) {
            return None;
        }
        let count = le32(data, 4)?;
        let directory = le32(data, 8)?;
        let end = u64::from(directory) + u64::from(count) * DIR_ENTRY_SIZE as u64;
        let in_place = count == 0 || directory as usize >= HEADER_SIZE;
        (in_place && end <= MAX_DIRECTORY_END).then_some(Self {
            count: count as usize,
            directory: directory as usize,
        })
    }
}

// Also accepts a file that ends before its directory, which `open` reports.
#[must_use]
pub fn is_wad2_file(data: &[u8]) -> bool {
    Header::parse(data).is_some()
}

pub fn open<D: AsRef<[u8]>>(data: D, prefix: String, depth: u32) -> Result<FlatArchive<D>> {
    if depth == 0 {
        return Err(Error::MaxDepthExceeded);
    }
    let bytes = data.as_ref();
    let header =
        Header::parse(bytes).ok_or_else(|| Error::invalid_format("Not a WAD2 or WAD3 file"))?;
    let end = header.directory + header.count * DIR_ENTRY_SIZE;
    let directory = if header.count == 0 {
        &[]
    } else {
        bytes.get(header.directory..end).ok_or_else(|| {
            Error::invalid_format(format!(
                "WAD2 directory extends past end of file (dir_end={end}, file_size={})",
                bytes.len()
            ))
        })?
    };

    let mut listing = Listing::new(bytes.len());
    for entry in directory.chunks_exact(DIR_ENTRY_SIZE) {
        let name = until_nul(&entry[16..]);
        let offset = i32::from_le_bytes([entry[0], entry[1], entry[2], entry[3]]);
        // The size in memory (bytes 8 to 11) can be garbage in lumps that are
        // not compressed, and the type (byte 12) does not always fit the lump.
        let size = i32::from_le_bytes([entry[4], entry[5], entry[6], entry[7]]);
        let compression = entry[13];
        match (u64::try_from(offset), u64::try_from(size)) {
            _ if compression != 0 => {
                listing.leave_out(name, &format!("unsupported compression {compression}"));
            }
            (_, Ok(0)) => listing.add(name, 0, 0, None),
            (Ok(offset), Ok(size)) => listing.add(name, offset, size, None),
            _ => listing.leave_out(name, "negative offset or size"),
        }
    }
    Ok(FlatArchive::new(
        data,
        prefix,
        ContainerFormat::Wad2,
        "WAD2",
        listing,
    ))
}

#[cfg(test)]
mod tests {
    use super::super::flat::{files, listed};
    use super::*;
    use crate::compat::Vec;

    fn wad(magic: &[u8; 4], lumps: &[(&[u8], &[u8])]) -> Vec<u8> {
        let mut data = magic.to_vec();
        let end: usize = lumps.iter().map(|(_, lump)| lump.len()).sum();
        data.extend((lumps.len() as u32).to_le_bytes());
        data.extend((HEADER_SIZE as u32 + end as u32).to_le_bytes());
        let mut directory = Vec::new();
        for (name, lump) in lumps {
            directory.extend((data.len() as u32).to_le_bytes());
            directory.extend((lump.len() as u32).to_le_bytes());
            directory.extend((lump.len() as u32).to_le_bytes());
            directory.extend([0x44, 0, 0xFF, 0xFF]);
            let mut field = [0; 16];
            field[..name.len()].copy_from_slice(name);
            directory.extend(field);
            data.extend(*lump);
        }
        data.extend(directory);
        data
    }

    fn patched(mut data: Vec<u8>, at: usize, bytes: &[u8]) -> Vec<u8> {
        data[at..at + bytes.len()].copy_from_slice(bytes);
        data
    }

    fn read(data: &[u8]) -> (Vec<(String, Vec<u8>)>, Option<String>) {
        listed(&open(data, "a.wad".into(), 1).unwrap())
    }

    // Two lumps of 4 and 2 bytes, so the directory is at 18.
    fn two(magic: &[u8; 4]) -> Vec<u8> {
        wad(
            magic,
            &[
                (b"PALETTE\0\x90\x90U", b"abcd"),
                (b"*sixteen letters", b"ef"),
            ],
        )
    }

    #[test]
    fn both_versions_are_read() {
        for magic in [WAD2_MAGIC, WAD3_MAGIC] {
            let data = two(magic);
            assert!(is_wad2_file(&data));
            let expected = files(&[("PALETTE", b"abcd"), ("*sixteen letters", b"ef")]);
            assert_eq!(read(&data), (expected.clone(), None));
            // Neither the size in memory nor what follows the directory counts.
            let mut data = patched(data, 18 + 8, &4_544_969_u32.to_le_bytes());
            data.extend(b"trailing");
            assert_eq!(read(&data), (expected, None));
        }
    }

    #[test]
    fn empty_lumps_and_files_are_accepted() {
        assert_eq!(read(b"WAD2\0\0\0\0\x0c\0\0\0"), (Vec::new(), None));
        assert_eq!(read(b"WAD3\0\0\0\0\0\0\0\0"), (Vec::new(), None));
        let data = wad(WAD2_MAGIC, &[(b"marker", b""), (b"x", b"1")]);
        let data = patched(data, 13, &u32::MAX.to_le_bytes());
        assert_eq!(read(&data), (files(&[("marker", b""), ("x", b"1")]), None));
    }

    #[test]
    fn compressed_lumps_are_left_out() {
        let (seen, skipped) = read(&patched(two(WAD2_MAGIC), 18 + 13, &[1]));
        assert_eq!(seen, files(&[("*sixteen letters", b"ef")]));
        assert_eq!(
            skipped.unwrap(),
            "WAD2: 'PALETTE': unsupported compression 1"
        );
    }

    #[test]
    fn a_bad_entry_does_not_hide_the_others() {
        for (at, value, problem) in [
            (18, -1, "negative"),
            (18 + 4, -1, "negative"),
            (18 + 4, i32::MAX, "truncated"),
            (18, 80, "truncated"),
            (18, i32::MAX, "truncated"),
        ] {
            let (seen, skipped) = read(&patched(two(WAD3_MAGIC), at, &value.to_le_bytes()));
            assert_eq!(seen, files(&[("*sixteen letters", b"ef")]));
            assert!(skipped.unwrap().contains(problem), "{at} {value}");
        }
    }

    #[test]
    fn a_lost_directory_is_an_error() {
        let data = two(WAD2_MAGIC);
        for len in HEADER_SIZE..data.len() {
            assert!(is_wad2_file(&data[..len]));
            let error = open(&data[..len], String::new(), 1).err().unwrap();
            assert!(format!("{error}").contains("past end of file"), "{len}");
        }
        assert!(!is_wad2_file(&data[..HEADER_SIZE - 1]));
        assert!(open(&data, String::new(), 0).is_err());
    }

    #[test]
    fn other_files_are_not_recognised() {
        for data in [
            &b"WAD2 is what the files of Quake start with"[..],
            b"IWAD\0\0\0\0\x0c\0\0\0",
            b"wad2\0\0\0\0\x0c\0\0\0",
            b"WAD4\0\0\0\0\x0c\0\0\0",
            b"WAD2\xff\xff\xff\xff\x0c\0\0\0",
            b"WAD2\x01\0\0\0\xff\xff\xff\xff",
            b"WAD2\x01\0\0\0\0\0\0\0aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        ] {
            assert!(!is_wad2_file(data), "{data:?}");
            assert!(open(data, String::new(), 1).is_err());
        }
    }
}
