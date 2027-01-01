// Compressed files whose content is decoded piece by piece, so that an archive
// in them can be read without ever holding it as a whole.

use core::ops::Range;

use crate::compat::{Arc, Box, Cow, String, ToOwned, Vec};
use crate::error::{Error, Result};
use crate::format::ContainerFormat;
use crate::formats::common::cpio::{self, CpioContainer};
use crate::formats::common::input::{Input, Locked};
use crate::formats::common::tar::{self, TarContainer};
use crate::{Container, MAX_DECOMPRESSED_SIZE};

// What it takes to tell an archive.
const HEAD: usize = 64 * 1024;

// Content up to this size is held as a whole after all.
const SMALL: usize = 16 * 1024 * 1024;

// How much of the latest content is held, and how much of that stays when it
// gets too much. The readers of archives go back by at most a name.
const HELD: usize = 4 * 1024 * 1024;
const HISTORY: usize = 1024 * 1024 + 128 * 1024;

// Bytes the content may have per compressed byte, if that is more than the
// limit for a single file.
const OUTPUT_RATIO: u64 = 64;

// What lookups of single files may decode, relative to the whole.
const LOOKUP_RATIO: u64 = 8;
const LOOKUP_FLOOR: u64 = 64 * 1024 * 1024;

// Bytes of input that may be read for a byte of content before they count as
// well. What cannot be compressed takes little more than one.
pub(crate) const FREE_INPUT: u64 = 2;
// Such as headers in front of the content.
const FREE_START: u64 = 4096;

pub(crate) trait Codec: 'static {
    // Where decoding can be taken up again.
    type Mark: Send + Sync;
    type Pieces<'a>: Pieces<'a, Mark = Self::Mark>;

    // Bytes between two marks, unless that makes more than `MARKS` of them.
    const SPACING: u64;
    const MARKS: usize;

    fn decode(data: &[u8]) -> Result<Vec<u8>>;

    // Whether everything that `next` returns has been verified, as far as the
    // format allows. The archive is decoded only once then.
    fn verifies_along(_data: &[u8]) -> bool {
        false
    }

    // The size of the content, if the file states it. Checked when decoding.
    fn declared_len(_data: &[u8]) -> Option<u64> {
        None
    }
}

