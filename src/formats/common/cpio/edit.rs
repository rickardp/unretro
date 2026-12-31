use super::{
    Field, FileId, Header, MAX_NAME_SIZE, TRAILER, TYPE_DIRECTORY, TYPE_REGULAR, Variant, byte_sum,
    entry_error, malformed, record_at,
};
use crate::edit::attributes::{AttributeEdits, FileAttributes, encode, unsupported};
use crate::edit::{ArchiveEditor, MemberData, MemberName, Payload, budget::Budget};
use crate::formats::common::CountingWriter;
use crate::{EditErrorKind, Error, Result};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Write,
    ops::Range,
};

// Writers pad the archive to at least this.
const BLOCK: usize = 512;

pub(crate) struct CpioEditor {
    variant: Variant,
    members: Vec<Member>,
    // By member that has no data of its own.
    sources: BTreeMap<usize, usize>,
    groups: Vec<Vec<usize>>,
    trailer: Range<usize>,
}

struct Member {
    name: String,
    lossless: bool,
    header: Header,
    record: Range<usize>,
    data: Range<usize>,
    // The names of the same file in this archive, if there are several.
    group: Option<usize>,
    // Names without data take that of this one, though others have some too.
    has_rivals: bool,
}

fn unsupported_member(member: &Member, detail: &str) -> Error {
    Error::edit(EditErrorKind::UnsupportedMember, &member.name, detail)
}

impl Variant {
    // The largest value of a field.
    fn max(self, field: Field) -> u64 {
        let Some((_, len)) = self.field(field) else {
            return 0;
        };
        let bits = match self {
            // A signed long.
            Self::BinaryLe | Self::BinaryBe if matches!(field, Field::Size) => 31,
            Self::BinaryLe | Self::BinaryBe => 8 * len,
            Self::Odc => 3 * len,
            Self::Newc | Self::Crc => 4 * len,
        };
        (1 << bits) - 1
    }

    fn put(self, header: &mut [u8], field: Field, value: u64) {
        let Some((at, len)) = self.field(field) else {
            return;
        };
        let raw = &mut header[at..at + len];
        match self {
            Self::BinaryLe | Self::BinaryBe => {
                for (i, word) in raw.rchunks_exact_mut(2).enumerate() {
                    let half = (value >> (16 * i)) as u16;
                    word.copy_from_slice(&if self == Self::BinaryLe {
                        half.to_le_bytes()
                    } else {
                        half.to_be_bytes()
                    });
                }
            }
            Self::Odc => raw.copy_from_slice(format!("{value:0len$o}").as_bytes()),
            Self::Newc | Self::Crc => raw.copy_from_slice(format!("{value:0len$X}").as_bytes()),
        }
    }

    fn new_header(self) -> Vec<u8> {
        match self {
            Self::BinaryLe | Self::BinaryBe => {
                let mut header = vec![0; self.header_len()];
                header[..2].copy_from_slice(if self == Self::BinaryLe {
                    b"\xc7\x71"
                } else {
                    b"\x71\xc7"
                });
                header
            }
            Self::Odc | Self::Newc | Self::Crc => {
                let mut header = vec![b'0'; self.header_len()];
                header[..6].copy_from_slice(match self {
                    Self::Odc => b"070707",
                    Self::Newc => b"070701",
                    _ => b"070702",
                });
                header
            }
        }
    }

    fn check_size(self, path: &str, size: usize) -> Result<()> {
        if size as u64 > self.max(Field::Size) {
            return Err(Error::edit(
                EditErrorKind::ResourceLimit,
                path,
                "file exceeds the cpio size field",
            ));
        }
        Ok(())
    }

    // `prefix` is a header with its padded name.
    fn write_record(
        self,
        prefix: &mut [u8],
        data: &Payload<'_>,
        out: &mut dyn Write,
    ) -> Result<()> {
        self.check_size("", data.len())?;
        self.put(prefix, Field::Size, data.len() as u64);
        if self == Self::Crc {
            self.put(prefix, Field::Check, u64::from(payload_sum(data)?));
        }
        out.write_all(prefix)?;
        data.write_to(out)?;
        let padding = data.len().next_multiple_of(self.alignment()) - data.len();
        out.write_all(&[0; 4][..padding])?;
        Ok(())
    }

    fn write_new(self, path: &str, data: &[u8], out: &mut dyn Write) -> Result<()> {
        let (name, mode) = match path.strip_suffix('/') {
            Some(folder) => (folder, TYPE_DIRECTORY | 0o755),
            None => (path, TYPE_REGULAR | 0o644),
        };
        let mut prefix = self.new_header();
        self.put(&mut prefix, Field::Mode, u64::from(mode));
        // With a higher count, bsdtar takes folders of the same inode for links.
        self.put(&mut prefix, Field::Nlink, 1);
        self.put(&mut prefix, Field::NameSize, name.len() as u64 + 1);
        prefix.extend_from_slice(name.as_bytes());
        prefix.push(0);
        prefix.resize(prefix.len().next_multiple_of(self.alignment()), 0);
        self.write_record(&mut prefix, &Payload::Slice(data), out)
    }
}

