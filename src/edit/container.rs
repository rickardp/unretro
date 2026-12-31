use super::attributes::{self, AttributeEdits, FileAttributes, unsupported};
#[cfg(feature = "macintosh")]
use super::companions::{Companions, Member};
use super::{
    MemberName,
    namespace::{Namespace, canonical, safe},
};
use super::{
    Payload,
    budget::{Budget, EditLimits, limit_error},
};
use crate::{ContainerFormat, EditErrorKind, Error, Result, detect_format};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io::{self, Seek, Write};
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
#[cfg(feature = "macintosh")]
use std::sync::OnceLock;

pub(crate) enum MemberData {
    #[cfg(any(
        target_os = "linux",
        feature = "common",
        feature = "game",
        feature = "amiga",
        feature = "dos",
        feature = "macintosh",
        feature = "next",
        feature = "beos",
        feature = "lisa"
    ))]
    Range(Range<usize>),
    #[cfg(any(
        feature = "common",
        feature = "xz",
        feature = "game",
        feature = "amiga",
        feature = "dos",
        feature = "macintosh",
        feature = "next",
        feature = "lisa"
    ))]
    Owned(Vec<u8>),
}

pub(crate) trait ArchiveEditor: Send + Sync {
    fn members(&self) -> Box<dyn Iterator<Item = MemberName<'_>> + '_>;
    fn has_resource_forks(&self) -> bool {
        false
    }
    fn key(&self, name: &str) -> String {
        name.to_owned()
    }
    fn validate_add(&self, path: &str) -> Result<()>;
    fn allows_fork_add(&self) -> bool {
        false
    }
    // Whether a resource fork can only be added along with its data fork.
    fn fork_needs_owner(&self) -> bool {
        true
    }
    fn can_set_attributes(&self, index: usize) -> Result<()> {
        self.can_replace(index)
    }
    /// Whether clearing read-only and system lifts the refusal of `can_replace`.
    fn can_unlock(&self, _index: usize) -> bool {
        false
    }
    /// Validate the attributes this format stores itself, for an existing
    /// member or a new one, and return the others. For a new member these are
    /// all that it is staged with so far.
    fn check_attributes(
        &self,
        _bytes: &[u8],
        _index: Option<usize>,
        attributes: &FileAttributes,
    ) -> Result<FileAttributes> {
        Ok(attributes.clone())
    }
    /// Patch attributes accepted by `check_attributes` into an archive that
    /// this editor wrote.
    fn set_attributes(
        &self,
        archive: Vec<u8>,
        edits: AttributeEdits,
        _budget: &mut Budget,
    ) -> Result<Vec<u8>> {
        edits.finish()?;
        Ok(archive)
    }
    /// Where macOS keeps the AppleDouble file of a member.
    #[cfg(feature = "macintosh")]
    fn sidecar_path(&self, path: &str) -> String {
        crate::formats::macintosh::apple_double::sidecar_path(path)
    }
    /// Whether readers tell names apart that differ only in case.
    #[cfg(feature = "macintosh")]
    fn exact_names(&self) -> bool {
        false
    }
    fn validate_add_data(&self, _path: &str, _data: &[u8]) -> Result<()> {
        Ok(())
    }
    /// Whether `write` takes a new empty folder, which it gets as an addition
    /// without data whose name ends in `/`.
    fn validate_add_directory(&self, path: &str) -> Result<()> {
        Err(Error::edit(
            EditErrorKind::UnsupportedMember,
            path,
            "this container does not support adding folders",
        ))
    }
    /// The transaction has staged and counted this new folder.
    fn directory_staged(&mut self, _path: &str) {}
    /// Whether `write` can leave out this folder record.
    fn can_delete_directory(&self, _index: usize) -> Result<()> {
        Err(Error::edit(
            EditErrorKind::UnsupportedMember,
            "",
            "member is a directory",
        ))
    }
    fn can_delete(&self, _index: usize) -> Result<()> {
        Err(Error::unsupported(
            "this container does not support removing members",
        ))
    }
    fn delete_covers(&self, _index: usize) -> Option<usize> {
        None
    }
    fn validate_data(&self, index: usize, bytes: &[u8]) -> Result<()> {
        self.validate_size(index, bytes.len())
    }
    fn can_replace(&self, index: usize) -> Result<()>;
    fn can_enter(&self, index: usize) -> Result<()> {
        self.can_replace(index)
    }
    fn validate_size(&self, _index: usize, _size: usize) -> Result<()> {
        Ok(())
    }
    fn member(&self, bytes: &[u8], index: usize, decoded_left: u64) -> Result<MemberData>;
    fn write(
        &self,
        bytes: &[u8],
        changes: &BTreeMap<usize, Payload<'_>>,
        additions: &[(String, Vec<u8>)],
        deleted: &std::collections::BTreeSet<usize>,
        out: &mut dyn Write,
    ) -> Result<()>;

    /// Whether `write_patched` replaces `write` and `set_attributes`.
    fn patches_while_writing(&self) -> bool {
        false
    }
    /// Write all changes along with attributes accepted by `check_attributes`.
    fn write_patched(
        &self,
        _bytes: &[u8],
        _changes: &BTreeMap<usize, Payload<'_>>,
        _additions: &[(String, Vec<u8>)],
        _deleted: &std::collections::BTreeSet<usize>,
        edits: AttributeEdits,
        _out: &mut dyn Write,
    ) -> Result<()> {
        edits.finish()
    }

    fn write_limited(
        &self,
        bytes: &[u8],
        changes: &BTreeMap<usize, Payload<'_>>,
        additions: &[(String, Vec<u8>)],
        deleted: &std::collections::BTreeSet<usize>,
        _output_left: u64,
        out: &mut dyn Write,
    ) -> Result<()> {
        self.write(bytes, changes, additions, deleted, out)
    }
}

enum Edit {
    File(Vec<u8>),
    Container(Box<ArchiveNode>),
}

pub(super) struct ArchiveNode {
    location: Arc<super::error::ArchivePath>,
    source: Arc<Vec<u8>>,
    range: Range<usize>,
    backend: Box<dyn ArchiveEditor>,
    namespace: Namespace,
    // A CUE child is entered through the sheet but serializes into its sibling BIN.
    output_member: Option<usize>,
    cue_owners: BTreeMap<usize, usize>,
    changes: BTreeMap<usize, Edit>,
    deleted: std::collections::BTreeSet<usize>,
    covered: std::collections::BTreeSet<usize>,
    additions: Vec<(String, Vec<u8>)>,
    // By storage key. Empty when an AppleDouble file holds them all.
    attributes: BTreeMap<String, FileAttributes>,
    // By stored name; built when first needed.
    #[cfg(feature = "macintosh")]
    companions: OnceLock<Companions>,
    // Whether `source` already differs from what the parent stores.
    staged: bool,
    depth: u32,
    budget: Budget,
}

impl ArchiveNode {
    pub(super) fn root_name(&self) -> &str {
        self.location.name()
    }

    pub(super) fn from_bytes(
        bytes: Vec<u8>,
        name: &str,
        depth: u32,
        limits: EditLimits,
    ) -> Result<Self> {
        let len = bytes.len();
        if len as u64 > limits.max_input_bytes {
            return Err(Error::edit(
                EditErrorKind::ResourceLimit,
                name,
                "archive exceeds the input byte limit",
            ));
        }
        let bytes = if bytes.capacity() as u64 > limits.max_input_bytes {
            bytes.into_boxed_slice().into_vec()
        } else {
            bytes
        };
        let mut budget = Budget::new(limits);
        budget.charge(0, name.len(), 0).map_err(|_| {
            Error::edit(
                EditErrorKind::ResourceLimit,
                name,
                "archive name exceeds name budget",
            )
        })?;
        let location = super::error::ArchivePath::new(name);
        Self::open(Arc::new(bytes), 0..len, location.clone(), depth, budget)
            .map_err(|err| location.at_archive(err))
    }

