//! Files and folders added to, resized in and removed from AmigaDOS volumes.
#![cfg(all(feature = "edit", feature = "amiga"))]

use std::collections::{BTreeMap, BTreeSet};
use std::process::Command;
use unretro::{
    EditErrorKind, EditLimits, EditTransaction, EntryType, Error, FileAttributes, Loader,
    Timestamp, VisitAction,
};

const DD: usize = 1760;
// Day, minute and tick of the last change of the test volumes.
const CHANGED: [u32; 3] = [10_000, 600, 25];

fn long(b: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(b[at..at + 4].try_into().unwrap())
}
fn put(image: &mut [u8], block: usize, at: usize, value: u32) {
    image[block * 512 + at..][..4].copy_from_slice(&value.to_be_bytes());
}
fn sum(block: &[u8]) -> u32 {
    block
        .chunks_exact(4)
        .fold(0, |sum: u32, b| sum.wrapping_add(long(b, 0)))
}
fn seal(image: &mut [u8], block: usize, at: usize) {
    put(image, block, at, 0);
    let sum = sum(&image[block * 512..][..512]);
    put(image, block, at, sum.wrapping_neg());
}
/// Stores a long in a block with a header checksum.
fn patch(image: &mut [u8], block: usize, at: usize, value: u32) {
    put(image, block, at, value);
    seal(image, block, 20);
}
fn set_used(image: &mut [u8], bitmap: usize, block: usize) {
    let bit = block - 2;
    let bitmap = bitmap + bit / 4064;
    let at = 4 + bit % 4064 / 32 * 4;
    let old = long(image, bitmap * 512 + at);
    put(image, bitmap, at, old & !(1 << (bit % 32)));
    seal(image, bitmap, 0);
}

