use super::flat::{FlatArchive, Listing, MAX_DIRECTORY_END, le32, until_nul};
use crate::Timestamp;
use crate::compat::{String, format};
use crate::error::{Error, Result};
use crate::format::ContainerFormat;

// Descent 1 and 2: records of a name, a size and the data.
const DHF_MAGIC: &[u8; 3] = b"DHF";
const DHF_NAME_SIZE: usize = 13;
const DHF_RECORD_SIZE: usize = DHF_NAME_SIZE + 4;

// Descent 3: a directory, then the data in the same order.
const HOG2_MAGIC: &[u8; 4] = b"HOG2";
const HOG2_HEADER_SIZE: usize = 68;
const HOG2_ENTRY_SIZE: usize = 48;
const HOG2_NAME_SIZE: usize = 36;

#[must_use]
pub fn is_hog_file(data: &[u8]) -> bool {
    is_dhf(data) || Hog2Header::parse(data).is_some()
}

pub fn open<D: AsRef<[u8]>>(data: D, prefix: String, depth: u32) -> Result<FlatArchive<D>> {
    if depth == 0 {
        return Err(Error::MaxDepthExceeded);
    }
    let bytes = data.as_ref();
    let listing = if let Some(header) = Hog2Header::parse(bytes) {
        list_hog2(bytes, &header)?
    } else if is_dhf(bytes) {
        list_dhf(bytes)
    } else {
        return Err(Error::invalid_format("Not a Descent HOG file"));
    };
    Ok(FlatArchive::new(
        data,
        prefix,
        ContainerFormat::Hog,
        "HOG",
        listing,
    ))
}

// The NUL-terminated name in a field, if it has one without control characters.
fn terminated_name(field: &[u8]) -> Option<&[u8]> {
    let name = until_nul(field);
    let valid = !name.is_empty()
        && name.len() < field.len()
        && !name.iter().any(|byte| byte.is_ascii_control());
    valid.then_some(name)
}

struct DhfRecord<'a> {
    name: &'a [u8],
    size: u32,
}

impl<'a> DhfRecord<'a> {
    fn parse(data: &'a [u8], at: usize) -> Option<Self> {
        let record = data.get(at..at.checked_add(DHF_RECORD_SIZE)?)?;
        Some(Self {
            name: terminated_name(&record[..DHF_NAME_SIZE])?,
            size: le32(record, DHF_NAME_SIZE)?,
        })
    }

    fn is_dos_name(&self) -> bool {
        self.name
            .iter()
            .all(|byte| byte.is_ascii_graphic() && !b"/\\:*?\"<>|".contains(byte))
    }

    fn is_8_3(&self) -> bool {
        let mut parts = self.name.split(|&byte| byte == b'.');
        let (stem, extension) = (parts.next(), parts.next());
        stem.is_some_and(|stem| (1..=8).contains(&stem.len()))
            && extension.is_some_and(|extension| (1..=3).contains(&extension.len()))
            && parts.next().is_none()
    }
}

// Three letters are no signature, so the first records have to make sense.
fn is_dhf(data: &[u8]) -> bool {
    if !data.starts_with(DHF_MAGIC) {
        return false;
    }
    let first = DHF_MAGIC.len();
    let Some(record) = DhfRecord::parse(data, first).filter(DhfRecord::is_dos_name) else {
        return false;
    };
    let body = data.len() - first - DHF_RECORD_SIZE;
    match (body as u64).checked_sub(u64::from(record.size)) {
        Some(0) => true,
        Some(rest) if rest >= DHF_RECORD_SIZE as u64 => {
            DhfRecord::parse(data, data.len() - rest as usize)
                .is_some_and(|next| next.is_dos_name())
        }
        Some(_) => record.is_8_3(),
        // Cut within its first member.
        None => record.is_8_3() && record.size <= i32::MAX as u32,
    }
}

fn list_dhf(data: &[u8]) -> Listing {
    let mut listing = Listing::new(data.len());
    let mut at = DHF_MAGIC.len();
    while at < data.len() {
        let Some(record) = DhfRecord::parse(data, at) else {
            listing.note(|| {
                format!(
                    "the {} bytes from offset {at} on are not a member",
                    data.len() - at
                )
            });
            break;
        };
        let start = at + DHF_RECORD_SIZE;
        listing.add(record.name, start as u64, u64::from(record.size), None);
        let next = start as u64 + u64::from(record.size);
        if next > data.len() as u64 {
            break;
        }
        at = next as usize;
    }
    listing
}

struct Hog2Header {
    directory_end: usize,
    data: u32,
}

