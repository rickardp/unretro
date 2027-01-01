//! `DiskDoubler` edits, read back by an auditor written from
//! `docs/diskdoubler/README.md` and by `unar`.
#![cfg(all(feature = "edit", feature = "macintosh"))]
use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;
use unretro::{
    EditErrorKind, EditLimits, EditTransaction, EntryType, Error, FileAttributes, Loader,
    Timestamp, VisitAction,
};

const NAME: &str = "a.dd";
const RSRC: &str = "/..namedfork/rsrc";
const FILE: &[u8] = &[0xAB, 0xCD, 0, 0x54];

fn edit(bytes: &[u8]) -> EditTransaction {
    Loader::from_bytes(bytes.to_vec(), NAME).edit().unwrap()
}

fn commit(bytes: &[u8], change: impl FnOnce(&mut EditTransaction)) -> Vec<u8> {
    let mut tx = edit(bytes);
    change(&mut tx);
    let out = tx.commit_bytes().unwrap();
    audit(&out);
    out
}

fn kind<T>(result: unretro::Result<T>) -> EditErrorKind {
    match result.err().expect("expected an edit error") {
        Error::Edit(err) => err.kind,
        err => panic!("{err}"),
    }
}

// A folder has to be empty to be deleted.
fn delete_tree(tx: &mut EditTransaction, audit: &Audit, top: &str) {
    for path in audit.paths().into_iter().rev() {
        if Path::new(path).starts_with(top) {
            tx.delete(path).unwrap();
        }
    }
}

fn refused(bytes: &[u8]) -> bool {
    Loader::from_bytes(bytes.to_vec(), NAME).edit().is_err()
}

fn be16(b: &[u8], at: usize) -> usize {
    usize::from(u16::from_be_bytes(b[at..at + 2].try_into().unwrap()))
}

fn be32(b: &[u8], at: usize) -> usize {
    u32::from_be_bytes(b[at..at + 4].try_into().unwrap()) as usize
}

fn crc(bytes: &[u8]) -> usize {
    let crc = bytes.iter().fold(0u16, |crc, &byte| {
        (0..8).fold(crc ^ (u16::from(byte) << 8), |crc, _| {
            (crc << 1) ^ if crc & 0x8000 != 0 { 0x1021 } else { 0 }
        })
    });
    usize::from(crc)
}

fn sum(bytes: &[u8]) -> usize {
    bytes.iter().map(|&b| usize::from(b)).sum::<usize>() & 0xFFFF
}

fn xor(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0, |sum, byte| sum ^ byte)
}

fn seal(record: &mut [u8], at: usize) {
    let sum = crc(&record[..at]) as u16;
    record[at..at + 2].copy_from_slice(&sum.to_be_bytes());
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Folder,
    Packed,
    Plain,
}

// A file or the start of a folder.
struct Item {
    kind: Kind,
    path: String,
    // Without the forks and the copy of the file header.
    record: Vec<u8>,
    header: Vec<u8>,
    forks: [Vec<u8>; 2],
    copy: Vec<u8>,
}

impl Item {
    fn bytes(&self) -> Vec<u8> {
        [
            &self.record[..],
            &self.header,
            &self.forks[0],
            &self.forks[1],
            &self.copy,
        ]
        .concat()
    }
    // With the bit for delta coding.
    fn methods(&self) -> [u8; 2] {
        [self.header[20], self.header[21]]
    }
}

struct Audit {
    items: Vec<Item>,
    tail: Vec<u8>,
}

impl Audit {
    fn item(&self, path: &str) -> &Item {
        self.items.iter().find(|item| item.path == path).unwrap()
    }
    fn paths(&self) -> Vec<&str> {
        self.items.iter().map(|item| &item.path[..]).collect()
    }
}

fn mac_name(raw: &[u8]) -> String {
    let name = raw.iter().map(|&byte| match byte {
        0x8E => 'é',
        0xC4 => 'ƒ',
        b'/' => '_',
        byte => char::from(byte),
    });
    name.collect()
}

fn child(folder: Option<&String>, name: &str) -> String {
    folder.map_or_else(|| name.to_owned(), |folder| format!("{folder}/{name}"))
}

fn packed(path: String, record: &[u8], body: &[u8]) -> (Item, usize) {
    let (header, rest) = body.split_at(84);
    assert_eq!(&header[..4], FILE);
    let sum = be16(header, 82);
    assert!(sum == 0 || sum == crc(&header[..82]), "{path}");
    let (data, rest) = rest.split_at(be32(header, 8));
    let (resource, _) = rest.split_at(be32(header, 16));
    let len = 84 + data.len() + resource.len();
    let item = Item {
        kind: Kind::Packed,
        path,
        record: record.to_vec(),
        header: header.to_vec(),
        forks: [data.to_vec(), resource.to_vec()],
        copy: Vec::new(),
    };
    (item, len)
}

fn check_copy(item: &Item) {
    if !item.copy.is_empty() {
        assert_eq!(item.copy.len(), 84);
        assert_eq!(item.copy[..40], item.header[..40]);
        assert_eq!(item.copy[42..82], item.header[42..82]);
        assert_eq!(be16(&item.copy, 82), crc(&item.copy[..82]));
    }
}

fn plain(path: String, record: &[u8], [data, resource]: [&[u8]; 2]) -> Item {
    Item {
        kind: Kind::Plain,
        path,
        record: record.to_vec(),
        header: Vec::new(),
        forks: [data.to_vec(), resource.to_vec()],
        copy: Vec::new(),
    }
}

fn folder(path: String, record: &[u8]) -> Item {
    Item {
        kind: Kind::Folder,
        ..plain(path, record, [b"", b""])
    }
}

fn audit(bytes: &[u8]) -> Audit {
    let (items, end) = match &bytes[..4] {
        b"DDAR" => audit_ddar(bytes),
        b"DDA2" => audit_dda2(bytes),
        _ => {
            let (mut item, mut end) = packed("a".into(), b"", bytes);
            if bytes[end..].starts_with(FILE) {
                item.copy = bytes[end..end + 84].to_vec();
                check_copy(&item);
                end += 84;
            }
            (vec![item], end)
        }
    };
    Audit {
        items,
        tail: bytes[end..].to_vec(),
    }
}

fn audit_ddar(bytes: &[u8]) -> (Vec<Item>, usize) {
    assert_eq!(be16(bytes, 76), crc(&bytes[..76]));
    let end = be32(bytes, 8);
    let mut items = Vec::new();
    let mut open: Vec<String> = Vec::new();
    let mut at = 78;
    while at < end {
        let (record, body) = bytes[at..end].split_at(124);
        assert_eq!(&record[..4], b"DDAR");
        assert_eq!(be16(record, 122), crc(&record[..122]));
        at += 124;
        if record[73] != 0 {
            open.pop().unwrap();
            continue;
        }
        let name = mac_name(&record[9..9 + usize::from(record[8])]);
        let path = child(open.last(), &name);
        if record[72] != 0 {
            items.push(folder(path.clone(), record));
            open.push(path);
            continue;
        }
        let (first, body) = body.split_at(be32(record, 74));
        let (second, _) = body.split_at(be32(record, 78));
        assert_eq!(sum(first), be16(record, 118), "{path}");
        assert_eq!(sum(second), be16(record, 120), "{path}");
        at += first.len() + second.len();
        if second.is_empty() && &record[94..98] == b"DDAP" && first.starts_with(FILE) {
            let (mut item, len) = packed(path, record, first);
            item.copy = first[len..].to_vec();
            check_copy(&item);
            items.push(item);
        } else {
            items.push(plain(path, record, [first, second]));
        }
    }
    assert!(open.is_empty());
    let files = items.iter().filter(|item| item.kind != Kind::Folder);
    assert_eq!(files.count(), be16(bytes, 6));
    (items, end)
}

