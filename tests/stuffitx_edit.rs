//! `StuffIt X` edits. A walker written from `docs/stuffitx/container.md` for
//! these tests compares the elements, the reader gives the contents and `unar`
//! checks both where it can.
#![cfg(all(feature = "edit", feature = "macintosh"))]
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use unretro::{
    EditErrorKind, EditLimits, EditTransaction, EntryType, Error, FileAttributes, Loader, Metadata,
    Timestamp, VisitAction,
};

const NAME: &str = "a.sitx";
const RSRC: &str = "/..namedfork/rsrc";

fn fixture(name: &str) -> Vec<u8> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/stuffitx");
    std::fs::read(folder.join(name)).unwrap()
}

fn edit(bytes: &[u8]) -> EditTransaction {
    Loader::from_bytes(bytes.to_vec(), NAME).edit().unwrap()
}

fn commit(bytes: &[u8], change: impl FnOnce(&mut EditTransaction)) -> Vec<u8> {
    let mut tx = edit(bytes);
    change(&mut tx);
    tx.commit_bytes().unwrap()
}

fn kind<T>(result: unretro::Result<T>) -> EditErrorKind {
    match result.err().expect("expected an edit error") {
        Error::Edit(err) => err.kind,
        err => panic!("{err}"),
    }
}

struct Bits<'a>(&'a [u8], usize);

impl Bits<'_> {
    fn bit(&mut self) -> bool {
        self.1 += 1;
        (self.0[(self.1 - 1) / 8] >> ((self.1 - 1) % 8)) & 1 == 1
    }
    fn p2(&mut self) -> u64 {
        let mut ones = 1;
        while self.bit() {
            ones += 1;
        }
        let (mut value, mut weight) = (0, 1);
        while ones > 0 {
            if self.bit() {
                value += weight;
                ones -= 1;
            }
            weight *= 2;
        }
        value - 1
    }
    fn align(&mut self) -> usize {
        self.1 = self.1.next_multiple_of(8);
        self.1 / 8
    }
    fn raw(&mut self, len: usize) -> Vec<u8> {
        let start = self.align();
        self.1 += len * 8;
        self.0[start..start + len].to_vec()
    }
    fn blocks(&mut self) -> Vec<u8> {
        let mut data = Vec::new();
        loop {
            self.align();
            match self.p2() as usize {
                0 => return data,
                len => data.extend(self.raw(len)),
            }
        }
    }
}

#[derive(Debug)]
struct Element {
    start: usize,
    raw: Vec<u8>,
    flag: bool,
    kind: u64,
    attributes: BTreeMap<u64, u64>,
    algorithms: BTreeMap<u64, u64>,
    fork: u64,
    // Where the data stream starts and how long it is with its sizes.
    stream: (usize, usize),
    data: Vec<u8>,
}

impl Element {
    fn read(bits: &mut Bits<'_>) -> Self {
        let start = bits.align();
        let flag = bits.bit();
        let kind = bits.p2();
        let mut pairs = [BTreeMap::new(), BTreeMap::new()];
        for pairs in &mut pairs {
            loop {
                match bits.p2() {
                    0 => break,
                    key => assert!(pairs.insert(key, bits.p2()).is_none()),
                }
            }
        }
        let [attributes, algorithms] = pairs;
        let (mut fork, mut stream, mut data) = (0, (0, 0), Vec::new());
        match kind {
            3 | 7 => fork = bits.p2(),
            6 => data = bits.raw(attributes[&5] as usize),
            1 | 5 | 11 | 12 | 14 => {
                let start = bits.align();
                data = bits.blocks();
                stream = (start, bits.align() - start);
                assert!([0, 4].contains(&bits.blocks().len()));
            }
            0 | 2 | 4 | 8 | 9 => {}
            _ => panic!("kind {kind}"),
        }
        Self {
            start,
            raw: bits.0[start..bits.align()].to_vec(),
            flag,
            kind,
            attributes,
            algorithms,
            fork,
            stream,
            data,
        }
    }
}

// All elements after the root, which must fit together, and what follows them.
fn audit(bytes: &[u8]) -> (Vec<Element>, Vec<u8>) {
    assert!(bytes.starts_with(b"StuffIt!"));
    let mut bits = Bits(bytes, 64);
    let root = Element::read(&mut bits);
    assert_eq!(root.kind, 7);
    let list = if root.algorithms.contains_key(&5) {
        payload(&bytes[bits.align()..])
    } else {
        bytes.to_vec()
    };
    let mut bits = Bits(
        &list,
        if root.algorithms.is_empty() {
            bits.1
        } else {
            0
        },
    );
    let mut elements = Vec::new();
    loop {
        elements.push(Element::read(&mut bits));
        if elements.last().unwrap().kind == 0 {
            break;
        }
    }
    let tail = list[bits.align()..].to_vec();
    check(&elements);
    (elements, tail)
}