    fn open(
        source: Arc<Vec<u8>>,
        range: Range<usize>,
        location: Arc<super::error::ArchivePath>,
        depth: u32,
        mut budget: Budget,
    ) -> Result<Self> {
        if depth == 0 {
            return Err(Error::MaxDepthExceeded);
        }
        let name = location.name();
        let bytes = &source[range.clone()];
        let backend: Box<dyn ArchiveEditor> = match detect_format(name, Some(bytes)) {
            #[cfg(feature = "common")]
            Some(ContainerFormat::Gzip) => Box::new(
                crate::formats::common::gzip::edit::GzipEditor::open_limited(
                    bytes,
                    crate::loader::decompressed_name(name),
                    &mut budget,
                )?,
            ),
            #[cfg(feature = "common")]
            Some(ContainerFormat::Compress) => Box::new(
                crate::formats::common::compress::edit::open_limited(bytes, name, &mut budget)?,
            ),
            #[cfg(feature = "common")]
            Some(ContainerFormat::Zstd) => Box::new(
                crate::formats::common::zstd::edit::open_limited(bytes, name, &mut budget)?,
            ),
            #[cfg(feature = "common")]
            Some(ContainerFormat::Bzip2) => {
                Box::new(crate::formats::common::bzip2_container::edit::open_limited(
                    bytes,
                    name,
                    &mut budget,
                )?)
            }
            #[cfg(feature = "xz")]
            Some(ContainerFormat::Xz) => Box::new(crate::formats::common::xz::edit::open_limited(
                bytes,
                name,
                &mut budget,
            )?),
            #[cfg(feature = "lisa")]
            Some(ContainerFormat::LisaFs) => Box::new(
                crate::formats::lisa::lisafs::edit::LisaEditor::open(bytes, &mut budget)?,
            ),
            #[cfg(feature = "dos")]
            Some(ContainerFormat::Mbr) => {
                Box::new(crate::formats::dos::mbr::editor(bytes, &mut budget)?)
            }
            #[cfg(feature = "dos")]
            Some(ContainerFormat::Gpt) => {
                Box::new(crate::formats::dos::gpt::editor(bytes, &mut budget)?)
            }
            #[cfg(feature = "macintosh")]
            Some(ContainerFormat::Apm) => {
                Box::new(crate::formats::macintosh::apm::editor(bytes, &mut budget)?)
            }
            #[cfg(feature = "next")]
            Some(ContainerFormat::NextDisklabel) => {
                Box::new(crate::formats::next::disklabel::editor(bytes, &mut budget)?)
            }
            #[cfg(feature = "macintosh")]
            None if crate::formats::macintosh::resource_fork::edit::empty_map(bytes) => Box::new(
                crate::formats::macintosh::resource_fork::edit::ResourceEditor::open(
                    bytes,
                    &mut budget,
                )?,
            ),
            #[cfg(feature = "macintosh")]
            Some(ContainerFormat::ResourceFork) => Box::new(
                crate::formats::macintosh::resource_fork::edit::ResourceEditor::open(
                    bytes,
                    &mut budget,
                )?,
            ),
            #[cfg(feature = "game")]
            Some(ContainerFormat::Scumm) => Box::new(
                crate::formats::game::scumm::data::edit::open(bytes, &mut budget)?,
            ),
            #[cfg(feature = "game")]
            Some(ContainerFormat::Wad) => Box::new(
                crate::formats::game::wad::edit::WadEditor::open_limited(bytes, &mut budget)?,
            ),
            #[cfg(feature = "game")]
            Some(ContainerFormat::ImuseBundle) => Box::new(
                crate::formats::game::imuse_bundle::edit::ImuseEditor::open_limited(
                    bytes,
                    &mut budget,
                )?,
            ),
            #[cfg(feature = "macintosh")]
            None if crate::formats::macintosh::apple_double::is_apple_double_file(bytes) => {
                Box::new(
                    crate::formats::macintosh::macbinary::edit::ForkEditor::apple(
                        bytes,
                        &mut budget,
                    )?,
                )
            }
            #[cfg(feature = "macintosh")]
            Some(ContainerFormat::AppleSingle | ContainerFormat::AppleDouble) => Box::new(
                crate::formats::macintosh::macbinary::edit::ForkEditor::apple(bytes, &mut budget)?,
            ),
            #[cfg(feature = "macintosh")]
            Some(ContainerFormat::MacBinary) => Box::new(
                crate::formats::macintosh::macbinary::edit::ForkEditor::mac(bytes, &mut budget)?,
            ),
            #[cfg(feature = "macintosh")]
            Some(ContainerFormat::Hfs) => {
                crate::formats::macintosh::hfs::edit::open(bytes, &mut budget)?
            }
            #[cfg(feature = "dos")]
            Some(ContainerFormat::Nrg) => {
                Box::new(crate::formats::dos::nrg::edit::open(bytes, &mut budget)?)
            }
            #[cfg(feature = "dos")]
            Some(ContainerFormat::CueBin) => {
                return Err(Error::unsupported(
                    "open the archive or directory containing the CUE sheet and its BIN, then enter the sheet",
                ));
            }
            #[cfg(feature = "game")]
            Some(ContainerFormat::Pak) => Box::new(
                crate::formats::game::pak::edit::PakEditor::open_limited(bytes, &mut budget)?,
            ),
            // An empty LHA consists solely of its end marker and needs the extension hint.
            #[cfg(feature = "amiga")]
            None if bytes == [0]
                && name.rsplit_once('.').is_some_and(|(_, ext)| {
                    matches!(
                        ContainerFormat::from_extension(ext),
                        Some(ContainerFormat::Lha)
                    )
                }) =>
            {
                Box::new(crate::formats::amiga::lha::edit::LhaEditor::open_limited(
                    bytes,
                    &mut budget,
                )?)
            }
            #[cfg(feature = "amiga")]
            Some(ContainerFormat::Adf) => Box::new(
                crate::formats::amiga::adf::edit::AdfEditor::open(bytes, &mut budget)?,
            ),
            #[cfg(feature = "amiga")]
            Some(ContainerFormat::Lha) => Box::new(
                crate::formats::amiga::lha::edit::LhaEditor::open_limited(bytes, &mut budget)?,
            ),
            #[cfg(feature = "dos")]
            Some(ContainerFormat::Iso9660) => Box::new(crate::formats::dos::iso9660::edit::open(
                bytes,
                &mut budget,
            )?),
            #[cfg(feature = "dos")]
            Some(ContainerFormat::Udf) => {
                Box::new(crate::formats::dos::udf::edit::open(bytes, &mut budget)?)
            }
            #[cfg(feature = "dos")]
            Some(ContainerFormat::Fat) => Box::new(
                crate::formats::dos::fat::edit::FatEditor::open(bytes, &mut budget)?,
            ),
            #[cfg(feature = "dos")]
            Some(ContainerFormat::Arj) => Box::new(
                crate::formats::dos::arj::edit::ArjEditor::open_limited(bytes, &mut budget)?,
            ),
            #[cfg(feature = "dos")]
            Some(ContainerFormat::Arc) => Box::new(
                crate::formats::dos::arc::edit::ArcEditor::open_limited(bytes, name, &mut budget)?,
            ),
            // Without members only the name tells the format.
            #[cfg(feature = "dos")]
            None if crate::formats::dos::arc::edit::is_empty_archive(name, bytes) => Box::new(
                crate::formats::dos::arc::edit::ArcEditor::open_limited(bytes, name, &mut budget)?,
            ),
            #[cfg(feature = "dos")]
            Some(ContainerFormat::Zoo) => Box::new(
                crate::formats::dos::zoo::edit::ZooEditor::open_limited(bytes, &mut budget)?,
            ),
            #[cfg(feature = "macintosh")]
            Some(ContainerFormat::StuffIt) => Box::new(
                crate::formats::macintosh::stuffit::edit::Editor::open(bytes, &mut budget)?,
            ),
            #[cfg(feature = "macintosh")]
            Some(ContainerFormat::StuffItX) => Box::new(
                crate::formats::macintosh::stuffitx::edit::Editor::open(bytes, &mut budget)?,
            ),
            #[cfg(feature = "macintosh")]
            Some(ContainerFormat::PackIt) => Box::new(
                crate::formats::macintosh::packit::edit::Editor::open(bytes, &mut budget)?,
            ),
            #[cfg(feature = "macintosh")]
            Some(ContainerFormat::DiskDoubler) => {
                Box::new(crate::formats::macintosh::diskdoubler::edit::Editor::open(
                    bytes,
                    name,
                    &mut budget,
                )?)
            }
            #[cfg(feature = "macintosh")]
            Some(ContainerFormat::CompactPro) => Box::new(
                crate::formats::macintosh::compactpro::edit::CompactProEditor::open(
                    bytes,
                    &mut budget,
                )?,
            ),
            #[cfg(feature = "next")]
            Some(ContainerFormat::Ufs) => {
                Box::new(crate::formats::next::ufs::edit::open(bytes, &mut budget)?)
            }
            #[cfg(feature = "beos")]
            Some(ContainerFormat::Bfs) => {
                Box::new(crate::formats::beos::bfs::edit::open(bytes, &mut budget)?)
            }
            #[cfg(feature = "dos")]
            Some(ContainerFormat::Rar) => {
                Box::new(crate::formats::dos::rar::edit::open(bytes, &mut budget)?)
            }
            #[cfg(feature = "dos")]
            Some(ContainerFormat::SevenZip) => Box::new(crate::formats::dos::sevenzip::edit::open(
                bytes,
                &mut budget,
            )?),
            #[cfg(feature = "common")]
            Some(ContainerFormat::Tar) => Box::new(
                crate::formats::common::tar::edit::TarEditor::open_limited(bytes, &mut budget)?,
            ),
            #[cfg(feature = "common")]
            Some(ContainerFormat::Cpio) => Box::new(
                crate::formats::common::cpio::edit::CpioEditor::open_limited(bytes, &mut budget)?,
            ),
            #[cfg(feature = "macintosh")]
            Some(ContainerFormat::Xar) => Box::new(
                crate::formats::macintosh::xar::edit::XarEditor::open(bytes, &mut budget)?,
            ),
            #[cfg(feature = "macintosh")]
            Some(ContainerFormat::BinHex) => Box::new(
                crate::formats::macintosh::binhex::edit::open(bytes, &mut budget)?,
            ),
            #[cfg(feature = "game")]
            Some(ContainerFormat::Wolf3d) => Box::new(crate::formats::game::wolf3d::edit::open(
                bytes,
                &mut budget,
            )?),
            #[cfg(feature = "game")]
            Some(ContainerFormat::ScummSpeech) => Box::new(
                crate::formats::game::scumm::speech::edit::open(bytes, &mut budget)?,
            ),
            #[cfg(feature = "common")]
            Some(ContainerFormat::Zip) => Box::new(
                crate::formats::common::zip::edit::ZipEditor::open_limited(bytes, &mut budget)?,
            ),
            _ => return Err(Error::unsupported(format!("cannot edit archive {name}"))),
        };
        Ok(Self::with_backend(
            source, range, location, depth, budget, backend,
        ))
    }

