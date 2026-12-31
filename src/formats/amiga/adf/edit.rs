mod disk;
mod scan;

use super::*;
use crate::{
    EditErrorKind,
    edit::{
        ArchiveEditor, MemberData, MemberName, Payload,
        attributes::{AttributeEdits, FileAttributes, encode},
        budget::{Budget, limit_error},
    },
    sanitize_path_component,
};
use disk::Disk;
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Write,
};

// Longest name that AmigaDOS returns for an entry of a long name volume.
const MAX_NEW_LONG_NAME_LEN: usize = 107;
// Larger sizes are negative numbers to some software.
const MAX_FILE_SIZE: usize = i32::MAX as usize;

const T_CACHE: u32 = 33;
const OFF_OWN: usize = 4;
const OFF_COUNT: usize = 8;
const OFF_FIRST: usize = 16;
const OFF_CHECKSUM: usize = 20;
const OFF_PROTECTION: usize = 320;
const OFF_COMMENT: usize = 328;
const OFF_REAL_ENTRY: usize = 468;
const OFF_LINK_CHAIN: usize = 472;
const OFF_PARENT: usize = 500;
// Fields of the root block.
const OFF_VOLUME_DATE: usize = 472;
const OFF_USED_BLOCKS: usize = 468;

const OFF_DAYS: usize = 420;

// Long name volumes (DOS\6, DOS\7) keep an entry's name and comment as two
// counted strings back to back in one 112-byte field.
const T_COMMENT: u32 = 64;
const OFF_LONG_NAME_LEN: usize = 328;
const LONG_NAME_FIELD: usize = 112;
const MAX_COMMENT_LEN: usize = 79;
const OFF_COMMENT_BLOCK: usize = 440;
const OFF_LONG_DAYS: usize = 452;

const PROTECT_DELETE: u32 = 1;
const PROTECT_WRITE: u32 = 4;
const ARCHIVED: u32 = 16;

// Block 0 and 1 have no bit in the bitmap. The first long of a bitmap block is
// its checksum.
const RESERVED: u32 = 2;
const BITS_PER_BITMAP: u32 = 127 * 32;

fn invalid(reason: &str) -> Error {
    Error::invalid_format(format!("ADF: {reason}"))
}

/// The counted name of an entry block; `None` when empty or over-long.
fn entry_name(header: &[u8], long_names: bool) -> Option<&[u8]> {
    let name = raw_name(header, long_names);
    (!name.is_empty() && name.len() == stored_name_len(header, long_names)).then_some(name)
}

/// Length of the comment stored after a long name; `None` when it is invalid.
fn inline_comment_len(header: &[u8], name_len: usize) -> Option<usize> {
    let len = usize::from(header[OFF_LONG_NAME_LEN + 1 + name_len]);
    (len <= MAX_COMMENT_LEN && name_len + 2 + len <= LONG_NAME_FIELD).then_some(len)
}

fn comment_block_ok(b: &[u8], number: u32, entry: u32) -> bool {
    be32(b, OFF_TYPE) == T_COMMENT
        && checksum_ok(b)
        && be32(b, 4) == number
        && be32(b, 8) == entry
        && usize::from(b[OFF_TABLE]) <= MAX_COMMENT_LEN
}

struct Layout {
    // Blocks of the volume. The image can be longer.
    blocks: u32,
    root: u32,
    ffs: bool,
    international: bool,
    long_names: bool,
    cached: bool,
    bitmap: Vec<u32>,
}

impl Layout {
    fn data_start(&self) -> usize {
        if self.ffs { 0 } else { OFS_DATA_HEADER }
    }

    fn data_size(&self) -> usize {
        BLOCK_SIZE - self.data_start()
    }

    fn date_at(&self, block: u32) -> usize {
        if self.long_names && block != self.root {
            OFF_LONG_DAYS
        } else {
            OFF_DAYS
        }
    }

    fn name_at(&self) -> usize {
        if self.long_names {
            OFF_LONG_NAME_LEN
        } else {
            OFF_NAME_LEN
        }
    }

    fn fold(&self, c: u8) -> u8 {
        match c {
            b'a'..=b'z' => c - 32,
            0xe0..=0xfe if self.international && c != 0xf7 => c - 32,
            _ => c,
        }
    }

    // Offset of the slot of a name in the hash table of its directory.
    fn slot(&self, name: &[u8]) -> usize {
        let hash = name.iter().fold(name.len(), |hash, &c| {
            (hash * 13 + usize::from(self.fold(c))) & 0x7ff
        });
        OFF_TABLE + hash % TABLE_ENTRIES * 4
    }