fn audit_dda2(bytes: &[u8]) -> (Vec<Item>, usize) {
    assert_eq!(be16(bytes, 60), crc(&bytes[..60]));
    let mut items = Vec::new();
    let mut folders: BTreeMap<usize, Option<String>> = BTreeMap::new();
    // Place, parent and own number of each record.
    let mut places = Vec::new();
    let mut at = 62;
    let mut unpacked = 0;
    while &bytes[at..at + 6] != b"DDA2\xBB\xBB" {
        let record = &bytes[at..at + be32(&bytes[at..], 42)];
        assert_eq!(&record[..4], b"DDA2");
        let (kind, parent) = (be16(record, 4), be32(record, 38));
        let name = mac_name(&record[7..7 + usize::from(record[6])]);
        let up = folders.get(&parent);
        let path = child(up.and_then(Option::as_ref), &name);
        if kind >= 0x8000 {
            assert_eq!(be16(record, 86), crc(&record[..86]));
            assert_eq!(record.len(), 88);
            let id = be32(record, 62);
            places.push((at, parent, id));
            let known = if up.is_none() {
                assert!(parent == 1 && folders.is_empty());
                None
            } else {
                items.push(folder(path.clone(), record));
                Some(path)
            };
            assert!(folders.insert(id, known).is_none());
        } else if kind >= 0x4000 {
            assert!(up.is_some());
            assert_eq!(be16(record, 54), crc(&record[..54]));
            let (item, len) = packed(path, &record[..56], &record[56..]);
            assert_eq!(len + 56, record.len());
            unpacked += be32(&item.header, 4) + be32(&item.header, 12);
            items.push(item);
            places.push((at, parent, 0));
        } else {
            assert!(up.is_some());
            assert_eq!(be16(record, 88), crc(&record[..88]));
            let (data, resource) = record[90..].split_at(be32(record, 78));
            assert_eq!(resource.len(), be32(record, 82));
            assert_eq!([xor(data), xor(resource)], record[86..88]);
            unpacked += data.len() + resource.len();
            items.push(plain(path, &record[..90], [data, resource]));
            places.push((at, parent, 0));
        }
        at += record.len();
    }
    // Preorder, each folder with its number and a zero at its end.
    let mut table = Vec::new();
    let mut open: Vec<usize> = Vec::new();
    for (at, parent, id) in places {
        while open.last().is_some_and(|&open| open != parent) {
            open.pop();
            table.extend([0; 4]);
        }
        if id != 0 {
            table.extend((id as u32 | (1 << 31)).to_be_bytes());
            open.push(id);
        }
        table.extend((at as u32).to_be_bytes());
    }
    table.extend(vec![0; 4 * open.len()]);
    let end = &bytes[at..];
    assert_eq!(&end[..8], b"DDA2\xBB\xBB\xBE\xCD");
    assert_eq!(be32(end, 8), table.len());
    assert_eq!(be16(end, 12), crc(&table));
    assert_eq!(end[14..22], [0; 8]);
    assert_eq!(end[22..22 + table.len()], table);

    let files = items.iter().filter(|item| item.kind != Kind::Folder);
    assert_eq!(be16(bytes, 8), files.count());
    assert_eq!(be16(bytes, 10), folders.len() - 1);
    assert!(be32(bytes, 12) > *folders.last_key_value().unwrap().0);
    assert_eq!(be32(bytes, 28), unpacked);
    assert_eq!(be32(bytes, 40), at);
    let len = at + 22 + table.len();
    assert_eq!(be32(bytes, 36), len);
    (items, len)
}

// A resource map with one resource.
fn resources(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut fork = vec![0; 256];
    fork.extend((data.len() as u32).to_be_bytes());
    fork.extend(data);
    let map = fork.len() as u32;
    for (at, value) in [(0, 256), (4, map), (8, map - 256), (12, 50)] {
        fork[at..at + 4].copy_from_slice(&u32::to_be_bytes(value));
    }
    fork.extend([0; 24]);
    fork.extend([0, 28, 0, 50, 0, 0]);
    fork.extend(kind);
    fork.extend([0, 0, 0, 10, 0, 128, 255, 255, 0, 0, 0, 0, 0, 0, 0, 0]);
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

fn text() -> Vec<u8> {
    (0..5000u32)
        .flat_map(|n| format!("Line {n} of other content, {}.\r", n * n % 97).into_bytes())
        .collect()
}

type Entry = (Vec<u8>, Option<FileAttributes>);

// What traversal gives, without the name of the archive.
fn contents(bytes: &[u8]) -> Vec<(String, Entry)> {
    let mut entries = Vec::new();
    let report = Loader::from_bytes(bytes.to_vec(), NAME)
        .with_max_depth(1)
        .visit_with_report(EntryType::All, |entry| {
            let path = entry.path.strip_prefix("a.dd/").unwrap().to_owned();
            let attributes = entry.metadata.map(FileAttributes::from);
            entries.push((path, (entry.data.to_vec(), attributes)));
            Ok(VisitAction::Handled)
        })
        .unwrap();
    assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
    entries
}

fn read(bytes: &[u8], path: &str) -> Vec<u8> {
    let mut entries = contents(bytes).into_iter();
    entries.find(|(p, _)| p == path).expect(path).1.0
}

// The resource fork in an AppleDouble file. `unar` leaves some unfinished.
fn sidecar_fork(sidecar: &[u8]) -> Option<&[u8]> {
    let mut entries = sidecar.get(26..)?.chunks_exact(12);
    let entry = entries.find(|e| be32(e, 0) == 2)?;
    sidecar.get(be32(entry, 4)..)?.get(..be32(entry, 8))
}

// Skipped where `unar` is not installed. It does not read delta coding by 3 bytes
// or uncompressed members, and puts what follows a folder in `DDA2` in the
// wrong place. Names must be plain ASCII.
fn independent(bytes: &[u8]) {
    let audited = audit(bytes);
    let plain = |item: &Item| item.kind == Kind::Plain;
    let wide = |item: &Item| item.kind == Kind::Packed && item.header[54..58].contains(&2);
    assert!(!audited.items.iter().any(|item| plain(item) || wide(item)));
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(NAME);
    std::fs::write(&path, bytes).unwrap();
    let out = dir.path().join("out");
    let run = Command::new("unar")
        .args(["-D", "-nr", "-k", "visible", "-o"])
        .arg(&out)
        .arg(&path)
        .output();
    let run = match run {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return,
        run => run.unwrap(),
    };
    let log = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "{log}");
    for (path, (data, _)) in contents(bytes) {
        if let Some(owner) = path.strip_suffix(RSRC) {
            let sidecar = std::fs::read(out.join(format!("{owner}.rsrc"))).unwrap();
            assert!(sidecar_fork(&sidecar) == Some(&data[..]), "{path}: {log}");
        } else if audited.item(&path).kind == Kind::Folder {
            assert!(out.join(&path).is_dir(), "{path}: {log}");
        } else if !data.is_empty() {
            let found = std::fs::read(out.join(&path)).expect(&log);
            assert!(found == data, "{path}: {log}");
        }
    }
}

fn fixture(name: &str) -> Vec<u8> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/diskdoubler");
    std::fs::read(folder.join(name)).unwrap()
}

// The archive in a BinHex file.
fn in_binhex(name: &str) -> Vec<u8> {
    let bytes = fixture(name);
    let mut inner = None;
    let loader = Loader::from_bytes(bytes, "a.hqx").with_max_depth(1);
    loader
        .visit(EntryType::All, |entry| {
            inner.get_or_insert_with(|| entry.data.to_vec());
            Ok(VisitAction::Handled)
        })
        .unwrap();
    inner.unwrap()
}

const SINGLES: [&str; 7] = [
    "dda.dd", "ddb.dd", "ads.dd", "ad.dd", "dd1.dd", "dd2.dd", "dd3.dd",
];

#[test]
fn replaced_forks_of_a_single_file_keep_their_method() {
    let long = [text(), noise(100_000), vec![7; 200_000]].concat();
    let resource = resources(b"TEXT", &text());
    for name in SINGLES {
        let source = fixture(name);
        let old = audit(&source);
        let old_resource = read(&source, &format!("a{RSRC}"));
        for data in [&b""[..], b"x", b"other text", &long] {
            let out = commit(&source, |tx| {
                tx.replace("a", data).unwrap();
                assert_eq!(tx.read("a").unwrap(), data);
                assert_eq!(tx.read(&format!("A{RSRC}")).unwrap(), old_resource);
            });
            let new = audit(&out);
            let (before, after) = (&old.items[0], &new.items[0]);
            assert_eq!(after.methods(), before.methods());
            assert_eq!(after.header[22..48], before.header[22..48]);
            assert_eq!(after.header[58..78], before.header[58..78]);
            assert_eq!(new.tail, old.tail);
            assert_eq!(after.copy.len(), before.copy.len());
            if !matches!(before.methods()[1] & 0x7F, 6 | 9) {
                assert_eq!(after.forks[1], before.forks[1], "{name}");
            }
            assert_eq!(read(&out, "a"), data);
            assert_eq!(read(&out, &format!("a{RSRC}")), old_resource, "{name}");
            independent(&out);
            // Back again.
            let out = commit(&out, |tx| {
                tx.replace("a", b"again").unwrap();
                tx.replace(&format!("a{RSRC}"), &resource[..]).unwrap();
            });
            // An empty fork gets the method of the other one.
            let method = before.methods()[usize::from(data.is_empty())];
            assert_eq!(audit(&out).items[0].methods()[0], method);
            assert_eq!(read(&out, "a"), b"again");
            assert_eq!(read(&out, &format!("a{RSRC}")), resource);
            independent(&out);
        }
    }
}

