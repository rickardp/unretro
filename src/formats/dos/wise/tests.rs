use std::io::Write;

use super::*;

fn deflate(data: &[u8]) -> Vec<u8> {
    let mut encoder =
        flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(data).unwrap();
    encoder.finish().unwrap()
}

fn member(data: &[u8]) -> Vec<u8> {
    let mut stored = deflate(data);
    stored.extend_from_slice(&crc32(data).to_le_bytes());
    stored
}

// A program of one segment that ends at 0x80.
fn ne() -> Vec<u8> {
    let mut data = vec![0; 0x80];
    data[..2].copy_from_slice(b"MZ");
    data[60] = 0x40 - 0x10;
    let header = &mut data[0x30..];
    header[..2].copy_from_slice(b"NE");
    header[28] = 1;
    header[34] = 0x38;
    header[50] = 4;
    header[0x38] = 7;
    header[0x3A] = 0x10;
    data
}

fn pe(name: &[u8], section: &[u8], resources: bool) -> Vec<u8> {
    let mut data = vec![0; 0x200];
    data[..2].copy_from_slice(b"MZ");
    data[60] = 0x40;
    data[0x40..0x44].copy_from_slice(b"PE\0\0");
    data[0x46] = 1;
    data[0x54] = 224;
    data[0x58..0x5A].copy_from_slice(&[0x0B, 1]);
    data[0x58 + 92] = 16;
    if resources {
        data[0x58 + 113] = 0x10;
    }
    let table = 0x58 + 224;
    data[table..table + name.len()].copy_from_slice(name);
    data[table + 13] = 0x10;
    data[table + 16..table + 20].copy_from_slice(&(section.len() as u32).to_le_bytes());
    data[table + 21] = 2;
    data.extend_from_slice(section);
    data
}

#[derive(Default)]
struct Builder {
    records: Vec<u8>,
    area: Vec<u8>,
    web: &'static [u8],
}

impl Builder {
    fn put(&mut self, data: &[u8]) -> (u32, u32) {
        let start = self.area.len() as u32;
        self.area.extend_from_slice(&member(data));
        (start, self.area.len() as u32)
    }

    fn record(&mut self, path: &str, range: (u32, u32), size: u32, crc: u32, source: &str) {
        self.records.extend_from_slice(&[0, 0, 0]);
        self.records.extend_from_slice(&range.0.to_le_bytes());
        self.records.extend_from_slice(&range.1.to_le_bytes());
        self.records.extend_from_slice(&[0x6E, 0x22, 0x2D, 0x79]);
        self.records.extend_from_slice(&size.to_le_bytes());
        self.records.extend_from_slice(&[0; 20]);
        self.records.extend_from_slice(&crc.to_le_bytes());
        self.records
            .extend_from_slice(format!("{path}\0text\0{source}\0").as_bytes());
    }

    fn file(&mut self, path: &str, data: &[u8]) -> (u32, u32) {
        let range = self.put(data);
        self.record(path, range, data.len() as u32, crc32(data), "");
        range
    }

    fn script(&self) -> Vec<u8> {
        let mut script = vec![0; 37];
        script[5..9].copy_from_slice(&(self.area.len() as u32).to_le_bytes());
        script.extend_from_slice(&[0, 0, 0, 0, 0, 1]);
        script.extend_from_slice(self.web);
        script.extend_from_slice(&[0, 0, 0, 8, 0, 0, 0, 0, 0, 1]);
        script.extend_from_slice(&[0; 7 + 1 + 55]);
        script.extend_from_slice(&self.records);
        script
    }

    // With the form of 92 bytes.
    fn install(&self, program: Vec<u8>) -> Vec<u8> {
        self.install_script(program, &self.script())
    }

    fn install_script(&self, program: Vec<u8>, script: &[u8]) -> Vec<u8> {
        let (colours, stored) = (member(b"colours"), member(script));
        let dll = member(&[7; 500]);
        let mut header = vec![0; 92];
        let mut put = |at: usize, value: usize| {
            header[at..at + 4].copy_from_slice(&(value as u32).to_le_bytes());
        };
        put(25, script.len());
        put(29, stored.len());
        put(33, dll.len());
        // Junk where a size may be.
        put(37, 0x4124);
        put(81, colours.len());
        put(85, 7);
        header[90] = 8;
        [program, header, colours, stored, dll, self.area.clone()].concat()
    }
}

