// The header database (docs/7z/container.md, sections 4 to 10).

use core::ops::Range;

use crate::compat::{String, Vec, format, vec};

#[cfg(feature = "edit")]
pub(super) mod records;

pub(super) type Parsed<T> = core::result::Result<T, &'static str>;

const END: u64 = 0x00;
pub(super) const HEADER: u64 = 0x01;
const ARCHIVE_PROPERTIES: u64 = 0x02;
const ADDITIONAL_STREAMS: u64 = 0x03;
const MAIN_STREAMS: u64 = 0x04;
const FILES: u64 = 0x05;
const PACK_INFO: u64 = 0x06;
const CODER_INFO: u64 = 0x07;
const SUBSTREAMS: u64 = 0x08;
const SIZES: u64 = 0x09;
const DIGESTS: u64 = 0x0A;
const FOLDERS: u64 = 0x0B;
const CODER_SIZES: u64 = 0x0C;
const SUBSTREAM_COUNTS: u64 = 0x0D;
const EMPTY_STREAMS: u64 = 0x0E;
const EMPTY_FILES: u64 = 0x0F;
const ANTI_ITEMS: u64 = 0x10;
const NAMES: u64 = 0x11;
const CREATED: u64 = 0x12;
const MODIFIED: u64 = 0x14;
const ATTRIBUTES: u64 = 0x15;
pub(super) const PACKED_HEADER: u64 = 0x17;

const MAX_CODERS: usize = 32;
// Fits the bits of a `u64`.
const MAX_INPUTS: usize = 64;
const MAX_ID_SIZE: usize = 8;

const TRUNCATED: &str = "is truncated";
const TOO_MANY: &str = "lists more than it has room for";
pub(super) const NO_MEMORY: &str = "lists more than the memory limit allows";
const UNKNOWN_CODERS: &str = "uses an unknown kind of coder";

pub(super) struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
    #[cfg(feature = "edit")]
    skipped: bool,
    // The additional stream that this reads.
    #[cfg(feature = "edit")]
    stream: Option<usize>,
}

impl<'a> Reader<'a> {
    pub(super) const fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            pos: 0,
            #[cfg(feature = "edit")]
            skipped: false,
            #[cfg(feature = "edit")]
            stream: None,
        }
    }

    pub(super) const fn left(&self) -> usize {
        self.data.len() - self.pos
    }

    // Whether something had an unknown meaning.
    #[cfg(feature = "edit")]
    pub(super) const fn has_skipped(&self) -> bool {
        self.skipped
    }

    fn take(&mut self, len: usize) -> Parsed<&'a [u8]> {
        let taken = self.data[self.pos..].get(..len).ok_or(TRUNCATED)?;
        self.pos += len;
        Ok(taken)
    }

    fn byte(&mut self) -> Parsed<u8> {
        Ok(self.take(1)?[0])
    }

    fn u32(&mut self) -> Parsed<u32> {
        let bytes = self.take(4)?.first_chunk().ok_or(TRUNCATED)?;
        Ok(u32::from_le_bytes(*bytes))
    }

    pub(super) fn number(&mut self) -> Parsed<u64> {
        let first = self.byte()?;
        let extra = first.leading_ones();
        let mut low = [0; 8];
        low[..extra as usize].copy_from_slice(self.take(extra as usize)?);
        let high = u64::from(u16::from(first) & (0x7F >> extra));
        // With 7 or 8 more bytes there are no bits above them.
        Ok(u64::from_le_bytes(low) | high.checked_shl(8 * extra).unwrap_or(0))
    }

    // The data of a property.
    fn sized(&mut self) -> Parsed<&'a [u8]> {
        let size = usize::try_from(self.number()?).map_err(|_| TRUNCATED)?;
        self.take(size)
    }

    // A property of an unknown kind.
    fn skip(&mut self) -> Parsed<()> {
        self.sized()?;
        #[cfg(feature = "edit")]
        {
            self.skipped = true;
        }
        Ok(())
    }

    // A count of items that take at least a byte each.
    fn count(&mut self) -> Parsed<usize> {
        let count = self.number()?;
        usize::try_from(count)
            .ok()
            .filter(|&count| count <= self.left())
            .ok_or(TOO_MANY)
    }

    fn bits(&mut self, count: usize) -> Parsed<Bits<'a>> {
        self.take(count.div_ceil(8)).map(Bits)
    }

    fn optional_bits(&mut self, count: usize) -> Parsed<Option<Bits<'a>>> {
        if self.byte()? != 0 {
            return Ok(None);
        }
        self.bits(count).map(Some)
    }

    // The digests of `count` items, as far as they are there.
    fn digests(&mut self, count: usize, memory: &mut Memory) -> Parsed<Vec<Option<u32>>> {
        let defined = self.optional_bits(count)?;
        if defined.is_none() && count > self.left() / 4 {
            return Err(TRUNCATED);
        }
        let mut digests = memory.list(count)?;
        for index in 0..count {
            let is_defined = defined.as_ref().is_none_or(|bits| bits.get(index));
            digests.push(is_defined.then(|| self.u32()).transpose()?);
        }
        Ok(digests)
    }

    const fn finished(&self) -> Parsed<()> {
        if self.left() == 0 {
            Ok(())
        } else {
            Err("has a property of the wrong size")
        }
    }
}

