use std::path::PathBuf;

pub(crate) mod attributes;
pub(crate) mod budget;
#[cfg(feature = "macintosh")]
mod companions;
mod container;
mod error;
#[cfg(any(
    feature = "game",
    feature = "dos",
    feature = "next",
    feature = "macintosh"
))]
pub(crate) mod fixed;
#[cfg(any(feature = "next", feature = "beos", feature = "dos"))]
pub(crate) mod fs_image;
#[cfg(any(feature = "amiga", feature = "dos"))]
pub(crate) mod lzh_budget;
mod namespace;
mod payload;
#[cfg(any(feature = "common", feature = "xz"))]
mod wrapper;
use crate::{Error, Result};
pub use attributes::FileAttributes;
pub use budget::EditLimits;
use container::ArchiveNode;
#[cfg(feature = "macintosh")]
pub(crate) use container::with_output_limit;
pub(crate) use container::{ArchiveEditor, MemberData};
pub use error::{EditError, EditErrorKind};
pub(crate) use namespace::MemberName;
#[cfg(feature = "macintosh")]
pub(crate) use namespace::canonical;
pub(crate) use payload::Payload;
#[cfg(any(feature = "common", feature = "xz"))]
pub(crate) use wrapper::{SingleMember, WrapperCodec};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux::Publication;

/// Whole-file edits to one archive or flat source directory, published together at commit.
pub struct EditTransaction {
    root: ArchiveNode,
    #[cfg(target_os = "linux")]
    destination: Option<Publication>,
}

impl EditTransaction {
    pub(crate) fn from_bytes(
        data: Vec<u8>,
        name: &str,
        depth: u32,
        limits: EditLimits,
    ) -> Result<Self> {
        Ok(Self {
            root: ArchiveNode::from_bytes(data, name, depth, limits)?,
            #[cfg(target_os = "linux")]
            destination: None,
        })
    }

    pub(crate) fn from_path(path: PathBuf, depth: u32, limits: EditLimits) -> Result<Self> {
        #[cfg(target_os = "linux")]
        {
            if path.symlink_metadata()?.is_dir() {
                let (root, directory) = linux::directory::open(&path, depth, limits)?;
                return Ok(Self {
                    root,
                    destination: Some(Publication::Directory(directory)),
                });
            }
            let (destination, bytes) = linux::Destination::open(&path, limits.max_input_bytes)?;
            let mut tx = Self::from_bytes(bytes, &path.to_string_lossy(), depth, limits)?;
            tx.destination = Some(Publication::File(destination));
            Ok(tx)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let name = path.to_string_lossy();
            if path.metadata()?.is_dir() {
                return Err(Error::edit(
                    EditErrorKind::UnsupportedPublication,
                    &name,
                    "directory transactions require Linux",
                ));
            }
            let mut file = std::fs::File::open(&path)?;
            let bytes = read_snapshot(&mut file, limits.max_input_bytes, &name)?;
            #[cfg(all(feature = "macintosh", target_os = "macos"))]
            check_native_fork(&path, &bytes, limits.max_input_bytes)?;
            Self::from_bytes(bytes, &name, depth, limits)
        }
    }

    /// Read a whole member, including staged replacements and nested edits.
    pub fn read(&self, path: &str) -> Result<Vec<u8>> {
        self.root.read(path)
    }

    /// Remove an existing member when the archive format allows deletion.
    ///
    /// Formats that [`add_directory`](Self::add_directory) supports also remove
    /// a folder that has a record of its own, once
    /// everything in it is deleted. Until then it fails with
    /// [`EditErrorKind::Conflict`]. With the `macintosh` feature it also does
    /// while an AppleDouble file (`._name`) describes the folder.
    pub fn delete(&mut self, path: &str) -> Result<()> {
        self.root.delete(path)
    }

    /// Add a whole file to the root archive.
    pub fn add(&mut self, path: &str, data: impl Into<Vec<u8>>) -> Result<()> {
        self.root.add(path, data)
    }

    /// Add an empty folder to the root archive. ZIP, TAR, cpio, xar, LHA, ARJ,
    /// ARC (ARC 6, ARC 7 and Spark), RAR, 7z, StuffIt, StuffIt X, CompactPro,
    /// FAT, ADF, HFS, HFS Plus and `DiskDoubler` archives support this;
    /// ZIP, TAR, cpio, xar and 7z give it mode 755, except 7z archives that store no attributes.
    ///
    /// `path` follows the rules of [`add`](Self::add) and has no final slash.
    /// Missing parents stay implied, except in StuffIt, StuffIt X, CompactPro,
    /// `DiskDoubler`, ARC, xar, FAT, ADF, HFS and HFS Plus, which store them.
    /// Files can be added below the folder in the same transaction. Fails with
    /// [`EditErrorKind::AlreadyExists`] if there is a file or a folder of this name, also one that only its
    /// members imply. Once those members are deleted, the folder can be added
    /// to keep it.
    pub fn add_directory(&mut self, path: &str) -> Result<()> {
        self.root.add_directory(path)
    }

