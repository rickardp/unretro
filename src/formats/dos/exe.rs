// Windows programs that carry an archive.

use super::listing::{le16, le32, le32_size, slice};

const MAX_SECTIONS: u16 = 96;

// What follows the last section, up to the signature block if there is one.
pub(crate) fn pe_overlay(data: &[u8]) -> Option<&[u8]> {
    data.get(pe_overlay_range(data)?)
}

pub(crate) fn pe_overlay_range(data: &[u8]) -> Option<core::ops::Range<usize>> {
    if !data.starts_with(b"MZ") {
        return None;
    }
    let header = data.get(le32_size(data, 60)?..)?;
    if !header.starts_with(b"PE\0\0") {
        return None;
    }
    let sections = le16(header, 6)?;
    if sections > MAX_SECTIONS {
        return None;
    }
    let optional = slice(header, 24, usize::from(le16(header, 20)?))?;
    let table = header.get(24 + optional.len()..)?;
    let start = table
        .chunks_exact(40)
        .take(usize::from(sections))
        .filter_map(|section| {
            let size = le32_size(section, 16).filter(|&size| size > 0)?;
            // Without a place in the file it is uninitialised data.
            let at = le32_size(section, 20).filter(|&at| at > 0)?;
            at.checked_add(size)
        })
        .filter(|&end| end <= data.len())
        .max()?;

    let directories = match le16(optional, 0) {
        Some(0x010B) => 96,
        Some(0x020B) => 112,
        _ => return None,
    };
    // Entry 4, whose address is a file offset.
    let signature = le32(optional, directories - 4)
        .filter(|&count| count > 4)
        .and_then(|_| {
            let size = le32(optional, directories + 36)?;
            le32_size(optional, directories + 32).filter(|_| size > 0)
        })
        .filter(|at| (start..=data.len()).contains(at));
    Some(start..signature.unwrap_or(data.len()))
}