#[test]
fn a_single_file_stays_one() {
    let source = fixture("ddb.dd");
    let mut tx = edit(&source);
    for result in [tx.add("b", b""), tx.add_directory("b"), tx.delete("a")] {
        assert_eq!(kind(result), EditErrorKind::UnsupportedMember);
    }
    assert_eq!(tx.commit_bytes().unwrap(), source);
    let out = commit(&source, |tx| tx.delete(&format!("a{RSRC}")).unwrap());
    let audited = audit(&out);
    assert!(audited.items[0].forks[1].is_empty());
    assert_eq!(contents(&out).len(), 1);
    independent(&out);
    // The fork comes back with the method of the other one.
    let resource = resources(b"TEXT", &text());
    let out = commit(&out, |tx| {
        tx.add(&format!("a{RSRC}"), &resource[..]).unwrap();
    });
    assert_eq!(audit(&out).items[0].methods()[1] & 0x7F, 8);
    assert_eq!(read(&out, &format!("a{RSRC}")), resource);
    independent(&out);
}

#[test]
fn bytes_behind_a_file_stay() {
    for name in ["ddar.dd.hqx", "dda2.dd.hqx"] {
        let source = [in_binhex(name), b"tail".to_vec()].concat();
        let path = first_file(&source);
        let out = commit(&source, |tx| tx.replace(&path, b"new").unwrap());
        assert_eq!(audit(&out).tail, b"tail");
    }
    let source = [fixture("dd1.dd"), b"tail".to_vec()].concat();
    let out = commit(&source, |tx| tx.replace("a", b"new").unwrap());
    assert!(audit(&out).tail.ends_with(b"tail"));
}

fn first_file(bytes: &[u8]) -> String {
    let items = audit(bytes).items;
    let file = items.iter().find(|item| item.kind == Kind::Packed);
    file.unwrap().path.clone()
}

#[test]
fn files_of_archives_are_replaced_added_and_deleted() {
    let resource = resources(b"TEXT", &text());
    let long = [text(), noise(50_000)].concat();
    for name in ["ddar.dd.hqx", "dda2.dd.hqx"] {
        let mut source = in_binhex(name);
        if name.starts_with("ddar") {
            source = commit(&source, |tx| tx.add_directory("Sub").unwrap());
        }
        let old = audit(&source);
        let files: Vec<_> = old
            .items
            .iter()
            .filter(|item| item.kind != Kind::Folder)
            .collect();
        let folder = old.items.iter().find(|item| item.kind == Kind::Folder);
        let folder = &folder.unwrap().path;
        let (first, last) = (&files[0].path, &files[files.len() - 1].path);
        let inside = format!("{folder}/Added");
        let out = commit(&source, |tx| {
            tx.replace(first, &long[..]).unwrap();
            tx.delete(last).unwrap();
            tx.add(&inside, &long[..]).unwrap();
            tx.add(&format!("{inside}{RSRC}"), &resource[..]).unwrap();
            tx.add("Empty", b"").unwrap();
            tx.add("New/Below/It", b"text").unwrap();
            tx.add_directory("New/Nothing").unwrap();
            assert_eq!(tx.read(first).unwrap(), long);
            assert_eq!(tx.read(&inside).unwrap(), long);
            assert_eq!(tx.read(&format!("{inside}{RSRC}")).unwrap(), resource);
            assert_eq!(kind(tx.read(last)), EditErrorKind::NotFound);
            assert_eq!(kind(tx.add(first, b"")), EditErrorKind::AlreadyExists);
        });
        let new = audit(&out);
        for item in &old.items {
            if &item.path == first {
                let found = new.item(first);
                if item.kind == Kind::Packed && be32(&item.header, 4) > 0 {
                    assert_eq!(found.methods(), item.methods());
                }
                assert_eq!(found.kind, item.kind);
            } else if &item.path == last {
                assert!(!new.paths().contains(&&last[..]));
            } else {
                assert_eq!(new.item(&item.path).bytes(), item.bytes());
            }
        }
        let tail = ["Empty", "New", "New/Below", "New/Below/It", "New/Nothing"];
        assert_eq!(new.paths()[new.items.len() - 5..], tail);
        assert_eq!(read(&out, first), long);
        assert_eq!(read(&out, &inside), long);
        assert_eq!(read(&out, &format!("{inside}{RSRC}")), resource);
        assert_eq!(read(&out, "New/Below/It"), b"text");
        assert_eq!(new.item("Empty").methods(), [0, 0]);
        assert_eq!(new.item("New/Nothing").kind, Kind::Folder);
        let mut again = edit(&out);
        assert_eq!(again.read("new/below/it").unwrap(), b"text");
        delete_tree(&mut again, &audit(&out), "New");
        again.delete("Empty").unwrap();
        let out = again.commit_bytes().unwrap();
        assert!(!audit(&out).paths().iter().any(|p| p.starts_with("New")));

        // An archive without anything can be filled again.
        let current = audit(&out);
        let out = commit(&out, |tx| {
            for path in old.paths() {
                if !path.contains('/') && path != last {
                    delete_tree(tx, &current, path);
                }
            }
        });
        assert!(contents(&out).is_empty(), "{:?}", audit(&out).paths());
        let out = commit(&out, |tx| {
            tx.add_directory("Folder").unwrap();
            tx.add("Folder/File", &long[..]).unwrap();
        });
        assert_eq!(audit(&out).paths(), ["Folder", "Folder/File"]);
        assert_eq!(audit(&out).items[1].methods(), [0, 0]);
        independent(&out);
    }
}

fn ddar_record(name: &[u8], codes: &[u8; 8], first: &[u8], second: &[u8]) -> Vec<u8> {
    let mut record = vec![0; 124];
    record[..4].copy_from_slice(b"DDAR");
    record[8] = name.len() as u8;
    record[9..9 + name.len()].copy_from_slice(name);
    record[74..78].copy_from_slice(&(first.len() as u32).to_be_bytes());
    record[78..82].copy_from_slice(&(second.len() as u32).to_be_bytes());
    record[90..98].copy_from_slice(codes);
    record[118..120].copy_from_slice(&(sum(first) as u16).to_be_bytes());
    record[120..122].copy_from_slice(&(sum(second) as u16).to_be_bytes());
    seal(&mut record, 122);
    [&record, first, second].concat()
}

// The start or end of a folder.
fn ddar_folder(name: &[u8], is_start: bool) -> Vec<u8> {
    let mut record = ddar_record(name, &[0; 8], b"", b"");
    record[if is_start { 72 } else { 73 }] = 1;
    seal(&mut record, 122);
    record
}

fn ddar(records: &[Vec<u8>]) -> Vec<u8> {
    let mut archive = vec![0; 78];
    archive[..4].copy_from_slice(b"DDAR");
    for record in records {
        archive[7] += u8::from(record[72] == 0 && record[73] == 0);
        archive.extend(record);
    }
    let len = archive.len() as u32;
    archive[8..12].copy_from_slice(&len.to_be_bytes());
    seal(&mut archive, 76);
    archive
}

fn dda2_folder(name: &[u8], parent: u32, id: u32) -> Vec<u8> {
    let mut record = vec![0; 88];
    record[..6].copy_from_slice(b"DDA2\x80\0");
    record[6] = name.len() as u8;
    record[7..7 + name.len()].copy_from_slice(name);
    record[38..42].copy_from_slice(&parent.to_be_bytes());
    record[45] = 88;
    record[62..66].copy_from_slice(&id.to_be_bytes());
    seal(&mut record, 86);
    record
}

fn dda2_file(name: &[u8], parent: u32, file: &[u8]) -> Vec<u8> {
    let mut record = vec![0; 56];
    record[..6].copy_from_slice(b"DDA2\x40\0");
    record[6] = name.len() as u8;
    record[7..7 + name.len()].copy_from_slice(name);
    record[38..42].copy_from_slice(&parent.to_be_bytes());
    record[42..46].copy_from_slice(&(56 + file.len() as u32).to_be_bytes());
    seal(&mut record, 54);
    [&record, file].concat()
}

