//! Container format loader and detection.
//!
//! The [`Loader`] provides a builder-style API for opening and traversing
//! container formats with optional path filtering and depth limiting.

#[cfg(feature = "std")]
use std::fs;
#[cfg(feature = "std")]
use std::path::{Path, PathBuf};

use crate::VisitAction;
use crate::compat::{Box, String, ToString, Vec, format};
use crate::error::{Error, Result};
use crate::format::ContainerFormat;
#[cfg(all(feature = "macintosh", feature = "std"))]
use crate::formats::macintosh::resource_fork;
#[cfg(feature = "dos")]
use crate::limits::{NESTING_FLOOR, NESTING_RATIO};
use crate::limits::{NestingBudget, NestingCharge};
use crate::source::{MmapStrategy, Source};
use crate::{Container, ContainerInfo, DEFAULT_MAX_DEPTH, Entry, EntryType, Streamed};

#[cfg(feature = "common")]
use crate::formats::common::bzip2_container::{Bzip2Container, is_bzip2_file};
#[cfg(feature = "common")]
use crate::formats::common::compress::{self, CompressContainer, is_compress_file};
#[cfg(feature = "common")]
use crate::formats::common::cpio::{CpioContainer, is_cpio_archive};
#[cfg(feature = "std")]
use crate::formats::common::directory::DirectoryContainer;
#[cfg(all(feature = "std", any(feature = "macintosh", feature = "dos")))]
use crate::formats::common::directory::{SiblingFiles, read_volume};
#[cfg(feature = "common")]
use crate::formats::common::gzip::{GzipContainer, is_gzip_file};
#[cfg(feature = "common")]
use crate::formats::common::tar::{TarContainer, could_be_legacy_tar, is_tar_archive};
#[cfg(feature = "xz")]
use crate::formats::common::xz::{XzContainer, is_lzma_file, is_xz_file};
#[cfg(feature = "common")]
use crate::formats::common::zip::{
    ZipContainer, embedded_zip_range, is_embedded_zip_archive, is_zip_archive,
};
#[cfg(feature = "common")]
use crate::formats::common::zstd::{ZstdContainer, is_zstd_file};

#[cfg(feature = "amiga")]
use crate::formats::amiga::adf::{AdfContainer, is_adf_image};
#[cfg(feature = "amiga")]
use crate::formats::amiga::dms::{DmsContainer, is_dms_archive};
#[cfg(all(feature = "amiga", feature = "dos"))]
use crate::formats::amiga::lha;
#[cfg(feature = "amiga")]
use crate::formats::amiga::lha::{LhaContainer, is_lha_archive, is_lha_self_extractor};
#[cfg(feature = "amiga")]
use crate::formats::amiga::rdb::{self, RdbContainer, is_rdb_image};

#[cfg(any(feature = "macintosh", feature = "dos"))]
use crate::compat::Cow;
#[cfg(feature = "macintosh")]
use crate::formats::macintosh::binhex::{BinHexContainer, is_binhex_file};
#[cfg(feature = "macintosh")]
use crate::formats::macintosh::pbzx::{PbzxContainer, is_pbzx_file};
#[cfg(feature = "macintosh")]
use crate::formats::macintosh::stuffit::{StuffItContainer, is_stuffit_archive};
#[cfg(feature = "macintosh")]
use crate::formats::macintosh::stuffitx::{self, is_stuffitx_archive, is_stuffitx_self_extractor};
#[cfg(feature = "macintosh")]
use crate::formats::macintosh::{
    ResourceForkContainer,
    apm::{ApmContainer, is_apm_image},
    apple_double,
    compactpro::{self, CompactProContainer, is_compactpro_archive},
    diskdoubler::{self, is_diskdoubler_file, split},
    hfs::{HfsContainer, is_hfs_image},
    macbinary::{
        AppleSingleContainer, MacBinaryContainer, is_apple_single_file, is_macbinary_file,
    },
    packit::{self, is_encrypted_packit_archive, is_packit_archive},
    resource_fork::{BareResourceForkContainer, RESOURCE_FORK_SUFFIX, ResourceFork},
};
#[cfg(feature = "macintosh")]
use crate::metadata::Metadata;

#[cfg(feature = "game")]
use crate::formats::game::scumm::{
    ScummContainer, ScummSpeechContainer, is_encrypted_scumm_file, is_scumm_file,
    is_scumm_speech_file,
};

#[cfg(feature = "game")]
use crate::formats::game::wad::{WadContainer, is_wad_file};

#[cfg(feature = "game")]
use crate::formats::game::{
    grp::{self, is_grp_file},
    hog::{self, is_hog_file},
    wad2::{self, is_wad2_file},
};

#[cfg(feature = "game")]
use crate::formats::game::pak::{PakContainer, is_pak_file};

#[cfg(feature = "game")]
use crate::formats::game::wolf3d::{Wolf3dContainer, is_wolf3d_file};

#[cfg(feature = "game")]
use crate::formats::game::imuse_bundle::{ImuseBundleContainer, is_imuse_bundle};

#[cfg(feature = "dos")]
use crate::formats::dos::arc::{self, is_arc_archive, is_arc_self_extractor};
#[cfg(feature = "dos")]
use crate::formats::dos::arj::{self, ArjContainer, is_arj_archive, is_arj_self_extractor};
#[cfg(feature = "dos")]
use crate::formats::dos::cab::{self, CabContainer, is_cab_archive};
#[cfg(feature = "dos")]
use crate::formats::dos::freearc::{FreeArcContainer, is_freearc_archive};
#[cfg(feature = "dos")]
use crate::formats::dos::installshield::cabinet::{
    self as installshield_cabinet, InstallShieldCabContainer, is_installshield_cabinet,
};
#[cfg(feature = "dos")]
use crate::formats::dos::installshield::exe::{
    self as installshield_exe, InstallShieldExeContainer, is_installshield_exe,
};
#[cfg(feature = "dos")]
use crate::formats::dos::installshield::z::{
    self as installshield_z, InstallShieldZContainer, is_installshield_z,
};

#[cfg(feature = "dos")]
use crate::formats::dos::inno::{self, InnoSetupContainer, is_inno_setup};
#[cfg(feature = "dos")]
use crate::formats::dos::mscompress::{self, MsCompressContainer, is_mscompress_file};
#[cfg(feature = "dos")]
use crate::formats::dos::msi::{self, MsiContainer, is_msi_package};
#[cfg(feature = "dos")]
use crate::formats::dos::nsis::{self, NsisContainer, is_nsis_installer};
#[cfg(all(feature = "common", feature = "dos"))]
use crate::formats::dos::sevenzip::is_within_sevenzip_archive;
#[cfg(feature = "dos")]
use crate::formats::dos::sevenzip::{
    self, SevenZipContainer, is_embedded_sevenzip_archive, is_sevenzip_archive,
    is_sevenzip_self_extractor,
};
#[cfg(feature = "dos")]
use crate::formats::dos::wise::{self, WiseContainer, is_wise_installer};
#[cfg(feature = "macintosh")]
use crate::formats::macintosh::{
    tome::{AppleTomeContainer, is_apple_tome},
    vise::{self, InstallerViseContainer, is_installer_vise},
    xar::{XarContainer, is_xar_archive},
};

#[cfg(feature = "dos")]
use crate::formats::dos::zoo::{self, is_zoo_archive, is_zoo_self_extractor};

#[cfg(feature = "dos")]
use crate::formats::dos::cue::{self, CueBinContainer, is_cue_sheet};

#[cfg(feature = "dos")]
use crate::formats::dos::fat::{FatContainer, is_fat_image};

#[cfg(feature = "dos")]
use crate::formats::dos::gpt::{GptContainer, is_gpt_image};

#[cfg(feature = "dos")]
use crate::formats::dos::iso9660::{Iso9660Container, has_readable_root, is_iso9660_image};

#[cfg(feature = "dos")]
use crate::formats::dos::mbr::{MbrContainer, is_mbr_image};

#[cfg(feature = "dos")]
use crate::formats::dos::nrg::{NrgContainer, is_nrg_image};

#[cfg(all(feature = "macintosh", feature = "dos"))]
use crate::formats::hybrid::with_iso_side;

#[cfg(feature = "dos")]
use crate::formats::dos::rar::{self, RarContainer, is_rar_archive};

#[cfg(feature = "dos")]
use crate::formats::dos::udf::{UdfContainer, is_udf_image, is_writable_volume};

#[cfg(feature = "next")]
use crate::formats::next::disklabel::{NextDisklabelContainer, is_next_disklabel};
#[cfg(feature = "next")]
use crate::formats::next::ufs::{UfsContainer, is_ufs_image};

#[cfg(feature = "beos")]
use crate::formats::beos::bfs::{BfsContainer, is_bfs_image};

#[cfg(feature = "lisa")]
use crate::formats::lisa::{is_lisa_image, lisafs::LisaFsContainer};

/// Internal options passed through container opening and recursion.
#[derive(Clone, Copy, Default)]
struct LoaderOptions {
    /// Use numeric identifiers instead of names
    #[cfg(any(
        feature = "macintosh",
        feature = "dos",
        feature = "next",
        feature = "amiga"
    ))]
    numeric_identifiers: bool,
    wrapped: WrappedArchives,
    // Containers that could not be read are visited (again) as files.
    unread_as_files: bool,
}

// How the visitor gets an archive that is the content of a compressed file.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum WrappedArchives {
    // As an entry with all of its data.
    #[default]
    Whole,
    // As an entry without data, if it can be read in pieces.
    Announced,
    // Not at all in that case.
    Omitted,
}

/// Diagnostic code describing a traversal issue.
///
/// New codes may be added in minor releases; include a wildcard arm when
/// matching.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum TraversalDiagnosticCode {
    /// Root container path could not be opened or read.
    RootOpenFailed,
    /// Root path exists but is not a supported container for traversal.
    RootUnsupportedFormat,
    /// Root container opened, but iteration failed while traversing it.
    RootTraversalFailed,
    /// A nested container was detected but could not be opened.
    NestedContainerOpenFailed,
    /// A nested container opened, but traversal of that nested container failed.
    NestedContainerTraversalFailed,
    /// Native resource fork traversal failed.
    ResourceForkTraversalFailed,
    /// A container was traversed, but damaged or unsupported entries in it
    /// were left out. Recoverable at any depth, including the root.
    ContainerEntriesSkipped,
}

impl TraversalDiagnosticCode {
    /// Returns `true` when this code represents a root-level hard failure.
    #[must_use]
    pub const fn is_root_failure(self) -> bool {
        matches!(
            self,
            Self::RootOpenFailed | Self::RootUnsupportedFormat | Self::RootTraversalFailed
        )
    }

    /// Returns `true` when this code is a recoverable non-root issue.
    #[must_use]
    pub const fn is_recoverable(self) -> bool {
        !self.is_root_failure()
    }
}

/// A traversal diagnostic emitted during best-effort traversal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraversalDiagnostic {
    /// Machine-readable diagnostic code.
    pub code: TraversalDiagnosticCode,
    /// Path associated with this issue.
    pub path: String,
    /// Human-readable issue details.
    pub message: String,
}

impl TraversalDiagnostic {
    /// Returns `true` when this diagnostic is recoverable.
    #[must_use]
    pub const fn is_recoverable(&self) -> bool {
        self.code.is_recoverable()
    }

    /// Returns `true` when this diagnostic indicates a root-level failure.
    #[must_use]
    pub const fn is_root_failure(&self) -> bool {
        self.code.is_root_failure()
    }
}

impl core::fmt::Display for TraversalDiagnostic {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "[{:?}] {}: {}", self.code, self.path, self.message)
    }
}

/// Report emitted by [`Loader::visit_with_report`].
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct VisitReport {
    /// Root source path/name that traversal started from.
    pub root_path: String,
    /// Container path prefix of the opened root container, when available.
    pub root_container_path: Option<String>,
    /// Detected format of the opened root container, when available.
    pub root_format: Option<ContainerFormat>,
    /// Number of entries visited by the caller's visitor callback.
    pub visited_entries: usize,
    /// Number of visited leaf entries.
    pub visited_leaves: usize,
    /// Number of visited container entries.
    pub visited_containers: usize,
    /// Recoverable and hard diagnostics emitted during traversal.
    pub diagnostics: Vec<TraversalDiagnostic>,
    /// Full paths of the folders in which nothing is stored, for ZIP, TAR,
    /// cpio, xar, LHA, ARJ, RAR, `7z`, StuffIt, StuffIt X, CompactPro, DiskDoubler,
    /// Installer VISE, ARC and FAT. Files that could not be read, links and devices count as contents,
    /// although they are not visited. With a path filter, only folders equal
    /// to or below it are listed.
    ///
    /// The list may be incomplete when a
    /// [`ContainerEntriesSkipped`](TraversalDiagnosticCode::ContainerEntriesSkipped)
    /// diagnostic says so: for a damaged archive or an
    /// incomplete volume set, or when the paths of one
    /// traversal exceed 16 MiB.
    pub empty_directories: Vec<String>,
    /// Sizes of announced archives that were not known in time.
    #[doc(hidden)]
    pub late_sizes: Vec<(String, u64)>,
    /// Readable files that were held back and then not visited.
    #[doc(hidden)]
    pub lost_entries: usize,
    // Bytes that `empty_directories` may still grow by; None once it was full.
    empty_directory_budget: Option<usize>,
    // Entries with data the visitor got as files, and failures that can have
    // kept others from it, reported or not.
    delivered: usize,
    // The last file without data.
    last_empty: String,
    losses: usize,
}

// Every path repeats that of its container, so a small archive can hold
// folders whose full paths take far more memory than the archive.
const MAX_EMPTY_DIRECTORY_BYTES: usize = 16 * 1024 * 1024;

impl VisitReport {
    fn new(root_path: String) -> Self {
        Self {
            root_path,
            empty_directory_budget: Some(MAX_EMPTY_DIRECTORY_BYTES),
            ..Self::default()
        }
    }

    fn list_empty_directories(&mut self, container: &dyn Container, path_filter: &PathFilter) {
        let prefix = container.prefix();
        let late = container.late_empty_directories();
        for name in container.empty_directories().iter().chain(&late) {
            let Some(budget) = self.empty_directory_budget else {
                return;
            };
            if matches!(path_filter, PathFilter::Prefix(filter)
                if !is_at_or_below(prefix, name, filter))
            {
                continue;
            }
            let len = prefix.len() + 1 + name.len();
            self.empty_directory_budget = budget.checked_sub(len + core::mem::size_of::<String>());
            if self.empty_directory_budget.is_none() {
                self.push_diagnostic(
                    TraversalDiagnosticCode::ContainerEntriesSkipped,
                    prefix,
                    "the paths of empty folders exceed their size budget; \
                     no further empty folders are listed",
                );
                // No file is lost by this.
                self.losses -= 1;
                return;
            }
            let mut path = String::with_capacity(len);
            path.push_str(prefix);
            path.push('/');
            path.push_str(name);
            self.empty_directories.push(path);
        }
    }

    fn record_visited_entry(&mut self, entry: &Entry<'_>, is_container: bool) {
        self.visited_entries += 1;
        if is_container {
            self.visited_containers += 1;
        } else {
            self.visited_leaves += 1;
            if entry.data.is_empty() {
                self.last_empty.clear();
                self.last_empty.push_str(entry.path);
            } else {
                self.delivered += 1;
            }
        }
    }

    // The visitor may have dropped a raw fork, which is all there is of a file
    // without other data.
    fn record_handled_container(&mut self, path: &str) {
        if path
            .strip_suffix("/..namedfork/rsrc")
            .is_none_or(|owner| owner == self.last_empty)
        {
            self.delivered += 1;
        }
    }

    fn push_diagnostic(
        &mut self,
        code: TraversalDiagnosticCode,
        path: impl Into<String>,
        message: impl Into<String>,
    ) {
        self.losses += 1;
        self.diagnostics.push(TraversalDiagnostic {
            code,
            path: path.into(),
            message: message.into(),
        });
    }

    fn push_root_open_error(&mut self, path: &str, err: &Error) {
        let code = match err {
            Error::UnsupportedFormat { .. } | Error::InvalidFormat { .. } => {
                TraversalDiagnosticCode::RootUnsupportedFormat
            }
            #[cfg(not(all(feature = "no_std", not(feature = "std"))))]
            Error::Io(_) => TraversalDiagnosticCode::RootOpenFailed,
            _ => TraversalDiagnosticCode::RootTraversalFailed,
        };
        self.push_diagnostic(code, path, err.to_string());
    }

    /// Returns `true` if any root-level hard failure diagnostics were emitted.
    #[must_use]
    pub fn has_root_failures(&self) -> bool {
        self.diagnostics
            .iter()
            .any(TraversalDiagnostic::is_root_failure)
    }

    /// Returns `true` if any recoverable diagnostics were emitted.
    #[must_use]
    pub fn has_recoverable_diagnostics(&self) -> bool {
        self.diagnostics
            .iter()
            .any(TraversalDiagnostic::is_recoverable)
    }
}

impl core::fmt::Display for VisitReport {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(
            f,
            "{}: {} entries ({} leaves, {} containers)",
            self.root_path, self.visited_entries, self.visited_leaves, self.visited_containers,
        )?;
        if let Some(fmt_name) = &self.root_format {
            write!(f, ", format={}", fmt_name.name())?;
        }
        let diag_count = self.diagnostics.len();
        if diag_count > 0 {
            write!(f, ", {} diagnostic(s)", diag_count)?;
        }
        Ok(())
    }
}

/// Result of parsing a potentially virtual path (archive + internal path).
#[cfg(feature = "std")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedPath {
    /// The actual filesystem path to the archive/container.
    pub archive_path: String,
    /// The path inside the archive (if any), starting after the archive name.
    pub internal_path: Option<String>,
}

/// Parse a filesystem path that may include an internal archive path suffix.
#[must_use]
#[cfg(feature = "std")]
pub fn parse_virtual_path(path: &str) -> ParsedPath {
    let path_obj = Path::new(path);
    for archive in path_obj.ancestors() {
        if fs::metadata(archive).is_ok_and(|metadata| metadata.is_file()) {
            let remaining = path_obj.strip_prefix(archive).expect("ancestor of path");
            let internal: Vec<_> = remaining
                .iter()
                .filter_map(|component| component.to_str())
                .collect();
            return ParsedPath {
                archive_path: archive.to_string_lossy().into_owned(),
                internal_path: (!internal.is_empty()).then(|| internal.join("/")),
            };
        }
    }

    // No archive found in path, treat as regular file path
    ParsedPath {
        archive_path: path.to_string(),
        internal_path: None,
    }
}

// ============================================================================
// Loader - the primary public API
// ============================================================================

/// Source for the loader - either a path or in-memory bytes.
enum LoaderSource {
    /// Load from a filesystem path (lazy - not read until visit).
    #[cfg(feature = "std")]
    Path(PathBuf),
    /// Load from in-memory bytes.
    Bytes { data: Vec<u8>, name: String },
}

/// A builder for loading and traversing container formats.
///
/// The `Loader` provides a clean API for opening containers from files or
/// bytes, with optional path filtering and recursion depth limiting.
///
/// # Memory Mapping
///
/// For file sources, the loader can use memory-mapped I/O for efficient
/// access to large files. Use [`with_mmap`](Self::with_mmap) to control this:
///
/// - `Auto` (default): Files >= 1MB are memory-mapped
/// - `Always`: Always memory-map (best for large disk images)
/// - `Never`: Always load into memory (best for small files or network FS)
///
/// # Examples
///
/// ```rust,no_run
/// use unretro::{Loader, MmapStrategy, VisitAction, EntryType};
///
/// # #[cfg(feature = "std")]
/// # {
/// // Simple usage - load and visit all leaf entries
/// Loader::from_path("archive.zip").visit(EntryType::Leaves, |entry| {
///     println!("{}: {} bytes", entry.path, entry.data.len());
///     Ok(VisitAction::Continue) // Recurse into nested containers
/// })?;
///
/// // With virtual path - load specific file from archive
/// // Path "archive.zip/music/song.mod" extracts song.mod from the archive
/// Loader::from_virtual_path("archive.zip/music/song.mod").visit(EntryType::Leaves, |entry| {
///     println!("Found: {}", entry.path);
///     Ok(VisitAction::Continue)
/// })?;
///
/// // Force memory mapping for large disk images
/// Loader::from_path("large.img")
///     .with_mmap(MmapStrategy::Always)
///     .visit(EntryType::Leaves, |entry| {
///         println!("{}", entry.path);
///         Ok(VisitAction::Continue)
///     })?;
///
/// // Disable memory mapping for network filesystems
/// Loader::from_path("//server/share/archive.zip")
///     .with_mmap(MmapStrategy::Never)
///     .visit(EntryType::Leaves, |entry| {
///         Ok(VisitAction::Continue)
///     })?;
/// # }
/// # Ok::<(), unretro::Error>(())
/// ```
pub struct Loader {
    source: LoaderSource,
    max_depth: u32,
    path_filter: PathFilter,
    numeric_identifiers: bool,
    mmap_strategy: MmapStrategy,
    wrapped: WrappedArchives,
    revisit_unread: bool,
    empty_directory_limit: usize,
}

enum PathFilter {
    None,
    #[allow(dead_code)]
    Prefix(String),
}