    pub(super) fn with_backend(
        source: Arc<Vec<u8>>,
        range: Range<usize>,
        location: Arc<super::error::ArchivePath>,
        depth: u32,
        budget: Budget,
        backend: Box<dyn ArchiveEditor>,
    ) -> Self {
        let namespace = Namespace::new(&*backend);
        Self {
            location,
            source,
            range,
            backend,
            namespace,
            depth,
            budget,
            output_member: None,
            cue_owners: BTreeMap::new(),
            changes: BTreeMap::new(),
            deleted: Default::default(),
            covered: Default::default(),
            additions: Vec::new(),
            attributes: BTreeMap::new(),
            #[cfg(feature = "macintosh")]
            companions: OnceLock::new(),
            staged: false,
        }
    }

    /// Stage a new file with a relative name.
    pub fn add(&mut self, path: &str, data: impl Into<Vec<u8>>) -> Result<()> {
        self.add_inner(path, data)
            .map_err(|err| self.location.error(err, path, EditErrorKind::InvalidPath))
    }

    fn add_inner(&mut self, path: &str, data: impl Into<Vec<u8>>) -> Result<()> {
        // Forks are stored under one spelling. `check_add` rejects the rest.
        let fork = self.fork_owner(path).filter(|_| self.has_forks());
        let fork = fork
            .map(|owner| owner + FORK_SUFFIX)
            .filter(|fork| fork.len() == path.len());
        let path = fork.as_deref().unwrap_or(path);
        #[cfg(feature = "macintosh")]
        if let Some(owner) = self.sidecar_owner(path) {
            if self.sidecar_fork(&owner)?.is_some() {
                return Err(Error::edit(
                    EditErrorKind::AlreadyExists,
                    path,
                    "file already has a resource fork",
                ));
            }
            let data = present_fork(path, data.into())?;
            return self.edit_sidecar(&owner, &FileAttributes::new(), Some(data));
        }
        if self.is_empty_fork(path) {
            return self.replace_inner(path, data, None);
        }
        self.check_fork_owner(path)?;
        self.add_member(path, path.to_owned(), data.into())
    }

    // `stored` may spell `path` in another way.
    fn add_member(&mut self, path: &str, stored: String, data: Vec<u8>) -> Result<()> {
        let key = self.namespace.check_add(&*self.backend, path)?;
        if let Some(owner) = path.strip_suffix(FORK_SUFFIX) {
            if self.backend.allows_fork_add()
                && self.backend.fork_needs_owner()
                && self.namespace.added(&*self.backend, owner).is_none()
            {
                return Err(Error::edit(
                    EditErrorKind::NotFound,
                    path,
                    "add the file before its resource fork",
                ));
            }
            if self.backend.allows_fork_add()
                && self.namespace.added(&*self.backend, owner).is_none()
            {
                match self.namespace.existing(&*self.backend, owner) {
                    Ok((index, _)) => self.check_present(index, owner)?,
                    Err(Error::Edit(err)) if err.kind == EditErrorKind::NotFound => {}
                    Err(err) => return Err(err),
                }
            }
        }
        self.budget.check_members(1)?;
        self.backend.validate_add_data(path, &data)?;
        let (name_len, retained) = (stored.len(), data.capacity() as u64);
        self.budget.charge(1, name_len, retained)?;
        #[cfg(feature = "macintosh")]
        if let Err(err) = self.index_companion(&stored) {
            self.budget.release(1, name_len, retained);
            return Err(err);
        }
        self.namespace.add(key, self.additions.len());
        self.additions.push((stored, data));
        Ok(())
    }

    /// Stage a new empty folder.
    pub fn add_directory(&mut self, path: &str) -> Result<()> {
        self.add_directory_inner(path)
            .map_err(|err| self.location.error(err, path, EditErrorKind::InvalidPath))
    }

    fn add_directory_inner(&mut self, path: &str) -> Result<()> {
        self.backend.validate_add_directory(path)?;
        self.check_fork_owner(path)?;
        let live = |i| !self.deleted.contains(&i) && !self.covered.contains(&i);
        let key = self
            .namespace
            .check_add_directory(&*self.backend, path, &live)?;
        #[cfg(feature = "macintosh")]
        {
            use crate::formats::macintosh::apple_double::data_fork_path;
            // A staged one is meant for this folder.
            let stored = |member| matches!(member, Member::Stored(_)) && self.is_live(member);
            // One stored along with members of this folder already describes it.
            let kept = |file: &str| {
                data_fork_path(&canonical(file)).as_deref() == Some(path)
                    && self.namespace.content(&key, &|_| true).is_some()
            };
            if let Some(file) = self.folder_companion(path, &stored).filter(|f| !kept(f)) {
                return Err(Error::edit(
                    EditErrorKind::Conflict,
                    path,
                    format!("readers would apply {file} to the new folder; delete it first"),
                ));
            }
        }
        let name = format!("{path}/");
        self.budget.charge(1, name.len(), 0)?;
        self.namespace.add_directory(key);
        self.backend.directory_staged(path);
        self.additions.push((name, Vec::new()));
        Ok(())
    }

