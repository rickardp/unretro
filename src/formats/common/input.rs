// Archive bytes that a container reads while it is visited, and what it notes
// down along the way.

use core::ops::Range;

use crate::compat::Cow;
use crate::error::Result;

pub(crate) trait Input: Send + Sync {
    // Grows while content of unknown size is read for the first time.
    fn len(&self) -> usize;

    // Whether there are at least `end` bytes.
    fn reaches(&self, end: usize) -> Result<bool> {
        Ok(end <= self.len())
    }

    // As much of `range` as there is.
    fn read_up_to(&self, range: Range<usize>) -> Result<Cow<'_, [u8]>> {
        let end = range.end.min(self.len());
        self.read(range.start.min(end)..end)
    }

    // `range` must lie within the input. Cheap only in ascending order.
    fn read(&self, range: Range<usize>) -> Result<Cow<'_, [u8]>>;

    // The same for single files out of order, which may be refused.
    fn lookup(&self, range: Range<usize>) -> Result<Cow<'_, [u8]>> {
        self.read(range)
    }

    // All of it, if it need not be decoded.
    fn as_slice(&self) -> Option<&[u8]> {
        None
    }
}

impl<D: AsRef<[u8]> + Send + Sync> Input for D {
    fn len(&self) -> usize {
        self.as_ref().len()
    }

    fn read(&self, range: Range<usize>) -> Result<Cow<'_, [u8]>> {
        Ok(Cow::Borrowed(&self.as_ref()[range]))
    }

    fn as_slice(&self) -> Option<&[u8]> {
        Some(self.as_ref())
    }
}

// A mutex that is also there without `std`. `action` must not lock it again.
#[cfg(not(all(feature = "no_std", not(feature = "std"))))]
#[derive(Default)]
pub(crate) struct Locked<T>(std::sync::Mutex<T>);

#[cfg(not(all(feature = "no_std", not(feature = "std"))))]
impl<T> Locked<T> {
    pub(crate) const fn new(value: T) -> Self {
        Self(std::sync::Mutex::new(value))
    }

    pub(crate) fn with<R>(&self, action: impl FnOnce(&mut T) -> R) -> R {
        action(
            &mut self
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        )
    }
}

#[cfg(all(feature = "no_std", not(feature = "std")))]
#[derive(Default)]
pub(crate) struct Locked<T> {
    taken: core::sync::atomic::AtomicBool,
    value: core::cell::UnsafeCell<T>,
}

// SAFETY: `with` hands out the value to one caller at a time.
#[cfg(all(feature = "no_std", not(feature = "std")))]
#[allow(unsafe_code)]
unsafe impl<T: Send> Sync for Locked<T> {}

#[cfg(all(feature = "no_std", not(feature = "std")))]
impl<T> Locked<T> {
    pub(crate) const fn new(value: T) -> Self {
        Self {
            taken: core::sync::atomic::AtomicBool::new(false),
            value: core::cell::UnsafeCell::new(value),
        }
    }

    #[allow(unsafe_code)]
    pub(crate) fn with<R>(&self, action: impl FnOnce(&mut T) -> R) -> R {
        use core::sync::atomic::{AtomicBool, Ordering};
        struct Release<'a>(&'a AtomicBool);
        impl Drop for Release<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::Release);
            }
        }
        while self.taken.swap(true, Ordering::Acquire) {
            core::hint::spin_loop();
        }
        let _release = Release(&self.taken);
        // SAFETY: `taken` was clear, so no other reference exists until it is
        // released.
        action(unsafe { &mut *self.value.get() })
    }
}
