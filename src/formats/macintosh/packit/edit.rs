use super::super::edit_forks::ForkNames;
use super::super::encoding::encode_mac_roman;
use super::super::sit::huffman;
use super::super::stuffit::encode::static_huffman;
use super::super::{EARLIEST_FILE_TIME, file_name};
use super::{
    BUDGET_RATIO, CRC_LEN, HEADER_LEN, LABEL, MARKER_LEN, be32, body_len,
    is_encrypted_packit_archive,
};
use crate::edit::attributes::{
    AttributeEdits, FileAttributes,
    encode::{self, MacFields},
    unsupported,
};
use crate::edit::{
    ArchiveEditor, MemberData, MemberName, Payload,
    budget::{Budget, limit_error},
};
use crate::formats::common::crc16;
use crate::limits::OutputBudget;
use crate::{EditErrorKind, Error, Result};
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    io::{self, Write},
    ops::Range,
};

const RESOURCE_SUFFIX: &str = "/..namedfork/rsrc";
const DATA_LEN: usize = 76;
const RESOURCE_LEN: usize = 80;
const FIELDS: MacFields = MacFields {
    type_code: 64,
    creator: 68,
    flags: 72,
    created: 84,
    modified: 88,
    local: true,
};
const HEADER_CRC: usize = 92;
const CHUNK: usize = 64 * 1024;

type Header = [u8; HEADER_LEN];

struct Member {
    names: ForkNames,
    addressable: bool,
    // With the marker.
    record: Range<usize>,
    header: Header,
    coded: bool,
    intact: bool,
}

impl Member {
    fn len(&self, slot: usize) -> usize {
        be32(&self.header, [DATA_LEN, RESOURCE_LEN][slot]) as usize
    }

    fn stream<'a>(&self, bytes: &'a [u8]) -> Result<huffman::Stream<'a>> {
        let mut stream = huffman::Stream::new(&bytes[self.record.clone()][MARKER_LEN..])?;
        stream.read(HEADER_LEN)?;
        Ok(stream)
    }

    // Where a stored member has one of its forks.
    fn stored(&self, slot: usize) -> Range<usize> {
        let start = self.record.start + MARKER_LEN + HEADER_LEN + [0, self.len(0)][slot];
        start..start + self.len(slot)
    }
}

pub(crate) struct Editor {
    members: Vec<Member>,
    // What follows the end marker.
    tail: Range<usize>,
    // `PackIt` I reads no coded members, so new ones are only coded where
    // others are.
    coded: bool,
}

impl Editor {
    pub(crate) fn open(bytes: &[u8], budget: &mut Budget) -> Result<Self> {
        let damaged = |why: &str| Error::invalid_format(format!("PackIt: {why}"));
        let mut work = OutputBudget::for_input(bytes.len(), BUDGET_RATIO);
        let mut members = Vec::new();
        let mut at = 0;
        loop {
            let marker = bytes.get(at..at + MARKER_LEN);
            let coded = match marker.ok_or_else(|| damaged("the archive is cut off"))? {
                b"PEnd" => break,
                b"PMag" => false,
                b"PMa4" => true,
                marker if is_encrypted_packit_archive(marker) => {
                    return Err(Error::unsupported(
                        "PackIt archives with encrypted members are read-only",
                    ));
                }
                _ => return Err(damaged("a member marker is damaged")),
            };
            let body = &bytes[at + MARKER_LEN..];
            let (header, used, crc) = if coded {
                read_coded(body, &mut work)?
            } else {
                read_stored(body)?
            };
            // As in traversal, where a slash in the name becomes `_`. The stored
            // name is kept.
            let name = file_name(&header[1..=usize::from(header[0])]);
            let end = at + MARKER_LEN + used;
            members.push(Member {
                names: ForkNames::new(&name, budget)?,
                addressable: !name.eq_ignore_ascii_case("..namedfork"),
                record: at..end,
                header,
                coded,
                intact: crc == 0,
            });
            at = end;
        }
        Ok(Self {
            coded: members.iter().any(|member| member.coded),
            members,
            tail: at + MARKER_LEN..bytes.len(),
        })
    }

