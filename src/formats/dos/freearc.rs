//! `FreeArc` archive reader.
//!
//! Written from the format description in `docs/freearc/`.

mod codec;
mod dispack;
mod filters;
mod grzip;
mod input;
mod lookup;
mod lzp;
mod parameters;
mod ppmd;
mod tornado;
mod tta;
mod work;

use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use crate::compat::{Cow, String, ToString, Vec, format};
use crate::error::{Error, Result};
use crate::format::ContainerFormat;
use crate::formats::common::crc32::{CrcTables, IEEE_TABLES, crc_tables, crc32_update_with};
use crate::limits::max_decompressed_size;
use crate::sanitize_archive_path;
use crate::source::Source;
use crate::{Container, ContainerInfo, Entry, Metadata, Timestamp};

use codec::{Decoded, Stream};
use lookup::{Cache, Lookup, Named, Names};
use work::Work;

const MAGIC: [u8; 4] = *b"ArC\x01";
// The archive header block: magic and version, ahead of its descriptor.
const HEADER_SIZE: usize = 8;

const BLOCK_HEADER: u64 = 1;
const BLOCK_DIRECTORY: u64 = 3;
const BLOCK_FOOTER: u64 = 4;

// How far from the end of the data the footer descriptor is looked for.
const FOOTER_SEARCH: usize = 64 * 1024;
const MAX_DESCRIPTOR_SIZE: usize = 4096;
const MAX_FOOTER_SIZE: u64 = 1024 * 1024;
const MAX_DIRECTORY_SIZE: u64 = 256 * 1024 * 1024;

// Decoded bytes allowed per archive byte, over the whole archive. Members are
// streamed, so this bounds time rather than memory.
const OUTPUT_RATIO: u64 = 1024;
const OUTPUT_FLOOR: u64 = 16 * 1024 * 1024;
// What the stages ahead of the last one may produce, relative to that.
const STAGE_RATIO: u64 = 4;
// Work of looking for a footer, for all candidates together.
const FOOTER_WORK: u64 = 8 * 1024 * 1024;
// Memory for the decoded directory blocks and all they list: as much as the
// output may have, within these bounds.
const LISTING_FLOOR: u64 = 64 * 1024 * 1024;
const MAX_LISTING_MEMORY: u64 = 512 * 1024 * 1024;

// Some builds of the archiver use this reflected polynomial in place of the
// usual CRC-32 one, for every checksum in the archive.
static ALTERNATE_TABLES: CrcTables = crc_tables(0x8E09_2638);

const TRUNCATED: &str = "is truncated";

fn checksum(tables: &CrcTables, data: &[u8]) -> u32 {
    !crc32_update_with(tables, u32::MAX, data)
}

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    const fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn take(&mut self, len: usize) -> Decoded<&'a [u8]> {
        let rest = &self.data[self.pos..];
        let taken = rest.get(..len).ok_or(TRUNCATED)?;
        self.pos += len;
        Ok(taken)
    }

    fn u32(&mut self) -> Decoded<u32> {
        let bytes = self.take(4)?;
        Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    // Little-endian integer whose length in bytes is one more than the number
    // of low 1 bits of its first byte.
    fn number(&mut self) -> Decoded<u64> {
        let first = *self.data.get(self.pos).ok_or(TRUNCATED)?;
        let extra = first.trailing_ones() as usize;
        let bytes = self.take(extra + 1)?;
        let (bytes, shift) = if extra == 8 {
            (&bytes[1..], 0)
        } else {
            (bytes, extra + 1)
        };
        let mut raw = [0; 8];
        raw[..bytes.len()].copy_from_slice(bytes);
        Ok(u64::from_le_bytes(raw) >> shift)
    }

    fn string(&mut self) -> Decoded<&'a [u8]> {
        let len = self.data[self.pos..]
            .iter()
            .position(|&byte| byte == 0)
            .ok_or(TRUNCATED)?;
        let text = self.take(len)?;
        self.pos += 1;
        Ok(text)
    }

    // The input size bounds `count`: every item takes at least a byte.
    fn list<T>(
        &mut self,
        count: usize,
        mut item: impl FnMut(&mut Self) -> Decoded<T>,
    ) -> Decoded<Vec<T>> {
        if count > self.data.len() - self.pos {
            return Err(TRUNCATED);
        }
        let mut items = Vec::new();
        items
            .try_reserve_exact(count)
            .map_err(|_| codec::NO_MEMORY)?;
        for _ in 0..count {
            items.push(item(self)?);
        }
        Ok(items)
    }

    fn count(&mut self) -> Decoded<usize> {
        usize::try_from(self.number()?).map_err(|_| TRUNCATED)
    }
}

