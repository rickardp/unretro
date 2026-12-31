//! File attributes and resource forks written through edit transactions, read
//! back by this crate and, where installed, by other tools.
#![cfg(all(feature = "edit", feature = "full"))]

use std::collections::BTreeMap;
use std::io::Read;
use std::process::Command;
use unretro::{
    EditErrorKind, EditTransaction, EntryType, Error, FileAttributes, Loader, Metadata, Timestamp,
    VisitAction,
};

const RSRC: &str = "/..namedfork/rsrc";
// 2001-02-03 04:05:06.
const DAY: i64 = 981_173_106;

type Listing = BTreeMap<String, (Vec<u8>, Metadata)>;

fn listing(bytes: &[u8], name: &str) -> Listing {
    let mut found = BTreeMap::new();
    let prefix = format!("{name}/");
    Loader::from_bytes(bytes.to_vec(), name)
        .visit(EntryType::All, |e| {
            if let Some(path) = e.path.strip_prefix(&prefix) {
                let metadata = e.metadata.cloned().unwrap_or_default();
                found.insert(path.to_owned(), (e.data.to_vec(), metadata));
            }
            Ok(VisitAction::Handled)
        })
        .unwrap();
    found
}

fn edit(bytes: &[u8], name: &str) -> EditTransaction {
    Loader::from_bytes(bytes.to_vec(), name).edit().unwrap()
}

fn commit(bytes: &[u8], name: &str, stage: impl FnOnce(&mut EditTransaction)) -> Vec<u8> {
    let mut tx = edit(bytes, name);
    stage(&mut tx);
    tx.commit_bytes().unwrap()
}

fn kind(result: unretro::Result<()>) -> EditErrorKind {
    match result.unwrap_err() {
        Error::Edit(err) => err.kind,
        other => panic!("{other}"),
    }
}

fn gunzip(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    flate2::read::GzDecoder::new(bytes)
        .read_to_end(&mut out)
        .unwrap();
    out
}

fn hex(s: &str) -> Vec<u8> {
    s.split_ascii_whitespace()
        .map(|v| u8::from_str_radix(v, 16).unwrap())
        .collect()
}

// A resource fork with one 'TEXT' resource, ID 128.
fn fork(text: &[u8]) -> Vec<u8> {
    let data_len = 4 + text.len() as u32;
    let mut out = Vec::new();
    for n in [256, 256 + data_len, data_len, 50] {
        out.extend(n.to_be_bytes());
    }
    out.resize(256, 0);
    out.extend((text.len() as u32).to_be_bytes());
    out.extend(text);
    out.extend([0; 24]);
    for n in [28u16, 50, 0] {
        out.extend(n.to_be_bytes());
    }
    out.extend(b"TEXT");
    for n in [0u16, 10, 128, 0xffff, 0, 0, 0, 0] {
        out.extend(n.to_be_bytes());
    }
    out
}

fn mac() -> FileAttributes {
    FileAttributes::new()
        .with_type_creator(*b"APPL", *b"TEST")
        .with_finder_flags(0x2100)
}

fn assert_mac(metadata: &Metadata, context: &str) {
    assert_eq!(metadata.type_code, Some(*b"APPL"), "{context}");
    assert_eq!(metadata.creator_code, Some(*b"TEST"), "{context}");
    assert_eq!(metadata.finder_flags, Some(0x2100), "{context}");
}

const RAR5: &str = "52 61 72 21 1a 07 01 00 c5 1a 33 32 03 01 00 00 15 0a 5e 31 14 02 02 0e
 04 0e a4 83 02 18 a7 55 7b 00 01 05 61 2e 74 78 74 48 65 6c 6c 6f 2c 20
 77 6f 72 6c 64 21 0a 19 b2 3a 35 03 05 00 00";
// Its member has an extended time that refines the DOS one.
const RAR4: &str = "52 61 72 21 1A 07 00 CF 90 73 00 00 0D 00 00 00 00 00 00 00
 34 40 74 20 90 32 00 18 00 00 00 18 00 00 00 03 00 88 59 0B A3 20 43 2A
 14 30 05 00 A4 81 00 00 61 2E 74 78 74 C0 CF 0F 41 6D 5D EF 2E 42 A3 20 43 2A
 68 65 6C 6C 6F 20 68 65 6C 6C 6F 20 68 65 6C 6C 6F 20 68 65 6C 6C 6F 0A
 C4 3D 7B 00 40 07 00";

fn empty_zip() -> Vec<u8> {
    let mut bytes = b"PK\x05\x06".to_vec();
    bytes.resize(22, 0);
    bytes
}

fn empty_sevenzip() -> Vec<u8> {
    let mut bytes = hex("37 7A BC AF 27 1C 00 04 8D 9B D5 0F");
    bytes.resize(32, 0);
    bytes
}

fn empty_cpio() -> Vec<u8> {
    let header = format!("070701{:088}{:08X}{:08}", 0, 11, 0);
    [header.as_bytes(), b"TRAILER!!!\0\0\0\0"].concat()
}

fn empty_pak() -> Vec<u8> {
    [b"PACK".as_slice(), &12u32.to_le_bytes(), &[0; 4]].concat()
}

// Archives without fields for Mac attributes, and what `modified` looks like
// in each: `None` for formats without one.
fn foreign() -> Vec<(&'static str, Vec<u8>, Option<Timestamp>)> {
    let local = Some(Timestamp::local(DAY));
    let utc = Some(Timestamp::utc(DAY));
    vec![
        ("a.zip", empty_zip(), utc),
        ("a.tar", vec![0; 1024], utc),
        ("a.cpio", empty_cpio(), utc),
        ("a.lha", vec![0], local),
        (
            "a.arj",
            include_bytes!("../testdata/arj/m0.arj").to_vec(),
            local,
        ),
        ("a.rar", hex(RAR4), local),
        ("b.rar", hex(RAR5), utc),
        ("a.7z", empty_sevenzip(), utc),
        ("a.pak", empty_pak(), None),
        (
            "a.img",
            gunzip(include_bytes!("../testdata/fat/notes-16.img.gz")),
            local,
        ),
    ]
}

#[test]
fn copying_a_mac_file_keeps_its_fork_and_every_attribute() {
    for (name, original) in [
        (
            "a.sit",
            include_bytes!("../testdata/stuffit/classic-m1-both-forks.sit").as_slice(),
        ),
        (
            "b.sit",
            include_bytes!("../testdata/stuffit/sit5-m13-both-forks.sit"),
        ),
        (
            "a.cpt",
            include_bytes!("../testdata/compactpro/test-image.cpt"),
        ),
    ] {
        let before = listing(original, name);
        let (path, (data, metadata)) = before
            .iter()
            .find(|(path, (_, m))| !path.ends_with(RSRC) && m.type_code.is_some())
            .unwrap();
        assert!(metadata.modified.is_some() && metadata.created.is_some());
        let tx = edit(original, name);
        let rsrc = tx.read(&format!("{path}{RSRC}")).unwrap();
        assert!(!rsrc.is_empty(), "{name}");
        let out = commit(original, name, |tx| {
            tx.add_with("Copy", data.as_slice(), &metadata.into())
                .unwrap();
            tx.add(&format!("Copy{RSRC}"), rsrc.as_slice()).unwrap();
            assert_eq!(tx.read(&format!("Copy{RSRC}")).unwrap(), rsrc);
        });
        let after = listing(&out, name);
        let copy = &after["Copy"];
        assert_eq!(&copy.0, data);
        assert_eq!(
            FileAttributes::from(&copy.1),
            FileAttributes::from(metadata),
            "{name}"
        );
        assert_eq!(edit(&out, name).read(&format!("Copy{RSRC}")).unwrap(), rsrc);
        for (path, entry) in &before {
            assert_eq!(&after[path], entry, "{name}: {path}");
        }
    }
}

