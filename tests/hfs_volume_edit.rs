//! Files, folders and forks edited in classic HFS volumes.
#![cfg(all(feature = "edit", feature = "macintosh"))]

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};
use unretro::{
    EditErrorKind, EditLimits, EditTransaction, EntryType, Error, FileAttributes, Loader,
    Timestamp, VisitAction,
};

const RSRC: &str = "/..namedfork/rsrc";

fn u16_at(b: &[u8], at: usize) -> usize {
    usize::from(u16::from_be_bytes([b[at], b[at + 1]]))
}
fn u32_at(b: &[u8], at: usize) -> usize {
    u32::from_be_bytes(b[at..at + 4].try_into().unwrap()) as usize
}
fn put16(b: &mut [u8], at: usize, n: usize) {
    b[at..at + 2].copy_from_slice(&u16::try_from(n).unwrap().to_be_bytes());
}
fn put32(b: &mut [u8], at: usize, n: usize) {
    b[at..at + 4].copy_from_slice(&u32::try_from(n).unwrap().to_be_bytes());
}

// A reader of its own, so that the layout is not checked with the code under
// test. It expects names without grave accents, whose order is not ASCII.
struct Raw<'a> {
    b: &'a [u8],
    mdb: &'a [u8],
    block: usize,
    count: usize,
    start: usize,
    owned: BTreeSet<usize>,
}
type Extents = Vec<(usize, usize)>;
type Row = (Vec<u8>, Vec<u8>);
#[derive(Default)]
struct Stored {
    forks: BTreeMap<String, Vec<u8>>,
    records: BTreeMap<String, Vec<u8>>,
    folders: BTreeSet<String>,
    // Of each fork that is not empty.
    extents: BTreeMap<String, Extents>,
    depth: usize,
}
fn extents(b: &[u8]) -> Extents {
    b.chunks_exact(4)
        .map(|e| (u16_at(e, 0), u16_at(e, 2)))
        .filter(|e| e.1 != 0)
        .collect()
}
impl<'a> Raw<'a> {
    fn new(b: &'a [u8]) -> Self {
        let mdb = &b[1024..1024 + 162];
        assert_eq!(&mdb[..2], b"BD");
        Self {
            b,
            mdb,
            block: u32_at(mdb, 20),
            count: u16_at(mdb, 18),
            start: u16_at(mdb, 28) * 512,
            owned: BTreeSet::new(),
        }
    }
    fn load(&mut self, extents: &[(usize, usize)], size: usize) -> Vec<u8> {
        let mut data = Vec::new();
        for &(first, len) in extents {
            for block in first..first + len {
                assert!(block < self.count && self.owned.insert(block), "{block}");
            }
            let at = self.start + first * self.block;
            data.extend(&self.b[at..at + len * self.block]);
        }
        assert!(size <= data.len());
        data.truncate(size);
        data
    }
    // The leaf records and depth of a tree without any flaw.
    fn tree(file: &[u8], order: impl Fn(&[u8]) -> Vec<u8>) -> (Vec<Row>, usize) {
        let node = |i: usize| &file[i * 512..(i + 1) * 512];
        let rows = |i: usize| -> Vec<Row> {
            let n = node(i);
            let count = u16_at(n, 10);
            let at = |i: usize| u16_at(n, 510 - 2 * i);
            assert_eq!(at(0), 14);
            assert!(at(count) <= 510 - 2 * count);
            let row = |i: usize| {
                let row = &n[at(i)..at(i + 1)];
                let end = usize::from(row[0]) + 1;
                (row[..end].to_vec(), row[end.next_multiple_of(2)..].to_vec())
            };
            (0..count).map(row).collect()
        };
        let total = u32_at(file, 36);
        assert_eq!((file[8], u16_at(file, 10), u16_at(file, 32)), (1, 3, 512));
        assert_eq!(total * 512, file.len());
        // Node map.
        let mut map = file[u16_at(file, 506)..u16_at(file, 504)].to_vec();
        let mut known = BTreeSet::from([0]);
        let mut next = u32_at(file, 0);
        while next != 0 {
            assert!(known.insert(next));
            let n = node(next);
            assert_eq!((n[8], n[9], u16_at(n, 10)), (2, 0, 1));
            map.extend(&n[u16_at(n, 510)..u16_at(n, 508)]);
            next = u32_at(n, 0);
        }
        // From the root down to the leaves.
        let (depth, root) = (u16_at(file, 14), u32_at(file, 16));
        let mut level = if root == 0 { vec![] } else { vec![root] };
        assert_eq!(depth == 0, root == 0);
        for height in (1..=depth).rev() {
            let mut below = Vec::new();
            for (i, &id) in level.iter().enumerate() {
                assert!(known.insert(id));
                let n = node(id);
                let kind = if height == 1 { 255 } else { 0 };
                assert_eq!((n[8], usize::from(n[9])), (kind, height));
                assert_eq!(u32_at(n, 4), if i == 0 { 0 } else { level[i - 1] });
                assert_eq!(u32_at(n, 0), level.get(i + 1).copied().unwrap_or(0));
                if height > 1 {
                    for (key, child) in rows(id) {
                        let child = u32_at(&child, 0);
                        assert_eq!(key.len(), usize::from(file[35]) + 1);
                        assert_eq!(order(&key), order(&rows(child)[0].0));
                        below.push(child);
                    }
                }
            }
            if height > 1 {
                level = below;
            }
        }
        assert_eq!(u32_at(file, 24), level.first().copied().unwrap_or(0));
        assert_eq!(u32_at(file, 28), level.last().copied().unwrap_or(0));
        let used = |i: usize| map[i / 8] & (0x80 >> (i % 8)) != 0;
        for i in 0..map.len() * 8 {
            assert_eq!(used(i), known.contains(&i), "node {i}");
        }
        assert_eq!(u32_at(file, 40), total - known.len());
        let all: Vec<Row> = level.into_iter().flat_map(rows).collect();
        assert_eq!(u32_at(file, 20), all.len());
        assert!(
            all.windows(2).all(|w| order(&w[0].0) < order(&w[1].0)),
            "keys out of order"
        );
        (all, depth)
    }
    fn audit(mut self) -> Stored {
        let mdb = self.mdb;
        let alternate = &self.b[self.b.len() - 1024..][..162];
        assert_eq!(mdb, alternate);
        let file = extents(&mdb[134..146]);
        let file = self.load(&file, u32_at(mdb, 130));
        let order = |key: &[u8]| [&key[2..6], &key[1..2], &key[6..]].concat();
        let (rows, _) = Self::tree(&file, order);
        let mut overflow = BTreeMap::<(usize, u8), Extents>::new();
        let mut firsts = Vec::new();
        for (key, data) in rows {
            let id = (u32_at(&key, 2), key[1]);
            let all = overflow.entry(id).or_default();
            firsts.push((id, all.len(), u16_at(&key, 6)));
            assert!(!extents(&data).is_empty());
            all.extend(extents(&data));
        }
        let mut whole = |id: usize, kind: u8, inline: &[u8]| {
            let mut all = extents(inline);
            let rest = overflow.remove(&(id, kind)).unwrap_or_default();
            assert!(rest.is_empty() || all.len() == 3);
            for &(_, skip, first) in firsts.iter().filter(|f| f.0 == (id, kind)) {
                let before = all.iter().chain(&rest[..skip]);
                assert_eq!(before.map(|e| e.1).sum::<usize>(), first);
            }
            all.extend(rest);
            all
        };
        let file = whole(4, 0, &mdb[150..162]);
        let file = self.load(&file, u32_at(mdb, 146));
        let order = |key: &[u8]| {
            let name = &key[7..7 + usize::from(key[6])];
            let mut order = key[2..6].to_vec();
            for &b in name {
                order.extend(match b {
                    0x80 | 0x8a => [b'A', 1],
                    0x83 | 0x8e => [b'E', 1],
                    b => [b.to_ascii_uppercase(), 0],
                });
            }
            order
        };
        let (rows, depth) = Self::tree(&file, order);
        let mut stored = Stored {
            depth,
            ..Stored::default()
        };
        let mut folders = BTreeMap::new();
        let mut threads = BTreeMap::new();
        let mut held = BTreeMap::<usize, usize>::new();
        let mut files = Vec::new();
        let mut ids = BTreeSet::new();
        for (key, data) in rows {
            let parent = u32_at(&key, 2);
            let name = key[7..7 + usize::from(key[6])].to_vec();
            match data[0] {
                1 => {
                    assert_eq!(data.len(), 70);
                    *held.entry(parent).or_default() += 1;
                    assert!(ids.insert(u32_at(&data, 6)));
                    folders.insert(u32_at(&data, 6), (parent, name, u16_at(&data, 4)));
                }
                2 => {
                    assert_eq!(data.len(), 102);
                    *held.entry(parent).or_default() += 1;
                    assert!(ids.insert(u32_at(&data, 20)));
                    files.push((parent, name, data));
                }
                kind => {
                    let name = data[15..15 + usize::from(data[14])].to_vec();
                    threads.insert(parent, (kind, u32_at(&data, 10), name));
                }
            }
        }
        let path = |mut parent: usize, name: &[u8]| {
            let mut path = mac(name);
            while parent != 2 {
                let (above, name, _) = &folders[&parent];
                path = format!("{}/{path}", mac(name));
                parent = *above;
            }
            path
        };
        for (id, (parent, name, count)) in &folders {
            assert_eq!(threads.remove(id), Some((3, *parent, name.clone())));
            assert_eq!(*count, held.get(id).copied().unwrap_or(0));
            if *id != 2 {
                stored.folders.insert(path(*parent, name));
            }
        }
        let root = |parent: usize| usize::from(parent == 2);
        assert_eq!(folders.len() - 1, u32_at(mdb, 88));
        assert_eq!(files.len(), u32_at(mdb, 84));
        let top = folders.values().map(|f| root(f.0)).sum::<usize>();
        assert_eq!(top, u16_at(mdb, 82));
        let top = files.iter().map(|f| root(f.0)).sum::<usize>();
        assert_eq!(top, u16_at(mdb, 12));
        assert!(*ids.last().unwrap() < u32_at(mdb, 30));
        for (parent, name, data) in files {
            let id = u32_at(&data, 20);
            if let Some(thread) = threads.remove(&id) {
                assert_eq!(thread, (4, parent, name.clone()));
            }
            let path = path(parent, &name);
            for (suffix, size, inline, kind) in [("", 26, 74, 0), (RSRC, 36, 86, 255)] {
                let all = whole(id, kind, &data[inline..inline + 12]);
                let blocks: usize = all.iter().map(|e| e.1).sum();
                assert_eq!(blocks * self.block, u32_at(&data, size + 4));
                assert_eq!(
                    blocks,
                    u32_at(&data, size).div_ceil(self.block),
                    "{path}{suffix}"
                );
                let fork = self.load(&all, u32_at(&data, size));
                stored.forks.insert(format!("{path}{suffix}"), fork);
                stored.extents.insert(format!("{path}{suffix}"), all);
            }
            stored.records.insert(path, data);
        }
        assert!(threads.is_empty() && overflow.is_empty());
        let map = &self.b[u16_at(mdb, 14) * 512..];
        for i in 0..self.count {
            let used = map[i / 8] & (0x80 >> (i % 8)) != 0;
            assert_eq!(used, self.owned.contains(&i), "block {i}");
        }
        assert_eq!(u16_at(mdb, 34), self.count - self.owned.len());
        stored
    }
}
fn mac(name: &[u8]) -> String {
    let char = |&b: &u8| match b {
        0x80 => 'Ä',
        0x83 => 'É',
        0x8a => 'ä',
        0x8e => 'é',
        b => {
            assert!(b.is_ascii());
            char::from(b)
        }
    };
    name.iter().map(char).collect()
}

