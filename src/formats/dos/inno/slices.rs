// The files over which the chunks of a set are spread.

use super::super::listing::le32;
use super::chunk::{Decoded, MAGIC, Packed, Reason};
use super::version::Layout;
use crate::compat::{Cow, FastMap, String, Vec, format, vec};

const MAX_SLICES: usize = 4096;
// Slices looked at while the chunks are assigned to them.
const MAX_STEPS: usize = 1 << 20;

pub(super) enum Naming {
    // `setup.1`
    Dot,
    // `setup-1.bin`
    Dash,
    // `setup-1a.bin`, with so many files on one disk
    Letters(u32),
}

impl Naming {
    pub(super) const fn of(layout: &Layout, slices_per_disk: u32) -> Self {
        if slices_per_disk > 1 {
            Self::Letters(slices_per_disk)
        } else if layout.version[0] < 2 {
            Self::Dot
        } else {
            Self::Dash
        }
    }

    // Names slice `number` may have, the likeliest first.
    fn names(&self, base: &str, number: u32) -> Vec<String> {
        let shown = u64::from(number) + 1;
        let dot = format!("{base}.{shown}");
        let dash = format!("{base}-{shown}.bin");
        match *self {
            Self::Dot => vec![dot, dash],
            Self::Dash => vec![dash, dot],
            Self::Letters(per_disk) => {
                let disk = u64::from(number / per_disk) + 1;
                // At most 26 on one disk.
                let letter = u8::try_from(number % per_disk).unwrap_or(0) + b'a';
                vec![format!("{base}-{disk}{}.bin", char::from(letter))]
            }
        }
    }
}

// Length of the header of a slice, and where the file says it ends.
fn slice_header(data: &[u8]) -> Option<(usize, u64)> {
    match data.first_chunk::<8>()? {
        b"idska16\x1A" | b"idska32\x1A" => Some((12, u64::from(le32(data, 8)?))),
        b"idskb32\x1A" => {
            let size = data.get(8..)?.first_chunk()?;
            Some((16, u64::from_le_bytes(*size)))
        }
        _ => None,
    }
}

pub(super) fn is_slice(data: &[u8]) -> bool {
    slice_header(data).is_some()
}

pub(super) struct Slice {
    data: Vec<u8>,
    header: usize,
    // Shorter than its header says.
    cut_off: bool,
}

impl Slice {
    fn new(mut data: Vec<u8>, plain: bool) -> Option<Self> {
        if plain {
            return data.starts_with(MAGIC).then_some(Self {
                data,
                header: 0,
                cut_off: false,
            });
        }
        let (header, size) = slice_header(&data)?;
        // Some old versions leave the size out.
        let size = if size < header as u64 {
            data.len()
        } else {
            usize::try_from(size).unwrap_or(usize::MAX)
        };
        let cut_off = data.len() < size;
        data.truncate(size);
        (data.len() > header).then_some(Self {
            data,
            header,
            cut_off,
        })
    }
}

// Where a chunk is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) struct Place {
    pub first: u32,
    pub last: u32,
    pub start: u64,
    pub packed: u64,
}

pub(super) enum Storage {
    // Part of the installer, from `start` of it on.
    Inside { data: Vec<u8>, start: u64 },
    Slices(FastMap<u32, Slice>),
}

pub(super) struct Set<'a> {
    pub bases: Vec<String>,
    pub naming: Naming,
    // One file without a header of its own.
    pub plain: bool,
    pub sibling: &'a dyn Fn(&str) -> Option<Vec<u8>>,
}

pub(super) struct Loaded {
    pub storage: Storage,
    pub consumed: Vec<String>,
    pub missing: Vec<String>,
    // Bytes in all slices.
    pub len: u64,
}

