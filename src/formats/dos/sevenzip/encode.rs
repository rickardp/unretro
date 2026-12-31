// Packs a folder with the same coders as before.

mod bcj2;
mod deflate64;
mod ppmd;
mod range;
#[cfg(test)]
mod tests;

use std::cell::{Cell, RefCell};
use std::io::{self, Read, Write};
use std::ops::Range;
use std::rc::Rc;

use bzip2::write::BzEncoder;
use flate2::write::DeflateEncoder;
use lzma_rust2::{LzmaOptions, LzmaWriter};
use tempfile::SpooledTempFile;

use super::folder::{MAX_MEMORY, Method, memory};
use super::header::{Feed, Folder, Streams};
use super::stream::{Meter, NO_MEMORY, Shared};
use super::swap::swap_groups;
use crate::edit::budget::limit_error;
use crate::error::{Error, Result};
use crate::formats::common::bcj::Bcj;
use crate::formats::common::delta::Delta;
use crate::formats::common::lzma2_encode::SegmentedLzma2;
use crate::formats::common::zstd::encode::FrameWriter;

// How much is handed from coder to coder at a time.
const PIECE: usize = 64 * 1024;
// Packed streams other than the first wait for it, in memory up to this size.
const SPOOL: usize = 1 << 20;

// Dictionaries of all LZMA and LZMA2 coders of a folder together. Their
// encoders take about twelve times as much.
const DICTIONARIES: u64 = 8 << 20;
// Presets of the LZMA encoder: the thorough one is about a quarter as fast.
const THOROUGH: u32 = 4;
const FAST: u32 = 1;
const THOROUGH_SIZE: u64 = 32 << 20;

#[derive(Clone, Debug)]
pub(super) struct CoderSpec {
    pub(super) id: u64,
    // As stored. Packing does not change them.
    pub(super) properties: Vec<u8>,
    // Its inputs among the feeds of the graph.
    pub(super) inputs: Range<usize>,
    method: Method,
    // What its old packed data says and the properties do not.
    bzip2_level: u32,
    has_checksum: bool,
}

// The coders of a folder and how they are connected, without the data.
#[derive(Clone, Debug)]
pub(super) struct Graph {
    pub(super) coders: Vec<CoderSpec>,
    pub(super) feeds: Vec<Feed>,
    pub(super) main: usize,
}

// What the header says about a packed folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Encoded {
    // Unpack sizes of the coders, in the order of the graph.
    pub(super) sizes: Vec<u64>,
    // Sizes of the packed streams, which were written one after the other in
    // the order of the folder.
    pub(super) packed: Vec<u64>,
}

impl Graph {
    // Fails for a folder that cannot be decoded either.
    pub(super) fn of(folder: &Folder) -> Result<Self> {
        if folder.is_cyclic {
            return Err(Error::unsupported("7z: coders that feed each other"));
        }
        let coders = folder
            .coders
            .iter()
            .map(|coder| {
                let method = super::folder::method(coder).map_err(|_| {
                    let name = super::folder::name(coder.method);
                    Error::unsupported(format!("cannot pack with the 7z method {name}"))
                })?;
                Ok(CoderSpec {
                    id: coder.method,
                    properties: coder.properties.clone(),
                    inputs: coder.inputs.clone(),
                    method,
                    bzip2_level: 9,
                    has_checksum: false,
                })
            })
            .collect::<Result<_>>()?;
        Ok(Self {
            coders,
            feeds: folder.feeds.clone(),
            main: folder.main,
        })
    }

    // Also keeps the block size of BZip2 and the checksum of Zstandard, which
    // only the packed data shows.
    pub(super) fn like(
        folder: &Folder,
        data: &Shared<'_>,
        streams: &Streams,
        meter: &Meter,
    ) -> Result<Self> {
        let mut graph = Self::of(folder)?;
        for spec in &mut graph.coders {
            if !matches!(spec.method, Method::Bzip2 | Method::Zstandard) {
                continue;
            }
            // Damage shows when the folder is decoded.
            let mut start = Vec::new();
            if let Ok(mut stream) = folder.feed(spec.inputs.start, data, streams, meter) {
                let _ = stream.next(&mut start);
            }
            match (spec.method, start.as_slice()) {
                (Method::Bzip2, &[b'B', b'Z', b'h', level @ b'1'..=b'9', ..]) => {
                    spec.bzip2_level = u32::from(level - b'0');
                }
                (Method::Zstandard, &[0x28, 0xb5, 0x2f, 0xfd, flags, ..]) => {
                    spec.has_checksum = flags & 4 != 0;
                }
                _ => {}
            }
        }
        Ok(graph)
    }

