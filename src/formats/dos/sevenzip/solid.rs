// Files of a folder one after another, and files by name.

use crate::compat::{Cow, FastMap, String, Vec, format};
use crate::error::Error;
use crate::formats::common::crc32::{crc32, crc32_update};
use crate::limits::max_decompressed_size;

use super::MAX_HEADERS;
use super::folder::Obstacle;
use super::header::{File, Folder, Listing, Streams};
use super::stream::{Boxed, Meter, NO_MEMORY, Shared, Slice, TOO_MUCH_WORK, TRUNCATED, append};

// Decoded bytes allowed per archive byte. LZMA packs uniform data about 7000
// to 1. Files are not kept, so this bounds time rather than memory.
pub(super) const OUTPUT_RATIO: u64 = 8192;
pub(super) const OUTPUT_FLOOR: u64 = 16 << 20;
// What the coders ahead of the last one may produce, relative to that. All
// other work that does not show is paid for with it as well.
pub(super) const STAGE_RATIO: u64 = 4;
// Setting up a coder, in bytes of output.
pub(super) const SETUP: u64 = 16 * 1024;

// Output that lookups may decode, relative to that of the archive.
const LOOKUP_RATIO: u64 = 8;
const LOOKUP_FLOOR: u64 = 64 << 20;
// AppleDouble files that lookups keep.
const KEPT_SIDECARS: u64 = 64 << 20;

// Why a file is left out.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Failure {
    Obstacle,
    Damaged,
    Unsupported,
    Truncated,
    Digest,
    TooLarge,
    Budget,
    Memory,
}

impl Failure {
    pub(super) fn of(error: &Error) -> Self {
        match error.message() {
            Some(NO_MEMORY) => Self::Memory,
            Some(TRUNCATED) => Self::Truncated,
            Some(TOO_MUCH_WORK) => Self::Budget,
            _ if matches!(error, Error::UnsupportedFormat { .. }) => Self::Unsupported,
            _ => Self::Damaged,
        }
    }

    pub(super) fn describe(self, folder: Option<&Folder>) -> String {
        String::from(match self {
            Self::Obstacle => match folder.and_then(Folder::obstacle) {
                Some(Obstacle::Encrypted(name)) => return format!("is encrypted with {name}"),
                Some(Obstacle::Unsupported(name)) => {
                    return format!("uses unsupported compression method '{name}'");
                }
                Some(Obstacle::Cyclic) => "is in data whose coders wait for each other",
                None => "cannot be decoded",
            },
            Self::Damaged => "has damaged compressed data",
            // Only known once it is decoded.
            Self::Unsupported => "needs a Zstandard window or dictionary that is not supported",
            Self::Truncated => TRUNCATED,
            Self::Digest => "fails its CRC check",
            Self::TooLarge => "exceeds the size limit",
            Self::Budget => TOO_MUCH_WORK,
            Self::Memory => NO_MEMORY,
        })
    }
}

// Decoding that is still allowed, in bytes of output.
pub(super) struct Budget {
    output: u64,
    pub(super) stages: Meter,
}

impl Budget {
    fn new(output: u64) -> Self {
        Self {
            output,
            stages: Meter::new(output.saturating_mul(STAGE_RATIO)),
        }
    }

    pub(super) fn for_archive(len: usize) -> Self {
        Self::new((len as u64).saturating_mul(OUTPUT_RATIO).max(OUTPUT_FLOOR))
    }

    // For all packed headers and additional streams.
    pub(super) fn for_headers(archive: usize) -> Self {
        Self::new(Self::for_archive(archive).output.min(MAX_HEADERS))
    }

    fn for_lookups(archive: usize, listing: &Listing) -> Self {
        let listed = listing
            .files
            .iter()
            .fold(0u64, |sum, file| sum.saturating_add(file.size));
        let output = listed
            .saturating_mul(LOOKUP_RATIO)
            .saturating_add(LOOKUP_FLOOR);
        Self::new(output.min(Self::for_archive(archive).output))
    }

