//! Resource accounting shared by all levels of an edit transaction.

use crate::{EditErrorKind, Error, Result};
use std::sync::{Arc, Mutex};

/// Limits for one whole-file edit transaction, shared across nested archives.
///
/// Start from [`EditLimits::default`] and set the fields to change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct EditLimits {
    /// Maximum size of the original root snapshot.
    pub max_input_bytes: u64,
    /// Aggregate capacity of retained decoded buffers and staged file contents.
    ///
    /// Does not cover commit. Writing attributes that the format stores itself
    /// then takes up to a few more buffers of the size of the encoded archive,
    /// each within `max_output_bytes`, for one nested archive at a time.
    pub max_retained_bytes: u64,
    /// Total number of indexed and added members.
    pub max_members: usize,
    /// Aggregate byte length of member names, aliases, and retained archive context names.
    pub max_name_bytes: usize,
    /// Total bytes emitted in one commit, including nested intermediate archives.
    pub max_output_bytes: u64,
}

impl Default for EditLimits {
    fn default() -> Self {
        Self {
            max_input_bytes: crate::MAX_DECOMPRESSED_SIZE,
            max_retained_bytes: 512 * 1024 * 1024,
            max_members: 1_000_000,
            max_name_bytes: 64 * 1024 * 1024,
            max_output_bytes: crate::MAX_DECOMPRESSED_SIZE,
        }
    }
}

#[derive(Default)]
struct Usage {
    members: usize,
    names: usize,
    retained: u64,
}

pub(crate) struct Budget {
    pub(super) limits: EditLimits,
    total: Arc<Mutex<Usage>>,
    local: Usage,
}

impl Budget {
    pub(crate) fn new(limits: EditLimits) -> Self {
        Self {
            limits,
            total: Arc::default(),
            local: Usage::default(),
        }
    }

    pub(crate) fn child(&self) -> Self {
        Self {
            limits: self.limits,
            total: self.total.clone(),
            local: Usage::default(),
        }
    }

    pub(super) fn local_retained(&self) -> u64 {
        self.local.retained
    }

    #[cfg(any(feature = "dos", feature = "macintosh"))]
    pub(crate) fn max_output_bytes(&self) -> u64 {
        self.limits.max_output_bytes
    }

    pub(crate) fn remaining_retained(&self) -> u64 {
        self.limits.max_retained_bytes - self.total.lock().unwrap().retained
    }

    pub(crate) fn check_members(&self, count: usize) -> Result<()> {
        if count > self.limits.max_members - self.total.lock().unwrap().members {
            return Err(limit_error("member count"));
        }
        Ok(())
    }

    pub(crate) fn charge(&mut self, members: usize, names: usize, retained: u64) -> Result<()> {
        let mut total = self.total.lock().unwrap();
        if members > self.limits.max_members - total.members {
            return Err(limit_error("member count"));
        }
        if names > self.limits.max_name_bytes - total.names {
            return Err(limit_error("member names"));
        }
        if retained > self.limits.max_retained_bytes - total.retained {
            return Err(limit_error("retained payloads"));
        }
        total.members += members;
        total.names += names;
        total.retained += retained;
        self.local.members += members;
        self.local.names += names;
        self.local.retained += retained;
        Ok(())
    }

    // Return the space of a staged buffer that was dropped or replaced.
    pub(super) fn release(&mut self, members: usize, names: usize, retained: u64) {
        let mut total = self.total.lock().unwrap();
        total.members -= members;
        total.names -= names;
        total.retained -= retained;
        self.local.members -= members;
        self.local.names -= names;
        self.local.retained -= retained;
    }
}

impl Drop for Budget {
    fn drop(&mut self) {
        let mut total = self.total.lock().unwrap();
        total.members -= self.local.members;
        total.names -= self.local.names;
        total.retained -= self.local.retained;
    }
}

pub(crate) fn limit_error(resource: &str) -> Error {
    Error::edit(
        EditErrorKind::ResourceLimit,
        "",
        format!("edit transaction exceeds limit for {resource}"),
    )
}