// `table` has the numbers of folders, of records and zeros.
fn dda2(counts: [u8; 2], unpacked: u32, records: &[Vec<u8>], table: &[(u32, usize)]) -> Vec<u8> {
    let mut archive = vec![0; 62];
    archive[..8].copy_from_slice(b"DDA2\0\x3E\0\x01");
    archive[9] = counts[0];
    archive[11] = counts[1];
    archive[15] = counts[1] + 3;
    archive[28..32].copy_from_slice(&unpacked.to_be_bytes());
    let mut places = vec![0];
    for record in records {
        places.push(archive.len() as u32);
        archive.extend(record);
    }
    let end = archive.len() as u32;
    let mut entries = Vec::new();
    for &(folder, record) in table {
        if folder != 0 {
            entries.extend((folder | (1 << 31)).to_be_bytes());
        }
        entries.extend(places[record].to_be_bytes());
    }
    archive.extend(b"DDA2\xBB\xBB\xBE\xCD");
    archive.extend((entries.len() as u32).to_be_bytes());
    archive.extend((crc(&entries) as u16).to_be_bytes());
    archive.extend([0; 8]);
    archive.extend(entries);
    let len = archive.len() as u32;
    archive[36..40].copy_from_slice(&len.to_be_bytes());
    archive[40..44].copy_from_slice(&end.to_be_bytes());
    seal(&mut archive, 60);
    archive
}

// Without the copy of the file header.
fn single(name: &str) -> Vec<u8> {
    let file = fixture(name);
    let len = 84 + be32(&file, 8) + be32(&file, 16);
    file[..len].to_vec()
}

fn small_dda2() -> Vec<u8> {
    let file = single("dd1.dd");
    let unpacked = 2 * (be32(&file, 4) + be32(&file, 12)) as u32;
    dda2(
        [2, 2],
        unpacked,
        &[
            dda2_folder(b"Root", 1, 2),
            dda2_folder(b"One", 2, 3),
            dda2_folder(b"Two", 3, 4),
            dda2_file(b"deep", 4, &file),
            dda2_file(b"high", 2, &file),
        ],
        &[
            (2, 1),
            (3, 2),
            (4, 3),
            (0, 4),
            (0, 0),
            (0, 0),
            (0, 5),
            (0, 0),
        ],
    )
}

// Where the index of a fork of method 6 or 9 says that its first block is.
fn index_start(fork: &[u8]) -> usize {
    let len = be32(fork, fork.len() - 4);
    let index = &fork[fork.len() - 4 - len..];
    assert_eq!(xor(&index[16..len]), index[12]);
    be32(index, 16)
}

// Makes the index of each fork count from the start of an archive in which the
// file header is at `at`.
fn with_absolute_indexes(mut file: Vec<u8>, at: usize) -> Vec<u8> {
    let mut end = 84;
    for field in [8, 16] {
        end += be32(&file, field);
        let len = be32(&file, end - 4);
        let index = &mut file[end - 4 - len..end - 4];
        for place in index[16..].chunks_mut(4) {
            let moved = be32(place, 0) + at;
            place.copy_from_slice(&(moved as u32).to_be_bytes());
        }
        index[12] = xor(&index[16..]);
    }
    file
}

// Where the forks of all files of a `DDA2` archive are, with their contents.
fn placed_forks(bytes: &[u8]) -> Vec<(String, usize, Vec<u8>)> {
    let mut at = 62 + 88;
    let mut forks = Vec::new();
    for item in audit(bytes).items {
        let mut start = at + item.record.len() + item.header.len();
        at += item.bytes().len();
        for fork in item.forks {
            let len = fork.len();
            if len > 0 && [6, 9].contains(&(item.header[20] & 0x7F)) {
                forks.push((item.path.clone(), start, fork));
            }
            start += len;
        }
    }
    forks
}

#[test]
fn indexes_that_count_from_the_start_of_the_archive_move_along() {
    let other = single("dd1.dd");
    // Once empty, the data fork gets the method of the other one.
    let file = commit(&single("ad.dd"), |tx| tx.replace("a", b"").unwrap());
    let file = commit(&file, |tx| tx.replace("a", noise(9000)).unwrap());
    assert_eq!([file[20], file[21]], [9, 9]);
    let first = 62 + 88 + 56 + other.len() + 56;
    let second = first + file.len() + 56;
    let unpacked = |file: &[u8]| (be32(file, 4) + be32(file, 12)) as u32;
    let archive = |files: [&[u8]; 3]| {
        dda2(
            [3, 0],
            files.iter().map(|file| unpacked(file)).sum(),
            &[
                dda2_folder(b"Root", 1, 2),
                dda2_file(b"other", 2, files[0]),
                dda2_file(b"one", 2, files[1]),
                dda2_file(b"two", 2, files[2]),
            ],
            &[(2, 1), (0, 2), (0, 3), (0, 4), (0, 0)],
        )
    };
    let absolute = [first, second].map(|at| with_absolute_indexes(file.clone(), at));
    let source = archive([&other, &absolute[0], &absolute[1]]);
    let resource = resources(b"TEXT", &text());
    let check = |bytes: &[u8], count: usize| {
        let forks = placed_forks(bytes);
        assert_eq!(forks.len(), count);
        for (path, at, fork) in forks {
            assert_eq!(index_start(&fork), at, "{path}");
        }
        independent(bytes);
    };
    check(&source, 4);
    let old = [
        read(&source, "two"),
        read(&source, &format!("two{RSRC}")),
        read(&source, &format!("one{RSRC}")),
    ];
    // Both files move; of one, a fork is replaced and the other one kept.
    let out = commit(&source, |tx| {
        tx.replace("other", noise(3000)).unwrap();
        tx.replace("one", text()).unwrap();
        tx.add("new", text()).unwrap();
        tx.add(&format!("new{RSRC}"), &resource[..]).unwrap();
    });
    check(&out, 6);
    assert_eq!(read(&out, "two"), old[0]);
    assert_eq!(read(&out, &format!("two{RSRC}")), old[1]);
    assert_eq!(read(&out, &format!("one{RSRC}")), old[2]);
    assert_eq!(read(&out, "one"), text());
    // Nothing but the index of a copied file is different.
    let two = |bytes: &[u8]| audit(bytes).item("two").bytes();
    let differ = two(&source)
        .iter()
        .zip(&two(&out))
        .filter(|(old, new)| old != new)
        .count();
    let places: usize = [&old[0], &old[1]]
        .iter()
        .map(|fork| fork.len().div_ceil(4096) + 1)
        .sum();
    assert!((1..=4 * places + 2).contains(&differ), "{differ}");
    let out = commit(&source, |tx| tx.delete("other").unwrap());
    check(&out, 4);
    // Back where it was, the archive has the bytes it had.
    let attributes = FileAttributes::new().with_finder_flags(0);
    let back = commit(&source, |tx| {
        tx.set_attributes("one", &attributes).unwrap();
    });
    assert_eq!(two(&back), two(&source));

    // Those that count from the file header stay as they are.
    let source = archive([&other, &file, &file]);
    let out = commit(&source, |tx| {
        tx.replace("other", noise(3000)).unwrap();
        tx.replace("one", text()).unwrap();
        tx.add("new", text()).unwrap();
    });
    assert_eq!(two(&out), two(&source));
    for (path, _, fork) in placed_forks(&out) {
        if path != "two" {
            assert!(
                [84, 84 + be32(&audit(&out).item(&path).header, 8)].contains(&index_start(&fork))
            );
        }
    }
}

#[test]
fn numbers_of_folders_stay_unique() {
    let source = small_dda2();
    audit(&source);
    let out = commit(&source, |tx| {
        delete_tree(tx, &audit(&source), "One/Two");
        tx.add_directory("One/Three").unwrap();
        tx.add("one/Four/file", b"text").unwrap();
    });
    let audited = audit(&out);
    let paths = ["One", "One/Three", "One/Four", "One/Four/file", "high"];
    assert_eq!(audited.paths(), paths);
    assert_eq!(be32(&audited.items[1].record, 62), 5);
    assert_eq!(be32(&audited.items[2].record, 62), 6);
    assert_eq!(be32(&out, 12), 7);
    // Like the files that are there.
    assert_eq!(audited.item("high").methods(), [0, 10]);
    let long = resources(b"TEXT", &text());
    let out = commit(&out, |tx| {
        tx.add("One/long", text()).unwrap();
        tx.replace(&format!("high{RSRC}"), long).unwrap();
    });
    assert_eq!(audit(&out).item("One/long").methods(), [10, 10]);
}

