use core::cell::RefCell;

use super::data::{deobfuscate, expand_chunks, expand_flushed};
use super::header::{decode_narrow, major_version};
use super::*;
use crate::formats::common::md5::md5;

const V5_0: u32 = 0x0100_0004;
const V5_1: u32 = 0x0100_5100;
const V5_2: u32 = 0x0100_5201;
const V6: u32 = 0x0100_600C;
const V17: u32 = 0x0400_06A4;

const DATA_START: usize = 0x200;
const FLUSH: [u8; 5] = [0, 0, 0, 0xFF, 0xFF];

fn hex(text: &str) -> Vec<u8> {
    let digits: Vec<u8> = text
        .chars()
        .filter_map(|c| c.to_digit(16))
        .map(|digit| digit as u8)
        .collect();
    digits
        .chunks(2)
        .map(|pair| (pair[0] << 4) | pair[1])
        .collect()
}

fn work() -> Work {
    Work(WORK_FLOOR)
}

// =============================================================================
// Synthetic sets
// =============================================================================

fn deflate_stored(data: &[u8], last: bool) -> Vec<u8> {
    let len = data.len() as u16;
    let mut out = vec![u8::from(last)];
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(&(!len).to_le_bytes());
    out.extend_from_slice(data);
    out
}

fn chunk(data: &[u8]) -> Vec<u8> {
    let packed = deflate_stored(data, true);
    let mut out = (packed.len() as u16).to_le_bytes().to_vec();
    out.extend_from_slice(&packed);
    out
}

fn obfuscate(data: &[u8]) -> Vec<u8> {
    data.iter()
        .enumerate()
        .map(|(at, &byte)| byte.wrapping_add((at % 71) as u8).rotate_left(2) ^ 0xD5)
        .collect()
}

#[derive(Clone)]
struct File {
    name: Vec<u8>,
    directory: u16,
    flags: u16,
    size: u64,
    packed: u64,
    offset: u64,
    md5: [u8; 16],
    // Link flags and previous index.
    link: (u8, u32),
    volume: u16,
}

struct Set {
    version: u32,
    directories: Vec<&'static str>,
    files: Vec<File>,
    // Name, first and last file index; all in one bucket.
    groups: Vec<(&'static str, u32, u32)>,
    // Without the volume header.
    data: Vec<u8>,
}

impl Set {
    fn new(version: u32) -> Self {
        Self {
            version,
            directories: vec![""],
            files: Vec::new(),
            groups: Vec::new(),
            data: Vec::new(),
        }
    }

    fn major(&self) -> u32 {
        major_version(self.version).unwrap()
    }

    fn text(&self, name: &str) -> Vec<u8> {
        if self.major() >= 17 {
            name.encode_utf16()
                .chain([0])
                .flat_map(u16::to_le_bytes)
                .collect()
        } else {
            [name.as_bytes(), &[0]].concat()
        }
    }

    fn raw(&mut self, name: &str, flags: u16, bytes: &[u8], plain: &[u8]) -> &mut File {
        let name = self.text(name);
        self.files.push(File {
            name,
            directory: 0,
            flags,
            size: plain.len() as u64,
            packed: bytes.len() as u64,
            offset: (DATA_START + self.data.len()) as u64,
            md5: md5(plain),
            link: (0, 0),
            volume: 1,
        });
        self.data.extend_from_slice(bytes);
        self.files.last_mut().unwrap()
    }

    fn stored(&mut self, name: &str, plain: &[u8]) -> &mut File {
        self.raw(name, 0, plain, plain)
    }

    fn packed(&mut self, name: &str, plain: &[u8]) -> &mut File {
        self.raw(name, 4, &chunk(plain), plain)
    }

