use super::{Resource, be16, be32, validate_resource_fork};
use crate::{
    Error, Result,
    edit::{
        ArchiveEditor, MemberData, MemberName, Payload,
        budget::{Budget, limit_error},
    },
};
use std::{collections::BTreeMap, io::Write, ops::Range};

// The largest fork that macOS opens.
const MAX_FORK_SIZE: u64 = 0x00ff_fffe;

fn check_fork_size(size: u64) -> Result<()> {
    if size > MAX_FORK_SIZE {
        return Err(limit_error("resource fork size (16 MiB)"));
    }
    Ok(())
}

struct Record {
    name: String,
    data: Range<usize>,
    field: usize,
    attributes: u8,
    kind: [u8; 4],
    order: usize,
}
pub(crate) struct ResourceEditor {
    records: Vec<Record>,
    data_start: usize,
    map_start: usize,
    map_copy: bool,
}
impl ResourceEditor {
    pub(crate) fn open(bytes: &[u8], budget: &mut Budget) -> Result<Self> {
        validate_resource_fork(bytes)
            .or_else(|| empty_map(bytes).then_some(()))
            .ok_or_else(|| Error::invalid_format("invalid resource map"))?;
        let data_start = be32(bytes, 0);
        let map_start = be32(bytes, 4);
        if map_start < data_start + be32(bytes, 8) {
            return Err(Error::unsupported("resource map precedes resource data"));
        }
        let map = &bytes[map_start..map_start + be32(bytes, 12)];
        let map_copy = map[..16] == bytes[..16];
        if !map_copy && map[..16] != [0; 16] {
            return Err(Error::unsupported("inconsistent resource map header"));
        }
        let types = be16(map, 24);
        let names = be16(map, 26);
        let count = (be16(map, types) as u16).wrapping_add(1) as usize;
        let mut lists = Vec::new();
        let mut records = Vec::new();
        for t in 0..count {
            let at = types + 2 + 8 * t;
            let first = types + be16(map, at + 6);
            let n = be16(map, at + 4) + 1;
            if first + n * 12 > names {
                return Err(Error::unsupported("noncanonical resource reference layout"));
            }
            lists.push(first..first + n * 12);
            budget.check_members(n)?;
            for i in 0..n {
                let reference = first + i * 12;
                let resource = Resource {
                    resource_type: map[at..at + 4].try_into().unwrap(),
                    resource_id: i16::from_be_bytes(
                        map[reference..reference + 2].try_into().unwrap(),
                    ),
                    name: None,
                    data: Vec::new(),
                };
                let mut name = resource.path_segment_numeric();
                if let Ok(raw) = std::str::from_utf8(&resource.resource_type) {
                    if raw.is_ascii() && crate::sanitize_path_component(raw) != raw {
                        let [a, b, c, d] = resource.resource_type;
                        name = format!("0x{a:02X}{b:02X}{c:02X}{d:02X}/#{}", resource.resource_id);
                    }
                }
                budget.charge(1, name.len(), 0)?;
                let prefix = data_start + (be32(map, reference + 4) & 0x00ff_ffff);
                records.push(Record {
                    kind: resource.resource_type,
                    order: records.len(),
                    name,
                    data: prefix + 4..prefix + 4 + be32(bytes, prefix),
                    field: map_start + reference + 5,
                    attributes: map[reference + 4],
                });
            }
        }
        lists.sort_unstable_by_key(|l| l.start);
        if lists.windows(2).any(|w| w[0].end > w[1].start) {
            return Err(Error::unsupported("shared resource references"));
        }
        records.sort_unstable_by_key(|r| r.data.start);
        if records
            .windows(2)
            .any(|w| w[0].data.end > w[1].data.start - 4)
        {
            return Err(Error::unsupported("shared resource payload"));
        }
        Ok(Self {
            records,
            data_start,
            map_start,
            map_copy,
        })
    }
}
impl ArchiveEditor for ResourceEditor {
    fn members(&self) -> Box<dyn Iterator<Item = MemberName<'_>> + '_> {
        Box::new(self.records.iter().map(|r| MemberName {
            path: &r.name,
            alternate: None,
            directory: false,
            lossless: true,
        }))
    }
    fn validate_add(&self, path: &str) -> Result<()> {
        parse_resource_path(path).map(|_| ())
    }
    fn can_delete(&self, i: usize) -> Result<()> {
        if self.records[i].attributes & 0x08 != 0 {
            return Err(Error::unsupported("protected resource"));
        }
        Ok(())
    }
    fn can_replace(&self, i: usize) -> Result<()> {
        if self.records[i].attributes & 0x09 != 0 {
            return Err(Error::unsupported("protected or compressed resource"));
        }
        Ok(())
    }
    fn member(&self, _: &[u8], i: usize, _: u64) -> Result<MemberData> {
        Ok(MemberData::Range(self.records[i].data.clone()))
    }
    fn write(
        &self,
        bytes: &[u8],
        changes: &BTreeMap<usize, Payload<'_>>,
        additions: &[(String, Vec<u8>)],
        deleted: &std::collections::BTreeSet<usize>,
        out: &mut dyn Write,
    ) -> Result<()> {
        if !deleted.is_empty() || !additions.is_empty() {
            return self.rebuild(bytes, changes, additions, deleted, out);
        }
        let overflow = || Error::invalid_format("resource fork offset overflow");
        let mut fields = Vec::new();
        let mut size = be32(bytes, 8) as i64;
        let mut delta = 0i64;
        for (i, r) in self.records.iter().enumerate() {
            let offset = (r.data.start - 4 - self.data_start) as i64 + delta;
            check_fork_size(offset as u64)?;
            fields.push((r.field, (offset as u32).to_be_bytes()));
            if let Some(p) = changes.get(&i) {
                u32::try_from(p.len()).map_err(|_| overflow())?;
                delta += p.len() as i64 - r.data.len() as i64;
            }
        }
        size += delta;
        check_fork_size((self.map_start as i64 + delta) as u64 + be32(bytes, 12) as u64)?;
        let mut hdr: [u8; 16] = bytes[..16].try_into().unwrap();
        hdr[4..8].copy_from_slice(
            &u32::try_from(self.map_start as i64 + delta)
                .map_err(|_| overflow())?
                .to_be_bytes(),
        );
        hdr[8..12].copy_from_slice(&u32::try_from(size).map_err(|_| overflow())?.to_be_bytes());
        out.write_all(&hdr)?;
        let mut cursor = 16;
        for (&i, p) in changes {
            let r = &self.records[i];
            out.write_all(&bytes[cursor..r.data.start - 4])?;
            out.write_all(&(p.len() as u32).to_be_bytes())?;
            p.write_to(out)?;
            cursor = r.data.end;
        }
        if self.map_copy {
            out.write_all(&bytes[cursor..self.map_start])?;
            out.write_all(&hdr)?;
            cursor = self.map_start + 16;
        }
        fields.sort_unstable_by_key(|p| p.0);
        for (at, offset) in fields {
            out.write_all(&bytes[cursor..at])?;
            out.write_all(&offset[1..])?;
            cursor = at + 3;
        }
        out.write_all(&bytes[cursor..])?;
        Ok(())
    }
}
pub(crate) fn empty_map(bytes: &[u8]) -> bool {
    if bytes.len() < 46 || be32(bytes, 8) != 0 {
        return false;
    }
    let data = be32(bytes, 0);
    let at = be32(bytes, 4);
    if data < 16 || at < data {
        return false;
    }
    let Some(map) = bytes.get(at..).and_then(|s| s.get(..be32(bytes, 12))) else {
        return false;
    };
    if map.len() < 30 {
        return false;
    }
    let types = be16(map, 24);
    types >= 28
        && map.get(types..types + 2) == Some(&[255, 255])
        && (types + 2..=map.len()).contains(&be16(map, 26))
        && (map[..16] == bytes[..16] || map[..16] == [0; 16])
}