    fn delete_directory(&mut self, path: &str, key: String, records: Vec<usize>) -> Result<()> {
        for &index in &records {
            self.backend.can_delete_directory(index)?;
        }
        let live = |i| !self.deleted.contains(&i) && !self.covered.contains(&i);
        if let Some(name) = self.namespace.content(&key, &live) {
            return Err(Error::edit(
                EditErrorKind::Conflict,
                path,
                format!("folder is not empty: it holds {name}"),
            ));
        }
        #[cfg(feature = "macintosh")]
        if let Some(file) = self.folder_companion(&canonical(path), &|member| self.is_live(member))
        {
            return Err(Error::edit(
                EditErrorKind::Conflict,
                path,
                format!("{file} describes this folder; delete it first"),
            ));
        }
        self.namespace.delete_directory(key);
        for index in records {
            self.covered.extend(self.backend.delete_covers(index));
            self.deleted.insert(index);
        }
        Ok(())
    }

    // The AppleDouble file of a folder, unless it is that of a file or folder
    // whose name differs in case.
    #[cfg(feature = "macintosh")]
    fn folder_companion(&self, folder: &str, live: &dyn Fn(Member) -> bool) -> Option<&str> {
        use crate::formats::macintosh::apple_double::{
            data_fork_path, is_apple_double_file, resource_fork_paths,
        };
        // Readers apply no such file where forks are stored natively.
        if self.has_forks() {
            return None;
        }
        // One that cannot be read may still be meant for the folder.
        let describes = |file: &str| {
            let other = |bytes: Vec<u8>| !is_apple_double_file(&bytes);
            !self.read_inner(file).is_ok_and(other)
        };
        let index = self.companions();
        let exact = resource_fork_paths(folder).into_iter().find_map(|path| {
            index
                .owners(&path, live)
                .find(|file| canonical(file) == path && describes(file))
        });
        if exact.is_some() {
            return exact;
        }
        let file = index.of(folder, live)?;
        let other_folder = data_fork_path(&canonical(file)).is_some_and(|owner| {
            let live = |i| live(Member::Stored(i));
            owner != folder && self.namespace.has_directory(&*self.backend, &owner, &live)
        });
        if other_folder || index.owners(folder, live).next().is_some() {
            return None;
        }
        describes(file).then_some(file)
    }

    fn has_forks(&self) -> bool {
        self.backend.has_resource_forks()
    }

    // The file whose resource fork `path` spells, whether or not it exists.
    fn fork_owner(&self, path: &str) -> Option<String> {
        if !safe(path) {
            return None;
        }
        let mut owner = canonical(path);
        let (at, _) = owner.rmatch_indices('/').nth(1)?;
        if self.backend.key(&owner[at + 1..]) != ROOT_FORK {
            return None;
        }
        owner.truncate(at);
        Some(owner)
    }

    #[cfg(feature = "macintosh")]
    fn companions(&self) -> &Companions {
        self.companions
            .get_or_init(|| Companions::new(&*self.backend))
    }

    #[cfg(feature = "macintosh")]
    fn is_live(&self, member: Member) -> bool {
        match member {
            Member::Stored(i) => !self.deleted.contains(&i) && !self.covered.contains(&i),
            Member::Added(_) => true,
        }
    }

    // Index a new member, unless it would take the AppleDouble file of another
    // one or hide that file from readers.
    #[cfg(feature = "macintosh")]
    fn index_companion(&mut self, name: &str) -> Result<()> {
        use crate::formats::macintosh::apple_double::data_fork_path;
        if self.has_forks() {
            return Ok(());
        }
        let live = |member| self.is_live(member);
        let index = self.companions();
        let described = data_fork_path(name);
        let before: Vec<_> = std::iter::once(name)
            .chain(described.as_deref())
            .flat_map(|path| index.owners(path, &live))
            .filter_map(|owner| Some((owner.to_owned(), index.of(owner, &live)?.to_owned())))
            .collect();
        let member = Member::Added(self.additions.len());
        if let Some(index) = self.companions.get_mut() {
            index.push(member, name.to_owned());
        }
        let live = |member| self.is_live(member);
        let index = self.companions();
        let lost = before
            .into_iter()
            .find(|(owner, file)| index.of(owner, &live) != Some(file));
        let Some((owner, file)) = lost else {
            return Ok(());
        };
        if let Some(index) = self.companions.get_mut() {
            index.pop(name);
        }
        Err(Error::edit(
            EditErrorKind::Conflict,
            name,
            format!("readers would no longer apply {file} to {owner}"),
        ))
    }

    // Without fork records, the path would only name a plain member.
    fn check_fork_owner(&self, path: &str) -> Result<()> {
        if self.backend.has_resource_forks() || !(path == ROOT_FORK || path.ends_with(FORK_SUFFIX))
        {
            return Ok(());
        }
        match self.namespace.existing(&*self.backend, path) {
            Ok(_) => Ok(()), // An archive may hold such a member already.
            Err(Error::Edit(err))
                if !matches!(err.kind, EditErrorKind::NotFound | EditErrorKind::Conflict) =>
            {
                Err(Error::Edit(err))
            }
            Err(_) if cfg!(feature = "macintosh") => Err(Error::edit(
                EditErrorKind::NotFound,
                path,
                "add the file before its resource fork",
            )),
            Err(_) => Err(Error::unsupported(
                "resource forks require the `macintosh` feature",
            )),
        }
    }

    fn check_present(&self, index: usize, path: &str) -> Result<()> {
        if self.deleted.contains(&index) || self.covered.contains(&index) {
            return Err(Error::edit(
                EditErrorKind::NotFound,
                path,
                "member was deleted",
            ));
        }
        Ok(())
    }

    // `allowed`, except that DOS attributes staged earlier or by the current
    // call may have unlocked the file.
    fn check_unlocked(
        &self,
        index: usize,
        path: &str,
        requested: Option<u8>,
        allowed: Result<()>,
    ) -> Result<()> {
        let staged = self.attributes.get(&attributes::key(&*self.backend, path));
        let cleared = staged
            .and_then(|staged| staged.dos_attributes)
            .into_iter()
            .chain(requested)
            .any(|bits| bits & 5 == 0);
        if cleared && self.backend.can_unlock(index) {
            return Ok(());
        }
        allowed
    }

    pub fn delete(&mut self, path: &str) -> Result<()> {
        self.delete_inner(path).map_err(|err| {
            self.location
                .error(err, path, EditErrorKind::UnsupportedMember)
        })
    }
    fn delete_inner(&mut self, path: &str) -> Result<()> {
        #[cfg(feature = "macintosh")]
        if let Some(owner) = self.sidecar_owner(path) {
            self.sidecar_fork(&owner)?.ok_or_else(|| no_fork(path))?;
            return self.edit_sidecar(&owner, &FileAttributes::new(), Some(Vec::new()));
        }
        if let Some((key, records)) = self.namespace.directory(&*self.backend, path)? {
            return self.delete_directory(path, key, records);
        }
        let (index, _) = self.namespace.existing(&*self.backend, path)?;
        self.check_present(index, path)?;
        self.backend.can_delete(index)?;
        if self
            .attributes
            .contains_key(&attributes::key(&*self.backend, path))
        {
            return Err(conflict(path));
        }
        if self.backend.allows_fork_add()
            && self
                .namespace
                .added(&*self.backend, &format!("{path}/..namedfork/rsrc"))
                .is_some()
        {
            return Err(conflict(path));
        }
        let covered = self.backend.delete_covers(index);
        for i in std::iter::once(index).chain(covered) {
            let owner = self.cue_owners.get(&i).copied().unwrap_or(i);
            if self.changes.get(&owner).is_some_and(Edit::changed) || self.deleted.contains(&i) {
                return Err(conflict(path));
            }
        }
        for i in std::iter::once(index).chain(covered) {
            let owner = self.cue_owners.get(&i).copied().unwrap_or(i);
            self.discard_clean(owner);
        }
        self.deleted.insert(index);
        self.covered.extend(covered);
        Ok(())
    }