#[test]
fn unusual_archives_are_refused() {
    let file = single("ddb.dd");
    let member = ddar_record(b"file", b"DDF8DDAP", &file, b"");
    let (start, end) = (ddar_folder(b"f", true), ddar_folder(b"f", false));
    let sound = ddar(&[start.clone(), member.clone(), end.clone()]);
    assert_eq!(audit(&sound).paths(), ["f", "f/file"]);
    assert!(!refused(&sound));
    for bad in [
        vec![start.clone(), member.clone()],
        vec![member.clone(), end.clone()],
        vec![member.clone(), file.clone()],
        vec![ddar_record(
            b"x",
            b"DDF8DDAP",
            &[&file[..], b"?"].concat(),
            b"",
        )],
        [vec![start; 101], vec![end; 101]].concat(),
    ] {
        assert!(refused(&ddar(&bad)));
    }
    for cut in [79, 200, sound.len() - 1] {
        assert!(refused(&sound[..cut]));
    }

    let sound = small_dda2();
    let folder = |parent, id| dda2_folder(b"x", parent, id);
    let member = |parent| dda2_file(b"file", parent, &file);
    assert!(!refused(&sound));
    for (records, table) in [
        (vec![member(2)], vec![(0, 1)]),
        (vec![folder(2, 3)], vec![(3, 1), (0, 0)]),
        (vec![folder(1, 2), member(3)], vec![(2, 1), (0, 2), (0, 0)]),
        (
            vec![folder(1, 2), folder(2, 2)],
            vec![(2, 1), (2, 2), (0, 0), (0, 0)],
        ),
        // Not what the records say.
        (vec![folder(1, 2), member(2)], vec![(2, 1), (0, 0)]),
    ] {
        assert!(refused(&dda2([0, 0], 0, &records, &table)));
    }
    for cut in 63..sound.len() {
        assert!(refused(&sound[..cut]), "{cut}");
    }
    assert!(refused(&in_binhex("split.dd.1.hqx")));
}

#[test]
fn self_expanding_files_are_read_only() {
    let program = resources(b"CODE", b"\x4E\x75");
    for archive in [
        single("ddb.dd"),
        fixture("ddb.dd"),
        in_binhex("ddar.dd.hqx"),
        in_binhex("dda2.dd.hqx"),
    ] {
        let mut wrapped = macbinary(&archive, &program);
        assert!(refused(&[&archive[..], &program].concat()));
        let mut tx = edit(&wrapped);
        assert!(tx.container("Files").is_err());
        assert_eq!(tx.commit_bytes().unwrap(), wrapped);
        // Another resource fork is no program.
        wrapped = macbinary(&archive, &resources(b"icl8", b"icon"));
        edit(&wrapped).container("Files").unwrap();
    }
}

// The fork may hold the program, so it matters that it cannot be read.
#[test]
fn files_with_an_unreadable_resource_fork_are_not_entered() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/stuffit/classic-m0-text.sit");
    let archive = std::fs::read(path).unwrap();
    let open = |bytes: &[u8]| Loader::from_bytes(bytes.to_vec(), "a.sit").edit().unwrap();
    for kind in [b"CODE", b"icl8"] {
        let mut tx = open(&archive);
        let program = resources(kind, b"some program that is long enough");
        tx.add("Files", in_binhex("ddar.dd.hqx")).unwrap();
        tx.add(&format!("Files{RSRC}"), &program[..]).unwrap();
        tx.add("Plain", in_binhex("ddar.dd.hqx")).unwrap();
        let mut bytes = tx.commit_bytes().unwrap();
        assert_eq!(open(&bytes).container("Files").is_ok(), kind == b"icl8");
        assert!(open(&bytes).container("Plain").is_ok());
        let stored = bytes
            .windows(program.len())
            .position(|bytes| bytes == program);
        let at = stored.expect("the fork is stored without compression");
        bytes[at + 270] ^= 1;
        let mut tx = open(&bytes);
        assert!(tx.read(&format!("Files{RSRC}")).is_err());
        assert!(tx.container("Files").is_err());
        assert!(tx.container("Plain").is_ok());
    }
}

#[cfg(feature = "common")]
#[test]
fn formats_without_forks_have_none_to_look_at() {
    let mut tar = tar::Builder::new(Vec::new());
    let data = in_binhex("ddar.dd.hqx");
    let mut header = tar::Header::new_gnu();
    header.set_size(data.len() as u64);
    header.set_mode(0o644);
    header.set_cksum();
    tar.append_data(&mut header, "Files", &data[..]).unwrap();
    let mut tx = Loader::from_bytes(tar.into_inner().unwrap(), "a.tar")
        .edit()
        .unwrap();
    tx.container("Files").unwrap();
}

#[cfg(target_os = "macos")]
#[test]
fn the_resource_fork_of_a_file_on_disk_is_looked_at() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Files.sea");
    std::fs::write(&path, in_binhex("ddar.dd.hqx")).unwrap();
    assert!(Loader::from_path(&path).edit().is_ok());
    for kind in [b"icl8", b"CODE"] {
        std::fs::write(path.join("..namedfork/rsrc"), resources(kind, b"\x4E\x75")).unwrap();
        assert_eq!(Loader::from_path(&path).edit().is_ok(), kind == b"icl8");
    }
}

fn macbinary(data: &[u8], resource: &[u8]) -> Vec<u8> {
    let mut bytes = vec![0; 128];
    bytes[1] = 5;
    bytes[2..7].copy_from_slice(b"Files");
    bytes[65..73].copy_from_slice(b"DDARDDAP");
    bytes[83..87].copy_from_slice(&(data.len() as u32).to_be_bytes());
    bytes[87..91].copy_from_slice(&(resource.len() as u32).to_be_bytes());
    bytes[122..124].copy_from_slice(&[129, 129]);
    seal(&mut bytes, 124);
    for fork in [data, resource] {
        bytes.extend(fork);
        bytes.resize(bytes.len().next_multiple_of(128), 0);
    }
    bytes
}

#[test]
fn archives_in_macbinary_and_binhex_are_edited() {
    for (bytes, name) in [
        (macbinary(&in_binhex("ddar.dd.hqx"), b""), "files.bin"),
        (fixture("ddar.dd.hqx"), "files.hqx"),
        (fixture("dda2.dd.hqx"), "files.hqx"),
        (macbinary(&fixture("ddb.dd"), b""), "files.bin"),
    ] {
        let owner = contents_named(&bytes, name).swap_remove(0);
        let mut tx = Loader::from_bytes(bytes, name).edit().unwrap();
        let old = tx.read(&owner).unwrap();
        let path = match first_file(&old) {
            path if old.starts_with(FILE) => {
                assert_eq!(path, "a");
                owner.clone()
            }
            path => path,
        };
        let mut inner = tx.container(&owner).unwrap();
        inner.replace(&path, b"new").unwrap();
        assert_eq!(inner.read(&path).unwrap(), b"new");
        let out = tx.commit_bytes().unwrap();
        let mut tx = Loader::from_bytes(out, name).edit().unwrap();
        audit(&tx.read(&owner).unwrap());
        let inner = tx.container(&owner).unwrap();
        assert_eq!(inner.read(&path).unwrap(), b"new");
    }
    // A compressed archive.
    let archive = in_binhex("ddar.dd.hqx");
    let out = commit(&fixture("ddb.dd"), |tx| {
        tx.replace("a", &archive[..]).unwrap();
        tx.delete(&format!("a{RSRC}")).unwrap();
    });
    let mut tx = edit(&out);
    let mut inner = tx.container("a").unwrap();
    inner.add("Added", b"text").unwrap();
    let out = tx.commit_bytes().unwrap();
    assert_eq!(read(&read(&out, "a"), "Added"), b"text");
}

fn contents_named(bytes: &[u8], name: &str) -> Vec<String> {
    let mut paths = Vec::new();
    Loader::from_bytes(bytes.to_vec(), name)
        .with_max_depth(1)
        .visit(EntryType::All, |entry| {
            paths.push(entry.path[name.len() + 1..].to_owned());
            Ok(VisitAction::Handled)
        })
        .unwrap();
    paths
}

