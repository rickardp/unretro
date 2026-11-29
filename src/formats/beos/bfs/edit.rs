use super::*;
use crate::edit::{
    budget::Budget,
    fs_image::{Claims, FsEditor},
};
use std::collections::HashSet;
use std::ops::Range;
fn bad() -> Error {
    Error::invalid_format("inconsistent BFS allocations or directory")
}
fn claim_run(v: &Volume<'_>, claims: &mut Claims, raw: &[u8], level: u8) -> Result<()> {
    if is_zero_run(raw) {
        return Ok(());
    }
    let (first, len) = v.run_blocks(raw).ok_or_else(bad)?;
    claims.claim(first as usize, len as usize)?;
    if level > 0 {
        let bytes = v.run_bytes(raw).ok_or_else(bad)?;
        for item in bytes.chunks_exact(8) {
            if is_zero_run(item) {
                break;
            }
            claim_run(v, claims, item, level - 1)?;
        }
    }
    Ok(())
}

fn writable(v: &Volume<'_>, ino: &[u8], key: &[u8]) -> Option<Range<usize>> {
    let order = v.order;
    if order.u32(ino, 20) & 0o6000 != 0 || !is_zero_run(&ino[52..60]) {
        return None;
    }
    // A name item alone has no content-dependent attributes. Additional attributes are copy-only.
    let small = ino.get(232..)?;
    let len = usize::from(order.u16(small, 6));
    if order.u32(small, 0) != 0x43535452
        || order.u16(small, 4) != 1
        || small[8] != 0x13
        || small.get(12..12 + len)? != key
    {
        return None;
    }
    if small.get(13 + len..19 + len)? != [0; 6] {
        return None;
    }
    let size = v.stream_size(ino).ok()?;
    if size == 0 {
        return Some(0..0);
    }
    let mut extent: Option<Range<usize>> = None;
    v.walk_stream(ino, size, &mut |piece| {
        let start = piece.as_ptr() as usize - v.data.as_ptr() as usize;
        match &mut extent {
            None => extent = Some(start..start + piece.len()),
            Some(r) if r.end == start => r.end += piece.len(),
            _ => return Err("non-contiguous"),
        };
        Ok(())
    })
    .ok()?;
    extent
}

pub(crate) fn open(data: &[u8], budget: &mut Budget) -> Result<FsEditor> {
    let (position, v) = SUPERBLOCK_POSITIONS
        .into_iter()
        .find_map(|p| Volume::at(data, p).map(|v| (p, v)))
        .ok_or_else(bad)?;
    let sb = &data[position..position + SUPERBLOCK_LEN];
    if !matches!(v.order, Order::Little)
        || v.block_size * 8 * u64::from(v.order.u32(sb, OFF_SB_BLOCKS_PER_AG)) != 1u64 << v.ag_shift
        || v.order.u32(sb, OFF_SB_FLAGS) != SB_CLEAN
        || sb[96..104] != sb[104..112]
        || v.num_blocks.checked_mul(v.block_size) != Some(data.len() as u64)
    {
        return Err(Error::unsupported(
            "BFS requires a complete clean volume with an empty journal",
        ));
    }
    let bs = v.block_size as usize;
    let num = v.num_blocks as usize;
    let mut claims = Claims::new(num);
    let bitmap_blocks = (v.num_ags as usize)
        .checked_mul(v.order.u32(sb, OFF_SB_BLOCKS_PER_AG) as usize)
        .filter(|&n| n < num)
        .ok_or_else(bad)?;
    claims.claim(0, 1 + bitmap_blocks)?;
    let bitmap = data.get(bs..(1 + bitmap_blocks) * bs).ok_or_else(bad)?;
    if bitmap.len() < num.div_ceil(8) {
        return Err(bad());
    }
    claim_run(&v, &mut claims, &sb[88..96], 0)?;
    let allocated = |i: usize| bitmap[i / 8] & (1 << (i % 8)) != 0;
    for i in 1..num {
        if !allocated(i) {
            continue;
        }
        let Some(inode) = v.inode(i as u64) else {
            continue;
        };
        claims.claim(i, 1)?;
        let mode = v.order.u32(inode, OFF_INODE_MODE);
        let flags = v.order.u32(inode, OFF_INODE_FLAGS);
        if kind_of(mode) == Kind::Unlisted && flags & 0x40 == 0 {
            continue;
        }
        for entry in inode[72..168].chunks_exact(8) {
            if is_zero_run(entry) {
                break;
            }
            claim_run(&v, &mut claims, entry, 0)?;
        }
        claim_run(&v, &mut claims, &inode[176..184], 1)?;
        claim_run(&v, &mut claims, &inode[192..200], 2)?;
    }
    let mut used = 0u64;
    for i in 0..num {
        used += u64::from(allocated(i));
        if allocated(i) != claims.owns(i) {
            return Err(bad());
        }
    }
    if used != v.order.u64(sb, 56) {
        return Err(bad());
    }
    let mut editor = FsEditor::new();
    let mut pending = vec![(v.root, String::new(), 0u32)];
    let mut visited = HashSet::from([v.root]);
    while let Some((number, parent, depth)) = pending.pop() {
        let inode = v.inode(number).ok_or_else(bad)?;
        let size = v.stream_size(inode).map_err(|_| bad())?;
        let mut offset = 0;
        let mut pieces = Vec::new();
        v.walk_stream(inode, size, &mut |s| {
            pieces.push((offset, s));
            offset += s.len() as u64;
            Ok(())
        })
        .map_err(|_| bad())?;
        let tree = TreeFile::open(v.order, pieces, size).map_err(|_| bad())?;
        let mut result = Ok(());
        tree.enumerate(&mut |item| {
            result = (|| {
                let Item::Entry(key, child) = item else {
                    return Err(bad());
                };
                if matches!(key, b"." | b"..") {
                    return Ok(());
                }
                if key.is_empty()
                    || key.len() > MAX_NAME_LEN
                    || key.contains(&0)
                    || key.contains(&b'/')
                    || !visited.insert(child)
                {
                    return Err(bad());
                }
                let node = v.inode(child).ok_or_else(bad)?;
                if v.run_blocks(&node[44..52]) != Some((number, 1)) {
                    return Err(bad());
                }
                let path = join_path(&parent, key);
                let kind = kind_of(v.order.u32(node, OFF_INODE_MODE));
                let dir = kind == Kind::Directory;
                if dir {
                    if depth >= MAX_DIR_DEPTH {
                        return Err(bad());
                    }
                    pending.push((child, path.clone(), depth + 1));
                }
                let extent = if kind == Kind::File {
                    writable(&v, node, key)
                } else {
                    None
                };
                editor.push(path, extent, dir, budget)
            })();
            result.is_ok()
        });
        result?;
    }
    Ok(editor)
}
