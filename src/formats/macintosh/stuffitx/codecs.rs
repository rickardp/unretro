// Compression methods (codecs.md). Each has a module in `codecs/`.

mod blend;
mod brimstone;
mod cyanide;
mod darkhorse;
mod deflate;
mod iron;
mod range;
mod scrambled;
mod sorting;

use crate::compat::Vec;

use range::Input;

// Algorithm key 1 of an element.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Method {
    // The key is absent.
    Stored,
    Brimstone,
    Cyanide,
    Darkhorse,
    Deflate,
    Blend,
    Scrambled,
    Iron,
    // JPEG (7), PNG (11) and unknown ones.
    Other(u64),
}

impl Method {
    pub(crate) fn from_key(value: Option<u64>) -> Self {
        match value {
            None => Self::Stored,
            Some(0) => Self::Brimstone,
            Some(1) => Self::Cyanide,
            Some(2) => Self::Darkhorse,
            Some(3) => Self::Deflate,
            Some(4) => Self::Blend,
            Some(5) => Self::Scrambled,
            Some(6) => Self::Iron,
            Some(other) => Self::Other(other),
        }
    }

    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Stored => "stored",
            Self::Brimstone => "brimstone",
            Self::Cyanide => "cyanide",
            Self::Darkhorse => "darkhorse",
            Self::Deflate => "deflate",
            Self::Blend => "blend",
            Self::Scrambled => "scrambled",
            Self::Iron => "iron",
            Self::Other(7) => "jpeg",
            Self::Other(11) => "png",
            Self::Other(_) => "unknown",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CodecError {
    Corrupt(&'static str),
    Unsupported(&'static str),
    // More than `limit` bytes, or no memory.
    Limit,
}

pub(crate) type Decoded = Result<Vec<u8>, CodecError>;

// Decodes `packed`, the joined blocks of one element, up to the end mark of
// the method. Once `limit` bytes exist a missing or damaged end mark is no
// error, as the checksum decides; one byte more is `CodecError::Limit`. So a
// caller that knows the length passes it as the limit and compares the length
// of the result. `made` becomes the number of bytes decoded, also if there is an
// error.
pub(crate) fn decode(method: Method, packed: &[u8], limit: usize, made: &mut usize) -> Decoded {
    let input = Input::new(packed);
    let mut out = Vec::new();
    // Bytes of a sorted block that is not in `out` yet.
    let mut pending = 0;
    let result = match method {
        Method::Stored => append(&mut out, packed, limit),
        Method::Brimstone => brimstone::decode(input, limit, &mut out).map(drop),
        Method::Cyanide => cyanide::decode(input, limit, &mut out, &mut pending).map(drop),
        Method::Darkhorse => darkhorse::decode(input, limit, &mut out).map(drop),
        Method::Deflate => deflate::decode(packed, limit, &mut out),
        Method::Blend => blend::decode(input, limit, &mut out, &mut pending),
        Method::Scrambled => scrambled::decode(input, limit, &mut out),
        Method::Iron => iron::decode(input, limit, &mut out, &mut pending),
        Method::Other(7) => Err(CodecError::Unsupported("JPEG recompression")),
        Method::Other(11) => Err(CodecError::Unsupported("PNG recompression")),
        Method::Other(_) => Err(CodecError::Unsupported("unknown compression method")),
    };
    *made = out.len() + pending;
    match result {
        Err(CodecError::Corrupt(_)) if limit > 0 && out.len() == limit => Ok(out),
        Err(error) => Err(error),
        Ok(()) => Ok(out),
    }
}

// Values that real archives have.
#[cfg(feature = "edit")]
const BRIMSTONE: [u8; 2] = [20, 8];
#[cfg(feature = "edit")]
const WINDOW_BITS: u8 = 21;

// Packs `plain`. The parameters are those of `old`, a packed stream of the same
// method, if there is one and they are not beyond what real archives have.
#[cfg(feature = "edit")]
pub(crate) fn encode(method: Method, old: &[u8], plain: &[u8]) -> Decoded {
    let mut out = Vec::new();
    match method {
        Method::Stored => append(&mut out, plain, plain.len())?,
        Method::Brimstone => {
            let parameters = old
                .first_chunk()
                .filter(|[memory, order]| (16..=24).contains(memory) && (2..=32).contains(order))
                .unwrap_or(&BRIMSTONE);
            brimstone::encode(*parameters, plain, &mut out)?;
        }
        Method::Cyanide => cyanide::encode(plain, &mut out)?,
        Method::Darkhorse => {
            let window = old.first().filter(|bits| **bits <= 24);
            darkhorse::encode(*window.unwrap_or(&WINDOW_BITS), plain, &mut out)?;
        }
        Method::Deflate => deflate::encode(plain, &mut out),
        Method::Blend => blend::encode(plain, &mut out)?,
        Method::Scrambled => {
            // Any key will do.
            let header = old.first_chunk().unwrap_or(&[0x81, 0x24, 0x4D]);
            scrambled::encode(*header, plain, &mut out);
        }
        Method::Iron => iron::encode(old, plain, &mut out)?,
        Method::Other(_) => return Err(CodecError::Unsupported("this compression method")),
    }
    Ok(out)
}

// Room for `more` items beside those there are.
#[inline(always)]
fn reserve<T>(items: &mut Vec<T>, more: usize) -> Result<(), CodecError> {
    if more > items.capacity() - items.len() {
        items.try_reserve(more).map_err(|_| CodecError::Limit)?;
    }
    Ok(())
}

fn append(out: &mut Vec<u8>, data: &[u8], limit: usize) -> Result<(), CodecError> {
    if data.len() > limit - out.len() {
        return Err(CodecError::Limit);
    }
    reserve(out, data.len())?;
    out.extend_from_slice(data);
    Ok(())
}

#[cfg(test)]
mod tests;
