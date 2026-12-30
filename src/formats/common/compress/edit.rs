use super::{HEADER_LEN, Header, decode_measured, output_size, parse_header, part_name};
use crate::edit::{
    ArchiveEditor, Payload, SingleMember, WrapperCodec,
    budget::{Budget, limit_error},
};
use crate::formats::common::lzw_encode::Encoder;
use crate::{Error, Result};
use std::io::{BufWriter, Write};

struct CompressCodec {
    header: Header,
    size: u64,
}

pub(crate) fn open_limited(
    bytes: &[u8],
    name: &str,
    budget: &mut Budget,
) -> Result<impl ArchiveEditor + use<>> {
    if part_name(name.rsplit(['/', '\\']).next().unwrap_or(name)).is_some() {
        return Err(Error::unsupported("editing one part of a split .Z file"));
    }
    let header = parse_header(bytes).ok_or_else(|| Error::invalid_format("invalid .Z header"))?;
    let size = output_size(bytes, crate::MAX_DECOMPRESSED_SIZE)?;
    let derived = crate::loader::decompressed_name(name);
    let path = crate::sanitize_path_component(&derived);
    let lossless = path == derived;
    SingleMember::new(path, lossless, CompressCodec { header, size }, budget)
}

impl WrapperCodec for CompressCodec {
    fn decode(&self, bytes: &[u8], limit: u64) -> Result<Vec<u8>> {
        if self.size > limit {
            return Err(limit_error("decoded .Z payload"));
        }
        decode_measured(bytes, self.size)
    }

    fn encode(&self, bytes: &[u8], payload: &Payload<'_>, out: &mut dyn Write) -> Result<()> {
        let mut out = BufWriter::new(out);
        out.write_all(&bytes[..HEADER_LEN])?;
        let mut encoder = Encoder::new(self.header.max_width, self.header.block_mode, &mut out);
        payload.write_to(&mut encoder)?;
        encoder.finish()?;
        out.flush()?;
        Ok(())
    }
}