struct Bits<'a>(&'a [u8]);

impl Bits<'_> {
    fn get(&self, index: usize) -> bool {
        self.0
            .get(index / 8)
            .is_some_and(|byte| byte & (0x80 >> (index % 8)) != 0)
    }

    // Set bits among the first `count`.
    fn ones(&self, count: usize) -> usize {
        let whole = &self.0[..count / 8];
        let rest = (count / 8 * 8..count).filter(|&index| self.get(index));
        whole
            .iter()
            .map(|byte| byte.count_ones() as usize)
            .sum::<usize>()
            + rest.count()
    }
}

// Memory left for what the header lists.
pub(super) struct Memory(u64);

impl Memory {
    const RATIO: u64 = 1024;
    const FLOOR: u64 = 64 * 1024 * 1024;
    const MOST: u64 = 512 * 1024 * 1024;

    pub(super) fn new(archive: usize) -> Self {
        let bytes = (archive as u64).saturating_mul(Self::RATIO);
        Self(bytes.clamp(Self::FLOOR, Self::MOST))
    }

    fn take(&mut self, count: usize, each: usize) -> Parsed<()> {
        self.0 = (count as u64)
            .checked_mul(each as u64)
            .and_then(|bytes| self.0.checked_sub(bytes))
            .ok_or(NO_MEMORY)?;
        Ok(())
    }

    fn list<T>(&mut self, count: usize) -> Parsed<Vec<T>> {
        self.take(count, size_of::<T>())?;
        let mut list = Vec::new();
        list.try_reserve_exact(count).map_err(|_| NO_MEMORY)?;
        Ok(list)
    }

    // Of an allocation and what the allocator adds to it.
    fn text(&mut self, len: usize) -> Parsed<()> {
        self.take(1, len.saturating_add(16))
    }
}

#[derive(Clone)]
pub(super) struct Coder {
    pub(super) method: u64,
    pub(super) properties: Vec<u8>,
    pub(super) size: u64,
    // Its inputs among those of the folder.
    pub(super) inputs: Range<usize>,
}

// Where an input comes from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Feed {
    Coder(u8),
    // Counted from the folder's first packed stream.
    Packed(u8),
}

pub(super) struct Folder {
    pub(super) coders: Vec<Coder>,
    pub(super) feeds: Vec<Feed>,
    // The coder that nothing reads.
    pub(super) main: usize,
    // Some coders feed each other and not the main one.
    pub(super) is_cyclic: bool,
    pub(super) first_packed: usize,
    // Of all its output.
    pub(super) digest: Option<u32>,
    pub(super) parts: usize,
}

impl Folder {
    pub(super) fn size(&self) -> u64 {
        self.coders[self.main].size
    }

    pub(super) fn packed_count(&self) -> usize {
        self.feeds.len() + 1 - self.coders.len()
    }
}

