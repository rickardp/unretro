use super::{
    apple_single_filename, calc_macbinary_crc, decode_mac_roman, is_apple_single_file,
    is_macbinary_file,
};
use crate::edit::{ArchiveEditor, MemberData, MemberName, Payload, budget::Budget};
use crate::formats::macintosh::{
    apple_double::is_apple_double_file, resource_fork::is_resource_fork_file,
};
use crate::{EditErrorKind, Error, Result, sanitize_path_component};
use std::{
    collections::{BTreeMap, HashSet},
    io::Write,
    ops::Range,
};

struct Fork {
    name: String,
    range: Range<usize>,
    descriptor: usize,
}

pub(crate) struct ForkEditor {
    forks: Vec<Fork>,
    layout: Layout,
}
enum Layout {
    Apple {
        table_end: usize,
        double: bool,
        owner: String,
    },
    Mac {
        with_crc: bool,
        comment: Range<usize>,
    },
}

fn invalid() -> Error {
    Error::invalid_format("invalid fork layout or length")
}
fn be32(s: &[u8]) -> usize {
    u32::from_be_bytes(s.try_into().unwrap()) as usize
}
fn align(n: usize) -> Result<usize> {
    n.checked_add(127).map(|n| n & !127).ok_or_else(invalid)
}
fn owner_name(name: String) -> Result<String> {
    if name.is_empty() || sanitize_path_component(&name) != name || name == "..namedfork" {
        return Err(Error::unsupported("ambiguous Macintosh filename"));
    }
    Ok(name)
}
impl ForkEditor {
    pub(crate) fn apple(bytes: &[u8], budget: &mut Budget) -> Result<Self> {
        let double = is_apple_double_file(bytes);
        if bytes.len() < 26
            || !(double || is_apple_single_file(bytes))
            || !matches!(be32(&bytes[4..8]), 0x10000 | 0x20000)
        {
            return Err(invalid());
        }
        let count = u16::from_be_bytes(bytes[24..26].try_into().unwrap()) as usize;
        budget.charge(count, 0, 0)?;
        let table_end = 26 + 12 * count;
        let table = bytes.get(26..table_end).ok_or_else(invalid)?;
        let mut ids = HashSet::new();
        let mut ranges = Vec::new();
        let mut raw_name = &[][..];
        let mut descriptors = Vec::new();
        for (i, row) in table.chunks_exact(12).enumerate() {
            let id = be32(&row[..4]);
            let offset = be32(&row[4..8]);
            let size = be32(&row[8..]);
            let end = offset
                .checked_add(size)
                .filter(|end| *end <= bytes.len())
                .ok_or_else(invalid)?;
            if !ids.insert(id) || (size > 0 && offset < table_end) || (double && id == 1) {
                return Err(invalid());
            }
            if size > 0 {
                ranges.push(offset..end);
            }
            match id {
                1 | 2 => descriptors.push((id, offset..end, 26 + 12 * i)),
                3 => raw_name = &bytes[offset..end],
                _ => {}
            }
        }
        ranges.sort_unstable_by_key(|r| r.start);
        if ranges.windows(2).any(|r| r[0].end > r[1].start) {
            return Err(invalid());
        }
        if !double && raw_name.len() > 255 {
            return Err(Error::unsupported("oversize AppleSingle filename"));
        }
        let owner = if double {
            String::new()
        } else {
            owner_name(apple_single_filename(raw_name))?
        };
        let mut forks = Vec::new();
        for (id, range, descriptor) in descriptors {
            let name = match (double, id) {
                (true, 2) => "..namedfork/rsrc".into(),
                (false, 2) => format!("{owner}/..namedfork/rsrc"),
                _ => owner.clone(),
            };
            budget.charge(0, name.len(), 0)?;
            forks.push(Fork {
                name,
                range,
                descriptor,
            });
        }
        Ok(Self {
            forks,
            layout: Layout::Apple {
                table_end,
                double,
                owner,
            },
        })
    }
    pub(crate) fn mac(bytes: &[u8], budget: &mut Budget) -> Result<Self> {
        if !is_macbinary_file(bytes)
            || !(1..=63).contains(&bytes[1])
            || bytes[74] != 0
            || bytes[82] != 0
        {
            return Err(invalid());
        }
        let with_crc = bytes[122] != 0 || bytes[124..126] != [0, 0] || &bytes[102..106] == b"mBIN";
        if bytes[116..122] != [0; 6]
            || (with_crc
                && (bytes[123] > 130
                    || bytes[122] > 130
                    || bytes[124..126] != calc_macbinary_crc(&bytes[..124]).to_be_bytes()))
        {
            return Err(Error::unsupported(
                "packed, extended or invalid MacBinary header",
            ));
        }
        let name = owner_name(decode_mac_roman(&bytes[2..2 + bytes[1] as usize]))?;
        let data_len = be32(&bytes[83..87]);
        let rsrc_len = be32(&bytes[87..91]);
        let comment_len = u16::from_be_bytes(bytes[99..101].try_into().unwrap()) as usize;
        let data_end = 128usize.checked_add(data_len).ok_or_else(invalid)?;
        let rsrc_start = align(data_end)?;
        let rsrc_end = rsrc_start.checked_add(rsrc_len).ok_or_else(invalid)?;
        let comment_start = align(rsrc_end)?;
        let comment_end = comment_start.checked_add(comment_len).ok_or_else(invalid)?;
        let last = if comment_len > 0 {
            comment_end
        } else if rsrc_len > 0 {
            rsrc_end
        } else {
            data_end
        };
        if last > bytes.len() || bytes.len() > align(last)? {
            return Err(invalid());
        }
        let check_padding = |start: usize, end: usize| {
            bytes
                .get(start.min(bytes.len())..end.min(bytes.len()))
                .is_some_and(|v| v.iter().all(|b| *b == 0))
        };
        if !check_padding(data_end, rsrc_start)
            || !check_padding(rsrc_end, comment_start)
            || !check_padding(last, bytes.len())
        {
            return Err(Error::unsupported("nonzero MacBinary padding"));
        }
        let rsrc_name = format!("{name}/..namedfork/rsrc");
        budget.charge(2, name.len() + rsrc_name.len(), 0)?;
        Ok(Self {
            forks: vec![
                Fork {
                    name,
                    range: 128..data_end,
                    descriptor: 0,
                },
                Fork {
                    name: rsrc_name,
                    range: rsrc_start.min(bytes.len())..rsrc_end.min(bytes.len()),
                    descriptor: 0,
                },
            ],
            layout: Layout::Mac {
                with_crc,
                comment: comment_start.min(bytes.len())..comment_end.min(bytes.len()),
            },
        })
    }

