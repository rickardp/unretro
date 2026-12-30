// An uninstaller is the program in front of the installer with other icons
// and data of its own; see `docs/nsis/header.md`, section 7.

use super::items::Items;
use super::layout::Icons;
use super::{Decoded, Why, copy_of};
use crate::compat::Vec;
use crate::formats::dos::listing::{le32_size, slice};
use crate::limits::OutputBudget;

fn patch(program: &mut [u8], position: usize, icon: &[u8]) -> Option<()> {
    let end = position.checked_add(icon.len())?;
    program.get_mut(position..end)?.copy_from_slice(icon);
    Some(())
}

// Writes the icons of a block of records: length, position and bytes.
fn patch_all(program: &mut [u8], block: &[u8], mut left: Option<usize>) -> Option<()> {
    let mut at = if left.is_some() { 4 } else { 0 };
    while left != Some(0) {
        let len = le32_size(block, at)?;
        if len == 0 && left.is_none() {
            break;
        }
        let position = le32_size(block, at + 4)?;
        patch(program, position, slice(block, at + 8, len)?)?;
        at += 8 + len;
        left = left.map(|left| left - 1);
    }
    Some(())
}

// `stub` is the program of the installer. `area` holds the items, unless they
// are in a solid stream.
pub(super) fn rebuild(
    stub: &[u8],
    items: &mut Items<'_>,
    area: &[u8],
    offset: usize,
    icons: Icons,
    budget: &mut OutputBudget,
) -> Decoded<(Vec<u8>, &'static str)> {
    let first = if icons == Icons::InData {
        offset.checked_add(4).ok_or(Why::NoItem)?
    } else {
        offset
    };
    let (icon, next, method) = items.load(first, budget)?;
    if icons == Icons::Complete {
        if !icon.starts_with(b"MZ") {
            return Err(Why::Uninstaller);
        }
        budget.charge(icon.len(), "").map_err(|_| Why::OverBudget)?;
        return Ok((copy_of(icon)?, method));
    }

    budget.charge(stub.len(), "").map_err(|_| Why::OverBudget)?;
    let mut program = copy_of(stub)?;
    let patched = match icons {
        Icons::Complete => None,
        Icons::InData => {
            le32_size(area, offset).and_then(|position| patch(&mut program, position, icon))
        }
        Icons::At { len, .. } | Icons::Counted { len } | Icons::Records { len }
            if len != icon.len() =>
        {
            None
        }
        Icons::At { position: 0, .. } => Some(()),
        Icons::At { position, .. } => patch(&mut program, position, icon),
        Icons::Counted { .. } => {
            le32_size(icon, 0).and_then(|count| patch_all(&mut program, icon, Some(count)))
        }
        Icons::Records { .. } => patch_all(&mut program, icon, None),
    };
    patched.ok_or(Why::Uninstaller)?;

    let (rest, _, method) = items.load(next, budget)?;
    program
        .try_reserve_exact(rest.len())
        .map_err(|_| Why::NoMemory)?;
    program.extend_from_slice(rest);
    Ok((program, method))
}