// The data in the packets of a redundancy layer (section 7).
fn payload(mut packets: &[u8]) -> Vec<u8> {
    let mut data = Vec::new();
    while !packets.is_empty() {
        let mut codewords: Vec<u8> = Vec::new();
        let [_, _, _, _, _, _, _, _, f0, f1, k, rest, ..] = *packets else {
            panic!("cut off");
        };
        for _ in 0..256 {
            let start = if packets[0] == 0xB2 { 16 } else { 8 };
            codewords.extend(&packets[start..start + 1020]);
            packets = &packets[start + 1021..];
        }
        let full = usize::from(f0) * 256 + usize::from(f1);
        for column in 0..full {
            data.extend((0..usize::from(k)).map(|row| codewords[row * 1024 + column]));
        }
        data.extend((0..usize::from(rest)).map(|row| codewords[row * 1024 + full]));
    }
    data
}

fn check(elements: &[Element]) {
    let of = |kind: u64| elements.iter().filter(move |e| e.kind == kind);
    let mut identifiers: Vec<u64> = Vec::new();
    let mut folders = vec![0];
    let first = of(5).next().map(|catalog| catalog.attributes[&1]);
    let mut records: BTreeMap<u64, Vec<u64>> = BTreeMap::new();
    for element in elements {
        identifiers.extend(element.attributes.get(&1));
        if [2, 4].contains(&element.kind) {
            assert!(folders.contains(&element.attributes[&2]));
        }
        if element.kind == 4 {
            folders.push(element.attributes[&1]);
        }
        if [2, 4, 9].contains(&element.kind) {
            let catalog = element.attributes.get(&6).copied().or(first).unwrap();
            assert!(of(5).any(|other| other.attributes[&1] == catalog));
            records
                .entry(catalog)
                .or_default()
                .push(element.attributes[&7]);
        }
    }
    let count = identifiers.len();
    identifiers.sort_unstable();
    identifiers.dedup();
    assert_eq!(count, identifiers.len(), "identifiers are used once");
    for records in records.values_mut() {
        records.sort_unstable();
        assert!(records.iter().copied().eq(0..records.len() as u64));
    }
    for fork in of(3) {
        assert!(of(2).any(|file| file.attributes[&1] == fork.attributes[&2]));
        assert!(of(1).any(|data| data.attributes[&1] == fork.attributes[&3]));
        assert_ne!(fork.attributes[&5], 0);
    }
    for data in of(1) {
        let mut slots = BTreeMap::new();
        for fork in of(3).filter(|fork| fork.attributes[&3] == data.attributes[&1]) {
            let len = if fork.fork == 3 {
                data.attributes[&5]
            } else {
                fork.attributes[&5]
            };
            let old = slots.insert(fork.attributes[&4], len);
            assert!(old.is_none_or(|old| old == len));
        }
        assert_eq!(slots.values().sum::<u64>(), data.attributes[&5]);
    }
    // Section 9.
    let Some(index) = of(11).next() else {
        return;
    };
    let mut bits = Bits(&index.data, 0);
    let mut streams: Vec<_> = of(1).collect();
    streams.sort_by_key(|data| data.attributes[&1]);
    assert_eq!(bits.p2(), streams.len() as u64);
    for data in streams {
        let found: Vec<_> = (0..7).map(|_| bits.p2()).collect();
        let [start, len] = [data.start, data.stream.1 + 6].map(|n| n as u64);
        assert_eq!(found, [1, data.attributes[&1], 1, start, 2, len, 0]);
    }
    let locator = of(12).next().unwrap();
    let mut bits = Bits(&locator.data, 0);
    let found: Vec<_> = (0..6).map(|_| bits.p2()).collect();
    let distance = (locator.stream.0 + 1 - index.start) as u64;
    assert_eq!(found, [3, 9, 2, 1056, 3, distance]);
}

type Files = BTreeMap<String, (Vec<u8>, Metadata)>;