impl Set<'_> {
    // Reads the slices that `places` refer to.
    pub(super) fn load(&self, places: impl Iterator<Item = Place>) -> Loaded {
        let mut slices = FastMap::<u32, Option<Slice>>::default();
        let mut consumed = Vec::new();
        let mut missing = Vec::new();
        let mut steps = 0;
        let mut len = 0;
        for place in places {
            let wanted = place.packed.saturating_add(MAGIC.len() as u64);
            let mut covered = 0u64;
            for number in place.first..=place.last {
                steps += 1;
                if steps > MAX_STEPS {
                    break;
                }
                if !slices.contains_key(&number) {
                    if slices.len() >= MAX_SLICES {
                        break;
                    }
                    let found = self.find(number);
                    match &found {
                        Some((name, slice)) => {
                            consumed.push(name.clone());
                            len += slice.data.len() as u64;
                        }
                        None => missing.extend(self.first_name(number)),
                    }
                    slices.insert(number, found.map(|(_, slice)| slice));
                }
                let Some(Some(slice)) = slices.get(&number) else {
                    break;
                };
                let end = slice.data.len() as u64;
                covered += if number == place.first {
                    end.saturating_sub(place.start)
                } else {
                    end - slice.header as u64
                };
                if covered >= wanted {
                    break;
                }
            }
        }
        Loaded {
            storage: Storage::Slices(
                slices
                    .into_iter()
                    .filter_map(|(number, slice)| Some((number, slice?)))
                    .collect(),
            ),
            consumed,
            missing,
            len,
        }
    }

    fn first_name(&self, number: u32) -> Option<String> {
        self.naming
            .names(self.bases.first()?, number)
            .into_iter()
            .next()
    }

    fn find(&self, number: u32) -> Option<(String, Slice)> {
        self.bases
            .iter()
            .flat_map(|base| self.naming.names(base, number))
            .find_map(|name| {
                let slice = Slice::new((self.sibling)(&name)?, self.plain)?;
                Some((name, slice))
            })
    }
}

impl Storage {
    // The data of the chunk at `place`, as much as there is of it. What has to
    // be copied is taken off `work`.
    pub(super) fn packed(&self, place: &Place, work: &mut u64) -> Decoded<Packed<'_>> {
        match self {
            Self::Inside { data, start } => {
                let at = place.start.checked_sub(*start);
                let rest = from(data, at.ok_or(Reason::BadPlace)?);
                let (data, complete) = up_to(after_magic(rest)?, place.packed);
                Ok(Packed {
                    data: Cow::Borrowed(data),
                    shortage: (!complete).then_some(Reason::Truncated),
                })
            }
            Self::Slices(slices) => {
                let first = slices.get(&place.first).ok_or(Reason::MissingSlice)?;
                let rest = after_magic(from(&first.data, place.start))?;
                let (part, complete) = up_to(rest, place.packed);
                if complete || place.first == place.last || first.cut_off {
                    return Ok(Packed {
                        data: Cow::Borrowed(part),
                        shortage: (!complete).then_some(Reason::Truncated),
                    });
                }
                joined(slices, place, part, work)
            }
        }
    }
}

// Puts a chunk together whose first `part` is not all of it.
fn joined<'a>(
    slices: &FastMap<u32, Slice>,
    place: &Place,
    part: &[u8],
    work: &mut u64,
) -> Decoded<Packed<'a>> {
    let mut data = Vec::new();
    let mut append = |part: &[u8]| {
        *work = work
            .checked_sub(part.len() as u64)
            .ok_or(Reason::OverBudget)?;
        data.try_reserve(part.len()).map_err(|_| Reason::TooLarge)?;
        data.extend_from_slice(part);
        Ok(())
    };
    append(part)?;
    let mut left = place.packed - part.len() as u64;
    let mut shortage = Some(Reason::Truncated);
    for number in place.first.saturating_add(1)..=place.last {
        let Some(slice) = slices.get(&number) else {
            shortage = Some(Reason::MissingSlice);
            break;
        };
        let (part, complete) = up_to(&slice.data[slice.header..], left);
        append(part)?;
        left -= part.len() as u64;
        if complete {
            shortage = None;
            break;
        }
        if slice.cut_off {
            break;
        }
    }
    Ok(Packed {
        data: Cow::Owned(data),
        shortage,
    })
}

fn from(data: &[u8], start: u64) -> &[u8] {
    usize::try_from(start)
        .ok()
        .and_then(|start| data.get(start..))
        .unwrap_or_default()
}

// At most `len` bytes, and whether there are as many.
fn up_to(data: &[u8], len: u64) -> (&[u8], bool) {
    match usize::try_from(len).ok().and_then(|len| data.get(..len)) {
        Some(data) => (data, true),
        None => (data, false),
    }
}

fn after_magic(data: &[u8]) -> Decoded<&[u8]> {
    match data.strip_prefix(MAGIC) {
        Some(rest) => Ok(rest),
        None if data.len() < MAGIC.len() => Err(Reason::Truncated),
        None => Err(Reason::Damaged),
    }
}
