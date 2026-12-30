//! What could not be read, by kind.

use core::cell::RefCell;
use core::sync::atomic::{AtomicUsize, Ordering};

use crate::compat::{String, Vec, format};

const MAX_EXAMPLES: usize = 8;

type Kind = (&'static str, Vec<String>, usize);

#[derive(Default)]
pub(super) struct Problems {
    kinds: RefCell<Vec<Kind>>,
    counts: RefCell<Vec<String>>,
}

impl Problems {
    // `example` must not report anything itself.
    pub(super) fn add(&self, kind: &'static str, example: impl FnOnce() -> String) {
        let mut kinds = self.kinds.borrow_mut();
        let at = kinds.iter().position(|(known, ..)| *known == kind);
        let at = at.unwrap_or_else(|| {
            kinds.push((kind, Vec::new(), 0));
            kinds.len() - 1
        });
        let (_, examples, count) = &mut kinds[at];
        *count += 1;
        if examples.len() < MAX_EXAMPLES {
            examples.push(example());
        }
    }

    pub(super) fn count(&self, kind: &'static str, count: usize) {
        if count > 0 {
            self.counts.borrow_mut().push(format!("{kind}: {count}"));
        }
    }

    pub(super) fn describe(&self) -> Vec<String> {
        let kinds = self.kinds.borrow();
        let kinds = kinds.iter().map(|(kind, examples, count)| {
            let more = match count - examples.len() {
                0 => String::new(),
                more => format!(" and {more} more"),
            };
            format!("{kind}: '{}'{more}", examples.join("', '"))
        });
        kinds.chain(self.counts.borrow().iter().cloned()).collect()
    }
}

// The same for what is only found while visiting: how often, and an index of
// the first case.
#[derive(Default)]
pub(super) struct Tally {
    count: AtomicUsize,
    first: AtomicUsize,
}

impl Tally {
    pub(super) fn set(&self, count: usize, first: usize) {
        self.count.store(count, Ordering::Relaxed);
        self.first.store(first, Ordering::Relaxed);
    }

    pub(super) fn get(&self) -> (usize, usize) {
        (
            self.count.load(Ordering::Relaxed),
            self.first.load(Ordering::Relaxed),
        )
    }
}
