use super::super::edit_forks::check_no_fork;
use super::super::sit::{self, ForkInfo, SitEntry, SitFormat};
use super::records::{count, length, validate_component};
use crate::edit::attributes::{AttributeEdits, FileAttributes, encode};
use crate::edit::{
    ArchiveEditor, MemberData, MemberName, Payload,
    budget::{Budget, limit_error},
};
use crate::limits::OutputBudget;
use crate::{EditErrorKind, Error, Result};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    io::{self, Read, Seek, Write},
    ops::Range,
    rc::Rc,
    sync::Mutex,
};

const RESOURCE_SUFFIX: &str = "/..namedfork/rsrc";

struct Member {
    path: String,
    node: usize,
    fork: Option<usize>,
}

struct Node {
    entry: SitEntry,
    member: usize,
    header: Range<usize>,
    block: Range<usize>,
}

impl Node {
    fn forks(&self) -> [ForkInfo; 2] {
        [self.entry.data, self.entry.rsrc]
    }
}

pub(crate) struct Editor {
    format: SitFormat,
    nodes: Vec<Node>,
    members: Vec<Member>,
    folders: BTreeMap<String, usize>,
    // New ones that the transaction counts, folded like `folders`.
    staged: BTreeSet<String>,
    limit: u64,
    // Charged for created folders while writing; the transaction only counts
    // the files it is given.
    created: Mutex<Budget>,
}

// Folder paths leading to `path`, outermost first.
fn parents(path: &str) -> impl Iterator<Item = &str> {
    path.match_indices('/').map(|(end, _)| &path[..end])
}

fn file_name(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, name)| name)
}

pub(super) fn fork_range(fork: ForkInfo, bytes: &[u8]) -> Result<Range<usize>> {
    let start =
        usize::try_from(fork.offset).map_err(|_| Error::invalid_format("StuffIt fork offset"))?;
    let end = start
        .checked_add(fork.packed_len as usize)
        .filter(|&n| n <= bytes.len())
        .ok_or_else(|| Error::invalid_format("truncated StuffIt fork"))?;
    Ok(start..end)
}

impl Editor {
    pub(crate) fn open(bytes: &[u8], budget: &mut Budget) -> Result<Self> {
        let listing = sit::parse(bytes)?;
        let format = listing.format;
        if listing.incomplete {
            return Err(Error::invalid_format("incomplete StuffIt listing"));
        }
        format.check_archive(bytes, &listing.entries, &listing.findings)?;
        let mut nodes: Vec<Node> = Vec::new();
        let mut members: Vec<Member> = Vec::new();
        let mut folders = BTreeMap::new();
        let mut extents = Vec::new();
        for entry in listing.entries {
            validate_component(&entry.name)?;
            let (header, block) = format.record_ranges(bytes, &entry)?;
            let mut end = block.end;
            for fork in [entry.data, entry.rsrc] {
                end = end.max(fork_range(fork, bytes)?.end);
            }
            extents.push(header.start..end);
            let path = if let Some(parent) = entry.parent {
                format!("{}/{}", members[nodes[parent].member].path, entry.name)
            } else {
                entry.name.clone()
            };
            let member = members.len();
            let node = nodes.len();
            if entry.is_folder {
                budget.charge(1, path.len(), 0)?;
                if folders.insert(path.to_lowercase(), node).is_some() {
                    return Err(Error::edit(
                        EditErrorKind::Ambiguous,
                        &path,
                        "duplicate StuffIt folder",
                    ));
                }
                members.push(Member {
                    path,
                    node,
                    fork: None,
                });
            } else {
                let resource = format!("{path}{RESOURCE_SUFFIX}");
                budget.charge(2, path.len() + resource.len(), 0)?;
                members.push(Member {
                    path,
                    node,
                    fork: Some(0),
                });
                members.push(Member {
                    path: resource,
                    node,
                    fork: Some(1),
                });
            }
            nodes.push(Node {
                entry,
                member,
                header,
                block,
            });
        }
        format.check_extents(bytes, extents)?;
        Ok(Self {
            format,
            nodes,
            members,
            folders,
            staged: BTreeSet::new(),
            limit: budget.max_output_bytes().min(u64::from(u32::MAX)),
            created: Mutex::new(budget.child()),
        })
    }

    fn missing_folders<'a>(&self, path: &'a str) -> impl Iterator<Item = &'a str> {
        parents(path).filter(|folder| !self.folders.contains_key(&folder.to_lowercase()))
    }

    // A fresh budget without the charges of an earlier write.
    fn charge_created(&self, members: usize, names: usize) -> Result<()> {
        let mut created = self.created.lock().unwrap();
        *created = created.child();
        created.charge(members, names, 0)
    }

    fn fork(&self, i: usize) -> Result<ForkInfo> {
        let m = &self.members[i];
        let slot = m.fork.ok_or_else(|| Error::unsupported("StuffIt folder"))?;
        Ok(self.nodes[m.node].forks()[slot])
    }
}