#[test]
fn attributes_of_existing_mac_files_change_alone_and_with_the_data() {
    for (name, original) in [
        (
            "a.sit",
            include_bytes!("../testdata/stuffit/classic-m1-both-forks.sit").as_slice(),
        ),
        (
            "b.sit",
            include_bytes!("../testdata/stuffit/sit5-m13-both-forks.sit"),
        ),
        (
            "a.cpt",
            include_bytes!("../testdata/compactpro/test-image.cpt"),
        ),
    ] {
        let before = listing(original, name);
        let path = before
            .iter()
            .find(|(path, (_, m))| !path.ends_with(RSRC) && m.type_code.is_some())
            .unwrap()
            .0;
        let out = commit(original, name, |tx| {
            tx.set_attributes(path, &mac()).unwrap();
            let time = FileAttributes::new().with_modified(Timestamp::local(DAY));
            tx.set_attributes(path, &time).unwrap();
        });
        let after = &listing(&out, name)[path];
        assert_eq!(after.0, before[path].0);
        assert_mac(&after.1, name);
        assert_eq!(after.1.modified, Some(Timestamp::local(DAY)));
        assert_eq!(after.1.created, before[path].1.created);
        let out = commit(&out, name, |tx| {
            let clear = FileAttributes::new().with_finder_flags(0);
            tx.replace_with(path, b"new".as_slice(), &clear).unwrap();
        });
        let after = &listing(&out, name)[path];
        assert_eq!(after.0, b"new");
        assert_eq!(after.1.finder_flags, None);
        assert_eq!(after.1.type_code, Some(*b"APPL"));
    }
}

#[test]
fn formats_without_mac_fields_use_an_apple_double_file() {
    for (name, original, modified) in foreign() {
        let mut wanted = mac();
        wanted.modified = modified;
        // FAT and 7z have a creation time of their own; macOS rejects one in
        // AppleDouble.
        let created = match name {
            "a.img" => Some(Timestamp::local(DAY - 1)),
            "a.7z" => Some(Timestamp::utc(DAY - 1)),
            _ => None,
        };
        wanted.created = created;
        let before = listing(&original, name);
        if created.is_none() {
            let dated = mac().with_created(Timestamp::utc(DAY));
            let result = edit(&original, name).add_with("App", b"data".as_slice(), &dated);
            let message = result.as_ref().unwrap_err().to_string();
            assert!(
                message.contains("cannot store a creation time"),
                "{message}"
            );
            assert_eq!(kind(result), EditErrorKind::UnsupportedMetadata, "{name}");
        }
        let out = commit(&original, name, |tx| {
            tx.add_with("App", b"data".as_slice(), &wanted).unwrap();
            tx.add(&format!("App{RSRC}"), fork(b"one")).unwrap();
            assert_eq!(tx.read(&format!("App{RSRC}")).unwrap(), fork(b"one"));
            assert_eq!(
                kind(tx.add(&format!("App{RSRC}"), fork(b"two"))),
                EditErrorKind::AlreadyExists
            );
        });
        let after = listing(&out, name);
        // The reader folds the AppleDouble file into the data file.
        let new: Vec<_> = after
            .keys()
            .filter(|path| !before.contains_key(*path))
            .collect();
        assert_eq!(new, ["App", "App/..namedfork/rsrc"], "{name}");
        assert_mac(&after["App"].1, name);
        assert_eq!(after["App"].0, b"data");
        assert_eq!(after["App"].1.modified, modified, "{name}");
        assert_eq!(after["App"].1.created, created, "{name}");
        assert_eq!(after[&format!("App{RSRC}")].0, fork(b"one"), "{name}");
        for (path, entry) in &before {
            assert_eq!(&after[path], entry, "{name}: {path}");
        }
        let sidecar = if name == "a.zip" {
            "__MACOSX/._App"
        } else {
            "._App"
        };
        assert!(edit(&out, name).read(sidecar).is_ok(), "{name}");

        // A later transaction updates the same file.
        let out = commit(&out, name, |tx| {
            let clear = FileAttributes::new().with_finder_flags(0);
            tx.set_attributes("App", &clear).unwrap();
            tx.replace(&format!("App{RSRC}"), fork(b"a longer one"))
                .unwrap();
        });
        let after = listing(&out, name);
        assert_eq!(after["App"].1.finder_flags, None);
        assert_eq!(after["App"].1.type_code, Some(*b"APPL"));
        assert_eq!(after["App"].1.created, created);
        assert_eq!(after[&format!("App{RSRC}")].0, fork(b"a longer one"));
        assert_eq!(after.len(), before.len() + 2);
        let out = commit(&out, name, |tx| {
            tx.delete(&format!("App{RSRC}")).unwrap();
            assert!(tx.read(&format!("App{RSRC}")).is_err());
        });
        let after = listing(&out, name);
        assert!(!after.contains_key(&format!("App{RSRC}")), "{name}");
        assert_eq!(after["App"].1.type_code, Some(*b"APPL"));
    }
}

#[test]
fn dos_attributes_are_stored_and_cleared() {
    let bits = |bits| FileAttributes::new().with_dos_attributes(bits);
    for (name, original, _) in foreign() {
        if matches!(name, "a.tar" | "a.cpio" | "a.pak") {
            let mut tx = edit(&original, name);
            assert_eq!(
                kind(tx.add_with("new", b"1".as_slice(), &bits(0))),
                EditErrorKind::UnsupportedMetadata
            );
            continue;
        }
        let before = listing(&original, name);
        let out = commit(&original, name, |tx| {
            tx.add_with("NEW", b"1".as_slice(), &bits(0x23)).unwrap();
            tx.add("PLAIN", b"2".as_slice()).unwrap();
        });
        let found = listing(&out, name);
        assert_eq!(found["NEW"].1.dos_attributes, Some(0x23), "{name}");
        assert_eq!(found["NEW"].1.mode, None, "{name}");
        for (path, entry) in &before {
            assert_eq!(&found[path], entry, "{name}: {path}");
        }
        let time = found["NEW"].1.modified;
        // Clearing is not the same as leaving alone.
        let out = commit(&out, name, |tx| tx.set_attributes("NEW", &bits(0)).unwrap());
        let found = listing(&out, name);
        assert_eq!(found["NEW"].0, b"1");
        assert_eq!(found["NEW"].1.dos_attributes, Some(0), "{name}");
        assert_eq!(found["NEW"].1.modified, time, "{name}");
        // Copying what was read back stores the same.
        let copy = FileAttributes::from(&found["NEW"].1);
        let out = commit(&out, name, |tx| {
            tx.add_with("COPY", b"1".as_slice(), &copy).unwrap()
        });
        assert_eq!(listing(&out, name)["COPY"].1, found["NEW"].1, "{name}");
        // The directory bit is not a file attribute.
        assert_eq!(
            kind(edit(&out, name).set_attributes("NEW", &bits(0x10))),
            EditErrorKind::UnsupportedMetadata
        );
    }
}

#[test]
fn unix_modes_are_stored_and_reported() {
    let mode = |mode| FileAttributes::new().with_mode(mode);
    for (name, original, _) in foreign() {
        if !matches!(
            name,
            "a.zip" | "a.tar" | "a.cpio" | "a.rar" | "b.rar" | "a.7z"
        ) {
            continue;
        }
        let out = commit(&original, name, |tx| {
            tx.add_with("d/new", b"1".as_slice(), &mode(0o750)).unwrap();
        });
        let found = listing(&out, name);
        assert_eq!(found["d/new"].1.mode.as_deref(), Some("-rwxr-x---"));
        assert_eq!(found["d/new"].1.dos_attributes, None, "{name}");
        let out = commit(&out, name, |tx| {
            tx.set_attributes("d/new", &mode(0o604)).unwrap();
        });
        let found = listing(&out, name);
        assert_eq!(found["d/new"].1.mode.as_deref(), Some("-rw----r--"));
        // Neither is derived from the other.
        let dos = FileAttributes::new().with_dos_attributes(1);
        assert_eq!(
            kind(edit(&out, name).set_attributes("d/new", &dos)),
            EditErrorKind::UnsupportedMetadata
        );
        if !matches!(name, "a.tar" | "a.cpio") {
            let mut tx = edit(&out, name);
            tx.add_with("both", b"1".as_slice(), &dos).unwrap();
            assert_eq!(
                kind(tx.set_attributes("both", &mode(0o600))),
                EditErrorKind::UnsupportedMetadata
            );
        }
    }
}

