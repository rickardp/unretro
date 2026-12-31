//! What tells HFS and HFS Plus apart.
use super::{
    MacFields, big,
    btree::Keys,
    invalid, long,
    space::{Extent, blocks},
    word,
};
use crate::Result;
use std::ops::Range;

// Kinds of catalog records.
pub(super) const FOLDER: u8 = 1;
pub(super) const FILE: u8 = 2;
pub(super) const FOLDER_THREAD: u8 = 3;
pub(super) const FILE_THREAD: u8 = 4;

/// Where a header or file record describes a fork.
#[derive(Clone, Copy)]
pub(super) struct ForkFields {
    pub size: usize,
    /// The allocated size, in bytes on HFS and in blocks on HFS Plus.
    pub allocated: Option<usize>,
    /// The first block, which HFS stores a second time.
    pub first: Option<usize>,
    pub extents: usize,
}

/// Offsets in the master directory block or volume header.
pub(super) struct Header {
    pub size: usize,
    pub files: usize,
    pub folders: usize,
    pub free: usize,
    pub next_id: usize,
    /// Numbers of files and folders in the root.
    pub root: Option<[usize; 2]>,
    /// IDs of folders that a system starts up from or opens.
    pub startup: Range<usize>,
    /// Fields that the alternate copy shares.
    pub fixed: &'static [Range<usize>],
    pub catalog: ForkFields,
    pub catalog_clump: usize,
    pub extents: ForkFields,
    pub extents_clump: usize,
}

pub(super) struct Names {
    /// The name as stored, or `None` if a volume cannot hold it.
    pub encode: fn(&str) -> Option<Vec<u8>>,
    pub decode: fn(&[u8]) -> Option<String>,
    /// One spelling for all paths that a volume takes as the same.
    pub fold: fn(&str) -> String,
    /// What `encode` takes.
    pub rule: &'static str,
    /// The longest path that readers show, in bytes as stored.
    pub max_path: usize,
}

pub(super) struct Format {
    /// HFS Plus: numbers of blocks take 32 bits, sizes of forks 64, and
    /// characters, lengths and kinds of records 16.
    pub wide: bool,
    pub catalog: Keys,
    pub extents: Keys,
    /// Number of extents in a record.
    pub inline: usize,
    pub header: Header,
    pub names: Names,
    pub folder_size: usize,
    pub folder_id: usize,
    pub file_size: usize,
    pub file_id: usize,
    pub forks: [ForkFields; 2],
    pub fields: MacFields,
    pub max_fork: usize,
    /// File types that turn a file into a link.
    pub link_types: &'static [[u8; 4]],
}

/// How extent records name the two forks.
pub(super) const FORK_KINDS: [u8; 2] = [0, 0xff];

impl Format {
    /// Read a number of blocks or items.
    pub fn number(&self, b: &[u8], at: usize) -> usize {
        if self.wide { long(b, at) } else { word(b, at) }
    }
    pub fn number_at(&self, at: usize) -> Range<usize> {
        at..at + if self.wide { 4 } else { 2 }
    }
    pub fn fork_size(&self, b: &[u8], fork: ForkFields) -> Result<usize> {
        if self.wide {
            big(b, fork.size)
        } else {
            Ok(long(b, fork.size))
        }
    }
    pub fn allocated(&self, b: &[u8], fork: ForkFields, block: usize) -> Result<Option<usize>> {
        let unit = if self.wide { block } else { 1 };
        fork.allocated
            .map(|at| long(b, at).checked_mul(unit).ok_or_else(invalid))
            .transpose()
    }

    /// Bytes that an extent record takes.
    pub fn extents_size(&self) -> usize {
        self.inline * if self.wide { 8 } else { 4 }
    }
    pub fn read_extents(&self, b: &[u8]) -> Result<Vec<Extent>> {
        let width = self.extents_size() / self.inline;
        let all = b.get(..self.extents_size()).ok_or_else(invalid)?;
        let all = all
            .chunks_exact(width)
            .map(|e| (self.number(e, 0) as u32, self.number(e, width / 2) as u32));
        let extents: Vec<_> = all.clone().take_while(|&(_, len)| len != 0).collect();
        if all.skip(extents.len()).any(|(_, len)| len != 0) {
            return Err(invalid());
        }
        Ok(extents)
    }
    pub fn extent_record(&self, extents: &[Extent]) -> Vec<u8> {
        let mut record = Vec::with_capacity(self.extents_size());
        for &(start, len) in extents {
            for n in [start, len] {
                record.extend(&n.to_be_bytes()[if self.wide { 0 } else { 2 }..]);
            }
        }
        record.resize(self.extents_size(), 0);
        record
    }
    /// Describe a fork, but for the extents that do not fit.
    pub fn put_fork(
        &self,
        record: &mut [u8],
        fork: ForkFields,
        size: usize,
        block: usize,
        extents: &[Extent],
    ) -> Result<()> {
        if self.wide {
            record[fork.size..fork.size + 8].copy_from_slice(&(size as u64).to_be_bytes());
        } else {
            put_long(record, fork.size, size)?;
        }
        if let Some(at) = fork.allocated {
            let unit = if self.wide { 1 } else { block };
            put_long(record, at, blocks(extents) as usize * unit)?;
        }
        // Some systems leave it at zero.
        if let Some(at) = fork.first.filter(|&at| word(record, at) != 0) {
            let start = extents.first().map_or(0, |&(start, _)| start as u16);
            record[at..at + 2].copy_from_slice(&start.to_be_bytes());
        }
        let inline = self.extent_record(&extents[..extents.len().min(self.inline)]);
        record[fork.extents..fork.extents + inline.len()].copy_from_slice(&inline);
        Ok(())
    }

