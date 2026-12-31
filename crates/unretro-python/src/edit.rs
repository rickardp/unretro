//! Python handles for a shared archive editing transaction.

use std::sync::{Arc, Mutex, MutexGuard};

use pyo3::exceptions::{PyOverflowError, PyRuntimeError, PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyBool, PyBytes, PyDict, PyString};
use unretro::{EditContainer, EditLimits, EditTransaction, FileAttributes, Timestamp};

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

fn wrong_type(key: &str, expected: &str, value: &Bound<'_, PyAny>) -> PyErr {
    match value.get_type().name() {
        Ok(name) => PyTypeError::new_err(format!("{key} must be {expected}, not {name}")),
        Err(error) => error,
    }
}

/// An integer from 0 to `max`. Python takes `True` as 1; this does not.
fn unsigned<T: TryFrom<i64>>(key: &str, value: &Bound<'_, PyAny>, max: &str) -> PyResult<T> {
    T::try_from(integer(key, value)?).map_err(|_| out_of_range(key, max))
}

fn out_of_range(key: &str, max: &str) -> PyErr {
    PyValueError::new_err(format!("{key} must be from 0 to {max}"))
}

fn integer(key: &str, value: &Bound<'_, PyAny>) -> PyResult<i64> {
    if value.is_instance_of::<PyBool>() {
        return Err(wrong_type(key, "an integer", value));
    }
    value.extract().map_err(|error: PyErr| {
        let py = value.py();
        if error.is_instance_of::<PyTypeError>(py) {
            wrong_type(key, "an integer", value)
        } else if error.is_instance_of::<PyOverflowError>(py) {
            PyValueError::new_err(format!("{key} is out of range"))
        } else {
            error
        }
    })
}

fn boolean(key: &str, value: &Bound<'_, PyAny>) -> PyResult<bool> {
    value
        .extract()
        .map_err(|_| wrong_type(key, "True or False", value))
}

/// Four bytes, four ASCII characters or the `0x` form `Metadata` reports.
fn os_type(key: &str, value: &Bound<'_, PyAny>) -> PyResult<[u8; 4]> {
    let code = if let Ok(bytes) = value.cast::<PyBytes>() {
        bytes.as_bytes().try_into().ok()
    } else if value.is_instance_of::<PyString>() {
        let text: String = value.extract()?;
        match text.strip_prefix("0x") {
            Some(hex) if hex.len() == 8 && hex.bytes().all(|b| b.is_ascii_hexdigit()) => {
                u32::from_str_radix(hex, 16).ok().map(u32::to_be_bytes)
            }
            _ if text.is_ascii() => text.as_bytes().try_into().ok(),
            _ => None,
        }
    } else {
        return Err(wrong_type(key, "a string or bytes", value));
    };
    code.ok_or_else(|| {
        PyValueError::new_err(format!("{key} must be 4 ASCII characters or 4 bytes"))
    })
}

/// Permission bits, or a string as `Metadata` reports it.
fn mode(key: &str, value: &Bound<'_, PyAny>) -> PyResult<u32> {
    if !value.is_instance_of::<PyString>() {
        let bits = match integer(key, value) {
            Err(error) if error.is_instance_of::<PyTypeError>(value.py()) => {
                return Err(wrong_type(key, "an integer or a string", value));
            }
            bits => bits?,
        };
        return u32::try_from(bits)
            .ok()
            .filter(|&bits| bits <= 0o777)
            .ok_or_else(|| out_of_range(key, "0o777"));
    }
    let text: String = value.extract()?;
    mode_bits(&text).ok_or_else(|| {
        PyValueError::new_err(format!(
            "invalid mode string {text:?}, expected the form '-rw-r--r--'"
        ))
    })
}

// The type and the setuid, setgid and sticky bits are checked, then dropped.
fn mode_bits(text: &str) -> Option<u32> {
    let (kind, permissions) = text.as_bytes().split_first()?;
    if !b"-bcdlps".contains(kind) || permissions.len() != 9 {
        return None;
    }
    let mut bits = 0;
    for (i, &letter) in permissions.iter().enumerate() {
        let set = match (i, letter) {
            (_, b'-') | (2 | 5, b'S') | (8, b'T') => false,
            (2 | 5, b's') | (8, b't') => true,
            _ if letter == b"rwx"[i % 3] => true,
            _ => return None,
        };
        bits = bits << 1 | u32::from(set);
    }
    Some(bits)
}

