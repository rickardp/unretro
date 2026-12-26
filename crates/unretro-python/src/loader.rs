//! Python bindings for the Loader class.

use std::panic::AssertUnwindSafe;
use std::sync::Arc;
use std::thread;

use crossbeam_channel::bounded;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use unretro::{EntryType, Loader, VisitAction};

use crate::functions::{report_warning_message, reportable_root_failure};
use crate::iterator::{BorrowedEntryInfo, EntryResult, IteratorEvent, PyArchiveIterator};

/// Source of data to load.
#[derive(Clone)]
enum LoaderSource {
    Path(String),
    Bytes { data: Arc<Vec<u8>>, name: String },
}

/// Entry filter configuration.
#[derive(Clone, Default)]
struct EntryFilter {
    path_prefix: Option<String>,
    extensions: Option<Vec<String>>,
}

impl EntryFilter {
    fn matches(&self, entry: &unretro::Entry<'_>) -> bool {
        // Check path prefix
        if let Some(ref prefix) = self.path_prefix {
            if !entry.path.starts_with(prefix) {
                return false;
            }
        }

        // Check extension
        if let Some(ref exts) = self.extensions {
            if let Some(ext) = entry.extension() {
                if !exts.iter().any(|e| e.eq_ignore_ascii_case(ext)) {
                    return false;
                }
            } else {
                return false; // No extension but filter requires one
            }
        }

        true
    }
}

/// Loader for container archives.
///
/// Create a Loader with a path or bytes, optionally configure filters,
/// then iterate to stream entries.
///
/// Example:
///     >>> for entry in unretro.Loader(path="archive.lha"):
///     ...     print(f"{entry.name}: {entry.size} bytes")
///     ...     data = entry.read()
///
///     >>> loader = unretro.Loader(path="disk.img").filter_extension([".mod"])
///     >>> for entry in loader:
///     ...     process(entry)
#[pyclass(name = "Loader", skip_from_py_object)]
#[derive(Clone)]
pub struct PyLoader {
    source: LoaderSource,
    max_depth: u32,
    numeric_identifiers: bool,
    filter: EntryFilter,
}

#[pymethods]
impl PyLoader {
    /// Create a new Loader.
    ///
    /// Args:
    ///     path: Path to the archive file or virtual path (e.g., "archive.zip/inner.lha").
    ///     data: Raw archive data as bytes.
    ///     name: Name/filename when loading from bytes (required with data).
    ///
    /// Raises:
    ///     ValueError: If neither path nor data is provided, or if data is provided without name.
    ///
    /// Example:
    ///     >>> loader = unretro.Loader(path="archive.lha")
    ///     >>> loader = unretro.Loader(data=bytes_data, name="archive.sit")
    #[new]
    #[pyo3(signature = (*, path=None, data=None, name=None))]
    fn new(path: Option<&str>, data: Option<&[u8]>, name: Option<&str>) -> PyResult<Self> {
        let source = match (path, data, name) {
            (Some(p), None, _) => LoaderSource::Path(p.to_string()),
            (None, Some(d), Some(n)) => LoaderSource::Bytes {
                data: Arc::new(d.to_vec()),
                name: n.to_string(),
            },
            (None, Some(_), None) => {
                return Err(PyValueError::new_err(
                    "name is required when loading from data",
                ));
            }
            (Some(_), Some(_), _) => {
                return Err(PyValueError::new_err("Cannot specify both path and data"));
            }
            (None, None, _) => {
                return Err(PyValueError::new_err(
                    "Either path or data must be provided",
                ));
            }
        };

        Ok(Self {
            source,
            max_depth: 32,
            numeric_identifiers: false,
            filter: EntryFilter::default(),
        })
    }

    /// Start a transaction covering the root and its nested archives.
    #[pyo3(signature = (limits=None))]
    fn edit(
        &self,
        py: Python<'_>,
        limits: Option<&crate::edit::PyEditLimits>,
    ) -> PyResult<Py<crate::edit::PyEditTransaction>> {
        if self.filter.path_prefix.is_some() || self.filter.extensions.is_some() {
            return Err(PyValueError::new_err(
                "editing requires an unfiltered loader",
            ));
        }
        let limits = limits.map(|v| v.0).unwrap_or_default();
        if let LoaderSource::Bytes { data, name } = &self.source {
            if data.len() as u64 > limits.max_input_bytes {
                return Err(crate::error::edit_error(
                    format!("{name}: archive exceeds the input byte limit"),
                    unretro::EditErrorKind::ResourceLimit,
                    name.clone(),
                    Vec::new(),
                ));
            }
        }
        let root = py
            .detach(|| {
                let loader = match &self.source {
                    LoaderSource::Path(path) => Loader::from_virtual_path(path),
                    LoaderSource::Bytes { data, name } => {
                        Loader::from_bytes(data.as_ref().clone(), name)
                    }
                };
                loader
                    .with_max_depth(self.max_depth)
                    .with_numeric_identifiers(self.numeric_identifiers)
                    .edit_with_limits(limits)
            })
            .map_err(crate::error::to_py_err)?;
        crate::edit::PyEditTransaction::create(py, root)
    }

    /// Set maximum recursion depth for nested containers.
    ///
    /// Args:
    ///     depth: Maximum depth (default 32).
    ///
    /// Returns:
    ///     A new Loader with the updated setting.
    fn with_max_depth(&self, depth: u32) -> Self {
        Self {
            max_depth: depth,
            ..self.clone()
        }
    }