    // The folder's record in the header, without sizes and digest.
    #[cfg(test)]
    pub(super) fn record(&self) -> Vec<u8> {
        // All counts are below 128: one byte is a whole number.
        let mut out = vec![self.coders.len() as u8];
        for coder in &self.coders {
            let id = coder.id.to_be_bytes();
            let id = &id[(coder.id.leading_zeros() as usize / 8).min(7)..];
            let is_complex = coder.inputs.len() != 1;
            let size = coder.properties.len();
            out.push(id.len() as u8 | (u8::from(is_complex) << 4) | (u8::from(size != 0) << 5));
            out.extend_from_slice(id);
            if is_complex {
                out.extend([coder.inputs.len() as u8, 1]);
            }
            match size {
                0 => {}
                1..0x80 => out.push(size as u8),
                _ => {
                    out.push(0xff);
                    out.extend((size as u64).to_le_bytes());
                }
            }
            out.extend_from_slice(&coder.properties);
        }
        let mut packed = Vec::new();
        for (input, feed) in self.feeds.iter().enumerate() {
            match *feed {
                Feed::Coder(output) => out.extend([input as u8, output]),
                Feed::Packed(index) => packed.push((index, input as u8)),
            }
        }
        if packed.len() > 1 {
            packed.sort_unstable();
            out.extend(packed.into_iter().map(|(_, input)| input));
        }
        out
    }
}

// What a coder hands its output to.
trait Stage {
    fn write(&mut self, data: &[u8]) -> io::Result<()>;
    fn finish(self: Box<Self>) -> io::Result<()>;
}

type Next<'a> = Box<dyn Stage + 'a>;

// Of all coders and packed streams.
type Sizes = Rc<RefCell<Encoded>>;
// Bytes that the packed streams may still take together. None once they needed
// more.
type Room = Rc<Cell<Option<u64>>>;
type Spool = Rc<RefCell<SpooledTempFile>>;

struct Count<'a> {
    next: Next<'a>,
    sizes: Sizes,
    coder: usize,
}

impl Stage for Count<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<()> {
        self.sizes.borrow_mut().sizes[self.coder] += data.len() as u64;
        self.next.write(data)
    }

    fn finish(self: Box<Self>) -> io::Result<()> {
        self.next.finish()
    }
}

struct Packed<W> {
    out: Rc<RefCell<W>>,
    room: Room,
    sizes: Sizes,
    index: usize,
}

impl<W: Write> Stage for Packed<W> {
    fn write(&mut self, data: &[u8]) -> io::Result<()> {
        let len = data.len() as u64;
        let left = self.room.get().and_then(|room| room.checked_sub(len));
        self.room.set(left);
        if left.is_none() {
            return Err(io::Error::other("edit output limit exceeded"));
        }
        self.sizes.borrow_mut().packed[self.index] += len;
        self.out.borrow_mut().write_all(data)
    }

    fn finish(self: Box<Self>) -> io::Result<()> {
        Ok(())
    }
}

// The output of an encoder that wants a `Write`, in larger pieces.
struct Output<'a> {
    next: Next<'a>,
    buffer: Vec<u8>,
}

impl<'a> Output<'a> {
    fn new(next: Next<'a>) -> Self {
        Self {
            next,
            buffer: Vec::with_capacity(PIECE),
        }
    }

    fn drain(&mut self) -> io::Result<()> {
        self.next.write(&self.buffer)?;
        self.buffer.clear();
        Ok(())
    }

    fn finish(mut self) -> io::Result<()> {
        self.drain()?;
        self.next.finish()
    }
}

impl Write for Output<'_> {
    #[inline]
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if self.buffer.len() + data.len() > PIECE {
            self.drain()?;
        }
        if data.len() >= PIECE {
            self.next.write(data)?;
        } else {
            self.buffer.extend_from_slice(data);
        }
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct Wrapped<W, F> {
    encoder: W,
    finish: F,
}

impl<'a, W: Write, F: FnOnce(W) -> io::Result<Output<'a>>> Stage for Wrapped<W, F> {
    fn write(&mut self, data: &[u8]) -> io::Result<()> {
        self.encoder.write_all(data)
    }

    fn finish(self: Box<Self>) -> io::Result<()> {
        (self.finish)(self.encoder)?.finish()
    }
}