pub(crate) trait Pieces<'a>: Sized + Send {
    type Mark;

    fn start(data: &'a [u8]) -> Self;
    fn resume(data: &'a [u8], mark: &Self::Mark) -> Result<Self>;

    // May be empty. `None` at the end, once all checksums are verified.
    fn next(&mut self) -> Result<Option<&[u8]>>;

    // The place after the latest piece.
    fn mark(&self) -> Option<Self::Mark>;

    // The start of the content, if resuming there costs less than `start`.
    fn origin(&self) -> Option<Self::Mark> {
        None
    }

    // Input read so far, in bytes from wherever. Less `FREE_INPUT` times the
    // content that is decoded but not returned yet.
    fn input_read(&self) -> u64 {
        0
    }

    // Work so far that shows neither in that nor in the pieces, in bytes of
    // the latter.
    fn hidden_work(&self) -> u64 {
        0
    }
}

fn failed(what: &str) -> Error {
    Error::decompression(what.to_owned())
}

pub(crate) struct Index<M> {
    // In ascending order.
    marks: Vec<(usize, M)>,
    len: usize,
}

struct Cursor<P> {
    pieces: P,
    // Where that began, in the content and in the input.
    begun: (usize, u64),
    // What decoding has cost beyond the content.
    hidden: u64,
    held: Vec<u8>,
    // Where the held bytes begin.
    start: usize,
    // Most bytes to hold.
    limit: usize,
    // From here on everything is held regardless.
    keep_from: usize,
}

impl<P> Cursor<P> {
    fn new<'a>(pieces: P, start: usize, limit: usize) -> Self
    where
        P: Pieces<'a>,
    {
        Self {
            begun: (start, pieces.input_read()),
            hidden: 0,
            pieces,
            held: Vec::new(),
            start,
            limit,
            keep_from: usize::MAX,
        }
    }

    fn end(&self) -> usize {
        self.start + self.held.len()
    }

    fn held(&self, range: &Range<usize>) -> Option<&[u8]> {
        let start = range.start.checked_sub(self.start)?;
        self.held.get(start..start.checked_add(range.len())?)
    }

    // Goes on after `held`, which begins at the start.
    fn resume<'a>(data: &'a [u8], held: Vec<u8>, mark: &P::Mark) -> Result<Self>
    where
        P: Pieces<'a>,
    {
        Ok(Self {
            held,
            ..Self::new(P::resume(data, mark)?, 0, HELD)
        })
    }

    // Never less than before.
    fn hidden_work<'a>(&mut self) -> u64
    where
        P: Pieces<'a>,
    {
        let read = self.pieces.input_read().saturating_sub(self.begun.1);
        let content = (self.end() - self.begun.0) as u64;
        let unseen = (read / FREE_INPUT).saturating_sub(content + FREE_START);
        self.hidden = self.hidden.max(unseen + self.pieces.hidden_work());
        self.hidden
    }

    // False at the end.
    fn advance<'a>(&mut self) -> Result<bool>
    where
        P: Pieces<'a>,
    {
        let Some(piece) = self.pieces.next()? else {
            return Ok(false);
        };
        let len = self.held.len().saturating_add(piece.len());
        let drop = self
            .held
            .len()
            .saturating_sub(HISTORY)
            .min(self.keep_from.saturating_sub(self.start));
        // Moving much to drop little would take too long.
        if len > self.limit && drop > self.held.len() / 2 {
            if self.held.capacity() > 2 * HELD {
                self.held = self.held.split_off(drop);
            } else {
                self.held.drain(..drop);
            }
            self.limit = HELD;
            self.start += drop;
        }
        if self.held.capacity() < len {
            // Doubling is too much for a large file.
            let most = if len > SMALL { len / 4 } else { len };
            self.held.try_reserve_exact(piece.len().max(most))
        } else {
            Ok(())
        }
        .map_err(|_| failed("cannot allocate output buffer"))?;
        self.held.extend_from_slice(piece);
        Ok(true)
    }

    // Moves what is held of `range` to `out`.
    fn take(&self, range: &mut Range<usize>, out: &mut Vec<u8>) -> Result<()> {
        let end = self.end().min(range.end);
        if range.start < end {
            // Nothing is reserved for a range that may not exist.
            let part = &self.held[range.start - self.start..end - self.start];
            out.try_reserve(part.len())
                .map_err(|_| failed("cannot allocate output buffer"))?;
            out.extend_from_slice(part);
            range.start = end;
        }
        Ok(())
    }
}

// The first pass, in which an archive is listed while its size is not known
// yet. Goes forward only.
struct Scan<'a, C: Codec>(Locked<ScanState<'a, C>>);

struct ScanState<'a, C: Codec> {
    cursor: Cursor<C::Pieces<'a>>,
    marks: Vec<(usize, C::Mark)>,
    spacing: u64,
    most: u64,
    ended: bool,
    // Something was asked for that is gone.
    went_back: bool,
    problem: Option<String>,
}

impl<C: Codec> ScanState<'_, C> {
    fn advance(&mut self) -> Result<bool> {
        if !self.cursor.advance()? {
            return Ok(false);
        }
        let end = self.cursor.end();
        if end as u64 > self.most {
            return Err(failed("output exceeds the size limit"));
        }
        let last = self.marks.last().map_or(0, |mark| mark.0);
        if (end - last) as u64 >= self.spacing {
            let Some(mark) = self.cursor.pieces.mark() else {
                return Ok(true);
            };
            if self.marks.len() >= C::MARKS {
                let mut index = 0;
                self.marks.retain(|_| {
                    index += 1;
                    index % 2 == 0
                });
                self.spacing = self.spacing.saturating_mul(2);
            }
            self.marks.push((end, mark));
        }
        Ok(true)
    }

    // Decodes until `end` is there, if it exists.
    fn reach(&mut self, end: usize) -> Result<bool> {
        while self.cursor.end() < end {
            if let Some(problem) = &self.problem {
                return Err(failed(problem));
            }
            if self.ended {
                return Ok(false);
            }
            match self.advance() {
                Ok(more) => self.ended = !more,
                Err(error) => {
                    self.problem = Some(error.message().unwrap_or("unreadable").to_owned());
                }
            }
        }
        Ok(true)
    }

    fn read(&mut self, mut range: Range<usize>) -> Result<Vec<u8>> {
        if range.start < self.cursor.start {
            self.went_back = true;
            return Err(failed("the content is read out of order"));
        }
        let mut out = Vec::new();
        while range.start < range.end && self.reach(range.start.saturating_add(1))? {
            self.cursor.take(&mut range, &mut out)?;
        }
        Ok(out)
    }
}