    fn refuse(&self, index: usize, why: &str) -> Error {
        let names = &self.members[index / 2].names;
        let path = [&names.data, &names.resource][index % 2];
        Error::edit(EditErrorKind::UnsupportedMember, path, why)
    }

    fn encode(
        &self,
        bytes: &[u8],
        changes: &BTreeMap<usize, Payload<'_>>,
        additions: &[(String, Vec<u8>)],
        deleted: &BTreeSet<usize>,
        mut edits: AttributeEdits,
        out: &mut dyn Write,
    ) -> Result<()> {
        // The reader charges all forks to one allowance.
        let mut plain = OutputBudget::for_input(usize::MAX, 1);
        let mut charge = |len: usize| {
            let charged = plain.charge(len, LABEL);
            charged.map_err(|_| limit_error("decoded PackIt archive"))
        };
        let mut empty = true;
        for (index, member) in self.members.iter().enumerate() {
            let slots = [index * 2, index * 2 + 1];
            if deleted.contains(&slots[0]) {
                continue;
            }
            empty = false;
            let attributes = edits.take(self, &member.names.data);
            let changed = |slot: &usize| changes.contains_key(slot) || deleted.contains(slot);
            if attributes.is_none() && !slots.iter().any(changed) {
                charge(member.len(0))?;
                charge(member.len(1))?;
                charge(CRC_LEN)?;
                out.write_all(&bytes[member.record.clone()])?;
                continue;
            }
            // Both forks are in one stream under one checksum.
            let forks = Forks {
                kept: Some((member, bytes)),
                new: [0, 1].map(|slot| {
                    let gone = deleted.contains(&slots[slot]);
                    let new = changes.get(&slots[slot]).cloned();
                    new.or(gone.then_some(Payload::Slice(&[])))
                }),
            };
            charge(forks.len(0))?;
            charge(forks.len(1))?;
            charge(CRC_LEN)?;
            write_member(
                member.header,
                member.coded,
                &attributes.unwrap_or_default(),
                &forks,
                out,
            )?;
        }
        let resources: BTreeMap<_, _> = additions
            .iter()
            .filter_map(|(path, data)| Some((path.strip_suffix(RESOURCE_SUFFIX)?, data)))
            .map(|(owner, data)| (self.key(owner), data.as_slice()))
            .collect();
        for (path, data) in additions {
            if path.ends_with(RESOURCE_SUFFIX) {
                continue;
            }
            empty = false;
            let name = encode_name(path)?;
            let mut header = [0; HEADER_LEN];
            header[0] = name.len() as u8;
            header[1..=name.len()].copy_from_slice(&name);
            let resource = resources.get(&self.key(path)).copied().unwrap_or_default();
            charge(data.len())?;
            charge(resource.len())?;
            charge(CRC_LEN)?;
            let attributes = edits.take(self, path).unwrap_or_default();
            let forks = Forks {
                kept: None,
                new: [data, resource].map(|fork| Some(Payload::Slice(fork))),
            };
            write_member(header, self.coded, &attributes, &forks, out)?;
        }
        edits.finish()?;
        if empty && !self.tail.is_empty() {
            return Err(Error::unsupported(
                "a PackIt archive with data behind its end needs a member to be recognized by",
            ));
        }
        out.write_all(b"PEnd")?;
        out.write_all(&bytes[self.tail.clone()])?;
        Ok(())
    }

    fn fork<'a>(&self, bytes: &'a [u8], index: usize, slot: usize) -> Result<Cow<'a, [u8]>> {
        let member = &self.members[index];
        if !member.coded {
            return Ok(bytes[member.stored(slot)].into());
        }
        let mut stream = member.stream(bytes)?;
        if slot == 1 {
            copy(&mut stream, member.len(0), &mut io::sink())?;
        }
        Ok(stream.read(member.len(slot))?.into())
    }
}

