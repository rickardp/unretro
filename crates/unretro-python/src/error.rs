//! Error conversion from unretro to Python exceptions.

use pyo3::exceptions::{PyIOError, PyRuntimeError, PyValueError};
use pyo3::prelude::*;
use unretro::EditErrorKind;

pyo3::create_exception!(
    unretro,
    EditError,
    PyRuntimeError,
    "Archive editing failed."
);

pub(crate) fn edit_error(
    message: String,
    kind: EditErrorKind,
    path: String,
    containers: Vec<String>,
) -> PyErr {
    let kind = match kind {
        EditErrorKind::AlreadyExists => "already_exists",
        EditErrorKind::NotFound => "not_found",
        EditErrorKind::Conflict => "conflict",
        EditErrorKind::Ambiguous => "ambiguous",
        EditErrorKind::InvalidPath => "invalid_path",
        EditErrorKind::UnsupportedMember => "unsupported_member",
        EditErrorKind::UnsupportedPublication => "unsupported_publication",
        EditErrorKind::UnsupportedMetadata => "unsupported_metadata",
        EditErrorKind::SourceChanged => "source_changed",
        EditErrorKind::ResourceLimit => "resource_limit",
        EditErrorKind::InvalidArchive => "invalid_archive",
        EditErrorKind::Io => "io",
        EditErrorKind::PublishedDurabilityUnknown => "published_durability_unknown",
        _ => "unknown",
    };
    Python::with_gil(|py| {
        let err = EditError::new_err(message);
        let value = err.value(py);
        value
            .setattr("kind", kind)
            .and_then(|()| value.setattr("path", path))
            .and_then(|()| value.setattr("containers", containers))
            .err()
            .unwrap_or(err)
    })
}

/// Convert an unretro Error to a Python exception.
#[allow(dead_code)]
pub fn to_py_err(e: unretro::Error) -> PyErr {
    match e {
        unretro::Error::Edit(e) => edit_error(e.to_string(), e.kind, e.path, e.containers),
        unretro::Error::Io(io_err) => PyIOError::new_err(io_err.to_string()),
        unretro::Error::InvalidFormat { message } => PyValueError::new_err(message),
        unretro::Error::EntryNotFound { path } => {
            PyValueError::new_err(format!("Entry not found: {path}"))
        }
        unretro::Error::MaxDepthExceeded => {
            PyRuntimeError::new_err("Maximum container recursion depth exceeded")
        }
        unretro::Error::UnsupportedFormat { format } => {
            PyValueError::new_err(format!("Unsupported format: {format}"))
        }
        unretro::Error::DecompressionError { message } => {
            PyRuntimeError::new_err(format!("Decompression error: {message}"))
        }
        // `unretro::Error` is `#[non_exhaustive]`; map any future variants
        // to a generic runtime error using the upstream Display impl.
        e => PyRuntimeError::new_err(e.to_string()),
    }
}