impl<'a, C: Codec> Scan<'a, C> {
    fn new(data: &'a [u8], small: usize) -> Self {
        let pieces = C::Pieces::start(data);
        let marks = pieces.origin().into_iter().map(|mark| (0, mark)).collect();
        let scan = Self::with_cursor(data, Cursor::new(pieces, 0, small.max(HELD)));
        scan.0.with(|state| {
            state.marks = marks;
            state.spacing = C::SPACING;
        });
        scan
    }

    // Without marks.
    fn with_cursor(data: &'a [u8], cursor: Cursor<C::Pieces<'a>>) -> Self {
        let most = (data.len() as u64)
            .saturating_mul(OUTPUT_RATIO)
            .max(MAX_DECOMPRESSED_SIZE)
            .min(isize::MAX as u64);
        Self(Locked::new(ScanState {
            marks: Vec::new(),
            cursor,
            spacing: u64::MAX,
            most,
            ended: false,
            went_back: false,
            problem: None,
        }))
    }

    fn keep_from(&self, pos: usize) {
        self.0.with(|state| state.cursor.keep_from = pos);
    }
}

impl<C: Codec> Input for Scan<'_, C> {
    // As far as it is known.
    fn len(&self) -> usize {
        self.0.with(|state| state.cursor.end())
    }

    fn reaches(&self, end: usize) -> Result<bool> {
        self.0.with(|state| state.reach(end))
    }

    fn read_up_to(&self, range: Range<usize>) -> Result<Cow<'_, [u8]>> {
        self.0.with(|state| state.read(range)).map(Cow::Owned)
    }

    fn read(&self, range: Range<usize>) -> Result<Cow<'_, [u8]>> {
        let len = range.len();
        self.read_up_to(range).and_then(|data| {
            if data.len() == len {
                Ok(data)
            } else {
                Err(failed("unexpected end of the content"))
            }
        })
    }
}

// The content once its size is known, of which only the latest part is held.
struct Content<'a, C: Codec> {
    data: &'a [u8],
    index: Arc<Index<C::Mark>>,
    current: Locked<Option<Cursor<C::Pieces<'a>>>>,
    // The same for lookups, and the bytes that they may still decode.
    looked_up: Locked<(Option<Cursor<C::Pieces<'a>>>, u64)>,
}

impl<'a, C: Codec> Content<'a, C> {
    fn new(data: &'a [u8], index: Arc<Index<C::Mark>>) -> Self {
        let budget = (index.len as u64).saturating_mul(LOOKUP_RATIO);
        Self {
            data,
            index,
            current: Locked::new(None),
            looked_up: Locked::new((None, budget.max(LOOKUP_FLOOR))),
        }
    }

    fn read_at(
        &self,
        slot: &mut Option<Cursor<C::Pieces<'a>>>,
        mut range: Range<usize>,
        mut spend: impl FnMut(u64) -> Result<()>,
    ) -> Result<Vec<u8>> {
        let marks = &self.index.marks;
        let mark = marks[..marks.partition_point(|mark| mark.0 <= range.start)].last();
        let held = slot.take().filter(|cursor| {
            cursor.start <= range.start && mark.is_none_or(|mark| mark.0 <= cursor.end())
        });
        let is_new = held.is_none();
        let mut cursor = match held {
            Some(cursor) => cursor,
            None => match mark {
                Some((at, mark)) => Cursor::new(C::Pieces::resume(self.data, mark)?, *at, HELD),
                None => Cursor::new(C::Pieces::start(self.data), 0, HELD),
            },
        };
        // What a new cursor has cost is due as well.
        let mut hidden = if is_new { 0 } else { cursor.hidden_work() };
        let mut out = Vec::new();
        out.try_reserve_exact(range.len())
            .map_err(|_| failed("cannot allocate output buffer"))?;
        while range.start < range.end {
            cursor.take(&mut range, &mut out)?;
            if range.start < range.end {
                let end = cursor.end();
                let more = cursor.advance();
                let work = cursor.hidden_work();
                spend((cursor.end() - end) as u64 + (work - hidden))?;
                hidden = work;
                if !more? {
                    return Err(failed("unexpected end of the content"));
                }
            }
        }
        *slot = Some(cursor);
        Ok(out)
    }
}

