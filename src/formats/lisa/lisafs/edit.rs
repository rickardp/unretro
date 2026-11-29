use super::*;
use crate::edit::{
    ArchiveEditor, MemberData, MemberName, Payload,
    budget::{Budget, limit_error},
};
use std::{
    collections::{BTreeMap, HashSet},
    io::{self, Read, Seek, SeekFrom, Write},
};

struct Page {
    offset: usize,
    checksum: Option<usize>,
}
struct Record {
    path: String,
    size: usize,
    pages: Vec<Page>,
    editable: bool,
}
pub(crate) struct LisaEditor {
    records: Vec<Record>,
    dc42: Option<(usize, usize, usize)>,
}

impl LisaEditor {
    pub(crate) fn open(bytes: &[u8], budget: &mut Budget) -> Result<Self> {
        let invalid = || Error::invalid_format("invalid Lisa file map");
        let Some(Wrapped::Direct(map)) = image::recognise(bytes) else {
            return Err(Error::unsupported("editing compressed Lisa disk images"));
        };
        let offset = |s: &[u8]| s.as_ptr() as usize - bytes.as_ptr() as usize;
        let first_tag = map.raw_tag(0).ok_or_else(invalid)?;
        let dc42 = if bytes.len() >= 84
            && bytes[82..84] == [1, 0]
            && be32(bytes, 64) as u64 == map.block_count() as u64 * 512
            && 84u64 + u64::from(be32(bytes, 64)) + u64::from(be32(bytes, 68)) == bytes.len() as u64
        {
            Some((
                be32(bytes, 64) as usize,
                be32(bytes, 68) as usize,
                first_tag.len(),
            ))
        } else {
            None
        };
        let mut walk = Walk::new(&map, OutputBudget::for_input(bytes.len(), 1))?;
        if (1..=32).contains(&walk.page(0).ok_or_else(invalid)?[0x2e]) {
            return Err(Error::unsupported("password-protected Lisa volume"));
        }
        let (entries, dirs) = if walk.mddf.version == VERSION_3 {
            walk.tree_catalog()
        } else {
            (walk.flat_catalog(), Directories::default())
        };
        if walk.damage_count != 0 || walk.exhausted {
            return Err(Error::invalid_format("damaged Lisa catalog"));
        }
        budget.check_members(entries.len())?;
        let mut records = Vec::new();
        let mut owned = HashSet::new();
        for entry in entries {
            let path = entry_path(&entry, &dirs);
            budget.charge(1, path.len(), 0)?;
            let (leader, size) = walk.slist_entry(entry.file).ok_or_else(invalid)?;
            let leader = u32::try_from(leader).map_err(|_| invalid())?;
            let size = usize::try_from(size).map_err(|_| invalid())?;
            if !walk.owns(leader, -i32::from(entry.file))
                || entry.size.is_some_and(|s| s as usize != size)
            {
                return Err(Error::invalid_format("Lisa leader or size mismatch"));
            }
            let hint = walk.page(leader).ok_or_else(invalid)?;
            let editable = !entry.name.contains(&b'/')
                && hint[0x46..=0x49] == [0; 4]
                && hint[0x4c] == 0
                && hint[0x62] == 0
                && !path.contains(char::REPLACEMENT_CHARACTER);
            let mut pages = Vec::new();
            if size > 0 {
                let needed = u32::try_from(size.div_ceil(512)).map_err(|_| invalid())?;
                let (extents, covered) = walk
                    .file_extents(entry.file, leader, needed, &mut 0)
                    .map_err(Error::invalid_format)?;
                if covered < needed {
                    return Err(Error::invalid_format("incomplete Lisa file"));
                }
                budget.charge(0, 0, u64::from(needed) * std::mem::size_of::<Page>() as u64)?;
                pages.reserve_exact(needed as usize);
                for page in extents
                    .iter()
                    .flat_map(|&(start, count)| start..start + count)
                    .take(needed as usize)
                {
                    let block = walk.block_of(page).ok_or_else(invalid)?;
                    if !owned.insert(block) || !walk.owns(page, i32::from(entry.file)) {
                        return Err(Error::invalid_format("Lisa data block ownership mismatch"));
                    }
                    let data = map.block(block).ok_or_else(invalid)?;
                    let tag = map.raw_tag(block).ok_or_else(invalid)?;
                    let checksum = if tag.len() == 20 && tag[6] & 0x80 != 0 {
                        if data.iter().chain(tag).fold(0, |a, b| a ^ b) != 0 {
                            return Err(Error::invalid_format("Lisa tag checksum mismatch"));
                        }
                        Some(offset(tag) + 11)
                    } else {
                        None
                    };
                    pages.push(Page {
                        offset: offset(data),
                        checksum,
                    });
                }
            }
            records.push(Record {
                path,
                size,
                pages,
                editable,
            });
        }
        Ok(Self { records, dc42 })
    }
}