fn open_with(
    data: &[u8],
    name: &str,
    sibling: &dyn Fn(&str) -> Option<Vec<u8>>,
) -> Result<WiseContainer> {
    WiseContainer::from_bytes_with_siblings(data, "p".into(), 1, name, sibling)
}

fn open(data: &[u8]) -> WiseContainer {
    assert!(is_wise_installer(data));
    open_with(data, "setup.exe", &|_| None).unwrap()
}

fn files(container: &WiseContainer) -> Vec<(String, Vec<u8>)> {
    let mut files = Vec::new();
    container
        .visit(&mut |entry| {
            let path = entry.path.strip_prefix("p/").unwrap();
            files.push((path.to_string(), entry.data.to_vec()));
            Ok(true)
        })
        .unwrap();
    files
}

fn names(container: &WiseContainer) -> Vec<String> {
    files(container).into_iter().map(|(path, _)| path).collect()
}

fn problems(container: &WiseContainer) -> String {
    container.skipped_entries().unwrap_or_default()
}

fn sample() -> Builder {
    let mut builder = Builder::default();
    builder.file("%MAINDIR%\\one.txt", &b"first file ".repeat(20));
    builder.file("%SYS%\\two.dll", &[0x5A; 3000]);
    let text = b"third";
    builder.file("%MAINDIR%\\..\\..\\C:\\three", text);
    builder
}

#[test]
fn files_are_read_from_both_kinds_of_program() {
    for program in [ne(), pe(b".text", &[0x90; 64], false)] {
        let container = open(&sample().install(program));
        let found = files(&container);
        assert_eq!(problems(&container), "");
        assert_eq!(container.info().entry_count, Some(3));
        assert_eq!(found[0].1, b"first file ".repeat(20));
        assert_eq!(found[1], ("%SYS%/two.dll".into(), vec![0x5A; 3000]));
        assert!(!found[2].0.contains("..") && !found[2].0.contains(':'));
    }
}

#[test]
fn plain_programs_are_not_installers() {
    for program in [
        ne(),
        pe(b".text", &[0x90; 64], false),
        pe(b".rsrc", &[0xFF; 4096], true),
        pe(b".WISE", &[0; 4096], false),
    ] {
        assert!(!is_wise_installer(&program));
        for byte in [0, 1, 0x10, 0xFF] {
            let mut data = program.clone();
            data.resize(20_000, byte);
            assert!(!is_wise_installer(&data));
        }
    }
    assert!(!is_wise_installer(b""));
    assert!(!is_wise_installer(b"MZ"));
}

#[test]
fn depth_zero_is_refused() {
    let data = sample().install(ne());
    let opened =
        WiseContainer::from_bytes_with_siblings(&data, "p".into(), 0, "setup.exe", &|_| None);
    assert!(matches!(opened, Err(Error::MaxDepthExceeded)));
}

#[test]
fn a_damaged_file_does_not_affect_the_others() {
    let data = sample().install(ne());
    let base = data.len() - sample().area.len();
    let first = sample();
    let second = first.area.len() - 11 - 3000 / 100;
    for (at, reason) in [
        (base + 5, ""),
        (data.len() - 1, "CRC-32"),
        (base + second, ""),
    ] {
        let mut data = data.clone();
        data[at] ^= 0x55;
        let container = open(&data);
        assert_eq!(files(&container).len(), 2, "{at}");
        assert!(problems(&container).contains(reason));
    }
}

#[test]
fn sizes_and_checksums_of_the_script_are_checked() {
    let mut builder = Builder::default();
    let range = builder.put(b"some data");
    builder.record("short", range, 8, 0, "");
    builder.record("long", range, 10, 0, "");
    builder.record("sum", range, 9, 1, "");
    builder.record("huge", range, u32::MAX, 0, "");
    builder.record("beyond", (range.1, u32::MAX), 5, 0, "");
    builder.record("empty", (0, 0), 0, 0, "");
    builder.record("absent", (0, 0), 5, 0, "");
    builder.record("good", range, 9, 0, "");
    let container = open(&builder.install(ne()));
    assert_eq!(names(&container), ["empty", "good"]);
    let text = problems(&container);
    assert!(text.contains("'short' is damaged (and 4 more)"), "{text}");
    assert!(text.contains("'sum' fails"), "{text}");
    assert!(text.contains("does not agree"), "{text}");
}

