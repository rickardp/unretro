//! `PackIt` edits, read back by an auditor written from `docs/packit/README.md`
//! and by `unar`.
#![cfg(all(feature = "edit", feature = "macintosh"))]
use std::process::Command;
use unretro::{
    EditErrorKind, EditLimits, EditTransaction, EntryType, Error, FileAttributes, Loader,
    Timestamp, VisitAction,
};

const NAME: &str = "a.pit";
const RSRC: &str = "/..namedfork/rsrc";
const VECTOR: &[u8] = include_bytes!("../testdata/packit/two-members.pit");
// Of the members of `VECTOR`.
const STORED: std::ops::Range<usize> = 0..107;
const CODED: std::ops::Range<usize> = 107..158;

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

fn be32(b: &[u8], at: usize) -> usize {
    u32::from_be_bytes(b[at..at + 4].try_into().unwrap()) as usize
}

fn crc(bytes: &[u8]) -> [u8; 2] {
    let crc = bytes.iter().fold(0u16, |crc, &byte| {
        (0..8).fold(crc ^ (u16::from(byte) << 8), |crc, _| {
            (crc << 1) ^ if crc & 0x8000 != 0 { 0x1021 } else { 0 }
        })
    });
    crc.to_be_bytes()
}

struct Member {
    coded: bool,
    header: Vec<u8>,
    data: Vec<u8>,
    rsrc: Vec<u8>,
    record: Vec<u8>,
}

impl Member {
    fn name(&self) -> &[u8] {
        &self.header[1..=usize::from(self.header[0])]
    }
}

struct Bits<'a>(&'a [u8], usize);

impl Bits<'_> {
    fn take(&mut self, count: usize) -> usize {
        (0..count).fold(0, |value, _| {
            let bit = (self.0[self.1 / 8] >> (7 - self.1 % 8)) & 1;
            self.1 += 1;
            value * 2 + usize::from(bit)
        })
    }
    // Leaves are below 256; a branch is 256 plus its place in `tree`.
    fn tree(&mut self, tree: &mut Vec<[usize; 2]>) -> usize {
        if self.take(1) == 1 {
            return self.take(8);
        }
        let at = tree.len();
        tree.push([0; 2]);
        tree[at] = [self.tree(tree), self.tree(tree)];
        256 + at
    }
}

// All members, whose checksums must hold, and what follows the end marker.
fn audit(bytes: &[u8]) -> (Vec<Member>, &[u8]) {
    let mut members = Vec::new();
    let mut at = 0;
    loop {
        let body = &bytes[at + 4..];
        let (plain, used) = match &bytes[at..at + 4] {
            b"PEnd" => return (members, body),
            b"PMag" => {
                let len = 96 + be32(body, 76) + be32(body, 80);
                (body[..len].to_vec(), len)
            }
            b"PMa4" => {
                let mut bits = Bits(body, 0);
                let mut tree = Vec::new();
                let root = bits.tree(&mut tree);
                let mut plain = Vec::new();
                let mut len = 94;
                while plain.len() < len {
                    let mut node = root;
                    while node >= 256 {
                        node = tree[node - 256][bits.take(1)];
                    }
                    plain.push(node as u8);
                    if plain.len() == 94 {
                        len = 96 + be32(&plain, 76) + be32(&plain, 80);
                    }
                }
                let used = bits.1.div_ceil(8);
                assert_eq!(bits.take(used * 8 - bits.1), 0, "unused bits");
                (plain, used)
            }
            marker => panic!("{marker:?}"),
        };
        let (header, forks) = plain.split_at(94);
        assert_eq!(crc(&header[..92]), header[92..]);
        let (forks, sum) = forks.split_at(forks.len() - 2);
        assert_eq!(crc(forks), sum);
        let (data, rsrc) = forks.split_at(be32(header, 76));
        members.push(Member {
            coded: &bytes[at..at + 4] == b"PMa4",
            header: header.to_vec(),
            data: data.to_vec(),
            rsrc: rsrc.to_vec(),
            record: bytes[at..at + 4 + used].to_vec(),
        });
        at += 4 + used;
    }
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

fn paths(bytes: &[u8]) -> Vec<String> {
    let mut paths = Vec::new();
    Loader::from_bytes(bytes.to_vec(), NAME)
        .with_max_depth(1)
        .visit(EntryType::All, |entry| {
            paths.push(entry.path.to_string());
            Ok(VisitAction::Handled)
        })
        .unwrap();
    paths
}

fn sidecar_fork(sidecar: &[u8]) -> &[u8] {
    let count = usize::from(u16::from_be_bytes([sidecar[24], sidecar[25]]));
    let entry = sidecar[26..].chunks_exact(12).take(count);
    let entry = entry.clone().find(|e| be32(e, 0) == 2).unwrap();
    &sidecar[be32(entry, 4)..][..be32(entry, 8)]
}

// Skipped where `unar` is not installed. Names must be plain ASCII.
fn independent(bytes: &[u8]) {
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
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stdout)
    );
    for member in audit(bytes).0 {
        let name = String::from_utf8(member.name().to_vec()).unwrap();
        if !member.data.is_empty() {
            assert_eq!(std::fs::read(out.join(&name)).unwrap(), member.data);
        }
        if !member.rsrc.is_empty() {
            let sidecar = std::fs::read(out.join(format!("{name}.rsrc"))).unwrap();
            assert_eq!(sidecar_fork(&sidecar), member.rsrc);
        }
    }
}