/// An empty volume. Its bitmap follows the root block, or the root's cache.
fn blank(dos: u8, blocks: usize) -> Vec<u8> {
    let root = blocks.div_ceil(2);
    let mut image = vec![0; blocks * 512];
    image[..4].copy_from_slice(&[b'D', b'O', b'S', dos]);
    let cached = matches!(dos, 4 | 5);
    let bitmap = root + 1 + usize::from(cached);
    let count = (blocks - 2).div_ceil(4064);
    let lists = count.saturating_sub(25).div_ceil(127);
    for i in 0..count {
        image[(bitmap + i) * 512 + 4..][..508].fill(0xff);
        let (block, at) = match i.checked_sub(25) {
            None => (root, 316 + i * 4),
            Some(i) => (bitmap + count + i / 127, i % 127 * 4),
        };
        put(&mut image, block, at, (bitmap + i) as u32);
        seal(&mut image, bitmap + i, 0);
    }
    for i in 0..lists {
        let (block, at) = if i == 0 {
            (root, 416)
        } else {
            (bitmap + count + i - 1, 508)
        };
        put(&mut image, block, at, (bitmap + count + i) as u32);
    }
    for block in root..bitmap + count + lists {
        set_used(&mut image, bitmap, block);
    }
    put(&mut image, root, 0, 2);
    put(&mut image, root, 12, 72);
    put(&mut image, root, 312, u32::MAX);
    image[root * 512 + 432..][..5].copy_from_slice(b"\x04Test");
    for at in [420, 472, 484] {
        for (i, value) in CHANGED.into_iter().enumerate() {
            put(&mut image, root, at + i * 4, value);
        }
    }
    if cached {
        put(&mut image, root, 504, root as u32 + 1);
        put(&mut image, root + 1, 0, 33);
        put(&mut image, root + 1, 4, root as u32 + 1);
        put(&mut image, root + 1, 8, root as u32);
        seal(&mut image, root + 1, 20);
    }
    if dos >= 6 {
        put(&mut image, root, 468, (1 + count + lists) as u32);
        put(&mut image, root, 496, long(&[b'D', b'O', b'S', dos], 0));
    }
    put(&mut image, root, 508, 1);
    seal(&mut image, root, 20);
    image
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Entry {
    kind: i32,
    block: usize,
    parent: usize,
    date: [u32; 3],
    protection: u32,
    comment: Vec<u8>,
    data: Vec<u8>,
}

/// A reader of its own, so that the layout is not checked with the code under
/// test. It asserts everything that `docs/adf/ofs-ffs.md`, section 14, asks of
/// a finished image.
struct Volume<'a> {
    b: &'a [u8],
    dos: u8,
    used: BTreeSet<usize>,
    entries: BTreeMap<String, Entry>,
    // Set for volumes that only this crate has written to.
    sorted: bool,
}
impl<'a> Volume<'a> {
    fn check(b: &'a [u8], blocks: usize) -> Self {
        let root = blocks.div_ceil(2);
        let mut volume = Self {
            b,
            dos: b[3],
            used: BTreeSet::new(),
            entries: BTreeMap::new(),
            sorted: true,
        };
        let head = volume.claim(root);
        assert_eq!((sum(head), long(head, 0), long(head, 508)), (0, 2, 1));
        assert_eq!(long(head, 312), u32::MAX);
        let mut bitmap: Vec<u32> = (0..25).map(|i| long(head, 316 + i * 4)).collect();
        let mut next = long(head, 416);
        while next != 0 {
            let list = volume.claim(next as usize);
            bitmap.extend((0..127).map(|i| long(list, i * 4)));
            next = long(list, 508);
        }
        bitmap.retain(|&n| n != 0);
        for &n in &bitmap {
            assert_eq!(sum(volume.claim(n as usize)), 0);
        }
        volume.dir("", root);
        for n in 2..blocks {
            let bit = n - 2;
            let map = &b[bitmap[bit / 4064] as usize * 512..][..512];
            let free = (long(map, 4 + bit % 4064 / 32 * 4) >> (bit % 32)) & 1 == 1;
            assert_ne!(free, volume.used.contains(&n), "block {n}");
        }
        if volume.dos >= 6 {
            assert_eq!(long(head, 468) as usize, volume.used.len());
        }
        volume
    }
    fn claim(&mut self, n: usize) -> &'a [u8] {
        assert!(n >= 2 && self.used.insert(n), "block {n} used twice");
        &self.b[n * 512..][..512]
    }
    fn upper(&self, c: u8) -> u8 {
        if c.is_ascii_lowercase() || self.dos >= 2 && c >= 0xe0 && c != 0xf7 && c != 0xff {
            c & !0x20
        } else {
            c
        }
    }
    fn dir(&mut self, path: &str, dir: usize) {
        let head = &self.b[dir * 512..][..512];
        let mut names = BTreeSet::new();
        let mut expected = BTreeSet::new();
        for slot in 0..72 {
            let (mut n, mut last) = (long(head, 24 + slot * 4) as usize, 0);
            while n != 0 {
                assert!(!self.sorted || n > last, "chain order");
                last = n;
                let e = self.claim(n);
                assert_eq!((sum(e), long(e, 0)), (0, 2));
                assert_eq!((long(e, 4) as usize, long(e, 500) as usize), (n, dir));
                let at = if self.dos >= 6 { 328 } else { 432 };
                let name = &e[at + 1..][..usize::from(e[at])];
                let folded: Vec<u8> = name.iter().map(|&c| self.upper(c)).collect();
                let hash = folded
                    .iter()
                    .fold(name.len(), |h, &c| (h * 13 + usize::from(c)) % 2048);
                assert_eq!(hash % 72, slot);
                assert!(names.insert(folded));
                let comment = self.comment(e, n, name.len());
                let date_at = if self.dos >= 6 { 452 } else { 420 };
                let kind = long(e, 508) as i32;
                let mut entry = Entry {
                    kind,
                    block: n,
                    parent: dir,
                    date: [0, 4, 8].map(|i| long(e, date_at + i)),
                    protection: long(e, 320),
                    comment,
                    data: Vec::new(),
                };
                let name: String = name.iter().map(|&c| char::from(c)).collect();
                let path = if path.is_empty() {
                    name.clone()
                } else {
                    format!("{path}/{name}")
                };
                match kind {
                    2 => self.dir(&path, n),
                    -3 => entry.data = self.file(e, n),
                    _ => {}
                }
                expected.insert(record(&entry, &name));
                self.entries.insert(path, entry);
                n = long(e, 496) as usize;
            }
        }
        if !matches!(self.dos, 4 | 5) {
            return;
        }
        let mut found = BTreeSet::new();
        let mut next = long(head, 504) as usize;
        assert_ne!(next, 0);
        while next != 0 {
            let cache = self.claim(next);
            assert_eq!((sum(cache), long(cache, 0)), (0, 33));
            assert_eq!(
                (long(cache, 4) as usize, long(cache, 8) as usize),
                (next, dir)
            );
            let mut at = 24;
            for _ in 0..long(cache, 12) {
                let name = usize::from(cache[at + 23]);
                let len = 25 + name + usize::from(cache[at + 24 + name]);
                assert!(found.insert(cache[at..at + len].to_vec()));
                at += len + len % 2;
            }
            assert!(cache[at..].iter().all(|&b| b == 0));
            next = long(cache, 16) as usize;
        }
        assert_eq!(found, expected);
    }
    fn comment(&mut self, e: &[u8], n: usize, name: usize) -> Vec<u8> {
        let at = if self.dos >= 6 { 329 + name } else { 328 };
        let inline = &e[at + 1..][..usize::from(e[at])];
        let next = long(e, 440) as usize;
        if self.dos < 6 || next == 0 {
            return inline.to_vec();
        }
        let b = self.claim(next);
        assert_eq!((sum(b), long(b, 0), inline.len()), (0, 64, 0));
        assert_eq!((long(b, 4) as usize, long(b, 8) as usize), (next, n));
        b[25..][..usize::from(b[24])].to_vec()
    }
    fn file(&mut self, e: &[u8], header: usize) -> Vec<u8> {
        let ffs = self.dos & 1 == 1;
        let (start, step) = if ffs { (0, 512) } else { (24, 488) };
        let size = long(e, 324) as usize;
        let count = size.div_ceil(step);
        let mut pointers = Vec::new();
        let mut list = e;
        loop {
            let here = (count - pointers.len()).min(72);
            assert_eq!(long(list, 8) as usize, here);
            for i in 0..72 {
                let pointer = long(list, 308 - i * 4) as usize;
                assert_eq!(pointer != 0, i < here);
                if i < here {
                    pointers.push(pointer);
                }
            }
            let next = long(list, 504) as usize;
            assert_eq!(next != 0, pointers.len() < count);
            if next == 0 {
                break;
            }
            list = self.claim(next);
            assert_eq!((sum(list), long(list, 0)), (0, 16));
            assert_eq!(
                (long(list, 4) as usize, long(list, 500) as usize),
                (next, header)
            );
            assert_eq!(long(list, 508) as i32, -3);
        }
        assert_eq!(long(e, 16) as usize, pointers.first().copied().unwrap_or(0));
        let mut data = Vec::new();
        for (i, &n) in pointers.iter().enumerate() {
            let b = self.claim(n);
            let part = (size - data.len()).min(step);
            if !ffs {
                let next = pointers.get(i + 1).copied().unwrap_or(0);
                let fields = [0, 4, 8, 12, 16].map(|at| long(b, at) as usize);
                assert_eq!((sum(b), fields), (0, [8, header, i + 1, part, next]));
            }
            data.extend_from_slice(&b[start..start + part]);
        }
        data
    }
}
fn record(e: &Entry, name: &str) -> Vec<u8> {
    let mut r = Vec::new();
    for n in [e.block as u32, e.data.len() as u32, e.protection, 0] {
        r.extend(n.to_be_bytes());
    }
    r.extend(e.date.into_iter().flat_map(|n| (n as u16).to_be_bytes()));
    r.push(e.kind as u8);
    r.push(name.chars().count() as u8);
    r.extend(name.chars().map(|c| c as u8));
    r.push(e.comment.len() as u8);
    r.extend(&e.comment);
    r
}