fn text(raw: &[u8]) -> String {
    String::from_utf8_lossy(raw).to_string()
}

// What a descriptor, or a footer record, says about a control block.
struct Control {
    kind: u64,
    method: String,
    original: u64,
    packed: u64,
    crc: u32,
}

// Reads the descriptor at the start of `data`, giving its length as well.
fn read_descriptor(data: &[u8], tables: &CrcTables) -> Decoded<(Control, usize)> {
    let mut reader = Reader::new(&data[..data.len().min(MAX_DESCRIPTOR_SIZE)]);
    if reader.take(4)? != MAGIC {
        return Err("has no signature");
    }
    let control = Control {
        kind: reader.number()?,
        method: text(reader.string()?),
        original: reader.number()?,
        packed: reader.number()?,
        crc: reader.u32()?,
    };
    let covered = reader.pos;
    if reader.u32()? != checksum(tables, &data[..covered]) {
        return Err("fails its CRC check");
    }
    Ok((control, reader.pos))
}

// The archive header is a stored block of its own, so its descriptor tells
// which polynomial the archive uses.
fn checksum_tables(data: &[u8]) -> Option<&'static CrcTables> {
    let descriptor = data.get(HEADER_SIZE..)?;
    if !data.starts_with(&MAGIC) {
        return None;
    }
    [&IEEE_TABLES, &ALTERNATE_TABLES]
        .into_iter()
        .find(|tables| {
            read_descriptor(descriptor, tables).is_ok_and(|(control, _)| {
                control.kind == BLOCK_HEADER
                    && control.crc == checksum(tables, &data[..HEADER_SIZE])
            })
        })
}

/// Check if data is a `FreeArc` archive: a CRC-checked header at offset 0, or
/// an executable that ends with such an archive.
#[must_use]
pub fn is_freearc_archive(data: &[u8]) -> bool {
    checksum_tables(data).is_some() || self_extracting(data).is_some()
}

// The checksums of the archive at the end of a self-extractor. The stub has
// the signature among its own data, so the archive is found from its end: by
// a footer that leads back to a valid header, or that is encrypted.
fn self_extracting(data: &[u8]) -> Option<&'static CrcTables> {
    if !data.starts_with(b"MZ") && !data.starts_with(b"\x7FELF") {
        return None;
    }
    let work = Work::new(FOOTER_WORK);
    [&IEEE_TABLES, &ALTERNATE_TABLES]
        .into_iter()
        .find(|tables| match read_footer(data, tables, false, &work) {
            Ok(_) => true,
            Err(why) => why == codec::ENCRYPTED,
        })
}

// Decodes and verifies the control block that starts at `start`.
fn read_control(
    data: &[u8],
    start: usize,
    control: &Control,
    limit: u64,
    tables: &CrcTables,
    work: &Work,
) -> Decoded<Vec<u8>> {
    let packed = usize::try_from(control.packed)
        .ok()
        .and_then(|len| data.get(start..start.checked_add(len)?))
        .ok_or(TRUNCATED)?;
    if control.original > limit {
        return Err("exceeds the size limit");
    }
    let mut stream = codec::open(&control.method, packed, control.original, work)?;
    let mut out = Vec::new();
    let mut piece = Vec::new();
    while stream.next(&mut piece)? {
        work.charge(piece.len() as u64)?;
        if (out.len() + piece.len()) as u64 > control.original {
            return Err("is longer than declared");
        }
        out.extend_from_slice(&piece);
    }
    if out.len() as u64 != control.original {
        return Err("is shorter than declared");
    }
    if checksum(tables, &out) != control.crc {
        return Err("fails its CRC check");
    }
    Ok(out)
}

