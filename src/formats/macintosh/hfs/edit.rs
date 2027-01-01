//! Edits of Macintosh volumes, bare or in a supported disk image.
use crate::edit::{
    attributes::encode::MacFields,
    budget::Budget,
    fixed::{Catalog, FixedEditor},
};
use crate::{Error, Result, sanitize_path_component};
use std::{
    collections::{BTreeMap, HashSet},
    ops::Range,
};
mod btree;
mod classic;
mod format;
mod image;
mod mfs;
mod names;
mod plus;
mod space;
mod udif;
mod unicode;
mod unicode_tables;
mod volume;

fn invalid() -> Error {
    Error::invalid_format("inconsistent Macintosh volume allocation or catalog")
}
fn unsupported() -> Error {
    Error::unsupported("unsupported Macintosh volume layout for editing")
}
fn word(b: &[u8], i: usize) -> usize {
    u16::from_be_bytes(b[i..i + 2].try_into().unwrap()).into()
}
fn long(b: &[u8], i: usize) -> usize {
    u32::from_be_bytes(b[i..i + 4].try_into().unwrap()) as usize
}
fn big(b: &[u8], i: usize) -> Result<usize> {
    usize::try_from(u64::from_be_bytes(b[i..i + 8].try_into().unwrap())).map_err(|_| invalid())
}
struct Allocation {
    start: usize,
    size: usize,
    count: usize,
    claimed: BTreeMap<usize, usize>,
}
impl Allocation {
    fn new(start: usize, size: usize, count: usize, end: usize) -> Result<Self> {
        if size < 512
            || size % 512 != 0
            || count == 0
            || size
                .checked_mul(count)
                .and_then(|n| start.checked_add(n))
                .is_none_or(|n| n > end)
        {
            return Err(invalid());
        }
        Ok(Self {
            start,
            size,
            count,
            claimed: BTreeMap::new(),
        })
    }
    fn claim(&mut self, first: usize, n: usize) -> Result<Range<usize>> {
        let end = first
            .checked_add(n)
            .filter(|e| *e <= self.count)
            .ok_or_else(invalid)?;
        if n == 0
            || self
                .claimed
                .range(..end)
                .next_back()
                .is_some_and(|(_, e)| *e > first)
        {
            return Err(invalid());
        }
        self.claimed.insert(first, end);
        Ok(self.start + first * self.size..self.start + end * self.size)
    }
    fn bitmap(&self, map: &[u8]) -> Result<()> {
        if map.len() < self.count.div_ceil(8) {
            return Err(invalid());
        }
        for (&first, &end) in &self.claimed {
            for b in first..end {
                if map[b / 8] & (0x80 >> (b % 8)) == 0 {
                    return Err(invalid());
                }
            }
        }
        Ok(())
    }
}
struct Members {
    records: Vec<(String, Range<usize>)>,
    unsupported: Vec<String>,
    names: HashSet<String>,
    // Catalog record of each writable file.
    catalog: BTreeMap<String, usize>,
}
impl Members {
    fn new() -> Self {
        Self {
            records: Vec::new(),
            unsupported: Vec::new(),
            names: HashSet::new(),
            catalog: BTreeMap::new(),
        }
    }
    fn key(&self, path: &str) -> String {
        path.to_ascii_lowercase()
    }
    fn writable(&mut self, path: &str, record: usize) {
        self.catalog.insert(self.key(path), record);
    }
    fn path(&mut self, path: &str, budget: &mut Budget) -> Result<()> {
        budget.charge(1, path.len(), 0)?;
        if !self.names.insert(self.key(path)) {
            return Err(invalid());
        }
        Ok(())
    }
    fn finish(mut self, fields: MacFields, budget: &mut Budget) -> Result<FixedEditor> {
        self.records.sort_unstable_by_key(|(_, r)| (r.start, r.end));
        let mut editor = FixedEditor::for_forks();
        for (name, r) in self.records {
            editor.push(name, r, budget)?;
        }
        for name in self.unsupported {
            editor.push_unsupported(name, budget)?;
        }
        editor.set_catalog(Catalog {
            fields,
            records: self.catalog,
        });
        Ok(editor)
    }
}
fn check_name(name: &str) -> Result<()> {
    if name.is_empty()
        || sanitize_path_component(name) != name
        || name.eq_ignore_ascii_case("..namedfork")
    {
        Err(unsupported())
    } else {
        Ok(())
    }
}
pub(crate) fn open(
    bytes: &[u8],
    budget: &mut Budget,
) -> Result<Box<dyn crate::edit::ArchiveEditor>> {
    image::open(bytes, budget)
}