pub(super) struct Record<'a> {
    pub(super) header: Vec<u8>,
    pub(super) block: Vec<u8>,
    packed: [Payload<'a>; 2],
    pub(super) children: Vec<usize>,
    pub(super) parent: Option<usize>,
    // Include the entire subtree and its closing marker.
    pub(super) size: u64,
    pub(super) plain: u64,
    padding: [u64; 2],
    pub(super) folder: bool,
}

impl ArchiveEditor for Editor {
    fn has_resource_forks(&self) -> bool {
        true
    }
    fn key(&self, path: &str) -> String {
        path.to_lowercase()
    }
    fn members(&self) -> Box<dyn Iterator<Item = MemberName<'_>> + '_> {
        Box::new(self.members.iter().map(|m| MemberName {
            path: &m.path,
            alternate: None,
            directory: m.fork.is_none(),
            lossless: true,
        }))
    }
    fn validate_add(&self, path: &str) -> Result<()> {
        let file = path.strip_suffix(RESOURCE_SUFFIX).unwrap_or(path);
        if parents(file).count() > self.format.max_folders() {
            return Err(Error::edit(
                EditErrorKind::InvalidPath,
                path,
                "StuffIt folders nested too deeply",
            ));
        }
        let (mut missing, mut names) = (0, 0);
        for folder in self.missing_folders(file) {
            self.format.validate_new_name(file_name(folder))?;
            if !self.staged.contains(&folder.to_lowercase()) {
                missing += 1;
                names += folder.len();
            }
        }
        self.format.validate_new_name(file_name(file))?;
        if missing != 0 {
            // Check that the folders fit together with the file, then release
            // them: they may be shared, so `write` counts them.
            self.charge_created(missing + 1, names + path.len())?;
            self.charge_created(0, 0)?;
        }
        Ok(())
    }
    fn validate_add_data(&self, path: &str, data: &[u8]) -> Result<()> {
        let file = path.strip_suffix(RESOURCE_SUFFIX).unwrap_or(path);
        let records = self
            .missing_folders(file)
            .map(|folder| {
                self.format.record_len(file_name(folder)) + self.format.marker_len() as u64
            })
            .sum::<u64>()
            + self.format.record_len(file_name(file));
        if self.format.root_len() as u64 + records + data.len() as u64 > self.limit {
            return Err(limit_error("StuffIt archive size"));
        }
        Ok(())
    }
    fn validate_add_directory(&self, path: &str) -> Result<()> {
        // Also a new empty folder leaves room for a file.
        if parents(path).count() + 1 > self.format.max_folders() {
            return Err(Error::edit(
                EditErrorKind::InvalidPath,
                path,
                "StuffIt folders nested too deeply",
            ));
        }
        check_no_fork(path)
    }
    fn directory_staged(&mut self, path: &str) {
        self.staged.insert(path.to_lowercase());
    }
    fn can_delete_directory(&self, _: usize) -> Result<()> {
        Ok(())
    }
    fn allows_fork_add(&self) -> bool {
        true
    }
    fn can_set_attributes(&self, i: usize) -> Result<()> {
        self.fork(i).map(|_| ())
    }
    fn check_attributes(
        &self,
        _: &[u8],
        _: Option<usize>,
        attributes: &FileAttributes,
    ) -> Result<FileAttributes> {
        encode::check_mac(attributes, true)
    }
    fn set_attributes(
        &self,
        mut archive: Vec<u8>,
        mut edits: AttributeEdits,
        budget: &mut Budget,
    ) -> Result<Vec<u8>> {
        let written = Self::open(&archive, budget)?;
        for node in written.nodes.iter().filter(|n| !n.entry.is_folder) {
            let Some(attributes) = edits.take(&written, &written.members[node.member].path) else {
                continue;
            };
            // The block follows the header, empty in classic archives.
            let record = &mut archive[node.header.start..node.block.end];
            let (header, block) = record.split_at_mut(node.header.len());
            written.format.set_attributes(header, block, &attributes)?;
        }
        edits.finish()?;
        Ok(archive)
    }
    fn can_delete(&self, i: usize) -> Result<()> {
        self.fork(i).map(|_| ())
    }
    fn delete_covers(&self, i: usize) -> Option<usize> {
        (self.members[i].fork == Some(0)).then_some(i + 1)
    }
    fn can_replace(&self, i: usize) -> Result<()> {
        if !matches!(self.fork(i)?.method, 0..=3 | 13..=15) {
            return Err(Error::edit(
                EditErrorKind::UnsupportedMember,
                &self.members[i].path,
                "unknown StuffIt fork method",
            ));
        }
        Ok(())
    }
    fn member(&self, bytes: &[u8], i: usize, limit: u64) -> Result<MemberData> {
        let fork = self.fork(i)?;
        if fork.method == 0 {
            let range = fork_range(fork, bytes)?;
            if fork.packed_len != fork.unpacked_len
                || sit::crc16(&bytes[range.clone()]) != fork.checksum
            {
                return Err(Error::invalid_format("invalid stored StuffIt fork"));
            }
            return Ok(MemberData::Range(range));
        }
        if u64::from(fork.unpacked_len) > limit {
            return Err(limit_error("decoded StuffIt fork"));
        }
        Ok(MemberData::Owned(sit::read_fork(
            bytes,
            &fork,
            &mut OutputBudget::for_input(bytes.len(), super::BUDGET_RATIO),
        )?))
    }
    fn write(
        &self,
        bytes: &[u8],
        changes: &BTreeMap<usize, Payload<'_>>,
        additions: &[(String, Vec<u8>)],
        deleted: &std::collections::BTreeSet<usize>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let spool = Rc::new(RefCell::new(tempfile::spooled_tempfile(64 * 1024)));
        let mut remaining = self.limit;
        let mut verification = OutputBudget::for_input(bytes.len(), super::BUDGET_RATIO);
        let mut records = Vec::with_capacity(self.nodes.len() + additions.len());
        let mut padding_fork = None;
        let mut new_indices = vec![0; self.nodes.len()];
        for (old_index, node) in self.nodes.iter().enumerate() {
            if deleted.contains(&node.member) {
                continue;
            }
            new_indices[old_index] = records.len();
            let mut rec = Record {
                folder: node.entry.is_folder,
                header: bytes[node.header.clone()].to_vec(),
                block: bytes[node.block.clone()].to_vec(),
                packed: [Payload::Slice(&[]), Payload::Slice(&[])],
                children: Vec::new(),
                parent: node.entry.parent.map(|i| new_indices[i]),
                size: 0,
                plain: 0,
                padding: [0; 2],
            };
            if !node.entry.is_folder {
                for (slot, fork) in node.forks().into_iter().enumerate() {
                    if deleted.contains(&(node.member + slot)) {
                        self.format.remove_resource(&mut rec);
                        continue;
                    }
                    let mut plain = fork.unpacked_len;
                    let change = changes.get(&(node.member + slot));
                    let packed = if let Some(p) = change {
                        super::pack::verify_method14(bytes, &fork, &mut verification)?;
                        plain = length(p.len())?;
                        let packed = if fork.method == 0 {
                            p.clone()
                        } else {
                            let mut temp = spool.borrow_mut();
                            let start = temp.stream_position()? as usize;
                            crate::edit::with_output_limit(&mut *temp, &mut remaining, |w| {
                                super::pack::pack_payload(fork.method, p, w)
                            })?;
                            let end = temp.stream_position()? as usize;
                            Payload::Spool {
                                file: spool.clone(),
                                range: start..end,
                            }
                        };
                        let crc = if fork.method == 15 {
                            0
                        } else {
                            super::pack::checksum(p)?
                        };
                        self.format
                            .set_fork(&mut rec, slot, plain, length(packed.len())?, crc);
                        packed
                    } else {
                        Payload::Slice(&bytes[fork_range(fork, bytes)?])
                    };
                    if plain != 0
                        && (matches!(fork.method, 1..=3 | 13 | 15)
                            || (fork.method == 14 && change.is_some()))
                        && (padding_fork.is_none() || change.is_some())
                    {
                        padding_fork = Some((records.len(), slot));
                    }
                    rec.plain += u64::from(plain);
                    rec.packed[slot] = packed;
                }
            }
            records.push(rec);
        }
        let forks: BTreeMap<_, _> = additions
            .iter()
            .filter_map(|(path, data)| Some((path.strip_suffix(RESOURCE_SUFFIX)?, data)))
            .map(|(owner, data)| (self.key(owner), data))
            .collect();
        let mut created = BTreeMap::new();
        // Without folders staged on their own, which the transaction counts.
        let (mut implied, mut implied_names) = (0, 0);
        for (path, data) in additions {
            if path.ends_with(RESOURCE_SUFFIX) {
                continue;
            }
            let mut parent = None;
            for folder in parents(path) {
                let key = folder.to_lowercase();
                let known = self.folders.get(&key).map(|&node| new_indices[node]);
                if let Some(index) = known.or_else(|| created.get(&key).copied()) {
                    parent = Some(index);
                    continue;
                }
                let (header, block) = self.format.new_folder(file_name(folder));
                implied += 1;
                implied_names += folder.len();
                created.insert(key, records.len());
                records.push(Record {
                    header,
                    folder: true,
                    block,
                    packed: [Payload::Slice(&[]), Payload::Slice(&[])],
                    children: Vec::new(),
                    parent: parent.replace(records.len()),
                    size: 0,
                    plain: 0,
                    padding: [0; 2],
                });
            }
            if let Some(folder) = path.strip_suffix('/') {
                implied -= 1;
                implied_names -= folder.len();
                continue;
            }
            let (header, block) = self.format.new_file(file_name(path));
            let plain = length(data.len())?;
            let resource = forks.get(&self.key(path)).map_or(&[][..], |fork| fork);
            let resource_len = length(resource.len())?;
            let mut rec = Record {
                header,
                folder: false,
                block,
                packed: [Payload::Slice(data), Payload::Slice(resource)],
                children: Vec::new(),
                parent,
                size: 0,
                plain: u64::from(plain) + u64::from(resource_len),
                padding: [0; 2],
            };
            self.format
                .set_fork(&mut rec, 0, plain, plain, sit::crc16(data));
            if !resource.is_empty() {
                let crc = sit::crc16(resource);
                self.format
                    .set_fork(&mut rec, 1, resource_len, resource_len, crc);
            }
            records.push(rec);
        }
        self.charge_created(implied, implied_names)?;
        let mut roots = Vec::new();
        for i in 0..records.len() {
            let r = &mut records[i];
            r.size = (r.header.len() + r.block.len()) as u64
                + r.packed.iter().map(|p| p.len() as u64).sum::<u64>();
            if r.folder {
                r.size += self.format.marker_len() as u64;
            }
            if let Some(parent) = r.parent {
                records[parent].children.push(i);
            } else {
                roots.push(i);
            }
        }
        pad_to_read_budget(self.format, &mut records, padding_fork)?;
        let start = self.format.root_len();
        let mut size = start as u64;
        for i in (0..records.len()).rev() {
            let r = &records[i];
            let (subtree, plain) = (r.size, r.plain);
            if r.folder {
                count(r.children.len())?;
            }
            if let Some(parent) = r.parent {
                records[parent].size += subtree;
                records[parent].plain += plain;
            } else {
                size += subtree;
            }
        }
        if size > self.limit {
            return Err(limit_error("StuffIt archive size"));
        }
        self.format.check_path_size(&records, size)?;
        let root = self.format.root(bytes, size as u32, count(roots.len())?);
        out.write_all(&root)?;
        write_chain(self.format, &mut records, &roots, start as u32, 0, out)
    }
}

