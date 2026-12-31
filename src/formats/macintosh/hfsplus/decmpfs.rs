// Transparent compression ("decmpfs"). A compressed file has an empty data
// fork; the extended attribute holds a header and either the content or
// nothing, in which case the content is in the resource fork. Layout found by
// black-box experiments, see docs/hfsplus/decmpfs.md.

use crate::compat::{Vec, format};
use crate::error::{Error, Result};
use crate::formats::common::lzfse::{lzfse_decode_exact, lzvn_decode_exact};
use crate::formats::common::zlib::zlib_decode_exact;
use crate::limits::{OutputBudget, checked_output_size, zeroed_buffer};

pub(super) const ATTRIBUTE_NAME: &str = "com.apple.decmpfs";

const MAGIC: [u8; 4] = *b"fpmc";
const HEADER_SIZE: usize = 16;
const CHUNK_SIZE: usize = 65536;
// Above the best ratio of any method (LZFSE, about 1700).
const MAX_EXPANSION: u64 = 2048;

fn malformed(what: impl core::fmt::Display) -> Error {
    Error::decompression(format!("decmpfs: {what}"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Method {
    Plain,
    MarkedPlain,
    Zlib,
    Lzvn,
    Lzfse,
}

impl Method {
    // `out` is not empty.
    fn decode(self, chunk: &[u8], out: &mut [u8]) -> Result<()> {
        // Chunks that do not shrink are stored behind a marker byte.
        let stored = match self {
            Self::Plain => Some(chunk),
            Self::MarkedPlain => Some(
                chunk
                    .strip_prefix(&[0xCC])
                    .ok_or_else(|| malformed("stored chunk without its marker"))?,
            ),
            Self::Zlib | Self::Lzfse => chunk.strip_prefix(&[0xFF]),
            Self::Lzvn => chunk.strip_prefix(&[0x06]),
        };
        if let Some(stored) = stored {
            let stored = stored
                .get(..out.len())
                .ok_or_else(|| malformed("stored chunk is cut short"))?;
            out.copy_from_slice(stored);
            return Ok(());
        }
        match self {
            Self::Zlib => zlib_decode_exact(chunk, out).map(|_| ()),
            Self::Lzvn => lzvn_decode_exact(chunk, out),
            _ => lzfse_decode_exact(chunk, out),
        }
    }
}

fn le32(data: &[u8], at: usize) -> Option<usize> {
    let bytes = data.get(at..)?.first_chunk::<4>()?;
    usize::try_from(u32::from_le_bytes(*bytes)).ok()
}

fn be32(data: &[u8], at: usize) -> Option<usize> {
    let bytes = data.get(at..)?.first_chunk::<4>()?;
    usize::try_from(u32::from_be_bytes(*bytes)).ok()
}

pub(super) struct Header<'a> {
    method: Method,
    in_resource_fork: bool,
    size: u64,
    inline: &'a [u8],
}

impl<'a> Header<'a> {
    pub(super) fn parse(attribute: &'a [u8]) -> Result<Self> {
        let (header, inline) = attribute
            .split_first_chunk::<HEADER_SIZE>()
            .ok_or_else(|| malformed("attribute too short"))?;
        if header[..4] != MAGIC {
            return Err(malformed("unknown signature"));
        }
        let kind = le32(header, 4).unwrap_or_default();
        let (method, in_resource_fork) = match kind {
            1 => (Method::Plain, false),
            3 => (Method::Zlib, false),
            4 => (Method::Zlib, true),
            7 => (Method::Lzvn, false),
            8 => (Method::Lzvn, true),
            9 => (Method::MarkedPlain, false),
            10 => (Method::MarkedPlain, true),
            11 => (Method::Lzfse, false),
            12 => (Method::Lzfse, true),
            _ => return Err(malformed(format_args!("unsupported type {kind}"))),
        };
        let mut size = [0; 8];
        size.copy_from_slice(&header[8..]);
        Ok(Self {
            method,
            in_resource_fork,
            size: u64::from_le_bytes(size),
            inline,
        })
    }

    pub(super) fn in_resource_fork(&self) -> bool {
        self.in_resource_fork
    }

    // `None` if the content does not fit `budget`.
    pub(super) fn decode(
        &self,
        resource_fork: &[u8],
        budget: &mut OutputBudget,
    ) -> Result<Option<Vec<u8>>> {
        if self.size == 0 {
            return Ok(Some(Vec::new()));
        }
        let packed = if self.in_resource_fork {
            resource_fork
        } else {
            self.inline
        };
        if self.size > (packed.len() as u64).saturating_mul(MAX_EXPANSION) {
            return Err(malformed("size out of proportion to the packed data"));
        }
        let size = checked_output_size(self.size, "decmpfs")?;
        if budget.charge(size, "decmpfs").is_err() {
            return Ok(None);
        }
        let mut out = zeroed_buffer(size, "decmpfs")?;
        if self.in_resource_fork {
            self.decode_chunks(packed, &mut out)?;
        } else {
            self.method.decode(packed, &mut out)?;
        }
        Ok(Some(out))
    }

    fn decode_chunks(&self, fork: &[u8], out: &mut [u8]) -> Result<()> {
        let table = if self.method == Method::Zlib {
            ChunkTable::in_resource(fork)
        } else {
            Some(ChunkTable::Offsets(fork))
        }
        .ok_or_else(|| malformed("chunk table is cut short"))?;

        // Chunks must follow each other: aliased ones would multiply the work.
        let mut previous_end = 0;
        for (index, part) in out.chunks_mut(CHUNK_SIZE).enumerate() {
            let (chunk, end) = table
                .chunk(index, previous_end)
                .ok_or_else(|| malformed(format_args!("chunk {index} is out of place")))?;
            self.method.decode(chunk, part)?;
            previous_end = end;
        }
        Ok(())
    }
}

enum ChunkTable<'a> {
    // Zlib: the data of the only resource, holding a count and then offset
    // and length pairs. Offsets count from the start of this slice.
    Pairs(&'a [u8]),
    // Others: offsets into the fork, one more than there are chunks. Some
    // writers add more entries, so the first offset is not a reliable count.
    Offsets(&'a [u8]),
}

impl<'a> ChunkTable<'a> {
    fn in_resource(fork: &'a [u8]) -> Option<Self> {
        let data = fork.get(be32(fork, 0)?..)?;
        let length = be32(data, 0)?;
        let resource = data.get(4..)?;
        Some(Self::Pairs(&resource[..length.min(resource.len())]))
    }

    fn chunk(&self, index: usize, previous_end: usize) -> Option<(&'a [u8], usize)> {
        let (data, start, end) = match *self {
            Self::Pairs(data) => {
                if index >= le32(data, 0)? {
                    return None;
                }
                let at = index.checked_mul(8)?.checked_add(4)?;
                let start = le32(data, at)?;
                (data, start, start.checked_add(le32(data, at + 4)?)?)
            }
            Self::Offsets(data) => {
                let at = index.checked_mul(4)?;
                (data, le32(data, at)?, le32(data, at.checked_add(4)?)?)
            }
        };
        if start < previous_end {
            return None;
        }
        Some((data.get(start..end)?, end))
    }
}

#[cfg(test)]
pub(super) mod testing {
    use super::*;

    pub(crate) fn attribute(kind: u32, size: u64, inline: &[u8]) -> Vec<u8> {
        let mut out = MAGIC.to_vec();
        out.extend_from_slice(&kind.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(inline);
        out
    }

    pub(crate) fn offsets_fork(chunks: &[&[u8]]) -> Vec<u8> {
        let mut at = 4 * (chunks.len() + 1);
        let mut out = (at as u32).to_le_bytes().to_vec();
        for chunk in chunks {
            at += chunk.len();
            out.extend_from_slice(&(at as u32).to_le_bytes());
        }
        out.extend(chunks.iter().copied().flatten());
        out
    }
}

#[cfg(test)]
mod tests {
    use super::testing::*;
    use super::*;

    fn decode(attribute: &[u8], fork: &[u8]) -> Result<Option<Vec<u8>>> {
        Header::parse(attribute)?.decode(fork, &mut OutputBudget::for_input(0, 1))
    }

    fn marked(marker: u8, data: &[u8]) -> Vec<u8> {
        let mut out = crate::compat::vec![marker];
        out.extend_from_slice(data);
        out
    }

    // Two stored zlib chunks in a resource, as (offset, length) pairs.
    fn zlib_fork(pairs: &[(u32, u32)], chunks: &[u8]) -> Vec<u8> {
        let mut data = (pairs.len() as u32).to_le_bytes().to_vec();
        for (offset, length) in pairs {
            data.extend_from_slice(&offset.to_le_bytes());
            data.extend_from_slice(&length.to_le_bytes());
        }
        data.extend_from_slice(chunks);
        let mut fork = crate::compat::vec![0; 256];
        fork[..4].copy_from_slice(&256u32.to_be_bytes());
        fork.extend_from_slice(&(data.len() as u32).to_be_bytes());
        fork.extend_from_slice(&data);
        fork
    }

    // Each accepted by macOS 27 for a file of 9 bytes.
    #[test]
    fn inline_forms() {
        let text = b"hi there\n";
        for (kind, payload) in [
            (1, text.to_vec()),
            (3, marked(0xFF, text)),
            (3, marked(0xFF, b"hi there\nzz")),
            (7, marked(0x06, text)),
            (7, marked(0x06, b"hi there\nzz")),
            (7, b"\xe9hi there\n\x06\0\0\0\0\0\0\0".to_vec()),
            (9, marked(0xCC, text)),
            (11, marked(0xFF, text)),
            (11, b"bvx-\x09\0\0\0hi there\nbvx$".to_vec()),
        ] {
            let got = decode(&attribute(kind, 9, &payload), &[]).unwrap();
            assert_eq!(got.as_deref(), Some(&text[..]), "type {kind}");
        }
        // Rejected by macOS as well.
        for (kind, payload) in [
            (3, marked(0x0F, text)),
            (9, text.to_vec()),
            (9, marked(0xFF, text)),
        ] {
            assert!(decode(&attribute(kind, 9, &payload), &[]).is_err());
        }
    }

    #[test]
    fn chunked_forms() {
        let content: Vec<u8> = (0..CHUNK_SIZE + 5).map(|i| (i % 251) as u8).collect();
        let (first, last) = content.split_at(CHUNK_SIZE);
        for (kind, marker) in [(8, 0x06), (10, 0xCC), (12, 0xFF)] {
            let fork = offsets_fork(&[&marked(marker, first), &marked(marker, last)]);
            let got = decode(&attribute(kind, content.len() as u64, &[]), &fork).unwrap();
            assert!(got.as_deref() == Some(&content[..]), "type {kind}");
        }

        let chunks = [marked(0xFF, first), marked(0xFF, last)].concat();
        let pairs = [(20, 65537), (65557, 6)];
        let header = attribute(4, content.len() as u64, &[]);
        let got = decode(&header, &zlib_fork(&pairs, &chunks)).unwrap();
        assert!(got.as_deref() == Some(&content[..]));

        // Overlapping, missing and out-of-range chunks.
        for pairs in [
            &[(20, 65537), (20, 65537)][..],
            &[(12, 65537)],
            &[(20, 65537), (u32::MAX, u32::MAX)],
        ] {
            assert!(decode(&header, &zlib_fork(pairs, &chunks)).is_err());
        }
    }

    #[test]
    fn damaged_input_is_an_error() {
        let good = attribute(3, 9, &marked(0xFF, b"hi there\n"));
        for len in 0..good.len() {
            assert!(decode(&good[..len], &[]).is_err(), "length {len}");
        }
        assert!(decode(&attribute(5, 9, b"hi there\n"), &[]).is_err());
        assert!(decode(&attribute(3, u64::MAX, &[0xFF; 64]), &[]).is_err());
        for kind in [4, 8, 10, 12] {
            for fork in [&[][..], &[0; 3], &[0; 64], &[0xFF; 64]] {
                assert!(decode(&attribute(kind, 9, &[]), fork).is_err());
            }
        }
    }

    #[test]
    fn empty_content_and_budget() {
        assert_eq!(
            decode(&attribute(4, 0, &[]), &[]).unwrap(),
            Some(Vec::new())
        );
        let header = attribute(1, 9, b"hi there\n");
        let mut budget = OutputBudget::for_input(0, 1);
        let all = usize::try_from(budget.remaining()).unwrap();
        budget.charge(all - 8, "test").unwrap();
        let got = Header::parse(&header).unwrap().decode(&[], &mut budget);
        assert_eq!(got.unwrap(), None);
    }
}
