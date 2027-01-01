//! Wise installer reader: `WiseScript` installers, and programs in which Wise
//! for Windows Installer wraps an MSI database.
//!
//! Written from the format description in `docs/wise/README.md`.

mod header;
mod member;
mod program;
mod script;

use core::sync::atomic::{AtomicUsize, Ordering};

use super::listing::{clean_path, copy_of, decode_name, le32, le32_size, slice};
use crate::compat::{Cow, FastMap, String, Vec, format};
use crate::error::{Error, Result};
use crate::formats::common::crc32::crc32;
use crate::limits::{OutputBudget, max_decompressed_size};
use crate::{Container, ContainerFormat, ContainerInfo, Entry, Metadata, Timestamp};

use header::{Installer, Work};
use member::{Fault, MAX_RATIO, Packing, measure, unpack};
use program::Program;

// Bytes that may be unpacked per input byte: a little more than DEFLATE can
// make of one, for files listed under several paths.
const OUTPUT_RATIO: u64 = 1100;
// Packed bytes that may be read per input byte, likewise, and at least.
const INPUT_RATIO: u64 = 64;
const INPUT_FLOOR: u64 = 64 * 1024 * 1024;
// The same for all lookups together, in units that fit an atomic.
const LOOKUP_RATIO: u64 = 4096;
const LOOKUP_FLOOR: u64 = 64 * 1024 * 1024;
const LOOKUP_UNIT: u64 = 1024;

const MAX_PARTS: usize = 99;
// Rounds of reading the header of a set again with more parts.
const MAX_ROUNDS: usize = 4;
// Members listed by number.
const MAX_UNNAMED: usize = 65536;

const PATCH_HEADER: usize = 25;
const PATCH_SUFFIX: &str = ".wisepatch";

// Why files are left out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
enum Reason {
    Damaged,
    Checksum,
    MissingPart,
    Remote,
    Unsupported,
    TooLarge,
    OverBudget,
}

impl Reason {
    const ALL: [Self; 7] = [
        Self::Damaged,
        Self::Checksum,
        Self::MissingPart,
        Self::Remote,
        Self::Unsupported,
        Self::TooLarge,
        Self::OverBudget,
    ];

    const fn text(self) -> &'static str {
        match self {
            Self::Damaged => "is damaged",
            Self::Checksum => "fails its CRC-32 check",
            Self::MissingPart => "continues in a missing part of the installer",
            Self::Remote => "is not in the installer, which downloads it",
            Self::Unsupported => "uses an unsupported compression method",
            Self::TooLarge => "is too large to hold in memory",
            Self::OverBudget => "exceeds the size budget for this installer",
        }
    }
}

impl From<Fault> for Reason {
    fn from(fault: Fault) -> Self {
        match fault {
            Fault::Damaged | Fault::TooLong => Self::Damaged,
            Fault::Checksum => Self::Checksum,
            Fault::NoMemory => Self::TooLarge,
            Fault::Unsupported => Self::Unsupported,
        }
    }
}

struct Limits {
    output: OutputBudget,
    // Packed bytes.
    input: u64,
}

impl Limits {
    fn for_input(len: usize) -> Self {
        Self {
            output: OutputBudget::for_input(len, OUTPUT_RATIO),
            input: (len as u64).saturating_mul(INPUT_RATIO).max(INPUT_FLOOR),
        }
    }

    fn for_lookup(work: u64) -> Self {
        Self {
            output: OutputBudget::for_input(usize::try_from(work).unwrap_or(usize::MAX), 1),
            input: work,
        }
    }

    fn charge(&mut self, bytes: usize) -> core::result::Result<(), Reason> {
        self.output
            .charge(bytes, "")
            .map_err(|_| Reason::OverBudget)
    }

    fn total(&self) -> u64 {
        self.output.remaining().saturating_add(self.input)
    }
}

enum Located<'a> {
    Script {
        program: &'a [u8],
        installer: Installer,
    },
    Msi(&'a [u8]),
}

