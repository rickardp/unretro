use std::io::{Read, Write};

use super::{FLAG_EXTRA, FLAG_HEADER_CRC, TRAILER_LEN, compressed_data_offset, malformed};
use crate::edit::{
    Payload, SingleMember, WrapperCodec,
    budget::{Budget, limit_error},
};
use crate::{Error, Result, sanitize_path_component};
use flate2::{Compression, Crc, CrcWriter, Decompress, FlushDecompress, Status};

pub(crate) struct GzipEditor {
    header_len: usize,
    decoded_size: usize,
}

impl GzipEditor {
    pub(crate) fn open_limited(
        bytes: &[u8],
        name: String,
        budget: &mut Budget,
    ) -> Result<SingleMember<Self>> {
        budget.check_members(1)?;
        let header_len = compressed_data_offset(bytes)?;
        // Extra subfields can bind the compressed length (for example BGZF BSIZE).
        if bytes[3] & FLAG_EXTRA != 0 {
            return Err(Error::unsupported("editing GZIP extra fields"));
        }
        let mut decoder = Decompress::new(false);
        let mut crc = Crc::new();
        let mut input = &bytes[header_len..];
        let mut buf = [0; 16 * 1024];
        let limit = budget.remaining_retained();
        loop {
            let before = (decoder.total_in(), decoder.total_out());
            let status = decoder
                .decompress(input, &mut buf, FlushDecompress::None)
                .map_err(malformed)?;
            let consumed = (decoder.total_in() - before.0) as usize;
            let produced = (decoder.total_out() - before.1) as usize;
            if decoder.total_out() > limit {
                return Err(limit_error("GZIP decoded payload"));
            }
            crc.update(&buf[..produced]);
            input = &input[consumed..];
            if status == Status::StreamEnd {
                break;
            }
            if consumed == 0 && produced == 0 {
                return Err(malformed("truncated DEFLATE stream"));
            }
        }
        let trailer = input
            .first_chunk::<TRAILER_LEN>()
            .ok_or_else(|| malformed("missing trailer"))?;
        if trailer[..4] != crc.sum().to_le_bytes() || trailer[4..] != crc.amount().to_le_bytes() {
            return Err(malformed("incorrect CRC or decoded size"));
        }
        if input.len() != TRAILER_LEN {
            return Err(Error::unsupported(
                "editing concatenated GZIP members or trailing data",
            ));
        }
        let decoded_size = usize::try_from(decoder.total_out())
            .map_err(|_| limit_error("GZIP decoded payload"))?;
        let canonical = sanitize_path_component(&name);
        let lossless = canonical == name;
        SingleMember::new(
            canonical,
            lossless,
            Self {
                header_len,
                decoded_size,
            },
            budget,
        )
    }
}

impl WrapperCodec for GzipEditor {
    fn decode(&self, bytes: &[u8], limit: u64) -> Result<Vec<u8>> {
        if self.decoded_size as u64 > limit {
            return Err(limit_error("GZIP decoded payload"));
        }
        let mut output = Vec::new();
        output
            .try_reserve_exact(self.decoded_size)
            .map_err(|_| limit_error("GZIP decoded payload"))?;
        output.resize(self.decoded_size, 0);
        let raw = &bytes[self.header_len..bytes.len() - TRAILER_LEN];
        flate2::bufread::DeflateDecoder::new(raw).read_exact(&mut output)?;
        Ok(output)
    }

    fn check_modified(&self, time: crate::Timestamp) -> Result<()> {
        crate::edit::attributes::encode::unix(time).map(|_| ())
    }

    fn set_modified(&self, archive: &mut [u8], time: crate::Timestamp) -> Result<()> {
        let seconds = crate::edit::attributes::encode::unix(time)?;
        archive[4..8].copy_from_slice(&seconds.to_le_bytes());
        if archive[3] & FLAG_HEADER_CRC != 0 {
            let at = self.header_len - 2;
            let crc = crate::formats::common::crc32::crc32(&archive[..at]) as u16;
            archive[at..at + 2].copy_from_slice(&crc.to_le_bytes());
        }
        Ok(())
    }

    fn encode(&self, bytes: &[u8], payload: &Payload<'_>, out: &mut dyn Write) -> Result<()> {
        out.write_all(&bytes[..self.header_len])?;
        let level = match bytes[8] {
            2 => Compression::best(),
            4 => Compression::fast(),
            _ => Compression::default(),
        };
        let deflate = flate2::write::DeflateEncoder::new(&mut *out, level);
        let mut checked = CrcWriter::new(deflate);
        payload.write_to(&mut checked)?;
        let crc = checked.crc().sum();
        let size = checked.crc().amount();
        checked.into_inner().finish()?;
        out.write_all(&crc.to_le_bytes())?;
        out.write_all(&size.to_le_bytes())?;
        Ok(())
    }
}