fn edit(image: &[u8]) -> EditTransaction {
    try_edit(image).unwrap()
}
fn try_edit(image: &[u8]) -> unretro::Result<EditTransaction> {
    Loader::from_bytes(image.to_vec(), "disk.adf").edit()
}
fn commit(tx: EditTransaction, blocks: usize) -> Vec<u8> {
    let image = tx.commit_bytes().unwrap();
    Volume::check(&image, blocks);
    image
}
fn files(image: &[u8]) -> BTreeMap<String, Vec<u8>> {
    let mut found = BTreeMap::new();
    let report = Loader::from_bytes(image.to_vec(), "disk.adf")
        .with_max_depth(1)
        .visit_with_report(EntryType::Leaves, |e| {
            let path = e.path.strip_prefix("disk.adf/").unwrap();
            found.insert(path.to_owned(), e.data.to_vec());
            Ok(VisitAction::Continue)
        })
        .unwrap();
    assert!(report.diagnostics.is_empty());
    found
}
fn changed_blocks(a: &[u8], b: &[u8]) -> Vec<usize> {
    assert_eq!(a.len(), b.len());
    (0..a.len() / 512)
        .filter(|n| a[n * 512..][..512] != b[n * 512..][..512])
        .collect()
}
fn kind<T>(result: unretro::Result<T>) -> EditErrorKind {
    match result {
        Err(Error::Edit(e)) => e.kind,
        Err(e) => panic!("{e}"),
        Ok(_) => panic!("accepted"),
    }
}
fn pattern(len: usize, seed: usize) -> Vec<u8> {
    (0..len).map(|i| (i * 7 + i / 251 + seed) as u8).collect()
}

/// Checks the volume and, where it is installed, the contents with `xdftool`.
fn xdftool(image: &[u8], expected: &BTreeMap<String, Vec<u8>>) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("disk.adf");
    std::fs::write(&path, image).unwrap();
    let run = |args: &[&str]| {
        let output = Command::new("xdftool").arg(&path).args(args).output();
        let output = match output {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
            output => output.unwrap(),
        };
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        assert!(output.status.success(), "{args:?}: {text}");
        Some(text)
    };
    let Some(report) = run(&["fsck"]) else { return };
    assert!(report.contains("clean"), "{report}");
    let out = dir.path().join("out");
    for (name, data) in expected {
        run(&["read", name, out.to_str().unwrap()]);
        assert_eq!(&std::fs::read(&out).unwrap(), data, "{name}");
    }
}

#[test]
fn hundreds_of_additions_and_deletions_on_every_volume_type() {
    for dos in 0..=7 {
        for blocks in [DD, 2 * DD] {
            let mut image = blank(dos, blocks);
            let mut model = BTreeMap::<String, Vec<u8>>::new();
            let mut seed = 0x9e37_79b9_7f4a_7c15u64 ^ u64::from(dos);
            let mut random = |n: usize| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                (seed % n as u64) as usize
            };
            for round in 0..5 {
                let mut tx = edit(&image);
                for path in model.keys().cloned().collect::<Vec<_>>() {
                    match random(5) {
                        0 | 1 => {
                            tx.delete(&path).unwrap();
                            model.remove(&path);
                        }
                        2 => {
                            let large = random(40) == 0;
                            let len = random(if large { 60_000 } else { 900 });
                            let data = pattern(len, round);
                            tx.replace(&path, &data[..]).unwrap();
                            model.insert(path, data);
                        }
                        _ => {}
                    }
                }
                for i in 0..130 {
                    let folder = ["", "Tools/", "tools/Sm\u{e5}/", "S/a/b/"][random(4)];
                    let data = pattern(random(700), i);
                    let stored = format!("{folder}file {round}-{i}").replace("tools/", "Tools/");
                    tx.add(&format!("{folder}file {round}-{i}"), &data[..])
                        .unwrap();
                    model.insert(stored, data);
                }
                image = commit(tx, blocks);
                // Which spelling of a folder is stored depends on the first use.
                let found: BTreeMap<_, _> = files(&image)
                    .into_iter()
                    .map(|(path, data)| (path.replace("tools/", "Tools/"), data))
                    .collect();
                assert_eq!(found, model);
            }
            assert!(model.len() > 200);
            if blocks == DD {
                let sample = model.into_iter().step_by(40).collect();
                xdftool(&image, &sample);
            }

            // Everything goes, down to the folders.
            let mut tx = edit(&image);
            let volume = Volume::check(&image, blocks);
            for (path, _) in volume.entries.iter().rev() {
                tx.delete(path).unwrap();
            }
            let empty = commit(tx, blocks);
            let volume = Volume::check(&empty, blocks);
            assert!(volume.entries.is_empty());
            assert_eq!(volume.used, Volume::check(&blank(dos, blocks), blocks).used);
        }
    }
}