#[test]
fn finder_fields_and_dates_are_stored() {
    const EPOCH: usize = 2_082_844_800;
    let all = FileAttributes::new()
        .with_type_creator(*b"APPL", *b"WILD")
        .with_finder_flags(0x2101)
        .with_created(Timestamp::local(600_000_000))
        .with_modified(Timestamp::local(700_000_000));
    let check = |out: &[u8], path: &str| {
        let entries = contents(out);
        let (_, (_, found)) = entries.iter().find(|(p, _)| p == path).unwrap();
        assert_eq!(found.as_ref(), Some(&all), "{path}");
        let item = &audit(out);
        let item = item.item(path);
        if item.kind == Kind::Packed {
            assert_eq!(item.header[32..40], *b"APPLWILD");
            assert_eq!(be32(&item.header, 28), 600_000_000 + EPOCH);
            assert_eq!(be32(&item.header, 24), 700_000_000 + EPOCH);
        }
        if out.starts_with(b"DDAR") {
            assert_eq!(be32(&item.record, 82), 600_000_000 + EPOCH);
            assert_eq!(be32(&item.record, 86), 700_000_000 + EPOCH);
            assert_eq!(item.record[98..100], [0x21, 1]);
        }
    };
    for name in SINGLES {
        let source = fixture(name);
        let out = commit(&source, |tx| tx.set_attributes("a", &all).unwrap());
        check(&out, "a");
        let (old, new) = (audit(&source), audit(&out));
        assert_eq!(new.items[0].forks, old.items[0].forks);
        assert_eq!(new.items[0].header[42..82], old.items[0].header[42..82]);
        independent(&out);
    }
    for name in ["ddar.dd.hqx", "dda2.dd.hqx"] {
        let source = in_binhex(name);
        let old = audit(&source);
        let files: Vec<_> = old
            .items
            .iter()
            .filter(|item| item.kind != Kind::Folder)
            .collect();
        let out = commit(&source, |tx| {
            for (i, file) in files.iter().enumerate() {
                if i % 2 == 0 {
                    tx.set_attributes(&file.path, &all).unwrap();
                } else {
                    tx.replace_with(&file.path, b"new", &all).unwrap();
                }
            }
            tx.add_with("New", b"text", &all).unwrap();
        });
        for (i, file) in files.iter().enumerate() {
            check(&out, &file.path);
            if i % 2 == 0 {
                let new = audit(&out);
                assert_eq!(new.item(&file.path).forks, file.forks);
            }
        }
        check(&out, "New");
    }
}

#[test]
fn only_the_changed_flags_are_written() {
    // The packer cleared the flags of the header in front only.
    let mut source = fixture("ddb.dd");
    let copy = 84 + be32(&source, 8) + be32(&source, 16);
    source.truncate(copy);
    source.extend_from_within(..84);
    source[40..42].copy_from_slice(&[0, 1]);
    seal(&mut source, 82);
    source[copy + 40..copy + 42].copy_from_slice(&[0x25, 1]);
    seal(&mut source[copy..], 82);
    let flags = FileAttributes::new().with_finder_flags(0x2103);
    let out = commit(&source, |tx| tx.set_attributes("a", &flags).unwrap());
    let item = &audit(&out).items[0];
    assert_eq!(item.header[40..42], [0, 3]);
    assert_eq!(item.copy[40..42], [0x21, 3]);
    let found = contents(&out).swap_remove(0).1.1.unwrap();
    assert_eq!(found, {
        let old = contents(&source).swap_remove(0).1.1.unwrap();
        old.with_finder_flags(0x2103)
    });

    // Older versions store no checksum in the header.
    let mut source = single("ddb.dd");
    source[82..84].fill(0);
    let out = commit(&source, |tx| tx.replace("a", text()).unwrap());
    assert_eq!(out[82..84], [0, 0]);
    assert_eq!(read(&out, "a"), text());
}

#[test]
fn attributes_the_format_does_not_hold_are_refused() {
    let new = FileAttributes::new;
    let source = in_binhex("ddar.dd.hqx");
    let path = first_file(&source);
    for bad in [
        new().with_mode(0o644),
        new().with_dos_attributes(1),
        new().with_modified(Timestamp::utc(700_000_000)),
        // Readers take 1980 for a clock that was not set.
        new().with_modified(Timestamp::local(315_532_800)),
        new().with_created(Timestamp::local(5_000_000_000)),
    ] {
        let mut tx = edit(&source);
        let result = tx.set_attributes(&path, &bad);
        assert_eq!(kind(result), EditErrorKind::UnsupportedMetadata, "{bad:?}");
        let result = tx.add_with("new", b"", &bad);
        assert_eq!(kind(result), EditErrorKind::UnsupportedMetadata, "{bad:?}");
        assert_eq!(tx.commit_bytes().unwrap(), source);
    }
}

#[test]
fn names_are_mac_roman() {
    let long = "n".repeat(32);
    let deep = "d/".repeat(101) + "file";
    for name in ["ddar.dd.hqx", "dda2.dd.hqx"] {
        let source = in_binhex(name);
        let mut tx = edit(&source);
        for bad in [
            "a:b",
            "tab\t",
            "日本",
            "e\u{301}",
            "..namedfork",
            &long,
            "日本/file",
        ] {
            assert_eq!(kind(tx.add(bad, b"")), EditErrorKind::InvalidPath, "{bad}");
            let result = tx.add_directory(bad);
            assert_eq!(kind(result), EditErrorKind::InvalidPath, "{bad}");
        }
        assert_eq!(kind(tx.add(&deep, b"")), EditErrorKind::ResourceLimit);
        let folder = deep[..deep.len() - 5].to_owned();
        let result = tx.add_directory(&folder);
        assert_eq!(kind(result), EditErrorKind::ResourceLimit);
        tx.add(&deep[2..], b"deep").unwrap();
        tx.add("Café ƒ/Café", b"one").unwrap();
        tx.add(&long[1..], b"two").unwrap();
        let out = tx.commit_bytes().unwrap();
        audit(&out);
        assert_eq!(read(&out, &deep[2..]), b"deep");
        assert_eq!(read(&out, "Café ƒ/Café"), b"one");
        assert_eq!(read(&out, &long[1..]), b"two");
        assert_eq!(edit(&out).read("CAFÉ ƒ/café").unwrap(), b"one");
    }
}

#[test]
fn names_with_a_slash_are_found_as_readers_show_them() {
    let member = |name: &[u8]| ddar_record(name, b"TEXTttxt", b"plain", b"");
    let source = ddar(&[member(b"5/12 notes"), member(b"same"), member(b"same")]);
    let mut tx = edit(&source);
    tx.replace("5_12 notes", b"changed").unwrap();
    assert_eq!(kind(tx.replace("same", b"")), EditErrorKind::Ambiguous);
    let out = tx.commit_bytes().unwrap();
    let (old, new) = (audit(&source), audit(&out));
    assert_eq!(new.items[0].record[..72], old.items[0].record[..72]);
    assert_eq!(new.items[0].forks[0], b"changed");
    assert_eq!(new.items[2].bytes(), old.items[2].bytes());
}

#[test]
fn uncompressed_members_stay_so() {
    let file = single("ddb.dd");
    let resource = resources(b"POST", b"font");
    let source = ddar(&[
        ddar_record(b"font", b"LWFNASPF", b"data", &resource),
        ddar_record(b"own", b"????DDAP", b"data", b""),
    ]);
    let out = commit(&source, |tx| {
        tx.replace("font", text()).unwrap();
        tx.replace("own", b"other").unwrap();
    });
    let items = audit(&out).items;
    assert_eq!(items[0].forks, [text(), resource]);
    assert_eq!(items[1].forks[0], b"other");
    // This one would be taken for a compressed file.
    let mut tx = edit(&source);
    tx.replace("own", &file[..]).unwrap();
    assert_eq!(kind(tx.commit_bytes()), EditErrorKind::UnsupportedMember);
    let out = commit(&source, |tx| tx.replace("font", &file[..]).unwrap());
    assert_eq!(read(&out, "font"), file);
    let creator = FileAttributes::new().with_type_creator(*b"DDF8", *b"DDAP");
    let mut tx = edit(&source);
    tx.replace_with("font", &file[..], &creator).unwrap();
    tx.delete(&format!("font{RSRC}")).unwrap();
    assert_eq!(kind(tx.commit_bytes()), EditErrorKind::UnsupportedMember);
}

#[test]
fn methods_without_real_files_are_only_copied() {
    for (method, delta) in [(3, 0), (4, 0), (5, 0), (11, 0), (1, 3)] {
        let mut file = single("dda.dd");
        file[20] = method | (u8::from(delta != 0) << 7);
        file[55] = delta;
        seal(&mut file, 82);
        let source = ddar(&[
            ddar_record(b"odd", b"DDF3DDAP", &file, b""),
            ddar_record(b"good", b"DDF3DDAP", &single("dda.dd"), b""),
        ]);
        let mut tx = edit(&source);
        let result = tx.replace("odd", b"new");
        assert_eq!(kind(result), EditErrorKind::UnsupportedMember, "{method}");
        let flags = FileAttributes::new().with_finder_flags(1);
        tx.set_attributes("odd", &flags).unwrap();
        tx.replace(&format!("odd{RSRC}"), resources(b"TEXT", b"new"))
            .unwrap();
        tx.replace("good", b"new").unwrap();
        let out = tx.commit_bytes().unwrap();
        let items = audit(&out).items;
        assert_eq!(items[0].forks[0], audit(&source).items[0].forks[0]);
        assert_eq!(items[0].methods()[0], file[20]);
        // Emptied or gone, the method no longer matters.
        commit(&source, |tx| tx.delete("odd").unwrap());
    }
}