    pub fn read(&self, path: &str) -> Result<Vec<u8>> {
        self.read_inner(path).map_err(|err| {
            self.location
                .error(err, path, EditErrorKind::UnsupportedMember)
        })
    }
    fn read_inner(&self, path: &str) -> Result<Vec<u8>> {
        if let Some(i) = self.namespace.added(&*self.backend, path) {
            return Ok(self.additions[i].1.clone());
        }
        #[cfg(feature = "macintosh")]
        if let Some(owner) = self.sidecar_owner(path) {
            return self.sidecar_fork(&owner)?.ok_or_else(|| no_fork(path));
        }
        let (index, _) = self.namespace.existing(&*self.backend, path)?;
        self.check_present(index, path)?;
        let owner = self.cue_owners.get(&index).copied().unwrap_or(index);
        match self.changes.get(&owner) {
            Some(Edit::File(data)) => return Ok(data.clone()),
            Some(Edit::Container(child))
                if child.changed() && child.output_member.unwrap_or(owner) == index =>
            {
                let mut bytes = Vec::new();
                child.write(&mut bytes)?;
                return Ok(bytes);
            }
            _ => {}
        }
        let mut budget = self.budget.child();
        let (source, range) = self.member_snapshot(index, &mut budget)?;
        if range.start == 0 && range.end == source.len() {
            Ok(Arc::unwrap_or_clone(source))
        } else {
            Ok(source[range].to_vec())
        }
    }

    /// Replace the complete payload of an existing regular member.
    pub fn replace(&mut self, path: &str, data: impl Into<Vec<u8>>) -> Result<()> {
        self.replace_inner(path, data, None).map_err(|err| {
            self.location
                .error(err, path, EditErrorKind::UnsupportedMember)
        })
    }

    fn replace_inner(
        &mut self,
        path: &str,
        data: impl Into<Vec<u8>>,
        dos_attributes: Option<u8>,
    ) -> Result<()> {
        #[cfg(feature = "macintosh")]
        if let Some(owner) = self.sidecar_owner(path) {
            self.sidecar_fork(&owner)?.ok_or_else(|| no_fork(path))?;
            let data = present_fork(path, data.into())?;
            return self.edit_sidecar(&owner, &FileAttributes::new(), Some(data));
        }
        let (index, _) = self.namespace.existing(&*self.backend, path)?;
        self.check_present(index, path)?;
        self.check_unlocked(index, path, dos_attributes, self.backend.can_replace(index))?;
        let owner = self.cue_owners.get(&index).copied().unwrap_or(index);
        if self.changes.get(&owner).is_some_and(Edit::changed) {
            return Err(conflict(path));
        }
        let data = data.into();
        self.backend.validate_data(index, &data)?;
        let requested = data.capacity() as u64;
        if let Some(Edit::Container(child)) = self.changes.get(&owner) {
            // Inspection alone should not consume the space needed to replace this member.
            if requested > self.budget.remaining_retained() + child.subtree_retained() {
                return Err(limit_error("retained payloads"));
            }
            self.discard_clean(owner);
        }
        self.budget.charge(0, 0, requested)?;
        self.changes.insert(index, Edit::File(data));
        Ok(())
    }

    pub fn add_with(
        &mut self,
        path: &str,
        data: impl Into<Vec<u8>>,
        attributes: &FileAttributes,
    ) -> Result<()> {
        self.stage_with(path, attributes, |node| node.add_inner(path, data))
            .map_err(|err| self.location.error(err, path, EditErrorKind::InvalidPath))
    }

    pub fn replace_with(
        &mut self,
        path: &str,
        data: impl Into<Vec<u8>>,
        attributes: &FileAttributes,
    ) -> Result<()> {
        self.stage_with(path, attributes, |node| {
            node.replace_inner(path, data, attributes.dos_attributes)
        })
        .map_err(|err| {
            self.location
                .error(err, path, EditErrorKind::UnsupportedMember)
        })
    }

    fn stage_with(
        &mut self,
        path: &str,
        attributes: &FileAttributes,
        stage_data: impl FnOnce(&mut Self) -> Result<()>,
    ) -> Result<()> {
        if attributes.is_empty() {
            return stage_data(self);
        }
        // Forks go through paths that `unstage` does not cover.
        self.reject_fork_attributes(path)?;
        stage_data(self)?;
        self.set_attributes_inner(path, attributes)
            .inspect_err(|_| self.unstage(path))
    }

    // Take back the payload staged last. Neither adding nor replacing accepts
    // a path with staged data, so there is no earlier payload to restore.
    fn unstage(&mut self, path: &str) {
        if let Some(i) = self.namespace.added(&*self.backend, path) {
            debug_assert_eq!(i + 1, self.additions.len());
            self.namespace.remove_added(&*self.backend, path);
            let (name, data) = self.additions.remove(i);
            self.budget.release(1, name.len(), data.capacity() as u64);
            #[cfg(feature = "macintosh")]
            if let Some(index) = self.companions.get_mut() {
                index.pop(&name);
            }
        } else if let Ok((index, _)) = self.namespace.existing(&*self.backend, path) {
            if let Some(Edit::File(data)) = self.changes.remove(&index) {
                self.budget.release(0, 0, data.capacity() as u64);
            }
        }
    }

    pub fn set_attributes(&mut self, path: &str, attributes: &FileAttributes) -> Result<()> {
        self.set_attributes_inner(path, attributes).map_err(|err| {
            self.location
                .error(err, path, EditErrorKind::UnsupportedMember)
        })
    }

    fn set_attributes_inner(&mut self, path: &str, wanted: &FileAttributes) -> Result<()> {
        self.reject_fork_attributes(path)?;
        let index = if self.namespace.added(&*self.backend, path).is_some() {
            None
        } else {
            let existing = self.namespace.existing(&*self.backend, path);
            let (index, _) = existing.map_err(|err| match err {
                Error::Edit(err)
                    if err.kind == EditErrorKind::NotFound
                        && !self.backend.fork_needs_owner()
                        && self.backend.validate_add(path).is_ok() =>
                {
                    Error::edit(
                        EditErrorKind::NotFound,
                        path,
                        "this fork is not stored; add it, empty if need be, to set attributes",
                    )
                }
                err => err,
            })?;
            self.check_present(index, path)?;
            self.backend.can_set_attributes(index)?;
            Some(index)
        };
        if wanted.is_empty() {
            return Ok(());
        }
        if wanted.mode.is_some_and(|mode| mode & !0o777 != 0) {
            return Err(unsupported("only permission bits (0o777) can be stored"));
        }
        if wanted
            .dos_attributes
            .is_some_and(|bits| bits & !crate::metadata::DOS_ATTRIBUTES != 0)
        {
            return Err(unsupported(
                "only the read-only, hidden, system and archive bits (0x27) can be stored",
            ));
        }
        let key = attributes::key(&*self.backend, path);
        let mut all = self.attributes.get(&key).cloned().unwrap_or_default();
        all.merge(wanted);
        if index.is_none() {
            // A new member is either marked as made on Unix or on DOS.
            if all.mode.is_some() && all.dos_attributes.is_some() {
                return Err(unsupported(
                    "a new entry stores Unix permissions or DOS attributes, not both",
                ));
            }
        }
        let bytes = &self.source[self.range.clone()];
        // A new member has nothing but what was staged, so check all of it.
        let checked = if index.is_none() { &all } else { wanted };
        let rest = self.backend.check_attributes(bytes, index, checked)?;
        if rest.mode.is_some() {
            return Err(unsupported("this entry cannot store Unix permissions"));
        }
        if rest.dos_attributes.is_some() {
            return Err(unsupported("this entry cannot store DOS attributes"));
        }
        if rest.modified.is_some() {
            return Err(unsupported("cannot change this entry's modification time"));
        }
        #[cfg(not(feature = "macintosh"))]
        let dated = false;
        // macOS rejects dates in AppleDouble files, so none are introduced.
        #[cfg(feature = "macintosh")]
        let dated = rest.created.is_some()
            && self
                .readable_sidecar(path)?
                .is_some_and(|file| file.has_dates);
        if rest.created.is_some() && !dated {
            return Err(unsupported("the format cannot store a creation time"));
        }
        #[cfg(feature = "macintosh")]
        {
            // The reader prefers the creation time of an AppleDouble file.
            if wanted.created.is_some()
                && rest.created.is_none()
                && !self.backend.has_resource_forks()
                && self
                    .readable_sidecar(path)?
                    .is_some_and(|file| file.metadata().created.is_some())
            {
                return Err(unsupported(
                    "an AppleDouble file holds this entry's creation time",
                ));
            }
            if !rest.is_empty() {
                self.edit_sidecar(path, &rest, None)?;
            }
        }
        #[cfg(not(feature = "macintosh"))]
        if !rest.is_empty() {
            return Err(unsupported("the format cannot store these attributes"));
        }
        self.attributes.insert(key, all.without(&rest));
        Ok(())
    }

