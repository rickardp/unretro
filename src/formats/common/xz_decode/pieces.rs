// The same decoder piece by piece, holding little more than the dictionary.

use super::super::bcj::Bcj;
use super::super::crc32::crc32_update;
use super::super::delta::Delta;
use super::super::lzma::Lzma2;
use super::super::pieces::{FREE_INPUT, Pieces};
use super::{
    BlockHeader, Check, FOOTER_MAGIC, Filter, Reader, Record, SHA256_BLOCK, SHA256_INITIAL,
    STREAM_FOOTER_SIZE, STREAM_HEADER_SIZE, block_data, block_header, crc64_update, end_block_data,
    index, lzma2_error, malformed, out_of_memory, sha256_block, sha256_end, stream_flags,
    stream_footer, stream_header, stream_padding, truncated,
};
use crate::compat::{Box, Vec};
use crate::error::Result;

// Running integrity check of a block.
enum Digest {
    None,
    Crc32(u32),
    Crc64(u64),
    Sha256 {
        hash: [u32; 8],
        // Less than a block.
        tail: Vec<u8>,
        len: u64,
    },
}

impl Digest {
    const fn new(check: Check) -> Self {
        match check {
            Check::None => Self::None,
            Check::Crc32 => Self::Crc32(u32::MAX),
            Check::Crc64 => Self::Crc64(u64::MAX),
            Check::Sha256 => Self::Sha256 {
                hash: SHA256_INITIAL,
                tail: Vec::new(),
                len: 0,
            },
        }
    }

    fn update(&mut self, mut data: &[u8]) {
        match self {
            Self::None => {}
            Self::Crc32(register) => *register = crc32_update(*register, data),
            Self::Crc64(register) => *register = crc64_update(*register, data),
            Self::Sha256 { hash, tail, len } => {
                *len += data.len() as u64;
                if !tail.is_empty() {
                    let (head, rest) = data.split_at(data.len().min(SHA256_BLOCK - tail.len()));
                    tail.extend_from_slice(head);
                    data = rest;
                    if tail.len() < SHA256_BLOCK {
                        return;
                    }
                    sha256_block(hash, tail);
                    tail.clear();
                }
                let blocks = data.chunks_exact(SHA256_BLOCK);
                tail.extend_from_slice(blocks.remainder());
                for block in blocks {
                    sha256_block(hash, block);
                }
            }
        }
    }

    fn matches(&self, stored: &[u8]) -> bool {
        match self {
            Self::None => true,
            Self::Crc32(register) => (!register).to_le_bytes() == *stored,
            Self::Crc64(register) => (!register).to_le_bytes() == *stored,
            Self::Sha256 { hash, tail, len } => sha256_end(*hash, tail, *len) == *stored,
        }
    }
}

// Undoes a filter in front of LZMA2.
enum Undo {
    Delta(Box<Delta>),
    Branch {
        filter: Bcj,
        // The end of the data so far, which is not final yet: at most 15 bytes.
        held: Vec<u8>,
    },
}

impl Undo {
    fn new(filter: Filter) -> Self {
        match filter {
            Filter::Delta { distance } => Self::Delta(Box::new(Delta::new(distance))),
            Filter::Branch { arch, start } => Self::Branch {
                filter: Bcj::decoder(arch, start),
                held: Vec::new(),
            },
        }
    }

    // Leaves in `data` what is final of the held bytes and `data`; at the
    // end that is everything.
    fn run(&mut self, data: &mut Vec<u8>, end: bool) -> Result<()> {
        match self {
            Self::Delta(delta) => delta.undo(data),
            Self::Branch { filter, held } => {
                data.try_reserve(held.len()).map_err(|_| out_of_memory())?;
                data.splice(..0, held.drain(..));
                let done = filter.run(data);
                if !end {
                    held.extend_from_slice(&data[done..]);
                    data.truncate(done);
                }
            }
        }
        Ok(())
    }
}

struct Stream {
    flags: [u8; 2],
    check: Check,
    // Not known when decoding started within the stream. The index has been
    // verified then.
    records: Option<Vec<Record>>,
}

struct Block<'a> {
    header_size: usize,
    header: BlockHeader,
    data: &'a [u8],
    chunks: Lzma2,
    // In the order in which they are undone.
    filters: Vec<Undo>,
    digest: Digest,
    produced: u64,
}

// The start of a block or of the file.
pub(crate) struct StreamMark {
    // Of the stream, unless that is yet to begin.
    flags: Option<[u8; 2]>,
    pos: usize,
    verified: bool,
}