fn locate<'a>(data: &'a [u8], work: &mut Work) -> Option<Located<'a>> {
    let program = Program::read(data)?;
    if let Some(installer) = Installer::read(data, &program, work) {
        return Some(Located::Script {
            program: data,
            installer,
        });
    }
    let Program::Pe(pe) = program else {
        return None;
    };
    if let Some(database) = pe.wrapped_msi() {
        return Some(Located::Msi(database));
    }
    // A signed program holds the actual one as a resource.
    pe.embedded().into_iter().find_map(|inner| {
        let program = Program::read(inner)?;
        Some(Located::Script {
            program: inner,
            installer: Installer::read(inner, &program, work)?,
        })
    })
}

/// Check if data is a Wise installer.
#[must_use]
pub fn is_wise_installer(data: &[u8]) -> bool {
    locate(data, &mut Work::new()).is_some()
}

/// Position of the file `name` in a set that another file, which `has_file`
/// finds, is read through; `None` for a file to be opened on its own.
#[must_use]
pub fn volume_position(name: &str, _data: &[u8], has_file: &dyn Fn(&str) -> bool) -> Option<usize> {
    let (stem, extension) = name.rsplit_once('.')?;
    let [b'W' | b'w', digits @ ..] = extension.as_bytes() else {
        return None;
    };
    let [tens @ b'0'..=b'9', ones @ b'0'..=b'9'] = *digits else {
        return None;
    };
    let number = usize::from(tens - b'0') * 10 + usize::from(ones - b'0');
    let is_part = number >= 2
        && ["EXE", "exe"]
            .iter()
            .any(|extension| has_file(&format!("{stem}.{extension}")));
    is_part.then_some(number - 1)
}

// The later parts of the installer `name`, each asked for in the case of its
// extension first.
fn part_after(
    name: &str,
    number: usize,
    sibling: &dyn Fn(&str) -> Option<Vec<u8>>,
) -> Option<(String, Vec<u8>)> {
    let (stem, extension) = name.rsplit_once('.').unwrap_or((name, "EXE"));
    let letters = if extension.bytes().any(|byte| byte.is_ascii_lowercase()) {
        ['w', 'W']
    } else {
        ['W', 'w']
    };
    letters.into_iter().find_map(|letter| {
        let name = format!("{stem}.{letter}{number:02}");
        let data = sibling(&name)?;
        Some((name, data))
    })
}

struct File {
    path: String,
    // In the data area.
    start: u32,
    end: u32,
    size: u32,
    // 0 if not known.
    crc: u32,
    modified: Option<Timestamp>,
    is_patch: bool,
    // The data may be on a web server instead.
    may_be_remote: bool,
}

// Where the first file with some name is.
struct Named {
    file: usize,
    // No other file has the same name.
    alone: bool,
}

struct Contents<'a> {
    data: Cow<'a, [u8]>,
    method: &'static str,
    // The data is a patch, not the file itself.
    is_patch: bool,
}

/// Read-only Wise Installer.
///
/// Files are unpacked while the installer is visited, or again when one is
/// looked up, and are not kept.
pub struct WiseContainer {
    prefix: String,
    consumed: Vec<String>,
    // The data area as far as files use and the input has it.
    data: Vec<u8>,
    // Length of the data area by the script.
    extent: u64,
    packing: Packing,
    files: Vec<File>,
    // By lower-case path.
    names: FastMap<String, Named>,
    // What is wrong with the installer as a whole.
    damage: Vec<String>,
    lookup_work: AtomicUsize,
    // Outcome of the latest visit, by `Reason`: the number of files left out
    // and the first of them.
    skipped: [AtomicUsize; Reason::ALL.len()],
    first_skipped: [AtomicUsize; Reason::ALL.len()],
}

