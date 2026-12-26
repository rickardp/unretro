//! `InstallShield` cabinet (`ISc(`) reader.
//!
//! Written from the format description in `docs/installshield/cabinet.md`.

mod data;
mod header;
mod md5;

use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use crate::compat::{Cow, FastMap, String, Vec, format, vec};
use crate::error::{Error, Result};
use crate::{Container, ContainerFormat, ContainerInfo, Entry, Metadata, Timestamp};

use data::{FLAG_COMPRESSED, Problem, Volume, Work, find_volume, read_member};
use header::{CommonHeader, Directory, Member, Notes, VolumeHeader, read_directory};

// Input and output processed per byte of the set, over a whole visit. Members
// are decoded one at a time, so this bounds time rather than memory.
const WORK_RATIO: u64 = 2048;
const WORK_FLOOR: u64 = 16 * 1024 * 1024;

const MAX_VOLUME: u32 = 65_535;
// Volumes looked for past a missing one.
const MAX_GAP: u32 = 8;
// Missing volumes named by file records that are looked for.
const MAX_MISSING: usize = 64;

/// Check if data is an `InstallShield` cabinet or cabinet header.
#[must_use]
pub fn is_installshield_cabinet(data: &[u8]) -> bool {
    CommonHeader::read(data).is_some()
}

// `name` without its extension, and that extension.
fn split_name(name: &str) -> (&str, &str) {
    name.rsplit_once('.').unwrap_or((name, ""))
}

// Names that a file of the set may have. Sets come from media without case,
// but may lie on a file system with it.
fn spellings(stem: &str, number: u32, extension: &str, like: &str) -> Vec<String> {
    let lower = format!("{stem}{number}.{extension}");
    let upper = format!("{stem}{number}.{}", extension.to_ascii_uppercase());
    let mut names = if like.bytes().any(|byte| byte.is_ascii_uppercase()) {
        vec![upper, lower]
    } else {
        vec![lower, upper]
    };
    for other in [names[0].to_lowercase(), names[0].to_uppercase()] {
        if !names.contains(&other) {
            names.push(other);
        }
    }
    names
}

// Every way to read the end of `base` as a volume number.
fn volume_numbers(base: &str) -> impl Iterator<Item = (&str, u32)> {
    let digits = base.len() - base.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    (1..=digits.min(5)).filter_map(|len| {
        let (stem, number) = base.split_at(base.len() - len);
        let number = Some(number).filter(|number| !number.starts_with('0'))?;
        Some((stem, number.parse().ok()?))
    })
}

/// Position of the file `name` in a set that another file, which `has_file`
/// finds, is read through; `None` for a file to be opened on its own.
#[must_use]
pub fn volume_position(name: &str, data: &[u8], has_file: &dyn Fn(&str) -> bool) -> Option<usize> {
    let header = CommonHeader::read(data)?;
    let (base, extension) = split_name(name);
    if !extension.eq_ignore_ascii_case("cab") {
        return None;
    }
    let exists = |stem: &str, kind: &str| {
        spellings(stem, 1, kind, extension)
            .iter()
            .any(|name| has_file(name))
    };
    volume_numbers(base)
        .find(|&(stem, number)| {
            if number == 1 {
                exists(stem, "hdr")
            } else {
                !header.has_descriptor && (exists(stem, "hdr") || exists(stem, "cab"))
            }
        })
        .and_then(|(_, number)| usize::try_from(number).ok())
}

fn copy_of(data: &[u8]) -> Result<Vec<u8>> {
    let mut copy = Vec::new();
    copy.try_reserve_exact(data.len()).map_err(|_| {
        Error::decompression("InstallShield: cannot allocate a copy of the cabinet")
    })?;
    copy.extend_from_slice(data);
    Ok(copy)
}

// Why a file without a descriptor cannot be opened alone.
fn needs_header(base: &str) -> Error {
    let stem = volume_numbers(base).last().map_or("", |(stem, _)| stem);
    Error::invalid_format(format!(
        "InstallShield volume without a file list; '{stem}1.hdr' or '{stem}1.cab' is needed"
    ))
}

struct VolumeSet<'a> {
    // The part of the names ahead of the number; `None` if `name` has none.
    stem: Option<&'a str>,
    extension: &'a str,
    sibling: &'a dyn Fn(&str) -> Option<Vec<u8>>,
    version: u32,
    major: u32,
    volumes: Vec<Volume>,
    consumed: Vec<String>,
    notes: Notes,
}