#[test]
fn replaced_forks_keep_the_method_and_the_rest_of_the_member() {
    let long = [noise(100_000), vec![7; 200_000]].concat();
    for data in [&b""[..], b"x", b"other text", &long] {
        let resource = fork(b"new");
        let mut tx = edit(VECTOR);
        tx.replace("a.txt", data).unwrap();
        tx.replace("b", data).unwrap();
        tx.replace(&format!("b{RSRC}"), &resource[..]).unwrap();
        assert_eq!(tx.read("a.txt").unwrap(), data);
        assert_eq!(tx.read(&format!("a.txt{RSRC}")).unwrap(), [1, 2]);
        assert_eq!(tx.read("b").unwrap(), data);
        assert_eq!(tx.read(&format!("b{RSRC}")).unwrap(), resource);
        let out = tx.commit_bytes().unwrap();
        let (old, new) = (audit(VECTOR).0, audit(&out).0);
        for ((old, new), rsrc) in old.iter().zip(&new).zip([&[1, 2][..], &resource]) {
            assert_eq!(new.coded, old.coded);
            assert_eq!(new.data, data);
            assert_eq!(new.rsrc, rsrc);
            assert_eq!(new.header[..76], old.header[..76]);
            assert_eq!(new.header[84..92], old.header[84..92]);
        }
        let mut again = edit(&out);
        assert_eq!(again.read("B").unwrap(), data);
        assert_eq!(kind(again.replace("c", b"")), EditErrorKind::NotFound);
        independent(&out);
    }
}

#[test]
fn untouched_members_and_trailing_bytes_are_copied() {
    let source = [VECTOR, b"tail"].concat();
    let out = commit(&source, |tx| tx.replace("a.txt", b"new").unwrap());
    let (members, tail) = audit(&out);
    assert_eq!(members[1].record, VECTOR[CODED]);
    assert_eq!(tail, b"tail");
    let out = commit(&source, |tx| tx.replace("b", b"new").unwrap());
    let (members, tail) = audit(&out);
    assert_eq!(members[0].record, VECTOR[STORED]);
    assert_eq!(tail, b"tail");
    // Nothing would be left to recognize the archive by.
    let mut tx = edit(&source);
    tx.delete("a.txt").unwrap();
    tx.delete("b").unwrap();
    assert!(tx.commit_bytes().is_err());
}

