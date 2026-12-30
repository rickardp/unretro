//! Where files are installed, and which cabinet they are in.

use super::database::{Schema, Table, Texts};
use super::problems::Problems;
use crate::compat::{Cow, FastMap, String, ToString, Vec, format};
use crate::formats::dos::listing::clean_path;

const MAX_ROWS: usize = 1 << 20;
// `DiskId` has two bytes.
const MAX_MEDIA: usize = 1 << 15;
const MAX_DIRECTORY_DEPTH: usize = 64;

const SYSTEM_FOLDERS: [(&str, &str); 27] = [
    ("ProgramFilesFolder", "Program Files"),
    ("CommonFilesFolder", "Program Files/Common Files"),
    ("ProgramFiles64Folder", "Program Files 64"),
    ("CommonFiles64Folder", "Program Files 64/Common Files"),
    ("WindowsFolder", "Windows"),
    ("SystemFolder", "Windows/System32"),
    ("System16Folder", "Windows/System"),
    ("System64Folder", "Windows/System64"),
    ("FontsFolder", "Windows/Fonts"),
    ("TempFolder", "Temp"),
    ("WindowsVolume", ""),
    ("AppDataFolder", "Application Data"),
    ("LocalAppDataFolder", "Local Application Data"),
    ("CommonAppDataFolder", "Common Application Data"),
    ("PersonalFolder", "Personal"),
    ("MyPicturesFolder", "My Pictures"),
    ("FavoritesFolder", "Favorites"),
    ("DesktopFolder", "Desktop"),
    ("StartMenuFolder", "Start Menu"),
    ("ProgramMenuFolder", "Start Menu/Programs"),
    ("StartupFolder", "Start Menu/Programs/Startup"),
    (
        "AdminToolsFolder",
        "Start Menu/Programs/Administrative Tools",
    ),
    ("SendToFolder", "SendTo"),
    ("RecentFolder", "Recent"),
    ("NetHoodFolder", "NetHood"),
    ("PrintHoodFolder", "PrintHood"),
    ("TemplateFolder", "Templates"),
];

// Merge modules add a dot and their GUID to the keys.
fn system_folder(key: &[u8]) -> Option<&'static str> {
    let key = key.split(|&byte| byte == b'.').next()?;
    SYSTEM_FOLDERS
        .iter()
        .find(|(name, _)| name.as_bytes() == key)
        .map(|&(_, path)| path)
}

// The short and the long form of `short|long`; equal if there is one name.
fn both_names(stored: &str) -> (&str, &str) {
    match stored.split_once('|') {
        None => (stored, stored),
        Some((short, "")) => (short, short),
        Some((short, long)) => (short, long),
    }
}

// =============================================================================
// Directories
// =============================================================================

enum Parent {
    Root,
    System(&'static str),
    Row(usize),
    Unknown,
}

pub(super) struct Directories<'t> {
    rows: FastMap<&'t [u8], usize>,
    // With `DefaultDir`.
    parents: Vec<(Parent, &'t [u8])>,
    paths: Vec<Option<String>>,
}

impl<'t> Directories<'t> {
    pub(super) fn read(table: &Table<'_, '_>, texts: &'t Texts<'_>) -> Option<Self> {
        let key = table.text_field("Directory")?;
        let parent = table.text_field("Directory_Parent")?;
        let default = table.text_field("DefaultDir")?;
        let mut rows = FastMap::default();
        for row in 0..table.rows {
            rows.entry(table.text(key, row, texts)).or_insert(row);
        }
        let parents = (0..table.rows)
            .map(|row| {
                let above = table.text(parent, row, texts);
                let above = if above.is_empty() || above == table.text(key, row, texts) {
                    Parent::Root
                } else if let Some(path) = system_folder(above) {
                    Parent::System(path)
                } else {
                    rows.get(above)
                        .map_or(Parent::Unknown, |&row| Parent::Row(row))
                };
                (above, table.text(default, row, texts))
            })
            .collect();
        Some(Self {
            rows,
            parents,
            paths: (0..table.rows).map(|_| None).collect(),
        })
    }