// A footer block's start and what it lists: control blocks, each with its
// distance back from that start.
struct Footer {
    start: usize,
    controls: Vec<(Control, u64)>,
}

// Reads the footer whose descriptor is at `at`.
fn footer_at(data: &[u8], at: usize, tables: &CrcTables, work: &Work) -> Decoded<Footer> {
    const NONE: &str = "is missing";
    let (control, _) = read_descriptor(&data[at..], tables).map_err(|_| NONE)?;
    if control.kind != BLOCK_FOOTER {
        return Err(NONE);
    }
    let start = usize::try_from(control.packed)
        .ok()
        .and_then(|len| at.checked_sub(len))
        .ok_or(TRUNCATED)?;
    let footer = read_control(data, start, &control, MAX_FOOTER_SIZE, tables, work)?;
    Ok(Footer {
        start,
        controls: read_footer_records(&footer)?,
    })
}

// The last footer that belongs to the archive: at offset 0, or with `leading`
// unset, wherever the footer puts a valid header.
fn read_footer(data: &[u8], tables: &CrcTables, leading: bool, work: &Work) -> Decoded<Footer> {
    let from = data.len().saturating_sub(FOOTER_SEARCH);
    let mut problem = "is missing";
    for at in (from..data.len()).rev() {
        if !data[at..].starts_with(&MAGIC) {
            continue;
        }
        let footer = match footer_at(data, at, tables, work) {
            Err(why @ (codec::ENCRYPTED | codec::NO_BUDGET)) => return Err(why),
            Err(why) => {
                problem = why;
                continue;
            }
            Ok(footer) => footer,
        };
        // Not that of an archive stored in this one.
        let header = footer
            .controls
            .iter()
            .find(|(control, _)| control.kind == BLOCK_HEADER)
            .map(|&(_, offset)| {
                let offset = usize::try_from(offset).ok()?;
                footer.start.checked_sub(offset)
            });
        let ours = match header {
            None => leading,
            Some(None) => false,
            Some(Some(header)) if leading => header == 0,
            Some(Some(header)) => checksum_tables(&data[header..]).is_some(),
        };
        if ours {
            return Ok(footer);
        }
    }
    Err(problem)
}

struct Member {
    // Index into `FreeArcContainer::directories`.
    directory: u32,
    // Safe to use in a path.
    name: String,
    // Position in the decoded block.
    offset: u64,
    size: u64,
    modified: u32,
    crc: u32,
    is_directory: bool,
}

// A solid data block and its members, in stream order.
struct Block {
    method: String,
    start: usize,
    packed: usize,
    members: Vec<Member>,
}

// Memory left for what the directory blocks list.
struct Memory(u64);

impl Memory {
    const fn new(archive: &[u8]) -> Self {
        let bytes = (archive.len() as u64).saturating_mul(OUTPUT_RATIO);
        Self(if bytes < LISTING_FLOOR {
            LISTING_FLOOR
        } else if bytes > MAX_LISTING_MEMORY {
            MAX_LISTING_MEMORY
        } else {
            bytes
        })
    }

    fn take(&mut self, count: usize, each: usize) -> Decoded<()> {
        self.0 = (count as u64)
            .checked_mul(each as u64)
            .and_then(|bytes| self.0.checked_sub(bytes))
            .ok_or("lists more than the memory limit allows")?;
        Ok(())
    }

    // Copies `raw`, with an allowance for the allocation.
    fn text(&mut self, raw: &[u8]) -> Decoded<String> {
        let text = String::from_utf8_lossy(raw);
        self.take(1, text.len() + 16)?;
        Ok(text.into_owned())
    }

    fn path(&mut self, raw: &[u8]) -> Decoded<String> {
        let path = self.text(raw)?;
        Ok(match sanitize_archive_path(&path) {
            Cow::Owned(safe) => safe,
            Cow::Borrowed(_) => path,
        })
    }
}

