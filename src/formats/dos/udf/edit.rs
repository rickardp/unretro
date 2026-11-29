use super::*;
use crate::edit::{
    budget::Budget,
    fs_image::{Claims, FsEditor},
};
use std::collections::HashSet;

const BLOCK: usize = 2048;
fn bad() -> Error {
    Error::unsupported(
        "expected a closed single-view UDF optical volume with one physical partition and directly recorded files",
    )
}
fn sector(bytes: &[u8], n: u32) -> Result<&[u8]> {
    let at = (n as usize).checked_mul(BLOCK).ok_or_else(bad)?;
    bytes.get(at..).and_then(|r| r.get(..BLOCK)).ok_or_else(bad)
}
fn descriptor(b: &[u8], id: u16, location: u32) -> Result<()> {
    let t = Tag::parse(b)
        .filter(|t| t.id == id && t.location == location && t.covers(b))
        .ok_or_else(bad)?;
    let minimum = match id {
        1 | 2 | 4 | 5 | TAG_FILE_SET => 496,
        TAG_LOGICAL_VOLUME => 430,
        7 | 262 => 8,
        9 => 64,
        TAG_TERMINATOR => 0,
        TAG_FILE_ENTRY => 160,
        _ => return Err(bad()),
    };
    if t.crc_len < minimum {
        return Err(bad());
    }
    Ok(())
}

pub(crate) fn open(bytes: &[u8], budget: &mut Budget) -> Result<FsEditor> {
    let n = u32::try_from(bytes.len() / BLOCK).map_err(|_| bad())?;
    if n < 514 || bytes.len() % BLOCK != 0 || bytes[..16 * BLOCK].iter().any(|b| *b != 0) {
        return Err(bad());
    }
    for (at, name) in [(16, b"BEA01"), (17, b"NSR02"), (18, b"TEA01")] {
        if &sector(bytes, at)?[1..6] != name {
            return Err(bad());
        }
    }
    let anchor = sector(bytes, 256)?;
    descriptor(anchor, TAG_ANCHOR, 256)?;
    let mut copies = 0;
    for at in [n - 257, n - 1] {
        let a = sector(bytes, at)?;
        if le16(a, 0) == TAG_ANCHOR {
            descriptor(a, TAG_ANCHOR, at)?;
            if a[16..32] != anchor[16..32] {
                return Err(bad());
            }
            copies += 1;
        }
    }
    if copies == 0 {
        return Err(bad());
    }
    let main = le32(anchor, 20);
    let reserve = le32(anchor, 28);
    let len = le32(anchor, 16);
    if len != le32(anchor, 24)
        || len % BLOCK as u32 != 0
        || len < 6 * BLOCK as u32
        || len > MAX_VDS_DESCRIPTORS as u32 * BLOCK as u32
    {
        return Err(bad());
    }
    let blocks = len / BLOCK as u32;
    let mut controls = Claims::new(n as usize);
    for (at, count) in [(0, 19), (256, 1), (main, blocks), (reserve, blocks)] {
        controls.claim(at as usize, count as usize)?;
    }
    for at in [n - 257, n - 1] {
        if le16(sector(bytes, at)?, 0) == TAG_ANCHOR {
            controls.claim(at as usize, 1)?;
        }
    }
    let mut pd = None;
    let mut lvd = None;
    let mut finished = false;
    for i in 0..blocks {
        let a = sector(bytes, main + i)?;
        let b = sector(bytes, reserve + i)?;
        let id = le16(a, 0);
        if finished {
            if a.iter().chain(b).any(|b| *b != 0) {
                return Err(bad());
            }
            continue;
        }
        if !matches!(id, 1 | 4 | 5 | 6 | 7 | 8) {
            return Err(bad());
        }
        descriptor(a, id, main + i)?;
        descriptor(b, id, reserve + i)?;
        if a[16..] != b[16..] {
            return Err(bad());
        }
        if id == TAG_PARTITION && pd.replace(a).is_some() {
            return Err(bad());
        }
        if id == TAG_LOGICAL_VOLUME && lvd.replace(a).is_some() {
            return Err(bad());
        }
        finished = id == TAG_TERMINATOR;
    }
    let p = pd.ok_or_else(bad)?;
    let lv = lvd.ok_or_else(bad)?;
    if !finished
        || le32(p, 184) != 1
        || p[56..184].iter().any(|b| *b != 0)
        || le32(lv, 212) != BLOCK as u32
        || le32(lv, 264) != 6
        || le32(lv, 268) != 1
        || lv[440..442] != [1, 6]
        || le16(lv, 444) != le16(p, 22)
        || le32(lv, 248) != BLOCK as u32
        || le16(lv, 256) != 0
        || le32(lv, 432) != 2 * BLOCK as u32
    {
        return Err(bad());
    }
    let integrity = le32(lv, 436);
    controls.claim(integrity as usize, 2)?;
    let iv = sector(bytes, integrity)?;
    descriptor(iv, 9, integrity)?;
    descriptor(sector(bytes, integrity + 1)?, TAG_TERMINATOR, integrity + 1)?;
    if le32(iv, 28) != 1 || le32(iv, 32) != 0 {
        return Err(bad());
    }
    let start = le32(p, 188);
    let span = le32(p, 192);
    controls.claim(start as usize, span as usize)?;
    if span == 0 {
        return Err(bad());
    }
    for (i, block) in bytes.chunks_exact(BLOCK).enumerate() {
        if !controls.owns(i) && block.iter().any(|&b| b != 0) {
            return Err(bad());
        }
    }
    let begin = start as usize * BLOCK;
    let mut scan = Index {
        partition: &bytes[begin..begin + span as usize * BLOCK],
        begin,
        budget,
        editor: FsEditor::new(),
        used: Claims::new(span as usize),
    };
    let fsd = le32(lv, 252);
    scan.used.claim(fsd as usize, 2)?;
    let f = sector(scan.partition, fsd)?;
    descriptor(f, TAG_FILE_SET, fsd)?;
    descriptor(sector(scan.partition, fsd + 1)?, TAG_TERMINATOR, fsd + 1)?;
    if le32(f, 400) != BLOCK as u32 || le16(f, 408) != 0 || le32(f, 448) != 0 || le32(f, 464) != 0 {
        return Err(bad());
    }
    let root = le32(f, 404);
    scan.file(root, root, "", true, 0)?;
    for i in 0..span {
        if !scan.used.owns(i as usize) && sector(scan.partition, i)?.iter().any(|b| *b != 0) {
            return Err(bad());
        }
    }
    Ok(scan.editor)
}