impl Loader {
    /// Stage whole-file edits to a supported archive or, on Linux, a flat directory.
    #[cfg(all(
        feature = "edit",
        any(
            feature = "common",
            feature = "game",
            feature = "xz",
            feature = "amiga",
            feature = "dos",
            feature = "macintosh",
            feature = "next",
            feature = "beos",
            feature = "lisa"
        )
    ))]
    pub fn edit(self) -> Result<crate::EditTransaction> {
        self.edit_with_limits(crate::EditLimits::default())
    }

    /// Stage edits with explicit transaction-wide resource limits.
    #[cfg(all(
        feature = "edit",
        any(
            feature = "common",
            feature = "game",
            feature = "xz",
            feature = "amiga",
            feature = "dos",
            feature = "macintosh",
            feature = "next",
            feature = "beos",
            feature = "lisa"
        )
    ))]
    pub fn edit_with_limits(self, limits: crate::EditLimits) -> Result<crate::EditTransaction> {
        if !matches!(self.path_filter, PathFilter::None) {
            return Err(Error::unsupported("editing a filtered loader"));
        }
        match self.source {
            LoaderSource::Path(path) => {
                crate::EditTransaction::from_path(path, self.max_depth, limits)
            }
            LoaderSource::Bytes { data, name } => {
                crate::EditTransaction::from_bytes(data, &name, self.max_depth, limits)
            }
        }
    }

    /// Create a loader from a filesystem path.
    ///
    /// The file is not read until [`visit`](Self::visit) is called (lazy loading).
    /// By default, files >= 1MB will be memory-mapped for efficient access.
    /// Use [`with_mmap`](Self::with_mmap) to change this behavior.
    ///
    /// For paths that reference files inside archives (e.g., `"archive.lha/song.mod"`),
    /// use [`from_virtual_path`](Self::from_virtual_path) instead.
    #[must_use]
    #[cfg(feature = "std")]
    pub fn from_path<P: AsRef<Path>>(path: P) -> Self {
        Self {
            source: LoaderSource::Path(path.as_ref().to_path_buf()),
            max_depth: DEFAULT_MAX_DEPTH,
            path_filter: PathFilter::None,
            numeric_identifiers: false,
            mmap_strategy: MmapStrategy::Auto,
            wrapped: WrappedArchives::Whole,
            revisit_unread: false,
            empty_directory_limit: MAX_EMPTY_DIRECTORY_BYTES,
        }
    }

    /// Create a loader from a virtual path that may reference a file inside an archive.
    ///
    /// This method parses paths like `"archive.lha/music/song.mod"` and automatically
    /// sets up path filtering to only visit matching entries. It probes the filesystem
    /// to find where the real file ends and the virtual path begins.
    ///
    /// # Examples
    ///
    /// ```rust,no_run
    /// use unretro::{Loader, VisitAction, EntryType};
    ///
    /// // Load a specific file from inside an archive
    /// Loader::from_virtual_path("archive.lha/music/song.mod").visit(EntryType::Leaves, |entry| {
    ///     // Only entries matching "archive.lha/music/song.mod" are visited
    ///     println!("Found: {} ({} bytes)", entry.path, entry.data.len());
    ///     Ok(VisitAction::Continue)
    /// })?;
    ///
    /// // Also works with regular paths (no filtering applied)
    /// Loader::from_virtual_path("regular_file.mod").visit(EntryType::Leaves, |entry| {
    ///     println!("Loaded: {}", entry.path);
    ///     Ok(VisitAction::Continue)
    /// })?;
    /// # Ok::<(), unretro::Error>(())
    /// ```
    #[must_use]
    #[cfg(feature = "std")]
    pub fn from_virtual_path(path: impl AsRef<str>) -> Self {
        let parsed = parse_virtual_path(path.as_ref());
        let mut loader = Self::from_path(&parsed.archive_path);

        // Apply path prefix filter if there's an internal path
        if let Some(internal) = parsed.internal_path {
            let prefix = format!("{}/{}", parsed.archive_path, internal);
            loader.path_filter = PathFilter::Prefix(prefix);
        }

        loader
    }

    /// Create a loader from in-memory bytes.
    ///
    /// # Arguments
    ///
    /// * `data` - Raw container data
    /// * `name` - Name/path hint for format detection (can be fictional)
    ///
    /// Note: Memory mapping is not used for in-memory sources since the
    /// data is already loaded. The `mmap_strategy` setting is ignored.
    #[must_use]
    pub fn from_bytes(data: impl Into<Vec<u8>>, name: impl Into<String>) -> Self {
        Self {
            source: LoaderSource::Bytes {
                data: data.into(),
                name: name.into(),
            },
            max_depth: DEFAULT_MAX_DEPTH,
            path_filter: PathFilter::None,
            numeric_identifiers: false,
            mmap_strategy: MmapStrategy::Never, // N/A for bytes, but consistent
            wrapped: WrappedArchives::Whole,
            revisit_unread: false,
            empty_directory_limit: MAX_EMPTY_DIRECTORY_BYTES,
        }
    }

    /// Set the maximum recursion depth for nested containers.
    ///
    /// Default is `DEFAULT_MAX_DEPTH` (32). Set to 1 to disable recursion
    /// into nested containers.
    #[must_use]
    pub const fn with_max_depth(mut self, depth: u32) -> Self {
        self.max_depth = depth;
        self
    }

    /// Use numeric identifiers instead of names for resources.
    ///
    /// When enabled, Resource Manager resources (and similar) will be
    /// identified by their numeric ID (e.g., `#128`) rather than their
    /// name (e.g., `Main Window`). This is useful for consistent output
    /// that doesn't depend on localized resource names.
    ///
    /// Default is `false` (use names when available).
    #[must_use]
    pub const fn with_numeric_identifiers(mut self, numeric: bool) -> Self {
        self.numeric_identifiers = numeric;
        self
    }

    // For the CLI: archives that would have to be decoded as a whole only to
    // be passed to the visitor are not passed to it, but what they hold is.
    #[doc(hidden)]
    #[must_use]
    pub const fn omitting_wrapped_archives(mut self) -> Self {
        self.wrapped = WrappedArchives::Omitted;
        self
    }

    // For the CLI: with `EntryType::All`, a container that was not opened or
    // gave nothing but errors and empty files is visited a second time, as the file it is.
    // `Entry::is_unread_container` tells the visits apart.
    #[doc(hidden)]
    #[must_use]
    pub const fn revisiting_unread_containers(mut self) -> Self {
        self.revisit_unread = true;
        self
    }

    // For listings and the Python bindings: wrapped archives are passed on, but
    // without their data. `Entry::size` still tells how much that is.
    #[doc(hidden)]
    #[must_use]
    pub const fn announcing_wrapped_archives(mut self) -> Self {
        self.wrapped = WrappedArchives::Announced;
        self
    }

    fn options(&self) -> LoaderOptions {
        LoaderOptions {
            #[cfg(any(
                feature = "macintosh",
                feature = "dos",
                feature = "next",
                feature = "amiga"
            ))]
            numeric_identifiers: self.numeric_identifiers,
            wrapped: self.wrapped,
            unread_as_files: false,
        }
    }

    /// Set a path prefix filter (internal use only).
    ///
    /// For public API, use [`from_virtual_path`](Self::from_virtual_path) instead.
    #[must_use]
    #[allow(dead_code)]
    pub(crate) fn with_prefix_filter(mut self, prefix: impl Into<String>) -> Self {
        self.path_filter = PathFilter::Prefix(prefix.into());
        self
    }

    /// Set the memory mapping strategy for file sources.
    ///
    /// This controls whether and when files are memory-mapped instead of
    /// being loaded entirely into memory.
    ///
    /// # Strategies
    ///
    /// - [`MmapStrategy::Auto`] (default): Files >= 1MB are memory-mapped.
    ///   This provides a good balance for most use cases.
    ///
    /// - [`MmapStrategy::Always`]: Always memory-map files regardless of size.
    ///   Best for very large files (disk images, large archives) where you
    ///   want to minimize memory footprint and benefit from OS page caching.
    ///
    /// - [`MmapStrategy::Never`]: Never memory-map, always load into memory.
    ///   Best for network filesystems (where page faults cause network I/O),
    ///   embedded systems, or when you need predictable memory access.
    ///
    /// If memory mapping fails for any reason (permissions, unsupported FS),
    /// the loader automatically falls back to loading the file.
    ///
    /// # Note
    ///
    /// This setting has no effect for [`from_bytes`](Self::from_bytes) sources
    /// since the data is already in memory.
    ///
    /// # Examples
    ///
    /// ```rust,no_run
    /// use unretro::{Loader, MmapStrategy, VisitAction, EntryType};
    ///
    /// # #[cfg(feature = "std")]
    /// # {
    /// // Force mmap for a large disk image
    /// Loader::from_path("disk.img")
    ///     .with_mmap(MmapStrategy::Always)
    ///     .visit(EntryType::Leaves, |entry| Ok(VisitAction::Continue))?;
    ///
    /// // Disable mmap for network filesystem
    /// Loader::from_path("//server/archive.zip")
    ///     .with_mmap(MmapStrategy::Never)
    ///     .visit(EntryType::Leaves, |entry| Ok(VisitAction::Continue))?;
    /// # }
    /// # Ok::<(), unretro::Error>(())
    /// ```
    #[must_use]
    pub const fn with_mmap(mut self, strategy: MmapStrategy) -> Self {
        self.mmap_strategy = strategy;
        self
    }

    /// Open the container from the source.
    ///
    /// For path sources, checks if the path is a directory and opens it
    /// as a `DirectoryContainer`. Otherwise, uses `Source` to load/mmap
    /// the file and detects the container format.
    ///
    /// Returns both the source and the container, or only the container if it
    /// has taken the source over or there is none.
    fn open_container(
        &self,
        options: LoaderOptions,
    ) -> Result<(Option<Source>, Box<dyn Container + '_>)> {
        match &self.source {
            #[cfg(feature = "std")]
            LoaderSource::Path(path) => {
                if path.is_dir() {
                    // Directory source - no Source needed, files loaded on demand
                    Ok((
                        None,
                        Box::new(DirectoryContainer::open_with_prefix(
                            path,
                            path.display().to_string(),
                            self.max_depth,
                        )?),
                    ))
                } else {
                    #[cfg(feature = "dos")]
                    if path
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("cue"))
                    {
                        let directory = path
                            .parent()
                            .filter(|p| !p.as_os_str().is_empty())
                            .unwrap_or_else(|| Path::new("."));
                        let root = crate::fs_access::ConfinedDir::open(directory)?;
                        if let Some(name) = path.file_name() {
                            if let Ok(sheet) = root.read(Path::new(name), 1024 * 1024) {
                                if is_cue_sheet(&sheet) {
                                    let opened = CueBinContainer::from_bytes_with_limited_siblings(
                                        &sheet,
                                        path.display().to_string(),
                                        self.max_depth,
                                        &|name, limit| root.read(Path::new(name), limit).ok(),
                                    )?;
                                    return Ok((Some(Source::Loaded(sheet)), Box::new(opened)));
                                }
                            }
                        }
                    }
                    // File source - use Source for mmap/load
                    let source = Source::open(path, self.mmap_strategy)?;
                    let path_str = path.display().to_string();
                    let format = detect_format(&path_str, Some(source.as_slice()));

                    // For HFS files, we need to provide access to the native resource fork
                    // for NDIF decompression support (bcem resource in resource fork)
                    #[cfg(all(feature = "macintosh", feature = "std"))]
                    {
                        if matches!(format, Some(ContainerFormat::Hfs)) {
                            if let Some(opened) = open_xa_framed(
                                source.as_slice(),
                                &path_str,
                                &path_str,
                                self.max_depth,
                                options,
                                format,
                            ) {
                                return Ok((Some(source), opened?));
                            }
                            let rsrc_path = format!("{path_str}/..namedfork/rsrc");
                            let container = open_mac_disk(
                                source.as_slice(),
                                path_str,
                                self.max_depth,
                                options,
                                |sibling_name| {
                                    if sibling_name == "..namedfork/rsrc" {
                                        fs::read(&rsrc_path).ok()
                                    } else {
                                        None
                                    }
                                },
                            )?;
                            let container =
                                with_iso_side(container, source.as_slice(), self.max_depth);
                            return Ok((Some(source), container));
                        }
                    }

                    // The earlier segments of a Compact Pro set sit next to
                    // the last one.
                    #[cfg(all(feature = "macintosh", feature = "std"))]
                    if compactpro::last_segment_number(source.as_slice()).is_some()
                        && format == Some(ContainerFormat::CompactPro)
                    {
                        let name = path.file_name().and_then(|name| name.to_str());
                        let container = Box::new(CompactProContainer::from_bytes_with_segments(
                            source.as_slice(),
                            path_str.clone(),
                            self.max_depth,
                            name.unwrap_or_default(),
                            &|name| read_volume(&path.with_file_name(name)),
                        )?);
                        return Ok((Some(source), container));
                    }

                    #[cfg(all(feature = "macintosh", feature = "std"))]
                    if is_split_part(format, source.as_slice()) {
                        let name = path.file_name().and_then(|name| name.to_str());
                        let container = open_split_part(
                            source.as_slice(),
                            name.unwrap_or_default(),
                            &path_str,
                            self.max_depth,
                            &|name, take| {
                                let part = read_volume(&path.with_file_name(name));
                                part.map(|part| take(&part)).is_some()
                            },
                        )?;
                        return Ok((Some(source), container));
                    }

                    #[cfg(all(feature = "macintosh", feature = "std"))]
                    if matches!(
                        format,
                        Some(ContainerFormat::InstallerVise | ContainerFormat::AppleTome)
                    ) {
                        let siblings = SiblingFiles::default();
                        // The files of one set are held in memory together.
                        let left = core::cell::Cell::new(crate::MAX_DECOMPRESSED_SIZE);
                        let container = open_mac_installer(
                            source.as_slice(),
                            &path_str,
                            &path_str,
                            self.max_depth,
                            format,
                            options.numeric_identifiers,
                            &|name| {
                                let path = path.with_file_name(name);
                                let data = siblings.read(&path, left.get(), |_| true)?;
                                left.set(left.get().saturating_sub(data.len() as u64));
                                Some(data)
                            },
                        )?;
                        return Ok((Some(source), container));
                    }

                    // Later volumes of an ARJ set sit next to the first one.
                    #[cfg(feature = "dos")]
                    if let Some(number) = arj::volume_number(&path_str) {
                        let data = source.as_slice();
                        if is_arj_archive(data)
                            || is_arj_self_extractor(data)
                                && detect_format(&path_str, Some(data))
                                    == Some(ContainerFormat::Arj)
                        {
                            let spellings = |name: &str| {
                                [name.to_string(), name.to_lowercase(), name.to_uppercase()]
                                    .map(|name| path.with_file_name(name))
                            };
                            let name = path.file_name().and_then(|name| name.to_str());
                            let set = arj::set_name(name.unwrap_or_default(), &|name| {
                                spellings(name).iter().any(|path| path.is_file())
                            });
                            let container = Box::new(ArjContainer::from_bytes_with_volumes(
                                source.as_slice(),
                                path_str.clone(),
                                self.max_depth,
                                number,
                                &|number| {
                                    spellings(&arj::volume_name(&set, number)?)
                                        .iter()
                                        .find_map(|path| read_volume(path))
                                },
                            )?);
                            return Ok((Some(source), container));
                        }
                    }

                    #[cfg(feature = "dos")]
                    if rar::volume_after(&path_str, 1).is_some()
                        && is_rar_archive(source.as_slice())
                    {
                        let container = Box::new(RarContainer::from_bytes_with_volumes(
                            source.as_slice(),
                            path_str.clone(),
                            self.max_depth,
                            &|steps| {
                                let name = rar::volume_after(path.file_name()?.to_str()?, steps)?;
                                [name.clone(), name.to_lowercase(), name.to_uppercase()]
                                    .iter()
                                    .find_map(|name| read_volume(&path.with_file_name(name)))
                            },
                        )?);
                        return Ok((Some(source), container));
                    }

                    #[cfg(feature = "dos")]
                    let siblings = SiblingFiles::default();
                    #[cfg(feature = "dos")]
                    if let Some(container) = open_file_set(
                        source.as_slice(),
                        &path_str,
                        path_str.clone(),
                        self.max_depth,
                        format,
                        &|name, limit, accepts| {
                            let path = path.with_file_name(last_path_component(name));
                            siblings.read(&path, limit, accepts)
                        },
                    )? {
                        return Ok((Some(source), container));
                    }

                    // Solid blocks are decoded while visiting, so the container
                    // takes the mapping instead of a copy of the archive.
                    #[cfg(feature = "dos")]
                    if format == Some(ContainerFormat::FreeArc) {
                        let container =
                            FreeArcContainer::from_source(source, path_str, self.max_depth)?;
                        return Ok((None, Box::new(container)));
                    }

                    if reads_in_place(format) {
                        let container = open_in_place(
                            source,
                            &path_str,
                            &path_str,
                            self.max_depth,
                            options,
                            format,
                        )?;
                        return Ok((None, container));
                    }

                    let container = open_detached(
                        source.as_slice(),
                        &path_str,
                        &path_str,
                        self.max_depth,
                        options,
                        format,
                    )?;
                    Ok((Some(source), container))
                }
            }
            LoaderSource::Bytes { data, name } => {
                // Bytes source - data is already owned, no separate Source
                let container =
                    open_container_internal(data, name, name, self.max_depth, options, None)?;
                Ok((None, container))
            }
        }
    }

    /// Visit all matching entries in the container.
    ///
    /// This is a compatibility wrapper over [`visit_with_report`](Self::visit_with_report)
    /// that discards traversal diagnostics.
    ///
    /// # Errors
    ///
    /// Returns an error if the visitor returns an error.
    pub fn visit<F>(self, entry_types: EntryType, visitor: F) -> Result<()>
    where
        F: FnMut(&Entry<'_>) -> Result<VisitAction>,
    {
        self.visit_with_report(entry_types, visitor).map(|_| ())
    }

    /// Visit matching entries and return a traversal report.
    ///
    /// This method keeps traversal resilient for nested corruption:
    /// - nested container open/parse failures are recorded as diagnostics
    /// - traversal continues for siblings when possible
    ///
    /// Root open/traversal issues are recorded in [`VisitReport::diagnostics`]
    /// with root-level diagnostic codes.
    ///
    /// # Errors
    ///
    /// Returns an error only when the visitor callback itself returns an error.
    pub fn visit_with_report<F>(self, entry_types: EntryType, mut visitor: F) -> Result<VisitReport>
    where
        F: FnMut(&Entry<'_>) -> Result<VisitAction>,
    {
        let mut options = self.options();
        if entry_types == EntryType::Leaves {
            options.wrapped = WrappedArchives::Omitted;
        }
        options.unread_as_files = match entry_types {
            EntryType::Leaves => true,
            EntryType::Containers => false,
            EntryType::All => self.revisit_unread,
        };
        let root_path = self.source_name();
        let mut report = VisitReport::new(root_path.clone());
        report.empty_directory_budget = Some(self.empty_directory_limit);

        match self.open_container(options) {
            Ok((source, container)) => {
                let info = container.info();
                report.root_container_path = Some(info.path);
                report.root_format = Some(info.format);

                // A directory has no size of its own: each file in it is an
                // input with its own budget.
                let mut nesting = match (&source, &self.source) {
                    (Some(source), _) => Some(source.as_slice().len()),
                    (None, LoaderSource::Bytes { data, .. }) => Some(data.len()),
                    // The container owns the file's bytes, if it is a file.
                    #[cfg(feature = "std")]
                    (None, LoaderSource::Path(path)) => fs::metadata(path)
                        .ok()
                        .filter(|file| !file.is_dir())
                        .map(|file| usize::try_from(file.len()).unwrap_or(usize::MAX)),
                }
                .map(NestingBudget::for_input);

                // Containers own what they need, so the file's bytes are not
                // held (or kept mapped) here while it is traversed.
                drop(source);
                visit_container_recursive(
                    container.as_ref(),
                    &self.path_filter,
                    self.max_depth,
                    options,
                    entry_types,
                    &mut visitor,
                    &mut report,
                    nesting.as_mut(),
                    true,
                )?;
            }
            Err(err) => {
                report.push_root_open_error(&root_path, &err);
            }
        }

        // Handle native resource fork for single file paths (macOS)
        // This runs even if the data fork wasn't a recognized container.
        #[cfg(all(feature = "macintosh", feature = "std"))]
        if let LoaderSource::Path(path) = &self.source {
            if !path.is_dir() && matches!(entry_types, EntryType::Leaves | EntryType::All) {
                let mut visitor_error: Option<Error> = None;

                let mut bool_visitor = |e: &Entry<'_>| -> Result<bool> {
                    // Apply path filter if set - must match whole path segments.
                    if let PathFilter::Prefix(filter) = &self.path_filter {
                        if !path_matches_prefix(e.path, filter) {
                            return Ok(true);
                        }
                    }

                    report.record_visited_entry(e, false);
                    let mut entry = Entry::new(e.path, e.container_path, e.data);
                    entry.metadata = e.metadata;
                    entry.container_format = e.container_format;
                    entry.root_resource_fork =
                        e.path.strip_suffix(RESOURCE_FORK_SUFFIX) == Some(root_path.as_str());
                    match visitor(&entry) {
                        Ok(action) => Ok(action == VisitAction::Continue),
                        Err(err) => {
                            visitor_error = Some(err);
                            Err(visitor_error_sentinel())
                        }
                    }
                };

                let resource_result = resource_fork::visit_resource_fork(
                    path,
                    &mut bool_visitor,
                    options.numeric_identifiers,
                );

                if let Some(err) = visitor_error {
                    return Err(err);
                }

                if let Err(err) = resource_result {
                    report.push_diagnostic(
                        TraversalDiagnosticCode::ResourceForkTraversalFailed,
                        path.display().to_string(),
                        err.to_string(),
                    );
                }
            }
        }

        Ok(report)
    }

    fn source_name(&self) -> String {
        match &self.source {
            #[cfg(feature = "std")]
            LoaderSource::Path(path) => path.display().to_string(),
            LoaderSource::Bytes { name, .. } => name.clone(),
        }
    }

    /// Get information about the container without visiting entries.
    ///
    /// # Errors
    ///
    /// Returns an error if the file cannot be read or the format is not supported.
    pub fn info(&self) -> Result<ContainerInfo> {
        let (_source, container) = self.open_container(self.options())?;
        Ok(container.info())
    }
}

#[cfg(feature = "dos")]
struct DeferredVolume {
    path: String,
    container_path: String,
    relative: String,
    metadata: Option<crate::Metadata>,
    position: usize,
}

// By position. Where that goes back in the container more often than reading
// one set after the other, files that only differ in their extension stay
// together: going back in a compressed archive decodes it again.
#[cfg(feature = "dos")]
fn in_reading_order(volumes: Vec<DeferredVolume>) -> Vec<DeferredVolume> {
    fn stem(path: &str) -> &str {
        let name = last_path_component(path);
        name.rfind('.')
            .map_or(path, |dot| &path[..path.len() - name.len() + dot])
    }
    let steps_back = |order: &[usize]| order.windows(2).filter(|pair| pair[0] > pair[1]).count();
    // The lowest position, and which set came first.
    let mut sets = crate::compat::FastMap::<&str, (usize, usize)>::default();
    for (i, held) in volumes.iter().enumerate() {
        let set = sets
            .entry(stem(&held.relative))
            .or_insert((held.position, i));
        set.0 = set.0.min(held.position);
    }
    let mut order: Vec<usize> = (0..volumes.len()).collect();
    order.sort_by_key(|&i| (volumes[i].position, &volumes[i].path));
    let mut by_set = order.clone();
    by_set.sort_by_key(|&i| sets[stem(&volumes[i].relative)]);
    if steps_back(&by_set) < steps_back(&order) {
        order = by_set;
    }
    let mut volumes: Vec<_> = volumes.into_iter().map(Some).collect();
    order.iter().filter_map(|&i| volumes[i].take()).collect()
}

#[cfg(feature = "dos")]
struct MultipartContainer {
    inner: Box<dyn Container>,
    consumed: Vec<String>,
}

#[cfg(feature = "dos")]
impl Container for MultipartContainer {
    fn visit(&self, visitor: &mut dyn FnMut(&Entry<'_>) -> Result<bool>) -> Result<()> {
        self.inner.visit(visitor)
    }
    fn prefix(&self) -> &str {
        self.inner.prefix()
    }
    fn info(&self) -> ContainerInfo {
        self.inner.info()
    }
    fn skipped_entries(&self) -> Option<String> {
        self.inner.skipped_entries()
    }

    fn empty_directories(&self) -> &[String] {
        self.inner.empty_directories()
    }
    fn consumed_siblings(&self) -> &[String] {
        &self.consumed
    }
    fn get_file(&self, path: &str) -> Option<&[u8]> {
        self.inner.get_file(path)
    }
    fn read_file(&self, path: &str) -> Option<Cow<'_, [u8]>> {
        self.inner.read_file(path)
    }
    fn has_file(&self, path: &str) -> bool {
        self.inner.has_file(path)
    }
    fn is_partly_known(&self) -> bool {
        self.inner.is_partly_known()
    }
    fn read_cue_file(&self, sheet: &str, name: &str, limit: u64) -> Option<Cow<'_, [u8]>> {
        self.inner.read_cue_file(sheet, name, limit)
    }
    fn replay_matches(&self, path: &str, data: &[u8]) -> bool {
        self.inner.replay_matches(path, data)
    }
    fn sibling_key(&self, path: &str) -> String {
        self.inner.sibling_key(path)
    }
    #[cfg(feature = "macintosh")]
    fn has_resource_fork(&self, path: &str) -> bool {
        self.inner.has_resource_fork(path)
    }
    #[cfg(feature = "macintosh")]
    fn has_dir(&self, path: &str) -> bool {
        self.inner.has_dir(path)
    }
}

