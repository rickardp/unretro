use super::*;

struct File {
    id: usize,
    parent: usize,
    name: String,
    forks: [Option<Range<usize>>; 2],
    writable: bool,
    record: usize,
}
// Hard links to files and to directories. HFS Plus only.
const LINK_TYPES: &[[u8; 4]] = &[*b"hlnk", *b"fdrp"];
type Folder = (usize, String);

/// Walk the allocated leaf chain with strict record boundaries. Small trees have their node bitmap in the header.
fn leaves(tree: &[u8], mut visit: impl FnMut(&[u8]) -> Result<()>) -> Result<()> {
    if tree.len() < 64 || tree[8] != 1 {
        return Err(invalid());
    }
    let size = word(tree, 32);
    let total = long(tree, 36);
    if !(512..=32768).contains(&size)
        || !size.is_power_of_two()
        || total == 0
        || total > tree.len() / size
        || long(tree, 0) != 0
        || word(tree, 10) != 3
    {
        return Err(unsupported());
    }
    let header = &tree[..size];
    let bitmap = header
        .get(word(header, size - 6)..word(header, size - 8))
        .ok_or_else(invalid)?;
    if bitmap.len() < total.div_ceil(8) {
        return Err(unsupported());
    }
    let used = |i: usize| bitmap[i / 8] & (0x80 >> (i % 8)) != 0;
    if !used(0) {
        return Err(invalid());
    }
    let mut id = long(tree, 24);
    let mut prev = 0;
    let mut count = 0usize;
    let mut seen = HashSet::new();
    while id != 0 {
        if id >= total || !used(id) || !seen.insert(id) {
            return Err(invalid());
        }
        let node = &tree[id * size..(id + 1) * size];
        let n = word(node, 10);
        if node[8] != 255 || long(node, 4) != prev || n > size / 2 - 8 {
            return Err(invalid());
        }
        let table = size - (n + 1) * 2;
        for i in 0..n {
            let start = word(node, size - 2 * (i + 1));
            let end = word(node, size - 2 * (i + 2));
            if start < 14 || end > table || end <= start {
                return Err(invalid());
            }
            visit(&node[start..end])?;
        }
        count += n;
        prev = id;
        id = long(node, 0);
    }
    if count != long(tree, 20)
        || prev != long(tree, 28)
        || (1..total).any(|i| used(i) && tree[i * size + 8] == 255 && !seen.contains(&i))
    {
        return Err(invalid());
    }
    Ok(())
}

fn parts(row: &[u8], plus: bool) -> Result<(&[u8], &[u8])> {
    let off = if plus { 2 } else { 1 };
    if row.len() < off {
        return Err(invalid());
    }
    let n = if plus { word(row, 0) } else { row[0] as usize };
    let end = n + off;
    let key = row.get(off..end).ok_or_else(invalid)?;
    Ok((key, row.get(end.next_multiple_of(2)..).ok_or_else(invalid)?))
}
fn fork(
    a: &mut Allocation,
    bytes: &[u8],
    plus: bool,
    logical: usize,
    physical: Option<usize>,
) -> Result<Option<Range<usize>>> {
    let mut start = None;
    let mut end = None;
    let mut total = 0;
    let mut contiguous = true;
    let mut finished = false;
    for entry in bytes.chunks_exact(if plus { 8 } else { 4 }) {
        let (first, n) = if plus {
            (long(entry, 0), long(entry, 4))
        } else {
            (word(entry, 0), word(entry, 2))
        };
        if n == 0 {
            finished = true;
            continue;
        }
        if finished {
            return Err(invalid());
        }
        let r = a.claim(first, n)?;
        contiguous &= end.is_none_or(|e| e == r.start);
        start.get_or_insert(r.start);
        end = Some(r.end);
        total += r.len();
    }
    if logical > total || physical.is_some_and(|p| p != total) {
        return Err(unsupported());
    }
    Ok(start
        .filter(|_| contiguous && logical != 0)
        .map(|s| s..s + logical))
}
fn plus_fork(a: &mut Allocation, b: &[u8]) -> Result<Option<Range<usize>>> {
    let physical = long(b, 12).checked_mul(a.size).ok_or_else(invalid)?;
    fork(a, &b[16..80], true, big(b, 0)?, Some(physical))
}

