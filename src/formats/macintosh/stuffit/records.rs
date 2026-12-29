//! Record layouts and links for the two StuffIt generations.

use super::super::sit::{self, SitEntry, SitFormat};
use super::edit::Record;
use crate::edit::attributes::{FileAttributes, encode::MacFields};
use crate::edit::budget::limit_error;
use crate::{EditErrorKind, Error, Result};
use std::ops::Range;

const CLASSIC_HEADER: usize = 112;
const SIT5_FIXED: usize = 48;
const SIT5_BLOCK: usize = 36;
const RESOURCE_DESC: usize = 14;
// Limits of the reader (containers.md section 6, requirements 7 and 9).
const MAX_DEPTH: usize = 64;
const PATH_SIZE_RATIO: u64 = 16;

fn get16(b: &[u8], i: usize) -> u16 {
    u16::from_be_bytes([b[i], b[i + 1]])
}
fn get32(b: &[u8], i: usize) -> u32 {
    u32::from_be_bytes(b[i..i + 4].try_into().unwrap())
}
fn put32(b: &mut [u8], i: usize, value: u32) {
    b[i..i + 4].copy_from_slice(&value.to_be_bytes());
}
fn put16(b: &mut [u8], i: usize, value: u16) {
    b[i..i + 2].copy_from_slice(&value.to_be_bytes());
}
fn seal(b: &mut [u8], i: usize) {
    put16(b, i, 0);
    put16(b, i, sit::crc16(b));
}
fn checksum_ok(b: &[u8], i: usize) -> bool {
    let start = sit::crc16_update(sit::crc16(&b[..i]), &[0, 0]);
    sit::crc16_update(start, &b[i + 2..]) == get16(b, i)
}
fn seal_classic(b: &mut [u8]) {
    put16(b, 110, sit::crc16(&b[..110]));
}

pub(super) fn length(n: usize) -> Result<u32> {
    u32::try_from(n).map_err(|_| limit_error("StuffIt size"))
}
pub(super) fn count(n: usize) -> Result<u16> {
    u16::try_from(n).map_err(|_| limit_error("StuffIt sibling count"))
}

pub(super) fn validate_component(name: &str) -> Result<()> {
    if name.is_empty()
        || name.contains(['/', ':', '\\'])
        || name.eq_ignore_ascii_case("..namedfork")
        || crate::sanitize_path_component(name) != name
    {
        return Err(Error::edit(
            EditErrorKind::InvalidPath,
            name,
            "unsupported StuffIt name",
        ));
    }
    Ok(())
}

impl SitFormat {
    pub(super) fn root_len(self) -> usize {
        match self {
            Self::Classic => 22,
            Self::Sit5 => 114,
        }
    }

    pub(super) fn marker_len(self) -> usize {
        match self {
            Self::Classic => CLASSIC_HEADER,
            Self::Sit5 => SIT5_FIXED,
        }
    }

    /// Folders that may enclose a file.
    pub(super) fn max_folders(self) -> usize {
        match self {
            Self::Classic => MAX_DEPTH,
            // The reader lists a folder at the limit but not its children.
            Self::Sit5 => MAX_DEPTH - 1,
        }
    }

    /// Length of a new record without forks or end marker.
    pub(super) fn record_len(self, name: &str) -> u64 {
        match self {
            Self::Classic => CLASSIC_HEADER as u64,
            Self::Sit5 => (SIT5_FIXED + SIT5_BLOCK + name.len()) as u64,
        }
    }

