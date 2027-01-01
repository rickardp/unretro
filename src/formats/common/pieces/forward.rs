// Archives whose files are visited while they are listed, so that the content
// is decoded only once. For formats that verify what they decode as they go.

use core::ops::Range;

use super::{Codec, Content, Cursor, HELD, Index, Kind, Listing, Scan, failed, read_listing};
use crate::compat::{Arc, Box, Cow, String, Vec};
use crate::error::Result;
use crate::formats::common::input::{Input, Locked};
use crate::formats::common::{cpio, tar};
use crate::{Container, ContainerInfo, Entry};

// Input whose data is passed on as it goes by.
pub(crate) trait Passing: Input {
    // Everything from `pos` on stays until this is called again.
    fn keep_from(&self, pos: usize);

    // Hands out bytes that have been reached. False if they are gone.
    fn give(&self, range: Range<usize>, take: &mut dyn FnMut(&[u8]) -> Result<()>) -> Result<bool>;

    // Bytes that are gone. They are kept for a while, as others with the same
    // range may follow.
    fn again(&self, range: Range<usize>) -> Result<Arc<Vec<u8>>>;
}

// What has been decoded to tell and look over an archive.
pub(super) struct Begun<M> {
    pub(super) held: Vec<u8>,
    // Where decoding goes on, at the end of what is held.
    pub(super) mark: M,
}

pub(super) struct Known<'a, C: Codec> {
    archive: Box<dyn Container + 'a>,
    pub(super) content: Content<'a, C>,
    #[cfg(feature = "macintosh")]
    listing: Listing,
}

enum Rest<'a, C: Codec> {
    // Files that were not visited yet have not been looked for.
    Unknown,
    Unreadable,
    Known(Arc<Known<'a, C>>),
}

#[derive(Default)]
struct Visited {
    listing: Option<Listing>,
    len: Option<usize>,
}

pub(super) struct Forward<'a, C: Codec> {
    data: &'a [u8],
    kind: Kind,
    path: &'a str,
    begun: &'a Locked<Option<Begun<C::Mark>>>,
    rest: Locked<Rest<'a, C>>,
    // Where the visit was when the rest became known.
    known_from: Locked<Option<usize>>,
    visited: Locked<Visited>,
}

struct Pass<'s, 'a, C: Codec> {
    scan: Scan<'a, C>,
    owner: &'s Forward<'a, C>,
    repeated: Locked<Option<Repeated>>,
}

// Data that was decoded again.
struct Repeated {
    range: Range<usize>,
    data: Arc<Vec<u8>>,
    // Freed before the scan gets beyond this, so that the next large file is
    // not held as well.
    until: usize,
}

impl<C: Codec> Pass<'_, '_, C> {
    fn reading(&self, end: usize) {
        self.repeated.with(|repeated| {
            if repeated.as_ref().is_some_and(|it| it.until < end) {
                *repeated = None;
            }
        });
    }
}

impl<C: Codec> Input for Pass<'_, '_, C> {
    fn len(&self) -> usize {
        self.scan.len()
    }

    fn reaches(&self, end: usize) -> Result<bool> {
        self.reading(end);
        self.scan.reaches(end)
    }

    fn read_up_to(&self, range: Range<usize>) -> Result<Cow<'_, [u8]>> {
        self.reading(range.end);
        self.scan.read_up_to(range)
    }

    fn read(&self, range: Range<usize>) -> Result<Cow<'_, [u8]>> {
        self.reading(range.end);
        self.scan.read(range)
    }
}

impl<C: Codec> Passing for Pass<'_, '_, C> {
    fn keep_from(&self, pos: usize) {
        self.scan.keep_from(pos);
    }

    fn give(&self, range: Range<usize>, take: &mut dyn FnMut(&[u8]) -> Result<()>) -> Result<bool> {
        if range.is_empty() {
            return take(&[]).map(|()| true);
        }
        // The visitor looks files up through `owner`, not through the scan.
        self.scan.0.with(|state| {
            let Some(data) = state.cursor.held(&range) else {
                return Ok(false);
            };
            take(data).map(|()| true)
        })
    }