impl Hog2Header {
    // Also accepts a file that ends within its directory.
    fn parse(data: &[u8]) -> Option<Self> {
        if !data.starts_with(HOG2_MAGIC) {
            return None;
        }
        let count = le32(data, 4)?;
        let start = le32(data, 8)?;
        let end = HOG2_HEADER_SIZE as u64 + u64::from(count) * HOG2_ENTRY_SIZE as u64;
        if end > MAX_DIRECTORY_END || u64::from(start) < end {
            return None;
        }
        if count > 0 {
            if let Some(field) = data.get(HOG2_HEADER_SIZE..HOG2_HEADER_SIZE + HOG2_NAME_SIZE) {
                terminated_name(field)?;
            }
        }
        Some(Self {
            directory_end: end as usize,
            data: start,
        })
    }
}

fn list_hog2(data: &[u8], header: &Hog2Header) -> Result<Listing> {
    let end = header.directory_end;
    let directory = data.get(HOG2_HEADER_SIZE..end).ok_or_else(|| {
        Error::invalid_format(format!(
            "HOG directory extends past end of file (dir_end={end}, file_size={})",
            data.len()
        ))
    })?;
    let mut listing = Listing::new(data.len());
    let mut offset = u64::from(header.data);
    for entry in directory.chunks_exact(HOG2_ENTRY_SIZE) {
        let (name, fields) = entry.split_at(HOG2_NAME_SIZE);
        let field = |at| le32(fields, at).unwrap_or_default();
        let size = u64::from(field(4));
        let modified = match field(8) {
            0 => None,
            seconds => Some(Timestamp::utc(i64::from(seconds))),
        };
        listing.add(until_nul(name), offset, size, modified);
        offset += size;
    }
    if let Some(rest @ 1..) = (data.len() as u64).checked_sub(offset) {
        listing.note(|| format!("the {rest} bytes from offset {offset} on are not a member"));
    }
    Ok(listing)
}

#[cfg(test)]
mod tests {
    use super::super::flat::{files, listed};
    use super::*;
    use crate::Container;
    use crate::compat::Vec;

    fn dhf(members: &[(&[u8], &[u8])]) -> Vec<u8> {
        let mut data = DHF_MAGIC.to_vec();
        for (name, member) in members {
            let mut field = [0; DHF_NAME_SIZE];
            field[..name.len()].copy_from_slice(name);
            data.extend(field);
            data.extend((member.len() as u32).to_le_bytes());
            data.extend(*member);
        }
        data
    }

    fn hog2(members: &[(&[u8], &[u8], u32)]) -> Vec<u8> {
        let mut data = HOG2_MAGIC.to_vec();
        data.extend((members.len() as u32).to_le_bytes());
        data.extend((68 + 48 * members.len() as u32).to_le_bytes());
        data.resize(HOG2_HEADER_SIZE, 0xFF);
        for (name, member, time) in members {
            let mut field = [0xCD; HOG2_NAME_SIZE];
            field[..name.len()].copy_from_slice(name);
            field[name.len()] = 0;
            data.extend(field);
            data.extend([0; 4]);
            data.extend((member.len() as u32).to_le_bytes());
            data.extend(time.to_le_bytes());
        }
        for (_, member, _) in members {
            data.extend(*member);
        }
        data
    }

    fn read(data: &[u8]) -> (Vec<(String, Vec<u8>)>, Option<String>) {
        listed(&open(data, "a.hog".into(), 1).unwrap())
    }

    #[test]
    fn dhf_members_are_listed() {
        let mut data = dhf(&[
            (b"ModerneSWHOG", b""),
            (b"level.rl2\0l2\x1d", b"level"),
            (b"level.rl2", b"level"),
            (b"END.TXT", b""),
        ]);
        let expected = files(&[
            ("ModerneSWHOG", b""),
            ("level.rl2", b"level"),
            ("level.rl2", b"level"),
            ("END.TXT", b""),
        ]);
        assert!(is_hog_file(&data));
        assert_eq!(read(&data), (expected.clone(), None));
        for junk in [&b"\x1a"[..], &[0; 17], &[b'x'; 40]] {
            data.truncate(3 + 4 * 17 + 10);
            data.extend(junk);
            let (seen, skipped) = read(&data);
            assert_eq!(seen, expected);
            assert!(skipped.unwrap().contains("from offset 81 on"));
        }
        assert!(is_hog_file(&dhf(&[(b"noext", b"data")])));
    }

    #[test]
    fn a_truncated_dhf_yields_its_whole_members() {
        let data = dhf(&[(b"a.txt", b"aaaa"), (b"b.txt", b"bbbb")]);
        for len in 0..data.len() {
            let data = &data[..len];
            assert_eq!(is_hog_file(data), len >= 20, "{len}");
            if len < 20 {
                continue;
            }
            let (seen, skipped) = read(data);
            let whole = files(&[("a.txt", b"aaaa")]);
            assert_eq!(seen, if len < 24 { Vec::new() } else { whole }, "{len}");
            // A cut between two members leaves no trace.
            assert_eq!(skipped.is_some(), len != 24, "{len}");
        }
        assert!(open(&data, String::new(), 0).is_err());
    }

