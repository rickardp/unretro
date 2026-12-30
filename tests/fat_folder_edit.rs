//! Files and folders added to FAT volumes.
#![cfg(all(feature = "edit", feature = "dos"))]

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::process::Command;
use unretro::{
    EditErrorKind, EditLimits, EditTransaction, EntryType, Error, FileAttributes, Loader,
    Timestamp, VisitAction,
};

fn u16_at(b: &[u8], at: usize) -> usize {
    usize::from(u16::from_le_bytes([b[at], b[at + 1]]))
}
fn u32_at(b: &[u8], at: usize) -> usize {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap()) as usize
}

// A name without a long one, as this crate reads it.
fn short_name(short: &[u8; 11]) -> String {
    let short = std::str::from_utf8(short).unwrap().to_lowercase();
    match (short[..8].trim_end(), short[8..].trim_end()) {
        (base, "") => base.to_owned(),
        (base, ext) => format!("{base}.{ext}"),
    }
}
// A reader of its own, so that the layout is not checked with the code under test.
struct Raw<'a> {
    b: &'a [u8],
    bits: usize,
    fat: usize,
    fat_size: usize,
    fats: usize,
    root: usize,
    root_size: usize,
    data: usize,
    cluster: usize,
    count: usize,
}
struct Entry {
    name: String,
    short: [u8; 11],
    at: usize,
    first: usize,
}
impl<'a> Raw<'a> {
    fn new(b: &'a [u8]) -> Self {
        let sector = u16_at(b, 11);
        let per_fat = match u16_at(b, 22) {
            0 => u32_at(b, 36),
            n => n,
        };
        let total = match u16_at(b, 19) {
            0 => u32_at(b, 32),
            n => n,
        };
        let (fat, fat_size, fats) = (u16_at(b, 14) * sector, per_fat * sector, usize::from(b[16]));
        let root = fat + fats * fat_size;
        let root_size = u16_at(b, 17) * 32;
        let data = root + root_size;
        let cluster = usize::from(b[13]) * sector;
        let count = (total * sector - data) / cluster;
        let bits = match count {
            0..4085 => 12,
            4085..65525 => 16,
            _ => 32,
        };
        Self {
            b,
            bits,
            fat,
            fat_size,
            fats,
            root,
            root_size,
            data,
            cluster,
            count,
        }
    }
    fn next(&self, n: usize) -> usize {
        match self.bits {
            12 => (u16_at(self.b, self.fat + n * 3 / 2) >> (n % 2 * 4)) & 0xfff,
            16 => u16_at(self.b, self.fat + n * 2),
            _ => u32_at(self.b, self.fat + n * 4) & 0x0fff_ffff,
        }
    }
    fn chain(&self, mut n: usize) -> Vec<usize> {
        let mut chain = Vec::new();
        while n < (1 << self.bits.min(28)) - 8 {
            assert!((2..self.count + 2).contains(&n), "cluster {n}");
            chain.push(n);
            n = self.next(n);
        }
        chain
    }
    fn at(&self, n: usize) -> usize {
        self.data + (n - 2) * self.cluster
    }
    fn free(&self) -> Vec<usize> {
        (2..self.count + 2).filter(|&n| self.next(n) == 0).collect()
    }
    fn root_cluster(&self) -> usize {
        if self.bits == 32 {
            u32_at(self.b, 44)
        } else {
            0
        }
    }
    // Offsets of all slots of the folder that starts at a cluster.
    fn slots(&self, first: usize) -> Vec<usize> {
        let step = |at: usize, len: usize| (at..at + len).step_by(32);
        if first == 0 {
            return step(self.root, self.root_size).collect();
        }
        self.chain(first)
            .into_iter()
            .flat_map(|n| step(self.at(n), self.cluster))
            .collect()
    }
    fn list(&self, first: usize) -> Vec<Entry> {
        let mut out = Vec::new();
        let mut long = String::new();
        let mut slots = self.slots(first).into_iter();
        for at in slots.by_ref() {
            let s = &self.b[at..at + 32];
            if s[0] == 0 {
                break;
            } else if s[0] == 0xe5 {
                continue;
            } else if s[11] == 0xf {
                let part: String = [1, 3, 5, 7, 9, 14, 16, 18, 20, 22, 24, 28, 30]
                    .iter()
                    .map(|&p| u16_at(s, p))
                    .take_while(|&u| u != 0)
                    .map(|u| char::from(u8::try_from(u).unwrap()))
                    .collect();
                long.insert_str(0, &part);
                continue;
            }
            let short: [u8; 11] = s[..11].try_into().unwrap();
            let name = std::mem::take(&mut long);
            out.push(Entry {
                name: if name.is_empty() {
                    short_name(&short)
                } else {
                    name
                },
                short,
                at,
                first: (u16_at(s, 20) << 16) | u16_at(s, 26),
            });
        }
        // Nothing lurks after the end marker.
        for at in slots {
            assert!(self.b[at..at + 32].iter().all(|b| *b == 0));
        }
        out
    }
    // The entry of a path, spelled as stored.
    fn find(&self, path: &str) -> Entry {
        let mut first = self.root_cluster();
        let mut found = None;
        for part in path.split('/') {
            let entry = self.list(first).into_iter().find(|e| e.name == part);
            let entry = entry.unwrap_or_else(|| panic!("no {part} of {path}"));
            first = entry.first;
            found = Some(entry);
        }
        found.unwrap()
    }
    fn names(&self, path: &str) -> Vec<String> {
        let first = if path.is_empty() {
            self.root_cluster()
        } else {
            self.find(path).first
        };
        self.list(first).into_iter().map(|e| e.name).collect()
    }
    fn bad(&self) -> usize {
        (1 << self.bits.min(28)) - 9
    }
    // All files by path. Every cluster in use belongs to one of them or to a folder.
    fn audit(&self) -> BTreeMap<String, Vec<u8>> {
        let mut used = BTreeSet::new();
        let mut take = |first: usize| {
            let chain = self.chain(first);
            assert!(chain.iter().all(|&n| used.insert(n)), "shared cluster");
            chain
        };
        let mut files = BTreeMap::new();
        let root = self.root_cluster();
        if root != 0 {
            take(root);
        }
        let mut folders = vec![(String::new(), root, 0)];
        while let Some((path, first, above)) = folders.pop() {
            let mut shorts = BTreeSet::new();
            for entry in self.list(first) {
                let (bits, size) = (self.b[entry.at + 11], u32_at(self.b, entry.at + 28));
                assert!(shorts.insert(entry.short), "{path}: double short name");
                if bits & 8 != 0 {
                    continue;
                }
                if [".", ".."].contains(&entry.name.as_str()) {
                    let expected = if entry.name == "." { first } else { above };
                    assert_eq!(entry.first, expected, "{path}/{}", entry.name);
                    continue;
                }
                let name = format!("{path}{}", entry.name);
                if bits & 0x10 != 0 {
                    take(entry.first);
                    let above = if path.is_empty() { 0 } else { first };
                    folders.push((name + "/", entry.first, above));
                    continue;
                }
                let mut data = Vec::new();
                if entry.first != 0 {
                    for n in take(entry.first) {
                        data.extend_from_slice(&self.b[self.at(n)..][..self.cluster]);
                    }
                }
                assert_eq!(data.len(), size.next_multiple_of(self.cluster), "{name}");
                data.truncate(size);
                files.insert(name, data);
            }
        }
        for n in 2..self.count + 2 {
            let allocated = ![0, self.bad()].contains(&self.next(n));
            assert_eq!(allocated, used.contains(&n), "cluster {n}");
        }
        files
    }
    // The fields and the dot entries of a new folder.
    fn check_folder(&self, path: &str) {
        let entry = self.find(path);
        let parent = match path.rsplit_once('/') {
            Some((parent, _)) => self.find(parent).first,
            None => 0,
        };
        let expect = |at: usize, short: &[u8], first: usize| {
            let mut slot = [0; 32];
            slot[..11].copy_from_slice(short);
            slot[11] = 0x10;
            slot[16] = 0x21;
            slot[18] = 0x21;
            slot[24] = 0x21;
            slot[20..22].copy_from_slice(&((first >> 16) as u16).to_le_bytes());
            slot[26..28].copy_from_slice(&(first as u16).to_le_bytes());
            assert_eq!(self.b[at..at + 32], slot, "{path}");
        };
        expect(entry.at, &entry.short, entry.first);
        let start = self.at(entry.first);
        expect(start, b".          ", entry.first);
        expect(start + 32, b"..         ", parent);
    }
}