impl<C: Codec> Input for Content<'_, C> {
    fn len(&self) -> usize {
        self.index.len
    }

    fn read(&self, range: Range<usize>) -> Result<Cow<'_, [u8]>> {
        if range.is_empty() {
            return Ok(Cow::Borrowed(&[]));
        }
        self.current
            .with(|slot| self.read_at(slot, range, |_| Ok(())))
            .map(Cow::Owned)
    }

    // Does not move the place that is being visited.
    fn lookup(&self, range: Range<usize>) -> Result<Cow<'_, [u8]>> {
        if range.is_empty() {
            return Ok(Cow::Borrowed(&[]));
        }
        let held = self
            .current
            .with(|slot| Some(slot.as_ref()?.held(&range)?.to_vec()));
        if let Some(data) = held {
            return Ok(Cow::Owned(data));
        }
        self.looked_up
            .with(|(slot, left)| {
                const SPENT: &str = "lookups of files by name exceed their budget";
                if *left == 0 {
                    return Err(failed(SPENT));
                }
                self.read_at(slot, range, |cost| {
                    let rest = left.checked_sub(cost);
                    *left = rest.unwrap_or(0);
                    rest.map(drop).ok_or_else(|| failed(SPENT))
                })
            })
            .map(Cow::Owned)
    }
}

#[derive(Clone, Copy)]
enum Kind {
    Cpio,
    Tar,
}

impl Kind {
    fn of(path: &str, head: &[u8]) -> Option<Self> {
        match crate::detect_format(path, Some(head)) {
            Some(ContainerFormat::Cpio) => Some(Self::Cpio),
            // It takes the whole of a tar that begins with zeros to tell it.
            Some(ContainerFormat::Tar) if head.iter().take(512).any(|&byte| byte != 0) => {
                Some(Self::Tar)
            }
            _ => None,
        }
    }

    const fn format(self) -> ContainerFormat {
        match self {
            Self::Cpio => ContainerFormat::Cpio,
            Self::Tar => ContainerFormat::Tar,
        }
    }
}

enum Listing {
    Cpio(Arc<cpio::Listing>),
    Tar(Arc<tar::Listing>),
}

impl Listing {
    // `content` is what it has been read from.
    fn open<'a, I: Input + 'a>(&self, content: I) -> Box<dyn Container + 'a> {
        match self {
            Self::Cpio(listing) => Box::new(CpioContainer::with_listing(content, listing.clone())),
            Self::Tar(listing) => Box::new(TarContainer::with_listing(content, listing.clone())),
        }
    }
}

fn read_listing<I: Input>(input: &I, kind: Kind, path: &str) -> Result<Listing> {
    Ok(match kind {
        Kind::Cpio => Listing::Cpio(Arc::new(cpio::Listing::read(input, path.to_owned())?)),
        Kind::Tar => Listing::Tar(Arc::new(tar::Listing::read(input, path.to_owned())?)),
    })
}

enum State<C: Codec, D> {
    Whole(Vec<u8>),
    // Listed and verified.
    Archive {
        data: D,
        index: Arc<Index<C::Mark>>,
        listing: Listing,
    },
    // Listed and verified while it is visited.
    Forward {
        data: D,
        kind: Kind,
        path: String,
        begun: Locked<Option<Begun<C::Mark>>>,
    },
}

// What a compressed file holds.
pub(crate) struct Wrapped<C: Codec, D>(State<C, D>);

impl<C: Codec, D: AsRef<[u8]> + Send + Sync> Wrapped<C, D> {
    // Damage anywhere in the file is an error, unless it is only found when
    // the archive is visited. With `in_pieces`, a large archive is not held.
    pub(crate) fn open(data: D, path: &str, in_pieces: bool) -> Result<Self> {
        Self::open_holding(data, path, in_pieces, SMALL)
    }