impl WiseContainer {
    /// Open `data`, a file called `name`. `sibling` is asked for other files
    /// by name, in the same directory as `name`.
    ///
    /// # Errors
    ///
    /// Fails if `data` is not in this format, or if `depth` is zero.
    pub fn from_bytes_with_siblings(
        data: &[u8],
        prefix: String,
        depth: u32,
        name: &str,
        sibling: &dyn Fn(&str) -> Option<Vec<u8>>,
    ) -> Result<Self> {
        if depth == 0 {
            return Err(Error::MaxDepthExceeded);
        }
        let mut work = Work::new();
        let located =
            locate(data, &mut work).ok_or_else(|| Error::invalid_format("Not a Wise installer"))?;
        let mut container = Self {
            prefix,
            consumed: Vec::new(),
            data: Vec::new(),
            extent: 0,
            packing: Packing::Stored,
            files: Vec::new(),
            names: FastMap::default(),
            damage: Vec::new(),
            lookup_work: AtomicUsize::new(0),
            skipped: Default::default(),
            first_skipped: Default::default(),
        };
        match located {
            Located::Msi(database) => container.add_database(database, name)?,
            Located::Script { program, installer } => {
                let base = installer.base(program, &mut Work::new());
                let end = data_end(&installer, base);
                // A program inside another has no further parts.
                if end > program.len() as u64 && program.len() == data.len() {
                    container.join(data, (installer, base), name, sibling)?;
                } else {
                    container.add_installer(installer, base, Cow::Borrowed(program))?;
                }
            }
        }
        container.names = container.index_names();
        let work = (container.data.len() as u64)
            .saturating_mul(LOOKUP_RATIO)
            .max(LOOKUP_FLOOR);
        container.lookup_work =
            AtomicUsize::new(usize::try_from(work / LOOKUP_UNIT).unwrap_or(usize::MAX));
        Ok(container)
    }

    fn add_database(&mut self, database: &[u8], name: &str) -> Result<()> {
        let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
        let size = u32::try_from(database.len())
            .map_err(|_| Error::invalid_format("Wise installer: database too large"))?;
        self.data = copy_of(database).map_err(|_| no_memory())?;
        self.extent = u64::from(size);
        self.files.push(File {
            path: clean_path(&format!("{stem}.msi")),
            start: 0,
            end: size,
            size,
            crc: 0,
            modified: None,
            is_patch: false,
            may_be_remote: false,
        });
        Ok(())
    }

    // Opens the installer whose first part is `data`.
    fn join(
        &mut self,
        data: &[u8],
        first: (Installer, usize),
        name: &str,
        sibling: &dyn Fn(&str) -> Option<Vec<u8>>,
    ) -> Result<()> {
        let (mut installer, mut base) = first;
        let mut joined = Cow::Borrowed(data);
        let mut number = 2;
        for _ in 0..MAX_ROUNDS {
            let before = joined.len();
            while data_end(&installer, base) > joined.len() as u64 && number <= MAX_PARTS {
                let Some((name, part)) = part_after(name, number, sibling) else {
                    break;
                };
                let joined = joined.to_mut();
                joined
                    .try_reserve_exact(part.len())
                    .map_err(|_| no_memory())?;
                joined.extend_from_slice(&part);
                self.consumed.push(name);
                number += 1;
            }
            if joined.len() == before {
                break;
            }
            // The members of the installer itself may cross the border too,
            // and are then only found now.
            let again = Program::read(&joined)
                .and_then(|program| Installer::read(&joined, &program, &mut Work::new()));
            let Some(again) = again else {
                break;
            };
            base = again.base(&joined, &mut Work::new());
            installer = again;
        }
        if data_end(&installer, base) > joined.len() as u64 {
            self.damage.push(format!(
                "part {number} of the installer is missing, or the file is truncated"
            ));
        }
        self.add_installer(installer, base, joined)
    }

