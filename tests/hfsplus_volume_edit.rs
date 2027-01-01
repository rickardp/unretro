//! Files, folders and forks edited in HFS Plus and HFSX volumes.
#![cfg(all(feature = "edit", feature = "macintosh"))]

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use unretro::{
    EditErrorKind, EditLimits, EditTransaction, EntryType, Error, FileAttributes, Loader,
    Timestamp, VisitAction,
};

const RSRC: &str = "/..namedfork/rsrc";
const HEADER: usize = 1024;

fn u16_at(b: &[u8], at: usize) -> usize {
    usize::from(u16::from_be_bytes([b[at], b[at + 1]]))
}
fn u32_at(b: &[u8], at: usize) -> usize {
    u32::from_be_bytes(b[at..at + 4].try_into().unwrap()) as usize
}
fn u64_at(b: &[u8], at: usize) -> usize {
    u64::from_be_bytes(b[at..at + 8].try_into().unwrap()) as usize
}
fn put16(b: &mut [u8], at: usize, n: usize) {
    b[at..at + 2].copy_from_slice(&u16::try_from(n).unwrap().to_be_bytes());
}
fn put32(b: &mut [u8], at: usize, n: usize) {
    b[at..at + 4].copy_from_slice(&u32::try_from(n).unwrap().to_be_bytes());
}

type Extents = Vec<(usize, usize)>;
type Row = (Vec<u8>, Vec<u8>);

// A reader of its own, so that the layout is not checked with the code under
// test. It knows the case of ASCII letters only.
struct Raw<'a> {
    b: &'a [u8],
    header: &'a [u8],
    block: usize,
    count: usize,
    owned: BTreeSet<usize>,
    overflow: BTreeMap<(usize, u8), Vec<(usize, Extents)>>,
    exact: bool,
}
#[derive(Default)]
struct Stored {
    forks: BTreeMap<String, Vec<u8>>,
    records: BTreeMap<String, Vec<u8>>,
    folders: BTreeMap<String, Vec<u8>>,
    extents: BTreeMap<String, Extents>,
    // Owner and name of each attribute.
    attributes: Vec<(usize, String)>,
    depth: usize,
}
fn extents(b: &[u8]) -> Extents {
    let all: Extents = b
        .chunks_exact(8)
        .take(8)
        .map(|e| (u32_at(e, 0), u32_at(e, 4)))
        .collect();
    let used = all.iter().take_while(|e| e.1 != 0).count();
    assert!(all[used..].iter().all(|e| *e == (0, 0)));
    all[..used].to_vec()
}
fn utf16(b: &[u8]) -> String {
    let units = b.chunks_exact(2).map(|w| u16_at(w, 0) as u16);
    char::decode_utf16(units).map(|c| c.unwrap()).collect()
}
// The leaf records and depth of a tree without any flaw.
fn tree(file: &[u8], order: impl Fn(&[u8]) -> Vec<u8>) -> (Vec<Row>, usize) {
    let size = u16_at(file, 32);
    let node = |i: usize| &file[i * size..(i + 1) * size];
    let rows = |i: usize| -> Vec<Row> {
        let n = node(i);
        let count = u16_at(n, 10);
        let at = |i: usize| u16_at(n, size - 2 - 2 * i);
        assert_eq!(at(0), 14);
        assert!(at(count) <= size - 2 - 2 * count);
        let row = |i: usize| {
            let row = &n[at(i)..at(i + 1)];
            let end = u16_at(row, 0) + 2;
            assert!(end - 2 <= u16_at(file, 34));
            (
                row[2..end].to_vec(),
                row[end.next_multiple_of(2)..].to_vec(),
            )
        };
        (0..count).map(row).collect()
    };
    let total = u32_at(file, 36);
    assert_eq!((file[8], u16_at(file, 10)), (1, 3));
    assert_eq!(total * size, file.len());
    let mut map = file[u16_at(file, size - 6)..u16_at(file, size - 8)].to_vec();
    let mut known = BTreeSet::from([0]);
    let mut next = u32_at(file, 0);
    while next != 0 {
        assert!(known.insert(next));
        let n = node(next);
        assert_eq!((n[8], n[9], u16_at(n, 10)), (2, 0, 1));
        assert_eq!(u16_at(n, size - 4) - 14, size - 20);
        map.extend(&n[14..u16_at(n, size - 4)]);
        next = u32_at(n, 0);
    }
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
                    assert_eq!(key, rows(child)[0].0);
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
    for i in 0..map.len() * 8 {
        let used = map[i / 8] & (0x80 >> (i % 8)) != 0;
        assert_eq!(used, known.contains(&i), "node {i}");
    }
    // Systems expect unused nodes without contents.
    for i in (0..total).filter(|i| !known.contains(i)) {
        assert!(node(i).iter().all(|&b| b == 0), "node {i}");
    }
    assert_eq!(u32_at(file, 40), total - known.len());
    let all: Vec<Row> = level.into_iter().flat_map(rows).collect();
    assert_eq!(u32_at(file, 20), all.len());
    let keys: Vec<_> = all.iter().map(|(key, _)| order(key)).collect();
    assert!(keys.windows(2).all(|w| w[0] < w[1]), "keys out of order");
    (all, depth)
}
impl<'a> Raw<'a> {
    fn new(b: &'a [u8]) -> Self {
        let header = &b[HEADER..HEADER + 512];
        assert!(matches!(&header[..4], b"H+\0\x04" | b"HX\0\x05"));
        let block = u32_at(header, 40);
        Self {
            b,
            header,
            block,
            count: u32_at(header, 44),
            owned: BTreeSet::new(),
            overflow: BTreeMap::new(),
            exact: b[u32_at(header, 288) * block + 51] == 0xbc,
        }
    }
    fn own(&mut self, extents: &[(usize, usize)]) {
        for &(first, len) in extents {
            for block in first..first + len {
                assert!(block < self.count && self.owned.insert(block), "{block}");
            }
        }
    }
    // The extents and contents of a fork.
    fn load(&mut self, id: usize, kind: u8, fork: &[u8]) -> (Extents, Vec<u8>) {
        let mut all = extents(&fork[16..80]);
        for (first, more) in self.overflow.remove(&(id, kind)).unwrap_or_default() {
            assert_eq!(all.len() % 8, 0);
            assert_eq!(all.iter().map(|e| e.1).sum::<usize>(), first);
            all.extend(more);
        }
        assert_eq!(all.iter().map(|e| e.1).sum::<usize>(), u32_at(fork, 12));
        self.own(&all);
        let data = all
            .iter()
            .flat_map(|&(first, len)| &self.b[first * self.block..(first + len) * self.block]);
        let data: Vec<u8> = data.copied().take(u64_at(fork, 0)).collect();
        assert_eq!(data.len(), u64_at(fork, 0));
        (all, data)
    }
    fn order(&self, key: &[u8]) -> Vec<u8> {
        let mut order = key[..4].to_vec();
        for unit in key[6..].chunks(2) {
            order.extend(match (self.exact, unit) {
                (false, &[0, 0]) => [0xff, 0xff],
                (false, &[0, c]) => [0, c.to_ascii_lowercase()],
                (_, unit) => [unit[0], unit[1]],
            });
        }
        order
    }
    fn audit(mut self) -> Stored {
        let header = self.header;
        let (_, file) = self.load(3, 0, &header[192..272]);
        let order = |key: &[u8]| [&key[2..6], &key[..1], &key[6..]].concat();
        for (key, data) in tree(&file, order).0 {
            assert_eq!((key.len(), data.len()), (10, 64));
            let fork = (u32_at(&key, 2), key[0]);
            let record = (u32_at(&key, 6), extents(&data));
            assert!(!record.1.is_empty());
            self.overflow.entry(fork).or_default().push(record);
        }
        let (_, map) = self.load(6, 0, &header[112..192]);
        self.load(7, 0, &header[432..512]);
        let mut stored = Stored::default();
        let (_, file) = self.load(8, 0, &header[352..432]);
        if !file.is_empty() {
            let order = |key: &[u8]| [&key[2..6], &key[12..], &key[6..10]].concat();
            for (key, data) in tree(&file, order).0 {
                let name = utf16(&key[12..]);
                stored.attributes.push((u32_at(&key, 2), name));
                match u32_at(&data, 0) {
                    0x10 => {}
                    0x20 => self.own(&extents(&data[24..])),
                    _ => self.own(&extents(&data[8..])),
                }
            }
        }
        let (_, file) = self.load(4, 0, &header[272..352]);
        let (rows, depth) = tree(&file, |key| self.order(key));
        stored.depth = depth;
        let mut folders = BTreeMap::new();
        let mut threads = BTreeMap::new();
        let mut held = BTreeMap::<usize, [usize; 2]>::new();
        let mut files = Vec::new();
        let mut ids = BTreeSet::new();
        for (key, data) in rows {
            let parent = u32_at(&key, 0);
            let name = key[6..].to_vec();
            assert_eq!(name.len(), 2 * u16_at(&key, 4));
            let kind = u16_at(&data, 0);
            if kind < 3 {
                assert_eq!(data.len(), if kind == 1 { 88 } else { 248 });
                assert!(ids.insert(u32_at(&data, 8)));
                let held = held.entry(parent).or_default();
                held[0] += 1;
                held[1] += 2 - kind;
            }
            match kind {
                1 => {
                    folders.insert(u32_at(&data, 8), (parent, name, data));
                }
                2 => files.push((parent, name, data)),
                kind => {
                    let name = data[10..].to_vec();
                    assert_eq!(name.len(), 2 * u16_at(&data, 8));
                    threads.insert(parent, (kind, u32_at(&data, 4), name));
                }
            }
        }
        let path = |mut parent: usize, name: &[u8]| {
            let mut path = utf16(name);
            while parent != 2 {
                let (above, name, _) = &folders[&parent];
                path = format!("{}/{path}", utf16(name));
                parent = *above;
            }
            path
        };
        for (id, (parent, name, data)) in &folders {
            assert_eq!(threads.remove(id), Some((3, *parent, name.clone())));
            let held = held.get(id).copied().unwrap_or_default();
            assert_eq!(u32_at(data, 4), held[0]);
            if data[3] & 0x10 != 0 {
                assert_eq!(u32_at(data, 84), held[1]);
            }
            if *id != 2 {
                stored.folders.insert(path(*parent, name), data.clone());
            }
        }
        assert_eq!(folders.len() - 1, u32_at(header, 36));
        assert_eq!(files.len(), u32_at(header, 32));
        assert!(*ids.last().unwrap() < u32_at(header, 64));
        for (parent, name, data) in files {
            let id = u32_at(&data, 8);
            assert_eq!(threads.remove(&id), Some((4, parent, name.clone())));
            let path = path(parent, &name);
            for (suffix, at, kind) in [("", 88, 0), (RSRC, 168, 255)] {
                let (all, fork) = self.load(id, kind, &data[at..at + 80]);
                stored.forks.insert(format!("{path}{suffix}"), fork);
                stored.extents.insert(format!("{path}{suffix}"), all);
            }
            stored.records.insert(path, data);
        }
        for (_, bad) in self.overflow.remove(&(5, 0)).unwrap_or_default() {
            self.own(&bad);
        }
        assert!(threads.is_empty() && self.overflow.is_empty());
        let ends = [
            (0, 1536usize.div_ceil(self.block)),
            (
                self.count - 1024usize.div_ceil(self.block),
                1024usize.div_ceil(self.block),
            ),
        ];
        self.own(&ends);
        for i in 0..map.len() * 8 {
            let used = map[i / 8] & (0x80 >> (i % 8)) != 0;
            assert_eq!(used, self.owned.contains(&i), "block {i}");
        }
        assert_eq!(u32_at(header, 48), self.count - self.owned.len());
        stored
    }
}