    pub(crate) fn open_holding(data: D, path: &str, in_pieces: bool, small: usize) -> Result<Self> {
        let found = if in_pieces {
            look::<C>(data.as_ref(), path, small)?
        } else {
            Found::Other
        };
        Ok(Self(match found {
            Found::Small(content) => State::Whole(content),
            Found::Other => State::Whole(C::decode(data.as_ref())?),
            Found::Archive(index, listing) => State::Archive {
                data,
                index: Arc::new(index),
                listing,
            },
            Found::Begun(kind, begun) => State::Forward {
                data,
                kind,
                path: path.to_owned(),
                begun: Locked::new(begun),
            },
        }))
    }

    // `None` if it is not a large archive.
    #[cfg(feature = "dos")]
    pub(crate) fn open_archive(data: D, path: &str) -> Result<Option<Self>> {
        Ok(match look::<C>(data.as_ref(), path, SMALL)? {
            Found::Archive(index, listing) => Some(Self(State::Archive {
                data,
                index: Arc::new(index),
                listing,
            })),
            _ => None,
        })
    }

    pub(crate) fn whole(&self) -> Result<Cow<'_, [u8]>> {
        match &self.0 {
            State::Whole(content) => Ok(Cow::Borrowed(content)),
            State::Archive { data, .. } | State::Forward { data, .. } => {
                C::decode(data.as_ref()).map(Cow::Owned)
            }
        }
    }

    // The archive and its size if that is known, if it is read in pieces.
    pub(crate) fn archive(&self) -> Option<(Option<usize>, Box<dyn Container + '_>)> {
        match &self.0 {
            State::Whole(_) => None,
            State::Archive {
                data,
                index,
                listing,
            } => {
                let content = Content::<C>::new(data.as_ref(), index.clone());
                Some((Some(index.len), listing.open(content)))
            }
            State::Forward {
                data,
                kind,
                path,
                begun,
            } => {
                let data = data.as_ref();
                let len = C::declared_len(data).and_then(|len| usize::try_from(len).ok());
                Some((len, Box::new(Forward::<C>::new(data, *kind, path, begun))))
            }
        }
    }
}

enum Found<M> {
    // All of the content.
    Small(Vec<u8>),
    Archive(Index<M>, Listing),
    Begun(Kind, Option<Begun<M>>),
    // Better held as a whole.
    Other,
}

fn look<C: Codec>(data: &[u8], path: &str, small: usize) -> Result<Found<C::Mark>> {
    let scan = Scan::<C>::new(data, small);
    let Some(kind) = Kind::of(path, &scan.read_up_to(0..HEAD)?) else {
        return Ok(Found::Other);
    };
    if C::verifies_along(data) {
        scan.keep_from(0);
        if scan.reaches(small.saturating_add(1))? && !scan.0.with(|it| has_sidecars(it, kind)) {
            let begun = scan.0.with(|state| {
                let (end, mark) = state.marks.pop().filter(|mark| mark.0 != 0)?;
                let mut held = core::mem::take(&mut state.cursor.held);
                held.truncate(end);
                Some(Begun { held, mark })
            });
            return Ok(Found::Begun(kind, begun));
        }
        scan.keep_from(usize::MAX);
    }
    let listing = read_listing(&scan, kind, path);
    let found = scan.finish(listing)?;
    Ok(scan.0.with(|state| {
        let cursor = &mut state.cursor;
        if cursor.end() <= small && cursor.start == 0 {
            return Found::Small(core::mem::take(&mut cursor.held));
        }
        match found.filter(|(index, _)| index.len > small) {
            Some((index, listing)) => Found::Archive(index, listing),
            None => Found::Other,
        }
    }))
}

// Whether files are described by others that may come later, as far as can be
// told from what is held.
#[cfg(feature = "macintosh")]
fn has_sidecars<C: Codec>(state: &ScanState<'_, C>, kind: Kind) -> bool {
    let held = &state.cursor.held[..];
    match read_listing(&held, kind, "") {
        Ok(Listing::Cpio(listing)) => listing.paths().any(forward::is_sidecar),
        Ok(Listing::Tar(listing)) => listing.paths().any(forward::is_sidecar),
        // Such as in the middle of the first file.
        Err(_) => false,
    }
}

#[cfg(not(feature = "macintosh"))]
const fn has_sidecars<C: Codec>(_state: &ScanState<'_, C>, _kind: Kind) -> bool {
    false
}

mod forward;
#[cfg(feature = "common")]
pub(crate) use forward::Passing;
use forward::{Begun, Forward};

#[cfg(test)]
mod tests;
