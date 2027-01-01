use super::*;
use crate::compat::{ToString, vec};
use crate::formats::common::crc32::crc32;

const BASE: usize = 1024;
const NONE: u32 = u32::MAX;

fn words(values: &[u32]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect()
}

#[derive(Clone, Copy)]
enum End {
    Final,
    Flushed,
    FinalShort,
}

fn deflate(data: &[u8], end: End) -> Vec<u8> {
    let len = u16::try_from(data.len()).unwrap();
    let mut out = vec![u8::from(!matches!(end, End::Flushed))];
    out.extend(len.to_le_bytes());
    if !matches!(end, End::FinalShort) {
        out.extend((!len).to_le_bytes());
    }
    out.extend(data);
    if matches!(end, End::Flushed) {
        out.extend(b"\x00\x00\x00\xFF\xFF");
    }
    out
}

fn zlib(data: &[u8]) -> Vec<u8> {
    [&b"\x78\xDA"[..], &deflate(data, End::Flushed)].concat()
}

fn packed(stream: &[u8]) -> Vec<u8> {
    let mut out = words(&[u32::try_from(stream.len()).unwrap() | (1 << 31)]);
    out.extend(stream);
    out
}

fn stored(data: &[u8]) -> Vec<u8> {
    let mut out = words(&[u32::try_from(data.len()).unwrap()]);
    out.extend(data);
    out
}

fn stub() -> Vec<u8> {
    let mut stub = vec![0xAA; BASE];
    stub[..2].copy_from_slice(b"MZ");
    stub
}

fn sealed(mut file: Vec<u8>, sum: impl Fn(&[u8]) -> u32) -> Vec<u8> {
    let sum = sum(&file);
    file.extend(sum.to_le_bytes());
    file
}

// A generation A installer; `script` is compressed.
fn first_a(script: &[u8], data: &[u8], flags: u32) -> Vec<u8> {
    let script_len = u32::try_from(script.len()).unwrap();
    let script = zlib(script);
    let mut file = stub();
    file.extend(words(&[0xDEAD_BEEC | flags]));
    file.extend(b"NullSoftInst");
    file.extend(words(&[
        u32::try_from(script.len()).unwrap(),
        script_len,
        u32::try_from(script.len() + data.len()).unwrap(),
    ]));
    file.extend(script);
    file.extend(data);
    sealed(file, |file| front::adler32(file, 1))
}

fn first_b(script: &[u8], data: &[u8], flags: u32) -> Vec<u8> {
    let item = packed(&zlib(script));
    let mut file = stub();
    file.extend(words(&[flags, 0xDEAD_BEEF]));
    file.extend(b"NullSoftInst");
    file.extend(words(&[
        u32::try_from(script.len()).unwrap(),
        u32::try_from(data.len()).unwrap(),
        u32::try_from(32 + data.len() + item.len() + 4).unwrap(),
    ]));
    file.extend(data);
    file.extend(item);
    sealed(file, |file| front::adler32(file, 0))
}

// `body` is all that follows the first header.
fn first_c(script_len: usize, body: &[u8], flags: u32) -> Vec<u8> {
    let mut file = stub();
    file.extend(words(&[flags, 0xDEAD_BEEF]));
    file.extend(b"NullsoftInst");
    file.extend(words(&[
        u32::try_from(script_len).unwrap(),
        u32::try_from(28 + body.len() + 4).unwrap(),
    ]));
    file.extend(body);
    sealed(file, |file| crc32(&file[512..]))
}

fn open(file: &[u8]) -> Result<NsisContainer> {
    NsisContainer::from_bytes_with_siblings(file, "x.exe".into(), 1, "x.exe", &|_| None)
}

type Row = (String, Vec<u8>, String, Option<i64>);

fn rows(container: &NsisContainer) -> Vec<Row> {
    let mut rows = Vec::new();
    container
        .visit(&mut |entry| {
            let metadata = entry.metadata.cloned().unwrap_or_default();
            rows.push((
                entry.path.strip_prefix("x.exe/").unwrap().to_string(),
                entry.data.to_vec(),
                metadata.compression_method.unwrap_or_default(),
                metadata.modified.map(|time| time.seconds),
            ));
            Ok(true)
        })
        .unwrap();
    rows
}

fn paths(container: &NsisContainer) -> Vec<String> {
    rows(container).into_iter().map(|row| row.0).collect()
}

#[derive(Clone, Copy, PartialEq)]
enum Icon {
    // Position in front of the item.
    Data,
    Fixed,
    Sized,
    List,
    Records,
}

// The tables of `docs/nsis/header.md`, section 2, with the byte that stands
// for `$INSTDIR`.
struct Compact {
    name: &'static str,
    generation: char,
    fixed: usize,
    sections: (usize, usize, usize),
    entries: (usize, usize),
    pages: usize,
    folder: u32,
    file: u32,
    uninstaller: u32,
    // Words with the name, the data offset, the icon position and its length.
    words: (usize, usize, usize, usize),
    icon: Icon,
    folder_code: &'static [u8],
}