    /// Replace an existing root member.
    pub fn replace(&mut self, path: &str, data: impl Into<Vec<u8>>) -> Result<()> {
        self.root.replace(path, data)
    }

    /// Add a file and store its attributes as the archive format does.
    ///
    /// Where the format has no field for Mac type, creator and Finder flags,
    /// they go to an AppleDouble file (`._name`, under `__MACOSX/` in ZIP), as
    /// macOS writes it. Fails without staging anything when an attribute
    /// cannot be stored.
    ///
    /// Add a resource fork as `<path>/..namedfork/rsrc` afterwards. Attributes
    /// belong to the file: a fork path takes none.
    pub fn add_with(
        &mut self,
        path: &str,
        data: impl Into<Vec<u8>>,
        attributes: &FileAttributes,
    ) -> Result<()> {
        self.root.add_with(path, data, attributes)
    }

    /// Replace an existing member's payload and change the given attributes.
    ///
    /// Clearing the read-only and system bits this way also lifts the
    /// protection they give a FAT file.
    pub fn replace_with(
        &mut self,
        path: &str,
        data: impl Into<Vec<u8>>,
        attributes: &FileAttributes,
    ) -> Result<()> {
        self.root.replace_with(path, data, attributes)
    }

    /// Change attributes of an existing or staged file and keep its data.
    /// Later calls for the same file add to or override earlier ones.
    pub fn set_attributes(&mut self, path: &str, attributes: &FileAttributes) -> Result<()> {
        self.root.set_attributes(path, attributes)
    }

    /// Enter a nested archive to stage edits in this transaction.
    pub fn container(&mut self, path: &str) -> Result<EditContainer<'_>> {
        self.root.container(path).map(|node| EditContainer { node })
    }

    /// Enter a sequence of archive members. An empty sequence selects the root.
    pub fn container_at(&mut self, path: &[impl AsRef<str>]) -> Result<EditContainer<'_>> {
        let mut node = &mut self.root;
        for name in path {
            node = node.container(name.as_ref())?;
        }
        Ok(EditContainer { node })
    }

    /// Reject sources without a byte representation before `commit_bytes` consumes the edits.
    #[doc(hidden)]
    pub fn check_byte_source(&self) -> Result<()> {
        #[cfg(target_os = "linux")]
        if matches!(self.destination, Some(Publication::Directory(_))) {
            return Err(Error::unsupported(
                "a directory has no single-file byte representation",
            ));
        }
        Ok(())
    }

    /// Return the complete edited archive in memory. Directory sources have no byte representation.
    pub fn commit_bytes(self) -> Result<Vec<u8>> {
        self.check_byte_source()?;
        self.root.into_bytes()
    }

    /// Atomically publish a file or flat directory on a Linux filesystem supporting
    /// linkable unnamed files. Directory publication also requires atomic directory exchange.
    /// A clean transaction preserves the original inode.
    ///
    /// Writers must coordinate with the advisory lock. For a single-file source, the caller
    /// controls parent-directory syncing. A directory transaction syncs the exchange before
    /// reclaiming the previous generation. Failures before publication return the transaction.
    /// A sync failure after exchange returns [`EditErrorKind::PublishedDurabilityUnknown`].
    pub fn commit(self) -> std::result::Result<(), CommitError> {
        #[cfg(target_os = "linux")]
        let result = match self.destination.as_ref() {
            Some(Publication::File(destination)) => destination.publish(&self.root),
            Some(Publication::Directory(directory)) => directory.publish(&self.root),
            None => Err(Error::edit(
                EditErrorKind::UnsupportedPublication,
                self.root.root_name(),
                "commit requires a filesystem source",
            )),
        };
        #[cfg(not(target_os = "linux"))]
        let result = Err(Error::edit(
            EditErrorKind::UnsupportedPublication,
            self.root.root_name(),
            "atomic archive publication requires Linux",
        ));
        self.commit_result(result)
    }

    fn commit_result(self, result: Result<()>) -> std::result::Result<(), CommitError> {
        result.map_err(|error| {
            let published = matches!(&error, Error::Edit(e) if e.kind == EditErrorKind::PublishedDurabilityUnknown);
            CommitError {
                error,
                transaction: (!published).then(|| Box::new(self)),
            }
        })
    }
}

/// A borrowed view of one nested archive. Its edits belong to the root transaction.
pub struct EditContainer<'a> {
    node: &'a mut ArchiveNode,
}

