use super::*;
use crate::edit::{
    budget::Budget,
    fs_image::{Claims, FsEditor},
};
use std::collections::{HashMap, HashSet};
use std::ops::Range;

fn bad() -> Error {
    Error::invalid_format("inconsistent UFS1 allocation or directory")
}
struct Group<'a> {
    used: &'a [u8],
    free: &'a [u8],
}
fn bit(map: &[u8], idx: usize) -> bool {
    map[idx / 8] & (1 << (idx % 8)) != 0
}
struct Layout<'a> {
    v: Volume<'a>,
    claims: Claims,
    groups: Vec<Group<'a>>,
}
impl Layout<'_> {
    fn claim(&mut self, address: i32, frags: u64) -> Result<()> {
        let n = usize::try_from(address).map_err(|_| bad())?;
        self.claims.claim(n, frags as usize)?;
        for f in n..n + frags as usize {
            let group = &self.groups[f / self.v.fragments_per_group as usize];
            if bit(group.free, f % self.v.fragments_per_group as usize) {
                return Err(bad());
            }
        }
        Ok(())
    }
    fn indirect(&mut self, address: i32, level: u8) -> Result<()> {
        if address == 0 {
            return Ok(());
        }
        self.claim(address, self.v.frag)?;
        let table = self
            .v
            .bytes_at(address, self.v.block as usize)
            .ok_or_else(bad)?;
        for at in (0..table.len()).step_by(4) {
            let child = self.v.order.i32(table, at);
            if child == 0 {
                continue;
            }
            if level == 1 {
                self.claim(child, self.v.frag)?;
            } else {
                self.indirect(child, level - 1)?;
            }
        }
        Ok(())
    }
    fn inode_used(&self, n: u32) -> bool {
        let n = u64::from(n);
        n < self.v.inode_count
            && bit(
                self.groups[(n / self.v.inodes_per_group) as usize].used,
                (n % self.v.inodes_per_group) as usize,
            )
    }
    fn file_range(&self, inode: &Inode) -> Option<Range<usize>> {
        if inode.size == 0 {
            return Some(0..0);
        }
        if inode.size > self.v.data.len() as u64 {
            return None;
        }
        let mut extent: Option<Range<usize>> = None;
        for i in 0..self.v.block_count(inode) {
            let (addr, _) = self.v.map(inode, i).ok()?;
            if addr <= 0 {
                return None;
            }
            let start = addr as usize * self.v.fragment as usize;
            let count = (inode.size - i * self.v.block).min(self.v.block) as usize;
            match &mut extent {
                None => extent = Some(start..start + count),
                Some(r) if r.end == start => r.end += count,
                _ => return None,
            }
        }
        extent
    }
}