#[test]
fn members_and_forks_are_added_and_deleted() {
    let resource = fork(b"icons");
    let mut tx = edit(VECTOR);
    tx.delete("a.txt").unwrap();
    tx.add("Plain", b"some text").unwrap();
    tx.add("Empty", b"").unwrap();
    tx.add("Both", b"data").unwrap();
    tx.add(&format!("Both{RSRC}"), &resource[..]).unwrap();
    tx.add(&format!("b{RSRC}"), &resource[..]).unwrap();
    assert_eq!(kind(tx.read("a.txt")), EditErrorKind::NotFound);
    assert_eq!(
        kind(tx.read(&format!("a.txt{RSRC}"))),
        EditErrorKind::NotFound
    );
    assert_eq!(tx.read("Both").unwrap(), b"data");
    assert_eq!(tx.read(&format!("Both{RSRC}")).unwrap(), resource);
    let out = tx.commit_bytes().unwrap();
    let members = audit(&out).0;
    let found: Vec<_> = members
        .iter()
        .map(|m| (m.name(), m.coded, &m.data[..], &m.rsrc[..]))
        .collect();
    assert_eq!(
        found,
        [
            (&b"b"[..], true, &b"aaaabbc"[..], &resource[..]),
            (b"Plain", true, b"some text", b""),
            (b"Empty", true, b"", b""),
            (b"Both", true, b"data", &resource),
        ]
    );
    independent(&out);
    assert_eq!(
        paths(&out),
        [
            "a.pit/b",
            "a.pit/b/..namedfork/rsrc",
            "a.pit/Plain",
            "a.pit/Empty",
            "a.pit/Both",
            "a.pit/Both/..namedfork/rsrc"
        ]
    );
    let out = commit(&out, |tx| tx.delete(&format!("Both{RSRC}")).unwrap());
    let both = audit(&out).0.pop().unwrap();
    assert_eq!((&both.data[..], &both.rsrc[..]), (&b"data"[..], &b""[..]));

    // Next to stored members only, new ones are stored too.
    let stored = [&VECTOR[STORED], b"PEnd"].concat();
    let out = commit(&stored, |tx| tx.add("new", b"text").unwrap());
    let members = audit(&out).0;
    assert_eq!(members[0].record, VECTOR[STORED]);
    assert!(!members[1].coded);
    independent(&out);
}

#[test]
fn long_kept_forks_are_packed_again() {
    // More than is unpacked at a time.
    let (data, rsrc) = (noise(150_000), fork(&noise(70_000)));
    let whole = commit(VECTOR, |tx| {
        tx.add("long", &data[..]).unwrap();
        tx.add(&format!("long{RSRC}"), &rsrc[..]).unwrap();
    });
    let new = noise(1000);
    for (change, data, rsrc) in [
        (None, &data[..], &rsrc[..]),
        (Some("long".to_owned()), &new, &rsrc),
        (Some(format!("long{RSRC}")), &data, &new),
    ] {
        let out = commit(&whole, |tx| match &change {
            Some(path) => tx.replace(path, &new[..]).unwrap(),
            None => {
                let flags = FileAttributes::new().with_finder_flags(1);
                tx.set_attributes("long", &flags).unwrap();
            }
        });
        let (members, _) = audit(&out);
        assert!(members[2].coded);
        assert!(members[2].data == data && members[2].rsrc == rsrc);
        independent(&out);
    }
}

#[test]
fn stored_data_does_not_hide_the_format() {
    for (at, sign) in [
        (257, &b"ustar\0"[..]),
        (510, b"\x55\xAA"),
        (512, b"PM"),
        (1024, b"BD"),
        (1024, b"H+"),
        (32769, b"CD001"),
    ] {
        for name in ["x", "x.bin", "x.img", "x.tar", "x.sit"] {
            let mut data = vec![0; 40_000];
            // The first member starts with its marker and header.
            data[at - 98..at - 98 + sign.len()].copy_from_slice(sign);
            let mut tx = Loader::from_bytes(VECTOR.to_vec(), name).edit().unwrap();
            tx.replace("a.txt", data).unwrap();
            assert_eq!(
                unretro::detect_format(name, Some(&tx.commit_bytes().unwrap())),
                Some(unretro::ContainerFormat::PackIt),
                "{name}, {sign:?}"
            );
        }
    }
}

#[test]
fn an_emptied_archive_opens_again() {
    let empty = commit(VECTOR, |tx| {
        tx.delete("a.txt").unwrap();
        tx.delete("b").unwrap();
    });
    assert_eq!(empty, b"PEnd");
    assert!(paths(&empty).is_empty());
    let out = commit(&empty, |tx| tx.add("again", b"text").unwrap());
    assert_eq!(paths(&out), ["a.pit/again"]);
    independent(&out);
}

