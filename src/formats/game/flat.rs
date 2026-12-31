//! Shared by game archives that hold uncompressed members without folders.

use core::ops::Range;

use crate::compat::{String, ToString, Vec, format};
use crate::error::Result;
use crate::format::ContainerFormat;
use crate::sanitize_path_component;
use crate::{Container, ContainerInfo, Entry, Metadata, Timestamp};

// No real directory comes near this. ASCII text read as a count or an offset does.
pub(super) const MAX_DIRECTORY_END: u64 = i32::MAX as u64;

pub(super) fn le32(data: &[u8], at: usize) -> Option<u32> {
    let bytes = data.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes(bytes.try_into().ok()?))
}

// What follows the NUL is often garbage, so only the name itself counts.
pub(super) fn until_nul(field: &[u8]) -> &[u8] {
    field.split(|&byte| byte == 0).next().unwrap_or(field)
}

struct Member {
    name: String,
    data: Range<usize>,
    modified: Option<Timestamp>,
}

pub(super) struct Listing {
    archive_len: u64,
    members: Vec<Member>,
    records: usize,
    problems: usize,
    first_problem: Option<String>,
}

impl Listing {
    pub(super) const fn new(archive_len: usize) -> Self {
        Self {
            archive_len: archive_len as u64,
            members: Vec::new(),
            records: 0,
            problems: 0,
            first_problem: None,
        }
    }

    // The next record. A member that is not there in full is left out.
    pub(super) fn add(&mut self, name: &[u8], offset: u64, size: u64, modified: Option<Timestamp>) {
        // An empty member has no position. Some records point past the end.
        let offset = if size == 0 { 0 } else { offset };
        let end = offset.saturating_add(size);
        if end > self.archive_len {
            let present = self.archive_len.saturating_sub(offset);
            self.leave_out(
                name,
                &format!("truncated, {present} of {size} bytes present"),
            );
            return;
        }
        let name = self.next_name(name);
        self.members.push(Member {
            name,
            data: offset as usize..end as usize,
            modified,
        });
    }

    pub(super) fn leave_out(&mut self, name: &[u8], reason: &str) {
        let name = self.next_name(name);
        self.note(|| format!("'{name}': {reason}"));
    }

    pub(super) fn note(&mut self, problem: impl FnOnce() -> String) {
        self.problems += 1;
        self.first_problem.get_or_insert_with(problem);
    }

    fn next_name(&mut self, raw: &[u8]) -> String {
        self.records += 1;
        if raw.is_empty() {
            return format!("unnamed-{:05}", self.records);
        }
        let name = match core::str::from_utf8(raw) {
            Ok(name) => name.to_string(),
            // No encoding is defined.
            Err(_) => raw.iter().map(|&byte| char::from(byte)).collect(),
        };
        sanitize_path_component(&name)
    }

    fn message(&self, format: &str) -> Option<String> {
        let first = self.first_problem.as_ref()?;
        Some(match self.problems - 1 {
            0 => format!("{format}: {first}"),
            more => format!("{format}: {first} (and {more} more problems)"),
        })
    }
}

pub struct FlatArchive<D> {
    data: D,
    prefix: String,
    format: ContainerFormat,
    members: Vec<Member>,
    index: crate::formats::PathIndex,
    skipped: Option<String>,
}

impl<D: AsRef<[u8]>> FlatArchive<D> {
    // `listing` was made from `data`.
    pub(super) fn new(
        data: D,
        prefix: String,
        format: ContainerFormat,
        label: &str,
        listing: Listing,
    ) -> Self {
        let skipped = listing.message(label);
        let members = listing.members;
        let index = crate::formats::PathIndex::new(members.iter().map(|m| m.name.as_str()));
        Self {
            data,
            prefix,
            format,
            members,
            index,
            skipped,
        }
    }

    fn content(&self, member: &Member) -> &[u8] {
        self.data
            .as_ref()
            .get(member.data.clone())
            .unwrap_or_default()
    }
}

impl<D: AsRef<[u8]> + Send + Sync> Container for FlatArchive<D> {
    fn prefix(&self) -> &str {
        &self.prefix
    }