#[derive(Clone, Copy)]
struct Shape {
    count: usize,
    block: usize,
    // Of the catalog; the others have 4096 bytes.
    node: usize,
    exact: bool,
    // Extended attributes, a startup file and bad blocks.
    extras: bool,
}
const SMALL: Shape = Shape {
    count: 1600,
    block: 512,
    node: 4096,
    exact: false,
    extras: false,
};

fn key(parent: usize, name: &str) -> Vec<u8> {
    let name: Vec<_> = name.encode_utf16().flat_map(u16::to_be_bytes).collect();
    let mut key = (parent as u32).to_be_bytes().to_vec();
    key.extend((name.len() as u16 / 2).to_be_bytes());
    key.extend(name);
    key
}
// A tree with one leaf, or none.
fn new_tree(len: usize, node: usize, max: usize, attributes: u8, rows: &[Row]) -> Vec<u8> {
    let mut tree = vec![0; len];
    tree[8] = 1;
    put16(&mut tree, 10, 3);
    put16(&mut tree, 32, node);
    put16(&mut tree, 34, max);
    let used = 1 + usize::from(!rows.is_empty());
    put32(&mut tree, 36, len / node);
    put32(&mut tree, 40, len / node - used);
    tree[55] = attributes;
    for (i, at) in [14, 120, 248, node - 8].into_iter().enumerate() {
        put16(&mut tree, node - 2 - 2 * i, at);
    }
    tree[248] = if used == 2 { 0xc0 } else { 0x80 };
    if used == 2 {
        put16(&mut tree, 14, 1);
        for (at, n) in [(16, 1), (20, rows.len()), (24, 1), (28, 1)] {
            put32(&mut tree, at, n);
        }
        let leaf = &mut tree[node..2 * node];
        leaf[8] = 255;
        leaf[9] = 1;
        put16(leaf, 10, rows.len());
        let mut at = 14;
        for (i, (key, data)) in rows.iter().enumerate() {
            put16(leaf, node - 2 - 2 * i, at);
            put16(leaf, at, key.len());
            leaf[at + 2..at + 2 + key.len()].copy_from_slice(key);
            at += 2 + key.len();
            leaf[at..at + data.len()].copy_from_slice(data);
            at += data.len();
        }
        put16(leaf, node - 2 - 2 * rows.len(), at);
    }
    tree
}
fn thread(parent: usize, name: &str) -> Vec<u8> {
    [&[0, 3, 0, 0], &key(parent, name)[..]].concat()
}

