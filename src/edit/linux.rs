use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};
use std::fs::{File, Metadata};
use std::io::{self, BufWriter, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt, fchown};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rustix::fs::{self, AtFlags, FlockOperation, Mode, OFlags};
use rustix::io::Errno;
use xattr::FileExt;

use super::{ArchiveNode, read_snapshot};
use crate::{EditErrorKind, Error, Result};

#[derive(PartialEq, Eq)]
struct FileVersion {
    size: u64,
    mtime: (i64, i64),
    ctime: (i64, i64),
}

impl From<&Metadata> for FileVersion {
    fn from(m: &Metadata) -> Self {
        Self {
            size: m.len(),
            mtime: (m.mtime(), m.mtime_nsec()),
            ctime: (m.ctime(), m.ctime_nsec()),
        }
    }
}

pub(super) mod directory;
pub(super) enum Publication {
    File(Destination),
    Directory(directory::Directory),
}

pub(super) struct Destination {
    opener_pid: u32,
    dir: Arc<File>,
    path: PathBuf,
    source: File,
    version: FileVersion,
}

impl Drop for Destination {
    fn drop(&mut self) {
        // A child between fork and exec can still hold a copy of the descriptor.
        if self.opener_pid == std::process::id() {
            let _ = fs::flock(&self.source, FlockOperation::Unlock);
        }
    }
}

impl Destination {
    pub(super) fn open(path: &Path, max_input_bytes: u64) -> Result<(Self, Vec<u8>)> {
        let name = path
            .file_name()
            .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let dir = Arc::new(File::open(parent)?);
        let mut source = File::from(
            fs::openat(
                &dir,
                name,
                OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(io::Error::from)?,
        );
        let original = source.metadata()?;
        if !original.is_file() {
            return Err(io::Error::from(io::ErrorKind::InvalidInput).into());
        }
        fs::flock(&source, FlockOperation::NonBlockingLockExclusive).map_err(io::Error::from)?;
        let version = FileVersion::from(&source.metadata()?);
        let bytes = read_snapshot(&mut source, max_input_bytes, &path.to_string_lossy())?;
        let destination = Self {
            opener_pid: std::process::id(),
            dir,
            path: path.to_owned(),
            source,
            version,
        };
        destination.verify_current()?;
        Ok((destination, bytes))
    }

    fn verify_opener(&self) -> Result<()> {
        if self.opener_pid != std::process::id() {
            return Err(Error::edit(
                EditErrorKind::UnsupportedPublication,
                &self.path.to_string_lossy(),
                "only the process that opened the transaction can publish it",
            ));
        }
        Ok(())
    }

    pub(super) fn publish(&self, root: &ArchiveNode) -> Result<()> {
        self.verify_opener()?;
        if !root.changed() {
            return Ok(());
        }
        let file = File::from(
            fs::openat(
                &self.dir,
                ".",
                OFlags::TMPFILE | OFlags::RDWR | OFlags::CLOEXEC,
                Mode::RUSR | Mode::WUSR,
            )
            .map_err(|e| self.tmpfile_error(e))?,
        );
        let mut out = BufWriter::new(&file);
        root.write(&mut out)?;
        out.flush()?;
        self.preserve_access(&file).map_err(|error| match error {
            Error::Io(cause)
                if matches!(
                    cause.kind(),
                    io::ErrorKind::PermissionDenied | io::ErrorKind::Unsupported
                ) =>
            {
                self.unsupported_metadata(format!(
                    "cannot reproduce source access controls: {cause}"
                ))
            }
            error => error,
        })?;
        file.sync_all()?;
        self.verify_current()?;
        self.publish_file(&file)?;
        Ok(())
    }

    fn name(&self) -> &OsStr {
        self.path.file_name().expect("validated archive filename")
    }

    fn verify_current(&self) -> Result<()> {
        let changed = || {
            Error::edit(
                EditErrorKind::SourceChanged,
                self.path.to_string_lossy().as_ref(),
                "source changed during edit",
            )
        };
        let original = self.source.metadata()?;
        let current = match fs::statat(&self.dir, self.name(), AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) => stat,
            Err(Errno::NOENT) => return Err(changed()),
            Err(err) => return Err(io::Error::from(err).into()),
        };
        if current.st_ino != original.ino()
            || current.st_dev != original.dev()
            || self.version != FileVersion::from(&original)
        {
            return Err(changed());
        }
        Ok(())
    }

    fn unsupported_metadata(&self, message: impl Into<String>) -> Error {
        Error::edit(
            EditErrorKind::UnsupportedMetadata,
            self.path.to_string_lossy().as_ref(),
            message.into(),
        )
    }