#[test]
fn files_grow_and_shrink_across_extension_blocks() {
    for dos in 0..=7 {
        let step = if dos % 2 == 1 { 512 } else { 488 };
        let mut tx = edit(&blank(dos, DD));
        tx.add("dir/file", b"first").unwrap();
        tx.add("dir/other", b"other").unwrap();
        let mut image = commit(tx, DD);
        for len in [
            0,
            1,
            step,
            step + 1,
            72 * step,
            72 * step + 1,
            216 * step + 5,
            144 * step,
            72 * step,
            step,
            0,
            0,
            300 * step,
            300 * step,
            7,
        ] {
            let before = Volume::check(&image, DD).entries["dir/file"].clone();
            let mut tx = edit(&image);
            let data = pattern(len, len);
            tx.replace("DIR/File", &data[..]).unwrap();
            let next = commit(tx, DD);
            let after = &Volume::check(&next, DD).entries["dir/file"];
            assert_eq!(after.data, data);
            assert_eq!((after.block, after.date), (before.block, before.date));
            assert_eq!(files(&next)["dir/other"], b"other");
            if before.data.len().div_ceil(step) == len.div_ceil(step) {
                let headers = changed_blocks(&image, &next)
                    .into_iter()
                    .filter(|n| *n == 881 || long(&next, n * 512) == 16);
                assert_eq!(headers.count(), 0, "bitmap or extension block");
            }
            image = next;
        }
    }
}

#[test]
fn a_full_volume_gives_an_error_and_reuses_what_is_freed() {
    for dos in 0..=7 {
        let image = blank(dos, DD);
        let step = if dos % 2 == 1 { 512 } else { 488 };
        let free = DD - 2 - Volume::check(&image, DD).used.len();
        // One header, and an extension block for each 72 blocks after the first.
        let data = (0..free)
            .rev()
            .find(|n| 1 + n + (n.max(&1) - 1) / 72 <= free)
            .unwrap();
        let mut tx = edit(&image);
        tx.add("big", pattern(data * step + 1, 0)).unwrap();
        let full = tx.commit_bytes();
        assert!(full.unwrap_err().to_string().contains("full"));

        let mut tx = edit(&image);
        tx.add("big", pattern(data * step, 0)).unwrap();
        let full = commit(tx, DD);
        assert_eq!(Volume::check(&full, DD).used.len(), DD - 2);
        for add in [
            |tx: &mut EditTransaction| tx.add("x", []),
            |tx: &mut EditTransaction| tx.add_directory("x"),
        ] {
            let mut tx = edit(&full);
            add(&mut tx).unwrap();
            assert!(tx.commit_bytes().unwrap_err().to_string().contains("full"));
        }
        // The space of a deleted file, and that of one that shrinks.
        let mut tx = edit(&full);
        tx.delete("big").unwrap();
        tx.add("two", pattern(data * step, 1)).unwrap();
        commit(tx, DD);
        let mut tx = edit(&full);
        tx.replace("big", pattern(step, 1)).unwrap();
        tx.add("two", pattern((data - 80) * step, 2)).unwrap();
        commit(tx, DD);
    }
}

#[test]
fn an_error_leaves_the_file_on_disk_alone() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("disk.adf");
    let image = blank(1, DD);
    std::fs::write(&path, &image).unwrap();
    let mut tx = Loader::from_path(&path).edit().unwrap();
    tx.add("small", b"fits").unwrap();
    tx.add("large", vec![1; image.len()]).unwrap();
    assert!(tx.commit().is_err());
    assert_eq!(std::fs::read(&path).unwrap(), image);
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn names_follow_the_rules_of_the_volume() {
    use EditErrorKind::{AlreadyExists, InvalidPath};
    for dos in 0..=7 {
        let mut tx = edit(&blank(dos, DD));
        tx.add("\u{c9}t\u{e9}/\u{ff}\u{df}", b"1").unwrap();
        tx.add("sm\u{f8}r", b"2").unwrap();
        let image = commit(tx, DD);
        assert_eq!(files(&image).len(), 2);

        let mut tx = edit(&image);
        assert_eq!(tx.read("SM\u{f8}R").unwrap(), b"2");
        assert_eq!(kind(tx.add("Sm\u{f8}r", [])), AlreadyExists);
        // Only the international types fold accented letters.
        if dos < 2 {
            tx.add("sm\u{d8}r", b"3").unwrap();
            assert!(tx.read("\u{e9}t\u{e9}/\u{ff}\u{df}").is_err());
        } else {
            assert_eq!(kind(tx.add("sm\u{d8}r", [])), AlreadyExists);
            assert_eq!(tx.read("\u{e9}T\u{c9}/\u{ff}\u{df}").unwrap(), b"1");
        }
        // The division and multiplication signs are not a pair.
        tx.add("a\u{f7}", b"4").unwrap();
        tx.add("a\u{d7}", b"5").unwrap();
        tx.add("a\u{ff}", b"6").unwrap();
        tx.add("a\u{df}", b"7").unwrap();
        for name in [
            "a:b", "a\nb", "a\u{85}b", "\u{20ac}", "e\u{301}", "a//b", "..",
        ] {
            assert_eq!(kind(tx.add(name, [])), InvalidPath, "{name}");
            assert_eq!(kind(tx.add_directory(name)), InvalidPath, "{name}");
        }
        let max = if dos < 6 { 30 } else { 107 };
        let longest = "\u{e9}".repeat(max);
        assert_eq!(kind(tx.add(&format!("{longest}x"), [])), InvalidPath);
        assert_eq!(kind(tx.add(&format!("{longest}x/y"), [])), InvalidPath);
        tx.add(&format!("{longest}/{longest}"), b"8").unwrap();
        let image = commit(tx, DD);
        assert_eq!(files(&image)[&format!("{longest}/{longest}")], b"8");
        xdftool(&image, &BTreeMap::new());

        // Two entries that the volume cannot tell apart.
        if dos >= 2 {
            let mut broken = blank(1, DD);
            let mut tx = edit(&broken);
            tx.add("a\u{e9}", []).unwrap();
            tx.add("a\u{c9}", []).unwrap();
            broken = commit(tx, DD);
            broken[3] = dos;
            assert!(try_edit(&broken).is_err());
        }
    }
}