    fn header(&self, volume: Option<&[u8]>) -> Vec<u8> {
        let v5 = self.major() == 5;
        let put = |out: &mut Vec<u8>, at: usize, value: u32| {
            out[at..at + 4].copy_from_slice(&value.to_le_bytes());
        };
        let mut out = vec![0; DATA_START];
        out[..4].copy_from_slice(b"ISc(");
        put(&mut out, 4, self.version);
        put(&mut out, 0x20, self.files.len() as u32);
        put(&mut out, 0x0C, DATA_START as u32);
        if let Some(data) = volume {
            out.extend_from_slice(data);
        }
        let base = out.len();
        put(&mut out, 0x0C, base as u32);
        put(&mut out, 0x10, 1);

        out.resize(base + 0x27E, 0);
        let mut next = 0;
        for &(name, first, last) in &self.groups {
            let at = out.len();
            out.extend_from_slice(&self.text(name));
            let descriptor = out.len();
            out.resize(descriptor + 0x54, 0);
            put(&mut out, descriptor, (at - base) as u32);
            let (first_at, last_at) = if v5 { (0x4C, 0x50) } else { (0x16, 0x1A) };
            put(&mut out, descriptor + first_at, first);
            put(&mut out, descriptor + last_at, last);
            let node = out.len();
            for value in [at - base, descriptor - base, next] {
                out.extend_from_slice(&(value as u32).to_le_bytes());
            }
            next = node - base;
        }
        put(&mut out, base + 0x3E, next as u32);

        let table = out.len();
        put(&mut out, base + 0x0C, (table - base) as u32);
        put(&mut out, base + 0x1C, self.directories.len() as u32);
        put(&mut out, base + 0x28, self.files.len() as u32);
        let pointers = 4 * (self.directories.len() + self.files.len());
        put(&mut out, base + 0x2C, pointers as u32);
        let record_size = match self.version {
            V5_0 | V5_1 => 0x2A,
            V5_2 => 0x3A,
            _ => 0x57,
        };
        let mut names = Vec::new();
        let names_at = pointers + record_size * self.files.len();
        for directory in &self.directories {
            out.extend_from_slice(&((names_at + names.len()) as u32).to_le_bytes());
            names.extend_from_slice(&self.text(directory));
        }
        for index in 0..self.files.len() {
            out.extend_from_slice(&((pointers + record_size * index) as u32).to_le_bytes());
        }
        for file in &self.files {
            let name = (names_at + names.len()) as u32;
            names.extend_from_slice(&file.name);
            let mut record = vec![0; record_size];
            let mut set = |at: usize, bytes: &[u8]| {
                record[at..at + bytes.len()].copy_from_slice(bytes);
            };
            // 1999-03-14 12:34:56.
            let (date, time) = (0x266Eu16.to_le_bytes(), 0x645Cu16.to_le_bytes());
            if v5 {
                set(0, &name.to_le_bytes());
                set(4, &file.directory.to_le_bytes());
                set(8, &file.flags.to_le_bytes());
                set(0x0A, &(file.size as u32).to_le_bytes());
                set(0x0E, &(file.packed as u32).to_le_bytes());
                set(0x16, &date);
                set(0x1A, &time);
                set(0x26, &(file.offset as u32).to_le_bytes());
                if !matches!(self.version, V5_0 | V5_1) {
                    set(0x2A, &file.md5);
                }
            } else {
                set(0, &file.flags.to_le_bytes());
                set(2, &file.size.to_le_bytes());
                set(0x0A, &file.packed.to_le_bytes());
                set(0x12, &file.offset.to_le_bytes());
                set(0x1A, &file.md5);
                set(0x3A, &name.to_le_bytes());
                set(0x3E, &file.directory.to_le_bytes());
                set(0x44, &date);
                set(0x46, &time);
                set(0x4C, &file.link.1.to_le_bytes());
                set(0x54, &[file.link.0]);
                set(0x55, &file.volume.to_le_bytes());
            }
            out.extend_from_slice(&record);
        }
        out.extend_from_slice(&names);
        out
    }

    fn volume(&self) -> Vec<u8> {
        volume(
            self.version,
            0,
            (0, self.files.len() as u32),
            &[],
            &self.data,
        )
    }

    // The set as `data1.hdr` and `data1.cab`.
    fn files(&self) -> Vec<(&'static str, Vec<u8>)> {
        vec![
            ("data1.hdr", self.header(None)),
            ("data1.cab", self.volume()),
        ]
    }

