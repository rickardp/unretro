use super::*;

pub(super) fn open(bytes: &[u8], h: &[u8], budget: &mut Budget) -> Result<FixedEditor> {
    let m = super::super::MfsMasterDirectoryBlock::parse(h)?;
    let mut a = Allocation::new(
        m.allocation_blocks_start_block as usize * 512,
        m.allocation_block_size as usize,
        m.allocation_block_count as usize,
        bytes.len(),
    )?;
    if a.count > 4094 {
        return Err(invalid());
    }
    let dir_start = m.directory_start_block as usize * 512;
    let dir_end = dir_start + m.directory_block_count as usize * 512;
    let map = bytes
        .get(1088..1088 + (a.count * 3).div_ceil(2))
        .ok_or_else(invalid)?;
    if 1088 + map.len() > dir_start || dir_end > a.start {
        return Err(invalid());
    }
    let mut members = Members::new(false);
    let mut ids = HashSet::new();
    for sector in bytes[dir_start..dir_end].chunks_exact(512) {
        let mut tail = sector;
        while !tail.is_empty() && tail[0] != 0 {
            if tail.len() < 51 || tail[0] & 0x80 == 0 {
                return Err(invalid());
            }
            let n = tail[50] as usize;
            let r = tail
                .get(..(51 + n).next_multiple_of(2))
                .ok_or_else(invalid)?;
            let name = super::super::mac_roman_to_utf8(&r[51..51 + n]);
            check_name(&name)?;
            members.path(&name, budget)?;
            if !ids.insert(long(r, 18)) {
                return Err(invalid());
            }
            for (at, path) in [(22, name.clone()), (32, format!("{name}/..namedfork/rsrc"))] {
                let logical = long(r, at + 2);
                let physical = long(r, at + 6);
                let mut b = word(r, at);
                let mut parts = Vec::new();
                if physical % a.size != 0 || logical > physical {
                    return Err(invalid());
                }
                for _ in 0..physical / a.size {
                    let block = b.checked_sub(2).ok_or_else(invalid)?;
                    parts.push(a.claim(block, 1)?);
                    let i = block * 3 / 2;
                    let pair = word(map, i);
                    b = if block % 2 == 0 {
                        pair >> 4
                    } else {
                        pair & 4095
                    };
                }
                if !(b == 1 || (physical == 0 && b == 0)) {
                    return Err(invalid());
                }
                if r[0] & 1 == 0 && logical > 0 && parts.windows(2).all(|w| w[0].end == w[1].start)
                {
                    let start = parts[0].start;
                    members.records.push((path, start..start + logical));
                } else if at == 22 || logical > 0 {
                    members.unsupported.push(path);
                }
            }
            if r[0] & 1 == 0 {
                members.writable(&name, r.as_ptr() as usize - bytes.as_ptr() as usize);
            }
            tail = &tail[r.len()..];
        }
    }
    let mut free = 0;
    for block in 0..a.count {
        let pair = word(map, block * 3 / 2);
        let next = if block % 2 == 0 {
            pair >> 4
        } else {
            pair & 4095
        };
        if next == 0 {
            free += 1;
        } else if !a.claimed.contains_key(&block) {
            return Err(invalid());
        }
    }
    if free != word(h, 34) || ids.len() != word(h, 12) {
        return Err(invalid());
    }
    let fields = MacFields {
        type_code: 2,
        creator: 6,
        flags: 10,
        created: 42,
        modified: 46,
        local: true,
    };
    members.finish(fields, &[], budget)
}