impl ArchiveEditor for LisaEditor {
    fn members(&self) -> Box<dyn Iterator<Item = MemberName<'_>> + '_> {
        Box::new(self.records.iter().map(|r| MemberName {
            path: &r.path,
            alternate: None,
            directory: false,
            lossless: !r.path.contains(char::REPLACEMENT_CHARACTER),
        }))
    }
    fn key(&self, name: &str) -> String {
        name.to_lowercase()
    }
    fn validate_add(&self, _: &str) -> Result<()> {
        Err(Error::unsupported("allocating Lisa files"))
    }
    fn can_replace(&self, i: usize) -> Result<()> {
        if self.records[i].editable {
            Ok(())
        } else {
            Err(Error::unsupported("protected Lisa file"))
        }
    }
    fn validate_size(&self, i: usize, size: usize) -> Result<()> {
        if self.records[i].size == size {
            Ok(())
        } else {
            Err(Error::unsupported("Lisa replacement must retain its size"))
        }
    }
    fn member(&self, bytes: &[u8], i: usize, limit: u64) -> Result<MemberData> {
        let r = &self.records[i];
        if let Some(p) = r.pages.first() {
            if r.pages.len() == 1 {
                return Ok(MemberData::Range(p.offset..p.offset + r.size));
            }
        }
        if r.size as u64 > limit {
            return Err(limit_error("Lisa file bytes"));
        }
        let mut out = Vec::with_capacity(r.size);
        for p in &r.pages {
            let n = (r.size - out.len()).min(512);
            out.extend_from_slice(&bytes[p.offset..p.offset + n]);
        }
        Ok(MemberData::Owned(out))
    }
    fn write(
        &self,
        bytes: &[u8],
        changes: &BTreeMap<usize, Payload<'_>>,
        _: &[(String, Vec<u8>)],
        _deleted: &std::collections::BTreeSet<usize>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let mut staged = tempfile::tempfile()?;
        staged.write_all(bytes)?;
        for (&i, data) in changes {
            self.validate_size(i, data.len())?;
            for (j, page) in self.records[i].pages.iter().enumerate() {
                let at = j * 512;
                let take = 512.min(data.len() - at);
                let mut block = [0; 512];
                block.copy_from_slice(&bytes[page.offset..page.offset + 512]);
                data.part(at..at + take).write_to(&mut &mut block[..take])?;
                staged.seek(SeekFrom::Start(page.offset as u64))?;
                staged.write_all(&block[..take])?;
                if let Some(tag) = page.checksum {
                    let delta = block[..take]
                        .iter()
                        .chain(&bytes[page.offset..page.offset + take])
                        .fold(0, |a, b| a ^ b);
                    staged.seek(SeekFrom::Start(tag as u64))?;
                    staged.write_all(&[bytes[tag] ^ delta])?;
                }
            }
        }
        if let Some((data_len, tag_len, tag_size)) = self.dc42 {
            for (field, start, n) in [
                (72, 84, data_len),
                (76, 84 + data_len + tag_size, tag_len - tag_size),
            ] {
                staged.seek(SeekFrom::Start(start as u64))?;
                let mut checksum = 0u32;
                let mut buf = [0; 16384];
                let mut left = n;
                while left > 0 {
                    let used = left.min(buf.len());
                    staged.read_exact(&mut buf[..used])?;
                    for w in buf[..used].chunks_exact(2) {
                        checksum = checksum
                            .wrapping_add(u32::from(u16::from_be_bytes([w[0], w[1]])))
                            .rotate_right(1);
                    }
                    left -= used;
                }
                staged.seek(SeekFrom::Start(field))?;
                staged.write_all(&checksum.to_be_bytes())?;
            }
        }
        staged.rewind()?;
        io::copy(&mut staged, out)?;
        Ok(())
    }
}