#[test]
fn finder_fields_and_dates_are_stored() {
    let all = FileAttributes::new()
        .with_type_creator(*b"APPL", *b"WILD")
        .with_finder_flags(0x2101)
        .with_created(Timestamp::local(600_000_000))
        .with_modified(Timestamp::local(700_000_000));
    let out = commit(VECTOR, |tx| {
        tx.set_attributes("a.txt", &all).unwrap();
        tx.replace_with("b", b"new", &all).unwrap();
        tx.add_with("c", b"text", &all).unwrap();
        tx.add(&format!("c{RSRC}"), fork(b"")).unwrap();
        tx.add("d", b"text").unwrap();
    });
    let members = audit(&out).0;
    for member in &members[..3] {
        assert_eq!(member.header[64..76], *b"APPLWILD\x21\x01\0\0");
        assert_eq!(be32(&member.header, 84), 600_000_000 + 2_082_844_800);
        assert_eq!(be32(&member.header, 88), 700_000_000 + 2_082_844_800);
    }
    assert_eq!(members[3].header[64..76], [0; 12]);
    assert_eq!(members[0].data, b"hello");
    assert_eq!(members[0].rsrc, [1, 2]);
    assert_eq!(members[1].data, b"new");
    independent(&out);
    let mut read = Vec::new();
    Loader::from_bytes(out, NAME)
        .with_max_depth(1)
        .visit(EntryType::All, |entry| {
            read.extend(entry.metadata.map(FileAttributes::from));
            Ok(VisitAction::Handled)
        })
        .unwrap();
    assert_eq!(read[..3], [all.clone(), all.clone(), all]);

    // One field of a coded member; its forks are packed again.
    let creator = FileAttributes::new().with_finder_flags(0);
    let out = commit(VECTOR, |tx| tx.set_attributes("b", &creator).unwrap());
    let members = audit(&out).0;
    let old = audit(VECTOR).0;
    assert_eq!(members[0].record, old[0].record);
    assert!(members[1].coded);
    assert_eq!(members[1].header[72..74], [0, 0]);
    assert_eq!(members[1].header[..72], old[1].header[..72]);
    assert_eq!(members[1].header[74..92], old[1].header[74..92]);
    assert_eq!(members[1].data, b"aaaabbc");
}

#[test]
fn attributes_the_format_does_not_hold_are_refused() {
    let new = FileAttributes::new;
    for bad in [
        new().with_mode(0o644),
        new().with_dos_attributes(1),
        new().with_modified(Timestamp::utc(700_000_000)),
        // Readers take 1980 for a clock that was not set.
        new().with_modified(Timestamp::local(315_532_800)),
        new().with_created(Timestamp::local(5_000_000_000)),
    ] {
        let mut tx = edit(VECTOR);
        let result = tx.set_attributes("b", &bad);
        assert_eq!(kind(result), EditErrorKind::UnsupportedMetadata, "{bad:?}");
        let result = tx.add_with("new", b"", &bad);
        assert_eq!(kind(result), EditErrorKind::UnsupportedMetadata, "{bad:?}");
        assert_eq!(tx.commit_bytes().unwrap(), VECTOR);
    }
    let flags = new().with_finder_flags(1);
    let result = edit(VECTOR).set_attributes(&format!("b{RSRC}"), &flags);
    assert_eq!(kind(result), EditErrorKind::UnsupportedMember);
}

#[test]
fn names_are_flat_mac_roman() {
    let mut tx = edit(VECTOR);
    let long = "n".repeat(64);
    for bad in [
        "a/b",
        "a:b",
        "tab\t",
        "日本",
        "e\u{301}",
        "..namedfork",
        &long,
    ] {
        assert_eq!(kind(tx.add(bad, b"")), EditErrorKind::InvalidPath, "{bad}");
    }
    let folder = tx.add_directory("folder");
    assert_eq!(kind(folder), EditErrorKind::UnsupportedMember);
    assert_eq!(kind(tx.add("A.TXT", b"")), EditErrorKind::AlreadyExists);
    let orphan = tx.add(&format!("nobody{RSRC}"), b"");
    assert_eq!(kind(orphan), EditErrorKind::NotFound);
    tx.add("Café ƒ", b"one").unwrap();
    tx.add(&long[1..], b"two").unwrap();
    let out = tx.commit_bytes().unwrap();
    let members = audit(&out).0;
    assert_eq!(members[2].name(), b"Caf\x8E \xC4");
    assert_eq!(members[3].name(), &long.as_bytes()[1..]);
    assert_eq!(edit(&out).read("CAFÉ ƒ").unwrap(), b"one");
}

