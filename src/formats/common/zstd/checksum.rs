// XXH64 with seed zero. Zstandard stores the low 32 bits.
use core::num::Wrapping as W;
const P1: W<u64> = W(11400714785074694791);
const P2: W<u64> = W(14029467366897019727);
const P3: W<u64> = W(1609587929392839161);
const P4: W<u64> = W(9650029242287828579);
const P5: W<u64> = W(2870177450012600261);

fn round(acc: W<u64>, word: W<u64>) -> W<u64> {
    W((acc + word * P2).0.rotate_left(31)) * P1
}
fn word(bytes: &[u8]) -> W<u64> {
    W(u64::from_le_bytes(bytes[..8].try_into().unwrap()))
}

pub(super) struct Checksum {
    lanes: [W<u64>; 4],
    tail: [u8; 32],
    len: u64,
}

impl Checksum {
    pub fn new() -> Self {
        Self {
            lanes: [P1 + P2, P2, W(0), -P1],
            tail: [0; 32],
            len: 0,
        }
    }
    pub fn update(&mut self, mut bytes: &[u8]) {
        let mut used = self.len as usize % 32;
        self.len += bytes.len() as u64;
        while !bytes.is_empty() {
            let n = (32 - used).min(bytes.len());
            self.tail[used..used + n].copy_from_slice(&bytes[..n]);
            bytes = &bytes[n..];
            used += n;
            if used == 32 {
                for (lane, chunk) in self.lanes.iter_mut().zip(self.tail.chunks_exact(8)) {
                    *lane = round(*lane, word(chunk));
                }
                used = 0;
            }
        }
    }
    pub fn finish(&self) -> u32 {
        let mut h = P5;
        if self.len >= 32 {
            h = W(0);
            for (lane, shift) in self.lanes.iter().zip([1, 7, 12, 18]) {
                h += W(lane.0.rotate_left(shift));
            }
            for lane in self.lanes {
                h = (h ^ round(W(0), lane)) * P1 + P4;
            }
        }
        h += W(self.len);
        let mut rest = &self.tail[..self.len as usize % 32];
        while rest.len() >= 8 {
            h = W((h ^ round(W(0), word(rest))).0.rotate_left(27)) * P1 + P4;
            rest = &rest[8..];
        }
        if rest.len() >= 4 {
            h ^= W(u32::from_le_bytes(rest[..4].try_into().unwrap()) as u64) * P1;
            h = W(h.0.rotate_left(23)) * P2 + P3;
            rest = &rest[4..];
        }
        for &byte in rest {
            h ^= W(byte as u64) * P5;
            h = W(h.0.rotate_left(11)) * P1;
        }
        h = (h ^ (h >> 33)) * P2;
        h = (h ^ (h >> 29)) * P3;
        (h ^ (h >> 32)).0 as u32
    }
}