#[rustfmt::skip]
const LAYOUTS: [Compact; 15] = [
    Compact { name: "1.1", generation: 'A', fixed: 184, sections: (44, 76, 0), entries: (45, 28), pages: 0, folder: 1, file: 3, uninstaller: 0, words: (42, 43, 0, 0), icon: Icon::Data, folder_code: b"$INSTDIR" },
    Compact { name: "1.2", generation: 'B', fixed: 120, sections: (19, 20, 2), entries: (20, 28), pages: 0, folder: 3, file: 5, uninstaller: 0, words: (21, 22, 23, 0), icon: Icon::Fixed, folder_code: b"$INSTDIR" },
    Compact { name: "1.3", generation: 'B', fixed: 148, sections: (19, 20, 2), entries: (20, 24), pages: 0, folder: 3, file: 5, uninstaller: 0, words: (21, 22, 23, 0), icon: Icon::Fixed, folder_code: b"$INSTDIR" },
    Compact { name: "1.5", generation: 'B', fixed: 160, sections: (19, 20, 2), entries: (20, 24), pages: 0, folder: 3, file: 4, uninstaller: 0, words: (21, 22, 23, 0), icon: Icon::Fixed, folder_code: b"$INSTDIR" },
    Compact { name: "1.7", generation: 'C', fixed: 248, sections: (59, 20, 2), entries: (13, 24), pages: 0, folder: 11, file: 17, uninstaller: 0, words: (55, 56, 57, 0), icon: Icon::Fixed, folder_code: b"\xF3" },
    Compact { name: "1.96", generation: 'C', fixed: 236, sections: (56, 20, 2), entries: (13, 24), pages: 0, folder: 13, file: 20, uninstaller: 60, words: (0, 52, 53, 54), icon: Icon::Sized, folder_code: b"\xF3" },
    Compact { name: "1.98", generation: 'C', fixed: 240, sections: (56, 20, 2), entries: (13, 24), pages: 0, folder: 14, file: 21, uninstaller: 61, words: (0, 52, 53, 54), icon: Icon::Sized, folder_code: b"\xF3" },
    Compact { name: "2.0a1", generation: 'C', fixed: 240, sections: (56, 24, 2), entries: (13, 24), pages: 0, folder: 14, file: 21, uninstaller: 61, words: (0, 52, 53, 54), icon: Icon::Sized, folder_code: b"\xF3" },
    Compact { name: "2.0a2", generation: 'C', fixed: 244, sections: (57, 24, 2), entries: (13, 24), pages: 0, folder: 14, file: 21, uninstaller: 62, words: (0, 54, 0, 55), icon: Icon::List, folder_code: b"\xF3" },
    Compact { name: "2.0a3", generation: 'C', fixed: 148, sections: (33, 24, 2), entries: (2, 24), pages: 0, folder: 14, file: 21, uninstaller: 62, words: (0, 30, 0, 31), icon: Icon::List, folder_code: b"\xF2" },
    Compact { name: "2.0a6", generation: 'C', fixed: 160, sections: (33, 24, 2), entries: (1, 24), pages: 0, folder: 14, file: 21, uninstaller: 62, words: (0, 30, 0, 31), icon: Icon::List, folder_code: b"\xF1" },
    Compact { name: "2.0a7", generation: 'C', fixed: 152, sections: (33, 24, 2), entries: (3, 24), pages: 0, folder: 14, file: 21, uninstaller: 63, words: (0, 30, 0, 31), icon: Icon::List, folder_code: b"\xF1" },
    Compact { name: "2.0b0", generation: 'C', fixed: 148, sections: (33, 24, 3), entries: (2, 28), pages: 24, folder: 14, file: 21, uninstaller: 66, words: (0, 30, 0, 31), icon: Icon::Records, folder_code: b"\xF1" },
    Compact { name: "2.0b2", generation: 'C', fixed: 148, sections: (33, 24, 3), entries: (2, 28), pages: 28, folder: 12, file: 20, uninstaller: 65, words: (0, 30, 0, 31), icon: Icon::Records, folder_code: b"\xF1" },
    Compact { name: "2.0b4p", generation: 'C', fixed: 252, sections: (59, 24, 3), entries: (2, 28), pages: 28, folder: 11, file: 20, uninstaller: 63, words: (0, 57, 0, 58), icon: Icon::Records, folder_code: b"\xFD\x16\xF0" },
];

// 2001-09-09 01:46:40 UTC.
const SECONDS: i64 = 1_000_000_000;

fn time() -> [u32; 2] {
    let ticks = u64::try_from(SECONDS + 11_644_473_600).unwrap() * 10_000_000;
    [(ticks >> 32) as u32, ticks as u32]
}

const SMALL: &[u8] = b"small file";
const LARGE: &[u8] = &[7; 1000];
const REMOVER: &[u8] = b"data of the uninstaller";
const ICON_AT: usize = 0x80;

// An installer with two files and an uninstaller, and the uninstaller.
fn compact_installer(layout: &Compact, solid: bool) -> (Vec<u8>, Vec<u8>) {
    let old = layout.generation != 'C';
    let compress = |data: &[u8]| {
        if solid {
            stored(data)
        } else if old {
            packed(&zlib(data))
        } else if layout.name == "1.7" {
            packed(&deflate(data, End::Flushed))
        } else {
            packed(&deflate(data, End::FinalShort))
        }
    };
    let icon_len = if layout.icon == Icon::Data { 734 } else { 744 };
    let icon = vec![0x1C; icon_len];
    let at = u32::try_from(ICON_AT).unwrap();
    let len = u32::try_from(icon_len).unwrap();
    let block = match layout.icon {
        Icon::Data | Icon::Fixed | Icon::Sized => icon.clone(),
        Icon::List => [words(&[1, len, at]), icon.clone()].concat(),
        Icon::Records => [words(&[len, at]), icon.clone(), words(&[0])].concat(),
    };

    let mut data = stored(SMALL);
    let large = u32::try_from(data.len()).unwrap();
    data.extend(compress(LARGE));
    let remover = u32::try_from(data.len()).unwrap();
    if layout.icon == Icon::Data {
        data.extend(words(&[at]));
    }
    data.extend(compress(&block));
    data.extend(compress(REMOVER));

    let mut strings = vec![0];
    let mut string = |parts: &[&[u8]]| {
        let at = u32::try_from(strings.len()).unwrap();
        strings.extend(parts.concat());
        strings.push(0);
        at
    };
    let root = string(&[layout.folder_code]);
    let folder = string(&[layout.folder_code, b"\\Sub dir"]);
    let small = string(&[b"small.txt"]);
    let large_name = string(&[b"LARGE.BIN"]);
    let remover_name = string(&[b"remove.exe"]);

    let mut fixed = vec![0; layout.fixed / 4];
    let [high, low] = time();
    let times = if old { [high, low] } else { [low, high] };
    let mut entries = vec![
        [layout.folder, root, 1, 0, 0, 0, 0],
        [layout.file, 1, small, 0, times[0], times[1], 0],
        [layout.folder, folder, 1, 0, 0, 0, 0],
        [layout.file, 1, large_name, large, NONE, NONE, 0],
    ];
    if layout.uninstaller != 0 {
        entries.push([layout.uninstaller, remover_name, 0, 0, 0, 0, 0]);
    } else {
        fixed[layout.words.0] = remover_name;
    }
    entries.push([0; 7]);
    let count = u32::try_from(entries.len()).unwrap();

    fixed[layout.words.1] = remover;
    if layout.words.2 != 0 {
        fixed[layout.words.2] = at;
    }
    if layout.words.3 != 0 {
        fixed[layout.words.3] = u32::try_from(block.len()).unwrap();
    }
    fixed[layout.sections.0] = 1;
    fixed[layout.entries.0] = count;
    let mut section = vec![0; layout.sections.1 / 4];
    if layout.sections.2 != 0 {
        section[layout.sections.2 + 1] = count - 1;
    }
    let mut script = words(&fixed);
    script.extend(words(&section));
    if layout.pages != 0 {
        script[16..20].copy_from_slice(&1u32.to_le_bytes());
        script.extend(vec![0; layout.pages]);
    }
    for entry in &entries {
        script.extend(words(&entry[..layout.entries.1 / 4]));
    }
    script.extend(strings);

    // From 2.0b4 on, bit 2 says that there is no checksum.
    let file = match layout.generation {
        'A' => first_a(&script, &data, 1),
        'B' => first_b(&script, &data, 1),
        _ if solid => {
            let mut stream = words(&[u32::try_from(script.len()).unwrap()]);
            stream.extend(&script);
            stream.extend(data);
            first_c(script.len(), &deflate(&stream, End::FinalShort), 1)
        }
        _ => {
            let mut body = compress(&script);
            body.extend(data);
            first_c(script.len(), &body, 1)
        }
    };
    let mut program = stub();
    program[ICON_AT..ICON_AT + icon_len].copy_from_slice(&icon);
    program.extend(REMOVER);
    (file, program)
}