impl VolumeSet<'_> {
    fn add(&mut self, number: u32, data: Vec<u8>) -> bool {
        let Some(header) = VolumeHeader::read(&data, self.major) else {
            self.notes
                .add(|| format!("volume {number} of the set is damaged"));
            return false;
        };
        if CommonHeader::read(&data).is_some_and(|common| common.version != self.version) {
            self.notes
                .add(|| format!("volume {number} is of another version than the header"));
        }
        let at = self
            .volumes
            .partition_point(|volume| volume.number < number);
        self.volumes.insert(
            at,
            Volume {
                number,
                header,
                data,
            },
        );
        true
    }

    fn load(&mut self, number: u32) -> bool {
        if find_volume(&self.volumes, number).is_some() {
            return true;
        }
        let Some(stem) = self.stem else {
            return false;
        };
        for name in spellings(stem, number, "cab", self.extension) {
            let Some(data) = (self.sibling)(&name) else {
                continue;
            };
            // A later number with a file list belongs to another set, such as
            // `data11.cab` of the stem `data1`.
            let own = CommonHeader::read(&data)
                .is_none_or(|common| number == 1 || !common.has_descriptor);
            if own && self.add(number, data) {
                self.consumed.push(name);
                return true;
            }
            return false;
        }
        false
    }

    fn load_all(&mut self, members: &[Member]) {
        let mut missed = 0;
        for number in 1..=MAX_VOLUME {
            missed = if self.load(number) { 0 } else { missed + 1 };
            if missed == MAX_GAP {
                break;
            }
        }

        let mut wanted: Vec<u32> = members
            .iter()
            .filter_map(|member| member.content)
            .filter(|content| content.size > 0)
            .filter_map(|content| content.volume.map(u32::from))
            .collect();
        wanted.sort_unstable();
        wanted.dedup();
        let mut missing = 0;
        for number in wanted {
            if missing == MAX_MISSING {
                break;
            }
            if number == 0 || !self.load(number) {
                missing += 1;
                self.notes
                    .add(|| format!("volume {number} of the set is not available"));
                continue;
            }
            let mut next = number + 1;
            while next <= MAX_VOLUME && self.load(next) {
                next += 1;
            }
        }
    }
}

/// Read-only `InstallShield` cabinet set.
///
/// Sets can expand to far more than fits in memory, so members are decoded
/// while the set is visited and not kept.
pub struct InstallShieldCabContainer {
    prefix: String,
    members: Vec<Member>,
    // By lower-case path: the first member with it, and whether it is alone.
    names: FastMap<String, (usize, bool)>,
    volumes: Vec<Volume>,
    consumed: Vec<String>,
    // What is wrong with the set as such, if anything.
    damage: Option<String>,
    work: u64,
    // What is left for reads by name, in KiB.
    read_work: AtomicUsize,
    // Outcome of the latest visit: members left out, and whose reason to give.
    skipped: AtomicUsize,
    first_skipped: AtomicUsize,
    first_problem: AtomicUsize,
    visited: AtomicBool,
}

impl InstallShieldCabContainer {
    /// Open the archive in `data`, which is called `name`. `sibling` is asked
    /// for the other files of the set by name, in the same directory as `name`.
    ///
    /// # Errors
    ///
    /// Fails if `data` is not an `InstallShield` cabinet or cabinet header, if
    /// the file list of the set is missing or damaged, or if `depth` is zero.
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
        let own = CommonHeader::read(data)
            .ok_or_else(|| Error::invalid_format("Not an InstallShield cabinet"))?;
        let (base, extension) = split_name(name);
        let is_header_file = extension.eq_ignore_ascii_case("hdr");
        let stem = base.strip_suffix('1');

        // A header file wins over a file list inside volume 1.
        let mut opened = None;
        if let Some(stem) = stem.filter(|_| !is_header_file) {
            opened = spellings(stem, 1, "hdr", extension)
                .into_iter()
                .find_map(|name| Some((sibling(&name)?, name)))
                .and_then(|(header, name)| {
                    let common = CommonHeader::read(&header).filter(|h| h.has_descriptor)?;
                    Some((common, read_directory(&header), vec![name]))
                });
        }
        if own.has_descriptor && !matches!(opened, Some((_, Ok(_), _))) {
            opened = Some((own, read_directory(data), Vec::new()));
        }
        let (common, directory, consumed) = opened.ok_or_else(|| needs_header(base))?;
        let Directory {
            members,
            external,
            notes,
        } = directory
            .map_err(|why| Error::invalid_format(format!("InstallShield cabinet: {why}")))?;

        let mut set = VolumeSet {
            stem,
            extension,
            sibling,
            version: common.version,
            major: common.major,
            volumes: Vec::new(),
            consumed,
            notes,
        };
        if !is_header_file {
            set.add(1, copy_of(data)?);
        }
        set.load_all(&members);
        if members.is_empty() && external > 0 {
            set.notes
                .add(|| format!("all {external} files lie beside the cabinet, not in it"));
        }