// Memory for each item: what is kept, and the columns while they are read.
const BLOCK_MEMORY: usize = size_of::<Block>() + size_of::<(&[u8], usize, u64, usize)>();
const FOLDER_MEMORY: usize = size_of::<String>() + size_of::<&[u8]>();
const FILE_MEMORY: usize =
    size_of::<Member>() + size_of::<(&[u8], usize, u64, u32, u32)>() + Names::ENTRY;

// Reads the directory block found at `start`, appending what it lists.
fn read_directory(
    data: &[u8],
    start: usize,
    directories: &mut Vec<String>,
    blocks: &mut Vec<Block>,
    memory: &mut Memory,
) -> Decoded<()> {
    let mut reader = Reader::new(data);
    let count = reader.count()?;
    memory.take(count, BLOCK_MEMORY)?;
    let file_counts = reader.list(count, Reader::count)?;
    let methods = reader.list(count, Reader::string)?;
    let offsets = reader.list(count, Reader::number)?;
    let packed = reader.list(count, Reader::count)?;

    let directory_count = reader.count()?;
    memory.take(directory_count, FOLDER_MEMORY)?;
    let names = reader.list(directory_count, Reader::string)?;
    let first_directory = directories.len();

    let total = file_counts
        .iter()
        .try_fold(0usize, |sum, &files| sum.checked_add(files))
        .ok_or(TRUNCATED)?;
    memory.take(total, FILE_MEMORY)?;
    let file_names = reader.list(total, Reader::string)?;
    let parents = reader.list(total, Reader::count)?;
    let sizes = reader.list(total, Reader::number)?;
    let times = reader.list(total, Reader::u32)?;
    let kinds = reader.take(total)?;
    let checksums = reader.list(total, Reader::u32)?;

    if parents.iter().any(|&parent| parent >= directory_count) {
        return Err("names a folder that does not exist");
    }
    let mut found = Vec::new();
    found
        .try_reserve_exact(count)
        .map_err(|_| codec::NO_MEMORY)?;
    let mut next = 0;
    for (index, &files) in file_counts.iter().enumerate() {
        // Block positions count back from the start of the directory block.
        let block_start = usize::try_from(offsets[index])
            .ok()
            .and_then(|offset| start.checked_sub(offset))
            .filter(|&at| packed[index] <= start - at)
            .ok_or("places a data block outside the archive")?;
        let mut members = Vec::new();
        members
            .try_reserve_exact(files)
            .map_err(|_| codec::NO_MEMORY)?;
        let mut offset = 0u64;
        for file in next..next + files {
            members.push(Member {
                directory: u32::try_from(first_directory + parents[file])
                    .map_err(|_| codec::NO_MEMORY)?,
                name: memory.path(file_names[file])?,
                offset,
                size: sizes[file],
                modified: times[file],
                crc: checksums[file],
                is_directory: kinds[file] != 0,
            });
            offset = offset.saturating_add(sizes[file]);
        }
        found.push(Block {
            method: memory.text(methods[index])?,
            start: block_start,
            packed: packed[index],
            members,
        });
        next += files;
    }
    let folders = names
        .into_iter()
        .map(|name| memory.path(name))
        .collect::<Decoded<Vec<_>>>()?;
    directories.extend(folders);
    blocks.append(&mut found);
    Ok(())
}

// The path of a member as its entry has it, without the archive's own.
fn member_path(directories: &[String], member: &Member) -> String {
    let directory = &directories[member.directory as usize];
    if directory.is_empty() {
        member.name.clone()
    } else {
        format!("{directory}/{}", member.name)
    }
}

fn output_budget(archive: &[u8]) -> u64 {
    (archive.len() as u64)
        .saturating_mul(OUTPUT_RATIO)
        .max(OUTPUT_FLOOR)
}