#[test]
fn a_member_with_a_wrong_checksum_is_kept_or_deleted() {
    let member = ddar_record(b"bad", b"DDF8DDAP", &single("ddb.dd"), b"");
    let mut plain = ddar_record(b"plain", b"TEXTttxt", b"data", b"resource");
    let at = plain.len() - 1;
    plain[at] ^= 1;
    let mut source = ddar(&[member, plain, ddar_record(b"c", b"TEXTttxt", b"d", b"")]);
    source[78 + 124 + 90] ^= 1;
    let mut tx = edit(&source);
    assert!(tx.read("bad").is_err());
    let flags = FileAttributes::new().with_finder_flags(1);
    let resource = format!("bad{RSRC}");
    for result in [
        tx.replace("bad", b""),
        tx.replace(&resource, b""),
        tx.delete(&resource),
        tx.set_attributes("bad", &flags),
    ] {
        assert_eq!(kind(result), EditErrorKind::UnsupportedMember);
    }
    // Each fork of a stored file has its own.
    let resource = format!("plain{RSRC}");
    assert!(tx.read(&resource).is_err());
    assert_eq!(tx.read("plain").unwrap(), b"data");
    tx.replace("plain", b"new").unwrap();
    tx.replace("c", b"new").unwrap();
    let out = tx.commit_bytes().unwrap();
    let end = 78 + 124 + single("ddb.dd").len();
    assert_eq!(out[78..end], source[78..end]);
    let mut tx = edit(&out);
    assert!(tx.read(&resource).is_err());
    tx.replace(&resource, b"good").unwrap();
    tx.delete("bad").unwrap();
    let out = tx.commit_bytes().unwrap();
    assert_eq!(audit(&out).paths(), ["plain", "c"]);
}

#[test]
fn damage_does_not_panic() {
    for source in [
        fixture("ad.dd"),
        small_dda2(),
        ddar(&[
            ddar_folder(b"f", true),
            ddar_record(b"file", b"DDF9DDAP", &single("ads.dd"), b""),
            ddar_record(b"plain", b"TEXTttxt", b"data", b"resource"),
            ddar_folder(b"f", false),
        ]),
    ] {
        let path = first_file(&source);
        for (at, bit) in (0..source.len()).flat_map(|at| [(at, 1), (at, 0x80)]) {
            let mut damaged = source.clone();
            damaged[at] ^= bit;
            let Ok(mut tx) = Loader::from_bytes(damaged, NAME).edit() else {
                continue;
            };
            let _ = tx.read(&path);
            let _ = tx.replace(&path, b"new");
            let _ = tx.add("added", b"new");
            let _ = tx.commit_bytes();
        }
    }
}

#[test]
fn transaction_limits_apply() {
    let source = small_dda2();
    let limited = |set: fn(&mut EditLimits)| {
        let mut limits = EditLimits::default();
        set(&mut limits);
        Loader::from_bytes(source.clone(), NAME).edit_with_limits(limits)
    };
    let hit = EditErrorKind::ResourceLimit;
    // Two files with two forks each and two folders.
    assert_eq!(kind(limited(|limits| limits.max_members = 5)), hit);
    assert_eq!(kind(limited(|limits| limits.max_name_bytes = 40)), hit);
    let mut tx = limited(|limits| limits.max_members = 7).unwrap();
    assert_eq!(kind(tx.add("x/y", b"")), hit);
    assert_eq!(kind(tx.add_directory("x/y")), hit);
    tx.add("y", b"").unwrap();
    assert_eq!(kind(tx.add("z", b"")), hit);
    let mut tx = limited(|limits| limits.max_retained_bytes = 5).unwrap();
    assert_eq!(kind(tx.read(&format!("high{RSRC}"))), hit);
    assert_eq!(kind(tx.replace("high", b"123456")), hit);
    let mut tx = limited(|limits| limits.max_output_bytes = 3000).unwrap();
    tx.replace("high", noise(3000)).unwrap();
    assert_eq!(kind(tx.commit_bytes()), hit);

    let mut tx = edit(&source);
    for n in 0..65_534 {
        tx.add(&n.to_string(), b"").unwrap();
    }
    assert_eq!(kind(tx.commit_bytes()), hit);
}

#[test]
fn highly_compressible_forks_stay_within_the_limits_of_the_reader() {
    let zeros = vec![0; 40 << 20];
    for name in ["dda.dd", "ddb.dd", "ad.dd", "dd1.dd"] {
        let out = commit(&fixture(name), |tx| tx.replace("a", &zeros[..]).unwrap());
        assert!(edit(&out).read("a").unwrap() == zeros, "{name}");
        assert!(read(&out, "a") == zeros, "{name}");
    }
}

// Where the archive in front of other data ends.
fn end_of(bytes: &[u8]) -> Option<usize> {
    match &bytes[..4] {
        b"DDAR" => Some(be32(bytes, 8)),
        b"DDA2" => Some(be32(bytes, 36)),
        _ => None,
    }
}

// Finds archives in a file: itself, or what its wrapper holds.
fn archive_in(bytes: &[u8]) -> Option<(Vec<u8>, Option<String>)> {
    let is_ours = |bytes: &[u8]| {
        [FILE, b"DDAR", b"DDA2"]
            .iter()
            .any(|magic| bytes.starts_with(magic))
    };
    if is_ours(bytes) {
        return Some((bytes.to_vec(), None));
    }
    let mut found = None;
    Loader::from_bytes(bytes.to_vec(), NAME)
        .with_max_depth(1)
        .visit(EntryType::All, |entry| {
            if found.is_none() && is_ours(entry.data) {
                let owner = entry.path["a.dd/".len()..].to_owned();
                found = Some((entry.data.to_vec(), Some(owner)));
            }
            Ok(VisitAction::Handled)
        })
        .ok()?;
    found
}

// Entries that are listed, whatever is wrong with others.
fn listed(bytes: &[u8]) -> BTreeMap<String, Vec<Entry>> {
    let mut entries: BTreeMap<String, Vec<Entry>> = BTreeMap::new();
    Loader::from_bytes(bytes.to_vec(), NAME)
        .with_max_depth(1)
        .visit(EntryType::All, |entry| {
            let path = entry.path["a.dd/".len()..].to_owned();
            let attributes = entry.metadata.map(FileAttributes::from);
            let entries = entries.entry(path).or_default();
            entries.push((entry.data.to_vec(), attributes));
            Ok(VisitAction::Handled)
        })
        .unwrap();
    entries
}

fn unique(paths: &[String], path: &str) -> bool {
    let path = path.to_lowercase();
    paths.iter().filter(|p| p.to_lowercase() == path).count() == 1
}

// Whether `unar` unpacks this file and shows all forks as we do.
fn unar_agrees(bytes: &[u8]) -> Option<bool> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(NAME);
    std::fs::write(&path, bytes).unwrap();
    let out = dir.path().join("out");
    let run = Command::new("unar")
        .args(["-D", "-nr", "-k", "visible", "-o"])
        .arg(&out)
        .arg(&path)
        .output()
        .ok()?;
    let mut found = Vec::new();
    let mut folders = vec![out];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                folders.push(path);
                continue;
            }
            let bytes = std::fs::read(&path).unwrap();
            let is_sidecar = path.extension().is_some_and(|ext| ext == "rsrc");
            if is_sidecar && bytes.starts_with(&[0, 5, 0x16, 7]) {
                found.extend(sidecar_fork(&bytes).map(<[u8]>::to_vec));
            } else {
                found.push(bytes);
            }
        }
    }
    let mut wanted: Vec<_> = listed(bytes)
        .into_values()
        .flatten()
        .map(|(data, _)| data)
        .filter(|data| !data.is_empty())
        .collect();
    found.retain(|data| !data.is_empty());
    found.sort_unstable();
    wanted.sort_unstable();
    Some(run.status.success() && found == wanted)
}