// An empty volume.
fn format(count: usize, block: usize, tree_blocks: usize) -> Vec<u8> {
    format_nodes(count, block, tree_blocks, 512)
}
fn format_nodes(count: usize, block: usize, tree_blocks: usize, node: usize) -> Vec<u8> {
    let start = 3 + count.div_ceil(4096);
    let mut b = vec![0xaa; (start * 512 + count * block).next_multiple_of(512) + 1024];
    b[..start * 512].fill(0);
    let map = b.len() - 1024;
    b[map..].fill(0);
    let mut mdb = vec![0; 162];
    mdb[..2].copy_from_slice(b"BD");
    put16(&mut mdb, 10, 0x100);
    put16(&mut mdb, 14, 3);
    put16(&mut mdb, 18, count);
    put32(&mut mdb, 20, block);
    put32(&mut mdb, 24, block * 4);
    put16(&mut mdb, 28, start);
    put32(&mut mdb, 30, 16);
    put16(&mut mdb, 34, count - 2 * tree_blocks);
    mdb[36..41].copy_from_slice(b"\x04Test");
    put32(&mut mdb, 74, tree_blocks * block);
    put32(&mut mdb, 78, tree_blocks * block);
    for (i, max_key, at) in [(0, 7, 130), (1, 37, 146)] {
        let size = tree_blocks * block;
        put32(&mut mdb, at, size);
        put16(&mut mdb, at + 4, i * tree_blocks);
        put16(&mut mdb, at + 6, tree_blocks);
        let tree = &mut b[start * 512 + i * size..][..size];
        tree.fill(0);
        tree[8] = 1;
        put16(tree, 10, 3);
        put16(tree, 32, node);
        put16(tree, 34, max_key);
        put32(tree, 36, size / node);
        put32(tree, 40, size / node - 1);
        for (slot, at) in [(2, 14), (4, 120), (6, 248), (8, node - 8)] {
            put16(tree, node - slot, at);
        }
        tree[248] = 0x80;
        if i == 1 {
            put16(tree, 14, 1);
            for (at, n) in [(16, 1), (20, 2), (24, 1), (28, 1), (40, size / node - 2)] {
                put32(tree, at, n);
            }
            tree[248] = 0xc0;
            let leaf = &mut tree[node..2 * node];
            leaf[8] = 255;
            leaf[9] = 1;
            put16(leaf, 10, 2);
            leaf[14..26].copy_from_slice(b"\x0a\0\0\0\0\x01\x04Test\0");
            leaf[26] = 1;
            put32(leaf, 26 + 6, 2);
            leaf[96..104].copy_from_slice(&[6, 0, 0, 0, 0, 2, 0, 0]);
            leaf[104] = 3;
            put32(leaf, 104 + 10, 1);
            leaf[104 + 14..104 + 19].copy_from_slice(b"\x04Test");
            for (slot, at) in [(2, 14), (4, 96), (6, 150)] {
                put16(leaf, node - slot, at);
            }
        }
    }
    for i in 0..2 * tree_blocks {
        b[1536 + i / 8] |= 0x80 >> (i % 8);
    }
    b[1024..1024 + 162].copy_from_slice(&mdb);
    b[map..map + 162].copy_from_slice(&mdb);
    b
}

