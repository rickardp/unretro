// The same decoder for input that comes in pieces.
use super::{BLOCK, Frames, MAX_SLACK, MAX_WINDOW, SKIP, invalid};
use crate::{Error, Result, compat::Vec};

// A frame header (magic number included), a block and a checksum.
pub(crate) const MAX_STEP_INPUT: usize = 18 + 3 + BLOCK + 4;
pub(crate) const MAX_HISTORY: usize = MAX_WINDOW + MAX_SLACK + BLOCK;

pub(crate) struct ZstdStream {
    frames: Frames,
    // Left of a skippable frame.
    skipped: usize,
    ended: bool,
}

impl ZstdStream {
    pub(crate) fn new() -> Self {
        Self {
            frames: Frames::default(),
            skipped: 0,
            ended: false,
        }
    }

    pub(crate) const fn ended(&self) -> bool {
        self.ended
    }

    // Appends at most one block to `out` and returns the bytes of `input` it
    // used. `input` has `MAX_STEP_INPUT` bytes unless it is all that is left,
    // as `last` says.
    pub(crate) fn next(&mut self, input: &[u8], last: bool, out: &mut Vec<u8>) -> Result<usize> {
        if self.skipped > 0 {
            let used = self.skipped.min(input.len());
            if used == 0 {
                return Err(invalid());
            }
            self.skipped -= used;
            return Ok(used);
        }
        if self.frames.frame.is_none() {
            if input.is_empty() && !last {
                return Err(invalid());
            }
            if let Some(&[a, b, c, d, e, f, g, h]) = input.first_chunk() {
                if SKIP.contains(&u32::from_le_bytes([a, b, c, d])) {
                    self.skipped = u32::from_le_bytes([e, f, g, h]) as usize;
                    return Ok(8);
                }
            }
        }
        let mut rest = input;
        let Some(block) = self.frames.next(&mut rest)? else {
            self.ended = true;
            return Ok(0);
        };
        out.try_reserve(block.len())
            .map_err(|_| Error::decompression("cannot allocate Zstandard output"))?;
        out.extend_from_slice(block);
        Ok(input.len() - rest.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Hands over `cut` more bytes whenever the decoder needs them, as a source
    // of small pieces would, but never less than it may ask for.
    fn decode(data: &[u8], cut: usize) -> Result<Vec<u8>> {
        let mut stream = ZstdStream::new();
        let (mut out, mut from) = (Vec::new(), 0);
        while !stream.ended() {
            let to = (from + MAX_STEP_INPUT + cut).min(data.len());
            from += stream.next(&data[from..to], to == data.len(), &mut out)?;
        }
        assert_eq!(from, data.len());
        Ok(out)
    }

    fn frame(blocks: &[(u32, &[u8], usize)]) -> Vec<u8> {
        // A window of 128 KiB and neither size nor checksum.
        let mut out = vec![0x28, 0xb5, 0x2f, 0xfd, 0, 7 << 3];
        for (index, (kind, data, size)) in blocks.iter().enumerate() {
            let last = u32::from(index + 1 == blocks.len());
            let header = ((*size as u32) << 3) | (kind << 1) | last;
            out.extend_from_slice(&header.to_le_bytes()[..3]);
            out.extend_from_slice(data);
        }
        out
    }

    #[test]
    fn frames_and_skippable_frames() {
        let noise: Vec<u8> = (0..BLOCK).map(|i| ((i * i) >> 7) as u8).collect();
        let long = [&[0x5f, 0x2a, 0x4d, 0x18, 0, 0, 4, 0][..], &vec![1; 4 << 16]].concat();
        let empty = [0x50, 0x2a, 0x4d, 0x18, 0, 0, 0, 0];
        let first = frame(&[(0, &noise, BLOCK), (1, b"a", 9), (0, &noise, BLOCK)]);
        let second = frame(&[(0, b"xyz", 3)]);
        let data = [&long[..], &first, &empty, &long, &second, &empty].concat();
        let want = [&noise[..], &[b'a'; 9], &noise, b"xyz"].concat();
        for cut in [0, 1, 1000, 1 << 20] {
            assert!(decode(&data, cut).unwrap() == want, "{cut}");
        }
        for len in (0..second.len()).chain([8, long.len() - 1, long.len(), long.len() + 7]) {
            let whole = if len < second.len() { &second } else { &data };
            assert!(decode(&whole[..len], 0).is_err(), "{len}");
        }
    }

    #[test]
    fn more_input_is_asked_for() {
        let mut stream = ZstdStream::new();
        let mut out = Vec::new();
        stream
            .next(&frame(&[(0, b"xyz", 3)]), false, &mut out)
            .unwrap();
        assert_eq!(out, b"xyz");
        assert!(stream.next(&[], false, &mut out).is_err());
        assert!(!stream.ended());
        assert_eq!(stream.next(&[], true, &mut out).unwrap(), 0);
        assert!(stream.ended());
    }
}
