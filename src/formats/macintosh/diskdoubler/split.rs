// Files that DiskDoubler has split (section 6). Any part opens the set, whose
// single member is the joined file. The parts may each be in BinHex, MacBinary
// or AppleSingle.

use crate::compat::{Box, Cow, String, Vec, format};
use crate::error::{Error, Result};
use crate::format::ContainerFormat;
use crate::formats::common::crc16;
use crate::formats::macintosh::binhex::{self, BinHexContainer};
use crate::formats::macintosh::macbinary::{
    AppleSingleContainer, MacBinaryContainer, apple_single_data_fork, is_apple_single_file,
    is_macbinary_file,
};
use crate::formats::members::{Member, MemberList, Members};
use crate::{Container, ContainerInfo, Entry, Metadata, sanitize_path_component};

use super::{be16, be32, file_time};

pub(crate) const MAGIC: &[u8] = b"SPLT";
pub(crate) const HEADER_LEN: usize = 94;
pub(crate) const LABEL: &str = "DiskDoubler split file";

pub(super) fn is_part_header(data: &[u8]) -> bool {
    data.len() >= HEADER_LEN && data.starts_with(MAGIC) && data[90..94] == *MAGIC
}

pub(crate) type Header = [u8; HEADER_LEN];

fn header(data: &[u8]) -> Option<&Header> {
    data.first_chunk().filter(|head| is_part_header(&head[..]))
}

fn index(header: &Header) -> u16 {
    u16::from_be_bytes([header[42], header[43]])
}

/// The header of a part, which may be wrapped, without unpacking all of it.
pub(crate) fn head(data: &[u8]) -> Option<Header> {
    if data.starts_with(MAGIC) {
        return header(data).copied();
    }
    if is_macbinary_file(data) {
        return header(data.get(128..)?).copied();
    }
    if is_apple_single_file(data) {
        return header(apple_single_data_fork(data)?).copied();
    }
    let head = binhex::data_fork_head::<HEADER_LEN>(data)?;
    is_part_header(&head).then_some(head)
}

/// Whether `data` is a part of a split file, bare or wrapped.
pub(crate) fn is_part(data: &[u8]) -> bool {
    head(data).is_some()
}

fn open_wrapper(data: &[u8], prefix: String) -> Result<Box<dyn Container>> {
    Ok(if is_macbinary_file(data) {
        Box::new(MacBinaryContainer::from_bytes(data, prefix, 1)?)
    } else if is_apple_single_file(data) {
        Box::new(AppleSingleContainer::from_bytes(data, prefix, 1)?)
    } else {
        Box::new(BinHexContainer::from_bytes(data, prefix, 1)?)
    })
}

// The name and data fork in a wrapper.
fn unwrap(data: &[u8]) -> Option<(String, Vec<u8>)> {
    let mut found = None;
    let _ = open_wrapper(data, String::new()).ok()?.visit(&mut |entry| {
        if found.is_none() {
            let name = entry.path.rsplit('/').next().unwrap_or_default();
            found = Some((name.into(), entry.data.to_vec()));
        }
        Ok(true)
    });
    found
}

// The part itself, and its name if the wrapper has one.
fn body(data: &[u8]) -> Option<(Option<String>, Cow<'_, [u8]>)> {
    if data.starts_with(MAGIC) {
        return Some((None, Cow::Borrowed(data)));
    }
    let (name, data) = unwrap(data)?;
    Some((Some(name), Cow::Owned(data)))
}

// Where the last number in the file name of `path` that is `number` stands.
fn number_in(path: &str, number: u32) -> Option<core::ops::Range<usize>> {
    let bytes = path.as_bytes();
    // Paths of files on Windows have backslashes.
    let first = path.rfind(['/', '\\']).map_or(0, |at| at + 1);
    let mut end = bytes.len();
    while end > first {
        let mut start = end;
        while start > first && bytes[start - 1].is_ascii_digit() {
            start -= 1;
        }
        if start < end && path[start..end].parse() == Ok(number) {
            return Some(start..end);
        }
        end = start.min(end - 1);
    }
    None
}

// The names that part `wanted` can have, given that of part `own`, both counted
// from 0. Whether a set pads its numbers with zeros only shows in the short ones.
fn part_names(path: &str, own: u16, wanted: u16) -> impl Iterator<Item = String> + '_ {
    let found = number_in(path, u32::from(own) + 1);
    found.into_iter().flat_map(move |found| {
        let digits = &path[found.clone()];
        let number = format!("{}", u32::from(wanted) + 1);
        let shortest = if digits.starts_with('0') {
            digits.len()
        } else {
            number.len()
        };
        let longest = digits.len().max(shortest);
        (shortest..=longest).map(move |width| {
            format!(
                "{}{number:0>width$}{}",
                &path[..found.start],
                &path[found.end..]
            )
        })
    })
}