pub(crate) fn open(data: &[u8], budget: &mut Budget) -> Result<FsEditor> {
    let v = Volume::open(data).ok_or_else(bad)?;
    let sb = &data[SUPERBLOCK_OFFSET..SUPERBLOCK_OFFSET + SUPERBLOCK_SIZE];
    if !v.new_directories
        || v.cgoffset != 0
        || u64::from(v.order.u32(sb, SB_DBLKNO)) * v.fragment < (SUPERBLOCK_OFFSET + 8192) as u64
        || sb[208..211] != [0, 1, 0]
        || !matches!(sb[211], 0 | 0x80)
        || v.order.u32(sb, 1312) != 0
        || v.size * v.fragment != data.len() as u64
    {
        return Err(Error::unsupported(
            "UFS1 requires a complete clean non-journaled 4.4BSD volume",
        ));
    }
    let mut claims = Claims::new(v.size as usize);
    let mut groups = Vec::new();
    let ng = v.order.u32(sb, SB_NCG) as u64;
    let dmin = v.order.u32(sb, SB_DBLKNO) as u64;
    for cg in 0..ng {
        let base = cg * v.fragments_per_group;
        let meta = if cg == 0 {
            0
        } else {
            v.order.u32(sb, SB_SBLKNO) as u64
        };
        claims.claim((base + meta) as usize, (dmin - meta) as usize)?;
        let at = (base + v.order.u32(sb, SB_CBLKNO) as u64) * v.fragment;
        let table = data
            .get(at as usize..)
            .and_then(|s| s.get(..v.block as usize))
            .ok_or_else(bad)?;
        if v.order.u32(table, 4) != 0x90255 || u64::from(v.order.u32(table, 12)) != cg {
            return Err(bad());
        }
        let used = v.order.u32(table, 92) as usize;
        let free = v.order.u32(table, 96) as usize;
        let in_bytes = v.inodes_per_group.div_ceil(8) as usize;
        let frag_bytes = v.fragments_per_group.min(v.size - base).div_ceil(8) as usize;
        if used < 100 || used.checked_add(in_bytes).is_none_or(|end| end > free) {
            return Err(bad());
        }
        groups.push(Group {
            used: table
                .get(used..)
                .and_then(|s| s.get(..in_bytes))
                .ok_or_else(bad)?,
            free: table
                .get(free..)
                .and_then(|s| s.get(..frag_bytes))
                .ok_or_else(bad)?,
        });
    }
    claims.claim(
        v.order.u32(sb, 152) as usize,
        u64::from(v.order.u32(sb, 156)).div_ceil(v.fragment) as usize,
    )?;
    let mut layout = Layout { v, claims, groups };
    let mut ranges = HashMap::new();
    if !layout.inode_used(ROOT_INODE) {
        return Err(bad());
    }
    for n in ROOT_INODE..layout.v.inode_count as u32 {
        if !layout.inode_used(n) {
            continue;
        }
        let inode = layout.v.inode(n).ok_or_else(bad)?;
        let kind = inode.mode & S_IFMT;
        if matches!(kind, S_IFIFO | S_IFCHR | S_IFBLK | S_IFSOCK | S_IFWHT) {
            continue;
        }
        if kind == S_IFLNK
            && inode.size < u64::from(layout.v.order.u32(sb, SB_MAXSYMLINKLEN))
            && inode.size <= 60
        {
            continue;
        }
        if !matches!(kind, S_IFREG | S_IFLNK | S_IFDIR) {
            return Err(bad());
        }
        for (i, &address) in inode.direct.iter().enumerate() {
            if address == 0 {
                continue;
            }
            let remain = inode
                .size
                .checked_sub(i as u64 * layout.v.block)
                .filter(|&r| r > 0)
                .ok_or_else(bad)?;
            let frags = remain.min(layout.v.block).div_ceil(layout.v.fragment);
            layout.claim(address, frags)?;
        }
        for (i, &addr) in inode.indirect.iter().enumerate() {
            layout.indirect(addr, i as u8 + 1)?;
        }
        let at = layout.v.inode_offset(n).ok_or_else(bad)? as usize;
        if kind == S_IFREG
            && inode.mode & 0o6000 == 0
            && layout.v.order.u16(data, at + 2) == 1
            && layout.v.order.u32(data, at + 100) == 0
        {
            if let Some(r) = layout.file_range(&inode) {
                budget.check_members(ranges.len() + 1)?;
                ranges.insert(n, r);
            }
        }
    }
    let mut editor = FsEditor::new();
    let mut pending = vec![(ROOT_INODE, String::new(), 0)];
    let mut dirs = HashSet::from([ROOT_INODE]);
    let mut seen = HashSet::new();
    while let Some((n, parent, depth)) = pending.pop() {
        let dir = layout.v.inode(n).ok_or_else(bad)?;
        if dir.size > data.len() as u64 || dir.size % 512 != 0 {
            return Err(bad());
        }
        for i in 0..layout.v.block_count(&dir) {
            let (addr, _) = layout.v.map(&dir, i).map_err(|_| bad())?;
            let len = (dir.size - i * layout.v.block).min(layout.v.block) as usize;
            let b = layout.v.bytes_at(addr, len).ok_or_else(bad)?;
            let mut at = 0;
            while at < len {
                let head = b.get(at..).filter(|b| b.len() >= 8).ok_or_else(bad)?;
                let span = usize::from(layout.v.order.u16(head, 4));
                if span < MIN_RECORD || span % 4 != 0 || span > 512 - at % 512 {
                    return Err(bad());
                }
                let rec = head.get(..span).ok_or_else(bad)?;
                at += span;
                let num = layout.v.order.u32(rec, 0);
                if num == 0 {
                    continue;
                }
                let nl = layout.v.name_len(rec);
                let name = rec
                    .get(8..8 + nl)
                    .filter(|n| !n.is_empty() && !n.contains(&0) && !n.contains(&b'/'))
                    .ok_or_else(bad)?;
                if rec.get(8 + nl) != Some(&0) || !layout.inode_used(num) {
                    return Err(bad());
                }
                if matches!(name, b"." | b"..") {
                    continue;
                }
                let path = join_path(&parent, &String::from_utf8_lossy(name));
                let kind = layout.v.inode(num).ok_or_else(bad)?.mode & S_IFMT;
                let is_dir = kind == S_IFDIR;
                if is_dir {
                    if !dirs.insert(num) || depth >= MAX_DIR_DEPTH {
                        return Err(bad());
                    }
                    pending.push((num, path.clone(), depth + 1));
                }
                if ranges.contains_key(&num) && !seen.insert(num) {
                    return Err(bad());
                }
                editor.push(path, ranges.get(&num).cloned(), is_dir, budget)?;
            }
        }
    }
    Ok(editor)
}