    // What the inner coders say they produce is held against them beforehand,
    // as nobody sees it.
    pub(super) fn open(&mut self, folder: &Folder) -> Result<(), Failure> {
        let cost = folder
            .inner_size()
            .saturating_add(SETUP * folder.coders.len() as u64);
        if self.output > 0 && self.stages.try_take(cost) {
            Ok(())
        } else {
            Err(Failure::Budget)
        }
    }

    #[cfg(feature = "common")]
    // Hidden work so far, in bytes of output.
    pub(super) fn hidden(&self, allowed: u64) -> u64 {
        (allowed - self.stages.left()) / STAGE_RATIO
    }

    // Once it does not suffice, nothing more is allowed.
    pub(super) fn spend(&mut self, bytes: usize) -> Result<(), Failure> {
        let left = self.output.checked_sub(bytes as u64);
        self.output = left.unwrap_or(0);
        left.map(drop).ok_or(Failure::Budget)
    }
}

// The output of a folder, handed out file by file.
pub(super) struct Solid<'a> {
    stream: Result<Boxed<'a>, Failure>,
    piece: Vec<u8>,
    used: usize,
}

impl<'a> Solid<'a> {
    pub(super) fn open(
        data: &Shared<'a>,
        streams: &Streams,
        folder: &Folder,
        budget: &mut Budget,
    ) -> Self {
        let stream = budget.open(folder).and_then(|()| {
            let stream = folder.open(data, streams, &budget.stages);
            stream.map_err(|error| Failure::of(&error))
        });
        Self {
            stream,
            piece: Vec::new(),
            used: 0,
        }
    }

    // Moves the next `size` bytes to `out`, or only past them without `out`.
    pub(super) fn take(
        &mut self,
        size: u64,
        mut out: Option<&mut Vec<u8>>,
        budget: &mut Budget,
    ) -> Result<(), Failure> {
        let mut left = size;
        while left > 0 {
            if self.used == self.piece.len() {
                self.used = 0;
                let stream = self.stream.as_mut().map_err(|failure| *failure)?;
                let failed = match stream.next(&mut self.piece) {
                    Ok(true) => None,
                    Ok(false) => Some(Failure::Truncated),
                    Err(error) => Some(Failure::of(&error)),
                };
                // What came before a failure is still good.
                if let Some(failure) = failed {
                    self.stream = Err(failure);
                }
                if let Err(failure) = budget.spend(self.piece.len()) {
                    self.piece = Vec::new();
                    self.stream = Err(failure);
                }
                continue;
            }
            let rest = &self.piece[self.used..];
            let len = usize::try_from(left).map_or(rest.len(), |left| left.min(rest.len()));
            if let Some(out) = out.as_deref_mut() {
                append(out, &rest[..len]).map_err(|_| Failure::Memory)?;
            }
            self.used += len;
            left -= len as u64;
        }
        Ok(())
    }
}

// Part of a stored folder.
fn part<'a>(slice: &'a Slice<'_>, offset: u64, size: u64) -> Option<&'a [u8]> {
    let end = usize::try_from(offset.checked_add(size)?).ok()?;
    slice.bytes().get(offset as usize..end)
}

pub(super) fn check(file: &File, data: &[u8]) -> Result<(), Failure> {
    if file.digest.is_none_or(|digest| digest == crc32(data)) {
        Ok(())
    } else {
        Err(Failure::Digest)
    }
}

// The contents of all files in the order of the archive.
pub(super) struct Pass<'a, 'b> {
    data: &'b Shared<'a>,
    listing: &'b Listing,
    budget: Budget,
    current: Option<Current<'a>>,
    contents: Vec<u8>,
}

