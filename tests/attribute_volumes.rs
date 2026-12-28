//! Attributes and names written to FAT and Macintosh volumes and fork wrappers.
#![cfg(all(feature = "edit", feature = "dos", feature = "macintosh"))]

use std::io::{Cursor, Read};
use std::process::Command;
use unretro::{
    EditErrorKind, EditTransaction, EntryType, Error, FileAttributes, Loader, Metadata, Timestamp,
    VisitAction,
};

const RSRC: &str = "/..namedfork/rsrc";
// 2001-02-03 04:05:07.
const TIME: i64 = 981_173_107;

fn gunzip(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    flate2::read::GzDecoder::new(bytes)
        .read_to_end(&mut out)
        .unwrap();
    out
}

fn edit(bytes: &[u8]) -> EditTransaction {
    edit_as(bytes, "a.img")
}

fn edit_as(bytes: &[u8], name: &str) -> EditTransaction {
    Loader::from_bytes(bytes.to_vec(), name).edit().unwrap()
}

fn listing(bytes: &[u8], name: &str) -> Vec<(String, Vec<u8>, Metadata)> {
    let prefix = format!("{name}/");
    let mut found = Vec::new();
    Loader::from_bytes(bytes.to_vec(), name)
        .visit(EntryType::All, |e| {
            if let Some(path) = e.path.strip_prefix(&prefix) {
                let metadata = e.metadata.cloned().unwrap_or_default();
                found.push((path.to_owned(), e.data.to_vec(), metadata));
            }
            Ok(VisitAction::Handled)
        })
        .unwrap();
    found
}

fn unsupported(result: unretro::Result<()>) -> String {
    match result.unwrap_err() {
        Error::Edit(err) if err.kind == EditErrorKind::UnsupportedMetadata => err.to_string(),
        other => panic!("{other}"),
    }
}

fn types(type_code: &[u8; 4], creator: &[u8; 4]) -> FileAttributes {
    FileAttributes::new().with_type_creator(*type_code, *creator)
}

fn plus() -> Vec<u8> {
    gunzip(include_bytes!("../testdata/mac-edit/plus.img.gz"))
}

fn hfsx() -> Vec<u8> {
    gunzip(include_bytes!("../testdata/mac-edit/hfsx.img.gz"))
}

fn classic() -> Vec<u8> {
    gunzip(include_bytes!("../testdata/mac-edit/classic.img.gz"))
}

fn mfs() -> Vec<u8> {
    gunzip(include_bytes!("../testdata/mac-edit/mfs.img.gz"))
}

#[test]
fn hfs_plus_refuses_the_file_types_of_links() {
    for original in [plus(), hfsx()] {
        for (code, creator) in [(b"hlnk", b"hfs+"), (b"fdrp", b"MACS"), (b"hlnk", b"TEST")] {
            let mut tx = edit(&original);
            let message = unsupported(tx.set_attributes("Readme", &types(code, creator)));
            assert!(message.contains("link"), "{message}");
            assert!(
                unsupported(tx.replace_with(
                    "Readme",
                    b"replaced".as_slice(),
                    &types(code, creator)
                ))
                .contains("link")
            );
            // Nothing was staged.
            assert_eq!(tx.commit_bytes().unwrap(), original);
        }
        // The creator of a link means nothing without its type.
        let mut tx = edit(&original);
        tx.set_attributes("Readme", &types(b"TEXT", b"hfs+"))
            .unwrap();
        let out = tx.commit_bytes().unwrap();
        assert_eq!(
            listing(&out, "a.img").len(),
            listing(&original, "a.img").len()
        );
        let mut tx = edit(&out);
        tx.set_attributes("Readme", &types(b"TEXT", b"ttxt"))
            .unwrap();
        tx.commit_bytes().unwrap();
    }
}