impl EditContainer<'_> {
    /// Read a whole member, including staged replacements and nested edits.
    pub fn read(&self, path: &str) -> Result<Vec<u8>> {
        self.node.read(path)
    }

    /// Remove an existing member when the archive format allows deletion.
    ///
    /// Formats that [`add_directory`](Self::add_directory) supports also remove
    /// a folder that has a record of its own, once
    /// everything in it is deleted. Until then it fails with
    /// [`EditErrorKind::Conflict`]. With the `macintosh` feature it also does
    /// while an AppleDouble file (`._name`) describes the folder.
    pub fn delete(&mut self, path: &str) -> Result<()> {
        self.node.delete(path)
    }

    /// Add a new member to this archive.
    pub fn add(&mut self, path: &str, data: impl Into<Vec<u8>>) -> Result<()> {
        self.node.add(path, data)
    }

    /// Add an empty folder to this archive. ZIP, TAR, cpio, xar, LHA, ARJ,
    /// ARC (ARC 6, ARC 7 and Spark), RAR, 7z, StuffIt, StuffIt X, CompactPro,
    /// FAT, ADF, HFS, HFS Plus and `DiskDoubler` archives support this;
    /// ZIP, TAR, cpio, xar and 7z give it mode 755, except 7z archives that store no attributes.
    ///
    /// `path` follows the rules of [`add`](Self::add) and has no final slash.
    /// Missing parents stay implied, except in StuffIt, StuffIt X, CompactPro,
    /// `DiskDoubler`, ARC, xar, FAT, ADF, HFS and HFS Plus, which store them.
    /// Files can be added below the folder in the same transaction. Fails with
    /// [`EditErrorKind::AlreadyExists`] if there is a file or a folder of this name, also one that only its
    /// members imply. Once those members are deleted, the folder can be added
    /// to keep it.
    pub fn add_directory(&mut self, path: &str) -> Result<()> {
        self.node.add_directory(path)
    }

    /// Replace the whole payload of an existing member.
    pub fn replace(&mut self, path: &str, data: impl Into<Vec<u8>>) -> Result<()> {
        self.node.replace(path, data)
    }

    /// Add a file and store its attributes as the archive format does.
    ///
    /// Where the format has no field for Mac type, creator and Finder flags,
    /// they go to an AppleDouble file (`._name`, under `__MACOSX/` in ZIP), as
    /// macOS writes it. Fails without staging anything when an attribute
    /// cannot be stored.
    ///
    /// Add a resource fork as `<path>/..namedfork/rsrc` afterwards. Attributes
    /// belong to the file: a fork path takes none.
    pub fn add_with(
        &mut self,
        path: &str,
        data: impl Into<Vec<u8>>,
        attributes: &FileAttributes,
    ) -> Result<()> {
        self.node.add_with(path, data, attributes)
    }

    /// Replace an existing member's payload and change the given attributes.
    ///
    /// Clearing the read-only and system bits this way also lifts the
    /// protection they give a FAT file.
    pub fn replace_with(
        &mut self,
        path: &str,
        data: impl Into<Vec<u8>>,
        attributes: &FileAttributes,
    ) -> Result<()> {
        self.node.replace_with(path, data, attributes)
    }

    /// Change attributes of an existing or staged file and keep its data.
    /// Later calls for the same file add to or override earlier ones.
    pub fn set_attributes(&mut self, path: &str, attributes: &FileAttributes) -> Result<()> {
        self.node.set_attributes(path, attributes)
    }

    /// Enter a child archive using its path within this archive.
    pub fn container(&mut self, path: &str) -> Result<EditContainer<'_>> {
        self.node.container(path).map(|node| EditContainer { node })
    }
}

/// A publication or durability failure. Unpublished edits can be recovered.
pub struct CommitError {
    error: Error,
    transaction: Option<Box<EditTransaction>>,
}

impl CommitError {
    /// Inspect the cause of the failure.
    pub fn error(&self) -> &Error {
        &self.error
    }
    /// Recover the cause and, if publication did not occur, the staged transaction.
    /// A published directory with unconfirmed durability has no retryable transaction.
    pub fn into_parts(self) -> (Error, Option<EditTransaction>) {
        (self.error, self.transaction.map(|tx| *tx))
    }
}

impl std::fmt::Debug for CommitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CommitError")
            .field("error", &self.error)
            .finish_non_exhaustive()
    }
}

impl std::fmt::Display for CommitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.error, f)
    }
}

impl std::error::Error for CommitError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.error)
    }
}

impl From<CommitError> for Error {
    fn from(error: CommitError) -> Self {
        error.error
    }
}

// A self-expanding file is an application, whose data fork holds an archive.
#[cfg(all(feature = "macintosh", target_os = "macos"))]
fn check_native_fork(path: &std::path::Path, data: &[u8], limit: u64) -> Result<()> {
    use crate::formats::macintosh::diskdoubler;
    if !diskdoubler::is_diskdoubler_file(data) {
        return Ok(());
    }
    let path = path.join("..namedfork/rsrc");
    // File systems without forks have no such path.
    let Ok(mut file) = std::fs::File::open(&path) else {
        return Ok(());
    };
    let fork = read_snapshot(&mut file, limit, &path.to_string_lossy())?;
    if diskdoubler::edit::has_program(&fork) {
        return Err(diskdoubler::edit::self_expanding());
    }
    Ok(())
}

fn read_snapshot(file: &mut std::fs::File, limit: u64, name: &str) -> Result<Vec<u8>> {
    use std::io::Read;

    let too_large = || {
        Error::edit(
            EditErrorKind::ResourceLimit,
            name,
            "archive exceeds the input byte limit",
        )
    };
    if file.metadata()?.len() > limit {
        return Err(too_large());
    }
    let mut bytes = Vec::new();
    file.take(limit.saturating_add(1)).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(too_large());
    }
    Ok(bytes)
}