/// Read-only `FreeArc` archive.
///
/// Data blocks are solid and can be far larger than memory, so members are
/// decoded while the archive is visited and not kept.
pub struct FreeArcContainer {
    source: Source,
    prefix: String,
    tables: &'static CrcTables,
    // Safe to use in a path.
    directories: Vec<String>,
    blocks: Vec<Block>,
    file_count: usize,
    // Files by their path, for lookups while the archive is visited, what
    // those may still decode, and how many failed for want of that.
    names: Names,
    lookup_work: AtomicUsize,
    refused: AtomicUsize,
    cache: Cache,
    // Directory blocks that could not be read.
    damage: Option<String>,
    // Outcome of the latest visit: members left out, and whose reason to give.
    skipped: AtomicUsize,
    first_skipped: AtomicUsize,
    first_reason: AtomicUsize,
    visited: AtomicBool,
}

// Reasons for leaving out a member, as stored in `first_reason`.
const REASONS: [&str; 9] = [
    codec::UNSUPPORTED,
    "has damaged compressed data",
    "fails its CRC check",
    "exceeds the size limit",
    codec::NO_BUDGET,
    "is truncated",
    codec::ENCRYPTED,
    codec::NO_DATA,
    codec::NO_MEMORY,
];
const UNSUPPORTED: usize = 0;
const DAMAGED: usize = 1;
const BAD_CRC: usize = 2;
const TOO_LARGE: usize = 3;
const OVER_BUDGET: usize = 4;
const CUT_SHORT: usize = 5;
const ENCRYPTED: usize = 6;
const NO_DATA: usize = 7;
const NO_MEMORY: usize = 8;

fn reason(why: &str) -> usize {
    match why {
        codec::UNSUPPORTED => UNSUPPORTED,
        codec::ENCRYPTED => ENCRYPTED,
        codec::NO_DATA => NO_DATA,
        codec::NO_MEMORY => NO_MEMORY,
        codec::NO_BUDGET => OVER_BUDGET,
        _ => DAMAGED,
    }
}

// Decoded bytes of a block, handed out member by member.
struct Solid<'a> {
    stream: core::result::Result<Stream<'a>, usize>,
    piece: Vec<u8>,
    used: usize,
}

impl<'a> Solid<'a> {
    // Without a `budget` or work left, nothing is decoded.
    fn open(block: &Block, archive: &'a [u8], budget: u64, work: &'a Work) -> Self {
        let packed = &archive[block.start..block.start + block.packed];
        let size = block
            .members
            .iter()
            .fold(0u64, |sum, member| sum.saturating_add(member.size));
        Self {
            stream: if budget == 0 || work.left() == 0 {
                Err(OVER_BUDGET)
            } else {
                codec::open(&block.method, packed, size, work).map_err(reason)
            },
            piece: Vec::new(),
            used: 0,
        }
    }

    // Moves the next `size` bytes to `out`, or only past them without `out`.
    fn member(
        &mut self,
        size: u64,
        mut out: Option<&mut Vec<u8>>,
        budget: &mut u64,
    ) -> core::result::Result<(), usize> {
        let mut left = size;
        while left > 0 {
            if self.used == self.piece.len() {
                let stream = self.stream.as_mut().map_err(|reason| *reason)?;
                self.used = 0;
                let failed = match stream.next(&mut self.piece) {
                    Ok(true) => None,
                    Ok(false) => Some(CUT_SHORT),
                    Err(why) => Some(reason(why)),
                };
                if let Some(reason) = failed {
                    self.stream = Err(reason);
                }
                // What came before a failure is still good.
                if self.piece.is_empty() {
                    continue;
                }
                if self.piece.len() as u64 > *budget {
                    *budget = 0;
                    self.piece = Vec::new();
                    self.stream = Err(OVER_BUDGET);
                    continue;
                }
                *budget -= self.piece.len() as u64;
                continue;
            }
            let rest = &self.piece[self.used..];
            let len = usize::try_from(left).map_or(rest.len(), |left| left.min(rest.len()));
            if let Some(out) = out.as_deref_mut() {
                out.try_reserve(len).map_err(|_| TOO_LARGE)?;
                out.extend_from_slice(&rest[..len]);
            }
            self.used += len;
            left -= len as u64;
        }
        Ok(())
    }
}