// Contents by path, and whether nothing had to be left out.
fn read(bytes: &[u8]) -> (Files, bool) {
    let mut files = Files::new();
    let report = Loader::from_bytes(bytes.to_vec(), NAME)
        .with_max_depth(1)
        .visit_with_report(EntryType::All, |entry| {
            let path = entry.path.strip_prefix("a.sitx/").unwrap_or(entry.path);
            let metadata = entry.metadata.cloned().unwrap_or_default();
            files.insert(path.to_string(), (entry.data.to_vec(), metadata));
            Ok(VisitAction::Handled)
        })
        .unwrap();
    (files, report.diagnostics.is_empty())
}

fn contents(bytes: &[u8]) -> Vec<(String, usize)> {
    let files = read(bytes).0;
    files
        .into_iter()
        .map(|(path, (data, _))| (path, data.len()))
        .collect()
}

// A resource map without resources.
fn fork(tail: &[u8]) -> Vec<u8> {
    let mut fork = vec![0; 256];
    fork.extend(tail);
    let map = fork.len() as u32;
    fork[..4].copy_from_slice(&256u32.to_be_bytes());
    fork[4..8].copy_from_slice(&map.to_be_bytes());
    fork[8..12].copy_from_slice(&(map - 256).to_be_bytes());
    fork[12..16].copy_from_slice(&30u32.to_be_bytes());
    fork.extend([0; 24]);
    fork.extend([0, 28, 0, 30, 255, 255]);
    fork
}

fn noise(len: usize) -> Vec<u8> {
    let mut state = 1u32;
    let next = |_| {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (state >> 24) as u8
    };
    (0..len).map(next).collect()
}

fn be32(b: &[u8], at: usize) -> usize {
    u32::from_be_bytes(b[at..at + 4].try_into().unwrap()) as usize
}

fn sidecar_fork(sidecar: &[u8]) -> &[u8] {
    let count = usize::from(u16::from_be_bytes([sidecar[24], sidecar[25]]));
    let entry = sidecar[26..].chunks_exact(12).take(count);
    let entry = entry.clone().find(|e| be32(e, 0) == 2).unwrap();
    &sidecar[be32(entry, 4)..][..be32(entry, 8)]
}

// What `unar` extracts, if it is installed and reads the whole archive.
fn unar(bytes: &[u8]) -> Option<(tempfile::TempDir, PathBuf)> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(NAME);
    std::fs::write(&path, bytes).unwrap();
    let out = dir.path().join("out");
    let run = Command::new("unar")
        .args(["-D", "-nr", "-k", "visible", "-o"])
        .arg(&out)
        .arg(&path)
        .output();
    match run {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        run => {
            let run = run.unwrap();
            // It takes key 10 of a record for other fields and prints it.
            let misread = String::from_utf8_lossy(&run.stderr).contains("] 10: ");
            (run.status.success() && !misread && out.exists()).then_some((dir, out))
        }
    }
}

// Skipped where `unar` is not installed. It reads no archive in which a record
// has key 10, so these are made without. Names must be plain ASCII.
fn independent(bytes: &[u8]) {
    if Command::new("unar").arg("-v").output().is_err() {
        return;
    }
    let (_dir, out) = unar(bytes).expect("unar reads the archive");
    compare(&out, &read(bytes).0);
}

fn compare(out: &Path, files: &Files) {
    for (path, (data, _)) in files.iter().filter(|(path, _)| path.is_ascii()) {
        match path.strip_suffix(RSRC) {
            Some(owner) => {
                let sidecar = std::fs::read(out.join(format!("{owner}.rsrc"))).unwrap();
                assert!(sidecar_fork(&sidecar) == data, "{path}");
            }
            None if data.is_empty() => {}
            None => assert!(std::fs::read(out.join(path)).unwrap() == *data, "{path}"),
        }
    }
}

// The element of a file, by its place among the entries.
fn data_of(elements: &[Element], record: u64, kind: u64) -> &Element {
    let entry = elements
        .iter()
        .find(|e| e.kind == 2 && e.attributes[&7] == record && !e.attributes.contains_key(&6))
        .unwrap();
    let fork = elements
        .iter()
        .find(|e| e.kind == 3 && e.fork == kind && e.attributes[&2] == entry.attributes[&1])
        .unwrap();
    let stream = fork.attributes[&3];
    elements
        .iter()
        .find(|e| e.kind == 1 && e.attributes[&1] == stream)
        .unwrap()
}

fn raws(bytes: &[u8], kind: u64) -> Vec<Vec<u8>> {
    let elements = audit(bytes).0.into_iter();
    elements.filter(|e| e.kind == kind).map(|e| e.raw).collect()
}