// An empty volume.
fn format(shape: Shape) -> Vec<u8> {
    let Shape { count, block, .. } = shape;
    let mut b = vec![0xaa; count * block];
    let mut header = vec![0; 512];
    header[..4].copy_from_slice(if shape.exact {
        b"HX\0\x05"
    } else {
        b"H+\0\x04"
    });
    put32(&mut header, 4, if shape.extras { 0x300 } else { 0x100 });
    header[8..12].copy_from_slice(b"test");
    put32(&mut header, 40, block);
    put32(&mut header, 44, count);
    put32(&mut header, 64, 16);
    let mut root = vec![0; 88];
    root[1] = 1;
    root[3] = if shape.exact { 0x10 } else { 0 };
    put32(&mut root, 8, 2);
    let rows = [(key(1, "Test"), root), (key(2, ""), thread(1, "Test"))];
    let unit = 8192usize.next_multiple_of(block).max(2 * shape.node);
    let mut catalog = new_tree(unit, shape.node, 516, 6, &rows);
    catalog[51] = if shape.exact { 0xbc } else { 0xcf };
    let bad = |start: usize| {
        let mut data = vec![0; 64];
        put32(&mut data, 0, start);
        put32(&mut data, 4, 1);
        (vec![0, 0, 0, 0, 0, 5, 0, 0, 0, 0], data)
    };
    let bad_block = count / 2;
    let overflow = if shape.extras {
        vec![bad(bad_block)]
    } else {
        vec![]
    };
    let mut files = vec![
        (112, vec![0; count.div_ceil(8).next_multiple_of(block)]),
        (192, new_tree(unit, 4096, 10, 2, &overflow)),
        (272, catalog),
    ];
    if shape.extras {
        files.push((352, new_tree(unit, 4096, 266, 6, &[])));
        files.push((432, b"start".repeat(block)));
    }
    let mut used: BTreeSet<usize> = (0..1536usize.div_ceil(block)).collect();
    used.extend(count - 1024usize.div_ceil(block)..count);
    let mut next = 1536usize.div_ceil(block);
    for (at, data) in &files {
        let blocks = data.len().div_ceil(block);
        b[next * block..next * block + data.len()].copy_from_slice(data);
        put32(&mut header, at + 4, data.len());
        put32(&mut header, at + 8, unit);
        put32(&mut header, at + 12, blocks);
        put32(&mut header, at + 16, next);
        put32(&mut header, at + 20, blocks);
        used.extend(next..next + blocks);
        next += blocks;
    }
    if shape.extras {
        used.insert(bad_block);
    }
    put32(&mut header, 48, count - used.len());
    let map = u32_at(&header, 128) * block;
    for i in used {
        b[map + i / 8] |= 0x80 >> (i % 8);
    }
    let end = b.len() - HEADER;
    b[..HEADER].fill(0);
    b[HEADER..HEADER + 512].copy_from_slice(&header);
    b[end..].fill(0);
    b[end..end + 512].copy_from_slice(&header);
    b
}

fn gunzip(gzip: &[u8]) -> Vec<u8> {
    let mut data = Vec::new();
    flate2::read::GzDecoder::new(gzip)
        .read_to_end(&mut data)
        .unwrap();
    data
}
// All made by macOS, see testdata/hfsplus/README.md. The catalog of `plain` has
// two levels, and one of its files 38 extents.
fn plain() -> Vec<u8> {
    gunzip(include_bytes!("../testdata/hfsplus/plain.img.gz"))
}
const APM: &[u8] = include_bytes!("../testdata/hfsplus/apm.img.gz");
fn partition(disk: &[u8]) -> Vec<u8> {
    (1..=u32_at(disk, 516))
        .map(|i| &disk[512 * i..][..512])
        .find(|entry| entry[48..].starts_with(b"Apple_HFS"))
        .map(|entry| disk[512 * u32_at(entry, 8)..][..512 * u32_at(entry, 12)].to_vec())
        .unwrap()
}
fn journaled() -> Vec<u8> {
    partition(&gunzip(APM))
}
fn case_sensitive() -> Vec<u8> {
    partition(&gunzip(include_bytes!("../testdata/hfsplus/hfsx.img.gz")))
}
fn volumes() -> Vec<Vec<u8>> {
    vec![
        plain(),
        journaled(),
        case_sensitive(),
        format(SMALL),
        format(Shape {
            count: 300,
            block: 4096,
            exact: true,
            extras: true,
            ..SMALL
        }),
        format(Shape {
            count: 900,
            block: 1024,
            node: 8192,
            extras: true,
            ..SMALL
        }),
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
// Sound to the reader above, and with exactly these forks for this crate.
fn check(image: &[u8], expected: &BTreeMap<String, Vec<u8>>) -> Stored {
    let stored = Raw::new(image).audit();
    let mut read = read_all(image, "a.img");
    for (path, data) in expected {
        let found = read.remove(path);
        if !path.ends_with(RSRC) || !data.is_empty() {
            assert!(found.is_some_and(|found| found == *data), "{path}");
        }
        if let Some(found) = stored.forks.get(path) {
            // The reader follows hard links.
            assert!(found == data || &stored.records[owner(path)][48..52] == b"hlnk");
        }
    }
    assert!(read.is_empty(), "{:?}", read.keys());
    stored
}
fn owner(path: &str) -> &str {
    path.strip_suffix(RSRC).unwrap_or(path)
}
fn pattern(len: usize, seed: usize) -> Vec<u8> {
    (0..len).map(|i| (i / 5 + i * seed + seed) as u8).collect()
}
#[track_caller]
fn kind<T>(result: unretro::Result<T>) -> EditErrorKind {
    match result {
        Err(Error::Edit(err)) => err.kind,
        Err(err) => panic!("{err}"),
        Ok(_) => panic!("expected an error"),
    }
}
#[track_caller]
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
        Raw::new(&image).audit();
        let base = commit(&image, |tx| {
            tx.add("one", pattern(5000, 1)).unwrap();
            tx.add("two", b"").unwrap();
        });
        files.insert("one".to_owned(), pattern(5000, 1));
        files.insert("two".to_owned(), Vec::new());
        let before = check(&base, &files);
        for sizes in [[5001, 700], [8192, 3], [90_000, 9000], [1, 4096], [0, 0]] {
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
                assert_eq!(record[..88], after.records[path][..88]);
            }
            assert_eq!(
                &base[HEADER + 16..HEADER + 40],
                &out[HEADER + 16..HEADER + 40]
            );
            assert_eq!(out[HEADER..HEADER + 512], out[out.len() - HEADER..][..512]);
        }
    }
}

#[test]
fn an_edit_of_the_same_size_changes_only_the_fork() {
    let image = plain();
    let stored = Raw::new(&image).audit();
    for path in ["Fragmented/big.bin", "Fragmented/fork.bin/..namedfork/rsrc"] {
        let extents = &stored.extents[path];
        assert!(extents.len() > 8);
        let data: Vec<_> = stored.forks[path].iter().map(|b| !b).collect();
        let out = commit(&image, |tx| tx.replace(path, data.clone()).unwrap());
        let mut expected = image.clone();
        for (part, &(first, _)) in data.chunks(4096).zip(
            &extents
                .iter()
                .flat_map(|&(first, len)| (first..first + len).map(|block| (block, 1)))
                .collect::<Vec<_>>(),
        ) {
            expected[first * 4096..][..part.len()].copy_from_slice(part);
        }
        assert!(out == expected);
    }
}

#[test]
fn fragmented_forks_grow_and_shrink() {
    let image = plain();
    let mut files = read_all(&image, "a.img");
    let big = "Fragmented/big.bin";
    let fork = "Fragmented/fork.bin/..namedfork/rsrc";
    // Pieces of one block are all that is left after this.
    let out = commit(&image, |tx| {
        for i in (0..420).step_by(2) {
            let path = format!("Many/tiny {i:03}.txt");
            tx.delete(&path).unwrap();
            files.remove(&path);
        }
        tx.replace(fork, pattern(900_000, 3)).unwrap();
    });
    files.insert(fork.to_owned(), pattern(900_000, 3));
    let free = u32_at(&out, HEADER + 48);
    let grown = pattern(151_675 + (free - 1) * 4096, 7);
    let out = commit(&out, |tx| tx.replace(big, grown.clone()).unwrap());
    files.insert(big.to_owned(), grown);
    let stored = check(&out, &files);
    assert!(
        stored.extents[big].len() > 90,
        "{}",
        stored.extents[big].len()
    );
    for len in [600_000, 100_000, 8192 * 4, 1, 0] {
        let mut files = files.clone();
        let again = commit(&out, |tx| {
            for (path, len) in [(big, len), (fork, len / 3)] {
                tx.replace(path, pattern(len, 5)).unwrap();
                files.insert(path.to_owned(), pattern(len, 5));
            }
        });
        check(&again, &files);
    }
}