#[derive(Default)]
pub(super) struct Streams {
    // Positions in the file.
    pub(super) packed: Vec<Range<usize>>,
    pub(super) folders: Vec<Folder>,
    // Empty if there are none.
    #[cfg(feature = "edit")]
    pub(super) packed_digests: Vec<Option<u32>>,
    // Size and digest of the parts of all folders.
    parts: Vec<(u64, Option<u32>)>,
    // The additional stream with the list of folders.
    #[cfg(feature = "edit")]
    stream: Option<usize>,
}

// Where packed streams may be.
#[derive(Clone, Copy)]
pub(super) struct Area {
    pub(super) base: usize,
    pub(super) len: usize,
}

// Outputs of the additional streams, which switches refer to.
type External = [Vec<u8>];

impl<'a> Reader<'a> {
    // The place of the data behind an external switch.
    fn external(&mut self, external: &'a External) -> Parsed<Option<Reader<'a>>> {
        if self.byte()? == 0 {
            return Ok(None);
        }
        let index = usize::try_from(self.number()?).unwrap_or(usize::MAX);
        let data = external
            .get(index)
            .ok_or("refers to data that does not exist")?;
        Ok(Some(Reader {
            #[cfg(feature = "edit")]
            stream: Some(index),
            ..Reader::new(data)
        }))
    }
}

impl Streams {
    pub(super) fn read<'a>(
        reader: &mut Reader<'a>,
        area: Area,
        external: &'a External,
        memory: &mut Memory,
    ) -> Parsed<Self> {
        let mut streams = Self::default();
        let mut id = reader.number()?;
        if id == PACK_INFO {
            read_pack_info(&mut streams, reader, area, memory)?;
            id = reader.number()?;
        }
        if id == CODER_INFO {
            streams.read_coders(reader, external, memory)?;
            id = reader.number()?;
        }
        if id == SUBSTREAMS {
            streams.read_parts(reader, memory)?;
            id = reader.number()?;
        } else {
            streams.parts = memory.list(streams.folders.len())?;
            for folder in &streams.folders {
                streams.parts.push((folder.size(), folder.digest));
            }
        }
        if id != END {
            return Err("has an unknown part");
        }
        Ok(streams)
    }

