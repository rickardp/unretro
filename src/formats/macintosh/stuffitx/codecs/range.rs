// The input of the codecs and the two range coders (codecs.md 2).
//
// The models are written once for both directions, behind `CarryCoding` and
// `Coding`. Their methods take what is to be coded: an encoder writes and
// returns it, a decoder ignores it and returns what it reads.

use super::CodecError;

const TOP: u32 = 1 << 24;
const BOTTOM: u32 = 1 << 16;

const CUT_OFF: CodecError = CodecError::Corrupt("data is cut off");
const OUTSIDE: CodecError = CodecError::Corrupt("damaged range-coded data");

#[derive(Clone, Copy)]
pub(super) struct Input<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Input<'a> {
    pub(super) const fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    #[inline(always)]
    pub(super) fn byte(&mut self) -> Result<u8, CodecError> {
        let byte = *self.data.get(self.pos).ok_or(CUT_OFF)?;
        self.pos += 1;
        Ok(byte)
    }

    // Most significant byte first.
    pub(super) fn number(&mut self) -> Result<u32, CodecError> {
        let bytes = self.take(4)?;
        Ok(bytes
            .iter()
            .fold(0, |value, &byte| (value << 8) | u32::from(byte)))
    }

    pub(super) fn take(&mut self, len: usize) -> Result<&'a [u8], CodecError> {
        let taken = self.rest().get(..len).ok_or(CUT_OFF)?;
        self.pos += len;
        Ok(taken)
    }

    pub(super) fn rest(&self) -> &'a [u8] {
        &self.data[self.pos..]
    }
}

// Range coder A.
pub(super) trait CarryCoding {
    // A value below `total`, which an encoder gets from `wanted`. Must be
    // followed by `narrow`.
    fn slot(&mut self, total: u32, wanted: impl FnOnce() -> u32) -> Result<u32, CodecError>;

    // Takes `width` from `start`, both within the total; `width` is not 0.
    fn narrow(&mut self, start: u32, width: u32) -> Result<(), CodecError>;
}

// Its decoder.
pub(super) struct CarryCoder<'a> {
    pub input: Input<'a>,
    low: u32,
    range: u32,
    code: u32,
}

impl<'a> CarryCoder<'a> {
    pub(super) fn new(mut input: Input<'a>) -> Result<Self, CodecError> {
        let code = input.number()?;
        Ok(Self {
            input,
            low: 0,
            range: u32::MAX,
            code,
        })
    }
}

impl CarryCoding for CarryCoder<'_> {
    #[inline(always)]
    fn slot(&mut self, total: u32, _: impl FnOnce() -> u32) -> Result<u32, CodecError> {
        if total == 0 || total > BOTTOM {
            return Err(OUTSIDE);
        }
        // Never 0, as normalising leaves at least 2^16.
        self.range /= total;
        let slot = self.code.wrapping_sub(self.low) / self.range;
        if slot < total { Ok(slot) } else { Err(OUTSIDE) }
    }

    #[inline(always)]
    fn narrow(&mut self, start: u32, width: u32) -> Result<(), CodecError> {
        self.low = self.low.wrapping_add(self.range.wrapping_mul(start));
        self.range = self.range.wrapping_mul(width);
        loop {
            if (self.low ^ self.low.wrapping_add(self.range)) >= TOP {
                if self.range >= BOTTOM {
                    return Ok(());
                }
                self.range = self.low.wrapping_neg() & (BOTTOM - 1);
            }
            self.code = (self.code << 8) | u32::from(self.input.byte()?);
            self.low <<= 8;
            self.range <<= 8;
        }
    }
}

// Range coder B.
pub(super) trait Coding {
    // An index into `weights`, whose sum must be from 1 to 2^24.
    fn choice<const N: usize>(
        &mut self,
        weights: &[u32; N],
        wanted: usize,
    ) -> Result<usize, CodecError>;

    // `weight` of 0 out of 4096, for a bit coded as an interval.
    fn scaled_bit(&mut self, weight: u32, wanted: u32) -> Result<u32, CodecError>;

    // An adaptive bit of rate 5. The rest of the division belongs to 1.
    fn threshold_bit(&mut self, weight: &mut u16, wanted: usize) -> Result<usize, CodecError>;

    fn even_bit(&mut self, wanted: u32) -> Result<u32, CodecError>;