    /// The length of a name as stored, in front of it.
    fn name_len(&self, name: &[u8]) -> Vec<u8> {
        if self.wide {
            (name.len() as u16 / 2).to_be_bytes().to_vec()
        } else {
            vec![name.len() as u8]
        }
    }
    fn read_name<'b>(&self, b: &'b [u8], at: usize) -> Option<&'b [u8]> {
        let b = b.get(at..)?;
        if self.wide {
            let len = usize::from(u16::from_be_bytes([*b.first()?, *b.get(1)?]));
            b.get(2..2 + 2 * len)
        } else {
            b.get(1..1 + usize::from(*b.first()?))
        }
    }

    pub fn catalog_key(&self, parent: u32, name: &[u8]) -> Vec<u8> {
        let mut key = if self.wide {
            (6 + name.len() as u16).to_be_bytes().to_vec()
        } else {
            vec![6 + name.len() as u8, 0]
        };
        key.extend(parent.to_be_bytes());
        key.extend(self.name_len(name));
        key.extend(name);
        key
    }
    /// The parent and name of a catalog key.
    pub fn split_key<'k>(&self, key: &'k [u8]) -> Option<(u32, &'k [u8])> {
        let parent = key.get(2..6)?;
        Some((long(parent, 0) as u32, self.read_name(key, 6)?))
    }
    /// The key of an extent record that starts with block `first` of a fork.
    pub fn extents_key(&self, (id, kind): (u32, u8), first: u32) -> Vec<u8> {
        let mut key = if self.wide {
            vec![0, 10, kind, 0]
        } else {
            vec![7, kind]
        };
        key.extend(id.to_be_bytes());
        key.extend(&first.to_be_bytes()[if self.wide { 0 } else { 2 }..]);
        key
    }
    pub fn split_extents_key(&self, key: &[u8]) -> Option<((u32, u8), u32)> {
        let (kind, id, len) = if self.wide { (2, 4, 12) } else { (1, 2, 8) };
        let kind = *key.get(kind)?;
        if key.len() != len || !FORK_KINDS.contains(&kind) {
            return None;
        }
        Some((
            (long(key, id) as u32, kind),
            self.number(key, id + 4) as u32,
        ))
    }

    pub fn kind(&self, record: &[u8]) -> u8 {
        match (self.wide, record) {
            (true, &[0, kind, ..]) | (false, &[kind, ..]) => kind,
            _ => 0,
        }
    }
    /// An empty record of this kind.
    pub fn record(&self, kind: u8, len: usize) -> Vec<u8> {
        let mut record = vec![0; len];
        record[usize::from(self.wide)] = kind;
        record
    }
    pub fn thread(&self, kind: u8, parent: u32, name: &[u8]) -> Result<Vec<u8>> {
        let (mut record, at) = if self.wide {
            (self.record(kind, 8), 4)
        } else {
            (self.record(kind, 14), 10)
        };
        put_long(&mut record, at, parent as usize)?;
        record.extend(self.name_len(name));
        record.extend(name);
        if !self.wide {
            record.resize(46, 0);
        }
        Ok(record)
    }
    /// The parent and name in a thread record.
    pub fn split_thread(&self, record: &[u8]) -> (u32, Vec<u8>) {
        let (parent, name) = if self.wide { (4, 8) } else { (10, 14) };
        let name = self.read_name(record, name).unwrap_or_default();
        let parent = record.get(parent..parent + 4).map_or(0, |b| long(b, 0));
        (parent as u32, name.to_vec())
    }
}

pub(super) fn put_long(target: &mut [u8], at: usize, value: usize) -> Result<()> {
    let value = u32::try_from(value).map_err(|_| invalid())?;
    target[at..at + 4].copy_from_slice(&value.to_be_bytes());
    Ok(())
}
