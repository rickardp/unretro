// Deflate and Deflate64: docs/7z/codecs.md, section 6.

use super::input::{Bytes, Decode, Stage, corrupt, reserve};
use super::stream::{BLOCK, Boxed, Meter, Stream, TRUNCATED};
use crate::compat::Vec;
use crate::error::Result;
use crate::formats::common::inflate::{Fed, FeedInflater, Variant};

const WINDOW: usize = 64 * 1024;
const STEP: usize = 256 * 1024;

struct Deflate<'a> {
    input: Bytes<'a>,
    inflater: FeedInflater,
    // Output that matches refer to, and the latest piece.
    history: Vec<u8>,
    left: u64,
    meter: Meter,
}

// `size` is that of the output. After the last byte the stream fails if the
// input does not end as it should.
pub(super) fn deflate(
    stream: Boxed<'_>,
    variant: Variant,
    size: u64,
    meter: Meter,
) -> impl Stream + '_ {
    Stage::new(Deflate {
        input: Bytes::new(stream),
        inflater: FeedInflater::new(variant),
        history: Vec::new(),
        left: size,
        meter,
    })
}

impl Deflate<'_> {
    // True at the end of the stream.
    fn advance(&mut self, until: usize) -> Result<bool> {
        loop {
            let tables = self.inflater.tables();
            let result = self.inflater.next(&mut self.history, until);
            self.meter
                .charge(BLOCK * (self.inflater.tables() - tables))?;
            match result {
                Ok(Fed::Full) => return Ok(false),
                Ok(Fed::End) => return Ok(true),
                Ok(Fed::Hungry) => {}
                Err(error) => return Err(self.input.blame(error)),
            }
            let piece = self.input.peek();
            let len = piece.len();
            if len == 0 {
                self.inflater.finish();
            } else {
                self.inflater.push(piece)?;
                self.input.skip(len);
            }
        }
    }
}

