// The encoder of the range coders of PPMd and BCJ2: docs/7z/codecs.md, sections
// 4.2 and 5.2. The decoders do not know about carries.

const TOP: u32 = 1 << 24;

pub(super) struct RangeEncoder {
    // Below 2^33: bit 32 is a carry into the bytes before.
    low: u64,
    pub(super) range: u32,
    // A carry can still change the byte `held` and `full` bytes ff after it.
    held: u8,
    full: u64,
    pub(super) out: Vec<u8>,
}

impl RangeEncoder {
    pub(super) const fn new() -> Self {
        Self {
            low: 0,
            range: u32::MAX,
            held: 0,
            full: 0,
            out: Vec::new(),
        }
    }

    // Takes the part of the range from `start` that is `width` wide, not 0.
    #[inline]
    pub(super) fn narrow(&mut self, start: u32, width: u32) {
        self.low += u64::from(start);
        self.range = width;
        while self.range < TOP {
            self.range <<= 8;
            self.shift();
        }
    }

    fn shift(&mut self) {
        let byte = (self.low >> 24) as u8;
        let carry = (self.low >> 32) as u8;
        if carry == 0 && byte == 0xff {
            self.full += 1;
        } else {
            self.out.push(self.held.wrapping_add(carry));
            for _ in 0..self.full {
                self.out.push(0xff_u8.wrapping_add(carry));
            }
            self.full = 0;
            self.held = byte;
        }
        self.low = (self.low & 0x00ff_ffff) << 8;
    }

    // Leaves the decoder with a code of 0. The first byte of all is 0.
    pub(super) fn finish(&mut self) {
        for _ in 0..5 {
            self.shift();
        }
    }
}
