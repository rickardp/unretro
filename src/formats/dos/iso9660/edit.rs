use super::{Layout, Record, SECTOR_SIZE, plain_name};
use crate::{
    Error, Result,
    edit::{
        budget::Budget,
        fs_image::{Claims, FsEditor},
    },
};
use std::collections::{BTreeMap, BTreeSet};
fn bad() -> Error {
    Error::unsupported("expected a plain cooked single-volume ISO 9660 filesystem")
}
fn u32_at(b: &[u8], p: usize, be: bool) -> u32 {
    let v = b[p..p + 4].try_into().unwrap();
    if be {
        u32::from_be_bytes(v)
    } else {
        u32::from_le_bytes(v)
    }
}
fn u16_at(b: &[u8], p: usize, be: bool) -> u16 {
    let v = b[p..p + 2].try_into().unwrap();
    if be {
        u16::from_be_bytes(v)
    } else {
        u16::from_le_bytes(v)
    }
}
fn both32(b: &[u8], p: usize) -> Result<usize> {
    let v = u32_at(b, p, false);
    if u32_at(b, p + 4, true) != v {
        return Err(bad());
    }
    Ok(v as usize)
}
fn both16(b: &[u8], p: usize) -> Result<u16> {
    let v = u16_at(b, p, false);
    if u16_at(b, p + 2, true) != v {
        return Err(bad());
    }
    Ok(v)
}
struct Tree<'a, 'b> {
    bytes: &'a [u8],
    budget: &'b mut Budget,
    claims: Claims,
    editor: FsEditor,
    dirs: BTreeMap<usize, (usize, &'a [u8])>,
}
pub(crate) fn open(bytes: &[u8], budget: &mut Budget) -> Result<FsEditor> {
    let n = bytes.len() / SECTOR_SIZE;
    if n < 18 || bytes.len() % SECTOR_SIZE != 0 || bytes[..16 * SECTOR_SIZE].iter().any(|b| *b != 0)
    {
        return Err(bad());
    }
    let pvd = &bytes[16 * SECTOR_SIZE..17 * SECTOR_SIZE];
    if &pvd[..7] != b"\x01CD001\x01"
        || &bytes[17 * SECTOR_SIZE..17 * SECTOR_SIZE + 7] != b"\xffCD001\x01"
        || both32(pvd, 80)? != n
        || both16(pvd, 120)? != 1
        || both16(pvd, 124)? != 1
        || both16(pvd, 128)? != 2048
        || pvd[881] != 1
        || pvd[883..1395].iter().any(|b| *b != 0 && *b != b' ')
    {
        return Err(bad());
    }
    if super::super::udf::is_udf_image(bytes) {
        return Err(bad());
    }
    let mut tree = Tree {
        bytes,
        budget,
        editor: FsEditor::new(),
        claims: Claims::new(n),
        dirs: BTreeMap::new(),
    };
    tree.claims.claim(0, 18)?;
    let root = &pvd[156..190];
    let rr = record(root)?;
    if rr.name != [0] || !rr.is_dir() {
        return Err(bad());
    }
    tree.dirs
        .insert(rr.block as usize, (rr.block as usize, &root[33..34]));
    tree.walk(
        "",
        rr.block as usize,
        rr.size as usize,
        rr.block as usize,
        rr.size as usize,
        0,
    )?;
    let s = both32(pvd, 132)?;
    if s == 0 {
        return Err(bad());
    }
    for (p, be, required) in [
        (140, false, true),
        (144, false, false),
        (148, true, true),
        (152, true, false),
    ] {
        let lba = u32_at(pvd, p, be) as usize;
        if lba == 0 && !required {
            continue;
        }
        tree.claims.claim(lba, s.div_ceil(SECTOR_SIZE))?;
        let table = &bytes[lba * SECTOR_SIZE..lba * SECTOR_SIZE + s];
        let mut pos = 0;
        let mut entries = Vec::new();
        let mut seen = BTreeSet::new();
        while pos < table.len() {
            let h = table.get(pos..pos + 8).ok_or_else(bad)?;
            let name_len = h[0] as usize;
            if name_len == 0 || h[1] != 0 {
                return Err(bad());
            }
            let name = table.get(pos + 8..pos + 8 + name_len).ok_or_else(bad)?;
            let block = u32_at(h, 2, be) as usize;
            let parent = u16_at(h, 6, be) as usize;
            let from = if entries.is_empty() && parent == 1 && name == [0] {
                block
            } else {
                *entries
                    .get(parent.checked_sub(1).ok_or_else(bad)?)
                    .ok_or_else(bad)?
            };
            if tree.dirs.get(&block) != Some(&(from, name)) || !seen.insert(block) {
                return Err(bad());
            }
            entries.push(block);
            pos += 8 + name_len.next_multiple_of(2);
        }
        if pos != s || entries.len() != tree.dirs.len() {
            return Err(bad());
        }
    }
    for (i, block) in bytes.chunks_exact(SECTOR_SIZE).enumerate() {
        if !tree.claims.owns(i) && block.iter().any(|&b| b != 0) {
            return Err(bad());
        }
    }
    Ok(tree.editor)
}
fn record(b: &[u8]) -> Result<Record<'_>> {
    let r = Record::parse(b, Layout::Iso).ok_or_else(bad)?;
    both32(b, 2)?;
    both32(b, 10)?;
    if usize::from(b[0]) != b.len()
        || b[1] != 0
        || both16(b, 28)? != 1
        || !matches!(r.flags, 0 | 2)
        || r.interleaved
        || !r.system_use.is_empty()
    {
        return Err(bad());
    }
    Ok(r)
}
impl Tree<'_, '_> {
    fn walk(
        &mut self,
        path: &str,
        at: usize,
        size: usize,
        parent: usize,
        parent_size: usize,
        depth: u32,
    ) -> Result<()> {
        if depth >= super::MAX_DIR_DEPTH || size == 0 || size % SECTOR_SIZE != 0 {
            return Err(bad());
        }
        self.claims.claim(at, size / SECTOR_SIZE)?;
        let page = &self.bytes[at * SECTOR_SIZE..at * SECTOR_SIZE + size];
        let mut index = 0;
        let mut names = BTreeSet::new();
        for sector in page.chunks_exact(SECTOR_SIZE) {
            let mut row = sector;
            while !row.is_empty() {
                let len = usize::from(row[0]);
                if len == 0 {
                    if row.iter().any(|b| *b != 0) {
                        return Err(bad());
                    }
                    break;
                }
                let r = record(row.get(..len).ok_or_else(bad)?)?;
                row = &row[len..];
                let block = r.block as usize;
                let length = r.size as usize;
                if index < 2 {
                    let expected = if index == 0 {
                        (at, size)
                    } else {
                        (parent, parent_size)
                    };
                    if !r.is_dir() || r.name != [index] || (block, length) != expected {
                        return Err(bad());
                    }
                    index += 1;
                    continue;
                }
                if r.name.is_empty()
                    || !r
                        .name
                        .iter()
                        .all(|b| b.is_ascii_alphanumeric() || b"_.;".contains(b))
                {
                    return Err(bad());
                }
                let name = plain_name(r.name);
                if name.is_empty() || name == "." || name == ".." || !names.insert(name.clone()) {
                    return Err(bad());
                }
                let full = if path.is_empty() {
                    name
                } else {
                    format!("{path}/{name}")
                };
                if r.is_dir() {
                    self.editor.push(full.clone(), None, true, self.budget)?;
                    self.dirs.insert(block, (at, r.name));
                    self.walk(&full, block, length, at, size, depth + 1)?;
                } else {
                    self.claims.claim(block, length.div_ceil(SECTOR_SIZE))?;
                    let off = block * SECTOR_SIZE;
                    self.editor
                        .push(full, Some(off..off + length), false, self.budget)?;
                }
            }
        }
        if index < 2 {
            return Err(bad());
        }
        Ok(())
    }
}