    fn add_installer(
        &mut self,
        installer: Installer,
        base: usize,
        program: Cow<'_, [u8]>,
    ) -> Result<()> {
        self.packing = installer.packing;
        self.extent = u64::from(installer.total);
        let Some(script) = installer.script else {
            self.data = part_from(program, base, usize::MAX)?;
            self.number_members();
            return Ok(());
        };
        self.extent = u64::from(script.extent.unwrap_or(u32::MAX));
        if !script.complete {
            self.damage
                .push("the script does not agree with the data of the installer".into());
        }

        let mut used = 0;
        let mut known = FastMap::<(String, u32, u32), ()>::default();
        for file in &script.files {
            let path = clean_path(&decode_name(script.path(file)));
            if known
                .insert((path.clone(), file.start, file.end), ())
                .is_some()
            {
                continue;
            }
            if u64::from(file.end) <= self.extent {
                used = used.max(file.end);
            }
            self.files.push(File {
                path,
                start: file.start,
                end: file.end,
                size: file.size,
                crc: if self.packing == Packing::Deflate {
                    file.crc
                } else {
                    0
                },
                modified: Timestamp::from_dos(file.date, file.time),
                is_patch: file.is_patch,
                may_be_remote: script.may_be_remote(file),
            });
        }
        self.data = part_from(program, base, usize::try_from(used).unwrap_or(usize::MAX))?;
        Ok(())
    }

    // Lists the members by position, for want of a script that says more.
    fn number_members(&mut self) {
        self.damage
            .push("the script cannot be read, so files are numbered and may include parts of the installer".into());
        let mut limits = Limits::for_input(self.data.len());
        let mut at = 0;
        while self.files.len() < MAX_UNNAMED {
            let rest = &self.data[at..];
            let limit = usize::try_from(limits.output.remaining()).unwrap_or(usize::MAX);
            let limit = limit.min(max_decompressed_size());
            let Some((len, size)) = measure(rest, self.packing, limit) else {
                break;
            };
            let ends = at
                .checked_add(len)
                .and_then(|end| Some((u32::try_from(at).ok()?, u32::try_from(end).ok()?)));
            let (Some((start, end)), Ok(size)) = (ends, u32::try_from(size)) else {
                break;
            };
            if limits.charge(size as usize).is_err() {
                break;
            }
            self.files.push(File {
                path: format!("unnamed-{:05}", self.files.len() + 1),
                start,
                end,
                size,
                crc: 0,
                modified: None,
                is_patch: false,
                may_be_remote: false,
            });
            at += len;
        }
        // Files on other media count towards the total as well.
        if (at as u64) < self.extent {
            self.damage.push(format!(
                "nothing can be read after position {at} of the data"
            ));
        }
        self.extent = at as u64;
    }

    fn index_names(&self) -> FastMap<String, Named> {
        let mut names = FastMap::<String, Named>::default();
        let mut add = |path: String, file: usize| {
            names
                .entry(path)
                .and_modify(|named| named.alone = false)
                .or_insert(Named { file, alone: true });
        };
        let present = || {
            let files = self.files.iter().enumerate();
            files.filter(|(_, file)| self.stored(file).is_ok())
        };
        for (index, file) in present().filter(|(_, file)| !file.is_patch) {
            add(file.path.to_lowercase(), index);
        }
        // Which of its two names a patch has is known once it is unpacked.
        for (index, file) in present().filter(|(_, file)| file.is_patch) {
            let path = file.path.to_lowercase();
            add(format!("{path}{PATCH_SUFFIX}"), index);
            add(path, index);
        }
        names
    }

    fn find(&self, path: &str) -> Option<&Named> {
        self.names.get(&path.to_lowercase())
    }

    fn stored(&self, file: &File) -> core::result::Result<&[u8], Reason> {
        let missing = if file.may_be_remote {
            Reason::Remote
        } else {
            Reason::Damaged
        };
        if u64::from(file.end) > self.extent || file.start > file.end {
            return Err(missing);
        }
        let range = usize::try_from(file.start)
            .ok()
            .zip(usize::try_from(file.end).ok());
        range
            .and_then(|(start, end)| self.data.get(start..end))
            .ok_or(Reason::MissingPart)
    }