    fn again(&self, range: Range<usize>) -> Result<Arc<Vec<u8>>> {
        let until = self.scan.len().saturating_add(HELD);
        let kept = self.repeated.with(|repeated| {
            // Anything else is freed before more is decoded.
            *repeated = repeated.take().filter(|it| it.range == range);
            repeated.as_mut().map(|it| {
                it.until = until;
                it.data.clone()
            })
        });
        if let Some(data) = kept {
            return Ok(data);
        }
        let known = self
            .owner
            .known()
            .ok_or_else(|| failed("the content cannot be read again"))?;
        let data = Arc::new(known.content.lookup(range.clone())?.into_owned());
        self.repeated.with(|repeated| {
            *repeated = Some(Repeated {
                range,
                data: data.clone(),
                until,
            });
        });
        Ok(data)
    }
}

impl<'a, C: Codec> Forward<'a, C> {
    pub(super) fn new(
        data: &'a [u8],
        kind: Kind,
        path: &'a str,
        begun: &'a Locked<Option<Begun<C::Mark>>>,
    ) -> Self {
        Self {
            data,
            kind,
            path,
            begun,
            rest: Locked::new(Rest::Unknown),
            known_from: Locked::new(None),
            visited: Locked::default(),
        }
    }

    // Decodes and lists everything, unless that has been done.
    pub(super) fn known(&self) -> Option<Arc<Known<'a, C>>> {
        self.rest.with(|rest| {
            if matches!(rest, Rest::Unknown) {
                *rest = self
                    .look_ahead()
                    .map_or(Rest::Unreadable, |known| Rest::Known(Arc::new(known)));
            }
            match rest {
                Rest::Known(known) => Some(known.clone()),
                _ => None,
            }
        })
    }

    fn look_ahead(&self) -> Option<Known<'a, C>> {
        let scan = Scan::<C>::new(self.data, 0);
        let listing = read_listing(&scan, self.kind, self.path);
        let (index, listing) = scan.finish(listing).ok()??;
        let index = Arc::new(index);
        Some(Known {
            archive: listing.open(Content::<C>::new(self.data, index.clone())),
            content: Content::new(self.data, index),
            #[cfg(feature = "macintosh")]
            listing,
        })
    }

    fn is_known(&self) -> bool {
        self.rest.with(|rest| !matches!(rest, Rest::Unknown))
    }

    fn begin(&self) -> Result<Scan<'a, C>> {
        let scan = match self.begun.with(Option::take) {
            Some(Begun { held, mark }) => {
                Scan::with_cursor(self.data, Cursor::resume(self.data, held, &mark)?)
            }
            None => Scan::new(self.data, 0),
        };
        scan.keep_from(0);
        Ok(scan)
    }
}

