//! The program in front of the data.

use crate::compat::Vec;
use crate::formats::common::crc32::crc32;
use crate::formats::dos::listing::{le16, le32, le32_size, slice};

const MAX_SECTIONS: u16 = 96;
// Bounds for the search of the resources.
const MAX_RESOURCES: usize = 4096;
const MAX_EMBEDDED: usize = 16;
const MAX_DIRECTORY: usize = 256;

const MSI_SIGNATURE: &[u8] = b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1";
const MSI_SEARCH: usize = 65536;
const MSI_CANDIDATES: usize = 4;

pub(super) enum Program<'a> {
    // With the start of the overlay.
    Ne(usize),
    Pe(Pe<'a>),
}

pub(super) struct Pe<'a> {
    data: &'a [u8],
    sections: Vec<Section<'a>>,
    resources: Option<u32>,
}

struct Section<'a> {
    name: &'a [u8],
    address: u32,
    offset: usize,
    size: usize,
}

impl<'a> Program<'a> {
    pub(super) fn read(data: &'a [u8]) -> Option<Self> {
        if !data.starts_with(b"MZ") {
            return None;
        }
        let at = le32_size(data, 60)?;
        let header = data.get(at..)?;
        if header.starts_with(b"PE\0\0") {
            return Pe::read(data, header).map(Self::Pe);
        }
        if header.starts_with(b"NE") {
            return ne_overlay(header).map(Self::Ne);
        }
        None
    }
}

fn ne_overlay(header: &[u8]) -> Option<usize> {
    let field = |at| le16(header, at).map(usize::from);
    let shift = match le16(header, 50)? {
        0 => 9,
        shift @ 1..=15 => shift,
        _ => return None,
    };
    let segments = slice(header, field(34)?, 8 * field(28)?)?;
    let mut end = 0u64;
    for segment in segments.chunks_exact(8) {
        let position = u64::from(le16(segment, 0)?);
        if position != 0 {
            let len = match le16(segment, 2)? {
                0 => 65536,
                len => u64::from(len),
            };
            end = end.max((position << shift) + len);
        }
    }

    let (table, names) = (field(36)?, field(38)?);
    if table != names {
        let table = header.get(table..)?;
        let table = &table[..table.len().min(65536)];
        let shift = le16(table, 0).filter(|&shift| shift <= 15)?;
        let mut at = 2;
        while le16(table, at)? != 0 {
            let count = usize::from(le16(table, at + 2)?);
            for entry in slice(table, at + 8, 12 * count)?.chunks_exact(12) {
                let position = u64::from(le16(entry, 0)?);
                let len = u64::from(le16(entry, 2)?);
                end = end.max((position + len) << shift);
            }
            at += 8 + 12 * count;
        }
    }
    usize::try_from(end).ok().filter(|&end| end > 0)
}

impl<'a> Pe<'a> {
    fn read(data: &'a [u8], header: &'a [u8]) -> Option<Self> {
        let count = le16(header, 6).filter(|&count| count <= MAX_SECTIONS)?;
        let optional = slice(header, 24, usize::from(le16(header, 20)?))?;
        let table = slice(header, 24 + optional.len(), 40 * usize::from(count))?;
        let sections = table
            .chunks_exact(40)
            .filter_map(|section| {
                Some(Section {
                    name: &section[..8],
                    address: le32(section, 12)?,
                    size: le32_size(section, 16).filter(|&size| size > 0)?,
                    offset: le32_size(section, 20)?,
                })
            })
            .collect();
        let directories = match le16(optional, 0)? {
            0x010B => 96,
            0x020B => 112,
            _ => return None,
        };
        let resources = le32(optional, directories - 4)
            .filter(|&count| count > 2)
            .and_then(|_| le32(optional, directories + 16))
            .filter(|&address| address > 0);
        Some(Self {
            data,
            sections,
            resources,
        })
    }

    pub(super) fn overlay(&self) -> Option<usize> {
        self.sections
            .iter()
            .map(|section| section.offset.checked_add(section.size))
            .max()?
    }

    // From the address to the end of its section.
    fn at(&self, address: u32) -> Option<&'a [u8]> {
        self.sections.iter().find_map(|section| {
            let inside = usize::try_from(address.checked_sub(section.address)?).ok()?;
            self.raw(section)?.get(inside..)
        })
    }

    fn raw(&self, section: &Section<'_>) -> Option<&'a [u8]> {
        let rest = self.data.get(section.offset..)?;
        Some(&rest[..rest.len().min(section.size)])
    }

    // Programs among the resources, each up to the end of the section: the
    // size of such a resource is not right.
    pub(super) fn embedded(&self) -> Vec<&'a [u8]> {
        let mut found = Vec::new();
        let Some(tree) = self.resources.and_then(|address| self.at(address)) else {
            return found;
        };
        let mut pending = Vec::from([(0usize, 0u8)]);
        let mut left = MAX_RESOURCES;
        while let Some((directory, level)) = pending.pop() {
            let entries = (|| {
                let named = le16(tree, directory.checked_add(12)?)?;
                let count = usize::from(named) + usize::from(le16(tree, directory + 14)?);
                let rest = tree.get(directory + 16..)?;
                Some(rest.chunks_exact(8).take(count))
            })();
            for entry in entries.into_iter().flatten() {
                if left == 0 || found.len() == MAX_EMBEDDED {
                    return found;
                }
                left -= 1;
                let Some(target) = le32(entry, 4) else {
                    continue;
                };
                let Ok(at) = usize::try_from(target & 0x7FFF_FFFF) else {
                    continue;
                };
                if target >> 31 != 0 {
                    if level < 2 && pending.len() < MAX_DIRECTORY {
                        pending.push((at, level + 1));
                    }
                    continue;
                }
                let program = le32(tree, at).and_then(|address| self.at(address));
                found.extend(program.filter(|program| program.starts_with(b"MZ")));
            }
        }
        found
    }

    // The database that Wise for Windows Installer wraps.
    pub(super) fn wrapped_msi(&self) -> Option<&'a [u8]> {
        let section = self
            .sections
            .iter()
            .find(|section| section.name == b".WISE\0\0\0")?;
        let raw = self.raw(section)?;
        let size = le32_size(raw, 24)?
            .checked_sub(4)
            .filter(|&size| size > 0)?;
        raw[..raw.len().min(MSI_SEARCH)]
            .windows(MSI_SIGNATURE.len())
            .enumerate()
            .filter(|(_, window)| *window == MSI_SIGNATURE)
            .take(MSI_CANDIDATES)
            .find_map(|(at, _)| {
                let database = slice(raw, at, size)?;
                (le32(raw, at + size)? == crc32(database)).then_some(database)
            })
    }
}
