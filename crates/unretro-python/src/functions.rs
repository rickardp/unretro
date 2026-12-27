use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::panic::AssertUnwindSafe;
use std::sync::{Arc, Mutex};
use std::thread;

use crossbeam_channel::{Receiver, bounded};
use pyo3::exceptions::{PyFileNotFoundError, PyOSError, PyRuntimeError};
use pyo3::prelude::*;
use pyo3::types::PyList;
use unretro::{
    EntryType, Loader, TraversalDiagnosticCode, VisitAction, VisitReport, parse_virtual_path,
};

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

#[pyclass(name = "WalkResult")]
pub struct PyWalkResult {
    dirpath: String,
    dirnames: Vec<String>,
    filenames: Vec<String>,
}

impl PyWalkResult {
    fn empty(dirpath: String) -> Self {
        Self {
            dirpath,
            dirnames: Vec::new(),
            filenames: Vec::new(),
        }
    }

    fn is_empty(&self) -> bool {
        self.dirnames.is_empty() && self.filenames.is_empty()
    }
}

#[pymethods]
impl PyWalkResult {
    #[getter]
    fn dirpath(&self) -> &str {
        &self.dirpath
    }

    #[getter]
    fn dirnames(&self) -> Vec<String> {
        self.dirnames.clone()
    }

    #[getter]
    fn filenames(&self) -> Vec<String> {
        self.filenames.clone()
    }

    fn __repr__(&self) -> String {
        format!(
            "('{}', {:?}, {:?})",
            self.dirpath, self.dirnames, self.filenames
        )
    }

    fn __len__(&self) -> usize {
        3
    }

    fn __getitem__(&self, py: Python<'_>, idx: isize) -> PyResult<Py<PyAny>> {
        let idx = if idx < 0 { 3 + idx } else { idx };
        match idx {
            0 => Ok(self.dirpath.clone().into_pyobject(py)?.into_any().unbind()),
            1 => Ok(self.dirnames.clone().into_pyobject(py)?.into_any().unbind()),
            2 => Ok(self
                .filenames
                .clone()
                .into_pyobject(py)?
                .into_any()
                .unbind()),
            _ => Err(pyo3::exceptions::PyIndexError::new_err(
                "index out of range",
            )),
        }
    }
}

enum WalkEvent {
    Item(PyWalkResult),
    Warning(String),
}

#[pyclass(name = "WalkIterator")]
pub struct PyWalkIterator {
    receiver: Receiver<Result<WalkEvent, String>>,
    #[allow(dead_code)]
    handle: Option<thread::JoinHandle<()>>,
}

#[pymethods]
impl PyWalkIterator {
    fn __iter__(slf: PyRef<'_, Self>) -> PyRef<'_, Self> {
        slf
    }

    fn __next__(&mut self, py: Python<'_>) -> PyResult<Option<PyWalkResult>> {
        // Release GIL while waiting for next result from background thread
        loop {
            match py.detach(|| self.receiver.recv()) {
                Ok(Ok(WalkEvent::Item(item))) => return Ok(Some(item)),
                Ok(Ok(WalkEvent::Warning(message))) => emit_python_warning(py, &message)?,
                Ok(Err(err)) => return Err(PyRuntimeError::new_err(err)),
                Err(_) => return Ok(None),
            }
        }
    }

    fn __repr__(&self) -> String {
        "WalkIterator(...)".to_string()
    }
}

#[pyfunction]
#[pyo3(signature = (path, *, max_depth=32, topdown=true))]
pub fn walk(
    _py: Python<'_>,
    path: &str,
    max_depth: u32,
    topdown: bool,
) -> PyResult<PyWalkIterator> {
    let path_owned = path.to_string();
    let (sender, receiver) = bounded(16);

    let handle = thread::spawn(move || {
        let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
            run_walk(&path_owned, max_depth, topdown, &sender);
        }));
        if result.is_err() {
            let _ = sender.send(Err("walk traversal thread panicked".to_string()));
        }
        // Channel closes when sender drops, ending the iterator
    });

    Ok(PyWalkIterator {
        receiver,
        handle: Some(handle),
    })
}