    fn read_coders<'a>(
        &mut self,
        reader: &mut Reader<'a>,
        external: &'a External,
        memory: &mut Memory,
    ) -> Parsed<()> {
        let mut sized = false;
        loop {
            match reader.number()? {
                END => break,
                FOLDERS if self.folders.is_empty() => {
                    let count = reader.number()?;
                    let mut elsewhere = reader.external(external)?;
                    let source = elsewhere.as_mut().unwrap_or(reader);
                    let count = usize::try_from(count)
                        .ok()
                        .filter(|&count| count <= source.left() / 2)
                        .ok_or(TOO_MANY)?;
                    self.folders = memory.list(count)?;
                    let mut first_packed = 0;
                    for _ in 0..count {
                        let folder = read_folder(source, first_packed, memory)?;
                        first_packed += folder.packed_count();
                        if first_packed > self.packed.len() {
                            return Err("lacks packed data that it refers to");
                        }
                        self.folders.push(folder);
                    }
                    if let Some(elsewhere) = elsewhere {
                        elsewhere.finished()?;
                        #[cfg(feature = "edit")]
                        {
                            self.stream = elsewhere.stream;
                        }
                    }
                }
                CODER_SIZES if !sized => {
                    for coder in self.folders.iter_mut().flat_map(|it| &mut it.coders) {
                        coder.size = reader.number()?;
                    }
                    sized = true;
                }
                DIGESTS => {
                    let digests = reader.digests(self.folders.len(), memory)?;
                    for (folder, digest) in self.folders.iter_mut().zip(digests) {
                        folder.digest = digest;
                    }
                }
                FOLDERS | CODER_SIZES => return Err("repeats a part"),
                _ => reader.skip()?,
            }
        }
        if !sized && !self.folders.is_empty() {
            return Err("does not say how large its contents are");
        }
        Ok(())
    }

    fn read_parts(&mut self, reader: &mut Reader<'_>, memory: &mut Memory) -> Parsed<()> {
        let mut parts: Option<Vec<(u64, Option<u32>)>> = None;
        let mut has_digests = false;
        loop {
            let id = reader.number()?;
            // Sizes that follow are optional if there is nothing to say.
            if parts.is_none() && matches!(id, END | SIZES | DIGESTS) {
                parts = Some(self.read_part_sizes(reader, id == SIZES, memory)?);
                if id == SIZES {
                    continue;
                }
            }
            match id {
                END => break,
                SUBSTREAM_COUNTS if parts.is_none() => {
                    for folder in &mut self.folders {
                        folder.parts = usize::try_from(reader.number()?).map_err(|_| TOO_MANY)?;
                    }
                }
                // Going through all folders again would take only two bytes.
                DIGESTS if !has_digests => {
                    has_digests = true;
                    let parts = parts.as_mut().ok_or(TRUNCATED)?;
                    // Digests that the folders have are not repeated.
                    let is_known = |folder: &Folder| folder.parts == 1 && folder.digest.is_some();
                    let known = self.folders.iter().filter(|folder| is_known(folder));
                    let unknown = parts.len() - known.count();
                    let mut digests = reader.digests(unknown, memory)?.into_iter();
                    let mut parts = parts.iter_mut();
                    for folder in &self.folders {
                        for (_, digest) in parts.by_ref().take(folder.parts) {
                            if !is_known(folder) {
                                *digest = digests.next().flatten();
                            }
                        }
                    }
                }
                SUBSTREAM_COUNTS | SIZES | DIGESTS => return Err("repeats a part"),
                _ => reader.skip()?,
            }
        }
        self.parts = parts.unwrap_or_default();
        Ok(())
    }

    fn read_part_sizes(
        &self,
        reader: &mut Reader<'_>,
        stored: bool,
        memory: &mut Memory,
    ) -> Parsed<Vec<(u64, Option<u32>)>> {
        // One size of each folder is not stored.
        let mut total = 0usize;
        let mut sizes = 0usize;
        for folder in &self.folders {
            total = total.checked_add(folder.parts).ok_or(TOO_MANY)?;
            sizes = sizes
                .checked_add(folder.parts.saturating_sub(1))
                .ok_or(TOO_MANY)?;
        }
        if sizes > if stored { reader.left() } else { 0 } {
            return Err(TOO_MANY);
        }
        let mut parts = memory.list(total)?;
        for folder in &self.folders {
            let Some(others) = folder.parts.checked_sub(1) else {
                continue;
            };
            let mut left = folder.size();
            for _ in 0..others {
                let size = reader.number()?;
                left = left
                    .checked_sub(size)
                    .ok_or("has files larger than the data they are in")?;
                parts.push((size, None));
            }
            let digest = folder.digest.filter(|_| others == 0);
            parts.push((left, digest));
        }
        Ok(parts)
    }
}

fn read_pack_info(
    streams: &mut Streams,
    reader: &mut Reader<'_>,
    area: Area,
    memory: &mut Memory,
) -> Parsed<()> {
    const OUTSIDE: &str = "places packed data outside the archive";
    let start = reader.number()?;
    let count = reader.count()?;
    let mut packed = Vec::new();
    loop {
        match reader.number()? {
            END => break,
            SIZES if packed.is_empty() => {
                packed = memory.list(count)?;
                let mut at = usize::try_from(start).map_err(|_| OUTSIDE)?;
                for _ in 0..count {
                    let end = usize::try_from(reader.number()?)
                        .ok()
                        .and_then(|size| at.checked_add(size))
                        .filter(|&end| end <= area.len)
                        .ok_or(OUTSIDE)?;
                    packed.push(area.base + at..area.base + end);
                    at = end;
                }
            }
            // The unpacked data has better ones.
            DIGESTS => {
                let digests = reader.digests(count, memory)?;
                #[cfg(feature = "edit")]
                {
                    streams.packed_digests = digests;
                }
                #[cfg(not(feature = "edit"))]
                drop(digests);
            }
            SIZES => return Err("repeats a part"),
            _ => reader.skip()?,
        }
    }
    if packed.len() != count {
        return Err("does not say how large its packed data is");
    }
    streams.packed = packed;
    Ok(())
}