#[test]
fn folders_are_added_and_deleted() {
    for dos in 0..=7 {
        let mut tx = edit(&blank(dos, DD));
        tx.add_directory("Empty").unwrap();
        tx.add_directory("a/b/c").unwrap();
        tx.add("a/B/file", b"x").unwrap();
        assert_eq!(kind(tx.add_directory("a/b")), EditErrorKind::AlreadyExists);
        let image = commit(tx, DD);
        let entries = Volume::check(&image, DD).entries;
        let names: Vec<_> = entries.keys().map(String::as_str).collect();
        assert_eq!(names, ["Empty", "a", "a/b", "a/b/c", "a/b/file"]);
        assert!(entries.values().all(|e| e.date == [0; 3]));

        let mut tx = edit(&image);
        assert_eq!(kind(tx.delete("a/b")), EditErrorKind::Conflict);
        tx.delete("A/B/c").unwrap();
        tx.delete("a/b/FILE").unwrap();
        tx.delete("a/b").unwrap();
        tx.delete("empty").unwrap();
        let image = commit(tx, DD);
        assert_eq!(Volume::check(&image, DD).entries.len(), 1);
    }
}

#[test]
fn folders_nest_as_deeply_as_the_reader_follows() {
    let folders = |n: usize| vec!["d"; n].join("/");
    let mut tx = edit(&blank(3, DD));
    assert!(tx.add(&format!("{}/f", folders(32)), b"x").is_err());
    assert!(tx.add_directory(&folders(32)).is_err());
    tx.add(&format!("{}/f", folders(31)), b"x").unwrap();
    let image = commit(tx, DD);
    assert_eq!(files(&image).len(), 1);
    let mut tx = edit(&image);
    assert!(tx.add_directory(&format!("{}/e", folders(31))).is_err());
    tx.add_directory(&format!("{}/e", folders(30))).unwrap();
    commit(tx, DD);
}

#[test]
fn dates_do_not_depend_on_the_clock() {
    for dos in 0..=7 {
        let date = Timestamp::local(252_460_800 + 12_345 * 86_400 + 61 * 60 + 7);
        let mut tx = edit(&blank(dos, DD));
        tx.add("dir/plain", b"1").unwrap();
        let attributes = FileAttributes::new().with_modified(date);
        tx.add_with("dir/dated", b"2", &attributes).unwrap();
        let image = commit(tx, DD);
        let entries = Volume::check(&image, DD).entries;
        assert_eq!(entries["dir/plain"].date, [0; 3]);
        assert_eq!(entries["dir/dated"].date, [12_345, 61, 350]);
        assert_eq!(entries["dir"].date, [0; 3]);

        // Later than the root directory, whose date follows with an edit there.
        let mut image = image;
        let head = 880 * 512;
        patch(&mut image, 880, 472, 10_001);
        let root_dates = |image: &[u8]| [420, 472, 484].map(|at| long(image, head + at));
        let mut tx = edit(&image);
        tx.replace("dir/dated", b"longer than before").unwrap();
        let output = commit(tx, DD);
        assert_eq!(root_dates(&output), [10_000, 10_001, 10_000]);
        let entries = Volume::check(&output, DD).entries;
        assert_eq!(entries["dir/dated"].date, [12_345, 61, 350]);
        assert_eq!(entries["dir"].date, [0; 3]);

        let mut tx = edit(&output);
        tx.add("dir/more", b"3").unwrap();
        tx.delete("dir/plain").unwrap();
        // Seconds do not tell ticks apart, so an equal date keeps them.
        let output = commit(tx, DD);
        let entries = Volume::check(&output, DD).entries;
        assert_eq!(entries["dir"].date, [10_001, 600, 25]);
        assert_eq!(root_dates(&output), [10_000, 10_001, 10_000]);
        let mut tx = edit(&output);
        tx.add("top", b"4").unwrap();
        let output = commit(tx, DD);
        assert_eq!(root_dates(&output), [10_001, 10_001, 10_000]);

        // A tick that seconds cannot tell apart stays.
        let mut ticks = output.clone();
        let entry = &Volume::check(&output, DD).entries["dir/dated"];
        if !matches!(dos, 4 | 5) {
            let at = if dos >= 6 { 460 } else { 428 };
            patch(&mut ticks, entry.block, at, 351);
        }
        let mut tx = edit(&ticks);
        tx.set_attributes("dir/dated", &attributes).unwrap();
        assert_eq!(commit(tx, DD), ticks);
        let mut tx = edit(&ticks);
        let later = Timestamp::local(date.seconds + 1);
        tx.set_attributes("dir/dated", &FileAttributes::new().with_modified(later))
            .unwrap();
        for bad in [
            Timestamp::utc(date.seconds),
            Timestamp::local(252_460_799),
            Timestamp::local(i64::MAX),
        ] {
            let bad = FileAttributes::new().with_modified(bad);
            assert_eq!(
                kind(tx.set_attributes("top", &bad)),
                EditErrorKind::UnsupportedMetadata
            );
        }
        let output = commit(tx, DD);
        let entries = Volume::check(&output, DD).entries;
        assert_eq!(entries["dir/dated"].date, [12_345, 61, 400]);
        // The first day that a 16-bit number in a cache cannot hold.
        let late = Timestamp::local(252_460_800 + 65_536 * 86_400);
        let mut tx = edit(&output);
        let result = tx.set_attributes("top", &FileAttributes::new().with_modified(late));
        assert_eq!(result.is_err(), matches!(dos, 4 | 5));
        commit(tx, DD);
    }
}

