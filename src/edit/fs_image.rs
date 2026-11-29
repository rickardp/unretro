//! Exact-size edits of verified filesystem payload extents.
use super::{ArchiveEditor, MemberData, MemberName, Payload, budget::Budget};
use crate::{EditErrorKind, Error, Result};
use std::{collections::BTreeMap, io::Write, ops::Range};

pub(crate) struct Claims {
    bits: Vec<u8>,
    blocks: usize,
}
impl Claims {
    pub fn new(blocks: usize) -> Self {
        Self {
            bits: vec![0; blocks.div_ceil(8)],
            blocks,
        }
    }
    #[cfg(any(feature = "beos", feature = "dos"))]
    pub fn owns(&self, block: usize) -> bool {
        self.bits[block / 8] & (1 << (block % 8)) != 0
    }
    pub fn claim(&mut self, at: usize, count: usize) -> Result<()> {
        let end = at
            .checked_add(count)
            .filter(|&n| n <= self.blocks)
            .ok_or_else(|| Error::invalid_format("allocation outside volume"))?;
        for block in at..end {
            let mask = 1 << (block % 8);
            let b = &mut self.bits[block / 8];
            if *b & mask != 0 {
                return Err(Error::invalid_format("overlapping filesystem allocations"));
            }
            *b |= mask;
        }
        Ok(())
    }
}

pub(crate) struct FsEditor {
    files: Vec<(String, Option<Range<usize>>, bool)>,
}
impl FsEditor {
    pub fn new() -> Self {
        Self { files: Vec::new() }
    }
    pub fn push(
        &mut self,
        path: String,
        data: Option<Range<usize>>,
        dir: bool,
        budget: &mut Budget,
    ) -> Result<()> {
        budget.charge(1, path.len(), 0)?;
        self.files.push((path, data, dir));
        Ok(())
    }
}
impl ArchiveEditor for FsEditor {
    fn members(&self) -> Box<dyn Iterator<Item = MemberName<'_>> + '_> {
        Box::new(self.files.iter().map(|(path, _, dir)| MemberName {
            path,
            alternate: None,
            directory: *dir,
            lossless: !path.contains(char::REPLACEMENT_CHARACTER),
        }))
    }
    fn validate_add(&self, path: &str) -> Result<()> {
        Err(Error::edit(
            EditErrorKind::UnsupportedMember,
            path,
            "addition requires filesystem allocation",
        ))
    }
    fn can_replace(&self, i: usize) -> Result<()> {
        if self.files[i].1.is_none() {
            return Err(Error::edit(
                EditErrorKind::UnsupportedMember,
                &self.files[i].0,
                "protected, linked or non-contiguous filesystem object",
            ));
        }
        Ok(())
    }
    fn validate_size(&self, i: usize, len: usize) -> Result<()> {
        self.can_replace(i)?;
        if self.files[i].1.as_ref().unwrap().len() != len {
            return Err(Error::edit(
                EditErrorKind::UnsupportedMember,
                &self.files[i].0,
                "replacement must retain the file length",
            ));
        }
        Ok(())
    }
    fn member(&self, _: &[u8], i: usize, _: u64) -> Result<MemberData> {
        self.can_replace(i)?;
        Ok(MemberData::Range(self.files[i].1.clone().unwrap()))
    }
    fn write(
        &self,
        bytes: &[u8],
        changes: &BTreeMap<usize, Payload<'_>>,
        _: &[(String, Vec<u8>)],
        _deleted: &std::collections::BTreeSet<usize>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let mut patches = Vec::new();
        for (&i, p) in changes {
            self.validate_size(i, p.len())?;
            let range = self.files[i].1.clone().unwrap();
            if !range.is_empty() {
                patches.push((range, p));
            }
        }
        patches.sort_unstable_by_key(|(r, _)| r.start);
        let mut at = 0;
        for (r, p) in patches {
            if r.start < at {
                return Err(Error::invalid_format("aliased file extents"));
            }
            out.write_all(&bytes[at..r.start])?;
            p.write_to(out)?;
            at = r.end;
        }
        out.write_all(&bytes[at..])?;
        Ok(())
    }
}