fn stored_member(name: &[u8], data: &[u8]) -> Vec<u8> {
    let mut header = [0xAA; 94];
    header[0] = name.len() as u8;
    header[1..=name.len()].copy_from_slice(name);
    header[74..76].copy_from_slice(&[1, 0]);
    header[76..80].copy_from_slice(&(data.len() as u32).to_be_bytes());
    header[80..84].fill(0);
    let sum = crc(&header[..92]);
    header[92..].copy_from_slice(&sum);
    [b"PMag", &header[..], data, &crc(data)].concat()
}

#[test]
fn names_with_a_slash_are_found_as_readers_show_them() {
    let source = [
        stored_member(b"5/12 notes", b"one"),
        stored_member(b"same", b"two"),
        stored_member(b"same", b"three"),
        b"PEnd".to_vec(),
    ]
    .concat();
    assert_eq!(paths(&source)[0], "a.pit/5_12 notes");
    let mut tx = edit(&source);
    tx.replace("5_12 notes", b"changed").unwrap();
    // Two members of one name cannot be told apart.
    assert_eq!(kind(tx.replace("same", b"")), EditErrorKind::Ambiguous);
    let out = tx.commit_bytes().unwrap();
    let (old, new) = (audit(&source).0, audit(&out).0);
    assert_eq!(new[0].name(), b"5/12 notes");
    assert_eq!(new[0].data, b"changed");
    // The bytes behind the name and the locked field stay.
    assert_eq!(new[0].header[..76], old[0].header[..76]);
    assert_eq!(new[1].record, old[1].record);
    assert_eq!(new[2].record, old[2].record);
}

#[test]
fn damaged_and_encrypted_archives_are_refused() {
    let refused = |bytes: &[u8]| Loader::from_bytes(bytes.to_vec(), NAME).edit().is_err();
    for at in [20, 96, 107, 110, 158] {
        let mut damaged = VECTOR.to_vec();
        damaged[at] ^= 0x40;
        assert!(refused(&damaged), "{at}");
    }
    for cut in 1..VECTOR.len() {
        assert!(refused(&VECTOR[..cut]), "{cut}");
    }
    for (at, bit) in (0..VECTOR.len()).flat_map(|at| (0..8).map(move |bit| (at, bit))) {
        let mut damaged = VECTOR.to_vec();
        damaged[at] ^= 1 << bit;
        let Ok(mut tx) = Loader::from_bytes(damaged, NAME).edit() else {
            continue;
        };
        // Only the checksum of the forks is wrong.
        assert!((98..107).contains(&at) || at >= 111, "{at}");
        let _ = tx.replace("b", b"new");
        tx.add("c", b"new").unwrap();
        tx.commit_bytes().unwrap();
    }
    assert!(refused(b"PMa5 whatever this is"));
    let mixed = [&VECTOR[STORED], b"PMa6 whatever this is"].concat();
    assert!(refused(&mixed));
}

#[test]
fn a_member_with_a_wrong_checksum_is_kept_or_deleted() {
    let mut damaged = VECTOR.to_vec();
    damaged[98] ^= 1;
    let mut tx = edit(&damaged);
    assert!(tx.read("a.txt").is_err());
    for path in ["a.txt", "a.txt/..namedfork/rsrc"] {
        assert_eq!(
            kind(tx.replace(path, b"")),
            EditErrorKind::UnsupportedMember
        );
    }
    let flags = FileAttributes::new().with_finder_flags(1);
    let result = tx.set_attributes("a.txt", &flags);
    assert_eq!(kind(result), EditErrorKind::UnsupportedMember);
    let result = tx.delete(&format!("a.txt{RSRC}"));
    assert_eq!(kind(result), EditErrorKind::UnsupportedMember);
    tx.replace("b", b"new").unwrap();
    let out = tx.commit_bytes().unwrap();
    assert_eq!(out[STORED], damaged[STORED]);
    let out = commit(&out, |tx| tx.delete("a.txt").unwrap());
    let members = audit(&out).0;
    assert_eq!(members.len(), 1);
    assert_eq!(members[0].data, b"new");
}