fn gunzip(gzip: &[u8]) -> Vec<u8> {
    let mut data = Vec::new();
    flate2::read::GzDecoder::new(gzip)
        .read_to_end(&mut data)
        .unwrap();
    data
}
// Made with machfs, which counts one file too few in the root.
fn classic() -> Vec<u8> {
    gunzip(include_bytes!("../testdata/mac-edit/classic.img.gz"))
}
// Made with hfsutils: files and free space lie in pieces of three blocks.
fn fragmented() -> Vec<u8> {
    gunzip(include_bytes!("../testdata/mac-edit/fragmented.img.gz"))
}
fn volumes() -> Vec<Vec<u8>> {
    vec![
        classic(),
        fragmented(),
        format(1600, 512, 12),
        format(300, 3584, 1),
    ]
}

fn edit(image: &[u8]) -> EditTransaction {
    Loader::from_bytes(image.to_vec(), "a.img").edit().unwrap()
}
fn commit(image: &[u8], change: impl FnOnce(&mut EditTransaction)) -> Vec<u8> {
    let mut tx = edit(image);
    change(&mut tx);
    let out = tx.commit_bytes().unwrap();
    assert_eq!(out.len(), image.len());
    out
}
fn read_all(image: &[u8], name: &str) -> BTreeMap<String, Vec<u8>> {
    let mut found = BTreeMap::new();
    let prefix = format!("{name}/");
    let report = Loader::from_bytes(image.to_vec(), name)
        .with_max_depth(1)
        .visit_with_report(EntryType::All, |entry| {
            let path = entry.path.strip_prefix(&prefix).unwrap();
            found.insert(path.to_owned(), entry.data.to_vec());
            Ok(VisitAction::Handled)
        })
        .unwrap();
    assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
    found
}
// Sound to the reader above and to this crate, with exactly these forks.
fn check(image: &[u8], expected: &BTreeMap<String, Vec<u8>>) -> Stored {
    let stored = Raw::new(image).audit();
    let read = read_all(image, "a.img");
    let tx = edit(image);
    for (path, data) in &stored.forks {
        let wanted = expected.get(path).map_or(&[][..], |data| data);
        assert!(data == wanted, "{path}");
        assert!(tx.read(path).unwrap() == wanted, "{path}");
        if !path.ends_with(RSRC) || !data.is_empty() {
            assert!(read[path] == *data, "{path}");
        }
    }
    for path in expected.keys().chain(read.keys()) {
        assert!(stored.forks.contains_key(path), "{path}");
    }
    stored
}
fn pattern(len: usize, seed: usize) -> Vec<u8> {
    (0..len).map(|i| (i / 5 + i * seed + seed) as u8).collect()
}
fn kind<T>(result: unretro::Result<T>) -> EditErrorKind {
    match result {
        Err(Error::Edit(err)) => err.kind,
        Err(err) => panic!("{err}"),
        Ok(_) => panic!("expected an error"),
    }
}
fn no_space(result: unretro::Result<Vec<u8>>, reason: &str) {
    match result {
        Err(Error::Io(err)) => {
            assert_eq!(err.kind(), std::io::ErrorKind::StorageFull);
            assert!(err.to_string().contains(reason), "{err}");
        }
        Err(err) => panic!("{err}"),
        Ok(_) => panic!("expected an error"),
    }
}

#[test]
fn forks_take_any_length() {
    for image in volumes() {
        let mut files = read_all(&image, "a.img");
        let base = commit(&image, |tx| {
            tx.add("one", pattern(5000, 1)).unwrap();
            tx.add("two", b"").unwrap();
        });
        files.insert("one".to_owned(), pattern(5000, 1));
        files.insert("two".to_owned(), Vec::new());
        let before = check(&base, &files);
        for sizes in [[5001, 700], [5120, 3], [40_000, 9000], [1, 512], [0, 0]] {
            let mut files = files.clone();
            let mut tx = edit(&base);
            for (path, len) in ["one", "two/..namedfork/rsrc"].into_iter().zip(sizes) {
                let data = pattern(len, len + 1);
                if path.ends_with(RSRC) {
                    tx.add(path, data.clone()).unwrap();
                } else {
                    tx.replace(path, data.clone()).unwrap();
                }
                assert_eq!(tx.read(path).unwrap(), data);
                files.insert(path.to_owned(), data);
            }
            let out = tx.commit_bytes().unwrap();
            let after = check(&out, &files);
            // Only what tells the forks changes, not the dates.
            for (path, record) in &before.records {
                assert_eq!(record[..26], after.records[path][..26]);
                assert_eq!(record[44..74], after.records[path][44..74]);
            }
            assert_eq!(&base[1030..1034], &out[1030..1034]);
        }
    }
}