fn read_folder(
    reader: &mut Reader<'_>,
    first_packed: usize,
    memory: &mut Memory,
) -> Parsed<Folder> {
    const BAD_GRAPH: &str = "joins its coders in an impossible way";
    let small = |number: u64, most: usize| {
        usize::try_from(number)
            .ok()
            .filter(|&number| number <= most)
            .ok_or(UNKNOWN_CODERS)
    };
    let count = small(reader.number()?, MAX_CODERS)?;
    if count == 0 {
        return Err(BAD_GRAPH);
    }
    let mut coders = memory.list(count)?;
    let mut inputs = 0;
    for _ in 0..count {
        let flags = reader.byte()?;
        let id_size = usize::from(flags & 0x0F);
        if flags & 0xC0 != 0 || id_size > MAX_ID_SIZE {
            return Err(UNKNOWN_CODERS);
        }
        let id = reader.take(id_size)?;
        let first = inputs;
        if flags & 0x10 == 0 {
            inputs += 1;
        } else {
            inputs += small(reader.number()?, MAX_INPUTS)?;
            if reader.number()? != 1 {
                return Err(UNKNOWN_CODERS);
            }
        }
        if inputs > MAX_INPUTS || inputs == first {
            return Err(UNKNOWN_CODERS);
        }
        let mut properties = Vec::new();
        if flags & 0x20 != 0 {
            let stored = reader.sized()?;
            memory.text(stored.len())?;
            properties
                .try_reserve_exact(stored.len())
                .map_err(|_| NO_MEMORY)?;
            properties.extend_from_slice(stored);
        }
        coders.push(Coder {
            method: id.iter().fold(0, |id, &byte| (id << 8) | u64::from(byte)),
            properties,
            size: 0,
            inputs: first..inputs,
        });
    }

    // By input; and the coders whose output is used.
    let mut feeds = [None; MAX_INPUTS];
    let mut read = 0u32;
    if inputs < count - 1 {
        return Err(BAD_GRAPH);
    }
    for _ in 1..count {
        let input = small(reader.number()?, MAX_INPUTS)?;
        let output = small(reader.number()?, MAX_CODERS)?;
        if input >= inputs || output >= count || read & (1 << output) != 0 {
            return Err(BAD_GRAPH);
        }
        read |= 1 << output;
        if feeds[input].replace(Feed::Coder(output as u8)).is_some() {
            return Err(BAD_GRAPH);
        }
    }
    let feeds = &mut feeds[..inputs];
    let packed = inputs + 1 - count;
    for index in 0..packed {
        let input = if packed == 1 {
            feeds.iter().position(Option::is_none)
        } else {
            usize::try_from(reader.number()?).ok()
        };
        let feed = input
            .and_then(|input| feeds.get_mut(input))
            .ok_or(BAD_GRAPH)?;
        if feed.replace(Feed::Packed(index as u8)).is_some() {
            return Err(BAD_GRAPH);
        }
    }
    let mut kept = memory.list(inputs)?;
    kept.extend(feeds.iter().copied().flatten());
    let main = (!read).trailing_zeros() as usize;
    let mut folder = Folder {
        coders,
        feeds: kept,
        main,
        is_cyclic: false,
        first_packed,
        digest: None,
        parts: 1,
    };
    // Every output is used at most once, so a coder that is not reached is in
    // a cycle.
    let mut reached = 0;
    let mut waiting = vec![main];
    while let Some(coder) = waiting.pop() {
        reached += 1;
        for feed in &folder.feeds[folder.coders[coder].inputs.clone()] {
            if let Feed::Coder(coder) = feed {
                waiting.push(usize::from(*coder));
            }
        }
    }
    folder.is_cyclic = reached != count;
    Ok(folder)
}

pub(super) struct File {
    // As stored, or made up if there is no name.
    pub(super) path: String,
    // Folder and place in its output.
    pub(super) place: Option<(usize, u64)>,
    pub(super) size: u64,
    pub(super) digest: Option<u32>,
    pub(super) created: Option<u64>,
    pub(super) modified: Option<u64>,
    pub(super) attributes: Option<u32>,
}

impl File {
    // The file type of `st_mode` if there is one.
    pub(super) fn unix_type(&self) -> Option<u32> {
        let attributes = self.attributes?;
        (attributes & 0x8000 != 0).then_some(attributes >> 28)
    }
}