/// Recursively visit a container and its nested containers.
///
/// This is the core recursion logic - containers just yield entries,
/// and this function handles probing for nested containers based on
/// the `entry_types` parameter and visitor return value.
///
/// For containers, format detection happens BEFORE calling the visitor,
/// allowing the visitor to decide whether to descend. Children are
/// traversed AFTER calling the visitor, based on the return value.
fn visit_container_recursive<F>(
    container: &dyn Container,
    path_filter: &PathFilter,
    depth: u32,
    options: LoaderOptions,
    entry_types: EntryType,
    visitor: &mut F,
    report: &mut VisitReport,
    mut nesting: Option<&mut NestingBudget>,
    is_root_container: bool,
) -> Result<()>
where
    F: FnMut(&Entry<'_>) -> Result<VisitAction>,
{
    let prefix = container.prefix().to_string();
    // The visitor is not given the data, so it need not exist as a whole.
    if depth > 1 && options.wrapped != WrappedArchives::Whole {
        let streamed = container
            .open_streamed(depth - 1)
            .filter(|it| match path_filter {
                PathFilter::Prefix(filter) => path_matches_prefix(it.archive.prefix(), filter),
                PathFilter::None => true,
            });
        if let Some(streamed) = streamed {
            let Streamed {
                len,
                metadata,
                archive: inner,
            } = streamed;
            if let Some(budget) = nesting.as_deref_mut() {
                budget.spend(len.unwrap_or(0));
            }
            let path = inner.prefix().to_string();
            if options.wrapped == WrappedArchives::Announced {
                let mut entry = Entry::new(&path, &prefix, &[])
                    .with_metadata(&metadata)
                    .with_container_format(inner.info().format);
                report.record_visited_entry(&entry, true);
                entry.omitted = Some(len.unwrap_or(0));
                if visitor(&entry)? != VisitAction::Continue {
                    return Ok(());
                }
            }
            let mut own = None;
            if !admit_nested(
                nesting.as_deref_mut(),
                &mut own,
                len.unwrap_or(0),
                true,
                &path,
                report,
            ) {
                return Ok(());
            }
            visit_container_recursive(
                inner.as_ref(),
                path_filter,
                depth - 1,
                options,
                entry_types,
                visitor,
                report,
                nesting.as_deref_mut().or(own.as_mut()),
                false,
            )?;
            // The file itself is damaged, which only the visit has shown.
            if is_root_container && inner.visited_len().is_some() {
                for diagnostic in &mut report.diagnostics {
                    if diagnostic.code == TraversalDiagnosticCode::NestedContainerTraversalFailed
                        && diagnostic.path == path
                    {
                        diagnostic.code = TraversalDiagnosticCode::RootTraversalFailed;
                    }
                }
            }
            if let Some(visited) = inner.visited_len().filter(|_| len.is_none()) {
                if let Some(budget) = nesting {
                    budget.spend(visited);
                }
                if options.wrapped == WrappedArchives::Announced {
                    report.late_sizes.push((path, visited as u64));
                }
            }
            return Ok(());
        }
    }
    let mut visitor_error: Option<Error> = None;

    #[cfg(feature = "dos")]
    let cue_sheets = core::cell::RefCell::new(cue::SheetIndex::default());
    #[cfg(feature = "dos")]
    let consumed_volumes =
        core::cell::RefCell::new(crate::compat::FastMap::<String, ()>::default());
    // The files of sets that gave nothing, with the format of the set.
    #[cfg(feature = "dos")]
    let unread_volumes =
        core::cell::RefCell::new(crate::compat::FastMap::<String, ContainerFormat>::default());
    #[cfg(feature = "dos")]
    let deferred_volumes = core::cell::RefCell::new(Vec::<DeferredVolume>::new());
    #[cfg(feature = "dos")]
    let reloads = core::cell::RefCell::new(Reloads::new());
    #[cfg(feature = "macintosh")]
    let unread_sidecars = core::cell::RefCell::new(crate::compat::FastMap::<String, ()>::default());
    // Whether the split files seen so far can be joined.
    #[cfg(feature = "macintosh")]
    let split_sets =
        core::cell::RefCell::new(crate::compat::FastMap::<split::SetKey, bool>::default());
    // By name, so that files which can be their first part are read once.
    #[cfg(feature = "macintosh")]
    let split_heads = core::cell::RefCell::new(crate::compat::FastMap::<
        String,
        Option<split::Header>,
    >::default());
    #[cfg(feature = "macintosh")]
    let is_root_fork = is_root_container
        && matches!(
            container.info().format,
            ContainerFormat::ResourceFork | ContainerFormat::AppleDouble
        );
    // Files that are not visited as another one reads them, and containers
    // that could not be read, by their relative paths.
    #[cfg(feature = "macintosh")]
    let hidden_parts = core::cell::RefCell::new(Vec::<HiddenPart>::new());
    #[cfg(feature = "macintosh")]
    let unread = core::cell::RefCell::new(crate::compat::FastMap::<String, ()>::default());
    // `late` for an entry held back until the container had been visited.
    let mut visit_entry = |entry: &Entry<'_>, late: bool| -> Result<bool> {
        if let Some(budget) = nesting.as_deref_mut().filter(|_| !late) {
            budget.spend_entry(entry.data.len());
        }
        #[cfg(feature = "dos")]
        if !late {
            reloads.borrow_mut().allow_for(entry.data.len());
        }

        // Apply path filter if set - must match whole path segments.
        if let PathFilter::Prefix(filter) = path_filter {
            if !path_matches_prefix(entry.path, filter) {
                return Ok(true);
            }
        }

        // Opening it would read the rest of its set again, for nothing.
        #[cfg_attr(not(feature = "dos"), allow(unused_mut))]
        let mut is_unread_volume = false;
        #[cfg(feature = "dos")]
        if depth > 1 {
            if let Some(rel) = extract_relative_path(entry.path, &prefix) {
                if !unread_volumes.borrow().is_empty() {
                    let set = unread_volumes
                        .borrow()
                        .get(&container.sibling_key(&rel))
                        .copied();
                    is_unread_volume = set.is_some()
                        && container.replay_matches(&rel, entry.data)
                        && detect_format(entry.path, Some(entry.data)) == set;
                }
                if !consumed_volumes.borrow().is_empty()
                    && container.replay_matches(&rel, entry.data)
                    && consumed_volumes
                        .borrow()
                        .contains_key(&container.sibling_key(&rel))
                {
                    return Ok(true);
                }
                if !late && !is_unread_volume {
                    let position = if is_arj_archive(entry.data) {
                        arj::volume_number(&rel)
                            .filter(|&number| number > 0)
                            .filter(|_| {
                                arj::volumes_before(&rel).any(|name| container.has_file(&name))
                            })
                    } else if is_rar_archive(entry.data) {
                        rar::volume_position(&rel).filter(|_| {
                            rar::volumes_before(&rel).any(|name| container.has_file(&name))
                                || rar::sfx_first_volumes(&rel)
                                    .iter()
                                    .any(|name| container.has_file(name))
                        })
                    } else {
                        file_set_position(&rel, entry.data, container)
                    };
                    if let Some(position) =
                        position.filter(|_| container.replay_matches(&rel, entry.data))
                    {
                        deferred_volumes.borrow_mut().push(DeferredVolume {
                            path: entry.path.to_string(),
                            container_path: entry.container_path.to_string(),
                            relative: rel.into_owned(),
                            metadata: entry.metadata.cloned(),
                            position,
                        });
                        return Ok(true);
                    }
                }
                // Likewise a track file that a cue sheet beside it reads; it
                // is held back while that sheet is still to be visited.
                if !late {
                    // Not every file is worth reading on for.
                    let is_asked = !container.is_partly_known() || cue::may_be_in_set(&rel);
                    let exists = |path: &str| is_asked && container.has_file(path);
                    let mut sheets = cue_sheets.borrow_mut();
                    // A directory on disk can be searched for sheets whose
                    // names do not give them away.
                    #[cfg(feature = "std")]
                    if nesting.is_none() && sheets.enters_directory(&rel) {
                        for sheet in cue_sheets_beside(entry.path, &rel) {
                            let data = container.read_file(&sheet);
                            sheets.add_sheet(&sheet, data.as_deref(), &exists);
                        }
                    }
                    if sheets.hides(&rel, entry, &exists, &|path| container.read_file(path)) {
                        return Ok(true);
                    }
                }
            }
        }

        // An earlier segment of a Compact Pro set is read through the last
        // one, which holds the index.
        #[cfg(feature = "macintosh")]
        let mut is_unjoined = false;
        // Set for one part of the set only.
        #[cfg(feature = "macintosh")]
        let mut split_problem = None;
        #[cfg(feature = "macintosh")]
        if depth > 1 {
            if let Some(rel) = extract_relative_path(entry.path, &prefix) {
                if compactpro::is_read_through_later_segment(&rel, entry.data, &|name| {
                    container.read_file(name).map(Cow::into_owned)
                }) {
                    if options.unread_as_files {
                        let reader = Reader::SegmentAfter(entry.data[1]);
                        hidden_parts
                            .borrow_mut()
                            .push(HiddenPart::new(entry, &rel, reader));
                    }
                    return Ok(true);
                }
                // The parts of a split DiskDoubler file through the first one,
                // if all are there and sound.
                let siblings = |name: &str, take: &mut dyn FnMut(&[u8])| {
                    container.read_file(name).map(|part| take(&part)).is_some()
                };
                let exists = |name: &str| container.has_file(name);
                let head_of = |name: &str| {
                    let known = split_heads.borrow().get(name).copied();
                    known.unwrap_or_else(|| {
                        let part = container.read_file(name);
                        let head = part.and_then(|part| split::head(&part));
                        split_heads.borrow_mut().insert(name.into(), head);
                        head
                    })
                };
                if let Some((set, is_later)) = split::set_of(&rel, entry.data, &exists, &head_of)
                    .filter(|_| !container.is_opaque(entry))
                {
                    let first = set.0.clone();
                    let known = split_sets.borrow().get(&set).copied();
                    let is_sound = known.unwrap_or_else(|| {
                        split_problem = split::problem(&rel, entry.data, &siblings);
                        split_sets.borrow_mut().insert(set, split_problem.is_none());
                        split_problem.is_none()
                    });
                    if is_sound && is_later {
                        if options.unread_as_files {
                            let reader = Reader::File(first);
                            hidden_parts
                                .borrow_mut()
                                .push(HiddenPart::new(entry, &rel, reader));
                        }
                        return Ok(true);
                    }
                    is_unjoined = !is_sound;
                }
            }
        }

        // Look for an AppleDouble sidecar and, if present, extract the
        // type/creator + resource fork from it. This lets us enrich the entry
        // with Mac metadata while still running the normal yield/recurse flow
        // below — the previous approach yielded here and short-circuited, which
        // silently disabled recursion into container data forks (e.g. BinHex
        // .hqx files shipped alongside an `__MACOSX/._file` sidecar).
        #[cfg(feature = "macintosh")]
        let (ad_metadata_override, ad_resource_fork): (Option<Metadata>, Option<Vec<u8>>) = {
            // If this entry IS a sidecar and a companion data file exists in
            // the same container, hide it — the companion's iteration will
            // pick up the sidecar's metadata. A sidecar without a resource
            // fork holds only Finder info; it is also hidden when it belongs
            // to a directory or sits in a Finder zip's `__MACOSX/` tree.
            let rel = extract_relative_path(entry.path, &prefix);
            if let Some(rel) = rel.as_deref().filter(|rel| {
                apple_double::is_apple_double_path(rel)
                    && apple_double::is_apple_double_file(entry.data)
            }) {
                let companion = apple_double::data_fork_path(rel);
                // Unless reading it for the companion has failed.
                if companion
                    .as_deref()
                    .is_some_and(|c| container.has_file(c) && !container.was_visited_unaware(c))
                    && !unread_sidecars
                        .borrow()
                        .contains_key(&container.sibling_key(rel))
                {
                    return Ok(true);
                }
                if !apple_double::is_standalone_apple_double(entry.data)
                    && (apple_double::inside_macosx(rel).is_some()
                        || companion.as_deref().is_some_and(|c| container.has_dir(c)))
                {
                    return Ok(true);
                }
                (None, None)
            } else if let Some(rel) = rel.as_deref().filter(|_| !container.is_partly_known()) {
                let sidecar_data =
                    apple_double::resource_fork_paths(rel)
                        .into_iter()
                        .find_map(|p| {
                            let data = container.read_file(&p);
                            if data.is_none() && container.has_file(&p) {
                                unread_sidecars
                                    .borrow_mut()
                                    .insert(container.sibling_key(&p), ());
                            }
                            data
                        });
                match sidecar_data.as_deref() {
                    Some(data) if apple_double::is_apple_double_file(data) => {
                        match apple_double::AppleDoubleFile::parse(data) {
                            Ok(ad) => {
                                let metadata = ad.enrich(entry.metadata);
                                // An empty placeholder fork is no fork.
                                let rsrc = if ResourceFork::has_resources(&ad.resource_fork) {
                                    Some(ad.resource_fork)
                                } else {
                                    None
                                };
                                (metadata, rsrc)
                            }
                            Err(_) => (None, None),
                        }
                    }
                    _ => (None, None),
                }
            } else {
                (None, None)
            }
        };

        // Detect format BEFORE calling visitor (needed for container decisions).
        // Sibling-aware: NDIF disk images have no HFS signature in the data
        // fork (the descriptor lives in the sibling resource fork's `bcem`
        // resource). Consult either the in-container sibling or the just-
        // parsed AppleDouble resource fork.
        let detected_format = {
            let opaque = container.is_opaque(entry);
            // Left as the file it is, so that it can be joined later.
            #[cfg(feature = "macintosh")]
            let opaque = opaque || is_unjoined && entry.data.starts_with(split::MAGIC);
            let base = if opaque {
                None
            } else {
                detect_format(entry.path, Some(entry.data))
            };
            #[cfg(feature = "macintosh")]
            {
                if base.is_none() && !opaque {
                    let rsrc_path = format!("{}/..namedfork/rsrc", entry.path);
                    let sibling_bytes = container.get_file(&rsrc_path);
                    let has_ndif = sibling_bytes
                        .is_some_and(crate::formats::macintosh::hfs::is_ndif_resource_fork)
                        || ad_resource_fork
                            .as_deref()
                            .is_some_and(crate::formats::macintosh::hfs::is_ndif_resource_fork);
                    let type_code = ad_metadata_override
                        .as_ref()
                        .or(entry.metadata)
                        .and_then(|metadata| metadata.type_code);
                    if has_ndif {
                        Some(ContainerFormat::Hfs)
                    } else if type_code == Some(*b"PIT ") && is_encrypted_packit_archive(entry.data)
                    {
                        Some(ContainerFormat::PackIt)
                    } else {
                        base
                    }
                } else {
                    base
                }
            }
            #[cfg(not(feature = "macintosh"))]
            {
                base
            }
        };
        let is_container = detected_format.is_some();

        // Determine whether to visit this entry based on entry_types.
        let should_visit = match entry_types {
            EntryType::Leaves => !is_container,
            EntryType::Containers => is_container,
            EntryType::All => true,
        };

        // Prefer AppleDouble-derived metadata when we have it (type/creator
        // from the sidecar); otherwise keep whatever the container yielded.
        #[cfg(feature = "macintosh")]
        let metadata = ad_metadata_override.as_ref().or(entry.metadata);
        #[cfg(not(feature = "macintosh"))]
        let metadata = entry.metadata;
        let mut visited = Entry::new(entry.path, entry.container_path, entry.data);
        visited.metadata = metadata;
        visited.container_format = detected_format;
        #[cfg(feature = "macintosh")]
        {
            visited.root_resource_fork = is_root_fork
                && entry.path.strip_suffix(RESOURCE_FORK_SUFFIX) == Some(prefix.as_str());
        }

        // Call visitor if appropriate, with container_format set for containers.
        let recurse = if should_visit {
            report.record_visited_entry(entry, is_container);
            match visitor(&visited) {
                Ok(action) => {
                    if action == VisitAction::Handled && is_container {
                        report.record_handled_container(entry.path);
                    }
                    action == VisitAction::Continue
                }
                Err(err) => {
                    visitor_error = Some(err);
                    return Err(visitor_error_sentinel());
                }
            }
        } else {
            true
        };

        #[cfg(feature = "macintosh")]
        if let Some(problem) = split_problem.take_if(|_| recurse && !is_container) {
            report.push_diagnostic(
                TraversalDiagnosticCode::NestedContainerOpenFailed,
                entry.path,
                format!("{}: {problem}", split::LABEL),
            );
        }

        // Recurse into containers AFTER calling visitor, based on return value.
        let mut own_nesting = None;
        let progress = Progress::of(report);
        if recurse && is_container && depth <= 1 && entry_types != EntryType::Leaves {
            report.losses += 1;
        }
        if recurse
            && is_container
            && depth > 1
            && !is_unread_volume
            && admit_nested(
                nesting.as_deref_mut(),
                &mut own_nesting,
                entry.data.len(),
                true,
                entry.path,
                report,
            )
        {
            // Without `dos`, `cue` is a literal `None`.
            #[cfg_attr(not(feature = "dos"), allow(clippy::unnecessary_literal_unwrap))]
            let open_result = {
                // Only used inside the matching cfg-gated block of the closure
                // below — omit the binding entirely when the feature is off so
                // `-Dwarnings` doesn't trip on `unused_variables`.
                #[cfg(feature = "macintosh")]
                let ad_rsrc_ref = ad_resource_fork.as_deref();
                #[cfg(feature = "dos")]
                let cue = if matches!(detected_format, Some(ContainerFormat::CueBin)) {
                    extract_relative_path(entry.path, &prefix).map(|relative| {
                        CueBinContainer::from_bytes_with_limited_siblings(
                            entry.data,
                            entry.path.to_string(),
                            depth - 1,
                            &|name, limit| {
                                #[cfg(feature = "std")]
                                if let Some(root) = entry.cue_directory {
                                    return root.read(Path::new(name), limit).ok();
                                }
                                container
                                    .read_cue_file(&relative, name, limit)
                                    .map(Cow::into_owned)
                            },
                        )
                        .map(|cue| Box::new(cue) as Box<dyn Container>)
                    })
                } else {
                    None
                };
                #[cfg(feature = "dos")]
                let cue = cue.or_else(|| {
                    open_file_set(
                        entry.data,
                        entry.path,
                        entry.path.to_string(),
                        depth - 1,
                        detected_format,
                        &|path, limit, accepts| {
                            let path = extract_relative_path(path, &prefix)?;
                            let path = container.find_sibling(&path)?;
                            let key = container.sibling_key(&path);
                            let limit = limit.min(reloads.borrow().limit(&key));
                            let data = container.read_sibling(&path, limit, accepts)?;
                            reloads.borrow_mut().record(key, data.len());
                            Some(data.into_owned())
                        },
                    )
                    .transpose()
                });
                #[cfg(not(feature = "dos"))]
                let cue: Option<Result<Box<dyn Container + '_>>> = None;
                #[cfg(feature = "macintosh")]
                let cue = cue.or_else(|| {
                    (is_unjoined && is_split_part(detected_format, entry.data)).then(|| {
                        let problem = split_problem.take();
                        split::open_unjoined(entry.data, entry.path, depth - 1, problem)
                    })
                });
                cue.unwrap_or_else(|| {
                    open_container_internal_with_siblings(
                        entry.data,
                        entry.path,
                        entry.path,
                        depth - 1,
                        options,
                        |sibling_path| {
                            // If caller asks for this entry's `..namedfork/rsrc`
                            // and we have an AD sidecar resource fork in hand,
                            // serve that. Otherwise fall through to the container.
                            #[cfg(feature = "macintosh")]
                            {
                                let expected = format!("{}/..namedfork/rsrc", entry.path);
                                if let Some(rsrc) = ad_rsrc_ref {
                                    if sibling_path == expected {
                                        return Some(rsrc.to_vec());
                                    }
                                }
                            }
                            if let Some(data) = container.get_file(sibling_path) {
                                return Some(data.to_vec());
                            }
                            // Siblings named by full path, such as ARJ volumes.
                            #[cfg(any(feature = "macintosh", feature = "dos"))]
                            if let Some(rel) = extract_relative_path(sibling_path, &prefix) {
                                // Many small archives can name one large file.
                                #[cfg(all(feature = "macintosh", feature = "dos"))]
                                if matches!(
                                    detected_format,
                                    Some(
                                        ContainerFormat::InstallerVise | ContainerFormat::AppleTome
                                    )
                                ) {
                                    let key = container.sibling_key(&rel);
                                    let limit = reloads.borrow().limit(&key);
                                    let data = container.read_sibling(&rel, limit, |_| true)?;
                                    reloads.borrow_mut().record(key, data.len());
                                    return Some(data.into_owned());
                                }
                                return container.read_file(&rel).map(Cow::into_owned);
                            }
                            None
                        },
                        detected_format,
                    )
                })
            };
            #[cfg(feature = "dos")]
            if let Some(budget) = nesting.as_deref_mut() {
                budget.spend(reloads.borrow_mut().take_spent());
            }
            #[cfg(feature = "dos")]
            let consumed = open_result
                .as_ref()
                .map_or_else(|_| Vec::new(), |opened| opened.consumed_siblings().to_vec());
            #[cfg(feature = "dos")]
            let is_open_sheet =
                open_result.is_ok() && detected_format == Some(ContainerFormat::CueBin);
            if let Err(err) = visit_nested(
                open_result,
                entry.path,
                path_filter,
                depth - 1,
                options,
                entry_types,
                visitor,
                report,
                nesting.as_deref_mut().or(own_nesting.as_mut()),
            ) {
                visitor_error = Some(err);
                return Err(visitor_error_sentinel());
            }
            // The other files of a set that gave nothing are visited too.
            #[cfg(feature = "dos")]
            {
                let is_read = !(options.unread_as_files && progress.is_only_loss(report));
                for name in &consumed {
                    if let Some(relative) = extract_relative_path(name, &prefix) {
                        let found = container.find_sibling(&relative);
                        let relative = found.as_deref().unwrap_or(&relative);
                        let key = container.sibling_key(relative);
                        if is_read {
                            consumed_volumes.borrow_mut().insert(key, ());
                        } else if let Some(format) = detected_format {
                            unread_volumes.borrow_mut().insert(key, format);
                        }
                    }
                }
                if is_read && is_open_sheet {
                    if let Some(rel) = extract_relative_path(entry.path, &prefix) {
                        cue_sheets.borrow_mut().sheet_opened(&rel);
                    }
                }
            }
        }
        let is_unread = options.unread_as_files
            && recurse
            && is_container
            && (is_unread_volume || progress.is_only_loss(report))
            && is_in_scope(entry.path, path_filter);
        // A segment that is damaged or has no successor is no container.
        #[cfg(feature = "macintosh")]
        if is_unread || options.unread_as_files && !is_container && is_later_segment(entry.data) {
            if let Some(rel) = extract_relative_path(entry.path, &prefix) {
                unread.borrow_mut().insert(container.sibling_key(&rel), ());
            }
        }
        if is_unread {
            report
                .empty_directories
                .truncate(progress.empty_directories);
            visited.unread_container = true;
            report.record_visited_entry(&visited, false);
            if let Err(err) = visitor(&visited) {
                visitor_error = Some(err);
                return Err(visitor_error_sentinel());
            }
        }

        // If we had an AppleDouble sidecar with a resource fork AND we did not
        // route that resource fork through the HFS/NDIF descent above, yield
        // it as its own `..namedfork/rsrc` entry and descend into it, so its
        // resources appear exactly as a native or MacBinary fork's would.
        #[cfg(feature = "macintosh")]
        if let Some(rsrc) = ad_resource_fork {
            let rsrc_path = format!("{}{RESOURCE_FORK_SUFFIX}", entry.path);
            let filtered_out = matches!(path_filter, PathFilter::Prefix(filter)
                if !path_matches_prefix(&rsrc_path, filter));
            if (is_unread || !matches!(detected_format, Some(ContainerFormat::Hfs)))
                && !filtered_out
                && !has_native_resource_fork(container, entry.path, &prefix)
            {
                let rsrc_entry = Entry::new(&rsrc_path, entry.container_path, &rsrc)
                    .with_container_format(ContainerFormat::ResourceFork);
                let recurse = if matches!(entry_types, EntryType::Containers | EntryType::All) {
                    report.record_visited_entry(&rsrc_entry, true);
                    match visitor(&rsrc_entry) {
                        Ok(action) => {
                            if action == VisitAction::Handled {
                                report.record_handled_container(&rsrc_path);
                            }
                            action == VisitAction::Continue
                        }
                        Err(err) => {
                            visitor_error = Some(err);
                            return Err(visitor_error_sentinel());
                        }
                    }
                } else {
                    true
                };
                let progress = Progress::of(report);
                if recurse
                    && depth > 1
                    && admit_nested(
                        nesting.as_deref_mut(),
                        &mut own_nesting,
                        rsrc.len(),
                        false,
                        &rsrc_path,
                        report,
                    )
                {
                    let open_result = open_container_internal(
                        &rsrc,
                        &rsrc_path,
                        &rsrc_path,
                        depth - 1,
                        options,
                        Some(ContainerFormat::ResourceFork),
                    );
                    if let Err(err) = visit_nested(
                        open_result,
                        &rsrc_path,
                        path_filter,
                        depth - 1,
                        options,
                        entry_types,
                        visitor,
                        report,
                        nesting.as_deref_mut().or(own_nesting.as_mut()),
                    ) {
                        visitor_error = Some(err);
                        return Err(visitor_error_sentinel());
                    }
                }
                if options.unread_as_files
                    && recurse
                    && progress.is_only_loss(report)
                    && is_in_scope(&rsrc_path, path_filter)
                {
                    let mut visited = rsrc_entry;
                    visited.unread_container = true;
                    report.record_visited_entry(&visited, false);
                    if let Err(err) = visitor(&visited) {
                        visitor_error = Some(err);
                        return Err(visitor_error_sentinel());
                    }
                }
            }
        }

        Ok(true)
    };

    #[cfg(not(feature = "dos"))]
    let visit_result = container.visit(&mut |entry: &Entry<'_>| visit_entry(entry, false));
    // Held back entries that the container no longer gives.
    #[cfg(any(feature = "dos", feature = "macintosh"))]
    let mut lost = Vec::new();
    #[cfg(feature = "dos")]
    let visit_result = {
        // Only a visitor error makes `visit_entry` fail.
        let mut visitor_failed = false;
        let visit_result = container.visit(&mut |entry: &Entry<'_>| {
            let result = visit_entry(entry, false);
            visitor_failed |= result.is_err();
            result
        });
        let deferred = core::mem::take(&mut *deferred_volumes.borrow_mut());
        let deferred = in_reading_order(deferred);
        for held in deferred {
            if visitor_failed {
                break;
            }
            if consumed_volumes
                .borrow()
                .contains_key(&container.sibling_key(&held.relative))
            {
                continue;
            }
            if let Some(data) = container.read_file(&held.relative) {
                let mut entry = Entry::new(&held.path, &held.container_path, &data);
                entry.metadata = held.metadata.as_ref();
                visitor_failed = visit_entry(&entry, true).is_err();
            } else {
                lost.push(held.path);
            }
        }
        // Track files whose cue sheet was not opened after all.
        let unlisted = cue_sheets.borrow_mut().take_unlisted();
        for held in unlisted {
            if visitor_failed {
                break;
            }
            if let Some(data) = container.read_file(&held.file) {
                let mut entry = Entry::new(&held.path, &held.container_path, &data);
                entry.metadata = held.metadata.as_ref();
                visitor_failed = visit_entry(&entry, true).is_err();
            } else {
                lost.push(held.path);
            }
        }
        visit_result
    };
    #[cfg(feature = "macintosh")]
    if visitor_error.is_none() {
        let unread = unread.into_inner();
        for part in hidden_parts.into_inner() {
            let is_unread = |name: &str| unread.contains_key(&container.sibling_key(name));
            let is_lost = !unread.is_empty()
                && match &part.reader {
                    Reader::File(name) => is_unread(name),
                    Reader::SegmentAfter(own) => (own + 1..u8::MAX).any(|number| {
                        compactpro::segment_names(&part.relative, *own, number)
                            .iter()
                            .any(|name| is_unread(name))
                    }),
                };
            if !is_lost {
                continue;
            }
            let Some(data) = container.read_file(&part.relative) else {
                lost.push(part.path);
                continue;
            };
            let mut entry = Entry::new(&part.path, &part.container_path, &data);
            entry.metadata = part.metadata.as_ref();
            entry.unread_container = true;
            report.record_visited_entry(&entry, false);
            visitor(&entry)?;
        }
    }
    #[cfg(any(feature = "dos", feature = "macintosh"))]
    for path in lost {
        report.lost_entries += 1;
        report.push_diagnostic(
            TraversalDiagnosticCode::ContainerEntriesSkipped,
            path,
            "held back as part of a set, but could not be read a second time",
        );
    }

    if let Some(err) = visitor_error {
        return Err(err);
    }

    report.list_empty_directories(container, path_filter);

    if let Err(err) = visit_result {
        report.push_diagnostic(
            if is_root_container {
                TraversalDiagnosticCode::RootTraversalFailed
            } else {
                TraversalDiagnosticCode::NestedContainerTraversalFailed
            },
            prefix,
            err.to_string(),
        );
    } else if let Some(message) = container.skipped_entries() {
        report.push_diagnostic(
            TraversalDiagnosticCode::ContainerEntriesSkipped,
            prefix,
            message,
        );
    }

    Ok(())
}