// The HFS Plus volume in an HFS wrapper, which holds it in blocks marked as bad
// (TN1150, "HFS Wrapper").
fn embedded(bytes: &[u8], h: &[u8]) -> Result<Option<Range<usize>>> {
    if &h[..2] != b"BD" || &h[124..126] != b"H+" {
        return Ok(None);
    }
    let geometry = classic::geometry(h);
    let range = geometry.range((word(h, 126) as u32, word(h, 128) as u32));
    let signature = bytes
        .get(range.clone())
        .and_then(|volume| volume.get(1024..1026));
    if !matches!(signature, Some(b"H+" | b"HX")) {
        return Err(unsupported());
    }
    Ok(Some(range))
}

fn bare(bytes: &[u8], budget: &mut Budget, checksummed_udif: bool) -> Result<image::Forks> {
    let mut h = bytes.get(1024..1536).ok_or_else(unsupported)?;
    if bytes.len() % 512 != 0 || super::is_udif(bytes) || super::diskcopy_volume(bytes).is_some() {
        return Err(unsupported());
    }
    // Optical bridges can share extents with another filesystem.
    if bytes.get(..2) == Some(b"ER")
        || bytes.chunks_exact(2048).skip(16).take(64).any(|s| {
            matches!(&s[1..6], b"CD001" | b"BEA01" | b"NSR02" | b"NSR03") || &s[9..14] == b"CDROM"
        })
    {
        return Err(unsupported());
    }
    let mut range = 0..bytes.len();
    if let Some(volume) = embedded(bytes, h)? {
        h = bytes[volume.clone()]
            .get(1024..1536)
            .ok_or_else(unsupported)?;
        range = volume;
    }
    let sig = &h[..2];
    let vol_flags = if sig == b"H+" || sig == b"HX" {
        long(h, 4)
    } else {
        word(h, 10)
    };
    if (sig != [0xd2, 0xd7] && !(sig == b"BD" && checksummed_udif) && vol_flags & 0x100 == 0)
        || vol_flags & (0x80 | 0x800 | 0x1000 | 0x8000) != 0
    {
        return Err(Error::unsupported(
            "editing a dirty or locked Macintosh volume",
        ));
    }
    if sig == [0xd2, 0xd7] {
        return mfs::open(bytes, h, budget).map(image::Forks::Fixed);
    }
    if !matches!(sig, b"BD" | b"H+" | b"HX")
        || range.len() < 2048
        || bytes.get(range.end - 1024..range.end - 1022) != Some(sig)
    {
        return Err(unsupported());
    }
    volume::Volume::open(bytes, range, budget).map(|volume| image::Forks::Volume(Box::new(volume)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn mounted_classic_volume_requires_matching_alternate_metadata_extents() {
        let mut disk = Vec::new();
        flate2::read::GzDecoder::new(
            &include_bytes!("../../../../testdata/mac-edit/classic.img.gz")[..],
        )
        .read_to_end(&mut disk)
        .unwrap();
        disk[1024 + 10] &= !1;
        let alternate = disk.len() - 1024;
        disk[alternate + 10] &= !1;
        assert!(bare(&disk, &mut Budget::new(Default::default()), true).is_ok());
        disk[alternate + 150] ^= 1;
        assert!(bare(&disk, &mut Budget::new(Default::default()), true).is_err());
    }
}