    fn reject_fork_attributes(&self, path: &str) -> Result<()> {
        if self.fork_owner(path).is_none() {
            return Ok(());
        }
        // An archive without forks may hold a member of such a name.
        let backend = &*self.backend;
        if !self.has_forks()
            && (self.namespace.added(backend, path).is_some()
                || self.namespace.existing(backend, path).is_ok())
        {
            return Ok(());
        }
        Err(Error::edit(
            EditErrorKind::UnsupportedMember,
            path,
            "set attributes on the file, not on its resource fork",
        ))
    }

    // An existing resource fork that is present but has no bytes.
    fn is_empty_fork(&self, path: &str) -> bool {
        self.backend.has_resource_forks()
            && path.ends_with(ROOT_FORK)
            && self
                .namespace
                .existing(&*self.backend, path)
                .is_ok_and(|(i, _)| !self.deleted.contains(&i) && !self.changes.contains_key(&i))
            && self.read_inner(path).is_ok_and(|fork| fork.is_empty())
    }

    // The file whose resource fork `path` names, in an archive without forks.
    #[cfg(feature = "macintosh")]
    fn sidecar_owner(&self, path: &str) -> Option<String> {
        if self.has_forks() {
            return None;
        }
        let owner = self.fork_owner(path)?;
        let backend = &*self.backend;
        let is_file = self.namespace.added(backend, &owner).is_some()
            || self
                .namespace
                .existing(backend, &owner)
                .is_ok_and(|(i, _)| self.check_present(i, &owner).is_ok());
        is_file.then_some(owner)
    }

    // The AppleDouble file the reader pairs with `owner`.
    #[cfg(feature = "macintosh")]
    fn sidecar(
        &self,
        owner: &str,
    ) -> Result<
        Option<(
            String,
            crate::formats::macintosh::apple_double::AppleDoubleFile,
        )>,
    > {
        use crate::formats::macintosh::apple_double;
        let stored = self.stored_name(owner)?;
        let live = |member| self.is_live(member);
        let Some(path) = self.companions().of(&stored, &live) else {
            return Ok(None);
        };
        let bytes = self.read_inner(path)?;
        if !apple_double::is_apple_double_file(&bytes) {
            return Err(Error::edit(
                EditErrorKind::Conflict,
                path,
                format!("{path} is not an AppleDouble file"),
            ));
        }
        let file = apple_double::AppleDoubleFile::parse(&bytes)?;
        Ok(Some((path.to_owned(), file)))
    }

    // The reader ignores a `._name` file of another kind.
    #[cfg(feature = "macintosh")]
    fn readable_sidecar(
        &self,
        owner: &str,
    ) -> Result<Option<crate::formats::macintosh::apple_double::AppleDoubleFile>> {
        match self.sidecar(owner) {
            Err(Error::Edit(err)) if err.kind == EditErrorKind::Conflict => Ok(None),
            found => Ok(found?.map(|(_, file)| file)),
        }
    }

    // The stored spelling, which a case-insensitive lookup does not give.
    #[cfg(feature = "macintosh")]
    fn stored_name(&self, path: &str) -> Result<String> {
        if let Some(i) = self.namespace.added(&*self.backend, path) {
            return Ok(self.additions[i].0.clone());
        }
        let (index, name) = self.namespace.existing(&*self.backend, path)?;
        let stored = self.companions().name_of(Member::Stored(index), path);
        Ok(stored.map_or(name, str::to_owned))
    }

    #[cfg(feature = "macintosh")]
    fn sidecar_fork(&self, owner: &str) -> Result<Option<Vec<u8>>> {
        Ok(self
            .sidecar(owner)?
            .map(|(_, file)| file.resource_fork)
            .filter(|fork| !fork.is_empty()))
    }

    // Create or update the AppleDouble file of `owner`. It is one staged
    // member however many attributes and forks are set through it.
    #[cfg(feature = "macintosh")]
    fn edit_sidecar(
        &mut self,
        owner: &str,
        attributes: &FileAttributes,
        fork: Option<Vec<u8>>,
    ) -> Result<()> {
        use crate::formats::macintosh::macbinary::edit::update_apple_double;
        let owner_key = attributes::key(&*self.backend, owner);
        if let Some((path, _)) = self.sidecar(owner)? {
            let index = self.namespace.existing(&*self.backend, &path);
            let index = index.ok().map(|(index, _)| index);
            if let Some(Edit::Container(child)) = index.and_then(|i| self.changes.get_mut(&i)) {
                if child.edited() {
                    if fork.is_some() {
                        return Err(conflict(&path));
                    }
                    child.set_attributes_inner(ROOT_FORK, attributes)?;
                    self.attributes.entry(owner_key).or_default();
                    return Ok(());
                }
            }
            let old = self.read_inner(&path)?;
            let data = update_apple_double(Some(&old), attributes, fork.as_deref())?;
            if data == old {
                return Ok(());
            }
            drop(old);
            let capacity = data.capacity() as u64;
            if let Some(i) = self.namespace.added(&*self.backend, &path) {
                self.backend.validate_add_data(&path, &data)?;
                self.budget.charge(0, 0, capacity)?;
                let old = std::mem::replace(&mut self.additions[i].1, data);
                self.budget.release(0, 0, old.capacity() as u64);
            } else {
                let (index, _) = self.namespace.existing(&*self.backend, &path)?;
                if let Some(Edit::File(staged)) = self.changes.get_mut(&index) {
                    self.backend.validate_data(index, &data)?;
                    self.budget.charge(0, 0, capacity)?;
                    let old = std::mem::replace(staged, data);
                    self.budget.release(0, 0, old.capacity() as u64);
                } else {
                    self.backend.validate_data(index, &data)?;
                    self.end_staged_child(index, capacity)?;
                    self.replace_inner(&path, data, None)?;
                }
            }
        } else {
            let stored = self.stored_name(owner)?;
            let path = self.backend.sidecar_path(&canonical(&stored));
            // Readers look beside the stored name, such as `./name`.
            let spelling = self.backend.sidecar_path(&stored);
            if spelling != path {
                self.backend.validate_add(&spelling)?;
            }
            let data = update_apple_double(None, attributes, fork.as_deref())?;
            self.add_member(&path, spelling, data).map_err(|err| match err {
                Error::Edit(err) if err.kind == EditErrorKind::ResourceLimit => Error::Edit(err),
                err => unsupported(format!(
                    "the format cannot store these attributes or a fork, and {path} cannot be added: {err}"
                )),
            })?;
        }
        self.attributes.entry(owner_key).or_default();
        Ok(())
    }

    /// Enter an existing nested archive and stage changes in the same transaction.
    pub fn container(&mut self, path: &str) -> Result<&mut Self> {
        let location = self.location.clone();
        self.container_inner(path)
            .map_err(|err| location.error(err, path, EditErrorKind::InvalidArchive))
    }

