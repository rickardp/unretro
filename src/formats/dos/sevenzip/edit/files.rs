// The contents of folders that are packed again, and what they are packed to.

use std::cell::RefCell;
use std::io::{self, Read, Seek};
use std::ops::Range;
use std::rc::Rc;

use tempfile::SpooledTempFile;

use super::super::encode::{Graph, encode};
use super::super::header::records::Written;
use super::super::header::{Folder, Streams};
use super::super::malformed;
use super::super::solid::{Budget as Decoding, Failure, Solid};
use super::super::stream::Shared;
use super::{Contents, Item};
use crate::edit::{Payload, budget::limit_error};
use crate::formats::common::crc32::crc32_update;
use crate::{Error, Result};

const PIECE: usize = 1 << 20;

// The files of a folder that is packed again, one after another.
struct Files<'a, 'b> {
    items: Vec<&'b Item<'b>>,
    // The next one, how much of it was read, and the digest of that.
    next: usize,
    done: u64,
    digest: u32,
    // Of all files, which have to match `common` if none was dropped.
    all: u32,
    old: Option<Old<'a>>,
    budget: &'b mut Decoding,
    piece: Vec<u8>,
    used: usize,
    // Says more than the error that a reader can return.
    failure: Option<Error>,
}

// The folder as it was.
struct Old<'a> {
    solid: Solid<'a>,
    at: u64,
    size: u64,
    // Digest so far and what it has to be, where files have none.
    common: Option<(u32, u32)>,
}

impl Old<'_> {
    // Decodes the next `size` bytes to `out`.
    fn take(
        &mut self,
        size: u64,
        out: &mut Vec<u8>,
        budget: &mut Decoding,
    ) -> std::result::Result<(), Failure> {
        self.solid.take(size, Some(out), budget)?;
        self.at += size;
        if let Some((digest, _)) = &mut self.common {
            *digest = crc32_update(*digest, out);
        }
        Ok(())
    }

    // Decodes up to `end`, in pieces if the data counts.
    fn pass(
        &mut self,
        end: u64,
        piece: &mut Vec<u8>,
        budget: &mut Decoding,
    ) -> std::result::Result<(), Failure> {
        if self.common.is_none() {
            self.solid.take(end - self.at, None, budget)?;
            self.at = end;
        }
        while self.at < end {
            piece.clear();
            self.take((end - self.at).min(PIECE as u64), piece, budget)?;
        }
        piece.clear();
        Ok(())
    }

    fn finish(
        &mut self,
        piece: &mut Vec<u8>,
        budget: &mut Decoding,
    ) -> std::result::Result<(), Failure> {
        if self.common.is_some() {
            self.pass(self.size, piece, budget)?;
        }
        match self.common {
            Some((digest, expected)) if !digest != expected => Err(Failure::Digest),
            _ => Ok(()),
        }
    }
}

impl Files<'_, '_> {
    fn fill(&mut self) -> Result<()> {
        self.piece.clear();
        self.used = 0;
        let Some(item) = self.items.get(self.next) else {
            if let Some(old) = &mut self.old {
                let result = old.finish(&mut self.piece, self.budget);
                result.map_err(|failure| {
                    Error::invalid_format(format!("a 7z block {}", failure.describe(None)))
                })?;
            }
            return Ok(());
        };
        let record = &item.record;
        let left = record.size - self.done;
        let len = left.min(PIECE as u64);
        match (&item.contents, &mut self.old) {
            (Contents::New(payload), _) => {
                let at = self.done as usize;
                let part = payload.part(at..at + len as usize);
                self.piece.extend_from_slice(&part.bytes()?);
            }
            (Contents::Kept, Some(old)) => {
                let at = record.place.map_or(0, |place| place.1) + self.done;
                let result = old
                    .pass(at, &mut self.piece, self.budget)
                    .and_then(|()| old.take(len, &mut self.piece, self.budget));
                result.map_err(|failure| super::damaged(record, failure))?;
            }
            _ => return Err(malformed("lacks contents")),
        }
        self.digest = crc32_update(self.digest, &self.piece);
        self.all = crc32_update(self.all, &self.piece);
        self.done += len;
        if self.done == record.size {
            if record.digest.is_some_and(|digest| digest != !self.digest) {
                return Err(super::damaged(record, Failure::Digest));
            }
            self.next += 1;
            self.done = 0;
            self.digest = u32::MAX;
        }
        Ok(())
    }
}

