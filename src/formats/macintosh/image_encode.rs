//! Compressed chunk writers for DART and ADC disk images.

use super::encode_matches::{Item, lz_items};
#[cfg(feature = "lisa")]
mod dart;
#[cfg(feature = "lisa")]
pub(crate) use dart::dart_chunk;

fn adc_literals(out: &mut Vec<u8>, bytes: &[u8]) {
    for group in bytes.chunks(128) {
        out.push(0x80 | (group.len() - 1) as u8);
        out.extend_from_slice(group);
    }
}

/// Encodes one independent ADC run from a UDIF block map.
pub(crate) fn adc_chunk(plain: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut pos = 0;
    let mut literals = 0;
    lz_items(plain, 65536, 67, |item| match item {
        Item::Literal(_) => pos += 1,
        Item::Match {
            length: 3,
            distance,
        } if distance > 1024 => pos += 3,
        Item::Match { length, distance } => {
            adc_literals(&mut out, &plain[literals..pos]);
            let offset = (distance - 1) as u16;
            if length <= 18 && distance <= 1024 {
                out.push(((length - 3) << 2) as u8 | (offset >> 8) as u8);
                out.push(offset as u8);
            } else {
                out.push(0x40 | (length - 4) as u8);
                out.extend_from_slice(&offset.to_be_bytes());
            }
            pos += length;
            literals = pos;
        }
    });
    adc_literals(&mut out, &plain[literals..]);
    out
}
