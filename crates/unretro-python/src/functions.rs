use std::panic::AssertUnwindSafe;
use std::sync::{Arc, Mutex};
use std::thread;

use crossbeam_channel::bounded;
use pyo3::exceptions::{PyFileNotFoundError, PyOSError, PyRuntimeError};
use pyo3::prelude::*;
use unretro::{EntryType, Loader, TraversalDiagnosticCode, VisitAction, VisitReport};

use crate::entry::PyEntry;
use crate::iterator::SharedEntryData;
use crate::metadata::PyMetadata;

#[pyfunction]
#[pyo3(signature = (path, *, max_depth=32))]
pub fn open(py: Python<'_>, path: &str, max_depth: u32) -> PyResult<PyEntry> {
    // Use a channel to receive the entry from the visitor thread
    let (sender, receiver) = bounded(1);
    let path_owned = path.to_string();

    let handle = thread::spawn(move || {
        // Catch panics to prevent Python from hanging forever
        let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
            let loader = Loader::from_virtual_path(&path_owned).with_max_depth(max_depth);

            loader.visit_with_report(EntryType::Leaves, |entry| {
                // Create a rendezvous channel for this entry
                let (release_tx, release_rx) = bounded::<()>(0);

                let info = OpenEntryInfo {
                    path: entry.path.to_string(),
                    container_path: entry.container_path.to_string(),
                    data_ptr: entry.data.as_ptr(),
                    data_len: entry.data.len(),
                    metadata: entry.metadata.cloned(),
                    release_channel: release_tx,
                };

                // Send through channel
                if sender.send(Ok(info)).is_err() {
                    return Ok(VisitAction::Handled);
                }

                // Block until Python is done with this entry
                let _ = release_rx.recv();

                // We only want the first entry for open()
                Ok(VisitAction::Handled)
            })
        }));

        // Handle result: Ok(Ok) = traversal done, Ok(Err) = visitor error, Err = panic
        match result {
            Ok(Ok(report)) => {
                if let Some(failure) = reportable_root_failure(&report) {
                    let _ = sender.send(Err(OpenError::from_root_failure(failure)));
                }
            }
            Ok(Err(e)) => {
                let _ = sender.send(Err(OpenError::Runtime(e.to_string())));
            }
            Err(_) => {
                let _ = sender.send(Err(OpenError::Runtime(
                    "visitor thread panicked".to_string(),
                )));
            }
        }
    });

    // Wait for result, releasing GIL
    let result = py.detach(|| receiver.recv());

    match result {
        Ok(Ok(info)) => {
            let shared_data = Arc::new(Mutex::new(SharedEntryData::new(
                info.data_ptr,
                info.data_len,
            )));

            let entry = PyEntry::from_shared_with_handle(
                info.path,
                info.container_path,
                shared_data,
                info.metadata.map(PyMetadata::from),
                Some(info.release_channel),
                Some(handle),
            );
            Ok(entry)
        }
        Ok(Err(err)) => Err(err.into_py_err(path)),
        Err(_) => Err(OpenError::NotFound.into_py_err(path)),
    }
}

pub(crate) enum OpenError {
    NotFound,
    Io(String),
    Runtime(String),
}

impl OpenError {
    pub(crate) fn from_root_failure(failure: &unretro::TraversalDiagnostic) -> Self {
        let message = format!("{} ({})", failure.message, failure.path);
        match failure.code {
            TraversalDiagnosticCode::RootOpenFailed => {
                if std::path::Path::new(&failure.path).exists() {
                    Self::Io(message)
                } else {
                    Self::NotFound
                }
            }
            _ => Self::Runtime(message),
        }
    }

    pub(crate) fn into_message(self, path: &str) -> String {
        match self {
            Self::NotFound => format!("No such file: '{path}'"),
            Self::Io(message) | Self::Runtime(message) => message,
        }
    }

    pub(crate) fn into_py_err(self, path: &str) -> PyErr {
        let to_err = match &self {
            Self::NotFound => PyFileNotFoundError::new_err::<String>,
            Self::Io(_) => PyOSError::new_err::<String>,
            Self::Runtime(_) => PyRuntimeError::new_err::<String>,
        };
        to_err(self.into_message(path))
    }
}

struct OpenEntryInfo {
    path: String,
    container_path: String,
    data_ptr: *const u8,
    data_len: usize,
    metadata: Option<unretro::Metadata>,
    release_channel: crossbeam_channel::Sender<()>,
}

// Safety: Only sent once, visitor is blocked until received
#[allow(unsafe_code)]
unsafe impl Send for OpenEntryInfo {}

/// Root failure that should surface as an exception from entry-yielding APIs.
///
/// A file whose data fork is not a container can still yield native resource
/// fork entries; that is not a failure.
pub(crate) fn reportable_root_failure(
    report: &VisitReport,
) -> Option<&unretro::TraversalDiagnostic> {
    first_root_failure(report).filter(|failure| {
        report.visited_entries == 0
            || failure.code != TraversalDiagnosticCode::RootUnsupportedFormat
    })
}

fn first_root_failure(report: &VisitReport) -> Option<&unretro::TraversalDiagnostic> {
    report
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.is_root_failure())
}

pub(crate) fn report_warning_message(
    operation: &str,
    path: &str,
    report: &VisitReport,
) -> Option<String> {
    let recoverable: Vec<_> = report
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.is_recoverable())
        .collect();

    if recoverable.is_empty() {
        return None;
    }

    let first = recoverable[0];
    Some(format!(
        "unretro.{operation}('{path}') completed with {} recoverable traversal issue(s); first [{:?}] {}: {}",
        recoverable.len(),
        first.code,
        first.path,
        first.message
    ))
}

pub(crate) fn emit_python_warning(py: Python<'_>, message: &str) -> PyResult<()> {
    let warnings = py.import("warnings")?;
    warnings.call_method1("warn", (message,))?;
    Ok(())
}