#[test]
fn added_files_and_folders_are_stored() {
    let attributes = FileAttributes::new()
        .with_type_creator(*b"TEXT", *b"ttxt")
        .with_finder_flags(0x4000)
        .with_modified(Timestamp::utc(1_000_000_000))
        .with_created(Timestamp::utc(900_000_000));
    for image in volumes() {
        let exact = Raw::new(&image).exact;
        let mut files = read_all(&image, "a.img");
        let change = |tx: &mut EditTransaction| {
            tx.add("New/Inner/Notes", b"text".as_slice()).unwrap();
            tx.add("New/Inner/Notes/..namedfork/rsrc", pattern(3000, 1))
                .unwrap();
            tx.add_with("New/dated", pattern(5000, 2), &attributes)
                .unwrap();
            tx.add("Äpfel 🎉", b"1").unwrap();
            tx.add_directory("New/Nothing").unwrap();
            tx.add_directory("Alone").unwrap();
            assert_eq!(tx.read("New/Inner/Notes").unwrap(), b"text");
            // The other spelling is the same name.
            assert_eq!(
                kind(tx.add("A\u{308}pfel 🎉", b"")),
                EditErrorKind::AlreadyExists
            );
            if exact {
                tx.add("NEW/inner/Notes", b"other").unwrap();
            } else {
                assert_eq!(
                    kind(tx.add("NEW/INNER/no\u{200d}tes", b"")),
                    EditErrorKind::AlreadyExists
                );
                assert_eq!(kind(tx.add("äPFEL 🎉", b"")), EditErrorKind::AlreadyExists);
            }
        };
        let out = commit(&image, change);
        // The clock has no influence.
        assert!(out == commit(&image, change));
        for (path, data) in [
            ("New/Inner/Notes", b"text".to_vec()),
            ("New/Inner/Notes/..namedfork/rsrc", pattern(3000, 1)),
            ("New/dated", pattern(5000, 2)),
            ("A\u{308}pfel 🎉", b"1".to_vec()),
        ] {
            files.insert(path.to_owned(), data);
        }
        if exact {
            files.insert("NEW/inner/Notes".to_owned(), b"other".to_vec());
        }
        let stored = check(&out, &files);
        for folder in ["New", "New/Inner", "New/Nothing", "Alone"] {
            assert_eq!(stored.folders[folder][3], if exact { 0x10 } else { 0 });
        }
        let new = &stored.records["New/Inner/Notes"];
        assert_eq!((new[3], &new[12..88]), (2, &[0; 76][..]));
        // The other names of the volume keep their records.
        for (path, record) in Raw::new(&image).audit().records {
            assert_eq!(stored.records[&path], record);
        }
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
        let out = commit(&out, |tx| {
            tx.replace_with("New/Inner/Notes", b"longer text".as_slice(), &attributes)
                .unwrap();
            tx.set_attributes("äpfel 🎉".replace('ä', "Ä").as_str(), &attributes)
                .unwrap();
        });
        files.insert("New/Inner/Notes".to_owned(), b"longer text".to_vec());
        let stored = check(&out, &files);
        for path in ["New/Inner/Notes", "A\u{308}pfel 🎉"] {
            assert_eq!(&stored.records[path][48..56], b"TEXTttxt");
            let dates = 12..20;
            assert_eq!(
                stored.records[path][dates.clone()],
                stored.records["New/dated"][dates]
            );
        }
        let link = FileAttributes::new().with_type_creator(*b"hlnk", *b"hfs+");
        assert_eq!(
            kind(edit(&out).add_with("link", b"", &link)),
            EditErrorKind::UnsupportedMetadata
        );
    }
}

#[test]
fn deleting_takes_extended_attributes_along() {
    // Every file and folder here has one.
    for image in [plain(), journaled(), case_sensitive()] {
        let mut files = read_all(&image, "a.img");
        let before = Raw::new(&image).audit();
        let id = |record: &[u8]| u32_at(record, 8);
        let has = |stored: &Stored, id| stored.attributes.iter().any(|(owner, _)| *owner == id);
        let gone = [
            id(&before.records["Read Me.txt"]),
            id(&before.records["Docs/Notes/Deep/nested.txt"]),
            id(&before.folders["Docs/Notes/Deep"]),
            id(&before.folders["Empty Folder"]),
        ];
        assert!(gone.iter().all(|&id| has(&before, id)));
        let mut tx = edit(&image);
        assert_eq!(kind(tx.delete("Docs")), EditErrorKind::Conflict);
        tx.delete("Read Me.txt").unwrap();
        tx.delete("Docs/Notes/Deep/nested.txt").unwrap();
        tx.delete("Docs/Notes/Deep").unwrap();
        tx.delete("Empty Folder").unwrap();
        // One that stays keeps its attributes with other contents.
        tx.replace("Docs/readme.txt", pattern(9000, 1)).unwrap();
        let out = tx.commit_bytes().unwrap();
        files.remove("Read Me.txt");
        files.remove("Docs/Notes/Deep/nested.txt");
        files.insert("Docs/readme.txt".to_owned(), pattern(9000, 1));
        let after = check(&out, &files);
        assert_eq!(after.attributes.len(), before.attributes.len() - gone.len());
        assert!(gone.iter().all(|&id| !has(&after, id)));
        assert!(has(&after, id(&before.records["Docs/readme.txt"])));
        assert!(!after.folders.contains_key("Docs/Notes/Deep"));
    }
}

// Fills the attributes file of a volume without other attributes.
fn with_attributes(mut image: Vec<u8>, rows: &[Row]) -> Vec<u8> {
    let header = HEADER + 352;
    let at = u32_at(&image, header + 16) * u32_at(&image, HEADER + 40);
    let len = u64_at(&image, header);
    let node = u16_at(&image, at + 32);
    image[at..at + len].copy_from_slice(&new_tree(len, node, 266, 6, rows));
    image
}
fn attribute(id: usize, name: &str, start: usize, data: Vec<u8>) -> Row {
    let name = key(0, name);
    let mut key = vec![0; 10];
    put32(&mut key, 2, id);
    put32(&mut key, 6, start);
    key.extend(&name[4..]);
    (key, data)
}
fn inline(value: &[u8]) -> Vec<u8> {
    let mut data = vec![0; 16];
    data[3] = 0x10;
    put32(&mut data, 12, value.len());
    data.extend(value);
    data.resize(data.len().next_multiple_of(2), 0);
    data
}

fn write_node(tree: &mut [u8], id: usize, height: u8, links: [usize; 2], rows: &[Row]) {
    let node = &mut tree[id * 4096..(id + 1) * 4096];
    put32(node, 0, links[0]);
    put32(node, 4, links[1]);
    node[8] = if height == 1 { 255 } else { 0 };
    node[9] = height;
    put16(node, 10, rows.len());
    let mut at = 14;
    for (i, (key, data)) in rows.iter().enumerate() {
        put16(node, 4094 - 2 * i, at);
        put16(node, at, key.len());
        node[at + 2..at + 2 + key.len()].copy_from_slice(key);
        at += 2 + key.len();
        node[at..at + data.len()].copy_from_slice(data);
        at += data.len();
    }
    put16(node, 4094 - 2 * rows.len(), at);
}