struct Current<'a> {
    folder: usize,
    obstacle: bool,
    stored: Option<Slice<'a>>,
    // Opened once there is something to decode.
    solid: Option<Solid<'a>>,
    // Checksum so far of a folder whose files have none, and what it has to
    // be, unless something was not decoded.
    common: Option<(u32, u32)>,
    done: u64,
}

impl<'a, 'b> Pass<'a, 'b> {
    pub(super) fn new(data: &'b Shared<'a>, listing: &'b Listing) -> Self {
        Self {
            data,
            listing,
            budget: Budget::for_archive(data.bytes().len()),
            current: None,
            contents: Vec::new(),
        }
    }

    // The contents of `file`, which must come after those asked for before.
    // The flag says that the digest of its folder, which is the only one,
    // is wrong.
    pub(super) fn file(&mut self, file: &File) -> Result<(&[u8], bool), Failure> {
        let Some((index, offset)) = file.place else {
            return Ok((&[], false));
        };
        let listing = self.listing;
        let folder = &listing.streams.folders[index];
        self.current.take_if(|current| current.folder != index);
        let current = self.current.get_or_insert_with(|| {
            // Digests of single files take its place.
            let common = folder.digest.filter(|_| folder.parts > 1);
            Current {
                folder: index,
                obstacle: folder.obstacle().is_some(),
                stored: folder.stored(self.data, &listing.streams),
                solid: None,
                common: common.map(|digest| (u32::MAX, digest)),
                done: 0,
            }
        });
        if file.digest.is_some() || current.done != offset {
            current.common = None;
        }
        current.done = offset + file.size;
        if file.size == 0 {
            check(file, &[])?;
            return Ok((&[], false));
        }
        if current.obstacle {
            return Err(Failure::Obstacle);
        }
        let fits = file.size <= max_decompressed_size() as u64;
        let contents = if let Some(stored) = &current.stored {
            let contents = part(stored, offset, file.size).ok_or(Failure::Truncated)?;
            if !fits {
                return Err(Failure::TooLarge);
            }
            contents
        } else {
            let budget = &mut self.budget;
            let solid = current
                .solid
                .get_or_insert_with(|| Solid::open(self.data, &listing.streams, folder, budget));
            self.contents.clear();
            solid.take(file.size, fits.then_some(&mut self.contents), budget)?;
            if !fits {
                current.common = None;
                return Err(Failure::TooLarge);
            }
            &self.contents
        };
        check(file, contents)?;
        let mut is_common_wrong = false;
        if let Some((sum, digest)) = &mut current.common {
            *sum = crc32_update(*sum, contents);
            is_common_wrong = current.done == folder.size() && !*sum != *digest;
        }
        // Borrowed again, as it may be of the archive.
        Ok((contents, is_common_wrong))
    }
}

// Files by name, while the archive is visited or not. Goes on from the latest
// one if it can, as sets of files are read in order.
pub(super) struct Lookups<'a> {
    at: Option<Place<'a>>,
    budget: Option<Budget>,
    // How many failed for want of it.
    pub(super) refused: usize,
    // By number, `None` if damaged.
    sidecars: FastMap<usize, Option<Vec<u8>>>,
    sidecar_bytes: u64,
}

struct Place<'a> {
    folder: usize,
    // The file to be decoded next.
    next: usize,
    solid: Solid<'a>,
}

fn is_sidecar(file: &File) -> bool {
    let name = file.path.rsplit('/').next();
    name.is_some_and(|name| name.starts_with("._"))
}

impl<'a> Lookups<'a> {
    pub(super) fn new() -> Self {
        Self {
            at: None,
            budget: None,
            refused: 0,
            sidecars: FastMap::default(),
            sidecar_bytes: 0,
        }
    }

