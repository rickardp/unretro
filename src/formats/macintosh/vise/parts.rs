// The files an installer is split into, and what they may be called.

use super::Reason;
use crate::compat::{Cow, String, Vec, format};
use crate::error::{Error, Result};

pub(super) type Sibling<'a> = &'a dyn Fn(&str) -> Option<Vec<u8>>;

// More parts than any set of disks has.
pub(super) const MAX_PARTS: u32 = 999;

// Later parts that are searched for in vain before the rest is given up: each
// one takes some thirty lookups, and the number of parts can be a lie.
const MAX_MISSES: u32 = 8;

// One file of the archive, and where its compressed data is.
pub(super) struct Part {
    pub data: Vec<u8>,
    pub start: usize,
    pub end: usize,
}

// Where a stream is, and its size when unpacked.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Block {
    // Index of the part it starts in.
    pub part: usize,
    // Compressed bytes of that part and the following ones in front of it.
    pub skip: usize,
    pub stored: usize,
    pub size: usize,
}

// The parts by number; `None` for one that was not found.
#[derive(Default)]
pub(super) struct Parts(pub Vec<Option<Part>>);

impl Parts {
    // Adds the parts from 2 to `count`, whose data starts at `start`. `accepts`
    // tells whether a file is the part of that number. Returns the names of
    // those found.
    pub(super) fn find_later(
        &mut self,
        count: u32,
        start: usize,
        (name, folder): (&str, &str),
        sibling: Sibling<'_>,
        accepts: &dyn Fn(&[u8], u32) -> bool,
    ) -> Vec<String> {
        let mut names = Vec::new();
        let mut misses = 0;
        for number in 2..=count {
            let mut found = None;
            if misses < MAX_MISSES {
                found = part_names(name, folder, number)
                    .into_iter()
                    .find_map(|name| {
                        let data = sibling(&name)?;
                        accepts(&data, number).then_some((name, data))
                    });
            }
            misses = if found.is_some() { 0 } else { misses + 1 };
            self.0.push(found.map(|(name, data)| {
                names.push(name);
                Part {
                    start,
                    end: data.len(),
                    data,
                }
            }));
        }
        names
    }

    pub(super) fn input_len(&self) -> usize {
        let parts = self.0.iter().flatten();
        parts.fold(0, |sum, part| sum.saturating_add(part.data.len()))
    }

    // The bytes of `block` as far as they are there, and why not all are.
    pub(super) fn gather(&self, block: &Block) -> (Cow<'_, [u8]>, Option<Reason>) {
        let mut found = Cow::Borrowed(&[][..]);
        let (mut skip, mut left) = (block.skip, block.stored);
        for part in self.0.iter().skip(block.part) {
            let Some(part) = part else {
                return (found, Some(Reason::MissingPart));
            };
            let area = part.data.get(part.start..part.end).unwrap_or_default();
            let Some(area) = area.get(skip..) else {
                skip -= area.len();
                continue;
            };
            skip = 0;
            let piece = &area[..area.len().min(left)];
            if found.is_empty() {
                found = Cow::Borrowed(piece);
            } else {
                let joined = found.to_mut();
                if joined.try_reserve(piece.len()).is_err() {
                    return (found, Some(Reason::TooLarge));
                }
                joined.extend_from_slice(piece);
            }
            left -= piece.len();
            if left == 0 {
                return (found, None);
            }
        }
        (found, Some(Reason::Truncated))
    }

    // "2, 5 to 7", or nothing if all are there.
    pub(super) fn missing(&self) -> Option<String> {
        let mut text = String::new();
        let mut parts = (1..).zip(&self.0).peekable();
        while let Some((first, part)) = parts.next() {
            if part.is_some() {
                continue;
            }
            let mut last = first;
            while let Some((number, _)) = parts.next_if(|(_, part)| part.is_none()) {
                last = number;
            }
            if !text.is_empty() {
                text.push_str(", ");
            }
            text.push_str(&match last - first {
                0 => format!("{first}"),
                _ => format!("{first} to {last}"),
            });
        }
        (!text.is_empty()).then_some(text)
    }
}

pub(super) fn copy_of(data: &[u8]) -> Result<Vec<u8>> {
    let mut copy = Vec::new();
    copy.try_reserve_exact(data.len())
        .map_err(|_| Error::decompression("Installer VISE: cannot allocate a copy"))?;
    copy.extend_from_slice(data);
    Ok(copy)
}

// `text` with its last number that equals 1 replaced by `number`.
fn renumbered(text: &str, number: u32) -> Option<String> {
    let bytes = text.as_bytes();
    let mut end = bytes.len();
    while let Some(last) = bytes[..end].iter().rposition(u8::is_ascii_digit) {
        let start = bytes[..last]
            .iter()
            .rposition(|byte| !byte.is_ascii_digit())
            .map_or(0, |at| at + 1);
        if text[start..=last].parse() == Ok(1u32) {
            let width = last + 1 - start;
            let (before, after) = (&text[..start], &text[last + 1..]);
            return Some(format!("{before}{number:0width$}{after}"));
        }
        end = start;
    }
    None
}