#[test]
fn an_attributes_file_in_many_pieces_grows() {
    // A tree without a free node, whose index is almost full, in as many
    // pieces as the volume header describes.
    let donor = |i: usize| format!("x{i}");
    let image = commit(
        &format(Shape {
            count: 300,
            block: 4096,
            ..SMALL
        }),
        |tx| {
            for i in 0..16 {
                tx.add(&format!("f{i:02}"), b"text").unwrap();
            }
            for i in 0..8 {
                let blocks = if i == 0 { 3 } else { 2 };
                tx.add(&donor(i), vec![0; blocks * 4096]).unwrap();
                tx.add(&format!("between {i}"), b"text").unwrap();
            }
        },
    );
    let stored = Raw::new(&image).audit();
    let mut image = commit(&image, |tx| {
        (0..8).for_each(|i| tx.delete(&donor(i)).unwrap());
    });
    let long = "n".repeat(127);
    let row = |i: usize, name: &str, len: usize| {
        let id = u32_at(&stored.records[&format!("f{i:02}")], 8);
        attribute(id, name, 0, inline(&vec![b'v'; len]))
    };
    let mut leaves: Vec<_> = (0..16).map(|i| vec![row(i, &long, 2600)]).collect();
    // Without its first record, this leaf starts with a longer key.
    leaves[5] = vec![row(5, "a", 10)];
    let next = leaves.remove(6);
    leaves[5].extend(next);
    let mut tree = new_tree(17 * 4096, 4096, 266, 6, &[]);
    for (i, rows) in leaves.iter().enumerate() {
        let after = if i + 1 < leaves.len() { i + 2 } else { 0 };
        write_node(&mut tree, i + 1, 1, [after, i], rows);
    }
    let index = leaves.iter().enumerate().map(|(i, rows)| {
        let child = (i as u32 + 1).to_be_bytes().to_vec();
        (rows[0].0.clone(), child)
    });
    write_node(&mut tree, 16, 2, [0, 0], &index.collect::<Vec<_>>());
    put16(&mut tree, 14, 2);
    for (at, n) in [(16, 16), (20, 16), (24, 1), (28, 15), (40, 0)] {
        put32(&mut tree, at, n);
    }
    tree[248..251].copy_from_slice(&[0xff, 0xff, 0x80]);
    let map = u32_at(&image, HEADER + 128) * 4096;
    let mut fork = vec![0; 80];
    put32(&mut fork, 4, tree.len());
    put32(&mut fork, 12, 17);
    let mut rest = &tree[..];
    for i in 0..8 {
        let (start, len) = stored.extents[&donor(i)][0];
        put32(&mut fork, 16 + 8 * i, start);
        put32(&mut fork, 20 + 8 * i, len);
        let (part, after) = rest.split_at(len * 4096);
        image[start * 4096..][..part.len()].copy_from_slice(part);
        rest = after;
        for block in start..start + len {
            image[map + block / 8] |= 0x80 >> (block % 8);
        }
    }
    assert!(rest.is_empty());
    let free = u32_at(&image, HEADER + 48) - 17;
    for at in [HEADER, image.len() - HEADER] {
        image[at + 352..at + 432].copy_from_slice(&fork);
        put32(&mut image, at + 48, free);
    }
    assert_eq!(Raw::new(&image).audit().attributes.len(), 16);

    let out = commit(&image, |tx| tx.delete("f05").unwrap());
    let after = Raw::new(&out).audit();
    assert_eq!(after.attributes.len(), 15);
    assert!(u32_at(&out, HEADER + 352 + 12) > 17);
    // And its records in the extents overflow file stay in step.
    let out = commit(&out, |tx| {
        for i in (0..16).filter(|&i| i != 5) {
            tx.delete(&format!("f{i:02}")).unwrap();
        }
    });
    assert!(Raw::new(&out).audit().attributes.is_empty());
}

#[test]
fn compressed_files_and_large_attributes() {
    let shape = Shape {
        count: 300,
        block: 4096,
        extras: true,
        ..SMALL
    };
    let mut image = commit(&format(shape), |tx| {
        tx.add("one", b"").unwrap();
        tx.add("two", pattern(10_000, 1)).unwrap();
        tx.add("two/..namedfork/rsrc", pattern(5000, 1)).unwrap();
        tx.add("space", vec![7; 3 * 4096]).unwrap();
    });
    let stored = Raw::new(&image).audit();
    let id = |path: &str| u32_at(&stored.records[path], 8);
    let (start, len) = stored.extents["space"][0];
    assert_eq!(len, 3);
    let fork = |kind: u8, extents: [(usize, usize); 2]| {
        let mut data = vec![0; if kind == 0x20 { 88 } else { 72 }];
        data[3] = kind;
        let at = if kind == 0x20 { 24 } else { 8 };
        for (i, (start, len)) in extents.into_iter().enumerate() {
            put32(&mut data, at + 8 * i, start);
            put32(&mut data, at + 8 * i + 4, len);
        }
        if kind == 0x20 {
            put32(&mut data, 12, 3 * 4096);
            put32(&mut data, 20, 3);
        }
        data
    };
    // Give the fork's blocks to attributes of the first file.
    let extent = [start.to_be_bytes()[4..].to_vec(), vec![0, 0, 0, 3]].concat();
    let record = image.windows(8).position(|w| w == extent).unwrap();
    image[record..record + 8].fill(0);
    image[record - 16..record].fill(0);
    let rows = [
        attribute(id("one"), "large", 0, fork(0x20, [(start, 1), (0, 0)])),
        attribute(id("one"), "large", 1, fork(0x30, [(start + 1, 2), (0, 0)])),
        attribute(id("two"), "com.apple.decmpfs", 0, inline(b"fpmc....")),
    ];
    let image = with_attributes(image, &rows);
    let before = Raw::new(&image).audit();
    assert_eq!(before.attributes.len(), 3);

    let mut tx = edit(&image);
    for path in ["two", "two/..namedfork/rsrc"] {
        assert_eq!(
            kind(tx.replace(path, b"new")),
            EditErrorKind::UnsupportedMember
        );
    }
    assert_eq!(
        kind(tx.delete("two/..namedfork/rsrc")),
        EditErrorKind::UnsupportedMember
    );
    tx.delete("one").unwrap();
    let out = tx.commit_bytes().unwrap();
    let after = Raw::new(&out).audit();
    assert_eq!(after.attributes.len(), 1);
    let free = |b: &[u8]| u32_at(b, HEADER + 48);
    assert_eq!(free(&out), free(&image) + 3);
    let out = commit(&out, |tx| tx.delete("two").unwrap());
    assert!(Raw::new(&out).audit().attributes.is_empty());

    // Of a kind that is not known.
    let mut unknown = rows;
    unknown[2].1[3] = 0x40;
    let mut tx = edit(&with_attributes(image, &unknown));
    assert_eq!(kind(tx.delete("one")), EditErrorKind::UnsupportedMember);
    assert_eq!(kind(tx.add("new", b"")), EditErrorKind::UnsupportedMember);
}

#[test]
fn links_and_the_journal_stay() {
    let mut tx = edit(&plain());
    for path in ["Links/hardlink.txt", "Links/symlink.txt"] {
        assert_eq!(kind(tx.delete(path)), EditErrorKind::UnsupportedMember);
        assert_eq!(
            kind(tx.replace(path, b"")),
            EditErrorKind::UnsupportedMember
        );
    }
    // The link holds nothing itself.
    let linked = &read_all(&plain(), "a.img")["Links/hardlink.txt"];
    assert!(!linked.is_empty());
    assert_eq!(
        kind(tx.read("Links/hardlink.txt")),
        EditErrorKind::UnsupportedMember
    );
    assert_eq!(kind(tx.delete("Links")), EditErrorKind::Conflict);
    // A name with a slash is kept, and its neighbours take edits.
    assert_eq!(
        kind(tx.delete("Names/Date 11_12_98.txt")),
        EditErrorKind::UnsupportedMember
    );

    let image = journaled();
    let mut tx = edit(&image);
    for path in [".journal", ".journal_info_block"] {
        assert_eq!(kind(tx.delete(path)), EditErrorKind::UnsupportedMember);
        assert_eq!(
            kind(tx.replace(path, b"")),
            EditErrorKind::UnsupportedMember
        );
    }
    tx.add("new", b"1").unwrap();
    let out = tx.commit_bytes().unwrap();
    let stored = Raw::new(&out).audit();
    assert_eq!(
        stored.forks[".journal"],
        Raw::new(&image).audit().forks[".journal"]
    );
    // Systems take the journal for current, and find it empty.
    assert_eq!(
        &out[HEADER + 4..HEADER + 16],
        &image[HEADER + 4..HEADER + 16]
    );

    let at = u64_at(&image, u32_at(&image, HEADER + 12) * 512 + 36);
    assert_eq!(&image[at..at + 4], b"xLNJ");
    for damage in [at, at + 9] {
        let mut image = image.clone();
        image[damage] ^= 2;
        let Err(err) = Loader::from_bytes(image, "a.img").edit() else {
            panic!("edited beside a journal");
        };
        assert!(err.to_string().contains("journal is not empty"), "{err}");
    }
}