#[test]
fn a_byte_before_the_checksum_is_skipped_but_not_two() {
    for (extra, count) in [(0, 1), (1, 1), (2, 0)] {
        let mut builder = Builder::default();
        let data = b"padded";
        builder.area = deflate(data);
        builder.area.resize(builder.area.len() + extra, 0);
        builder.area.extend_from_slice(&crc32(data).to_le_bytes());
        let range = (0, builder.area.len() as u32);
        builder.record("a", range, 6, 0, "");
        assert_eq!(files(&open(&builder.install(ne()))).len(), count);
    }
}

#[test]
fn many_records_for_one_range_stay_within_the_budget() {
    let mut builder = Builder::default();
    let data = vec![0; 4 << 20];
    let range = builder.put(&data);
    for index in 0..200 {
        builder.record(&format!("f{index}"), range, data.len() as u32, 0, "");
        builder.record(&format!("g{index}"), range, data.len() as u32 - 1, 0, "");
    }
    let container = open(&builder.install(ne()));
    let mut total = 0u64;
    container
        .visit(&mut |entry| {
            total += entry.data.len() as u64;
            Ok(true)
        })
        .unwrap();
    assert!(total <= (container.data.len() as u64 * OUTPUT_RATIO).max(16 << 20));
    assert!(problems(&container).contains("size budget"));

    let reads = (0..10_000)
        .take_while(|_| container.read_file("f0").is_some())
        .count();
    assert!((1..1000).contains(&reads));
}

#[test]
fn files_are_found_by_name() {
    let mut builder = sample();
    let range = builder.file("%SYS%\\twice", b"one");
    builder.record("%SYS%\\twice", range, 3, 0, "");
    let other = builder.file("%WIN%\\both", b"english");
    builder.file("%WIN%\\both", b"deutsch");
    builder.record("copy", other, 7, 0, "");
    let container = open(&builder.install(ne()));
    let found = files(&container);
    assert_eq!(found.len(), 7);
    for (path, data) in &found[..4] {
        assert!(container.has_file(&path.to_uppercase()));
        assert_eq!(container.read_file(path).unwrap(), &data[..]);
        assert!(container.replay_matches(path, data));
    }
    assert_eq!(&*container.read_file("%win%/BOTH").unwrap(), b"english");
    assert!(!container.replay_matches("%WIN%/both", b""));
    assert!(!container.has_file("nothing") && container.read_file("nothing").is_none());
    assert!(container.read_cue_file("%SYS%/x.cue", "twice", 2).is_none());
    assert!(container.read_cue_file("%SYS%/x.cue", "twice", 3).is_some());
}

fn patch(new: &[u8], kind: u32, rest: &[u8]) -> Vec<u8> {
    let mut data = vec![1, 0, 0, 0, 0];
    for field in [crc32(new), new.len() as u32, kind, 0, 0] {
        data.extend_from_slice(&field.to_le_bytes());
    }
    data.extend_from_slice(rest);
    data
}

#[test]
fn patches_give_the_file_only_if_they_hold_it() {
    let new = b"the new version";
    let mut builder = Builder::default();
    for (path, data) in [
        ("whole", patch(new, 0, new)),
        ("wrong", patch(new, 0, b"the old version")),
        ("steps", patch(new, 25, &[1; 400])),
        ("short", vec![1]),
    ] {
        let range = builder.put(&data);
        builder.record(path, range, new.len() as u32, crc32(&data), path);
    }
    let container = open(&builder.install(ne()));
    assert_eq!(
        names(&container),
        [
            "whole",
            "wrong.wisepatch",
            "steps.wisepatch",
            "short.wisepatch"
        ]
    );
    assert_eq!(files(&container)[0].1, new);
    assert_eq!(problems(&container), "");
    assert!(container.has_file("whole") && !container.has_file("whole.wisepatch"));
    assert!(container.has_file("steps.WISEPATCH") && !container.has_file("steps"));
}

#[test]
fn web_files_are_told_from_damaged_ones() {
    let mut builder = Builder {
        web: b"http://example.invalid/x.",
        ..Default::default()
    };
    // Reaches the starts that records of web files have.
    let mut state = 1u32;
    let noise: Vec<u8> = (0..70_000)
        .map(|_| {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (state >> 16) as u8
        })
        .collect();
    builder.file("noise", &noise);
    builder.file("inside", b"far behind");
    builder.record("web", (65537, 4000), 9000, 0, "");
    builder.record("web2", (65538, 65600), 9000, 0, "");
    let container = open(&builder.install(ne()));
    assert_eq!(names(&container), ["noise", "inside"]);
    let text = problems(&container);
    assert!(text.contains("'web' is not in the installer"), "{text}");
    assert!(
        text.contains("(and 1 more)") && !text.contains("damaged"),
        "{text}"
    );
    // Without a web address, a start after the end means the wrong layout.
    builder.web = b"";
    let container = open(&builder.install(ne()));
    assert!(problems(&container).contains("script cannot be read"));
}