impl Decode for Deflate<'_> {
    fn fill(&mut self, out: &mut Vec<u8>) -> Result<()> {
        self.history
            .drain(..self.history.len().saturating_sub(WINDOW));
        let start = self.history.len();
        let step = usize::try_from(self.left).map_or(STEP, |left| left.clamp(1, STEP));
        let ended = self.advance(start + step);

        let made = &self.history[start..];
        let wanted = usize::try_from(self.left).map_or(made.len(), |left| left.min(made.len()));
        reserve(out, wanted)?;
        out.extend_from_slice(&made[..wanted]);
        let too_much = wanted < made.len();
        self.left -= wanted as u64;

        let ended = ended?;
        if too_much {
            return Err(corrupt("7z: more Deflate data than declared"));
        }
        if ended && self.left > 0 {
            return Err(corrupt(TRUNCATED));
        }
        if ended && out.is_empty() {
            const LEFT_OVER: &str = "7z: data after the end of a Deflate stream";
            if self.inflater.unread() > 0 {
                return Err(corrupt(LEFT_OVER));
            }
            return self.input.finish(LEFT_OVER);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::input::testing::{drain, failing, hex, noise, pieces};
    use super::*;
    use crate::formats::common::crc32::crc32;

    fn deflate(stream: Boxed<'_>, variant: Variant, size: u64) -> impl Stream + '_ {
        super::deflate(stream, variant, size, Meter::new(u64::MAX))
    }

    const D1: &str = "4b 4c 1a fd ff 87 c9 a0 ff ff 8f 02 00 bc ff 7f 54 00 e0 01 00 00";

    fn run(packed: &[u8], size: usize, cut: usize) -> (Vec<u8>, Option<String>) {
        drain(deflate(
            pieces(packed, cut),
            Variant::Deflate64,
            size as u64,
        ))
    }

    // 11.3
    #[test]
    fn vectors() {
        for cut in [1, 2, 3, 7, 100] {
            let (out, error) = run(&hex(D1), 65_553, cut);
            assert_eq!(error, None);
            assert_eq!((out.len(), crc32(&out)), (65_553, 0xdc85_af63));
            assert!(out.ends_with(b"cbabababbabab"));
            for (packed, len) in [
                ("4b 1c 05 00 00 00", 4),
                ("4b 1c fd 07 00 00", 259),
                ("4b 1c f9 00 00", 259),
                ("4b 1c fd ff 07 00", 65_539),
                ("03 00", 0),
            ] {
                assert_eq!(run(&hex(packed), len, cut), (vec![b'a'; len], None));
            }
        }
    }

    // A stream of stored blocks and matches, longer than the window and than
    // the pieces.
    fn long_stream() -> (Vec<u8>, Vec<u8>) {
        let (mut packed, mut plain) = (Vec::new(), Vec::new());
        for i in 0..12 {
            let data = noise(i, 60_000 + i as usize * 500);
            let len = data.len() as u16;
            packed.push(0);
            packed.extend_from_slice(&len.to_le_bytes());
            packed.extend_from_slice(&(!len).to_le_bytes());
            packed.extend_from_slice(&data);
            plain.extend_from_slice(&data);
            // D1 without its literals and the final mark: after `ab` come
            // matches of up to 65,538 bytes.
            packed.extend_from_slice(&[0x4a]);
            packed.extend_from_slice(&hex(D1)[1..]);
            let begin = plain.len();
            plain.extend_from_slice(b"ab");
            for (literal, len, distance) in [
                (None, 65_538, 2),
                (Some(b'c'), 4, 65_536),
                (None, 3, 49_152),
                (None, 5, 32_769),
            ] {
                plain.extend(literal);
                for _ in 0..len {
                    plain.push(plain[plain.len() - distance]);
                }
            }
            assert_eq!(plain.len() - begin, 65_553);
        }
        // An empty block for the byte boundary, and the final one.
        packed.extend_from_slice(&[0, 0, 0, 0xff, 0xff, 1, 0, 0, 0xff, 0xff]);
        (packed, plain)
    }

    #[test]
    fn window_reaches_over_pieces() {
        let (packed, plain) = long_stream();
        for cut in [13, 1023, 1024, 1025, 70_000, 1 << 20] {
            let (out, error) = run(&packed, plain.len(), cut);
            assert_eq!(error, None);
            assert!(out == plain, "cut {cut}");
        }
    }

    #[test]
    fn plain_deflate() {
        let packed = hex(D1);
        let (_, error) = drain(deflate(pieces(&packed, 3), Variant::Deflate, 65_553));
        assert!(error.is_some());
        let stream = deflate(pieces(&hex("4b 1c fd 00 00"), 3), Variant::Deflate, 259);
        let (out, _) = drain(stream);
        assert_eq!(out.first(), Some(&b'a'));
    }

    #[test]
    fn malformed() {
        let packed = hex(D1);
        for len in 0..packed.len() {
            let (_, error) = run(&packed[..len], 65_553, 5);
            assert!(error.is_some(), "{len}");
        }
        for (extra, size, reason) in [
            (1, 65_553, "after the end"),
            (0, 65_552, "more"),
            (0, 0, "more"),
            (0, 65_554, "truncated"),
        ] {
            let mut bad = packed.clone();
            bad.resize(bad.len() + extra, 0);
            let (out, error) = run(&bad, size, 5);
            assert_eq!(out.len(), size.min(65_553));
            assert!(error.unwrap().contains(reason), "{size}");
        }
        // Length symbol 286, and a distance before the start.
        for bad in ["4b 1c 0b 00 00", "4b 04 42 00"] {
            let (out, error) = run(&hex(bad), 100, 5);
            assert_eq!(out, b"a", "{bad}");
            assert!(error.is_some());
        }
        let (_, error) = drain(deflate(
            failing(&packed[..9], 2),
            Variant::Deflate64,
            65_553,
        ));
        assert!(error.unwrap().contains("the stage before"));
    }

    #[test]
    fn noise_never_panics() {
        for seed in 0..2000 {
            let mut packed = noise(seed, 400);
            // Neither the final block nor a reserved one.
            packed[0] = packed[0] & !7 | [0, 2, 4][seed as usize % 3];
            let (out, _) = run(&packed, 100_000, 1 + seed as usize % 90);
            assert!(out.len() <= 100_000);
        }
    }
}