// What had been visited before a nested container.
struct Progress {
    delivered: usize,
    losses: usize,
    empty_directories: usize,
}

impl Progress {
    fn of(report: &VisitReport) -> Self {
        Self {
            delivered: report.delivered,
            losses: report.losses,
            empty_directories: report.empty_directories.len(),
        }
    }

    // Whether entries were lost since then, and none with data reached the
    // visitor.
    const fn is_only_loss(&self, report: &VisitReport) -> bool {
        report.delivered == self.delivered && report.losses > self.losses
    }
}

// A filter for something inside a container does not ask for that container.
fn is_in_scope(path: &str, path_filter: &PathFilter) -> bool {
    match path_filter {
        PathFilter::Prefix(filter) => is_at_or_below(path, "", filter),
        PathFilter::None => true,
    }
}

#[cfg(feature = "macintosh")]
enum Reader {
    File(String),
    // The last Compact Pro segment, which has a higher number than this.
    SegmentAfter(u8),
}

// Whether `data` can be a Compact Pro segment that earlier ones are read through.
#[cfg(feature = "macintosh")]
const fn is_later_segment(data: &[u8]) -> bool {
    data.len() >= 8 && data[0] == 1 && data[1] > 1
}

// A file of a set that is read through another one.
#[cfg(feature = "macintosh")]
struct HiddenPart {
    path: String,
    container_path: String,
    relative: String,
    metadata: Option<Metadata>,
    reader: Reader,
}

#[cfg(feature = "macintosh")]
impl HiddenPart {
    fn new(entry: &Entry<'_>, relative: &str, reader: Reader) -> Self {
        Self {
            path: entry.path.to_string(),
            container_path: entry.container_path.to_string(),
            relative: relative.to_string(),
            metadata: entry.metadata.cloned(),
            reader,
        }
    }
}

// Whether a nested container of `len` bytes may be opened; `yielded` when
// the parent container yielded those bytes as an entry. Without a shared
// budget the parent is a directory and the file starts one of its own.
fn admit_nested(
    shared: Option<&mut NestingBudget>,
    own: &mut Option<NestingBudget>,
    len: usize,
    yielded: bool,
    path: &str,
    report: &mut VisitReport,
) -> bool {
    let Some(budget) = shared else {
        *own = Some(NestingBudget::for_input(len));
        return true;
    };
    match budget.open(if yielded { 0 } else { len }) {
        NestingCharge::Accepted => true,
        NestingCharge::FirstRefused => {
            report.push_diagnostic(
                TraversalDiagnosticCode::NestedContainerOpenFailed,
                path,
                "the entries of this input exceed its budget; \
                 this and all further nested containers are not opened",
            );
            false
        }
        NestingCharge::Refused => {
            report.losses += 1;
            false
        }
    }
}

// Open failures become diagnostics; only visitor errors propagate.
#[allow(clippy::too_many_arguments)]
fn visit_nested<F>(
    open_result: Result<Box<dyn Container + '_>>,
    path: &str,
    path_filter: &PathFilter,
    depth: u32,
    options: LoaderOptions,
    entry_types: EntryType,
    visitor: &mut F,
    report: &mut VisitReport,
    nesting: Option<&mut NestingBudget>,
) -> Result<()>
where
    F: FnMut(&Entry<'_>) -> Result<VisitAction>,
{
    match open_result {
        Ok(nested) => visit_container_recursive(
            nested.as_ref(),
            path_filter,
            depth,
            options,
            entry_types,
            visitor,
            report,
            nesting,
            false,
        ),
        Err(err) => {
            report.push_diagnostic(
                TraversalDiagnosticCode::NestedContainerOpenFailed,
                path,
                err.to_string(),
            );
            Ok(())
        }
    }
}

// A native fork (macOS filesystem, or one an archive stores itself) is yielded
// by the container. On non-HFS volumes macOS synthesizes it from the `._name`
// sidecar, so yielding the sidecar's fork as well would duplicate it.
#[cfg(feature = "macintosh")]
fn has_native_resource_fork(container: &dyn Container, entry_path: &str, prefix: &str) -> bool {
    extract_relative_path(entry_path, prefix).is_some_and(|rel| container.has_resource_fork(&rel))
}

// The cue sheets in the directory of the file at `entry_path`, which is at
// `rel` in a directory container; as paths in that container.
#[cfg(all(feature = "std", feature = "dos"))]
fn cue_sheets_beside(entry_path: &str, rel: &str) -> Vec<String> {
    const MAX_SHEET_SIZE: u64 = 1024 * 1024;
    let directory = &rel[..rel.len() - last_path_component(rel).len()];
    let Some(Ok(listing)) = Path::new(entry_path).parent().map(fs::read_dir) else {
        return Vec::new();
    };
    listing
        .flatten()
        .filter(|item| {
            item.metadata()
                .is_ok_and(|meta| meta.is_file() && meta.len() <= MAX_SHEET_SIZE)
        })
        .filter_map(|item| item.file_name().into_string().ok())
        .filter(|name| path_extension(name).is_some_and(|ext| ext.eq_ignore_ascii_case("cue")))
        .map(|name| format!("{directory}{name}"))
        .collect()
}

fn visitor_error_sentinel() -> Error {
    Error::invalid_format("__unretro_internal_visitor_error__")
}

// ============================================================================
// Module-level helper functions
// ============================================================================

fn last_path_component(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

#[cfg(any(
    feature = "common",
    feature = "xz",
    feature = "macintosh",
    feature = "amiga"
))]
// Matches `std::path::Path::file_stem` semantics without requiring `std::path`
// (this code compiles under `no_std`). Specifically:
//   * "foo.ext"    -> Some("foo")
//   * "foo.tar.gz" -> Some("foo.tar")   (strip only the last extension)
//   * "foo"        -> Some("foo")       (no dot: return whole basename)
//   * ".hidden"    -> Some(".hidden")   (leading-dot only: treat as a name)
//   * ""           -> None
// The earlier string-based port of this helper returned None for the no-dot
// case, which made nested gzip entries without a `.gz` suffix in their path
// (e.g. `.fseventsd/00000000060057b1`) render with inner name `unknown`.
fn path_file_stem(path: &str) -> Option<&str> {
    let file_name = last_path_component(path);
    if file_name.is_empty() {
        return None;
    }
    match file_name.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() => Some(stem),
        _ => Some(file_name),
    }
}

// A compressed tar or cpio shorthand keeps the inner extension.
#[cfg(any(feature = "common", feature = "xz", feature = "macintosh"))]
pub(crate) fn decompressed_name(path: &str) -> String {
    #[cfg(feature = "common")]
    let path = compress::part_name(path).map_or(path, |(whole, _)| whole);
    let stem = path_file_stem(path).unwrap_or("unknown");
    match path_extension(path) {
        Some(ext)
            if ["tgz", "tzst", "txz", "tlz", "tbz2", "tbz", "tb2", "taz"]
                .iter()
                .any(|short| ext.eq_ignore_ascii_case(short)) =>
        {
            format!("{stem}.tar")
        }
        // As macOS Archive Utility writes them.
        Some(ext) if ext.eq_ignore_ascii_case("cpgz") => format!("{stem}.cpio"),
        _ => stem.to_string(),
    }
}

fn path_extension(path: &str) -> Option<&str> {
    let file_name = last_path_component(path);
    let (_, ext) = file_name.rsplit_once('.')?;
    if ext.is_empty() { None } else { Some(ext) }
}

fn open_container_internal<'a>(
    data: &'a [u8],
    path: &str,
    prefix: &str,
    depth: u32,
    options: LoaderOptions,
    pre_detected_format: Option<ContainerFormat>,
) -> Result<Box<dyn Container + 'a>> {
    let format = pre_detected_format.or_else(|| detect_format(path, Some(data)));
    if reads_in_place(format) {
        open_in_place(data, path, prefix, depth, options, format)
    } else {
        open_detached(data, path, prefix, depth, options, format)
    }
}

// Whether a container of this format leaves its data where it is and decodes
// it while it is visited.
const fn reads_in_place(format: Option<ContainerFormat>) -> bool {
    match format {
        #[cfg(feature = "common")]
        Some(
            ContainerFormat::Cpio
            | ContainerFormat::Tar
            | ContainerFormat::Gzip
            | ContainerFormat::Bzip2
            | ContainerFormat::Zstd
            | ContainerFormat::Compress,
        ) => true,
        #[cfg(feature = "xz")]
        Some(ContainerFormat::Xz) => true,
        #[cfg(feature = "macintosh")]
        Some(ContainerFormat::Pbzx | ContainerFormat::Xar) => true,
        #[cfg(feature = "game")]
        Some(ContainerFormat::Wad2 | ContainerFormat::Grp | ContainerFormat::Hog) => true,
        #[cfg(feature = "dos")]
        Some(ContainerFormat::SevenZip) => true,
        #[cfg(feature = "amiga")]
        Some(ContainerFormat::Rdb) => true,
        _ => false,
    }
}

#[allow(unused_variables)] // Depends on the enabled formats.
fn open_in_place<'a, D: AsRef<[u8]> + Send + Sync + 'a>(
    data: D,
    path: &str,
    prefix: &str,
    depth: u32,
    options: LoaderOptions,
    format: Option<ContainerFormat>,
) -> Result<Box<dyn Container + 'a>> {
    if depth == 0 {
        return Err(Error::MaxDepthExceeded);
    }
    // Archives below the last level are entries like any other.
    #[cfg(any(feature = "common", feature = "xz", feature = "dos"))]
    let in_pieces = depth > 1 && options.wrapped != WrappedArchives::Whole;
    match format {
        #[cfg(feature = "common")]
        Some(ContainerFormat::Tar) => Ok(Box::new(TarContainer::from_bytes(
            data,
            prefix.to_string(),
            depth,
        )?)),
        #[cfg(feature = "common")]
        Some(ContainerFormat::Gzip) => Ok(Box::new(GzipContainer::from_bytes(
            data,
            prefix.to_string(),
            decompressed_name(path),
            in_pieces,
        )?)),
        #[cfg(feature = "common")]
        Some(ContainerFormat::Bzip2) => Ok(Box::new(Bzip2Container::from_bytes(
            data,
            prefix.to_string(),
            decompressed_name(path),
            in_pieces,
        )?)),
        #[cfg(feature = "common")]
        Some(ContainerFormat::Zstd) => Ok(Box::new(ZstdContainer::from_bytes(
            data,
            prefix.to_string(),
            decompressed_name(path),
            in_pieces,
        )?)),
        #[cfg(feature = "common")]
        Some(ContainerFormat::Compress) => Ok(Box::new(CompressContainer::from_bytes(
            data,
            prefix.to_string(),
            decompressed_name(path),
            in_pieces,
        )?)),
        #[cfg(feature = "xz")]
        Some(ContainerFormat::Xz) => Ok(Box::new(XzContainer::from_bytes(
            data,
            prefix.to_string(),
            decompressed_name(path),
            in_pieces,
        )?)),
        #[cfg(feature = "common")]
        Some(ContainerFormat::Cpio) => Ok(Box::new(CpioContainer::from_bytes(
            data,
            prefix.to_string(),
            depth,
        )?)),
        #[cfg(feature = "macintosh")]
        Some(ContainerFormat::Pbzx) => Ok(Box::new(PbzxContainer::from_bytes(
            data,
            prefix.to_string(),
            decompressed_name(path),
            depth,
        )?)),
        #[cfg(feature = "macintosh")]
        Some(ContainerFormat::Xar) => Ok(Box::new(XarContainer::from_bytes(
            data,
            prefix.to_string(),
            depth,
        )?)),
        #[cfg(feature = "game")]
        Some(ContainerFormat::Wad2) => Ok(Box::new(wad2::open(data, prefix.to_string(), depth)?)),
        #[cfg(feature = "game")]
        Some(ContainerFormat::Grp) => Ok(Box::new(grp::open(data, prefix.to_string(), depth)?)),
        #[cfg(feature = "game")]
        Some(ContainerFormat::Hog) => Ok(Box::new(hog::open(data, prefix.to_string(), depth)?)),
        #[cfg(feature = "dos")]
        Some(ContainerFormat::SevenZip) => Ok(Box::new(SevenZipContainer::from_bytes(
            data,
            prefix.to_string(),
            depth,
            in_pieces,
        )?)),
        #[cfg(feature = "amiga")]
        Some(ContainerFormat::Rdb) => Ok(Box::new(RdbContainer::from_bytes(
            data,
            prefix.to_string(),
            depth,
            options.numeric_identifiers,
        )?)),
        _ => Err(Error::unsupported("this format is not read in place")),
    }
}

// For all other formats: the container has what it needs of `data`.
fn open_detached(
    data: &[u8],
    path: &str,
    prefix: &str,
    depth: u32,
    options: LoaderOptions,
    format: Option<ContainerFormat>,
) -> Result<Box<dyn Container>> {
    if depth == 0 {
        return Err(Error::MaxDepthExceeded);
    }

    #[cfg(not(any(feature = "macintosh", feature = "dos", feature = "next")))]
    let _ = options;
    #[cfg(not(any(
        feature = "common",
        feature = "amiga",
        feature = "macintosh",
        feature = "game",
        feature = "dos",
        feature = "next",
        feature = "beos",
        feature = "lisa"
    )))]
    let _ = (data, prefix);

    // A volume in 2056- or 2336-byte sectors is opened from its user data.
    #[cfg(any(feature = "macintosh", feature = "dos"))]
    if let Some(opened) = open_xa_framed(data, path, prefix, depth, options, format) {
        return opened;
    }

    match format {
        #[cfg(feature = "amiga")]
        Some(ContainerFormat::Lha) => Ok(Box::new(LhaContainer::from_bytes(
            data,
            prefix.to_string(),
            depth,
        )?)),
        #[cfg(feature = "amiga")]
        Some(ContainerFormat::Adf) => Ok(Box::new(AdfContainer::from_bytes(
            data,
            prefix.to_string(),
            depth,
        )?)),
        #[cfg(feature = "amiga")]
        Some(ContainerFormat::Dms) => Ok(Box::new(DmsContainer::from_bytes(
            data,
            prefix.to_string(),
            path_file_stem(path).unwrap_or("unknown"),
            depth,
        )?)),
        #[cfg(feature = "dos")]
        Some(ContainerFormat::Rar) => Ok(Box::new(RarContainer::from_bytes(
            data,
            prefix.to_string(),
            depth,
        )?)),
        #[cfg(feature = "common")]
        Some(ContainerFormat::Zip) => Ok(Box::new(ZipContainer::from_bytes(
            data,
            prefix.to_string(),
            depth,
        )?)),
        #[cfg(feature = "macintosh")]
        Some(ContainerFormat::Hfs) => Ok(with_iso_side(
            open_mac_disk(data, prefix.to_string(), depth, options, |_| None)?,
            data,
            depth,
        )),
        #[cfg(feature = "macintosh")]
        Some(ContainerFormat::Apm) => Ok(with_iso_side(
            Box::new(ApmContainer::from_bytes(
                data,
                prefix.to_string(),
                depth,
                options.numeric_identifiers,
            )?),
            data,
            depth,
        )),
        #[cfg(feature = "macintosh")]
        Some(ContainerFormat::StuffIt) => Ok(Box::new(StuffItContainer::from_bytes(
            data,
            prefix.to_string(),
            depth,
        )?)),
        #[cfg(feature = "macintosh")]
        Some(ContainerFormat::CompactPro) => Ok(Box::new(CompactProContainer::from_bytes(
            data,
            prefix.to_string(),
            depth,
        )?)),
        #[cfg(feature = "macintosh")]
        Some(ContainerFormat::StuffItX) => {
            Ok(Box::new(stuffitx::open(data, prefix.to_string(), depth)?))
        }
        #[cfg(feature = "macintosh")]
        Some(ContainerFormat::PackIt) => {
            Ok(Box::new(packit::open(data, prefix.to_string(), depth)?))
        }
        #[cfg(feature = "macintosh")]
        Some(ContainerFormat::DiskDoubler) => Ok(Box::new(diskdoubler::open(
            data,
            prefix.to_string(),
            depth,
            last_path_component(path),
        )?)),
        #[cfg(feature = "macintosh")]
        Some(ContainerFormat::InstallerVise | ContainerFormat::AppleTome) => open_mac_installer(
            data,
            path,
            prefix,
            depth,
            format,
            options.numeric_identifiers,
            &|_| None,
        ),
        #[cfg(feature = "macintosh")]
        Some(ContainerFormat::BinHex) => Ok(Box::new(BinHexContainer::from_bytes(
            data,
            prefix.to_string(),
            depth,
        )?)),
        #[cfg(feature = "macintosh")]
        Some(ContainerFormat::MacBinary) => Ok(Box::new(MacBinaryContainer::from_bytes(
            data,
            prefix.to_string(),
            depth,
        )?)),
        #[cfg(feature = "macintosh")]
        Some(ContainerFormat::AppleSingle) => Ok(Box::new(AppleSingleContainer::from_bytes(
            data,
            prefix.to_string(),
            depth,
        )?)),
        #[cfg(feature = "macintosh")]
        Some(ContainerFormat::AppleDouble) => Ok(Box::new(
            apple_double::AppleDoubleContainer::from_bytes(data, prefix.to_string())?,
        )),
        #[cfg(feature = "macintosh")]
        Some(ContainerFormat::ResourceFork) => {
            if prefix.ends_with(RESOURCE_FORK_SUFFIX) {
                Ok(Box::new(ResourceForkContainer::from_bytes_with_options(
                    data,
                    prefix.to_string(),
                    options.numeric_identifiers,
                )?))
            } else {
                // Content-detected: nest the fork one level down so its
                // resources have the same path shape as every other fork.
                Ok(Box::new(BareResourceForkContainer::new(
                    data,
                    prefix.to_string(),
                )))
            }
        }
        #[cfg(feature = "game")]
        Some(ContainerFormat::Scumm) => Ok(Box::new(ScummContainer::from_bytes(
            data,
            prefix.to_string(),
            depth,
        )?)),
        #[cfg(feature = "game")]
        Some(ContainerFormat::ScummSpeech) => Ok(Box::new(ScummSpeechContainer::from_bytes(
            data,
            prefix.to_string(),
            depth,
        )?)),
        #[cfg(feature = "game")]
        Some(ContainerFormat::Wad) => Ok(Box::new(WadContainer::from_bytes(
            data,
            prefix.to_string(),
            depth,
        )?)),
        #[cfg(feature = "game")]
        Some(ContainerFormat::Pak) => Ok(Box::new(PakContainer::from_bytes(
            data,
            prefix.to_string(),
            depth,
        )?)),
        #[cfg(feature = "game")]
        Some(ContainerFormat::Wolf3d) => Ok(Box::new(Wolf3dContainer::from_bytes(
            data,
            prefix.to_string(),
            depth,
        )?)),
        #[cfg(feature = "game")]
        Some(ContainerFormat::ImuseBundle) => Ok(Box::new(ImuseBundleContainer::from_bytes(
            data,
            prefix.to_string(),
            depth,
        )?)),
        #[cfg(feature = "dos")]
        Some(ContainerFormat::Fat) => Ok(Box::new(FatContainer::from_bytes(
            data,
            prefix.to_string(),
            depth,
        )?)),
        #[cfg(feature = "dos")]
        Some(ContainerFormat::Mbr) => Ok(Box::new(MbrContainer::from_bytes(
            data,
            prefix.to_string(),
            depth,
            options.numeric_identifiers,
        )?)),
        #[cfg(feature = "dos")]
        Some(ContainerFormat::Gpt) => Ok(Box::new(GptContainer::from_bytes(
            data,
            prefix.to_string(),
            depth,
            options.numeric_identifiers,
        )?)),
        #[cfg(feature = "dos")]
        Some(ContainerFormat::Iso9660) => Ok(Box::new(Iso9660Container::from_bytes(
            data,
            prefix.to_string(),
            depth,
        )?)),
        #[cfg(feature = "dos")]
        Some(ContainerFormat::Arj) => Ok(Box::new(ArjContainer::from_bytes(
            data,
            prefix.to_string(),
            depth,
        )?)),
        #[cfg(feature = "dos")]
        Some(
            ContainerFormat::Cab
            | ContainerFormat::InstallShieldZ
            | ContainerFormat::InstallShieldCab
            | ContainerFormat::InstallShieldExe
            | ContainerFormat::MsCompress
            | ContainerFormat::Nsis
            | ContainerFormat::InnoSetup
            | ContainerFormat::Wise
            | ContainerFormat::Msi,
        ) => open_file_set(data, path, prefix.to_string(), depth, format, &|_, _, _| {
            None
        })?
        .ok_or_else(|| Error::invalid_format("Not an installer archive")),
        #[cfg(feature = "dos")]
        Some(ContainerFormat::Arc) => Ok(Box::new(arc::open(
            data,
            prefix.to_string(),
            depth,
            last_path_component(path),
        )?)),
        #[cfg(feature = "dos")]
        Some(ContainerFormat::Zoo) => Ok(Box::new(zoo::open(data, prefix.to_string(), depth)?)),
        #[cfg(feature = "dos")]
        Some(ContainerFormat::FreeArc) => Ok(Box::new(FreeArcContainer::from_bytes(
            data,
            prefix.to_string(),
            depth,
        )?)),
        #[cfg(feature = "dos")]
        Some(ContainerFormat::CueBin) => Ok(Box::new(CueBinContainer::from_bytes(
            data,
            prefix.to_string(),
            depth,
        )?)),
        #[cfg(feature = "dos")]
        Some(ContainerFormat::Nrg) => Ok(Box::new(NrgContainer::from_bytes(
            data,
            prefix.to_string(),
            depth,
        )?)),
        #[cfg(feature = "dos")]
        Some(ContainerFormat::Udf) => Ok(Box::new(UdfContainer::from_bytes(
            data,
            prefix.to_string(),
            depth,
        )?)),
        #[cfg(feature = "next")]
        Some(ContainerFormat::NextDisklabel) => Ok(Box::new(NextDisklabelContainer::from_bytes(
            data,
            prefix.to_string(),
            depth,
            options.numeric_identifiers,
        )?)),
        #[cfg(feature = "next")]
        Some(ContainerFormat::Ufs) => Ok(Box::new(UfsContainer::from_bytes(
            data,
            prefix.to_string(),
            depth,
        )?)),
        #[cfg(feature = "beos")]
        Some(ContainerFormat::Bfs) => Ok(Box::new(BfsContainer::from_bytes(
            data,
            prefix.to_string(),
            depth,
        )?)),
        #[cfg(feature = "lisa")]
        Some(ContainerFormat::LisaFs) => Ok(Box::new(LisaFsContainer::from_bytes(
            data,
            prefix.to_string(),
            depth,
        )?)),
        Some(ContainerFormat::Unknown) | None => Err(Error::unsupported(format!(
            "Could not detect container format for: {path}"
        ))),
        Some(format) => Err(Error::unsupported(format!(
            "Format '{}' detected but feature not enabled",
            format.name()
        ))),
    }
}

