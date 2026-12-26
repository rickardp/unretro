use super::{MemberName, namespace::Namespace};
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
    fn validate_add_data(&self, _path: &str, _data: &[u8]) -> Result<()> {
        Ok(())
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
            #[cfg(feature = "macintosh")]
            Some(ContainerFormat::StuffIt) => Box::new(
                crate::formats::macintosh::stuffit::edit::Editor::open(bytes, &mut budget)?,
            ),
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
            #[cfg(feature = "common")]
            Some(ContainerFormat::Tar) => Box::new(
                crate::formats::common::tar::edit::TarEditor::open_limited(bytes, &mut budget)?,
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
        }
    }

    /// Stage a new file with a relative name.
    pub fn add(&mut self, path: &str, data: impl Into<Vec<u8>>) -> Result<()> {
        self.add_inner(path, data)
            .map_err(|err| self.location.error(err, path, EditErrorKind::InvalidPath))
    }

    fn add_inner(&mut self, path: &str, data: impl Into<Vec<u8>>) -> Result<()> {
        let key = self.namespace.check_add(&*self.backend, path)?;
        if let Some(owner) = path.strip_suffix("/..namedfork/rsrc") {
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
        let data = data.into();
        self.backend.validate_add_data(path, &data)?;
        self.budget.charge(1, path.len(), data.capacity() as u64)?;
        self.namespace.add(key, self.additions.len());
        self.additions.push((path.to_owned(), data));
        Ok(())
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

    pub fn delete(&mut self, path: &str) -> Result<()> {
        self.delete_inner(path).map_err(|err| {
            self.location
                .error(err, path, EditErrorKind::UnsupportedMember)
        })
    }
    fn delete_inner(&mut self, path: &str) -> Result<()> {
        let (index, _) = self.namespace.existing(&*self.backend, path)?;
        self.check_present(index, path)?;
        self.backend.can_delete(index)?;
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
        self.replace_inner(path, data).map_err(|err| {
            self.location
                .error(err, path, EditErrorKind::UnsupportedMember)
        })
    }

    fn replace_inner(&mut self, path: &str, data: impl Into<Vec<u8>>) -> Result<()> {
        let (index, _) = self.namespace.existing(&*self.backend, path)?;
        self.check_present(index, path)?;
        self.backend.can_replace(index)?;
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

    /// Enter an existing nested archive and stage changes in the same transaction.
    pub fn container(&mut self, path: &str) -> Result<&mut Self> {
        let location = self.location.clone();
        self.container_inner(path)
            .map_err(|err| location.error(err, path, EditErrorKind::InvalidArchive))
    }

    fn container_inner(&mut self, path: &str) -> Result<&mut Self> {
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
            self.backend.can_enter(index)?;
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
            let child = Self::open(source, range, location, self.depth - 1, budget)?;
            self.changes.insert(index, Edit::Container(Box::new(child)));
        }
        self.entered_child(index, path)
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
        self.backend.can_replace(target)?;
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
        !self.deleted.is_empty()
            || !self.additions.is_empty()
            || self.changes.values().any(Edit::changed)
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
            with_output_limit(out, remaining, |writer| {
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