fn volumes() -> [Vec<u8>; 3] {
    [
        &include_bytes!("../testdata/fat/notes-12.img.gz")[..],
        &include_bytes!("../testdata/fat/notes-16.img.gz")[..],
        &include_bytes!("../testdata/fat/notes-32.img.gz")[..],
    ]
    .map(|gzip| {
        let mut image = Vec::new();
        flate2::read::GzDecoder::new(gzip)
            .read_to_end(&mut image)
            .unwrap();
        // `mformat` writes no backup of the FSInfo sector.
        if u16_at(&image, 22) == 0 {
            let (info, backup) = (u16_at(&image, 48) * 512, u16_at(&image, 50) * 512);
            image.copy_within(info..info + 512, backup + info);
        }
        // Leave old data in every free cluster.
        let raw = Raw::new(&image);
        let free: Vec<_> = raw.free().into_iter().map(|n| raw.at(n)).collect();
        let size = raw.cluster;
        for at in free {
            image[at..at + size].fill(0xaa);
        }
        image
    })
}

fn edit(image: &[u8]) -> EditTransaction {
    Loader::from_bytes(image.to_vec(), "a.img").edit().unwrap()
}

fn run(program: &str, args: &[&str]) -> Option<String> {
    match Command::new(program).args(args).output() {
        Ok(o) => {
            let out = String::from_utf8_lossy(&o.stdout).into_owned();
            let err = String::from_utf8_lossy(&o.stderr);
            assert!(o.status.success(), "{program}: {out} {err}");
            Some(out)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => panic!("{program}: {e}"),
    }
}

// Sound to this crate and other tools, which find the files.
fn check(image: &[u8], files: &[(&str, &[u8])]) {
    let tx = edit(image);
    let raw = Raw::new(image);
    for copy in 1..raw.fats {
        let fat = |n: usize| &image[raw.fat + n * raw.fat_size..][..raw.fat_size];
        assert!(fat(0) == fat(copy));
    }
    if raw.bits == 32 {
        let sector = u16_at(image, 11);
        for info in [u16_at(image, 48), u16_at(image, 48) + u16_at(image, 50)] {
            let count = u32_at(image, info * sector + 488);
            assert!([raw.free().len(), 0xffff_ffff].contains(&count));
        }
    }
    let stored = raw.audit();
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("a.img");
    std::fs::write(&path, image).unwrap();
    let path = path.to_str().unwrap();
    // It exits cleanly even with repairs left, and an unset count is allowed.
    if let Some(report) = run("fsck_msdos", &["-n", path]) {
        let repairs = report.matches("Fix?").count();
        let unset = report.matches("FSInfo block is unset").count();
        assert!(!report.contains("FIXED") && repairs == unset, "{report}");
    }
    let out = temp.path().join("out");
    let to = format!("-o{}", out.to_str().unwrap());
    let extracted = run("7zz", &["x", "-tFAT", "-y", &to, path]).is_some();
    let mut read = BTreeMap::new();
    Loader::from_bytes(image.to_vec(), "a.img")
        .visit(EntryType::All, |entry| {
            read.insert(entry.path.to_owned(), entry.data.to_vec());
            Ok(VisitAction::Handled)
        })
        .unwrap();
    for &(name, data) in files {
        assert!(stored[name] == data, "{name}");
        assert!(tx.read(name).unwrap() == data, "{name}");
        assert!(
            read.get(&format!("a.img/{name}")).unwrap() == data,
            "{name}"
        );
        if extracted {
            assert!(std::fs::read(out.join(name)).unwrap() == data, "{name}");
        }
    }
}

fn no_space(result: unretro::Result<Vec<u8>>) {
    let err = result.unwrap_err().to_string();
    assert!(err.contains("full") || err.contains("No space"), "{err}");
}

fn kind<T>(result: unretro::Result<T>) -> EditErrorKind {
    match result {
        Err(Error::Edit(err)) => err.kind,
        Err(err) => panic!("{err}"),
        Ok(_) => panic!("expected an error"),
    }
}

#[test]
fn missing_folders_are_created_at_the_root_and_below_stored_ones() {
    for original in volumes() {
        let mut tx = edit(&original);
        let files: [(&str, &[u8]); 6] = [
            ("New/Sub/file", b"nested"),
            ("New/top.txt", &[7; 5000]),
            ("A folder with a long name/x", b""),
            ("notes/deep/er/still.txt", b"below"),
            ("notes/deep/second", b"shared"),
            ("plain", b"root"),
        ];
        for (name, data) in files {
            tx.add(name, data).unwrap();
        }
        let out = tx.commit_bytes().unwrap();
        assert_eq!(out.len(), original.len());
        let mut all = files.to_vec();
        all.push(("notes/keep.txt", b"keep"));
        all.push(("notes/existing-long-name.txt", b"old"));
        check(&out, &all);

        let raw = Raw::new(&out);
        for folder in [
            "New",
            "New/Sub",
            "A folder with a long name",
            "notes/deep",
            "notes/deep/er",
        ] {
            raw.check_folder(folder);
        }
        assert_eq!(raw.names("New"), [".", "..", "Sub", "top.txt"]);
        let roots = ["New", "A folder with a long name", "plain"];
        assert!(raw.names("").ends_with(&roots.map(str::to_owned)));
        assert_eq!(&raw.find("New").short, b"NEW        ");
        assert_eq!(&raw.find(roots[1]).short, b"AFOLDE~1   ");
        assert_eq!(out, {
            let mut tx = edit(&original);
            for (name, data) in files {
                tx.add(name, data).unwrap();
            }
            tx.commit_bytes().unwrap()
        });
    }
}

#[test]
fn other_data_stays_as_it_was() {
    for original in volumes() {
        let mut tx = edit(&original);
        tx.add("New/Sub/file", b"x").unwrap();
        let out = tx.commit_bytes().unwrap();
        let (old, new) = (Raw::new(&original), Raw::new(&out));
        let taken =
            new.chain(new.find("New").first).len() + new.chain(new.find("New/Sub").first).len() + 1;
        assert_eq!(old.free().len() - new.free().len(), taken);
        let free: BTreeSet<_> = new.free().into_iter().collect();
        for n in 2..old.count + 2 {
            if (old.next(n) != 0 && n != old.root_cluster()) || free.contains(&n) {
                let range = old.at(n)..old.at(n) + old.cluster;
                assert!(original[range.clone()] == out[range], "cluster {n}");
                assert_eq!(old.next(n), new.next(n));
            }
        }
        // The slots before the new one, too.
        let at = new.find("New").at - 32;
        let start = new.slots(new.root_cluster())[0];
        assert_eq!(original[start..at], out[start..at]);
    }
}

#[test]
fn a_shared_folder_keeps_its_first_spelling() {
    for original in volumes() {
        let mut tx = edit(&original);
        tx.add("Photos/Rome/a", b"a").unwrap();
        tx.add("PHOTOS/rome/b", b"b").unwrap();
        tx.add("photos/c", b"c").unwrap();
        tx.add("NOTES/Photos/d", b"d").unwrap();
        assert_eq!(
            kind(tx.add("photos/ROME/A", b"")),
            EditErrorKind::AlreadyExists
        );
        assert_eq!(tx.read("photos/rome/B").unwrap(), b"b");
        let out = tx.commit_bytes().unwrap();
        check(
            &out,
            &[
                ("Photos/Rome/a", b"a"),
                ("Photos/Rome/b", b"b"),
                ("Photos/c", b"c"),
                ("notes/Photos/d", b"d"),
            ],
        );
        let raw = Raw::new(&out);
        assert_eq!(raw.names("Photos"), [".", "..", "Rome", "c"]);
        assert_eq!(raw.names("Photos/Rome"), [".", "..", "a", "b"]);
    }
}

#[test]
fn aliases_stay_unique_among_files_and_folders() {
    for original in volumes() {
        for dir in ["", "notes/", "Fresh/"] {
            let mut tx = edit(&original);
            let names = [
                "Long folder one/x",
                "Long folder two/x",
                "LONGFO~1",
                "longfo~3/x",
                "Long folder.file",
                ".hidden/x",
                ".hidden.too",
                "a+b/x",
                "a.b.c/x",
            ];
            let paths = names.map(|name| format!("{dir}{name}"));
            for path in &paths {
                tx.add(path, b"x").unwrap();
            }
            let out = tx.commit_bytes().unwrap();
            let files: Vec<_> = paths.iter().map(|p| (p.as_str(), &b"x"[..])).collect();
            check(&out, &files);
            let raw = Raw::new(&out);
            let short = |name: &str| raw.find(&format!("{dir}{name}")).short;
            assert_eq!(&short("LONGFO~1"), b"LONGFO~1   ");
            assert_eq!(&short("longfo~3"), b"LONGFO~3   ");
            assert_eq!(&short("Long folder one"), b"LONGFO~2   ");
            assert_eq!(&short("Long folder two"), b"LONGFO~4   ");
            assert_eq!(&short(".hidden"), b"HIDDEN~1   ");
            let parent = match dir.trim_end_matches('/') {
                "" => raw.root_cluster(),
                dir => raw.find(dir).first,
            };
            let entries = raw.list(parent);
            let unique: BTreeSet<_> = entries.iter().map(|e| e.short).collect();
            assert_eq!(unique.len(), entries.len());

            // An alias of a stored folder names no parent.
            let mut tx = edit(&out);
            let alias = format!("{dir}LONGFO~2/y");
            assert_eq!(kind(tx.add(&alias, b"")), EditErrorKind::Conflict);
            tx.add(&format!("{dir}Long folder three/y"), b"y").unwrap();
            let out = tx.commit_bytes().unwrap();
            let path = format!("{dir}Long folder three");
            assert_eq!(&Raw::new(&out).find(&path).short, b"LONGFO~5   ");
            check(&out, &files);
        }
    }
}

#[test]
fn folders_grow_past_one_cluster() {
    for original in volumes() {
        let paths: Vec<_> = (0..150)
            .flat_map(|i| {
                [
                    format!("Many/file number {i:03}.txt"),
                    format!("Many/folder number {i:03}/f"),
                    format!("notes/another file {i:03}.txt"),
                ]
            })
            .collect();
        let mut tx = edit(&original);
        for path in &paths {
            tx.add(path, path.as_bytes()).unwrap();
        }
        let out = tx.commit_bytes().unwrap();
        let files: Vec<_> = paths.iter().map(|p| (p.as_str(), p.as_bytes())).collect();
        check(&out, &files);
        let raw = Raw::new(&out);
        assert!(raw.chain(raw.find("Many").first).len() > 1);
        raw.check_folder("Many");
        raw.check_folder("Many/folder number 149");
    }
}

#[test]
fn a_growing_fat32_root_gets_cleared_clusters() {
    let [.., original] = volumes();
    let before = Raw::new(&original);
    assert_eq!(before.chain(before.root_cluster()).len(), 1);
    // Files alone, folders alone, and both.
    for shape in [["", ""], ["/f", "/f"], ["", "/f"]] {
        let paths: Vec<_> = (0..60)
            .map(|i| format!("root member {i}{}", shape[i % 2]))
            .collect();
        let mut tx = edit(&original);
        for path in &paths {
            tx.add(path, b"x").unwrap();
        }
        let out = tx.commit_bytes().unwrap();
        let raw = Raw::new(&out);
        assert!(raw.chain(raw.root_cluster()).len() > 1);
        assert_eq!(raw.names("").len(), before.names("").len() + 60);
        let files: Vec<_> = paths.iter().map(|p| (p.as_str(), &b"x"[..])).collect();
        check(&out, &files);
    }
}

#[test]
fn folders_mix_with_other_edits_and_later_transactions() {
    for original in volumes() {
        let mut tx = edit(&original);
        tx.delete("notes/existing-long-name.txt").unwrap();
        tx.replace("notes/keep.txt", vec![9; 9000]).unwrap();
        tx.add("notes/In/one", b"1").unwrap();
        let time = Timestamp::local(981_173_106);
        let attributes = FileAttributes::new().with_modified(time);
        tx.add_with("Dated/two", b"2", &attributes).unwrap();
        let first = tx.commit_bytes().unwrap();
        check(
            &first,
            &[
                ("notes/keep.txt", &[9; 9000]),
                ("notes/In/one", b"1"),
                ("Dated/two", b"2"),
            ],
        );
        let raw = Raw::new(&first);
        raw.check_folder("Dated");
        assert_ne!(first[raw.find("Dated/two").at + 24], 0x21);
        assert!(!raw.names("notes").iter().any(|n| n.starts_with("exist")));

        let mut tx = edit(&first);
        tx.delete("notes/In/one").unwrap();
        tx.replace("Dated/two", b"again").unwrap();
        tx.add("dated/three", b"3").unwrap();
        tx.add("notes/in/Deeper/four", b"4").unwrap();
        let second = tx.commit_bytes().unwrap();
        check(
            &second,
            &[
                ("Dated/two", b"again"),
                ("Dated/three", b"3"),
                ("notes/In/Deeper/four", b"4"),
            ],
        );
        let raw = Raw::new(&second);
        raw.check_folder("notes/In");
        raw.check_folder("notes/In/Deeper");
        assert_eq!(
            raw.find("Dated").first,
            Raw::new(&first).find("Dated").first
        );
    }
}

#[test]
fn slots_after_the_end_marker_stay_dead() {
    let [mut image, ..] = volumes();
    let raw = Raw::new(&image);
    let slots = raw.slots(0);
    let end = slots.iter().position(|&at| image[at] == 0).unwrap();
    for &at in &slots[end + 1..end + 5] {
        image[at..at + 11].copy_from_slice(b"STALE   BIN");
        image[at + 26] = 3;
        image[at + 28] = 100;
    }
    let mut tx = edit(&image);
    tx.add("New/file", b"x").unwrap();
    let out = tx.commit_bytes().unwrap();
    assert_eq!(Raw::new(&out).names(""), ["notes", "New"]);
    check(&out, &[("New/file", b"x")]);
}

#[test]
fn a_full_disk_fails_at_commit() {
    for original in volumes() {
        let raw = Raw::new(&original);
        let (free, cluster) = (raw.free().len(), raw.cluster);
        // Leave two clusters, one for each folder.
        let mut tx = edit(&original);
        tx.add("notes/f", vec![1; (free - 2) * cluster]).unwrap();
        let nearly = tx.commit_bytes().unwrap();
        assert_eq!(Raw::new(&nearly).free().len(), 2);

        let mut tx = edit(&nearly);
        tx.add("a/b/c", b"").unwrap();
        let full = tx.commit_bytes().unwrap();
        assert!(Raw::new(&full).free().is_empty());
        check(&full, &[("a/b/c", b"")]);

        for (path, data) in [("a/b/c", &b"x"[..]), ("a/b/c/d", b"")] {
            let mut tx = edit(&nearly);
            tx.add(path, data).unwrap();
            no_space(tx.commit_bytes());
        }
        // Space from a deleted file serves new folders.
        let mut tx = edit(&full);
        tx.delete("notes/f").unwrap();
        tx.add("x/y/z", b"z").unwrap();
        check(&tx.commit_bytes().unwrap(), &[("x/y/z", b"z")]);
    }
}

#[test]
fn a_full_fixed_root_fails_at_commit() {
    let [fat12, fat16, _] = volumes();
    for original in [fat12, fat16] {
        let raw = Raw::new(&original);
        let slots = raw.slots(0);
        let left = slots.iter().filter(|&&at| original[at] == 0).count();
        // Each needs two slots.
        let mut tx = edit(&original);
        for i in 0..left / 2 {
            tx.add(&format!("d{i}/f"), b"").unwrap();
        }
        let full = tx.commit_bytes().unwrap();
        check(&full, &[("d0/f", b"")]);
        let mut tx = edit(&full);
        tx.add("more/f", b"").unwrap();
        no_space(tx.commit_bytes());
        let mut tx = edit(&full);
        tx.add("d0/more/f", b"").unwrap();
        check(&tx.commit_bytes().unwrap(), &[("d0/more/f", b"")]);
    }
}

#[test]
fn invalid_folders_are_refused_when_staging() {
    for original in volumes() {
        let mut tx = edit(&original);
        let long = "n".repeat(256);
        for folder in [
            "x.",
            "x ",
            "caf\u{e9}",
            "a?",
            "a:b",
            "a//b",
            ".",
            "..",
            &long,
        ] {
            for path in [format!("{folder}/f"), format!("notes/ok/{folder}/f")] {
                assert_eq!(kind(tx.add(&path, b"")), EditErrorKind::InvalidPath);
            }
        }
        // Readers list the files of 15 nested folders.
        let deep = "d/".repeat(15);
        for n in [16, 17, 5000] {
            let path = "d/".repeat(n) + "f";
            assert_eq!(kind(tx.add(&path, b"")), EditErrorKind::InvalidPath);
        }
        let deepest = format!("{deep}f");
        let widest = format!("{}/f", "n".repeat(255));
        tx.add(&deepest, b"deep").unwrap();
        tx.add(&widest, b"wide").unwrap();
        // Files are no parents, and new folders are no files.
        for (path, expected) in [
            ("notes/keep.txt/f", EditErrorKind::Conflict),
            ("NOTES/KEEP.TXT/a/b", EditErrorKind::Conflict),
            ("notes/EXISTI~1.TXT/f", EditErrorKind::Conflict),
            (
                "d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/f/g",
                EditErrorKind::InvalidPath,
            ),
            ("D", EditErrorKind::AlreadyExists),
            ("d/d", EditErrorKind::AlreadyExists),
        ] {
            assert_eq!(kind(tx.add(path, b"")), expected, "{path}");
        }
        tx.add("file", b"").unwrap();
        assert_eq!(kind(tx.add("FILE/f", b"")), EditErrorKind::Conflict);
        let out = tx.commit_bytes().unwrap();
        check(&out, &[(&deepest, b"deep"), (&widest, b"wide")]);
    }
}

#[test]
fn protected_folders_take_no_new_ones() {
    for original in volumes() {
        for bits in [0x11, 0x14] {
            let mut tx = edit(&original);
            tx.add("notes/sub/f", b"").unwrap();
            let mut image = tx.commit_bytes().unwrap();
            let at = Raw::new(&image).find("notes").at;
            image[at + 11] = bits;
            let mut tx = edit(&image);
            for path in ["notes/f", "notes/new/f", "notes/sub/f2", "notes/sub/a/f"] {
                assert_eq!(kind(tx.add(path, b"")), EditErrorKind::InvalidPath);
            }
            tx.add("other/f", b"o").unwrap();
            check(&tx.commit_bytes().unwrap(), &[("other/f", b"o")]);
        }
    }
}

#[test]
fn new_folders_count_towards_the_limits() {
    let [original, ..] = volumes();
    // `notes`, its two files, one alias, the new file and two folders.
    let members = 7;
    let names = "a.img".len()
        + "notes".len()
        + "notes/keep.txt".len()
        + "notes/existing-long-name.txt".len()
        + "notes/existi~1.txt".len()
        + "a/b/c".len()
        + "a/b".len()
        + "a".len();
    let attempt = |members: usize, names: usize| {
        let mut limits = EditLimits::default();
        limits.max_members = members;
        limits.max_name_bytes = names;
        let loader = Loader::from_bytes(original.clone(), "a.img");
        let mut tx = loader.edit_with_limits(limits).unwrap();
        tx.add("a/b/c", b"").unwrap();
        tx.commit_bytes()
    };
    check(&attempt(members, names).unwrap(), &[("a/b/c", b"")]);
    for result in [attempt(members - 1, names), attempt(members, names - 1)] {
        assert_eq!(kind(result), EditErrorKind::ResourceLimit);
    }
}

struct Shape {
    sector: usize,
    fats: usize,
    clusters: usize,
    // Slots of the fixed root, none for FAT32.
    root: usize,
}
// An empty volume with one sector per cluster and old data in the free ones.
fn format(shape: &Shape) -> Vec<u8> {
    let &Shape {
        sector,
        fats,
        clusters,
        root,
    } = shape;
    let fat32 = root == 0;
    let bits = match clusters {
        0..4085 => 12,
        4085..65525 => 16,
        _ => 32,
    };
    let reserved = if fat32 { 32 } else { 1 };
    let per_fat = ((clusters + 2) * bits).div_ceil(8 * sector);
    let data = reserved + fats * per_fat + root * 32 / sector;
    let total = data + clusters;
    let mut b = vec![0; total * sector];
    let put = |b: &mut [u8], at: usize, value: usize, len: usize| {
        b[at..at + len].copy_from_slice(&value.to_le_bytes()[..len]);
    };
    b[..3].copy_from_slice(&[0xeb, if fat32 { 0x58 } else { 0x3c }, 0x90]);
    b[3..11].copy_from_slice(b"MSDOS5.0");
    put(&mut b, 11, sector, 2);
    b[13] = 1;
    put(&mut b, 14, reserved, 2);
    b[16] = fats as u8;
    put(&mut b, 17, root, 2);
    let small = !fat32 && total < 0x1_0000;
    put(
        &mut b,
        if small { 19 } else { 32 },
        total,
        2 + 2 * usize::from(!small),
    );
    b[21] = 0xf8;
    put(&mut b, 24, 32, 2);
    put(&mut b, 26, 2, 2);
    let extended = if fat32 {
        put(&mut b, 36, per_fat, 4);
        put(&mut b, 44, 2, 4);
        put(&mut b, 48, 1, 2);
        put(&mut b, 50, 6, 2);
        64
    } else {
        put(&mut b, 22, per_fat, 2);
        36
    };
    b[extended] = 0x80;
    b[extended + 2] = 0x29;
    b[extended + 7..extended + 18].copy_from_slice(b"NO NAME    ");
    b[extended + 18..extended + 26].copy_from_slice(format!("FAT{bits}   ").as_bytes());
    b[510..512].copy_from_slice(&[0x55, 0xaa]);
    if fat32 {
        put(&mut b, sector, 0x4161_5252, 4);
        put(&mut b, sector + 484, 0x6141_7272, 4);
        put(&mut b, sector + 488, clusters - 1, 4);
        put(&mut b, sector + 492, 3, 4);
        put(&mut b, sector + 508, 0xaa55_0000, 4);
        b.copy_within(..2 * sector, 6 * sector);
    }
    for copy in 0..fats {
        let fat = (reserved + copy * per_fat) * sector;
        b[fat] = 0xf8;
        b[fat + 1..fat + bits / 4].fill(0xff);
        if fat32 {
            put(&mut b, fat, 0x0fff_fff8, 4);
            put(&mut b, fat + 4, 0x0fff_ffff, 4);
            put(&mut b, fat + 8, 0x0fff_ffff, 4);
        }
    }
    b[(data + usize::from(fat32)) * sector..].fill(0xaa);
    b
}
fn set_link(image: &mut [u8], n: usize, value: usize) {
    let Raw {
        bits,
        fat,
        fat_size,
        fats,
        ..
    } = Raw::new(image);
    for copy in 0..fats {
        let at = fat + copy * fat_size + n * bits / 8;
        let len = bits.div_ceil(8);
        let mut old = [0; 8];
        old[..len].copy_from_slice(&image[at..at + len]);
        let shift = n * bits % 8;
        let mask = ((1 << bits) - 1) << shift;
        let new = (usize::from_le_bytes(old) & !mask) | (value << shift);
        image[at..at + len].copy_from_slice(&new.to_le_bytes()[..len]);
    }
}

struct Rng(u64);
impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 16) as usize % n
    }
    fn data(&mut self, most: usize) -> Vec<u8> {
        let len = self.below(most + 1);
        let start = self.below(256);
        (start..start + len).map(|n| (n % 251) as u8).collect()
    }
    // Unique by its number, with lengths around those that fill long-name slots.
    fn name(&mut self, number: usize) -> String {
        let len = [5, 8, 12, 13, 14, 25, 26, 27, 39, 100, 255][self.below(11)];
        let mut name = format!("{number:04}");
        while name.len() < len - 1 {
            name.push(char::from(b"abcXYZ .+"[self.below(9)]));
        }
        name.push('z');
        name
    }
}