#[test]
fn values_without_a_meaning_are_kept() {
    for dos in [0, 1, 2, 3] {
        // The bitmap block's number at 504, text before the volume date and
        // bits past the end of the volume, as on real floppies.
        let mut image = blank(dos, DD);
        patch(&mut image, 880, 504, 881);
        image[880 * 512 + 464..][..8].copy_from_slice(b"DOStDOSu");
        seal(&mut image, 880, 20);
        let last = 4 + (DD - 2) / 32 * 4;
        put(&mut image, 881, last, 0x1234_5678 | ((1 << 30) - 1));
        put(&mut image, 881, last + 4, 0xdead_beef);
        seal(&mut image, 881, 0);
        let mut tx = edit(&image);
        tx.add("dir/file", vec![1; 5000]).unwrap();
        let output = commit(tx, DD);
        let head = &output[880 * 512..][..512];
        assert_eq!((long(head, 504), &head[464..472]), (881, &b"DOStDOSu"[..]));
        let bits = |image: &[u8]| long(image, 881 * 512 + last);
        assert_eq!(bits(&output) >> 30, bits(&image) >> 30);
        assert_eq!(long(&output, 881 * 512 + last + 4), 0xdead_beef);
    }
}

#[test]
fn protection_comments_and_owner() {
    for dos in 0..=7 {
        let mut tx = edit(&blank(dos, DD));
        for name in [
            "archived",
            "nodelete",
            "nowrite",
            "locked/file",
            "locked/sub/file",
        ] {
            tx.add(name, b"data").unwrap();
        }
        let mut image = commit(tx, DD);
        let blocks: BTreeMap<_, _> = Volume::check(&image, DD)
            .entries
            .into_iter()
            .map(|(name, e)| (name, e.block))
            .collect();
        for (name, bits) in [
            ("archived", 0x000d_0010),
            ("nodelete", 1),
            ("nowrite", 4),
            ("locked", 4),
        ] {
            patch(&mut image, blocks[name], 320, bits);
        }
        if dos >= 6 {
            // A comment block that is part of the volume.
            let (entry, own) = (blocks["archived"], 100);
            patch(&mut image, entry, 440, own as u32);
            put(&mut image, own, 0, 64);
            put(&mut image, own, 4, own as u32);
            put(&mut image, own, 8, entry as u32);
            image[own * 512 + 24..][..5].copy_from_slice(b"\x04note");
            seal(&mut image, own, 20);
            set_used(&mut image, 881, own);
            let used = long(&image, 880 * 512 + 468);
            patch(&mut image, 880, 468, used + 1);
        } else {
            image[blocks["archived"] * 512 + 328..][..5].copy_from_slice(b"\x04note");
            seal(&mut image, blocks["archived"], 20);
        }
        if matches!(dos, 4 | 5) {
            // The records no longer agree.
            assert!(try_edit(&image).is_err());
            continue;
        }
        let mut tx = edit(&image);
        tx.replace("archived", vec![2; 3000]).unwrap();
        tx.replace("nodelete", b"fine").unwrap();
        assert!(tx.replace("nowrite", b"no").is_err());
        assert!(tx.replace("locked/file", b"no").is_err());
        assert!(tx.add("locked/new", b"no").is_err());
        assert!(tx.add_directory("locked/sub/new").is_err());
        assert!(tx.delete("nodelete").is_err());
        assert!(tx.delete("locked/file").is_err());
        assert!(tx.delete("locked/sub/file").is_err());
        let output = commit(tx, DD);
        let entry = &Volume::check(&output, DD).entries["archived"];
        assert_eq!(entry.comment, b"note");
        assert_eq!(entry.protection, 0x000d_0000);
        let mut tx = edit(&output);
        tx.delete("archived").unwrap();
        tx.delete("nowrite").unwrap();
        commit(tx, DD);
    }
}

/// Turns `link` into a hard link to `target`, at the head of its list.
fn hard_link(image: &mut [u8], link: usize, target: usize, kind: i32) {
    let first = long(image, target * 512 + 472);
    patch(image, link, 468, target as u32);
    patch(image, link, 472, first);
    patch(image, link, 508, kind as u32);
    patch(image, target, 472, link as u32);
}

#[test]
fn volumes_with_links_are_editable_beside_them() {
    for dos in [0, 1, 2, 3, 6, 7] {
        let mut tx = edit(&blank(dos, DD));
        for name in ["real", "link1", "sub/link2", "soft", "dirlink", "sub/other"] {
            tx.add(name, []).unwrap();
        }
        tx.add("dir/inside", b"inside").unwrap();
        tx.add("dir/deep/file", b"deep").unwrap();
        tx.replace("real", b"").unwrap_err();
        let image = commit(tx, DD);
        let mut tx = edit(&image);
        tx.replace("real", b"contents").unwrap();
        let mut image = commit(tx, DD);
        let block = Volume::check(&image, DD).entries;
        let block = |name: &str| block[name].block;
        hard_link(&mut image, block("link1"), block("real"), -4);
        hard_link(&mut image, block("sub/link2"), block("real"), -4);
        hard_link(&mut image, block("dirlink"), block("dir"), 4);
        patch(&mut image, block("soft"), 508, 3);
        image[block("soft") * 512 + 24..][..9].copy_from_slice(b"sub/other");
        seal(&mut image, block("soft"), 20);
        Volume::check(&image, DD);

        let mut tx = edit(&image);
        for name in ["real", "link1", "sub/link2", "soft", "dirlink"] {
            assert!(tx.replace(name, b"no").is_err(), "{name}");
            assert!(tx.delete(name).is_err(), "{name}");
            assert!(tx.add(name, b"no").is_err(), "{name}");
        }
        assert!(tx.delete("sub").is_err());
        assert!(tx.add("dir/new", b"no").is_err());
        assert!(tx.add("dirlink/new", b"no").is_err());
        assert!(tx.delete("dir/inside").is_err());
        tx.replace("dir/inside", vec![1; 2000]).unwrap();
        tx.add("dir/deep/new", b"yes").unwrap();
        tx.delete("sub/other").unwrap();
        tx.add("sub/new", vec![2; 40_000]).unwrap();
        let output = commit(tx, DD);
        let links = |image: &[u8]| {
            let entries = Volume::check(image, DD).entries;
            ["real", "link1", "sub/link2", "soft", "dirlink"].map(|name| {
                let e = entries[name].clone();
                let block = &image[e.block * 512..][..512];
                (e, block[24..312].to_vec(), block[468..476].to_vec())
            })
        };
        assert_eq!(links(&output), links(&image));

        // Lists that do not match the links.
        let mut cases = vec![image.clone(); 5];
        patch(&mut cases[0], block("real"), 472, 0);
        patch(&mut cases[1], block("real"), 472, block("link1") as u32);
        patch(
            &mut cases[2],
            block("link1"),
            472,
            block("sub/link2") as u32,
        );
        patch(&mut cases[3], block("link1"), 468, block("dir") as u32);
        patch(
            &mut cases[4],
            block("sub/other"),
            472,
            block("link1") as u32,
        );
        for case in cases {
            assert!(try_edit(&case).is_err());
        }
    }
}

