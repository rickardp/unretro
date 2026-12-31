// A large TAR or cpio archive that is the only file, read in pieces.

use crate::compat::{Arc, Vec, format};
use crate::error::{Error, Result};
use crate::formats::common::crc32::crc32_update;
use crate::formats::common::pieces::{Codec, Pieces, Wrapped};

use super::header::Listing;
use super::solid::{Budget, Failure};
use super::stream::{Boxed, Shared};

pub(super) type Archive<'a> = Wrapped<File, Shared<'a>>;

// `None` if the archive has to be visited like any other.
pub(super) fn open<'a>(data: &Shared<'a>, listing: &Listing, prefix: &str) -> Option<Archive<'a>> {
    let [file] = listing.files.as_slice() else {
        return None;
    };
    let is_alone = listing.directories.is_empty() && listing.devices.is_empty();
    let folder = &listing.streams.folders[file.place?.0];
    if !is_alone || folder.obstacle().is_some() || folder.parts != 1 {
        return None;
    }
    let path = format!("{prefix}/{}", file.path);
    // Whatever is wrong is reported when it is visited as an entry.
    Wrapped::open_archive(data.clone(), &path).ok().flatten()
}

pub(super) struct File;

impl Codec for File {
    // Coders cannot be taken up again in the middle. The list of files can.
    type Mark = Arc<Listing>;
    type Pieces<'a> = Decoded<'a>;

    const SPACING: u64 = u64::MAX;
    const MARKS: usize = 1;

    fn decode(data: &[u8]) -> Result<Vec<u8>> {
        let mut pieces = Decoded::start(data);
        let mut contents = Vec::new();
        while let Some(piece) = pieces.next()? {
            super::stream::append(&mut contents, piece)?;
        }
        Ok(contents)
    }
}

pub(super) struct Decoded<'a> {
    listing: Option<Arc<Listing>>,
    state: Result<State<'a>>,
    piece: Vec<u8>,
}

struct State<'a> {
    stream: Boxed<'a>,
    left: u64,
    budget: Budget,
    // Hidden work it began with.
    allowed: u64,
    sum: u32,
    digest: Option<u32>,
}

fn failed(failure: Failure) -> Error {
    Error::decompression(failure.describe(None))
}

fn begin<'a>(data: &'a [u8], listing: &Listing) -> Result<State<'a>> {
    let mut budget = Budget::for_archive(data.len());
    let allowed = budget.stages.left();
    let data = Shared::new(data);
    let file = listing.files.first();
    let (file, place) = file
        .and_then(|file| Some((file, file.place?)))
        .ok_or_else(|| failed(Failure::Damaged))?;
    let folder = &listing.streams.folders[place.0];
    budget.open(folder).map_err(failed)?;
    Ok(State {
        stream: folder.open(&data, &listing.streams, &budget.stages)?,
        left: file.size,
        budget,
        allowed,
        sum: u32::MAX,
        digest: file.digest,
    })
}

impl<'a> Decoded<'a> {
    fn with_listing(data: &'a [u8], listing: Arc<Listing>) -> Self {
        Self {
            state: begin(data, &listing),
            listing: Some(listing),
            piece: Vec::new(),
        }
    }
}

impl<'a> Pieces<'a> for Decoded<'a> {
    type Mark = Arc<Listing>;

    fn start(data: &'a [u8]) -> Self {
        match super::read_archive(&Shared::new(data), "") {
            Ok((listing, _)) => Self::with_listing(data, Arc::new(listing)),
            Err(error) => Self {
                listing: None,
                state: Err(error),
                piece: Vec::new(),
            },
        }
    }

    fn resume(data: &'a [u8], listing: &Arc<Listing>) -> Result<Self> {
        Ok(Self::with_listing(data, listing.clone()))
    }

    fn next(&mut self) -> Result<Option<&[u8]>> {
        let state = match &mut self.state {
            Ok(state) => state,
            Err(error) => {
                let message = error.message().unwrap_or("cannot be read");
                return Err(Error::decompression(message));
            }
        };
        if state.left == 0 {
            if state.digest.is_some_and(|digest| digest != !state.sum) {
                return Err(failed(Failure::Digest));
            }
            return Ok(None);
        }
        if !state.stream.next(&mut self.piece)? {
            return Err(failed(Failure::Truncated));
        }
        state.budget.spend(self.piece.len()).map_err(failed)?;
        state.sum = crc32_update(state.sum, &self.piece);
        state.left = state.left.saturating_sub(self.piece.len() as u64);
        Ok(Some(&self.piece))
    }

    fn mark(&self) -> Option<Self::Mark> {
        None
    }

    fn origin(&self) -> Option<Self::Mark> {
        self.listing.clone()
    }

    fn hidden_work(&self) -> u64 {
        self.state
            .as_ref()
            .map_or(0, |state| state.budget.hidden(state.allowed))
    }
}