#[test]
fn classic_mac_volumes_give_link_types_no_meaning() {
    for original in [classic(), mfs()] {
        let mut tx = edit(&original);
        tx.set_attributes("Readme", &types(b"hlnk", b"hfs+"))
            .unwrap();
        let out = tx.commit_bytes().unwrap();
        let mut tx = edit(&out);
        tx.replace("Readme", b"replaced").unwrap();
        let found = listing(&tx.commit_bytes().unwrap(), "a.img");
        let file = found.iter().find(|(path, ..)| path == "Readme").unwrap();
        assert_eq!(file.1, b"replaced");
        assert_eq!(file.2.type_code, Some(*b"hlnk"));
    }
}

fn floppies() -> [Vec<u8>; 3] {
    [
        gunzip(include_bytes!("../testdata/fat/notes-12.img.gz")),
        gunzip(include_bytes!("../testdata/fat/notes-16.img.gz")),
        gunzip(include_bytes!("../testdata/fat/notes-32.img.gz")),
    ]
}

fn run(program: &str, args: &[&str]) {
    match Command::new(program).args(args).output() {
        Ok(o) => assert!(
            o.status.success(),
            "{program}: {} {}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        ),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => panic!("{program}: {e}"),
    }
}

// Editable again, sound to other tools, and with a short name for every file.
fn assert_sound(image: &[u8], dir: &str) -> Vec<(String, String)> {
    edit(image);
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("a.img");
    std::fs::write(&path, image).unwrap();
    run("fsck_msdos", &["-n", path.to_str().unwrap()]);
    run("7zz", &["t", "-tFAT", path.to_str().unwrap()]);
    let fs = fatfs::FileSystem::new(Cursor::new(image.to_vec()), fatfs::FsOptions::new());
    let fs = fs.unwrap();
    let mut names = Vec::new();
    let mut taken = std::collections::BTreeSet::new();
    let root = fs.root_dir();
    let dir = if dir.is_empty() {
        root
    } else {
        root.open_dir(dir).unwrap()
    };
    for entry in dir.iter() {
        let entry = entry.unwrap();
        let (long, short) = (entry.file_name(), entry.short_file_name());
        if long == "." || long == ".." {
            continue;
        }
        assert!(!short.starts_with(['.', ' ']), "{long}: {short}");
        assert!(taken.insert(long.to_ascii_uppercase()), "{long}");
        if !short.eq_ignore_ascii_case(&long) {
            assert!(taken.insert(short.clone()), "{long}: {short}");
        }
        names.push((long, short));
    }
    names
}

const SHAPES: &[&str] = &[
    "._x",
    "._a",
    "._y",
    ".x",
    ".y",
    "..x",
    "...x",
    ".x.y",
    ". x",
    ".+",
    "._+",
    "+",
    "=",
    "[]",
    "+.+",
    "~1",
    "~1.x",
    "~1._X",
    "x~1",
    "x~2",
    "_x~1",
    "_x~2",
    "a.b.c.d",
    "a..b",
    "name with spaces.text",
    "trailing .txt",
    "longname one.txt",
    "longname two.txt",
    "longna~1.txt",
    "LONGNA~2.TXT",
    "longname three.txt",
    "con",
    "nul.txt",
    "aux.long",
    "COM1",
    "lpt1._x",
    "%",
    "#{}'`!@^&()-$",
];

#[test]
fn every_accepted_fat_name_gets_a_valid_alias() {
    for original in floppies() {
        for dir in ["", "notes"] {
            let path = |name: &str| {
                if dir.is_empty() {
                    name.to_owned()
                } else {
                    format!("{dir}/{name}")
                }
            };
            let forward: Vec<_> = SHAPES.to_vec();
            let backward: Vec<_> = SHAPES.iter().rev().copied().collect();
            for names in [forward, backward] {
                // All in one transaction, then one at a time.
                let mut tx = edit(&original);
                for name in &names {
                    tx.add(&path(name), name.as_bytes()).unwrap();
                }
                let out = tx.commit_bytes().unwrap();
                let found = assert_sound(&out, dir);
                let tx = edit(&out);
                for name in &names {
                    assert!(found.iter().any(|(long, _)| long == name), "{name}");
                    assert_eq!(tx.read(&path(name)).unwrap(), name.as_bytes());
                }
                let mut image = original.clone();
                for name in &names {
                    let mut tx = edit(&image);
                    match tx.add(&path(name), name.as_bytes()) {
                        Ok(()) => image = tx.commit_bytes().unwrap(),
                        // An alias from an earlier commit can hold the name.
                        Err(Error::Edit(err)) => {
                            assert_eq!(err.kind, EditErrorKind::AlreadyExists, "{name}");
                        }
                        Err(err) => panic!("{name}: {err}"),
                    }
                }
                assert_sound(&image, dir);
            }
        }
    }
}

#[test]
fn generated_fat_names_can_be_edited_again() {
    let mut state = 0x2545_f491_4f6c_dd1d_u64;
    let mut next = |n: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 33) as usize % n
    };
    let alphabet = b"..._~~ab1+ =";
    let [fat12, _, fat32] = floppies();
    for round in 0..20 {
        let mut image = if round % 10 == 0 { &fat32 } else { &fat12 }.clone();
        for _ in 0..3 {
            let mut tx = edit(&image);
            let mut names = Vec::new();
            for _ in 0..25 {
                let name: String = (0..=next(11))
                    .map(|_| alphabet[next(alphabet.len())] as char)
                    .collect();
                if tx.add(&format!("notes/{name}"), b"x").is_ok() {
                    names.push(name);
                } else if !name.ends_with(['.', ' ']) && !name.starts_with(' ') {
                    // Only a name in use may be refused.
                    let taken = tx.add(&format!("notes/{name}"), b"x").unwrap_err();
                    assert!(
                        matches!(&taken, Error::Edit(e) if e.kind == EditErrorKind::AlreadyExists),
                        "{name}: {taken}"
                    );
                }
            }
            image = tx.commit_bytes().unwrap();
            let tx = edit(&image);
            for name in &names {
                assert_eq!(tx.read(&format!("notes/{name}")).unwrap(), b"x", "{name}");
            }
        }
        assert_sound(&image, "notes");
        // Freed slots and aliases can be used again.
        let mut tx = edit(&image);
        let names = assert_sound(&image, "notes");
        for (name, _) in names.iter().step_by(2) {
            tx.delete(&format!("notes/{name}")).unwrap();
        }
        tx.add("notes/._x.fresh", b"1").unwrap();
        tx.add("notes/.new", b"2").unwrap();
        assert_sound(&tx.commit_bytes().unwrap(), "notes");
    }
}