#[test]
fn random_edits_match_a_model() {
    const FOLDERS: [&str; 4] = ["", "Alpha/", "Alpha/a longer folder/", "Gamma.Dir/"];
    let shape = |sector, fats, clusters, root| Shape {
        sector,
        fats,
        clusters,
        root,
    };
    for (seed, shape) in [
        shape(1024, 2, 700, 512),
        shape(4096, 1, 300, 512),
        shape(2048, 1, 4200, 512),
        shape(512, 2, 5000, 512),
        shape(512, 2, 65_600, 0),
        shape(512, 1, 65_600, 0),
    ]
    .into_iter()
    .enumerate()
    {
        let mut rng = Rng(0x9e37_79b9 + seed as u64);
        let mut image = format(&shape);
        let fat32 = shape.root == 0;
        let end = shape.clusters + 2;
        let bad = Raw::new(&image).bad();
        for n in [4, 5, 9, 30, end - 2] {
            set_link(&mut image, n, bad);
        }
        if fat32 {
            for n in (3..end).step_by(3) {
                let link = Raw::new(&image).next(n);
                set_link(&mut image, n, link | ((n % 15 + 1) << 28));
            }
        }
        let mut model = BTreeMap::<String, Vec<u8>>::new();
        let mut number = 0;
        for round in 0..if fat32 { 6 } else { 12 } {
            let raw = Raw::new(&image);
            let folder = FOLDERS[round % FOLDERS.len()];
            let first = match folder.trim_end_matches('/') {
                "" => Some(raw.root_cluster()),
                path if round >= FOLDERS.len() => Some(raw.find(path).first),
                _ => None,
            };
            // Old slots after the end marker of a folder that gets a new file.
            let slots = first.map_or(Vec::new(), |first| raw.slots(first));
            let free = raw.free().len();
            let marker = slots.iter().position(|&at| image[at] == 0);
            for &at in slots.iter().skip(marker.unwrap_or(slots.len()) + 1).take(9) {
                image[at..at + 11].copy_from_slice(b"STALE   BIN");
                image[at + 26] = 3;
                image[at + 28] = 100;
            }
            let unknown = round % 2 == 1;
            if fat32 {
                let hint = [0, 0xffff_ffff, end + 100, end - 4, end, 20][round];
                let count = if unknown { 0xffff_ffff } else { free };
                for at in [512 + 488, 7 * 512 + 488] {
                    image[at..at + 4].copy_from_slice(&(count as u32).to_le_bytes());
                    image[at + 4..at + 8].copy_from_slice(&(hint as u32).to_le_bytes());
                }
            }

            let mut tx = edit(&image);
            let most = 4 * shape.sector;
            let crowded = model.len() > 45;
            for name in model.keys().cloned().collect::<Vec<_>>() {
                match rng.below(if crowded { 4 } else { 8 }) {
                    0 | 1 => {
                        tx.delete(&name).unwrap();
                        model.remove(&name);
                    }
                    2 => {
                        let data = rng.data(most);
                        tx.replace(&name, data.clone()).unwrap();
                        model.insert(name, data);
                    }
                    _ => {}
                }
            }
            for i in 0..4 + rng.below(16) {
                let folder = if i == 0 {
                    folder
                } else {
                    FOLDERS[rng.below(4)]
                };
                number += 1;
                let name = format!("{folder}{}", rng.name(number));
                let data = rng.data(most);
                tx.add(&name, data.clone()).unwrap();
                model.insert(name, data);
            }
            // The first rounds create the folders that later ones look up.
            if round < FOLDERS.len() {
                for folder in FOLDERS {
                    number += 1;
                    let name = format!("{folder}{}", rng.name(number));
                    tx.add(&name, b"").unwrap();
                    model.insert(name, Vec::new());
                }
            }
            let out = tx.commit_bytes().unwrap();
            assert!(
                Raw::new(&out).audit() == model,
                "volume {seed}, round {round}"
            );
            let files: Vec<_> = model.iter().map(|(k, v)| (k.as_str(), &v[..])).collect();
            check(&out, &files);

            let (old, new) = (Raw::new(&image), Raw::new(&out));
            for n in 2..end {
                if old.next(n) == bad {
                    assert_eq!(new.next(n), bad);
                    assert!(image[old.at(n)..][..old.cluster] == out[old.at(n)..][..old.cluster]);
                }
                if fat32 {
                    let top = |b: &[u8]| b[old.fat + n * 4 + 3] >> 4;
                    assert_eq!(top(&image), top(&out), "cluster {n}");
                }
            }
            // The reserved sectors change only in the FSInfo fields.
            let mut reserved = image[..old.fat].to_vec();
            if fat32 {
                for at in [512 + 488, 7 * 512 + 488] {
                    assert_eq!(u32_at(&out, at) == 0xffff_ffff, unknown);
                    assert!((3..=end).contains(&u32_at(&out, at + 4)));
                    reserved[at..at + 8].copy_from_slice(&out[at..at + 8]);
                }
            }
            assert!(reserved == out[..old.fat]);
            image = out;
        }
    }
}