#[test]
fn replaced_forks_keep_method_and_neighbours() {
    let source = fixture("mac9.sitx");
    let old = audit(&source).0;
    let before = read(&source).0;
    let long = [noise(100_000), vec![7; 200_000]].concat();
    // The records of the files in the order of their elements.
    for (record, path) in [(1, "Test Text"), (2, "testfile.jpg"), (5, "testfile.txt")] {
        for data in [&b"x"[..], b"other text", &long] {
            let mut tx = edit(&source);
            tx.replace(path, data).unwrap();
            assert_eq!(tx.read(path).unwrap(), data);
            let out = tx.commit_bytes().unwrap();
            let new = audit(&out).0;
            assert_eq!(new.len(), old.len());
            let changed = data_of(&old, record, 0);
            for (old, new) in old.iter().zip(&new) {
                assert_eq!((old.kind, old.flag), (new.kind, new.flag));
                assert_eq!(old.algorithms, new.algorithms);
                if old.start == changed.start {
                    // Brimstone starts with parameters, which stay.
                    let len = if old.algorithms[&1] == 0 { 2 } else { 0 };
                    assert_eq!(old.data[..len], new.data[..len]);
                } else if old.kind != 3 {
                    assert_eq!(old.raw, new.raw);
                }
            }
            let mut expected = before.clone();
            expected.get_mut(path).unwrap().0 = data.to_vec();
            assert_eq!(read(&out), (expected, true));
        }
    }
    // Both files that share this stream get what they are given.
    let (one, two) = (fork(b"one"), fork(b"two"));
    let out = commit(&source, |tx| {
        tx.replace(&format!("Test Text{RSRC}"), &one[..]).unwrap();
        tx.replace(&format!("testfile.txt{RSRC}"), &two[..])
            .unwrap();
    });
    let files = read(&out).0;
    assert_eq!(files[&format!("Test Text{RSRC}")].0, one);
    assert_eq!(files[&format!("testfile.txt{RSRC}")].0, two);
}

#[test]
fn files_folders_and_forks_are_added_and_deleted() {
    let source = fixture("solid.sitx");
    let resource = fork(b"icons");
    let mut tx = edit(&source);
    tx.delete("Folder/Read me").unwrap();
    tx.delete("Copy").unwrap();
    assert_eq!(kind(tx.read("Copy")), EditErrorKind::NotFound);
    tx.add("Plain", b"some text").unwrap();
    tx.add("Empty", b"").unwrap();
    tx.add("New/deep/Both", noise(1000)).unwrap();
    tx.add(&format!("New/deep/Both{RSRC}"), &resource[..])
        .unwrap();
    tx.add("Folder/Added", b"beside").unwrap();
    tx.add_directory("Folder/none").unwrap();
    assert_eq!(kind(tx.add("Plain", b"")), EditErrorKind::AlreadyExists);
    assert_eq!(kind(tx.delete("Folder")), EditErrorKind::Conflict);
    assert_eq!(tx.read(&format!("New/deep/Both{RSRC}")).unwrap(), resource);
    let out = tx.commit_bytes().unwrap();
    let old = read(&source).0;
    let (new, whole) = read(&out);
    assert!(whole);
    let mut expected = old.clone();
    expected.retain(|path, _| !path.starts_with("Folder/Read me") && path != "Copy");
    for (path, data) in [
        ("Plain", b"some text".to_vec()),
        ("Empty", Vec::new()),
        ("New/deep/Both", noise(1000)),
        ("New/deep/Both/..namedfork/rsrc", resource),
        ("Folder/Added", b"beside".to_vec()),
    ] {
        let method = match (path, data.len()) {
            (_, 0) => None,
            ("New/deep/Both", _) => Some("data:scrambled, rsrc:brimstone"),
            ("Plain" | "Folder/Added", _) => Some("scrambled"),
            _ => None,
        };
        let mut metadata = Metadata::new();
        metadata.compression_method = method.map(Into::into);
        expected.insert(path.to_string(), (data, metadata));
    }
    assert_eq!(new, expected);
    let folders = |bytes: &[u8]| raws(bytes, 4).len();
    assert_eq!(folders(&out), folders(&source) + 3);

    // All that is left can go, too, and the archive is still one.
    let mut tx = edit(&out);
    for path in new.keys().filter(|path| !path.ends_with(RSRC)) {
        tx.delete(path).unwrap();
    }
    let out = tx.commit_bytes().unwrap();
    let mut tx = edit(&out);
    for folder in ["New/deep", "New", "Folder/none"] {
        tx.delete(folder).unwrap();
    }
    let out = tx.commit_bytes().unwrap();
    assert!(contents(&out).is_empty());
    assert_eq!(raws(&out, 1).len(), 0);
}