#[test]
fn new_fat_aliases_avoid_long_names_that_look_like_one() {
    // A file named `longna~1.txt` whose own alias is something else.
    let [original, ..] = floppies();
    let mut tx = edit(&original);
    tx.add("longna~1.txt", b"first").unwrap();
    let mut image = tx.commit_bytes().unwrap();
    let at = image.windows(11).position(|w| w == b"LONGNA~1TXT").unwrap();
    image[at..at + 11].copy_from_slice(b"OTHER   TXT");
    let sum = b"OTHER   TXT"
        .iter()
        .fold(0u8, |c, b| c.rotate_right(1).wrapping_add(*b));
    assert_eq!(image[at - 32 + 11], 0xf);
    image[at - 32 + 13] = sum;
    let mut tx = edit(&image);
    tx.add("longname.text", b"second").unwrap();
    tx.add("longname one.txt", b"third").unwrap();
    let out = tx.commit_bytes().unwrap();
    let names = assert_sound(&out, "");
    assert!(names.contains(&("longna~1.txt".into(), "OTHER.TXT".into())));
    assert!(names.contains(&("longname one.txt".into(), "LONGNA~2.TXT".into())));
    assert_eq!(edit(&out).read("longna~1.txt").unwrap(), b"first");
}

#[test]
fn fat_refuses_names_it_cannot_store_when_staging() {
    let [original, ..] = floppies();
    let mut tx = edit(&original);
    for name in [
        "x.",
        "x ",
        "...",
        "caf\u{e9}",
        "\u{65e5}\u{672c}",
        "a:b",
        "a?",
        "a\u{7f}",
    ] {
        let Err(Error::Edit(err)) = tx.add(name, b"x") else {
            panic!("{name}");
        };
        assert_eq!(err.kind, EditErrorKind::InvalidPath, "{name}");
    }
    let long = "n".repeat(255);
    assert!(tx.add(&format!("{long}n"), b"x").is_err());
    tx.add(&long, b"x").unwrap();
    assert_sound(&tx.commit_bytes().unwrap(), "");
}

