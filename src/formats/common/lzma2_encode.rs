// LZMA2 for `.xz` and 7z.

use lzma_rust2::{Lzma2Options, Lzma2Writer};
use std::io::{self, Write};

// `Lzma2Writer` copies incompressible chunks of about 64 KiB out of its window,
// which keeps only a dictionary's worth once it slides, after more than 256 KiB.
// Dictionaries no larger than a chunk get independent segments up to that size.
const FULL_CHUNK_DICT: u32 = 1 << 16;
pub(crate) const SEGMENT: usize = 1 << 18;

pub(crate) struct SegmentedLzma2<W: Write> {
    // Empty only after a failed write.
    encoder: Option<Lzma2Writer<W>>,
    options: Lzma2Options,
    segment: usize,
    left: usize,
}

impl<W: Write> SegmentedLzma2<W> {
    pub(crate) fn new(out: W, dict_size: u32, preset: u32) -> Self {
        let mut options = Lzma2Options::with_preset(preset);
        options.lzma_options.dict_size = dict_size;
        let segment = if dict_size <= FULL_CHUNK_DICT {
            SEGMENT
        } else {
            usize::MAX
        };
        Self {
            encoder: Some(Lzma2Writer::new(out, options.clone())),
            options,
            segment,
            left: segment,
        }
    }

    pub(crate) fn finish(self) -> io::Result<W> {
        self.encoder.ok_or_else(failed)?.finish()
    }
}

pub(crate) fn failed() -> io::Error {
    io::Error::other("LZMA2 encoder failed earlier")
}

impl<W: Write> Write for SegmentedLzma2<W> {
    // Takes all of `data`: the delta filter cannot handle a short write.
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let mut rest = data;
        while !rest.is_empty() {
            if self.left == 0 {
                let mut full = self.encoder.take().ok_or_else(failed)?;
                // Completes the chunks without the end marker.
                full.flush()?;
                self.encoder = Some(Lzma2Writer::new(full.into_inner(), self.options.clone()));
                self.left = self.segment;
            }
            let (now, later) = rest.split_at(rest.len().min(self.left));
            self.encoder.as_mut().ok_or_else(failed)?.write_all(now)?;
            self.left -= now.len();
            rest = later;
        }
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.encoder.as_mut().ok_or_else(failed)?.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_whole_dictionary_is_used() {
        let mut state = 1u64;
        let mut data: Vec<u8> = (0..1_500_000)
            .map(|_| {
                state = state.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(1);
                (state >> 56) as u8
            })
            .collect();
        data.extend_from_within(..);
        // The preset alone reaches back 1 MiB.
        let mut encoder = SegmentedLzma2::new(Vec::new(), 2 << 20, 1);
        encoder.write_all(&data).unwrap();
        assert!(encoder.finish().unwrap().len() < 1_600_000);
    }
}
