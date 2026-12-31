use crate::error::{Error, Result};

use super::{copy_match, take, take_array};

const END_MARKER_ARGUMENTS: usize = 7;

fn malformed(what: &'static str) -> Error {
    super::malformed(format_args!("LZVN: {what}"))
}

// Decodes opcodes until the end marker and returns the number of bytes consumed
// (section 6). The output must fill `out` from `pos` on; matches may reach the
// bytes before it.
pub(super) fn decode(stream: &[u8], out: &mut [u8], mut pos: usize) -> Result<usize> {
    let mut input = stream;
    let mut previous = 0usize;
    loop {
        let [op] = take_array(&mut input)?;
        let high_literals = usize::from(op >> 6);
        let high_match = usize::from((op >> 3) & 7) + 3;
        let (literal_len, match_len) = match op {
            0x06 => {
                take(&mut input, END_MARKER_ARGUMENTS)?;
                break;
            }
            0x0E | 0x16 => continue,
            0x1E | 0x26 | 0x2E | 0x36 | 0x3E | 0x70..=0x7F | 0xD0..=0xDF => {
                return Err(malformed("undefined opcode"));
            }
            0xA0..=0xBF => {
                let word = u16::from_le_bytes(take_array(&mut input)?);
                previous = usize::from(word >> 2);
                let match_len = (usize::from(op & 7) << 2) + usize::from(word & 3) + 3;
                (usize::from((op >> 3) & 3), match_len)
            }
            0xE0 => {
                let [n] = take_array(&mut input)?;
                (usize::from(n) + 16, 0)
            }
            0xE1..=0xEF => (usize::from(op & 15), 0),
            0xF0 => {
                let [n] = take_array(&mut input)?;
                (0, usize::from(n) + 16)
            }
            0xF1..=0xFF => (0, usize::from(op & 15)),
            _ => {
                match op & 7 {
                    6 => {}
                    7 => previous = usize::from(u16::from_le_bytes(take_array(&mut input)?)),
                    high => {
                        let [low] = take_array(&mut input)?;
                        previous = (usize::from(high) << 8) | usize::from(low);
                    }
                }
                (high_literals, high_match)
            }
        };

        if literal_len + match_len > out.len() - pos {
            return Err(malformed("output exceeds the unpacked size"));
        }
        let literals = take(&mut input, literal_len)?;
        out[pos..pos + literal_len].copy_from_slice(literals);
        pos += literal_len;
        if match_len != 0 {
            if previous == 0 || previous > pos {
                return Err(malformed("match distance out of range"));
            }
            copy_match(out, pos, previous, match_len);
            pos += match_len;
        }
    }
    if pos != out.len() {
        return Err(malformed("output is shorter than the unpacked size"));
    }
    Ok(stream.len() - input.len())
}
