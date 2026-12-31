use super::{BLOCK, Blocks, Checksum, MAGIC, MAX_WINDOW, Pieces, decode, encode::write_block};
use crate::{
    Error, Result,
    edit::{
        ArchiveEditor, Payload, SingleMember, WrapperCodec,
        budget::{Budget, limit_error},
    },
    formats::common::wrapper_decode_error,
};
use std::io::Write;

struct Layout(Vec<Frame>);
struct Frame {
    end: usize,
    flags: u8,
    descriptor: Option<u8>,
}

pub(crate) fn open_limited(
    bytes: &[u8],
    name: &str,
    budget: &mut Budget,
) -> Result<impl ArchiveEditor + use<>> {
    let mut frames = Vec::new();
    let mut blocks = Blocks::start(bytes);
    let mut end = 0;
    while !blocks.input.is_empty() {
        budget.check_members(frames.len() + 1)?;
        let header = blocks.input;
        if !header.starts_with(&MAGIC.to_le_bytes()) {
            return Err(Error::unsupported(
                "cannot edit Zstandard with skippable frames or trailing bytes",
            ));
        }
        let flags = *header.get(4).ok_or_else(super::invalid)?;
        if flags & 0x13 != 0 {
            return Err(Error::unsupported(
                "unsupported Zstandard frame flags for editing",
            ));
        }
        loop {
            let n = blocks.next()?.ok_or_else(super::invalid)?.len();
            end =
                usize::checked_add(end, n).ok_or_else(|| limit_error("decoded wrapper payload"))?;
            if end as u64 > budget.remaining_retained() {
                return Err(limit_error("decoded wrapper payload"));
            }
            if blocks.frames.frame.is_none() {
                break;
            }
        }
        frames.push(Frame {
            end,
            flags,
            descriptor: (flags & 32 == 0).then(|| header[5]),
        });
    }
    if frames.is_empty() {
        return Err(super::invalid());
    }
    budget.charge(frames.len() - 1, 0, 0)?;
    let stored = crate::loader::decompressed_name(name);
    let canonical = crate::sanitize_path_component(&stored);
    let lossless = canonical == stored;
    SingleMember::new(canonical, lossless, Layout(frames), budget)
}

impl WrapperCodec for Layout {
    fn decode(&self, bytes: &[u8], limit: u64) -> Result<Vec<u8>> {
        decode(bytes, limit).map_err(wrapper_decode_error)
    }
    fn encode(&self, _: &[u8], payload: &Payload<'_>, out: &mut dyn Write) -> Result<()> {
        let mut start: usize = 0;
        for (i, frame) in self.0.iter().enumerate() {
            let end = if i + 1 == self.0.len() {
                payload.len()
            } else {
                frame.end.min(payload.len())
            };
            frame.encode(&payload.part(start..end), out)?;
            start = end;
        }
        Ok(())
    }
}

impl Frame {
    fn encode(&self, payload: &Payload<'_>, out: &mut dyn Write) -> Result<()> {
        let n = payload.len();
        if self.descriptor.is_none() && n > MAX_WINDOW {
            return Err(limit_error("Zstandard single-segment window"));
        }
        let (tag, size, bytes) = match n {
            _ if self.flags & 0xe0 == 0 => (0, 0, 0),
            0..=255 if self.descriptor.is_none() => (0, n, 1),
            256..=65791 => (1, n - 256, 2),
            _ if u32::try_from(n).is_ok() => (2, n, 4),
            _ => (3, n, 8),
        };
        out.write_all(&MAGIC.to_le_bytes())?;
        out.write_all(&[(self.flags & 0x3f) | (tag << 6)])?;
        let mut block = BLOCK;
        if let Some(desc) = self.descriptor {
            out.write_all(&[desc])?;
            block = block.min(1024 << (desc >> 3));
        }
        out.write_all(&(size as u64).to_le_bytes()[..bytes])?;
        let mut sum = (self.flags & 4 != 0).then(Checksum::new);
        let mut start: usize = 0;
        loop {
            let end = start.saturating_add(block).min(n);
            let part = payload.part(start..end);
            let data = part.bytes()?;
            if let Some(sum) = &mut sum {
                sum.update(&data)
            }
            write_block(&data, end == n, out)?;
            if end == n {
                break;
            }
            start = end;
        }
        if let Some(sum) = sum {
            out.write_all(&sum.finish().to_le_bytes())?
        }
        Ok(())
    }
}