#[test]
fn mac_attributes_of_a_one_letter_fat_file_leave_the_image_editable() {
    for original in floppies() {
        let mut tx = edit(&original);
        tx.add_with("x", b"data".as_slice(), &types(b"TEXT", b"ttxt"))
            .unwrap();
        tx.add("a", b"data").unwrap();
        tx.set_attributes("a", &types(b"TEXT", b"ttxt")).unwrap();
        let out = tx.commit_bytes().unwrap();
        assert_sound(&out, "");
        let mut tx = edit(&out);
        tx.set_attributes("x", &types(b"APPL", b"TEST")).unwrap();
        let out = tx.commit_bytes().unwrap();
        assert_sound(&out, "");
        let found = listing(&out, "a.img");
        let file = found.iter().find(|(path, ..)| path == "x").unwrap();
        assert_eq!(file.2.type_code, Some(*b"APPL"));
    }
}

#[test]
fn an_unchanged_fat_creation_time_keeps_its_hundredths() {
    let [original, ..] = floppies();
    let mut tx = edit(&original);
    let created = Timestamp::local(TIME);
    let attributes = FileAttributes::new().with_created(created);
    tx.add_with("FILE.TXT", b"1".as_slice(), &attributes)
        .unwrap();
    let mut image = tx.commit_bytes().unwrap();
    let at = image.windows(11).position(|w| w == b"FILE    TXT").unwrap();
    assert_eq!(image[at + 13], 100);
    image[at + 13] = 157;
    let read = listing(&image, "a.img");
    let metadata = &read.iter().find(|(p, ..)| p == "FILE.TXT").unwrap().2;
    assert_eq!(metadata.created, Some(created));
    let mut tx = edit(&image);
    tx.set_attributes("FILE.TXT", &metadata.into()).unwrap();
    assert_eq!(tx.commit_bytes().unwrap(), image);
    // One second earlier is the same two-second time.
    let mut tx = edit(&image);
    let earlier = FileAttributes::new().with_created(Timestamp::local(TIME - 1));
    tx.set_attributes("FILE.TXT", &earlier).unwrap();
    assert_eq!(tx.commit_bytes().unwrap()[at + 13], 0);
}

fn apple(magic: u32, version: u32, records: &[(u32, &[u8])]) -> Vec<u8> {
    let mut out = [magic, version].map(u32::to_be_bytes).concat();
    out.resize(24, 0);
    out.extend((records.len() as u16).to_be_bytes());
    let mut at = 26 + 12 * records.len() as u32;
    for (id, data) in records {
        for n in [*id, at, data.len() as u32] {
            out.extend(n.to_be_bytes());
        }
        at += data.len() as u32;
    }
    for (_, data) in records {
        out.extend_from_slice(data);
    }
    out
}

#[test]
fn an_apple_single_file_without_a_data_fork_takes_attributes_with_an_empty_one() {
    let single = apple(0x51600, 0x20000, &[(3, b"Game"), (9, &[0; 32])]);
    let found = listing(&single, "a.as");
    assert_eq!((found[0].0.as_str(), found[0].1.len()), ("Game", 0));
    let mut tx = edit_as(&single, "a.as");
    let err = tx
        .set_attributes("Game", &types(b"APPL", b"TEST"))
        .unwrap_err();
    assert!(err.to_string().contains("add it, empty"), "{err}");
    tx.add_with("Game", Vec::new(), &types(b"APPL", b"TEST"))
        .unwrap();
    let out = tx.commit_bytes().unwrap();
    let found = listing(&out, "a.as");
    assert_eq!((found[0].0.as_str(), found[0].1.len()), ("Game", 0));
    assert_eq!(found[0].2.type_code, Some(*b"APPL"));
    let mut tx = edit_as(&out, "a.as");
    tx.set_attributes("Game", &types(b"TEXT", b"TEST")).unwrap();
    tx.commit_bytes().unwrap();
}

