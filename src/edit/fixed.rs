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
    // What follows the samples in the WAVE file a record is read and replaced
    // as, by index.
    #[cfg(feature = "dos")]
    waves: BTreeMap<usize, Vec<u8>>,
    xor: u8,
    forks: bool,
    leaf_validator: Option<LeafValidator>,
    #[cfg(feature = "macintosh")]
    catalog: Option<Catalog>,
}

/// Catalog records of a Macintosh volume that attributes can be written to.
#[cfg(feature = "macintosh")]
pub(crate) struct Catalog {
    pub fields: super::attributes::encode::MacFields,
    // Offset of each writable file's record, by lookup key.
    pub records: BTreeMap<String, usize>,
}

impl FixedEditor {
    pub(crate) fn new(xor: u8) -> Self {
        Self {
            records: Vec::new(),
            #[cfg(any(feature = "dos", feature = "macintosh"))]
            unsupported: Vec::new(),
            #[cfg(feature = "dos")]
            waves: BTreeMap::new(),
            xor,
            forks: false,
            leaf_validator: None,
            #[cfg(feature = "macintosh")]
            catalog: None,
        }
    }

    #[cfg(feature = "macintosh")]
    pub(crate) fn for_forks() -> Self {
        Self {
            forks: true,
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

    /// A record of CD audio samples.
    #[cfg(feature = "dos")]
    pub(crate) fn push_wave(
        &mut self,
        name: String,
        range: Range<usize>,
        trailer: Vec<u8>,
        budget: &mut Budget,
    ) -> Result<()> {
        budget.charge(0, trailer.len(), 0)?;
        self.push(name, range, budget)?;
        self.waves.insert(self.records.len() - 1, trailer);
        Ok(())
    }

    // The samples of a replacement for a record that is a WAVE file.
    #[cfg(feature = "dos")]
    fn wave_samples(&self, index: usize, file: &[u8]) -> Result<Range<usize>> {
        let (name, range) = self.record(index)?;
        crate::formats::dos::wav::samples(file)
            .filter(|samples| samples.len() == range.len())
            .ok_or_else(|| {
                Error::edit(
                    EditErrorKind::UnsupportedMember,
                    name,
                    format!(
                        "replacement must be a 44.1 kHz 16-bit stereo PCM WAVE file with {} bytes of samples",
                        range.len()
                    ),
                )
            })
    }

    #[cfg(any(feature = "dos", feature = "macintosh"))]
    pub(crate) fn push_unsupported(&mut self, name: String, budget: &mut Budget) -> Result<()> {
        budget.charge(1, name.len(), 0)?;
        self.unsupported.push(name);
        Ok(())
    }

    #[cfg(feature = "macintosh")]
    pub(crate) fn set_catalog(&mut self, catalog: Catalog) {
        self.catalog = Some(catalog);
    }

    /// New contents for parts of the volume. Records keep their place in every
    /// edit, so no second scan is needed.
    #[cfg(feature = "macintosh")]
    pub(crate) fn catalog_patches(
        &self,
        volume: &[u8],
        mut edits: super::attributes::AttributeEdits,
    ) -> Result<Vec<(usize, Vec<u8>)>> {
        let mut patches = Vec::new();
        if let Some(catalog) = &self.catalog {
            for (path, &at) in &catalog.records {
                if let Some(attributes) = edits.take(self, path) {
                    let mut record = volume[at..at + catalog.fields.span()].to_vec();
                    catalog.fields.patch(&mut record, &attributes)?;
                    patches.push((at, record));
                }
            }
        }
        edits.finish()?;
        Ok(patches)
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
    #[cfg(feature = "macintosh")]
    fn can_set_attributes(&self, index: usize) -> Result<()> {
        // Files without data have no editable data record.
        let name = self
            .records
            .get(index)
            .map(|(name, _)| name)
            .or_else(|| self.unsupported.get(index - self.records.len()));
        match (&self.catalog, name) {
            (Some(catalog), Some(name)) if catalog.records.contains_key(&self.key(name)) => Ok(()),
            _ => self.can_replace(index),
        }
    }
    #[cfg(feature = "macintosh")]
    fn check_attributes(
        &self,
        _: &[u8],
        _: Option<usize>,
        attributes: &super::attributes::FileAttributes,
    ) -> Result<super::attributes::FileAttributes> {
        self.catalog
            .as_ref()
            .map_or(Ok(attributes.clone()), |catalog| {
                super::attributes::encode::check_mac(attributes, catalog.fields.local)
            })
    }
    #[cfg(feature = "macintosh")]
    fn set_attributes(
        &self,
        mut archive: Vec<u8>,
        edits: super::attributes::AttributeEdits,
        _: &mut Budget,
    ) -> Result<Vec<u8>> {
        for (at, record) in self.catalog_patches(&archive, edits)? {
            archive[at..at + record.len()].copy_from_slice(&record);
        }
        Ok(archive)
    }
    fn has_resource_forks(&self) -> bool {
        self.forks
    }
    fn key(&self, name: &str) -> String {
        name.to_ascii_lowercase()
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
        #[cfg(feature = "dos")]
        if self.waves.contains_key(&index) {
            return self.wave_samples(index, bytes).map(|_| ());
        }
        self.validate_size(index, bytes.len())?;
        if let Some(check) = self.leaf_validator {
            check(bytes)?;
        }
        Ok(())
    }
    fn can_enter(&self, index: usize) -> Result<()> {
        self.record(index)?;
        #[cfg(feature = "dos")]
        if self.waves.contains_key(&index) {
            return Err(Error::unsupported("audio track is a leaf payload"));
        }
        if self.leaf_validator.is_some() {
            return Err(Error::unsupported("record is a leaf payload"));
        }
        Ok(())
    }
    fn member(&self, bytes: &[u8], i: usize, limit: u64) -> Result<MemberData> {
        let range = self.record(i)?.1.clone();
        #[cfg(feature = "dos")]
        if let Some(trailer) = self.waves.get(&i) {
            let header = crate::formats::dos::wav::header(range.len(), trailer);
            let size = header.len() + range.len() + trailer.len();
            if size as u64 > limit {
                return Err(limit_error("audio track"));
            }
            return Ok(MemberData::Owned(
                [&header[..], &bytes[range], trailer].concat(),
            ));
        }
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
            #[cfg(feature = "dos")]
            let samples = if self.waves.contains_key(&i) {
                let samples = self.wave_samples(i, &payload.bytes()?)?;
                Some(payload.part(samples))
            } else {
                None
            };
            #[cfg(feature = "dos")]
            let payload = samples.as_ref().unwrap_or(payload);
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