#[test]
fn transaction_limits_apply() {
    let limited = |set: fn(&mut EditLimits)| {
        let mut limits = EditLimits::default();
        set(&mut limits);
        Loader::from_bytes(VECTOR.to_vec(), NAME).edit_with_limits(limits)
    };
    let hit = EditErrorKind::ResourceLimit;
    // Two members with two forks each.
    assert_eq!(kind(limited(|limits| limits.max_members = 3)), hit);
    assert_eq!(kind(limited(|limits| limits.max_name_bytes = 20)), hit);
    let mut tx = limited(|limits| limits.max_members = 4).unwrap();
    assert_eq!(kind(tx.add("c", b"")), hit);
    let mut tx = limited(|limits| limits.max_retained_bytes = 5).unwrap();
    // Seven bytes unpacked; stored forks are not copied.
    assert_eq!(kind(tx.read("b")), hit);
    assert_eq!(kind(tx.replace("a.txt", b"123456")), hit);
    let mut tx = limited(|limits| limits.max_output_bytes = 200).unwrap();
    tx.replace("a.txt", noise(100)).unwrap();
    assert_eq!(kind(tx.commit_bytes()), hit);
}

#[test]
fn highly_compressible_forks_stay_within_the_limits_of_the_reader() {
    // One bit per byte is the reader's largest ratio.
    let zeros = vec![0; 40 << 20];
    let out = commit(VECTOR, |tx| tx.replace("b", &zeros[..]).unwrap());
    assert!(out.len() < 6 << 20);
    assert_eq!(edit(&out).read("b").unwrap(), zeros);
    assert_eq!(paths(&out), ["a.pit/a.txt", "a.pit/b"]);
}

fn macbinary(data: &[u8]) -> Vec<u8> {
    let mut bytes = vec![0; 128];
    bytes[1] = 5;
    bytes[2..7].copy_from_slice(b"Files");
    bytes[65..73].copy_from_slice(b"PIT PIT ");
    bytes[83..87].copy_from_slice(&(data.len() as u32).to_be_bytes());
    bytes[122..124].copy_from_slice(&[129, 129]);
    let sum = crc(&bytes[..124]);
    bytes[124..126].copy_from_slice(&sum);
    bytes.extend(data);
    bytes.resize(bytes.len().next_multiple_of(128), 0);
    bytes
}