#[test]
fn an_edit_of_the_same_size_changes_only_the_fork() {
    let image = fragmented();
    let stored = Raw::new(&image).audit_stale();
    for path in ["Folder/Both", "Folder/Both/..namedfork/rsrc"] {
        let extents = &stored.extents[path];
        assert_eq!(extents.len() > 3, path.ends_with(RSRC), "{extents:?}");
        let data: Vec<_> = stored.forks[path].iter().map(|b| !b).collect();
        let out = commit(&image, |tx| tx.replace(path, data.clone()).unwrap());
        let mut expected = image.clone();
        let raw = Raw::new(&image);
        let mut rest = &data[..];
        for &(first, len) in extents {
            let part = rest.len().min(len * raw.block);
            let at = raw.start + first * raw.block;
            expected[at..at + part].copy_from_slice(&rest[..part]);
            rest = &rest[part..];
        }
        assert!(out == expected);
    }
}
impl Raw<'_> {
    // Other software updates the alternate master directory block only when
    // it has to.
    fn audit_stale(&self) -> Stored {
        let mut b = self.b.to_vec();
        let end = b.len() - 1024;
        b.copy_within(1024..1024 + 162, end);
        Raw::new(&b).audit()
    }
}

#[test]
fn fragmented_forks_grow_and_shrink() {
    let image = fragmented();
    let mut files = read_all(&image, "a.img");
    // More pieces than one record of the extents overflow file takes.
    let both = "Folder/Both";
    let grown = pattern(14_000 + 20_000, 3);
    let out = commit(&image, |tx| tx.replace(both, grown.clone()).unwrap());
    files.insert(both.to_owned(), grown);
    let stored = check(&out, &files);
    assert!(stored.extents[both].len() > 9);
    for len in [9000, 1500, 0] {
        let data = pattern(len, 9);
        let path = format!("{both}{RSRC}");
        let again = commit(&out, |tx| {
            tx.replace(&path, data.clone()).unwrap();
            tx.replace(both, pattern(len / 2, 1)).unwrap();
        });
        let mut files = files.clone();
        files.insert(path, data);
        files.insert(both.to_owned(), pattern(len / 2, 1));
        check(&again, &files);
    }
}

#[test]
fn a_tree_without_room_grows() {
    // The extents overflow file of this volume is a single node.
    let image = classic();
    let mut files = read_all(&image, "a.img");
    let mut out = commit(&image, |tx| {
        for i in 0..300 {
            tx.add(&format!("f{i:03}"), pattern(1500, i)).unwrap();
        }
    });
    out = commit(&out, |tx| {
        for i in (0..300).step_by(2) {
            tx.delete(&format!("f{i:03}")).unwrap();
        }
    });
    let free = u16_at(&out, 1024 + 34) * 512;
    let fill = pattern(free - 70 * 1536, 5);
    out = commit(&out, |tx| tx.add("fill", fill.clone()).unwrap());
    // Now the free space is in pieces, and so are the catalog's new blocks.
    let large = pattern(60 * 1024, 8);
    out = commit(&out, |tx| {
        tx.add("large", large.clone()).unwrap();
        for i in 0..100 {
            tx.add(&format!("folder/empty {i:03}"), b"").unwrap();
        }
    });
    for i in (1..300).step_by(2) {
        files.insert(format!("f{i:03}"), pattern(1500, i));
    }
    for i in 0..100 {
        files.insert(format!("folder/empty {i:03}"), Vec::new());
    }
    files.insert("fill".to_owned(), fill);
    files.insert("large".to_owned(), large);
    let stored = check(&out, &files);
    assert!(stored.extents["large"].len() > 10);
    // And everything goes again.
    let out = commit(&out, |tx| {
        for path in files.keys() {
            if !path.ends_with(RSRC) {
                tx.delete(path).unwrap();
            }
        }
        tx.delete("folder").unwrap();
    });
    let stored = check(&out, &BTreeMap::new());
    assert_eq!(stored.depth, 1);
}

#[test]
fn added_files_and_folders_are_stored() {
    let attributes = FileAttributes::new()
        .with_type_creator(*b"TEXT", *b"ttxt")
        .with_finder_flags(0x4000)
        .with_modified(Timestamp::local(1_000_000_000))
        .with_created(Timestamp::local(900_000_000));
    for image in volumes() {
        let mut files = read_all(&image, "a.img");
        let change = |tx: &mut EditTransaction| {
            tx.add("New/Inner/Notes", b"text".as_slice()).unwrap();
            tx.add("new/inner/Notes/..namedfork/rsrc", pattern(3000, 1))
                .unwrap();
            tx.add_with("New/dated", pattern(5000, 2), &attributes)
                .unwrap();
            tx.add("zebra", b"").unwrap();
            tx.add("Äpfel", b"1").unwrap();
            tx.add_directory("New/Nothing").unwrap();
            tx.add_directory("Alone").unwrap();
            assert_eq!(tx.read("New/Inner/Notes").unwrap(), b"text");
            assert_eq!(
                kind(tx.add("NEW/INNER/notes", b"")),
                EditErrorKind::AlreadyExists
            );
            assert_eq!(kind(tx.add("äPFEL", b"")), EditErrorKind::AlreadyExists);
        };
        let out = commit(&image, change);
        // The clock has no influence.
        assert!(out == commit(&image, change));
        for (path, data) in [
            ("New/Inner/Notes", b"text".to_vec()),
            ("New/Inner/Notes/..namedfork/rsrc", pattern(3000, 1)),
            ("New/dated", pattern(5000, 2)),
            ("zebra", Vec::new()),
            ("Äpfel", b"1".to_vec()),
        ] {
            files.insert(path.to_owned(), data);
        }
        let stored = check(&out, &files);
        for folder in ["New", "New/Inner", "New/Nothing", "Alone"] {
            assert!(stored.folders.contains(folder), "{folder}");
        }
        assert_eq!(stored.records["New/Inner/Notes"][44..56], [0; 12]);
        let mut dated = None;
        Loader::from_bytes(out.clone(), "a.img")
            .visit(EntryType::All, |entry| {
                if entry.path == "a.img/New/dated" {
                    dated = entry.metadata.map(FileAttributes::from);
                }
                Ok(VisitAction::Handled)
            })
            .unwrap();
        assert_eq!(dated.unwrap(), attributes);
        // Attributes change along with a size, and on their own.
        let out = commit(&out, |tx| {
            tx.replace_with("New/Inner/Notes", b"longer text".as_slice(), &attributes)
                .unwrap();
            tx.set_attributes("zebra", &attributes).unwrap();
        });
        files.insert("New/Inner/Notes".to_owned(), b"longer text".to_vec());
        let stored = check(&out, &files);
        for path in ["New/Inner/Notes", "zebra"] {
            assert_eq!(&stored.records[path][4..12], b"TEXTttxt");
            assert_eq!(
                stored.records[path][44..52],
                stored.records["New/dated"][44..52]
            );
        }
    }
}