#[test]
fn damaged_volumes_are_refused() {
    for dos in 0..=7 {
        let mut tx = edit(&blank(dos, DD));
        tx.add("dir/file", vec![1; 40_000]).unwrap();
        let image = commit(tx, DD);
        let entries = Volume::check(&image, DD).entries;
        let (file, dir) = (entries["dir/file"].block, entries["dir"].block);
        let refused = |block: usize, at: usize, value: u32| {
            let mut image = image.clone();
            assert_ne!(long(&image, block * 512 + at), value);
            patch(&mut image, block, at, value);
            assert!(try_edit(&image).is_err(), "DOS{dos} block {block} at {at}");
        };
        // The bitmap: marked invalid, missing, one more, one shared.
        refused(880, 312, 0);
        refused(880, 312, 1);
        refused(880, 316, 0);
        refused(880, 320, 1700);
        refused(880, 316, file as u32);
        refused(file, 4, 5);
        refused(file, 8, 71);
        refused(file, 324, 1);
        refused(file, 500, 880);
        refused(file, 496, dir as u32);
        refused(file, 504, 0);
        refused(file, 508, 7);
        let mut bitmap = image.clone();
        set_used(
            &mut bitmap,
            if matches!(dos, 4 | 5) { 882 } else { 881 },
            1700,
        );
        assert!(try_edit(&bitmap).is_err());
        if matches!(dos, 4 | 5) {
            let cache = long(&image, dir * 512 + 504) as usize;
            for (at, value) in [(0, 32), (4, 5), (8, 880), (12, 0), (12, 2), (16, 881)] {
                refused(cache, at, value);
            }
            // The record: number, size, protection and owner of the file.
            for at in [24, 28, 32, 36] {
                refused(cache, at, 0x1234);
            }
            refused(dir, 504, 0);
            let mut date = image.clone();
            patch(&mut date, cache, 40, 0x0101_0101);
            let mut tx = edit(&date);
            tx.replace("dir/file", b"rewritten").unwrap();
            commit(tx, DD);
        }
        if dos >= 6 {
            refused(880, 468, 5);
            // Zero stands for a count that is not known.
            let mut unknown = image.clone();
            patch(&mut unknown, 880, 468, 0);
            let mut tx = edit(&unknown);
            tx.add("x", b"x").unwrap();
            commit(tx, DD);
        }
    }
}

#[test]
fn image_sizes_other_than_floppies() {
    // An odd number of blocks, and 25 and 27 bitmap blocks.
    for (dos, blocks) in [(1, 501), (5, 9001), (0, 101_602), (7, 105_667)] {
        let mut tx = edit(&blank(dos, blocks));
        let data = pattern(200_000, 1);
        tx.add("dir/file", &data[..]).unwrap();
        if blocks > 501 {
            tx.add("dir/large", pattern(blocks * 256, 2)).unwrap();
        }
        // More than the space above the root block for all.
        let image = commit(tx, blocks);
        let mut tx = edit(&image);
        assert_eq!(tx.read("dir/file").unwrap(), data);
        tx.replace("dir/file", b"small").unwrap();
        commit(tx, blocks);
        if blocks == 501 {
            assert!(try_edit(&image[..500 * 512]).is_err());
        }
    }
    // Bytes after the volume stay.
    let mut image = blank(3, DD);
    image.extend_from_slice(&pattern(1300, 3));
    let mut tx = edit(&image);
    tx.add("file", vec![7; 800_000]).unwrap();
    let output = commit(tx, DD);
    assert_eq!(output.len(), image.len());
    assert_eq!(output[DD * 512..], image[DD * 512..]);
    assert_eq!(files(&output)["file"].len(), 800_000);
}

#[test]
fn unusual_names_do_not_lock_the_volume() {
    let mut tx = edit(&blank(1, DD));
    tx.add("dir/xx", b"odd").unwrap();
    tx.add("ok", b"ok").unwrap();
    let image = commit(tx, DD);
    let block = Volume::check(&image, DD).entries["dir/xx"].block;
    for name in [*b"\x02x\x01", *b"\x02..", *b"\x02\\x", *b"\x01.\0"] {
        let mut odd = image.clone();
        odd[block * 512 + 432..][..3].copy_from_slice(&name);
        seal(&mut odd, block, 20);
        // Move it to the slot of its new name.
        let upper = |c: u8| usize::from(c.to_ascii_uppercase());
        let slot = |name: &[u8]| {
            let len = usize::from(name[0]);
            name[1..=len]
                .iter()
                .fold(len, |h, &c| (h * 13 + upper(c)) % 2048)
                % 72
        };
        let dir = Volume::check(&image, DD).entries["dir"].block;
        patch(&mut odd, dir, 24 + slot(b"\x02xx") * 4, 0);
        patch(&mut odd, dir, 24 + slot(&name) * 4, block as u32);
        let mut tx = edit(&odd);
        assert!(tx.delete("dir").is_err());
        tx.replace("ok", vec![1; 1000]).unwrap();
        tx.add("new", b"new").unwrap();
        let output = tx.commit_bytes().unwrap();
        let entries = Volume::check(&output, DD).entries;
        assert_eq!(entries.values().filter(|e| e.data == b"odd").count(), 1);
    }
}