impl<C: Codec> Container for Forward<'_, C> {
    fn prefix(&self) -> &str {
        self.path
    }

    fn visit(&self, visitor: &mut dyn FnMut(&Entry<'_>) -> Result<bool>) -> Result<()> {
        self.visited.with(|visited| *visited = Visited::default());
        self.known_from
            .with(|from| *from = self.is_known().then_some(0));
        let pass = Pass {
            scan: self.begin()?,
            owner: self,
            repeated: Locked::new(None),
        };
        let mut stopped = false;
        let mut take = |entry: &Entry<'_>, place: usize| {
            // The first sign that files may be described by others.
            #[cfg(feature = "macintosh")]
            if !self.is_known() && is_sidecar(entry.path) {
                self.known();
            }
            if self.is_known() {
                self.known_from.with(|from| {
                    from.get_or_insert(place);
                });
            }
            visitor(entry).map(drop).inspect_err(|_| stopped = true)
        };
        let listing = match self.kind {
            Kind::Cpio => cpio::visit_forward(&pass, self.path, &mut take)
                .map(|listing| Listing::Cpio(Arc::new(listing))),
            Kind::Tar => tar::visit_forward(&pass, self.path, &mut take)
                .map(|listing| Listing::Tar(Arc::new(listing))),
        };
        if stopped {
            return listing.map(drop);
        }
        // Verifies the rest. Damage may have ended the listing as well.
        pass.keep_from(usize::MAX);
        let listing = pass.reaches(usize::MAX).and(listing);
        self.visited.with(|visited| {
            visited.len = Some(pass.len());
            listing.map(|listing| visited.listing = Some(listing))
        })
    }

    fn visited_len(&self) -> Option<usize> {
        self.visited.with(|visited| visited.len)
    }

    fn late_empty_directories(&self) -> Vec<String> {
        self.visited.with(|visited| {
            let listing = visited.listing.as_ref();
            listing.map_or_else(Vec::new, |listing| listing.empty_directories().to_vec())
        })
    }

    fn skipped_entries(&self) -> Option<String> {
        let known = self.rest.with(|rest| match rest {
            Rest::Known(known) => Some(known.clone()),
            _ => None,
        });
        let of_visit = self
            .visited
            .with(|visited| visited.listing.as_ref()?.skipped().map(String::from));
        // That tells of failed lookups as well.
        known
            .and_then(|known| known.archive.skipped_entries())
            .or(of_visit)
    }

    fn info(&self) -> ContainerInfo {
        ContainerInfo {
            path: self.path.into(),
            format: self.kind.format(),
            entry_count: None,
        }
    }

    #[cfg(any(feature = "macintosh", feature = "dos"))]
    fn is_partly_known(&self) -> bool {
        !self.is_known()
    }

    #[cfg(feature = "macintosh")]
    fn was_visited_unaware(&self, path: &str) -> bool {
        let Some(from) = self.known_from.with(|from| *from) else {
            return false;
        };
        self.known()
            .and_then(|known| known.listing.place(path))
            .is_some_and(|place| place < from)
    }

    #[cfg(any(feature = "macintosh", feature = "dos"))]
    fn read_file(&self, path: &str) -> Option<Cow<'_, [u8]>> {
        let known = self.known()?;
        let data = known.archive.read_file(path)?.into_owned();
        Some(Cow::Owned(data))
    }

    #[cfg(any(feature = "macintosh", feature = "dos"))]
    fn has_file(&self, path: &str) -> bool {
        self.known()
            .is_some_and(|known| known.archive.has_file(path))
    }

    #[cfg(feature = "dos")]
    fn read_cue_file(&self, sheet: &str, name: &str, limit: u64) -> Option<Cow<'_, [u8]>> {
        let known = self.known()?;
        let data = known.archive.read_cue_file(sheet, name, limit)?;
        Some(Cow::Owned(data.into_owned()))
    }

    #[cfg(feature = "dos")]
    fn replay_matches(&self, path: &str, data: &[u8]) -> bool {
        self.known()
            .is_some_and(|known| known.archive.replay_matches(path, data))
    }

    #[cfg(any(feature = "macintosh", feature = "dos"))]
    fn sibling_key(&self, path: &str) -> String {
        match self.known() {
            Some(known) => known.archive.sibling_key(path),
            None => path.to_lowercase(),
        }
    }
}

#[cfg(feature = "macintosh")]
pub(super) fn is_sidecar(path: &str) -> bool {
    crate::formats::macintosh::apple_double::is_apple_double_path(path)
}

impl Listing {
    fn empty_directories(&self) -> &[String] {
        match self {
            Self::Cpio(listing) => listing.empty_directories(),
            Self::Tar(listing) => listing.empty_directories(),
        }
    }

    fn skipped(&self) -> Option<&str> {
        match self {
            Self::Cpio(listing) => listing.skipped(),
            Self::Tar(listing) => listing.skipped(),
        }
    }

    // Where the data of the file at `path` lies.
    #[cfg(feature = "macintosh")]
    fn place(&self, path: &str) -> Option<usize> {
        match self {
            Self::Cpio(listing) => listing.place(path),
            Self::Tar(listing) => listing.place(path),
        }
    }
}

impl<C: Codec> Scan<'_, C> {
    // The end of a first pass: verifies what is left. `None` if there is no
    // use in the listing.
    pub(super) fn finish(
        &self,
        listing: Result<Listing>,
    ) -> Result<Option<(Index<C::Mark>, Listing)>> {
        self.reaches(usize::MAX)?;
        Ok(self.0.with(|state| {
            let listing = listing.ok().filter(|_| !state.went_back)?;
            let index = Index {
                marks: core::mem::take(&mut state.marks),
                len: state.cursor.end(),
            };
            Some((index, listing))
        }))
    }
}