#[test]
fn an_emptied_archive_is_filled_again() {
    let mut out = fixture("win2010-basic.sitx");
    out = commit(&out, |tx| tx.delete("testfile.txt").unwrap());
    assert!(raws(&out, 5).is_empty() && raws(&out, 1).is_empty());
    assert!(contents(&out).is_empty());
    out = commit(&out, |tx| {
        tx.add("folder/new.txt", b"text ".repeat(100)).unwrap();
        tx.add_directory("empty").unwrap();
    });
    assert_eq!(contents(&out), [("folder/new.txt".to_string(), 500)]);
    // One section (4.6), with its boundary in front of the data.
    let kinds: Vec<_> = audit(&out).0.iter().map(|e| e.kind).collect();
    let kinds: Vec<_> = kinds.into_iter().filter(|&kind| kind != 6).collect();
    assert_eq!(kinds, [4, 2, 4, 5, 3, 8, 1, 11, 12, 0]);
    independent(&out);
}

#[test]
fn sections_and_the_comment_are_kept() {
    let source = fixture("sections.sitx");
    let old = audit(&source).0;
    let out = commit(&source, |tx| {
        tx.replace("Code/x86", b"\xE8\x01\0\0\0 more").unwrap();
        tx.replace("Code/M68k", b"\x4E\xBA\0\x02 more").unwrap();
        tx.delete("Code/last").unwrap();
        tx.add("Code/new", b"new").unwrap();
    });
    let new = audit(&out).0;
    let find = |elements: &[Element], kind: u64, identifier: u64| {
        let element = elements.iter().find(|e| {
            e.kind == kind
                && [e.attributes.get(&1), e.attributes.get(&6)].contains(&Some(&identifier))
        });
        element.map(|e| (e.raw.clone(), e.algorithms.clone(), e.data.clone()))
    };
    for (kind, identifier) in [(5, 1), (9, 15), (5, 15)] {
        assert_eq!(find(&old, kind, identifier), find(&new, kind, identifier));
    }
    for stream in [10, 23] {
        let (old, new) = (
            find(&old, 1, stream).unwrap(),
            find(&new, 1, stream).unwrap(),
        );
        assert_eq!(old.1, new.1);
        assert_ne!(old.2, new.2);
    }
    // The new file is in the last section.
    let added = new.iter().rfind(|e| e.kind == 2).unwrap();
    assert_eq!((added.attributes[&6], added.attributes[&7]), (21, 1));
    let files = read(&out).0;
    assert_eq!(files["Code/x86"].0, b"\xE8\x01\0\0\0 more");
    assert_eq!(files["Code/M68k"].0, b"\x4E\xBA\0\x02 more");
    assert_eq!(files["Code/new"].0, b"new");
    assert_eq!(files.len(), 3);

    // Without files only the comment and its catalog are left.
    let source = fixture("mac9.sitx");
    let paths: Vec<_> = contents(&source)
        .into_iter()
        .map(|(path, _)| path)
        .collect();
    let out = commit(&source, |tx| {
        for path in paths.iter().filter(|path| !path.ends_with(RSRC)) {
            tx.delete(path).unwrap();
        }
    });
    let (old, new) = (audit(&source).0, audit(&out).0);
    let new: Vec<_> = new.iter().map(|e| &e.raw).collect();
    assert_eq!(
        new[new.len() - 4..],
        old[old.len() - 4..]
            .iter()
            .map(|e| &e.raw)
            .collect::<Vec<_>>()
    );
    assert_eq!(new.len(), 6);
    let out = commit(&out, |tx| tx.add("again", b"text").unwrap());
    assert_eq!(contents(&out), [("again".to_string(), 4)]);
    assert!(raws(&out, 5).contains(new[new.len() - 3]));
}