fn check_compact(layout: &Compact, solid: bool) {
    let name = layout.name;
    let (mut file, program) = compact_installer(layout, solid);
    if name == "2.0b4p" {
        // Its bit 0 means that the file is an uninstaller.
        file[BASE] = 0;
        let end = file.len() - 4;
        let sum = crc32(&file[512..end]);
        file[end..].copy_from_slice(&sum.to_le_bytes());
    }
    assert!(is_nsis_installer(&file), "{name}");
    let container = open(&file).unwrap();
    let found = rows(&container);
    assert_eq!(container.skipped_entries(), None, "{name}");
    let method = "deflate".to_string();
    let small = if solid { &method } else { "stored" };
    assert_eq!(found.len(), 3, "{name}");
    let small = (
        "small.txt".into(),
        SMALL.into(),
        small.into(),
        Some(SECONDS),
    );
    assert_eq!(found[0], small, "{name}");
    let large = (
        "Sub dir/LARGE.BIN".into(),
        LARGE.into(),
        method.clone(),
        None,
    );
    assert_eq!(found[1], large, "{name}");
    let remover = ("remove.exe".into(), program, method, None);
    assert_eq!(found[2], remover, "{name}");
    // Lookups, in any order and any case.
    for row in found.iter().rev() {
        let path = row.0.to_uppercase();
        assert!(container.has_file(&path));
        assert_eq!(container.read_file(&path).unwrap(), row.1, "{name}");
        assert!(container.replay_matches(&row.0, &row.1));
    }
    assert!(container.read_file("small").is_none());
}

#[test]
fn compact_layouts() {
    for layout in &LAYOUTS {
        check_compact(layout, false);
        if layout.generation == 'C' && layout.name != "1.7" {
            check_compact(layout, true);
        }
    }
}

// Installers of the first two generations have the script header or its
// length elsewhere, so every prefix takes another way out.
#[test]
fn truncated_installers_do_not_panic() {
    for (index, layout) in LAYOUTS.iter().enumerate() {
        let (file, _) = compact_installer(layout, index % 2 == 0 && layout.generation == 'C');
        for len in (BASE..file.len()).step_by(3) {
            let Ok(container) = open(&file[..len]) else {
                continue;
            };
            let found = rows(&container);
            assert!(found.len() <= 4);
            assert!(
                container.skipped_entries().is_some(),
                "{} {len}",
                layout.name
            );
        }
    }
}

#[test]
fn lost_script_headers_leave_unnamed_items() {
    // In generation B it is the last item.
    let (file, _) = compact_installer(&LAYOUTS[2], false);
    let script_at = u32::from_le_bytes(*file[BASE + 24..].first_chunk().unwrap());
    let script_at = BASE + 32 + usize::try_from(script_at).unwrap();
    let container = open(&file[..script_at + 20]).unwrap();
    let found = rows(&container);
    assert_eq!(found.len(), 4);
    assert_eq!((&*found[0].0, &*found[0].1), ("data/0001.bin", SMALL));
    assert_eq!((&*found[1].0, &*found[1].1), ("data/0002.bin", LARGE));
    let message = container.skipped_entries().unwrap();
    assert!(
        message.contains("end of the installer is missing"),
        "{message}"
    );
    assert!(message.contains("no names"), "{message}");

    // Damaged, in front of the items.
    let (mut file, _) = compact_installer(&LAYOUTS[13], false);
    file[BASE + 32] = 0xFF;
    let container = open(&file).unwrap();
    assert_eq!(paths(&container).len(), 4);
    let message = container.skipped_entries().unwrap();
    assert!(message.contains("checksum"), "{message}");
}

#[test]
fn a_damaged_item_is_left_out() {
    let (mut file, _) = compact_installer(&LAYOUTS[2], false);
    // The zlib header of the second item.
    let at = BASE + 32 + 4 + SMALL.len() + 4;
    assert_eq!(file[at], 0x78);
    file[at] = 0;
    let container = open(&file).unwrap();
    assert_eq!(paths(&container), ["small.txt", "remove.exe"]);
    let message = container.skipped_entries().unwrap();
    assert!(
        message.contains("'Sub dir/LARGE.BIN' has damaged"),
        "{message}"
    );
    assert!(container.read_file("Sub dir/LARGE.BIN").is_none());
}