// `sibling` finds the other files of a set by name.
#[cfg(feature = "macintosh")]
fn open_mac_installer(
    data: &[u8],
    path: &str,
    prefix: &str,
    depth: u32,
    format: Option<ContainerFormat>,
    numeric_identifiers: bool,
    sibling: &dyn Fn(&str) -> Option<Vec<u8>>,
) -> Result<Box<dyn Container>> {
    let name = last_path_component(path);
    let prefix = prefix.to_string();
    Ok(if format == Some(ContainerFormat::AppleTome) {
        Box::new(
            AppleTomeContainer::from_bytes_with_siblings(data, prefix, depth, name, &|name| {
                sibling(last_path_component(name))
            })?
            .with_numeric_identifiers(numeric_identifiers),
        )
    } else {
        Box::new(InstallerViseContainer::from_bytes_with_siblings(
            data, prefix, depth, name, sibling,
        )?)
    })
}

/// Open a container with sibling file lookup capability.
///
/// This is used when recursing into nested containers, allowing formats like
/// HFS/NDIF to access sibling files (e.g., resource forks) from the parent container.
// `get_sibling` is used only when feature `macintosh` is enabled, so allow
// `unused_variables` here instead of duplicating the fn body under cfg gates.
#[allow(unused_variables)]
fn open_container_internal_with_siblings<'a, F>(
    data: &'a [u8],
    path: &str,
    prefix: &str,
    depth: u32,
    options: LoaderOptions,
    get_sibling: F,
    pre_detected_format: Option<ContainerFormat>,
) -> Result<Box<dyn Container + 'a>>
where
    F: Fn(&str) -> Option<Vec<u8>>,
{
    if depth == 0 {
        return Err(Error::MaxDepthExceeded);
    }

    // For HFS, we need to check for NDIF resource fork
    #[cfg(feature = "macintosh")]
    {
        let format = pre_detected_format
            .map(Some)
            .unwrap_or_else(|| detect_format(path, Some(data)));
        if matches!(format, Some(ContainerFormat::Hfs)) {
            if let Some(opened) = open_xa_framed(data, path, prefix, depth, options, format) {
                return opened;
            }
            // Build the sibling resource fork path: data_fork_path + /..namedfork/rsrc
            let rsrc_sibling_path = format!("{path}/..namedfork/rsrc");
            let container =
                open_mac_disk(data, prefix.to_string(), depth, options, |sibling_name| {
                    // The HFS container asks for "..namedfork/rsrc" relative to itself
                    // We need to translate that to the full path in the parent container
                    if sibling_name == "..namedfork/rsrc" {
                        get_sibling(&rsrc_sibling_path)
                    } else {
                        None
                    }
                })?;
            return Ok(with_iso_side(container, data, depth));
        }
    }

    // The earlier segments of a Compact Pro set are siblings of the last one.
    #[cfg(feature = "macintosh")]
    if compactpro::last_segment_number(data).is_some() {
        let format = pre_detected_format.or_else(|| detect_format(path, Some(data)));
        if matches!(format, Some(ContainerFormat::CompactPro)) {
            return Ok(Box::new(CompactProContainer::from_bytes_with_segments(
                data,
                prefix.to_string(),
                depth,
                path,
                &|name| get_sibling(name),
            )?));
        }
    }

    #[cfg(feature = "macintosh")]
    {
        let format = pre_detected_format.or_else(|| detect_format(path, Some(data)));
        if is_split_part(format, data) {
            return open_split_part(data, path, prefix, depth, &|name, take| {
                get_sibling(name).map(|part| take(&part)).is_some()
            });
        }
        if matches!(
            format,
            Some(ContainerFormat::InstallerVise | ContainerFormat::AppleTome)
        ) {
            return open_mac_installer(
                data,
                path,
                prefix,
                depth,
                format,
                options.numeric_identifiers,
                &|name| get_sibling(&vise::beside(path, name)?),
            );
        }
    }

    #[cfg(feature = "dos")]
    if let Some(number) = arj::volume_number(path) {
        let format = pre_detected_format.or_else(|| detect_format(path, Some(data)));
        if matches!(format, Some(ContainerFormat::Arj)) {
            let set = arj::set_name(path, &|name| get_sibling(name).is_some());
            let opened = ArjContainer::from_bytes_with_volumes(
                data,
                prefix.to_string(),
                depth,
                number,
                &|number| arj::volume_name(&set, number).and_then(|name| get_sibling(&name)),
            )?;
            let consumed = opened
                .consumed_volumes()
                .iter()
                .filter_map(|&number| arj::volume_name(&set, number))
                .collect();
            return Ok(Box::new(MultipartContainer {
                inner: Box::new(opened),
                consumed,
            }));
        }
    }
    #[cfg(feature = "dos")]
    if rar::volume_after(path, 1).is_some() {
        let format = pre_detected_format.or_else(|| detect_format(path, Some(data)));
        if matches!(format, Some(ContainerFormat::Rar)) {
            let opened =
                RarContainer::from_bytes_with_volumes(data, prefix.to_string(), depth, &|steps| {
                    rar::volume_after(path, steps).and_then(|name| get_sibling(&name))
                })?;
            let consumed = opened
                .consumed_volumes()
                .iter()
                .filter_map(|&steps| rar::volume_after(path, steps))
                .collect();
            return Ok(Box::new(MultipartContainer {
                inner: Box::new(opened),
                consumed,
            }));
        }
    }

    // The track files of a cue sheet are siblings in its directory.
    #[cfg(feature = "dos")]
    if path_extension(path).is_some_and(|ext| ext.eq_ignore_ascii_case("cue")) {
        let format = pre_detected_format.or_else(|| detect_format(path, Some(data)));
        if matches!(format, Some(ContainerFormat::CueBin)) {
            let directory = &path[..path.len() - last_path_component(path).len()];
            return Ok(Box::new(CueBinContainer::from_bytes_with_siblings(
                data,
                prefix.to_string(),
                depth,
                &|name| get_sibling(&format!("{directory}{name}")),
            )?));
        }
    }

    // For other formats, just use the normal open
    open_container_internal(data, path, prefix, depth, options, pre_detected_format)
}

// A part of a file split by DiskDoubler, which may be in a wrapper.
#[cfg(feature = "macintosh")]
fn is_split_part(format: Option<ContainerFormat>, data: &[u8]) -> bool {
    matches!(
        format,
        Some(
            ContainerFormat::DiskDoubler
                | ContainerFormat::BinHex
                | ContainerFormat::MacBinary
                | ContainerFormat::AppleSingle
        )
    ) && split::is_part(data)
}

// The file whose part this is, or just the content of the wrapper.
#[cfg(feature = "macintosh")]
fn open_split_part(
    data: &[u8],
    path: &str,
    prefix: &str,
    depth: u32,
    siblings: &split::Siblings<'_>,
) -> Result<Box<dyn Container>> {
    if !data.starts_with(split::MAGIC) {
        if let Some(problem) = split::problem(path, data, siblings) {
            return split::open_unjoined(data, prefix, depth, Some(problem));
        }
    }
    let opened = split::open(data, prefix.to_string(), depth, path, siblings)?;
    Ok(Box::new(opened))
}

// The file at a full path, if it has at most as many bytes as given and its
// first 36 pass the check.
#[cfg(feature = "dos")]
type ReadSibling<'a> = dyn Fn(&str, u64, fn(&[u8]) -> bool) -> Option<Vec<u8>> + 'a;

// Bounds how often files are read again for sets that do not hold together.
// The first reading of a file costs no more than the file did.
#[cfg(feature = "dos")]
struct Reloads {
    seen: crate::compat::FastMap<String, ()>,
    left: u64,
    spent: usize,
}

#[cfg(feature = "dos")]
impl Reloads {
    fn new() -> Self {
        Self {
            seen: crate::compat::FastMap::default(),
            left: NESTING_FLOOR,
            spent: 0,
        }
    }

    fn allow_for(&mut self, entry: usize) {
        let more = (entry as u64).saturating_mul(NESTING_RATIO);
        self.left = self.left.saturating_add(more);
    }

    // How large the file may be now.
    fn limit(&self, key: &str) -> u64 {
        if self.seen.contains_key(key) {
            self.left
        } else {
            u64::MAX
        }
    }

    fn record(&mut self, key: String, len: usize) {
        if self.seen.insert(key, ()).is_some() {
            self.left = self.left.saturating_sub(len as u64);
            self.spent = self.spent.saturating_add(len);
        }
    }

    // What has been read again since the last call.
    fn take_spent(&mut self) -> usize {
        core::mem::take(&mut self.spent)
    }
}

// Opens a format whose sets are other files in the directory of `path`, which
// `get_sibling` finds by their full path. `None` for any other format.
#[cfg(feature = "dos")]
fn open_file_set(
    data: &[u8],
    path: &str,
    prefix: String,
    depth: u32,
    format: Option<ContainerFormat>,
    get_sibling: &ReadSibling<'_>,
) -> Result<Option<Box<dyn Container>>> {
    let directory = &path[..path.len() - last_path_component(path).len()];
    // The files of one set are held in memory together.
    let left = core::cell::Cell::new(crate::MAX_DECOMPRESSED_SIZE);
    // Names come from the archive and never leave its directory.
    let named = |name: &str, accepts: fn(&[u8]) -> bool| {
        let path = format!("{directory}{}", last_path_component(name));
        let data = get_sibling(&path, left.get(), accepts)?;
        left.set(left.get().saturating_sub(data.len() as u64));
        Some(data)
    };
    let full_names = |names: &[String]| {
        names
            .iter()
            .map(|name| format!("{directory}{name}"))
            .collect::<Vec<_>>()
    };
    let (inner, consumed): (Box<dyn Container>, _) = match format {
        Some(ContainerFormat::Cab) => {
            let opened = CabContainer::from_bytes_with_siblings(
                data,
                prefix,
                depth,
                last_path_component(path),
                &|name| named(name, cab::starts_volume),
            )?;
            let consumed = full_names(opened.consumed_siblings());
            (Box::new(opened), consumed)
        }
        Some(ContainerFormat::InstallShieldZ) => {
            let opened = InstallShieldZContainer::from_bytes_with_siblings(
                data,
                prefix,
                depth,
                last_path_component(path),
                &|name| named(name, installshield_z::starts_volume),
            )?;
            let consumed = full_names(opened.consumed_siblings());
            (Box::new(opened), consumed)
        }
        Some(ContainerFormat::InstallShieldCab) => {
            let opened = InstallShieldCabContainer::from_bytes_with_siblings(
                data,
                prefix,
                depth,
                last_path_component(path),
                &|name| named(name, is_installshield_cabinet),
            )?;
            let consumed = full_names(opened.consumed_siblings());
            (Box::new(opened), consumed)
        }
        Some(ContainerFormat::InstallShieldExe) => {
            let opened = InstallShieldExeContainer::from_bytes_with_siblings(
                data,
                prefix,
                depth,
                last_path_component(path),
                &|_| None,
            )?;
            let consumed = full_names(opened.consumed_siblings());
            (Box::new(opened), consumed)
        }
        Some(ContainerFormat::MsCompress) => {
            let opened = MsCompressContainer::from_bytes_with_siblings(
                data,
                prefix,
                depth,
                last_path_component(path),
                &|name| named(name, |_| true),
            )?;
            let consumed = full_names(opened.consumed_siblings());
            (Box::new(opened), consumed)
        }
        Some(ContainerFormat::Nsis) => {
            let opened = NsisContainer::from_bytes_with_siblings(
                data,
                prefix,
                depth,
                last_path_component(path),
                &|name| named(name, |_| true),
            )?;
            let consumed = full_names(opened.consumed_siblings());
            (Box::new(opened), consumed)
        }
        Some(ContainerFormat::InnoSetup) => {
            let opened = InnoSetupContainer::from_bytes_with_siblings(
                data,
                prefix,
                depth,
                last_path_component(path),
                &|name| named(name, |_| true),
            )?;
            let consumed = full_names(opened.consumed_siblings());
            (Box::new(opened), consumed)
        }
        Some(ContainerFormat::Wise) => {
            let opened = WiseContainer::from_bytes_with_siblings(
                data,
                prefix,
                depth,
                last_path_component(path),
                &|name| named(name, |_| true),
            )?;
            let consumed = full_names(opened.consumed_siblings());
            (Box::new(opened), consumed)
        }
        Some(ContainerFormat::Msi) => {
            let opened = MsiContainer::from_bytes_with_siblings(
                data,
                prefix,
                depth,
                last_path_component(path),
                &|name| named(name, |_| true),
            )?;
            let consumed = full_names(opened.consumed_siblings());
            (Box::new(opened), consumed)
        }
        Some(ContainerFormat::SevenZip) => {
            let name = last_path_component(path);
            let Some((joined, volumes)) =
                sevenzip::join_volumes(data, name, &|name| named(name, |_| true))?
            else {
                return Ok(None);
            };
            let opened = SevenZipContainer::from_bytes(joined, prefix, depth, false)?;
            (Box::new(opened), full_names(&volumes))
        }
        #[cfg(feature = "common")]
        Some(ContainerFormat::Compress)
            if compress::part_name(last_path_component(path)).is_some() =>
        {
            let (opened, parts) = CompressContainer::from_parts(
                data,
                prefix,
                decompressed_name(path),
                last_path_component(path),
                &|name| named(name, |_| true),
            )?;
            (Box::new(opened), full_names(&parts))
        }
        #[cfg(feature = "amiga")]
        Some(ContainerFormat::Lha) if lha::is_first_part(last_path_component(path)) => {
            let name = last_path_component(path);
            let (opened, parts) =
                LhaContainer::from_parts(data, prefix, depth, name, &|name| named(name, |_| true))?;
            (Box::new(opened), full_names(&parts))
        }
        _ => return Ok(None),
    };
    Ok(Some(Box::new(MultipartContainer { inner, consumed })))
}

// Position of a file that is read through another file of its set.
#[cfg(feature = "dos")]
fn file_set_position(path: &str, data: &[u8], container: &dyn Container) -> Option<usize> {
    let name = last_path_component(path);
    let directory = &path[..path.len() - name.len()];
    let has_file = |name: &str| {
        container
            .find_sibling(&format!("{directory}{name}"))
            .is_some()
    };
    [
        cab::volume_position,
        installshield_z::volume_position,
        installshield_cabinet::volume_position,
        installshield_exe::volume_position,
        mscompress::volume_position,
        #[cfg(feature = "common")]
        compress::volume_position,
        nsis::volume_position,
        inno::volume_position,
        wise::volume_position,
        sevenzip::volume_position,
        msi::volume_position,
        #[cfg(feature = "macintosh")]
        vise::volume_position,
        #[cfg(feature = "amiga")]
        lha::volume_position,
    ]
    .iter()
    .find_map(|position| position(name, data, &has_file))
}

// ISO 9660 or UDF. A disc carrying both opens as ISO 9660 unless that volume
// has no root directory to read, or the UDF volume is a writable one: packet
// writers leave an ISO 9660 volume that holds only their reader software.
#[cfg(feature = "dos")]
fn optical_disc_format(data: &[u8]) -> Option<ContainerFormat> {
    if is_iso9660_image(data) && !is_writable_volume(data) {
        if has_readable_root(data) || !is_udf_image(data) {
            return Some(ContainerFormat::Iso9660);
        }
        return Some(ContainerFormat::Udf);
    }
    is_udf_image(data).then_some(ContainerFormat::Udf)
}

// A volume or label that is told by more than a short signature.
#[cfg(feature = "amiga")]
fn has_checked_volume(data: &[u8]) -> bool {
    #[cfg(feature = "next")]
    if is_next_disklabel(data) || is_ufs_image(data) {
        return true;
    }
    #[cfg(feature = "beos")]
    if is_bfs_image(data) {
        return true;
    }
    #[cfg(feature = "dos")]
    if is_gpt_image(data) || optical_disc_format(data).is_some() {
        return true;
    }
    #[cfg(not(any(feature = "next", feature = "beos", feature = "dos")))]
    let _ = data;
    false
}

// An Amiga hard disk or volume. A disk that was formatted for another system
// can keep both the partition table and a boot block, so these lose against
// another volume unless a partition of the disk has an Amiga volume. PC
// partition tables share a disk with the Amiga one and are not asked.
#[cfg(feature = "amiga")]
fn amiga_disk_format(data: &[u8]) -> Option<ContainerFormat> {
    let has_other_volume = || {
        #[cfg(feature = "dos")]
        if is_fat_image(data) {
            return true;
        }
        #[cfg(feature = "macintosh")]
        if is_apm_image(data) || is_hfs_image(data) {
            return true;
        }
        is_adf_image(data) || has_checked_volume(data)
    };
    match rdb::evidence(data) {
        Some(rdb::Evidence::Volume) => return Some(ContainerFormat::Rdb),
        Some(rdb::Evidence::Listed) if !has_other_volume() => return Some(ContainerFormat::Rdb),
        _ => {}
    }
    (is_adf_image(data) && !has_checked_volume(data)).then_some(ContainerFormat::Adf)
}

// The volume a disc image holds, by the Macintosh and optical probes.
#[cfg(any(feature = "macintosh", feature = "dos"))]
fn disc_volume_format(data: &[u8]) -> Option<ContainerFormat> {
    #[cfg(feature = "macintosh")]
    {
        if is_apm_image(data) {
            return Some(ContainerFormat::Apm);
        }
        if is_hfs_image(data) {
            return Some(ContainerFormat::Hfs);
        }
    }
    #[cfg(feature = "dos")]
    if let Some(format) = optical_disc_format(data) {
        return Some(format);
    }
    None
}

// Whether the leading cooked sectors of an image of `total_len` cooked bytes
// hold a volume.
#[cfg(any(feature = "macintosh", feature = "dos"))]
fn disc_head_has_volume(head: &[u8], total_len: usize) -> bool {
    #[cfg(feature = "macintosh")]
    if crate::formats::macintosh::apm::has_partition_map(head, total_len) || is_hfs_image(head) {
        return true;
    }
    #[cfg(not(feature = "macintosh"))]
    let _ = total_len;
    #[cfg(feature = "dos")]
    if optical_disc_format(head).is_some() {
        return true;
    }
    false
}

// An image of CD-ROM XA sectors without sync and header (2056 or 2336 bytes
// each): the volume its user data holds, and that user data. Such a file has
// no signature of its own, so it is accepted only when no volume is found in
// the bytes as they are and one is found through a cooked sector view.
// Only opening materializes the whole image.
#[cfg(any(feature = "macintosh", feature = "dos"))]
fn xa_framed_layout(data: &[u8]) -> Option<(ContainerFormat, usize)> {
    use crate::formats::cd_sector::{
        CD_USER_DATA_SIZE, RawCd, XA_HEAD_SECTORS, XA_SECTOR_SIZES, cook_xa,
    };

    let mut plain = None;
    for sector_size in XA_SECTOR_SIZES {
        let Some(cd) = RawCd::xa(data, sector_size) else {
            continue;
        };
        if *plain.get_or_insert_with(|| disc_volume_format(data).is_some()) {
            return None;
        }
        let sectors = data.len() / sector_size;
        if sectors > XA_HEAD_SECTORS {
            let head = cook_xa(&data[..XA_HEAD_SECTORS * sector_size], sector_size);
            let total_len = sectors.saturating_mul(CD_USER_DATA_SIZE);
            if !head.is_some_and(|head| disc_head_has_volume(&head, total_len)) {
                continue;
            }
        }
        #[cfg(feature = "macintosh")]
        {
            if crate::formats::macintosh::apm::cd_has_partition_map(cd) {
                return Some((ContainerFormat::Apm, sector_size));
            }
            if crate::formats::macintosh::hfs::cd_has_volume(cd) {
                return Some((ContainerFormat::Hfs, sector_size));
            }
        }
        #[cfg(feature = "dos")]
        {
            let iso = crate::formats::dos::iso9660::probe_cd(cd);
            let udf = crate::formats::dos::udf::probe_cd(cd);
            if let Some(readable) = iso {
                let format = if udf == Some(true) || (!readable && udf.is_some()) {
                    ContainerFormat::Udf
                } else {
                    ContainerFormat::Iso9660
                };
                return Some((format, sector_size));
            }
            if udf.is_some() {
                return Some((ContainerFormat::Udf, sector_size));
            }
        }
    }
    None
}

#[cfg(all(test, feature = "std", feature = "dos", feature = "common"))]
fn xa_framed_volume(data: &[u8]) -> Option<(ContainerFormat, Vec<u8>)> {
    let (format, sector_size) = xa_framed_layout(data)?;
    let cooked = crate::formats::cd_sector::cook_xa(data, sector_size)?;
    Some((format, cooked))
}

// The container of a volume stored in XA sectors, when `format` names it.
#[cfg(any(feature = "macintosh", feature = "dos"))]
fn open_xa_framed(
    data: &[u8],
    path: &str,
    prefix: &str,
    depth: u32,
    options: LoaderOptions,
    format: Option<ContainerFormat>,
) -> Option<Result<Box<dyn Container>>> {
    let format = format?;
    let optical = match format {
        #[cfg(feature = "macintosh")]
        ContainerFormat::Hfs | ContainerFormat::Apm => true,
        #[cfg(feature = "dos")]
        ContainerFormat::Iso9660 | ContainerFormat::Udf => true,
        _ => false,
    };
    if !optical {
        return None;
    }
    let (cooked_format, sector_size) = xa_framed_layout(data)?;
    if cooked_format != format {
        return None;
    }
    let cooked = crate::formats::cd_sector::cook_xa(data, sector_size)?;
    Some(open_detached(
        &cooked,
        path,
        prefix,
        depth,
        options,
        Some(format),
    ))
}

// A Macintosh disk image: its volume, or its partitions when a UDIF, DiskCopy
// 4.2 or NDIF wrapper holds a disk with an Apple Partition Map.
#[cfg(feature = "macintosh")]
fn open_mac_disk<F>(
    data: &[u8],
    prefix: String,
    depth: u32,
    options: LoaderOptions,
    get_sibling: F,
) -> Result<Box<dyn Container>>
where
    F: Fn(&str) -> Option<Vec<u8>>,
{
    use crate::formats::macintosh::hfs::Opened;
    Ok(
        match HfsContainer::open(data, prefix.clone(), depth, get_sibling)? {
            Opened::Volume(volume) => Box::new(volume),
            Opened::Partitioned(image) => Box::new(ApmContainer::from_bytes(
                &image,
                prefix,
                depth,
                options.numeric_identifiers,
            )?),
        },
    )
}

#[cfg(all(feature = "macintosh", not(feature = "dos")))]
fn with_iso_side(primary: Box<dyn Container>, _data: &[u8], _depth: u32) -> Box<dyn Container> {
    primary
}