    fn read(&self, file: &File, limits: &mut Limits) -> core::result::Result<Contents<'_>, Reason> {
        self.read_stored(self.stored(file)?, file, limits)
            .map_err(|reason| match reason {
                Reason::Damaged | Reason::Checksum if file.may_be_remote => Reason::Remote,
                reason => reason,
            })
    }

    fn read_stored<'a>(
        &self,
        stored: &'a [u8],
        file: &File,
        limits: &mut Limits,
    ) -> core::result::Result<Contents<'a>, Reason> {
        let size = usize::try_from(file.size).map_err(|_| Reason::TooLarge)?;
        limits.input = limits
            .input
            .checked_sub(stored.len() as u64)
            .ok_or(Reason::OverBudget)?;
        if self.packing == Packing::Stored || (stored.is_empty() && size == 0) {
            limits.charge(stored.len())?;
            return Ok(Contents {
                data: Cow::Borrowed(stored),
                method: "stored",
                is_patch: false,
            });
        }

        let possible = stored.len().saturating_mul(MAX_RATIO);
        if !file.is_patch && size > possible {
            return Err(Reason::Damaged);
        }
        let allowed = usize::try_from(limits.output.remaining())
            .unwrap_or(usize::MAX)
            .min(max_decompressed_size());
        // The size of a patch is not known.
        let wanted = if file.is_patch { possible } else { size };
        let limit = wanted.min(allowed);
        if limit < size && !file.is_patch {
            return Err(Reason::OverBudget);
        }
        let mut produced = 0;
        let result = unpack(stored, self.packing, limit, &mut produced);
        limits.charge(produced.min(limit))?;
        let unpacked = match result {
            Ok(unpacked) => unpacked,
            Err(fault) => {
                return Err(if fault == Fault::TooLong && limit < wanted {
                    Reason::OverBudget
                } else {
                    fault.into()
                });
            }
        };
        if file.crc != 0 && file.crc != unpacked.crc {
            return Err(Reason::Checksum);
        }
        let mut contents = Contents {
            data: Cow::Owned(unpacked.data),
            method: unpacked.method,
            is_patch: file.is_patch,
        };
        if file.is_patch {
            if let Some(whole) = whole_file(&contents.data, size) {
                contents.data = Cow::Owned(copy_of(whole).map_err(|_| Reason::TooLarge)?);
                contents.is_patch = false;
            }
        } else if contents.data.len() != size {
            return Err(Reason::Damaged);
        }
        Ok(contents)
    }

    fn visit_files(
        &self,
        note: &mut dyn FnMut(usize, Reason),
        visitor: &mut dyn FnMut(&Entry<'_>) -> Result<bool>,
    ) -> Result<()> {
        let mut limits = Limits::for_input(self.data.len());
        for (index, file) in self.files.iter().enumerate() {
            let contents = match self.read(file, &mut limits) {
                Ok(contents) => contents,
                Err(reason) => {
                    note(index, reason);
                    continue;
                }
            };
            let suffix = if contents.is_patch { PATCH_SUFFIX } else { "" };
            let path = format!("{}/{}{suffix}", self.prefix, file.path);
            let metadata = Metadata::new()
                .with_compression_method(contents.method)
                .with_modified(file.modified);
            let entry = Entry::new(&path, &self.prefix, &contents.data).with_metadata(&metadata);
            if !visitor(&entry)? {
                break;
            }
        }
        Ok(())
    }

    // Names, as passed to `sibling`, of the files that were used.
    pub(crate) fn consumed_siblings(&self) -> &[String] {
        &self.consumed
    }
}

fn no_memory() -> Error {
    Error::decompression("Wise installer: cannot allocate a copy")
}

// Where the data area ends by the script.
fn data_end(installer: &Installer, base: usize) -> u64 {
    let extent = match &installer.script {
        Some(script) => script.extent.unwrap_or(0),
        None => installer.total,
    };
    (base as u64).saturating_add(u64::from(extent))
}

fn part_from(data: Cow<'_, [u8]>, start: usize, len: usize) -> Result<Vec<u8>> {
    let end = start.saturating_add(len).min(data.len());
    match data {
        Cow::Owned(mut data) => {
            data.truncate(end);
            data.drain(..start.min(end));
            Ok(data)
        }
        Cow::Borrowed(data) => {
            copy_of(data.get(start..end).unwrap_or_default()).map_err(|_| no_memory())
        }
    }
}

