//! Python bindings for entry metadata.

use std::sync::Arc;

use pyo3::prelude::*;
use pyo3::types::PyBytes;
use unretro::{AudioTags, ExtendedAttribute, Metadata};

/// A named value stored beside a file's content, such as a BeOS attribute.
#[pyclass(name = "ExtendedAttribute", skip_from_py_object)]
#[derive(Clone, Debug)]
pub struct PyExtendedAttribute(Arc<[ExtendedAttribute]>, usize);

impl PyExtendedAttribute {
    fn get(&self) -> &ExtendedAttribute {
        &self.0[self.1]
    }
}

#[pymethods]
impl PyExtendedAttribute {
    /// Name of the attribute.
    #[getter]
    fn name(&self) -> &str {
        &self.get().name
    }

    /// 32-bit type code as a number, or `None` when the container has none.
    #[getter]
    fn type_code(&self) -> Option<u32> {
        self.get().type_code
    }

    /// The value as stored, in the byte order of the volume.
    #[getter]
    fn value<'py>(&self, py: Python<'py>) -> Bound<'py, PyBytes> {
        PyBytes::new(py, &self.get().value)
    }

    fn __repr__(&self) -> String {
        let item = self.get();
        let code = item.type_code_text().unwrap_or_else(|| "None".into());
        format!(
            "ExtendedAttribute({:?}, {code}, {} bytes)",
            item.name,
            item.value.len()
        )
    }
}

/// What a CD image says about an audio track.
#[pyclass(name = "AudioTags", skip_from_py_object, get_all)]
#[derive(Clone, Debug)]
pub struct PyAudioTags {
    /// Number of the track on the disc.
    pub track_number: Option<u8>,
    /// Title of the track.
    pub title: Option<String>,
    /// Performer given for the track itself.
    pub performer: Option<String>,
    /// Songwriter of the track, else of the disc.
    pub songwriter: Option<String>,
    /// Composer of the track, else of the disc.
    pub composer: Option<String>,
    /// Arranger of the track, else of the disc.
    pub arranger: Option<String>,
    /// Message belonging to the track.
    pub message: Option<String>,
    /// International Standard Recording Code.
    pub isrc: Option<String>,
    /// Title of the disc.
    pub album: Option<String>,
    /// Performer of the disc.
    pub album_performer: Option<String>,
    /// Media catalogue number (UPC/EAN) of the disc.
    pub catalog: Option<String>,
    /// Genre of the track, else of the disc.
    pub genre: Option<String>,
    /// Date as written, usually a year.
    pub date: Option<String>,
}

#[pymethods]
impl PyAudioTags {
    fn __repr__(&self) -> String {
        format!(
            "AudioTags(track_number={:?}, title={:?}, performer={:?})",
            self.track_number, self.title, self.performer
        )
    }
}

impl From<&AudioTags> for PyAudioTags {
    fn from(tags: &AudioTags) -> Self {
        Self {
            track_number: tags.track_number,
            title: tags.title.clone(),
            performer: tags.performer.clone(),
            songwriter: tags.songwriter.clone(),
            composer: tags.composer.clone(),
            arranger: tags.arranger.clone(),
            message: tags.message.clone(),
            isrc: tags.isrc.clone(),
            album: tags.album.clone(),
            album_performer: tags.album_performer.clone(),
            catalog: tags.catalog.clone(),
            genre: tags.genre.clone(),
            date: tags.date.clone(),
        }
    }
}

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

    extended_attributes: Option<Arc<[ExtendedAttribute]>>,
    audio: Option<Arc<AudioTags>>,
}

#[pymethods]
impl PyMetadata {
    /// Extended attributes, sorted by name; empty when there are none.
    #[getter]
    fn extended_attributes(&self) -> Vec<PyExtendedAttribute> {
        self.extended_attributes
            .as_ref()
            .map_or_else(Vec::new, |list| {
                (0..list.len())
                    .map(|at| PyExtendedAttribute(Arc::clone(list), at))
                    .collect()
            })
    }

    /// Text of an audio track of a CD image, or `None`.
    #[getter]
    fn audio(&self) -> Option<PyAudioTags> {
        self.audio.as_deref().map(PyAudioTags::from)
    }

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
            && self.extended_attributes.is_none()
            && self.audio.is_none()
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
            extended_attributes: m.extended_attributes.clone(),
            audio: m.audio.clone(),
        }
    }
}

impl From<Metadata> for PyMetadata {
    fn from(m: Metadata) -> Self {
        Self::from(&m)
    }
}