    fn path(&mut self, key: &[u8], texts: &Texts<'_>, problems: &Problems) -> String {
        if let Some(path) = system_folder(key) {
            return path.to_string();
        }
        let Some(&row) = self.rows.get(key) else {
            let key = texts.decode(key);
            problems.add("unknown directories", || key.clone());
            return clean_path(&key);
        };
        if let Some(path) = &self.paths[row] {
            return path.clone();
        }
        let path = self.path_of_row(row, texts, problems);
        self.paths[row] = Some(path.clone());
        path
    }

    fn path_of_row(&self, row: usize, texts: &Texts<'_>, problems: &Problems) -> String {
        let mut seen = Vec::new();
        let mut names = Vec::new();
        let mut at = row;
        loop {
            if seen.contains(&at) || seen.len() == MAX_DIRECTORY_DEPTH {
                problems.add("directories without an end", || {
                    texts.decode(self.parents[row].1)
                });
                break;
            }
            seen.push(at);
            let (parent, default) = &self.parents[at];
            if matches!(parent, Parent::Root) || !texts.allow(default.len()) {
                break;
            }
            let default = texts.decode(default);
            let target = default.split(':').next().unwrap_or_default();
            let name = both_names(target).1;
            if !matches!(name, "" | ".") {
                names.push(clean_path(name));
            }
            match parent {
                Parent::Row(above) => at = *above,
                Parent::System(path) if !path.is_empty() => {
                    names.push((*path).to_string());
                    break;
                }
                _ => break,
            }
        }
        names.reverse();
        names.join("/")
    }
}

// =============================================================================
// Files
// =============================================================================

pub(super) struct File {
    // Name in the cabinet.
    pub(super) key: String,
    pub(super) path: String,
    pub(super) size: Option<u32>,
    pub(super) md5: Option<[u8; 16]>,
    pub(super) sequence: i32,
    // As they may be called beside the package.
    pub(super) short_name: String,
    pub(super) long_name: String,
}

// How a cabinet spells the paths that it gives for its members.
fn member_name(key: &str) -> String {
    if !key.contains(['\\', '/']) && !key.is_empty() {
        return crate::sanitize_archive_path(key).into_owned();
    }
    let key = key.replace('\\', "/");
    let parts: Vec<_> = key.split('/').filter(|part| !part.is_empty()).collect();
    if parts.is_empty() {
        return "_".to_string();
    }
    crate::sanitize_archive_path(&parts.join("/")).into_owned()
}

// Tables of the database by name, empty ones included.
pub(super) struct Tables<'a, 't, 'f> {
    pub(super) schema: &'f Schema<'t>,
    pub(super) texts: &'t Texts<'t>,
    pub(super) stream: &'f dyn Fn(&str) -> Option<Cow<'a, [u8]>>,
}