fn payload_sum(data: &Payload<'_>) -> Result<u32> {
    struct Sum(u32);
    impl Write for Sum {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 = self.0.wrapping_add(byte_sum(bytes));
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut sum = Sum(0);
    data.write_to(&mut sum)?;
    Ok(sum.0)
}

impl CpioEditor {
    pub(crate) fn open_limited(bytes: &[u8], budget: &mut Budget) -> Result<Self> {
        let mut members: Vec<Member> = Vec::new();
        let mut at = 0;
        let mut variant = None;
        let trailer = loop {
            let record = record_at(&bytes, at)?;
            if record.next > bytes.len() {
                return Err(malformed("truncated padding"));
            }
            if *variant.get_or_insert(record.header.variant) != record.header.variant {
                return Err(Error::unsupported(
                    "editing a cpio archive of mixed formats",
                ));
            }
            if record.is_trailer() {
                break at..record.next;
            }
            let name = String::from_utf8_lossy(&record.name);
            budget.charge(1, name.len(), 0)?;
            members.push(Member {
                lossless: matches!(name, std::borrow::Cow::Borrowed(_)),
                name: name.into_owned(),
                record: at..record.next,
                data: record.data,
                header: record.header,
                group: None,
                has_rivals: false,
            });
            at = record.next;
        };
        if bytes[trailer.end..].iter().any(|&b| b != 0) {
            return Err(Error::unsupported(
                "editing a cpio archive with data after its end record",
            ));
        }

        let mut files = BTreeMap::<FileId, Vec<usize>>::new();
        for (i, member) in members.iter().enumerate() {
            if member.header.is_regular() && member.header.nlink > 1 {
                files.entry(member.header.id).or_default().push(i);
            }
        }
        let mut sources = BTreeMap::new();
        let groups: Vec<_> = files.into_values().filter(|n| n.len() > 1).collect();
        for (group, names) in groups.iter().enumerate() {
            let mut stored = names.iter().rev().filter(|&&i| !members[i].data.is_empty());
            let (last, rivals) = (stored.next().copied(), stored.next().is_some());
            for &i in names {
                members[i].group = Some(group);
                if let Some(source) = last.filter(|_| members[i].header.lacks_linked_data()) {
                    sources.insert(i, source);
                    members[source].has_rivals = rivals;
                }
            }
        }
        Ok(Self {
            variant: variant.unwrap_or(Variant::Newc),
            members,
            sources,
            groups,
            trailer,
        })
    }

    fn source_data(&self, bytes: &[u8], index: usize) -> Result<Range<usize>> {
        let source = &self.members[index];
        let data = source.data.clone();
        if self.variant == Variant::Crc
            && !data.is_empty()
            && byte_sum(&bytes[data.clone()]) != source.header.check
        {
            return Err(entry_error(&source.name, "checksum mismatch"));
        }
        Ok(data)
    }

    // The link counts of files that lose names in `deleted`. A count that was
    // too low before still covers all names left, or readers would take those
    // without data for empty files.
    fn link_counts(&self, deleted: &BTreeSet<usize>) -> BTreeMap<usize, u64> {
        let touched: BTreeSet<usize> = deleted
            .iter()
            .filter_map(|&index| self.members[index].group)
            .collect();
        let mut counts = BTreeMap::new();
        for group in touched {
            let names = &self.groups[group];
            let left = names.iter().filter(|index| !deleted.contains(index));
            let kept = left.clone().count() as u64;
            let gone = names.len() as u64 - kept;
            counts.extend(left.map(|&index| {
                let count = self.members[index].header.nlink;
                let count = count.saturating_sub(gone).max(kept);
                (index, count.min(self.variant.max(Field::Nlink)))
            }));
        }
        counts
    }

    // Where the data goes when the names in `deleted` do: the last name left
    // that has none, by the member that had it.
    fn heirs(&self, deleted: &BTreeSet<usize>) -> BTreeMap<usize, usize> {
        let mut last = BTreeMap::new();
        for (&link, &source) in &self.sources {
            if deleted.contains(&source) && !deleted.contains(&link) {
                last.insert(source, link);
            }
        }
        last.into_iter()
            .map(|(source, link)| (link, source))
            .collect()
    }
}

impl ArchiveEditor for CpioEditor {
    fn members(&self) -> Box<dyn Iterator<Item = MemberName<'_>> + '_> {
        Box::new(self.members.iter().map(|m| MemberName {
            path: &m.name,
            alternate: None,
            lossless: m.lossless,
            directory: m.header.is_directory(),
        }))
    }

    fn member(&self, bytes: &[u8], index: usize, _decoded_left: u64) -> Result<MemberData> {
        let member = &self.members[index];
        if !member.header.is_regular() {
            return Err(unsupported_member(member, "expected a regular cpio file"));
        }
        let source = self.sources.get(&index).copied().unwrap_or(index);
        Ok(MemberData::Range(self.source_data(bytes, source)?))
    }

    fn can_delete(&self, index: usize) -> Result<()> {
        let member = &self.members[index];
        if member.header.is_directory() {
            return Err(unsupported_member(member, "expected a file"));
        }
        if member.has_rivals {
            return Err(unsupported_member(
                member,
                "hard links with several copies of the data",
            ));
        }
        Ok(())
    }

    fn can_delete_directory(&self, index: usize) -> Result<()> {
        let member = &self.members[index];
        if !member.data.is_empty() {
            return Err(unsupported_member(member, "folder record holds data"));
        }
        Ok(())
    }

    fn can_replace(&self, index: usize) -> Result<()> {
        let member = &self.members[index];
        self.can_set_attributes(index)?;
        if member.header.mode & 0o6000 != 0 {
            return Err(unsupported_member(member, "privileged cpio member"));
        }
        Ok(())
    }

    // Each name repeats what belongs to the file, and readers differ in which
    // one they apply.
    fn can_set_attributes(&self, index: usize) -> Result<()> {
        let member = &self.members[index];
        if !member.header.is_regular() {
            return Err(unsupported_member(member, "expected a regular cpio file"));
        }
        if member.group.is_some() {
            return Err(unsupported_member(
                member,
                "the file has other names in this archive",
            ));
        }
        Ok(())
    }

    fn check_attributes(
        &self,
        _bytes: &[u8],
        _index: Option<usize>,
        attributes: &FileAttributes,
    ) -> Result<FileAttributes> {
        let rest = encode::check_modified(attributes, |time| {
            u64::try_from(encode::utc(time)?)
                .ok()
                .filter(|&seconds| seconds <= self.variant.max(Field::Mtime))
                .ok_or_else(|| unsupported("time is outside the range the format can store"))
        })?;
        Ok(FileAttributes { mode: None, ..rest })
    }

    fn set_attributes(
        &self,
        mut archive: Vec<u8>,
        mut edits: AttributeEdits,
        budget: &mut Budget,
    ) -> Result<Vec<u8>> {
        let written = Self::open_limited(&archive, budget)?;
        for member in written.members.iter().filter(|m| m.header.is_regular()) {
            let Some(attributes) = edits.take(&written, &member.name) else {
                continue;
            };
            let header = &mut archive[member.record.start..];
            if let Some(mode) = attributes.mode {
                let mode = encode::permissions(member.header.mode, mode);
                written.variant.put(header, Field::Mode, u64::from(mode));
            }
            if let Some(time) = attributes.modified {
                let seconds = encode::utc(time)? as u64;
                written.variant.put(header, Field::Mtime, seconds);
            }
        }
        edits.finish()?;
        Ok(archive)
    }

    fn validate_add(&self, name: &str) -> Result<()> {
        let limit = self.variant.max(Field::NameSize).min(MAX_NAME_SIZE);
        let problem = if name.len() as u64 >= limit {
            "name exceeds the cpio name field"
        } else if name.as_bytes() == TRAILER {
            "this name marks the end of a cpio archive"
        } else {
            return Ok(());
        };
        Err(Error::edit(EditErrorKind::InvalidPath, name, problem))
    }

    fn validate_add_directory(&self, name: &str) -> Result<()> {
        self.validate_add(name)
    }

    fn validate_add_data(&self, path: &str, data: &[u8]) -> Result<()> {
        self.variant.check_size(path, data.len())
    }

    fn validate_size(&self, index: usize, size: usize) -> Result<()> {
        self.variant.check_size(&self.members[index].name, size)
    }

    fn write(
        &self,
        bytes: &[u8],
        changes: &BTreeMap<usize, Payload<'_>>,
        additions: &[(String, Vec<u8>)],
        deleted: &BTreeSet<usize>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let mut out = CountingWriter::new(out);
        let heirs = self.heirs(deleted);
        let link_counts = self.link_counts(deleted);
        for (index, member) in self.members.iter().enumerate() {
            if deleted.contains(&index) {
                continue;
            }
            let inherited = match heirs.get(&index) {
                Some(&source) => Some(Payload::Slice(&bytes[self.source_data(bytes, source)?])),
                None => None,
            };
            let mut prefix = bytes[member.record.start..member.data.start].to_vec();
            if let Some(&count) = link_counts.get(&index) {
                self.variant.put(&mut prefix, Field::Nlink, count);
            }
            if let Some(payload) = changes.get(&index).or(inherited.as_ref()) {
                self.variant.write_record(&mut prefix, payload, &mut out)?;
            } else {
                out.write_all(&prefix)?;
                out.write_all(&bytes[member.data.start..member.record.end])?;
            }
        }
        for (name, data) in additions {
            self.variant.write_new(name, data, &mut out)?;
        }
        out.write_all(&bytes[self.trailer.clone()])?;
        if bytes.len() % BLOCK == 0 {
            let padding = out.bytes.next_multiple_of(BLOCK as u64) - out.bytes;
            out.write_all(&[0; BLOCK][..padding as usize])?;
        } else {
            out.write_all(&bytes[self.trailer.end..])?;
        }
        Ok(())
    }
}