// Blocks of up to this size are held until they are verified, if all are.
// `xz -T0` makes them 24 MiB large by default.
const HELD_BLOCK: u64 = 32 * 1024 * 1024;
const PIECE: usize = 1024 * 1024;

// What the indexes in a file say, found from its end.
struct Sizes {
    content: u64,
    largest_block: u64,
}

impl Sizes {
    fn read(data: &[u8]) -> Option<Self> {
        let mut sizes = Self {
            content: 0,
            largest_block: 0,
        };
        let mut rest = data;
        while !rest.is_empty() {
            while let Some(before) = rest.strip_suffix(&[0; 4]) {
                rest = before;
            }
            let (before, footer) = rest.split_last_chunk::<STREAM_FOOTER_SIZE>()?;
            let backward = u32::from_le_bytes(*footer.get(4..)?.first_chunk()?);
            let index_size = usize::try_from((u64::from(backward) + 1) * 4).ok()?;
            let index = before.len().checked_sub(index_size)?;
            let mut reader = Reader {
                rest: before.get(index..)?,
                overrun: truncated,
            };
            if !footer.ends_with(&FOOTER_MAGIC) || reader.byte().ok()? != 0 {
                return None;
            }
            let mut start = index as u64;
            for _ in 0..reader.multibyte().ok()? {
                let unpadded = reader.multibyte().ok()?;
                let size = reader.multibyte().ok()?;
                start = start.checked_sub(unpadded.checked_next_multiple_of(4)?)?;
                sizes.content = sizes.content.checked_add(size)?;
                sizes.largest_block = sizes.largest_block.max(size);
            }
            let start = usize::try_from(start).ok()?;
            rest = rest.get(..start.checked_sub(STREAM_HEADER_SIZE)?)?;
        }
        Some(sizes)
    }
}

pub(crate) struct Streams<'a> {
    // Of the input.
    len: usize,
    reader: Reader<'a>,
    // `None` between streams.
    stream: Option<Stream>,
    block: Option<Box<Block<'a>>>,
    window: Vec<u8>,
    // Output of blocks with filters in front of LZMA2.
    filtered: Vec<u8>,
    first: bool,
    ended: bool,
    // Whether blocks are held until they are verified.
    verified: bool,
    // Bytes of a verified block in `window` that have been returned.
    given: Option<usize>,
}

impl<'a> Streams<'a> {
    pub(crate) fn verify_along(data: &[u8]) -> bool {
        Sizes::read(data).is_some_and(|sizes| sizes.largest_block <= HELD_BLOCK)
    }

    pub(crate) fn declared_len(data: &[u8]) -> Option<u64> {
        Sizes::read(data).map(|sizes| sizes.content)
    }

    fn at_start(data: &'a [u8], verified: bool) -> Self {
        Self {
            len: data.len(),
            reader: Reader {
                rest: data,
                overrun: truncated,
            },
            stream: None,
            block: None,
            window: Vec::new(),
            filtered: Vec::new(),
            first: true,
            ended: false,
            verified,
            given: None,
        }
    }

    // Leaves all of a block in `window`.
    fn whole_block(&mut self, mut block: Box<Block<'a>>) -> Result<()> {
        let limit = HELD_BLOCK as usize;
        while block
            .chunks
            .next(block.data, &mut self.window, limit)
            .map_err(|error| lzma2_error(&error))?
        {}
        block.produced = self.window.len() as u64;
        for filter in &mut block.filters {
            filter.run(&mut self.window, true)?;
        }
        block.digest.update(&self.window);
        self.end_block(&block)?;
        self.given = Some(0);
        Ok(())
    }

    fn open_block(&mut self, check: Check) -> Result<()> {
        let (header_size, header) = block_header(&mut self.reader)?;
        self.window.clear();
        self.block = Some(Box::new(Block {
            header_size,
            data: block_data(&self.reader, &header)?,
            chunks: Lzma2::new(header.chain.dict_size, 0),
            filters: header
                .chain
                .filters
                .iter()
                .rev()
                .flatten()
                .map(|&filter| Undo::new(filter))
                .collect(),
            digest: Digest::new(check),
            produced: 0,
            header,
        }));
        Ok(())
    }