    /// Name resources by numeric ID instead of by resource name.
    ///
    /// Resource-fork entries are normally named `TYPE/name` when the
    /// resource has a name and `TYPE/#id` otherwise. With this enabled every
    /// resource is `TYPE/#id` (e.g. `CODE/#1`), so callers can address
    /// resources by ID regardless of naming (the CLI's `--numeric`).
    ///
    /// Args:
    ///     numeric: Whether to use numeric identifiers (default True).
    ///
    /// Returns:
    ///     A new Loader with the updated setting.
    #[pyo3(signature = (numeric=true))]
    fn with_numeric_identifiers(&self, numeric: bool) -> Self {
        Self {
            numeric_identifiers: numeric,
            ..self.clone()
        }
    }

    /// Filter entries by path prefix.
    ///
    /// Only entries whose path starts with the prefix will be yielded.
    ///
    /// Args:
    ///     prefix: Path prefix to match.
    ///
    /// Returns:
    ///     A new Loader with the filter applied.
    fn filter_path(&self, prefix: &str) -> Self {
        let mut new_filter = self.filter.clone();
        new_filter.path_prefix = Some(prefix.to_string());
        Self {
            filter: new_filter,
            ..self.clone()
        }
    }

    /// Filter entries by file extension(s).
    ///
    /// Only entries with matching extensions will be yielded.
    /// Comparison is case-insensitive.
    ///
    /// Args:
    ///     extensions: List of extensions to match (without dots, e.g., ["mod", "xm"]).
    ///
    /// Returns:
    ///     A new Loader with the filter applied.
    fn filter_extension(&self, extensions: Vec<String>) -> Self {
        let mut new_filter = self.filter.clone();
        new_filter.extensions = Some(extensions);
        Self {
            filter: new_filter,
            ..self.clone()
        }
    }

    /// Iterate over entries in the archive.
    ///
    /// Spawns a background thread to run the visitor. Uses zero-copy
    /// borrowed data - the visitor blocks until Python reads or drops
    /// each entry.
    ///
    /// Returns:
    ///     An iterator yielding Entry objects.
    fn __iter__(&self) -> PyResult<PyArchiveIterator> {
        // Channel for sending entry info (capacity 1 for slight buffering)
        let (sender, receiver) = bounded(1);

        // Clone config for the background thread
        let source = self.source.clone();
        let max_depth = self.max_depth;
        let numeric = self.numeric_identifiers;
        let filter = self.filter.clone();

        let handle = thread::spawn(move || {
            // Catch panics to prevent Python from hanging forever
            let result = std::panic::catch_unwind(AssertUnwindSafe(|| match &source {
                LoaderSource::Path(p) => {
                    let loader = Loader::from_virtual_path(p)
                        .with_max_depth(max_depth)
                        .with_numeric_identifiers(numeric);
                    run_visitor(loader, &filter, &sender)
                }
                LoaderSource::Bytes { data, name } => {
                    let loader = Loader::from_bytes(Vec::clone(data), name)
                        .with_max_depth(max_depth)
                        .with_numeric_identifiers(numeric);
                    run_visitor(loader, &filter, &sender)
                }
            }));

            // Handle result: Ok(Ok) = success, Ok(Err) = visitor error, Err = panic
            match result {
                Ok(Ok(())) => {} // Success, channel closes naturally
                Ok(Err(e)) => {
                    let _ = sender.send(Err(e));
                }
                Err(_) => {
                    let _ = sender.send(Err("visitor thread panicked".to_string()));
                }
            }
            // Channel closes when sender drops
        });

        Ok(PyArchiveIterator::new(receiver, handle))
    }

    fn __repr__(&self) -> String {
        match &self.source {
            LoaderSource::Path(p) => format!("Loader(path='{p}')"),
            LoaderSource::Bytes { name, .. } => format!("Loader(data=..., name='{name}')"),
        }
    }
}

/// Run the visitor on the loader and send entries through the channel.
///
/// For each entry, we send a BorrowedEntryInfo containing a raw pointer
/// to the data, then block until the Python side signals it's done
/// (by dropping the release_channel sender).
fn run_visitor(
    loader: Loader,
    filter: &EntryFilter,
    sender: &crossbeam_channel::Sender<EntryResult>,
) -> Result<(), String> {
    let report = loader
        .visit_with_report(EntryType::Leaves, |entry| {
            // Apply filter
            if !filter.matches(entry) {
                return Ok(VisitAction::Continue);
            }

            // Create a rendezvous channel for this entry
            // Python will hold the sender; when it drops, we continue
            let (release_tx, release_rx) = bounded::<()>(0);

            // Send entry info with borrowed data pointer
            let info = BorrowedEntryInfo {
                path: entry.path.to_string(),
                container_path: entry.container_path.to_string(),
                data_ptr: entry.data.as_ptr(),
                data_len: entry.data.len(),
                metadata: entry.metadata.cloned(),
                release_channel: release_tx,
            };

            // Send through channel
            if sender.send(Ok(IteratorEvent::Entry(info))).is_err() {
                // Receiver dropped, stop iteration
                return Ok(VisitAction::Handled);
            }

            // Block until Python is done with this entry
            // (release_rx.recv() returns Err when release_tx is dropped)
            let _ = release_rx.recv();

            // Now entry.data will become invalid, but Python has already
            // copied what it needed (or didn't need the data at all)
            Ok(VisitAction::Continue)
        })
        .map_err(|e| e.to_string())?;

    match reportable_root_failure(&report) {
        Some(failure) => Err(format!("{} ({})", failure.message, failure.path)),
        None => {
            if let Some(message) = report_warning_message("Loader", &report.root_path, &report) {
                let _ = sender.send(Ok(IteratorEvent::Warning(message)));
            }
            Ok(())
        }
    }
}