        let mut names = FastMap::default();
        for (index, member) in members.iter().enumerate() {
            names
                .entry(member.path.to_lowercase())
                .and_modify(|(_, alone)| *alone = false)
                .or_insert((index, true));
        }
        let work = set
            .volumes
            .iter()
            .fold(data.len() as u64, |sum, volume| {
                sum.saturating_add(volume.data.len() as u64)
            })
            .saturating_mul(WORK_RATIO)
            .max(WORK_FLOOR);
        Ok(Self {
            prefix,
            members,
            names,
            volumes: set.volumes,
            consumed: set.consumed,
            damage: set.notes.message(),
            work,
            read_work: AtomicUsize::new(usize::try_from(work / 1024).unwrap_or(usize::MAX)),
            skipped: AtomicUsize::new(0),
            first_skipped: AtomicUsize::new(0),
            first_problem: AtomicUsize::new(0),
            visited: AtomicBool::new(false),
        })
    }

    // Names, as passed to `sibling`, of the files that were used.
    pub(crate) fn consumed_siblings(&self) -> &[String] {
        &self.consumed
    }

    fn read(
        &self,
        member: &Member,
        work: &mut Work,
    ) -> core::result::Result<Cow<'_, [u8]>, Problem> {
        let content = member.content.as_ref().ok_or(Problem::BadLink)?;
        read_member(&self.volumes, content, work)
    }

    fn find(&self, path: &str) -> Option<(usize, bool)> {
        self.names.get(&path.to_lowercase()).copied()
    }

    fn visit_members(
        &self,
        note: &mut dyn FnMut(usize, Problem),
        visitor: &mut dyn FnMut(&Entry<'_>) -> Result<bool>,
    ) -> Result<()> {
        let mut work = Work(self.work);
        for (index, member) in self.members.iter().enumerate() {
            let data = match self.read(member, &mut work) {
                Ok(data) => data,
                Err(problem) => {
                    note(index, problem);
                    continue;
                }
            };
            let compressed = member
                .content
                .is_some_and(|content| content.flags & FLAG_COMPRESSED != 0);
            let metadata = Metadata::new()
                .with_compression_method(if compressed { "deflate" } else { "stored" })
                .with_modified(Timestamp::from_dos(member.date, member.time));
            let path = format!("{}/{}", self.prefix, member.path);
            let entry = Entry::new(&path, &self.prefix, &data).with_metadata(&metadata);
            if !visitor(&entry)? {
                return Ok(());
            }
        }
        Ok(())
    }
}

impl Container for InstallShieldCabContainer {
    fn prefix(&self) -> &str {
        &self.prefix
    }

    fn visit(&self, visitor: &mut dyn FnMut(&Entry<'_>) -> Result<bool>) -> Result<()> {
        let mut skipped = 0;
        let mut first = (0, 0);
        let result = self.visit_members(
            &mut |index, problem| {
                if skipped == 0 {
                    first = (index, problem as usize);
                }
                skipped += 1;
            },
            visitor,
        );
        self.skipped.store(skipped, Ordering::Relaxed);
        self.first_skipped.store(first.0, Ordering::Relaxed);
        self.first_problem.store(first.1, Ordering::Relaxed);
        self.visited.store(true, Ordering::Release);
        result
    }

    // Damage to members is only known once they have been visited.
    fn skipped_entries(&self) -> Option<String> {
        let mut message = self.damage.clone();
        if self.visited.load(Ordering::Acquire) {
            let skipped = self.skipped.load(Ordering::Relaxed);
            let first = self
                .members
                .get(self.first_skipped.load(Ordering::Relaxed))
                .zip(Problem::ALL.get(self.first_problem.load(Ordering::Relaxed)));
            if let Some((member, problem)) = first.filter(|_| skipped > 0) {
                let more = match skipped - 1 {
                    0 => String::new(),
                    others => format!(" (and {others} more)"),
                };
                let text = format!("'{}' {}{more}", member.path, problem.text());
                message = Some(match message {
                    Some(damage) => format!("{damage}; {text}"),
                    None => text,
                });
            }
        }
        message
    }

    fn info(&self) -> ContainerInfo {
        ContainerInfo {
            path: self.prefix.clone(),
            format: ContainerFormat::InstallShieldCab,
            entry_count: Some(self.members.len()),
        }
    }

    fn read_file(&self, path: &str) -> Option<Cow<'_, [u8]>> {
        let (index, _) = self.find(path)?;
        let before = self.read_work.load(Ordering::Relaxed);
        let budget = (before as u64).saturating_mul(1024);
        let mut work = Work(budget);
        let data = self.read(self.members.get(index)?, &mut work).ok();
        let spent = usize::try_from((budget - work.0).div_ceil(1024)).unwrap_or(usize::MAX);
        // An update lost to another thread only makes the bound looser.
        self.read_work
            .store(before.saturating_sub(spent), Ordering::Relaxed);
        data
    }

    fn has_file(&self, path: &str) -> bool {
        self.find(path).is_some()
    }

    fn read_cue_file(&self, sheet: &str, name: &str, limit: u64) -> Option<Cow<'_, [u8]>> {
        let path = match sheet.rsplit_once('/') {
            Some((directory, _)) => format!("{directory}/{name}"),
            None => String::from(name),
        };
        let (index, _) = self.find(&path)?;
        let size = self.members.get(index)?.content?.size;
        if size > limit {
            return None;
        }
        self.read_file(&path)
    }

    // Members are not kept, so a name must lead back to the entry it is of.
    fn replay_matches(&self, path: &str, _data: &[u8]) -> bool {
        self.find(path).is_some_and(|(_, alone)| alone)
    }
}

#[cfg(test)]
mod tests;