#[test]
fn an_unknown_script_gives_numbered_files() {
    let mut builder = sample();
    builder.records.push(0x7E);
    let container = open(&builder.install(ne()));
    assert_eq!(
        names(&container),
        ["unnamed-00001", "unnamed-00002", "unnamed-00003"]
    );
    let text = problems(&container);
    assert!(text.contains("script cannot be read") && !text.contains("position"));

    let len = builder.area.len();
    builder.area[len - 1] ^= 1;
    let container = open(&builder.install(ne()));
    assert_eq!(names(&container).len(), 2);
    assert!(problems(&container).contains("after position"));
}

#[test]
fn a_set_may_be_cut_anywhere_in_the_data() {
    let builder = sample();
    let data = builder.install(ne());
    let base = data.len() - builder.area.len();
    for cut in base..data.len() {
        let middle = usize::midpoint(cut, data.len());
        let sibling = |name: &str| match name {
            "Setup.w02" => Some(data[cut..middle].to_vec()),
            "Setup.W03" => Some(data[middle..].to_vec()),
            _ => None,
        };
        let container = open_with(&data[..cut], "Setup.exe", &sibling).unwrap();
        assert_eq!(names(&container).len(), 3, "{cut}");
        assert_eq!(problems(&container), "");
        assert_eq!(container.consumed_siblings()[0], "Setup.w02");
    }
}

#[test]
fn a_set_may_be_cut_in_a_member_of_the_installer() {
    let mut builder = sample();
    let noise: Vec<u8> = (0..4000u32)
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8)
        .collect();
    builder.file("noise", &noise);
    let data = builder.install(ne());
    let cut = data.len() - builder.area.len() - 3;
    let container = open_with(&data[..cut], "A.EXE", &|name| {
        (name == "A.W02").then(|| data[cut..].to_vec())
    })
    .unwrap();
    assert_eq!(names(&container).len(), 4);
    assert_eq!(problems(&container), "");
}

#[test]
fn later_parts_are_known_by_name() {
    let has = |name: &str| name == "SETUP.EXE";
    assert_eq!(volume_position("SETUP.W02", b"", &has), Some(1));
    assert_eq!(volume_position("SETUP.w13", b"", &has), Some(12));
    for name in [
        "SETUP.W01",
        "SETUP.W2",
        "SETUP.W002",
        "SETUP.X02",
        "OTHER.W02",
        "SETUP",
        "W02",
    ] {
        assert_eq!(volume_position(name, b"", &has), None, "{name}");
    }
}

fn resource(target: u32, is_directory: bool) -> Vec<u8> {
    let mut data = vec![0; 14];
    data.extend_from_slice(&[1, 0, 10, 0, 0, 0]);
    data.extend_from_slice(&(target | (u32::from(is_directory) << 31)).to_le_bytes());
    data
}

#[test]
fn an_installer_is_found_among_the_resources() {
    let tree = [resource(24, true), resource(48, true), resource(72, false)].concat();
    let mut section = tree.clone();
    section.extend_from_slice(&(0x1000u32 + 88).to_le_bytes());
    section.extend_from_slice(&[0; 12]);
    section.extend_from_slice(&sample().install(ne()));
    section.extend_from_slice(&[0; 300]);
    let container = open(&pe(b".rsrc", &section, true));
    assert_eq!(names(&container).len(), 3);
    assert_eq!(problems(&container), "");
}

#[test]
fn circular_and_wide_resource_trees_end() {
    let looped = resource(0, true);
    assert!(!is_wise_installer(&pe(b".rsrc", &looped, true)));
    let mut wide = vec![0; 14];
    wide.extend_from_slice(&[0xFF, 0xFF]);
    for _ in 0..70_000 {
        wide.extend_from_slice(&[1, 0, 0, 0, 0, 0, 0, 0x80]);
    }
    assert!(!is_wise_installer(&pe(b".rsrc", &wide, true)));
}

