// The `VISE` container: `docs/vise/old-format.md`.

use super::parts::{Block, Part, Parts, Sibling, copy_of};
use super::{Archive, Codec, FinderInfo, Fork, Member, Name, Outline, be16, be32, be32_size, tag};
use crate::compat::{Vec, format, vec};
use crate::error::Result;

const RECORD: usize = 80;
const SOLID: u8 = 4;

pub(super) struct Header {
    set: u32,
    version: u8,
    // Zero for an archive in one part.
    pub part: u8,
    parts: u8,
    mode: u8,
    stored: usize,
    // File offset; zero in later parts.
    catalog: usize,
    // Where data starts.
    len: usize,
}

impl Header {
    pub(super) fn read(data: &[u8]) -> Option<Self> {
        let head = data.get(..24).filter(|head| head.starts_with(b"VISE"))?;
        let (version, mode) = (head[8], head[11]);
        let (zero, catalog, len) = match (version, mode) {
            (4, 0 | SOLID) => (16, 20, 24),
            (2, 0) => (12, 16, 20),
            _ => return None,
        };
        let header = Self {
            set: be32(head, 4)?,
            version,
            part: head[9],
            parts: head[10],
            mode,
            stored: be32_size(head, 12)?,
            catalog: be32_size(head, catalog)?,
            len,
        };
        let in_parts = header.parts >= 2 && (1..=header.parts).contains(&header.part);
        if be32(head, zero) != Some(0) || !(in_parts || header.part == 0 && header.parts == 0) {
            return None;
        }
        if header.is_later_part() {
            return (header.catalog == 0).then_some(header);
        }

        let catalog = data.get(header.catalog..)?;
        let count = usize::from(be16(catalog, 0)?);
        if header.catalog < header.len || count == 0 || catalog.get(4..)?.len() / RECORD < count {
            return None;
        }
        let packed = &data[header.len..header.catalog];
        let complete = mode != SOLID || in_parts || header.stored == packed.len();
        let marked = packed.is_empty() || packed.get(4) == Some(&0xCD);
        (complete && marked).then_some(header)
    }

    pub(super) const fn is_later_part(&self) -> bool {
        self.part > 1
    }

    fn is_same_set(&self, other: &Self) -> bool {
        (self.set, self.version, self.mode, self.parts)
            == (other.set, other.version, other.mode, other.parts)
    }
}

// A fork, given by its stored and unpacked sizes, and its place in the data.
fn separate(stored: usize, size: usize, skip: &mut usize) -> Fork {
    let block = Block {
        part: 0,
        skip: *skip,
        stored,
        size,
    };
    *skip = skip.saturating_add(stored);
    Fork { block, at: 0, size }
}

fn read_records(records: &[u8], header: &Header, outline: &mut Outline) -> Vec<Member> {
    let mut members = Vec::new();
    let mut skip = 0;
    // Of the forks in the solid stream.
    let mut at = 0usize;
    let count = records.len() / RECORD;
    for (index, record) in records.chunks_exact(RECORD).enumerate() {
        let kind = record[0] >> 6;
        let name = &record[49..];
        let name = &name[..name.len().min(usize::from(record[48]))];
        if kind == 3 || name == b"::" {
            outline.close_one();
            continue;
        }
        if kind == 2 || (kind == 0 && name.ends_with(b":")) {
            outline.open(Name::MacRoman(name.strip_suffix(b":").unwrap_or(name)));
            continue;
        }
        let Some(path) = outline.file(Name::MacRoman(name)) else {
            outline.records_missing(count - index);
            break;
        };
        let size = |at| be32_size(record, at).unwrap_or(usize::MAX);
        let (rsrc, data) = if header.mode == SOLID {
            let mut fork = |size| {
                let start = at;
                at = start.saturating_add(size);
                Fork {
                    // The size is known after the last record.
                    block: Block {
                        part: 0,
                        skip: 0,
                        stored: header.stored,
                        size: 0,
                    },
                    at: start,
                    size,
                }
            };
            (fork(size(26)), fork(size(34)))
        } else {
            if header.version == 2 {
                skip = size(44).checked_sub(header.len).unwrap_or(usize::MAX);
            }
            (
                separate(size(30), size(26), &mut skip),
                separate(size(38), size(34), &mut skip),
            )
        };
        let time = |at| be32(record, at).unwrap_or(0);
        members.push(Member {
            path,
            data,
            rsrc,
            crc: None,
            is_outside: false,
            finder: FinderInfo {
                file_type: tag(record, 2),
                creator: tag(record, 6),
                flags: be16(record, 10).unwrap_or(0),
                created: time(18),
                modified: time(22),
            },
        });
    }
    if header.mode == SOLID {
        for member in &mut members {
            member.data.block.size = at;
            member.rsrc.block.size = at;
        }
    }
    outline.expect_closed();
    members
}

pub(super) fn open(
    data: &[u8],
    header: &Header,
    name: &str,
    folder: &str,
    sibling: Sibling<'_>,
) -> Result<Archive> {
    let mut outline = Outline::new(data.len());
    let catalog = &data[header.catalog..];
    let count = usize::from(be16(catalog, 0).unwrap_or(0));
    let members = read_records(&catalog[4..4 + count * RECORD], header, &mut outline);

    let mut parts = Parts(vec![Some(Part {
        data: copy_of(&data[..header.catalog])?,
        start: header.len,
        end: header.catalog,
    })]);
    let accepts = |data: &[u8], number| {
        Header::read(data)
            .is_some_and(|part| u32::from(part.part) == number && part.is_same_set(header))
    };
    let consumed = parts.find_later(
        header.parts.into(),
        header.len,
        (name, folder),
        sibling,
        &accepts,
    );
    let mut damage = Vec::new();
    if let Some(missing) = parts.missing() {
        damage.push(format!(
            "part {missing} of {} is not available",
            header.parts
        ));
    }
    Ok(Archive {
        parts,
        codec: Codec::Old {
            length_first: header.version == 2,
        },
        members,
        damage,
        consumed,
        outline,
    })
}