    fn tmpfile_error(&self, error: Errno) -> Error {
        match error {
            Errno::OPNOTSUPP | Errno::ISDIR | Errno::INVAL => self.unsupported_publication(
                "filesystem does not support linkable unnamed staging files",
            ),
            other => io::Error::from(other).into(),
        }
    }

    fn unsupported_publication(&self, message: &str) -> Error {
        Error::edit(
            EditErrorKind::UnsupportedPublication,
            self.path.to_string_lossy().as_ref(),
            message,
        )
    }

    fn preserve_access(&self, file: &File) -> Result<()> {
        let original = self.source.metadata()?;
        if original.mode() & 0o7000 != 0 {
            return Err(
                self.unsupported_metadata("cannot carry special mode bits onto edited content")
            );
        }
        let attrs = fs::statx(
            &self.source,
            "",
            AtFlags::EMPTY_PATH,
            fs::StatxFlags::BASIC_STATS,
        )
        .map_err(io::Error::from)?;
        if attrs.stx_attributes.intersects(
            fs::StatxAttributes::VERITY
                | fs::StatxAttributes::IMMUTABLE
                | fs::StatxAttributes::APPEND,
        ) {
            return Err(self.unsupported_metadata("source has integrity or write-protection flags"));
        }
        let staged = file.metadata()?;
        if staged.uid() != original.uid() || staged.gid() != original.gid() {
            fchown(file, Some(original.uid()), Some(original.gid()))?;
        }
        file.set_permissions(std::fs::Permissions::from_mode(original.mode() & 0o777))?;

        let names = attribute_names(&self.source)?;
        for name in attribute_names(file)?.difference(&names) {
            // The parent directory can supply a new ACL even if the source has none.
            if name.as_bytes() == b"system.posix_acl_access"
                || name.as_bytes().starts_with(b"user.")
            {
                file.remove_xattr(name)?;
            } else {
                return Err(self.unsupported_metadata(format!(
                    "staging file inherited extra attribute {name:?}"
                )));
            }
        }
        for name in &names {
            if !copyable_attribute(name) {
                return Err(self.unsupported_metadata(format!(
                    "cannot carry attribute {name:?} onto edited content"
                )));
            }
            let value = self
                .source
                .get_xattr(name)?
                .ok_or_else(|| io::Error::other("source attribute disappeared"))?;
            if file.get_xattr(name)?.as_deref() != Some(value.as_slice()) {
                file.set_xattr(name, &value)?;
            }
            if file.get_xattr(name)?.as_deref() != Some(value.as_slice()) {
                return Err(
                    self.unsupported_metadata(format!("staging file could not preserve {name:?}"))
                );
            }
        }
        let staged = file.metadata()?;
        if (staged.uid(), staged.gid(), staged.mode())
            != (original.uid(), original.gid(), original.mode())
            || attribute_names(file)? != names
        {
            return Err(
                self.unsupported_metadata("staging file access controls differ from the source")
            );
        }
        Ok(())
    }

    fn publish_file(&self, file: &File) -> io::Result<()> {
        let mut random = File::open("/dev/urandom")?;
        loop {
            let mut nonce = [0; 16];
            random.read_exact(&mut nonce)?;
            let stage = format!(".unretro-{:032x}.tmp", u128::from_ne_bytes(nonce));
            let linked =
                fs::linkat(file, "", &self.dir, &stage, AtFlags::EMPTY_PATH).or_else(|error| {
                    if !matches!(error, Errno::PERM | Errno::NOENT) {
                        return Err(error);
                    }
                    // Older kernels require CAP_DAC_READ_SEARCH for AT_EMPTY_PATH.
                    let fd_path = format!("/proc/self/fd/{}", file.as_raw_fd());
                    fs::linkat(fs::CWD, fd_path, &self.dir, &stage, AtFlags::SYMLINK_FOLLOW)
                });
            if linked == Err(Errno::EXIST) {
                continue;
            }
            linked?;
            if let Err(error) = fs::renameat(&self.dir, &stage, &self.dir, self.name()) {
                let _ = fs::unlinkat(&self.dir, &stage, AtFlags::empty());
                return Err(error.into());
            }
            return Ok(());
        }
    }
}

fn attribute_names(file: &File) -> io::Result<BTreeSet<OsString>> {
    Ok(file.list_xattr()?.collect())
}

fn copyable_attribute(name: &OsStr) -> bool {
    let bytes = name.as_bytes();
    bytes == b"system.posix_acl_access"
        || bytes == b"security.selinux"
        || bytes == b"security.SMACK64"
        || bytes.starts_with(b"user.")
}