#[test]
fn attributes_are_stored_in_the_record() {
    let source = fixture("mac9.sitx");
    let attributes = FileAttributes::new()
        .with_modified(Timestamp::utc(1_000_000_000))
        .with_created(Timestamp::utc(-3_000_000_000))
        .with_mode(0o640)
        .with_type_creator(*b"ABCD", *b"EFGH")
        .with_finder_flags(0x4001);
    let mut tx = edit(&source);
    tx.set_attributes("Test Text", &attributes).unwrap();
    tx.replace_with(
        "testfile.jpg",
        b"new",
        &FileAttributes::new().with_mode(0o600),
    )
    .unwrap();
    tx.add_with("dir/new", b"data", &attributes).unwrap();
    let flags = FileAttributes::new().with_finder_flags(0x8000);
    tx.add_with("flags", b"", &flags).unwrap();
    let out = tx.commit_bytes().unwrap();
    let (mut expected, (new, _)) = (read(&source).0, read(&out));
    for path in ["Test Text", "dir/new"] {
        let metadata = &new[path].1;
        assert_eq!(metadata.modified, attributes.modified, "{path}");
        assert_eq!(metadata.created, attributes.created);
        assert_eq!(metadata.mode.as_deref(), Some("-rw-r-----"));
        assert_eq!(metadata.type_code, Some(*b"ABCD"));
        assert_eq!(metadata.creator_code, Some(*b"EFGH"));
        assert_eq!(metadata.finder_flags, Some(0x4001));
    }
    assert_eq!(new["flags"].1.finder_flags, Some(0x8000));
    assert_eq!(new["testfile.jpg"].1.mode.as_deref(), Some("-rw-------"));
    let image = &expected["testfile.jpg"].1;
    assert_eq!(new["testfile.jpg"].1.modified, image.modified);
    for path in ["Test Text", "testfile.jpg"] {
        expected.remove(path);
    }
    for (path, file) in &expected {
        assert_eq!(&new[path], file, "{path}");
    }
    // Streams are left alone.
    let stay = raws(&source, 1);
    let same = raws(&out, 1).into_iter().filter(|raw| stay.contains(raw));
    assert_eq!(same.count(), stay.len() - 1);

    let mut tx = edit(&source);
    for refused in [
        FileAttributes::new().with_dos_attributes(1),
        FileAttributes::new().with_modified(Timestamp::local(1_000_000_000)),
        // Stands for no time.
        FileAttributes::new().with_created(Timestamp::utc(-2_082_844_800)),
        FileAttributes::new().with_modified(Timestamp::utc(i64::MAX)),
    ] {
        let error = kind(tx.set_attributes("Test Text", &refused));
        assert_eq!(error, EditErrorKind::UnsupportedMetadata);
    }
}

#[test]
fn unchangeable_images_are_copied() {
    let source = fixture("win2009.sitx");
    let image = "sources/testfile.jpg";
    let mut tx = edit(&source);
    let error = tx.replace(image, b"new").unwrap_err().to_string();
    assert!(error.contains("jpeg"), "{error}");
    assert!(tx.read(image).is_err());
    tx.replace("sources/testfile.txt", b"new").unwrap();
    tx.set_attributes(image, &FileAttributes::new().with_mode(0o600))
        .unwrap();
    let out = tx.commit_bytes().unwrap();
    let kept = raws(&source, 1);
    assert_eq!(raws(&out, 1)[1..], kept[1..]);
    assert_eq!(read(&out).0["sources/testfile.txt"].0, b"new");
    // The image goes with its thumbnail.
    let out = commit(&source, |tx| tx.delete(image).unwrap());
    assert_eq!(raws(&out, 1), [&kept[0][..], &kept[2]]);
    assert_eq!(raws(&out, 3).len(), 2);
}

#[test]
fn archives_that_cannot_be_kept_whole_are_refused() {
    let refused = |bytes: Vec<u8>| {
        let error = Loader::from_bytes(bytes, NAME).edit().err();
        error.expect("the archive is refused").to_string()
    };
    assert!(refused(fixture("win2009-aes.sitx")).contains("encrypted"));
    assert!(refused(fixture("program.exe")).contains("self-extracting"));
    let mut text = b"StuffIt?".to_vec();
    text.extend([b'A'; 64]);
    assert!(refused(text).contains("text-encoded"));
    let whole = fixture("mac9.sitx");
    for len in [whole.len() - 1, 1500, 300] {
        assert!(refused(whole[..len].to_vec()).contains("cut off"));
    }
    // An offset in the index.
    let mut index = fixture("win2010-basic.sitx");
    index[137] ^= 0x20;
    assert!(refused(index).contains("index"));
}

#[test]
fn names_are_checked() {
    let mut tx = edit(&fixture("solid.sitx"));
    let long = "n".repeat(256);
    for path in ["", "/", "a//b", "../x", "a\\b", "..namedfork", &long, "a\0"] {
        assert!(tx.add(path, b"x").is_err(), "{path:?}");
    }
    let names = ["\u{E9}t\u{E9} \u{65E5}\u{672C}", &long[..255], "x/..file"];
    for path in names {
        tx.add(path, b"x").unwrap();
    }
    let files = read(&tx.commit_bytes().unwrap()).0;
    for path in names {
        assert_eq!(files[path].0, b"x");
    }
}

