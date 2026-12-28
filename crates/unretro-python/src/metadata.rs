//! Python bindings for entry metadata.

use pyo3::prelude::*;
use unretro::Metadata;

/// Metadata about a container entry.
///
/// Contains optional information about compression, file mode,
/// and Mac type/creator codes.
#[pyclass(name = "Metadata", skip_from_py_object)]
#[derive(Clone, Debug)]
pub struct PyMetadata {
    /// Compression method name (e.g., "deflate", "lzah").
    #[pyo3(get)]
    pub compression_method: Option<String>,

    /// Compression level (e.g., "9", "best").
    #[pyo3(get)]
    pub compression_level: Option<String>,

    /// Unix file mode string (e.g., "-rwxr-xr-x"). Edits ignore its setuid, setgid
    /// and sticky bits.
    #[pyo3(get)]
    pub mode: Option<String>,

    /// MS-DOS attributes: 0x01 read-only, 0x02 hidden, 0x04 system, 0x20 archive.
    #[pyo3(get)]
    pub dos_attributes: Option<u8>,

    /// Mac file type code (e.g., "TEXT", "APPL").
    #[pyo3(get)]
    pub type_code: Option<String>,

    /// Mac creator code (e.g., "MOSS", "ttxt").
    #[pyo3(get)]
    pub creator_code: Option<String>,

    /// Modification time in seconds since 1970-01-01 00:00:00.
    #[pyo3(get)]
    pub modified: Option<i64>,

    /// True when `modified` is zone-less wall-clock time rather than UTC.
    #[pyo3(get)]
    pub modified_is_local: bool,

    /// Creation time in seconds since 1970-01-01 00:00:00.
    #[pyo3(get)]
    pub created: Option<i64>,

    /// True when `created` is zone-less wall-clock time rather than UTC.
    #[pyo3(get)]
    pub created_is_local: bool,

    /// Finder flags, or `None` when none is set or stored. Edits take `None` as
    /// "keep", so pass 0 to clear them.
    #[pyo3(get)]
    pub finder_flags: Option<u16>,
}

#[pymethods]
impl PyMetadata {
    /// Check if any metadata is present.
    fn is_empty(&self) -> bool {
        self.compression_method.is_none()
            && self.compression_level.is_none()
            && self.mode.is_none()
            && self.dos_attributes.is_none()
            && self.type_code.is_none()
            && self.creator_code.is_none()
            && self.modified.is_none()
            && self.created.is_none()
            && self.finder_flags.is_none()
    }

    fn __repr__(&self) -> String {
        let mut parts = Vec::new();

        if let (Some(tc), Some(cc)) = (&self.type_code, &self.creator_code) {
            parts.push(format!("{tc}/{cc}"));
        } else if let Some(tc) = &self.type_code {
            parts.push(tc.clone());
        }

        match (&self.compression_method, &self.compression_level) {
            (Some(method), Some(level)) => parts.push(format!("{method}:{level}")),
            (Some(method), None) => parts.push(method.clone()),
            _ => {}
        }

        if let Some(mode) = &self.mode {
            parts.push(mode.clone());
        }

        if parts.is_empty() {
            "Metadata()".to_string()
        } else {
            format!("Metadata({})", parts.join(", "))
        }
    }
}

/// Format a 4-byte Mac type/creator code as a readable string.
fn format_mac_ostype(code: &[u8; 4]) -> String {
    // Check if all bytes are printable ASCII
    if code.iter().all(|&b| (0x20..0x7F).contains(&b)) {
        String::from_utf8_lossy(code).into_owned()
    } else {
        // Format as hex if not printable
        format!(
            "0x{:02X}{:02X}{:02X}{:02X}",
            code[0], code[1], code[2], code[3]
        )
    }
}

impl From<&Metadata> for PyMetadata {
    fn from(m: &Metadata) -> Self {
        Self {
            compression_method: m.compression_method.clone(),
            compression_level: m.compression_level.clone(),
            mode: m.mode.clone(),
            dos_attributes: m.dos_attributes,
            type_code: m.type_code.as_ref().map(format_mac_ostype),
            creator_code: m.creator_code.as_ref().map(format_mac_ostype),
            modified: m.modified.map(|time| time.seconds),
            modified_is_local: m.modified.is_some_and(|time| time.local),
            created: m.created.map(|time| time.seconds),
            created_is_local: m.created.is_some_and(|time| time.local),
            finder_flags: m.finder_flags,
        }
    }
}

impl From<Metadata> for PyMetadata {
    fn from(m: Metadata) -> Self {
        Self::from(&m)
    }
}
