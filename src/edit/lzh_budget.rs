//! LHA and ARJ readers share the decoded allowance across all records.

use super::{Payload, budget::limit_error};
use crate::{Result, limits::OutputBudget};
use std::collections::BTreeMap;

pub(crate) struct MemberSize {
    pub(crate) packed: usize,
    pub(crate) decoded: u64,
    pub(crate) name_charge: usize,
    pub(crate) stored: bool,
    pub(crate) possible_retry: bool,
}

pub(crate) struct ReadBudget {
    ratio: u64,
    covered: usize,
    decoded: u64,
    possible_retry: u64,
}

impl ReadBudget {
    pub(crate) fn plan(
        covered: usize,
        ratio: u64,
        records: impl Iterator<Item = (usize, MemberSize)>,
        changes: &BTreeMap<usize, Payload<'_>>,
        additions: impl Iterator<Item = (usize, usize)>,
        packed_size: impl Fn(usize, &Payload<'_>) -> Result<usize>,
    ) -> Result<Self> {
        let mut budget = Self {
            ratio,
            covered,
            decoded: 0,
            possible_retry: 0,
        };
        let mut compressed_changes = Vec::new();
        for (index, record) in records {
            let decoded = if let Some(payload) = changes.get(&index) {
                budget.covered -= record.packed;
                if record.stored {
                    budget.covered = budget.covered.saturating_add(payload.len());
                } else {
                    let minimum = payload.len().div_ceil(ratio as usize);
                    budget.covered = budget.covered.saturating_add(minimum);
                    compressed_changes.push((index, minimum));
                }
                payload.len() as u64
            } else {
                if record.possible_retry {
                    budget.possible_retry = budget.possible_retry.saturating_add(record.decoded);
                }
                record.decoded
            };
            budget.decoded = budget
                .decoded
                .saturating_add(decoded)
                .saturating_add(record.name_charge as u64);
        }
        for (packed, decoded) in additions {
            budget.covered = budget.covered.saturating_add(packed);
            budget.decoded = budget.decoded.saturating_add(decoded as u64);
        }
        // Most archives fit even before counting compressed replacements. Measure their
        // actual sizes only if that could spare an untouched record from being rewritten.
        for (index, minimum) in compressed_changes {
            if !budget.needs_retry_check() {
                break;
            }
            budget.covered = budget
                .covered
                .saturating_add(packed_size(index, &changes[&index])?.saturating_sub(minimum));
        }
        Ok(budget)
    }

    pub(crate) fn needs_retry_check(&self) -> bool {
        self.decoded.saturating_add(self.possible_retry)
            > OutputBudget::for_input(self.covered, self.ratio).remaining()
    }

    #[cfg(feature = "amiga")]
    pub(crate) fn checked_retry(&mut self, size: u64, retried: bool) {
        self.possible_retry -= size;
        if retried {
            self.decoded = self.decoded.saturating_add(size);
        }
    }

    #[cfg(feature = "amiga")]
    pub(crate) fn removed_retry(&mut self, size: u64) {
        self.decoded -= size;
    }

    fn short(&self) -> bool {
        self.decoded > OutputBudget::for_input(self.covered, self.ratio).remaining()
    }

    pub(crate) fn needs_repack(&self, decoded: u64, packed: usize) -> bool {
        self.short() && decoded.div_ceil(self.ratio) > packed as u64
    }

    pub(crate) fn repacked(&mut self, old: usize, new: usize) {
        self.covered = (self.covered - old).saturating_add(new);
    }

    pub(crate) fn finish(&self) -> Result<()> {
        if self.short() {
            return Err(limit_error("archive reader output budget"));
        }
        Ok(())
    }
}
