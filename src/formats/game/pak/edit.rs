use super::{PAK_DIR_ENTRY_SIZE, PAK_HEADER_SIZE, PAK_MAGIC, PAK_PATH_SIZE, parse_directory_with};
use crate::edit::{ArchiveEditor, MemberData, MemberName};
use crate::edit::{Payload, budget::Budget};
use crate::{EditErrorKind, Error, Result};
use std::collections::BTreeMap;
use std::io::Write;
use std::ops::Range;

struct Member {
    name: [u8; PAK_PATH_SIZE],
    path: String,
    lossless: bool,
    range: Range<usize>,
}

pub(crate) struct PakEditor {
    members: Vec<Member>,
}

impl PakEditor {
    pub(crate) fn open_limited(bytes: &[u8], budget: &mut Budget) -> Result<Self> {
        let count =
            u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize / PAK_DIR_ENTRY_SIZE;
        budget.check_members(count)?;
        let (directory, entries) =
            parse_directory_with(bytes, |name| budget.charge(1, name.len(), 0))?;
        let members = entries
            .into_iter()
            .enumerate()
            .map(|(index, entry)| {
                let at = directory + index * PAK_DIR_ENTRY_SIZE;
                let start = entry.offset;
                let raw = &bytes[at..at + PAK_PATH_SIZE];
                let used = raw.split(|&b| b == 0).next().unwrap();
                Member {
                    name: bytes[at..at + PAK_PATH_SIZE].try_into().unwrap(),
                    lossless: std::str::from_utf8(used).is_ok(),
                    path: entry.path,
                    range: start..start + entry.size,
                }
            })
            .collect();
        Ok(Self { members })
    }
}

impl ArchiveEditor for PakEditor {
    fn members(&self) -> Box<dyn Iterator<Item = MemberName<'_>> + '_> {
        Box::new(self.members.iter().map(|m| MemberName {
            path: &m.path,
            alternate: None,
            directory: false,
            lossless: m.lossless,
        }))
    }

    fn key(&self, name: &str) -> String {
        name.to_lowercase()
    }

    fn validate_add(&self, path: &str) -> Result<()> {
        if path.len() >= PAK_PATH_SIZE {
            return Err(Error::edit(
                EditErrorKind::InvalidPath,
                path,
                "PAK member name exceeds 55 bytes",
            ));
        }
        Ok(())
    }

    fn can_delete(&self, _: usize) -> Result<()> {
        Ok(())
    }
    fn can_replace(&self, _index: usize) -> Result<()> {
        Ok(())
    }
    fn member(&self, _bytes: &[u8], index: usize, _decoded_left: u64) -> Result<MemberData> {
        Ok(MemberData::Range(self.members[index].range.clone()))
    }
    fn write(
        &self,
        bytes: &[u8],
        changes: &BTreeMap<usize, Payload<'_>>,
        additions: &[(String, Vec<u8>)],
        deleted: &std::collections::BTreeSet<usize>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let old = self
            .members
            .iter()
            .enumerate()
            .filter(|(i, _)| !deleted.contains(i))
            .map(|(index, m)| {
                (
                    m.name,
                    changes
                        .get(&index)
                        .cloned()
                        .unwrap_or_else(|| Payload::Slice(&bytes[m.range.clone()])),
                )
            });
        let new = additions.iter().map(|(path, data)| {
            let mut name = [0; PAK_PATH_SIZE];
            name[..path.len()].copy_from_slice(path.as_bytes());
            (name, Payload::Slice(data))
        });
        let too_large = || Error::invalid_format("PAK exceeds the signed 32-bit offset limit");
        let mut directory_offset = PAK_HEADER_SIZE as i32;
        let mut records = Vec::new();
        for (name, data) in old.chain(new) {
            let size = i32::try_from(data.len()).map_err(|_| too_large())?;
            records.push((name, data, directory_offset, size));
            directory_offset = directory_offset.checked_add(size).ok_or_else(too_large)?;
        }
        let directory_size = i32::try_from(records.len())
            .ok()
            .and_then(|n| n.checked_mul(PAK_DIR_ENTRY_SIZE as i32))
            .ok_or_else(too_large)?;
        directory_offset
            .checked_add(directory_size)
            .ok_or_else(too_large)?;
        out.write_all(PAK_MAGIC)?;
        out.write_all(&directory_offset.to_le_bytes())?;
        out.write_all(&directory_size.to_le_bytes())?;
        for (_, data, _, _) in &records {
            data.write_to(out)?;
        }
        for (name, _, offset, size) in records {
            out.write_all(&name)?;
            out.write_all(&offset.to_le_bytes())?;
            out.write_all(&size.to_le_bytes())?;
        }
        Ok(())
    }
}