fn parse_resource_path(path: &str) -> Result<([u8; 4], i16)> {
    let invalid = || Error::invalid_format("expected resource type and signed ID, e.g. TEXT/#128");
    let (name, id) = path.split_once("/#").ok_or_else(invalid)?;
    let id: i16 = id.parse().map_err(|_| invalid())?;
    let kind: [u8; 4] = if name.len() == 10 && name.starts_with("0x") {
        u32::from_str_radix(&name[2..], 16)
            .map_err(|_| invalid())?
            .to_be_bytes()
    } else {
        name.as_bytes().try_into().map_err(|_| invalid())?
    };
    let simple = kind.iter().all(|&b| b.is_ascii_graphic() || b == b' ')
        && std::str::from_utf8(&kind).is_ok_and(|s| crate::sanitize_path_component(s) == s);
    let canonical = if simple {
        std::str::from_utf8(&kind).unwrap().to_string()
    } else {
        format!("0x{:08X}", u32::from_be_bytes(kind))
    };
    if path != format!("{canonical}/#{id}") {
        return Err(invalid());
    }
    Ok((kind, id))
}

impl ResourceEditor {
    fn rebuild<'a>(
        &self,
        bytes: &'a [u8],
        changes: &BTreeMap<usize, Payload<'a>>,
        additions: &'a [(String, Vec<u8>)],
        deleted: &std::collections::BTreeSet<usize>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let overflow = || Error::invalid_format("resource fork field overflow");
        let map = &bytes[self.map_start..self.map_start + be32(bytes, 12)];
        let old_names = &map[be16(map, 26)..];
        let mut names = Vec::new();
        let mut name_offsets = BTreeMap::new();
        let mut offsets = BTreeMap::<[u8; 4], usize>::new();
        let mut groups: Vec<([u8; 4], Vec<[u8; 12]>)> = Vec::new();
        let mut members = Vec::new();
        let mut size = 0usize;
        let mut add = |kind, mut reference: [u8; 12], payload: Payload<'a>| -> Result<()> {
            check_fork_size(size as u64)?;
            reference[5..8].copy_from_slice(&(size as u32).to_be_bytes()[1..]);
            let n = u32::try_from(payload.len()).map_err(|_| overflow())?;
            size = size
                .checked_add(4)
                .and_then(|n| n.checked_add(payload.len()))
                .ok_or_else(overflow)?;
            let i = *offsets.entry(kind).or_insert_with(|| {
                groups.push((kind, Vec::new()));
                groups.len() - 1
            });
            groups[i].1.push(reference);
            members.push((n, payload));
            Ok(())
        };
        let mut original: Vec<_> = self
            .records
            .iter()
            .enumerate()
            .filter(|(i, _)| !deleted.contains(i))
            .collect();
        original.sort_unstable_by_key(|(_, r)| r.order);
        for (i, r) in original {
            let mut reference: [u8; 12] = bytes[r.field - 5..r.field + 7].try_into().unwrap();
            let off = be16(&reference, 2);
            if off != 0xffff {
                let new = if let Some(&new) = name_offsets.get(&off) {
                    new
                } else {
                    let new = u16::try_from(names.len())
                        .ok()
                        .filter(|n| *n != 0xffff)
                        .ok_or_else(overflow)?;
                    names.extend_from_slice(&old_names[off..off + 1 + old_names[off] as usize]);
                    name_offsets.insert(off, new);
                    new
                };
                reference[2..4].copy_from_slice(&new.to_be_bytes());
            }
            add(
                r.kind,
                reference,
                changes
                    .get(&i)
                    .cloned()
                    .unwrap_or_else(|| Payload::Slice(&bytes[r.data.clone()])),
            )?;
        }
        for (path, data) in additions {
            let (kind, id) = parse_resource_path(path)?;
            let mut reference = [0; 12];
            reference[..2].copy_from_slice(&id.to_be_bytes());
            reference[2..4].fill(255);
            add(kind, reference, Payload::Slice(data))?;
        }
        let mut new_map = map[..28].to_vec();
        new_map[24..26].copy_from_slice(&28u16.to_be_bytes());
        new_map.extend(
            u16::try_from(groups.len())
                .map_err(|_| overflow())?
                .wrapping_sub(1)
                .to_be_bytes(),
        );
        let mut refs = 2 + 8 * groups.len();
        for (kind, entries) in &groups {
            new_map.extend(kind);
            new_map.extend(
                u16::try_from(entries.len() - 1)
                    .map_err(|_| overflow())?
                    .to_be_bytes(),
            );
            new_map.extend(u16::try_from(refs).map_err(|_| overflow())?.to_be_bytes());
            refs += 12 * entries.len();
        }
        for (_, entries) in groups {
            for reference in entries {
                new_map.extend(reference);
            }
        }
        let start = u16::try_from(new_map.len()).map_err(|_| overflow())?;
        new_map[26..28].copy_from_slice(&start.to_be_bytes());
        new_map.extend(names);
        let mut hdr: [u8; 16] = bytes[..16].try_into().unwrap();
        let map_at = self.data_start.checked_add(size).ok_or_else(overflow)?;
        check_fork_size(map_at as u64 + new_map.len() as u64)?;
        for (field, n) in [(4, map_at), (8, size), (12, new_map.len())] {
            hdr[field..field + 4]
                .copy_from_slice(&u32::try_from(n).map_err(|_| overflow())?.to_be_bytes());
        }
        if self.map_copy {
            new_map[..16].copy_from_slice(&hdr);
        }
        out.write_all(&hdr)?;
        out.write_all(&bytes[16..self.data_start])?;
        for (len, payload) in members {
            out.write_all(&len.to_be_bytes())?;
            payload.write_to(out)?;
        }
        out.write_all(&new_map)?;
        out.write_all(&bytes[self.map_start + map.len()..])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::{ResourceFork, build_test_fork};
    use crate::Loader;
    #[test]
    fn grows_and_shrinks_named_resources() {
        let bytes = build_test_fork(&[
            (*b"CODE", 2, Some("Main"), b"one"),
            (*b"TEXT", -1, None, b"two"),
        ]);
        let mut tx = Loader::from_bytes(bytes, "file/..namedfork/rsrc")
            .edit()
            .unwrap();
        tx.replace("CODE/#2", b"longer").unwrap();
        tx.replace("TEXT/#-1", []).unwrap();
        let resources = ResourceFork::parse(&tx.commit_bytes().unwrap())
            .unwrap()
            .resources;
        assert_eq!(resources[0].name.as_deref(), Some("Main"));
        assert_eq!(resources[0].data, b"longer");
        assert!(resources[1].data.is_empty());
    }

    #[test]
    fn forks_larger_than_macos_opens_are_rejected() {
        let input = build_test_fork(&[(*b"TEXT", 1, None, b"small"), (*b"DATA", 2, None, b"")]);
        let room = 0xff_fffe - input.len();
        let edit = |replace: bool, size: usize| {
            let mut tx = Loader::from_bytes(input.clone(), "resources")
                .edit()
                .unwrap();
            if replace {
                tx.replace("DATA/#2", vec![0; size]).unwrap();
            } else {
                // A new type takes 8 + 12 map bytes and a 4-byte length.
                tx.add("NEWS/#3", vec![0; size - 24]).unwrap();
            }
            tx.commit_bytes()
        };
        for replace in [true, false] {
            assert_eq!(edit(replace, room).unwrap().len(), 0xff_fffe);
            assert!(matches!(
                edit(replace, room + 1),
                Err(crate::Error::Edit(e)) if e.kind == crate::EditErrorKind::ResourceLimit
            ));
        }
    }

    #[test]
    fn resource_maps_support_mixed_changes_and_empty_maps_reopen() {
        let input = build_test_fork(&[
            (*b"CODE", 2, Some("Entry"), b"old"),
            (*b"TEXT", -1, None, b"gone"),
        ]);
        let mut tx = Loader::from_bytes(input, "resources").edit().unwrap();
        tx.replace("CODE/#2", b"new").unwrap();
        tx.delete("TEXT/#-1").unwrap();
        tx.add("CODE/#3", b"sibling").unwrap();
        tx.add("STR /#7", b"hello").unwrap();
        let result = tx.commit_bytes().unwrap();
        let mut tx = Loader::from_bytes(result.clone(), "resources")
            .edit()
            .unwrap();
        let parsed = ResourceFork::parse(&result).unwrap();
        assert_eq!(parsed.resources[0].name.as_deref(), Some("Entry"));
        for (path, expected) in [
            ("CODE/#2", b"new".as_slice()),
            ("CODE/#3", b"sibling"),
            ("STR /#7", b"hello"),
        ] {
            assert_eq!(tx.read(path).unwrap(), expected);
            tx.delete(path).unwrap();
        }
        let empty = tx.commit_bytes().unwrap();
        assert!(super::empty_map(&empty));
        let mut tx = Loader::from_bytes(empty, "resources").edit().unwrap();
        tx.add("TEXT/#0", b"again").unwrap();
        let out = tx.commit_bytes().unwrap();
        assert_eq!(
            ResourceFork::parse(&out).unwrap().resources[0].data,
            b"again"
        );
    }
}