    // The contents of file number `wanted`, whose folder can be decoded.
    pub(super) fn read(
        &mut self,
        data: &Shared<'a>,
        listing: &Listing,
        wanted: usize,
    ) -> Option<Vec<u8>> {
        let mut budget = self.budget(data, listing);
        let result = self.decode(data, listing, wanted, &mut budget);
        self.budget = Some(budget);
        if result == Err(Failure::Budget) {
            self.refused += 1;
        }
        result.ok()
    }

    fn budget(&mut self, data: &Shared<'_>, listing: &Listing) -> Budget {
        self.budget
            .take()
            .unwrap_or_else(|| Budget::for_lookups(data.bytes().len(), listing))
    }

    // Pays for reading `len` bytes of a stored folder, which are checked each
    // time.
    pub(super) fn pay(&mut self, data: &Shared<'_>, listing: &Listing, len: usize) -> bool {
        let mut budget = self.budget(data, listing);
        let paid = budget.spend(len).is_ok();
        self.budget = Some(budget);
        self.refused += usize::from(!paid);
        paid
    }

    fn decode(
        &mut self,
        data: &Shared<'a>,
        listing: &Listing,
        wanted: usize,
        budget: &mut Budget,
    ) -> Result<Vec<u8>, Failure> {
        let file = &listing.files[wanted];
        if file.size > max_decompressed_size() as u64 {
            return Err(Failure::TooLarge);
        }
        if let Some(kept) = self.sidecars.get(&wanted) {
            budget.spend(file.size as usize)?;
            return kept.clone().ok_or(Failure::Digest);
        }
        let Some((index, _)) = file.place.filter(|_| file.size > 0) else {
            return Ok(Vec::new());
        };
        let mut walked = 0;
        let resumed = self
            .at
            .take()
            .filter(|at| at.folder == index && at.next <= wanted && at.solid.stream.is_ok());
        let mut at = resumed.unwrap_or_else(|| {
            let files = &listing.files;
            // Files without contents have no place, so look at those before.
            let mut next = wanted;
            for (number, file) in files[..wanted].iter().enumerate().rev() {
                walked += 1;
                match file.place {
                    Some((folder, _)) if folder != index => break,
                    Some(_) => next = number,
                    None => {}
                }
            }
            let folder = &listing.streams.folders[index];
            Place {
                folder: index,
                next,
                solid: Solid::open(data, &listing.streams, folder, budget),
            }
        });
        walked += wanted - at.next;
        // Passing over a file of the list costs about as much as a byte.
        let paid = budget.stages.charge(walked as u64);
        paid.map_err(|_| Failure::Budget)?;
        let mut result = Err(Failure::Damaged);
        while at.next <= wanted {
            let number = at.next;
            at.next += 1;
            let file = &listing.files[number];
            if file.place.is_none() {
                continue;
            }
            let keep = is_sidecar(file)
                && file.size <= KEPT_SIDECARS - self.sidecar_bytes
                && !self.sidecars.contains_key(&number);
            let mut contents = Vec::new();
            let is_needed = keep || number == wanted;
            at.solid
                .take(file.size, is_needed.then_some(&mut contents), budget)?;
            if !is_needed {
                continue;
            }
            let intact = check(file, &contents);
            if keep {
                self.sidecar_bytes += file.size;
                let kept = intact.is_ok().then(|| contents.clone());
                self.sidecars.insert(number, kept);
            }
            if number == wanted {
                result = intact.map(|()| contents);
            }
        }
        self.at = Some(at);
        result
    }

    // The same for a stored folder, without decoding anything or checking it.
    pub(super) fn stored<'b>(
        data: &'b Shared<'_>,
        listing: &Listing,
        file: &File,
    ) -> Option<Cow<'b, [u8]>> {
        let (index, offset) = file.place?;
        let folder = &listing.streams.folders[index];
        let slice = folder.stored(data, &listing.streams)?;
        let start = slice.range.start;
        let len = part(&slice, offset, file.size)?.len();
        let start = start + offset as usize;
        Some(Cow::Borrowed(&data.bytes()[start..start + len]))
    }
}