impl FreeArcContainer {
    /// Open the archive in `data`, which is copied.
    ///
    /// # Errors
    ///
    /// Fails if `data` is not a `FreeArc` archive, if its footer or every one
    /// of its directory blocks is damaged or encrypted, or if `depth` is zero.
    pub fn from_bytes(data: &[u8], prefix: String, depth: u32) -> Result<Self> {
        if !is_freearc_archive(data) {
            return Err(Error::invalid_format("Not a FreeArc archive"));
        }
        let mut copy = Vec::new();
        copy.try_reserve_exact(data.len())
            .map_err(|_| Error::decompression("FreeArc: cannot allocate a copy of the archive"))?;
        copy.extend_from_slice(data);
        Self::from_source(Source::Loaded(copy), prefix, depth)
    }

    /// Like [`from_bytes`](Self::from_bytes), without copying the archive.
    ///
    /// # Errors
    ///
    /// As for [`from_bytes`](Self::from_bytes).
    pub fn from_source(source: Source, prefix: String, depth: u32) -> Result<Self> {
        if depth == 0 {
            return Err(Error::MaxDepthExceeded);
        }
        let data = source.as_slice();
        let header = checksum_tables(data);
        let tables = header
            .or_else(|| self_extracting(data))
            .ok_or_else(|| Error::invalid_format("Not a FreeArc archive"))?;
        let encrypted =
            || Error::unsupported("encrypted FreeArc archive: nothing in it can be listed");
        let work = Work::new(FOOTER_WORK);
        let footer = read_footer(data, tables, header.is_some(), &work).map_err(|why| {
            if why == codec::ENCRYPTED {
                encrypted()
            } else {
                Error::invalid_format(format!("FreeArc footer {why}"))
            }
        })?;

        let mut directories = Vec::new();
        let mut blocks = Vec::new();
        let mut damage = None;
        let mut readable = 0;
        let mut memory = Memory::new(data);
        let work = Work::new(memory.0.saturating_mul(STAGE_RATIO));
        let mut locked = false;
        for (control, offset) in footer.controls {
            if control.kind != BLOCK_DIRECTORY {
                continue;
            }
            let read = usize::try_from(offset)
                .ok()
                .and_then(|offset| footer.start.checked_sub(offset))
                .ok_or(TRUNCATED)
                .and_then(|start| {
                    // Paid for whether or not it turns out to be good.
                    let size = usize::try_from(control.original).unwrap_or(usize::MAX);
                    memory.take(1, size)?;
                    let limit = MAX_DIRECTORY_SIZE;
                    let directory = read_control(data, start, &control, limit, tables, &work)?;
                    read_directory(
                        &directory,
                        start,
                        &mut directories,
                        &mut blocks,
                        &mut memory,
                    )
                });
            match read {
                Ok(()) => readable += 1,
                Err(why) => {
                    locked |= why == codec::ENCRYPTED;
                    damage.get_or_insert_with(|| format!("a directory block {why}"));
                }
            }
        }
        if readable == 0 {
            if locked {
                return Err(encrypted());
            }
            if let Some(why) = damage {
                return Err(Error::invalid_format(format!("FreeArc: {why}")));
            }
        }

        let names = Names::new(&blocks, &directories)
            .ok_or_else(|| Error::decompression("FreeArc: cannot allocate the file index"))?;
        let file_count = blocks
            .iter()
            .flat_map(|block| &block.members)
            .filter(|member| !member.is_directory)
            .count();
        let lookup_work = lookup::work(&blocks, output_budget(data));
        Ok(Self {
            names,
            file_count,
            lookup_work: AtomicUsize::new(lookup_work),
            refused: AtomicUsize::new(0),
            cache: Cache::default(),
            source,
            prefix,
            tables,
            directories,
            blocks,
            damage,
            skipped: AtomicUsize::new(0),
            first_skipped: AtomicUsize::new(0),
            first_reason: AtomicUsize::new(0),
            visited: AtomicBool::new(false),
        })
    }

