use super::flat::{FlatArchive, Listing, MAX_DIRECTORY_END, le32, until_nul};
use crate::compat::{String, format};
use crate::error::{Error, Result};
use crate::format::ContainerFormat;

const GRP_MAGIC: &[u8; 12] = b"KenSilverman";

const HEADER_SIZE: usize = 16;
const DIR_ENTRY_SIZE: usize = 16;
const NAME_SIZE: usize = 12;

fn directory_end(data: &[u8]) -> Option<usize> {
    if !data.starts_with(GRP_MAGIC) {
        return None;
    }
    let count = le32(data, GRP_MAGIC.len())?;
    let end = HEADER_SIZE as u64 + u64::from(count) * DIR_ENTRY_SIZE as u64;
    (end <= MAX_DIRECTORY_END).then_some(end as usize)
}

// Also accepts a file that ends within its directory, which `open` reports.
#[must_use]
pub fn is_grp_file(data: &[u8]) -> bool {
    directory_end(data).is_some()
}

pub fn open<D: AsRef<[u8]>>(data: D, prefix: String, depth: u32) -> Result<FlatArchive<D>> {
    if depth == 0 {
        return Err(Error::MaxDepthExceeded);
    }
    let bytes = data.as_ref();
    let end = directory_end(bytes).ok_or_else(|| Error::invalid_format("Not a Build GRP file"))?;
    let directory = bytes.get(HEADER_SIZE..end).ok_or_else(|| {
        Error::invalid_format(format!(
            "GRP directory extends past end of file (dir_end={end}, file_size={})",
            bytes.len()
        ))
    })?;

    let mut listing = Listing::new(bytes.len());
    let mut offset = end as u64;
    for entry in directory.chunks_exact(DIR_ENTRY_SIZE) {
        let (name, size) = entry.split_at(NAME_SIZE);
        let size = u64::from(le32(size, 0).unwrap_or_default());
        listing.add(until_nul(name), offset, size, None);
        offset += size;
    }
    // Data after the last member is left over from an earlier, longer version.
    Ok(FlatArchive::new(
        data,
        prefix,
        ContainerFormat::Grp,
        "GRP",
        listing,
    ))
}

#[cfg(test)]
mod tests {
    use super::super::flat::{files, listed};
    use super::*;
    use crate::compat::Vec;

    fn grp(members: &[(&[u8], &[u8])]) -> Vec<u8> {
        let mut data = GRP_MAGIC.to_vec();
        data.extend((members.len() as u32).to_le_bytes());
        for (name, member) in members {
            let mut field = [0; NAME_SIZE];
            field[..name.len()].copy_from_slice(name);
            data.extend(field);
            data.extend((member.len() as u32).to_le_bytes());
        }
        for (_, member) in members {
            data.extend(*member);
        }
        data
    }

    fn read(data: &[u8]) -> (Vec<(String, Vec<u8>)>, Option<String>) {
        listed(&open(data, "a.grp".into(), 1).unwrap())
    }

    #[test]
    fn members_follow_each_other() {
        let mut data = grp(&[
            (b"CINEOV2.ANM", b""),
            (b"TILES014.ART", b"tiles"),
            (b"DEFS.CON\0ART", b"defs"),
            (b"", b"?"),
            (b"TILES014.ART", b"more"),
            (b"LAST", b""),
        ]);
        let expected = files(&[
            ("CINEOV2.ANM", b""),
            ("TILES014.ART", b"tiles"),
            ("DEFS.CON", b"defs"),
            ("unnamed-00004", b"?"),
            ("TILES014.ART", b"more"),
            ("LAST", b""),
        ]);
        assert!(is_grp_file(&data));
        assert_eq!(read(&data), (expected.clone(), None));
        data.extend(b"trailing");
        assert_eq!(read(&data), (expected, None));
        assert_eq!(read(&grp(&[])), (Vec::new(), None));
    }

    #[test]
    fn a_truncated_file_yields_its_whole_members() {
        let members: [(&[u8], &[u8]); 4] = [
            (b"A", b"aaaa"),
            (b"B", b"bbb"),
            (b"EMPTY", b""),
            (b"C", b"c"),
        ];
        let data = grp(&members);
        let directory = 16 + 4 * 16;
        for len in 0..data.len() {
            let data = &data[..len];
            assert_eq!(is_grp_file(data), len >= HEADER_SIZE, "{len}");
            if len < directory {
                assert!(open(data, String::new(), 1).is_err(), "{len}");
                continue;
            }
            let (seen, skipped) = read(data);
            let mut expected = files(&[("EMPTY", b"")]);
            if len >= directory + 7 {
                expected.insert(0, ("B".into(), b"bbb".to_vec()));
            }
            if len >= directory + 4 {
                expected.insert(0, ("A".into(), b"aaaa".to_vec()));
            }
            assert_eq!(seen, expected, "{len}");
            assert!(skipped.unwrap().contains("truncated"), "{len}");
        }
        assert!(open(&data, String::new(), 0).is_err());
    }

    #[test]
    fn huge_sizes_do_not_wrap() {
        let mut data = grp(&[(b"A", b""), (b"B", b""), (b"C", b"")]);
        for entry in 0..3 {
            data[16 + entry * 16 + 12..][..4].fill(0xFF);
        }
        let (seen, skipped) = read(&data);
        assert!(seen.is_empty());
        assert!(skipped.unwrap().ends_with("(and 2 more problems)"));
    }

    #[test]
    fn other_files_are_not_recognised() {
        for data in [
            &b"KenSilverman wrote the Build engine."[..],
            b"KenSilverman\xff\xff\xff\xff",
            b"kensilverman\0\0\0\0",
            b"KenSilverman",
        ] {
            assert!(!is_grp_file(data), "{data:?}");
            assert!(open(data, String::new(), 1).is_err());
        }
    }
}