// The name of the whole file: without the number and one separator.
fn joined_name(name: &str, own: u16) -> &str {
    let name = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let whole = number_in(name, u32::from(own) + 1).map_or(name, |found| &name[..found.start]);
    let whole = whole
        .strip_suffix(['.', ' ', '-', '_', '#'])
        .unwrap_or(whole);
    if whole.is_empty() { name } else { whole }
}

/// Passes on the file with the given path; `false` if there is none.
pub(crate) type Siblings<'a> = dyn Fn(&str, &mut dyn FnMut(&[u8])) -> bool + 'a;

/// The set that a part belongs to: the path of the first part, and what the
/// headers of all parts have in common.
pub(crate) type SetKey = (String, [u8; 38]);

/// The set of `data`, found at `path`, if it is a part, bare or wrapped, and
/// whether it is a later part.
pub(crate) fn set_of(
    path: &str,
    data: &[u8],
    exists: &dyn Fn(&str) -> bool,
    head_of: &dyn Fn(&str) -> Option<Header>,
) -> Option<(SetKey, bool)> {
    let own = head(data)?;
    let own_index = index(&own);
    // A part beyond the last belongs to no set.
    let is_extra = own_index >= be16(&own, 40).unwrap_or(0);
    let first = if own_index == 0 || is_extra {
        path.into()
    } else {
        let mut names = part_names(path, own_index, 0).filter(|name| exists(name));
        let found = names.next().map(|first| match names.next() {
            None => first,
            // Only the contents tell which one it is.
            Some(second) => {
                let is_first =
                    |name: &String| head_of(name).is_some_and(|head| is_part_of(&head, &own, 0));
                let mut others = core::iter::once(second).chain(names);
                if is_first(&first) {
                    first
                } else {
                    others.find(is_first).unwrap_or(first)
                }
            }
        });
        found.unwrap_or_else(|| match number_in(path, u32::from(own_index) + 1) {
            // The same for all parts, however their numbers are padded.
            Some(found) => format!("{}{}", &path[..found.start], &path[found.end..]),
            None => path.into(),
        })
    };
    let mut common = [0; 38];
    common.copy_from_slice(&own[4..42]);
    Some(((first, common), own_index > 0 && !is_extra))
}

/// Why the set that `data`, found at `path`, belongs to cannot be joined.
pub(crate) fn problem(path: &str, data: &[u8], siblings: &Siblings<'_>) -> Option<String> {
    join(path, data, siblings, &mut |_| Ok(())).err()
}

// Hands out the contents of all parts in order. The return value is the
// header of `data`.
fn join(
    path: &str,
    data: &[u8],
    siblings: &Siblings<'_>,
    take: &mut dyn FnMut(&[u8]) -> core::result::Result<(), String>,
) -> core::result::Result<Header, String> {
    let own = head(data).ok_or("no part header")?;
    let own_index = index(&own);
    let field = |at| u64::from(be32(&own, at).unwrap_or(0));
    let total = field(8) + field(12);
    let count = be16(&own, 40).unwrap_or(0);
    if own_index >= count {
        return Err(format!("part {} of only {count}", u32::from(own_index) + 1));
    }
    let mut left = total;
    for wanted in 0..count {
        let number = u32::from(wanted) + 1;
        let mut result = None;
        let is_found = core::cell::Cell::new(false);
        let mut check = |part: &[u8]| {
            // The header first: what is not the part is not unpacked.
            let head = head(part);
            is_found.set(head.is_some_and(|head| is_part_of(&head, &own, wanted)));
            if !is_found.get() {
                result.get_or_insert_with(|| {
                    let why = match head {
                        Some(_) => "belongs to another set",
                        None => "has no part header",
                    };
                    Err(format!("part {number} of {count} {why}"))
                });
                return;
            }
            result = Some(
                body(part)
                    .ok_or_else(|| format!("part {number} of {count} is damaged"))
                    .and_then(|(_, part)| {
                        let payload = payload(&part, &own, wanted)
                            .map_err(|why| format!("part {number} of {count} {why}"))?;
                        left = left
                            .checked_sub(payload.len() as u64)
                            .ok_or("the parts are longer than the whole")?;
                        take(payload)
                    }),
            );
        };
        if wanted == own_index {
            check(data);
        } else {
            for name in part_names(path, own_index, wanted) {
                if siblings(&name, &mut check) && is_found.get() {
                    break;
                }
            }
        }
        result.unwrap_or_else(|| Err(format!("part {number} of {count} is missing")))?;
    }
    if left > 0 {
        return Err("the parts are shorter than the whole".into());
    }
    Ok(own)
}

