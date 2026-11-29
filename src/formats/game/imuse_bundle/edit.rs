use super::{HEADER_SIZE, LB23_ENTRY_SIZE, directory_geometry, directory_record, is_imuse_bundle};
use crate::edit::{ArchiveEditor, MemberData, MemberName, Payload, budget::Budget};
use crate::formats::game::imuse_encode::{PackedTrack, PackedTracks, reserve_output};
use crate::{EditErrorKind, Error, Result, sanitize_path_component};
use std::{collections::BTreeMap, io::Write, ops::Range};

pub(crate) struct ImuseEditor {
    members: Vec<Track>,
    directory: usize,
    stride: usize,
}
struct Track {
    name: String,
    range: Range<usize>,
    editable: bool,
    original_offset: u32,
}
impl ImuseEditor {
    fn encode_name(&self, path: &str) -> Result<Vec<u8>> {
        let bad = || Error::edit(EditErrorKind::InvalidPath, path, "invalid iMUSE track name");
        if !path.is_ascii() || path.is_empty() || sanitize_path_component(path) != path {
            return Err(bad());
        }
        let mut field = vec![0; self.stride - 8];
        if self.stride == LB23_ENTRY_SIZE {
            if path.len() >= field.len() {
                return Err(bad());
            }
            field[..path.len()].copy_from_slice(path.as_bytes());
        } else {
            let (stem, ext) = path.rsplit_once('.').unwrap_or((path, ""));
            if stem.is_empty()
                || stem.len() > 8
                || stem.contains('.')
                || ext.len() > 3
                || path.ends_with('.')
            {
                return Err(bad());
            }
            field[..stem.len()].copy_from_slice(stem.as_bytes());
            field[8..8 + ext.len()].copy_from_slice(ext.as_bytes());
        }
        Ok(field)
    }
    pub(crate) fn open_limited(bytes: &[u8], budget: &mut Budget) -> Result<Self> {
        if !is_imuse_bundle(bytes) {
            return Err(Error::invalid_format("invalid iMUSE bundle header"));
        }
        let (directory, count, stride) = directory_geometry(bytes)?;
        budget.check_members(count)?;
        if directory < HEADER_SIZE {
            return Err(Error::invalid_format("invalid iMUSE directory offset"));
        }
        let mut members = Vec::with_capacity(count);
        let mut table_left = bytes.len();
        for i in 0..count {
            let row = directory + i * stride;
            let raw = &bytes[row..row + stride - 8];
            let fields = if stride == LB23_ENTRY_SIZE {
                (raw, &[][..])
            } else {
                raw.split_at(8)
            };
            let canonical = |field: &[u8]| {
                let end = field.iter().position(|b| *b == 0).unwrap_or(field.len());
                field[..end].is_ascii() && field[end..].iter().all(|b| *b == 0)
            };
            let (name, offset, size) = directory_record(bytes, row, stride);
            if !canonical(fields.0)
                || !canonical(fields.1)
                || sanitize_path_component(&name) != name
                || (stride == LB23_ENTRY_SIZE && !raw.contains(&0))
            {
                return Err(Error::unsupported("ambiguous iMUSE track name"));
            }
            budget.charge(1, name.len(), 0)?;
            let range = if size == 0 {
                0..0
            } else {
                let end = offset
                    .checked_add(size)
                    .filter(|v| *v <= bytes.len())
                    .ok_or_else(|| Error::invalid_format("iMUSE track outside bundle"))?;
                if offset < HEADER_SIZE || (offset < directory + count * stride && end > directory)
                {
                    return Err(Error::invalid_format(
                        "iMUSE track overlaps bundle directory or header",
                    ));
                }
                offset..end
            };
            let track = &bytes[range.clone()];
            let editable = track.starts_with(b"iMUS") || editable_comp(track, &mut table_left)?;
            members.push(Track {
                name,
                range,
                editable,
                original_offset: offset as u32,
            });
        }
        Ok(Self {
            members,
            directory,
            stride,
        })
    }
}
fn editable_comp(track: &[u8], table_left: &mut usize) -> Result<bool> {
    if !track.starts_with(b"COMP") || track.len() < 16 {
        return Ok(false);
    }
    let count = u32::from_be_bytes(track[4..8].try_into().unwrap()) as usize;
    let rows = &track[16..];
    if count == 0 || count > rows.len() / super::COMP_BLOCK_ENTRY_SIZE {
        return Ok(false);
    }
    for row in rows.chunks_exact(super::COMP_BLOCK_ENTRY_SIZE).take(count) {
        super::charge_table_entry(table_left)?;
        if !super::is_supported_codec(u32::from_be_bytes(row[8..12].try_into().unwrap())) {
            return Ok(false);
        }
    }
    Ok(true)
}

