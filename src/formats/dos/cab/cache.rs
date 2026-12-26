use core::ops::Range;
#[cfg(not(all(feature = "no_std", not(feature = "std"))))]
use std::sync::Mutex;

use crate::compat::Vec;

// Decoded contents of the folder looked into last, so that several lookups in
// a solid folder decode it once. Without `std` there is no lock to keep them
// behind, and each lookup decodes anew.
#[derive(Default)]
pub(super) struct FolderCache {
    #[cfg(not(all(feature = "no_std", not(feature = "std"))))]
    last: Mutex<Option<(usize, Vec<u8>)>>,
}

impl FolderCache {
    // Copies `range` out of folder `index`, which `decode` gives as far as it
    // can be read.
    pub(super) fn copy(
        &self,
        index: usize,
        range: Range<usize>,
        decode: impl FnOnce() -> Vec<u8>,
    ) -> Option<Vec<u8>> {
        #[cfg(not(all(feature = "no_std", not(feature = "std"))))]
        {
            let mut last = self.last.lock().ok()?;
            if last.as_ref().is_none_or(|(cached, _)| *cached != index) {
                // Frees the old contents first.
                *last = None;
                *last = Some((index, decode()));
            }
            copy_of(last.as_ref()?.1.get(range)?)
        }
        #[cfg(all(feature = "no_std", not(feature = "std")))]
        {
            let _ = index;
            copy_of(decode().get(range)?)
        }
    }
}

pub(super) fn copy_of(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut copy = Vec::new();
    copy.try_reserve_exact(bytes.len()).ok()?;
    copy.extend_from_slice(bytes);
    Some(copy)
}
