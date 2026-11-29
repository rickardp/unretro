use super::{SOU_HEADER_SIZE, is_scumm_speech_file, parse_pair, voc_extent};
use crate::{
    Error, Result,
    edit::{budget::Budget, fixed::FixedEditor},
};

pub(crate) fn open(bytes: &[u8], budget: &mut Budget) -> Result<FixedEditor> {
    if !is_scumm_speech_file(bytes) {
        return Err(Error::invalid_format("invalid SCUMM speech header"));
    }
    let mut editor = FixedEditor::for_leaves(check_voc);
    let mut i = 0;
    let mut pos = SOU_HEADER_SIZE;
    while pos < bytes.len() {
        let (offset, size) = parse_pair(bytes, pos)?;
        pos = offset + size;
        editor.push(format!("speech_{i:04}.voc"), offset..pos, budget)?;
        i += 1;
    }
    Ok(editor)
}

fn check_voc(bytes: &[u8]) -> Result<()> {
    let (size, terminated) = voc_extent(bytes)?;
    if size != bytes.len() || !terminated {
        return Err(Error::invalid_format(
            "expected one complete terminated VOC clip",
        ));
    }
    Ok(())
}
