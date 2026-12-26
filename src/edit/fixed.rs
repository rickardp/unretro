//! Edits disjoint, fixed-position records while preserving offsets and opaque bytes.
use super::{
    ArchiveEditor, MemberData, MemberName, Payload,
    budget::{Budget, limit_error},
};
use crate::{EditErrorKind, Error, Result};
use std::{
    collections::BTreeMap,
    io::{self, Write},
    ops::Range,
};

type LeafValidator = fn(&[u8]) -> Result<()>;

pub(crate) struct FixedEditor {
    records: Vec<(String, Range<usize>)>,
    // Listed by the reader but not editable; indexed after `records`.
    #[cfg(any(feature = "dos", feature = "macintosh"))]
    unsupported: Vec<String>,
    xor: u8,
    forks: bool,
    case_sensitive: bool,
    leaf_validator: Option<LeafValidator>,
}

impl FixedEditor {
    pub(crate) fn new(xor: u8) -> Self {
        Self {
            records: Vec::new(),
            #[cfg(any(feature = "dos", feature = "macintosh"))]
            unsupported: Vec::new(),
            xor,
            forks: false,
            case_sensitive: false,
            leaf_validator: None,
        }
    }

    #[cfg(feature = "macintosh")]
    pub(crate) fn for_forks(case_sensitive: bool) -> Self {
        Self {
            forks: true,
            case_sensitive,
            ..Self::new(0)
        }
    }

    #[cfg(feature = "game")]
    pub(crate) fn for_leaves(validator: LeafValidator) -> Self {
        Self {
            leaf_validator: Some(validator),
            ..Self::new(0)
        }
    }

    // Callers supply validated ranges in ascending physical order.
    pub(crate) fn push(
        &mut self,
        name: String,
        range: Range<usize>,
        budget: &mut Budget,
    ) -> Result<()> {
        if self
            .records
            .last()
            .is_some_and(|(_, r)| r.end > range.start)
        {
            return Err(Error::invalid_format("overlapping records"));
        }
        budget.charge(1, name.len(), 0)?;
        self.records.push((name, range));
        Ok(())
    }

    #[cfg(any(feature = "dos", feature = "macintosh"))]
    pub(crate) fn push_unsupported(&mut self, name: String, budget: &mut Budget) -> Result<()> {
        budget.charge(1, name.len(), 0)?;
        self.unsupported.push(name);
        Ok(())
    }

    fn record(&self, index: usize) -> Result<&(String, Range<usize>)> {
        self.records
            .get(index)
            .ok_or_else(|| Error::unsupported("stored encoding of this record cannot be edited"))
    }
}

impl ArchiveEditor for FixedEditor {
    fn members(&self) -> Box<dyn Iterator<Item = MemberName<'_>> + '_> {
        let names = self.records.iter().map(|(name, _)| name);
        #[cfg(any(feature = "dos", feature = "macintosh"))]
        let names = names.chain(&self.unsupported);
        Box::new(names.map(|name| MemberName {
            path: name,
            alternate: None,
            directory: false,
            lossless: true,
        }))
    }
    fn has_resource_forks(&self) -> bool {
        self.forks
    }
    fn key(&self, name: &str) -> String {
        if self.case_sensitive {
            name.to_owned()
        } else {
            name.to_ascii_lowercase()
        }
    }
    fn validate_add(&self, path: &str) -> Result<()> {
        Err(Error::edit(
            EditErrorKind::UnsupportedMember,
            path,
            "adding a record changes the container layout",
        ))
    }
    fn can_replace(&self, index: usize) -> Result<()> {
        self.record(index).map(|_| ())
    }
    fn validate_size(&self, i: usize, len: usize) -> Result<()> {
        let (name, range) = self.record(i)?;
        if range.len() != len {
            return Err(Error::edit(
                EditErrorKind::UnsupportedMember,
                name,
                "replacement must preserve the record size",
            ));
        }
        Ok(())
    }
    fn validate_data(&self, index: usize, bytes: &[u8]) -> Result<()> {
        self.validate_size(index, bytes.len())?;
        if let Some(check) = self.leaf_validator {
            check(bytes)?;
        }
        Ok(())
    }
    fn can_enter(&self, index: usize) -> Result<()> {
        self.record(index)?;
        if self.leaf_validator.is_some() {
            return Err(Error::unsupported("record is a leaf payload"));
        }
        Ok(())
    }
    fn member(&self, bytes: &[u8], i: usize, limit: u64) -> Result<MemberData> {
        let range = self.record(i)?.1.clone();
        if self.xor == 0 {
            return Ok(MemberData::Range(range));
        }
        if range.len() as u64 > limit {
            return Err(limit_error("decoded record"));
        }
        Ok(MemberData::Owned(
            bytes[range].iter().map(|b| b ^ self.xor).collect(),
        ))
    }
    fn write(
        &self,
        bytes: &[u8],
        changes: &BTreeMap<usize, Payload<'_>>,
        _: &[(String, Vec<u8>)],
        _deleted: &std::collections::BTreeSet<usize>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let mut cursor = 0;
        for (&i, payload) in changes {
            self.validate_size(i, payload.len())?;
            let range = &self.records[i].1;
            out.write_all(&bytes[cursor..range.start])?;
            if self.xor == 0 {
                payload.write_to(out)?;
            } else {
                payload.write_to(&mut XorWriter(out, self.xor))?;
            }
            cursor = range.end;
        }
        out.write_all(&bytes[cursor..])?;
        Ok(())
    }
}

struct XorWriter<'a>(&'a mut dyn Write, u8);
impl Write for XorWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let mut chunk = [0u8; 8192];
        let len = bytes.len().min(chunk.len());
        for (dst, src) in chunk.iter_mut().zip(bytes) {
            *dst = *src ^ self.1;
        }
        self.0.write(&chunk[..len])
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}