    fn visit(&self, visitor: &mut dyn FnMut(&Entry<'_>) -> Result<bool>) -> Result<()> {
        for member in &self.members {
            let path = format!("{}/{}", self.prefix, member.name);
            let metadata = Metadata::new().with_modified(member.modified);
            let mut entry = Entry::new(&path, &self.prefix, self.content(member));
            if !metadata.is_empty() {
                entry = entry.with_metadata(&metadata);
            }
            if !visitor(&entry)? {
                break;
            }
        }
        Ok(())
    }

    fn skipped_entries(&self) -> Option<String> {
        self.skipped.clone()
    }

    fn info(&self) -> ContainerInfo {
        ContainerInfo {
            path: self.prefix.clone(),
            format: self.format,
            entry_count: Some(self.members.len()),
        }
    }

    fn get_file(&self, path: &str) -> Option<&[u8]> {
        let index = self.index.find(path)?;
        Some(self.content(&self.members[index]))
    }

    #[cfg(any(feature = "macintosh", feature = "dos"))]
    fn sibling_key(&self, path: &str) -> String {
        self.index.key(path)
    }
}

// What a visit yields, and the report of what was left out.
#[cfg(test)]
pub(super) fn listed<D: AsRef<[u8]> + Send + Sync>(
    archive: &FlatArchive<D>,
) -> (Vec<(String, Vec<u8>)>, Option<String>) {
    let mut seen = Vec::new();
    archive
        .visit(&mut |entry| {
            seen.push((entry.relative_path().to_string(), entry.data.to_vec()));
            Ok(true)
        })
        .unwrap();
    assert_eq!(archive.info().entry_count, Some(seen.len()));
    (seen, archive.skipped_entries())
}

// The contents that `listed` should give.
#[cfg(test)]
pub(super) fn files(list: &[(&str, &[u8])]) -> Vec<(String, Vec<u8>)> {
    list.iter()
        .map(|(name, data)| (name.to_string(), data.to_vec()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn archive(names: &[&[u8]]) -> FlatArchive<Vec<u8>> {
        let mut listing = Listing::new(names.len());
        for (at, name) in names.iter().enumerate() {
            listing.add(name, at as u64, 1, None);
        }
        let data = (0..names.len() as u8).collect();
        FlatArchive::new(data, "a".into(), ContainerFormat::Unknown, "TEST", listing)
    }

    #[test]
    fn a_name_is_one_component() {
        let archive = archive(&[
            b"a/b\\c:d",
            b"..",
            b"",
            b"*x\x01",
            b"\xE9",
            b"\xE8",
            b"........",
        ]);
        let (seen, skipped) = listed(&archive);
        let names: Vec<_> = seen.iter().map(|(name, _)| name.as_str()).collect();
        let expected = [
            "a_b_c_d",
            "__",
            "unnamed-00003",
            "*x_",
            "é",
            "è",
            "........",
        ];
        assert_eq!(names, expected);
        assert_eq!(skipped, None);
        for (at, name) in names.iter().enumerate() {
            assert_eq!(archive.get_file(name), Some(&[at as u8][..]));
        }
    }

    #[test]
    fn members_with_one_name_are_all_listed() {
        let archive = archive(&[b"X", b"x", b"X"]);
        assert_eq!(
            listed(&archive).0,
            files(&[("X", &[0]), ("x", &[1]), ("X", &[2])])
        );
        assert_eq!(archive.get_file("x"), Some(&[1][..]));
        assert_eq!(archive.get_file("X"), Some(&[2][..]));
        assert_eq!(archive.get_file("y"), None);
    }

    #[test]
    fn ranges_beyond_the_archive_are_reported() {
        let mut listing = Listing::new(4);
        listing.add(b"whole", 0, 4, None);
        listing.add(b"empty", u64::MAX, 0, None);
        listing.add(b"cut", 2, 3, None);
        listing.add(b"gone", 5, 1, None);
        listing.add(b"huge", u64::MAX, u64::MAX, None);
        let archive = FlatArchive::new([7; 4], "a".into(), ContainerFormat::Unknown, "T", listing);
        let (seen, skipped) = listed(&archive);
        assert_eq!(seen, files(&[("whole", &[7; 4]), ("empty", &[])]));
        assert_eq!(
            skipped.unwrap(),
            "T: 'cut': truncated, 2 of 3 bytes present (and 2 more problems)"
        );
    }
}