    // Weights 1 to 2^bits - 1, the most significant bit first.
    #[inline(always)]
    fn tree(&mut self, weights: &mut [u16], bits: u32, wanted: usize) -> Result<usize, CodecError> {
        let mut node = 1;
        for shift in (0..bits).rev() {
            node = 2 * node + self.threshold_bit(&mut weights[node], (wanted >> shift) & 1)?;
        }
        Ok(node - (1 << bits))
    }
}

// Its decoder. `code < range` holds between operations, so that `range` is
// never 0.
pub(super) struct Coder<'a> {
    pub input: Input<'a>,
    range: u32,
    code: u32,
}

impl<'a> Coder<'a> {
    pub(super) fn new(mut input: Input<'a>) -> Result<Self, CodecError> {
        input.byte()?;
        let code = input.number()?;
        if code == u32::MAX {
            return Err(OUTSIDE);
        }
        Ok(Self {
            input,
            range: u32::MAX,
            code,
        })
    }

    #[inline(always)]
    fn normalize(&mut self) -> Result<(), CodecError> {
        if self.code >= self.range {
            return Err(OUTSIDE);
        }
        while self.range < TOP {
            self.code = (self.code << 8) | u32::from(self.input.byte()?);
            self.range <<= 8;
        }
        Ok(())
    }
}

impl Coding for Coder<'_> {
    #[inline(always)]
    fn choice<const N: usize>(
        &mut self,
        weights: &[u32; N],
        _: usize,
    ) -> Result<usize, CodecError> {
        self.range /= weights.iter().sum::<u32>();
        for (index, &weight) in weights.iter().enumerate() {
            let width = self.range * weight;
            if self.code < width {
                self.range = width;
                self.normalize()?;
                return Ok(index);
            }
            self.code -= width;
        }
        Err(OUTSIDE)
    }

    #[inline(always)]
    fn scaled_bit(&mut self, weight: u32, _: u32) -> Result<u32, CodecError> {
        let unit = self.range >> 12;
        let zero = unit * weight;
        let bit = if self.code < zero {
            self.range = zero;
            0
        } else {
            self.code -= zero;
            self.range = unit * (4096 - weight);
            1
        };
        self.normalize()?;
        Ok(bit)
    }

    #[inline(always)]
    fn threshold_bit(&mut self, weight: &mut u16, _: usize) -> Result<usize, CodecError> {
        let zero = (self.range >> 12) * u32::from(*weight);
        let bit = if self.code < zero {
            self.range = zero;
            *weight += (4096 - *weight) >> 5;
            0
        } else {
            self.code -= zero;
            self.range -= zero;
            *weight -= *weight >> 5;
            1
        };
        self.normalize()?;
        Ok(bit)
    }

    #[inline(always)]
    fn even_bit(&mut self, _: u32) -> Result<u32, CodecError> {
        self.range >>= 1;
        let bit = u32::from(self.code >= self.range);
        self.code -= self.range * bit;
        self.normalize()?;
        Ok(bit)
    }
}

#[cfg(feature = "edit")]
pub(super) use encode::{CarryEncoder, Encoder};

#[cfg(feature = "edit")]
mod encode {
    use super::{BOTTOM, CarryCoding, CodecError, Coding, TOP};