#[test]
fn files_and_folders_are_deleted() {
    let image = fragmented();
    let mut files = read_all(&image, "a.img");
    let mut tx = edit(&image);
    assert_eq!(kind(tx.delete("Folder")), EditErrorKind::Conflict);
    assert_eq!(kind(tx.delete("Folder/Café")), EditErrorKind::Conflict);
    tx.delete("Folder/Both/..namedfork/rsrc").unwrap();
    tx.delete("folder/CAFÉ/äpfel").unwrap();
    assert_eq!(kind(tx.read("Folder/Café/Äpfel")), EditErrorKind::NotFound);
    tx.delete("Folder/Café").unwrap();
    tx.delete("Empty").unwrap();
    tx.delete("Folder/file 001").unwrap();
    assert_eq!(kind(tx.add("Empty/new", b"")), EditErrorKind::Conflict);
    let out = tx.commit_bytes().unwrap();
    files.remove("Folder/Both/..namedfork/rsrc");
    files.retain(|path, _| {
        !path.starts_with("Folder/Café/") && !path.starts_with("Folder/file 001")
    });
    let stored = check(&out, &files);
    assert_eq!(stored.folders, BTreeSet::from(["Folder".to_owned()]));

    // One with a thread record for each file.
    let out = commit(&classic(), |tx| tx.delete("Readme").unwrap());
    let mut files = read_all(&classic(), "a.img");
    files.retain(|path, _| !path.starts_with("Readme"));
    check(&out, &files);
}

#[test]
fn a_full_volume_fails_at_commit() {
    for image in [format(1600, 512, 12), format(300, 3584, 1)] {
        let free = u16_at(&image, 1024 + 34) * u32_at(&image, 1024 + 20);
        let mut tx = edit(&image);
        tx.add("fits", vec![1; free]).unwrap();
        let out = tx.commit_bytes().unwrap();
        assert_eq!(u16_at(&out, 1024 + 34), 0);
        assert_eq!(Raw::new(&out).audit().forks["fits"].len(), free);
        let mut tx = edit(&image);
        tx.add("large", vec![1; free + 1]).unwrap();
        no_space(tx.commit_bytes(), "full");
        // Space that an edit frees can be used in the same one.
        let mut tx = edit(&out);
        tx.replace("fits", b"").unwrap();
        tx.add("other", vec![2; free]).unwrap();
        Raw::new(&tx.commit_bytes().unwrap()).audit();
        // No block is left for the catalog.
        let mut tx = edit(&out);
        for i in 0..200 {
            tx.add(&format!("empty {i}"), b"").unwrap();
        }
        no_space(tx.commit_bytes(), "full");
        // More than any volume holds.
        let mut tx = edit(&image);
        tx.add("huge", vec![0; 300 << 20]).unwrap();
        no_space(tx.commit_bytes(), "full");
    }
}

#[test]
fn names_that_the_volume_cannot_store_are_refused() {
    let mut tx = edit(&fragmented());
    let longest = "n".repeat(31);
    for name in [
        &"n".repeat(32),
        "a:b",
        "日本",
        "tab\t",
        "Folder/..namedfork/data",
        "x/..namedfork",
        "",
        "a//b",
        "../a",
    ] {
        assert_eq!(
            kind(tx.add(name, b"")),
            EditErrorKind::InvalidPath,
            "{name}"
        );
        assert_eq!(
            kind(tx.add(&format!("{name}/file"), b"")),
            EditErrorKind::InvalidPath
        );
    }
    assert_eq!(
        kind(tx.add_directory(&"n".repeat(32))),
        EditErrorKind::InvalidPath
    );
    let deep = "d/".repeat(128) + "file";
    assert_eq!(kind(tx.add(&deep, b"")), EditErrorKind::InvalidPath);
    for taken in ["FOLDER", "folder/BOTH", "Folder/CAFÉ", "fill"] {
        assert_eq!(
            kind(tx.add(taken, b"")),
            EditErrorKind::AlreadyExists,
            "{taken}"
        );
        assert_eq!(kind(tx.add_directory(taken)), EditErrorKind::AlreadyExists);
    }
    assert_eq!(kind(tx.add("fill/below", b"")), EditErrorKind::Conflict);
    let deep = "d/".repeat(127) + "file";
    tx.add(&longest, b"1").unwrap();
    tx.add("Folder/Cafe", b"2").unwrap();
    tx.add(&deep, b"3").unwrap();
    let stored = Raw::new(&tx.commit_bytes().unwrap()).audit();
    assert_eq!(stored.forks[&longest], b"1");
    assert_eq!(stored.forks["Folder/Cafe"], b"2");
    assert_eq!(stored.forks[&deep], b"3");
}

// Offset of a catalog record's data by the name in its key.
fn record(image: &[u8], name: &[u8]) -> usize {
    let mut key = vec![name.len() as u8];
    key.extend(name);
    let at = image[1536..]
        .windows(key.len())
        .position(|w| w == key)
        .unwrap()
        + 1536;
    let key_start = at - 6;
    let len = usize::from(image[key_start]) + 1;
    key_start + len.next_multiple_of(2)
}

#[test]
fn locked_and_startup_items_stay() {
    let mut image = fragmented();
    let file = record(&image, b"file 001");
    image[file + 2] |= 1;
    let folder = record(&image, b"Empty");
    let id = u32_at(&image, folder + 6);
    put32(&mut image, 1024 + 92, id);
    let mut tx = edit(&image);
    for path in [
        "Folder/file 001",
        "Folder/file 001/..namedfork/rsrc",
        "Empty",
    ] {
        assert_eq!(kind(tx.delete(path)), EditErrorKind::UnsupportedMember);
    }
    assert_eq!(
        kind(tx.replace("Folder/file 001", b"")),
        EditErrorKind::UnsupportedMember
    );
    tx.add("Empty/System", b"new").unwrap();
    let out = tx.commit_bytes().unwrap();
    assert_eq!(Raw::new(&out).audit().forks["Empty/System"], b"new");
}