/// Joins the set that `data`, found at `path`, belongs to.
pub(crate) fn open(
    data: &[u8],
    prefix: String,
    depth: u32,
    path: &str,
    siblings: &Siblings<'_>,
) -> Result<Members> {
    if depth == 0 {
        return Err(Error::MaxDepthExceeded);
    }
    let mut joined = Vec::new();
    let head = join(path, data, siblings, &mut |payload| {
        joined
            .try_reserve(payload.len())
            .map_err(|_| "too large for the memory")?;
        joined.extend_from_slice(payload);
        crate::limits::checked_output_size(joined.len() as u64, LABEL)
            .map(drop)
            .map_err(|_| "larger than the size limit".into())
    })
    .map_err(|why| Error::invalid_format(format!("{LABEL}: {why}")))?;
    let own_index = index(&head);
    let field = |at| be32(&head, at).unwrap_or(0);
    let total = joined.len();
    let resource_fork = joined.split_off(field(8) as usize);

    let code = |at: usize| [head[at], head[at + 1], head[at + 2], head[at + 3]];
    let time = |at| file_time(field(at));
    let metadata = Metadata::new()
        .with_type_creator(code(16), code(20))
        .with_finder_flags(be16(&head, 24).unwrap_or(0))
        .with_modified(time(32))
        .with_created(time(36));
    let inner_name = body(data).and_then(|(name, _)| name);
    let name = inner_name
        .as_deref()
        .filter(|name| number_in(name, u32::from(own_index) + 1).is_some())
        .unwrap_or(path);
    let mut list = MemberList::new(LABEL, total, 1);
    list.add(Member {
        path: sanitize_path_component(joined_name(name, own_index)),
        data: joined,
        resource_fork,
        metadata,
    });
    Ok(list.finish(prefix, ContainerFormat::DiskDoubler))
}

/// Opens the wrapper of a part whose set cannot be joined, so that the part is
/// listed as it is. `problem` is `None` if it has been reported already.
pub(crate) fn open_unjoined(
    data: &[u8],
    prefix: &str,
    depth: u32,
    problem: Option<String>,
) -> Result<Box<dyn Container>> {
    if depth == 0 {
        return Err(Error::MaxDepthExceeded);
    }
    let wrapper = open_wrapper(data, prefix.into())?;
    Ok(Box::new(Unjoined { wrapper, problem }))
}

struct Unjoined {
    wrapper: Box<dyn Container>,
    problem: Option<String>,
}

impl Container for Unjoined {
    fn prefix(&self) -> &str {
        self.wrapper.prefix()
    }

