//! Allocation blocks of a Macintosh volume.
use crate::{Error, Result, edit::Payload};
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    io::{self, Write},
    ops::Range,
};

/// First allocation block and number of blocks.
pub(super) type Extent = (u32, u32);

pub(super) fn blocks(extents: &[Extent]) -> u32 {
    extents.iter().map(|&(_, len)| len).sum()
}

pub(super) fn full(reason: &str) -> Error {
    io::Error::new(io::ErrorKind::StorageFull, reason).into()
}

pub(super) struct Space {
    /// The allocation bitmap, without the bits behind the last block.
    pub bitmap: Vec<u8>,
    pub free: u32,
    // Start and length of each free run, and the reverse.
    runs: BTreeMap<u32, u32>,
    sizes: BTreeSet<Extent>,
}
impl Space {
    pub fn new(bitmap: &[u8], count: u32) -> Self {
        let mut space = Self {
            bitmap: bitmap.to_vec(),
            free: 0,
            runs: BTreeMap::new(),
            sizes: BTreeSet::new(),
        };
        let used = |block: u32| bitmap[block as usize / 8] & (0x80 >> (block % 8)) != 0;
        let mut start = 0;
        for block in 0..=count {
            if block == count || used(block) {
                if block > start {
                    space.insert((start, block - start));
                }
                start = block + 1;
            }
        }
        space
    }
    fn insert(&mut self, (start, len): Extent) {
        self.free += len;
        self.runs.insert(start, len);
        self.sizes.insert((len, start));
    }
    fn remove(&mut self, (start, len): Extent) {
        self.free -= len;
        self.runs.remove(&start);
        self.sizes.remove(&(len, start));
    }
    fn mark(&mut self, (start, len): Extent, used: bool) {
        for block in start..start + len {
            let byte = &mut self.bitmap[block as usize / 8];
            let bit = 0x80 >> (block % 8);
            if used {
                *byte |= bit;
            } else {
                *byte &= !bit;
            }
        }
    }
    pub fn release(&mut self, (mut start, mut len): Extent) {
        if len == 0 {
            return;
        }
        self.mark((start, len), false);
        if let Some((&before, &size)) = self.runs.range(..start).next_back() {
            if before + size == start {
                self.remove((before, size));
                start = before;
                len += size;
            }
        }
        if let Some(&size) = self.runs.get(&(start + len)) {
            self.remove((start + len, size));
            len += size;
        }
        self.insert((start, len));
    }
    // Take the first blocks of a free run.
    fn claim(&mut self, run: Extent, len: u32) -> Extent {
        self.remove(run);
        if run.1 > len {
            self.insert((run.0 + len, run.1 - len));
        }
        self.mark((run.0, len), true);
        (run.0, len)
    }
    /// Free blocks in pieces of `unit` blocks.
    pub fn available(&self, unit: u32) -> u32 {
        self.runs.values().map(|len| len / unit * unit).sum()
    }
    fn check_free(&self, len: u32, unit: u32) -> Result<()> {
        if len % unit != 0 {
            return Err(super::invalid());
        }
        if len > self.free {
            return Err(full("the volume is full"));
        }
        if unit > 1 && len > self.available(unit) {
            return Err(full("the free space is too fragmented"));
        }
        Ok(())
    }
    /// Take blocks from the smallest run that holds them all, or else from the
    /// largest ones, in multiples of `unit`, as `len` must be.
    pub fn take(&mut self, mut len: u32, unit: u32) -> Result<Vec<Extent>> {
        self.check_free(len, unit)?;
        let mut extents = Vec::new();
        while len > 0 {
            let fitting = self.sizes.range((len, 0)..).next();
            let &(size, start) = fitting.or(self.sizes.last()).unwrap();
            let part = len.min(size / unit * unit);
            extents.push(self.claim((start, size), part));
            len -= part;
        }
        Ok(extents)
    }
    /// Lengthen a file by at least `least` blocks, at its end if there is room.
    /// It gets `wanted` blocks if that does not take more pieces, whose number
    /// can be limited.
    pub fn extend(
        &mut self,
        extents: &mut Vec<Extent>,
        least: u32,
        wanted: u32,
        unit: u32,
    ) -> Result<()> {
        let whole = |size: u32| size / unit * unit;
        let end = extents.last().map_or(0, |last| last.0 + last.1);
        let behind = self.runs.get(&end).copied().unwrap_or(0);
        let largest = self.sizes.last().map_or(0, |&(size, _)| size);
        let fits = if least <= whole(behind) {
            wanted <= whole(behind)
        } else {
            wanted <= whole(largest)
        };
        let mut len = if fits { wanted } else { least };
        self.check_free(len, unit)?;
        if let Some(last) = extents.last_mut().filter(|_| behind >= unit) {
            let part = len.min(whole(behind));
            last.1 += self.claim((end, behind), part).1;
            len -= part;
        }
        extents.extend(self.take(len, unit)?);
        Ok(())
    }
}