#[test]
fn version_1_apple_files_keep_dates_where_they_are() {
    let dated = FileAttributes::new().with_modified(Timestamp::utc(TIME));
    let dates = [0; 16];
    for (records, allowed) in [
        (
            vec![(3, b"Game".as_slice()), (1, b"data"), (7, &dates)],
            false,
        ),
        (vec![(3, b"Game".as_slice()), (1, b"data")], false),
        (
            vec![
                (3, b"Game".as_slice()),
                (1, b"data"),
                (7, &dates),
                (8, &dates),
            ],
            false,
        ),
        (
            vec![(3, b"Game".as_slice()), (1, b"data"), (8, &dates)],
            true,
        ),
    ] {
        let single = apple(0x51600, 0x10000, &records);
        let mut tx = edit_as(&single, "a.as");
        if allowed {
            tx.set_attributes("Game", &dated).unwrap();
            let found = listing(&tx.commit_bytes().unwrap(), "a.as");
            assert_eq!(found[0].2.modified, dated.modified);
            continue;
        }
        let message = unsupported(tx.set_attributes("Game", &dated));
        assert!(message.contains("version 1"), "{message}");
        // Other attributes have the same place in both versions.
        tx.set_attributes("Game", &types(b"APPL", b"TEST")).unwrap();
        let found = listing(&tx.commit_bytes().unwrap(), "a.as");
        assert_eq!(found[0].2.type_code, Some(*b"APPL"));
    }
    let double = apple(0x51607, 0x10000, &[(9, &[0; 32]), (7, &dates), (2, &[])]);
    let mut tx = edit_as(&double, "a");
    assert!(unsupported(tx.set_attributes("..namedfork/rsrc", &dated)).contains("version 1"));
    // Version 2 is unaffected.
    let single = apple(0x51600, 0x20000, &[(3, b"Game"), (1, b"data")]);
    let mut tx = edit_as(&single, "a.as");
    tx.set_attributes("Game", &dated).unwrap();
    tx.commit_bytes().unwrap();
}

// MacBinary I.
fn macbinary() -> Vec<u8> {
    let mut out = vec![0; 256];
    out[1] = 4;
    out[2..6].copy_from_slice(b"Game");
    out[65..73].copy_from_slice(b"TEXTttxt");
    out[86] = 4;
    out[128..132].copy_from_slice(b"data");
    out
}

fn macbinary_crc(bytes: &[u8]) -> u16 {
    bytes.iter().fold(0, |crc, &byte| {
        (0..8).fold(crc ^ (u16::from(byte) << 8), |crc, _| {
            (crc << 1) ^ if crc & 0x8000 != 0 { 0x1021 } else { 0 }
        })
    })
}

fn binhex(data: &[u8], rsrc: &[u8]) -> Vec<u8> {
    const ALPHABET: &[u8; 64] =
        b"!\"#$%&'()*+,-012345689@ABCDEFGHIJKLMNPQRSTUVXYZ[`abcdefhijklmpqr";
    let mut header = b"\x01x\0TEXTttxt\0\0".to_vec();
    header.extend((data.len() as u32).to_be_bytes());
    header.extend((rsrc.len() as u32).to_be_bytes());
    let mut plain = Vec::new();
    for part in [header.as_slice(), data, rsrc] {
        plain.extend(part);
        plain.extend(macbinary_crc(part).to_be_bytes());
    }
    let mut bits = Vec::new();
    for byte in plain {
        let escaped = if byte == 0x90 {
            vec![0x90, 0]
        } else {
            vec![byte]
        };
        for byte in escaped {
            bits.extend((0..8).rev().map(|i| (byte >> i) & 1));
        }
    }
    let mut out = b"(This file must be converted with BinHex 4.0)\r\r:".to_vec();
    for six in bits.chunks(6) {
        let n = (0..6).fold(0, |n, i| (n << 1) | six.get(i).copied().unwrap_or(0));
        out.push(ALPHABET[usize::from(n)]);
    }
    out.push(b':');
    out
}