#[test]
fn deleted_slots_are_reused_by_entries_that_fit() {
    for original in volumes() {
        // Two, three and four slots.
        let [thirteen, twenty_six, more] = [
            "exactly13.txt",
            "exactly twenty-six long.tx",
            "one more than twenty-six.txt",
        ];
        assert_eq!((thirteen.len(), twenty_six.len()), (13, 26));
        let mut tx = edit(&original);
        for name in [
            "In/first",
            "In/short hole.x",
            "In/middle",
            "In/a longer hole.xyz",
            "In/last",
        ] {
            tx.add(name, name.as_bytes()).unwrap();
        }
        let image = tx.commit_bytes().unwrap();
        let slot = |image: &[u8], name: &str| {
            let raw = Raw::new(image);
            let at = raw.find(&format!("In/{name}")).at;
            let slots = raw.slots(raw.find("In").first);
            slots.iter().position(|&slot| slot == at).unwrap()
        };
        let (short, long) = (
            slot(&image, "short hole.x"),
            slot(&image, "a longer hole.xyz"),
        );

        let mut tx = edit(&image);
        tx.delete("In/short hole.x").unwrap();
        tx.delete("In/a longer hole.xyz").unwrap();
        for name in [more, twenty_six, thirteen] {
            tx.add(&format!("In/{name}"), name.as_bytes()).unwrap();
        }
        let out = tx.commit_bytes().unwrap();
        assert_eq!(slot(&out, thirteen), short);
        assert_eq!(slot(&out, twenty_six), long);
        assert_eq!(slot(&out, more), slot(&image, "last") + 4);
        assert_eq!(
            Raw::new(&out).names("In"),
            [
                ".", "..", "first", thirteen, "middle", twenty_six, "last", more
            ]
        );
        // Names that fill their last slot have no terminator.
        let raw = Raw::new(&out);
        let slots = raw.slots(raw.find("In").first);
        for (at, order) in [(slots[short - 1], 0x41), (slots[long - 2], 0x42)] {
            assert_eq!(out[at], order);
            assert!(![0, 0xffff].contains(&u16_at(&out, at + 30)));
        }
        let files = [thirteen, twenty_six, more].map(|name| (format!("In/{name}"), name));
        let files: Vec<_> = files
            .iter()
            .map(|(p, n)| (p.as_str(), n.as_bytes()))
            .collect();
        check(&out, &files);
    }
}