    fn end_block(&mut self, block: &Block<'a>) -> Result<()> {
        let Some(stream) = &mut self.stream else {
            return Err(truncated());
        };
        let compressed = block.chunks.consumed();
        end_block_data(&mut self.reader, &block.header, compressed, block.produced)?;
        self.reader
            .padding(compressed, "xz: block padding is not zero")?;
        let check_size = stream.check.size();
        if !block.digest.matches(self.reader.take(check_size)?) {
            return Err(malformed("xz: integrity check mismatch"));
        }
        if let Some(records) = &mut stream.records {
            records.try_reserve(1).map_err(|_| out_of_memory())?;
            records.push(Record {
                unpadded_size: (block.header_size + compressed + check_size) as u64,
                uncompressed_size: block.produced,
            });
        }
        Ok(())
    }

    // Reads what is between two blocks.
    fn step(&mut self) -> Result<()> {
        let Some(stream) = &self.stream else {
            let (flags, check) = stream_header(&mut self.reader, self.first)?;
            self.first = false;
            self.stream = Some(Stream {
                flags,
                check,
                records: Some(Vec::new()),
            });
            return Ok(());
        };
        // A null byte where a block header size would be starts the index.
        if *self.reader.rest.first().ok_or_else(truncated)? != 0 {
            return self.open_block(stream.check);
        }
        let index_size = index(&mut self.reader, stream.records.as_deref())?;
        stream_footer(&mut self.reader, &stream.flags, index_size)?;
        self.stream = None;
        self.ended = !stream_padding(&mut self.reader.rest)?;
        Ok(())
    }
}

impl<'a> Pieces<'a> for Streams<'a> {
    type Mark = StreamMark;

    fn start(data: &'a [u8]) -> Self {
        Self::at_start(data, Self::verify_along(data))
    }

    fn resume(data: &'a [u8], mark: &StreamMark) -> Result<Self> {
        let mut streams = Self::at_start(data, mark.verified);
        let Some(flags) = mark.flags else {
            return Ok(streams);
        };
        streams.reader.rest = data.get(mark.pos..).ok_or_else(truncated)?;
        streams.first = false;
        streams.stream = Some(Stream {
            flags,
            check: stream_flags(&flags)?,
            records: None,
        });
        Ok(streams)
    }

    fn next(&mut self) -> Result<Option<&[u8]>> {
        if let Some(from) = self.given {
            let end = self.window.len().min(from + PIECE);
            self.given = Some(end).filter(|&end| end < self.window.len());
            return Ok(Some(&self.window[from..end]));
        }
        let Some(mut block) = self.block.take() else {
            if self.ended {
                return Ok(None);
            }
            self.step()?;
            return Ok(Some(&[]));
        };
        if self.verified {
            self.whole_block(block)?;
            return Ok(Some(&[]));
        }
        block.chunks.make_room(&mut self.window)?;
        let start = self.window.len();
        if !block
            .chunks
            .next(block.data, &mut self.window, usize::MAX)
            .map_err(|error| lzma2_error(&error))?
        {
            self.filtered.clear();
            for filter in &mut block.filters {
                filter.run(&mut self.filtered, true)?;
            }
            block.digest.update(&self.filtered);
            self.end_block(&block)?;
            return Ok(Some(&self.filtered));
        }
        let mut piece = &self.window[start..];
        block.produced += piece.len() as u64;
        if !block.filters.is_empty() {
            self.filtered.clear();
            self.filtered
                .try_reserve(piece.len())
                .map_err(|_| out_of_memory())?;
            self.filtered.extend_from_slice(piece);
            for filter in &mut block.filters {
                filter.run(&mut self.filtered, false)?;
            }
            piece = &self.filtered;
        }
        block.digest.update(piece);
        self.block = Some(block);
        Ok(Some(piece))
    }

    fn mark(&self) -> Option<StreamMark> {
        let stream = self
            .stream
            .as_ref()
            .filter(|_| self.block.is_none() && self.given.is_none())?;
        Some(StreamMark {
            flags: Some(stream.flags),
            pos: self.len - self.reader.rest.len(),
            verified: self.verified,
        })
    }

    // `start` reads all indexes.
    fn origin(&self) -> Option<StreamMark> {
        Some(StreamMark {
            flags: None,
            pos: 0,
            verified: self.verified,
        })
    }

    fn input_read(&self) -> u64 {
        let in_block = self.block.as_ref().map_or(0, |it| it.chunks.consumed());
        let read = (self.len - self.reader.rest.len() + in_block) as u64;
        let held = self.given.map_or(0, |from| self.window.len() - from) as u64;
        read.saturating_sub(held * FREE_INPUT)
    }
}
