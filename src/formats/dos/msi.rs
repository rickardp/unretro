//! Windows Installer package (`.msi`, `.msm`) reader.
//!
//! Written from the format description in `docs/msi/`.

mod codepage;
mod compound;
mod database;
mod layout;
mod problems;

use core::cell::{Cell, RefCell};
use core::sync::atomic::{AtomicBool, Ordering};

use crate::compat::{Cow, FastMap, String, ToString, Vec, format, vec};
use crate::error::{Error, Result};
use crate::formats::common::md5::md5;
use crate::formats::dos::cab::{self, CabContainer};
use crate::formats::dos::listing::clean_path;
use crate::limits::OutputBudget;
use crate::{Container, ContainerFormat, ContainerInfo, Entry, Metadata};

use compound::{ClassId, Compound};
use database::{Schema, Texts};
use layout::{File, Media, Source, Tables, media_of};
use problems::{Problems, Tally};

const CLASS_TAIL: [u8; 14] = [0x0C, 0, 0, 0, 0, 0, 0xC0, 0, 0, 0, 0, 0, 0, 0x46];
const PACKAGE: u8 = 0x84;
// Of the first development kits; stream names are plain.
const BETA_PACKAGE: u8 = 0x80;

const SYSTEM_TABLES: [&str; 4] = ["_StringPool", "_StringData", "_Tables", "_Columns"];
// Of 31 characters, as streams can have.
const MAX_TABLE_NAME: usize = 4 * 31;
const MODULE_CABINET: &str = "MergeModule.CABinet";
const PACKAGE_FOLDER: &str = "_Package";
const CABINET_FOLDER: &str = "_Package/Cabinet/";

// Streams do not overlap in a sound file, but can be read twice.
const STREAM_RATIO: u64 = 4;
// Bytes of files that lie beside the package, as they are held in memory.
const MAX_LOOSE: u64 = 64 * 1024 * 1024;
const MAX_LOOSE_LOOKUPS: usize = 1 << 14;

// Bytes handed out in one visit, per byte of all cabinets and at least.
const VISIT_RATIO: u64 = 1024;
const VISIT_FLOOR: u64 = 16 * 1024 * 1024;
// Every cabinet may cause `VISIT_FLOOR` of work, so small packages have few.
const MIN_CABINETS: usize = 256;

const LIMIT: &str = "streams beyond the size limit";

fn class_of_package(class: ClassId) -> Option<u8> {
    (class[1] == 0x10 && class[2..] == CLASS_TAIL && matches!(class[0], PACKAGE | BETA_PACKAGE))
        .then_some(class[0])
}

struct Package<'a> {
    file: Compound<'a>,
    // By name, tables and others apart.
    tables: FastMap<String, usize>,
    others: FastMap<String, usize>,
    storages: Vec<ClassId>,
    damaged: bool,
}

impl<'a> Package<'a> {
    fn open(data: &'a [u8]) -> Option<Self> {
        let class = class_of_package(compound::root_class(data)?)?;
        let file = Compound::open(data)?;
        let children = file.children();
        let mut package = Self {
            file,
            tables: FastMap::default(),
            others: FastMap::default(),
            storages: children.storages,
            damaged: children.damaged,
        };
        for number in children.streams {
            let (name, is_table) = package.file.name_of(number);
            let is_table = is_table || (class == BETA_PACKAGE && is_system_table(&name));
            let names = if is_table {
                &mut package.tables
            } else {
                &mut package.others
            };
            names.entry(name).or_insert(number);
        }
        let complete = SYSTEM_TABLES
            .iter()
            .all(|&name| package.tables.contains_key(name));
        let pool = *package.tables.get("_StringPool")?;
        (complete && package.file.stream_size(pool) >= 4).then_some(package)
    }

    // Tables of a beta database are only known by the list of them.
    fn claim_tables(&mut self, texts: &Texts<'_>, list: &[u8], width: usize) {
        for reference in list.chunks_exact(width) {
            let number = reference
                .iter()
                .rev()
                .fold(0, |value, &byte| (value << 8) | usize::from(byte));
            let name = texts.get(number);
            // References are short, so a long text would multiply the work.
            if name.len() > MAX_TABLE_NAME {
                continue;
            }
            let name = texts.decode(name);
            if let Some(stream) = self.others.remove(&name) {
                self.tables.insert(name, stream);
            }
        }
    }
}

