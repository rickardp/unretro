// Method 4: a sequence of sub-blocks with methods of their own (codecs.md 9).

use crate::compat::Vec;

use super::range::Input;
use super::{CodecError, append, brimstone, cyanide, darkhorse};

const BLOCK: u8 = 0x77;
const END: u8 = 0xFF;

pub(super) fn decode(
    mut input: Input<'_>,
    limit: usize,
    out: &mut Vec<u8>,
    pending: &mut usize,
) -> Result<(), CodecError> {
    loop {
        match input.byte()? {
            BLOCK => {}
            END => return Ok(()),
            _ => return Err(CodecError::Corrupt("blend: bad block mark")),
        }
        let mode = input.byte()?;
        let len = input.number()? as usize;
        if len == 0 {
            return Err(CodecError::Corrupt("blend: empty block"));
        }
        if len > limit - out.len() {
            return Err(CodecError::Limit);
        }
        let end = out.len() + len;
        // The length of the packed data is not stored: only its own end mark
        // tells where the next block is.
        let decoded = match mode {
            0 => input.take(len).and_then(|data| {
                append(out, data, end)?;
                Ok(input)
            }),
            1 => darkhorse::decode(input, end, out),
            2 => cyanide::decode(input, end, out, pending),
            3 => brimstone::decode(input, end, out),
            _ => return Err(CodecError::Corrupt("blend: bad mode")),
        };
        input = decoded?;
        if out.len() != end {
            return Err(CodecError::Corrupt("blend: block length differs"));
        }
    }
}

#[cfg(feature = "edit")]
const ENCODED_BLOCK: usize = 4 << 20;
// Enough of a sub-block to choose its method by.
#[cfg(feature = "edit")]
const SAMPLE: usize = 64 << 10;

// Appends `plain` as one stream. Stored sub-blocks were never seen, so none are
// made.
#[cfg(feature = "edit")]
pub(super) fn encode(plain: &[u8], out: &mut Vec<u8>) -> Result<(), CodecError> {
    let pack = |mode, plain: &[u8], out: &mut Vec<u8>| match mode {
        1 => darkhorse::encode(super::WINDOW_BITS, plain, out),
        2 => cyanide::encode(plain, out),
        _ => brimstone::encode(super::BRIMSTONE, plain, out),
    };
    for block in plain.chunks(ENCODED_BLOCK) {
        let mut best = (usize::MAX, 0);
        for mode in 1..=3 {
            let mut sample = Vec::new();
            pack(mode, &block[..block.len().min(SAMPLE)], &mut sample)?;
            best = best.min((sample.len(), mode));
        }
        out.extend([BLOCK, best.1]);
        out.extend((block.len() as u32).to_be_bytes());
        pack(best.1, block, out)?;
    }
    out.push(END);
    Ok(())
}
