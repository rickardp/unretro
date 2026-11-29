use super::{WAD_DIR_ENTRY_SIZE, WAD_HEADER_SIZE, WadEntry, is_wad_file, parse_directory};
use crate::edit::{ArchiveEditor, MemberData, MemberName, Payload, budget::Budget};
use crate::{EditErrorKind, Error, Result, sanitize_path_component};
use std::{collections::BTreeMap, io::Write};

pub(crate) struct WadEditor {
    entries: Vec<(WadEntry, bool)>,
    directory: usize,
}

impl WadEditor {
    pub(crate) fn open_limited(bytes: &[u8], budget: &mut Budget) -> Result<Self> {
        if !is_wad_file(bytes) {
            return Err(Error::invalid_format("invalid WAD header"));
        }
        let count = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
        budget.check_members(count)?;
        let (directory, entries) = parse_directory(bytes, |name| budget.charge(1, name.len(), 0))?;
        if directory < WAD_HEADER_SIZE
            || entries.iter().any(|e| {
                e.size != 0
                    && (e.offset < WAD_HEADER_SIZE
                        || (e.offset < directory + count * WAD_DIR_ENTRY_SIZE
                            && e.offset + e.size > directory))
            })
        {
            return Err(Error::unsupported(
                "WAD member overlaps the header or directory",
            ));
        }
        let mut normalized = Vec::with_capacity(entries.len());
        for (i, mut entry) in entries.into_iter().enumerate() {
            if bytes[directory + i * WAD_DIR_ENTRY_SIZE + 8] & 0x80 != 0 {
                return Err(Error::unsupported("editing compressed WAD lumps"));
            }
            let display = sanitize_path_component(&entry.name);
            let lossless = entry.name.is_ascii() && display == entry.name;
            entry.name = display;
            normalized.push((entry, lossless));
        }
        Ok(Self {
            entries: normalized,
            directory,
        })
    }
}
impl ArchiveEditor for WadEditor {
    fn members(&self) -> Box<dyn Iterator<Item = MemberName<'_>> + '_> {
        Box::new(self.entries.iter().map(|(e, lossless)| MemberName {
            path: &e.name,
            alternate: None,
            directory: false,
            lossless: *lossless,
        }))
    }
    fn key(&self, name: &str) -> String {
        name.to_ascii_lowercase()
    }
    fn validate_add(&self, path: &str) -> Result<()> {
        if path.len() > 8 || !path.is_ascii() || sanitize_path_component(path) != path {
            return Err(Error::edit(
                EditErrorKind::InvalidPath,
                path,
                "expected a single ASCII WAD lump name of 1–8 bytes",
            ));
        }
        Ok(())
    }
    fn can_delete(&self, _: usize) -> Result<()> {
        Ok(())
    }
    fn can_replace(&self, i: usize) -> Result<()> {
        if self.entries[i].0.size == 0 {
            return Err(Error::edit(
                EditErrorKind::UnsupportedMember,
                &self.entries[i].0.name,
                "WAD marker lumps are preserved",
            ));
        }
        Ok(())
    }
    fn member(&self, _: &[u8], i: usize, _: u64) -> Result<MemberData> {
        let e = &self.entries[i].0;
        if e.size == 0 {
            // Marker offsets may point outside the file.
            return Ok(MemberData::Range(0..0));
        }
        Ok(MemberData::Range(e.offset..e.offset + e.size))
    }
    fn write(
        &self,
        bytes: &[u8],
        changes: &BTreeMap<usize, Payload<'_>>,
        additions: &[(String, Vec<u8>)],
        deleted: &std::collections::BTreeSet<usize>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let limit = || Error::invalid_format("WAD exceeds signed 32-bit offsets");
        let mut records = Vec::new();
        let mut pos = WAD_HEADER_SIZE as i32;
        for (index, (e, _)) in self.entries.iter().enumerate() {
            if deleted.contains(&index) {
                continue;
            }
            let row = self.directory + index * WAD_DIR_ENTRY_SIZE;
            let name: [u8; 8] = bytes[row + 8..row + 16].try_into().unwrap();
            if e.size == 0 {
                records.push((name, e.offset as u32, Payload::Slice(&[])));
                continue;
            }
            let payload = changes
                .get(&index)
                .cloned()
                .unwrap_or_else(|| Payload::Slice(&bytes[e.offset..e.offset + e.size]));
            records.push((name, pos as u32, payload.clone()));
            pos = pos
                .checked_add(i32::try_from(payload.len()).map_err(|_| limit())?)
                .ok_or_else(limit)?;
        }
        for (name, data) in additions {
            let mut field = [0; 8];
            field[..name.len()].copy_from_slice(name.as_bytes());
            field.make_ascii_uppercase();
            records.push((field, pos as u32, Payload::Slice(data)));
            pos = pos
                .checked_add(i32::try_from(data.len()).map_err(|_| limit())?)
                .ok_or_else(limit)?;
        }
        let count = i32::try_from(records.len()).map_err(|_| limit())?;
        pos.checked_add(
            count
                .checked_mul(WAD_DIR_ENTRY_SIZE as i32)
                .ok_or_else(limit)?,
        )
        .ok_or_else(limit)?;
        out.write_all(&bytes[..4])?;
        out.write_all(&count.to_le_bytes())?;
        out.write_all(&pos.to_le_bytes())?;
        for (_, _, payload) in &records {
            payload.write_to(out)?;
        }
        for (name, offset, payload) in records {
            out.write_all(&offset.to_le_bytes())?;
            out.write_all(&(payload.len() as u32).to_le_bytes())?;
            out.write_all(&name)?;
        }
        Ok(())
    }
}