    fn files(&self) -> impl Iterator<Item = (&Block, &Member)> {
        self.blocks
            .iter()
            .flat_map(|block| block.members.iter().map(move |member| (block, member)))
            .filter(|(_, member)| !member.is_directory)
    }

    fn lookup(&self) -> Lookup<'_> {
        Lookup {
            archive: self.source.as_slice(),
            blocks: &self.blocks,
            tables: self.tables,
            cache: &self.cache,
        }
    }

    fn find(&self, path: &str) -> Option<Named> {
        let find = |path: &str| self.names.find(path, &self.blocks, &self.directories);
        let named = find(path)?;
        // Which of `README` and `readme` does `._Readme` describe?
        #[cfg(feature = "macintosh")]
        if !named.exact {
            let owner = crate::formats::macintosh::apple_double::data_fork_path(path);
            if owner
                .and_then(|owner| find(&owner))
                .is_some_and(|owner| !owner.alone)
            {
                return None;
            }
        }
        Some(named)
    }

    fn read_named(&self, named: Named) -> Option<Cow<'_, [u8]>> {
        let before = self.lookup_work.load(Ordering::Relaxed);
        let budget = lookup::bytes(before);
        let stages = budget.saturating_mul(STAGE_RATIO);
        let (mut left, work) = (budget, Work::new(stages));
        let data = self.lookup().read(named, &mut left, &work);
        let spent = (budget - left).max((stages - work.left()) / STAGE_RATIO);
        let spent = lookup::units(spent);
        // An update lost to another thread only makes the bound looser.
        self.lookup_work
            .store(before.saturating_sub(spent), Ordering::Relaxed);
        if matches!(data, Err(OVER_BUDGET)) {
            self.refused.fetch_add(1, Ordering::Relaxed);
        }
        data.ok()
    }

    fn visit_members(
        &self,
        note: &mut dyn FnMut(usize, usize),
        visitor: &mut dyn FnMut(&Entry<'_>) -> Result<bool>,
    ) -> Result<()> {
        let archive = self.source.as_slice();
        let mut budget = output_budget(archive);
        let work = Work::new(budget.saturating_mul(STAGE_RATIO));
        let mut index = 0;
        let mut data = Vec::new();
        for block in &self.blocks {
            if block.members.iter().all(|member| member.is_directory) {
                continue;
            }
            let mut solid = Solid::open(block, archive, budget, &work);
            // Its data was taken for stored: right if the checksums match.
            let unknown = codec::obstacle(&block.method).is_some();
            for member in &block.members {
                data.clear();
                let keep = member.size <= max_decompressed_size() as u64;
                let read = solid.member(member.size, keep.then_some(&mut data), &mut budget);
                if member.is_directory {
                    continue;
                }
                let number = index;
                index += 1;
                let verdict = read.and_then(|()| {
                    if !keep {
                        return Err(TOO_LARGE);
                    }
                    if checksum(self.tables, &data) != member.crc {
                        return Err(BAD_CRC);
                    }
                    // Folders and methods can be long and shared by many files.
                    let folder = &self.directories[member.directory as usize];
                    let text = folder.len() + member.name.len() + block.method.len();
                    work.charge(text as u64).map_err(reason)
                });
                if let Err(reason) = verdict {
                    let guessed = unknown && matches!(reason, BAD_CRC | DAMAGED | CUT_SHORT);
                    note(number, if guessed { UNSUPPORTED } else { reason });
                    continue;
                }
                let relative = member_path(&self.directories, member);
                let path = format!("{}/{relative}", self.prefix);
                let metadata = Metadata::new()
                    .with_compression_method(block.method.as_str())
                    .with_modified(
                        (member.modified != 0).then(|| Timestamp::utc(i64::from(member.modified))),
                    );
                let entry = Entry::new(&path, &self.prefix, &data).with_metadata(&metadata);
                if !visitor(&entry)? {
                    return Ok(());
                }
            }
        }
        Ok(())
    }
}

