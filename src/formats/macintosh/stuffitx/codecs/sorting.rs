// Undoing the block-sorting transforms (codecs.md 5).

use crate::compat::Vec;

use super::{CodecError, reserve};

const START: CodecError = CodecError::Corrupt("start row outside the block");
// Bounds the work memory, which is several times this. Real blocks have at most
// 4 MiB (codecs.md 12).
pub(super) const MAX_BLOCK: usize = 64 << 20;
pub(super) const TOO_LARGE: CodecError = CodecError::Unsupported("sorted block above 64 MiB");

const LINKED: u32 = 1 << 31;

// Entry `c` is the number of bytes smaller than `c`.
fn starts(sorted: &[u8]) -> [u32; 256] {
    let mut counts = [0u32; 256];
    for &byte in sorted {
        counts[usize::from(byte)] += 1;
    }
    let mut sum = 0;
    counts.map(|count| {
        let start = sum;
        sum += count;
        start
    })
}

fn table(len: usize) -> Result<Vec<u32>, CodecError> {
    let mut table = Vec::new();
    reserve(&mut table, len)?;
    table.resize(len, 0);
    Ok(table)
}

// Appends the block that BWT turned into `sorted`.
pub(super) fn undo_bwt(sorted: &[u8], start: usize, out: &mut Vec<u8>) -> Result<(), CodecError> {
    if start >= sorted.len() || sorted.len() > MAX_BLOCK {
        return Err(START);
    }
    reserve(out, sorted.len())?;
    let mut places = starts(sorted);
    let mut next = table(sorted.len())?;
    // The byte fits beside a small position, which saves a cache miss.
    let packed = sorted.len() <= 1 << 24;
    for (position, &byte) in sorted.iter().enumerate() {
        let place = &mut places[usize::from(byte)];
        let tag = if packed { u32::from(byte) << 24 } else { 0 };
        next[*place as usize] = position as u32 | tag;
        *place += 1;
    }
    let mut row = start;
    if packed {
        out.extend((0..sorted.len()).map(|_| {
            let entry = next[row];
            row = (entry & 0xFF_FFFF) as usize;
            (entry >> 24) as u8
        }));
    } else {
        out.extend((0..sorted.len()).map(|_| {
            row = next[row] as usize;
            sorted[row]
        }));
    }
    Ok(())
}

// Marks where the groups of rows with one more equal context byte begin.
fn refine(sorted: &[u8], starts: &[u32; 256], groups: &[bool]) -> Result<Vec<bool>, CodecError> {
    let mut finer = Vec::new();
    reserve(&mut finer, sorted.len())?;
    finer.resize(sorted.len(), false);
    let mut places = *starts;
    let mut seen = [usize::MAX; 256];
    let mut group = 0;
    for (row, (&byte, &first)) in sorted.iter().zip(groups).enumerate() {
        if first {
            group = row;
        }
        let byte = usize::from(byte);
        if seen[byte] != group {
            seen[byte] = group;
            finer[places[byte] as usize] = true;
        }
        places[byte] += 1;
    }
    Ok(finer)
}

// Appends the block that ST4 turned into `sorted`.
pub(super) fn undo_st4(sorted: &[u8], start: usize, out: &mut Vec<u8>) -> Result<(), CodecError> {
    if start >= sorted.len() || sorted.len() > MAX_BLOCK {
        return Err(START);
    }
    reserve(out, sorted.len())?;
    let starts = starts(sorted);
    let mut groups = Vec::new();
    reserve(&mut groups, sorted.len())?;
    groups.resize(sorted.len(), false);
    for &first in &starts {
        if let Some(mark) = groups.get_mut(first as usize) {
            *mark = true;
        }
    }
    for _ in 0..2 {
        groups = refine(sorted, &starts, &groups)?;
    }

    // An owner has the row its next use leads to, the others name their owner.
    let mut links = table(sorted.len())?;
    let mut places = starts;
    let mut seen = [usize::MAX; 256];
    let mut owners = [0u32; 256];
    let mut group = 0;
    for (row, (&byte, &first)) in sorted.iter().zip(&groups).enumerate() {
        if first {
            group = row;
        }
        let byte = usize::from(byte);
        if seen[byte] == group {
            links[row] = owners[byte] | LINKED;
        } else {
            seen[byte] = group;
            owners[byte] = row as u32;
            links[row] = places[byte];
        }
        places[byte] += 1;
    }
    drop(groups);

    let mut row = start;
    for _ in 0..sorted.len() {
        let mut owner = row;
        if links[row] & LINKED != 0 {
            owner = (links[row] & !LINKED) as usize;
        }
        row = links[owner] as usize;
        links[owner] += 1;
        out.push(
            *sorted
                .get(row)
                .ok_or(CodecError::Corrupt("damaged sorted block"))?,
        );
    }
    Ok(())
}