    #[test]
    fn a_dhf_size_does_not_wrap() {
        let mut data = dhf(&[(b"a.txt", b"a"), (b"b.txt", b"b")]);
        let size = data.len() - 5;
        data[size..size + 4].fill(0xFF);
        let (seen, skipped) = read(&data);
        assert_eq!(seen, files(&[("a.txt", b"a")]));
        assert!(skipped.unwrap().contains("1 of 4294967295 bytes"));
    }

    #[test]
    fn other_files_are_not_dhf() {
        let changed = |members: &[(&[u8], &[u8])], size: u32| {
            let mut data = dhf(members);
            data[16..20].copy_from_slice(&size.to_le_bytes());
            data
        };
        for data in [
            b"DHF".to_vec(),
            b"DHF is short for Descent Hog File, some say.".to_vec(),
            dhf(&[(b"", b"data")]),
            dhf(&[(b"a b.txt", b"data")]),
            dhf(&[(b"a/b.txt", b"data")]),
            dhf(&[(b"a\x07.txt", b"data")]),
            dhf(&[(b"a\xE9.txt", b"data")]),
            // The second record is none.
            changed(&[(b"a.txt", &[1; 40])], 3),
            // Cut, or followed by junk, under a name that proves little.
            changed(&[(b"noext", b"data")], 400),
            changed(&[(b"noext", b"data")], 2),
            changed(&[(b"a.b.c", b"data")], 400),
            changed(&[(b"a.txt", b"data")], 1 << 31),
        ] {
            assert!(!is_hog_file(&data), "{data:?}");
            assert!(open(&data, String::new(), 1).is_err());
        }
    }

    #[test]
    fn hog2_members_are_listed() {
        let mut data = hog2(&[
            (b"D4 (a) & b.OGF", b"logo", 925_974_752),
            (b"d4 (a) & b.OGF", b"", 0),
            (b"z", b"zz", u32::MAX),
        ]);
        // What the unknown field and the filler hold does not matter.
        data[60..68].fill(0);
        data[68 + 36..68 + 40].fill(7);
        assert!(is_hog_file(&data));
        let archive = open(&data[..], "a.mn3".into(), 1).unwrap();
        let expected = files(&[
            ("D4 (a) & b.OGF", b"logo"),
            ("d4 (a) & b.OGF", b""),
            ("z", b"zz"),
        ]);
        assert_eq!(listed(&archive), (expected.clone(), None));
        let mut times = Vec::new();
        archive
            .visit(&mut |entry| {
                times.push(entry.metadata.map(|metadata| metadata.modified));
                Ok(true)
            })
            .unwrap();
        let utc = |seconds| Some(Some(Timestamp::utc(seconds)));
        assert_eq!(times, [utc(925_974_752), None, utc(4_294_967_295)]);

        let end = data.len();
        data.push(0);
        let (seen, skipped) = read(&data);
        assert_eq!(seen, expected);
        assert!(
            skipped
                .unwrap()
                .contains(&format!("1 bytes from offset {end}"))
        );
        assert_eq!(read(&hog2(&[])), (Vec::new(), None));
    }

    #[test]
    fn hog2_data_starts_where_the_header_says() {
        let mut data = hog2(&[(b"a", b"data", 0)]);
        data[8..12].copy_from_slice(&118_u32.to_le_bytes());
        data.splice(116..116, *b"??");
        assert_eq!(read(&data), (files(&[("a", b"data")]), None));
    }

    #[test]
    fn a_truncated_hog2_yields_its_whole_members() {
        let data = hog2(&[(b"a", b"aaa", 0), (b"b", b"bb", 0), (b"c.lst", b"", 0)]);
        let directory = 68 + 3 * 48;
        for len in 0..data.len() {
            let data = &data[..len];
            assert_eq!(is_hog_file(data), len >= 12, "{len}");
            if len < directory {
                assert!(open(data, String::new(), 1).is_err(), "{len}");
                continue;
            }
            let (seen, skipped) = read(data);
            let expected = [("a", &b"aaa"[..]), ("c.lst", b"")];
            let from = usize::from(len < directory + 3);
            assert_eq!(seen, files(&expected[from..]), "{len}");
            assert!(skipped.unwrap().contains("truncated"), "{len}");
        }
    }

    #[test]
    fn other_files_are_not_hog2() {
        let good = hog2(&[(b"a", b"data", 0)]);
        let changed = |at: usize, bytes: &[u8]| {
            let mut data = good.clone();
            data[at..at + bytes.len()].copy_from_slice(bytes);
            data
        };
        for data in [
            b"HOG2 is the archive format of Descent 3".to_vec(),
            changed(3, b"3"),
            changed(4, &[0xFF; 4]),
            changed(8, &[115, 0]),
            changed(68, &[0]),
            changed(68, &[b'a'; 36]),
            changed(68, b"\x07"),
        ] {
            assert!(!is_hog_file(&data), "{data:?}");
            assert!(open(&data, String::new(), 1).is_err());
        }
    }
}