struct Index<'a, 'b> {
    partition: &'a [u8],
    begin: usize,
    budget: &'b mut Budget,
    editor: FsEditor,
    used: Claims,
}
impl Index<'_, '_> {
    fn file(&mut self, id: u32, parent: u32, path: &str, dir: bool, depth: u32) -> Result<()> {
        if depth >= MAX_DIR_DEPTH {
            return Err(bad());
        }
        self.used.claim(id as usize, 1)?;
        let fe = sector(self.partition, id)?;
        descriptor(fe, TAG_FILE_ENTRY, id)?;
        if le16(fe, 20) != STRATEGY_DIRECT
            || le16(fe, 34) & 7 != 0
            || (dir && fe[27] != 4)
            || (!dir && !matches!(fe[27], 5 | 12))
            || fe[112..128].iter().any(|b| *b != 0)
        {
            return Err(bad());
        }
        let size = usize::try_from(le64(fe, 56)).map_err(|_| bad())?;
        let n = size.div_ceil(BLOCK);
        if le64(fe, 64) != n as u64 || le32(fe, 172) != 8 {
            return Err(bad());
        }
        let e = 176usize
            .checked_add(le32(fe, 168) as usize)
            .ok_or_else(bad)?;
        let ad = fe.get(e..).and_then(|b| b.get(..8)).ok_or_else(bad)?;
        if usize::from(le16(fe, 10)) + 16 < e + 8
            || le32(ad, 0) as usize != size
            || le32(ad, 0) > EXTENT_LEN_MASK
        {
            return Err(bad());
        }
        let data_lba = le32(ad, 4);
        self.used.claim(data_lba as usize, n)?;
        let at = data_lba as usize * BLOCK;
        let contents = &self.partition[at..at + size];
        let safe_attr = attributes(&fe[176..e], id);
        if !dir {
            let locked =
                fe[27] != 5 || le16(fe, 48) != 1 || le16(fe, 34) & !0x20 != 0 || !safe_attr;
            let extent = (!locked).then_some(self.begin + at..self.begin + at + size);
            return self
                .editor
                .push(path.to_owned(), extent, false, self.budget);
        }
        if !safe_attr || le16(fe, 34) & !0x20 != 0 {
            return Err(bad());
        }
        if !path.is_empty() {
            self.editor.push(path.to_owned(), None, true, self.budget)?;
        }
        let mut pos = 0;
        let mut has_parent = false;
        let mut names = HashSet::new();
        while pos < size {
            let rest = &contents[pos..];
            let len = fid_len(rest).ok_or_else(bad)?.next_multiple_of(4);
            let fid = rest.get(..len).ok_or_else(bad)?;
            if le32(fid, 12) != data_lba + u32::try_from(pos / BLOCK).map_err(|_| bad())?
                || usize::from(le16(fid, 10)) + 16 != len
                || le32(fid, 20) != BLOCK as u32
                || le16(fid, 28) != 0
                || le16(fid, 36) != 0
            {
                return Err(bad());
            }
            let child = le32(fid, 24);
            let flags = fid[18];
            let name_len = usize::from(fid[19]);
            pos += len;
            if flags == FID_DIRECTORY | FID_PARENT {
                if has_parent || child != parent || name_len != 0 {
                    return Err(bad());
                }
                has_parent = true;
                continue;
            }
            if flags & !FID_DIRECTORY != 0 || name_len == 0 {
                return Err(bad());
            }
            let raw = &fid[38..38 + name_len];
            let name = cs0(raw).ok_or_else(bad)?;
            if raw[0] == 16 && (raw.len() - 1) % 2 != 0
                || name == "."
                || name == ".."
                || name.contains(char::REPLACEMENT_CHARACTER)
                || crate::sanitize_path_component(&name) != name
                || !names.insert(name.clone())
            {
                return Err(bad());
            }
            let full = if path.is_empty() {
                name
            } else {
                format!("{path}/{name}")
            };
            self.file(child, id, &full, flags == FID_DIRECTORY, depth + 1)?;
        }
        if !has_parent {
            return Err(bad());
        }
        Ok(())
    }
}
fn attributes(area: &[u8], id: u32) -> bool {
    if area.is_empty() {
        return true;
    }
    if area.len() < 24 || descriptor(area, 262, id).is_err() {
        return false;
    }
    let mut pos = 24;
    while pos < area.len() {
        let Some(h) = area.get(pos..pos + 48) else {
            return false;
        };
        if le32(h, 0) != 2048
            || h[4] != 1
            || ![
                b"*UDF FreeEASpace".as_slice(),
                b"*UDF DVD CGMS Info",
                b"*UDF Mac VolumeInfo",
            ]
            .iter()
            .any(|s| entity_is(&h[16..48], s))
        {
            return false;
        }
        let size = le32(h, 8) as usize;
        if size < 48 || size > area.len() - pos {
            return false;
        }
        pos += size;
    }
    true
}
