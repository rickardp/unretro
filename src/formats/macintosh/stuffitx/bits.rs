// Bits of the element list and of some codecs, least significant first
// (container.md 3, codecs.md 1.2).

pub(super) use crate::formats::macintosh::sit::bits::LsbBitReader as BitReader;

// `None` at the end of the input or for a value beyond 64 bits.
pub(super) fn read_p2(bits: &mut BitReader<'_>) -> Option<u64> {
    let mut ones = 1;
    while bits.read_bit()? == 1 {
        ones += 1;
        if ones > 64 {
            return None;
        }
    }
    let mut value = 0u64;
    let mut weight = 1u64;
    loop {
        if bits.read_bit()? == 1 {
            value |= weight;
            ones -= 1;
            if ones == 0 {
                return Some(value - 1);
            }
        }
        weight = weight.checked_mul(2)?;
    }
}

// Skips the unread bits of the current byte.
pub(super) fn align(bits: &mut BitReader<'_>) {
    let used = bits.bit_pos() % 8;
    if used > 0 {
        // The byte exists, as part of it has been read.
        let _ = bits.skip_bits(8 - used);
    }
}

// The reverse of `BitReader`.
#[cfg(feature = "edit")]
#[derive(Clone, Default)]
pub(super) struct BitWriter {
    pub bytes: Vec<u8>,
    // Used bits of the last byte, 0 if it is full.
    used: u32,
}

#[cfg(feature = "edit")]
impl BitWriter {
    #[inline(always)]
    pub(super) fn bit(&mut self, bit: u32) {
        self.number(u64::from(bit & 1), 1);
    }

    // The lowest `width` bits of `value`, which has no others.
    #[inline(always)]
    pub(super) fn number(&mut self, mut value: u64, mut width: u32) {
        while width > 0 {
            if self.used == 0 {
                self.bytes.push(0);
            }
            let taken = width.min(8 - self.used);
            let last = self.bytes.len() - 1;
            self.bytes[last] |= ((value & ((1 << taken) - 1)) << self.used) as u8;
            self.used = (self.used + taken) % 8;
            value >>= taken;
            width -= taken;
        }
    }

    pub(super) fn p2(&mut self, value: u64) {
        let value = value + 1;
        for _ in 1..value.count_ones() {
            self.bit(1);
        }
        self.bit(0);
        self.number(value, 64 - value.leading_zeros());
    }

    pub(super) fn align(&mut self) {
        self.used = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers() {
        for (bytes, value) in [
            (&[0x02][..], 0),
            (&[0x04], 1),
            (&[0x0D], 2),
            (&[0x08], 3),
            (&[0x15], 4),
            (&[0x19], 5),
            (&[0x3B], 6),
            (&[0xF7], 14),
            (&[0x20], 15),
            (&[0x45], 16),
            (&[0x00, 0x02], 255),
            (&[0x05, 0x10], 1024),
            (&[0x05, 0x00, 0x04], 65536),
            (&[0x05, 0, 0, 0, 0x04], 1 << 32),
        ] {
            let mut bits = BitReader::new(bytes);
            assert_eq!(read_p2(&mut bits), Some(value));
            align(&mut bits);
            assert_eq!(bits.bits_left(), 0);
            #[cfg(feature = "edit")]
            {
                let mut bits = BitWriter::default();
                bits.p2(value);
                assert_eq!(bits.bytes, bytes);
            }
        }
        let mut most = [0xFF; 16];
        most[7] = 0x7F;
        assert_eq!(read_p2(&mut BitReader::new(&most)), Some(u64::MAX - 1));
        assert_eq!(read_p2(&mut BitReader::new(&[0xFF; 20])), None);
        assert_eq!(read_p2(&mut BitReader::new(&[0; 20])), None);
        assert_eq!(read_p2(&mut BitReader::new(&[0x01])), None);
    }
}