fn is_system_table(name: &str) -> bool {
    SYSTEM_TABLES.contains(&name)
}

// Whether a name from the package can be another file beside `package`.
fn is_other_file(name: &str, package: &str) -> bool {
    !matches!(name, "" | "." | "..")
        && !name.contains(['/', '\\', ':', '\0'])
        && name.to_lowercase() != package.to_lowercase()
}

/// Check if data is in this format.
#[must_use]
pub fn is_msi_package(data: &[u8]) -> bool {
    Package::open(data).is_some()
}

/// Position of the file `name` in a set that another file, which `has_file`
/// finds, is read through; `None` for a file to be opened on its own.
#[must_use]
pub fn volume_position(
    _name: &str,
    _data: &[u8],
    _has_file: &dyn Fn(&str) -> bool,
) -> Option<usize> {
    None
}

struct Cabinet {
    name: String,
    members: CabContainer,
}

// A file that is not in a cabinet.
struct Plain {
    path: String,
    data: Vec<u8>,
}

#[derive(Clone, Copy)]
enum Place {
    Plain(usize),
    // Cabinet and index into the `File` table.
    Member(usize, usize),
}

// Where a file of the `File` table is, and whether nowhere else.
struct Placed {
    cabinet: usize,
    file: usize,
    once: bool,
}

struct Named {
    // `None` if the name does not lead to the right member.
    place: Option<Place>,
    // No other entry has the same name.
    alone: bool,
}

#[derive(Default)]
struct Outcome {
    visited: AtomicBool,
    size: Tally,
    hash: Tally,
    repeated: Tally,
    unlisted: Tally,
    cut_short: AtomicBool,
}

/// Read-only Windows Installer Package.
///
/// Cabinets are held in memory as they are, and decoded while visited.
pub struct MsiContainer {
    prefix: String,
    consumed: Vec<String>,
    files: Vec<File>,
    // Index into `files` by name in the cabinet, exactly and in lower case;
    // `None` where that is ambiguous.
    keys: FastMap<String, usize>,
    folded_keys: FastMap<String, Option<usize>>,
    // Without them, members have no paths.
    has_files: bool,
    cabinets: Vec<Cabinet>,
    plain: Vec<Plain>,
    names: FastMap<String, Named>,
    damage: Vec<String>,
    visit_limit: u64,
    outcome: Outcome,
}

impl MsiContainer {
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
        let package = Package::open(data)
            .ok_or_else(|| Error::invalid_format("Not a Windows Installer package"))?;
        Opening {
            depth,
            name,
            sibling,
            input_len: data.len(),
            problems: Problems::default(),
            budget: RefCell::new(OutputBudget::for_input(data.len(), STREAM_RATIO)),
        }
        .run(package, prefix)
        .ok_or_else(|| Error::invalid_format("Damaged Windows Installer database"))
    }

    // Names, as passed to `sibling`, of the files that were used.
    pub(crate) fn consumed_siblings(&self) -> &[String] {
        &self.consumed
    }

    // Row of the `File` table for a member of a cabinet.
    fn file_of(&self, member: &str) -> Option<usize> {
        self.keys
            .get(member)
            .copied()
            .or_else(|| *self.folded_keys.get(&member.to_lowercase())?)
    }

    fn index_names(&mut self, places: Vec<Placed>) {
        let plain = self.plain.iter().enumerate();
        let plain = plain.map(|(index, plain)| (&plain.path, Some(Place::Plain(index)), true));
        let members = places.into_iter().map(|placed| {
            let Placed {
                cabinet,
                file,
                once,
            } = placed;
            let File { key, path, .. } = &self.files[file];
            // Names in a cabinet are found without regard to case.
            let found = self.cabinets[cabinet].members.replay_matches(key, &[]);
            (path, found.then_some(Place::Member(cabinet, file)), once)
        });
        let mut names = FastMap::<String, Named>::default();
        for (path, place, alone) in members.chain(plain) {
            names
                .entry(path.to_lowercase())
                .and_modify(|named| {
                    named.alone = false;
                    named.place = named.place.or(place);
                })
                .or_insert(Named { place, alone });
        }
        self.names = names;
    }

    // A member that the `File` table does not list, if the path is that of one.
    fn unlisted<'p>(&self, path: &'p str) -> Option<(usize, &'p str)> {
        let member = path
            .get(..CABINET_FOLDER.len())
            .filter(|start| start.eq_ignore_ascii_case(CABINET_FOLDER))
            .map(|_| &path[CABINET_FOLDER.len()..])?;
        if self.file_of(member).is_some() {
            return None;
        }
        let cabinet = self
            .cabinets
            .iter()
            .position(|cabinet| cabinet.members.has_file(member))?;
        Some((cabinet, member))
    }

    fn find(&self, path: &str) -> Option<Place> {
        self.names.get(&path.to_lowercase())?.place
    }

    // Messages of a cabinet, which knows its members by their keys.
    fn with_paths(&self, message: &str) -> String {
        let parts: Vec<_> = message
            .split('\'')
            .enumerate()
            .map(|(index, part)| {
                let file = (index % 2 == 1).then(|| self.keys.get(part)).flatten();
                file.map_or(part, |&file| self.files[file].path.as_str())
            })
            .collect();
        parts.join("'")
    }
}