/// Detect the container format from a path hint and optional file bytes.
///
/// `path` is used only to prioritize probes; detection is content-based except
/// for resource-fork suffix detection (`/..namedfork/rsrc`), which accepts any
/// bytes. Without that suffix a resource fork is recognized only when it passes
/// strict structural validation.
#[must_use]
// With one format enabled, a hint arm is the only arm.
#[allow(clippy::collapsible_match)]
pub fn detect_format(path: &str, data: Option<&[u8]>) -> Option<ContainerFormat> {
    // Check for resource fork path FIRST (contextual detection)
    // Resource forks have no magic bytes, so we detect them by path suffix only
    #[cfg(feature = "macintosh")]
    {
        use crate::formats::macintosh::resource_fork::RESOURCE_FORK_SUFFIX;
        if path.ends_with(RESOURCE_FORK_SUFFIX) {
            return Some(ContainerFormat::ResourceFork);
        }
    }

    let data = data?;
    #[cfg(not(any(
        feature = "common",
        feature = "xz",
        feature = "amiga",
        feature = "dos",
        feature = "macintosh",
        feature = "game",
        feature = "next",
        feature = "beos",
        feature = "lisa"
    )))]
    let _ = data;

    // Get extension hint for prioritizing probe order
    let ext_hint = path_extension(path).and_then(ContainerFormat::from_extension);

    // Helper macro to check format with content validation.
    #[cfg(any(
        feature = "common",
        feature = "amiga",
        feature = "dos",
        feature = "macintosh",
        feature = "next",
        feature = "beos",
        feature = "lisa",
        feature = "game"
    ))]
    macro_rules! try_format {
        ($check:expr, $format:expr) => {
            if $check(data) {
                return Some($format);
            }
        };
    }

    // An NRG image is told by its footer and chunk chain at the end of the
    // file. Its start is whatever the first track holds, often a complete
    // ISO 9660 volume, so it is probed before every format that is told by
    // its start, whatever the extension hints at.
    #[cfg(feature = "dos")]
    if is_nrg_image(data) {
        return Some(ContainerFormat::Nrg);
    }

    // A marker and a checked header at the start. Stored data can imitate every
    // signature elsewhere in the file, such as those of HFS and TAR.
    #[cfg(feature = "macintosh")]
    if is_packit_archive(data) {
        return Some(ContainerFormat::PackIt);
    }

    // A compressed file may keep the name of its content, and a stored ZIP
    // archive its directory at the end.
    #[cfg(feature = "macintosh")]
    if is_diskdoubler_file(data) {
        return Some(ContainerFormat::DiskDoubler);
    }

    // If we have an extension hint, try that format first (optimistic probe)
    if let Some(hint) = ext_hint {
        match hint {
            #[cfg(feature = "common")]
            ContainerFormat::Zip => {
                if is_zip_archive(data) || is_embedded_zip_archive(data) {
                    return Some(ContainerFormat::Zip);
                }
            }
            #[cfg(feature = "common")]
            ContainerFormat::Gzip => try_format!(is_gzip_file, ContainerFormat::Gzip),
            #[cfg(feature = "common")]
            ContainerFormat::Bzip2 => try_format!(is_bzip2_file, ContainerFormat::Bzip2),
            #[cfg(feature = "common")]
            ContainerFormat::Zstd => try_format!(is_zstd_file, ContainerFormat::Zstd),
            #[cfg(feature = "common")]
            ContainerFormat::Compress => try_format!(is_compress_file, ContainerFormat::Compress),
            #[cfg(feature = "common")]
            ContainerFormat::Tar => {
                // For .tar extension, try POSIX magic first, then legacy validation
                if is_tar_archive(data) || could_be_legacy_tar(data) {
                    return Some(ContainerFormat::Tar);
                }
            }
            #[cfg(feature = "common")]
            ContainerFormat::Cpio => try_format!(is_cpio_archive, ContainerFormat::Cpio),
            #[cfg(feature = "xz")]
            ContainerFormat::Xz => {
                // Legacy `.lzma` has no magic, so it needs its own extension.
                let legacy = path_extension(path).is_some_and(|ext| {
                    ext.eq_ignore_ascii_case("lzma") || ext.eq_ignore_ascii_case("tlz")
                });
                if is_xz_file(data) || (legacy && is_lzma_file(data)) {
                    return Some(ContainerFormat::Xz);
                }
            }
            #[cfg(feature = "amiga")]
            ContainerFormat::Lha => try_format!(is_lha_archive, ContainerFormat::Lha),
            #[cfg(feature = "amiga")]
            ContainerFormat::Adf | ContainerFormat::Rdb => {
                if let Some(format) = amiga_disk_format(data) {
                    return Some(format);
                }
                try_format!(is_adf_image, ContainerFormat::Adf);
            }
            #[cfg(feature = "amiga")]
            ContainerFormat::Dms => try_format!(is_dms_archive, ContainerFormat::Dms),
            #[cfg(feature = "dos")]
            ContainerFormat::Rar => try_format!(is_rar_archive, ContainerFormat::Rar),
            #[cfg(feature = "macintosh")]
            ContainerFormat::Hfs => {
                #[cfg(feature = "amiga")]
                if let Some(format) = amiga_disk_format(data) {
                    return Some(format);
                }
                // A Lisa disk in a DiskCopy 4.2 wrapper is not an HFS image.
                #[cfg(feature = "lisa")]
                try_format!(is_lisa_image, ContainerFormat::LisaFs);
                // A partition map lists its partitions instead of opening one.
                try_format!(is_apm_image, ContainerFormat::Apm);
                try_format!(is_hfs_image, ContainerFormat::Hfs);
            }
            #[cfg(feature = "macintosh")]
            ContainerFormat::StuffIt => try_format!(is_stuffit_archive, ContainerFormat::StuffIt),
            #[cfg(feature = "macintosh")]
            ContainerFormat::StuffItX => {
                try_format!(is_stuffitx_archive, ContainerFormat::StuffItX);
            }
            #[cfg(feature = "macintosh")]
            ContainerFormat::PackIt => {
                try_format!(is_encrypted_packit_archive, ContainerFormat::PackIt);
            }
            #[cfg(feature = "macintosh")]
            ContainerFormat::DiskDoubler => {
                try_format!(is_diskdoubler_file, ContainerFormat::DiskDoubler);
            }
            #[cfg(feature = "macintosh")]
            ContainerFormat::CompactPro => {
                try_format!(is_compactpro_archive, ContainerFormat::CompactPro);
            }
            #[cfg(feature = "macintosh")]
            ContainerFormat::Xar => try_format!(is_xar_archive, ContainerFormat::Xar),
            #[cfg(feature = "macintosh")]
            ContainerFormat::Pbzx => try_format!(is_pbzx_file, ContainerFormat::Pbzx),
            #[cfg(feature = "macintosh")]
            ContainerFormat::BinHex => try_format!(is_binhex_file, ContainerFormat::BinHex),
            #[cfg(feature = "macintosh")]
            ContainerFormat::MacBinary => {
                try_format!(is_macbinary_file, ContainerFormat::MacBinary);
            }
            #[cfg(feature = "macintosh")]
            ContainerFormat::AppleSingle => {
                try_format!(is_apple_single_file, ContainerFormat::AppleSingle);
            }
            #[cfg(feature = "game")]
            ContainerFormat::Scumm => {
                // SCUMM files may be XOR-encrypted, check both
                if is_scumm_file(data) || is_encrypted_scumm_file(data) {
                    return Some(ContainerFormat::Scumm);
                }
            }
            #[cfg(feature = "game")]
            ContainerFormat::ScummSpeech => {
                try_format!(is_scumm_speech_file, ContainerFormat::ScummSpeech);
            }
            #[cfg(feature = "game")]
            ContainerFormat::ImuseBundle => {
                try_format!(is_imuse_bundle, ContainerFormat::ImuseBundle);
            }
            // Quake took the extension over from Doom.
            #[cfg(feature = "game")]
            ContainerFormat::Wad => {
                try_format!(is_wad_file, ContainerFormat::Wad);
                try_format!(is_wad2_file, ContainerFormat::Wad2);
            }
            #[cfg(feature = "game")]
            ContainerFormat::Grp => try_format!(is_grp_file, ContainerFormat::Grp),
            #[cfg(feature = "game")]
            ContainerFormat::Hog => try_format!(is_hog_file, ContainerFormat::Hog),
            #[cfg(feature = "dos")]
            ContainerFormat::Fat => try_format!(is_fat_image, ContainerFormat::Fat),
            #[cfg(feature = "dos")]
            ContainerFormat::Iso9660 => {
                if optical_disc_format(data) == Some(ContainerFormat::Iso9660) {
                    return Some(ContainerFormat::Iso9660);
                }
            }
            #[cfg(feature = "dos")]
            ContainerFormat::Arj => try_format!(is_arj_archive, ContainerFormat::Arj),
            #[cfg(feature = "dos")]
            ContainerFormat::Cab => try_format!(is_cab_archive, ContainerFormat::Cab),
            #[cfg(feature = "dos")]
            ContainerFormat::Msi => try_format!(is_msi_package, ContainerFormat::Msi),
            #[cfg(feature = "dos")]
            ContainerFormat::SevenZip => {
                try_format!(is_sevenzip_archive, ContainerFormat::SevenZip)
            }
            #[cfg(feature = "dos")]
            ContainerFormat::FreeArc => {
                try_format!(is_freearc_archive, ContainerFormat::FreeArc);
                if is_arc_archive(path, data) {
                    return Some(ContainerFormat::Arc);
                }
            }
            #[cfg(feature = "dos")]
            ContainerFormat::Arc => {
                if is_arc_archive(path, data) {
                    return Some(ContainerFormat::Arc);
                }
            }
            #[cfg(feature = "dos")]
            ContainerFormat::Zoo => try_format!(is_zoo_archive, ContainerFormat::Zoo),
            // A cue sheet is plain text without a magic number, so it is
            // only probed under its own extension.
            #[cfg(feature = "dos")]
            ContainerFormat::CueBin => try_format!(is_cue_sheet, ContainerFormat::CueBin),
            // A UDF bridge disc keeps opening as ISO 9660.
            #[cfg(feature = "dos")]
            ContainerFormat::Udf => {
                if optical_disc_format(data) == Some(ContainerFormat::Udf) {
                    return Some(ContainerFormat::Udf);
                }
            }
            #[cfg(feature = "next")]
            ContainerFormat::Ufs => try_format!(is_ufs_image, ContainerFormat::Ufs),
            #[cfg(feature = "beos")]
            ContainerFormat::Bfs => try_format!(is_bfs_image, ContainerFormat::Bfs),
            #[cfg(feature = "lisa")]
            ContainerFormat::LisaFs => try_format!(is_lisa_image, ContainerFormat::LisaFs),
            _ => {}
        }
    }

    // Fall through to full probe sequence if extension hint didn't match

    #[cfg(feature = "common")]
    if is_zip_archive(data) {
        return Some(ContainerFormat::Zip);
    }
    // A UDIF image's data fork can start with a bzip2 chunk, so the trailer
    // has to be checked before the stream probes.
    #[cfg(feature = "macintosh")]
    if crate::formats::macintosh::hfs::is_udif(data) {
        return Some(ContainerFormat::Hfs);
    }
    #[cfg(feature = "common")]
    if is_gzip_file(data) {
        return Some(ContainerFormat::Gzip);
    }
    #[cfg(feature = "common")]
    if is_bzip2_file(data) {
        return Some(ContainerFormat::Bzip2);
    }
    #[cfg(feature = "common")]
    if is_zstd_file(data) {
        return Some(ContainerFormat::Zstd);
    }
    #[cfg(feature = "common")]
    if is_compress_file(data) {
        return Some(ContainerFormat::Compress);
    }
    // Only detect TAR by POSIX magic in content-based detection (no extension)
    #[cfg(feature = "common")]
    if is_tar_archive(data) {
        return Some(ContainerFormat::Tar);
    }
    #[cfg(feature = "xz")]
    if is_xz_file(data) {
        return Some(ContainerFormat::Xz);
    }
    #[cfg(feature = "dos")]
    if is_sevenzip_archive(data) {
        return Some(ContainerFormat::SevenZip);
    }

    #[cfg(feature = "amiga")]
    {
        if is_lha_archive(data) {
            return Some(ContainerFormat::Lha);
        }
        if is_dms_archive(data) {
            return Some(ContainerFormat::Dms);
        }
        // Before PC partition tables, which can share the disk, and before the
        // two-byte HFS signature, which file data at 1024 can imitate.
        if let Some(format) = amiga_disk_format(data) {
            return Some(format);
        }
    }

    // After LHA, whose first two bytes can equal the binary cpio magic.
    #[cfg(feature = "common")]
    if is_cpio_archive(data) {
        return Some(ContainerFormat::Cpio);
    }
    #[cfg(feature = "macintosh")]
    if is_xar_archive(data) {
        return Some(ContainerFormat::Xar);
    }
    #[cfg(feature = "macintosh")]
    if is_pbzx_file(data) {
        return Some(ContainerFormat::Pbzx);
    }

    // Volumes identified by a checked label or superblock at a fixed offset
    // (NeXT label at 0, BFS at 512, UFS at 8192). Probed before the two-byte
    // HFS signature at 1024 and the 0x55AA boot sector formats, which their
    // boot areas can imitate; the label precedes the volumes it describes.
    #[cfg(feature = "next")]
    {
        if is_next_disklabel(data) {
            return Some(ContainerFormat::NextDisklabel);
        }
        if is_ufs_image(data) {
            return Some(ContainerFormat::Ufs);
        }
    }
    #[cfg(feature = "beos")]
    if is_bfs_image(data) {
        return Some(ContainerFormat::Bfs);
    }

    // Before HFS: a Lisa disk in a DiskCopy 4.2 wrapper is not an HFS image.
    #[cfg(feature = "lisa")]
    if is_lisa_image(data) {
        return Some(ContainerFormat::LisaFs);
    }

    // Before the partition map and HFS, whose two-byte signatures at 512 and
    // 1024 can occur in the names and data of these.
    #[cfg(feature = "game")]
    {
        if is_wad2_file(data) {
            return Some(ContainerFormat::Wad2);
        }
        if is_grp_file(data) {
            return Some(ContainerFormat::Grp);
        }
        if is_hog_file(data) {
            return Some(ContainerFormat::Hog);
        }
    }

    #[cfg(feature = "macintosh")]
    {
        // Before HFS, which would open the map's first HFS partition only.
        if is_apm_image(data) {
            return Some(ContainerFormat::Apm);
        }
        if is_hfs_image(data) {
            return Some(ContainerFormat::Hfs);
        }
        if is_stuffit_archive(data) {
            return Some(ContainerFormat::StuffIt);
        }
        if is_stuffitx_archive(data) {
            return Some(ContainerFormat::StuffItX);
        }
        if is_diskdoubler_file(data) {
            return Some(ContainerFormat::DiskDoubler);
        }
        if is_compactpro_archive(data) {
            return Some(ContainerFormat::CompactPro);
        }
        if is_installer_vise(data) {
            return Some(ContainerFormat::InstallerVise);
        }
        if is_apple_tome(data) {
            return Some(ContainerFormat::AppleTome);
        }
        if is_binhex_file(data) {
            return Some(ContainerFormat::BinHex);
        }
        if is_apple_single_file(data) {
            return Some(ContainerFormat::AppleSingle);
        }
        if apple_double::is_standalone_apple_double(data) {
            return Some(ContainerFormat::AppleDouble);
        }
        if is_macbinary_file(data) {
            return Some(ContainerFormat::MacBinary);
        }
    }

    #[cfg(feature = "game")]
    {
        if is_scumm_file(data) {
            return Some(ContainerFormat::Scumm);
        }
        if is_wad_file(data) {
            return Some(ContainerFormat::Wad);
        }
        if is_pak_file(data) {
            return Some(ContainerFormat::Pak);
        }
        if is_scumm_speech_file(data) {
            return Some(ContainerFormat::ScummSpeech);
        }
        if is_imuse_bundle(data) {
            return Some(ContainerFormat::ImuseBundle);
        }
        if is_wolf3d_file(data) {
            return Some(ContainerFormat::Wolf3d);
        }
    }

    #[cfg(feature = "dos")]
    {
        // FAT must be checked first (most specific: valid jump + BPB),
        // then GPT (protective MBR + "EFI PART" magic),
        // then MBR (generic 0x55AA signature with partition entries),
        // then ISO 9660 ("CD001" at sector 16; after the partition maps, so
        // isohybrid images keep opening as their partition table),
        // then UDF (only without a usable ISO 9660 volume, so bridge discs
        // keep opening as ISO 9660),
        // then RAR, ARJ and FreeArc (distinctive magic, no ambiguity; the
        // last two also need a CRC-checked header)
        if is_fat_image(data) {
            return Some(ContainerFormat::Fat);
        }
        if is_gpt_image(data) {
            return Some(ContainerFormat::Gpt);
        }
        if is_mbr_image(data) {
            return Some(ContainerFormat::Mbr);
        }
        if let Some(format) = optical_disc_format(data) {
            return Some(format);
        }
        if is_mscompress_file(data) {
            return Some(ContainerFormat::MsCompress);
        }
        if is_msi_package(data) {
            return Some(ContainerFormat::Msi);
        }
        // Before the archives that an installer may carry unpacked.
        if is_installshield_exe(data) {
            return Some(ContainerFormat::InstallShieldExe);
        }
        if is_inno_setup(data) {
            return Some(ContainerFormat::InnoSetup);
        }
        if is_nsis_installer(data) {
            return Some(ContainerFormat::Nsis);
        }
        if is_wise_installer(data) {
            return Some(ContainerFormat::Wise);
        }
        // Directly behind a program, so before the formats that search it.
        #[cfg(feature = "amiga")]
        if is_lha_self_extractor(data) {
            return Some(ContainerFormat::Lha);
        }
        if is_arj_self_extractor(data) {
            return Some(ContainerFormat::Arj);
        }
        if is_rar_archive(data) {
            return Some(ContainerFormat::Rar);
        }
        if is_arj_archive(data) {
            return Some(ContainerFormat::Arj);
        }
        if is_freearc_archive(data) {
            return Some(ContainerFormat::FreeArc);
        }
        if is_cab_archive(data) {
            return Some(ContainerFormat::Cab);
        }
        if is_installshield_z(data) {
            return Some(ContainerFormat::InstallShieldZ);
        }
        if is_installshield_cabinet(data) {
            return Some(ContainerFormat::InstallShieldCab);
        }
        if is_zoo_archive(data) {
            return Some(ContainerFormat::Zoo);
        }
        // No magic number, only a chain of plausible headers.
        if is_arc_archive(path, data) {
            return Some(ContainerFormat::Arc);
        }
    }

    #[cfg(all(feature = "amiga", not(feature = "dos")))]
    if is_lha_self_extractor(data) {
        return Some(ContainerFormat::Lha);
    }

    #[cfg(feature = "dos")]
    {
        if is_zoo_self_extractor(data) {
            return Some(ContainerFormat::Zoo);
        }
        if is_arc_self_extractor(path, data) {
            return Some(ContainerFormat::Arc);
        }
    }

    // Likewise, and before ZIP: this archive may end with a stored one.
    #[cfg(feature = "dos")]
    if is_sevenzip_self_extractor(data) {
        return Some(ContainerFormat::SevenZip);
    }

    // Lost against another volume that then did not open the data.
    #[cfg(feature = "amiga")]
    if is_adf_image(data) {
        return Some(ContainerFormat::Adf);
    }

    // A bare resource fork has no magic; probe it last with strict
    // structural validation so it cannot shadow a format that has one.
    #[cfg(feature = "macintosh")]
    if crate::formats::macintosh::resource_fork::is_resource_fork_file(data) {
        return Some(ContainerFormat::ResourceFork);
    }

    // ZIP behind prepended data (self-extractors). Found from the end of the
    // file, so it comes after every format identified by its start.
    #[cfg(feature = "common")]
    let zip = embedded_zip_range(data);
    // One that is stored at the end of a 7z archive.
    #[cfg(all(feature = "common", feature = "dos"))]
    if zip
        .as_ref()
        .is_some_and(|range| is_within_sevenzip_archive(data, range))
    {
        return Some(ContainerFormat::SevenZip);
    }
    #[cfg(feature = "common")]
    if zip.is_some() {
        return Some(ContainerFormat::Zip);
    }
    #[cfg(feature = "dos")]
    if is_embedded_sevenzip_archive(data) {
        return Some(ContainerFormat::SevenZip);
    }
    // Searched for in the whole program, so it may be a stored member of any
    // archive above.
    #[cfg(feature = "macintosh")]
    if is_stuffitx_self_extractor(data) {
        return Some(ContainerFormat::StuffItX);
    }

    // Only when nothing claims the bytes as they are.
    #[cfg(any(feature = "macintosh", feature = "dos"))]
    if let Some((format, _)) = xa_framed_layout(data) {
        return Some(format);
    }

    // An Amiga disk that lists nothing, or lost like a volume above.
    #[cfg(feature = "amiga")]
    if is_rdb_image(data) {
        return Some(ContainerFormat::Rdb);
    }

    None
}

/// Extract the relative path (without container prefix) from an entry path.
///
/// Entry paths are formatted as `{prefix}/{relative_path}`.
/// This extracts just the `relative_path` portion.
#[cfg(any(feature = "macintosh", feature = "dos"))]
fn extract_relative_path<'a>(full_path: &'a str, prefix: &str) -> Option<Cow<'a, str>> {
    // Filesystem directory entries on Windows are joined with `\\`; the
    // result always uses `/` so sidecar path conventions apply unchanged.
    let is_sep = |c: char| c == '/' || (cfg!(windows) && c == '\\');
    // A directory root given as `dir/` yields entries `dir/name`, not `dir//name`.
    let rel = full_path
        .strip_prefix(prefix.trim_end_matches(is_sep))?
        .strip_prefix(is_sep)?;
    if cfg!(windows) && rel.contains('\\') {
        Some(Cow::Owned(rel.replace('\\', "/")))
    } else {
        Some(Cow::Borrowed(rel))
    }
}

/// Check if an entry path matches a prefix filter.
///
/// Matches whole path segments only, and ignores segments that are empty or
/// `.`, which archives store in names such as `./file`:
/// - Entry path equals filter
/// - Entry path lies below filter (filter is directory prefix)
/// - Filter lies below entry path (entry is ancestor of target)
fn path_matches_prefix(entry_path: &str, filter: &str) -> bool {
    path_segments(entry_path)
        .zip(path_segments(filter))
        .all(|(a, b)| a == b)
}

fn path_segments(path: &str) -> impl Iterator<Item = &str> {
    path.split('/')
        .filter(|segment| !matches!(*segment, "" | "."))
}

