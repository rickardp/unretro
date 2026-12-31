// BCJ2: docs/7z/codecs.md, section 4.

use std::io;

use super::super::bcj2::{PROBABILITY_BITS, find_marker, probability_index};
use super::range::RangeEncoder;
use super::{Next, PIECE, Stage};

pub(super) struct Bcj2<'a> {
    main: Next<'a>,
    // Call, jump and range.
    others: [Next<'a>; 3],
    // The marker that is not decided yet, and what follows it.
    held: Vec<u8>,
    // Of the first byte of `held`.
    position: u64,
    // The byte before it.
    previous: u8,
    size: u64,
    range: RangeEncoder,
    probabilities: [u16; 258],
}

// Output of a piece.
#[derive(Default)]
struct Pieces {
    main: Vec<u8>,
    call: Vec<u8>,
    jump: Vec<u8>,
}

impl<'a> Bcj2<'a> {
    pub(super) fn new(main: Next<'a>, others: [Next<'a>; 3], size: u64) -> Self {
        Self {
            main,
            others,
            held: Vec::new(),
            position: 0,
            previous: 0,
            size,
            range: RangeEncoder::new(),
            probabilities: [1 << (PROBABILITY_BITS - 1); 258],
        }
    }

    fn decide(&mut self, index: usize, taken_out: bool) {
        let range = self.range.range;
        let probability = &mut self.probabilities[index];
        let p = *probability;
        let bound = (range >> PROBABILITY_BITS) * u32::from(p);
        if taken_out {
            *probability = p - (p >> 5);
            self.range.narrow(bound, range - bound);
        } else {
            *probability = p + (((1 << PROBABILITY_BITS) - p) >> 5);
            self.range.narrow(0, bound);
        }
    }

    // The target of a branch that ends at `end`, if it lies within the data and
    // so looks like the address of code: random operands rarely do.
    fn target(&self, operand: [u8; 4], end: u64) -> Option<u32> {
        let distance = i64::from(i32::from_le_bytes(operand));
        let is_near = matches!(operand[3], 0 | 0xff);
        end.checked_add_signed(distance)
            .filter(|&target| is_near && target < self.size)
            .map(|target| target as u32)
    }

    // Takes a piece, and at the end the bytes that wait for more.
    fn convert(&mut self, piece: &[u8], ends: bool) -> io::Result<()> {
        let mut data = std::mem::take(&mut self.held);
        data.extend_from_slice(piece);
        let mut out = Pieces::default();
        out.main.reserve(data.len());
        let mut at = 0;
        while at < data.len() {
            let (run, is_marker) = find_marker(&data[at..], self.previous);
            let end = at + run;
            if !is_marker {
                out.main.extend_from_slice(&data[at..]);
                self.previous = data[end - 1];
                at = end;
                break;
            }
            let marker = data[end - 1];
            let before = if run > 1 {
                data[end - 2]
            } else {
                self.previous
            };
            let operand = data[end..].first_chunk::<4>().copied();
            if operand.is_none() && !ends {
                out.main.extend_from_slice(&data[at..end - 1]);
                self.previous = before;
                at = end - 1;
                break;
            }
            out.main.extend_from_slice(&data[at..end]);
            let after = self.position + end as u64 + 4;
            let target = operand.and_then(|operand| self.target(operand, after));
            self.decide(probability_index(marker, before), target.is_some());
            self.previous = marker;
            at = end;
            if let (Some(target), Some(operand)) = (target, operand) {
                let targets = if marker == 0xe8 {
                    &mut out.call
                } else {
                    &mut out.jump
                };
                targets.extend(target.to_be_bytes());
                self.previous = operand[3];
                at += 4;
            }
        }
        data.drain(..at);
        self.held = data;
        self.position += at as u64;
        self.main.write(&out.main)?;
        let [call, jump, range] = &mut self.others;
        call.write(&out.call)?;
        jump.write(&out.jump)?;
        range.write(&self.range.out)?;
        self.range.out.clear();
        Ok(())
    }
}

impl Stage for Bcj2<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<()> {
        data.chunks(PIECE)
            .try_for_each(|piece| self.convert(piece, false))
    }

    fn finish(mut self: Box<Self>) -> io::Result<()> {
        self.convert(&[], true)?;
        self.range.finish();
        self.others[2].write(&self.range.out)?;
        self.main.finish()?;
        self.others.into_iter().try_for_each(|next| next.finish())
    }
}
