use super::{Destination, FileVersion, attribute_names};
use crate::{
    EditErrorKind, Error, Result,
    edit::{
        ArchiveEditor, EditLimits, MemberData, MemberName, Payload,
        attributes::{FileAttributes, unsupported},
        budget::{Budget, limit_error},
        container::ArchiveNode,
        error::ArchivePath,
    },
};
use rustix::{
    fs::{self, AtFlags, Mode, OFlags},
    io::Errno,
};
use std::{
    collections::BTreeMap,
    fs::{File, FileTimes},
    io::{self, Read, Write},
    ops::Range,
    os::{
        fd::AsRawFd,
        unix::fs::{MetadataExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    sync::Arc,
};

struct Members(Vec<(String, Range<usize>)>);
impl ArchiveEditor for Members {
    fn members(&self) -> Box<dyn Iterator<Item = MemberName<'_>> + '_> {
        Box::new(self.0.iter().map(|(name, _)| MemberName {
            path: name,
            alternate: None,
            directory: false,
            lossless: true,
        }))
    }
    #[cfg(feature = "macintosh")]
    fn exact_names(&self) -> bool {
        true
    }
    fn validate_add(&self, name: &str) -> Result<()> {
        flat_name(name)
    }
    fn check_attributes(
        &self,
        _: &[u8],
        _: Option<usize>,
        attributes: &FileAttributes,
    ) -> Result<FileAttributes> {
        if attributes.modified.is_some()
            || attributes.mode.is_some()
            || attributes.dos_attributes.is_some()
        {
            return Err(unsupported(
                "set times and permissions of a directory's files through the filesystem",
            ));
        }
        Ok(attributes.clone())
    }
    fn can_delete(&self, _: usize) -> Result<()> {
        Ok(())
    }
    fn can_replace(&self, _: usize) -> Result<()> {
        Ok(())
    }
    fn member(&self, _: &[u8], index: usize, _: u64) -> Result<MemberData> {
        Ok(MemberData::Range(self.0[index].1.clone()))
    }
    fn write(
        &self,
        _: &[u8],
        _: &BTreeMap<usize, Payload<'_>>,
        _: &[(String, Vec<u8>)],
        _deleted: &std::collections::BTreeSet<usize>,
        _: &mut dyn Write,
    ) -> Result<()> {
        Err(Error::unsupported(
            "a directory has no single-file byte representation",
        ))
    }
}
fn flat_name(name: &str) -> Result<()> {
    if name.is_empty()
        || name.contains('/')
        || matches!(name, "." | "..")
        || crate::sanitize_path_component(name) != name
    {
        return Err(Error::edit(
            EditErrorKind::InvalidPath,
            name,
            "expected a flat, lossless file name",
        ));
    }
    Ok(())
}

pub(in crate::edit) struct Directory {
    root: Destination,
    files: Vec<Destination>,
}
pub(in crate::edit) fn open(
    path: &Path,
    depth: u32,
    limits: EditLimits,
) -> Result<(ArchiveNode, Directory)> {
    if depth == 0 {
        return Err(Error::MaxDepthExceeded);
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .canonicalize()?;
    let name = path.file_name().ok_or_else(|| {
        Error::unsupported("directory edit requires a named child of a trusted parent")
    })?;
    let path = parent.join(name);
    let dir = Arc::new(File::open(&parent)?);
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
    let source = File::from(
        fs::openat(&dir, name, flags | OFlags::DIRECTORY, Mode::empty())
            .map_err(io::Error::from)?,
    );
    fs::flock(&source, fs::FlockOperation::NonBlockingLockExclusive).map_err(io::Error::from)?;
    let root = Destination {
        opener_pid: std::process::id(),
        dir,
        path: path.clone(),
        version: FileVersion::from(&source.metadata()?),
        source,
    };
    let root_mount = mount_id(&root.source)?;
    if root_mount != mount_id(&root.dir)? {
        return Err(Error::unsupported("cannot exchange a mounted directory"));
    }
    let mut budget = Budget::new(limits);
    let location = ArchivePath::new(&path.to_string_lossy());
    let at_member = |err: Error, name: &str| match err {
        Error::Edit(_) => location.error(err, name, EditErrorKind::InvalidArchive),
        err => err,
    };
    budget
        .charge(0, location.name().len(), 0)
        .map_err(|err| location.at_archive(err))?;
    let mut members = Vec::new();
    let mut files = Vec::new();
    let mut snapshot = Vec::new();
    let member_parent = Arc::new(root.source.try_clone()?);
    for entry in std::fs::read_dir(fd_path(&root.source))? {
        let entry = entry?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| Error::unsupported("non-UTF-8 directory member"))?;
        flat_name(&name).map_err(|err| at_member(err, &name))?;
        if !entry.file_type()?.is_file() {
            return Err(Error::unsupported(
                "directory transactions require regular-file children",
            ));
        }
        budget
            .charge(1, name.len(), 0)
            .map_err(|err| at_member(err, &name))?;
        let file = File::from(
            fs::openat(&root.source, name.as_str(), flags, Mode::empty())
                .map_err(io::Error::from)?,
        );
        let info = file.metadata()?;
        if !info.is_file() || info.nlink() != 1 || mount_id(&file)? != root_mount {
            return Err(Error::unsupported(
                "hard-linked or mounted directory member",
            ));
        }
        fs::flock(&file, fs::FlockOperation::NonBlockingLockExclusive).map_err(io::Error::from)?;
        let start = snapshot.len();
        let left = limits.max_input_bytes - start as u64;
        if info.len() > left {
            return Err(at_member(limit_error("directory input"), &name));
        }
        (&file)
            .take(info.len().saturating_add(1))
            .read_to_end(&mut snapshot)?;
        if (snapshot.len() - start) as u64 != info.len() {
            let err = Error::edit(EditErrorKind::SourceChanged, &name, "member size changed");
            return Err(at_member(err, &name));
        }
        let dest = Destination {
            opener_pid: root.opener_pid,
            dir: Arc::clone(&member_parent),
            path: path.join(&name),
            source: file,
            version: FileVersion::from(&info),
        };
        dest.verify_current()?;
        files.push(dest);
        members.push((name, start..snapshot.len()));
    }
    root.verify_current()?;
    let len = snapshot.len();
    let node = ArchiveNode::with_backend(
        Arc::new(snapshot),
        0..len,
        location,
        depth,
        budget,
        Box::new(Members(members)),
    );
    Ok((node, Directory { root, files }))
}
// Device numbers do not distinguish same-filesystem bind mounts. fdinfo
// provides mount IDs even on kernels predating STATX_MNT_ID.
fn mount_id(file: &File) -> Result<u64> {
    let flag = fs::StatxFlags::MNT_ID;
    if let Ok(stat) = fs::statx(file, "", AtFlags::EMPTY_PATH, flag) {
        if stat.stx_mask & flag.bits() != 0 {
            return Ok(stat.stx_mnt_id);
        }
    }
    let info = std::fs::read_to_string(format!("/proc/self/fdinfo/{}", file.as_raw_fd()))?;
    info.lines()
        .find_map(|line| line.strip_prefix("mnt_id:"))
        .and_then(|value| value.trim().parse().ok())
        .ok_or_else(|| Error::unsupported("cannot verify directory member mount identity"))
}

fn fd_path(file: &File) -> PathBuf {
    format!("/proc/self/fd/{}", file.as_raw_fd()).into()
}

fn create_stage(parent: &Path) -> io::Result<tempfile::TempDir> {
    tempfile::Builder::new()
        .prefix(".unretro-dir-")
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in(parent)
}

impl Directory {
    // EINVAL is how a filesystem rejects a renameat2 flag; ENOSYS is a pre-renameat2 kernel.
    fn exchange_error(&self, error: Errno) -> Error {
        match error {
            Errno::INVAL | Errno::NOSYS | Errno::OPNOTSUPP => self
                .root
                .unsupported_publication("filesystem does not support atomic directory exchange"),
            other => io::Error::from(other).into(),
        }
    }

    fn exchange(&self, stage_parent: &File, dir: &File) -> Result<()> {
        self.root.preserve_access(dir)?;
        dir.sync_all()?;
        self.root.verify_current()?;
        for file in &self.files {
            file.verify_current()?;
        }
        fs::renameat_with(
            stage_parent,
            "set",
            &self.root.dir,
            self.root.name(),
            fs::RenameFlags::EXCHANGE,
        )
        .map_err(|e| self.exchange_error(e))
    }

    pub(in crate::edit) fn publish(&self, node: &ArchiveNode) -> Result<()> {
        self.publish_with_sync(node, File::sync_all)
    }

    fn publish_with_sync(
        &self,
        node: &ArchiveNode,
        mut sync_parent: impl FnMut(&File) -> io::Result<()>,
    ) -> Result<()> {
        self.root.verify_opener()?;
        if !node.changed() {
            return Ok(());
        }
        let parent = fd_path(&self.root.dir);
        let stage = create_stage(&parent)?;
        // Keep the generation inaccessible while its final ownership and ACL are restored.
        let stage_parent = File::open(stage.path())?;
        fs::mkdirat(&stage_parent, "set", Mode::RWXU).map_err(io::Error::from)?;
        let dir = File::from(
            fs::openat(
                &stage_parent,
                "set",
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC | OFlags::NOFOLLOW,
                Mode::empty(),
            )
            .map_err(io::Error::from)?,
        );
        // Directory ACL inheritance affects new entries. Only publish when the source
        // has reproducible access controls and no default ACL.
        if attribute_names(&self.root.source)?
            .contains(std::ffi::OsStr::new("system.posix_acl_default"))
        {
            return Err(self
                .root
                .unsupported_metadata("directory has a default ACL"));
        }
        node.write_directory(|name, index, payload, changed| {
            let file = File::from(
                fs::openat(
                    &dir,
                    ".",
                    OFlags::TMPFILE | OFlags::RDWR | OFlags::CLOEXEC,
                    Mode::RUSR | Mode::WUSR,
                )
                .map_err(|e| self.root.tmpfile_error(e))?,
            );
            payload.write_to(&mut &file)?;
            if let Some(i) = index {
                let source = &self.files[i];
                source.preserve_access(&file)?;
                if !changed {
                    let m = source.source.metadata()?;
                    file.set_times(
                        FileTimes::new()
                            .set_modified(m.modified()?)
                            .set_accessed(m.accessed()?),
                    )?;
                }
            } else {
                if !attribute_names(&file)?.is_empty() {
                    return Err(self
                        .root
                        .unsupported_metadata("new file inherited unsupported metadata"));
                }
                file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
            }
            file.sync_all()?;
            fs::linkat(&file, "", &dir, name, AtFlags::EMPTY_PATH)
                .or_else(|err| {
                    if matches!(err, Errno::PERM | Errno::NOENT) {
                        fs::linkat(fs::CWD, fd_path(&file), &dir, name, AtFlags::SYMLINK_FOLLOW)
                    } else {
                        Err(err)
                    }
                })
                .map_err(io::Error::from)?;
            Ok(())
        })?;
        self.exchange(&stage_parent, &dir).inspect_err(|_| {
            // Removing the stage needs write access, which the source mode may deny.
            let _ = dir.set_permissions(std::fs::Permissions::from_mode(0o700));
        })?;
        // The exchange is visible. Retain the old generation if directory sync fails:
        // deleting it before the exchange is durable could expose a partial old tree.
        let obsolete = stage.keep();
        let destination = sync_parent(&self.root.dir);
        let staging = sync_parent(&stage_parent);
        destination
            .and(staging)
            .map_err(|err| Error::published_sync_failure(&self.root.path, err))?;
        for member in &self.files {
            if member.verify_current().is_ok() {
                let _ = fs::unlinkat(&self.root.source, member.name(), AtFlags::empty());
            }
        }
        let _ = fs::unlinkat(&stage_parent, "set", AtFlags::REMOVEDIR);
        let _ = std::fs::remove_dir(obsolete);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directory_sync_failure_after_exchange_retains_old_generation_and_consumes_transaction() {
        use crate::edit::Publication;
        use std::error::Error as _;

        for failures in [[true, false], [false, true], [true, true]] {
            let parent = tempfile::tempdir().unwrap();
            let path = parent.path().join("release");
            std::fs::create_dir(&path).unwrap();
            std::fs::write(path.join("member"), b"old").unwrap();
            let mut tx = crate::Loader::from_path(&path).edit().unwrap();
            tx.replace("member", b"new").unwrap();
            let Some(Publication::Directory(directory)) = &tx.destination else {
                unreachable!()
            };
            let mut parents = Vec::new();
            let result = directory.publish_with_sync(&tx.root, |file| {
                let fail = failures[parents.len()];
                parents.push(file.metadata()?.ino());
                if fail {
                    Err(io::Error::from_raw_os_error(libc::EIO))
                } else {
                    file.sync_all()
                }
            });
            let (error, retry) = tx.commit_result(result).unwrap_err().into_parts();
            assert!(retry.is_none());
            let Error::Edit(error) = error else {
                panic!("expected edit error")
            };
            assert_eq!(error.kind, EditErrorKind::PublishedDurabilityUnknown);
            assert_eq!(error.path, path.to_string_lossy());
            assert!(
                matches!(error.source().unwrap().downcast_ref::<Error>(), Some(Error::Io(io)) if io.raw_os_error() == Some(libc::EIO))
            );
            assert_eq!(std::fs::read(path.join("member")).unwrap(), b"new");
            let stage = std::fs::read_dir(parent.path())
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .find(|p| p != &path)
                .unwrap();
            assert_eq!(
                parents,
                [
                    parent.path().metadata().unwrap().ino(),
                    stage.metadata().unwrap().ino()
                ]
            );
            assert_eq!(std::fs::read(stage.join("set/member")).unwrap(), b"old");
        }
    }

    #[test]
    fn dropping_transaction_releases_locks_with_an_inherited_descriptor() {
        let parent = tempfile::tempdir().unwrap();
        let path = parent.path().join("set");
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join("part"), b"member").unwrap();
        let (_, original) = open(&path, 2, EditLimits::default()).unwrap();
        // Fork duplicates the open file descriptions just like try_clone.
        let _inherited_root = original.root.source.try_clone().unwrap();
        let _inherited_member = original.files[0].source.try_clone().unwrap();
        drop(original);
        open(&path, 2, EditLimits::default()).unwrap();
    }

    #[test]
    fn inherited_transaction_cannot_publish_or_unlock_its_openers_generation() {
        let parent = tempfile::tempdir().unwrap();
        let path = parent.path().join("set");
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join("member"), b"old").unwrap();
        let (mut node, mut inherited) = open(&path, 2, EditLimits::default()).unwrap();
        let dir_lock = inherited.root.source.try_clone().unwrap();
        let file_lock = inherited.files[0].source.try_clone().unwrap();
        // Model the child's copies of the shared open file descriptions.
        inherited.root.opener_pid = 0;
        inherited.files[0].opener_pid = 0;
        assert!(inherited.files[0].publish(&node).is_err());
        node.replace("member", b"new").unwrap();
        assert!(inherited.publish(&node).is_err());
        drop(inherited);
        for p in [&path, &path.join("member")] {
            let other = File::open(p).unwrap();
            assert_eq!(
                fs::flock(other, fs::FlockOperation::NonBlockingLockExclusive),
                Err(rustix::io::Errno::AGAIN)
            );
        }
        assert_eq!(std::fs::read(path.join("member")).unwrap(), b"old");
        drop((dir_lock, file_lock));
        open(&path, 2, EditLimits::default()).unwrap();
    }

    #[test]
    fn missing_filesystem_features_are_unsupported_publication() {
        let parent = tempfile::tempdir().unwrap();
        let path = parent.path().join("set");
        std::fs::create_dir(&path).unwrap();
        let (_, directory) = open(&path, 2, EditLimits::default()).unwrap();
        let unsupported = |error| matches!(error, Error::Edit(e) if e.kind == EditErrorKind::UnsupportedPublication);
        for errno in [Errno::OPNOTSUPP, Errno::ISDIR, Errno::INVAL] {
            assert!(unsupported(directory.root.tmpfile_error(errno)));
        }
        for errno in [Errno::INVAL, Errno::NOSYS, Errno::OPNOTSUPP] {
            assert!(unsupported(directory.exchange_error(errno)));
        }
        for errno in [Errno::ACCESS, Errno::NOSPC, Errno::XDEV, Errno::BUSY] {
            for error in [
                directory.root.tmpfile_error(errno),
                directory.exchange_error(errno),
            ] {
                assert!(
                    matches!(error, Error::Io(e) if e.raw_os_error() == Some(errno.raw_os_error()))
                );
            }
        }
    }

    #[test]
    fn staged_generation_is_private_while_populated() {
        let parent = tempfile::tempdir().unwrap();
        let stage = create_stage(parent.path()).unwrap();
        assert_eq!(stage.path().metadata().unwrap().mode() & 0o077, 0);
    }
}
