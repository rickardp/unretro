//! Python bindings for unretro container library.
//!
//! This crate provides Python bindings using PyO3, exposing the unretro
//! container library functionality to Python with a generator-based API.

mod edit;
mod entry;
mod error;
mod format;
mod functions;
mod iterator;
mod loader;
mod metadata;
mod walk;

use pyo3::prelude::*;

use entry::PyEntry;
use format::PyContainerFormat;
use iterator::PyArchiveIterator;
use loader::PyLoader;
use metadata::{PyAudioTags, PyExtendedAttribute, PyMetadata};
use walk::PyWalkIterator;

/// Detect the container format of a file.
///
/// Args:
///     path: Path to the file to detect.
///
/// Returns:
///     The detected ContainerFormat, or None if unknown.
#[pyfunction]
fn detect_format(path: &str) -> Option<PyContainerFormat> {
    unretro::Loader::from_path(path)
        .info()
        .ok()
        .map(|info| PyContainerFormat::from(info.format))
}

/// Python module for unretro.
#[pymodule]
fn _unretro(m: &Bound<'_, PyModule>) -> PyResult<()> {
    // Classes
    m.add_class::<PyLoader>()?;
    m.add_class::<edit::PyEditLimits>()?;
    m.add("EditError", m.py().get_type::<error::EditError>())?;
    m.add_class::<edit::PyEditContainer>()?;
    m.add_class::<edit::PyEditTransaction>()?;
    m.add_class::<PyArchiveIterator>()?;
    m.add_class::<PyEntry>()?;
    m.add_class::<PyMetadata>()?;
    m.add_class::<PyExtendedAttribute>()?;
    m.add_class::<PyAudioTags>()?;
    m.add_class::<PyContainerFormat>()?;
    m.add("WalkResult", walk::walk_result_type(m.py())?)?;
    m.add_class::<PyWalkIterator>()?;

    // Functions
    m.add_function(wrap_pyfunction!(detect_format, m)?)?;
    m.add_function(wrap_pyfunction!(functions::open, m)?)?;
    m.add_function(wrap_pyfunction!(walk::walk, m)?)?;
    m.add_function(wrap_pyfunction!(walk::listdir, m)?)?;

    // Metadata
    m.add("__version__", env!("CARGO_PKG_VERSION"))?;
    Ok(())
}