#[test]
fn detection_is_strict() {
    let (file, _) = compact_installer(&LAYOUTS[13], false);
    assert!(is_nsis_installer(&file));
    assert!(is_nsis_installer(&file[..BASE + 28]));
    assert!(!is_nsis_installer(&file[..BASE + 27]));
    let changed = |at: usize, value: u8| {
        let mut file = file.clone();
        file[at] = value;
        is_nsis_installer(&file)
    };
    assert!(!changed(0, b'N'));
    assert!(changed(BASE, 13));
    assert!(!changed(BASE, 16));
    assert!(!changed(BASE + 4, 0xEE));
    // The older text needs a header of its own kind.
    let mut older = file.clone();
    older[BASE + 12] = b'S';
    older[BASE + 28..BASE + 32].fill(0);
    assert!(!is_nsis_installer(&older));
    // Not on a sector boundary.
    assert!(!is_nsis_installer(&[b"MZ", &file[..]].concat()));
    // No script header.
    let mut empty = file;
    empty[BASE + 20..BASE + 24].fill(0);
    assert!(!is_nsis_installer(&empty));
    assert!(open(&empty).is_err());
    assert!(open(b"").is_err());
}

// A program whose last section ends at `end`.
fn program(end: usize) -> Vec<u8> {
    let mut file = vec![0; end];
    file[..2].copy_from_slice(b"MZ");
    file[60] = 64;
    file[64..68].copy_from_slice(b"PE\0\0");
    file[70] = 1;
    file[84] = 224;
    file[88..90].copy_from_slice(&0x010Bu16.to_le_bytes());
    let section = 88 + 224;
    file[section + 16..section + 20].copy_from_slice(&512u32.to_le_bytes());
    file[section + 20..section + 24]
        .copy_from_slice(&u32::try_from(end - 512).unwrap().to_le_bytes());
    file
}

// Of a program that carries another archive, with an installer stored in it.
#[test]
fn installers_inside_an_archive_are_not_its_program() {
    let (installer, _) = compact_installer(&LAYOUTS[13], false);
    let installer = &installer[BASE..];
    assert!(is_nsis_installer(&[&program(1024), installer].concat()));
    // The program may end anywhere before the installer.
    let mut padded = program(1000);
    padded.resize(1024, 0);
    padded.extend(installer);
    assert!(is_nsis_installer(&padded));
    let mut carrier = program(1024);
    carrier.resize(2048, b'P');
    carrier.extend(installer);
    assert!(!is_nsis_installer(&carrier));
}

#[test]
fn an_installer_without_files_is_reported() {
    let container = open(&Table::default().installer(0)).unwrap();
    assert!(container.members.is_empty());
    let message = container.skipped_entries().unwrap();
    assert!(message.contains("lists no files"), "{message}");
}

// Without decoding what comes before each again.
#[test]
fn lookups_in_order_go_on_in_a_solid_stream() {
    const FILES: u32 = 40;
    let data = |number: u32| vec![number as u8; 1000];
    let mut table = Table::default();
    for number in 0..FILES {
        let name = table.string(format!("{number}").as_bytes());
        table.file(name, number * 1004);
    }
    let script = table.script();
    let mut body = stored(&script);
    for number in 0..FILES {
        body.extend(stored(&data(number)));
    }
    let container = open(&first_c(script.len(), &deflate(&body, End::Final), 0)).unwrap();
    assert!(matches!(container.area, Area::Solid { .. }));
    let work = || container.lookup_work.load(Ordering::Relaxed);
    let before = work();
    for number in 0..FILES {
        assert_eq!(
            container.read_file(&format!("{number}")).unwrap(),
            data(number)
        );
    }
    // Once for the first file and once for all others.
    assert!((before - work()) as u64 * LOOKUP_UNIT <= 2 * (body.len() as u64 + LOOKUP_UNIT));
    // Back to the start, and no work for the same file again.
    assert_eq!(container.read_file("0").unwrap(), data(0));
    let before = work();
    for _ in 0..10 {
        assert_eq!(container.read_file("0").unwrap(), data(0));
    }
    assert_eq!(work(), before);
}

#[test]
fn depth_is_checked() {
    let opened = NsisContainer::from_bytes_with_siblings(b"MZ", "x".into(), 0, "x", &|_| None);
    assert!(matches!(opened, Err(Error::MaxDepthExceeded)));
}

// =============================================================================
// Block table
// =============================================================================

struct Table {
    strings: Vec<u8>,
    language: Vec<u32>,
    entries: Vec<[u32; 7]>,
    pair: usize,
    // At the end of the fixed structure.
    last: [u32; 2],
    section: usize,
}

impl Default for Table {
    fn default() -> Self {
        Self {
            strings: vec![0],
            language: Vec::new(),
            entries: Vec::new(),
            pair: 8,
            last: [0; 2],
            section: 1048,
        }
    }
}

impl Table {
    fn string(&mut self, bytes: &[u8]) -> u32 {
        let at = u32::try_from(self.strings.len()).unwrap();
        self.strings.extend(bytes);
        self.strings.push(0);
        at
    }

    fn wide(&mut self, units: &[u16]) -> u32 {
        if self.strings.len() == 1 {
            self.strings.push(0);
        }
        let at = u32::try_from(self.strings.len() / 2).unwrap();
        for unit in units.iter().chain(&[0]) {
            self.strings.extend(unit.to_le_bytes());
        }
        at
    }

    fn folder(&mut self, name: u32) {
        self.entries.push([11, name, 1, 0, 0, 0, 0]);
    }

    fn file(&mut self, name: u32, offset: u32) {
        self.entries.push([20, 0, name, offset, 0, 0, 0]);
    }

    fn script(&self) -> Vec<u8> {
        let fixed = 4 + 8 * self.pair + 16;
        let sections = fixed + 64;
        let entries = sections + self.section;
        let strings = entries + self.entries.len() * 28;
        let languages = strings + self.strings.len();
        let table = 10 + self.language.len() * 4;
        let end = languages + 2 * table;
        let mut script = vec![0; 4];
        let count = self.entries.len();
        for (offset, count) in [
            (fixed, 1),
            (sections, 1),
            (entries, count),
            (strings, 0),
            (languages, 2),
            (end, 0),
            (0, 0),
            (0, 0),
        ] {
            script.extend((offset as u32).to_le_bytes());
            script.resize(script.len() + self.pair - 8, 0);
            script.extend((count as u32).to_le_bytes());
        }
        script.resize(fixed - 8, 0);
        script.extend(words(&self.last));
        script.resize(entries, 0);
        for entry in &self.entries {
            script.extend(words(entry));
        }
        script.extend(&self.strings);
        for (code, unit) in [(1053u16, 0), (1033, 1)] {
            script.extend(code.to_le_bytes());
            script.extend([0; 8]);
            script.extend(
                self.language
                    .iter()
                    .flat_map(|&at| (at * unit).to_le_bytes()),
            );
        }
        script
    }