#[test]
fn a_full_volume_fails_at_commit() {
    for image in [
        format(SMALL),
        format(Shape {
            count: 300,
            block: 4096,
            ..SMALL
        }),
    ] {
        let free = u32_at(&image, HEADER + 48) * u32_at(&image, HEADER + 40);
        let mut tx = edit(&image);
        tx.add("fits", vec![1; free]).unwrap();
        let out = tx.commit_bytes().unwrap();
        assert_eq!(u32_at(&out, HEADER + 48), 0);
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
    }
}

#[test]
fn nodes_of_the_catalog_stay_in_one_piece() {
    // A node takes eight blocks.
    for piece in [7, 8] {
        let mut files = BTreeMap::new();
        let out = commit(&format(SMALL), |tx| {
            for i in 0..100 {
                let len = if i % 2 == 0 { 512 * piece } else { 512 };
                tx.add(&format!("f{i:02}"), pattern(len, i)).unwrap();
                files.insert(format!("f{i:02}"), pattern(len, i));
            }
        });
        let free = u32_at(&out, HEADER + 48);
        let fill = pattern((free - 3) * 512, 2);
        let out = commit(&out, |tx| {
            tx.add("fill", fill.clone()).unwrap();
            for i in (0..100).step_by(2) {
                tx.delete(&format!("f{i:02}")).unwrap();
                files.remove(&format!("f{i:02}"));
            }
        });
        files.insert("fill".to_owned(), fill);
        assert!(u32_at(&out, HEADER + 48) > 300);
        let mut tx = edit(&out);
        for i in 0..400 {
            let path = format!("a long name for an empty file {i}");
            tx.add(&path, b"").unwrap();
            files.insert(path, Vec::new());
        }
        if piece == 7 {
            no_space(tx.commit_bytes(), "fragmented");
            continue;
        }
        // The catalog has more extents than the header holds.
        let out = tx.commit_bytes().unwrap();
        assert_ne!(u32_at(&out, HEADER + 272 + 16 + 60), 0);
        check(&out, &files);
        let out = commit(&out, |tx| {
            for i in 400..1000 {
                let path = format!("a long name for an empty file {i}");
                tx.add(&path, b"").unwrap();
                files.insert(path, Vec::new());
            }
            tx.delete("fill").unwrap();
            files.remove("fill");
        });
        check(&out, &files);
    }
}

#[test]
fn names_that_the_volume_cannot_store_are_refused() {
    for image in [plain(), case_sensitive()] {
        let mut tx = edit(&image);
        for name in [
            &"n".repeat(256),
            &"é".repeat(128),
            "a:b",
            "tab\t",
            // Musical symbols with parts.
            "\u{1d15e}",
            "Docs/..namedfork/data",
            "a//b",
            "../a",
        ] {
            assert_eq!(
                kind(tx.add(name, b"")),
                EditErrorKind::InvalidPath,
                "{name}"
            );
            assert_eq!(
                kind(tx.add_directory(name)),
                EditErrorKind::InvalidPath,
                "{name}"
            );
        }
        let long = |n: usize| format!("{}/", "é".repeat(100)).repeat(3) + &"n".repeat(n);
        // 1024 bytes, once in parts.
        assert_eq!(kind(tx.add(&long(122), b"")), EditErrorKind::InvalidPath);
        let deep = "d/".repeat(128) + "file";
        assert_eq!(kind(tx.add(&deep, b"")), EditErrorKind::InvalidPath);
        tx.add(&long(121), b"1").unwrap();
        for taken in ["Docs", "Read Me.txt"] {
            assert_eq!(kind(tx.add(taken, b"")), EditErrorKind::AlreadyExists);
        }
        assert_eq!(
            kind(tx.add("Read Me.txt/below", b"")),
            EditErrorKind::Conflict
        );
        let out = tx.commit_bytes().unwrap();
        let read = read_all(&out, "a.img");
        assert!(read.values().any(|data| data == b"1"));
        Raw::new(&out).audit();
    }
}

#[test]
fn locked_items_and_startup_folders_stay() {
    let mut image = commit(&format(SMALL), |tx| {
        tx.add("dir/file", b"1").unwrap();
        tx.add("System/x", b"2").unwrap();
        tx.add("locked", b"3").unwrap();
        tx.add("fixed", b"4").unwrap();
        tx.add("symlink", b"5").unwrap();
        tx.add("flags", b"6").unwrap();
        tx.add_directory("boot").unwrap();
    });
    let find = |image: &[u8], record: &[u8]| {
        image
            .windows(record.len())
            .position(|w| w == record)
            .unwrap()
    };
    let stored = Raw::new(&image).audit();
    let at = |image: &[u8], path: &str| match stored.records.get(path) {
        Some(record) => find(image, record),
        None => find(image, &stored.folders[path]),
    };
    let places = ["dir", "locked", "fixed", "symlink", "flags"].map(|path| at(&image, path));
    image[places[0] + 41] = 2;
    image[places[1] + 3] |= 1;
    image[places[2] + 40] = 2;
    put16(&mut image, places[3] + 42, 0o120_755);
    image[places[4] + 3] |= 0x40;
    let boot = u32_at(&stored.folders["boot"], 8);
    put32(&mut image, HEADER + 80, boot);
    let mut tx = edit(&image);
    for path in ["dir/file", "locked", "fixed", "symlink", "flags", "boot"] {
        assert_eq!(
            kind(tx.delete(path)),
            EditErrorKind::UnsupportedMember,
            "{path}"
        );
    }
    for path in ["locked", "fixed", "symlink", "flags"] {
        assert_eq!(
            kind(tx.replace(path, b"new")),
            EditErrorKind::UnsupportedMember
        );
    }
    assert_eq!(
        kind(tx.add("dir/new", b"")),
        EditErrorKind::UnsupportedMember
    );
    tx.replace("dir/file", b"longer").unwrap();
    tx.add("boot/new", b"").unwrap();
    Raw::new(&tx.commit_bytes().unwrap()).audit();
}