/// Collect the attribute keywords, which are named like the `Metadata` properties.
fn attributes(keywords: Option<&Bound<'_, PyDict>>) -> PyResult<FileAttributes> {
    let mut out = FileAttributes::new();
    let (mut modified_local, mut created_local) = (false, false);
    for (key, value) in keywords.into_iter().flatten() {
        let key: String = key.extract()?;
        let key = key.as_str();
        // Checked first, so a misspelled keyword fails even when it is None.
        if !matches!(
            key,
            "modified"
                | "modified_is_local"
                | "created"
                | "created_is_local"
                | "mode"
                | "dos_attributes"
                | "type_code"
                | "creator_code"
                | "finder_flags"
        ) {
            return Err(PyTypeError::new_err(format!(
                "unexpected keyword argument '{key}'"
            )));
        }
        if value.is_none() {
            continue;
        }
        match key {
            "modified" => out.modified = Some(Timestamp::utc(integer(key, &value)?)),
            "created" => out.created = Some(Timestamp::utc(integer(key, &value)?)),
            "modified_is_local" => modified_local = boolean(key, &value)?,
            "created_is_local" => created_local = boolean(key, &value)?,
            "mode" => out.mode = Some(mode(key, &value)?),
            "dos_attributes" => out.dos_attributes = Some(unsigned(key, &value, "0xFF")?),
            "type_code" => out.type_code = Some(os_type(key, &value)?),
            "creator_code" => out.creator_code = Some(os_type(key, &value)?),
            _ => out.finder_flags = Some(unsigned(key, &value, "0xFFFF")?),
        }
    }
    for (name, time, local) in [
        ("modified", &mut out.modified, modified_local),
        ("created", &mut out.created, created_local),
    ] {
        match time {
            Some(time) => time.local = local,
            // `Metadata` reports False for an absent time.
            None if local => {
                return Err(PyValueError::new_err(format!(
                    "{name}_is_local needs {name}"
                )));
            }
            None => {}
        }
    }
    Ok(out)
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

    /// Stage a new file, with attributes named like the `Metadata` properties.
    ///
    /// Raises `EditError` (kind `unsupported_metadata`) if the archive cannot store
    /// an attribute, `ValueError` for a malformed or out-of-range value and
    /// `TypeError` for a wrong type or an unknown keyword. Nothing is staged then.
    #[pyo3(signature = (path, data, **attributes))]
    fn add(
        &self,
        py: Python<'_>,
        path: &str,
        data: &[u8],
        attributes: Option<&Bound<'_, PyDict>>,
    ) -> PyResult<()> {
        let attributes = self::attributes(attributes)?;
        py.detach(|| self.with_container(|view| view.add_with(path, data, &attributes)))
    }

    /// Stage a new empty folder in a ZIP, TAR, cpio, xar, LHA, ARJ, RAR, 7z,
    /// ARC (of ARC 6, ARC 7 or Spark), StuffIt, StuffIt X, CompactPro, DiskDoubler, FAT, ADF,
    /// HFS or HFS Plus archive. Files can be added below it in the same transaction.
    ///
    /// Raises `EditError` with kind `already_exists` if there is a file or a folder
    /// of this name, also one that only its remaining members imply, and `unsupported_member`
    /// for other formats. Nothing is staged then.
    fn add_directory(&self, py: Python<'_>, path: &str) -> PyResult<()> {
        py.detach(|| self.with_container(|view| view.add_directory(path)))
    }

    /// Stage replacement of an existing file. Attributes not given or `None` are
    /// kept. Raises like `add`.
    #[pyo3(signature = (path, data, **attributes))]
    fn replace(
        &self,
        py: Python<'_>,
        path: &str,
        data: &[u8],
        attributes: Option<&Bound<'_, PyDict>>,
    ) -> PyResult<()> {
        let attributes = self::attributes(attributes)?;
        py.detach(|| self.with_container(|view| view.replace_with(path, data, &attributes)))
    }

    /// Stage new attributes for a file. Attributes not given or `None` are kept;
    /// `finder_flags=0` and `dos_attributes=0` clear them. Raises like `add`.
    #[pyo3(signature = (path, **attributes))]
    fn set_attributes(
        &self,
        py: Python<'_>,
        path: &str,
        attributes: Option<&Bound<'_, PyDict>>,
    ) -> PyResult<()> {
        let attributes = self::attributes(attributes)?;
        py.detach(|| self.with_container(|view| view.set_attributes(path, &attributes)))
    }

    /// Stage deletion of an existing file, or of an empty folder that the archive
    /// stores. Files deleted earlier in the transaction count as gone.
    ///
    /// Raises `EditError` with kind `conflict` if the folder is not empty or an
    /// AppleDouble file (`._name`) describes it.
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