#[test]
fn a_wrapped_database_is_checked() {
    let mut database = b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1".to_vec();
    database.extend_from_slice(&[9; 1000]);
    let mut section = vec![0; 100];
    section[24..28].copy_from_slice(&(database.len() as u32 + 4).to_le_bytes());
    section.extend_from_slice(&database);
    section.extend_from_slice(&crc32(&database).to_le_bytes());
    let mut data = pe(b".WISE", &section, false);
    let container = open(&data);
    assert_eq!(files(&container), [("setup.msi".into(), database)]);
    assert!(container.has_file("SETUP.MSI"));
    data[0x200 + 500] ^= 1;
    assert!(!is_wise_installer(&data));
}

fn exercise(data: &[u8]) {
    if let Ok(container) = open_with(data, "a.exe", &|_| None) {
        for (path, _) in files(&container) {
            container.read_file(&path);
        }
        problems(&container);
    }
}

#[test]
fn damaged_installers_do_not_panic() {
    let builder = sample();
    let data = builder.install(ne());
    for end in 0..data.len() {
        exercise(&data[..end]);
    }
    for program in [ne(), pe(b".rsrc", &[0; 64], true)] {
        let head = program.len() + 100;
        let data = builder.install(program);
        for at in 0..head {
            for value in [0, 1, 0x7F, 0x80, 0xFF] {
                let mut data = data.clone();
                data[at] = value;
                exercise(&data);
            }
        }
    }
}

#[test]
fn scripts_with_wrong_fields_do_not_panic() {
    let mut builder = sample();
    // One of each record, with short strings.
    for op in 0..=0x31u8 {
        builder.records.push(op);
        builder.records.extend_from_slice(b"\x01\0\0f31\0a\0b\0c\0");
    }
    for script in [sample().script(), builder.script()] {
        for at in 0..script.len() {
            for value in [0, 1, 9, 0x12, 0x40, 0xFF] {
                let mut script = script.clone();
                script[at] = value;
                exercise(&builder.install_script(ne(), &script));
            }
            exercise(&builder.install_script(ne(), &script[..at]));
        }
    }
}

#[test]
fn hidden_ranges_are_numbers() {
    let builder = |argument: &str| {
        let mut builder = Builder::default();
        let (_, end) = builder.put(b"bitmap");
        builder.records.extend_from_slice(b"\x09\0dll\0F31\0\0\0");
        let argument = argument
            .replace("END", &end.to_string())
            .replace('|', "\x7F");
        builder.records.extend_from_slice(argument.as_bytes());
        builder.records.push(0);
        builder.file("a", b"a");
        problems(&open(&builder.install(ne())))
    };
    assert_eq!(builder("a|b|c|d|e|f|0|END|6|"), "");
    for argument in [
        "",
        "a|b|c|d|e|f|0|0|6",
        "||||||x|y|z",
        "||||||4294967295|9|",
    ] {
        assert!(builder(argument).contains("does not agree"), "{argument}");
    }
}

#[test]
fn damaged_files_cost_what_was_unpacked() {
    let mut x = 1u32;
    let noise: Vec<u8> = (0..20_000)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as u8
        })
        .collect();
    let content = b"good ".repeat(50);
    for (damage, reason) in [("checksum", "CRC-32"), ("data", "damaged")] {
        // Patches have no known size, so each may take 1032 times its length.
        let mut builder = Builder::default();
        let range = builder.put(&noise);
        builder.record("patched.exe", range, 100, crc32(&noise), "patched.exe");
        builder.file("good", &content);
        let at = match damage {
            "checksum" => range.1 as usize - 1,
            // The type of the first block.
            _ => 0,
        };
        builder.area[at] = !builder.area[at];
        let container = open(&builder.install(ne()));
        let file = &container.files[0];
        let mut limits = Limits::for_input(container.data.len());
        let before = limits.output.remaining();
        assert!(container.read(file, &mut limits).is_err());
        let spent = before - limits.output.remaining();
        let most = if damage == "checksum" { 20_000 } else { 0 };
        assert!(spent <= most, "{damage}: {spent}");
        assert_eq!(names(&container), ["good"]);
        assert!(problems(&container).contains(reason), "{damage}");
    }

    // A file longer than its size costs all that was allowed for it.
    let mut builder = Builder::default();
    builder.file("long", &[7; 50_000]);
    let mut container = open(&builder.install(ne()));
    container.files[0].size = 30_000;
    let mut limits = Limits::for_input(container.data.len());
    let before = limits.output.remaining();
    assert!(container.read(&container.files[0], &mut limits).is_err());
    assert_eq!(before - limits.output.remaining(), 30_000);
}
