use super::*;
use crate::Timestamp;

const TABLE: bool = true;
const TEXT: u16 = 0x0D48;
const SHORT: u16 = 0x0502;
const LONG: u16 = 0x0104;
const OBJECT: u16 = 0x0900;

const HEADER_END: usize = 76;
const END: u32 = 0xFFFF_FFFE;

struct Compound {
    class: u8,
    sector: usize,
    // Leaves a free sector between those of a stream.
    scattered: bool,
    streams: Vec<(String, bool, Vec<u8>)>,
}

fn put32(out: &mut [u8], at: usize, value: u32) {
    out[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

fn encode_name(name: &str, is_table: bool, plain: bool) -> Vec<u16> {
    let packed = "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz._";
    if plain {
        return name.encode_utf16().collect();
    }
    let mut units = Vec::new();
    if is_table {
        units.push(0x4840);
    }
    let chars: Vec<char> = name.chars().collect();
    let value = |c: char| packed.find(c).map(|at| at as u16);
    let mut at = 0;
    while at < chars.len() {
        let next = chars.get(at + 1).and_then(|&c| value(c));
        match (value(chars[at]), next) {
            (Some(first), Some(second)) => {
                units.push(0x3800 + first + (second << 6));
                at += 1;
            }
            (Some(first), None) => units.push(0x4800 + first),
            _ => units.extend(chars[at].encode_utf16(&mut [0; 2]).iter()),
        }
        at += 1;
    }
    units
}

impl Compound {
    fn new(streams: Vec<(String, bool, Vec<u8>)>) -> Self {
        Self {
            class: PACKAGE,
            sector: 512,
            scattered: false,
            streams,
        }
    }

    fn build(&self) -> Vec<u8> {
        let size = self.sector;
        let mut body = Vec::new();
        let mut fat = Vec::new();
        let scattered = self.scattered;
        let mut store = |data: &[u8]| -> u32 {
            let first = fat.len() as u32;
            let mut chunks = data.chunks(size).peekable();
            while let Some(chunk) = chunks.next() {
                body.extend_from_slice(chunk);
                body.resize(body.len().next_multiple_of(size), 0);
                let step = if scattered { 2 } else { 1 };
                let next = fat.len() as u32 + step;
                fat.push(if chunks.peek().is_some() { next } else { END });
                if scattered {
                    body.resize(body.len() + size, 0xEE);
                    fat.push(u32::MAX);
                }
            }
            if data.is_empty() { END } else { first }
        };
        let mut mini = Vec::new();
        let mut mini_fat = Vec::new();
        let mut places = Vec::new();
        for (.., data) in &self.streams {
            if data.len() >= 4096 {
                places.push(store(data));
                continue;
            }
            places.push(mini_fat.len() as u32);
            for (index, chunk) in data.chunks(64).enumerate() {
                mini.extend_from_slice(chunk);
                mini.resize(mini.len().next_multiple_of(64), 0);
                let last = (index + 1) * 64 >= data.len();
                let next = mini_fat.len() as u32 + 1;
                mini_fat.push(if last { END } else { next });
            }
        }
        let mini_at = store(&mini);
        let mini_fat: Vec<u8> = mini_fat.iter().flat_map(|n| n.to_le_bytes()).collect();
        let mini_fat_at = store(&mini_fat);

        let mut directory = Vec::new();
        let mut entry = |name: &[u16], kind: u8, right: u32, child: u32, at: u32, len: usize| {
            let mut raw = [0; 128];
            for (to, unit) in raw.chunks_exact_mut(2).zip(name) {
                to.copy_from_slice(&unit.to_le_bytes());
            }
            raw[64] = (name.len() * 2 + 2) as u8;
            raw[66] = kind;
            put32(&mut raw, 68, u32::MAX);
            put32(&mut raw, 72, right);
            put32(&mut raw, 76, child);
            if kind == 5 {
                raw[80] = self.class;
                raw[81] = 0x10;
                raw[82..96].copy_from_slice(&CLASS_TAIL);
            }
            put32(&mut raw, 116, at);
            put32(&mut raw, 120, len as u32);
            directory.extend_from_slice(&raw);
        };
        entry(&[0x52], 5, u32::MAX, 1, mini_at, mini.len());
        for (index, ((name, is_table, data), &at)) in self.streams.iter().zip(&places).enumerate() {
            let last = index + 1 == self.streams.len();
            let right = if last { u32::MAX } else { index as u32 + 2 };
            let name = encode_name(name, *is_table, self.class == BETA_PACKAGE);
            entry(&name, 2, right, u32::MAX, at, data.len());
        }
        let directory_at = store(&directory);

        let mut sectors = 0;
        while (fat.len() + sectors) * 4 > sectors * size {
            sectors += 1;
        }
        let fat_at = fat.len();
        fat.extend(vec![0xFFFF_FFFD; sectors]);
        fat.resize((fat.len() * 4).next_multiple_of(size) / 4, u32::MAX);
        body.extend(fat.iter().flat_map(|n| n.to_le_bytes()));

        let mut out = vec![0; size];
        out[..8].copy_from_slice(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]);
        let (version, shift) = if size == 512 { (3, 9) } else { (4, 12) };
        out[24..34].copy_from_slice(&[62, 0, version, 0, 0xFE, 0xFF, shift, 0, 6, 0]);
        put32(&mut out, 44, sectors as u32);
        put32(&mut out, 48, directory_at);
        put32(&mut out, 56, 4096);
        put32(&mut out, 60, mini_fat_at);
        put32(&mut out, 68, END);
        for field in 0..109 {
            let number = if field < sectors {
                (fat_at + field) as u32
            } else {
                u32::MAX
            };
            put32(&mut out, HEADER_END + field * 4, number);
        }
        out.extend(body);
        out
    }
}

enum Cell {
    Null,
    Text(Vec<u8>),
    Number(i32),
}

impl From<&str> for Cell {
    fn from(text: &str) -> Self {
        Self::Text(text.as_bytes().to_vec())
    }
}

impl From<i32> for Cell {
    fn from(number: i32) -> Self {
        Self::Number(number)
    }
}

type Row = Vec<Cell>;
type Columns = Vec<(&'static str, u16)>;

macro_rules! row {
    ($($cell:expr),*) => { vec![$(Cell::from($cell)),*] };
}

struct Db {
    page: u32,
    wide: bool,
    texts: Vec<Vec<u8>>,
    tables: Vec<(&'static str, Columns, Vec<Row>)>,
    streams: Vec<(String, Vec<u8>)>,
}

impl Db {
    fn new() -> Self {
        Self {
            page: 1252,
            wide: false,
            texts: Vec::new(),
            tables: Vec::new(),
            streams: Vec::new(),
        }
    }

    fn table(&mut self, name: &'static str, columns: &[(&'static str, u16)], rows: Vec<Row>) {
        self.tables.push((name, columns.to_vec(), rows));
    }

    fn stream(&mut self, name: &str, data: Vec<u8>) {
        self.streams.push((name.to_string(), data));
    }

    fn number_of(&mut self, text: &[u8]) -> u32 {
        if text.is_empty() {
            return 0;
        }
        let known = self.texts.iter().position(|known| known == text);
        known.unwrap_or_else(|| {
            self.texts.push(text.to_vec());
            self.texts.len() - 1
        }) as u32
            + 1
    }

    fn store(&mut self, columns: &[(&'static str, u16)], rows: &[Row]) -> Vec<u8> {
        let mut out = Vec::new();
        for (column, &(_, kind)) in columns.iter().enumerate() {
            for row in rows {
                let (value, width) = match (&row[column], kind) {
                    (Cell::Text(text), _) => (self.number_of(text), if self.wide { 3 } else { 2 }),
                    (Cell::Null, TEXT) => (0, if self.wide { 3 } else { 2 }),
                    (Cell::Null, LONG) => (0, 4),
                    (Cell::Null, _) => (0, 2),
                    (Cell::Number(value), LONG) => ((*value as u32) ^ 0x8000_0000, 4),
                    (Cell::Number(value), OBJECT) => (*value as u32, 2),
                    (Cell::Number(value), _) => ((*value as u32) ^ 0x8000, 2),
                };
                out.extend_from_slice(&value.to_le_bytes()[..width]);
            }
        }
        out
    }

    fn compound(mut self) -> Compound {
        let tables = core::mem::take(&mut self.tables);
        let mut names = Vec::new();
        let mut described = Vec::new();
        let mut streams = Vec::new();
        for (name, columns, rows) in &tables {
            names.push(row![*name]);
            for (&(column, kind), number) in columns.iter().zip(1..) {
                let kind = i32::from(kind as i16);
                described.push(row![*name, number, column, kind]);
            }
            let stored = self.store(columns, rows);
            if !stored.is_empty() {
                streams.push(((*name).to_string(), TABLE, stored));
            }
        }
        let names = self.store(&[("", TEXT)], &names);
        let columns = [("", TEXT), ("", SHORT), ("", TEXT), ("", SHORT)];
        let described = self.store(&columns, &described);
        let mut pool = (self.page | (u32::from(self.wide) << 31))
            .to_le_bytes()
            .to_vec();
        for text in &self.texts {
            match u16::try_from(text.len()) {
                Ok(len) => pool.extend(len.to_le_bytes()),
                Err(_) => pool.extend([0; 2]),
            }
            pool.extend([1, 0]);
            if text.len() > 0xFFFF {
                pool.extend((text.len() as u32).to_le_bytes());
            }
        }
        for (name, data) in [
            ("_Tables", names),
            ("_Columns", described),
            ("_StringPool", pool),
            ("_StringData", self.texts.concat()),
        ] {
            streams.push((name.to_string(), TABLE, data));
        }
        let others = self.streams.into_iter();
        streams.extend(others.map(|(name, data)| (name, false, data)));
        Compound::new(streams)
    }

    fn build(self) -> Vec<u8> {
        self.compound().build()
    }
}

// A cabinet with uncompressed members.
fn cabinet(members: &[(&str, &[u8])]) -> Vec<u8> {
    let plain: Vec<u8> = members
        .iter()
        .flat_map(|(_, data)| data.iter().copied())
        .collect();
    assert!(plain.len() < 32768);
    let mut files = Vec::new();
    let mut offset = 0u32;
    for (name, data) in members {
        files.extend((data.len() as u32).to_le_bytes());
        files.extend(offset.to_le_bytes());
        // 2004-02-29 12:34:56.
        files.extend([0, 0, 0x5D, 0x30, 0x5C, 0x64, 0x20, 0]);
        files.extend(name.bytes().chain([0]));
        offset += data.len() as u32;
    }
    let data_at = 44 + files.len() as u32;
    let mut out = b"MSCF\0\0\0\0".to_vec();
    out.extend((data_at + 8 + plain.len() as u32).to_le_bytes());
    out.extend([0; 4]);
    out.extend(44u32.to_le_bytes());
    out.extend([
        0,
        0,
        0,
        0,
        3,
        1,
        1,
        0,
        members.len() as u8,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
    ]);
    out.extend(data_at.to_le_bytes());
    out.extend([1, 0, 0, 0]);
    out.extend(files);
    // No checksum.
    out.extend([0; 4]);
    out.extend((plain.len() as u16).to_le_bytes());
    out.extend((plain.len() as u16).to_le_bytes());
    out.extend(plain);
    out
}

const FILE: [(&str, u16); 5] = [
    ("File", TEXT),
    ("Component_", TEXT),
    ("FileName", TEXT),
    ("FileSize", LONG),
    ("Sequence", SHORT),
];
const COMPONENT: [(&str, u16); 2] = [("Component", TEXT), ("Directory_", TEXT)];
const DIRECTORY: [(&str, u16); 3] = [
    ("Directory", TEXT),
    ("Directory_Parent", TEXT),
    ("DefaultDir", TEXT),
];
const MEDIA: [(&str, u16); 3] = [("DiskId", SHORT), ("LastSequence", LONG), ("Cabinet", TEXT)];

fn first_data() -> Vec<u8> {
    (0..5000u32).map(|n| (n * 7) as u8).collect()
}

// Two files in a cabinet stream, a third in `media`, and an icon.
fn sample(media: &str) -> Db {
    let mut db = Db::new();
    db.table(
        "File",
        &FILE,
        vec![
            row!["f1", "c1", "FIRST~1.BIN|first file.bin", 5000, 1],
            row!["f2", "c2", "two.txt", 3, 2],
            row!["f3", "c1", "three.txt", 5, 3],
        ],
    );
    db.table(
        "Component",
        &COMPONENT,
        vec![row!["c1", "APP"], row!["c2", "SystemFolder.G"]],
    );
    db.table(
        "Directory",
        &DIRECTORY,
        vec![
            vec!["TARGETDIR".into(), Cell::Null, "SourceDir".into()],
            row!["ProgramFilesFolder", "TARGETDIR", "."],
            row!["APP", "ProgramFilesFolder", "APP~1|The App:src"],
        ],
    );
    db.table(
        "Media",
        &MEDIA,
        vec![row![2, 3, media], row![1, 2, "#a.cab"]],
    );
    db.table(
        "Icon",
        &[("Name", TEXT), ("Data", OBJECT)],
        vec![row!["x.ico", 1]],
    );
    db.stream("a.cab", cabinet(&[("f1", &first_data()), ("f2", b"two")]));
    db.stream("Icon.x.ico", b"icon".to_vec());
    db.stream("\u{5}SummaryInformation", vec![1; 40]);
    db
}

type Listed = Vec<(String, Vec<u8>)>;

fn open_with(data: &[u8], sibling: &dyn Fn(&str) -> Option<Vec<u8>>) -> Result<MsiContainer> {
    MsiContainer::from_bytes_with_siblings(data, "p".to_string(), 3, "p.msi", sibling)
}

fn open(data: &[u8]) -> Result<MsiContainer> {
    open_with(data, &|_| None)
}

fn list(container: &MsiContainer) -> Listed {
    let mut found = Vec::new();
    container
        .visit(&mut |entry| {
            assert_eq!(entry.container_path, "p");
            let path = entry.path.strip_prefix("p/").unwrap().to_string();
            found.push((path, entry.data.to_vec()));
            Ok(true)
        })
        .unwrap();
    found
}

fn paths(container: &MsiContainer) -> Vec<String> {
    list(container).into_iter().map(|(path, _)| path).collect()
}

fn sample_listing() -> Listed {
    [
        ("Program Files/The App/first file.bin", first_data()),
        ("Windows/System32/two.txt", b"two".to_vec()),
        ("Program Files/The App/three.txt", b"three".to_vec()),
        ("_Package/Icon/x.ico", b"icon".to_vec()),
    ]
    .map(|(path, data)| (path.to_string(), data))
    .to_vec()
}

#[test]
fn both_versions_and_reference_widths() {
    for sector in [512, 4096] {
        for (wide, scattered) in [(false, false), (true, false), (false, true)] {
            let mut db = sample("#b.cab");
            db.wide = wide;
            db.stream("b.cab", cabinet(&[("f3", b"three")]));
            let mut compound = db.compound();
            compound.sector = sector;
            compound.scattered = scattered;
            let data = compound.build();
            assert!(is_msi_package(&data));
            let container = open(&data).unwrap();
            assert_eq!(list(&container), sample_listing());
            assert_eq!(container.skipped_entries(), None);
            assert_eq!(container.info().entry_count, Some(4));
        }
    }
}

#[test]
fn metadata_is_that_of_the_cabinet() {
    let container = open(&sample("#none").build()).unwrap();
    let mut seen = Vec::new();
    container
        .visit(&mut |entry| {
            let metadata = entry.metadata.unwrap();
            assert_eq!(metadata.compression_method.as_deref(), Some("stored"));
            seen.push(metadata.modified);
            Ok(true)
        })
        .unwrap();
    let written = Some(Timestamp::local(1_078_058_096));
    assert_eq!(seen, [written, written, None]);
}

#[test]
fn plain_names_of_beta_databases() {
    let mut db = sample("#b.cab");
    db.stream("b.cab", cabinet(&[("f3", b"three")]));
    let mut compound = db.compound();
    compound.class = BETA_PACKAGE;
    let data = compound.build();
    assert!(is_msi_package(&data));
    assert_eq!(list(&open(&data).unwrap()), sample_listing());
}

#[test]
fn merge_modules_have_one_cabinet() {
    let mut db = sample("");
    db.tables.retain(|(name, ..)| *name != "Media");
    db.streams.clear();
    let data = first_data();
    db.stream(
        "MergeModule.CABinet",
        cabinet(&[("f1", &data), ("f2", b"two"), ("f3", b"three")]),
    );
    let container = open(&db.build()).unwrap();
    assert_eq!(list(&container), sample_listing()[..3]);
    assert_eq!(container.skipped_entries(), None);
}

#[test]
fn only_packages_are_detected() {
    let good = sample("").build();
    assert!(is_msi_package(&good));
    assert!(!is_msi_package(b""));
    assert!(!is_msi_package(&good[..512]));
    let root = {
        let at = u32::from_le_bytes(good[48..52].try_into().unwrap()) as usize;
        (at + 1) * 512
    };
    // Transform, patch, Word document, no class at all.
    for class in [0x82, 0x86, 0x06, 0] {
        let mut other = good.clone();
        other[root + 80] = class;
        assert!(!is_msi_package(&other));
        assert!(open(&other).is_err());
    }
    for name in SYSTEM_TABLES {
        let mut compound = sample("").compound();
        compound.streams.retain(|(stream, ..)| stream != name);
        assert!(!is_msi_package(&compound.build()), "{name}");
    }
    for at in [0, 26, 28, 30, 32, 57, root + 66] {
        let mut other = good.clone();
        other[at] ^= 1;
        assert!(!is_msi_package(&other), "{at}");
    }
}

#[test]
fn cabinets_and_files_beside_the_package() {
    let data = sample("Data1.cab").build();
    let container = open(&data).unwrap();
    assert_eq!(paths(&container).len(), 3);
    assert_eq!(
        container.skipped_entries().unwrap(),
        "Windows Installer package: cabinets not available: 'Data1.cab'; \
         files in cabinets that are not available: 1"
    );
    let container = open_with(&data, &|name| {
        (name == "Data1.cab").then(|| cabinet(&[("f3", b"three")]))
    })
    .unwrap();
    assert_eq!(list(&container), sample_listing());
    assert_eq!(container.consumed_siblings(), ["Data1.cab"]);
    assert_eq!(container.skipped_entries(), None);

    // Names that lead elsewhere, or back to the package, are not asked for.
    for name in ["..\\x.cab", "a/x.cab", "c:x.cab", "..", "P.MSI"] {
        let data = sample(name).build();
        let container = open_with(&data, &|_| panic!("{name}")).unwrap();
        assert_eq!(paths(&container).len(), 3);
        assert!(
            container
                .skipped_entries()
                .unwrap()
                .contains("not available")
        );
    }

    // Without a cabinet the file itself is wanted, if it is the right one.
    let data = sample("").build();
    for (content, listed) in [(&b"three"[..], 4), (b"other file", 3)] {
        let container = open_with(&data, &|name| {
            (name == "three.txt").then(|| content.to_vec())
        })
        .unwrap();
        assert_eq!(list(&container).len(), listed);
        assert_eq!(container.consumed_siblings().len(), listed - 3);
        assert_eq!(container.skipped_entries().is_none(), listed == 4);
    }
}

#[test]
fn lookups() {
    let mut db = sample("#b.cab");
    db.stream(
        "b.cab",
        cabinet(&[("f3", b"three"), ("extra", b"unlisted")]),
    );
    let container = open(&db.build()).unwrap();
    for (path, data) in list(&container) {
        for path in [path.clone(), path.to_uppercase()] {
            assert!(container.has_file(&path), "{path}");
            assert_eq!(container.read_file(&path).as_deref(), Some(&data[..]));
            assert!(container.replay_matches(&path, &data));
        }
    }
    assert!(container.get_file("_package/icon/X.ico").is_some());
    let cue = |limit| container.read_cue_file("Windows/System32/a.cue", "two.txt", limit);
    assert_eq!(cue(3).as_deref(), Some(&b"two"[..]));
    assert!(cue(2).is_none());
    for path in [
        "",
        "f1",
        "_Package/Cabinet/f1",
        "_Package/Cabinet/",
        "_Package/Cabiné",
    ] {
        assert!(!container.has_file(path), "{path}");
        assert!(container.read_file(path).is_none());
    }
    assert!(
        container
            .skipped_entries()
            .unwrap()
            .ends_with("not in the File table: 1")
    );
}

#[test]
fn a_visit_can_be_stopped() {
    let container = open(&sample("").build()).unwrap();
    for stop in 1..=3 {
        let mut seen = 0;
        container
            .visit(&mut |_| {
                seen += 1;
                Ok(seen < stop)
            })
            .unwrap();
        assert_eq!(seen, stop);
        let failed = container.visit(&mut |_| Err(Error::unsupported("stop")));
        assert!(failed.is_err());
    }
}

#[test]
fn equal_paths_and_keys_that_differ_in_case() {
    let mut db = sample("#b.cab");
    db.stream("b.cab", cabinet(&[("F1", b"upper"), ("F3", b"three")]));
    let files = &mut db.tables[0].2;
    files[1] = row!["F1", "c1", "First File.bin", 5, 2];
    let container = open(&db.build()).unwrap();
    let found = list(&container);
    assert_eq!(found[0].1, first_data());
    // `f2` lost its row; `F3` is `f3`, as nothing else could be.
    assert_eq!(found[1].0, "_Package/Cabinet/f2");
    assert_eq!(
        found[2],
        (
            "Program Files/The App/First File.bin".into(),
            b"upper".to_vec()
        )
    );
    assert_eq!(
        found[3],
        ("Program Files/The App/three.txt".into(), b"three".to_vec())
    );
    assert!(!container.replay_matches(&found[0].0, &found[0].1));
}

#[test]
fn a_missing_member_is_not_taken_for_one_that_differs_in_case() {
    let mut db = sample("missing.cab");
    db.tables[0].2[2] = row!["F1", "c1", "three.txt", 5, 3];
    let container = open(&db.build()).unwrap();
    let found = list(&container);
    assert_eq!(found[0].1, first_data());
    assert_eq!(found.len(), 3);
    let path = "Program Files/The App/three.txt";
    assert!(!container.has_file(path));
    assert_eq!(container.read_file(path), None);
    let message = container.skipped_entries().unwrap();
    let lost = "files in cabinets that are not available: 1";
    assert!(message.contains(lost), "{message}");
}

#[test]
fn members_are_checked_against_the_tables() {
    let mut db = sample("#b.cab");
    db.stream("b.cab", cabinet(&[("f2", b"again")]));
    let hash = |data: &[u8]| -> Vec<i32> {
        let parts = md5(data);
        let parts = parts.chunks_exact(4);
        parts
            .map(|part| i32::from_le_bytes(part.try_into().unwrap()))
            .collect()
    };
    let row = |key: &str, parts: Vec<i32>| {
        let mut row = row![key];
        row.extend(parts.into_iter().map(Cell::Number));
        row
    };
    db.table(
        "MsiFileHash",
        &[
            ("File_", TEXT),
            ("HashPart1", LONG),
            ("HashPart2", LONG),
            ("HashPart3", LONG),
            ("HashPart4", LONG),
        ],
        vec![row("f1", hash(&first_data())), row("f2", hash(b"two"))],
    );
    let container = open(&db.build()).unwrap();
    assert_eq!(
        container.skipped_entries().unwrap(),
        "Windows Installer package: files missing from their cabinet: \
         'Program Files/The App/three.txt'"
    );
    let found = list(&container);
    assert_eq!(found.len(), 4);
    // Two entries have the path, so it does not lead back to one of them.
    for (path, data) in &found {
        let is_repeated = path == "Windows/System32/two.txt";
        assert_eq!(container.replay_matches(path, data), !is_repeated, "{path}");
    }
    let message = container.skipped_entries().unwrap();
    for part in [
        "files of another size than recorded: 'Windows/System32/two.txt'",
        "files that fail their MD5 sum: 'Windows/System32/two.txt'",
        "files stored more than once: 'Windows/System32/two.txt'",
    ] {
        assert!(message.contains(part), "{message}");
    }
}

#[test]
fn damaged_cabinets_leave_out_only_their_files() {
    // A wrong checksum in the first of two cabinets.
    let mut bad = cabinet(&[("f1", &first_data()), ("f2", b"two")]);
    let block = bad.len() - 5003 - 8;
    bad[block] = 1;
    let mut db = sample("#b.cab");
    db.streams[0].1 = bad;
    db.stream("b.cab", cabinet(&[("f3", b"three")]));
    let container = open(&db.build()).unwrap();
    assert_eq!(list(&container), sample_listing()[2..]);
    let message = container.skipped_entries().unwrap();
    assert!(
        message.contains("cabinet 'a.cab': 'Program Files/The App/first file.bin' fails"),
        "{message}"
    );

    let mut db = sample("#b.cab");
    db.stream("b.cab", b"no cabinet".to_vec());
    let container = open(&db.build()).unwrap();
    let found = list(&container);
    assert_eq!(found[3], ("_Package/b.cab".into(), b"no cabinet".to_vec()));
    assert!(
        container
            .skipped_entries()
            .unwrap()
            .contains("unreadable cabinets: 'b.cab'")
    );
}

#[test]
fn unreadable_tables_leave_the_keys_as_names() {
    for table in ["File", "Component", "Directory"] {
        let mut compound = sample("").compound();
        let stream = compound.streams.iter_mut().find(|(name, ..)| name == table);
        stream.unwrap().2.push(0);
        let container = open(&compound.build()).unwrap();
        assert_eq!(
            paths(&container),
            [
                "_Package/Cabinet/f1",
                "_Package/Cabinet/f2",
                "_Package/Icon/x.ico"
            ]
        );
        assert!(container.has_file("_Package/Cabinet/F1"));
        assert_eq!(
            container.skipped_entries().unwrap(),
            "Windows Installer package: unreadable tables: 'File, Component or Directory'"
        );
    }
    let mut db = sample("");
    db.tables[3].1[1].0 = "Last";
    let container = open(&db.build()).unwrap();
    assert_eq!(paths(&container), ["_Package/a.cab", "_Package/Icon/x.ico"]);
}

#[test]
fn directories() {
    let mut db = sample("");
    db.tables[1].2.clear();
    db.tables[0].2.clear();
    let mut expect = Vec::new();
    let cases = [
        ("Loop1", "a/a2"),
        ("Dots", "_/_/up"),
        ("Drive", "C/x"),
        ("Alone", "x"),
        ("NoSuch", "NoSuch"),
        ("WindowsVolume", ""),
        ("Self", ""),
        ("Colon", "Program Files/The App/target"),
        ("Same", "Program Files/The App"),
        ("NoLong", "Program Files/The App/SHORT"),
        ("StartupFolder.1.2", "Start Menu/Programs/Startup"),
    ];
    let mut members = Vec::new();
    let names: Vec<_> = (0..cases.len()).map(|n| format!("f{n}")).collect();
    for (name, (key, path)) in names.iter().zip(cases) {
        db.tables[0].2.push(row![name.as_str(), key, "f", 1, 1]);
        db.tables[1].2.push(row![key, key]);
        members.push((name.as_str(), &b"."[..]));
        expect.push(if path.is_empty() {
            "f".to_string()
        } else {
            format!("{path}/f")
        });
    }
    db.tables[2].2.extend([
        row!["Loop1", "Loop2", "a2"],
        row!["Loop2", "Loop1", "a"],
        row!["Dots", "TARGETDIR", "..\\..\\.\\\\up"],
        row!["Drive", "TARGETDIR", "C|C\\x"],
        row!["Alone", "Missing", "x"],
        row!["Self", "Self", "self"],
        row!["Colon", "APP", "target:a|b"],
        row!["Same", "APP", ".:a|b"],
        row!["NoLong", "APP", "SHORT|"],
    ]);
    db.streams[0].1 = cabinet(&members);
    let container = open(&db.build()).unwrap();
    let found = paths(&container);
    assert_eq!(found[..expect.len()], expect);
    let message = container.skipped_entries().unwrap();
    assert!(
        message.contains("unknown directories: 'NoSuch'"),
        "{message}"
    );
    assert!(message.contains("directories without an end"), "{message}");
}

#[test]
fn file_names_are_made_safe() {
    let names: [(&[u8], &str); 8] = [
        (b"..", "_"),
        (b"/etc/passwd", "etc/passwd"),
        (b"A~1|..\\..\\x", "_/_/x"),
        (b"", "_"),
        (b".", "_"),
        (b"a\0b\n", "a_b_"),
        (b"SHORT|", "SHORT"),
        (b"caf\xE9 \x80", "café €"),
    ];
    for (raw, expected) in names {
        let mut db = sample("");
        db.tables[0].2[1][2] = Cell::Text(raw.to_vec());
        let found = paths(&open(&db.build()).unwrap());
        assert_eq!(found[1], format!("Windows/System32/{expected}"));
    }
}

#[test]
fn code_pages() {
    for (page, raw, expected, known) in [
        (0, &b"\xE9.txt"[..], "é.txt", true),
        (1250, b"\xB3\xF3d\x9F", "łódź", true),
        (1251, b"\xF4\xE0\xE9\xEB", "файл", true),
        (65001, "日本|長い☃".as_bytes(), "長い☃", true),
        // The second bytes are those of `\` and `|`.
        (932, b"\x95\x5C\x83\x7C.txt", "•_ƒ_.txt", false),
        (12345, b"\xE9\\x", "é/x", false),
    ] {
        let mut db = sample("");
        db.page = page;
        db.tables[0].2[1][2] = Cell::Text(raw.to_vec());
        let container = open(&db.build()).unwrap();
        assert_eq!(paths(&container)[1], format!("Windows/System32/{expected}"));
        let message = container.skipped_entries().unwrap();
        let unsupported = format!("unsupported code page {page}");
        assert_eq!(message.contains(&unsupported), !known, "{message}");
    }
}

#[test]
fn long_texts_and_bad_references() {
    let mut db = sample("");
    // First in the pool, so that all others follow it.
    db.number_of(&vec![b'x'; 70_000]);
    db.wide = true;
    let container = open(&db.build()).unwrap();
    assert_eq!(list(&container)[..2], sample_listing()[..2]);

    let mut compound = sample("").compound();
    for (name, _, data) in &mut compound.streams {
        if name == "Component" {
            data[4] = 0xFF;
            data[5] = 0xFF;
        }
    }
    let container = open(&compound.build()).unwrap();
    let message = container.skipped_entries().unwrap();
    assert!(message.contains("texts that do not exist"), "{message}");

    let mut compound = sample("").compound();
    for (name, _, data) in &mut compound.streams {
        if name == "_StringData" {
            data.truncate(data.len() - 1);
        }
    }
    let message = open(&compound.build()).unwrap().skipped_entries().unwrap();
    assert!(message.contains("texts are missing"), "{message}");
}

#[test]
fn a_huge_name_is_not_repeated_for_every_row() {
    let mut db = sample("");
    let huge = "n".repeat(1 << 20);
    db.tables[0].2 = (0..500)
        .map(|n| row![format!("k{n}").as_str(), "c1", huge.as_str(), 1, 1])
        .collect();
    let container = open(&db.build()).unwrap();
    assert_eq!(container.files.len(), 500);
    assert!(container.files.iter().all(|file| file.path.len() < 4096));
}

#[test]
fn rows_that_share_a_long_key_are_bounded() {
    let mut db = sample("");
    db.wide = true;
    let long = db.number_of(&[b'c'; 2048]).to_le_bytes();
    let mut compound = db.compound();
    compound.sector = 4096;
    let rows = 1 << 16;
    for (name, _, data) in &mut compound.streams {
        if name == "File" {
            *data = long[..3].repeat(rows);
            data.extend(long[..3].repeat(rows));
            data.resize(rows * 15, 0);
        }
    }
    let container = open(&compound.build()).unwrap();
    assert!(container.files.len() < rows / 2);
    let message = container.skipped_entries().unwrap();
    assert!(message.contains("rows of the File table"), "{message}");
}

#[test]
fn only_possible_table_names_are_decoded() {
    let mut db = sample("");
    // Decoding any part of it would report the code page.
    db.page = 932;
    let long = db.number_of(&[0x81; 200]) as u16;
    let mut compound = db.compound();
    for (name, _, data) in &mut compound.streams {
        if name == "_Tables" {
            data.extend(long.to_le_bytes().repeat(100));
        }
    }
    let container = open(&compound.build()).unwrap();
    assert_eq!(list(&container)[..2], sample_listing()[..2]);
    let message = container.skipped_entries().unwrap();
    assert!(!message.contains("code page"), "{message}");
}

#[test]
fn streams_that_share_sectors_are_bounded() {
    let mut db = sample("");
    db.stream("big", vec![7; 200_000]);
    for index in 0..600 {
        db.stream(&format!("s{index}"), vec![1]);
    }
    let mut data = db.build();
    // Every small stream becomes another name of the big one.
    let directory = (u32::from_le_bytes(data[48..52].try_into().unwrap()) as usize + 1) * 512;
    let entries = data[directory..].chunks_exact(128).take(700);
    let big = entries
        .clone()
        .position(|entry| entry[120..124] == 200_000u32.to_le_bytes())
        .unwrap();
    let place = data[directory + big * 128 + 116..][..8].to_vec();
    for index in big + 1..=big + 600 {
        data[directory + index * 128 + 116..][..8].copy_from_slice(&place);
    }
    let container = open(&data).unwrap();
    let total: usize = container.plain.iter().map(|plain| plain.data.len()).sum();
    assert!(total <= 16 * 1024 * 1024, "{total}");
    assert!(container.skipped_entries().unwrap().contains(LIMIT));
}

#[test]
fn a_truncated_package_gives_what_is_there() {
    let mut db = sample("#b.cab");
    let content = first_data();
    db.stream("b.cab", cabinet(&[("f3", &content)]));
    let mut data = db.build();
    let entry = (0..data.len() / 128)
        .map(|index| index * 128)
        .filter(|&at| data[at + 66] == 2)
        .find(|&at| decode_units(&data[at..at + 64]) == "b.cab")
        .unwrap();
    // Move the cabinet behind everything else, the FAT included.
    let fat = (u32::from_le_bytes(data[76..80].try_into().unwrap()) as usize + 1) * 512;
    let start = u32::from_le_bytes(data[entry + 116..entry + 120].try_into().unwrap());
    let len = u32::from_le_bytes(data[entry + 120..entry + 124].try_into().unwrap()) as usize;
    let from = (start as usize + 1) * 512;
    let sectors = len.div_ceil(512);
    let to = data.len() / 512 - 1;
    assert!(to + sectors < 128);
    data.extend_from_within(from..from + sectors * 512);
    put32(&mut data, entry + 116, to as u32);
    for at in to..to + sectors {
        let last = at + 1 == to + sectors;
        put32(
            &mut data,
            fat + at * 4,
            if last { END } else { at as u32 + 1 },
        );
    }

    let container = open(&data).unwrap();
    assert_eq!(list(&container)[2].1, content);
    // The last sector may be cut short.
    let used = data.len() - sectors * 512 + len;
    assert_eq!(list(&open(&data[..used]).unwrap()).len(), 4);
    let container = open(&data[..used - 1000]).unwrap();
    let mut expected = sample_listing();
    expected.remove(2);
    assert_eq!(list(&container), expected);
    let message = container.skipped_entries().unwrap();
    assert!(message.contains("streams cut short: 'b.cab'"), "{message}");
    assert!(
        message.contains("'Program Files/The App/three.txt'"),
        "{message}"
    );
}

fn decode_units(raw: &[u8]) -> String {
    let units: Vec<u16> = raw
        .chunks_exact(2)
        .map(|unit| u16::from_le_bytes([unit[0], unit[1]]))
        .take_while(|&unit| unit != 0)
        .collect();
    compound::decode_name(&units).0
}

// The reader must end, without a panic, whatever the bytes are.
#[test]
fn damage_anywhere_is_survived() {
    let mut db = sample("#b.cab");
    db.stream("b.cab", cabinet(&[("f3", b"three")]));
    let good = db.build();
    let try_open = |data: &[u8]| {
        if let Ok(container) = open(data) {
            let _ = container.visit(&mut |_| Ok(true));
            let _ = container.skipped_entries();
        }
    };
    for len in (0..good.len()).step_by(37) {
        try_open(&good[..len]);
    }
    for at in 0..good.len() {
        for value in [0, 1, 0x7F, 0xFF] {
            let mut bad = good.clone();
            bad[at] = value;
            try_open(&bad);
        }
    }
    for at in (0..good.len() - 4).step_by(4) {
        for value in [0u32, 1, 2, END, u32::MAX, 0x7FFF_FFFF] {
            let mut bad = good.clone();
            put32(&mut bad, at, value);
            try_open(&bad);
        }
    }
}

#[test]
fn names_of_streams() {
    for (units, name) in [
        (&[0x4840, 0x3F7F, 0x4164, 0x422F, 0x4836][..], "_Tables"),
        (&[0x4840, 0x430F, 0x422F], "File"),
        (&[0x5, 0x41], "\u{5}A"),
        (
            &[
                0x4216, 0x42B5, 0x3DA8, 0x41F2, 0x43F8, 0x47A8, 0x3A8C, 0x430B, 0x4231, 0x4837,
            ],
            MODULE_CABINET,
        ),
    ] {
        let decoded = compound::decode_name(units);
        assert_eq!(decoded, (name.to_string(), units[0] == 0x4840));
        assert_eq!(encode_name(name, decoded.1, units[0] == 5), units);
    }
}

#[test]
fn depth_is_respected() {
    let data = sample("").build();
    let opened = MsiContainer::from_bytes_with_siblings(&data, String::new(), 0, "", &|_| None);
    assert!(matches!(opened, Err(Error::MaxDepthExceeded)));
}

#[test]
fn streams_cost_what_there_is_of_them() {
    let mut db = sample("");
    db.stream("big", vec![7; 5 << 20]);
    for index in 0..5 {
        db.stream(&format!("bad{index}"), vec![1; 4096 + index]);
    }
    db.stream("good", vec![2; 5000]);
    let mut data = db.build();
    // Damaged sizes, each the whole file as far as the budget can tell.
    let directory = (u32::from_le_bytes(data[48..52].try_into().unwrap()) as usize + 1) * 512;
    let mut changed = 0;
    for entry in data[directory..].chunks_exact_mut(128) {
        let size = u32::from_le_bytes(entry[120..124].try_into().unwrap());
        if (4096..4101).contains(&size) && entry[66] == 2 {
            entry[120..124].copy_from_slice(&[0xFF; 4]);
            changed += 1;
        }
    }
    assert_eq!(changed, 5);
    let container = open(&data).unwrap();
    let message = container.skipped_entries().unwrap();
    assert!(
        message.contains("cut short") && !message.contains(LIMIT),
        "{message}"
    );
    assert!(container.plain.iter().any(|plain| plain.data == [2; 5000]));
}