    // With `count` items that each hold their number.
    fn installer(&self, count: u8) -> Vec<u8> {
        let script = self.script();
        let mut body = packed(&deflate(&script, End::Final));
        for number in 0..count {
            body.extend(stored(&[number]));
        }
        first_c(script.len(), &body, 0)
    }

    fn paths(&self, count: u8) -> Vec<String> {
        let container = open(&self.installer(count)).unwrap();
        let paths = paths(&container);
        assert_eq!(container.skipped_entries(), None);
        paths
    }
}

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

#[test]
fn escape_codes_of_8_bit_strings() {
    // Version, `$PLUGINSDIR`, `$SMPROGRAMS`, language string 1 and a literal.
    type Version = (&'static str, [&'static [u8]; 3], u8);
    let versions: [Version; 4] = [
        (
            "2.0b4",
            [b"\xFD\x1C\xF0", b"\xFD\x1E\xF0", b"\xFE\xFE\xFF"],
            0xFF,
        ),
        (
            "2.0rc1",
            [b"\xFC\x1B\x80", b"\xFD\x02\x17", b"\xFE\xFE\xFF"],
            0xFF,
        ),
        (
            "2.46",
            [b"\xFD\x9A\x80", b"\xFE\x02\x17", b"\xFF\x81\x80"],
            0xFC,
        ),
        (
            "3.0",
            [b"\x03\x9A\x80", b"\x02\x02\x17", b"\x01\x81\x80"],
            0x04,
        ),
    ];
    for (version, [plugins, programs, language], literal) in versions {
        let mut table = Table {
            section: if version == "2.0b4" { 24 } else { 1048 },
            ..Table::default()
        };
        let folder = table.string(plugins);
        let name = table.string(b"a.txt");
        table.folder(folder);
        table.file(name, 0);
        let folder = table.string(&[programs, b"\\x"].concat());
        table.folder(folder);
        table.file(name, 5);
        let name = table.string(&[&[literal, 0xFD, b' '][..], language].concat());
        table.file(name, 10);
        let word = table.string(b"word");
        table.language = vec![0, word];
        let paths = table.paths(3);
        let want = [
            "$PLUGINSDIR/a.txt",
            "$SMPROGRAMS/x/a.txt",
            "$SMPROGRAMS/x/\u{FD} word",
        ];
        assert_eq!(paths, want, "{version}");
    }
}

#[test]
fn escape_codes_of_wide_strings() {
    // First code, shell folder, variable, and numbers 21 and 1.
    let builds: [([u16; 4], [u16; 2]); 2] = [
        ([4, 3, 2, 1], [0x8095, 0x8081]),
        ([0xE000, 0xE001, 0xE002, 0xE003], [0x8015, 0x8001]),
    ];
    for (pair, (codes, numbers)) in [(8, builds[0]), (12, builds[0]), (8, builds[1])] {
        let mut table = Table {
            pair,
            section: 2072,
            ..Table::default()
        };
        let [literal, variable, shell, language] = codes;
        // Offset 1 of the registry value names.
        assert_eq!(table.wide(&units("ProgramFilesDir")), 1);
        let folder = table.wide(&[&[variable, numbers[0]][..], &units("\\sub")].concat());
        let name = table.wide(&units("größe-Ω.txt"));
        table.folder(folder);
        table.file(name, 0);
        let folder = table.wide(&[&[shell, 0x20C1][..], &units("\\p")].concat());
        table.folder(folder);
        let name = table.wide(&[&[literal, variable][..], &[language, numbers[1]]].concat());
        table.file(name, 5);
        let name = table.wide(&[variable, numbers[0] + 11, 0x5C, 0x62]);
        table.file(name, 10);
        let word = table.wide(&units("word"));
        table.language = vec![0, word];
        // A control character is not left in a path.
        let literal = if variable == 3 { "_" } else { "\u{E001}" };
        let escaped = format!("$PROGRAMFILES64/p/{literal}word");
        assert_eq!(table.paths(3), ["sub/größe-Ω.txt", &escaped, "$V32/b"]);
    }
}

#[test]
fn paths_follow_the_script() {
    let mut table = Table::default();
    let install = table.string(b"\xFD\x95\x80");
    let sub = table.string(b"\xFD\x95\x80\\one\\.\\two\\");
    let current = table.string(b"\xFD\x96\x80");
    let current_sub = table.string(b"\xFD\x96\x80\\three");
    let saved = table.string(b"\xFD\x9F\x80\\four");
    let name = table.string(b"f");
    let absolute = table.string(b"\xFD\x99\x80\\g");
    let up = table.string(b"..\\C:\\h");
    let beside = table.string(b"\xFD\x96\x80\\i");
    table.folder(sub);
    table.file(name, 0);
    table.entries.push([25, 31, current, 0, 0, 0, 0]);
    // Only creates a folder.
    table.entries.push([11, install, 0, 0, 0, 0, 0]);
    table.file(absolute, 5);
    table.folder(current_sub);
    table.file(name, 10);
    table.folder(saved);
    table.file(name, 15);
    table.folder(0);
    table.file(up, 20);
    table.file(beside, 25);
    // The same again, and once more with other data.
    table.file(beside, 25);
    table.file(beside, 30);
    assert_eq!(
        table.paths(7),
        [
            "one/two/f",
            "$TEMP/g",
            "one/two/three/f",
            "one/two/four/f",
            "_/C_/h",
            "i",
            "i"
        ]
    );
    let container = open(&table.installer(7)).unwrap();
    // Of equal paths the last counts, and none can be told by its name.
    assert_eq!(container.read_file("I").unwrap(), &[6][..]);
    assert!(!container.replay_matches("i", &[6]));
    assert!(container.replay_matches("$TEMP/g", &[1]));
}

