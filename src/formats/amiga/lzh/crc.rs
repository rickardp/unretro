// CRC-16 of container.md 3.2 (polynomial `8005` reflected, initial value 0,
// no final XOR; "123456789" gives `BB3D`). Used for entry data and for the
// header CRC.

use crate::error::Result;

pub(crate) use crate::formats::common::crc16::arc_update as update;

// Infallible; the `Result` is the signature the callers were written against.
pub(super) fn crc16(data: &[u8]) -> Result<u16> {
    Ok(update(0, data))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_values() {
        // container.md 3.2.
        assert_eq!(crc16(b"").unwrap(), 0x0000);
        assert_eq!(crc16(b"123456789").unwrap(), 0xBB3D);
        assert_eq!(crc16(b"a").unwrap(), 0xE8C1);
        assert_eq!(crc16(b"Hello, LHA!\n").unwrap(), 0x4953);
    }

    #[test]
    fn matches_the_bitwise_description() {
        let data: Vec<u8> = (0..=255u8).chain((0..=255).rev()).collect();
        let mut reg = 0u16;
        for &byte in &data {
            reg ^= u16::from(byte);
            for _ in 0..8 {
                reg = if reg & 1 != 0 {
                    (reg >> 1) ^ 0xA001
                } else {
                    reg >> 1
                };
            }
        }
        assert_eq!(crc16(&data).unwrap(), reg);
    }

    #[test]
    fn update_continues() {
        let (head, tail) = b"123456789".split_at(4);
        assert_eq!(update(update(0, head), tail), 0xBB3D);
    }
}
