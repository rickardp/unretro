use super::{VSWAP_MIN_HEADER, has_valid_vswap_structure, page_name};
use crate::{
    Error, Result,
    edit::{budget::Budget, fixed::FixedEditor},
    sanitize_path_component,
};

pub(crate) fn open(bytes: &[u8], budget: &mut Budget) -> Result<FixedEditor> {
    if !has_valid_vswap_structure(bytes) {
        return Err(Error::invalid_format("invalid VSWAP directory"));
    }
    let word = |p| usize::from(u16::from_le_bytes([bytes[p], bytes[p + 1]]));
    let count = word(0usize);
    let sprites = word(2);
    let sounds = word(4);
    let sizes = VSWAP_MIN_HEADER + 4 * count;
    let first = sizes + 2 * count;
    budget.check_members(count)?;
    let mut pages = Vec::new();
    for i in 0..count {
        let off = VSWAP_MIN_HEADER + 4 * i;
        let offset = u32::from_le_bytes(bytes[off..off + 4].try_into().unwrap()) as usize;
        let length = word(sizes + 2 * i);
        if offset == 0 || length == 0 {
            continue;
        }
        let end = offset
            .checked_add(length)
            .filter(|&e| offset >= first && e <= bytes.len())
            .ok_or_else(|| Error::invalid_format("invalid VSWAP page bounds"))?;
        pages.push((offset, end, i));
    }
    pages.sort_unstable();
    let mut editor = FixedEditor::new(0);
    let mut previous_end = first;
    for (start, end, i) in pages {
        if start < previous_end {
            return Err(Error::invalid_format("overlapping VSWAP pages"));
        }
        previous_end = end;
        // The last page contains the sound directory used by the engine.
        if i + 1 == count {
            budget.charge(1, 0, 0)?;
            continue;
        }
        let name = sanitize_path_component(&page_name(i, sprites, sounds));
        editor.push(name, start..end, budget)?;
    }
    Ok(editor)
}