#[test]
fn an_inconsistent_volume_only_takes_edits_of_the_same_size() {
    let image = fragmented();
    let raw = Raw::new(&image);
    let catalog = raw.start + u16_at(raw.mdb, 150) * raw.block;
    let map = u16_at(raw.mdb, 14) * 512;
    let last = image.len() - 1024;
    type Damage<'a> = &'a dyn Fn(&mut Vec<u8>);
    let damages: [(&str, Damage<'_>); 12] = [
        ("free block count", &|b| b[1024 + 35] ^= 1),
        ("free block count", &|b| b[map + 199] ^= 0x40),
        ("counts its files", &|b| b[1024 + 87] ^= 1),
        ("counts its files", &|b| put32(b, 1024 + 30, 100)),
        ("alternate", &|b| b[last + 19] ^= 1),
        ("counts its items", &|b| {
            let at = record(b, b"Empty");
            b[at + 5] = 1;
        }),
        ("thread", &|b| {
            // Unused parts of the tree hold older copies.
            let thread = b"\x03\0\0\0\0\0\0\0\0\0\0\0\0\x02\x05Empty";
            while let Some(at) = b.windows(20).position(|w| w == thread) {
                b[at + 15] = b'e';
            }
        }),
        ("catalog is damaged", &|b| {
            // A key that sorts elsewhere.
            let at = b.windows(9).position(|w| w == b"\x08file 003").unwrap();
            b[at + 1] = b'z';
        }),
        ("catalog is damaged", &|b| b[catalog + 43] ^= 1),
        // Keys of the index would be cut to this length.
        ("catalog is damaged", &|b| b[catalog + 35] = 7),
        // More free nodes than nodes.
        ("catalog is damaged", &|b| {
            put32(b, catalog + 40, 0xffff_ffff)
        }),
        ("does not fill", &|b| {
            let size = u32_at(b, 1024 + 130);
            put32(b, 1024 + 130, size - 512);
            let header = raw.start + u16_at(b, 1024 + 134) * raw.block;
            for at in [header + 36, header + 40] {
                let nodes = u32_at(b, at);
                put32(b, at, nodes - 1);
            }
        }),
    ];
    for (reason, damage) in damages {
        let mut bad = image.clone();
        damage(&mut bad);
        let mut tx = edit(&bad);
        let size = tx.read("fill").unwrap().len();
        let refused = [
            tx.replace("fill", b"short"),
            tx.add("new", b""),
            tx.add_directory("new"),
            tx.delete("fill"),
            tx.delete("Empty"),
            tx.add("fill/..namedfork/rsrc", b"x"),
        ];
        for result in refused {
            let err = result.expect_err(reason).to_string();
            assert!(err.contains(reason), "{reason}: {err}");
        }
        tx.replace("fill", vec![0x5a; size]).unwrap();
        let out = tx.commit_bytes().unwrap();
        let changed = bad.iter().zip(&out).filter(|(a, b)| a != b);
        assert!(changed.clone().count() > 0 && changed.clone().all(|(_, b)| *b == 0x5a));
    }
    // An unclean volume takes no edit at all.
    let mut bad = image;
    bad[1024 + 10] &= !1;
    assert!(Loader::from_bytes(bad, "a.img").edit().is_err());
}

#[test]
fn files_with_unusual_names_are_kept() {
    let mut image = fragmented();
    let at = image.windows(5).position(|w| w == b"\x04fill").unwrap();
    image[at + 3] = b'/';
    let mut files = read_all(&image, "a.img");
    let size = files["fi_l"].len();
    let mut tx = edit(&image);
    for result in [tx.replace("fi_l", vec![0; size]), tx.delete("fi_l")] {
        assert_eq!(kind(result), EditErrorKind::UnsupportedMember);
    }
    tx.add("new", b"1").unwrap();
    let out = tx.commit_bytes().unwrap();
    files.insert("new".to_owned(), b"1".to_vec());
    assert_eq!(read_all(&out, "a.img"), files);
    assert!(Raw::new(&out).audit().records.contains_key("fi/l"));
}

#[test]
fn a_tree_grows_by_less_than_a_clump_where_that_would_break_it_up() {
    // The extents overflow file can have three pieces.
    let mut image = format(400, 512, 2);
    let end = image.len() - 1024;
    for i in (5..400).step_by(2) {
        image[1536 + i / 8] |= 0x80 >> (i % 8);
    }
    for at in [1024, end] {
        put16(&mut image, at + 34, 198);
        put32(&mut image, at + 74, 8 * 512);
        put32(&mut image, at + 78, 8 * 512);
    }
    let data = pattern(100 * 512, 3);
    let out = commit(&image, |tx| tx.add("pieces", data.clone()).unwrap());
    assert_eq!(read_all(&out, "a.img")["pieces"], data);
    assert_eq!(u32_at(&out, 1024 + 130), 4 * 512);
    assert_eq!(u16_at(&out, 1024 + 34), 198 - 100 - 2);
}

#[test]
fn a_tree_grows_where_nodes_do_not_end_with_a_block() {
    // Nodes of 2048 bytes in blocks of 1536, with room in runs of two blocks.
    let mut image = format_nodes(18, 1536, 4, 2048);
    let end = image.len() - 1024;
    let free = [9, 10, 12, 13, 15];
    for i in (0..18).filter(|i| !free.contains(i)) {
        image[1536 + i / 8] |= 0x80 >> (i % 8);
    }
    for at in [1024, end] {
        put16(&mut image, at + 34, free.len());
        put32(&mut image, at + 74, 1536);
        put32(&mut image, at + 78, 1536);
    }
    let add = |count| {
        let mut tx = edit(&image);
        for i in 0..count {
            tx.add(&format!("file {i:02}"), b"").unwrap();
        }
        tx.commit_bytes()
    };
    let mut grown = BTreeSet::new();
    for count in 1..40 {
        let Ok(out) = add(count) else { continue };
        grown.insert(4 - u16_at(&out, 1024 + 34).saturating_sub(1));
        let tx = edit(&out);
        for i in 0..count {
            assert_eq!(tx.read(&format!("file {i:02}")).unwrap(), b"");
        }
    }
    assert_eq!(grown, BTreeSet::from([0, 2, 4]));
    no_space(add(200), "full");
}

#[test]
fn a_tree_grows_over_set_map_bits_behind_its_last_node() {
    let volume = format(1600, 512, 12);
    let map = (u16_at(&volume, 1024 + 28) + 12) * 512 + 248;
    let names: Vec<_> = (0..250)
        .map(|i| format!("a rather long name {i:03}"))
        .collect();
    for end in [4, 256] {
        let mut image = volume.clone();
        image[map + 1] |= 0x0f;
        image[map + 2..map + end].fill(0xff);
        for part in [&names[..60], &names[60..]] {
            image = commit(&image, |tx| {
                for name in part {
                    tx.add(name, b"").unwrap();
                }
            });
        }
        // The audit wants no bits behind the last node.
        let total = u32_at(&image, map - 248 + 36);
        assert!(total > 32);
        for i in total..2048 {
            let bit = 0x80 >> (i % 8);
            assert_eq!(image[map + i / 8] & bit != 0, i < end * 8);
            image[map + i / 8] &= !bit;
        }
        let files = names.iter().map(|name| (name.clone(), Vec::new()));
        check(&image, &files.collect());
    }
}

#[test]
fn bad_blocks_and_lost_blocks_stay_in_place() {
    // Blocks that nothing owns but the bitmap marks.
    let mut image = format(400, 512, 4);
    for i in [100, 101, 200] {
        image[1536 + i / 8] |= 0x80 >> (i % 8);
        let block = 2048 + i * 512;
        image[block..block + 512].fill(0xbd);
    }
    let end = image.len() - 1024;
    for at in [1024, end] {
        let free = u16_at(&image, at + 34);
        put16(&mut image, at + 34, free - 3);
    }
    let out = commit(&image, |tx| {
        tx.add("large", vec![1; 380 * 512]).unwrap();
    });
    for i in [100, 101, 200] {
        assert_eq!(out[2048 + i * 512..][..512], [0xbd; 512]);
        assert_ne!(out[1536 + i / 8] & (0x80 >> (i % 8)), 0);
    }
    assert_eq!(read_all(&out, "a.img")["large"], vec![1; 380 * 512]);
}

#[test]
fn volumes_in_other_archives_are_edited() {
    let volume = fragmented();
    let mut disk = vec![0; 1024 * 1024];
    disk[..4].copy_from_slice(b"ER\x02\0");
    put32(&mut disk, 4, 2048);
    for (i, (kind, start, len)) in [
        (&b"Apple_partition_map"[..], 1, 63),
        (b"Apple_HFS", 64, volume.len() / 512),
    ]
    .into_iter()
    .enumerate()
    {
        let entry = &mut disk[512 * (i + 1)..][..512];
        entry[..2].copy_from_slice(b"PM");
        put32(entry, 4, 2);
        put32(entry, 8, start);
        put32(entry, 12, len);
        put32(entry, 84, len);
        entry[48..48 + kind.len()].copy_from_slice(kind);
    }
    disk[64 * 512..][..volume.len()].copy_from_slice(&volume);
    let mut inner = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    inner.write_all(b"inner text").unwrap();
    let inner = inner.finish().unwrap();
    let mut outers = vec![(disk, "disk.img", "p1.img")];
    if cfg!(feature = "common") {
        let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        gzip.write_all(&volume).unwrap();
        outers.push((gzip.finish().unwrap(), "disk.img.gz", "disk.img"));
    }
    for (outer, name, member) in outers {
        let mut tx = Loader::from_bytes(outer, name).edit().unwrap();
        let mut disk = tx.container(member).unwrap();
        disk.add("In/note.gz", inner.clone()).unwrap();
        disk.delete("fill").unwrap();
        disk.replace("Folder/Both", pattern(99_999, 4)).unwrap();
        let bytes = tx.commit_bytes().unwrap();
        let tx = Loader::from_bytes(bytes, name).edit().unwrap();
        let volume = tx.read(member).unwrap();
        let stored = Raw::new(&volume).audit();
        assert_eq!(stored.forks["Folder/Both"], pattern(99_999, 4));
        assert!(!stored.forks.contains_key("fill"));
        // A file in the volume that changes its size with its contents.
        #[cfg(feature = "common")]
        {
            let mut tx = tx;
            let mut disk = tx.container(member).unwrap();
            let mut note = disk.container("In/note.gz").unwrap();
            note.replace("note", pattern(30_000, 77)).unwrap();
            let bytes = tx.commit_bytes().unwrap();
            let mut tx = Loader::from_bytes(bytes, name).edit().unwrap();
            let volume = tx.read(member).unwrap();
            Raw::new(&volume).audit();
            let mut disk = tx.container(member).unwrap();
            let note = disk.container("In/note.gz").unwrap();
            assert_eq!(note.read("note").unwrap(), pattern(30_000, 77));
        }
    }
}

fn change_wrapped(tx: &mut EditTransaction) {
    tx.add("In/new", pattern(4000, 6)).unwrap();
    tx.add("In/new/..namedfork/rsrc", pattern(300, 7)).unwrap();
    tx.delete("Empty").unwrap();
    tx.replace_with(
        "Folder/Both",
        pattern(20_000, 5),
        &FileAttributes::new().with_type_creator(*b"abcd", *b"efgh"),
    )
    .unwrap();
}

#[test]
fn volumes_in_disk_images_are_edited() {
    let expected = commit(&fragmented(), change_wrapped);
    Raw::new(&expected).audit();
    let udif = gunzip(include_bytes!(
        "../testdata/mac-edit/fragmented-udco.dmg.gz"
    ));
    let mut tx = Loader::from_bytes(udif, "a.dmg").edit().unwrap();
    change_wrapped(&mut tx);
    assert_eq!(tx.read("In/new").unwrap(), pattern(4000, 6));
    let out = tx.commit_bytes().unwrap();
    assert_eq!(read_all(&out, "a.dmg"), read_all(&expected, "a.img"));
    // Its checksums are verified here.
    let mut tx = Loader::from_bytes(out, "a.dmg").edit().unwrap();
    tx.delete("In/new").unwrap();
    tx.delete("In").unwrap();
    tx.commit_bytes().unwrap();

    let sum = |data: &[u8]| {
        data.chunks(2).fold(0u32, |sum, w| {
            sum.wrapping_add(u16_at(w, 0) as u32).rotate_right(1)
        })
    };
    let volume = fragmented();
    let tags = pattern(1600 * 12, 3);
    for (tags, checked) in [(&tags[..], true), (&[], true), (&tags, false)] {
        let mut image = vec![0; 84];
        image[..5].copy_from_slice(b"\x04Disk");
        put32(&mut image, 0x40, volume.len());
        put32(&mut image, 0x44, tags.len());
        if checked {
            image[0x48..0x4c].copy_from_slice(&sum(&volume).to_be_bytes());
            image[0x4c..0x50].copy_from_slice(&[1, 2, 3, 4]);
        }
        image[0x50..0x54].copy_from_slice(&[1, 0x22, 1, 0]);
        image.extend(&volume);
        image.extend(tags);
        let mut tx = Loader::from_bytes(image.clone(), "a.image").edit().unwrap();
        change_wrapped(&mut tx);
        let out = tx.commit_bytes().unwrap();
        let mut wanted = image.clone();
        wanted[84..84 + volume.len()].copy_from_slice(&expected);
        if checked {
            wanted[0x48..0x4c].copy_from_slice(&sum(&expected).to_be_bytes());
        }
        assert!(out == wanted);
        if checked {
            image[0x4b] ^= 1;
            assert!(Loader::from_bytes(image, "a.image").edit().is_err());
        }
    }
}

#[test]
fn new_items_count_towards_the_limits() {
    let image = format(1600, 512, 12);
    let limits = |change: &dyn Fn(&mut EditLimits)| {
        let mut limits = EditLimits::default();
        change(&mut limits);
        Loader::from_bytes(image.clone(), "a.img").edit_with_limits(limits)
    };
    // The two records of the root, two files and three folders on the way.
    for (max, fits) in [(7, true), (6, false)] {
        let mut tx = limits(&|l| l.max_members = max).unwrap();
        tx.add("a/b/c/one", b"1").unwrap();
        tx.add("a/b/c/two", b"2").unwrap();
        if fits {
            tx.commit_bytes().unwrap();
        } else {
            assert_eq!(kind(tx.commit_bytes()), EditErrorKind::ResourceLimit);
        }
    }
    let mut tx = limits(&|l| l.max_retained_bytes = 1000).unwrap();
    assert_eq!(
        kind(tx.add("a", vec![0; 1001])),
        EditErrorKind::ResourceLimit
    );
    let mut tx = limits(&|l| l.max_output_bytes = image.len() as u64 - 1).unwrap();
    tx.add("a", b"1").unwrap();
    assert_eq!(kind(tx.commit_bytes()), EditErrorKind::ResourceLimit);
    let long = "n".repeat(30);
    let mut tx = limits(&|l| l.max_name_bytes = 100).unwrap();
    tx.add(&format!("{long}/a"), b"").unwrap();
    assert_eq!(
        kind(tx.add(&format!("{long}/{long}b"), b"")),
        EditErrorKind::ResourceLimit
    );
    // A fragmented fork is copied when read.
    let limited = {
        let mut limits = EditLimits::default();
        limits.max_retained_bytes = 5000;
        Loader::from_bytes(fragmented(), "a.img").edit_with_limits(limits)
    };
    assert_eq!(
        kind(limited.unwrap().read("Folder/Both/..namedfork/rsrc")),
        EditErrorKind::ResourceLimit
    );
}

#[test]
fn thousands_of_files_come_and_go() {
    // Clumps of the catalog let its node map outgrow the header node.
    let image = format(60_000, 512, 64);
    let name = |i: usize| format!("folder {:02}/file number {i:05}", i * 7 % 40);
    let count = 9000;
    let out = commit(&image, |tx| {
        for i in 0..count {
            tx.add(&name(i), i.to_string().into_bytes()).unwrap();
        }
    });
    let mut files: BTreeMap<_, _> = (0..count)
        .map(|i| (name(i), i.to_string().into_bytes()))
        .collect();
    let stored = Raw::new(&out).audit();
    assert!(stored.depth > 3);
    assert!(
        stored
            .forks
            .iter()
            .all(|(path, data)| files.get(path).map_or(data.is_empty(), |d| d == data))
    );
    let catalog = Raw::new(&out);
    let catalog = catalog.start + u16_at(catalog.mdb, 150) * 512;
    assert_ne!(u32_at(&out, catalog), 0, "a map node");
    let out = commit(&out, |tx| {
        for i in (0..count).filter(|i| i % 10 != 0) {
            tx.delete(&name(i)).unwrap();
        }
        for i in 0..500 {
            tx.add(&format!("folder 03/more {i}"), b"x").unwrap();
        }
    });
    files.retain(|_, data| data.ends_with(b"0"));
    for i in 0..500 {
        files.insert(format!("folder 03/more {i}"), b"x".to_vec());
    }
    let stored = check(&out, &files);
    assert!(stored.depth <= 4);
    let out = commit(&out, |tx| {
        for path in files.keys() {
            tx.delete(path).unwrap();
        }
        for i in 0..40 {
            tx.delete(&format!("folder {i:02}")).unwrap();
        }
    });
    assert_eq!(check(&out, &BTreeMap::new()).depth, 1);
}

#[test]
fn random_edits_match_a_model() {
    let mut state = 0x2545_f491_4f6c_dd1d_u64;
    let mut next = |n: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 33) as usize % n
    };
    for (round, base) in [
        format(1600, 512, 2),
        format(700, 1024, 1),
        classic(),
        fragmented(),
    ]
    .into_iter()
    .cycle()
    .take(24)
    .enumerate()
    {
        let mut image = base;
        let mut files = read_all(&image, "a.img");
        let mut folders: BTreeSet<String> = edit_folders(&image);
        for step in 0..12 {
            let mut tx = edit(&image);
            let mut wanted = files.clone();
            let mut new_folders = folders.clone();
            let paths: Vec<_> = files
                .keys()
                .filter(|p| !p.ends_with(RSRC))
                .cloned()
                .collect();
            for path in &paths {
                let fork = format!("{path}{RSRC}");
                match next(10) {
                    0 | 1 => {
                        tx.delete(path).unwrap();
                        wanted.remove(path);
                        wanted.remove(&fork);
                    }
                    2 | 3 => {
                        let len = next(6000);
                        let data = pattern(len, next(200));
                        tx.replace(path, data.clone()).unwrap();
                        wanted.insert(path.clone(), data);
                    }
                    4 => {
                        let data = pattern(next(4000), next(200));
                        tx.replace(&fork, data.clone()).unwrap();
                        wanted.insert(fork, data);
                    }
                    _ => {}
                }
            }
            for i in 0..next(60) {
                let dir = ["", "a/", "a/deep/er/", "Folder/", "z/"][next(5)];
                let path = format!(
                    "{dir}{} {round}.{step}.{i}",
                    ["x", "Quite a long", "M"][next(3)]
                );
                let data = pattern(next(5) * next(1500), i);
                tx.add(&path, data.clone()).unwrap();
                if next(4) == 0 {
                    let fork = pattern(next(3000), i);
                    tx.add(&format!("{path}{RSRC}"), fork.clone()).unwrap();
                    wanted.insert(format!("{path}{RSRC}"), fork);
                }
                wanted.insert(path.clone(), data);
                for (at, _) in path.match_indices('/') {
                    new_folders.insert(path[..at].to_owned());
                }
            }
            match tx.commit_bytes() {
                Ok(out) => {
                    let stored = check(&out, &wanted);
                    assert_eq!(stored.folders, new_folders);
                    (image, files, folders) = (out, wanted, new_folders);
                }
                Err(Error::Io(err)) if err.kind() == std::io::ErrorKind::StorageFull => {
                    image = commit(&image, |tx| {
                        for path in paths.iter().step_by(2) {
                            tx.delete(path).unwrap();
                        }
                    });
                    for path in paths.iter().step_by(2) {
                        files.remove(path);
                        files.remove(&format!("{path}{RSRC}"));
                    }
                    check(&image, &files);
                }
                Err(err) => panic!("{err}"),
            }
        }
    }
}
fn edit_folders(image: &[u8]) -> BTreeSet<String> {
    let out = commit(image, |tx| tx.add("new", b"").unwrap());
    Raw::new(&out).audit().folders
}