fn pad_to_read_budget(
    format: SitFormat,
    records: &mut [Record<'_>],
    fork: Option<(usize, usize)>,
) -> Result<()> {
    let plain: u64 = records.iter().map(|r| r.plain).sum();
    if plain > crate::MAX_DECOMPRESSED_SIZE {
        return Err(limit_error("decoded StuffIt archive"));
    }
    if plain <= crate::limits::BUDGET_FLOOR {
        return Ok(());
    }
    let packed = format.root_len() as u64 + records.iter().map(|r| r.size).sum::<u64>();
    let padding = plain.div_ceil(super::BUDGET_RATIO).saturating_sub(packed);
    if padding != 0 {
        // Compressed methods allow trailing unused packed bytes (containers.md §2.2).
        let (index, slot) = fork.ok_or_else(|| limit_error("StuffIt reader expansion ratio"))?;
        let record = &mut records[index];
        let packed_len = u32::try_from(record.packed[slot].len() as u64 + padding)
            .map_err(|_| limit_error("StuffIt packed fork size"))?;
        format.set_packed_len(record, slot, packed_len);
        record.padding[slot] = padding;
        record.size += padding;
    }
    Ok(())
}

fn write_chain(
    format: SitFormat,
    records: &mut [Record<'_>],
    indices: &[usize],
    mut at: u32,
    parent: u32,
    out: &mut dyn Write,
) -> Result<()> {
    let mut prev = parent;
    for (position, &i) in indices.iter().enumerate() {
        let r = &mut records[i];
        let after = at + r.size as u32;
        let next = if position + 1 < indices.len() || parent != 0 {
            after
        } else {
            0
        };
        let child = at + (r.header.len() + r.block.len()) as u32;
        format.link_record(r, prev, next, parent, child)?;
        out.write_all(&r.header)?;
        out.write_all(&r.block)?;
        for slot in [1, 0] {
            r.packed[slot].write_to(out)?;
            if r.padding[slot] != 0 {
                io::copy(&mut io::repeat(0).take(r.padding[slot]), out)?;
            }
        }
        if r.folder {
            let children = std::mem::take(&mut r.children);
            write_chain(format, records, &children, child, at, out)?;
        }
        prev = at;
        at = after;
    }
    if parent != 0 {
        let marker = format.marker(prev, parent);
        out.write_all(&marker)?;
    }
    Ok(())
}