#[test]
fn lha_extended_headers_hold_mode_and_dos_attributes() {
    let mut changed = [0; 2];
    for file in [
        include_bytes!("../testdata/lha/hdr-l0-unix.lha").as_slice(),
        include_bytes!("../testdata/lha/hdr-l1.lha"),
        include_bytes!("../testdata/lha/hdr-l2.lha"),
        include_bytes!("../testdata/lha/hdr-l3.lha"),
    ] {
        let before = listing(file, "a.lha");
        for (path, (data, metadata)) in &before {
            let mut set = FileAttributes::new();
            set.mode = metadata.mode.as_ref().map(|_| 0o751);
            set.dos_attributes = metadata.dos_attributes.map(|_| 0x06);
            changed[0] += usize::from(set.mode.is_some());
            changed[1] += usize::from(set.dos_attributes.is_some());
            let mut tx = edit(file, "a.lha");
            match tx.set_attributes(path, &set) {
                Ok(()) => {}
                // Unknown extended headers.
                Err(Error::Edit(err)) if err.kind == EditErrorKind::UnsupportedMember => continue,
                Err(err) => panic!("{path}: {err}"),
            }
            let after = listing(&tx.commit_bytes().unwrap(), "a.lha");
            assert_eq!(&after[path].0, data);
            assert_eq!(after[path].1.dos_attributes, set.dos_attributes, "{path}");
            assert_eq!(
                after[path].1.mode.as_deref(),
                set.mode.map(|_| "-rwxr-x--x"),
                "{path}"
            );
            assert_eq!(after[path].1.modified, metadata.modified);
        }
    }
    assert!(changed.iter().all(|&n| n > 0), "{changed:?}");
}

#[test]
fn clearing_read_only_unlocks_a_fat_file() {
    let bits = |bits| FileAttributes::new().with_dos_attributes(bits);
    let image = gunzip(include_bytes!("../testdata/fat/notes-16.img.gz"));
    let image = commit(&image, "a.img", |tx| {
        tx.add_with("LOCKED", b"old".as_slice(), &bits(0x21))
            .unwrap();
    });
    let mut tx = edit(&image, "a.img");
    assert!(tx.replace("LOCKED", b"new".as_slice()).is_err());
    assert!(tx.delete("LOCKED").is_err());
    // Other attributes do not lift the protection.
    tx.set_attributes("LOCKED", &bits(0x02 | 0x01)).unwrap();
    assert!(tx.replace("LOCKED", b"new".as_slice()).is_err());
    tx.set_attributes("LOCKED", &bits(0x20)).unwrap();
    tx.replace("LOCKED", b"new contents".as_slice()).unwrap();
    // It can be locked again along with the new data.
    tx.set_attributes("LOCKED", &bits(0x21)).unwrap();
    let image = tx.commit_bytes().unwrap();
    let found = listing(&image, "a.img");
    assert_eq!(found["LOCKED"].0, b"new contents");
    assert_eq!(found["LOCKED"].1.dos_attributes, Some(0x21));

    let image = commit(&image, "a.img", |tx| {
        tx.set_attributes("LOCKED", &bits(0)).unwrap();
    });
    let image = commit(&image, "a.img", |tx| tx.delete("LOCKED").unwrap());
    assert!(!listing(&image, "a.img").contains_key("LOCKED"));
}

#[test]
fn mac_formats_reject_dos_attributes() {
    let bits = FileAttributes::new().with_dos_attributes(0x01);
    for (name, file) in [
        (
            "a.sit",
            include_bytes!("../testdata/stuffit/classic-m1-both-forks.sit").to_vec(),
        ),
        (
            "a.cpt",
            include_bytes!("../testdata/compactpro/test-image.cpt").to_vec(),
        ),
        ("a.bin", macbinary(true)),
    ] {
        let path = listing(&file, name)
            .into_keys()
            .find(|path| !path.ends_with(RSRC))
            .unwrap();
        assert_eq!(
            kind(edit(&file, name).set_attributes(&path, &bits)),
            EditErrorKind::UnsupportedMetadata,
            "{name}"
        );
    }
}

#[test]
fn existing_members_get_new_times() {
    for (name, original, modified) in foreign() {
        if modified.is_none() {
            continue;
        }
        let before = listing(&original, name);
        let Some((path, (data, old))) = before.iter().find(|(p, _)| !p.contains('/')) else {
            continue;
        };
        // ARJ fixtures come from a Unix host, unlike additions.
        let modified = Timestamp {
            seconds: DAY,
            ..old.modified.or(modified).unwrap()
        };
        // An odd second, which DOS times cannot hold.
        let time = Timestamp {
            seconds: modified.seconds + 1,
            ..modified
        };
        let stored = Timestamp {
            seconds: if modified.local && name != "a.rar" {
                modified.seconds
            } else {
                time.seconds
            },
            ..modified
        };
        let set = FileAttributes::new().with_modified(time);
        let out = commit(&original, name, |tx| tx.set_attributes(path, &set).unwrap());
        let after = listing(&out, name);
        assert_eq!(&after[path].0, data);
        assert_eq!(after[path].1.modified, Some(stored), "{name}");
        for (other, entry) in before.iter().filter(|(p, _)| *p != path) {
            assert_eq!(&after[other], entry, "{name}: {other}");
        }
    }
}

#[test]
fn lha_header_levels_take_the_time_they_store() {
    for (file, local) in [
        (
            include_bytes!("../testdata/lha/hdr-l0-dos.lha").as_slice(),
            true,
        ),
        (include_bytes!("../testdata/lha/hdr-l0-unix.lha"), false),
        (include_bytes!("../testdata/lha/hdr-l2.lha"), false),
        (include_bytes!("../testdata/lha/hdr-l3.lha"), false),
    ] {
        let before = listing(file, "a.lha");
        let path = before.keys().next().unwrap();
        let time = Timestamp {
            seconds: DAY,
            local,
        };
        let set = FileAttributes::new().with_modified(time);
        let out = commit(file, "a.lha", |tx| tx.set_attributes(path, &set).unwrap());
        let after = listing(&out, "a.lha");
        assert_eq!(after[path].0, before[path].0);
        assert_eq!(after[path].1.modified, Some(time));
        let other = Timestamp {
            seconds: DAY,
            local: !local,
        };
        let set = FileAttributes::new().with_modified(other);
        assert_eq!(
            kind(edit(file, "a.lha").set_attributes(path, &set)),
            EditErrorKind::UnsupportedMetadata
        );
    }
}

#[test]
fn zip_keeps_one_clock_per_entry() {
    let local = FileAttributes::new().with_modified(Timestamp::local(DAY));
    let utc = FileAttributes::new().with_modified(Timestamp::utc(DAY));
    let zip = commit(&empty_zip(), "a.zip", |tx| {
        tx.add_with("local", b"1".as_slice(), &local).unwrap();
        tx.add_with("utc", b"2".as_slice(), &utc).unwrap();
        tx.add("plain", b"3".as_slice()).unwrap();
    });
    let found = listing(&zip, "a.zip");
    assert_eq!(found["local"].1.modified, Some(Timestamp::local(DAY)));
    assert_eq!(found["utc"].1.modified, Some(Timestamp::utc(DAY)));
    // A zone-less time would be hidden behind the recorded UTC one.
    assert_eq!(
        kind(edit(&zip, "a.zip").set_attributes("utc", &local)),
        EditErrorKind::UnsupportedMetadata
    );
    let later = FileAttributes::new()
        .with_modified(Timestamp::utc(-5))
        .with_mode(0o755);
    let zip = commit(&zip, "a.zip", |tx| {
        tx.set_attributes("utc", &later).unwrap();
        tx.set_attributes("local", &later).unwrap();
    });
    let found = listing(&zip, "a.zip");
    assert_eq!(found["utc"].1.modified, Some(Timestamp::utc(-5)));
    assert_eq!(found["local"].1.modified, Some(Timestamp::utc(-5)));
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(zip)).unwrap();
    assert_eq!(zip.by_name("utc").unwrap().unix_mode(), Some(0o100_755));
    assert_eq!(zip.by_name("plain").unwrap().unix_mode(), Some(0o100_644));
}