// Room for thousands of files.
fn large() -> Vec<u8> {
    format(&Shape {
        sector: 512,
        fats: 2,
        clusters: 20_000,
        root: 512,
    })
}

#[test]
fn a_folder_takes_thousands_of_files() {
    // Names that share a prefix compete for the same short names.
    let files: BTreeMap<_, _> = (0..5000)
        .map(|i| {
            let path = format!("Many/abcd{} number {i:04}.text", i % 7);
            (path, format!("{i} ").repeat(i % 300).into_bytes())
        })
        .collect();
    let mut tx = edit(&large());
    for (path, data) in &files {
        tx.add(path, data.clone()).unwrap();
    }
    let out = tx.commit_bytes().unwrap();
    assert!(Raw::new(&out).audit() == files);
    let files: Vec<_> = files.iter().map(|(k, v)| (k.as_str(), &v[..])).collect();
    check(&out, &files);
}

#[test]
fn folders_stay_within_65536_slots() {
    // Two slots for the dot entries, and 21 for each file.
    let files = (65_536 - 2) / 21;
    let path = |i: usize| format!("Full/{i:0>255}");
    let mut tx = edit(&large());
    for i in 0..files {
        tx.add(&path(i), b"").unwrap();
    }
    let nearly = tx.commit_bytes().unwrap();
    let raw = Raw::new(&nearly);
    let slots = raw.slots(raw.find("Full").first);
    assert_eq!(slots.len(), 65_536);
    assert_eq!(slots.iter().filter(|&&at| nearly[at] == 0).count(), 14);

    let mut tx = edit(&nearly);
    tx.add(&path(files), b"").unwrap();
    no_space(tx.commit_bytes());
    // Two slots each.
    let small = |tx: &mut EditTransaction, n: usize| {
        for i in 0..n {
            tx.add(&format!("Full/{i}"), b"x").unwrap();
        }
    };
    let mut tx = edit(&nearly);
    small(&mut tx, 8);
    no_space(tx.commit_bytes());
    let mut tx = edit(&nearly);
    small(&mut tx, 7);
    let full = tx.commit_bytes().unwrap();
    check(&full, &[("Full/6", b"x"), (&path(files - 1), b"")]);
    // Other folders still grow, and deleted slots serve again.
    let mut tx = edit(&full);
    tx.delete(&path(9)).unwrap();
    tx.add(&path(files), b"new").unwrap();
    tx.add("Other/file", b"x").unwrap();
    let out = tx.commit_bytes().unwrap();
    check(&out, &[(&path(files), b"new"), ("Other/file", b"x")]);
}