    fn new_id(&self, path: &str) -> Result<u32> {
        let Layout::Apple { owner, double, .. } = &self.layout else {
            return Err(Error::unsupported("fixed fork slots"));
        };
        let id = if !*double && path == owner {
            1
        } else if (*double && path == "..namedfork/rsrc")
            || (!*double && path.strip_suffix("/..namedfork/rsrc") == Some(owner.as_str()))
        {
            2
        } else {
            return Err(Error::unsupported(
                "expected the archive's data or resource fork name",
            ));
        };
        if self.forks.iter().any(|f| f.name == path) {
            return Err(Error::edit(
                EditErrorKind::AlreadyExists,
                path,
                "fork already present",
            ));
        }
        Ok(id)
    }
    fn write_apple_structure(
        &self,
        bytes: &[u8],
        changes: &BTreeMap<usize, Payload<'_>>,
        adds: &[(String, Vec<u8>)],
        deleted: &std::collections::BTreeSet<usize>,
        table_end: usize,
        out: &mut dyn Write,
    ) -> Result<()> {
        // macOS rejects a sidecar without a resource descriptor: empty it instead.
        let keep_descriptor = matches!(self.layout, Layout::Apple { double: true, .. });
        let dropped = if keep_descriptor { 0 } else { deleted.len() };
        let count = (table_end - 26) / 12 - dropped + adds.len();
        let count = u16::try_from(count).map_err(|_| invalid())?;
        let new_end = 26 + usize::from(count) * 12;
        let rows = || bytes[26..table_end].chunks_exact(12).enumerate();
        // Without opaque records, which can hold absolute offsets, the body moves as a
        // whole. Streaming decoders need the name to stay ahead of the forks.
        let movable = rows().all(|(_, row)| match be32(&row[..4]) {
            1..=8 | 10..=15 => true,
            9 => be32(&row[8..]) <= 32,
            _ => false,
        });
        let shift = if movable {
            new_end.saturating_sub(table_end)
        } else {
            0
        };
        let mut cursor = (bytes.len() + shift).max(new_end);
        let mut table = bytes[..26].to_vec();
        table[24..26].copy_from_slice(&count.to_be_bytes());
        let mut clears = Vec::new();
        let mut appends = Vec::new();
        let push = |table: &mut Vec<u8>, id: u32, offset: usize, len: usize| -> Result<()> {
            table.extend(id.to_be_bytes());
            table.extend(u32::try_from(offset).map_err(|_| invalid())?.to_be_bytes());
            table.extend(u32::try_from(len).map_err(|_| invalid())?.to_be_bytes());
            Ok(())
        };
        for (j, row) in rows() {
            let id = be32(&row[..4]) as u32;
            let start = be32(&row[4..8]);
            let len = be32(&row[8..]);
            let index = self.forks.iter().position(|f| f.descriptor == 26 + j * 12);
            let removed = index.is_some_and(|i| deleted.contains(&i));
            let change = index.and_then(|i| changes.get(&i));
            let move_data = len != 0 && start + shift < new_end;
            if move_data && !matches!(id, 1 | 2) {
                return Err(Error::unsupported(
                    "expanding the AppleSingle/Double table would relocate metadata",
                ));
            }
            if !removed && change.is_none() && !move_data {
                push(&mut table, id, start + shift, len)?;
                continue;
            }
            if len > 0 && start + shift + len > new_end {
                clears.push((start + shift).max(new_end)..start + shift + len);
            }
            if removed {
                if keep_descriptor {
                    push(&mut table, id, start + shift, 0)?;
                }
                continue;
            }
            let data = change
                .cloned()
                .unwrap_or_else(|| Payload::Slice(&bytes[start..start + len]));
            push(&mut table, id, cursor, data.len())?;
            cursor = cursor.checked_add(data.len()).ok_or_else(invalid)?;
            appends.push(data);
        }
        for (path, data) in adds {
            push(&mut table, self.new_id(path)?, cursor, data.len())?;
            cursor = cursor.checked_add(data.len()).ok_or_else(invalid)?;
            appends.push(Payload::Slice(data));
        }
        u32::try_from(cursor).map_err(|_| invalid())?;
        out.write_all(&table)?;
        let mut at = new_end;
        if at < table_end {
            write_zeros(out, table_end - at)?;
            at = table_end;
        }
        clears.sort_by_key(|r| r.start);
        for r in clears {
            out.write_all(&bytes[at - shift..r.start - shift])?;
            write_zeros(out, r.len())?;
            at = r.end;
        }
        if at - shift < bytes.len() {
            out.write_all(&bytes[at - shift..])?;
        }
        for payload in appends {
            payload.write_to(out)?;
        }
        Ok(())
    }
    fn write_apple(
        &self,
        bytes: &[u8],
        changes: &BTreeMap<usize, Payload<'_>>,
        table_end: usize,
        out: &mut dyn Write,
    ) -> Result<()> {
        let mut table = bytes[..table_end].to_vec();
        let mut patches = Vec::new();
        let mut appended = Vec::new();
        let tail = changes
            .keys()
            .map(|&i| &self.forks[i].range)
            .find(|r| r.end == bytes.len() && !r.is_empty());
        let mut cursor = tail.map_or(bytes.len(), |r| r.start);
        // Unrelated records can contain absolute offsets (macOS extended attributes).
        // Preserve their addresses and all source gaps; erase superseded fork bytes.
        for (&i, payload) in changes {
            let fork = &self.forks[i];
            let range = &fork.range;
            let in_place = !range.is_empty() && Some(range) != tail && payload.len() <= range.len();
            let offset = if in_place {
                range.start
            } else {
                let offset = cursor;
                cursor = cursor.checked_add(payload.len()).ok_or_else(invalid)?;
                appended.push(payload);
                offset
            };
            if !range.is_empty() && Some(range) != tail {
                patches.push((range, in_place.then_some(payload)));
            }
            let row = &mut table[fork.descriptor + 4..fork.descriptor + 12];
            row[..4].copy_from_slice(&u32::try_from(offset).map_err(|_| invalid())?.to_be_bytes());
            row[4..].copy_from_slice(
                &u32::try_from(payload.len())
                    .map_err(|_| invalid())?
                    .to_be_bytes(),
            );
        }
        u32::try_from(cursor).map_err(|_| invalid())?;
        out.write_all(&table)?;
        patches.sort_unstable_by_key(|(r, _)| r.start);
        let mut pos = table_end;
        for (range, replacement) in patches {
            out.write_all(&bytes[pos..range.start])?;
            let mut clear = range.len();
            if let Some(data) = replacement {
                data.write_to(out)?;
                clear -= data.len();
            }
            write_zeros(out, clear)?;
            pos = range.end;
        }
        out.write_all(&bytes[pos..tail.map_or(bytes.len(), |r| r.start)])?;
        for data in appended {
            data.write_to(out)?;
        }
        Ok(())
    }
}
fn write_zeros(out: &mut dyn Write, mut count: usize) -> Result<()> {
    let zeros = [0; 4096];
    while count > 0 {
        let n = count.min(zeros.len());
        out.write_all(&zeros[..n])?;
        count -= n;
    }
    Ok(())
}
impl ArchiveEditor for ForkEditor {
    fn has_resource_forks(&self) -> bool {
        true
    }
    fn members(&self) -> Box<dyn Iterator<Item = MemberName<'_>> + '_> {
        Box::new(self.forks.iter().map(|f| MemberName {
            path: &f.name,
            alternate: None,
            directory: false,
            lossless: true,
        }))
    }
    fn can_replace(&self, _: usize) -> Result<()> {
        Ok(())
    }
    fn validate_size(&self, i: usize, size: usize) -> Result<()> {
        let max = match self.layout {
            Layout::Mac {
                with_crc: false, ..
            } => 0x007fffff,
            Layout::Mac { .. } => i32::MAX as usize,
            _ => u32::MAX as usize,
        };
        if size > max {
            return Err(Error::edit(
                EditErrorKind::ResourceLimit,
                &self.forks[i].name,
                "fork exceeds its format length limit",
            ));
        }
        Ok(())
    }
    fn validate_data(&self, i: usize, data: &[u8]) -> Result<()> {
        self.validate_size(i, data.len())?;
        if matches!(self.layout, Layout::Apple { double: true, .. })
            && !is_resource_fork_file(data)
            && !super::super::resource_fork::edit::empty_map(data)
        {
            return Err(Error::edit(
                EditErrorKind::UnsupportedMember,
                &self.forks[i].name,
                "standalone AppleDouble requires a readable resource fork",
            ));
        }
        Ok(())
    }
    fn allows_fork_add(&self) -> bool {
        matches!(self.layout, Layout::Apple { .. })
    }
    fn validate_add(&self, path: &str) -> Result<()> {
        self.new_id(path).map(|_| ())
    }
    fn validate_add_data(&self, path: &str, data: &[u8]) -> Result<()> {
        if matches!(self.layout, Layout::Apple { double: true, .. })
            && !is_resource_fork_file(data)
            && !super::super::resource_fork::edit::empty_map(data)
        {
            return Err(Error::edit(
                EditErrorKind::UnsupportedMember,
                path,
                "expected a resource fork",
            ));
        }
        Ok(())
    }
    fn can_delete(&self, i: usize) -> Result<()> {
        if self.forks[i].name.ends_with("..namedfork/rsrc") {
            Ok(())
        } else {
            Err(Error::unsupported(
                "the primary file in a fork wrapper cannot be deleted",
            ))
        }
    }
    fn member(&self, _: &[u8], i: usize, _: u64) -> Result<MemberData> {
        Ok(MemberData::Range(self.forks[i].range.clone()))
    }
    fn write(
        &self,
        bytes: &[u8],
        changes: &BTreeMap<usize, Payload<'_>>,
        additions: &[(String, Vec<u8>)],
        deleted: &std::collections::BTreeSet<usize>,
        out: &mut dyn Write,
    ) -> Result<()> {
        for (&i, data) in changes {
            self.validate_size(i, data.len())?;
        }
        match &self.layout {
            Layout::Apple { table_end, .. } if !deleted.is_empty() || !additions.is_empty() => {
                self.write_apple_structure(bytes, changes, additions, deleted, *table_end, out)
            }
            Layout::Apple { table_end, .. } => self.write_apple(bytes, changes, *table_end, out),
            Layout::Mac { with_crc, comment } => {
                let fork = |i: usize| {
                    changes
                        .get(&i)
                        .cloned()
                        .unwrap_or_else(|| Payload::Slice(&bytes[self.forks[i].range.clone()]))
                };
                let data = fork(0);
                let resource = if deleted.contains(&1) {
                    Payload::Slice(&[])
                } else {
                    fork(1)
                };
                let mut h: [u8; 128] = bytes[..128].try_into().unwrap();
                h[83..87].copy_from_slice(&(data.len() as u32).to_be_bytes());
                h[87..91].copy_from_slice(&(resource.len() as u32).to_be_bytes());
                if *with_crc {
                    let crc = calc_macbinary_crc(&h[..124]);
                    h[124..126].copy_from_slice(&crc.to_be_bytes());
                }
                out.write_all(&h)?;
                for p in [data, resource] {
                    p.write_to(out)?;
                    write_zeros(out, align(p.len())? - p.len())?;
                }
                out.write_all(&bytes[comment.clone()])?;
                write_zeros(out, align(comment.len())? - comment.len())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Loader;
    use crate::formats::macintosh::resource_fork::build_test_fork;

    fn apple(magic: u32, fields: &[(u32, &[u8])]) -> Vec<u8> {
        let mut out = magic.to_be_bytes().to_vec();
        out.extend(0x20000u32.to_be_bytes());
        out.extend([0; 16]);
        out.extend((fields.len() as u16).to_be_bytes());
        let mut pos = 26 + fields.len() * 12;
        for &(id, data) in fields {
            out.extend(id.to_be_bytes());
            out.extend((pos as u32).to_be_bytes());
            out.extend((data.len() as u32).to_be_bytes());
            pos += data.len();
        }
        for &(_, data) in fields {
            out.extend_from_slice(data);
        }
        out
    }
    fn extract(bytes: &[u8], index: usize) -> &[u8] {
        let row = 26 + 12 * index;
        let start = be32(&bytes[row + 4..row + 8]);
        let len = be32(&bytes[row + 8..row + 12]);
        &bytes[start..start + len]
    }
    #[test]
    fn apple_single_changes_both_forks_and_stabilizes_unknown_record_offsets() {
        let input = apple(
            0x51600,
            &[
                (1, b"old secret"),
                (3, b"Game"),
                (42, b"metadata"),
                (2, b"old fork"),
            ],
        );
        let mut tx = Loader::from_bytes(input.clone(), "Game.as").edit().unwrap();
        tx.replace("Game", b"a much larger data fork").unwrap();
        tx.replace("Game/..namedfork/rsrc", b"short").unwrap();
        let out = tx.commit_bytes().unwrap();
        assert_eq!(extract(&out, 0), b"a much larger data fork");
        assert_eq!(extract(&out, 3), b"short");
        assert_eq!(&out[26 + 12..26 + 36], &input[26 + 12..26 + 36]);
        assert_eq!(extract(&out, 2), b"metadata");
        assert!(!out.windows(10).any(|w| w == b"old secret"));
    }
    #[test]
    fn apple_double_replaces_only_the_resource_and_rejects_duplicate_descriptors() {
        let first = build_test_fork(&[(*b"TEXT", 3, None, b"before")]);
        let second = build_test_fork(&[(*b"TEXT", 3, None, b"after")]);
        let input = apple(0x51607, &[(9, b"TEXTttxt"), (2, &first)]);
        let mut tx = Loader::from_bytes(input, "sidecar").edit().unwrap();
        assert!(tx.replace("..namedfork/rsrc", b"not a fork").is_err());
        tx.replace("..namedfork/rsrc", &second[..]).unwrap();
        let out = tx.commit_bytes().unwrap();
        assert_eq!(extract(&out, 0), b"TEXTttxt");
        assert_eq!(extract(&out, 1), second);
        let duplicate = apple(0x51600, &[(1, b"first"), (1, b"second")]);
        assert!(Loader::from_bytes(duplicate, "game.as").edit().is_err());
    }
    #[test]
    fn macbinary_recomputes_crc_offsets_and_preserves_comment() {
        let mut input = vec![0; 128];
        input[1] = 4;
        input[2..6].copy_from_slice(b"Game");
        input[65..73].copy_from_slice(b"APPLTEST");
        input[83..87].copy_from_slice(&3u32.to_be_bytes());
        input[87..91].copy_from_slice(&4u32.to_be_bytes());
        input[99..101].copy_from_slice(&5u16.to_be_bytes());
        input[102..106].copy_from_slice(b"mBIN");
        input[122] = 130;
        input[123] = 129;
        let crc = calc_macbinary_crc(&input[..124]);
        input[124..126].copy_from_slice(&crc.to_be_bytes());
        input.extend(b"old");
        input.resize(256, 0);
        input.extend(b"rsrc");
        input.resize(384, 0);
        input.extend(b"hello");
        let mut tx = Loader::from_bytes(input.clone(), "Game.bin")
            .edit()
            .unwrap();
        tx.replace("Game", vec![3; 129]).unwrap();
        let out = tx.commit_bytes().unwrap();
        assert_eq!(&out[65..83], &input[65..83]);
        assert_eq!(&out[128..257], &[3; 129]);
        assert_eq!(&out[384..388], b"rsrc");
        assert_eq!(&out[512..517], b"hello");
        assert_eq!(out[124..126], calc_macbinary_crc(&out[..124]).to_be_bytes());
        assert!(Loader::from_bytes(out, "Game.bin").edit().is_ok());
    }

    #[test]
    fn delete_and_restore_optional_apple_descriptors() {
        let resource = build_test_fork(&[(*b"TEXT", 1, None, b"resource")]);
        for (magic, fields, path) in [
            (
                0x51600,
                vec![(3, b"Game".as_slice()), (1, b"body")],
                "Game/..namedfork/rsrc",
            ),
            (
                0x51607,
                vec![(9, b"TEXTttxt".as_slice())],
                "..namedfork/rsrc",
            ),
        ] {
            let bytes = apple(magic, &fields);
            let mut tx = Loader::from_bytes(bytes, "sidecar").edit().unwrap();
            tx.add(path, resource.as_slice()).unwrap();
            let out = tx.commit_bytes().unwrap();
            let mut tx = Loader::from_bytes(out, "sidecar").edit().unwrap();
            assert_eq!(tx.read(path).unwrap(), resource);
            tx.delete(path).unwrap();
            let out = tx.commit_bytes().unwrap();
            for (i, (_, original)) in fields.iter().enumerate() {
                assert_eq!(extract(&out, i), *original);
            }
            let mut tx = Loader::from_bytes(out.clone(), "sidecar").edit().unwrap();
            if magic == 0x51607 {
                // macOS needs both descriptors in a sidecar.
                assert_eq!(out[24..26], [0, 2]);
                assert_eq!(tx.read(path).unwrap(), b"");
                tx.replace(path, resource.as_slice()).unwrap();
            } else {
                assert!(tx.read(path).is_err());
                tx.add(path, resource.as_slice()).unwrap();
            }
            let out = tx.commit_bytes().unwrap();
            let tx = Loader::from_bytes(out, "sidecar").edit().unwrap();
            assert_eq!(tx.read(path).unwrap(), resource);
        }
    }

    #[test]
    fn added_resource_fork_follows_the_name_and_data_fork() {
        let fields: &[(u32, &[u8])] = &[(3, b"Game"), (9, &[7; 32]), (1, b"body")];
        for data in [None, Some(b"replaced body".as_slice())] {
            let mut tx = Loader::from_bytes(apple(0x51600, fields), "Game.as")
                .edit()
                .unwrap();
            if let Some(data) = data {
                tx.replace("Game", data).unwrap();
            }
            tx.add("Game/..namedfork/rsrc", b"fork").unwrap();
            let out = tx.commit_bytes().unwrap();
            assert_eq!(extract(&out, 0), b"Game");
            assert_eq!(extract(&out, 1), [7; 32]);
            assert_eq!(extract(&out, 2), data.unwrap_or(b"body"));
            assert_eq!(extract(&out, 3), b"fork");
            let offsets: Vec<_> = (0..4).map(|i| be32(&out[26 + 12 * i + 4..][..4])).collect();
            assert!(offsets.is_sorted(), "{offsets:?}");
        }

        // An opaque record pins the body, so the name cannot make room for a descriptor.
        let opaque = apple(0x51600, &[(3, b"Game"), (1, b"body"), (42, b"offsets")]);
        let mut tx = Loader::from_bytes(opaque, "Game.as").edit().unwrap();
        tx.add("Game/..namedfork/rsrc", b"fork").unwrap();
        assert!(tx.commit_bytes().is_err());
    }

    #[test]
    fn missing_apple_single_forks_can_be_added_in_one_commit() {
        let bytes = apple(0x51600, &[]);
        for both in [true, false] {
            let mut tx = Loader::from_bytes(bytes.clone(), "empty.as")
                .edit()
                .unwrap();
            if both {
                tx.add("untitled", b"data").unwrap();
            }
            tx.add("untitled/..namedfork/rsrc", b"rsrc").unwrap();
            let out = tx.commit_bytes().unwrap();
            let tx = Loader::from_bytes(out, "out.as").edit().unwrap();
            assert_eq!(tx.read("untitled/..namedfork/rsrc").unwrap(), b"rsrc");
            if both {
                assert_eq!(tx.read("untitled").unwrap(), b"data");
            }
        }
    }
}
