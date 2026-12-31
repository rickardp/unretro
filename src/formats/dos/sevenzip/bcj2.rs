// BCJ2: docs/7z/codecs.md, section 4.

use super::input::{Bytes, Decode, STEP, Stage, corrupt, reserve};
use super::stream::{Boxed, Stream, TRUNCATED};
use crate::compat::Vec;
use crate::error::Result;
use crate::formats::common::ppmd::ByteSource;

const TOP: u32 = 1 << 24;
pub(super) const PROBABILITY_BITS: u32 = 11;

struct Bcj2<'a> {
    main: Bytes<'a>,
    call: Bytes<'a>,
    jump: Bytes<'a>,
    decisions: Bytes<'a>,
    left: u64,
    position: u32,
    previous: u8,
    started: bool,
    range: u32,
    code: u32,
    probabilities: [u16; 258],
}

// `inputs` in the order of the coder: main, call, jump, range. `size` is that
// of the output. After the last byte the stream fails if an input is not used
// up as it should be.
pub(super) fn bcj2(inputs: [Boxed<'_>; 4], size: u64) -> impl Stream + '_ {
    let [main, call, jump, decisions] = inputs.map(Bytes::new);
    Stage::new(Bcj2 {
        main,
        call,
        jump,
        decisions,
        left: size,
        position: 0,
        previous: 0,
        started: false,
        range: u32::MAX,
        code: 0,
        probabilities: [1 << (PROBABILITY_BITS - 1); 258],
    })
}

// Length of `piece` up to and including its first marker, and whether there
// is one.
#[inline]
pub(super) fn find_marker(piece: &[u8], mut previous: u8) -> (usize, bool) {
    for (i, &byte) in piece.iter().enumerate() {
        if byte & 0xfe == 0xe8 || (previous == 0x0f && byte & 0xf0 == 0x80) {
            return (i + 1, true);
        }
        previous = byte;
    }
    (piece.len(), false)
}

// 4.2, for a marker and the byte before it.
pub(super) fn probability_index(marker: u8, before: u8) -> usize {
    match marker {
        0xe8 => 2 + usize::from(before),
        0xe9 => 1,
        _ => 0,
    }
}

impl Bcj2<'_> {
    fn decision_byte(&mut self) -> Result<u8> {
        match self.decisions.next_byte() {
            Some(byte) => Ok(byte),
            None => Err(self.decisions.blame(corrupt(TRUNCATED))),
        }
    }

    fn start(&mut self) -> Result<()> {
        self.started = true;
        let first = self.decision_byte()?;
        for _ in 0..4 {
            self.code = (self.code << 8) | u32::from(self.decision_byte()?);
        }
        if first != 0 || self.code == u32::MAX {
            return Err(corrupt("7z: bad start of BCJ2 range data"));
        }
        Ok(())
    }

    fn decide(&mut self, index: usize) -> Result<bool> {
        let probability = &mut self.probabilities[index];
        let p = *probability;
        let bound = (self.range >> PROBABILITY_BITS) * u32::from(p);
        let taken_out = self.code >= bound;
        if taken_out {
            self.code -= bound;
            self.range -= bound;
            *probability = p - (p >> 5);
        } else {
            self.range = bound;
            *probability = p + (((1 << PROBABILITY_BITS) - p) >> 5);
        }
        if self.range < TOP {
            self.range <<= 8;
            self.code = (self.code << 8) | u32::from(self.decision_byte()?);
        }
        Ok(taken_out)
    }

    fn finish(&mut self) -> Result<()> {
        if self.code != 0 {
            return Err(corrupt("7z: BCJ2 range data does not end properly"));
        }
        for input in [
            &mut self.main,
            &mut self.call,
            &mut self.jump,
            &mut self.decisions,
        ] {
            input.finish("7z: data after the end of a BCJ2 stream")?;
        }
        Ok(())
    }
}

impl Decode for Bcj2<'_> {
    fn fill(&mut self, out: &mut Vec<u8>) -> Result<()> {
        if !self.started {
            self.start()?;
        }
        if self.left == 0 {
            return self.finish();
        }
        reserve(out, STEP + 4)?;
        while self.left > 0 && out.len() < STEP {
            let piece = self.main.peek();
            if piece.is_empty() {
                return Err(self.main.blame(corrupt(TRUNCATED)));
            }
            let len = piece.len().min(STEP - out.len());
            let len = usize::try_from(self.left).map_or(len, |left| left.min(len));
            let (run, marker) = find_marker(&piece[..len], self.previous);
            let copied = &piece[..run];
            out.extend_from_slice(copied);
            let before = match copied {
                [.., before, _] => *before,
                _ => self.previous,
            };
            let last = copied.last().copied().unwrap_or_default();
            self.main.skip(run);
            self.previous = last;
            self.left -= run as u64;
            self.position = self.position.wrapping_add(run as u32);
            if !marker {
                continue;
            }

            if !self.decide(probability_index(last, before))? {
                continue;
            }
            if self.left < 4 {
                return Err(corrupt("7z: BCJ2 operand reaches past the end"));
            }
            let targets = if last == 0xe8 {
                &mut self.call
            } else {
                &mut self.jump
            };
            let Some(target) = targets.u32() else {
                return Err(targets.blame(corrupt(TRUNCATED)));
            };
            self.left -= 4;
            self.position = self.position.wrapping_add(4);
            let operand = target.wrapping_sub(self.position).to_le_bytes();
            out.extend_from_slice(&operand);
            self.previous = operand[3];
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::input::testing::{drain, failing, hex, noise, pieces};
    use super::*;
    use crate::formats::common::crc32::crc32;

    // 11.1: main, call, jump, range, output.
    const B1: [&str; 5] = [
        "90 e8 0f 84 e9 55 e8 0f e8 90 90 90 90 e9",
        "00 00 00 1a 00 00 00 01",
        "00 00 00 06 00 00 00 1b",
        "00 ef ff fc 00",
        "90 e8 14 00 00 00 0f 84 fa ff ff ff e9 0a 00 00 00 55 e8 ea ff ff ff 0f e8 90 90 90 90 e9",
    ];
    const B2: [&str; 5] = [
        "e8 82 e8 0f 0f 8f 00 00 00 e9 e9 e8",
        "0f 03 02 06 ff ff ff ff",
        "e8 00 00 1a 80 00 00 1a",
        "00 e3 fe fc 00",
        "e8 01 02 03 0f 82 10 00 00 e8 e8 f0 ff ff ff 0f 0f 8f 00 00 00 e9 e9 ff ff ff 7f e8",
    ];
    const B3: [&str; 5] = ["e9", "", "", "00 00 00 00 00", "e9"];

    fn run(inputs: &[Vec<u8>], size: usize, cut: usize) -> (Vec<u8>, Option<String>) {
        let stream = |i: usize| pieces(&inputs[i], cut);
        drain(bcj2(
            [stream(0), stream(1), stream(2), stream(3)],
            size as u64,
        ))
    }

    #[test]
    fn vectors() {
        let crcs = [0xec79_09fb, 0x0274_89ce, crc32(&[0xe9])];
        for (vector, crc) in [B1, B2, B3].iter().zip(crcs) {
            let streams = vector.map(hex);
            assert_eq!(crc32(&streams[4]), crc);
            for cut in [1, 2, 3, 5, 100] {
                let (out, error) = run(&streams[..4], streams[4].len(), cut);
                assert_eq!((out, error), (streams[4].clone(), None), "cut {cut}");
            }
        }
        let empty = [vec![], vec![], vec![], vec![0; 5]];
        assert_eq!(run(&empty, 0, 1), (vec![], None));
    }

    // Undoes the filter's own conversion, with every marker taken out at the
    // positions around the end of a piece.
    #[test]
    fn output_pieces_are_seamless() {
        // Without decisions for 1 all markers stay as they are.
        let plain: Vec<u8> = noise(7, 3 * STEP + 11)
            .into_iter()
            .map(|b| if b == 0xe9 || b == 0xe8 { 0 } else { b & 0x7f })
            .collect();
        for shift in 0..8 {
            let mut main = plain.clone();
            // One marker, whose operand reaches over the end of the first piece.
            main[STEP - shift] = 0xe8;
            // code >= bound at the first decision: taken out.
            let range = vec![0, 0x80, 0, 0, 0, 0, 0];
            let call = vec![1, 2, 3, 4];
            let size = main.len() + 4;
            let (out, _) = run(&[main.clone(), call, vec![], range], size, 1000);
            assert_eq!(out.len(), size);
            let end = STEP - shift + 5;
            assert_eq!(out[..end - 4], main[..end - 4]);
            let operand = 0x0102_0304u32.wrapping_sub(end as u32);
            assert_eq!(out[end - 4..end], operand.to_le_bytes());
            assert_eq!(out[end..], main[end - 4..]);
        }
    }

    #[test]
    fn malformed() {
        let good = B1.map(hex);
        let size = good[4].len();
        // The bytes before the error come out.
        for (which, len, produced) in [(0, 13, 29), (1, 7, 19), (2, 0, 8), (3, 4, 0), (3, 0, 0)] {
            let mut bad = good.clone();
            bad[which].truncate(len);
            let (out, error) = run(&bad[..4], size, 3);
            assert_eq!(out, good[4][..produced], "input {which} cut to {len}");
            assert!(error.unwrap().contains("truncated"));
        }
        for which in 0..4 {
            let mut bad = good.clone();
            bad[which].push(0);
            let (out, error) = run(&bad[..4], size, 3);
            assert_eq!(out, good[4]);
            assert!(error.unwrap().contains("after the end"));
        }
        // Operand past the end, bad starts, code not 0 at the end.
        let (out, error) = run(&good[..4], 5, 3);
        assert_eq!(out, good[4][..2]);
        assert!(error.unwrap().contains("past the end"));
        for start in ["01 00 00 00 00", "00 ff ff ff ff"] {
            let mut bad = good.clone();
            bad[3] = hex(start);
            assert!(run(&bad[..4], size, 3).1.unwrap().contains("bad start"));
        }
        let mut bad = good.clone();
        bad[3][4] = 1;
        let (out, error) = run(&bad[..4], size, 3);
        assert_eq!(out, good[4]);
        assert!(error.unwrap().contains("end properly"));

        // An error of a stage before takes precedence.
        let stream = |i: usize| pieces(&good[i], 9);
        let inputs = [stream(0), failing(&good[1][..5], 2), stream(2), stream(3)];
        let (out, error) = drain(bcj2(inputs, size as u64));
        assert_eq!(out, good[4][..19]);
        assert!(error.unwrap().contains("the stage before"));
    }

    #[test]
    fn noise_never_panics() {
        for seed in 0..400 {
            let mut inputs = [0, 1, 2, 3].map(|i| noise(seed * 4 + i, 300));
            for byte in &mut inputs[0] {
                *byte = [0xe8, 0xe9, 0x0f, 0x85][usize::from(*byte & 3)];
            }
            inputs[3][0] = 0;
            let (out, _) = run(&inputs, 700, 1 + seed as usize % 50);
            assert!(out.len() <= 700);
        }
    }
}
