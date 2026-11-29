use crate::formats::common::wrapper_decode_error;
use std::io::Write;

use crate::formats::common::{
    lzma::{LzmaProps, lzma_alone_decode},
    xz_decode::{encode, xz_decode},
};
use crate::{
    Error, Result,
    edit::{ArchiveEditor, Payload, SingleMember, WrapperCodec, budget::Budget},
};
use lzma_rust2::{LzmaOptions, LzmaWriter};

enum Codec {
    Xz,
    Alone(LzmaProps),
}

pub(crate) fn open_limited(
    bytes: &[u8],
    name: &str,
    budget: &mut Budget,
) -> Result<impl ArchiveEditor + use<>> {
    budget.check_members(1)?;
    let limit = budget.remaining_retained();
    let codec = if super::is_xz_file(bytes) {
        let streams = encode::count_streams(bytes)?;
        budget.check_members(streams)?;
        xz_decode(bytes, 0, limit).map_err(wrapper_decode_error)?;
        budget.charge(streams - 1, 0, 0)?;
        Codec::Xz
    } else {
        if !super::is_lzma_file(bytes) {
            return Err(Error::invalid_format("invalid LZMA header"));
        }
        let props = LzmaProps::from_byte(bytes[0])?;
        if props.lc + props.lp > 4 {
            return Err(Error::unsupported(
                "cannot encode legacy LZMA with lc + lp above four",
            ));
        }
        let codec = Codec::Alone(props);
        codec.decode(bytes, limit)?;
        codec
    };
    let stored_name = crate::loader::decompressed_name(name);
    let canonical = crate::sanitize_path_component(&stored_name);
    let lossless = canonical == stored_name;
    SingleMember::new(canonical, lossless, codec, budget)
}

impl WrapperCodec for Codec {
    fn decode(&self, bytes: &[u8], limit: u64) -> Result<Vec<u8>> {
        match self {
            Self::Xz => Ok(xz_decode(bytes, 0, limit)
                .map_err(wrapper_decode_error)?
                .data),
            Self::Alone(_) => {
                let decoded = lzma_alone_decode(bytes, limit).map_err(wrapper_decode_error)?;
                if decoded.consumed != bytes.len() {
                    return Err(Error::unsupported("cannot edit LZMA with trailing bytes"));
                }
                Ok(decoded.data)
            }
        }
    }

    fn encode(&self, bytes: &[u8], payload: &Payload<'_>, out: &mut dyn Write) -> Result<()> {
        match self {
            Self::Xz => encode::encode_streams_like(bytes, payload, out)?,
            Self::Alone(props) => {
                let mut options = LzmaOptions::with_preset(0);
                let stored_dict = u32::from_le_bytes(bytes[1..5].try_into().unwrap());
                // The emitted distances may use a smaller dictionary than the header allows.
                options.dict_size = stored_dict.clamp(4096, options.dict_size);
                options.lc = u32::from(props.lc);
                options.lp = u32::from(props.lp);
                options.pb = u32::from(props.pb);
                let unknown_size = bytes[5..13] == [0xff; 8];
                out.write_all(&bytes[..5])?;
                let size = if unknown_size {
                    u64::MAX
                } else {
                    payload.len() as u64
                };
                out.write_all(&size.to_le_bytes())?;
                let mut encoder = LzmaWriter::new_no_header(out, &options, unknown_size)?;
                payload.write_to(&mut encoder)?;
                encoder.finish()?;
            }
        }
        Ok(())
    }
}