struct Opening<'o> {
    depth: u32,
    name: &'o str,
    sibling: &'o dyn Fn(&str) -> Option<Vec<u8>>,
    input_len: usize,
    problems: Problems,
    budget: RefCell<OutputBudget>,
}

// A cabinet as named in the package.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Location {
    Stream(usize),
    Beside(String),
}

#[derive(Default)]
struct Cabinets {
    opened: Vec<Cabinet>,
    // Which one was read from where; `None` if that failed.
    places: FastMap<Location, Option<usize>>,
    consumed: Vec<String>,
    // Bytes of those that are separate files.
    outside: usize,
}

impl Opening<'_> {
    fn problem(&self, kind: &'static str, example: &str) {
        let example = || example.to_string();
        self.problems.add(kind, example);
    }

    // What there is of a stream, and whether that is all of it.
    fn read<'a>(&self, file: &Compound<'a>, number: usize) -> Option<(Cow<'a, [u8]>, bool)> {
        let size = file.stream_size(number).min(self.input_len);
        if size as u64 > self.budget.borrow().remaining() {
            self.problem(LIMIT, &file.name_of(number).0);
            return None;
        }
        let stream = file.read_stream(number)?;
        // The stated size may be wrong; what there is fits in it.
        let _ = self.budget.borrow_mut().charge(stream.data.len(), "");
        Some((stream.data, stream.complete))
    }

    fn whole<'a>(&self, file: &Compound<'a>, number: usize) -> Option<Cow<'a, [u8]>> {
        let (data, complete) = self.read(file, number)?;
        complete.then_some(data)
    }

    fn run(self, mut package: Package<'_>, prefix: String) -> Option<MsiContainer> {
        package.file.load_mini_stream()?;
        let texts = {
            let table = |name: &str| self.read(&package.file, *package.tables.get(name)?);
            let (pool, true) = table("_StringPool")? else {
                return None;
            };
            Texts::read(&pool, table("_StringData")?.0, self.input_len)?
        };
        let list = self.whole(&package.file, *package.tables.get("_Tables")?)?;
        package.claim_tables(&texts, &list, texts.width());
        let columns = self.whole(&package.file, *package.tables.get("_Columns")?)?;
        let schema = Schema::read(columns, &texts)?;

        // No stream means no rows.
        let stream = |name: &str| match package.tables.get(name) {
            Some(&number) => self.whole(&package.file, number),
            None => Some(Cow::Borrowed(&[][..])),
        };
        let tables = Tables {
            schema: &schema,
            texts: &texts,
            stream: &stream,
        };
        let media = if schema.declares("Media") {
            tables.media().unwrap_or_else(|| {
                self.problem("unreadable tables", "Media");
                Vec::new()
            })
        } else if package.others.contains_key(MODULE_CABINET) {
            vec![Media::of_module(MODULE_CABINET)]
        } else {
            Vec::new()
        };
        let files = tables.files(&self.problems);
        let has_files = files.is_some();
        let files = files.unwrap_or_default();

        let (cabinets, opened) = self.open_cabinets(&package, &media);
        if !has_files && !cabinets.opened.is_empty() {
            self.problem("unreadable tables", "File, Component or Directory");
        }
        let mut container = MsiContainer {
            prefix,
            consumed: cabinets.consumed,
            files,
            keys: FastMap::default(),
            folded_keys: FastMap::default(),
            has_files,
            visit_limit: (self.input_len as u64)
                .saturating_add(cabinets.outside as u64)
                .saturating_mul(VISIT_RATIO)
                .max(VISIT_FLOOR),
            cabinets: cabinets.opened,
            plain: Vec::new(),
            names: FastMap::default(),
            damage: Vec::new(),
            outcome: Outcome::default(),
        };
        for (index, file) in container.files.iter().enumerate() {
            let same = container.keys.entry(file.key.clone()).or_insert(index);
            if *same == index {
                container
                    .folded_keys
                    .entry(file.key.to_lowercase())
                    .and_modify(|known| *known = None)
                    .or_insert(Some(index));
            }
        }

        let places = self.place_files(&mut container, &media, &opened);
        let opened_streams = cabinets
            .places
            .iter()
            .filter(|(_, opened)| opened.is_some());
        let opened_streams: Vec<_> = opened_streams.map(|(location, _)| location).collect();
        self.add_streams(&mut container, &package, &schema, &opened_streams);
        container.index_names(places);
        container.damage = self.describe(&package, &texts);
        Some(container)
    }

    // The cabinets, and for each row of `Media` the one it leads to.
    fn open_cabinets(
        &self,
        package: &Package<'_>,
        media: &[Media],
    ) -> (Cabinets, Vec<Option<usize>>) {
        let mut cabinets = Cabinets::default();
        let locate = |source: &Source| match source {
            Source::Loose => None,
            Source::Stream(name) => package.others.get(name).map(|&at| Location::Stream(at)),
            Source::Beside(name) => {
                is_other_file(name, self.name).then(|| Location::Beside(name.to_lowercase()))
            }
        };
        let mut opened = Vec::new();
        for (row, disk) in media.iter().enumerate() {
            let (Source::Stream(name) | Source::Beside(name)) = &disk.source else {
                opened.push(None);
                continue;
            };
            let location = locate(&disk.source);
            if let Some(known) = location.as_ref().and_then(|at| cabinets.places.get(at)) {
                opened.push(*known);
                continue;
            }
            let limit = MIN_CABINETS
                + self.input_len.saturating_add(cabinets.outside)
                    / (VISIT_FLOOR / VISIT_RATIO) as usize;
            let read = if cabinets.opened.len() >= limit {
                self.problem("cabinets beyond the limit", name);
                None
            } else {
                let found = location
                    .as_ref()
                    .and_then(|at| self.load(package, at, name));
                if found.is_none() {
                    self.problem("cabinets not available", name);
                }
                found
            };
            let index = read.and_then(|data| {
                let rest = media.get(row + 1..).unwrap_or_default();
                self.open_cabinet(package, &mut cabinets, name, &data, rest, &locate)
            });
            if let Some(location) = location {
                if let (Some(_), Location::Beside(_)) = (index, &location) {
                    cabinets.consumed.push(name.clone());
                }
                cabinets.places.insert(location, index);
            }
            opened.push(index);
        }
        (cabinets, opened)
    }

    fn load<'a>(
        &self,
        package: &Package<'a>,
        location: &Location,
        name: &str,
    ) -> Option<Cow<'a, [u8]>> {
        match location {
            Location::Stream(number) => {
                let (data, complete) = self.read(&package.file, *number)?;
                if !complete {
                    self.problem("streams cut short", name);
                }
                Some(data)
            }
            Location::Beside(_) => (self.sibling)(name).map(Cow::Owned),
        }
    }

    // Opens a cabinet along with those it continues in. They are named in it;
    // failing that, it is the one of the next row of `Media` in `rest`.
    fn open_cabinet(
        &self,
        package: &Package<'_>,
        cabinets: &mut Cabinets,
        name: &str,
        data: &[u8],
        rest: &[Media],
        locate: &dyn Fn(&Source) -> Option<Location>,
    ) -> Option<usize> {
        let asked = RefCell::new(FastMap::<String, (Location, String, usize)>::default());
        let ahead = Cell::new(0);
        let places = &cabinets.places;
        let next = |wanted: &str| {
            let find = |source: &Source, name: &str| {
                let location = locate(source).filter(|at| !places.contains_key(at))?;
                let data = self.load(package, &location, name)?;
                Some((location, name.to_string(), data))
            };
            let found = find(&Source::Stream(wanted.to_string()), wanted)
                .or_else(|| find(&Source::Beside(wanted.to_string()), wanted))
                .or_else(|| {
                    let source = &rest.get(ahead.replace(ahead.get() + 1))?.source;
                    match source {
                        Source::Loose => None,
                        Source::Stream(name) | Source::Beside(name) => find(source, name),
                    }
                });
            let (location, name, data) = found?;
            let mut asked = asked.borrow_mut();
            asked.insert(wanted.to_string(), (location, name, data.len()));
            Some(data.into_owned())
        };
        let starts_well = cab::starts_volume(data.get(..36).unwrap_or(data));
        let members = starts_well
            .then(|| {
                let prefix = String::new();
                CabContainer::from_bytes_with_siblings(data, prefix, self.depth, name, &next).ok()
            })
            .flatten();
        let Some(members) = members else {
            self.problem("unreadable cabinets", name);
            return None;
        };
        let index = cabinets.opened.len();
        let mut asked = asked.into_inner();
        for used in members.consumed_siblings() {
            if let Some((location, name, len)) = asked.remove(used) {
                if let Location::Beside(_) = location {
                    cabinets.consumed.push(name);
                    cabinets.outside = cabinets.outside.saturating_add(len);
                }
                cabinets.places.insert(location, Some(index));
            }
        }
        if !package.others.contains_key(name) {
            cabinets.outside = cabinets.outside.saturating_add(data.len());
        }
        cabinets.opened.push(Cabinet {
            name: name.to_string(),
            members,
        });
        Some(index)
    }

    // The cabinet of each file that is in one.
    fn place_files(
        &self,
        container: &mut MsiContainer,
        media: &[Media],
        opened: &[Option<usize>],
    ) -> Vec<Placed> {
        let mut places = Vec::new();
        let mut loose = Loose::default();
        let mut lost = 0;
        // The cabinets of each file, matched like the members of a visit: a
        // cabinet by itself does not tell keys that differ in case.
        let mut homes = FastMap::<usize, Vec<usize>>::default();
        for (at, cabinet) in container.cabinets.iter().enumerate() {
            for member in cabinet.members.paths() {
                if let Some(file) = container.file_of(&member) {
                    homes.entry(file).or_default().push(at);
                }
            }
        }
        for (index, file) in container.files.iter().enumerate() {
            let row = media_of(media, file.sequence);
            let is_loose = row.is_some_and(|row| matches!(media[row].source, Source::Loose));
            let expected = row.and_then(|row| opened[row]);
            let found = homes.get(&index).and_then(|homes| {
                let expected = expected.filter(|at| homes.contains(at));
                Some(Placed {
                    cabinet: expected.or_else(|| homes.first().copied())?,
                    file: index,
                    once: homes.len() == 1,
                })
            });
            match found {
                Some(placed) => places.push(placed),
                None if is_loose || row.is_none() => match loose.load(file, self) {
                    Some(data) => container.plain.push(Plain {
                        path: file.path.clone(),
                        data,
                    }),
                    None => loose.missing += 1,
                },
                None if expected.is_some() => {
                    self.problem("files missing from their cabinet", &file.path);
                }
                None => lost += 1,
            }
        }
        let problems = &self.problems;
        problems.count("files stored outside the package", loose.missing);
        problems.count("files in cabinets that are not available", lost);
        container.consumed.extend(loose.consumed);
        places
    }

    // Everything that is neither a table nor a cabinet.
    fn add_streams(
        &self,
        container: &mut MsiContainer,
        package: &Package<'_>,
        schema: &Schema<'_>,
        opened: &[&Location],
    ) {
        let mut opened_streams = vec![];
        for location in opened {
            if let Location::Stream(number) = location {
                opened_streams.push(*number);
            }
        }
        opened_streams.sort_unstable();
        let mut others: Vec<_> = package
            .others
            .iter()
            .filter(|(name, number)| {
                !name.starts_with('\u{5}') && opened_streams.binary_search(number).is_err()
            })
            .map(|(name, &number)| (number, name))
            .collect();
        others.sort_unstable();
        for (number, name) in others {
            let Some((data, complete)) = self.read(&package.file, number) else {
                continue;
            };
            if !complete {
                self.problem("streams cut short", name);
                continue;
            }
            let below = match name.split_once('.') {
                Some((table, key)) if !key.is_empty() && schema.has_objects(table) => {
                    format!("{PACKAGE_FOLDER}/{table}/{key}")
                }
                _ => format!("{PACKAGE_FOLDER}/{name}"),
            };
            let path = clean_path(&below);
            container.plain.push(Plain {
                path,
                data: data.into_owned(),
            });
        }
    }

    fn describe(&self, package: &Package<'_>, texts: &Texts<'_>) -> Vec<String> {
        let mut damage = self.problems.describe();
        let packages = package
            .storages
            .iter()
            .filter(|&&class| class_of_package(class).is_some())
            .count();
        if packages > 0 {
            damage.push(format!("embedded packages that are not read: {packages}"));
        }
        if package.damaged {
            damage.push("the directory of streams is damaged".to_string());
        }
        if texts.cut_short {
            damage.push("texts are missing".to_string());
        }
        if texts.bad_reference.get() {
            damage.push("tables refer to texts that do not exist".to_string());
        }
        if let Some(page) = texts.unknown_page.get() {
            damage.push(format!("names in the unsupported code page {page}"));
        }
        damage
    }
}