    fn open(&self) -> InstallShieldCabContainer {
        open(&self.files(), "data1.hdr").unwrap()
    }
}

// A later volume; `parts` are its first and last part, as offset and size.
fn volume(
    version: u32,
    flags: u32,
    range: (u32, u32),
    parts: &[(usize, usize)],
    data: &[u8],
) -> Vec<u8> {
    let v5 = major_version(version) == Some(5);
    let mut out = vec![0; DATA_START];
    let mut put = |at: usize, value: usize| {
        out[at..at + 4].copy_from_slice(&(value as u32).to_le_bytes());
    };
    put(4, version as usize);
    put(8, flags as usize);
    put(0x0C, DATA_START);
    put(0x1C, range.0 as usize);
    put(0x20, range.1 as usize);
    let places = if v5 {
        [(0x24, 0x2C), (0x30, 0x38)]
    } else {
        [(0x24, 0x34), (0x3C, 0x4C)]
    };
    for (&(offset, size), (offset_at, size_at)) in parts.iter().zip(places) {
        put(offset_at, offset);
        put(size_at, size);
    }
    out[..4].copy_from_slice(b"ISc(");
    out.extend_from_slice(data);
    out
}

fn open(files: &[(&str, Vec<u8>)], name: &str) -> Result<InstallShieldCabContainer> {
    let find = |name: &str| {
        files
            .iter()
            .find(|(own, _)| *own == name)
            .map(|(_, data)| data.clone())
    };
    let data = find(name).unwrap();
    InstallShieldCabContainer::from_bytes_with_siblings(&data, "set".into(), 1, name, &find)
}

fn listing(container: &InstallShieldCabContainer) -> Vec<(String, Vec<u8>)> {
    let mut found = Vec::new();
    container
        .visit(&mut |entry| {
            let path = entry.path.strip_prefix("set/").unwrap();
            found.push((String::from(path), entry.data.to_vec()));
            Ok(true)
        })
        .unwrap();
    found
}

fn paths(container: &InstallShieldCabContainer) -> Vec<String> {
    listing(container)
        .into_iter()
        .map(|(path, _)| path)
        .collect()
}

#[track_caller]
fn assert_skipped(container: &InstallShieldCabContainer, reason: &str) {
    listing(container);
    let message = container.skipped_entries().expect("a skipped entry");
    assert!(message.contains(reason), "{message}");
}

// =============================================================================
// Vectors of section 17
// =============================================================================

#[test]
fn deobfuscation_vectors() {
    let mut bytes = hex("0001020304050607");
    deobfuscate(&mut bytes);
    assert_eq!(bytes, hex("7534F3B2702FEEAD"));

    let mut zeros = [0; 256];
    deobfuscate(&mut zeros);
    assert_eq!(zeros[..4], hex("75747372"));
    assert_eq!(zeros[68..76], hex("31302F7574737271"));
    assert_eq!(md5(&zeros)[..], hex("57fff1886af4ced901eac98c4afa952d"));
    assert_eq!(obfuscate(&zeros), [0; 256]);
}

#[test]
fn obfuscated_chunk_vectors() {
    let mut short = hex("EDD1E104340A086662382A2C621E95E9");
    deobfuscate(&mut short);
    let text = expand_chunks(&short, 12, &mut work()).unwrap();
    assert_eq!(text, b"TABLE\r\nEND\r\n");
    assert_eq!(md5(&text)[..], hex("8bd03c5e3e7c3795ba22e201a770ba5e"));

    let mut long = hex(
        "fcd1e31165e8989c01988a8cbc3da70602d9dba6d4d8295244c8fa57ee54f47d1c5cedd9f5135d59\
         c46180a2056e2501b229d53a58c7dfd1484c7a1425cb5c808a323c267379ce061a04c5c5",
    );
    deobfuscate(&mut long);
    let text = expand_chunks(&long, 101, &mut work()).unwrap();
    assert!(text.starts_with(b"[preferences]"));
    assert_eq!(md5(&text)[..], hex("cedad4fd8c81077f721c9c0e31cca76a"));
}

#[test]
fn compression_vectors() {
    const TEXT: &[u8] = b"first block. second block.";
    let synced =
        hex("4acb2c2a2e5148cac94fced65300000000ffff2a4e4dcecf4b5148cac94fced603000000ffff");
    assert_eq!(expand_flushed(&synced, 26, &mut work()).unwrap(), TEXT);
    let marker = hex("000600f9ff410000ffff42000000ffff");
    assert_eq!(
        expand_flushed(&marker, 6, &mut work()).unwrap(),
        hex("410000FFFF42")
    );
    let chunks = hex("0f004bcb2c2a2e5148cac94fced65300000f002b4e4dcecf4b5148cac94fced60300");
    assert_eq!(expand_chunks(&chunks, 26, &mut work()).unwrap(), TEXT);

    for (size, len) in [(25, 0), (27, 0), (26, 1)] {
        assert!(expand_flushed(&synced[len..], size, &mut work()).is_err());
        assert!(expand_chunks(&chunks[len..], size, &mut work()).is_err());
    }
    for len in 0..chunks.len() {
        assert!(expand_chunks(&chunks[..len], 26, &mut work()).is_err());
    }
}

#[test]
fn final_block_restarts_the_flushed_form() {
    let stream = [
        deflate_stored(b"one ", true),
        deflate_stored(b"two", false),
        FLUSH.to_vec(),
    ]
    .concat();
    assert_eq!(expand_flushed(&stream, 7, &mut work()).unwrap(), b"one two");
}

#[test]
fn empty_and_oversized_chunks_are_rejected() {
    assert!(expand_chunks(&[0, 0], 0, &mut work()).is_err());
    assert!(expand_chunks(&chunk(b""), 0, &mut work()).is_err());
    // Two chunks do what one may not.
    let half = [7; 40_000];
    let whole = [chunk(&half), chunk(&half)].concat();
    assert_eq!(
        expand_chunks(&whole, 80_000, &mut work()).unwrap().len(),
        80_000
    );
    let first = deflate_stored(&half, false);
    let long = [first, deflate_stored(&half[..25_530], true)].concat();
    assert_eq!(long.len(), 65_540);
    assert!(expand_chunks(&[&[0xFF, 0xFF], &long[..]].concat(), 65_530, &mut work()).is_err());
}

// =============================================================================
// Names and versions
// =============================================================================

#[test]
fn version_words() {
    for (word, major) in [
        (V5_0, Some(5)),
        (V5_1, Some(5)),
        (V5_2, Some(5)),
        (V6, Some(6)),
        (0x0100_7000, Some(7)),
        (0x0100_9500, Some(9)),
        (0x0200_04B0, Some(12)),
        (0x0200_0640, Some(16)),
        (V17, Some(17)),
        (0x0400_0A28, Some(26)),
        (0x0300_0A28, Some(26)),
        (0x0100_4000, None),
        (0x0200_0190, None),
        (0x0300_0000, None),
        (0x0900_FFFF, None),
    ] {
        assert_eq!(major_version(word), major, "{word:08X}");
    }
}

#[test]
fn narrow_names() {
    assert_eq!(decode_narrow("Größe".as_bytes()), "Größe");
    assert_eq!(
        decode_narrow(b"Gr\xF6\xDFe \x80\x99\x81"),
        "Größe \u{20AC}\u{2122}\u{81}"
    );
}

#[test]
fn volume_positions() {
    let header = Set::new(V6).header(None);
    let volume = Set::new(V6).volume();
    let position = |name: &str, data: &[u8], present: &[&str]| {
        volume_position(name, data, &|name| present.contains(&name))
    };
    let set = ["data1.hdr", "data1.cab"];
    assert_eq!(position("data1.hdr", &header, &set), None);
    assert_eq!(position("data1.cab", &volume, &set), Some(1));
    assert_eq!(position("data1.cab", &header, &set), Some(1));
    assert_eq!(position("data12.cab", &volume, &set), Some(12));
    assert_eq!(position("DATA2.CAB", &volume, &["DATA1.CAB"]), Some(2));
    assert_eq!(position("Data2.cab", &volume, &["DATA1.HDR"]), Some(2));
    assert_eq!(position("data1.cab", &volume, &["data1.cab"]), None);
    assert_eq!(position("data2.cab", &volume, &["data2.cab"]), None);
    assert_eq!(position("data02.cab", &volume, &set), None);
    assert_eq!(position("data2.cab", b"MSCF", &set), None);
    // `data11.cab` may be volume 1 of the stem `data1`, with its own list.
    assert_eq!(position("data11.cab", &header, &set), None);
    assert_eq!(position("data11.cab", &volume, &["data11.hdr"]), Some(1));
}

#[test]
fn volumes_alone_name_what_they_need() {
    let volume = Set::new(V6).volume();
    for name in ["data1.cab", "data23.cab"] {
        let error = open(&[(name, volume.clone())], name).err().unwrap();
        assert!(error.to_string().contains("'data1.hdr'"), "{error}");
    }
}

// =============================================================================
// Sets
// =============================================================================

#[test]
fn every_version_lists_its_members() {
    for version in [V5_0, V5_1, V5_2, V6, 0x0200_0640, V17] {
        let mut set = Set::new(version);
        set.directories.push("sub\\\\deep");
        set.raw("", 8, b"", b"");
        set.stored("raw.bin", b"stored");
        set.packed("text.txt", b"packed text").directory = 1;
        set.packed("empty", b"").offset = 0xFFFF;
        set.files[3].packed = 0;
        set.stored("outside", b"elsewhere").offset = 0;
        set.groups = vec![("Main/One\\Two", 0, 2), ("Ungültig", 3, 4)];
        let container = set.open();
        assert_eq!(
            listing(&container),
            [
                ("Main_One_Two/raw.bin".into(), b"stored".to_vec()),
                (
                    "Main_One_Two/sub/deep/text.txt".into(),
                    b"packed text".to_vec()
                ),
                ("Ungültig/empty".into(), Vec::new()),
            ],
            "{version:08X}"
        );
        assert_eq!(container.skipped_entries(), None);
        assert_eq!(container.info().entry_count, Some(3));
        assert_eq!(container.info().format, ContainerFormat::InstallShieldCab);
        assert_eq!(container.consumed_siblings(), ["data1.cab"]);

        // The same through the volume.
        let through = open(&set.files(), "data1.cab").unwrap();
        assert_eq!(listing(&through), listing(&container));
        assert_eq!(through.consumed_siblings(), ["data1.hdr"]);
    }
}

#[test]
fn embedded_list_and_both_compression_forms() {
    let mut set = Set::new(V5_0);
    set.packed("chunks", b"in chunks");
    let flushed = [deflate_stored(b"flushed", false), FLUSH.to_vec()].concat();
    set.raw("flushed", 4, &flushed, b"flushed");
    // Ends like the flushed form.
    set.packed("chunk with marker", &[1, 0, 0, 0xFF, 0xFF]);
    set.groups = vec![("G", 0, 2)];
    let embedded = set.header(Some(&set.data));
    for name in ["setup1.cab", "renamed"] {
        let container = open(&[(name, embedded.clone())], name).unwrap();
        assert_eq!(
            listing(&container),
            [
                ("G/chunks".into(), b"in chunks".to_vec()),
                ("G/flushed".into(), b"flushed".to_vec()),
                ("G/chunk with marker".into(), vec![1, 0, 0, 0xFF, 0xFF]),
            ]
        );
        assert_eq!(container.skipped_entries(), None);
    }

    // A header file wins, unless it is unusable.
    let mut other = Set::new(V5_0);
    other.stored("other", b"");
    let files = |header: Vec<u8>| [("setup1.cab", embedded.clone()), ("setup1.hdr", header)];
    let container = open(&files(other.header(None)), "setup1.cab").unwrap();
    assert_eq!(paths(&container), ["other"]);
    let mut broken = other.header(None);
    broken.truncate(0x300);
    let container = open(&files(broken), "setup1.cab").unwrap();
    assert_eq!(paths(&container).len(), 3);
}

#[test]
fn metadata_names_method_and_time() {
    let mut set = Set::new(V6);
    set.stored("raw", b"raw");
    set.packed("packed", b"packed");
    let mut methods = Vec::new();
    set.open()
        .visit(&mut |entry| {
            let metadata = entry.metadata.unwrap();
            assert_eq!(metadata.modified, Timestamp::from_dos(0x266E, 0x645C));
            assert!(metadata.modified.is_some());
            methods.push(metadata.compression_method.clone().unwrap());
            Ok(true)
        })
        .unwrap();
    assert_eq!(methods, ["stored", "deflate"]);
}

#[test]
fn hostile_names_stay_inside() {
    let mut set = Set::new(V6);
    set.directories = vec!["..\\..\\C:\\", "a/./b"];
    set.stored("..", b"1");
    set.stored("a\\..\\b", b"2").directory = 1;
    set.stored("", b"3").directory = 9;
    set.groups = vec![("..", 0, 0)];
    let container = set.open();
    assert_eq!(paths(&container), ["__/__/__/C_/__", "a/_/b/a_.._b", "_"]);
    assert_skipped(&container, "folder");
}

#[test]
fn obfuscated_members() {
    let plain = [b'x'; 200];
    let mut set = Set::new(V6);
    set.raw("raw", 2, &obfuscate(&plain), &plain);
    set.raw("packed", 6, &obfuscate(&chunk(&plain)), &plain);
    assert!(listing(&set.open()).iter().all(|(_, data)| *data == plain));
    assert_eq!(set.open().skipped_entries(), None);

    // Plain in version 5, unless only the other reading has the right MD5.
    let mut set = Set::new(V5_2);
    set.raw("plain raw", 2, &plain, &plain);
    set.raw("plain packed", 6, &chunk(&plain), &plain);
    set.raw("raw", 2, &obfuscate(&plain), &plain);
    set.raw("packed", 6, &obfuscate(&chunk(&plain)), &plain);
    let found = listing(&set.open());
    assert_eq!(found.len(), 4);
    assert!(found.iter().all(|(_, data)| *data == plain));
}

#[test]
fn checksums() {
    for version in [V5_2, V6] {
        let mut set = Set::new(version);
        set.packed("bad", b"text").md5[0] ^= 1;
        set.packed("unchecked", b"text").md5 = [0; 16];
        let container = set.open();
        assert_eq!(paths(&container), ["unchecked"]);
        assert_skipped(&container, "'bad' fails its MD5 check");
    }
}

#[test]
fn links_lead_to_the_owner() {
    let mut set = Set::new(V6);
    set.packed("owner", b"shared").link = (2, 99);
    set.stored("alias", b"").link = (3, 0);
    set.stored("second alias", b"").link = (1, 1);
    for file in &mut set.files[1..] {
        file.volume = 7;
    }
    let found = listing(&set.open());
    assert_eq!(found.len(), 3);
    assert!(found.iter().all(|(_, data)| data == b"shared"));

    set.stored("own", b"").link = (1, 3);
    set.stored("later", b"").link = (1, 5);
    set.raw("", 8, b"", b"");
    set.stored("invalid", b"").link = (1, 5);
    set.stored("outside", b"").link = (1, u32::MAX);
    let container = set.open();
    assert_eq!(paths(&container).len(), 3);
    assert_skipped(
        &container,
        "'own' refers to a file that does not exist (and 3 more)",
    );
}

#[test]
fn damaged_group_lists() {
    let mut set = Set::new(V6);
    set.stored("a", b"a");
    set.stored("b", b"b");
    set.stored("c", b"c");
    // The list starts with the last of these.
    set.groups = vec![
        ("late", 0, 2),
        ("reversed", 2, 1),
        ("long", 0, 3),
        ("first", 1, 1),
    ];
    let container = set.open();
    assert_eq!(paths(&container), ["late/a", "first/b", "late/c"]);
    assert_skipped(&container, "a file group is damaged (and 1 more)");

    // A node that follows itself.
    let mut header = set.header(None);
    let at = DATA_START + 0x3E;
    let node = u32::from_le_bytes(header[at..at + 4].try_into().unwrap());
    let next = DATA_START + node as usize + 8;
    header[next..next + 4].copy_from_slice(&node.to_le_bytes());
    let files = [("data1.hdr", header), ("data1.cab", set.volume())];
    let container = open(&files, "data1.hdr").unwrap();
    assert_eq!(paths(&container), ["a", "first/b", "c"]);
    assert_skipped(&container, "a list of file groups is damaged");
}

#[test]
fn only_external_files_are_explained() {
    let mut set = Set::new(V5_2);
    set.stored("outside", b"elsewhere").offset = 0;
    let container = set.open();
    assert!(paths(&container).is_empty());
    assert_skipped(&container, "all 1 files lie beside the cabinet");
}

// Three volumes; `long` starts at the very end of the first one.
fn split_files(version: u32) -> Vec<(&'static str, Vec<u8>)> {
    let long: Vec<u8> = (0..=255).cycle().take(1000).collect();
    let bytes = chunk(&long);
    let mut set = Set::new(version);
    set.stored("before", b"before");
    set.raw("long", 5, &[], &long).packed = bytes.len() as u64;
    set.stored("after", b"after");
    set.files[2].offset = (DATA_START + 500) as u64;
    set.files[2].volume = 3;
    let end = DATA_START + 6;
    let (middle, last) = bytes.split_at(bytes.len() - 500);
    vec![
        ("data1.hdr", set.header(None)),
        (
            "data1.cab",
            volume(version, 2, (0, 1), &[(0, 0), (end, 0)], b"before"),
        ),
        (
            "data2.cab",
            volume(
                version,
                2,
                (1, 1),
                &[(0, 0), (DATA_START, middle.len())],
                middle,
            ),
        ),
        (
            "data3.cab",
            volume(
                version,
                1,
                (1, 2),
                &[(DATA_START, 500)],
                &[last, b"after"].concat(),
            ),
        ),
    ]
}

#[test]
fn split_members_are_joined() {
    for version in [V5_2, V6] {
        let files = split_files(version);
        let container = open(&files, "data1.hdr").unwrap();
        assert_eq!(paths(&container), ["before", "long", "after"]);
        assert_eq!(container.skipped_entries(), None);
        assert_eq!(
            container.consumed_siblings(),
            ["data1.cab", "data2.cab", "data3.cab"]
        );

        for (missing, left) in [(1, "after"), (2, "before after"), (3, "before")] {
            // Volume 1 holds none of the bytes of `long`, and version 5 finds
            // members by what the volumes say.
            let left = if version == V5_2 && missing == 1 {
                "long after"
            } else {
                left
            };
            let mut files = files.clone();
            files.remove(missing);
            let container = open(&files, "data1.hdr").unwrap();
            assert_eq!(paths(&container).join(" "), left, "without {missing}");
            assert_skipped(&container, "not available");
            assert_eq!(container.consumed_siblings().len(), 2);
        }
    }
}

#[test]
fn volumes_of_other_sets_and_versions() {
    let mut files = split_files(V6);
    // A file list of its own under the name of a later volume.
    files.push(("data4.cab", Set::new(V6).header(None)));
    assert_eq!(
        open(&files, "data1.hdr").unwrap().consumed_siblings().len(),
        3
    );

    files[3].1[4..8].copy_from_slice(&0x0100_7000u32.to_le_bytes());
    let container = open(&files, "data1.hdr").unwrap();
    assert_eq!(paths(&container).len(), 3);
    assert_skipped(&container, "volume 3 is of another version");

    files[3].1.truncate(30);
    let container = open(&files, "data1.hdr").unwrap();
    assert_eq!(paths(&container), ["before"]);
    assert_skipped(&container, "volume 3 of the set is damaged");
}

#[test]
fn far_volumes_are_asked_for_by_number_only() {
    let mut set = Set::new(V6);
    for index in 0..500u16 {
        set.stored("far", b"x").volume = 1000 + 3 * index;
    }
    set.files[1].volume = 0;
    let header = set.header(None);
    let asked = RefCell::new(Vec::new());
    let container = InstallShieldCabContainer::from_bytes_with_siblings(
        &header,
        "set".into(),
        1,
        "data1.hdr",
        &|name| {
            asked.borrow_mut().push(String::from(name));
            (name == "data1000.cab").then(|| set.volume())
        },
    )
    .unwrap();
    assert_eq!(paths(&container), ["far"]);
    assert_eq!(container.consumed_siblings(), ["data1000.cab"]);
    assert!(asked.borrow().len() < 400, "{}", asked.borrow().len());
}

// =============================================================================
// Access by name
// =============================================================================

#[test]
fn files_are_found_by_name() {
    let mut set = Set::new(V6);
    set.packed("One.TXT", b"one");
    set.packed("twice", b"two");
    set.packed("TWICE", b"three");
    set.packed("bad", b"four").md5 = [1; 16];
    set.groups = vec![("Größe", 0, 3)];
    let container = set.open();
    assert_eq!(container.read_file("GRÖSSE/one.txt").as_deref(), None);
    assert_eq!(
        container.read_file("GRÖßE/one.txt").as_deref(),
        Some(&b"one"[..])
    );
    assert_eq!(container.read_file("größe/bad").as_deref(), None);
    assert!(container.has_file("größe/bad"));
    assert!(!container.has_file("größe/none"));
    assert!(container.replay_matches("Größe/One.TXT", b"one"));
    assert!(!container.replay_matches("Größe/twice", b"two"));
    let cue = |limit| container.read_cue_file("größe/a.cue", "one.txt", limit);
    assert_eq!(cue(3).as_deref(), Some(&b"one"[..]));
    assert!(cue(2).is_none());
}

#[test]
fn reads_by_name_share_a_budget() {
    let mut set = Set::new(V6);
    set.stored("big", &vec![0; 1024 * 1024]);
    let container = set.open();
    container.read_work.store(3 * 1024, Ordering::Relaxed);
    assert!(container.read_file("big").is_some());
    assert!(container.read_file("big").is_none());
    assert_eq!(paths(&container).len(), 1);
}

// =============================================================================
// Hostile input
// =============================================================================

#[test]
fn declared_sizes_are_not_trusted() {
    let mut set = Set::new(V6);
    set.packed("huge", b"x").size = u64::MAX;
    set.packed("large", b"x").size = 1 << 31;
    set.packed("long", b"x").size = 2;
    set.packed("short", b"xyz").size = 2;
    set.stored("past the end", b"x").size = 1000;
    set.stored("far", b"x").offset = u64::MAX;
    set.packed("fine", b"fine");
    let container = open(
        &[("data1.hdr", set.header(None)), ("data1.cab", set.volume())],
        "data1.hdr",
    )
    .unwrap();
    assert_eq!(paths(&container), ["fine"]);
    assert_skipped(&container, "'huge' exceeds the size limit (and 5 more)");
}

#[test]
fn shared_data_is_bounded_by_the_budget() {
    let plain = vec![0; 60_000];
    let mut set = Set::new(V6);
    set.packed("owner", &plain);
    for _ in 0..3000 {
        set.stored("alias", b"").link = (1, 0);
    }
    let mut container = set.open();
    container.work = 16 * 1024 * 1024;
    let listed = paths(&container).len();
    assert!((100..200).contains(&listed), "{listed}");
    assert_skipped(&container, "output budget");
}

#[test]
fn counts_must_fit_the_file() {
    for (version, at) in [
        (V5_2, 0x1C),
        (V5_2, 0x28),
        (V6, 0x1C),
        (V6, 0x28),
        (V6, 0x2C),
    ] {
        let mut set = Set::new(version);
        set.stored("a", b"a");
        let mut header = set.header(None);
        header[DATA_START + at + 3] = 0x7F;
        assert!(open(&[("data1.hdr", header)], "data1.hdr").is_err());
    }
}

#[test]
fn overlong_names_are_left_out() {
    let mut set = Set::new(V6);
    set.stored(&"n".repeat(4097), b"1");
    set.stored(&"n".repeat(4096), b"2");
    let container = set.open();
    assert_eq!(paths(&container).len(), 1);
    assert_skipped(&container, "the name of file 0 is damaged");
}

#[test]
fn depth_zero_and_foreign_data_are_rejected() {
    let open = |data: &[u8], depth| {
        InstallShieldCabContainer::from_bytes_with_siblings(
            data,
            String::new(),
            depth,
            "data1.hdr",
            &|_| None,
        )
    };
    assert!(open(&Set::new(V6).header(None), 0).is_err());
    assert!(open(&Set::new(V6).header(None), 1).is_ok());
    assert!(open(b"MSCF", 1).is_err());
    assert!(!is_installshield_cabinet(b"ISc("));
}

#[test]
fn truncated_and_altered_sets_never_panic() {
    let mut embedded = Set::new(V5_0);
    embedded.packed("chunks", b"in chunks");
    let flushed = [deflate_stored(b"flushed", false), FLUSH.to_vec()].concat();
    embedded.raw("flushed", 4, &flushed, b"flushed");
    embedded.groups = vec![("G", 0, 1), ("H", 0, 0)];
    let mut wide = Set::new(V17);
    wide.raw("one", 6, &obfuscate(&chunk(b"one")), b"one");
    wide.stored("two", b"").link = (1, 0);
    wide.groups = vec![("G", 0, 1)];

    for files in [
        vec![("data1.cab", embedded.header(Some(&embedded.data)))],
        wide.files(),
        split_files(V5_2),
        split_files(V6),
    ] {
        let opener = files[0].0;
        let try_with = |which: usize, data: Vec<u8>| {
            let mut files = files.clone();
            files[which].1 = data;
            if let Ok(container) = open(&files, opener) {
                listing(&container);
                container.skipped_entries();
            }
        };
        for (which, (_, data)) in files.iter().enumerate() {
            for len in 0..data.len() {
                try_with(which, data[..len].to_vec());
            }
            for at in 0..data.len() {
                for value in [data[at] ^ 0xFF, data[at] ^ 1, 0x80] {
                    let mut data = data.clone();
                    data[at] = value;
                    try_with(which, data);
                }
            }
        }
    }
}

#[test]
fn a_set_inside_a_set_finds_its_volumes() {
    let mut inner = Set::new(V6);
    inner.groups.push(("In", 0, 0));
    inner.packed("deep.txt", b"deep");
    let inner = inner.files();
    let mut outer = Set::new(V6);
    outer.groups.push(("Out", 0, inner.len() as u32 - 1));
    for (name, data) in &inner {
        outer.stored(name, data);
    }

    let directory = std::env::temp_dir().join(format!("unretro-iscab-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    for (name, data) in outer.files() {
        std::fs::write(directory.join(name), data).unwrap();
    }
    let mut found = Vec::new();
    let report = crate::Loader::from_path(directory.join("data1.hdr"))
        .visit_with_report(crate::EntryType::Leaves, |entry| {
            found.push((entry.path.to_string(), entry.data.to_vec()));
            Ok(crate::VisitAction::Continue)
        })
        .unwrap();
    std::fs::remove_dir_all(&directory).unwrap();
    assert_eq!(found.len(), 1, "{found:?} {:?}", report.diagnostics);
    assert!(found[0].0.ends_with("/In/deep.txt"));
    assert_eq!(found[0].1, b"deep");
}