    // Names are equal by the rule of the volume when their keys are. Keys are
    // in lower case, which the transaction needs to recognise fork paths.
    fn key(&self, path: &str) -> String {
        path.chars()
            .map(|c| match c {
                'A'..='Z' => c.to_ascii_lowercase(),
                '\u{c0}'..='\u{de}' if self.international && c != '\u{d7}' => {
                    char::from(c as u8 + 32)
                }
                _ => c,
            })
            .collect()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    File,
    Directory,
    Link,
}

struct Record {
    // As the reader shows it.
    name: String,
    addressable: bool,
    kind: Kind,
    block: u32,
    parent: u32,
    size: usize,
    data: Vec<u32>,
    // Extension blocks of a file, cache blocks of a directory.
    lists: Vec<u32>,
    comment: Option<u32>,
    // Protected against writing, itself or by a directory above it.
    locked: bool,
    // Itself protected against deletion.
    undeletable: bool,
    // A directory above it is protected against writing.
    inside_locked: bool,
}

struct Directory {
    block: u32,
    writable: bool,
}

pub(crate) struct AdfEditor {
    layout: Layout,
    // Every directory comes after its contents.
    records: Vec<Record>,
    // By key; the root is the empty one.
    directories: BTreeMap<String, Directory>,
    // Files and directories that hard links point at.
    linked: BTreeSet<u32>,
    used: Vec<bool>,
    // Counts the folders that a commit creates.
    budget: Budget,
}

fn latin1(name: &str) -> Vec<u8> {
    name.chars().filter_map(|c| u8::try_from(c).ok()).collect()
}

// A path inside `parent`, which is a key and empty for the root.
fn child_key(layout: &Layout, parent: &str, name: &str) -> String {
    join_path(parent, &layout.key(name))
}

impl AdfEditor {
    fn max_name(&self) -> usize {
        if self.layout.long_names {
            MAX_NEW_LONG_NAME_LEN
        } else {
            MAX_NAME_LEN
        }
    }

    // Directory caches store 16 bits.
    fn max_day(&self) -> u32 {
        if self.layout.cached {
            u16::MAX.into()
        } else {
            u32::MAX
        }
    }

    // The deepest stored directory above `path`, and the rest of the path.
    fn split_stored<'p>(&self, path: &'p str) -> (&Directory, &'p str) {
        path.rmatch_indices('/')
            .find_map(|(i, _)| {
                let directory = self.directories.get(&self.layout.key(&path[..i]))?;
                Some((directory, &path[i + 1..]))
            })
            .unwrap_or_else(|| (&self.directories[""], path))
    }

    fn check_links(&self, i: usize, edits_directory: bool) -> Result<()> {
        let r = &self.records[i];
        if r.kind == Kind::Link {
            return Err(Error::unsupported("Amiga link"));
        }
        if self.linked.contains(&r.block) {
            return Err(Error::unsupported(
                "Amiga file or folder with hard links to it",
            ));
        }
        if edits_directory && self.linked.contains(&r.parent) {
            return Err(Error::unsupported(
                "entry of an Amiga folder with hard links to it",
            ));
        }
        Ok(())
    }

    fn check_delete(&self, i: usize) -> Result<()> {
        self.check_links(i, true)?;
        let r = &self.records[i];
        if r.undeletable || r.inside_locked {
            return Err(Error::unsupported(
                "Amiga entry that is protected against deletion or in a write-protected folder",
            ));
        }
        Ok(())
    }

    fn add_entries(&self, disk: &mut Disk<'_>, adds: &[(String, Vec<u8>)]) -> Result<()> {
        let mut budget = self.budget.child();
        let mut created = BTreeMap::<String, u32>::new();
        for (path, data) in adds {
            let folder = path.ends_with('/');
            let mut parts = path.trim_end_matches('/').split('/').peekable();
            let mut parent = self.layout.root;
            let mut key = String::new();
            while let Some(name) = parts.next() {
                key = child_key(&self.layout, &key, name);
                let last = parts.peek().is_none();
                if last && !folder {
                    let block = disk.create(parent, &latin1(name), ST_FILE)?;
                    disk.store(block, &Payload::Slice(data), Vec::new(), Vec::new())?;
                    disk.cache_entry(parent, block)?;
                    continue;
                }
                let stored = self.directories.get(&key).map(|d| d.block);
                parent = if let Some(block) = stored.or_else(|| created.get(&key).copied()) {
                    block
                } else {
                    // The transaction counts what is staged on its own.
                    if !last {
                        budget.charge(1, key.len(), 0)?;
                    }
                    let block = disk.create(parent, &latin1(name), ST_USERDIR)?;
                    disk.cache_entry(parent, block)?;
                    created.insert(key.clone(), block);
                    block
                };
            }
        }
        Ok(())
    }
}