// Installed files that lie beside the package.
#[derive(Default)]
struct Loose {
    lookups: usize,
    bytes: u64,
    consumed: Vec<String>,
    missing: usize,
}

impl Loose {
    fn load(&mut self, file: &File, opening: &Opening<'_>) -> Option<Vec<u8>> {
        // The tree of source directories is not searched, so a name alone is
        // not enough to tell the file.
        let size = file.size?;
        let bytes = self.bytes + u64::from(size);
        if bytes > MAX_LOOSE {
            return None;
        }
        for name in [&file.long_name, &file.short_name] {
            if self.lookups == MAX_LOOSE_LOOKUPS || !is_other_file(name, opening.name) {
                continue;
            }
            self.lookups += 1;
            let data = (opening.sibling)(name).filter(|data| {
                data.len() as u64 == u64::from(size)
                    && file.md5.is_none_or(|expected| md5(data) == expected)
            });
            if data.is_some() {
                self.bytes = bytes;
                self.consumed.push(name.clone());
                return data;
            }
            if file.long_name == file.short_name {
                break;
            }
        }
        None
    }
}

impl Container for MsiContainer {
    fn prefix(&self) -> &str {
        &self.prefix
    }

    fn visit(&self, visitor: &mut dyn FnMut(&Entry<'_>) -> Result<bool>) -> Result<()> {
        let mut left = self.visit_limit;
        let mut over = false;
        let mut stopped = false;
        let mut delivered = vec![false; self.files.len()];
        // Size, hash, repeated, unlisted: how many, and the first file.
        let mut found = [(0usize, 0usize); 4];
        let mut result = Ok(());
        for cabinet in &self.cabinets {
            result = cabinet.members.visit(&mut |entry| {
                let Some(rest) = left.checked_sub(entry.data.len() as u64) else {
                    over = true;
                    return Ok(false);
                };
                left = rest;
                let mut note = |kind: usize, file: usize| {
                    let (count, first) = &mut found[kind];
                    if *count == 0 {
                        *first = file;
                    }
                    *count += 1;
                };
                let member = entry.path.strip_prefix('/').unwrap_or(entry.path);
                let path = if let Some(index) = self.file_of(member) {
                    let file = &self.files[index];
                    if file
                        .size
                        .is_some_and(|size| u64::from(size) != entry.data.len() as u64)
                    {
                        note(0, index);
                    }
                    if file.md5.is_some_and(|expected| md5(entry.data) != expected) {
                        note(1, index);
                    }
                    if core::mem::replace(&mut delivered[index], true) {
                        note(2, index);
                    }
                    format!("{}/{}", self.prefix, file.path)
                } else {
                    note(3, 0);
                    format!("{}/{CABINET_FOLDER}{member}", self.prefix)
                };
                let mut placed = Entry::new(&path, &self.prefix, entry.data);
                placed.metadata = entry.metadata;
                let more = visitor(&placed)?;
                stopped = !more;
                Ok(more)
            });
            if result.is_err() || stopped || over {
                break;
            }
        }
        for plain in &self.plain {
            if result.is_err() || stopped {
                break;
            }
            let path = format!("{}/{}", self.prefix, plain.path);
            let metadata = Metadata::new().with_compression_method("stored");
            let entry = Entry::new(&path, &self.prefix, &plain.data).with_metadata(&metadata);
            match visitor(&entry) {
                Ok(more) => stopped = !more,
                Err(error) => result = Err(error),
            }
        }
        let Outcome {
            size,
            hash,
            repeated,
            unlisted,
            ..
        } = &self.outcome;
        for (tally, (count, first)) in [size, hash, repeated, unlisted].into_iter().zip(found) {
            tally.set(count, first);
        }
        self.outcome.cut_short.store(over, Ordering::Relaxed);
        self.outcome.visited.store(true, Ordering::Release);
        result
    }

    // What is wrong with members is only known once they have been visited.
    fn skipped_entries(&self) -> Option<String> {
        let mut parts = self.damage.clone();
        for cabinet in &self.cabinets {
            if let Some(message) = cabinet.members.skipped_entries() {
                let message = message.strip_prefix("Cabinet: ").unwrap_or(&message);
                let message = self.with_paths(message);
                parts.push(format!("cabinet '{}': {message}", cabinet.name));
            }
        }
        if self.outcome.visited.load(Ordering::Acquire) {
            let outcome = &self.outcome;
            for (tally, what) in [
                (&outcome.size, "files of another size than recorded"),
                (&outcome.hash, "files that fail their MD5 sum"),
                (&outcome.repeated, "files stored more than once"),
            ] {
                let (count, first) = tally.get();
                if let Some(file) = self.files.get(first).filter(|_| count > 0) {
                    let more = match count - 1 {
                        0 => String::new(),
                        others => format!(" and {others} more"),
                    };
                    parts.push(format!("{what}: '{}'{more}", file.path));
                }
            }
            let (unlisted, _) = outcome.unlisted.get();
            if unlisted > 0 && self.has_files {
                parts.push(format!(
                    "files in cabinets that are not in the File table: {unlisted}"
                ));
            }
            if outcome.cut_short.load(Ordering::Relaxed) {
                parts.push("cabinets hold more than the size limit".to_string());
            }
        }
        (!parts.is_empty()).then(|| format!("Windows Installer package: {}", parts.join("; ")))
    }

    fn info(&self) -> ContainerInfo {
        let members = self.cabinets.iter();
        let members = members.filter_map(|cabinet| cabinet.members.info().entry_count);
        ContainerInfo {
            path: self.prefix.clone(),
            format: ContainerFormat::Msi,
            entry_count: Some(members.sum::<usize>() + self.plain.len()),
        }
    }

    fn get_file(&self, path: &str) -> Option<&[u8]> {
        match self.find(path)? {
            Place::Plain(index) => Some(&self.plain[index].data),
            Place::Member(..) => None,
        }
    }

    fn read_file(&self, path: &str) -> Option<Cow<'_, [u8]>> {
        if let Some((cabinet, member)) = self.unlisted(path) {
            return self.cabinets[cabinet].members.read_file(member);
        }
        match self.find(path)? {
            Place::Plain(index) => Some(Cow::Borrowed(&self.plain[index].data)),
            Place::Member(cabinet, file) => self.cabinets[cabinet]
                .members
                .read_file(&self.files[file].key),
        }
    }

