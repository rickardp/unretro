use super::{CONTAINER_CHUNKS, SCUMM_XOR_KEY, is_encrypted_scumm_file, is_valid_chunk_type};
use crate::{
    Error, Result,
    edit::{budget::Budget, fixed::FixedEditor},
    sanitize_path_component,
};
use std::{collections::BTreeMap, ops::Range};

pub(crate) fn open(bytes: &[u8], budget: &mut Budget) -> Result<FixedEditor> {
    let xor = if is_encrypted_scumm_file(bytes) {
        SCUMM_XOR_KEY
    } else {
        0
    };
    let mut editor = FixedEditor::new(xor);
    index(
        bytes,
        0..bytes.len(),
        xor,
        0,
        &mut BTreeMap::new(),
        budget,
        &mut editor,
    )?;
    Ok(editor)
}

fn index(
    bytes: &[u8],
    mut range: Range<usize>,
    xor: u8,
    depth: u8,
    counts: &mut BTreeMap<[u8; 4], usize>,
    budget: &mut Budget,
    editor: &mut FixedEditor,
) -> Result<()> {
    if depth > 16 {
        return Err(Error::MaxDepthExceeded);
    }
    while !range.is_empty() {
        let header: [u8; 8] = bytes[range.clone()]
            .first_chunk()
            .ok_or_else(|| Error::invalid_format("truncated SCUMM chunk"))?
            .map(|b| b ^ xor);
        let tag: [u8; 4] = header[..4].try_into().unwrap();
        let size = u32::from_be_bytes(header[4..].try_into().unwrap()) as usize;
        if !is_valid_chunk_type(&tag) || !(8..=range.len()).contains(&size) {
            return Err(Error::invalid_format("invalid SCUMM chunk boundary"));
        }
        let data = range.start + 8..range.start + size;
        range.start += size;
        if CONTAINER_CHUNKS.contains(&&tag) {
            index(bytes, data, xor, depth + 1, counts, budget, editor)?;
        } else {
            let number = counts.entry(tag).or_default();
            let label = sanitize_path_component(std::str::from_utf8(&tag).unwrap().trim());
            editor.push(format!("{label}/{number:04}"), data, budget)?;
            *number += 1;
        }
    }
    Ok(())
}