    // Drop a child that only holds what was staged before it was entered.
    #[cfg(feature = "macintosh")]
    fn end_staged_child(&mut self, index: usize, requested: u64) -> Result<()> {
        if let Some(Edit::Container(child)) = self.changes.get(&index) {
            if child.staged && !child.edited() {
                if requested > self.budget.remaining_retained() + child.subtree_retained() {
                    return Err(limit_error("retained payloads"));
                }
                self.discard_clean(index);
            }
        }
        Ok(())
    }

    // Enter a resource fork through the AppleDouble file that holds it. That
    // file is no level of its own to readers.
    #[cfg(feature = "macintosh")]
    fn enter_sidecar(&mut self, owner: &str, path: &str) -> Result<&mut Self> {
        let sidecar = self.sidecar(owner)?;
        let (sidecar, _) = sidecar
            .filter(|(_, file)| !file.resource_fork.is_empty())
            .ok_or_else(|| no_fork(path))?;
        if self.depth <= 1 {
            return Err(Error::MaxDepthExceeded);
        }
        let (index, name) = self.namespace.existing(&*self.backend, &sidecar)?;
        if matches!(self.changes.get(&index), Some(Edit::File(_))) {
            if let Some(Edit::File(data)) = self.changes.remove(&index) {
                self.reopen_staged(index, &name, data)?;
            }
        }
        let depth = self.depth;
        let child = self.container_inner(&sidecar)?;
        child.depth = depth;
        child.container_inner(ROOT_FORK)
    }

    // Turn a staged file into a child, which takes over its budget.
    #[cfg(feature = "macintosh")]
    fn reopen_staged(&mut self, index: usize, name: &str, data: Vec<u8>) -> Result<()> {
        let (len, retained) = (data.len(), data.capacity() as u64);
        let data = Arc::new(data);
        self.budget.release(0, 0, retained);
        let mut budget = self.budget.child();
        let child = budget.charge(0, name.len(), retained).and_then(|()| {
            let location = self.location.child(name);
            Self::open(data.clone(), 0..len, location, self.depth, budget)
        });
        let (edit, result) = match child {
            Ok(mut child) => {
                child.staged = true;
                (Edit::Container(Box::new(child)), Ok(()))
            }
            Err(err) => {
                self.budget.charge(0, 0, retained)?;
                (Edit::File(Arc::unwrap_or_clone(data)), Err(err))
            }
        };
        self.changes.insert(index, edit);
        result
    }

    fn container_inner(&mut self, path: &str) -> Result<&mut Self> {
        #[cfg(feature = "macintosh")]
        if let Some(owner) = self.sidecar_owner(path) {
            return self.enter_sidecar(&owner, path);
        }
        let (index, stored_name) = self.namespace.existing(&*self.backend, path)?;
        self.check_present(index, path)?;
        if self.depth <= 1 {
            return Err(Error::MaxDepthExceeded);
        }
        if let Some(&sheet) = self.cue_owners.get(&index) {
            self.release_if_clean(sheet, path)?;
        }
        #[allow(clippy::map_entry)] // Building the child borrows all of `self`.
        if !self.changes.contains_key(&index) {
            self.check_unlocked(index, path, None, self.backend.can_enter(index))?;
            let mut budget = self.budget.child();
            budget.charge(0, stored_name.len(), 0)?;
            let location = self.location.child(&stored_name);
            let (source, range) = self.member_snapshot(index, &mut budget)?;
            #[cfg(feature = "dos")]
            if stored_name
                .rsplit_once('.')
                .is_some_and(|(_, suffix)| suffix.eq_ignore_ascii_case("cue"))
                && crate::formats::dos::cue::is_cue_sheet(&source[range.clone()])
            {
                let sheet = crate::formats::dos::cue::edit::CueLayout::parse(&source[range])?;
                drop(source);
                drop(budget);
                let child = self.cue_child(index, &stored_name, location, sheet)?;
                self.changes.insert(index, Edit::Container(Box::new(child)));
                return self.entered_child(index, path);
            }
            #[cfg(feature = "macintosh")]
            self.check_self_expanding(path, &source[range.clone()])?;
            let child = Self::open(source, range, location, self.depth - 1, budget)?;
            self.changes.insert(index, Edit::Container(Box::new(child)));
        }
        self.entered_child(index, path)
    }

    // Such a file is an application, whose data fork holds an archive.
    #[cfg(feature = "macintosh")]
    fn check_self_expanding(&self, path: &str, data: &[u8]) -> Result<()> {
        use crate::formats::macintosh::diskdoubler;
        if !diskdoubler::is_diskdoubler_file(data) {
            return Ok(());
        }
        match self.read_inner(&format!("{path}{FORK_SUFFIX}")) {
            Ok(fork) if diskdoubler::edit::has_program(&fork) => {
                Err(diskdoubler::edit::self_expanding())
            }
            Ok(_) => Ok(()),
            // There is none; `Conflict` comes from formats without forks.
            Err(Error::Edit(err))
                if matches!(
                    err.kind,
                    EditErrorKind::NotFound | EditErrorKind::Conflict | EditErrorKind::InvalidPath
                ) =>
            {
                Ok(())
            }
            // It may hold the program.
            Err(err) => Err(err),
        }
    }

    fn entered_child(&mut self, index: usize, path: &str) -> Result<&mut Self> {
        match self.changes.get_mut(&index) {
            Some(Edit::Container(child)) => Ok(child),
            _ => Err(conflict(path)),
        }
    }

    fn discard_clean(&mut self, index: usize) {
        if let Some(Edit::Container(child)) = self.changes.remove(&index) {
            if let Some(output) = child.output_member {
                self.cue_owners.remove(&output);
            }
        }
    }

    fn release_if_clean(&mut self, index: usize, path: &str) -> Result<()> {
        if self.changes.get(&index).is_some_and(Edit::changed) {
            return Err(conflict(path));
        }
        self.discard_clean(index);
        Ok(())
    }