// Real files, bare or in a wrapper, in `mac-classic/diskdoubler` of the samples
// repository: one member replaced, one deleted, one added, one with new flags.
#[test]
fn real_archives_survive_edits() {
    let Some(samples) = std::env::var_os("UNRETRO_SAMPLES") else {
        eprintln!("skipped: set UNRETRO_SAMPLES to check real archives");
        return;
    };
    let folder = Path::new(&samples).join("mac-classic/diskdoubler");
    let Ok(files) = std::fs::read_dir(&folder) else {
        eprintln!("skipped: no {}", folder.display());
        return;
    };
    let mut files: Vec<_> = files.map(|file| file.unwrap().path()).collect();
    files.sort_unstable();
    let mut done: BTreeMap<String, usize> = BTreeMap::new();
    for path in files {
        let is_other = path.extension().is_some_and(|ext| ext == "expect");
        if is_other || !path.is_file() {
            continue;
        }
        let what = path.display().to_string();
        let bytes = std::fs::read(&path).unwrap();
        let Some((mut archive, owner)) = archive_in(&bytes) else {
            eprintln!("no archive: {what}");
            continue;
        };
        let mut count = |what: &str| *done.entry(what.into()).or_default() += 1;
        if let Err(err) = Loader::from_bytes(archive.clone(), NAME).edit() {
            // The archive of a self-expanding file is sound without the program.
            let Some(end) = end_of(&archive).filter(|&end| end < archive.len()) else {
                eprintln!("cannot be edited: {what}: {err}");
                count("cannot be edited");
                continue;
            };
            count("self-expanding");
            archive.truncate(end);
        } else if let Some(owner) = &owner {
            let tx = Loader::from_bytes(bytes.clone(), NAME).edit();
            let is_editable = match tx.and_then(|mut tx| tx.container(owner).map(drop)) {
                Ok(()) => true,
                Err(err) => {
                    eprintln!("{what}: {err}");
                    false
                }
            };
            count(["in a refused wrapper", "in a wrapper"][usize::from(is_editable)]);
        }
        let agreed = unar_agrees(&archive);
        for path in round_trip(&archive, &what) {
            *done.entry(path).or_default() += 1;
        }
        let out = change(&archive, &what);
        let unar = match (agreed, unar_agrees(&out)) {
            (Some(true), Some(false)) => panic!("{what}: unar does not read the new archive"),
            (Some(true), Some(true)) => "unar agrees",
            (Some(false), Some(true)) => "unar agrees now",
            _ => "unar does not read it",
        };
        if unar != "unar agrees" {
            eprintln!("{what}: {unar}");
        }
        *done.entry(unar.into()).or_default() += 1;
    }
    eprintln!("{done:#?}");
    assert!(!done.is_empty());
}

fn listed_files(audit: &Audit) -> Vec<String> {
    let files = audit.items.iter().filter(|item| item.kind != Kind::Folder);
    files.map(|item| item.path.clone()).collect()
}

// Names as traversal gives them, in the order of the records.
fn file_paths(archive: &[u8]) -> Option<Vec<String>> {
    let mut paths = Vec::new();
    Loader::from_bytes(archive.to_vec(), NAME)
        .with_max_depth(1)
        .visit(EntryType::All, |entry| {
            let path = &entry.path["a.dd/".len()..];
            let is_folder = entry.data.is_empty() && edit(archive).read(path).is_err();
            if !path.ends_with(RSRC) && !is_folder {
                paths.push(path.to_owned());
            }
            Ok(VisitAction::Handled)
        })
        .unwrap();
    (paths.len() == listed_files(&audit(archive)).len()).then_some(paths)
}

// Every file in turn gets other content, which leaves the rest as it was.
fn round_trip(archive: &[u8], what: &str) -> Vec<String> {
    let mut seen = Vec::new();
    let old = audit(archive);
    let Some(paths) = file_paths(archive) else {
        eprintln!("not every member is listed: {what}");
        return seen;
    };
    let text = text();
    let mut tx = edit(archive);
    let mut changed = Vec::new();
    for path in &paths {
        if !unique(&paths, path) {
            continue;
        }
        if let Err(err) = tx.replace(path, &text[..]) {
            eprintln!("{what}: {err}");
            continue;
        }
        let fork = format!("{path}{RSRC}");
        if tx.read(&fork).is_ok_and(|fork| !fork.is_empty()) {
            tx.replace(&fork, resources(b"TEXT", &text)).unwrap();
        }
        changed.push(path);
    }
    let out = tx.commit_bytes().unwrap();
    let new = audit(&out);
    assert_eq!(new.items.len(), old.items.len(), "{what}");
    assert_eq!(listed_files(&new), listed_files(&old));
    let (before, after) = (listed(archive), listed(&out));
    let mut paths = paths.iter();
    for (old, new) in old.items.iter().zip(&new.items) {
        if old.kind == Kind::Folder {
            assert!(new.bytes() == old.bytes(), "{what}");
            continue;
        }
        let path = paths.next().unwrap();
        if !changed.contains(&path) {
            assert!(new.bytes() == old.bytes(), "{what}: {path}");
            continue;
        }
        assert_eq!(new.kind, old.kind);
        let (_, attributes) = &before[path][0];
        assert!(after[path][0].0 == text, "{what}: {path}");
        assert_eq!(&after[path][0].1, attributes);
        let layout = std::str::from_utf8(&archive[..4]).unwrap_or("file");
        if old.kind == Kind::Plain {
            seen.push(format!("{layout}: uncompressed"));
            continue;
        }
        for (slot, name) in ["data", "resource"].iter().enumerate() {
            if be32(&old.header, 4 + 8 * slot) > 0 {
                let method = old.methods()[slot];
                let delta = old.header[55 + 2 * slot];
                assert_eq!(new.methods()[slot], method, "{what}: {path}");
                assert_eq!(new.header[55 + 2 * slot], delta);
                assert_eq!(new.header[52], old.header[52]);
                let method = method & 0x7F;
                seen.push(format!("{layout}: {name}, method {method}, delta {delta}"));
            }
        }
    }
    seen
}

// The first file replaced, the last deleted, the second with new flags, a file and
// a folder added.
fn change(archive: &[u8], what: &str) -> Vec<u8> {
    let old = audit(archive);
    let text = text();
    let before = listed(archive);
    let paths: Vec<String> = before.keys().cloned().collect();
    let files: Vec<&String> = before
        .keys()
        .filter(|path| !path.ends_with(RSRC) && unique(&paths, path))
        .filter(|path| edit(archive).read(path).is_ok())
        .collect();
    let mut tx = edit(archive);
    let flags = FileAttributes::new().with_finder_flags(0x0102);
    if archive.starts_with(FILE) {
        if files.is_empty() {
            eprintln!("damaged: {what}");
            return archive.to_vec();
        }
        tx.set_attributes(files[0], &flags).unwrap();
        tx.replace(files[0], &text[..]).unwrap();
        let out = tx.commit_bytes().unwrap();
        audit(&out);
        let after = listed(&out);
        let fork = format!("{}{RSRC}", files[0]);
        assert!(after.get(&fork) == before.get(&fork), "{what}");
        assert!(after[files[0]][0].0 == text);
        let found = after[files[0]][0].1.as_ref().unwrap();
        assert_eq!(found.finder_flags, Some(0x0102));
        return out;
    }
    let first = files.first();
    let last = files.last().filter(|_| files.len() > 1);
    let flagged = files.get(1).filter(|path| Some(path) != last.as_ref());
    if let Some(first) = first {
        tx.replace(first, &text[..]).unwrap();
    }
    if let Some(last) = last {
        tx.delete(last).unwrap();
    }
    if let Some(flagged) = flagged {
        tx.set_attributes(flagged, &flags).unwrap();
    }
    tx.add("Added by unretro", &text[..]).unwrap();
    tx.add("New folder/file", b"new file").unwrap();
    let out = tx.commit_bytes().unwrap();
    let new = audit(&out);
    assert_eq!(new.tail, old.tail);
    let mut after = listed(&out);
    assert_eq!(after.remove("Added by unretro").unwrap()[0].0, text);
    assert_eq!(after.remove("New folder/file").unwrap()[0].0, b"new file");
    for (path, entries) in &before {
        let owner = path.strip_suffix(RSRC).unwrap_or(path);
        let is = |other: Option<&&String>| other.is_some_and(|other| *other == owner);
        if is(last) {
            assert!(!after.contains_key(path));
            continue;
        }
        let found = after
            .remove(path)
            .unwrap_or_else(|| panic!("{what}: {path}"));
        if is(first) && path == owner {
            assert!(found[0].0 == text && found[0].1 == entries[0].1);
        } else if is(flagged) {
            assert!(found[0].0 == entries[0].0);
            if path == owner {
                let found = found[0].1.as_ref().unwrap();
                assert_eq!(found.finder_flags, Some(0x0102));
            }
        } else {
            assert!(&found == entries, "{what}: {path}");
        }
    }
    assert!(after.is_empty());
    out
}