    // Appends to `out`.
    pub(in super::super) struct CarryEncoder<'a> {
        out: &'a mut Vec<u8>,
        low: u32,
        range: u32,
    }

    impl<'a> CarryEncoder<'a> {
        pub(in super::super) const fn new(out: &'a mut Vec<u8>) -> Self {
            Self {
                out,
                low: 0,
                range: u32::MAX,
            }
        }

        pub(in super::super) fn finish(self) {
            self.out.extend(self.low.to_be_bytes());
        }
    }

    impl CarryCoding for CarryEncoder<'_> {
        #[inline(always)]
        fn slot(&mut self, total: u32, wanted: impl FnOnce() -> u32) -> Result<u32, CodecError> {
            debug_assert!((1..=BOTTOM).contains(&total));
            self.range /= total;
            Ok(wanted())
        }

        // As in the decoder.
        #[inline(always)]
        fn narrow(&mut self, start: u32, width: u32) -> Result<(), CodecError> {
            debug_assert_ne!(width, 0);
            self.low = self.low.wrapping_add(self.range.wrapping_mul(start));
            self.range = self.range.wrapping_mul(width);
            loop {
                if (self.low ^ self.low.wrapping_add(self.range)) >= TOP {
                    if self.range >= BOTTOM {
                        return Ok(());
                    }
                    self.range = self.low.wrapping_neg() & (BOTTOM - 1);
                }
                self.out.push((self.low >> 24) as u8);
                self.low <<= 8;
                self.range <<= 8;
            }
        }
    }

    // Appends to `out`.
    pub(in super::super) struct Encoder<'a> {
        out: &'a mut Vec<u8>,
        low: u64,
        range: u32,
        // The last byte that a carry can still change, and how many bytes of
        // 255 follow it.
        held: u8,
        full: usize,
    }

    impl<'a> Encoder<'a> {
        // The first byte written is the 0 that decoders skip.
        pub(in super::super) const fn new(out: &'a mut Vec<u8>) -> Self {
            Self {
                out,
                low: 0,
                range: u32::MAX,
                held: 0,
                full: 0,
            }
        }

        fn shift(&mut self) {
            let carry = (self.low >> 32) as u8;
            if carry != 0 || self.low < 0xFF00_0000 {
                self.out.push(self.held.wrapping_add(carry));
                self.out
                    .extend(core::iter::repeat_n(0xFF_u8.wrapping_add(carry), self.full));
                self.full = 0;
                self.held = (self.low >> 24) as u8;
            } else {
                self.full += 1;
            }
            self.low = (self.low & 0xFF_FFFF) << 8;
        }

        #[inline(always)]
        fn take(&mut self, start: u32, width: u32) {
            debug_assert_ne!(width, 0);
            self.low += u64::from(start);
            self.range = width;
            while self.range < TOP {
                self.shift();
                self.range <<= 8;
            }
        }

        // As many bytes as a decoder reads ahead.
        pub(in super::super) fn finish(mut self) {
            for _ in 0..5 {
                self.shift();
            }
        }
    }

    impl Coding for Encoder<'_> {
        fn choice<const N: usize>(
            &mut self,
            weights: &[u32; N],
            wanted: usize,
        ) -> Result<usize, CodecError> {
            self.range /= weights.iter().sum::<u32>();
            let start: u32 = weights[..wanted].iter().sum();
            self.take(self.range * start, self.range * weights[wanted]);
            Ok(wanted)
        }

        #[inline(always)]
        fn scaled_bit(&mut self, weight: u32, wanted: u32) -> Result<u32, CodecError> {
            let unit = self.range >> 12;
            if wanted == 0 {
                self.take(0, unit * weight);
            } else {
                self.take(unit * weight, unit * (4096 - weight));
            }
            Ok(wanted)
        }

        #[inline(always)]
        fn threshold_bit(&mut self, weight: &mut u16, wanted: usize) -> Result<usize, CodecError> {
            let zero = (self.range >> 12) * u32::from(*weight);
            if wanted == 0 {
                self.take(0, zero);
                *weight += (4096 - *weight) >> 5;
            } else {
                self.take(zero, self.range - zero);
                *weight -= *weight >> 5;
            }
            Ok(wanted)
        }

        fn even_bit(&mut self, wanted: u32) -> Result<u32, CodecError> {
            let half = self.range >> 1;
            self.take(half * wanted, half);
            Ok(wanted)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_beyond_the_total_are_rejected() {
        let mut coder = CarryCoder::new(Input::new(&[0xFF; 8])).unwrap();
        assert_eq!(coder.slot(384, || 0), Err(OUTSIDE));
        assert_eq!(coder.slot(0, || 0), Err(OUTSIDE));
        assert!(Coder::new(Input::new(&[0xFF; 8])).is_err());
        let near = [0, 0xFF, 0xFF, 0xFF, 0xFE, 0, 0];
        let coder = || Coder::new(Input::new(&near)).unwrap();
        assert_eq!(coder().choice(&[1, 1, 1, 1], 0), Err(OUTSIDE));
        assert_eq!(coder().scaled_bit(2048, 0), Err(OUTSIDE));
        assert_eq!(coder().scaled_bit(4096, 0), Err(OUTSIDE));
        assert_eq!(coder().even_bit(0), Err(OUTSIDE));
        assert_eq!(coder().threshold_bit(&mut 2048, 0), Ok(1));
        assert!(CarryCoder::new(Input::new(&[0; 3])).is_err());
        assert!(Coder::new(Input::new(&[0; 4])).is_err());
    }
}