#[derive(Default)]
pub(super) struct Listing {
    pub(super) streams: Streams,
    pub(super) files: Vec<File>,
    pub(super) directories: Vec<String>,
    // Pipes, devices and sockets.
    pub(super) devices: Vec<String>,
}

// Decodes a folder of additional streams.
pub(super) type Unpack<'a> = dyn FnMut(&Streams, &Folder) -> Parsed<Vec<u8>> + 'a;

fn read_additional(
    reader: &mut Reader<'_>,
    area: Area,
    memory: &mut Memory,
    unpack: &mut Unpack<'_>,
) -> Parsed<(Streams, Vec<Vec<u8>>)> {
    const MOST: usize = 64;
    let streams = Streams::read(reader, area, &[], memory)?;
    if streams.folders.len() > MOST {
        return Err(TOO_MANY);
    }
    let mut external = Vec::new();
    for folder in &streams.folders {
        external.push(unpack(&streams, folder)?);
    }
    Ok((streams, external))
}

// A header without its first byte, and how much comes after it. `stem` is the
// name for files that have none.
pub(super) fn read(
    mut reader: Reader<'_>,
    area: Area,
    memory: &mut Memory,
    stem: &str,
    unpack: &mut Unpack<'_>,
) -> Parsed<(Listing, usize)> {
    let mut id = reader.number()?;
    if id == ARCHIVE_PROPERTIES {
        while reader.number()? != END {
            reader.sized()?;
        }
        id = reader.number()?;
    }
    let mut external = Vec::new();
    if id == ADDITIONAL_STREAMS {
        (_, external) = read_additional(&mut reader, area, memory, unpack)?;
        id = reader.number()?;
    }
    let mut reader = reader;
    let mut listing = Listing::default();
    if id == MAIN_STREAMS {
        listing.streams = Streams::read(&mut reader, area, &external, memory)?;
        id = reader.number()?;
    }
    if id == FILES {
        listing.read_files(&mut reader, &external, memory, stem)?;
        id = reader.number()?;
    }
    if id != END {
        return Err("has an unknown part");
    }
    Ok((listing, reader.left()))
}

// A property with one value for each of some items.
struct Column<'a> {
    defined: Option<Bits<'a>>,
    values: Reader<'a>,
}

impl<'a> Column<'a> {
    fn new(data: &'a [u8], count: usize, width: usize, external: &'a External) -> Parsed<Self> {
        let mut reader = Reader::new(data);
        let defined = reader.optional_bits(count)?;
        let elsewhere = reader.external(external)?;
        let values = match elsewhere {
            Some(elsewhere) => {
                reader.finished()?;
                elsewhere
            }
            None => reader,
        };
        let present = defined.as_ref().map_or(count, |bits| bits.ones(count));
        if Some(values.left()) != present.checked_mul(width) {
            return Err("has a property of the wrong size");
        }
        Ok(Self { defined, values })
    }

    fn next<const N: usize>(&mut self, index: usize) -> Parsed<Option<[u8; N]>> {
        if self.defined.as_ref().is_some_and(|bits| !bits.get(index)) {
            return Ok(None);
        }
        Ok(self.values.take(N)?.first_chunk().copied())
    }
}

// The next name, without the zero that ends it.
fn read_name(reader: &mut Reader<'_>, memory: &mut Memory) -> Parsed<String> {
    let rest = &reader.data[reader.pos..];
    let units = rest
        .chunks_exact(2)
        .position(|unit| unit == [0, 0])
        .ok_or(TRUNCATED)?;
    let raw = reader.take(2 * units)?;
    reader.take(2)?;
    let decoded = || {
        char::decode_utf16(
            raw.chunks_exact(2)
                .map(|unit| u16::from_le_bytes([unit[0], unit[1]])),
        )
        .map(|unit| unit.unwrap_or(char::REPLACEMENT_CHARACTER))
    };
    let len = decoded().map(char::len_utf8).sum();
    memory.text(len)?;
    let mut name = String::new();
    name.try_reserve_exact(len).map_err(|_| NO_MEMORY)?;
    name.extend(decoded());
    Ok(name)
}