#[test]
fn zero_finder_flags_are_stored_wherever_type_and_creator_are() {
    let mut formats = vec![
        ("plus.img", plus()),
        ("hfsx.img", hfsx()),
        ("hfs.img", classic()),
        ("mfs.img", mfs()),
        ("a.bin", macbinary()),
        ("a.hqx", binhex(b"data", b"")),
        (
            "a.as",
            apple(0x51600, 0x20000, &[(3, b"Game"), (1, b"data")]),
        ),
        (
            "a.sit",
            include_bytes!("../testdata/stuffit/classic-m1-both-forks.sit").to_vec(),
        ),
        (
            "b.sit",
            include_bytes!("../testdata/stuffit/sit5-m13-both-forks.sit").to_vec(),
        ),
        (
            "a.cpt",
            include_bytes!("../testdata/compactpro/test-image.cpt").to_vec(),
        ),
    ];
    let [fat, ..] = floppies();
    formats.push(("fat.img", fat));
    for (name, original) in formats {
        let path = listing(&original, name)
            .into_iter()
            .find(|(path, ..)| !path.contains(RSRC))
            .unwrap()
            .0;
        let find = |bytes: &[u8]| {
            let all = listing(bytes, name);
            all.into_iter().find(|(p, ..)| *p == path).unwrap().2
        };
        // Bundle and custom icon bits, all in the byte MacBinary I has.
        let mut tx = edit_as(&original, name);
        let wanted = types(b"APPL", b"TEST").with_finder_flags(0x2400);
        tx.set_attributes(&path, &wanted).unwrap();
        let out = tx.commit_bytes().unwrap();
        assert_eq!(find(&out).finder_flags, Some(0x2400), "{name}");
        let mut tx = edit_as(&out, name);
        let wanted = types(b"TEXT", b"TEST").with_finder_flags(0);
        tx.set_attributes(&path, &wanted).unwrap();
        let metadata = find(&tx.commit_bytes().unwrap());
        assert_eq!(metadata.finder_flags, None, "{name}");
        assert_eq!(metadata.type_code, Some(*b"TEXT"), "{name}");
    }
}

#[test]
fn empty_apple_single_records_follow_a_shorter_fork() {
    // Descriptors of id, offset and length.
    let single = |records: &[(u32, u32, u32)], body: &[u8]| {
        let mut out = apple(0x51600, 0x20000, &[]);
        out[24..26].copy_from_slice(&(records.len() as u16).to_be_bytes());
        for n in records.iter().flat_map(|r| [r.0, r.1, r.2]) {
            out.extend(n.to_be_bytes());
        }
        [out, body.to_vec()].concat()
    };
    let flags = FileAttributes::new().with_finder_flags(0x4000);
    let dates = FileAttributes::new().with_modified(Timestamp::utc(TIME));
    for (id, attributes) in [(9, &flags), (8, &dates)] {
        let source = single(&[(3, 62, 4), (1, 66, 4), (id, 70, 0)], b"Gamedata");
        for data in [&b"x"[..], b"", b"much longer data"] {
            for changes in [vec![], vec![attributes]] {
                let mut tx = edit_as(&source, "a.as");
                tx.replace("Game", data).unwrap();
                for attributes in &changes {
                    tx.set_attributes("Game", attributes).unwrap();
                }
                let out = tx.commit_bytes().unwrap();
                let found = listing(&out, "a.as");
                assert_eq!((found[0].0.as_str(), found[0].1.as_slice()), ("Game", data));
                if !changes.is_empty() {
                    let metadata = FileAttributes::from(&found[0].2);
                    assert_eq!(
                        metadata.finder_flags.unwrap_or(0),
                        attributes.finder_flags.unwrap_or(0)
                    );
                    assert_eq!(metadata.modified, attributes.modified);
                }
                // Every descriptor is still in range, so another edit works.
                let mut tx = edit_as(&out, "a.as");
                tx.replace_with("Game", b"again".as_slice(), attributes)
                    .unwrap();
                assert_eq!(listing(&tx.commit_bytes().unwrap(), "a.as")[0].1, b"again");
            }
        }
    }
}
