use std::collections::HashSet;
use std::panic::AssertUnwindSafe;
use std::sync::{Arc, Mutex};
use std::thread;

use crossbeam_channel::bounded;
use pyo3::exceptions::{PyFileNotFoundError, PyOSError, PyRuntimeError};
use pyo3::prelude::*;
use pyo3::types::PyList;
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
        Ok(Err(OpenError::Runtime(message))) => Err(PyRuntimeError::new_err(message)),
        Ok(Err(OpenError::Io(message))) => Err(PyOSError::new_err(message)),
        Ok(Err(OpenError::NotFound)) | Err(_) => Err(PyFileNotFoundError::new_err(format!(
            "No such file: '{path}'"
        ))),
    }
}

enum OpenError {
    NotFound,
    Io(String),
    Runtime(String),
}

impl OpenError {
    fn from_root_failure(failure: &unretro::TraversalDiagnostic) -> Self {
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

/// Appends the last component of each folder path, unless already listed.
fn append_folder_names<'a>(names: &mut Vec<String>, folders: impl Iterator<Item = &'a str>) {
    let mut seen: HashSet<String> = names.iter().cloned().collect();
    for folder in folders {
        let name = folder.rsplit('/').next().unwrap_or(folder);
        if seen.insert(name.to_string()) {
            names.push(name.to_string());
        }
    }
}

#[pyfunction]
#[pyo3(signature = (path))]
pub fn listdir(py: Python<'_>, path: &str) -> PyResult<Py<PyList>> {
    let target_container = path.to_string();

    // Release GIL during archive traversal to allow other Python threads to run
    let (entries, report) = py
        .detach(move || -> unretro::Result<(Vec<String>, VisitReport)> {
            let mut entries: Vec<String> = Vec::new();

            // Use max_depth=1 to only see immediate children
            let loader = Loader::from_virtual_path(&target_container).with_max_depth(1);

            let report = loader.visit_with_report(EntryType::All, |entry| {
                // Only include direct children of the target container
                if entry.container_path == target_container {
                    entries.push(entry.name().to_string());
                }
                Ok(VisitAction::Continue)
            })?;

            // At this depth all empty folders are in the root container.
            if report.root_container_path.as_deref() == Some(target_container.as_str()) {
                append_folder_names(
                    &mut entries,
                    report.empty_directories.iter().map(String::as_str),
                );
            }

            Ok((entries, report))
        })
        .map_err(|e: unretro::Error| PyRuntimeError::new_err(e.to_string()))?;

    if let Some(root_failure) = reportable_root_failure(&report) {
        return Err(PyRuntimeError::new_err(format!(
            "{} ({})",
            root_failure.message, root_failure.path
        )));
    }

    if let Some(message) = report_warning_message("listdir", path, &report) {
        emit_python_warning(py, &message)?;
    }

    Ok(PyList::new(py, entries)?.unbind())
}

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