impl<'a, 't> Tables<'a, 't, '_> {
    fn open(&self, name: &str, max_rows: usize) -> Option<Table<'a, 't>> {
        let stored = (self.stream)(name)?;
        self.schema.open(name, stored, self.texts, max_rows)
    }

    // `None` if one of the tables needed for the paths cannot be read.
    pub(super) fn files(&self, problems: &Problems) -> Option<Vec<File>> {
        let texts = self.texts;
        let table = self.open("File", MAX_ROWS)?;
        let key = table.text_field("File")?;
        let component = table.text_field("Component_")?;
        let name = table.text_field("FileName")?;
        let size = table.integer_field("FileSize");
        let sequence = table.integer_field("Sequence");

        let components = self.open("Component", MAX_ROWS)?;
        let component_key = components.text_field("Component")?;
        let component_directory = components.text_field("Directory_")?;
        let mut directory_of = FastMap::<&[u8], &[u8]>::default();
        for row in 0..components.rows {
            directory_of
                .entry(components.text(component_key, row, texts))
                .or_insert_with(|| components.text(component_directory, row, texts));
        }
        let mut directories = Directories::read(&self.open("Directory", MAX_ROWS)?, texts)?;

        let mut hashes = self.hashes(problems);
        let mut files = Vec::new();
        for row in 0..table.rows {
            let raw_key = table.text(key, row, texts);
            let raw_name = table.text(name, row, texts);
            let directory = match directory_of.get(table.text(component, row, texts)) {
                Some(directory) => directories.path(directory, texts, problems),
                None => {
                    problems.add("files without a component", || texts.decode(raw_key));
                    String::new()
                }
            };
            if !texts.allow(raw_key.len() * 2 + raw_name.len() * 3 + directory.len()) {
                problems.count("rows of the File table beyond the limit", table.rows - row);
                break;
            }
            let stored_name = texts.decode(raw_name);
            let (short, long) = both_names(&stored_name);
            let file_name = clean_path(long);
            files.push(File {
                key: member_name(&texts.decode(raw_key)),
                path: if directory.is_empty() {
                    file_name
                } else {
                    format!("{directory}/{file_name}")
                },
                size: size
                    .and_then(|size| table.integer(size, row))
                    .and_then(|size| u32::try_from(size).ok()),
                md5: hashes.remove(raw_key),
                sequence: sequence
                    .and_then(|sequence| table.integer(sequence, row))
                    .unwrap_or(0),
                short_name: short.to_string(),
                long_name: long.to_string(),
            });
        }
        Some(files)
    }

    fn hashes(&self, problems: &Problems) -> FastMap<&'t [u8], [u8; 16]> {
        let mut hashes = FastMap::default();
        if !self.schema.declares("MsiFileHash") {
            return hashes;
        }
        let read = || {
            let table = self.open("MsiFileHash", MAX_ROWS)?;
            let key = table.text_field("File_")?;
            let mut parts = [0; 4];
            for (part, number) in parts.iter_mut().zip(1..) {
                *part = table.integer_field(&format!("HashPart{number}"))?;
            }
            Some((table, key, parts))
        };
        let Some((table, key, parts)) = read() else {
            problems.add("unreadable tables", || "MsiFileHash".to_string());
            return hashes;
        };
        for row in 0..table.rows {
            let mut digest = [0; 16];
            let filled = digest.chunks_exact_mut(4).zip(parts).all(|(bytes, part)| {
                table.integer(part, row).is_some_and(|value| {
                    bytes.copy_from_slice(&value.to_le_bytes());
                    true
                })
            });
            if filled {
                hashes.insert(table.text(key, row, self.texts), digest);
            }
        }
        hashes
    }

    // The cabinets by last sequence number; `None` if the table is unusable.
    pub(super) fn media(&self) -> Option<Vec<Media>> {
        let table = self.open("Media", MAX_MEDIA)?;
        let disk = table.integer_field("DiskId");
        let last = table.integer_field("LastSequence")?;
        let cabinet = table.text_field("Cabinet")?;
        let integer = |field, row| table.integer(field, row).unwrap_or(0);
        let mut media: Vec<_> = (0..table.rows)
            .map(|row| {
                let cabinet = self.texts.decode(table.text(cabinet, row, self.texts));
                Media {
                    last: integer(last, row),
                    disk: disk.map_or(0, |disk| integer(disk, row)),
                    source: match cabinet.strip_prefix('#') {
                        Some(stream) => Source::Stream(stream.to_string()),
                        None if cabinet.is_empty() => Source::Loose,
                        None => Source::Beside(cabinet),
                    },
                }
            })
            .collect();
        media.sort_by_key(|media| (media.last, media.disk));
        Some(media)
    }
}

pub(super) enum Source {
    // The files lie beside the package.
    Loose,
    Stream(String),
    // A file in the directory of the package.
    Beside(String),
}

pub(super) struct Media {
    // The highest sequence number in it.
    pub(super) last: i32,
    disk: i32,
    pub(super) source: Source,
}

impl Media {
    // The only cabinet of a merge module.
    pub(super) fn of_module(name: &str) -> Self {
        Self {
            last: i32::MAX,
            disk: 0,
            source: Source::Stream(name.to_string()),
        }
    }
}

// Index of the row that covers a file.
pub(super) fn media_of(media: &[Media], sequence: i32) -> Option<usize> {
    let index = media.partition_point(|media| media.last < sequence);
    (index < media.len()).then_some(index)
}
