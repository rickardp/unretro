// The element list (container.md 4).

use crate::compat::{Cow, Vec};

#[cfg(feature = "edit")]
use super::bits::BitWriter;
use super::bits::{BitReader, align, read_p2};

pub(super) mod kind {
    pub(crate) const END: u64 = 0;
    pub(crate) const DATA: u64 = 1;
    pub(crate) const FILE: u64 = 2;
    pub(crate) const FORK: u64 = 3;
    pub(crate) const FOLDER: u64 = 4;
    pub(crate) const CATALOG: u64 = 5;
    pub(crate) const CLUE: u64 = 6;
    pub(crate) const ROOT: u64 = 7;
    pub(crate) const BOUNDARY: u64 = 8;
    pub(crate) const ARCHIVE_RECORD: u64 = 9;
    pub(crate) const RECEIPT: u64 = 10;
    pub(crate) const INDEX: u64 = 11;
    pub(crate) const LOCATOR: u64 = 12;
    pub(crate) const LINK: u64 = 14;
}

pub(super) mod attribute {
    pub(crate) const IDENTIFIER: u64 = 1;
    pub(crate) const PARENT: u64 = 2;
    pub(crate) const STREAM: u64 = 3;
    pub(crate) const INDEX: u64 = 4;
    pub(crate) const LENGTH: u64 = 5;
    pub(crate) const CATALOG: u64 = 6;
    pub(crate) const RECORD: u64 = 7;
}

pub(super) mod algorithm {
    pub(crate) const COMPRESSION: u64 = 1;
    pub(crate) const CHECKSUM: u64 = 2;
    pub(crate) const FILTER: u64 = 3;
    pub(crate) const ENCRYPTION: u64 = 4;
    pub(crate) const REDUNDANCY: u64 = 5;
    pub(crate) const STORED_CHECKSUM: u64 = 6;
}

// More pairs than there are known keys.
const MAX_PAIRS: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Element {
    // Set except on some boundaries (4.7).
    pub flag: bool,
    pub kind: u64,
    pub attributes: Vec<(u64, u64)>,
    // Key, value and, for `ENCRYPTION` only, a second value.
    pub algorithms: Vec<(u64, u64, u64)>,
}

impl Element {
    // The header at the start of a byte. `None` if it is cut off or corrupt;
    // the part specific to the type follows without a gap.
    pub(super) fn read(bits: &mut BitReader<'_>) -> Option<Self> {
        align(bits);
        let flag = bits.read_bit()? == 1;
        let kind = read_p2(bits)?;
        let mut attributes: Vec<(u64, u64)> = Vec::new();
        loop {
            let key = read_p2(bits)?;
            if key == 0 {
                break;
            }
            let repeated = attributes.iter().any(|&(other, _)| other == key);
            if repeated || attributes.len() == MAX_PAIRS {
                return None;
            }
            attributes.push((key, read_p2(bits)?));
        }
        let mut algorithms: Vec<(u64, u64, u64)> = Vec::new();
        loop {
            let key = read_p2(bits)?;
            if key == 0 {
                break;
            }
            let repeated = algorithms.iter().any(|&(other, ..)| other == key);
            if repeated || algorithms.len() == MAX_PAIRS {
                return None;
            }
            let value = read_p2(bits)?;
            let second = if key == algorithm::ENCRYPTION {
                read_p2(bits)?
            } else {
                0
            };
            algorithms.push((key, value, second));
        }
        Some(Self {
            flag,
            kind,
            attributes,
            algorithms,
        })
    }

    // The reverse of `read`.
    #[cfg(feature = "edit")]
    pub(super) fn write(&self, bits: &mut BitWriter) {
        bits.align();
        bits.bit(self.flag.into());
        bits.p2(self.kind);
        for &(key, value) in &self.attributes {
            bits.p2(key);
            bits.p2(value);
        }
        bits.p2(0);
        for &(key, value, second) in &self.algorithms {
            bits.p2(key);
            bits.p2(value);
            if key == algorithm::ENCRYPTION {
                bits.p2(second);
            }
        }
        bits.p2(0);
    }

    // Replaces a value or adds one behind the others.
    #[cfg(feature = "edit")]
    pub(super) fn set_attribute(&mut self, key: u64, value: u64) {
        match self.attributes.iter_mut().find(|pair| pair.0 == key) {
            Some(pair) => pair.1 = value,
            None => self.attributes.push((key, value)),
        }
    }