impl ArchiveEditor for ImuseEditor {
    fn members(&self) -> Box<dyn Iterator<Item = MemberName<'_>> + '_> {
        Box::new(self.members.iter().map(|m| MemberName {
            path: &m.name,
            alternate: None,
            directory: false,
            lossless: true,
        }))
    }
    fn key(&self, name: &str) -> String {
        name.to_ascii_lowercase()
    }
    fn validate_add(&self, path: &str) -> Result<()> {
        self.encode_name(path).map(|_| ())
    }
    fn validate_add_data(&self, path: &str, data: &[u8]) -> Result<()> {
        if data.starts_with(b"iMUS") {
            Ok(())
        } else {
            Err(invalid_track(path))
        }
    }
    fn can_delete(&self, _: usize) -> Result<()> {
        Ok(())
    }
    fn can_replace(&self, i: usize) -> Result<()> {
        let m = &self.members[i];
        if !m.editable {
            return Err(Error::edit(
                EditErrorKind::UnsupportedMember,
                &m.name,
                "requires an iMUS track or supported COMP blocks",
            ));
        }
        Ok(())
    }
    fn validate_data(&self, i: usize, bytes: &[u8]) -> Result<()> {
        if !bytes.starts_with(b"iMUS") {
            return Err(invalid_track(&self.members[i].name));
        }
        Ok(())
    }
    fn member(&self, bytes: &[u8], i: usize, limit: u64) -> Result<MemberData> {
        let range = self.members[i].range.clone();
        if !bytes[range.clone()].starts_with(b"COMP") {
            return Ok(MemberData::Range(range));
        }
        let mut budget =
            crate::limits::OutputBudget::for_input(bytes.len(), super::MAX_BUNDLE_EXPANSION);
        budget.cap(limit);
        let mut table_bytes_left = bytes.len();
        match super::extract_track(
            bytes,
            range.start,
            range.len(),
            &mut budget,
            &mut table_bytes_left,
        )? {
            super::EntryData::Owned(data) => Ok(MemberData::Owned(data)),
            super::EntryData::Raw { .. } => Ok(MemberData::Range(range)),
        }
    }
    fn write(
        &self,
        bytes: &[u8],
        changes: &BTreeMap<usize, Payload<'_>>,
        additions: &[(String, Vec<u8>)],
        deleted: &std::collections::BTreeSet<usize>,
        out: &mut dyn Write,
    ) -> Result<()> {
        self.write_limited(bytes, changes, additions, deleted, i32::MAX as u64, out)
    }

    fn write_limited(
        &self,
        bytes: &[u8],
        changes: &BTreeMap<usize, Payload<'_>>,
        additions: &[(String, Vec<u8>)],
        deleted: &std::collections::BTreeSet<usize>,
        output_left: u64,
        out: &mut dyn Write,
    ) -> Result<()> {
        enum Body<'a> {
            Raw(Payload<'a>),
            Packed(PackedTrack),
        }
        // Reserve all known final bytes before encoding the first compressed
        // replacement. The final writer charges the transaction once on emission.
        let count = self.members.len() - deleted.len() + additions.len();
        let mut left = output_left.min(i32::MAX as u64);
        reserve_output(
            &mut left,
            HEADER_SIZE as u64 + count as u64 * self.stride as u64,
        )?;
        for (_, data) in additions {
            reserve_output(&mut left, data.len() as u64)?;
        }
        for (i, m) in self.members.iter().enumerate() {
            if deleted.contains(&i) {
                continue;
            }
            if let Some(replacement) = changes.get(&i) {
                if !replacement.starts_with(b"iMUS")? {
                    return Err(invalid_track(&m.name));
                }
                if !bytes[m.range.clone()].starts_with(b"COMP") {
                    reserve_output(&mut left, replacement.len() as u64)?;
                }
            } else {
                reserve_output(&mut left, m.range.len() as u64)?;
            }
        }
        let mut packed = PackedTracks::new();
        let mut directory = HEADER_SIZE as u32;
        let mut records = Vec::with_capacity(count);
        for (i, m) in self.members.iter().enumerate() {
            if deleted.contains(&i) {
                continue;
            }
            let original = &bytes[m.range.clone()];
            let body = match changes.get(&i) {
                Some(data) if original.starts_with(b"COMP") => {
                    match packed.repack(original, data, &mut left)? {
                        Some(track) => Body::Packed(track),
                        None => Body::Raw(Payload::Slice(original)),
                    }
                }
                Some(data) => Body::Raw(data.clone()),
                None => Body::Raw(Payload::Slice(original)),
            };
            let size = match &body {
                Body::Raw(payload) => payload.len(),
                Body::Packed(track) => track.len(),
            } as u32;
            let offset = if size == 0 {
                m.original_offset
            } else {
                directory
            };
            let row = self.directory + i * self.stride;
            records.push((
                std::borrow::Cow::Borrowed(&bytes[row..row + self.stride - 8]),
                offset,
                size,
                body,
            ));
            directory += size;
        }
        for (name, data) in additions {
            let size = data.len() as u32;
            records.push((
                std::borrow::Cow::Owned(self.encode_name(name)?),
                directory,
                size,
                Body::Raw(Payload::Slice(data)),
            ));
            directory += size;
        }
        out.write_all(&bytes[..4])?;
        out.write_all(&directory.to_be_bytes())?;
        out.write_all(&(count as u32).to_be_bytes())?;
        for (_, _, _, body) in &records {
            match body {
                Body::Raw(payload) => payload.write_to(out)?,
                Body::Packed(track) => packed.write_track(track, out)?,
            }
        }
        for (name, offset, size, _) in records {
            out.write_all(&name)?;
            out.write_all(&offset.to_be_bytes())?;
            out.write_all(&size.to_be_bytes())?;
        }
        Ok(())
    }
}

fn invalid_track(name: &str) -> Error {
    Error::edit(
        EditErrorKind::UnsupportedMember,
        name,
        "replacement must be a raw iMUS track",
    )
}
