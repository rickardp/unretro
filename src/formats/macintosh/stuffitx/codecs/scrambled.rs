// Method 5: stored under RC4 with a one-byte key kept in the stream
// (codecs.md 4).

use crate::compat::Vec;

use super::range::Input;
use super::{CodecError, append};

pub(super) fn decode(
    mut input: Input<'_>,
    limit: usize,
    out: &mut Vec<u8>,
) -> Result<(), CodecError> {
    let key = input.take(3)?[2];
    append(out, input.rest(), limit)?;
    apply(key, out);
    Ok(())
}

// Appends `plain`. `header` is what the stream begins with.
#[cfg(feature = "edit")]
pub(super) fn encode(header: [u8; 3], plain: &[u8], out: &mut Vec<u8>) {
    out.extend(header);
    let start = out.len();
    out.extend(plain);
    apply(header[2], &mut out[start..]);
}

fn apply(key: u8, data: &mut [u8]) {
    let mut table: [u8; 256] = core::array::from_fn(|index| index as u8);
    let mut other = 0u8;
    for index in 0..256 {
        other = other.wrapping_add(table[index]).wrapping_add(key);
        table.swap(index, usize::from(other));
    }
    let mut index = 0u8;
    other = 0;
    for byte in data {
        index = index.wrapping_add(1);
        let first = table[usize::from(index)];
        other = other.wrapping_add(first);
        let second = table[usize::from(other)];
        table[usize::from(index)] = second;
        table[usize::from(other)] = first;
        *byte ^= table[usize::from(first.wrapping_add(second))];
    }
}