pub(super) fn open(bytes: &[u8], h: &[u8], budget: &mut Budget) -> Result<FixedEditor> {
    let plus = &h[..2] != b"BD";
    let mut a;
    let cat;
    let bitmap;
    let xt;
    let mut attrs = HashSet::new();
    if plus {
        let expected = if &h[..2] == b"HX" { 5 } else { 4 };
        if word(h, 2) != expected {
            return Err(unsupported());
        }
        a = Allocation::new(0, long(h, 40), long(h, 44), bytes.len())?;
        if !a.size.is_power_of_two() || a.count != bytes.len() / a.size {
            return Err(invalid());
        }
        let front = 1536usize.div_ceil(a.size);
        let back = 1024usize.div_ceil(a.size);
        a.claim(0, front)?;
        a.claim(a.count.checked_sub(back).ok_or_else(invalid)?, back)?;
        let mut sys = Vec::new();
        for at in [112, 192, 272, 352, 432] {
            let f = &h[at..at + 80];
            let range = plus_fork(&mut a, f)?;
            if big(f, 0)? != 0 && range.is_none() {
                return Err(unsupported());
            }
            sys.push(range);
        }
        bitmap = sys[0].clone().ok_or_else(invalid)?;
        xt = sys[1].clone();
        cat = sys[2].clone().ok_or_else(invalid)?;
        if let Some(r) = &sys[3] {
            leaves(&bytes[r.clone()], |row| {
                let (k, b) = parts(row, true)?;
                if k.len() < 12 || b.len() < 16 || long(b, 0) != 0x10 {
                    return Err(unsupported());
                }
                budget.charge(1, 0, 0)?;
                attrs.insert(long(k, 2));
                Ok(())
            })?;
        }
    } else {
        if word(h, 124) == 0x482b || bytes.len() < 2048 {
            return Err(unsupported());
        }
        let m = super::super::MasterDirectoryBlock::parse(h)?;
        a = Allocation::new(
            m.first_alloc_block as usize * 512,
            m.alloc_block_size as usize,
            m._num_alloc_blocks as usize,
            bytes.len() - 1024,
        )?;
        let start = word(h, 14) * 512;
        let end = start + a.count.div_ceil(8);
        if start < 1536 || end > a.start {
            return Err(invalid());
        }
        bitmap = start..end;
        xt = fork(
            &mut a,
            &h[134..146],
            false,
            m.extents_file_size as usize,
            None,
        )?;
        if xt.is_none() && m.extents_file_size > 0 {
            return Err(unsupported());
        }
        cat = fork(
            &mut a,
            &h[150..162],
            false,
            m.catalog_file_size as usize,
            None,
        )?
        .ok_or_else(unsupported)?;
    }
    if let Some(r) = xt {
        leaves(&bytes[r], |_| Err(unsupported()))?;
    }
    let case_sensitive = &h[..2] == b"HX" && bytes.get(cat.start + 51) == Some(&0xbc);
    let mut dirs: HashMap<usize, Folder> = HashMap::new();
    let mut files = Vec::new();
    let mut ids = HashSet::new();
    leaves(&bytes[cat], |row| {
        let (k, b) = parts(row, plus)?;
        if k.len() < 6 || b.len() < 2 {
            return Err(invalid());
        }
        let kind = if plus { word(b, 0) } else { b[0] as usize };
        if kind == 3 || kind == 4 {
            return Ok(());
        }
        let (parent, name) = if plus {
            let n = word(k, 4);
            if k.len() != 6 + n * 2 {
                return Err(invalid());
            }
            let units = k[6..].chunks_exact(2).map(|w| word(w, 0) as u16);
            let name = char::decode_utf16(units)
                .collect::<std::result::Result<String, _>>()
                .map_err(|_| unsupported())?;
            (long(k, 0), name)
        } else {
            let n = k[5] as usize;
            let raw = k.get(6..6 + n).ok_or_else(invalid)?;
            (
                long(k, 1),
                crate::formats::macintosh::encoding::decode_mac_roman(raw),
            )
        };
        budget.charge(1, name.len(), 0)?;
        match kind {
            1 => {
                if b.len() < 12 {
                    return Err(invalid());
                }
                let id = long(b, if plus { 8 } else { 6 });
                if !ids.insert(id) {
                    return Err(invalid());
                }
                dirs.insert(id, (parent, name));
            }
            2 => {
                if b.len() < if plus { 248 } else { 102 } {
                    return Err(invalid());
                }
                let id = long(b, if plus { 8 } else { 20 });
                if id < 16 || !ids.insert(id) {
                    return Err(invalid());
                }
                let (forks, writable) = if plus {
                    let data = plus_fork(&mut a, &b[88..168])?;
                    let rsrc = plus_fork(&mut a, &b[168..248])?;
                    let flags = word(b, 2);
                    let mode = word(b, 42);
                    let safe = flags & !(2 | 128) == 0
                        && !attrs.contains(&id)
                        && b[40] == 0
                        && b[41] == 0
                        && (mode == 0 || (mode & 0o176000 == 0o100000))
                        && !LINK_TYPES.iter().any(|code| b[48..52] == *code);
                    ([data, rsrc], safe)
                } else {
                    let data = fork(&mut a, &b[74..86], false, long(b, 26), Some(long(b, 30)))?;
                    let rsrc = fork(&mut a, &b[86..98], false, long(b, 36), Some(long(b, 40)))?;
                    ([data, rsrc], b[2] & 1 == 0)
                };
                files.push(File {
                    id,
                    parent,
                    name,
                    forks,
                    writable,
                    record: b.as_ptr() as usize - bytes.as_ptr() as usize,
                });
            }
            _ => return Err(unsupported()),
        }
        Ok(())
    })?;
    let map = &bytes[bitmap];
    a.bitmap(map)?;
    // Some checksummed UDIFs captured a mounted classic volume. Its free-block
    // count and every allocated block must be accounted for before editing it.
    if !plus && word(h, 10) & 0x100 == 0 {
        let allocated: usize = a.claimed.iter().map(|(start, end)| end - start).sum();
        let marked = (0..a.count)
            .filter(|i| map[i / 8] & (0x80 >> (i % 8)) != 0)
            .count();
        let alternate = &bytes[bytes.len() - 1024..bytes.len() - 512];
        if marked != allocated
            || a.count - allocated != word(h, 34)
            || files.len() != long(h, 84)
            || dirs.len().checked_sub(1) != Some(long(h, 88))
            || h[2..6] != alternate[2..6]
            || h[14..16] != alternate[14..16]
            || h[18..30] != alternate[18..30]
            || h[130..162] != alternate[130..162]
        {
            return Err(invalid());
        }
    }
    let mut members = Members::new(case_sensitive);
    for file in files {
        let mut elements = vec![file.name.as_str()];
        let mut parent = file.parent;
        let mut hidden = false;
        while parent != 2 {
            let (up, name) = dirs.get(&parent).ok_or_else(invalid)?;
            if elements.len() > 128 || parent == file.id {
                return Err(unsupported());
            }
            if name.starts_with("\0\0\0\0HFS+ Private Data")
                || name == ".HFS+ Private Directory Data\r"
            {
                hidden = true;
                break;
            }
            elements.push(name);
            parent = *up;
        }
        if hidden {
            continue;
        }
        for part in &elements {
            check_name(part)?;
        }
        elements.reverse();
        let path = elements.join("/");
        members.path(&path, budget)?;
        if !file.writable || matches!(path.as_str(), ".journal" | ".journal_info_block") {
            members.unsupported.push(path);
            continue;
        }
        members.writable(&path, file.record);
        for (i, range) in file.forks.into_iter().enumerate() {
            if let Some(r) = range {
                let name = if i == 0 {
                    path.clone()
                } else {
                    format!("{path}/..namedfork/rsrc")
                };
                members.records.push((name, r));
            } else if i == 0 {
                members.unsupported.push(path.clone());
            }
        }
    }
    let fields = if plus {
        MacFields {
            type_code: 48,
            creator: 52,
            flags: 56,
            created: 12,
            modified: 16,
            local: false,
        }
    } else {
        MacFields {
            type_code: 4,
            creator: 8,
            flags: 12,
            created: 44,
            modified: 48,
            local: true,
        }
    };
    members.finish(fields, if plus { LINK_TYPES } else { &[] }, budget)
}