#[test]
fn implied_folders_count_towards_the_limits() {
    let limits = |members| {
        let mut limits = EditLimits::default();
        limits.max_members = members;
        Loader::from_bytes(blank(1, DD), "disk.adf").edit_with_limits(limits)
    };
    for (members, fits) in [(3, false), (4, true)] {
        let mut tx = limits(members).unwrap();
        tx.add("a/b/one", b"1").unwrap();
        tx.add("a/b/two", b"2").unwrap();
        assert_eq!(tx.commit_bytes().is_ok(), fits, "{members}");
    }
}

#[cfg(feature = "macintosh")]
#[test]
fn a_resource_fork_is_kept_in_an_apple_double_file() {
    // An empty resource map.
    let mut fork = vec![0; 286];
    for (at, byte) in [(2, 1), (6, 1), (15, 30), (281, 28), (283, 30)] {
        fork[at] = byte;
    }
    fork[284..].fill(0xff);
    let attributes = FileAttributes::new().with_type_creator(*b"TEXT", *b"ttxt");
    for dos in 0..=7 {
        let mut tx = edit(&blank(dos, DD));
        tx.add_with("Dir/\u{e9} App", b"data", &attributes).unwrap();
        tx.add("Dir/\u{e9} App/..namedfork/rsrc", &fork[..])
            .unwrap();
        let image = commit(tx, DD);
        let volume = Volume::check(&image, DD);
        assert_eq!(volume.entries["Dir/\u{e9} App"].data, b"data");
        assert!(volume.entries.contains_key("Dir/._\u{e9} App"));

        let mut tx = edit(&image);
        let path = "dir/\u{e9} app/..namedfork/rsrc";
        assert_eq!(tx.read(path).unwrap(), fork);
        tx.delete(path).unwrap();
        let tx = edit(&commit(tx, DD));
        assert!(tx.read(path).is_err());
        assert_eq!(tx.read("dir/\u{e9} app").unwrap(), b"data");
    }
}

#[cfg(feature = "common")]
#[test]
fn nested_archives_grow_inside_a_gzip_wrapped_image() {
    use std::io::{Read, Write};
    let mut zip = Vec::new();
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(&mut zip));
    writer
        .start_file("inner.txt", zip::write::SimpleFileOptions::default())
        .unwrap();
    writer.write_all(b"inner").unwrap();
    writer.finish().unwrap();
    for dos in 0..=7 {
        let mut tx = edit(&blank(dos, DD));
        tx.add("archives/a.zip", &zip[..]).unwrap();
        tx.add("archives/keep", b"keep").unwrap();
        let image = commit(tx, DD);
        let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gzip.write_all(&image).unwrap();
        let gzip = gzip.finish().unwrap();
        for (name, inner) in [("disk.adf.gz", "disk.adf"), ("disk.adz", "disk")] {
            let mut tx = Loader::from_bytes(gzip.clone(), name).edit().unwrap();
            let mut disk = tx.container(inner).unwrap();
            disk.add("new/file", b"new").unwrap();
            disk.delete("archives/keep").unwrap();
            let mut nested = disk.container("archives/a.zip").unwrap();
            // Stored bytes that do not compress to the old size.
            let data: Vec<u8> = (0..60_000u32)
                .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
                .collect();
            nested.replace("inner.txt", &data[..]).unwrap();
            nested.add("more.txt", b"more").unwrap();
            let output = tx.commit_bytes().unwrap();
            let mut image = Vec::new();
            flate2::read::GzDecoder::new(&output[..])
                .read_to_end(&mut image)
                .unwrap();
            let volume = Volume::check(&image, DD);
            let mut zip =
                zip::ZipArchive::new(std::io::Cursor::new(&volume.entries["archives/a.zip"].data))
                    .unwrap();
            let mut read = Vec::new();
            zip.by_name("inner.txt")
                .unwrap()
                .read_to_end(&mut read)
                .unwrap();
            assert_eq!(read, data);
            assert_eq!(volume.entries["new/file"].data, b"new");
            assert!(!volume.entries.contains_key("archives/keep"));
        }
    }
}

#[test]
fn random_damage_is_refused_or_harmless() {
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    let mut random = |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % n as u64) as usize
    };
    for dos in 0..=7 {
        let mut tx = edit(&blank(dos, DD));
        for i in 0..30 {
            tx.add(&format!("dir/file {i}"), pattern(i * 40, i))
                .unwrap();
        }
        tx.add("large", vec![1; 80_000]).unwrap();
        let image = commit(tx, DD);
        let blocks: Vec<usize> = Volume::check(&image, DD).used.into_iter().collect();
        let mut accepted = 0;
        for _ in 0..300 {
            let mut image = image.clone();
            let block = blocks[random(blocks.len())];
            let near = long(&image, block * 512 + random(128) * 4) as usize;
            let value = [0, 1, block, near, near + 1, 0xffff_ffff, 1760, 880][random(8)];
            put(&mut image, block, random(128) * 4, value as u32);
            let bitmap = long(&image, 880 * 512 + 316) as usize;
            seal(&mut image, block, if block == bitmap { 0 } else { 20 });
            let Ok(mut tx) = try_edit(&image) else {
                continue;
            };
            accepted += 1;
            for i in 0..30 {
                if i % 2 == 0 {
                    let _ = tx.delete(&format!("dir/file {i}"));
                } else {
                    let _ = tx.replace(&format!("dir/file {i}"), pattern(3000 - i * 90, i));
                }
            }
            let _ = tx.add("dir/new/file", vec![2; 5000]);
            let output = tx.commit_bytes().unwrap();
            try_edit(&output).unwrap();
        }
        assert!(accepted > 0);
    }
}