#[test]
fn uninstallers_of_block_tables() {
    let icons = [words(&[3, 0x100]), b"abc".to_vec(), words(&[0])].concat();
    let build = |parts: &[&[u8]], icon_len: usize, solid: bool| {
        let mut table = Table::default();
        let name = table.string(b"u.exe");
        let len = u32::try_from(icon_len).unwrap();
        table.entries.push([62, name, 0, len, 0, 0, 0]);
        let script = table.script();
        let data: Vec<u8> = parts.iter().flat_map(|part| stored(part)).collect();
        let body = if solid {
            let stream = [words(&[script.len() as u32]), script.clone(), data].concat();
            deflate(&stream, End::Final)
        } else {
            [packed(&deflate(&script, End::Final)), data].concat()
        };
        first_c(script.len(), &body, 0)
    };
    for solid in [false, true] {
        let container = open(&build(&[&icons, REMOVER], icons.len(), solid)).unwrap();
        let mut program = stub();
        program[0x100..0x103].copy_from_slice(b"abc");
        program.extend(REMOVER);
        assert_eq!(rows(&container)[0].1, program);
        assert_eq!(container.skipped_entries(), None);

        // Complete, as it is after signing.
        let container = open(&build(&[b"MZ signed"], 0, solid)).unwrap();
        assert_eq!(rows(&container)[0].1, b"MZ signed");

        let outside = [words(&[3, BASE as u32 - 2]), b"abc".to_vec(), words(&[0])].concat();
        let endless = words(&[1]);
        for (parts, icon_len) in [
            (&[&b"not a program"[..]][..], 0),
            (&[&icons, REMOVER], icons.len() + 1),
            (&[&outside, REMOVER], outside.len()),
            (&[&endless, REMOVER], endless.len()),
            (&[&icons], icons.len()),
        ] {
            let container = open(&build(parts, icon_len, solid)).unwrap();
            assert!(rows(&container).is_empty());
            let message = container.skipped_entries().unwrap();
            assert!(message.starts_with("NSIS: 'u.exe' "), "{message}");
        }
    }
}

// Sections are as short in 2.0 as in 2.0b4, whose fixed structure has the
// place of the uninstaller.
#[test]
fn uninstallers_of_versions_with_short_sections() {
    let icons = [words(&[3, 0x100]), b"abc".to_vec(), words(&[0])].concat();
    let len = icons.len() as u32;
    for (name, last, place) in [
        (&b"u.exe"[..], [5, len], [0, 0]),
        (b"u.exe", [20, 24], [5, len]),
        (b"\xFD\x95\x80\\u.exe", [20, 24], [5, len]),
    ] {
        let mut table = Table {
            section: 24,
            last,
            ..Table::default()
        };
        let name = table.string(name);
        table.entries.push([62, name, place[0], place[1], 0, 0, 0]);
        let script = table.script();
        let data = [stored(b"x"), stored(&icons), stored(REMOVER)].concat();
        let body = [packed(&deflate(&script, End::Final)), data].concat();
        let container = open(&first_c(script.len(), &body, 0)).unwrap();
        let found = rows(&container);
        assert_eq!(container.skipped_entries(), None);
        assert_eq!(found[0].0, "u.exe");
        assert!(found[0].1.ends_with(REMOVER));
    }
}

// Two instructions can write the same uninstaller. In a solid stream its items
// cannot be read twice.
#[test]
fn an_uninstaller_with_two_names() {
    let icons = [words(&[3, 0x100]), b"abc".to_vec(), words(&[0])].concat();
    let mut table = Table::default();
    for name in ["one.exe", "two.exe"] {
        let name = table.string(name.as_bytes());
        table
            .entries
            .push([62, name, 0, icons.len() as u32, 0, 0, 0]);
    }
    let script = table.script();
    let data = [stored(&icons), stored(REMOVER)].concat();
    let stream = [words(&[script.len() as u32]), script.clone(), data.clone()].concat();
    let separate = [packed(&deflate(&script, End::Final)), data].concat();
    for body in [separate, deflate(&stream, End::Final)] {
        let container = open(&first_c(script.len(), &body, 0)).unwrap();
        let found = rows(&container);
        assert_eq!(container.skipped_entries(), None);
        assert_eq!((&*found[0].0, &*found[1].0), ("one.exe", "two.exe"));
        assert!(found[0].1.ends_with(REMOVER));
        assert_eq!(found[0].1, found[1].1);
    }
}

// Flag 1 or 2 stands for an uninstaller, depending on the version, which only
// the script header shows.
#[test]
fn uninstallers_are_not_installers() {
    for layout in &LAYOUTS {
        for solid in [false, true] {
            if solid && (layout.generation != 'C' || layout.name == "1.7") {
                continue;
            }
            let (mut file, _) = compact_installer(layout, solid);
            let old = layout.name != "2.0b4p";
            for (flags, installer) in [(0, true), (1, old), (2, !old), (3, false)] {
                if !old && flags != 0 {
                    // Without a block table it is taken for an older one.
                    continue;
                }
                file[BASE] = file[BASE] & !3 | flags;
                let name = layout.name;
                assert_eq!(is_nsis_installer(&file), installer, "{name} {flags}");
                assert_eq!(open(&file).is_ok(), installer, "{name} {flags}");
            }
        }
    }

    let mut table = Table::default();
    let name = table.string(b"a");
    table.file(name, 0);
    for pair in [8, 12] {
        table.pair = pair;
        let script = table.script();
        let len = script.len();
        let item = stored(b"x");
        let stream = [words(&[len as u32]), script.clone(), item.clone()].concat();
        let separate = [packed(&deflate(&script, End::Final)), item].concat();
        for body in [separate, deflate(&stream, End::Final), stream] {
            for (flags, installer) in [(0, true), (1, false), (2, true), (3, false), (6, true)] {
                let mut file = first_c(len, &body, flags);
                assert_eq!(is_nsis_installer(&file), installer, "{flags}");
                assert_eq!(open(&file).is_ok(), installer, "{flags}");
                // One whose script header is lost still counts.
                file.truncate(BASE + 28 + 20);
                assert_eq!(is_nsis_installer(&file), flags != 3);
            }
        }
    }
}