fn wrapped<'a, W: Write + 'a>(
    encoder: W,
    finish: impl FnOnce(W) -> io::Result<Output<'a>> + 'a,
) -> Next<'a> {
    Box::new(Wrapped { encoder, finish })
}

// Keeps the length. `convert` returns how many leading bytes are final; it gets
// the others again, unchanged, with what follows them.
struct Filter<'a, F> {
    next: Next<'a>,
    convert: F,
    held: Vec<u8>,
}

impl<F: FnMut(&mut [u8]) -> usize> Stage for Filter<'_, F> {
    fn write(&mut self, data: &[u8]) -> io::Result<()> {
        for piece in data.chunks(PIECE) {
            self.held.extend_from_slice(piece);
            let done = (self.convert)(&mut self.held);
            self.next.write(&self.held[..done])?;
            self.held.drain(..done);
        }
        Ok(())
    }

    fn finish(mut self: Box<Self>) -> io::Result<()> {
        self.next.write(&self.held)?;
        self.next.finish()
    }
}

fn filter<'a>(next: Next<'a>, convert: impl FnMut(&mut [u8]) -> usize + 'a) -> Next<'a> {
    Box::new(Filter {
        next,
        convert,
        held: Vec::new(),
    })
}

// What the coders of a folder share while they are set up.
struct Builder<'g, 'a> {
    graph: &'g Graph,
    size: u64,
    // Of each LZMA and LZMA2 coder.
    dictionaries: Vec<u32>,
    out: Rc<RefCell<&'a mut dyn Write>>,
    room: Room,
    spools: Vec<Spool>,
    sizes: Sizes,
}

impl<'a> Builder<'_, 'a> {
    fn feed(&self, input: usize) -> Result<Next<'a>> {
        let sizes = self.sizes.clone();
        Ok(match self.graph.feeds[input] {
            Feed::Coder(coder) => self.coder(usize::from(coder))?,
            Feed::Packed(0) => Box::new(Packed {
                out: self.out.clone(),
                room: self.room.clone(),
                sizes,
                index: 0,
            }),
            Feed::Packed(index) => Box::new(Packed {
                out: self.spools[usize::from(index) - 1].clone(),
                room: self.room.clone(),
                sizes,
                index: usize::from(index),
            }),
        })
    }

    // The graph is a tree of few coders, so this ends.
    fn coder(&self, index: usize) -> Result<Next<'a>> {
        let coder = &self.graph.coders[index];
        let input = coder.inputs.start;
        let next = self.feed(input)?;
        // The size of what comes from another coder may differ from that of the
        // folder, but only a little if it is larger.
        let preset = if self.size > THOROUGH_SIZE {
            FAST
        } else {
            THOROUGH
        };
        let stage: Next<'a> = match coder.method {
            Method::Copy => next,
            Method::Lzma { props, .. } => {
                let mut options = LzmaOptions::with_preset(preset);
                options.dict_size = self.dictionaries[index];
                options.lc = props.lc.into();
                options.lp = props.lp.into();
                options.pb = props.pb.into();
                let encoder = LzmaWriter::new_no_header(Output::new(next), &options, false)?;
                wrapped(encoder, LzmaWriter::finish)
            }
            Method::Lzma2 { .. } => {
                let dictionary = self.dictionaries[index];
                let encoder = SegmentedLzma2::new(Output::new(next), dictionary, preset);
                wrapped(encoder, SegmentedLzma2::finish)
            }
            Method::Bzip2 => {
                let level = bzip2::Compression::new(coder.bzip2_level);
                wrapped(BzEncoder::new(Output::new(next), level), BzEncoder::finish)
            }
            Method::Deflate => {
                let encoder = DeflateEncoder::new(Output::new(next), flate2::Compression::new(6));
                wrapped(encoder, DeflateEncoder::finish)
            }
            Method::Zstandard => {
                let encoder = FrameWriter::new(Output::new(next), coder.has_checksum);
                wrapped(encoder, FrameWriter::finish)
            }
            Method::Deflate64 => Box::new(deflate64::Deflate64::new(next)),
            Method::Ppmd(properties) => Box::new(ppmd::Ppmd::new(next, properties)?),
            Method::Bcj2 => {
                let others = [
                    self.feed(input + 1)?,
                    self.feed(input + 2)?,
                    self.feed(input + 3)?,
                ];
                Box::new(bcj2::Bcj2::new(next, others, self.size))
            }
            Method::Swap(width) => filter(next, move |data| swap_groups(data, width)),
            Method::Delta { distance } => {
                let mut delta = Delta::new(distance);
                filter(next, move |data| {
                    delta.apply(data);
                    data.len()
                })
            }
            Method::Branch(arch, start) => {
                let mut bcj = Bcj::encoder(arch, start);
                filter(next, move |data| bcj.run(data))
            }
        };
        Ok(Box::new(Count {
            next: stage,
            sizes: self.sizes.clone(),
            coder: index,
        }))
    }
}