impl Listing {
    fn read_files<'a>(
        &mut self,
        reader: &mut Reader<'a>,
        external: &'a External,
        memory: &mut Memory,
        stem: &str,
    ) -> Parsed<()> {
        let count = usize::try_from(reader.number()?).map_err(|_| TOO_MANY)?;
        // By ID. The first of a kind counts.
        let mut properties = [None; PACKED_HEADER as usize];
        loop {
            let id = reader.number()?;
            if id == END {
                break;
            }
            let data = reader.sized()?;
            let slot = usize::try_from(id)
                .ok()
                .and_then(|id| properties.get_mut(id));
            if let Some(slot) = slot {
                slot.get_or_insert(data);
            }
        }
        let property = |id: u64| properties[id as usize];
        let bits = |id: u64, count: usize| match property(id) {
            Some(data) if data.len() == count.div_ceil(8) => Ok(Some(Bits(data))),
            Some(_) => Err("has a property of the wrong size"),
            None => Ok(None),
        };
        let empty = bits(EMPTY_STREAMS, count)?;
        let empty_count = empty.as_ref().map_or(0, |bits| bits.ones(count));
        // This also bounds the count.
        if count - empty_count != self.streams.parts.len() {
            return Err("has more or fewer files than contents");
        }
        let empty_files = bits(EMPTY_FILES, empty_count)?;
        let anti = bits(ANTI_ITEMS, empty_count)?;
        let is_set = |bits: &Option<Bits<'_>>, index| bits.as_ref().is_some_and(|b| b.get(index));
        let column = |id, width| {
            property(id)
                .map(|data| Column::new(data, count, width, external))
                .transpose()
        };
        let mut created = column(CREATED, 8)?;
        let mut modified = column(MODIFIED, 8)?;
        let mut attributes = column(ATTRIBUTES, 4)?;
        let mut names = match property(NAMES) {
            Some(data) => {
                let mut names = Reader::new(data);
                if let Some(elsewhere) = names.external(external)? {
                    names.finished()?;
                    names = elsewhere;
                }
                Some(names)
            }
            None => None,
        };

        self.files = memory.list(count)?;
        let mut parts = self.streams.parts.iter();
        let mut folders = self.streams.folders.iter().enumerate();
        // Folder, parts left in it, and place in it.
        let mut current = (0, 0, 0u64);
        let mut empties = 0;
        for index in 0..count {
            let mut path = match &mut names {
                Some(names) => read_name(names, memory)?,
                None => String::new(),
            };
            if path.is_empty() {
                memory.text(stem.len() + 8)?;
                path = if count == 1 {
                    String::from(stem)
                } else {
                    format!("{stem}~{}", index + 1)
                };
            }
            let mut file = File {
                path,
                place: None,
                size: 0,
                digest: None,
                created: match &mut created {
                    Some(column) => column.next(index)?.map(u64::from_le_bytes),
                    None => None,
                },
                modified: match &mut modified {
                    Some(column) => column.next(index)?.map(u64::from_le_bytes),
                    None => None,
                },
                attributes: match &mut attributes {
                    Some(column) => column.next(index)?.map(u32::from_le_bytes),
                    None => None,
                },
            };
            if is_set(&empty, index) {
                let is_file = is_set(&empty_files, empties);
                let is_anti = is_set(&anti, empties);
                empties += 1;
                if is_anti {
                    continue;
                }
                if !is_file {
                    self.directories.push(file.path);
                    continue;
                }
                if !matches!(file.unix_type(), None | Some(0 | 4 | 8 | 10)) {
                    self.devices.push(file.path);
                    continue;
                }
                self.files.push(file);
                continue;
            }
            while current.1 == 0 {
                let (index, folder) = folders.next().ok_or(TRUNCATED)?;
                current = (index, folder.parts, 0);
            }
            let &(size, digest) = parts.next().ok_or(TRUNCATED)?;
            file.place = Some((current.0, current.2));
            file.size = size;
            file.digest = digest;
            current.1 -= 1;
            current.2 += size;
            self.files.push(file);
        }
        if let Some(names) = names {
            names.finished()?;
        }
        Ok(())
    }
}