fn empty_folders(image: &[u8]) -> Vec<String> {
    let report = Loader::from_bytes(image.to_vec(), "a.img")
        .visit_with_report(EntryType::All, |_| Ok(VisitAction::Handled))
        .unwrap();
    assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
    let inside = |path: &String| path.strip_prefix("a.img/").unwrap().to_owned();
    report.empty_directories.iter().map(inside).collect()
}

#[test]
fn empty_folders_are_made_and_removed() {
    for original in volumes() {
        let free = Raw::new(&original).free().len();
        let mut tx = edit(&original);
        tx.add_directory("notes/A longer folder").unwrap();
        tx.add_directory("top/Sub").unwrap();
        assert_eq!(
            kind(tx.add_directory("NOTES")),
            EditErrorKind::AlreadyExists
        );
        assert_eq!(
            kind(tx.add_directory("notes/EXISTI~1.TXT")),
            EditErrorKind::AlreadyExists
        );
        let out = tx.commit_bytes().unwrap();
        check(&out, &[]);
        let raw = Raw::new(&out);
        for path in ["notes/A longer folder", "top", "top/Sub"] {
            raw.check_folder(path);
        }
        assert_eq!(raw.free().len(), free - 3);
        assert_eq!(empty_folders(&out), ["notes/A longer folder", "top/Sub"]);

        // The alias is no way to a folder, and goes with it.
        let mut tx = edit(&out);
        assert!(tx.delete("notes/ALONGE~1").is_err());
        assert_eq!(kind(tx.delete("top")), EditErrorKind::Conflict);
        tx.delete("top/sub").unwrap();
        tx.delete("TOP").unwrap();
        tx.delete("notes/a longer folder").unwrap();
        tx.delete("notes/keep.txt").unwrap();
        tx.delete("notes/existing-long-name.txt").unwrap();
        tx.delete("notes").unwrap();
        let out = tx.commit_bytes().unwrap();
        check(&out, &[]);
        assert!(Raw::new(&out).names("").iter().all(|name| name != "notes"));
        assert!(empty_folders(&out).is_empty());
        assert!(Raw::new(&out).free().len() > free);
        let mut tx = edit(&out);
        tx.add_directory("notes").unwrap();
        assert_eq!(empty_folders(&tx.commit_bytes().unwrap()), ["notes"]);
    }
}