impl ArchiveEditor for AdfEditor {
    fn members(&self) -> Box<dyn Iterator<Item = MemberName<'_>> + '_> {
        Box::new(self.records.iter().map(|r| MemberName {
            path: &r.name,
            alternate: None,
            directory: r.kind == Kind::Directory,
            lossless: r.addressable,
        }))
    }
    fn key(&self, name: &str) -> String {
        self.layout.key(name)
    }
    fn validate_add(&self, path: &str) -> Result<()> {
        let fail = |reason: &str| Err(Error::edit(EditErrorKind::InvalidPath, path, reason));
        if path.split('/').count() > MAX_DIR_DEPTH as usize {
            return fail("folders are nested too deeply");
        }
        let (directory, rest) = self.split_stored(path);
        for name in rest.split('/') {
            if name
                .chars()
                .any(|c| u32::from(c) > 0xff || c.is_control() || c == ':')
            {
                return fail("expected names in Latin-1 without colons and control characters");
            }
            let (len, max) = (name.chars().count(), self.max_name());
            if len > max {
                return fail(&format!("names on this volume have up to {max} characters"));
            }
        }
        if !directory.writable {
            return fail("the folder is write-protected");
        }
        if self.linked.contains(&directory.block) {
            return fail("the folder has hard links to it");
        }
        Ok(())
    }
    fn validate_add_data(&self, _: &str, data: &[u8]) -> Result<()> {
        self.validate_size(0, data.len())
    }
    fn validate_add_directory(&self, path: &str) -> Result<()> {
        if path.split('/').count() >= MAX_DIR_DEPTH as usize {
            return Err(Error::edit(
                EditErrorKind::InvalidPath,
                path,
                "folders are nested too deeply",
            ));
        }
        Ok(())
    }
    fn can_delete_directory(&self, i: usize) -> Result<()> {
        self.check_delete(i)
    }
    fn can_delete(&self, i: usize) -> Result<()> {
        self.check_delete(i)
    }
    fn can_replace(&self, i: usize) -> Result<()> {
        self.check_links(i, false)?;
        if self.records[i].kind != Kind::File || self.records[i].locked {
            return Err(Error::unsupported(
                "directory or write-protected Amiga file",
            ));
        }
        Ok(())
    }
    fn validate_size(&self, _: usize, len: usize) -> Result<()> {
        if len > MAX_FILE_SIZE {
            return Err(limit_error("ADF file size"));
        }
        Ok(())
    }
    fn check_attributes(
        &self,
        _: &[u8],
        _: Option<usize>,
        attributes: &FileAttributes,
    ) -> Result<FileAttributes> {
        encode::check_modified(attributes, |time| encode::amiga(time, self.max_day()))
    }
    fn set_attributes(
        &self,
        mut archive: Vec<u8>,
        mut edits: AttributeEdits,
        budget: &mut Budget,
    ) -> Result<Vec<u8>> {
        let written = Self::open(&archive, budget)?;
        let mut disk = Disk::new(&written, &archive);
        for r in written.records.iter().filter(|r| r.kind == Kind::File) {
            let Some(time) = edits.take(&written, &r.name).and_then(|a| a.modified) else {
                continue;
            };
            // An equal time can hold more ticks than `time` tells.
            if header_time(disk.block(r.block), self.layout.long_names) != Some(time) {
                disk.set_date(r.block, encode::amiga(time, self.max_day())?);
                disk.cache_entry(r.parent, r.block)?;
            }
        }
        edits.finish()?;
        for (block, contents) in disk.finish()? {
            archive[block as usize * BLOCK_SIZE..][..BLOCK_SIZE].copy_from_slice(&*contents);
        }
        Ok(archive)
    }
    fn member(&self, bytes: &[u8], i: usize, limit: u64) -> Result<MemberData> {
        let r = &self.records[i];
        if r.kind != Kind::File {
            return Err(Error::unsupported("Amiga link or folder"));
        }
        if r.size as u64 > limit {
            return Err(limit_error("decoded ADF file"));
        }
        let mut contents = Vec::new();
        contents
            .try_reserve_exact(r.size)
            .map_err(|_| limit_error("decoded ADF file"))?;
        for &id in &r.data {
            let payload = &block(bytes, id).unwrap()[self.layout.data_start()..];
            contents.extend_from_slice(&payload[..payload.len().min(r.size - contents.len())]);
        }
        Ok(MemberData::Owned(contents))
    }
    fn write(
        &self,
        bytes: &[u8],
        changes: &BTreeMap<usize, Payload<'_>>,
        adds: &[(String, Vec<u8>)],
        deleted: &BTreeSet<usize>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let mut disk = Disk::new(self, bytes);
        // Contents go before their directory, as in `records`.
        for &i in deleted {
            disk.delete(&self.records[i])?;
        }
        // Free everything that can be freed before anything is allocated.
        disk.write_caches()?;
        for (&i, data) in changes {
            self.validate_size(i, data.len())?;
            disk.shrink(&self.records[i], data.len());
        }
        for (&i, data) in changes {
            let r = &self.records[i];
            disk.store(r.block, data, r.data.clone(), r.lists.clone())?;
            disk.cache_entry(r.parent, r.block)?;
        }
        self.add_entries(&mut disk, adds)?;
        let mut at = 0;
        for (block, contents) in disk.finish()? {
            let start = block as usize * BLOCK_SIZE;
            out.write_all(&bytes[at..start])?;
            out.write_all(&*contents)?;
            at = start + BLOCK_SIZE;
        }
        out.write_all(&bytes[at..])?;
        Ok(())
    }
}