#[test]
fn transaction_limits_apply() {
    let source = fixture("solid.sitx");
    let open = |change: fn(&mut EditLimits)| {
        let mut limits = EditLimits::default();
        change(&mut limits);
        Loader::from_bytes(source.clone(), NAME).edit_with_limits(limits)
    };
    assert_eq!(
        kind(open(|limits| limits.max_members = 9)),
        EditErrorKind::ResourceLimit
    );
    assert_eq!(
        kind(open(|limits| limits.max_name_bytes = 99)),
        EditErrorKind::ResourceLimit
    );
    // The stream of this file holds more than the file.
    let tx = open(|limits| limits.max_retained_bytes = 4000).unwrap();
    assert_eq!(
        kind(tx.read("Folder/Read me")),
        EditErrorKind::ResourceLimit
    );
    let mut tx = open(|limits| limits.max_output_bytes = 5000).unwrap();
    tx.add("noise", noise(3000)).unwrap();
    assert_eq!(kind(tx.commit_bytes()), EditErrorKind::ResourceLimit);
    // Folders that nobody asked for count as well.
    let mut tx = open(|limits| limits.max_members = 12).unwrap();
    assert_eq!(kind(tx.add("a/b/c/d", b"")), EditErrorKind::ResourceLimit);
}

#[test]
fn well_packed_files_stay_within_the_limits_of_the_reader() {
    let source = fixture("win2010-basic.sitx");
    let zeros = vec![0; 30_000_000];
    let out = commit(&source, |tx| tx.add("zeros", &zeros[..]).unwrap());
    assert!(out.len() < 40_000);
    assert!(read(&out).0["zeros"].0 == zeros);
}

fn crc16(bytes: &[u8]) -> [u8; 2] {
    let crc = bytes.iter().fold(0u16, |crc, &byte| {
        (0..8).fold(crc ^ (u16::from(byte) << 8), |crc, _| {
            (crc << 1) ^ if crc & 0x8000 != 0 { 0x1021 } else { 0 }
        })
    });
    crc.to_be_bytes()
}

fn macbinary(data: &[u8]) -> Vec<u8> {
    let mut bytes = vec![0; 128];
    bytes[1] = 5;
    bytes[2..7].copy_from_slice(b"Files");
    bytes[65..73].copy_from_slice(b"SITXSIT!");
    bytes[83..87].copy_from_slice(&(data.len() as u32).to_be_bytes());
    bytes[122..124].copy_from_slice(&[129, 129]);
    let sum = crc16(&bytes[..124]);
    bytes[124..126].copy_from_slice(&sum);
    bytes.extend(data);
    bytes.resize(bytes.len().next_multiple_of(128), 0);
    bytes
}

#[test]
fn an_archive_in_macbinary_is_edited() {
    let bytes = macbinary(&fixture("win2010-basic.sitx"));
    let mut tx = Loader::from_bytes(bytes, "files.bin").edit().unwrap();
    let mut inner = tx.container("Files").unwrap();
    inner.replace("testfile.txt", b"new").unwrap();
    inner.add("more", b"added").unwrap();
    let out = tx.commit_bytes().unwrap();
    let tx = Loader::from_bytes(out, "files.bin").edit().unwrap();
    let archive = tx.read("Files").unwrap();
    audit(&archive);
    let sizes = [("more".to_string(), 5), ("testfile.txt".to_string(), 3)];
    assert_eq!(contents(&archive), sizes);
}

// `StuffIt X` in the file itself, or in the first member of a wrapper.
fn sitx_in(bytes: &[u8]) -> Option<(Vec<u8>, Option<String>)> {
    if bytes.starts_with(b"StuffIt!") {
        return Some((bytes.to_vec(), None));
    }
    let owner = contents(bytes).into_iter().next()?.0;
    let tx = Loader::from_bytes(bytes.to_vec(), NAME).edit().ok()?;
    let data = tx.read(&owner).ok()?;
    data.starts_with(b"StuffIt!").then_some((data, Some(owner)))
}