fn binhex(data: &[u8]) -> Vec<u8> {
    const ALPHABET: &[u8; 64] =
        b"!\"#$%&'()*+,-012345689@ABCDEFGHIJKLMNPQRSTUVXYZ[`abcdefhijklmpqr";
    let mut header = b"\x05Files\0PIT PIT \0\0".to_vec();
    header.extend((data.len() as u32).to_be_bytes());
    header.extend([0; 4]);
    let mut plain = Vec::new();
    for part in [&header[..], data, b""] {
        plain.extend(part);
        plain.extend(crc(part));
    }
    let mut bits = Vec::new();
    for byte in plain {
        let escaped: &[u8] = if byte == 0x90 { &[0x90, 0] } else { &[byte] };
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
fn archives_in_macbinary_and_binhex_are_edited() {
    for (bytes, name) in [
        (macbinary(VECTOR), "files.bin"),
        (binhex(VECTOR), "files.hqx"),
    ] {
        let mut tx = Loader::from_bytes(bytes, name).edit().unwrap();
        let mut inner = tx.container("Files").unwrap();
        inner.delete("a.txt").unwrap();
        inner.replace("b", b"new").unwrap();
        inner.add("c", b"added").unwrap();
        assert_eq!(inner.read("b").unwrap(), b"new");
        let out = tx.commit_bytes().unwrap();
        let tx = Loader::from_bytes(out, name).edit().unwrap();
        let members = tx.read("Files").unwrap();
        let members = audit(&members).0;
        let found: Vec<_> = members.iter().map(|m| (m.name(), &m.data[..])).collect();
        assert_eq!(found, [(&b"b"[..], &b"new"[..]), (b"c", b"added")]);
    }
}

// The archive itself, or the data fork of a MacBinary or BinHex file and its
// name. `None` for anything else.
fn packit_in(bytes: &[u8]) -> Option<(Vec<u8>, Option<String>)> {
    if bytes.starts_with(b"PMa") {
        return Some((bytes.to_vec(), None));
    }
    let owner = paths(bytes).into_iter().next()?;
    let owner = owner.strip_prefix("a.pit/")?.to_owned();
    let tx = Loader::from_bytes(bytes.to_vec(), NAME).edit().ok()?;
    let data = tx.read(&owner).ok()?;
    data.starts_with(b"PMa").then_some((data, Some(owner)))
}

// Real archives, bare or in MacBinary or BinHex, in `mac-classic/packit` of the
// samples repository: one member replaced, one deleted, one added.
#[test]
fn real_archives_survive_edits() {
    let Some(samples) = std::env::var_os("UNRETRO_SAMPLES") else {
        eprintln!("skipped: set UNRETRO_SAMPLES to check real archives");
        return;
    };
    let folder = std::path::Path::new(&samples).join("mac-classic/packit");
    let Ok(files) = std::fs::read_dir(&folder) else {
        eprintln!("skipped: no {}", folder.display());
        return;
    };
    let (mut archives, mut count) = (0, [0, 0]);
    for file in files {
        let path = file.unwrap().path();
        if !path.is_file() {
            continue;
        }
        let bytes = std::fs::read(&path).unwrap();
        let Some((archive, owner)) = packit_in(&bytes) else {
            continue;
        };
        if Loader::from_bytes(archive.clone(), NAME).edit().is_err() {
            eprintln!("cannot be edited: {}", path.display());
            continue;
        }
        let old = audit(&archive).0;
        let names: Vec<_> = paths(&archive)
            .into_iter()
            .filter(|path| !path.ends_with(RSRC))
            .map(|path| path["a.pit/".len()..].to_owned())
            .collect();
        assert_eq!(names.len(), old.len());
        let unique = |name: &String| {
            let name = name.to_lowercase();
            names.iter().filter(|n| n.to_lowercase() == name).count() == 1
        };
        let first = names.iter().position(unique).unwrap();
        let last = names.iter().rposition(unique).filter(|&i| i != first);
        let text = b"Other content.\r".repeat(1000);
        let mut tx = Loader::from_bytes(bytes, NAME).edit().unwrap();
        macro_rules! change {
            ($archive:expr) => {{
                let archive = $archive;
                archive.replace(&names[first], &text[..]).unwrap();
                archive.add("Added by unretro", b"new file").unwrap();
                if let Some(last) = last {
                    archive.delete(&names[last]).unwrap();
                }
                assert_eq!(archive.read(&names[first]).unwrap(), text);
            }};
        }
        match &owner {
            Some(owner) => change!(&mut tx.container(owner).unwrap()),
            None => change!(&mut tx),
        }
        let out = tx.commit_bytes().unwrap();
        let (out, _) = packit_in(&out).unwrap();
        let (new, tail) = audit(&out);
        assert!(tail.is_empty());
        let mut new = new.into_iter();
        for (i, old) in old.iter().enumerate() {
            if Some(i) == last {
                continue;
            }
            let new = new.next().unwrap();
            count[usize::from(old.coded)] += 1;
            if i == first {
                assert_eq!(new.data, text);
                assert_eq!(new.rsrc, old.rsrc);
                assert_eq!(new.coded, old.coded);
                assert_eq!(new.header[..76], old.header[..76]);
                assert_eq!(new.header[84..92], old.header[84..92]);
            } else {
                assert!(new.record == old.record, "{}", path.display());
            }
        }
        let added = new.next().unwrap();
        assert_eq!(added.data, b"new file");
        assert_eq!(added.coded, old.iter().any(|member| member.coded));
        assert!(new.next().is_none());
        archives += 1;
    }
    eprintln!("{archives} archives; {count:?} stored and coded members kept");
    assert_ne!(archives, 0);
}