#[test]
fn new_empty_folders_are_validated_when_staging() {
    for original in volumes() {
        let mut tx = edit(&original);
        let long = "n".repeat(256);
        for folder in ["x.", "x ", "caf\u{e9}", "a?", "a:b", ".", "..", &long] {
            for path in [folder.to_owned(), format!("notes/ok/{folder}")] {
                assert_eq!(kind(tx.add_directory(&path)), EditErrorKind::InvalidPath);
            }
        }
        let path = |n: usize| vec!["d"; n].join("/");
        for n in [16, 17, 5000] {
            assert_eq!(kind(tx.add_directory(&path(n))), EditErrorKind::InvalidPath);
        }
        tx.add_directory(&path(15)).unwrap();
        tx.add_directory(&long[1..]).unwrap();
        let out = tx.commit_bytes().unwrap();
        check(&out, &[]);
        assert_eq!(empty_folders(&out), [path(15), long[1..].to_owned()]);
        // The deepest one takes a file.
        let file = path(15) + "/f";
        let mut tx = edit(&out);
        tx.add(&file, b"deep").unwrap();
        check(&tx.commit_bytes().unwrap(), &[(&file, b"deep")]);
    }
}

#[test]
fn protected_folders_are_not_deleted() {
    for original in volumes() {
        for bits in [0x11, 0x14] {
            let mut tx = edit(&original);
            tx.add_directory("top/a longer folder").unwrap();
            let mut image = tx.commit_bytes().unwrap();
            let at = Raw::new(&image).find("top/a longer folder").at;
            image[at + 11] = bits;
            let mut tx = edit(&image);
            let refused = tx.delete("top/a longer folder");
            assert_eq!(kind(refused), EditErrorKind::UnsupportedMember);
            let refused = tx.add_directory("top/a longer folder/x");
            assert_eq!(kind(refused), EditErrorKind::InvalidPath);
            assert!(tx.commit_bytes().unwrap() == image);
        }
    }
}