#[test]
fn tar_time_replaces_a_pax_record_and_mode_keeps_the_header() {
    let mut writer = tar::Builder::new(Vec::new());
    let long = "n".repeat(150);
    writer
        .append_pax_extensions([
            ("path", long.as_bytes()),
            ("mtime", b"1.5".as_slice()),
            ("comment", b"kept"),
        ])
        .unwrap();
    let mut header = tar::Header::new_ustar();
    header.set_size(4);
    header.set_mode(0o600);
    header.set_uid(7);
    writer.append_data(&mut header, "x", &b"body"[..]).unwrap();
    let source = writer.into_inner().unwrap();
    let wanted = FileAttributes::new()
        .with_modified(Timestamp::utc(DAY))
        .with_mode(0o751);
    let out = commit(&source, "a.tar", |tx| {
        tx.set_attributes(&long, &wanted).unwrap();
    });
    let found = &listing(&out, "a.tar")[&long];
    assert_eq!(FileAttributes::from(&found.1), wanted);
    let mut archive = tar::Archive::new(out.as_slice());
    let mut entry = archive.entries().unwrap().next().unwrap().unwrap();
    assert_eq!(entry.header().uid().unwrap(), 7);
    let pax: Vec<_> = entry
        .pax_extensions()
        .unwrap()
        .unwrap()
        .map(|record| record.unwrap().value().unwrap().to_owned())
        .collect();
    assert_eq!(pax, [long, DAY.to_string(), "kept".to_owned()]);
}

#[test]
fn gzip_time_updates_the_optional_header_checksum() {
    let plain = flate2::GzBuilder::new()
        .filename("f")
        .write(Vec::new(), flate2::Compression::default());
    let mut source = plain.finish().unwrap();
    let crc = |header: &[u8]| {
        let mut crc = flate2::Crc::new();
        crc.update(header);
        (crc.sum() as u16).to_le_bytes()
    };
    source[3] |= 2;
    let checksum = crc(&source[..12]);
    source.splice(12..12, checksum);
    let set = FileAttributes::new().with_modified(Timestamp::utc(DAY));
    let out = commit(&source, "f.gz", |tx| tx.set_attributes("f", &set).unwrap());
    assert_eq!(out[12..14], crc(&out[..12]));
    assert_eq!(
        listing(&out, "f.gz")["f"].1.modified,
        Some(Timestamp::utc(DAY))
    );
    assert_eq!(
        kind(edit(&source, "f.gz").set_attributes("f", &mac())),
        EditErrorKind::UnsupportedMetadata
    );
}

#[test]
fn mac_volumes_change_catalog_records_in_place() {
    for (name, image, local) in [
        (
            "classic.img",
            include_bytes!("../testdata/mac-edit/classic.img.gz").as_slice(),
            true,
        ),
        (
            "mfs.img",
            include_bytes!("../testdata/mac-edit/mfs.img.gz"),
            true,
        ),
        (
            "plus.img",
            include_bytes!("../testdata/mac-edit/plus.img.gz"),
            false,
        ),
        (
            "hfsx.img",
            include_bytes!("../testdata/mac-edit/hfsx.img.gz"),
            false,
        ),
        (
            "udco.dmg",
            include_bytes!("../testdata/mac-edit/mfs-udco.dmg.gz"),
            true,
        ),
    ] {
        let source = gunzip(image);
        let before = listing(&source, name);
        let path = before.keys().find(|p| !p.ends_with(RSRC)).unwrap();
        let time = |seconds| Timestamp { seconds, local };
        let wanted = mac().with_modified(time(DAY + 1)).with_created(time(DAY));
        let out = commit(&source, name, |tx| {
            tx.set_attributes(path, &wanted).unwrap();
        });
        let after = listing(&out, name);
        assert_eq!(FileAttributes::from(&after[path].1), wanted, "{name}");
        assert_eq!(after[path].0, before[path].0);
        for (other, entry) in before.iter().filter(|(p, _)| *p != path) {
            assert_eq!(after[other].0, entry.0, "{name}: {other}");
        }
        if name.ends_with(".img") {
            let changed = source.iter().zip(&out).filter(|(a, b)| a != b).count();
            assert_eq!(source.len(), out.len());
            assert!((1..=18).contains(&changed), "{name}: {changed}");
        }
    }
}

#[test]
fn compressed_mac_volumes_take_data_and_attributes_in_one_commit() {
    let dir = tempfile::tempdir().unwrap();
    for (name, image) in [
        (
            "udco.dmg",
            include_bytes!("../testdata/mac-edit/mfs-udco.dmg.gz").as_slice(),
        ),
        (
            "udzo.dmg",
            include_bytes!("../testdata/mac-edit/mfs-udzo.dmg.gz"),
        ),
        (
            "udbz.dmg",
            include_bytes!("../testdata/mac-edit/mfs-udbz.dmg.gz"),
        ),
        (
            "ulmo.dmg",
            include_bytes!("../testdata/mac-edit/mfs-ulmo.dmg.gz"),
        ),
    ] {
        let source = gunzip(image);
        let before = listing(&source, name);
        let path = before.keys().find(|p| !p.ends_with(RSRC)).unwrap();
        let data = vec![b'x'; before[path].0.len()];
        let wanted = mac().with_modified(Timestamp::local(DAY));
        let out = commit(&source, name, |tx| {
            tx.replace_with(path, data.clone(), &wanted).unwrap();
        });
        let after = listing(&out, name);
        assert_eq!(after[path].0, data, "{name}");
        assert_mac(&after[path].1, name);
        assert_eq!(after[path].1.modified, wanted.modified, "{name}");
        assert_eq!(after[path].1.created, before[path].1.created, "{name}");
        let file = dir.path().join(name);
        std::fs::write(&file, &out).unwrap();
        run("7zz", &["t".as_ref(), file.as_os_str()]);
    }
}

fn macbinary(crc: bool) -> Vec<u8> {
    let mut bytes = vec![0u8; 256];
    bytes[1] = 1;
    bytes[2] = b'x';
    bytes[65..73].copy_from_slice(b"TEXTttxt");
    bytes[86] = 4;
    bytes[128..132].copy_from_slice(b"body");
    if crc {
        bytes[122..124].copy_from_slice(&[129, 129]);
        let sum = macbinary_crc(&bytes[..124]);
        bytes[124..126].copy_from_slice(&sum.to_be_bytes());
    }
    bytes
}

fn macbinary_crc(bytes: &[u8]) -> u16 {
    bytes.iter().fold(0, |crc, &byte| {
        (0..8).fold(crc ^ (u16::from(byte) << 8), |crc, _| {
            (crc << 1) ^ if crc & 0x8000 != 0 { 0x1021 } else { 0 }
        })
    })
}

