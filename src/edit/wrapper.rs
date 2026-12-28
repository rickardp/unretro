use super::attributes::{AttributeEdits, FileAttributes, unsupported};
use super::{ArchiveEditor, MemberData, MemberName, Payload, budget::Budget};
use crate::{EditErrorKind, Error, Result};
use std::{collections::BTreeMap, io::Write};

pub(crate) trait WrapperCodec: Send + Sync {
    fn decode(&self, bytes: &[u8], limit: u64) -> Result<Vec<u8>>;
    /// Whether the stream header can hold this modification time.
    fn check_modified(&self, _time: crate::Timestamp) -> Result<()> {
        Err(unsupported(
            "compression stream stores no modification time",
        ))
    }
    /// Store a time that `check_modified` accepts.
    fn set_modified(&self, _archive: &mut [u8], time: crate::Timestamp) -> Result<()> {
        self.check_modified(time)
    }
    fn encode(&self, bytes: &[u8], payload: &Payload<'_>, out: &mut dyn Write) -> Result<()>;
}

pub(crate) struct SingleMember<C> {
    name: String,
    lossless: bool,
    codec: C,
}

impl<C: WrapperCodec> SingleMember<C> {
    pub(crate) fn new(name: String, lossless: bool, codec: C, budget: &mut Budget) -> Result<Self> {
        budget.charge(1, name.len(), 0)?;
        Ok(Self {
            name,
            lossless,
            codec,
        })
    }
}

impl<C: WrapperCodec> ArchiveEditor for SingleMember<C> {
    fn members(&self) -> Box<dyn Iterator<Item = MemberName<'_>> + '_> {
        Box::new(std::iter::once(MemberName {
            path: &self.name,
            alternate: None,
            directory: false,
            lossless: self.lossless,
        }))
    }

    fn validate_add(&self, path: &str) -> Result<()> {
        Err(Error::edit(
            EditErrorKind::UnsupportedMember,
            path,
            "compression stream holds one file",
        ))
    }

    fn check_attributes(
        &self,
        _: &[u8],
        _: Option<usize>,
        attributes: &FileAttributes,
    ) -> Result<FileAttributes> {
        if let Some(time) = attributes.modified {
            self.codec.check_modified(time)?;
        }
        Ok(FileAttributes {
            modified: None,
            ..*attributes
        })
    }

    fn set_attributes(
        &self,
        mut archive: Vec<u8>,
        mut edits: AttributeEdits,
        _: &mut Budget,
    ) -> Result<Vec<u8>> {
        if let Some(time) = edits.take(self, &self.name).and_then(|a| a.modified) {
            self.codec.set_modified(&mut archive, time)?;
        }
        edits.finish()?;
        Ok(archive)
    }

    fn can_replace(&self, index: usize) -> Result<()> {
        debug_assert_eq!(index, 0);
        Ok(())
    }

    fn member(&self, bytes: &[u8], _: usize, limit: u64) -> Result<MemberData> {
        self.codec.decode(bytes, limit).map(MemberData::Owned)
    }

    fn write(
        &self,
        bytes: &[u8],
        changes: &BTreeMap<usize, Payload<'_>>,
        _: &[(String, Vec<u8>)],
        _deleted: &std::collections::BTreeSet<usize>,
        out: &mut dyn Write,
    ) -> Result<()> {
        self.codec.encode(bytes, &changes[&0], out)
    }
}
