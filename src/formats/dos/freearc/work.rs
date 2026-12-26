// Work that decoding part of an archive may take, in decoded bytes.

use core::cell::Cell;

use super::codec::{Decoded, NO_BUDGET};

// Opening a decoder, or a block with a model of its own.
const SETUP: u64 = 4096;
// Bytes of an initialised table that cost as much as one decoded byte.
const TABLE: u64 = 64;

pub(super) struct Work(Cell<u64>);

impl Work {
    pub(super) const fn new(bytes: u64) -> Self {
        Self(Cell::new(bytes))
    }

    pub(super) fn left(&self) -> u64 {
        self.0.get()
    }

    // Once it does not suffice, nothing more can be charged.
    pub(super) fn charge(&self, bytes: u64) -> Decoded<()> {
        let left = self.left().checked_sub(bytes);
        self.0.set(left.unwrap_or(0));
        left.map(drop).ok_or(NO_BUDGET)
    }

    pub(super) fn setup(&self) -> Decoded<()> {
        self.charge(SETUP)
    }

    pub(super) fn table(&self, bytes: usize) -> Decoded<()> {
        self.charge(bytes as u64 / TABLE)
    }
}