// The result of both readers has the header, the number of bytes used and the
// checksum over the forks and their checksum, which is 0 if they agree.
fn read_stored(body: &[u8]) -> Result<(Header, usize, u16)> {
    let cut = || Error::invalid_format("PackIt: a member is cut off");
    let header: Header = *body.first_chunk().ok_or_else(cut)?;
    let len = body_len(&header).map_err(|why| Error::invalid_format(format!("PackIt: {why}")))?;
    let plain = body[HEADER_LEN..].get(..len).ok_or_else(cut)?;
    Ok((header, HEADER_LEN + len, crc16::xmodem(plain)))
}

fn read_coded(body: &[u8], work: &mut OutputBudget) -> Result<(Header, usize, u16)> {
    let mut stream = huffman::Stream::new(body)?;
    if stream.is_constant() {
        return Err(Error::invalid_format(
            "PackIt: the code of a member is damaged",
        ));
    }
    let mut header = [0; HEADER_LEN];
    header.copy_from_slice(&stream.read(HEADER_LEN)?);
    let len = body_len(&header).map_err(|why| Error::invalid_format(format!("PackIt: {why}")))?;
    work.charge(len, LABEL)?;
    let mut crc = Checksum(0);
    copy(&mut stream, len, &mut crc)?;
    Ok((header, stream.consumed(), crc.0))
}

fn copy(stream: &mut huffman::Stream<'_>, len: usize, out: &mut dyn Write) -> Result<()> {
    let mut left = len;
    while left != 0 {
        let step = left.min(CHUNK);
        out.write_all(&stream.read(step)?)?;
        left -= step;
    }
    Ok(())
}

// Both forks of a member to write. Kept ones are unpacked anew for each pass,
// as they can be 8 times the size of the archive.
struct Forks<'a> {
    kept: Option<(&'a Member, &'a [u8])>,
    new: [Option<Payload<'a>>; 2],
}

impl Forks<'_> {
    fn len(&self, slot: usize) -> usize {
        match (&self.new[slot], self.kept) {
            (Some(new), _) => new.len(),
            (None, Some((member, _))) => member.len(slot),
            (None, None) => 0,
        }
    }

    fn write_to(&self, out: &mut dyn Write) -> Result<()> {
        let is_coded = |(member, _): &(&Member, _)| member.coded;
        let mut stream = match self.kept.filter(is_coded) {
            Some((member, bytes)) if self.new.iter().any(Option::is_none) => {
                Some(member.stream(bytes)?)
            }
            _ => None,
        };
        for (slot, new) in self.new.iter().enumerate() {
            match (new, self.kept, &mut stream) {
                (Some(new), kept, stream) => {
                    new.write_to(out)?;
                    if let (0, Some((member, _)), Some(stream)) = (slot, kept, stream) {
                        copy(stream, member.len(0), &mut io::sink())?;
                    }
                }
                (None, Some((member, _)), Some(stream)) => copy(stream, member.len(slot), out)?,
                (None, Some((member, bytes)), None) => {
                    out.write_all(&bytes[member.stored(slot)])?
                }
                (None, None, _) => {}
            }
        }
        Ok(())
    }
}

struct Checksum(u16);

