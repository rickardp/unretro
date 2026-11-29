use super::{Bunzipped, decode_streams};
use crate::{Error, Result, edit::Payload};
use bzip2::{Compression, write::BzEncoder};
use std::io::Write;

struct Stream {
    level: u8,
    decoded_end: usize,
}

pub(crate) struct StreamLayout {
    streams: Vec<Stream>,
}

fn exact(decoded: Bunzipped, input_len: usize) -> Result<Vec<u8>> {
    if decoded.consumed != input_len {
        return Err(Error::unsupported("cannot edit bzip2 with trailing bytes"));
    }
    Ok(decoded.data)
}

#[cfg(feature = "common")]
pub(crate) fn decode_exact(input: &[u8], limit: u64) -> Result<Vec<u8>> {
    exact(super::bunzip2(input, 0, limit)?, input.len())
}

impl StreamLayout {
    pub(crate) fn parse(
        input: &[u8],
        limit: u64,
        mut check_count: impl FnMut(usize) -> Result<()>,
    ) -> Result<(Self, Vec<u8>)> {
        let mut streams = Vec::new();
        let decoded = decode_streams(input, 0, limit, |level, decoded_end| {
            check_count(streams.len() + 1)?;
            streams.push(Stream { level, decoded_end });
            Ok(())
        })?;
        Ok((Self { streams }, exact(decoded, input.len())?))
    }

    pub(crate) fn len(&self) -> usize {
        self.streams.len()
    }

    pub(crate) fn encode(&self, payload: &Payload<'_>, out: &mut dyn Write) -> Result<()> {
        let mut start = 0;
        for (index, stream) in self.streams.iter().enumerate() {
            let end = if index + 1 == self.streams.len() {
                payload.len()
            } else {
                stream.decoded_end.min(payload.len())
            };
            let mut encoder = BzEncoder::new(&mut *out, Compression::new(u32::from(stream.level)));
            payload.part(start..end).write_to(&mut encoder)?;
            encoder.finish()?;
            start = end;
        }
        Ok(())
    }
}
