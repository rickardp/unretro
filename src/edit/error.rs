use std::fmt;
use std::sync::Arc;

use crate::Error;

/// Programmatic reason for an archive editing failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum EditErrorKind {
    /// A new member would duplicate an existing name.
    AlreadyExists,
    /// The requested member does not exist.
    NotFound,
    /// Two edits or member types conflict.
    Conflict,
    /// A path can identify more than one member.
    Ambiguous,
    /// A name cannot be used safely in the archive.
    InvalidPath,
    /// The member or its format cannot be edited.
    UnsupportedMember,
    /// The source or platform cannot publish an edited file.
    UnsupportedPublication,
    /// The directory exchange is visible, but syncing it to persistent storage failed.
    PublishedDurabilityUnknown,
    /// An archive cannot store requested file attributes, or publication cannot
    /// preserve the source's access controls.
    UnsupportedMetadata,
    /// The source changed after the transaction opened.
    SourceChanged,
    /// The requested edit exceeds a transaction limit.
    ResourceLimit,
    /// An archive being opened or serialized is malformed.
    InvalidArchive,
    /// Reading or writing archive data failed.
    Io,
}

/// A typed error with the chain of containing archives and the affected member.
#[derive(Debug)]
pub struct EditError {
    /// Reason for the failure.
    pub kind: EditErrorKind,
    /// Root archive followed by each entered archive, in order.
    pub containers: Vec<String>,
    /// Member path relative to its containing archive, or source path for publication errors.
    pub path: String,
    detail: String,
    source: Option<Error>,
}

impl EditError {
    pub(crate) fn detail(&self) -> &str {
        &self.detail
    }
}

impl fmt::Display for EditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for container in &self.containers {
            write!(f, "{container} → ")?;
        }
        write!(f, "{}: {}", self.path, self.detail)
    }
}

impl std::error::Error for EditError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.source.as_ref().map(|err| err as _)
    }
}

impl Error {
    #[cfg(target_os = "linux")]
    pub(super) fn published_sync_failure(path: &std::path::Path, source: std::io::Error) -> Self {
        Self::Edit(Box::new(EditError {
            kind: EditErrorKind::PublishedDurabilityUnknown,
            containers: Vec::new(),
            path: path.to_string_lossy().into_owned(),
            detail: format!("directory exchange published, durability unknown: {source}"),
            source: Some(Error::Io(source)),
        }))
    }

    pub(crate) fn edit(kind: EditErrorKind, path: &str, detail: impl Into<String>) -> Self {
        Self::Edit(Box::new(EditError {
            kind,
            containers: Vec::new(),
            path: path.to_owned(),
            detail: detail.into(),
            source: None,
        }))
    }
}

pub(super) struct ArchivePath {
    name: String,
    parent: Option<Arc<Self>>,
}

impl ArchivePath {
    pub(super) fn new(name: &str) -> Arc<Self> {
        Arc::new(Self {
            name: name.to_owned(),
            parent: None,
        })
    }

    pub(super) fn name(&self) -> &str {
        &self.name
    }

    pub(super) fn child(self: &Arc<Self>, name: &str) -> Arc<Self> {
        Arc::new(Self {
            name: name.to_owned(),
            parent: Some(Arc::clone(self)),
        })
    }

    pub(super) fn at_archive(&self, mut err: Error) -> Error {
        if let Some(parent) = &self.parent {
            return parent.error(err, &self.name, EditErrorKind::InvalidArchive);
        }
        if let Error::Edit(e) = &mut err {
            if e.path.is_empty() && e.containers.is_empty() {
                e.path.clone_from(&self.name);
            }
        }
        err
    }

    pub(super) fn error(&self, err: Error, member: &str, fallback: EditErrorKind) -> Error {
        let mut error = match err {
            Error::Edit(e) if !e.containers.is_empty() => return Error::Edit(e),
            Error::Edit(e) => e,
            err => {
                let kind = match &err {
                    Error::Io(_) => EditErrorKind::Io,
                    Error::MaxDepthExceeded => EditErrorKind::ResourceLimit,
                    Error::UnsupportedFormat { .. } => EditErrorKind::UnsupportedMember,
                    _ => fallback,
                };
                Box::new(EditError {
                    kind,
                    containers: Vec::new(),
                    path: member.to_owned(),
                    detail: err.to_string(),
                    source: Some(err),
                })
            }
        };
        error.path = member.to_owned();
        let mut current = Some(self);
        while let Some(c) = current {
            error.containers.push(c.name.clone());
            current = c.parent.as_deref();
        }
        error.containers.reverse();
        Error::Edit(error)
    }
}