// Names that part `number` may have, for a first part `name` in a folder
// called `folder`. Archives do not record them.
fn part_names(name: &str, folder: &str, number: u32) -> Vec<String> {
    let mut names: Vec<String> = renumbered(name, number).into_iter().collect();
    names.extend([
        format!("Segment.{number}"),
        format!("Segment{number}"),
        format!("Segment {number}"),
        format!("Disk{number}.dat"),
        format!("{name} Part {number}"),
        format!("{name}.{number}"),
        format!("{name} {number}"),
        format!("Part {number}"),
        format!("Disk {number}"),
    ]);
    let mut folders: Vec<String> = renumbered(folder, number).into_iter().collect();
    folders.push(format!("Disk {number}"));
    let beside = names.len();
    names.push(name.into());
    for folder in folders {
        for at in 0..=beside {
            names.push(format!("../{folder}/{}", names[at]));
        }
    }
    names.remove(beside);
    names
}

// The path of `name`, which can lead out of the folder of the file `path`.
// Files in a directory on Windows have paths with `\\`.
pub(crate) fn beside(path: &str, name: &str) -> Option<String> {
    let separators: &[char] = if cfg!(windows) { &['/', '\\'] } else { &['/'] };
    beside_with(path, name, separators)
}

fn beside_with(path: &str, name: &str, separators: &[char]) -> Option<String> {
    let above = |path: &str| path.rfind(separators);
    let mut folder = above(path).map_or("", |at| &path[..at]);
    let mut name = name;
    while let Some(rest) = name.strip_prefix("../") {
        name = rest;
        folder = match above(folder) {
            Some(at) => &folder[..at],
            None if folder.is_empty() => return None,
            None => "",
        };
    }
    Some(if folder.is_empty() && !path.starts_with(separators) {
        name.into()
    } else {
        format!("{folder}/{name}")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::vec;

    #[test]
    fn names_of_later_parts() {
        let names = part_names("Setup.1", "Tool Disk 1", 3);
        for name in [
            "Setup.3",
            "Segment.3",
            "../Tool Disk 3/Segment.3",
            "../Tool Disk 3/Setup.1",
            "../Disk 3/Setup.3",
        ] {
            assert!(names.iter().any(|n| n == name), "{name}: {names:?}");
        }
        assert!(!names.iter().any(|n| n == "Setup.1"));
        assert_eq!(
            renumbered("v10 disk 01 of 2", 2).unwrap(),
            "v10 disk 02 of 2"
        );
        assert_eq!(renumbered("Größe 99999999999999", 2), None);
        assert_eq!(renumbered("1", 12).unwrap(), "12");
    }

    #[test]
    fn paths_of_siblings() {
        let windows = |path, name| beside_with(path, name, &['/', '\\']);
        for (path, name, expected) in [
            (r"C:\a/b\Install", "Segment.2", r"C:\a/b/Segment.2"),
            (r"C:\a/b\Install", "../c/Segment.2", r"C:\a/c/Segment.2"),
            (r"b\Install", "../Segment.2", "Segment.2"),
        ] {
            assert_eq!(windows(path, name).as_deref(), Some(expected));
        }
        let path = |path, name| beside(path, name);
        assert_eq!(path("/a/b/c", "d").unwrap(), "/a/b/d");
        assert_eq!(path("/a/b/c", "../x/d").unwrap(), "/a/x/d");
        assert_eq!(path("a/b/c", "../../d").unwrap(), "d");
        assert_eq!(path("a/b/c", "../../../d"), None);
        assert_eq!(path("/a", "d").unwrap(), "/d");
        assert_eq!(path("a", "d").unwrap(), "d");
    }

    #[test]
    fn streams_cross_parts() {
        let part = |data: &[u8]| {
            Some(Part {
                data: data.to_vec(),
                start: 1,
                end: data.len(),
            })
        };
        let block = |part, skip, stored| Block {
            part,
            skip,
            stored,
            size: 0,
        };
        let parts = Parts(vec![part(b"-abc"), part(b"-de"), None, part(b"-f")]);
        let get = |block| {
            let (data, why) = parts.gather(&block);
            (data.into_owned(), why)
        };
        assert_eq!(get(block(0, 1, 2)), (b"bc".to_vec(), None));
        assert_eq!(get(block(0, 1, 4)), (b"bcde".to_vec(), None));
        assert_eq!(get(block(0, 4, 1)), (b"e".to_vec(), None));
        assert_eq!(
            get(block(1, 0, 3)),
            (b"de".to_vec(), Some(Reason::MissingPart))
        );
        assert_eq!(
            get(block(3, 0, 2)),
            (b"f".to_vec(), Some(Reason::Truncated))
        );
        assert_eq!(get(block(9, 0, 2)), (vec![], Some(Reason::Truncated)));
        assert_eq!(get(block(1, 9, 2)), (vec![], Some(Reason::MissingPart)));
        assert_eq!(parts.missing().unwrap(), "3");
        let parts = Parts(vec![None, part(b"-"), None, None]);
        assert_eq!(parts.missing().unwrap(), "1, 3 to 4");
    }
}