// Real archives, bare or in a wrapper, in `mac-classic/stuffitx` of the samples
// repository: one member replaced, one deleted, one added.
#[test]
fn real_archives_survive_edits() {
    let Some(samples) = std::env::var_os("UNRETRO_SAMPLES") else {
        eprintln!("skipped: set UNRETRO_SAMPLES to check real archives");
        return;
    };
    let folder = Path::new(&samples).join("mac-classic/stuffitx");
    let Ok(files) = std::fs::read_dir(&folder) else {
        eprintln!("skipped: no {}", folder.display());
        return;
    };
    let mut paths: Vec<_> = files.map(|file| file.unwrap().path()).collect();
    paths.sort();
    let (mut archives, mut kept, mut checked) = (0, 0, 0);
    for path in paths.iter().filter(|path| path.is_file()) {
        let bytes = std::fs::read(path).unwrap();
        let Some((archive, owner)) = sitx_in(&bytes) else {
            continue;
        };
        if let Err(err) = Loader::from_bytes(archive.clone(), NAME).edit() {
            eprintln!("cannot be edited: {}: {err}", path.display());
            continue;
        }
        let same = commit(&archive, |_| {});
        assert!(same == archive, "{}", path.display());
        let name = path.display();
        let (old, whole) = read(&archive);
        let files: Vec<_> = old.keys().filter(|path| !path.ends_with(RSRC)).collect();
        let text = b"Other content.\r".repeat(1000);
        // The first one that can be packed again.
        let first = files.iter().find(|path| {
            let mut tx = edit(&archive);
            tx.replace(path, &text[..]).is_ok() && tx.commit_bytes().is_ok()
        });
        let last = files.iter().rev().find(|path| {
            let mut tx = edit(&archive);
            Some(path) != first.as_ref()
                && tx.delete(path).is_ok()
                && first.is_none_or(|first| tx.replace(first, &text[..]).is_ok())
                && tx.commit_bytes().is_ok()
        });
        if first.is_none() {
            eprintln!("nothing can be replaced: {name}");
        }
        let mut tx = Loader::from_bytes(bytes, NAME).edit().unwrap();
        macro_rules! change {
            ($archive:expr) => {{
                let archive = $archive;
                if let Some(first) = first {
                    archive.replace(first, &text[..]).unwrap();
                    assert_eq!(archive.read(first).unwrap(), text);
                }
                if let Some(last) = last {
                    archive.delete(last).unwrap();
                }
                archive.add("Added by unretro", b"new file").unwrap();
                archive.add_directory("Added folder").unwrap();
            }};
        }
        match &owner {
            Some(owner) => change!(&mut tx.container(owner).unwrap()),
            None => change!(&mut tx),
        }
        let out = tx.commit_bytes().unwrap();
        let (out, _) = sitx_in(&out).unwrap();
        let (new, still_whole) = read(&out);
        assert!(!whole || still_whole, "{name}");
        for (path, (data, metadata)) in &old {
            let gone = |last: &&String| path.strip_suffix(RSRC).unwrap_or(path) == *last;
            if last.is_some_and(gone) {
                assert!(!new.contains_key(path), "{name}: {path}");
                continue;
            }
            let (new, new_metadata) = &new[path];
            if first.is_some_and(|first| first == &path) {
                assert!(*new == text, "{name}: {path}");
                assert_eq!(new_metadata.modified, metadata.modified);
                assert_eq!(new_metadata.type_code, metadata.type_code);
            } else {
                assert!(new == data, "{name}: {path}");
                assert_eq!(new_metadata, metadata, "{name}: {path}");
            }
            kept += 1;
        }
        assert_eq!(new["Added by unretro"].0, b"new file");
        let gone = old.len() - (kept_paths(&old, last.copied()));
        assert_eq!(new.len(), old.len() - gone + 1, "{name}");
        // Streams without a changed fork are the same bytes.
        let (old, tail) = audit(&archive);
        let (new, new_tail) = audit(&out);
        assert!(tail == new_tail);
        let raw: std::collections::HashSet<_> = old.iter().map(|e| &e.raw).collect();
        let changed = new.iter().filter(|e| e.kind == 1 && !raw.contains(&e.raw));
        // The replaced data, the added file and what the deleted one shared.
        assert!(changed.count() <= 4, "{name}");
        archives += 1;
        // It cannot read all of the old ones either.
        if unar(&archive).is_some() {
            let (_dir, unpacked) = unar(&out).unwrap_or_else(|| panic!("unar: {name}"));
            compare(&unpacked, &read(&out).0);
            checked += 1;
        }
    }
    eprintln!("{archives} archives, {kept} members kept, {checked} read by unar");
    assert_ne!(archives, 0);
}

fn kept_paths(files: &Files, gone: Option<&String>) -> usize {
    files
        .keys()
        .filter(|path| Some(path.strip_suffix(RSRC).unwrap_or(path)) != gone.map(String::as_str))
        .count()
}