// Whether `prefix/name` is `filter` or lies below it.
fn is_at_or_below(prefix: &str, name: &str, filter: &str) -> bool {
    let mut path = path_segments(prefix).chain(path_segments(name));
    path_segments(filter).all(|segment| path.next() == Some(segment))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(all(feature = "std", feature = "dos"))]
    #[test]
    fn consumed_volumes_are_not_acquired_again_during_replay() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        struct Files {
            members: Vec<(String, Vec<u8>)>,
            reads: AtomicUsize,
        }
        impl Container for Files {
            fn prefix(&self) -> &str {
                "set"
            }
            fn info(&self) -> ContainerInfo {
                ContainerInfo {
                    path: "set".into(),
                    format: ContainerFormat::Directory,
                    entry_count: Some(self.members.len()),
                }
            }
            fn get_file(&self, path: &str) -> Option<&[u8]> {
                let path = path.strip_prefix("set/").unwrap_or(path);
                self.members
                    .iter()
                    .find(|(name, _)| name == path)
                    .map(|(_, data)| data.as_slice())
            }
            fn sibling_key(&self, path: &str) -> String {
                path.to_string()
            }
            fn read_file(&self, path: &str) -> Option<Cow<'_, [u8]>> {
                let data = self.get_file(path)?;
                self.reads.fetch_add(1, Ordering::Relaxed);
                Some(Cow::Borrowed(data))
            }
            fn visit(&self, visitor: &mut dyn FnMut(&Entry<'_>) -> Result<bool>) -> Result<()> {
                for (name, bytes) in &self.members {
                    visitor(&Entry::new(&format!("set/{name}"), "set", bytes))?;
                }
                Ok(())
            }
        }
        let mut names = vec!["vol.a01", "vol.a02", "vol.a03", "vol.a04", "vol.arj"];
        let members = names
            .drain(..)
            .map(|name| {
                (
                    name.into(),
                    fs::read(
                        Path::new(env!("CARGO_MANIFEST_DIR"))
                            .join("testdata/arj")
                            .join(name),
                    )
                    .unwrap(),
                )
            })
            .collect();
        let files = Files {
            members,
            reads: AtomicUsize::new(0),
        };
        let mut report = VisitReport::new("set".into());
        let mut yielded = 0;
        visit_container_recursive(
            &files,
            &PathFilter::None,
            8,
            LoaderOptions::default(),
            EntryType::Leaves,
            &mut |_| {
                yielded += 1;
                Ok(VisitAction::Continue)
            },
            &mut report,
            Some(&mut NestingBudget::for_input(100000)),
            true,
        )
        .unwrap();
        assert_eq!(yielded, 5);
        assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
        assert_eq!(files.reads.load(Ordering::Relaxed), 0);

        let fixture = |name| {
            fs::read(
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("testdata/arj")
                    .join(name),
            )
            .unwrap()
        };
        let members = vec![
            ("SET.a01".into(), fixture("vol.a01")),
            ("SET.a02".into(), fixture("vol.a02")),
            ("SET.a03".into(), fixture("vol.a03")),
            ("SET.a04".into(), fixture("vol.a04")),
            ("SET.arj".into(), fixture("vol.arj")),
            ("set.a01".into(), fixture("m0.arj")),
        ];
        let files = Files {
            members,
            reads: AtomicUsize::new(0),
        };
        let mut report = VisitReport::new("set".into());
        let mut standalone_seen = false;
        visit_container_recursive(
            &files,
            &PathFilter::None,
            8,
            LoaderOptions::default(),
            EntryType::Leaves,
            &mut |entry| {
                standalone_seen |= entry.path == "set/set.a01/text.txt";
                Ok(VisitAction::Continue)
            },
            &mut report,
            Some(&mut NestingBudget::for_input(100000)),
            true,
        )
        .unwrap();
        assert!(standalone_seen, "{:?}", report.diagnostics);
    }

    #[cfg(feature = "dos")]
    #[test]
    fn files_read_again_for_broken_sets_are_charged() {
        // Goes on with the folder of the cabinet before; the next one of
        // every cabinet is missing.
        fn cabinet(index: u16) -> Vec<u8> {
            let mut data = b"MSCF".to_vec();
            data.resize(36, 0);
            data[24..29].copy_from_slice(&[3, 1, 1, 0, 1]);
            data[30] = 3;
            data[34..36].copy_from_slice(&index.to_le_bytes());
            let previous = index.saturating_sub(1);
            data.extend_from_slice(format!("{previous}.cab\0\0none\0\0").as_bytes());
            data.extend_from_slice(&[0; 8]);
            let files = data.len() as u32;
            data[16..20].copy_from_slice(&files.to_le_bytes());
            data.extend_from_slice(&[1, 0, 0, 0, 0, 0, 0, 0]);
            let folder: u16 = if index == 0 { 0xFFFE } else { 0xFFFF };
            data.extend_from_slice(&folder.to_le_bytes());
            data.extend_from_slice(&[0, 0, 0, 0, 0, 0, b'a', 0]);
            data.resize(1000, 0);
            data[8..12].copy_from_slice(&1000u32.to_le_bytes());
            data
        }
        struct Files(Vec<Vec<u8>>);
        impl Container for Files {
            fn prefix(&self) -> &'static str {
                "set"
            }
            fn info(&self) -> ContainerInfo {
                ContainerInfo {
                    path: "set".into(),
                    format: ContainerFormat::FreeArc,
                    entry_count: None,
                }
            }
            fn get_file(&self, path: &str) -> Option<&[u8]> {
                let index: usize = path.strip_suffix(".cab")?.parse().ok()?;
                self.0.get(index).map(Vec::as_slice)
            }
            fn visit(&self, visitor: &mut dyn FnMut(&Entry<'_>) -> Result<bool>) -> Result<()> {
                for (index, data) in self.0.iter().enumerate() {
                    visitor(&Entry::new(&format!("set/{index}.cab"), "set", data))?;
                }
                Ok(())
            }
        }
        let mut budget = NestingBudget::for_input(0);
        let mut report = VisitReport::new("set".into());
        visit_container_recursive(
            &Files((0..6).map(cabinet).collect()),
            &PathFilter::None,
            8,
            LoaderOptions::default(),
            EntryType::All,
            &mut |_| Ok(VisitAction::Continue),
            &mut report,
            Some(&mut budget),
            true,
        )
        .unwrap();
        assert_eq!(report.visited_containers, 6);
        // Cabinet n reads n others, only one of them for the first time.
        let reloaded = 1 + 2 + 3 + 4;
        let spent = 6 * (1000 + crate::limits::NESTING_OPEN_CHARGE) + reloaded * 1000;
        let left = NESTING_FLOOR - spent - crate::limits::NESTING_OPEN_CHARGE;
        assert_eq!(budget.open(left as usize), NestingCharge::Accepted);
        assert_eq!(budget.open(0), NestingCharge::FirstRefused);
    }

    #[cfg(feature = "dos")]
    #[test]
    fn reading_files_again_is_limited() {
        let mut reloads = Reloads::new();
        assert_eq!(reloads.limit("a"), u64::MAX);
        reloads.record("a".into(), 500);
        assert_eq!(reloads.limit("a"), NESTING_FLOOR);
        assert_eq!(reloads.take_spent(), 0);
        reloads.record("a".into(), 500);
        assert_eq!(reloads.limit("a"), NESTING_FLOOR - 500);
        assert_eq!(reloads.limit("b"), u64::MAX);
        reloads.allow_for(10);
        assert_eq!(reloads.limit("a"), NESTING_FLOOR - 500 + 10 * NESTING_RATIO);
        assert_eq!(reloads.take_spent(), 500);
        assert_eq!(reloads.take_spent(), 0);
    }

    #[cfg(all(feature = "std", feature = "dos", feature = "macintosh"))]
    #[test]
    fn a_sidecar_that_could_not_be_read_is_not_hidden() {
        // Lists its files but has nothing to say about them by name.
        struct Unread(Vec<u8>);
        impl Container for Unread {
            fn prefix(&self) -> &'static str {
                "x"
            }
            fn info(&self) -> ContainerInfo {
                ContainerInfo {
                    path: "x".into(),
                    format: ContainerFormat::FreeArc,
                    entry_count: None,
                }
            }
            fn get_file(&self, _path: &str) -> Option<&[u8]> {
                None
            }
            fn has_file(&self, path: &str) -> bool {
                matches!(path, "a" | "._a")
            }
            fn visit(&self, visitor: &mut dyn FnMut(&Entry<'_>) -> Result<bool>) -> Result<()> {
                visitor(&Entry::new("x/a", "x", b"data"))?;
                visitor(&Entry::new("x/._a", "x", &self.0)).map(|_| ())
            }
        }
        let mut sidecar = vec![0, 5, 0x16, 7, 0, 2, 0, 0];
        sidecar.extend([0; 16]);
        sidecar.extend([0, 1, 0, 0, 0, 9, 0, 0, 0, 38, 0, 0, 0, 32]);
        sidecar.extend([b'x'; 32]);
        let mut paths = Vec::new();
        visit_container_recursive(
            &Unread(sidecar),
            &PathFilter::None,
            8,
            LoaderOptions::default(),
            EntryType::All,
            &mut |entry| {
                paths.push(entry.path.to_string());
                Ok(VisitAction::Handled)
            },
            &mut VisitReport::new("x".into()),
            None,
            true,
        )
        .unwrap();
        assert_eq!(paths, ["x/a", "x/._a"]);
    }

    #[cfg(all(feature = "std", feature = "dos"))]
    #[test]
    fn a_volume_that_cannot_be_read_again_is_reported() {
        struct Forgetful(Vec<u8>);
        impl Container for Forgetful {
            fn prefix(&self) -> &'static str {
                "set"
            }
            fn info(&self) -> ContainerInfo {
                ContainerInfo {
                    path: "set".into(),
                    format: ContainerFormat::Cab,
                    entry_count: None,
                }
            }
            fn get_file(&self, _path: &str) -> Option<&[u8]> {
                None
            }
            fn has_file(&self, _path: &str) -> bool {
                true
            }
            fn replay_matches(&self, _path: &str, _data: &[u8]) -> bool {
                true
            }
            fn visit(&self, visitor: &mut dyn FnMut(&Entry<'_>) -> Result<bool>) -> Result<()> {
                visitor(&Entry::new("set/set-2.cab", "set", &self.0)).map(|_| ())
            }
        }
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/cab/set-2.cab");
        let mut report = VisitReport::new("set".into());
        visit_container_recursive(
            &Forgetful(fs::read(path).unwrap()),
            &PathFilter::None,
            8,
            LoaderOptions::default(),
            EntryType::All,
            &mut |_| Ok(VisitAction::Continue),
            &mut report,
            Some(&mut NestingBudget::for_input(0)),
            true,
        )
        .unwrap();
        assert_eq!(report.visited_entries, 0);
        assert_eq!(report.lost_entries, 1);
        let [lost] = &report.diagnostics[..] else {
            panic!("{:?}", report.diagnostics);
        };
        assert_eq!(lost.path, "set/set-2.cab");
        assert_eq!(lost.code, TraversalDiagnosticCode::ContainerEntriesSkipped);
    }

    #[cfg(all(feature = "std", feature = "dos", feature = "common"))]
    fn toast_fixture(name: &str) -> Vec<u8> {
        use std::io::Read;
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("testdata/toast")
            .join(name);
        let mut data = Vec::new();
        flate2::read::GzDecoder::new(fs::File::open(path).unwrap())
            .read_to_end(&mut data)
            .unwrap();
        data
    }

    #[cfg(all(feature = "std", feature = "dos", feature = "common"))]
    #[test]
    fn xa_framed_volume_is_found_only_in_the_cooked_view() {
        let plain = toast_fixture("iso-joliet.toast.gz");
        assert!(xa_framed_volume(&plain).is_none());
        for name in ["iso-joliet.xa2056.toast.gz", "iso-joliet.m2-2336.toast.gz"] {
            let framed = toast_fixture(name);
            assert_eq!(disc_volume_format(&framed), None, "{name}");
            let (format, cooked) = xa_framed_volume(&framed).unwrap();
            assert_eq!(format, ContainerFormat::Iso9660, "{name}");
            assert!(cooked == plain, "{name}");
            // Whatever the name hints at, and only after every other probe.
            for path in ["a.toast", "a.iso", "a.zip", "a"] {
                assert_eq!(
                    detect_format(path, Some(&framed)),
                    Some(ContainerFormat::Iso9660),
                    "{name} as {path}"
                );
            }
        }
        // Raw 2352-byte sectors carry a sync pattern and are read as such.
        let raw = toast_fixture("iso-joliet.m2.toast.gz");
        assert_eq!(disc_volume_format(&raw), Some(ContainerFormat::Iso9660));
        assert!(xa_framed_volume(&raw).is_none());
    }

    #[cfg(all(feature = "std", feature = "dos", feature = "common"))]
    #[test]
    fn mismatched_xa_format_does_not_materialize_the_disc() {
        use crate::formats::cd_sector::XA_COOKS;
        let image = toast_fixture("iso-joliet.xa2056.toast.gz");
        XA_COOKS.with(|calls| calls.set(0));
        for format in [None, Some(ContainerFormat::Zip), Some(ContainerFormat::Udf)] {
            assert!(
                open_xa_framed(
                    &image,
                    "disc.bin",
                    "disc.bin",
                    0,
                    LoaderOptions::default(),
                    format
                )
                .is_none()
            );
        }
        XA_COOKS.with(|calls| assert_eq!(calls.get(), 0));
        assert!(matches!(
            open_xa_framed(
                &image,
                "disc.bin",
                "disc.bin",
                8,
                LoaderOptions::default(),
                Some(ContainerFormat::Iso9660)
            ),
            Some(Ok(_))
        ));
        XA_COOKS.with(|calls| assert_eq!(calls.get(), 1));
    }

    #[cfg(all(
        feature = "std",
        feature = "dos",
        feature = "common",
        feature = "macintosh"
    ))]
    #[test]
    fn xa_framed_volume_beyond_the_probed_head_keeps_its_format() {
        use crate::formats::cd_sector::{XA_HEAD_SECTORS, XA_SECTOR_SIZES};
        for name in [
            "apm-hfs.toast.gz",
            "apm-hfsplus.toast.gz",
            "apm-ddm2048.toast.gz",
            "hfs-bare.toast.gz",
            "hybrid-concat.toast.gz",
            "hybrid-nomap.toast.gz",
            "hybrid-shared.toast.gz",
            "udf.toast.gz",
            "udf-bridge.toast.gz",
        ] {
            let plain = toast_fixture(name);
            assert!(plain.len() > XA_HEAD_SECTORS * 2048, "{name}");
            let expected = disc_volume_format(&plain);
            assert!(expected.is_some(), "{name}");
            for size in XA_SECTOR_SIZES {
                let mut framed = Vec::new();
                for sector in plain.chunks_exact(2048) {
                    framed.extend_from_slice(&[0, 0, 8, 0, 0, 0, 8, 0]);
                    framed.extend_from_slice(sector);
                    framed.resize(framed.len() + size - 2056, 0);
                }
                let (format, cooked) = xa_framed_volume(&framed).unwrap();
                assert_eq!(Some(format), expected, "{name} in {size}");
                assert!(cooked == plain, "{name} in {size}");

                // A volume that only shows behind the head is not looked for.
                let hidden = [vec![0; XA_HEAD_SECTORS * size], framed].concat();
                assert!(xa_framed_volume(&hidden).is_none(), "{name} in {size}");
            }
        }
    }

    #[cfg(all(
        feature = "std",
        feature = "dos",
        feature = "common",
        feature = "macintosh"
    ))]
    #[test]
    fn xa_framed_partition_map_opens_from_its_user_data() {
        let options = LoaderOptions::default();
        let names = |data: &[u8]| {
            let container =
                open_container_internal(data, "a.toast", "a", 8, options, None).unwrap();
            assert_eq!(container.info().format, ContainerFormat::Apm);
            let mut names = Vec::new();
            container
                .visit(&mut |entry| {
                    names.push((entry.path.to_string(), entry.data.len()));
                    Ok(true)
                })
                .unwrap();
            names
        };
        let plain = names(&toast_fixture("apm-map2048.toast.gz"));
        assert_eq!(plain, [("a/Mac_OS_X".to_string(), 47_104)]);
        for name in [
            "apm-map2048.xa2056.toast.gz",
            "apm-map2048.m2-2336.toast.gz",
        ] {
            assert_eq!(names(&toast_fixture(name)), plain, "{name}");
        }
    }

    #[cfg(any(feature = "common", feature = "xz", feature = "macintosh"))]
    #[test]
    fn decompressed_name_expands_tar_shorthand() {
        assert_eq!(decompressed_name("dir/a.txt.gz"), "a.txt");
        assert_eq!(decompressed_name("a.tgz"), "a.tar");
        assert_eq!(decompressed_name("a.zip.TGZ"), "a.zip.tar");
        assert_eq!(decompressed_name("a.txz"), "a.tar");
        assert_eq!(decompressed_name("a.cpgz"), "a.cpio");
        assert_eq!(decompressed_name("dir/a.txt.bz2"), "a.txt");
        for short in ["a.tbz2", "a.tbz", "a.tb2", "a.TBZ2", "a.TAZ"] {
            assert_eq!(decompressed_name(short), "a.tar");
        }
        #[cfg(feature = "common")]
        assert_eq!(decompressed_name("dir/a.tar.Z.1"), "a.tar");
        assert_eq!(decompressed_name("noext"), "noext");
    }

    #[test]
    fn test_path_matches_prefix_exact() {
        // Exact match
        assert!(path_matches_prefix(
            "archive.lha/file.mod",
            "archive.lha/file.mod"
        ));
    }

    #[test]
    fn test_path_matches_prefix_ignores_current_directory_segments() {
        for (path, filter, expected) in [
            ("a.tar/./docs/f", "a.tar/docs/f", true),
            ("a.tar/./docs/f", "a.tar/docs", true),
            ("a.tar/docs//f", "a.tar/docs/f", true),
            ("./a.tar/f", "a.tar", true),
            ("a.tar/./docs", "a.tar/doc", false),
            ("a.tar/.docs", "a.tar/docs", false),
        ] {
            assert_eq!(path_matches_prefix(path, filter), expected, "{path}");
        }
    }

    #[test]
    fn test_path_matches_prefix_directory() {
        // Filter is a directory prefix of entry
        assert!(path_matches_prefix(
            "archive.lha/subdir/file.mod",
            "archive.lha/subdir"
        ));
        assert!(path_matches_prefix(
            "archive.lha/subdir/nested/file.mod",
            "archive.lha/subdir"
        ));
    }

    #[test]
    fn test_path_matches_prefix_ancestor() {
        // Entry is an ancestor of filter (needed to build tree structure)
        assert!(path_matches_prefix("archive.lha", "archive.lha/file.mod"));
        assert!(path_matches_prefix(
            "archive.lha/subdir",
            "archive.lha/subdir/file.mod"
        ));
    }

    #[test]
    fn test_path_matches_prefix_no_partial_filename() {
        // Partial filename should NOT match
        assert!(!path_matches_prefix(
            "archive.lha/mod.BrosseurKoachMix",
            "archive.lha/mod.BrosseurKoa"
        ));
        assert!(!path_matches_prefix(
            "archive.lha/file.mod",
            "archive.lha/file"
        ));
        assert!(!path_matches_prefix(
            "archive.lha/filename",
            "archive.lha/file"
        ));
    }

    #[test]
    fn test_path_matches_prefix_no_partial_directory() {
        // Partial directory name should NOT match
        assert!(!path_matches_prefix(
            "archive.lha/subdirectory/file.mod",
            "archive.lha/subdir"
        ));
        assert!(!path_matches_prefix(
            "archive.lha/subdir2/file.mod",
            "archive.lha/subdir"
        ));
    }

    #[test]
    fn test_path_matches_prefix_different_paths() {
        // Completely different paths
        assert!(!path_matches_prefix(
            "archive.lha/other.mod",
            "archive.lha/file.mod"
        ));
        assert!(!path_matches_prefix(
            "other.lha/file.mod",
            "archive.lha/file.mod"
        ));
    }

    #[test]
    fn empty_folders_are_listed_at_or_below_the_filter() {
        for (prefix, name, filter, expected) in [
            ("a.zip", "x/y", "a.zip/x/y", true),
            ("a.zip", "x/y", "a.zip/x", true),
            ("a.zip", "x/y", "a.zip", true),
            ("d/a.zip", "x", "d", true),
            ("a.zip", "x/y", "a.zip/x/y/z", false),
            ("a.zip", "x/y", "a.zip/x/z", false),
            ("a.zip", "xy", "a.zip/x", false),
            ("a.zip", "x", "a.zi", false),
            ("a.zip", "x", "a.zip.zip/x", false),
            ("a.tar", "./x", "a.tar/x", true),
            ("a.tar", "y//x", "a.tar/y", true),
        ] {
            assert_eq!(is_at_or_below(prefix, name, filter), expected, "{filter}");
        }
    }

    #[cfg(all(feature = "common", feature = "std"))]
    mod empty_folders {
        use super::*;
        use std::io::Write;

        fn zip(members: &[(&str, &[u8])]) -> Vec<u8> {
            let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
            let options = zip::write::SimpleFileOptions::default();
            for (name, data) in members {
                if name.ends_with('/') {
                    writer.add_directory(*name, options).unwrap();
                } else {
                    writer.start_file(*name, options).unwrap();
                    writer.write_all(data).unwrap();
                }
            }
            writer.finish().unwrap().into_inner()
        }

        fn walk(loader: Loader) -> (Vec<String>, VisitReport) {
            let mut files = Vec::new();
            let report = loader
                .visit_with_report(EntryType::Leaves, |entry| {
                    files.push(entry.name().to_string());
                    Ok(VisitAction::Continue)
                })
                .unwrap();
            (files, report)
        }

        fn assert_cut_short(report: &VisitReport) {
            assert_eq!(report.diagnostics.len(), 1, "{:?}", report.diagnostics);
            let diagnostic = &report.diagnostics[0];
            assert_eq!(
                diagnostic.code,
                TraversalDiagnosticCode::ContainerEntriesSkipped
            );
            assert!(diagnostic.message.contains("empty folders"));
        }

        // Cost of a listed path, as charged.
        fn cost(path: &str) -> usize {
            path.len() + core::mem::size_of::<String>()
        }

        #[test]
        fn nested_archives_share_one_limit() {
            let one = zip(&[("a/", b""), ("b/", b""), ("f1", b"x")]);
            let two = zip(&[("a/", b""), ("b/", b""), ("f2", b"x")]);
            let bytes = zip(&[("1.zip", &one), ("2.zip", &two), ("f3", b"x"), ("z/", b"")]);

            let mut loader = Loader::from_bytes(bytes.clone(), "o.zip");
            loader.empty_directory_limit = 3 * cost("o.zip/1.zip/a");
            let (files, report) = walk(loader);
            assert_eq!(files, ["f1", "f2", "f3"]);
            assert_eq!(
                report.empty_directories,
                ["o.zip/1.zip/a", "o.zip/1.zip/b", "o.zip/2.zip/a"]
            );
            assert_cut_short(&report);

            let (_, report) = walk(Loader::from_bytes(bytes, "o.zip"));
            assert_eq!(report.empty_directories.len(), 5);
            assert!(report.diagnostics.is_empty());
        }

        #[test]
        fn archives_in_a_directory_share_one_limit() {
            let dir = tempfile::tempdir().unwrap();
            for name in ["1.zip", "2.zip"] {
                let bytes = zip(&[("a/", b""), ("b/", b""), ("f", b"x")]);
                fs::write(dir.path().join(name), bytes).unwrap();
            }
            let root = dir.path().display().to_string();
            let mut loader = Loader::from_path(dir.path());
            loader.empty_directory_limit = 3 * cost(&format!("{root}/1.zip/a"));
            let (files, report) = walk(loader);
            assert_eq!(files.len(), 2);
            assert_eq!(report.empty_directories.len(), 3);
            assert_cut_short(&report);
        }

        #[test]
        fn folders_outside_the_filter_do_not_use_the_limit() {
            let bytes = zip(&[("a/", b""), ("b/", b""), ("c/", b""), ("f", b"x")]);
            let mut loader = Loader::from_bytes(bytes, "o.zip").with_prefix_filter("o.zip/c");
            loader.empty_directory_limit = cost("o.zip/c");
            let (_, report) = walk(loader);
            assert_eq!(report.empty_directories, ["o.zip/c"]);
            assert!(report.diagnostics.is_empty());
        }

        #[test]
        fn a_long_container_name_is_not_repeated_without_limit() {
            let folders: Vec<String> = (0..5000).map(|i| format!("{i:04}/")).collect();
            let mut members: Vec<(&str, &[u8])> = vec![("inside", b"x")];
            members.extend(folders.iter().map(|name| (name.as_str(), &b""[..])));
            let inner = zip(&members);
            let name = "n".repeat(60_000);
            let bytes = zip(&[(&name, &inner), ("~after", b"x")]);
            assert!(bytes.len() < 1024 * 1024);

            let (files, report) = walk(Loader::from_bytes(bytes, "o.zip"));
            assert_eq!(files, ["inside", "~after"]);
            let held: usize = report.empty_directories.iter().map(|p| cost(p)).sum();
            assert!(held > 15 * 1024 * 1024 && held <= 16 * 1024 * 1024);
            assert_cut_short(&report);
        }
    }

    #[cfg(all(feature = "common", feature = "xz"))]
    mod xz {
        use super::*;

        // The `xz` tool on a python3 tarfile (USTAR) with "docs/readme.txt"
        // and "data.bin", and `xz` output for b"first, " followed by python3
        // lzma.compress(b"second").
        const TAR_XZ: &[u8] =
            b"\xfd\x37\x7a\x58\x5a\x00\x00\x04\xe6\xd6\xb4\x46\x04\xc0\xcb\x01\x80\x50\x21\x01\
            \x16\x00\x00\x00\x00\x00\x00\x00\xaa\x80\xdb\xf9\xe0\x27\xff\x00\xc3\x5d\x00\x32\
            \x1b\xc8\x8e\x74\xd3\xdb\xa0\x0c\x9d\xd3\xd7\x8f\xb6\xa9\x19\xec\x38\xb8\x59\xbd\
            \x36\xc2\x8c\xf1\xaf\xb8\xd0\xf7\xc1\x29\x25\x34\x89\x4b\x5d\x66\x2e\xe6\x3b\xbc\
            \x8e\x29\x8c\x06\x1b\x7a\x30\x79\xe1\x79\x41\x15\x63\x4c\x1b\x08\xee\xe3\xd3\xcf\
            \xfd\x00\x92\x02\xd3\x40\x24\xb7\x3c\x57\x70\x33\xe5\x0d\xf0\xc3\x27\xfe\x89\xf5\
            \x01\x03\xa5\x14\x42\x6f\xea\xeb\x62\x5c\xae\xae\xd6\x6d\x64\xa7\x2c\xfb\xe7\xee\
            \x07\x2e\x21\x4a\x49\xba\xcf\xa2\xed\xdc\x4f\x58\xc8\xfc\x29\x72\x7d\x1d\x1e\x0c\
            \xa5\x1d\x86\xd9\xb7\xea\xa2\xe8\x29\x3d\xa7\x31\xb3\x52\x63\x03\xf9\x66\xe1\xf9\
            \xd4\x7c\x6c\xad\x0e\xbe\x62\x36\xcd\x91\x0b\x31\x5c\xe4\xe5\xc9\x41\x84\x0d\x37\
            \x1d\xab\x14\x25\x09\x54\xef\x2a\xd4\xd4\x70\xc1\x05\xa0\x9b\xbd\x81\x5a\x70\x45\
            \x2f\x16\x8a\x6f\x1c\xfe\x80\x35\x88\x9e\x27\x5a\x08\x00\x00\x00\x07\x37\x0b\x07\
            \x07\x3f\xf6\x8a\x00\x01\xe7\x01\x80\x50\x00\x00\xdc\x4e\x91\x74\xb1\xc4\x67\xfb\
            \x02\x00\x00\x00\x00\x04\x59\x5a";
        const TWO_STREAMS: &[u8] =
            b"\xfd\x37\x7a\x58\x5a\x00\x00\x04\xe6\xd6\xb4\x46\x04\xc0\x0b\x07\x21\x01\x16\x00\
            \x00\x00\x00\x00\x00\x00\x00\x00\x59\x08\x17\xe6\x01\x00\x06\x66\x69\x72\x73\x74\
            \x2c\x20\x00\x00\x71\x23\x65\xe0\x0a\x4c\x0e\xec\x00\x01\x27\x07\xed\x92\x27\x64\
            \x1f\xb6\xf3\x7d\x01\x00\x00\x00\x00\x04\x59\x5a\xfd\x37\x7a\x58\x5a\x00\x00\x04\
            \xe6\xd6\xb4\x46\x02\x00\x21\x01\x16\x00\x00\x00\x74\x2f\xe5\xa3\x01\x00\x05\x73\
            \x65\x63\x6f\x6e\x64\x00\x00\x00\x38\xe8\x88\xc5\xc6\x30\xb4\x74\x00\x01\x1e\x06\
            \xc1\x2f\xa4\x1d\x1f\xb6\xf3\x7d\x01\x00\x00\x00\x00\x04\x59\x5a";

        type Listing = Vec<(String, Vec<u8>)>;

        fn leaves(data: &[u8], name: &str) -> Result<Listing> {
            let mut entries = Listing::new();
            Loader::from_bytes(data.to_vec(), name).visit(EntryType::Leaves, |e| {
                entries.push((e.path.to_string(), e.data.to_vec()));
                Ok(VisitAction::Continue)
            })?;
            Ok(entries)
        }

        fn tar_listing(name: &str, inner: &str) -> Listing {
            let data: Vec<u8> = (0..64).collect();
            vec![
                (format!("{name}/{inner}/data.bin"), data),
                (
                    format!("{name}/{inner}/docs/readme.txt"),
                    b"hello from tar\n".to_vec(),
                ),
            ]
        }

        #[test]
        fn tar_xz_lists_the_inner_files() {
            assert_eq!(
                leaves(TAR_XZ, "t.tar.xz").unwrap(),
                tar_listing("t.tar.xz", "t.tar")
            );
        }

        #[test]
        fn txz_lists_the_inner_files() {
            for name in ["t.txz", "T.TXZ"] {
                let stem = &name[..1];
                assert_eq!(
                    leaves(TAR_XZ, name).unwrap(),
                    tar_listing(name, &format!("{stem}.tar")),
                    "{name}"
                );
            }
        }

        #[test]
        fn detected_by_content_without_extension() {
            for name in ["archive", "archive.dat", "archive.gz", "archive.bin"] {
                assert_eq!(
                    detect_format(name, Some(TAR_XZ)),
                    Some(ContainerFormat::Xz),
                    "{name}"
                );
            }
            assert_eq!(
                detect_format("t.xz", Some(TAR_XZ)),
                Some(ContainerFormat::Xz)
            );
            // The extension alone is not enough.
            assert_eq!(detect_format("t.xz", Some(b"7zXZ plain text")), None);

            // POSIX tar magic is found in the payload of an extensionless file.
            assert_eq!(
                leaves(TAR_XZ, "archive").unwrap(),
                tar_listing("archive", "archive")
            );
        }

        #[test]
        fn streams_are_concatenated_and_padding_skipped() {
            let expected = vec![("t.txt.xz/t.txt".to_string(), b"first, second".to_vec())];
            assert_eq!(leaves(TWO_STREAMS, "t.txt.xz").unwrap(), expected);
            let padded = [TWO_STREAMS, &[0u8; 700]].concat();
            assert_eq!(leaves(&padded, "t.txt.xz").unwrap(), expected);
        }

        // python3 lzma.compress(format=FORMAT_ALONE) of the same tar.
        const TAR_LZMA: &[u8] = b"\
            \x5d\x00\x00\x80\x00\xff\xff\xff\xff\xff\xff\xff\xff\x00\x32\x1b\xc8\x8e\x74\xd3\
            \xdb\xa0\x0c\x9d\xd3\xd7\x8f\xb6\xa9\x19\xec\x38\xb8\x59\xbd\x36\xc2\x8c\xf1\xaf\
            \xb8\xd0\xf7\xc1\x29\x25\x34\x89\x4b\x5d\x66\x2e\xe6\x3b\xbc\x8e\x29\x8c\x06\x1b\
            \x7a\x30\x79\xe1\x79\x41\x15\x63\x4c\x1b\x08\xee\xe3\xd3\xcf\xfd\x00\x92\x02\xd3\
            \x40\x24\xb7\x3c\x57\x70\x33\xe5\x0d\xf0\xc3\x27\xfe\x89\xf5\x01\x03\xa5\x14\x42\
            \x6f\xea\xeb\x62\x5c\xae\xae\xd6\x6d\x64\xa7\x2c\xfb\xe7\xee\x07\x2e\x21\x4a\x49\
            \xba\xcf\xa2\xed\xdc\x4f\x58\xc8\xfc\x29\x72\x7d\x1d\x1e\x0c\xa5\x1d\x86\xd9\xb7\
            \xea\xa2\xe8\x29\x3d\xa7\x31\xb3\x52\x63\x03\xf9\x66\xe1\xf9\xd4\x7c\x6c\xad\x0e\
            \xbe\x62\x36\xcd\x91\x0b\x31\x5c\xe4\xe5\xc9\x41\x84\x0d\x37\x1d\xab\x14\x25\x09\
            \x54\xef\x2a\xd4\xd4\x70\xc1\x05\xa0\x9b\xbd\x81\x5a\x70\x45\x2f\x16\x8a\x6f\x1c\
            \xfe\x80\x35\x88\x9e\x2a\x70\x58\xa2\xff\xff\x13\x8b\x4a\x00";

        #[test]
        fn legacy_lzma_is_opened_by_extension_only() {
            for name in ["t.tar.lzma", "T.TAR.LZMA"] {
                let stem = &name[..5];
                assert_eq!(
                    leaves(TAR_LZMA, name).unwrap(),
                    tar_listing(name, stem),
                    "{name}"
                );
            }
            for name in ["t.tlz", "T.TLZ"] {
                assert_eq!(
                    leaves(TAR_LZMA, name).unwrap(),
                    tar_listing(name, &format!("{}.tar", &name[..1])),
                    "{name}"
                );
            }
            // No magic: other names, `.xz` included, do not select it.
            for name in ["t", "t.xz", "t.txz", "t.bin", "t.tar"] {
                assert_eq!(detect_format(name, Some(TAR_LZMA)), None, "{name}");
            }
            assert_eq!(detect_format("t.lzma", Some(b"plain text, not lzma")), None);
            // An xz stream under a legacy name is still an xz stream.
            assert_eq!(
                leaves(TAR_XZ, "t.tlz").unwrap(),
                tar_listing("t.tlz", "t.tar")
            );

            let trailing = [TAR_LZMA, b"garbage"].concat();
            let mut seen = 0;
            let report = Loader::from_bytes(trailing, "t.tar.lzma")
                .visit_with_report(EntryType::All, |_| {
                    seen += 1;
                    Ok(VisitAction::Continue)
                })
                .unwrap();
            assert_eq!(seen, 0);
            let message = &report.diagnostics[0].message;
            assert!(message.contains("lzma"), "{message}");
        }

        // Entries seen and the diagnostics reported for a file that fails to open.
        fn failure(data: &[u8]) -> (usize, Vec<String>) {
            let mut seen = 0;
            let report = Loader::from_bytes(data.to_vec(), "t.tar.xz")
                .visit_with_report(EntryType::All, |_| {
                    seen += 1;
                    Ok(VisitAction::Continue)
                })
                .unwrap();
            let messages = report.diagnostics.into_iter().map(|d| d.message);
            (seen, messages.collect())
        }

        #[test]
        fn corrupt_and_truncated_files_are_reported() {
            let mut corrupt = TAR_XZ.to_vec();
            corrupt[TAR_XZ.len() / 2] ^= 0x04;
            let (seen, messages) = failure(&corrupt);
            assert_eq!(seen, 0);
            assert!(messages[0].contains("xz"), "{messages:?}");

            for cut in [6, 12, TAR_XZ.len() / 2, TAR_XZ.len() - 1] {
                let (seen, messages) = failure(&TAR_XZ[..cut]);
                assert_eq!(seen, 0, "cut {cut}");
                assert!(messages[0].contains("xz"), "cut {cut}: {messages:?}");
            }

            let trailing = [TAR_XZ, b"garbage"].concat();
            let (seen, messages) = failure(&trailing);
            assert_eq!(seen, 0);
            assert!(messages[0].contains("xz"), "{messages:?}");
        }
    }

    #[cfg(feature = "common")]
    mod bzip2 {
        use super::*;

        // python3: a tarfile (USTAR) with "docs/readme.txt" and "data.bin"
        // through bz2.compress, and bz2.compress(b"first, ") followed by
        // bz2.compress(b"second").
        const TAR_BZ2: &[u8] =
            b"\x42\x5a\x68\x39\x31\x41\x59\x26\x53\x59\x6f\xcb\x5e\x40\x00\x00\xad\x7b\x83\xff\
            \xff\xff\xff\xff\xff\xff\xff\xa0\x40\x7f\x67\x9e\x40\x00\x02\x00\x01\x0c\x08\x30\
            \x00\xbb\x5a\x2a\x20\x01\xea\x32\x19\x18\x98\x8d\x34\x06\x8d\x01\x93\x40\xd3\x46\
            \x80\x68\x01\xb2\x43\x27\xa9\x93\x4d\x34\xc4\x64\x1a\x30\x98\x4c\x40\x00\x00\xd0\
            \xd3\x10\x64\x06\x41\x90\x4a\x53\x53\xd2\x4d\x30\x46\x8c\x26\x08\x69\x90\x69\xa3\
            \x09\x86\x9a\x68\x9a\x34\xf4\x09\xea\x64\xda\x80\xf4\x7f\x6f\x91\x00\xc0\xc4\x96\
            \x11\x11\x33\x43\x04\x10\xbe\xe3\xe6\x22\x40\x70\xae\x50\xa3\x80\x41\x08\x24\xc2\
            \x0e\x29\x72\x67\x80\xb0\x04\x64\xca\x04\xd1\x32\x95\x33\x6a\x55\x38\xf4\x11\xac\
            \x92\x6a\x2b\x5d\x65\xd8\xb1\x66\xd2\xa1\x43\x0d\xdb\xd7\xf0\x61\xc5\x8f\x26\x5c\
            \xd9\xf4\x61\x6f\xdf\x6e\x3f\xb9\x45\xb4\x12\x60\xda\x81\x07\x9e\x58\x87\xa3\x2c\
            \xb8\xd2\x86\x96\xbf\x5c\xde\x63\xa2\x95\x14\x88\xea\xe2\x46\x88\x4c\x8e\x1c\x79\
            \x73\xe9\xd5\xe0\x80\x0f\x1c\x49\x1e\x4f\xba\x34\x47\x7b\x7f\xda\xb0\x7c\x08\xa5\
            \x84\x50\xe1\x49\x98\x42\x82\x10\xc1\x04\x5b\x80\x9d\x2e\x02\x6c\xe1\x10\x37\x8b\
            \xb9\x22\x9c\x28\x48\x37\xe5\xaf\x20\x00";
        const TWO_STREAMS: &[u8] =
            b"\x42\x5a\x68\x39\x31\x41\x59\x26\x53\x59\x67\x0e\x0f\x82\x00\x00\x01\x11\x80\x40\
            \x04\x01\x20\x1c\x00\x20\x00\x31\x0c\x00\xc4\xc2\x2d\xce\x5d\xe2\xee\x48\xa7\x0a\
            \x12\x0c\xe1\xc1\xf0\x40\x42\x5a\x68\x39\x31\x41\x59\x26\x53\x59\x26\x8a\x02\x34\
            \x00\x00\x02\x81\x80\x0e\x01\x88\x00\x20\x00\x22\x18\x68\x30\x07\x02\x98\x5d\xc9\
            \x14\xe1\x42\x40\x9a\x28\x08\xd0";

        type Listing = Vec<(String, Vec<u8>)>;

        fn leaves(data: &[u8], name: &str) -> Result<Listing> {
            let mut entries = Listing::new();
            Loader::from_bytes(data.to_vec(), name).visit(EntryType::Leaves, |e| {
                entries.push((e.path.to_string(), e.data.to_vec()));
                Ok(VisitAction::Continue)
            })?;
            Ok(entries)
        }

        fn tar_listing(name: &str, inner: &str) -> Listing {
            let data: Vec<u8> = (0..64).collect();
            vec![
                (format!("{name}/{inner}/data.bin"), data),
                (
                    format!("{name}/{inner}/docs/readme.txt"),
                    b"hello from tar\n".to_vec(),
                ),
            ]
        }

        #[test]
        fn tar_bz2_lists_the_inner_files() {
            assert_eq!(
                leaves(TAR_BZ2, "t.tar.bz2").unwrap(),
                tar_listing("t.tar.bz2", "t.tar")
            );
        }

        #[test]
        fn tar_shorthand_extensions_list_the_inner_files() {
            for name in ["t.tbz2", "t.tbz", "t.tb2", "T.TBZ2"] {
                let stem = &name[..1];
                assert_eq!(
                    leaves(TAR_BZ2, name).unwrap(),
                    tar_listing(name, &format!("{stem}.tar")),
                    "{name}"
                );
            }
        }

        #[test]
        fn detected_by_content_without_extension() {
            for name in ["archive", "archive.dat", "archive.gz", "archive.bin"] {
                assert_eq!(
                    detect_format(name, Some(TAR_BZ2)),
                    Some(ContainerFormat::Bzip2),
                    "{name}"
                );
            }
            assert_eq!(
                detect_format("t.bz2", Some(TAR_BZ2)),
                Some(ContainerFormat::Bzip2)
            );
            // The extension alone is not enough.
            assert_eq!(detect_format("t.bz2", Some(b"BZh9 plain text")), None);

            // POSIX tar magic is found in the payload of an extensionless file.
            assert_eq!(
                leaves(TAR_BZ2, "archive").unwrap(),
                tar_listing("archive", "archive")
            );
        }

        #[test]
        fn streams_are_concatenated_and_trailing_bytes_ignored() {
            let expected = vec![("t.txt.bz2/t.txt".to_string(), b"first, second".to_vec())];
            assert_eq!(leaves(TWO_STREAMS, "t.txt.bz2").unwrap(), expected);
            let padded = [TWO_STREAMS, &[0u8; 700]].concat();
            assert_eq!(leaves(&padded, "t.txt.bz2").unwrap(), expected);
        }

        // Entries seen and the diagnostics reported for a file that fails to open.
        fn failure(data: &[u8]) -> (usize, Vec<String>) {
            let mut seen = 0;
            let report = Loader::from_bytes(data.to_vec(), "t.tar.bz2")
                .visit_with_report(EntryType::All, |_| {
                    seen += 1;
                    Ok(VisitAction::Continue)
                })
                .unwrap();
            let messages = report.diagnostics.into_iter().map(|d| d.message);
            (seen, messages.collect())
        }

        #[test]
        fn corrupt_and_truncated_files_are_reported() {
            let mut corrupt = TAR_BZ2.to_vec();
            corrupt[TAR_BZ2.len() / 2] ^= 0x04;
            let (seen, messages) = failure(&corrupt);
            assert_eq!(seen, 0);
            assert!(messages[0].contains("bzip2"), "{messages:?}");

            for cut in [10, 11, TAR_BZ2.len() / 2, TAR_BZ2.len() - 1] {
                let (seen, messages) = failure(&TAR_BZ2[..cut]);
                assert_eq!(seen, 0, "cut {cut}");
                assert!(
                    messages[0].contains("unexpected end"),
                    "cut {cut}: {messages:?}"
                );
            }
        }
    }

    #[cfg(feature = "macintosh")]
    mod mac_detection {
        use super::*;
        use crate::formats::macintosh::apple_double::build_apple_double;
        use crate::formats::macintosh::resource_fork::build_test_fork;

        fn fork() -> Vec<u8> {
            build_test_fork(&[(*b"CODE", 1, Some("Main"), &[0x4E, 0x75])])
        }

        fn macbinary_with_fork(fork: &[u8]) -> Vec<u8> {
            let mut out = vec![0u8; 128];
            out[1] = 4;
            out[2..6].copy_from_slice(b"Test");
            out[65..73].copy_from_slice(b"APPLtest");
            out[87..91].copy_from_slice(&(fork.len() as u32).to_be_bytes());
            out.extend_from_slice(fork);
            out.resize(out.len().next_multiple_of(128), 0);
            out
        }

        fn leaf_paths(data: Vec<u8>, name: &str) -> Vec<String> {
            let mut paths = Vec::new();
            Loader::from_bytes(data, name)
                .with_numeric_identifiers(true)
                .visit(EntryType::Leaves, |e| {
                    paths.push(e.path.to_string());
                    Ok(VisitAction::Continue)
                })
                .unwrap();
            paths
        }

        #[test]
        fn apple_double_is_detected_and_not_macbinary() {
            for version in [0x0001_0000, 0x0002_0000] {
                let ad = build_apple_double(version, &fork(), Some(b"APPLtest"));
                assert!(!is_macbinary_file(&ad));
                assert_eq!(
                    detect_format("app.rsrc", Some(&ad)),
                    Some(ContainerFormat::AppleDouble)
                );
                // A `.bin` extension hint must not override the magic.
                assert_eq!(
                    detect_format("app.bin", Some(&ad)),
                    Some(ContainerFormat::AppleDouble)
                );
            }
        }

        #[test]
        fn standalone_apple_double_yields_resources_under_its_own_path() {
            let ad = build_apple_double(0x0002_0000, &fork(), Some(b"APPLtest"));
            assert_eq!(
                leaf_paths(ad, "app.rsrc"),
                ["app.rsrc/..namedfork/rsrc/CODE/#1"]
            );
        }

        #[test]
        fn raw_resource_fork_is_detected_by_content() {
            assert_eq!(
                detect_format("app.rsrc", Some(&fork())),
                Some(ContainerFormat::ResourceFork)
            );
            assert_eq!(
                leaf_paths(fork(), "app.rsrc"),
                ["app.rsrc/..namedfork/rsrc/CODE/#1"]
            );
            // An explicit fork path keeps its single `..namedfork/rsrc`.
            assert_eq!(
                leaf_paths(fork(), "app/..namedfork/rsrc"),
                ["app/..namedfork/rsrc/CODE/#1"]
            );
        }

        #[test]
        fn relative_path_uses_forward_slashes() {
            assert_eq!(extract_relative_path("d/a/b", "d").as_deref(), Some("a/b"));
            assert_eq!(extract_relative_path("d/a", "d/").as_deref(), Some("a"));
            assert_eq!(extract_relative_path("/a", "/").as_deref(), Some("a"));
            assert_eq!(extract_relative_path("da/b", "d"), None);
            #[cfg(windows)]
            assert_eq!(
                extract_relative_path(r"C:\d\sub\._a", r"C:\d").as_deref(),
                Some("sub/._a")
            );
        }

        #[test]
        fn apple_double_without_valid_fork_is_not_a_container() {
            let no_fork = build_apple_double(0x0002_0000, &[], Some(b"fldrMACS"));
            assert_eq!(detect_format("._Folder", Some(&no_fork)), None);
            let bad_fork = build_apple_double(0x0002_0000, &[0xFF; 64], None);
            assert_eq!(detect_format("x.rsrc", Some(&bad_fork)), None);
        }

        #[test]
        fn non_forks_are_not_detected_as_resource_forks() {
            let fork = fork();
            assert_eq!(detect_format("x", Some(&fork[..fork.len() - 1])), None);
            assert_eq!(detect_format("x", Some(&[0u8; 512])), None);
            let mb = macbinary_with_fork(&fork);
            assert_eq!(
                detect_format("x", Some(&mb)),
                Some(ContainerFormat::MacBinary)
            );
            assert!(!crate::formats::macintosh::resource_fork::is_resource_fork_file(&mb));
        }
    }

    // ========================================================================
    // P1: Format passthrough tests - verify pre_detected_format is used
    // ========================================================================

    #[cfg(all(feature = "common", feature = "std"))]
    #[test]
    fn test_open_container_internal_with_predetected_format() {
        // Create a minimal ZIP archive
        let mut zip_data = Vec::new();
        {
            use std::io::Write;
            let mut writer = zip::ZipWriter::new(std::io::Cursor::new(&mut zip_data));
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored);
            writer.start_file("test.txt", options).unwrap();
            writer.write_all(b"hello").unwrap();
            writer.finish().unwrap();
        }

        let options = LoaderOptions::default();

        // With pre-detected format: should open correctly without re-detecting
        let container = open_container_internal(
            &zip_data,
            "test.zip",
            "test.zip",
            32,
            options,
            Some(ContainerFormat::Zip),
        )
        .expect("should open ZIP with pre-detected format");

        assert_eq!(container.info().format, ContainerFormat::Zip);
        assert_eq!(container.info().entry_count, Some(1));
    }

    #[cfg(all(feature = "common", feature = "std"))]
    #[test]
    fn test_open_container_internal_none_format_falls_back_to_detection() {
        // Create a minimal ZIP archive
        let mut zip_data = Vec::new();
        {
            use std::io::Write;
            let mut writer = zip::ZipWriter::new(std::io::Cursor::new(&mut zip_data));
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored);
            writer.start_file("fallback.txt", options).unwrap();
            writer.write_all(b"fallback").unwrap();
            writer.finish().unwrap();
        }

        let options = LoaderOptions::default();

        // With None: should detect format from data and still open correctly
        let container =
            open_container_internal(&zip_data, "test.zip", "test.zip", 32, options, None)
                .expect("should detect and open ZIP when no pre-detected format");

        assert_eq!(container.info().format, ContainerFormat::Zip);
        assert_eq!(container.info().entry_count, Some(1));
    }

    #[cfg(all(feature = "common", feature = "std"))]
    #[test]
    fn test_open_container_internal_wrong_predetected_format_still_works() {
        // If pre-detected format doesn't match data, the open call may fail gracefully.
        // This verifies we don't crash on mismatched format hints.
        let mut zip_data = Vec::new();
        {
            use std::io::Write;
            let mut writer = zip::ZipWriter::new(std::io::Cursor::new(&mut zip_data));
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored);
            writer.start_file("test.txt", options).unwrap();
            writer.write_all(b"hello").unwrap();
            writer.finish().unwrap();
        }

        let options = LoaderOptions::default();

        // Passing Tar format for ZIP data should fail (not crash)
        let result = open_container_internal(
            &zip_data,
            "test.zip",
            "test.zip",
            32,
            options,
            Some(ContainerFormat::Tar),
        );

        assert!(
            result.is_err(),
            "mismatched format hint should error, not crash"
        );
    }
}