// The dictionaries of the LZMA coders, which share `DICTIONARIES`: small ones
// come first and are whole, larger ones divide the rest.
fn dictionaries(graph: &Graph, size: u64) -> Vec<u32> {
    let mut wanted: Vec<_> = (graph.coders.iter().enumerate())
        .filter_map(|(index, coder)| match coder.method {
            Method::Lzma { dictionary, .. } | Method::Lzma2 { dictionary } => {
                Some((u64::from(dictionary).min(size), index))
            }
            _ => None,
        })
        .collect();
    wanted.sort_unstable();
    let mut out = vec![0; graph.coders.len()];
    let mut left = DICTIONARIES;
    for (rank, &(wanted_size, index)) in wanted.iter().enumerate() {
        let share = wanted_size.min(left / (wanted.len() - rank) as u64);
        left -= share;
        out[index] = share.max(4096) as u32;
    }
    out
}

// Takes the plain data of a folder and writes its packed streams.
pub(super) struct FolderWriter<'a> {
    // None after a failure.
    first: Option<Next<'a>>,
    out: Rc<RefCell<&'a mut dyn Write>>,
    room: Room,
    spools: Vec<Spool>,
    sizes: Sizes,
}

impl<'a> FolderWriter<'a> {
    // `size` is that of the data to come. It guides the encoders and does not
    // have to be right. The packed streams may take `room` bytes together.
    pub(super) fn new(graph: &Graph, size: u64, room: u64, out: &'a mut dyn Write) -> Result<Self> {
        let needed = graph.coders.iter().fold(0u64, |sum, coder| {
            sum.saturating_add(match coder.method {
                Method::Lzma { .. } | Method::Lzma2 { .. } => 0,
                method => memory(method, size),
            })
        });
        if needed > MAX_MEMORY {
            return Err(Error::unsupported(format!("7z: packing {NO_MEMORY}")));
        }
        let packed = graph.feeds.len() + 1 - graph.coders.len();
        let spool = || Rc::new(RefCell::new(tempfile::spooled_tempfile(SPOOL)));
        let builder = Builder {
            graph,
            size,
            dictionaries: dictionaries(graph, size),
            out: Rc::new(RefCell::new(out)),
            room: Rc::new(Cell::new(Some(room))),
            spools: (1..packed).map(|_| spool()).collect(),
            sizes: Rc::new(RefCell::new(Encoded {
                sizes: vec![0; graph.coders.len()],
                packed: vec![0; packed],
            })),
        };
        Ok(Self {
            first: Some(builder.coder(graph.main)?),
            out: builder.out,
            room: builder.room,
            spools: builder.spools,
            sizes: builder.sizes,
        })
    }

    pub(super) fn finish(self) -> Result<Encoded> {
        self.first.ok_or_else(failed)?.finish()?;
        let mut out = self.out.borrow_mut();
        for spool in self.spools {
            let mut spool = spool.borrow_mut();
            io::Seek::rewind(&mut *spool)?;
            io::copy(&mut *spool, &mut **out)?;
        }
        Ok(self.sizes.borrow().clone())
    }
}

fn failed() -> io::Error {
    io::Error::other("7z: encoder failed earlier")
}

impl Write for FolderWriter<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let mut first = self.first.take().ok_or_else(failed)?;
        first.write(data)?;
        self.first = Some(first);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

// Packs all of `data`. See `FolderWriter::new` for `size` and `room`.
pub(super) fn encode(
    graph: &Graph,
    data: &mut dyn Read,
    size: u64,
    room: u64,
    out: &mut dyn Write,
) -> Result<Encoded> {
    let mut writer = FolderWriter::new(graph, size, room, out)?;
    let room = writer.room.clone();
    let result = io::copy(data, &mut writer)
        .map_err(Error::from)
        .and_then(|_| writer.finish());
    // The coders in between may have made another error of it.
    result.map_err(|error| match room.get() {
        Some(_) => error,
        None => limit_error("encoded output"),
    })
}