impl Write for Checksum {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 = crc16::xmodem_update(self.0, bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn write_member(
    mut header: Header,
    coded: bool,
    attributes: &FileAttributes,
    forks: &Forks<'_>,
    out: &mut dyn Write,
) -> Result<()> {
    FIELDS.patch(&mut header, attributes)?;
    let mut crc = Checksum(0);
    for (slot, at) in [DATA_LEN, RESOURCE_LEN].into_iter().enumerate() {
        let len = u32::try_from(forks.len(slot)).map_err(|_| limit_error("PackIt fork size"))?;
        header[at..at + 4].copy_from_slice(&len.to_be_bytes());
    }
    forks.write_to(&mut crc)?;
    let sum = crc16::xmodem(&header[..HEADER_CRC]);
    header[HEADER_CRC..].copy_from_slice(&sum.to_be_bytes());
    let crc = crc.0.to_be_bytes();
    let plain = |out: &mut dyn Write| {
        out.write_all(&header)?;
        forks.write_to(out).map_err(|err| match err {
            Error::Io(err) => err,
            err => io::Error::other(err),
        })?;
        out.write_all(&crc)
    };
    if coded {
        out.write_all(b"PMa4")?;
        static_huffman(&plain, out)?;
    } else {
        out.write_all(b"PMag")?;
        plain(out)?;
    }
    Ok(())
}

fn encode_name(path: &str) -> Result<Vec<u8>> {
    encode_mac_roman(path)
        .filter(|name| {
            (1..=63).contains(&name.len())
                && !path.contains('/')
                && !path.eq_ignore_ascii_case("..namedfork")
                && crate::sanitize_path_component(path) == path
        })
        .ok_or_else(|| {
            Error::edit(
                EditErrorKind::InvalidPath,
                path,
                "expected a name of 1 to 63 Mac Roman characters; PackIt has no folders",
            )
        })
}

impl ArchiveEditor for Editor {
    fn has_resource_forks(&self) -> bool {
        true
    }
    fn key(&self, path: &str) -> String {
        path.to_lowercase()
    }
    fn members(&self) -> Box<dyn Iterator<Item = MemberName<'_>> + '_> {
        Box::new(self.members.iter().flat_map(|member| {
            member.names.members().map(|name| MemberName {
                lossless: member.addressable,
                ..name
            })
        }))
    }
    fn validate_add(&self, path: &str) -> Result<()> {
        encode_name(path.strip_suffix(RESOURCE_SUFFIX).unwrap_or(path)).map(drop)
    }
    fn allows_fork_add(&self) -> bool {
        true
    }
    fn check_attributes(
        &self,
        _: &[u8],
        _: Option<usize>,
        attributes: &FileAttributes,
    ) -> Result<FileAttributes> {
        for time in attributes.modified.iter().chain(&attributes.created) {
            let stored = u32::from_be_bytes(encode::mac(*time, FIELDS.local)?);
            if stored < EARLIEST_FILE_TIME {
                return Err(unsupported(
                    "readers take a PackIt time before 1984 for a clock that was not set",
                ));
            }
        }
        encode::check_mac(attributes, FIELDS.local)
    }
    fn can_delete(&self, index: usize) -> Result<()> {
        // Without its resource fork a member gets a new checksum.
        if index % 2 == 0 {
            Ok(())
        } else {
            self.can_replace(index)
        }
    }
    fn delete_covers(&self, index: usize) -> Option<usize> {
        (index % 2 == 0).then_some(index + 1)
    }
    fn can_replace(&self, index: usize) -> Result<()> {
        if self.members[index / 2].intact {
            return Ok(());
        }
        // A new checksum would hide the damage to the other fork.
        Err(self.refuse(index, "the forks of this member fail their checksum"))
    }
    fn member(&self, bytes: &[u8], index: usize, limit: u64) -> Result<MemberData> {
        let (member, slot) = (&self.members[index / 2], index % 2);
        self.can_replace(index)?;
        if !member.coded {
            return Ok(MemberData::Range(member.stored(slot)));
        }
        if member.len(slot) as u64 > limit {
            return Err(limit_error("decoded PackIt fork"));
        }
        let fork = self.fork(bytes, index / 2, slot)?;
        Ok(MemberData::Owned(fork.into_owned()))
    }
    // The header of a coded member is part of its stream.
    fn patches_while_writing(&self) -> bool {
        true
    }
    fn write_patched(
        &self,
        bytes: &[u8],
        changes: &BTreeMap<usize, Payload<'_>>,
        additions: &[(String, Vec<u8>)],
        deleted: &BTreeSet<usize>,
        edits: AttributeEdits,
        out: &mut dyn Write,
    ) -> Result<()> {
        self.encode(bytes, changes, additions, deleted, edits, out)
    }
    fn write(
        &self,
        bytes: &[u8],
        changes: &BTreeMap<usize, Payload<'_>>,
        additions: &[(String, Vec<u8>)],
        deleted: &BTreeSet<usize>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let edits = AttributeEdits::default();
        self.encode(bytes, changes, additions, deleted, edits, out)
    }
}