#[test]
fn a_full_disk_takes_no_empty_folder() {
    let shape = Shape {
        sector: 512,
        fats: 2,
        clusters: 20,
        root: 512,
    };
    let mut tx = edit(&format(&shape));
    for i in 0..20 {
        tx.add_directory(&format!("d{i}")).unwrap();
    }
    let out = tx.commit_bytes().unwrap();
    check(&out, &[]);
    assert_eq!(empty_folders(&out).len(), 20);
    let mut tx = edit(&out);
    tx.add_directory("more").unwrap();
    no_space(tx.commit_bytes());
    let mut tx = edit(&out);
    tx.delete("d7").unwrap();
    tx.add_directory("more").unwrap();
    check(&tx.commit_bytes().unwrap(), &[]);
}

#[test]
fn thousands_of_files_are_deleted_and_replaced_at_once() {
    // Slow if each file is looked up by its path.
    let path = |i: usize| format!("Many/a long file name with number {i:04}.text");
    let mut tx = edit(&large());
    for i in 0..5000 {
        tx.add(&path(i), format!("{i} ").repeat(i % 300)).unwrap();
        tx.add_directory(&format!("Many/empty folder {i:04}"))
            .unwrap();
    }
    let image = tx.commit_bytes().unwrap();
    let before = Raw::new(&image).free().len();

    let mut tx = edit(&image);
    let mut files = BTreeMap::new();
    for i in 0..5000 {
        tx.delete(&format!("Many/empty folder {i:04}")).unwrap();
        if i % 2 == 0 {
            tx.delete(&path(i)).unwrap();
        } else {
            let data = format!("{i}!").repeat((i + 150) % 300).into_bytes();
            tx.replace(&path(i), data.clone()).unwrap();
            files.insert(path(i), data);
        }
    }
    let out = tx.commit_bytes().unwrap();
    assert!(Raw::new(&out).audit() == files);
    assert!(empty_folders(&out).is_empty());
    assert!(Raw::new(&out).free().len() > before + 5000);
    let files: Vec<_> = files.iter().map(|(k, v)| (k.as_str(), &v[..])).collect();
    check(&out, &files);
}

#[test]
fn deleting_marks_every_slot_of_a_name_in_scattered_clusters() {
    for original in volumes() {
        // The folder and the file take turns, so the folder is fragmented.
        let path = |i: usize| format!("Split/{i:0>255}");
        let mut image = original;
        for i in 0..12 {
            let mut tx = edit(&image);
            tx.add(&path(i), vec![i as u8; 5000]).unwrap();
            image = tx.commit_bytes().unwrap();
        }
        let raw = Raw::new(&image);
        let chain = raw.chain(raw.find("Split").first);
        assert!(chain.windows(2).any(|pair| pair[1] != pair[0] + 1));
        let slots = raw.slots(raw.find("Split").first);
        let mut tx = edit(&image);
        for i in (0..12).filter(|i| i % 3 != 0) {
            tx.delete(&path(i)).unwrap();
        }
        let out = tx.commit_bytes().unwrap();
        // Two dot entries, then 21 slots for each file.
        for (n, &at) in slots.iter().enumerate() {
            let gone = (2..2 + 12 * 21).contains(&n) && (n - 2) / 21 % 3 != 0;
            assert_eq!(out[at], if gone { 0xe5 } else { image[at] }, "slot {n}");
            assert!(out[at + 1..at + 32] == image[at + 1..at + 32]);
        }
        let kept: Vec<_> = (0..12)
            .step_by(3)
            .map(|i| (path(i), vec![i as u8; 5000]))
            .collect();
        let kept: Vec<_> = kept.iter().map(|(k, v)| (k.as_str(), &v[..])).collect();
        check(&out, &kept);
    }
}