// Control blocks listed by the footer, each with its distance back from the
// start of the footer block.
fn read_footer_records(footer: &[u8]) -> Decoded<Vec<(Control, u64)>> {
    let mut reader = Reader::new(footer);
    let count = reader.count()?;
    reader.list(count, |reader| {
        let kind = reader.number()?;
        let method = text(reader.string()?);
        let offset = reader.number()?;
        let control = Control {
            kind,
            method,
            original: reader.number()?,
            packed: reader.number()?,
            crc: reader.u32()?,
        };
        Ok((control, offset))
    })
}

impl Container for FreeArcContainer {
    fn prefix(&self) -> &str {
        &self.prefix
    }

    fn read_file(&self, path: &str) -> Option<Cow<'_, [u8]>> {
        self.read_named(self.find(path)?)
    }

    fn has_file(&self, path: &str) -> bool {
        self.find(path).is_some()
    }

    fn read_cue_file(&self, sheet: &str, name: &str, limit: u64) -> Option<Cow<'_, [u8]>> {
        let path = match sheet.rsplit_once('/') {
            Some((directory, _)) => format!("{directory}/{name}"),
            None => name.to_string(),
        };
        let named = self.find(&path)?;
        if self.lookup().size(named) > limit {
            return None;
        }
        self.read_named(named)
    }

    // The names are found regardless of case.
    fn sibling_key(&self, path: &str) -> String {
        path.to_lowercase()
    }

    // Members are not kept, so a name must lead back to the entry it is of.
    fn replay_matches(&self, path: &str, _data: &[u8]) -> bool {
        self.find(path).is_some_and(|named| named.alone)
    }

    fn visit(&self, visitor: &mut dyn FnMut(&Entry<'_>) -> Result<bool>) -> Result<()> {
        let mut skipped = 0;
        let mut first = (0, 0);
        let result = self.visit_members(
            &mut |number, reason| {
                if skipped == 0 {
                    first = (number, reason);
                }
                skipped += 1;
            },
            visitor,
        );
        self.skipped.store(skipped, Ordering::Relaxed);
        self.first_skipped.store(first.0, Ordering::Relaxed);
        self.first_reason.store(first.1, Ordering::Relaxed);
        self.visited.store(true, Ordering::Release);
        result
    }

    // Damage to members is only known once they have been visited.
    fn skipped_entries(&self) -> Option<String> {
        let mut message = self.damage.clone();
        if self.visited.load(Ordering::Acquire) {
            let skipped = self.skipped.load(Ordering::Relaxed);
            let first = self.first_skipped.load(Ordering::Relaxed);
            if let Some((block, member)) = self.files().nth(first).filter(|_| skipped > 0) {
                let reason = self.first_reason.load(Ordering::Relaxed);
                let link =
                    codec::obstacle(&block.method).map_or(block.method.as_str(), |(link, _)| link);
                let reason = match reason {
                    UNSUPPORTED => format!("uses unsupported compression method '{link}'"),
                    // The parameters (salt, check code) say nothing useful here.
                    ENCRYPTED => {
                        let cipher = link.split(':').next().unwrap_or_default();
                        format!("is encrypted with {cipher}")
                    }
                    reason => REASONS[reason].to_string(),
                };
                let more = match skipped - 1 {
                    0 => String::new(),
                    others => format!(" (and {others} more)"),
                };
                let text = format!(
                    "'{}' {reason}{more}",
                    member_path(&self.directories, member)
                );
                message = Some(match message {
                    Some(damage) => format!("{damage}; {text}"),
                    None => text,
                });
            }
        }
        let refused = self.refused.load(Ordering::Relaxed);
        if refused > 0 {
            let text = format!(
                "{refused} lookups of files by name exceed their budget; \
                 sets of files and Mac metadata may be incomplete"
            );
            message = Some(match message {
                Some(other) => format!("{other}; {text}"),
                None => text,
            });
        }
        message
    }

    fn info(&self) -> ContainerInfo {
        ContainerInfo {
            path: self.prefix.clone(),
            format: ContainerFormat::FreeArc,
            entry_count: Some(self.file_count),
        }
    }
}

#[cfg(test)]
mod codec_tests;
#[cfg(test)]
mod tests;
