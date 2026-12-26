//! Python handles for a shared archive editing transaction.

use std::sync::{Arc, Mutex, MutexGuard};

use pyo3::exceptions::PyRuntimeError;
use pyo3::prelude::*;
use pyo3::types::PyBytes;
use unretro::{EditContainer, EditLimits, EditTransaction};

use crate::error::to_py_err;

/// Resource limits shared across all levels of one editing transaction.
#[pyclass(name = "EditLimits", module = "unretro", frozen)]
pub(crate) struct PyEditLimits(pub(crate) EditLimits);

#[pymethods]
impl PyEditLimits {
    #[new]
    #[pyo3(signature = (*, max_input_bytes=EditLimits::default().max_input_bytes,
        max_retained_bytes=EditLimits::default().max_retained_bytes,
        max_members=EditLimits::default().max_members,
        max_name_bytes=EditLimits::default().max_name_bytes,
        max_output_bytes=EditLimits::default().max_output_bytes))]
    fn new(
        max_input_bytes: u64,
        max_retained_bytes: u64,
        max_members: usize,
        max_name_bytes: usize,
        max_output_bytes: u64,
    ) -> Self {
        let mut limits = EditLimits::default();
        limits.max_input_bytes = max_input_bytes;
        limits.max_retained_bytes = max_retained_bytes;
        limits.max_members = max_members;
        limits.max_name_bytes = max_name_bytes;
        limits.max_output_bytes = max_output_bytes;
        Self(limits)
    }

    #[getter]
    fn max_input_bytes(&self) -> u64 {
        self.0.max_input_bytes
    }
    #[getter]
    fn max_retained_bytes(&self) -> u64 {
        self.0.max_retained_bytes
    }
    #[getter]
    fn max_members(&self) -> usize {
        self.0.max_members
    }
    #[getter]
    fn max_name_bytes(&self) -> usize {
        self.0.max_name_bytes
    }
    #[getter]
    fn max_output_bytes(&self) -> u64 {
        self.0.max_output_bytes
    }
}

fn closed() -> PyErr {
    PyRuntimeError::new_err("archive transaction has been consumed")
}

/// A view of a container in a transaction. Paths are relative to this container.
#[pyclass(name = "EditContainer", subclass)]
pub struct PyEditContainer {
    state: Arc<Mutex<Option<EditTransaction>>>,
    chain: Vec<String>,
}

impl PyEditContainer {
    fn lock(&self) -> PyResult<MutexGuard<'_, Option<EditTransaction>>> {
        self.state
            .lock()
            .map_err(|_| PyRuntimeError::new_err("archive transaction is unavailable"))
    }

    fn with_container<T>(
        &self,
        action: impl FnOnce(&mut EditContainer<'_>) -> unretro::Result<T>,
    ) -> PyResult<T> {
        let mut state = self.lock()?;
        let root = state.as_mut().ok_or_else(closed)?;
        let result = root
            .container_at(&self.chain)
            .and_then(|mut view| action(&mut view));
        drop(state);
        result.map_err(to_py_err)
    }
}

#[pymethods]
impl PyEditContainer {
    /// Open a child archive in the same transaction.
    fn container(&self, py: Python<'_>, path: &str) -> PyResult<Self> {
        py.detach(|| self.with_container(|view| view.container(path).map(|_| ())))?;
        let mut chain = self.chain.clone();
        chain.push(path.to_owned());
        Ok(Self {
            state: Arc::clone(&self.state),
            chain,
        })
    }

    /// Read the whole member from the staged archive.
    fn read<'py>(&self, py: Python<'py>, path: &str) -> PyResult<Bound<'py, PyBytes>> {
        let bytes = py.detach(|| self.with_container(|view| view.read(path)))?;
        Ok(PyBytes::new(py, &bytes))
    }

    /// Stage a new file.
    fn add(&self, py: Python<'_>, path: &str, data: &[u8]) -> PyResult<()> {
        py.detach(|| self.with_container(|view| view.add(path, data)))
    }

    /// Stage replacement of an existing file.
    fn replace(&self, py: Python<'_>, path: &str, data: &[u8]) -> PyResult<()> {
        py.detach(|| self.with_container(|view| view.replace(path, data)))
    }

    /// Stage deletion of an existing file.
    fn delete(&self, py: Python<'_>, path: &str) -> PyResult<()> {
        py.detach(|| self.with_container(|view| view.delete(path)))
    }
}

/// A root archive and its staged edits.
#[pyclass(name = "EditTransaction", extends = PyEditContainer)]
pub struct PyEditTransaction;

impl PyEditTransaction {
    pub(crate) fn create(py: Python<'_>, root: EditTransaction) -> PyResult<Py<Self>> {
        Py::new(
            py,
            (
                Self,
                PyEditContainer {
                    state: Arc::new(Mutex::new(Some(root))),
                    chain: Vec::new(),
                },
            ),
        )
    }
}

#[pymethods]
impl PyEditTransaction {
    /// Consume the transaction, even on failure, and return the complete archive as bytes.
    /// A directory source raises `ValueError` and stays open.
    fn commit_bytes<'py>(slf: PyRef<'py, Self>, py: Python<'py>) -> PyResult<Bound<'py, PyBytes>> {
        let base = slf.into_super();
        let base = &*base;
        let bytes = py.detach(|| {
            let mut state = base.lock()?;
            let checked = state.as_ref().ok_or_else(closed)?.check_byte_source();
            let root = if checked.is_ok() { state.take() } else { None };
            // Error conversion attaches to the interpreter, so release the lock first.
            drop(state);
            checked.map_err(to_py_err)?;
            let root = root.ok_or_else(closed)?;
            root.commit_bytes().map_err(to_py_err)
        })?;
        Ok(PyBytes::new(py, &bytes))
    }

    /// Publish a filesystem transaction atomically on Linux. Pre-publication failures retain staged edits.
    fn commit(slf: PyRef<'_, Self>, py: Python<'_>) -> PyResult<()> {
        let base = slf.into_super();
        let base = &*base;
        py.detach(|| {
            let mut state = base.lock()?;
            let root = state.take().ok_or_else(closed)?;
            let result = root.commit().map_err(|failure| {
                let (error, root) = failure.into_parts();
                *state = root;
                error
            });
            drop(state);
            result.map_err(to_py_err)
        })
    }
}