    fn visit(&self, visitor: &mut dyn FnMut(&Entry<'_>) -> Result<bool>) -> Result<()> {
        self.wrapper.visit(visitor)
    }

    fn is_opaque(&self, entry: &Entry<'_>) -> bool {
        entry.data.starts_with(MAGIC)
    }

    fn skipped_entries(&self) -> Option<String> {
        match (&self.problem, self.wrapper.skipped_entries()) {
            (Some(problem), Some(other)) => Some(format!("{LABEL}: {problem}; {other}")),
            (Some(problem), None) => Some(format!("{LABEL}: {problem}")),
            (None, other) => other,
        }
    }

    fn info(&self) -> ContainerInfo {
        self.wrapper.info()
    }

    fn get_file(&self, path: &str) -> Option<&[u8]> {
        self.wrapper.get_file(path)
    }
}

// Whether `head` is that of part `wanted` of the set that `own` is from.
fn is_part_of(head: &Header, own: &Header, wanted: u16) -> bool {
    head[4..42] == own[4..42] && index(head) == wanted
}

fn payload<'a>(
    part: &'a [u8],
    set: &Header,
    wanted: u16,
) -> core::result::Result<&'a [u8], &'static str> {
    let head = header(part).ok_or("has no part header")?;
    if !is_part_of(head, set, wanted) {
        return Err("belongs to another set");
    }
    let len = be32(head, 44).unwrap_or(0) as usize;
    let payload = part[HEADER_LEN..].get(..len).ok_or("is cut off")?;
    if be16(head, 48) != Some(crc16::xmodem(payload)) {
        return Err("has a wrong checksum");
    }
    Ok(payload)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::compat::vec;

    // `whole` is the data fork followed by `resource_len` bytes.
    pub(crate) fn split(whole: &[u8], resource_len: usize, sizes: &[usize]) -> Vec<Vec<u8>> {
        let mut rest = whole;
        let mut parts = Vec::new();
        for (index, &size) in sizes.iter().enumerate() {
            let (payload, left) = rest.split_at(size);
            rest = left;
            let mut part = vec![0u8; HEADER_LEN];
            part[..8].copy_from_slice(b"SPLT\x01\x02\x03\x04");
            part[8..12].copy_from_slice(&((whole.len() - resource_len) as u32).to_be_bytes());
            part[12..16].copy_from_slice(&(resource_len as u32).to_be_bytes());
            part[16..24].copy_from_slice(b"TEXTttxt");
            part[40..42].copy_from_slice(&(sizes.len() as u16).to_be_bytes());
            part[42..44].copy_from_slice(&(index as u16).to_be_bytes());
            part[44..48].copy_from_slice(&(size as u32).to_be_bytes());
            part[48..50].copy_from_slice(&crc16::xmodem(payload).to_be_bytes());
            part[90..94].copy_from_slice(MAGIC);
            part.extend_from_slice(payload);
            parts.push(part);
        }
        parts
    }

    #[test]
    fn numbers_are_replaced_in_names() {
        let part_name = |path: &str, own, wanted| part_names(path, own, wanted).next();
        assert_eq!(part_name("d.2/x.dd.1", 0, 9).unwrap(), "d.2/x.dd.10");
        assert_eq!(part_name("x.dd.1.hqx", 0, 1).unwrap(), "x.dd.2.hqx");
        assert_eq!(part_name("x.09", 8, 9).unwrap(), "x.10");
        let names = |path: &str, own, wanted| part_names(path, own, wanted).collect::<Vec<_>>();
        assert_eq!(names("x.01", 0, 99), ["x.100"]);
        assert_eq!(names("x.10", 9, 0), ["x.1", "x.01"]);
        assert_eq!(names("x.10", 9, 10), ["x.11"]);
        assert_eq!(names("x.010", 9, 0), ["x.001"]);
        assert_eq!(names("x.100", 99, 0), ["x.1", "x.01", "x.001"]);
        assert_eq!(names("x.100", 99, 9), ["x.10", "x.010"]);
        assert_eq!(
            part_name("ResEdit 2.1.1.dd.2", 1, 0).unwrap(),
            "ResEdit 2.1.1.dd.1"
        );
        assert_eq!(part_name("d.2/x", 1, 0), None);
        assert_eq!(part_name(r"C:\d.2\x", 1, 0), None);
        assert_eq!(part_name(r"C:\d.1\x.1", 0, 1).unwrap(), r"C:\d.1\x.2");
        assert_eq!(joined_name("d/x.dd.1", 0), "x.dd");
        assert_eq!(joined_name(r"C:\d.1\x.dd.1", 0), "x.dd");
        assert_eq!(joined_name("Name_.2", 1), "Name_");
        assert_eq!(joined_name("1", 0), "1");
    }

    // Passes on the parts of the set `d/x`.
    fn parts_of(parts: &[Vec<u8>]) -> Box<Siblings<'_>> {
        Box::new(|name, take| {
            let number = name.strip_prefix("d/x.").and_then(|n| n.parse().ok());
            let part = number.and_then(|number: usize| parts.get(number - 1));
            part.map(|part| take(part)).is_some()
        })
    }

    #[test]
    fn any_part_opens_the_set() {
        let whole: Vec<u8> = (0..200u8).collect();
        let parts = split(&whole, 0, &[90, 90, 20]);
        let siblings = parts_of(&parts);
        for (index, part) in parts.iter().enumerate() {
            let path = format!("d/x.{}", index + 1);
            let opened = open(part, "p".into(), 1, &path, &siblings).unwrap();
            assert_eq!(opened.get_file("x"), Some(&whole[..]));
            assert_eq!(problem(&path, part, &siblings), None);
            let ((first, _), is_later) =
                set_of(&path, part, &|name| name == "d/x.1", &|_| None).unwrap();
            assert_eq!((first.as_str(), is_later), ("d/x.1", index > 0));
        }
        let error = |part: &[u8], siblings: &Siblings<'_>| {
            let why = problem("d/x.1", part, siblings).unwrap();
            let error = open(part, "p".into(), 1, "d/x.1", siblings).err().unwrap();
            assert!(format!("{error}").ends_with(&why));
            why
        };
        assert!(error(&parts[0], &|_, _| false).contains("part 2 of 3 is missing"));
        let mut damaged = parts[0].clone();
        damaged[100] ^= 1;
        assert!(error(&damaged, &siblings).contains("wrong checksum"));
        damaged[100] ^= 1;
        damaged[5] ^= 1;
        assert!(error(&damaged, &siblings).contains("another set"));
        assert!(error(&parts[0][..150], &siblings).contains("cut off"));
        for (at, message) in [(11, "shorter than the whole"), (8, "shorter")] {
            let mut parts = parts.clone();
            for part in &mut parts {
                part[at] ^= 1;
            }
            let siblings = parts_of(&parts);
            let why = error(&parts[0], &siblings);
            assert!(why.contains(message), "{why}");
        }
    }

    #[test]
    fn padded_numbers_are_found_from_any_part() {
        let whole = [7; 101];
        let parts = split(&whole, 0, &[1; 101]);
        for width in 1..=4 {
            let name = |index: usize| format!("x.{:0width$}", index + 1);
            let names: Vec<_> = (0..parts.len()).map(name).collect();
            let find = |name: &str| names.iter().position(|other| other == name);
            let mut keys = Vec::new();
            for index in [0, 1, 8, 9, 98, 99, 100] {
                let (path, part) = (&names[index], &parts[index]);
                let siblings: &Siblings<'_> =
                    &|name, take| find(name).map(|i| take(&parts[i])).is_some();
                let opened = open(part, "p".into(), 1, path, siblings).unwrap();
                assert_eq!(opened.get_file("x"), Some(&whole[..]), "{path}");
                let set = set_of(path, part, &|name| find(name).is_some(), &|_| None).unwrap();
                assert_eq!(set.0.0, names[0]);
                if index > 0 {
                    // All are reported as one set without its first part, too.
                    keys.push(set_of(path, part, &|_| false, &|_| None).unwrap().0);
                }
            }
            keys.dedup();
            assert_eq!(keys.len(), 1);
        }
    }

    #[test]
    fn a_set_without_padding_does_not_hide_one_with_it() {
        let parts = split(&[7; 10], 0, &[1; 10]);
        let mut other = parts[0].clone();
        other[5] ^= 1;
        // Also what is no part, the start of one, and one with another number.
        for other in [&other[..], b"a manual page", &parts[0][..60], &parts[8]] {
            let problem_with = |padded: &[Vec<u8>]| {
                let siblings = |name: &str, take: &mut dyn FnMut(&[u8])| {
                    let number = name.strip_prefix("x.").unwrap();
                    let part = match number.len() {
                        1 => Some(other),
                        _ => padded
                            .get(number.parse::<usize>().unwrap() - 1)
                            .map(|part| &part[..]),
                    };
                    part.map(take).is_some()
                };
                let head_of = |name: &str| {
                    let mut found = None;
                    siblings(name, &mut |part| found = head(part));
                    found
                };
                let ((first, _), _) = set_of("x.10", &parts[9], &|_| true, &head_of).unwrap();
                (first, problem("x.10", &parts[9], &siblings))
            };
            assert_eq!(problem_with(&parts), ("x.01".into(), None));
            // The first problem is the one that is reported.
            let why = problem_with(&[]).1.unwrap();
            let expected = ["has no part header", "belongs to another set"];
            assert_eq!(
                why,
                format!("part 1 of 10 {}", expected[usize::from(is_part(other))])
            );
        }
    }

    // Not even unpacked: a set can have thousands of parts.
    #[test]
    fn a_first_part_of_another_set_ends_the_search() {
        let mut first = split(b"0123456789", 0, &[5, 5]).remove(0);
        first[5] ^= 1;
        let asked = core::cell::Cell::new(0);
        let later = split(b"0123456789abcde", 0, &[5, 5, 5]).remove(2);
        let why = problem("x.3", &later, &|name, take| {
            assert_eq!(name, "x.1");
            asked.set(asked.get() + 1);
            take(&first);
            true
        });
        assert_eq!(why.as_deref(), Some("part 1 of 3 belongs to another set"));
        assert_eq!(asked.get(), 1);
    }
}