    pub(super) fn attribute(&self, key: u64) -> Option<u64> {
        self.attributes
            .iter()
            .find_map(|&(other, value)| (other == key).then_some(value))
    }

    pub(super) fn algorithm(&self, key: u64) -> Option<u64> {
        self.algorithms
            .iter()
            .find_map(|&(other, value, _)| (other == key).then_some(value))
    }
}

// Passes one stream of blocks (4.5) and hands each block to `block`.
fn read_blocks<'a>(
    data: &'a [u8],
    bits: &mut BitReader<'_>,
    mut block: impl FnMut(&'a [u8]),
) -> Option<()> {
    loop {
        align(bits);
        let len = read_p2(bits)?;
        if len == 0 {
            return Some(());
        }
        align(bits);
        let start = usize::try_from(bits.bit_pos() / 8).ok()?;
        let end = start.checked_add(usize::try_from(len).ok()?)?;
        block(data.get(start..end)?);
        bits.skip_bits(len.checked_mul(8)?)?;
    }
}

// Real archives have no larger ones.
#[cfg(feature = "edit")]
const BLOCK: usize = 65_536;

// The bytes of a stream of blocks around `data`.
#[cfg(feature = "edit")]
pub(super) fn write_blocks(data: &[u8], out: &mut dyn std::io::Write) -> std::io::Result<()> {
    let size = |len: usize, out: &mut dyn std::io::Write| {
        let mut bits = BitWriter::default();
        bits.p2(len as u64);
        out.write_all(&bits.bytes)
    };
    for block in data.chunks(BLOCK) {
        size(block.len(), out)?;
        out.write_all(block)?;
    }
    size(0, out)
}

// The data stream and the checksum stream of an element.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Stream {
    start: usize,
    // Behind the closing size of the data stream.
    #[cfg(feature = "edit")]
    end: usize,
    // Unless the checksum stream holds four bytes.
    pub checksum: Option<u32>,
}

impl Stream {
    fn read(data: &[u8], bits: &mut BitReader<'_>) -> Option<Self> {
        align(bits);
        let start = usize::try_from(bits.bit_pos() / 8).ok()?;
        read_blocks(data, bits, |_| {})?;
        #[cfg(feature = "edit")]
        let end = usize::try_from(bits.bit_pos().div_ceil(8)).ok()?;
        let (mut value, mut len) = (0, 0usize);
        read_blocks(data, bits, |block| {
            len = len.saturating_add(block.len());
            for &byte in block.iter().take(4) {
                value = (value << 8) | u32::from(byte);
            }
        })?;
        Some(Self {
            start,
            #[cfg(feature = "edit")]
            end,
            checksum: (len == 4).then_some(value),
        })
    }

    // The length of the data stream with the sizes of its blocks.
    #[cfg(feature = "edit")]
    pub(super) const fn len(&self) -> usize {
        self.end - self.start
    }

    // The joined blocks; `data` is what the stream was read from.
    pub(super) fn contents<'a>(&self, data: &'a [u8]) -> Cow<'a, [u8]> {
        let data = data.get(self.start..).unwrap_or(&[]);
        let mut joined = Cow::Borrowed(&[][..]);
        read_blocks(data, &mut BitReader::new(data), |block| {
            if joined.is_empty() {
                joined = Cow::Borrowed(block);
            } else {
                joined.to_mut().extend_from_slice(block);
            }
        });
        joined
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Item {
    End,
    // A file, a folder or the record of the archive itself.
    Entry(Element),
    Fork(Element, u64),
    // A catalog, data, or anything unknown.
    Stream(Element, Stream),
    // Carries nothing a reader needs.
    Mark(Element),
}

impl Item {
    // The next element with all that belongs to it. `None` if it is cut off or
    // corrupt, or if its layout is not known.
    pub(super) fn read(data: &[u8], bits: &mut BitReader<'_>) -> Option<Self> {
        let element = Element::read(bits)?;
        Some(match element.kind {
            kind::END => Self::End,
            kind::FILE | kind::FOLDER | kind::ARCHIVE_RECORD => Self::Entry(element),
            kind::FORK => Self::Fork(element, read_p2(bits)?),
            kind::BOUNDARY => Self::Mark(element),
            kind::CLUE => {
                align(bits);
                let len = element.attribute(attribute::LENGTH).unwrap_or(0);
                bits.skip_bits(len.checked_mul(8)?)?;
                Self::Mark(element)
            }
            kind::ROOT | kind::RECEIPT => return None,
            _ => Self::Stream(element, Stream::read(data, bits)?),
        })
    }
}