    fn member_snapshot(
        &self,
        index: usize,
        budget: &mut Budget,
    ) -> Result<(Arc<Vec<u8>>, Range<usize>)> {
        let bytes = &self.source[self.range.clone()];
        match self
            .backend
            .member(bytes, index, budget.remaining_retained())?
        {
            #[cfg(any(
                target_os = "linux",
                feature = "common",
                feature = "game",
                feature = "amiga",
                feature = "dos",
                feature = "macintosh",
                feature = "next",
                feature = "beos",
                feature = "lisa"
            ))]
            MemberData::Range(local) => Ok((
                self.source.clone(),
                self.range.start + local.start..self.range.start + local.end,
            )),
            #[cfg(any(
                feature = "common",
                feature = "xz",
                feature = "game",
                feature = "amiga",
                feature = "dos",
                feature = "macintosh",
                feature = "next",
                feature = "lisa"
            ))]
            MemberData::Owned(bytes) => {
                budget.charge(0, 0, bytes.capacity() as u64)?;
                let len = bytes.len();
                Ok((Arc::new(bytes), 0..len))
            }
        }
    }

    #[cfg(feature = "dos")]
    fn cue_child(
        &mut self,
        index: usize,
        name: &str,
        location: Arc<super::error::ArchivePath>,
        sheet: crate::formats::dos::cue::edit::CueLayout,
    ) -> Result<Self> {
        let bin = name.rsplit_once('/').map_or_else(
            || sheet.file().to_owned(),
            |(dir, _)| format!("{dir}/{}", sheet.file()),
        );
        let (target, _) = self.namespace.existing(&*self.backend, &bin)?;
        self.check_present(target, &bin)?;
        if target == index {
            return Err(conflict(&bin));
        }
        let owner = self.cue_owners.get(&target).copied().unwrap_or(target);
        self.release_if_clean(owner, &bin)?;
        self.check_unlocked(target, &bin, None, self.backend.can_replace(target))?;
        let mut budget = self.budget.child();
        budget.charge(0, name.len(), 0)?;
        let (source, range) = self.member_snapshot(target, &mut budget)?;
        let editor = sheet.editor(range.len(), &mut budget)?;
        let mut child = Self::with_backend(
            source,
            range,
            location,
            self.depth - 1,
            budget,
            Box::new(editor),
        );
        child.output_member = Some(target);
        self.cue_owners.insert(target, index);
        Ok(child)
    }

    fn subtree_retained(&self) -> u64 {
        self.budget.local_retained()
            + self
                .changes
                .values()
                .filter_map(|edit| match edit {
                    Edit::Container(child) => Some(child.subtree_retained()),
                    Edit::File(_) => None,
                })
                .sum::<u64>()
    }

    pub(super) fn changed(&self) -> bool {
        self.staged || self.edited()
    }

    fn edited(&self) -> bool {
        !self.deleted.is_empty()
            || !self.additions.is_empty()
            || self.changes.values().any(Edit::changed)
            || self.attributes.values().any(|a| !a.is_empty())
    }

    fn native_attributes(&self) -> BTreeMap<String, FileAttributes> {
        self.attributes
            .iter()
            .filter(|(_, attributes)| !attributes.is_empty())
            .map(|(key, attributes)| (key.clone(), attributes.clone()))
            .collect()
    }

    pub(super) fn into_bytes(self) -> Result<Vec<u8>> {
        if !self.changed() {
            if self.range.len() as u64 > self.budget.limits.max_output_bytes {
                return Err(self.location.at_archive(limit_error("encoded output")));
            }
            // Inspected, unchanged children may share the root snapshot.
            drop(self.changes);
            return Ok(Arc::unwrap_or_clone(self.source));
        }
        let mut bytes = Vec::new();
        self.write(&mut bytes)?;
        Ok(bytes)
    }

    pub(super) fn write(&self, out: &mut dyn Write) -> Result<()> {
        let mut remaining = self.budget.limits.max_output_bytes;
        self.encode(out, &mut remaining)
            .map_err(|err| self.location.at_archive(err))
    }

    fn encode(&self, out: &mut dyn Write, remaining: &mut u64) -> Result<()> {
        let bytes = &self.source[self.range.clone()];
        self.with_replacements(remaining, |replacements, remaining| {
            let output_left = *remaining;
            let write = |writer: &mut dyn Write| {
                if replacements.is_empty() && self.additions.is_empty() && self.deleted.is_empty() {
                    writer.write_all(bytes).map_err(Error::from)
                } else {
                    self.backend.write_limited(
                        bytes,
                        replacements,
                        &self.additions,
                        &self.deleted,
                        output_left,
                        writer,
                    )
                }
            };
            let attributes = self.native_attributes();
            if attributes.is_empty() {
                return with_output_limit(out, remaining, write);
            }
            if self.backend.patches_while_writing() {
                return with_output_limit(out, remaining, |writer| {
                    self.backend.write_patched(
                        bytes,
                        replacements,
                        &self.additions,
                        &self.deleted,
                        AttributeEdits::new(attributes),
                        writer,
                    )
                });
            }
            // Patch the finished archive, so that added, replaced and
            // untouched members take the same path.
            let mut archive = Vec::new();
            with_output_limit(&mut archive, &mut output_left.clone(), write)?;
            let archive = self.backend.set_attributes(
                archive,
                AttributeEdits::new(attributes),
                &mut Budget::new(self.budget.limits),
            )?;
            with_output_limit(out, remaining, |writer| {
                writer.write_all(&archive).map_err(Error::from)
            })
        })
    }

    fn with_replacements(
        &self,
        remaining: &mut u64,
        f: impl FnOnce(&BTreeMap<usize, Payload<'_>>, &mut u64) -> Result<()>,
    ) -> Result<()> {
        // Siblings share one spool, so both memory and open file handles scale with depth.
        let spool = Rc::new(RefCell::new(tempfile::spooled_tempfile(64 * 1024)));
        let mut replacements = BTreeMap::new();
        for (&index, edit) in &self.changes {
            let data = match edit {
                Edit::File(data) => Payload::Slice(data),
                Edit::Container(child) if child.changed() => {
                    let mut output = spool.borrow_mut();
                    let start = output.stream_position()?;
                    child
                        .encode(&mut *output, remaining)
                        .map_err(|err| child.location.at_archive(err))?;
                    let end = output.stream_position()?;
                    let offset =
                        |n| usize::try_from(n).map_err(|_| limit_error("spool address space"));
                    Payload::Spool {
                        file: spool.clone(),
                        range: offset(start)?..offset(end)?,
                    }
                }
                Edit::Container(_) => continue,
            };
            let output = match edit {
                Edit::Container(child) => child.output_member.unwrap_or(index),
                Edit::File(_) => index,
            };
            replacements.insert(output, data);
        }
        f(&replacements, remaining)
    }

    #[cfg(target_os = "linux")]
    pub(super) fn write_directory(
        &self,
        mut emit: impl FnMut(&str, Option<usize>, Payload<'_>, bool) -> Result<()>,
    ) -> Result<()> {
        let mut remaining = self.budget.limits.max_output_bytes;
        let bytes = &self.source[self.range.clone()];
        self.with_replacements(&mut remaining, |changes, remain| {
            let mut send =
                |name: &str, index: Option<usize>, payload: Payload<'_>, changed: bool| {
                    *remain = remain.checked_sub(payload.len() as u64).ok_or_else(|| {
                        let err = limit_error("directory output");
                        self.location.error(err, name, EditErrorKind::ResourceLimit)
                    })?;
                    emit(name, index, payload, changed)
                };
            for (i, m) in self.backend.members().enumerate() {
                if self.deleted.contains(&i) {
                    continue;
                }
                let change = changes.get(&i);
                let payload = if let Some(p) = change {
                    p.clone()
                } else {
                    #[allow(irrefutable_let_patterns)] // Some feature sets only expose ranges.
                    let MemberData::Range(range) = self.backend.member(bytes, i, 0)? else {
                        return Err(Error::invalid_format("expected a directory snapshot range"));
                    };
                    Payload::Slice(&bytes[range])
                };
                send(m.path, Some(i), payload, change.is_some())?;
            }
            for (name, data) in &self.additions {
                send(name, None, Payload::Slice(data), true)?;
            }
            Ok(())
        })
    }
}

impl Edit {
    fn changed(&self) -> bool {
        match self {
            Self::File(_) => true,
            Self::Container(child) => child.changed(),
        }
    }
}

const FORK_SUFFIX: &str = "/..namedfork/rsrc";
// The only member of a standalone AppleDouble file, which has attributes.
const ROOT_FORK: &str = "..namedfork/rsrc";

// An AppleDouble file without a fork has an empty one, so readers cannot tell.
#[cfg(feature = "macintosh")]
fn present_fork(path: &str, data: Vec<u8>) -> Result<Vec<u8>> {
    if data.is_empty() {
        return Err(Error::edit(
            EditErrorKind::UnsupportedMember,
            path,
            "an AppleDouble file cannot hold an empty resource fork; leave it out or delete it",
        ));
    }
    Ok(data)
}

#[cfg(feature = "macintosh")]
fn no_fork(path: &str) -> Error {
    Error::edit(
        EditErrorKind::NotFound,
        path,
        "file has no resource fork; add one",
    )
}

fn conflict(path: &str) -> Error {
    Error::edit(EditErrorKind::Conflict, path, "overlapping edits")
}

pub(crate) fn with_output_limit(
    out: &mut dyn Write,
    remaining: &mut u64,
    write: impl FnOnce(&mut dyn Write) -> Result<()>,
) -> Result<()> {
    let mut writer = LimitedOutput {
        out,
        remaining,
        exceeded: false,
    };
    let result = write(&mut writer);
    if writer.exceeded {
        return Err(limit_error("encoded output"));
    }
    result
}

struct LimitedOutput<'a> {
    out: &'a mut dyn Write,
    remaining: &'a mut u64,
    exceeded: bool,
}

impl Write for LimitedOutput<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if data.len() as u64 > *self.remaining {
            self.exceeded = true;
            return Err(io::Error::other("edit output limit exceeded"));
        }
        let n = self.out.write(data)?;
        *self.remaining -= n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}