#[test]
fn an_inconsistent_volume_only_takes_edits_of_the_same_size() {
    let image = plain();
    let catalog = u32_at(&image, HEADER + 288) * 4096;
    let map = u32_at(&image, HEADER + 128) * 4096;
    let last = image.len() - HEADER;
    type Damage<'a> = &'a dyn Fn(&mut Vec<u8>);
    let find = |b: &[u8], name: &str, data: &[u8]| {
        let mut row = key(0, name)[4..].to_vec();
        row.extend(data);
        b.windows(row.len()).position(|w| w == row).unwrap() + row.len() - data.len()
    };
    let damages: [(&str, Damage<'_>); 13] = [
        ("free block count", &|b| b[HEADER + 51] ^= 1),
        ("free block count", &|b| b[map + 90] = 0xff),
        ("counts its files", &|b| b[HEADER + 35] ^= 1),
        ("counts its files", &|b| put32(b, HEADER + 64, 100)),
        ("alternate", &|b| b[last + 47] ^= 1),
        ("counts its items", &|b| {
            let at = find(b, "Empty Folder", &[0, 1]);
            b[at + 7] = 1;
        }),
        ("thread", &|b| {
            let name = "Empty Folder".encode_utf16().flat_map(u16::to_be_bytes);
            let name: Vec<_> = [0, 3, 0, 0, 0, 0, 0, 2, 0, 12]
                .into_iter()
                .chain(name)
                .collect();
            let at = b.windows(name.len()).position(|w| w == name).unwrap();
            b[at + 11] = b'e';
        }),
        ("catalog is damaged", &|b| {
            let at = find(b, "tiny 100.txt", &[0, 2]);
            b[at - 24 + 1] = b'z';
        }),
        ("catalog is damaged", &|b| b[catalog + 43] ^= 1),
        // More free nodes than nodes.
        ("catalog is damaged", &|b| {
            put32(b, catalog + 40, 0xffff_ffff)
        }),
        ("catalog is damaged", &|b| b[catalog + 55] = 2),
        ("does not allow", &|b| {
            // One character instead of two.
            let text: Vec<_> = "419.".encode_utf16().flat_map(u16::to_be_bytes).collect();
            for at in 0..b.len() - 10 {
                if b[at..].starts_with(&text) {
                    put16(b, at + 8, 0xe9);
                }
            }
        }),
        ("encrypts", &|b| b[HEADER + 4] |= 0x40),
    ];
    for (reason, damage) in damages {
        let mut bad = image.clone();
        damage(&mut bad);
        let mut tx = edit(&bad);
        let path = "Fragmented/fork.bin";
        let size = tx.read(path).unwrap().len();
        let refused = [
            tx.replace(path, b"short"),
            tx.add("new", b""),
            tx.add_directory("new"),
            tx.delete(path),
            tx.delete("Empty Folder"),
        ];
        for result in refused {
            let err = result.expect_err(reason).to_string();
            assert!(err.contains(reason), "{reason}: {err}");
        }
        tx.replace(path, vec![0x5a; size]).unwrap();
        let out = tx.commit_bytes().unwrap();
        let changed = bad.iter().zip(&out).filter(|(a, b)| a != b);
        assert!(changed.clone().count() > 0 && changed.clone().all(|(_, b)| *b == 0x5a));
    }
    // An unclean or locked volume takes no edit at all.
    for (at, bits) in [(HEADER + 6, 1), (HEADER + 6, 8), (HEADER + 6, 0x80)] {
        let mut bad = image.clone();
        bad[at] ^= bits;
        assert!(Loader::from_bytes(bad, "a.img").edit().is_err());
    }
}

#[test]
fn extents_beyond_all_numbers_are_refused() {
    let mut image = format(Shape {
        extras: true,
        ..SMALL
    });
    // The bad blocks' record becomes one of the catalog, whose extents then
    // have more blocks together than 32 bits count.
    let leaf = u32_at(&image, HEADER + 192 + 16) * 512 + 4096;
    assert_eq!(image[leaf + 14 + 7], 5);
    image[leaf + 14 + 7] = 4;
    for i in 0..8 {
        let start = u32_at(&image, HEADER + 272 + 16);
        put32(&mut image, HEADER + 272 + 16 + 8 * i, start);
        put32(&mut image, HEADER + 272 + 20 + 8 * i, 0xffff_ffff);
    }
    assert!(Loader::from_bytes(image, "a.img").edit().is_err());
}

#[test]
fn names_of_ignored_characters_only_are_refused() {
    let name = "\u{200d}\u{feff}";
    let mut tx = edit(&plain());
    for path in [
        name.to_owned(),
        format!("{name}/file"),
        format!("Docs/{name}"),
    ] {
        assert_eq!(kind(tx.add(&path, b"")), EditErrorKind::InvalidPath);
        assert_eq!(kind(tx.add_directory(&path)), EditErrorKind::InvalidPath);
    }
    // They are names like others where the case matters.
    let image = case_sensitive();
    let mut files = read_all(&image, "a.img");
    let out = commit(&image, |tx| tx.add(name, b"1").unwrap());
    files.insert(name.to_owned(), b"1".to_vec());
    check(&out, &files);
}

// An HFS volume that holds another one in blocks marked as bad (TN1150).
fn wrapped(volume: &[u8]) -> (Vec<u8>, usize) {
    let block = 4096;
    let start = 8 * 512;
    let count = volume.len() / block + 10;
    let mut b = vec![0xcc; start + count * block + 1024];
    let mut mdb = vec![0; 162];
    mdb[..2].copy_from_slice(b"BD");
    // Locked, and unmounted.
    put16(&mut mdb, 10, 0x8300);
    put16(&mut mdb, 14, 3);
    put16(&mut mdb, 18, count);
    put32(&mut mdb, 20, block);
    put16(&mut mdb, 28, 8);
    mdb[124..126].copy_from_slice(b"H+");
    put16(&mut mdb, 126, 10);
    put16(&mut mdb, 128, volume.len() / block);
    let end = b.len() - 1024;
    for at in [1024, end] {
        b[at..at + 162].copy_from_slice(&mdb);
    }
    let at = start + 10 * block;
    b[at..at + volume.len()].copy_from_slice(volume);
    (b, at)
}
// A disk image with one table and compressed runs.
fn udif(volume: &[u8]) -> Vec<u8> {
    let crc = |data: &[u8]| {
        let mut crc = flate2::Crc::new();
        crc.update(data);
        crc.sum().to_be_bytes()
    };
    let mut data = Vec::new();
    let mut table = vec![0; 204];
    let run = |table: &mut Vec<u8>, kind: u32, numbers: [usize; 4]| {
        table.extend(kind.to_be_bytes());
        table.extend([0; 4]);
        for n in numbers {
            table.extend((n as u64).to_be_bytes());
        }
    };
    for (i, part) in volume.chunks(1 << 18).enumerate() {
        let start = data.len();
        let mut encoder = flate2::write::ZlibEncoder::new(&mut data, flate2::Compression::new(6));
        std::io::Write::write_all(&mut encoder, part).unwrap();
        encoder.finish().unwrap();
        let len = data.len() - start;
        run(
            &mut table,
            0x8000_0005,
            [i << 9, part.len() / 512, start, len],
        );
    }
    let sectors = volume.len() / 512;
    run(&mut table, 0xffff_ffff, [sectors, 0, data.len(), 0]);
    table[..4].copy_from_slice(b"mish");
    let runs = (table.len() - 204) / 40;
    for (at, n) in [(4, 1), (20, sectors), (64, 2), (68, 32), (200, runs)] {
        put32(&mut table, at, n);
    }
    table[72..76].copy_from_slice(&crc(volume));
    let mut text = String::new();
    for part in table.chunks(3) {
        let bits = (0..3).fold(0, |n, i| (n << 8) | usize::from(*part.get(i).unwrap_or(&0)));
        for i in 0..4 {
            let symbols = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
            let symbol = symbols[(bits >> (18 - 6 * i)) & 63];
            text.push(if i <= part.len() { symbol.into() } else { '=' });
        }
    }
    let xml = format!(
        "<plist><dict><key>resource-fork</key><dict><key>blkx</key><array><dict>\
         <key>Data</key><data>{text}</data></dict></array></dict></dict></plist>"
    );
    let mut trailer = vec![0; 512];
    trailer[..4].copy_from_slice(b"koly");
    for (at, n) in [
        (4, 4),
        (8, 512),
        (36, data.len()),
        (56, 1),
        (60, 1),
        (80, 2),
        (84, 32),
        (220, data.len()),
        (228, xml.len()),
        (352, 2),
        (356, 32),
        (488, 1),
        (496, sectors),
    ] {
        put32(&mut trailer, at, n);
    }
    trailer[88..92].copy_from_slice(&crc(&data));
    trailer[360..364].copy_from_slice(&crc(&crc(volume)));
    [data, xml.into_bytes(), trailer].concat()
}
fn change_wrapped(tx: &mut EditTransaction) {
    tx.add("In/new", pattern(4000, 6)).unwrap();
    tx.add("In/new/..namedfork/rsrc", pattern(300, 7)).unwrap();
    tx.delete("Empty Folder").unwrap();
    tx.replace_with(
        "Docs/readme.txt",
        pattern(20_000, 5),
        &FileAttributes::new().with_type_creator(*b"abcd", *b"efgh"),
    )
    .unwrap();
}

#[test]
fn volumes_in_wrappers_and_disk_images_are_edited() {
    let volume = plain();
    let expected = commit(&volume, change_wrapped);
    Raw::new(&expected).audit();
    let (image, at) = wrapped(&volume);
    let mut wanted = image.clone();
    wanted[at..at + volume.len()].copy_from_slice(&expected);
    assert!(commit(&image, change_wrapped) == wanted);
    // Without a volume where the wrapper says it is.
    let mut bad = image;
    bad[at + HEADER] = 0;
    assert!(Loader::from_bytes(bad, "a.img").edit().is_err());

    let sum = |data: &[u8]| {
        data.chunks(2).fold(0u32, |sum, w| {
            sum.wrapping_add(u16_at(w, 0) as u32).rotate_right(1)
        })
    };
    let disk = |volume: &[u8]| {
        let mut image = vec![0; 84];
        image[..5].copy_from_slice(b"\x04Disk");
        put32(&mut image, 0x40, volume.len());
        image[0x48..0x4c].copy_from_slice(&sum(volume).to_be_bytes());
        image[0x50..0x54].copy_from_slice(&[1, 0x22, 1, 0]);
        [&image, volume].concat()
    };
    let mut tx = Loader::from_bytes(disk(&volume), "a.image").edit().unwrap();
    change_wrapped(&mut tx);
    assert!(tx.commit_bytes().unwrap() == disk(&expected));

    let image = udif(&volume);
    let mut tx = Loader::from_bytes(image.clone(), "a.dmg").edit().unwrap();
    change_wrapped(&mut tx);
    assert_eq!(tx.read("In/new").unwrap(), pattern(4000, 6));
    let out = tx.commit_bytes().unwrap();
    let mut files = read_all(&image, "a.dmg");
    files.insert("Docs/readme.txt".to_owned(), pattern(20_000, 5));
    files.insert("In/new".to_owned(), pattern(4000, 6));
    files.insert(format!("In/new{RSRC}"), pattern(300, 7));
    assert!(read_all(&out, "a.dmg") == files);
    // Its checksums are verified here.
    let mut tx = Loader::from_bytes(out, "a.dmg").edit().unwrap();
    tx.delete("In/new").unwrap();
    tx.commit_bytes().unwrap();
}

#[test]
fn a_volume_in_a_partition_takes_nested_edits() {
    let mut outers = vec![(gunzip(APM), vec!["p1.img"])];
    if cfg!(feature = "common") {
        outers.push((APM.to_vec(), vec!["disk.img", "p1.img"]));
    }
    for (outer, members) in outers {
        let name = if members.len() == 2 {
            "disk.img.gz"
        } else {
            "disk.img"
        };
        let mut tx = Loader::from_bytes(outer, name).edit().unwrap();
        let mut disk = tx.container(members[0]).unwrap();
        let mut partition;
        let volume = if let [_, member] = members[..] {
            partition = disk.container(member).unwrap();
            &mut partition
        } else {
            &mut disk
        };
        volume.add("In/note", pattern(70_000, 3)).unwrap();
        // A resource of a file in the volume.
        let mut fork = volume
            .container("System Folder/Finder/..namedfork/rsrc")
            .unwrap();
        fork.replace("CODE/#1", pattern(30_000, 8)).unwrap();
        let bytes = tx.commit_bytes().unwrap();
        let tx = Loader::from_bytes(bytes, name).edit().unwrap();
        if members.len() == 1 {
            let stored = Raw::new(&tx.read("p1.img").unwrap()).audit();
            assert_eq!(stored.forks["In/note"], pattern(70_000, 3));
            assert!(stored.forks["System Folder/Finder/..namedfork/rsrc"].len() > 30_000);
        }
    }
}

#[test]
fn new_items_count_towards_the_limits() {
    let image = format(SMALL);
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
    // A fragmented fork is copied when read.
    let mut limits = EditLimits::default();
    limits.max_retained_bytes = 5000;
    let tx = Loader::from_bytes(plain(), "a.img").edit_with_limits(limits);
    assert_eq!(
        kind(tx.unwrap().read("Fragmented/big.bin")),
        EditErrorKind::ResourceLimit
    );
}

#[test]
fn thousands_of_files_come_and_go() {
    for shape in [
        Shape {
            count: 60_000,
            block: 512,
            ..SMALL
        },
        Shape {
            count: 12_000,
            block: 4096,
            node: 8192,
            exact: true,
            extras: true,
        },
    ] {
        let image = format(shape);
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
        assert!(check(&out, &files).depth > 2);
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
        check(&out, &files);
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
}

#[test]
fn a_large_catalog_gets_map_nodes() {
    // One bit for each node of 4096 bytes: 30,720 fit the first node.
    let image = format(Shape {
        count: 40_000,
        block: 4096,
        ..SMALL
    });
    let long = "x".repeat(240);
    let count = 60_000;
    let mut tx = edit(&image);
    for i in 0..count {
        tx.add(&format!("{i:05}{long}"), b"").unwrap();
    }
    let out = tx.commit_bytes().unwrap();
    let stored = Raw::new(&out).audit();
    assert_eq!(stored.records.len(), count);
    let catalog = u32_at(&out, HEADER + 288) * 4096;
    assert!(u32_at(&out, catalog + 36) > 14_000);
}

#[test]
fn random_edits_match_a_model() {
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    let mut next = |n: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 33) as usize % n
    };
    for (round, base) in volumes().into_iter().cycle().take(24).enumerate() {
        let mut image = base;
        let all = read_all(&image, "a.img");
        let fixed: Vec<_> = ["Links/", "Names/", ".journal", "Icon_"].into();
        let (kept, mut files): (BTreeMap<_, _>, BTreeMap<_, _>) = all
            .into_iter()
            .partition(|(path, _)| fixed.iter().any(|start| path.starts_with(start)));
        for step in 0..10 {
            let mut tx = edit(&image);
            let mut wanted = files.clone();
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
                        let data = pattern(next(6000), next(200));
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
                let dir = ["", "a/", "a/deep/er/", "Docs/", "z/"][next(5)];
                let path = format!(
                    "{dir}{} {round}.{step}.{i}",
                    ["x", "Quite a long name with many more letters", "M"][next(3)]
                );
                let data = pattern(next(5) * next(1500), i);
                tx.add(&path, data.clone()).unwrap();
                if next(4) == 0 {
                    let fork = pattern(next(3000), i);
                    tx.add(&format!("{path}{RSRC}"), fork.clone()).unwrap();
                    wanted.insert(format!("{path}{RSRC}"), fork);
                }
                wanted.insert(path, data);
            }
            match tx.commit_bytes() {
                Ok(out) => (image, files) = (out, wanted),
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
                }
                Err(err) => panic!("{err}"),
            }
            let mut expected = files.clone();
            expected.extend(kept.clone());
            check(&image, &expected);
        }
    }
}