#[test]
fn single_file_wrappers_store_their_fields() {
    let dates = mac()
        .with_modified(Timestamp::local(DAY + 1))
        .with_created(Timestamp::local(DAY));
    let out = commit(&macbinary(true), "a.bin", |tx| {
        tx.replace_with("x", b"longer body".as_slice(), &dates)
            .unwrap();
    });
    let found = listing(&out, "a.bin");
    assert_eq!(FileAttributes::from(&found["x"].1), dates);
    assert_eq!(found["x"].0, b"longer body");
    assert_eq!(macbinary_crc(&out[..124]).to_be_bytes(), out[124..126]);
    let old = macbinary(false);
    let low = FileAttributes::new().with_finder_flags(0x2101);
    assert_eq!(
        kind(edit(&old, "a.bin").set_attributes("x", &low)),
        EditErrorKind::UnsupportedMetadata
    );
    let out = commit(&old, "a.bin", |tx| tx.set_attributes("x", &mac()).unwrap());
    assert_mac(&listing(&out, "a.bin")["x"].1, "MacBinary I");

    // An AppleSingle file with a name and a data fork only.
    let mut single = hex("00 05 16 00 00 02 00 00");
    single.resize(24, 0);
    single.extend(hex(
        "00 02 00 00 00 03 00 00 00 32 00 00 00 04 00 00 00 01 00 00 00 36 00 00 00 04",
    ));
    single.extend(b"Gamebody");
    let dates = mac()
        .with_modified(Timestamp::utc(DAY + 1))
        .with_created(Timestamp::utc(DAY));
    let out = commit(&single, "a.as", |tx| {
        tx.add(&format!("Game{RSRC}"), fork(b"one")).unwrap();
        tx.set_attributes("Game", &dates).unwrap();
    });
    let found = listing(&out, "a.as");
    assert_eq!(found["Game"].0, b"body");
    assert_eq!(FileAttributes::from(&found["Game"].1), dates);
    assert_eq!(found[&format!("Game{RSRC}")].0, fork(b"one"));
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
fn binhex_takes_finder_fields_but_no_dates() {
    let hqx = &binhex(b"some data", &fork(b"one"));
    let before = listing(hqx, "a.hqx");
    let path = before.keys().find(|p| !p.ends_with(RSRC)).unwrap();
    let out = commit(hqx, "a.hqx", |tx| tx.set_attributes(path, &mac()).unwrap());
    let after = listing(&out, "a.hqx");
    assert_mac(&after[path].1, "BinHex");
    assert_eq!(after[path].0, before[path].0);
    let dated = mac().with_created(Timestamp::local(DAY));
    assert_eq!(
        kind(edit(hqx, "a.hqx").set_attributes(path, &dated)),
        EditErrorKind::UnsupportedMetadata
    );
}

#[test]
fn a_rejected_attribute_stages_nothing() {
    let sit = include_bytes!("../testdata/stuffit/classic-m1-both-forks.sit");
    let mode = FileAttributes::new().with_mode(0o644);
    let mut tx = edit(sit, "a.sit");
    let result = tx.add_with("New", b"data".as_slice(), &mode);
    assert_eq!(kind(result), EditErrorKind::UnsupportedMetadata);
    assert!(tx.read("New").is_err());
    assert_eq!(
        kind(tx.add(&format!("New{RSRC}"), fork(b"one"))),
        EditErrorKind::NotFound
    );
    tx.add("New", b"data".as_slice()).unwrap();

    let zip = commit(&empty_zip(), "a.zip", |tx| {
        tx.add("x", b"old".as_slice()).unwrap();
        tx.add("y", b"y".as_slice()).unwrap();
    });
    let mut tx = edit(&zip, "a.zip");
    let bad = mac().with_mode(0o4755);
    let result = tx.replace_with("x", b"new".as_slice(), &bad);
    assert_eq!(kind(result), EditErrorKind::UnsupportedMetadata);
    let local = mac().with_created(Timestamp::local(DAY));
    let result = tx.replace_with("x", b"new".as_slice(), &local);
    assert_eq!(kind(result), EditErrorKind::UnsupportedMetadata);
    assert_eq!(tx.read("x").unwrap(), b"old");
    assert_eq!(tx.commit_bytes().unwrap(), zip);

    let mut tx = edit(&zip, "a.zip");
    assert_eq!(
        kind(tx.add(&format!("x{RSRC}"), b"not a fork".as_slice())),
        EditErrorKind::UnsupportedMember
    );
    tx.set_attributes("x", &mac()).unwrap();
    assert_eq!(kind(tx.delete("x")), EditErrorKind::Conflict);
    tx.delete("y").unwrap();
    assert_eq!(
        kind(tx.set_attributes("y", &mac())),
        EditErrorKind::NotFound
    );
}

#[test]
fn nested_archives_store_attributes_too() {
    let zip = commit(&empty_zip(), "in.zip", |tx| {
        tx.add("x", b"1".as_slice()).unwrap();
    });
    let tar = commit(&vec![0; 1024], "a.tar", |tx| {
        tx.add("in.zip", zip).unwrap();
    });
    let out = commit(&tar, "a.tar", |tx| {
        let mut inner = tx.container("in.zip").unwrap();
        inner.set_attributes("x", &mac()).unwrap();
        inner
            .set_attributes(
                "x",
                &FileAttributes::new().with_modified(Timestamp::utc(DAY)),
            )
            .unwrap();
        let time = FileAttributes::new().with_modified(Timestamp::utc(DAY));
        tx.set_attributes("in.zip", &time).unwrap();
    });
    let outer = &listing(&out, "a.tar")["in.zip"];
    assert_eq!(outer.1.modified, Some(Timestamp::utc(DAY)));
    let inner = &listing(&outer.0, "in.zip")["x"].1;
    assert_mac(inner, "nested");
    assert_eq!(inner.modified, Some(Timestamp::utc(DAY)));
}

fn run(tool: &str, args: &[&std::ffi::OsStr]) -> Option<String> {
    match Command::new(tool).env("TZ", "UTC").args(args).output() {
        Ok(out) => {
            assert!(out.status.success(), "{tool}: {out:?}");
            Some(String::from_utf8_lossy(&out.stdout).into_owned())
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        Err(err) => panic!("{err}"),
    }
}

#[test]
fn unar_reads_the_new_mac_files() {
    for (name, original) in [
        (
            "a.sit",
            include_bytes!("../testdata/stuffit/classic-m1-both-forks.sit").as_slice(),
        ),
        (
            "b.sit",
            include_bytes!("../testdata/stuffit/sit5-m13-both-forks.sit"),
        ),
        (
            "a.cpt",
            include_bytes!("../testdata/compactpro/test-image.cpt"),
        ),
    ] {
        let wanted = mac().with_modified(Timestamp::local(DAY));
        let out = commit(original, name, |tx| {
            tx.add_with("Copy", b"data".as_slice(), &wanted).unwrap();
            tx.add(&format!("Copy{RSRC}"), fork(b"one")).unwrap();
        });
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(name);
        std::fs::write(&path, out).unwrap();
        let Some(json) = run("lsar", &["-j".as_ref(), path.as_ref()]) else {
            return;
        };
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
        let rows = parsed["lsarContents"].as_array().unwrap();
        let find = |rsrc: bool| {
            rows.iter()
                .find(|r| r["XADFileName"] == "Copy" && (r["XADIsResourceFork"] == true) == rsrc)
                .unwrap_or_else(|| panic!("{name}: {json}"))
        };
        assert_eq!(find(false)["XADFileType"], 0x4150_504c, "{json}");
        assert_eq!(find(false)["XADFileCreator"], 0x5445_5354);
        assert_eq!(find(false)["XADFinderFlags"], 0x2100);
        assert_eq!(find(true)["XADFileSize"], fork(b"one").len());
        run("lsar", &["-t".as_ref(), path.as_ref()]);
    }
}

#[cfg(target_os = "macos")]
#[test]
fn macos_restores_forks_and_finder_info_from_zip_and_tar() {
    let wanted = mac().with_modified(Timestamp::utc(DAY));
    for (name, empty) in [("a.zip", empty_zip()), ("a.tar", vec![0; 1024])] {
        let out = commit(&empty, name, |tx| {
            tx.add("App", b"data".as_slice()).unwrap();
            tx.add_with("New", b"data".as_slice(), &wanted).unwrap();
            tx.add(&format!("New{RSRC}"), fork(b"one")).unwrap();
            tx.add("last", b"last".as_slice()).unwrap();
        });
        // An existing member gets its AppleDouble file in place, too.
        let out = commit(&out, name, |tx| {
            tx.set_attributes("App", &wanted).unwrap();
            tx.add(&format!("App{RSRC}"), fork(b"one")).unwrap();
        });
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(name);
        std::fs::write(&path, out).unwrap();
        let to = dir.path().join("out");
        std::fs::create_dir(&to).unwrap();
        let (tool, args): (_, [&std::ffi::OsStr; 4]) = if name == "a.zip" {
            (
                "/usr/bin/ditto",
                ["-x".as_ref(), "-k".as_ref(), path.as_ref(), to.as_ref()],
            )
        } else {
            (
                "/usr/bin/tar",
                ["-xpf".as_ref(), path.as_ref(), "-C".as_ref(), to.as_ref()],
            )
        };
        run(tool, &args).unwrap();
        for file in ["App", "New"] {
            let file = to.join(file);
            assert_eq!(
                std::fs::read(file.join("..namedfork/rsrc")).unwrap(),
                fork(b"one"),
                "{file:?} {name}"
            );
            let attrs = [
                "-px".as_ref(),
                "com.apple.FinderInfo".as_ref(),
                file.as_ref(),
            ];
            let info = run("/usr/bin/xattr", &attrs).unwrap();
            assert!(
                info.starts_with("41 50 50 4C 54 45 53 54 21 00"),
                "{file:?} {name}: {info}"
            );
        }
        assert_eq!(std::fs::read(to.join("last")).unwrap(), b"last");
    }
}

#[test]
fn a_fork_is_staged_without_attributes_and_never_with_them() {
    let none = FileAttributes::new();
    let sit = include_bytes!("../testdata/stuffit/classic-m1-both-forks.sit").to_vec();
    let rejected = |result| {
        assert_eq!(kind(result), EditErrorKind::UnsupportedMember);
    };
    let sources = foreign()
        .into_iter()
        .map(|(name, source, _)| (name, source))
        .chain([("a.sit", sit)]);
    for (name, source) in sources {
        let path = &format!("NEW{RSRC}");
        let out = commit(&source, name, |tx| {
            tx.add_with("NEW", b"data".as_slice(), &none).unwrap();
            rejected(tx.add_with(path, fork(b"one"), &mac()));
            assert_eq!(kind(tx.read(path).map(drop)), EditErrorKind::NotFound);
            tx.add_with(path, fork(b"one"), &none).unwrap();
        });
        assert_eq!(edit(&out, name).read(path).unwrap(), fork(b"one"), "{name}");
        let mut tx = edit(&out, name);
        rejected(tx.replace_with(path, fork(b"two"), &mac()));
        assert_eq!(tx.commit_bytes().unwrap(), out, "{name}");
        let out = commit(&out, name, |tx| {
            tx.replace_with(path, fork(b"two"), &none).unwrap();
        });
        assert_eq!(edit(&out, name).read(path).unwrap(), fork(b"two"), "{name}");
    }
}

#[test]
fn a_standalone_apple_double_file_takes_a_fork_and_attributes_together() {
    // Finder info and an empty fork.
    let mut source = hex("00 05 16 07 00 02 00 00");
    source.resize(24, 0);
    source.extend(hex(
        "00 02 00 00 00 09 00 00 00 32 00 00 00 20 00 00 00 02 00 00 00 52 00 00 00 00",
    ));
    source.resize(82, 0);
    let path = "..namedfork/rsrc";
    let mut tx = edit(&source, "._x");
    for bad in [
        mac().with_created(Timestamp::utc(DAY)),
        mac().with_mode(0o644),
    ] {
        let result = tx.add_with(path, fork(b"one"), &bad);
        assert_eq!(kind(result), EditErrorKind::UnsupportedMetadata);
        assert_eq!(tx.read(path).unwrap(), b"");
    }
    assert_eq!(tx.commit_bytes().unwrap(), source);

    for attributes in [FileAttributes::new(), mac()] {
        let out = commit(&source, "._x", |tx| {
            tx.add_with(path, fork(b"one"), &attributes).unwrap();
        });
        assert_eq!(edit(&out, "._x").read(path).unwrap(), fork(b"one"));
        let found = FileAttributes::from(&listing(&out, "._x")[path].1);
        assert_eq!(found, attributes);
        let out = commit(&out, "._x", |tx| {
            tx.replace_with(path, fork(b"two"), &mac()).unwrap();
        });
        assert_mac(&listing(&out, "._x")[path].1, "standalone");
    }
}

#[test]
fn a_rejected_payload_returns_its_budget() {
    let zip = commit(&empty_zip(), "a.zip", |tx| {
        tx.add("x", b"old".as_slice()).unwrap();
    });
    let mut limits = unretro::EditLimits::default();
    limits.max_retained_bytes = 1024;
    let mut tx = Loader::from_bytes(zip, "a.zip")
        .edit_with_limits(limits)
        .unwrap();
    let bad = FileAttributes::new().with_created(Timestamp::utc(DAY));
    for _ in 0..4 {
        let data = vec![1; 600];
        let result = tx.add_with("new", data.clone(), &bad);
        assert_eq!(kind(result), EditErrorKind::UnsupportedMetadata);
        let result = tx.replace_with("x", data, &bad);
        assert_eq!(kind(result), EditErrorKind::UnsupportedMetadata);
    }
    // Attributes staged before a rejected call survive it.
    let mode = FileAttributes::new().with_mode(0o600);
    tx.add_with("new", b"1".as_slice(), &mode).unwrap();
    assert!(tx.add_with("new", b"2".as_slice(), &bad).is_err());
    assert!(tx.replace_with("new", b"2".as_slice(), &bad).is_err());
    let found = listing(&tx.commit_bytes().unwrap(), "a.zip");
    assert_eq!(found["new"].0, b"1");
    assert_eq!(found["new"].1.mode.as_deref(), Some("-rw-------"));
    assert_eq!(found["x"].0, b"old");
}

#[test]
fn a_fork_needs_its_file() {
    for (name, source, _) in foreign() {
        for path in ["nofile/..namedfork/rsrc", "..namedfork/rsrc"] {
            let mut tx = edit(&source, name);
            let result = tx.add(path, fork(b"one"));
            assert_eq!(kind(result), EditErrorKind::NotFound, "{name}: {path}");
            let result = tx.add_with(path, fork(b"one"), &FileAttributes::new());
            assert_eq!(kind(result), EditErrorKind::NotFound, "{name}: {path}");
            assert_eq!(tx.commit_bytes().unwrap(), source);
        }
    }
    let zip = commit(&empty_zip(), "a.zip", |tx| {
        tx.add("x", b"1".as_slice()).unwrap();
    });
    let mut tx = edit(&zip, "a.zip");
    tx.delete("x").unwrap();
    let result = tx.add(&format!("x{RSRC}"), fork(b"one"));
    assert_eq!(kind(result), EditErrorKind::NotFound);
}

#[test]
fn members_with_literal_fork_names_stay_editable() {
    let literal = "gone/..namedfork/rsrc";
    let mut writer = tar::Builder::new(Vec::new());
    for name in [literal, "last"] {
        let mut header = tar::Header::new_ustar();
        header.set_size(3);
        header.as_mut_bytes()[..name.len()].copy_from_slice(name.as_bytes());
        header.set_cksum();
        writer.append(&header, &b"old"[..]).unwrap();
    }
    let source = writer.into_inner().unwrap();
    let mut tx = edit(&source, "a.tar");
    let result = tx.add(literal, b"new".as_slice());
    assert_eq!(kind(result), EditErrorKind::AlreadyExists);
    tx.replace_with(literal, b"new".as_slice(), &FileAttributes::new())
        .unwrap();
    let out = tx.commit_bytes().unwrap();
    assert_eq!(edit(&out, "a.tar").read(literal).unwrap(), b"new");
    // It is a file of its own, not the fork of one.
    let out = commit(&out, "a.tar", |tx| {
        tx.set_attributes(literal, &FileAttributes::new().with_mode(0o600))
            .unwrap();
    });
    let found = &listing(&out, "a.tar")[literal];
    assert_eq!(found.1.mode.as_deref(), Some("-rw-------"));
    let out = commit(&out, "a.tar", |tx| tx.delete(literal).unwrap());
    assert!(edit(&out, "a.tar").read(literal).is_err());
}

#[test]
fn no_spelling_of_a_fork_takes_attributes() {
    let sit = include_bytes!("../testdata/stuffit/classic-m0-both-forks.sit").to_vec();
    let zip = commit(&empty_zip(), "a.zip", |tx| {
        tx.add("both forks", b"data".as_slice()).unwrap();
        tx.add("both forks/..namedfork/rsrc", fork(b"one")).unwrap();
    });
    for (name, source) in [("a.sit", sit), ("a.zip", zip)] {
        let mut tx = edit(&source, name);
        for fork in [
            "both forks/..namedfork/rsrc",
            "both forks/..namedfork/./rsrc",
            "both forks//..namedfork/rsrc",
            "./both forks/..namedfork//rsrc",
        ] {
            let result = tx.set_attributes(fork, &mac());
            assert_eq!(kind(result), EditErrorKind::UnsupportedMember, "{fork}");
        }
        let upper = "both forks/..NAMEDFORK/RSRC";
        assert!(tx.set_attributes(upper, &mac()).is_err(), "{name}");
        // The transaction is still usable.
        assert_eq!(tx.commit_bytes().unwrap(), source, "{name}");
        let out = commit(&source, name, |tx| {
            tx.set_attributes("./both forks", &mac()).unwrap();
        });
        assert_mac(&listing(&out, name)["both forks"].1, name);
    }
    let mut double = hex("00 05 16 07 00 02 00 00");
    double.resize(24, 0);
    double.extend(hex(
        "00 02 00 00 00 09 00 00 00 32 00 00 00 20 00 00 00 02 00 00 00 52 00 00 00 00",
    ));
    double.resize(82, 0);
    for path in ["..namedfork/rsrc", "./..namedfork/rsrc"] {
        let out = commit(&double, "._x", |tx| {
            tx.set_attributes(path, &mac()).unwrap();
        });
        assert_eq!(&out[50..58], b"APPLTEST", "{path}");
    }
}

#[test]
fn a_file_that_is_no_apple_double_only_blocks_a_companion() {
    let image = gunzip(include_bytes!("../testdata/fat/notes-16.img.gz"));
    let image = commit(&image, "a.img", |tx| {
        tx.add("X", b"data".as_slice()).unwrap();
        tx.add("._X", b"notes".as_slice()).unwrap();
    });
    let created = FileAttributes::new().with_created(Timestamp::local(DAY));
    let mut tx = edit(&image, "a.img");
    tx.set_attributes("X", &created).unwrap();
    assert_eq!(
        kind(tx.set_attributes("X", &mac())),
        EditErrorKind::Conflict
    );
    let found = listing(&tx.commit_bytes().unwrap(), "a.img");
    assert_eq!(found["X"].1.created, created.created);
    assert_eq!(found["._X"].0, b"notes");
}

#[test]
fn a_companion_takes_the_stored_name() {
    let lha = commit(&[0], "a.lha", |tx| {
        tx.add("README", b"old".as_slice()).unwrap();
    });
    let out = commit(&lha, "a.lha", |tx| {
        tx.set_attributes("readme", &mac()).unwrap();
        tx.add("New", b"new".as_slice()).unwrap();
        tx.add("NEW/..namedfork/rsrc", fork(b"one")).unwrap();
    });
    // The reader hides a companion, so look at the stored names.
    let has = |name: &[u8]| out.windows(name.len()).any(|w| w == name);
    assert!(has(b"._README") && !has(b"._readme"));
    assert!(has(b"._New") && !has(b"._NEW"));
    assert_mac(&listing(&out, "a.lha")["README"].1, "LHA");
}

#[test]
fn clearing_read_only_unlocks_a_file_within_the_same_call_and_for_its_sheet() {
    let bits = |bits| FileAttributes::new().with_dos_attributes(bits);
    let image = gunzip(include_bytes!("../testdata/fat/notes-16.img.gz"));
    let image = commit(&image, "a.img", |tx| {
        tx.add_with("RO.TXT", b"old".as_slice(), &bits(0x01))
            .unwrap();
    });
    let mut tx = edit(&image, "a.img");
    assert!(
        tx.replace_with("RO.TXT", b"new".as_slice(), &bits(0x21))
            .is_err()
    );
    let bad = bits(0).with_mode(0o644);
    assert_eq!(
        kind(tx.replace_with("RO.TXT", b"new".as_slice(), &bad)),
        EditErrorKind::UnsupportedMetadata
    );
    // The rejected call did not leave the file unlocked.
    assert!(tx.replace("RO.TXT", b"new".as_slice()).is_err());
    assert_eq!(tx.read("RO.TXT").unwrap(), b"old");
    tx.replace_with("RO.TXT", b"new".as_slice(), &bits(0))
        .unwrap();
    let found = listing(&tx.commit_bytes().unwrap(), "a.img");
    assert_eq!(found["RO.TXT"].0, b"new");
    assert_eq!(found["RO.TXT"].1.dos_attributes, Some(0));

    let disc_image = include_bytes!("../testdata/cue/mode1-2048.iso").as_slice();
    let sheet = b"FILE \"D.BIN\" BINARY\r\n  TRACK 01 MODE1/2048\r\n    INDEX 01 00:00:00\r\n";
    let image = commit(&image, "a.img", |tx| {
        tx.add("D.CUE", sheet.as_slice()).unwrap();
        tx.add_with("D.BIN", disc_image, &bits(0x01)).unwrap();
    });
    let mut tx = edit(&image, "a.img");
    assert!(tx.container("D.CUE").is_err());
    tx.set_attributes("D.BIN", &bits(0)).unwrap();
    let mut disc = tx.container("D.CUE").unwrap();
    let mut track = disc.read("track01.img").unwrap();
    track[..4].copy_from_slice(b"boot");
    disc.replace("track01.img", track).unwrap();
    let out = edit(&tx.commit_bytes().unwrap(), "a.img")
        .read("D.BIN")
        .unwrap();
    assert_eq!(
        (&out[..4], &out[4..]),
        (b"boot".as_slice(), &disc_image[4..])
    );
}

#[test]
fn a_new_member_is_checked_with_all_its_staged_attributes() {
    // An ARJ entry holds either Unix permissions and a UTC time or neither.
    let source = include_bytes!("../testdata/arj/m0.arj");
    let local = FileAttributes::new().with_modified(Timestamp::local(DAY));
    let mode = FileAttributes::new().with_mode(0o640);
    let mut tx = edit(source, "a.arj");
    tx.add_with("new", b"1".as_slice(), &local).unwrap();
    tx.set_attributes("new", &mac()).unwrap();
    assert_eq!(
        kind(tx.set_attributes("new", &mode)),
        EditErrorKind::UnsupportedMetadata
    );
    let found = &listing(&tx.commit_bytes().unwrap(), "a.arj")["new"].1;
    assert_eq!((found.modified, &found.mode), (local.modified, &None));
    assert_mac(found, "ARJ");

    let utc = FileAttributes::new().with_modified(Timestamp::utc(DAY));
    let out = commit(source, "a.arj", |tx| {
        tx.add_with("new", b"1".as_slice(), &mode).unwrap();
        tx.set_attributes("new", &mac()).unwrap();
        tx.set_attributes("new", &utc).unwrap();
    });
    let found = &listing(&out, "a.arj")["new"].1;
    assert_eq!(found.modified, utc.modified);
    assert_eq!(found.mode.as_deref(), Some("-rw-r-----"));
    assert_mac(found, "ARJ");
}

// Archives in the repository whose editors write attributes. Left out are the
// partition maps, disc images and other file systems, whose editors replace
// contents only.
fn fixtures() -> Vec<(String, Vec<u8>)> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata");
    let mut found = Vec::new();
    for dir in [
        "arj",
        "compactpro",
        "fat",
        "hfsplus",
        "lha",
        "lzh-edit",
        "mac-edit",
        "stuffit",
    ] {
        for file in std::fs::read_dir(root.join(dir)).unwrap() {
            let file = file.unwrap();
            let name = file.file_name().into_string().unwrap();
            // HFS+ volumes in a partition map, and one of compressed files.
            let fixed = dir == "hfsplus"
                && matches!(&*name, "apm.img.gz" | "hfsx.img.gz" | "decmpfs.img.xz");
            if file.file_type().unwrap().is_file() && !fixed {
                found.push((name, std::fs::read(file.path()).unwrap()));
            }
        }
    }
    for path in [
        "7z/attributes-unix.7z",
        "7z/attributes-windows.7z",
        "7z/header-packed.7z",
        "7z/times-all.7z",
        "7z/times-and-attributes-partial.7z",
        "cue/discs.tar.gz",
        "iso/ms-cue.tar.gz",
        "test-ad.tar.xz",
        "test-archive-mac.tar.xz",
        "toast/archived.toast.zip",
    ] {
        found.push((path.to_owned(), std::fs::read(root.join(path)).unwrap()));
    }
    for (name, bytes) in &mut found {
        if let Some(inner) = name.strip_suffix(".gz") {
            *bytes = gunzip(bytes);
            *name = inner.to_owned();
        } else if let Some(inner) = name.strip_suffix(".xz") {
            let file = inner.rsplit('/').next().unwrap();
            *bytes = edit(bytes, name).read(file).unwrap();
            *name = inner.to_owned();
        }
    }
    for (name, bytes, modified) in foreign() {
        let mut attributes = vec![FileAttributes::new(), mac()];
        attributes[1].modified = modified;
        if matches!(
            name,
            "a.zip" | "a.tar" | "a.cpio" | "a.rar" | "b.rar" | "a.7z"
        ) {
            attributes.push(FileAttributes::new().with_mode(0o640));
        }
        if !matches!(name, "a.tar" | "a.cpio" | "a.pak") {
            attributes.push(FileAttributes::new().with_dos_attributes(0x21));
        }
        let bytes = commit(&bytes, name, |tx| {
            for (i, attributes) in attributes.iter().enumerate() {
                tx.add_with(&format!("NEW{i}"), b"new".as_slice(), attributes)
                    .unwrap();
            }
        });
        found.push((format!("made/{name}"), bytes));
    }
    found.push(("made/a.bin".to_owned(), macbinary(true)));
    found.push(("made/b.bin".to_owned(), macbinary(false)));
    found.push(("made/a.hqx".to_owned(), binhex(b"some data", &fork(b"one"))));
    found
}

// `tar cf a.tar .` stores `./name`, and the reader pairs files by that name.
#[test]
fn a_companion_is_found_beside_unusual_spellings() {
    for name in ["./note", "./dir/note", "dir//note", "dir/./note"] {
        let mut header = tar_header(name, 4);
        header.extend_from_slice(b"body");
        header.resize(1024 + 1024, 0);
        let canonical = if name == "./note" { "note" } else { "dir/note" };
        for spelling in [name, canonical] {
            let out = commit(&header, "a.tar", |tx| {
                let types = FileAttributes::new().with_type_creator(*b"TEXT", *b"ttxt");
                tx.set_attributes(spelling, &types).unwrap();
                // Staged and stored companions are found again.
                tx.set_attributes(name, &FileAttributes::new().with_finder_flags(0x4000))
                    .unwrap();
            });
            let found = listing(&out, "a.tar");
            assert_eq!(found.len(), 1, "{found:?}");
            assert_eq!(found[name].1.type_code, Some(*b"TEXT"), "{name}");
            assert_eq!(found[name].1.finder_flags, Some(0x4000), "{name}");
            let again = commit(&out, "a.tar", |tx| {
                let types = FileAttributes::new().with_type_creator(*b"APPL", *b"ttxt");
                tx.set_attributes(spelling, &types).unwrap();
            });
            assert_eq!(listing(&again, "a.tar")[name].1.type_code, Some(*b"APPL"));
        }
    }
}

#[test]
fn a_fork_is_found_beside_an_unusual_spelling() {
    // The editor adds no such name, but the names are not checksummed in ZIP.
    let mut zip = commit(&empty_zip(), "a.zip", |tx| {
        tx.add("__App", b"body".as_slice()).unwrap();
    });
    for at in 0..zip.len() - 5 {
        if &zip[at..at + 5] == b"__App" {
            zip[at..at + 5].copy_from_slice(b"./App");
        }
    }
    let mut tar = tar_header("./App", 4);
    tar.extend_from_slice(b"body");
    tar.resize(2048, 0);
    for (name, bytes) in [("a.zip", zip), ("a.tar", tar)] {
        for fork_first in [false, true] {
            let out = commit(&bytes, name, |tx| {
                let add = |tx: &mut EditTransaction| tx.add("App/..namedfork/rsrc", fork(b"one"));
                if fork_first {
                    add(tx).unwrap();
                }
                tx.set_attributes("App", &mac()).unwrap();
                if !fork_first {
                    add(tx).unwrap();
                }
            });
            let found = listing(&out, name);
            assert_eq!(found["./App"].1.type_code, mac().type_code, "{name}");
            assert_eq!(found["./App/..namedfork/rsrc"].0, fork(b"one"), "{name}");
            assert_eq!(found.len(), 2, "{name}: {:?}", found.keys());
        }
    }
}

fn tar_header(name: &str, size: usize) -> Vec<u8> {
    let mut header = vec![0; 512];
    header[..name.len()].copy_from_slice(name.as_bytes());
    header[100..108].copy_from_slice(b"0000644\0");
    header[124..136].copy_from_slice(format!("{size:011o}\0").as_bytes());
    header[136..148].copy_from_slice(b"00000000000\0");
    header[148..156].fill(b' ');
    header[156] = b'0';
    header[257..265].copy_from_slice(b"ustar\x0000");
    let sum: u32 = header.iter().map(|&b| u32::from(b)).sum();
    header[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
    header
}

// Entries whose own metadata cannot be written back.
const FIXED: [(&str, &str); 9] = [
    // Extended headers or a header area that the LHA editor does not know.
    ("hdr-l0-unix.lha", "os-byte-only.txt"),
    ("hdr-l1.lha", "unknown-headers.txt"),
    ("hdr-l2.lha", "unknown-headers.txt"),
    ("hdr-l3.lha", "unknown-headers.txt"),
    // Hard links, and names with a slash.
    ("plain.img", "Links/Elsewhere/third name.txt"),
    ("plain.img", "Links/hardlink.txt"),
    ("plain.img", "Links/original.txt"),
    ("plain.img", "Names/Date 11_12_98.txt"),
    ("plain.img", "Names/U\u{308}ber_Ordner/inside.txt"),
];

// Entries whose metadata no new entry can hold.
const NOT_COPIED: [(&str, &str); 2] = [
    // Filler bytes that read as a Windows time in the year 5038.
    ("hdr-l2.lha", "src/main.c"),
    ("hdr-l3.lha", "src/main.c"),
];

#[test]
fn own_metadata_is_written_back_and_copied() {
    let mut failed = Vec::new();
    let mut counts = [0; 2];
    for (name, source) in &fixtures() {
        // READMEs, and split, encrypted or damaged archives.
        let Ok(mut tx) = Loader::from_bytes(source.clone(), name.as_str()).edit() else {
            continue;
        };
        let before = listing(source, name);
        let files: Vec<_> = before
            .iter()
            .filter(|(path, _)| !path.ends_with(RSRC))
            .collect();
        for (path, (_, metadata)) in &files {
            if !FIXED.contains(&(name, path)) {
                counts[0] += 1;
                if let Err(err) = tx.set_attributes(path, &metadata.into()) {
                    failed.push(format!("set {err}"));
                }
            }
        }
        match tx.commit_bytes() {
            Ok(out) if listing(&out, name) != before => failed.push(format!("{name} changed")),
            Ok(_) => {}
            Err(err) => failed.push(format!("commit {err}")),
        }

        let mut tx = edit(source, name);
        // MFS volumes and single-file wrappers take no new files.
        if edit(source, name).add("NEW", b"new".as_slice()).is_err() {
            continue;
        }
        let mut copies = Vec::new();
        for (i, (path, (data, metadata))) in files.iter().enumerate() {
            if NOT_COPIED.contains(&(name, path)) {
                continue;
            }
            counts[1] += 1;
            let copy = format!("COPY{i}");
            match tx.add_with(&copy, data.as_slice(), &metadata.into()) {
                Ok(()) => copies.push((copy, path, data, FileAttributes::from(metadata))),
                Err(err) => failed.push(format!("copy of {path}: {err}")),
            }
        }
        let after = match tx.commit_bytes() {
            Ok(out) => listing(&out, name),
            // A volume without room for them.
            Err(Error::Io(err)) if err.kind() == std::io::ErrorKind::StorageFull => continue,
            Err(err) => {
                failed.push(format!("commit of copies to {name}: {err}"));
                continue;
            }
        };
        for (path, entry) in &before {
            if &after[path] != entry {
                failed.push(format!("{name}: {path} changed by adding"));
            }
        }
        for (copy, path, data, mut wanted) in copies {
            let (copied, metadata) = &after[&copy];
            let found = FileAttributes::from(metadata);
            if let Some(time) = &mut wanted.modified {
                // New entries store MS-DOS times, RAR 4 without its extension.
                if time.local && name == "made/a.rar" {
                    time.seconds &= !1;
                }
            }
            // A new entry has a default where the old one reports nothing.
            macro_rules! defaults {
                ($($field:ident)*) => {
                    $(wanted.$field = wanted.$field.or(found.$field);)*
                };
            }
            defaults!(modified created mode dos_attributes type_code creator_code finder_flags);
            if copied != data || found != wanted {
                failed.push(format!("{name}: copy of {path}: {found:?} not {wanted:?}"));
            }
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
    assert!(counts.iter().all(|&n| n > 300), "{counts:?}");
}