/// Where the blocks of a volume are.
#[derive(Clone, Copy)]
pub(super) struct Geometry {
    pub start: usize,
    pub block: usize,
    pub count: usize,
}
impl Geometry {
    pub fn range(self, (start, len): Extent) -> Range<usize> {
        let at = self.start + start as usize * self.block;
        at..at + len as usize * self.block
    }
    /// The first bytes of a file, if they lie together.
    pub fn contiguous(self, extents: &[Extent], size: usize) -> Option<Range<usize>> {
        let start = self.range(*extents.first()?).start;
        extents
            .windows(2)
            .all(|pair| pair[0].0 + pair[0].1 == pair[1].0)
            .then_some(start..start + size)
    }
    /// The first bytes of a file.
    pub fn load<'a>(self, bytes: &'a [u8], extents: &[Extent], size: usize) -> Cow<'a, [u8]> {
        if let Some(range) = self.contiguous(extents, size) {
            return Cow::Borrowed(&bytes[range]);
        }
        let mut data = Vec::with_capacity(size);
        for &extent in extents {
            let part = &bytes[self.range(extent)];
            data.extend_from_slice(&part[..part.len().min(size - data.len())]);
        }
        Cow::Owned(data)
    }
}

/// Finds places of a file in the volume.
pub(super) struct Placed {
    // Offset in the file and place of each extent.
    extents: Vec<(usize, Range<usize>)>,
}
impl Placed {
    pub fn new(geometry: Geometry, extents: &[Extent]) -> Self {
        let mut at = 0;
        let extents = extents.iter().map(|&extent| {
            let range = geometry.range(extent);
            let start = at;
            at += range.len();
            (start, range)
        });
        Self {
            extents: extents.collect(),
        }
    }
    /// The places of this part of the file, which is within its extents.
    pub fn split(&self, part: Range<usize>) -> Vec<Range<usize>> {
        let mut at = part.start;
        let mut places = Vec::new();
        let first = self.extents.partition_point(|(start, _)| *start <= at);
        for (start, range) in &self.extents[first.saturating_sub(1)..] {
            if at >= part.end {
                break;
            }
            let place = range.start + at - start;
            let len = (range.end - place).min(part.end - at);
            places.push(place..place + len);
            at += len;
        }
        places
    }
}

enum Piece<'a> {
    Payload(Payload<'a>),
    Bytes(Vec<u8>),
}

/// New contents for parts of a volume that do not overlap.
#[derive(Default)]
pub(super) struct Patches<'a>(BTreeMap<usize, Piece<'a>>);
impl<'a> Patches<'a> {
    pub fn set(&mut self, at: usize, bytes: Vec<u8>) {
        self.0.insert(at, Piece::Bytes(bytes));
    }
    /// Store a part of a file that starts at `at` in it.
    pub fn set_split(&mut self, file: &Placed, at: usize, mut bytes: &[u8]) {
        for place in file.split(at..at + bytes.len()) {
            let (part, rest) = bytes.split_at(place.len());
            self.set(place.start, part.to_vec());
            bytes = rest;
        }
    }
    /// Store the contents of a file. `clear` erases the rest of its last block.
    pub fn put(&mut self, volume: Geometry, extents: &[Extent], data: &Payload<'a>, clear: bool) {
        let mut done = 0;
        for &extent in extents {
            let range = volume.range(extent);
            let len = range.len().min(data.len() - done);
            if len > 0 {
                let part = data.part(done..done + len);
                self.0.insert(range.start, Piece::Payload(part));
            }
            if clear && len < range.len() {
                self.set(range.start + len, vec![0; range.len() - len]);
            }
            done += len;
        }
    }
    pub fn write(self, bytes: &[u8], out: &mut dyn Write) -> Result<()> {
        let mut at = 0;
        for (start, piece) in self.0 {
            out.write_all(bytes.get(at..start).ok_or_else(super::invalid)?)?;
            at = start;
            match piece {
                Piece::Payload(data) => {
                    data.write_to(out)?;
                    at += data.len();
                }
                Piece::Bytes(data) => {
                    out.write_all(&data)?;
                    at += data.len();
                }
            }
        }
        out.write_all(bytes.get(at..).ok_or_else(super::invalid)?)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_of_a_unit_are_refused() {
        // Free runs of two and three blocks.
        let mut space = Space::new(&[0b1100_1000], 8);
        assert_eq!(space.free, 5);
        assert!(space.take(3, 2).is_err());
        let mut extents = vec![(0, 2)];
        for [least, wanted] in [[3, 4], [1, 1]] {
            assert!(space.extend(&mut extents, least, wanted, 2).is_err());
        }
        assert_eq!((&extents[..], space.free), (&[(0, 2)][..], 5));
        space.extend(&mut extents, 4, 4, 2).unwrap();
        assert_eq!((&extents[..], space.free), (&[(0, 4), (5, 2)][..], 1));
    }
}