    /// The reader stops listing once the names of all paths exceed a multiple
    /// of the archive size. Parents precede their children in `records`.
    pub(super) fn check_path_size(self, records: &[Record<'_>], size: u64) -> Result<()> {
        if self == Self::Classic {
            return Ok(());
        }
        let mut paths: Vec<u64> = Vec::with_capacity(records.len());
        for r in records {
            let parent = r.parent.map_or(0, |i| paths[i]);
            paths.push(parent + u64::from(get16(&r.header, 30)));
        }
        if paths.iter().sum::<u64>() > size * PATH_SIZE_RATIO {
            return Err(limit_error("StuffIt path names"));
        }
        Ok(())
    }

    pub(super) fn check_archive(
        self,
        bytes: &[u8],
        entries: &[SitEntry],
        findings: &[String],
    ) -> Result<()> {
        let valid = match self {
            Self::Classic => {
                &bytes[..4] == b"SIT!"
                    && &bytes[10..14] == b"rLau"
                    && matches!(bytes[14], 1 | 2)
                    && get32(bytes, 6) as usize == bytes.len()
                    && usize::from(get16(bytes, 4))
                        == entries.iter().filter(|e| e.parent.is_none()).count()
            }
            Self::Sit5 => {
                bytes[83] & 0x10 != 0
                    && get32(bytes, 84) as usize == bytes.len()
                    && checksum_ok(&bytes[..self.root_len()], 98)
            }
        };
        if !valid {
            return Err(Error::unsupported(
                "expected a complete single-volume StuffIt archive",
            ));
        }
        for finding in findings {
            // Some older writers omitted the second-block checksum. Verify nonzero fields below.
            if !finding.starts_with("packed bytes of an empty fork skipped")
                && !finding.starts_with("second-block checksum mismatch")
            {
                return Err(Error::invalid_format(format!("StuffIt: {finding}")));
            }
        }
        Ok(())
    }

    pub(super) fn record_ranges(
        self,
        bytes: &[u8],
        entry: &SitEntry,
    ) -> Result<(Range<usize>, Range<usize>)> {
        let start = entry.record_offset as usize;
        match self {
            Self::Classic => {
                let methods = &bytes[start..start + 2];
                if (entry.is_folder && methods != [0x20, 0x20])
                    || (!entry.is_folder && methods.iter().any(|&m| m > 15))
                {
                    return Err(Error::unsupported(
                        "encrypted or extended classic StuffIt record",
                    ));
                }
                let end = start + CLASSIC_HEADER;
                Ok((start..end, end..end))
            }
            Self::Sit5 => {
                let header = start..start + usize::from(get16(bytes, start + 6));
                let base = if bytes[start + 4] == 1 { 36 } else { 32 };
                let resource = get16(bytes, header.end) & 1 != 0;
                if bytes[start + 9] & 0x20 != 0 || (resource && entry.is_folder) {
                    return Err(Error::unsupported("encrypted or extended StuffIt 5 entry"));
                }
                let block = header.end..header.end + base + usize::from(resource) * RESOURCE_DESC;
                if !checksum_ok(&bytes[header.clone()], 32)
                    || (get16(bytes, block.start + 2) != 0
                        && !checksum_ok(&bytes[block.clone()], 2))
                {
                    return Err(Error::invalid_format("StuffIt 5 record checksum"));
                }
                Ok((header, block))
            }
        }
    }

    pub(super) fn check_extents(self, bytes: &[u8], mut records: Vec<Range<usize>>) -> Result<()> {
        records.sort_unstable_by_key(|r| r.start);
        let mut end = self.root_len();
        for range in records
            .into_iter()
            .chain(std::iter::once(bytes.len()..bytes.len()))
        {
            let gap = bytes
                .get(end..range.start)
                .ok_or_else(|| Error::invalid_format("overlapping StuffIt records"))?;
            // Only folder end markers are absent from the parser's entry list.
            let mut markers = gap.chunks_exact(self.marker_len());
            if !markers.remainder().is_empty()
                || !markers.all(|h| match self {
                    Self::Classic => {
                        h[..2] == [0x21, 0x21] && get16(h, 110) == sit::crc16(&h[..110])
                    }
                    Self::Sit5 => {
                        h[..4] == [0xa5; 4]
                            && get16(h, 6) == SIT5_FIXED as u16
                            && h[9] & 0x40 != 0
                            && get16(h, 30) == 0
                            && get32(h, 34) == u32::MAX
                            && checksum_ok(h, 32)
                    }
                })
            {
                return Err(Error::invalid_format(
                    "unlisted bytes between StuffIt records",
                ));
            }
            end = range.end;
        }
        Ok(())
    }

    pub(super) fn validate_new_name(self, name: &str) -> Result<()> {
        match self {
            Self::Classic => super::super::edit_forks::validate_name(name),
            Self::Sit5 if name.len() > usize::from(u16::MAX) - SIT5_FIXED => Err(Error::edit(
                EditErrorKind::InvalidPath,
                name,
                "StuffIt 5 name too long",
            )),
            Self::Sit5 => validate_component(name),
        }
    }

    pub(super) fn new_file(self, name: &str) -> (Vec<u8>, Vec<u8>) {
        match self {
            Self::Classic => {
                let mut header = vec![0; CLASSIC_HEADER];
                header[2] = name.len() as u8;
                header[3..3 + name.len()].copy_from_slice(name.as_bytes());
                let crc = sit::crc16(&header[2..34]);
                put16(&mut header, 34, crc);
                (header, Vec::new())
            }
            Self::Sit5 => {
                let mut header = sit5_header(SIT5_FIXED + name.len());
                put16(&mut header, 30, name.len() as u16);
                header[SIT5_FIXED..].copy_from_slice(name.as_bytes());
                (header, vec![0; SIT5_BLOCK])
            }
        }
    }

    /// Links, count and sizes are filled in by `link_record`.
    pub(super) fn new_folder(self, name: &str) -> (Vec<u8>, Vec<u8>) {
        let (mut header, block) = self.new_file(name);
        match self {
            Self::Classic => header[..2].fill(0x20),
            Self::Sit5 => header[9] = 0x40,
        }
        (header, block)
    }

    pub(super) fn set_attributes(
        self,
        header: &mut [u8],
        block: &mut [u8],
        attributes: &FileAttributes,
    ) -> Result<()> {
        let fields = match self {
            Self::Classic => MacFields {
                type_code: 66,
                creator: 70,
                flags: 74,
                created: 76,
                modified: 80,
                local: true,
            },
            // Finder fields are in the second block, dates in the first.
            Self::Sit5 => MacFields {
                type_code: 4,
                creator: 8,
                flags: 12,
                created: 10,
                modified: 14,
                local: true,
            },
        };
        fields.patch_dates(header, attributes)?;
        match self {
            Self::Classic => {
                fields.patch_finder(header, attributes);
                seal_classic(header);
            }
            Self::Sit5 => {
                fields.patch_finder(block, attributes);
                seal(header, 32);
                seal(block, 2);
            }
        }
        Ok(())
    }

    pub(super) fn remove_resource(self, r: &mut Record<'_>) {
        if self == Self::Classic {
            r.header[0] = 0;
            self.set_fork(r, 1, 0, 0, 0);
        } else if get16(&r.block, 0) & 1 != 0 {
            r.block[1] &= !1;
            r.block.truncate(r.block.len() - RESOURCE_DESC);
        }
    }
    pub(super) fn set_fork(
        self,
        r: &mut Record<'_>,
        slot: usize,
        plain: u32,
        packed: u32,
        crc: u16,
    ) {
        match self {
            Self::Classic => {
                let raw = 1 - slot;
                put32(&mut r.header, 84 + raw * 4, plain);
                put32(&mut r.header, 92 + raw * 4, packed);
                put16(&mut r.header, 100 + raw * 2, crc);
            }
            Self::Sit5 => {
                let descriptor = if slot == 0 {
                    &mut r.header[34..]
                } else {
                    if get16(&r.block, 0) & 1 == 0 {
                        r.block[1] |= 1;
                        r.block.resize(r.block.len() + RESOURCE_DESC, 0);
                    }
                    let at = r.block.len() - RESOURCE_DESC;
                    &mut r.block[at..]
                };
                put32(descriptor, 0, plain);
                put32(descriptor, 4, packed);
                put16(descriptor, 8, crc);
            }
        }
    }

    pub(super) fn set_packed_len(self, r: &mut Record<'_>, slot: usize, len: u32) {
        match self {
            Self::Classic => put32(&mut r.header, 92 + (1 - slot) * 4, len),
            Self::Sit5 if slot == 0 => put32(&mut r.header, 38, len),
            Self::Sit5 => {
                let at = r.block.len() - RESOURCE_DESC;
                put32(&mut r.block, at + 4, len);
            }
        }
    }

    pub(super) fn root(self, source: &[u8], size: u32, count: u16) -> Vec<u8> {
        let mut b = source[..self.root_len()].to_vec();
        match self {
            Self::Classic => {
                put16(&mut b, 4, count);
                put32(&mut b, 6, size);
            }
            Self::Sit5 => {
                let first = if count == 0 {
                    0
                } else {
                    self.root_len() as u32
                };
                put32(&mut b, 84, size);
                put32(&mut b, 88, first);
                put16(&mut b, 92, count);
                put32(&mut b, 94, first);
                seal(&mut b, 98);
            }
        }
        b
    }

    pub(super) fn link_record(
        self,
        r: &mut Record<'_>,
        prev: u32,
        next: u32,
        parent: u32,
        child: u32,
    ) -> Result<()> {
        let h = &mut r.header;
        match self {
            Self::Classic => {
                put32(h, 50, prev);
                put32(h, 54, next);
                put32(h, 58, parent);
                if r.folder {
                    put16(h, 48, count(r.children.len())?);
                    put32(h, 62, child);
                    put32(h, 88, r.plain as u32);
                    put32(h, 96, r.size as u32 - CLASSIC_HEADER as u32);
                }
                seal_classic(h);
            }
            Self::Sit5 => {
                put32(h, 18, prev);
                put32(h, 22, next);
                put32(h, 26, parent);
                if r.folder {
                    put32(h, 34, child);
                    put32(h, 38, r.plain as u32);
                    put16(h, 46, count(r.children.len())?);
                }
                seal(h, 32);
                seal(&mut r.block, 2);
            }
        }
        Ok(())
    }

    pub(super) fn marker(self, prev: u32, parent: u32) -> Vec<u8> {
        match self {
            Self::Classic => {
                let mut b = vec![0; CLASSIC_HEADER];
                b[..2].fill(0x21);
                put32(&mut b, 50, prev);
                put32(&mut b, 58, parent);
                seal_classic(&mut b);
                b
            }
            Self::Sit5 => {
                let mut b = sit5_header(SIT5_FIXED);
                b[9] = 0x40;
                put32(&mut b, 18, prev);
                put32(&mut b, 26, parent);
                put32(&mut b, 34, u32::MAX);
                seal(&mut b, 32);
                b
            }
        }
    }
}

fn sit5_header(len: usize) -> Vec<u8> {
    let mut h = vec![0; len];
    h[..4].fill(0xa5);
    h[4] = 1;
    put16(&mut h, 6, len as u16);
    h
}