fn run_walk(
    path: &str,
    max_depth: u32,
    topdown: bool,
    sender: &crossbeam_channel::Sender<Result<WalkEvent, String>>,
) {
    let mut containers: HashMap<String, (Vec<String>, Vec<String>)> = HashMap::new();
    let mut container_stack: Vec<String> = Vec::new();
    // Bottom-up. Empty folders are known only after the visit, so a container
    // also gets an empty result where it is met, for when it has no entries.
    let mut walked: Vec<PyWalkResult> = Vec::new();
    let start = parse_virtual_path(path);
    let start = start
        .internal_path
        .map(|internal| format!("{}/{internal}", start.archive_path));
    let mut start_is_entry = false;

    let loader = Loader::from_virtual_path(path).with_max_depth(max_depth);

    let report = match loader.visit_with_report(EntryType::All, |entry| {
        let cp = entry.container_path.to_string();
        let name = entry.name().to_string();
        start_is_entry |= start.as_deref() == Some(entry.path);

        // Detect container completion when container_path changes
        if container_stack.last().is_none_or(|top| *top != cp) {
            // Flush completed containers: any on the stack that are NOT
            // ancestors of the new container_path (they've finished).
            while let Some(top) = container_stack.last() {
                if *top == cp || cp.starts_with(&format!("{}/", top)) {
                    break;
                }
                let completed = container_stack.pop().unwrap();
                if let Some((dirnames, filenames)) = containers.remove(&completed) {
                    walked.push(PyWalkResult {
                        dirpath: completed,
                        dirnames,
                        filenames,
                    });
                }
            }

            // Push new container onto the stack
            if container_stack.last().is_none_or(|top| *top != cp) {
                container_stack.push(cp.clone());
            }
        }

        // Add entry to its container's lists
        let entry_map = containers
            .entry(cp)
            .or_insert_with(|| (Vec::new(), Vec::new()));
        if entry.container_format.is_some() {
            entry_map.0.push(name); // dirnames
            walked.push(PyWalkResult::empty(entry.path.to_string()));
        } else {
            entry_map.1.push(name); // filenames
        }

        Ok(VisitAction::Continue)
    }) {
        Ok(report) => report,
        Err(err) => {
            let _ = sender.send(Err(err.to_string()));
            return;
        }
    };

    if let Some(root_failure) = reportable_root_failure(&report) {
        if !topdown {
            for walk_result in walked.into_iter().filter(|result| !result.is_empty()) {
                if sender.send(Ok(WalkEvent::Item(walk_result))).is_err() {
                    return;
                }
            }
        }
        let _ = sender.send(Err(format!(
            "{} ({})",
            root_failure.message, root_failure.path
        )));
        return;
    }

    // Flush remaining containers from the stack (deepest first)
    while let Some(completed) = container_stack.pop() {
        if let Some((dirnames, filenames)) = containers.remove(&completed) {
            walked.push(PyWalkResult {
                dirpath: completed,
                dirnames,
                filenames,
            });
        }
    }
    if let Some(root) = &report.root_container_path {
        walked.push(PyWalkResult::empty(root.clone()));
    }

    let start_folder = start.filter(|start| {
        !start_is_entry && report.empty_directories.iter().any(|path| path == start)
    });
    let results = match start_folder {
        Some(folder) => vec![PyWalkResult::empty(folder)],
        None => with_empty_folders(walked, &report.empty_directories, topdown),
    };
    for walk_result in results {
        if sender.send(Ok(WalkEvent::Item(walk_result))).is_err() {
            return;
        }
    }

    if let Some(message) = report_warning_message("walk", path, &report) {
        let _ = sender.send(Ok(WalkEvent::Warning(message)));
    }
}

/// Adds `folders` to their innermost containers in the bottom-up `walked`,
/// drops the containers that hold nothing, and puts all in the final order.
fn with_empty_folders(
    mut walked: Vec<PyWalkResult>,
    folders: &[String],
    topdown: bool,
) -> Vec<PyWalkResult> {
    let mut folders_of: Vec<Vec<&str>> = vec![Vec::new(); walked.len()];
    for (folder, owner) in folders.iter().zip(innermost_containers(&walked, folders)) {
        if let Some(owner) = owner {
            folders_of[owner].push(folder);
        }
    }

    for (container, folders) in walked.iter_mut().zip(&folders_of) {
        if !folders.is_empty() {
            append_folder_names(&mut container.dirnames, folders.iter().copied());
        }
    }

    let groups = walked
        .into_iter()
        .zip(folders_of)
        .filter(|(container, _)| !container.is_empty());
    let mut results = Vec::new();
    let folder_result = |folder: &str| PyWalkResult::empty(folder.to_string());
    if topdown {
        for (container, folders) in groups.rev() {
            results.push(container);
            results.extend(folders.into_iter().map(folder_result));
        }
    } else {
        for (container, folders) in groups {
            results.extend(folders.into_iter().map(folder_result));
            results.push(container);
        }
    }
    results
}

/// Index in `containers` of the innermost one around each folder. `None` also
/// marks a repeated folder path.
fn innermost_containers(containers: &[PyWalkResult], folders: &[String]) -> Vec<Option<usize>> {
    let path = |index: usize| containers[index].dirpath.as_str();
    let mut by_path: Vec<usize> = (0..containers.len()).collect();
    // Of results for the same path, one with entries comes first and is kept.
    by_path.sort_by(|&a, &b| {
        tree_order(path(a), path(b))
            .then_with(|| containers[a].is_empty().cmp(&containers[b].is_empty()))
    });
    by_path.dedup_by(|a, b| path(*a) == path(*b));

    let mut folder_order: Vec<usize> = (0..folders.len()).collect();
    folder_order.sort_by(|&a, &b| tree_order(&folders[a], &folders[b]));
    folder_order.dedup_by(|a, b| folders[*a] == folders[*b]);

    let mut owners = vec![None; folders.len()];
    let mut pending = by_path.into_iter().peekable();
    let mut around: Vec<usize> = Vec::new();
    for index in folder_order {
        let folder = folders[index].as_str();
        while let Some(container) =
            pending.next_if(|&container| tree_order(path(container), folder).is_lt())
        {
            around.truncate(enclosing(&around, path, path(container)));
            around.push(container);
        }
        around.truncate(enclosing(&around, path, folder));
        owners[index] = around.last().copied();
    }
    owners
}

/// How many of the nested containers `around` still enclose `path`.
fn enclosing<'a>(around: &[usize], path_of: impl Fn(usize) -> &'a str, path: &str) -> usize {
    around
        .iter()
        .rposition(|&container| {
            path.strip_prefix(path_of(container))
                .is_some_and(|rest| rest.starts_with('/'))
        })
        .map_or(0, |last| last + 1)
}

/// Orders paths so that everything below a path directly follows it.
fn tree_order(a: &str, b: &str) -> Ordering {
    let key = |byte: u8| if byte == b'/' { 0 } else { u16::from(byte) + 1 };
    a.bytes().map(key).cmp(b.bytes().map(key))
}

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