#[test]
fn offsets_outside_the_items_are_reported() {
    for solid in [false, true] {
        let mut table = Table::default();
        let name = table.string(b"a");
        let other = table.string(b"b");
        table.file(name, 0);
        table.file(other, 3);
        table.file(other, 1000);
        table.file(other, NONE);
        let script = table.script();
        let data = [stored(b"12345678"), stored(b"x")].concat();
        let body = if solid {
            let stream = [words(&[script.len() as u32]), script.clone(), data].concat();
            deflate(&stream, End::Final)
        } else {
            [packed(&deflate(&script, End::Final)), data].concat()
        };
        let container = open(&first_c(script.len(), &body, 0)).unwrap();
        assert_eq!(paths(&container), ["a"]);
        assert_eq!(
            container.skipped_entries().unwrap(),
            "NSIS: 'b' refers to data that is not in the installer \
             (and 2 more files were left out)"
        );
    }
}

// Strings that contain themselves or each other many times.
#[test]
fn recursive_strings_end() {
    let mut table = Table::default();
    let at = table.string(&b"\xFF\x80\x80".repeat(2000));
    table.language = vec![at];
    for offset in 0..2000 {
        table.file(at, offset);
    }
    let container = open(&table.installer(1)).unwrap();
    assert!(rows(&container).is_empty() || !container.members.is_empty());
    assert!(container.skipped_entries().is_some());

    // Folders that grow with every instruction.
    let mut table = Table::default();
    let name = table.string(b"\xFD\x96\x80\\long folder name");
    for _ in 0..10_000 {
        table.folder(name);
    }
    table.file(name, 0);
    let script = table.script();
    let layout = layout::block_table(&script).unwrap();
    let (members, _) = script::members(&script, &layout);
    assert!(members.iter().all(|member| member.path.len() < 40_000));
}

#[test]
fn bombs_are_stopped() {
    let mut table = Table::default();
    let name = table.string(b"a");
    // One item of 64 KiB under many names; the budget is 16 MiB.
    for number in 0..1000u32 {
        let name = table.string(format!("{number}").as_bytes());
        table.file(name, 0);
    }
    table.file(name, 0);
    let script = table.script();
    let mut body = packed(&deflate(&script, End::Final));
    body.extend(stored(&[0; 65536]));
    let container = open(&first_c(script.len(), &body, 0)).unwrap();
    assert_eq!(container.members.len(), 1001);
    let mut total = 0;
    container
        .visit(&mut |entry| {
            total += entry.data.len();
            Ok(true)
        })
        .unwrap();
    let limit = OutputBudget::for_input(container.data.len(), OUTPUT_RATIO).remaining();
    assert!(total as u64 <= limit);
    assert!(container.skipped_entries().unwrap().contains("size budget"));

    // A script header that claims to be huge.
    let mut file = Table::default().installer(0);
    file[BASE + 20..BASE + 24].copy_from_slice(&0x7FFF_FFFFu32.to_le_bytes());
    assert!(open(&file).is_err());
}

// Work on items that turn out to be damaged counts as well.
#[test]
fn failures_are_charged_for() {
    let spent = |method, input: &[u8], limit| {
        let mut budget = OutputBudget::for_input(0, 1);
        let before = budget.remaining();
        assert!(items::decompress(method, input, limit, &mut budget).is_err());
        before - budget.remaining()
    };
    let block = |last: u8| {
        let mut block = deflate(&[0; 1000], End::Final);
        block[0] = last;
        block
    };
    // A block of 1000 bytes, then one of the reserved type; decoded twice, as
    // the stored length may have been misread.
    let damaged = [block(0), vec![7]].concat();
    assert_eq!(spent(Method::Deflate, &damaged, usize::MAX), 2000);
    let bzip2 = Method::Bzip2 { random_bit: false };
    assert_eq!(spent(bzip2, b"\x31\x00", usize::MAX), 900_000);
    // The limit of the caller, and then that of the budget.
    let long = block(0).repeat(20_000);
    assert!(spent(Method::Deflate, &long, 10_500) <= 10_500);
    let mut budget = OutputBudget::for_input(0, 1);
    let result = items::decompress(Method::Deflate, &long, usize::MAX, &mut budget);
    assert_eq!((result, budget.remaining()), (Err(Why::OverBudget), 0));

    // One damaged item under many names is decoded once.
    let mut table = Table::default();
    for number in 0..100_u32 {
        let name = table.string(format!("{number}").as_bytes());
        table.file(name, 0);
    }
    let script = table.script();
    let damaged = [block(0).repeat(1000), vec![7]].concat();
    let body = [packed(&deflate(&script, End::Final)), packed(&damaged)].concat();
    let container = open(&first_c(script.len(), &body, 0)).unwrap();
    let mut budget = OutputBudget::for_input(0, 1);
    let before = budget.remaining();
    let mut items = items_of(&container.data, container.area, &mut budget).unwrap();
    for member in &container.members {
        let mut rebuilt = None;
        let result = container.load(member, &mut items, &mut rebuilt, &mut budget);
        assert!(result.is_err());
    }
    let once = spent(Method::Deflate, &damaged, usize::MAX);
    assert_eq!(before - budget.remaining(), once);
}

#[test]
fn unknown_layouts_and_methods() {
    // A script header that is none, in front of two items.
    let script = [0xFF; 300];
    let mut body = packed(&deflate(&script, End::Final));
    body.extend(stored(b"one"));
    body.extend(stored(b""));
    body.extend(packed(&deflate(b"three", End::Final)));
    let container = open(&first_c(script.len(), &body, 0)).unwrap();
    assert_eq!(paths(&container), ["data/0001.bin", "data/0003.bin"]);
    assert!(container.skipped_entries().unwrap().contains("no names"));
    // The same in one stream.
    let mut stream = words(&[300]);
    stream.extend(script);
    stream.extend(stored(b"one"));
    let container = open(&first_c(300, &deflate(&stream, End::Final), 0)).unwrap();
    assert_eq!(rows(&container)[0].1, b"one");
    // Nothing that can be read.
    assert!(open(&first_c(300, &[0xFF; 64], 0)).is_err());
    assert!(open(&first_c(300, b"", 0)).is_err());
}