// The transformed block, which is not empty, and its start row.
#[cfg(feature = "edit")]
pub(super) fn bwt(block: &[u8]) -> (Vec<u8>, usize) {
    let order = crate::formats::macintosh::stuffit::encode::sorted_rotations(block);
    let start = order.iter().position(|&first| first == 0).unwrap_or(0);
    let last = |&first: &usize| block[first.checked_sub(1).unwrap_or(block.len() - 1)];
    (order.iter().map(last).collect(), start)
}

// As `bwt`.
#[cfg(feature = "edit")]
pub(super) fn st4(block: &[u8]) -> (Vec<u8>, usize) {
    let len = block.len();
    let mut order: Vec<u32> = (0..len as u32).collect();
    let mut next = order.clone();
    let starts = starts(block);
    // The nearest byte before a position counts most, so it comes last.
    for back in (1..=4).rev() {
        let back = back % len;
        let mut places = starts;
        for &at in &order {
            let from = at as usize + if (at as usize) < back { len } else { 0 } - back;
            let place = &mut places[usize::from(block[from])];
            next[*place as usize] = at;
            *place += 1;
        }
        core::mem::swap(&mut order, &mut next);
    }
    let last = len as u32 - 1;
    let start = order.iter().position(|&at| at == last).unwrap_or(0);
    (order.iter().map(|&at| block[at as usize]).collect(), start)
}

#[cfg(test)]
mod tests {
    use super::*;

    // The examples of codecs.md 5.1 and 5.2.
    #[test]
    fn examples() {
        let mut out = Vec::new();
        undo_bwt(b"rdarcaaaabb", 2, &mut out).unwrap();
        assert_eq!(out, b"abracadabra");
        out.clear();
        undo_st4(b"bdbacrraaaa", 10, &mut out).unwrap();
        assert_eq!(out, b"abracadabra");
    }

    #[test]
    #[cfg(feature = "edit")]
    fn blocks_are_sorted() {
        assert_eq!(bwt(b"abracadabra"), (b"rdarcaaaabb".to_vec(), 2));
        assert_eq!(st4(b"abracadabra"), (b"bdbacrraaaa".to_vec(), 10));
        // Equal rotations and blocks shorter than a context.
        for block in [&b"a"[..], b"ab", b"aba", b"aaaaaaaa", b"abababababab"] {
            for (sort, undo) in [
                (bwt as fn(&[u8]) -> _, undo_bwt as fn(&[u8], _, &mut _) -> _),
                (st4, undo_st4),
            ] {
                let (sorted, start) = sort(block);
                let mut out = Vec::new();
                undo(&sorted, start, &mut out).unwrap();
                assert_eq!(out, block);
            }
        }
    }

    #[test]
    fn start_rows_are_checked() {
        let mut out = Vec::new();
        for undo in [undo_bwt, undo_st4] {
            assert!(undo(b"", 0, &mut out).is_err());
            assert!(undo(b"abc", 3, &mut out).is_err());
        }
    }

    // Any permutation is walked without leaving the block, or rejected.
    #[test]
    fn damaged_blocks() {
        let mut block = b"bdbacrraaaa".to_vec();
        for at in 0..block.len() {
            for start in 0..block.len() {
                let old = core::mem::replace(&mut block[at], b'r');
                let mut out = Vec::new();
                undo_bwt(&block, start, &mut out).unwrap();
                assert_eq!(out.len(), block.len());
                let _ = undo_st4(&block, start, &mut Vec::new());
                block[at] = old;
            }
        }
    }
}