// The new file of `size` bytes, if the patch holds it as it is.
fn whole_file(patch: &[u8], size: usize) -> Option<&[u8]> {
    let file = slice(patch, PATCH_HEADER, size)?;
    let is_whole = patch[0] == 1
        && patch.len() == PATCH_HEADER + size
        && le32_size(patch, 9)? == size
        && le32(patch, 13)? == 0
        && le32(patch, 5)? == crc32(file);
    is_whole.then_some(file)
}

impl Container for WiseContainer {
    fn prefix(&self) -> &str {
        &self.prefix
    }

    fn visit(&self, visitor: &mut dyn FnMut(&Entry<'_>) -> Result<bool>) -> Result<()> {
        let mut skipped = [(0usize, 0usize); Reason::ALL.len()];
        let result = self.visit_files(
            &mut |index, reason| {
                let (count, first) = &mut skipped[reason as usize];
                if *count == 0 {
                    *first = index;
                }
                *count += 1;
            },
            visitor,
        );
        for (index, (count, first)) in skipped.into_iter().enumerate() {
            self.first_skipped[index].store(first, Ordering::Relaxed);
            self.skipped[index].store(count, Ordering::Release);
        }
        result
    }

    // Damage to files is only known once they have been visited.
    fn skipped_entries(&self) -> Option<String> {
        let mut parts = self.damage.clone();
        for reason in Reason::ALL {
            let count = self.skipped[reason as usize].load(Ordering::Acquire);
            let first = self.first_skipped[reason as usize].load(Ordering::Relaxed);
            let Some(file) = self.files.get(first).filter(|_| count > 0) else {
                continue;
            };
            let more = match count - 1 {
                0 => String::new(),
                others => format!(" (and {others} more)"),
            };
            parts.push(format!("'{}' {}{more}", file.path, reason.text()));
        }
        (!parts.is_empty()).then(|| format!("Wise installer: {}", parts.join("; ")))
    }

    fn info(&self) -> ContainerInfo {
        ContainerInfo {
            path: self.prefix.clone(),
            format: ContainerFormat::Wise,
            entry_count: Some(self.files.len()),
        }
    }

    fn read_file(&self, path: &str) -> Option<Cow<'_, [u8]>> {
        let file = &self.files[self.find(path)?.file];
        let work = self.lookup_work.load(Ordering::Relaxed);
        let mut limits = Limits::for_lookup((work as u64).saturating_mul(LOOKUP_UNIT));
        let before = limits.total();
        let contents = self.read(file, &mut limits);
        let spent = (before - limits.total()).div_ceil(LOOKUP_UNIT);
        // An update lost to another thread only makes the bound looser.
        self.lookup_work.store(
            work.saturating_sub(usize::try_from(spent).unwrap_or(usize::MAX)),
            Ordering::Relaxed,
        );
        let contents = contents.ok()?;
        let asked_for_patch = path.to_lowercase() != file.path.to_lowercase();
        (contents.is_patch == asked_for_patch).then_some(contents.data)
    }

    fn has_file(&self, path: &str) -> bool {
        match self.find(path) {
            Some(named) if self.files[named.file].is_patch => self.read_file(path).is_some(),
            named => named.is_some(),
        }
    }

    fn read_cue_file(&self, sheet: &str, name: &str, limit: u64) -> Option<Cow<'_, [u8]>> {
        let path = match sheet.rsplit_once('/') {
            Some((directory, _)) => format!("{directory}/{name}"),
            None => name.into(),
        };
        let file = &self.files[self.find(&path)?.file];
        if u64::from(file.size) > limit {
            return None;
        }
        self.read_file(&path)
    }

    // The key the names are found by.
    fn sibling_key(&self, path: &str) -> String {
        path.to_lowercase()
    }

    // Files are not kept, so a name must lead back to the entry it is of.
    fn replay_matches(&self, path: &str, _data: &[u8]) -> bool {
        self.find(path).is_some_and(|named| named.alone)
    }
}

#[cfg(test)]
mod tests;