#[test]
fn a_missing_or_wrong_checksum() {
    let mut table = Table::default();
    let name = table.string(b"a");
    table.file(name, 0);
    let mut file = table.installer(1);
    let end = file.len() - 4;
    file[end] ^= 1;
    let container = open(&file).unwrap();
    assert_eq!(paths(&container), ["a"]);
    let message = container.skipped_entries().unwrap();
    assert_eq!(message, "NSIS: the checksum of the installer is wrong");
    // Flag 4: there is none. A signature may follow.
    file.truncate(end);
    file[BASE] = 4;
    let total = u32::from_le_bytes(*file[BASE + 24..].first_chunk().unwrap()) - 4;
    file[BASE + 24..BASE + 28].copy_from_slice(&total.to_le_bytes());
    file.extend(b"signature");
    let container = open(&file).unwrap();
    assert_eq!(paths(&container), ["a"]);
    assert_eq!(container.skipped_entries(), None);
}

// Data that starts like the complement of a length is misread at first.
#[test]
fn misread_stored_blocks_are_read_again() {
    let mut data = b"\xF1\xFFfourteen bytes".to_vec();
    data.truncate(14);
    let stream = deflate(&data, End::FinalShort);
    assert_eq!(&stream[1..5], b"\x0E\x00\xF1\xFF");
    let method = Method::Deflate;
    assert_eq!(
        items::decompress(method, &stream, 100, &mut OutputBudget::for_input(0, 1)).unwrap(),
        data
    );

    let mut table = Table::default();
    let name = table.string(b"a");
    table.file(name, 0);
    let script = table.script();
    // The first block has a length that the script header's, which the stream
    // starts with, looks like the complement of.
    let len = u16::try_from(script.len()).unwrap();
    let mut stream = words(&[script.len() as u32]);
    stream.extend(&script);
    stream.extend(stored(b"contents"));
    let first = usize::from(!len);
    stream[4 + script.len() + 4..].copy_from_slice(b"contents");
    stream.resize(first.max(stream.len()), 0);
    let (head, rest) = stream.split_at(first);
    let mut solid = deflate(head, End::FinalShort);
    solid[0] = 0;
    solid.extend(deflate(rest, End::FinalShort));
    assert_eq!(solid[1..3], (!len).to_le_bytes());
    assert_eq!(solid[3..5], len.to_le_bytes());
    let container = open(&first_c(script.len(), &solid, 0)).unwrap();
    assert_eq!(rows(&container)[0].1, b"contents");

    // The first stored block is that of a later item.
    let mut table = Table::default();
    let name = table.string(b"a");
    let other = table.string(b"b");
    table.file(name, 0);
    table.file(other, 7);
    let script = table.script();
    let mut head = words(&[script.len() as u32]);
    head.extend(&script);
    head.extend(stored(b"one"));
    head.extend(words(&[14]));
    let mut solid = fixed_block(&head);
    solid.extend(&stream_of(&data)[1..]);
    let container = open(&first_c(script.len(), &solid, 0)).unwrap();
    let found = rows(&container);
    assert_eq!((&*found[0].1, &found[1].1), (&b"one"[..], &data));
}

fn stream_of(data: &[u8]) -> Vec<u8> {
    deflate(data, End::FinalShort)
}

// `data` as literals of the fixed code, and the header of a last stored block.
fn fixed_block(data: &[u8]) -> Vec<u8> {
    let mut bits = vec![0, 1, 0];
    for &byte in data {
        let byte = u32::from(byte);
        let (code, len) = if byte < 144 {
            (0x30 + byte, 8)
        } else {
            (0x190 + byte - 144, 9)
        };
        bits.extend((0..len).rev().map(|bit| ((code >> bit) & 1) as u8));
    }
    bits.extend([0; 7]);
    bits.extend([1, 0, 0]);
    bits.chunks(8)
        .map(|bits| bits.iter().rev().fold(0, |byte, bit| (byte << 1) | bit))
        .collect()
}

#[test]
fn solid_streams_are_trimmed() {
    // Items of 60 KB each, in blocks that do not match them.
    let mut table = Table::default();
    let count = 60u32;
    for number in 0..count {
        let name = table.string(format!("{number:02}").as_bytes());
        table.file(name, number * 60_004);
    }
    let script = table.script();
    let mut stream = words(&[script.len() as u32]);
    stream.extend(&script);
    for number in 0..count {
        stream.extend(stored(&vec![number as u8; 60_000]));
    }
    let mut body = Vec::new();
    let mut chunks = stream.chunks(65_535).peekable();
    while let Some(chunk) = chunks.next() {
        let at = body.len();
        body.extend(deflate(chunk, End::Final));
        body[at] = u8::from(chunks.peek().is_none());
    }
    let mut budget = OutputBudget::for_input(body.len(), OUTPUT_RATIO);
    let mut solid = Solid::new(&body, Method::Deflate).unwrap();
    solid.skip_script(script.len(), &mut budget).unwrap();
    let chain = solid.chain(&mut budget);
    assert_eq!((chain.len(), chain.is_broken()), (60, false));

    let container = open(&first_c(script.len(), &body, 0)).unwrap();
    let mut number = 0;
    container
        .visit(&mut |entry| {
            assert_eq!(entry.data.len(), 60_000);
            assert!(entry.data.iter().all(|&byte| byte == number));
            number += 1;
            Ok(number < 50)
        })
        .unwrap();
    assert_eq!(number, 50);
    assert_eq!(container.read_file("59").unwrap()[0], 59);
}

#[test]
fn flipped_bytes_do_not_panic() {
    let mut state = 1u32;
    let mut random = |limit: usize| {
        state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        (state >> 8) as usize % limit
    };
    for layout in &LAYOUTS {
        let (file, _) = compact_installer(layout, false);
        for _ in 0..150 {
            let mut file = file.clone();
            for _ in 0..3 {
                let at = BASE + random(file.len() - BASE);
                file[at] = random(256) as u8;
            }
            if let Ok(container) = open(&file) {
                rows(&container);
                container.read_file("small.txt");
            }
        }
    }
}