impl Read for Files<'_, '_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.used == self.piece.len() {
            if let Err(error) = self.fill() {
                let message = error.to_string();
                self.failure.get_or_insert(error);
                return Err(io::Error::other(message));
            }
        }
        let rest = &self.piece[self.used..];
        let len = rest.len().min(out.len());
        out[..len].copy_from_slice(&rest[..len]);
        self.used += len;
        Ok(len)
    }
}

pub(super) struct Spool {
    file: Rc<RefCell<SpooledTempFile>>,
    left: u64,
}

impl Spool {
    pub(super) fn new(limit: u64) -> Self {
        Self {
            file: Rc::new(RefCell::new(tempfile::spooled_tempfile(64 * 1024))),
            left: limit,
        }
    }

    pub(super) fn part(&self, range: Range<usize>) -> Payload<'static> {
        Payload::Spool {
            file: self.file.clone(),
            range,
        }
    }

    // Packs what `source` gives with `graph`.
    pub(super) fn pack(
        &mut self,
        graph: &Graph,
        source: &mut dyn Read,
        size: u64,
        with_digests: bool,
    ) -> Result<(Written, Range<usize>)> {
        let place = |file: &mut SpooledTempFile| -> Result<usize> {
            let at = file.seek(io::SeekFrom::End(0))?;
            usize::try_from(at).map_err(|_| limit_error("spool address space"))
        };
        let (start, end, encoded) = {
            let mut file = self.file.borrow_mut();
            let start = place(&mut file)?;
            let encoded = encode(graph, source, size, self.left, &mut *file)?;
            (start, place(&mut file)?, encoded)
        };
        self.left = self.left.saturating_sub((end - start) as u64);
        let mut written = Written::encoded(graph, &encoded);
        if with_digests {
            let mut at = start;
            for (size, digest) in &mut written.packed {
                let next = at + *size as usize;
                *digest = Some(self.part(at..next).crc32()?);
                at = next;
            }
        }
        Ok((written, start..end))
    }
}

// Packs `files` as a folder. `old_folder` is that of the files that are kept.
pub(super) fn pack(
    data: &Shared<'_>,
    streams: &Streams,
    old_folder: Option<&Folder>,
    files: Vec<&Item<'_>>,
    graph: &Graph,
    spool: &mut Spool,
    budget: &mut Decoding,
) -> Result<(Written, Range<usize>)> {
    let shared = old_folder.and_then(|folder| {
        let digest = folder.digest.filter(|_| folder.parts > 1)?;
        Some((folder, digest))
    });
    let is_kept = |item: &&Item<'_>| matches!(item.contents, Contents::Kept);
    let old = old_folder
        .filter(|_| files.iter().any(is_kept))
        .map(|folder| Old {
            solid: Solid::open(data, streams, folder, budget),
            at: 0,
            size: folder.size(),
            common: shared
                .filter(|_| {
                    let unchecked = |it: &Item<'_>| it.record.digest.is_none();
                    files.iter().any(|item| is_kept(item) && unchecked(item))
                })
                .map(|(_, digest)| (u32::MAX, digest)),
        });
    let parts: Vec<_> = files
        .iter()
        .map(|item| (item.record.size, item.record.digest))
        .collect();
    let sizes = parts.iter().map(|part| part.0);
    let size = sizes.fold(0u64, u64::saturating_add);
    let mut source = Files {
        items: files,
        next: 0,
        done: 0,
        digest: u32::MAX,
        all: u32::MAX,
        old,
        budget,
        piece: Vec::new(),
        used: 0,
        failure: None,
    };
    let with_digests = !streams.packed_digests.is_empty();
    let result = spool.pack(graph, &mut source, size, with_digests);
    // Reading on checks the digest of what the coders had no need to see.
    let result = result.and_then(|packed| {
        io::copy(&mut source, &mut io::sink())?;
        Ok(packed)
    });
    let (mut written, range) = match source.failure.take() {
        Some(error) => return Err(error),
        None => result?,
    };
    written.parts = parts;
    if old_folder.is_some_and(|folder| folder.digest.is_some()) {
        written.digest = Some(!source.all);
    }
    Ok((written, range))
}