    fn has_file(&self, path: &str) -> bool {
        self.find(path).is_some() || self.unlisted(path).is_some()
    }

    fn read_cue_file(&self, sheet: &str, name: &str, limit: u64) -> Option<Cow<'_, [u8]>> {
        let path = match sheet.rsplit_once('/') {
            Some((directory, _)) => format!("{directory}/{name}"),
            None => name.to_string(),
        };
        match self.find(&path)? {
            Place::Plain(index) => {
                let data = &self.plain[index].data;
                (data.len() as u64 <= limit).then_some(Cow::Borrowed(data))
            }
            Place::Member(cabinet, file) => {
                self.cabinets[cabinet]
                    .members
                    .read_cue_file("", &self.files[file].key, limit)
            }
        }
    }

    // The key the names are found by.
    fn sibling_key(&self, path: &str) -> String {
        path.to_lowercase()
    }

    // Members are not kept, so a name must lead back to the entry it is of.
    fn replay_matches(&self, path: &str, data: &[u8]) -> bool {
        if let Some((cabinet, member)) = self.unlisted(path) {
            let others = &self.cabinets[cabinet + 1..];
            return self.cabinets[cabinet].members.replay_matches(member, data)
                && !others.iter().any(|other| other.members.has_file(member));
        }
        self.names
            .get(&path.to_lowercase())
            .is_some_and(|named| named.alone && named.place.is_some())
    }
}

#[cfg(test)]
mod tests;
