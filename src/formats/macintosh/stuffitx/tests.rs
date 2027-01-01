// Made-up archives with stored streams.

use super::*;
use crate::compat::{Vec, vec};
use crate::formats::common::crc32::crc32;
use crate::formats::macintosh::resource_fork::ResourceFork;
use crate::{Container, Timestamp};

// Section 12, vector A.
pub(super) const ARCHIVE: &[u8] = b"StuffIt!\
    \xA1\x0A\x9B\xDD\x42\x15\x33\x99\x6F\xA9\xB7\x04\xCC\x61\x2E\x74\x78\x74\
    \x1D\x30\xCC\xEE\x6E\x64\x0C\x6B\x50\xA9\x8A\xB0\xA8\xE8\xE8\xF0\xE8\0\0\0\0\0\0\0\0\0\
    \0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\xF6\0\0\x80\0\x52\0\x80\x80\x7A\0\
    \0\0\x8A\xB4\x01\x48\x69\x5B\x02\x19\x61\x2E\x74\x78\x74\x02\x02\x02\xB1\x1B\xB1\x9A\x37\x55\x4B\x05\
    \x49\xCC\x9B\xB6\x02\x9B\x48\x65\x6C\x6C\x6F\x2C\x20\x53\x74\x75\x66\x66\x49\x74\x20\x58\x21\x0A\x02\x15\
    \xEF\x62\xF3\x1C\x02\x55";

#[derive(Default)]
pub(super) struct Writer {
    pub bytes: Vec<u8>,
    used: usize,
}

impl Writer {
    pub(super) fn bit(&mut self, bit: u32) {
        if self.used % 8 == 0 {
            self.bytes.push(0);
        }
        *self.bytes.last_mut().unwrap() |= (bit as u8) << (self.used % 8);
        self.used += 1;
    }

    pub(super) fn p2(&mut self, value: u64) {
        let value = value + 1;
        for _ in 1..value.count_ones() {
            self.bit(1);
        }
        self.bit(0);
        for at in 0..64 - value.leading_zeros() {
            self.bit((value >> at) as u32 & 1);
        }
    }

    pub(super) fn align(&mut self) {
        self.used = self.bytes.len() * 8;
    }

    pub(super) fn raw(&mut self, data: &[u8]) {
        self.align();
        self.bytes.extend_from_slice(data);
        self.align();
    }

    pub(super) fn element(
        &mut self,
        kind: u64,
        attributes: &[(u64, u64)],
        algorithms: &[(u64, u64)],
    ) {
        self.align();
        self.bit(1);
        self.p2(kind);
        for pairs in [attributes, algorithms] {
            for &(key, value) in pairs {
                self.p2(key);
                self.p2(value);
                if key == algorithm::ENCRYPTION && core::ptr::eq(pairs, algorithms) {
                    self.p2(32);
                }
            }
            self.p2(0);
        }
    }

    pub(super) fn stream(&mut self, data: &[u8]) {
        for block in data.chunks(1000) {
            self.align();
            self.p2(block.len() as u64);
            self.raw(block);
        }
        self.align();
        self.p2(0);
    }

    pub(super) fn data(&mut self, identifier: u64, data: &[u8]) {
        self.element(1, &[(1, identifier), (5, data.len() as u64)], &[(2, 0)]);
        self.stream(data);
        self.stream(&crc32(data).to_be_bytes());
    }

    pub(super) fn catalog(&mut self, identifier: u64, names: &[&str]) {
        let mut records = Self::default();
        for name in names {
            records.p2(1);
            records.p2(name.len() as u64);
            records.raw(name.as_bytes());
            records.p2(0);
            records.align();
        }
        let len = records.bytes.len() as u64;
        self.element(5, &[(1, identifier), (5, len)], &[]);
        self.stream(&records.bytes);
        self.stream(b"");
    }

    pub(super) fn entry(&mut self, kind: u64, identifier: u64, parent: u64, record: u64) {
        self.element(kind, &[(1, identifier), (2, parent), (7, record)], &[]);
    }

    pub(super) fn fork(&mut self, entry: u64, kind: u64, stream: u64, index: u64, len: u64) {
        self.element(3, &[(2, entry), (3, stream), (4, index), (5, len)], &[]);
        self.p2(kind);
    }

    pub(super) fn archive(self) -> Vec<u8> {
        [SIGNATURE, b"\xA1\x0A", &self.bytes].concat()
    }
}

fn read(archive: &[u8]) -> Members {
    open(archive, "x.sitx".into(), 5).unwrap()
}

fn files(members: &Members) -> Vec<(String, Vec<u8>)> {
    let mut found = Vec::new();
    members
        .visit(&mut |entry| {
            let path = entry.path.strip_prefix("x.sitx/").unwrap();
            found.push((path.into(), entry.data.to_vec()));
            Ok(true)
        })
        .unwrap();
    found
}

fn pairs(files: &[(&str, &[u8])]) -> Vec<(String, Vec<u8>)> {
    let pair = |&(path, data): &(&str, &[u8])| (path.into(), data.to_vec());
    files.iter().map(pair).collect()
}

// A resource fork with an empty map.
pub(super) fn resource_fork() -> Vec<u8> {
    let mut fork = vec![0; 286];
    fork[2] = 1;
    fork[6] = 1;
    fork[15] = 30;
    assert!(ResourceFork::is_valid(&fork));
    fork
}

#[test]
fn detects_the_root_element() {
    assert_eq!(ARCHIVE.len(), 136);
    assert!(is_stuffitx_archive(ARCHIVE));
    for cut in 0..10 {
        assert!(!is_stuffitx_archive(&ARCHIVE[..cut]));
    }
    assert!(!is_stuffitx_archive(
        b"StuffIt! is a program for the Macintosh"
    ));
    assert!(!is_stuffitx_archive(b"StuffIt (c)1997-1998 Aladdin"));
    assert!(!is_stuffitx_archive(b"StuffIt? No, thank you, not today."));
    assert!(is_stuffitx_archive(b"StuffIt?0123456789abcdef0123456789"));
    assert!(!is_stuffitx_archive(&[&b" "[..], ARCHIVE].concat()));
}

#[test]
fn walks_all_elements_of_the_vector() {
    let (_, mut bits) = root(ARCHIVE).unwrap();
    let list = &ARCHIVE[8..];
    let mut kinds = Vec::new();
    let mut streams = Vec::new();
    loop {
        match Item::read(list, &mut bits).unwrap() {
            Item::End => break,
            Item::Mark(_) => {}
            Item::Entry(element) => kinds.push(element.kind),
            Item::Fork(element, which) => {
                assert_eq!(which, 0);
                kinds.push(element.kind);
            }
            Item::Stream(element, stream) => {
                kinds.push(element.kind);
                streams.push((stream.contents(list), stream.checksum));
            }
        }
    }
    assert_eq!(kinds, [2, 5, 3, 1]);
    assert_eq!(streams.len(), 2);
    assert_eq!(streams[0].1, None);
    assert_eq!(streams[1].0, &b"Hello, StuffIt X!\n"[..]);
    assert_eq!(streams[1].1, Some(0xEF62_F31C));
}

#[test]
fn finds_archives_in_programs() {
    let mut program = vec![0u8; 5000];
    program[..2].copy_from_slice(b"MZ");
    program[100..108].copy_from_slice(SIGNATURE);
    program[200..210].copy_from_slice(&ARCHIVE[..10]);
    assert!(!is_stuffitx_self_extractor(&program));
    program.extend_from_slice(ARCHIVE);
    assert_eq!(find_archive(&program), Some(5000));
    assert!(!is_stuffitx_archive(&program));
    program[0] = 0;
    assert_eq!(find_archive(&program), None);
    // With recovery data.
    let packets = b"MZStuffIt!\xA1\x59\x05\xB1\0\0\0";
    assert!(is_stuffitx_self_extractor(packets));
    assert!(!is_stuffitx_self_extractor(&packets[..13]));
}

#[test]
fn reads_the_vector() {
    let members = read(ARCHIVE);
    assert_eq!(files(&members), pairs(&[("a.txt", b"Hello, StuffIt X!\n")]));
    assert_eq!(members.skipped_entries(), None);
    members
        .visit(&mut |entry| {
            let metadata = entry.metadata.unwrap();
            assert_eq!(metadata.modified, Some(Timestamp::utc(1_076_098_663)));
            assert_eq!(metadata.type_code, Some(*b"TEXT"));
            assert_eq!(metadata.creator_code, Some(*b"ttxt"));
            assert_eq!(metadata.mode.as_deref(), Some("-rw-r--r--"));
            assert_eq!(metadata.compression_method.as_deref(), Some("stored"));
            Ok(true)
        })
        .unwrap();
    // Behind a program, and with other data after it.
    let program = [&b"MZ"[..], &[0; 700], ARCHIVE, &[0; 20]].concat();
    assert_eq!(files(&read(&program)), files(&members));
}

#[test]
fn solid_streams_folders_and_shared_forks() {
    let resources = resource_fork();
    let mut list = Writer::default();
    list.entry(4, 2, 0, 0);
    list.entry(4, 3, 2, 1);
    list.entry(2, 4, 2, 2);
    list.entry(2, 5, 0, 3);
    list.entry(2, 6, 0, 4);
    list.entry(2, 7, 0, 5);
    // Forks may come before the catalog and in any order. Index 2 would be that
    // of the empty file.
    list.fork(5, 0, 9, 1, 5);
    list.fork(6, 0, 9, 1, 5);
    list.fork(4, 0, 9, 0, 3);
    list.catalog(1, &["d", "empty", "one", "two", "copy", "none"]);
    list.fork(5, 1, 9, 3, 286);
    list.fork(5, 3, 10, 0, 5);
    list.element(8, &[], &[]);
    // The thumbnail has a length of its own.
    list.data(10, b"a thumbnail");
    list.data(9, &[b"onetwo..", &resources[..]].concat());
    list.element(0, &[], &[]);
    let members = read(&list.archive());
    assert_eq!(
        files(&members),
        pairs(&[
            ("d/one", b"one"),
            ("two", b"two.."),
            ("two/..namedfork/rsrc", &resources),
            ("copy", b"two.."),
            ("none", b""),
        ])
    );
    assert_eq!(members.skipped_entries(), None);
    assert_eq!(members.empty_directories(), ["d/empty"]);
    assert_eq!(members.get_file("D/ONE"), Some(&b"one"[..]));
}

fn sections() -> Writer {
    let mut list = Writer::default();
    list.entry(4, 2, 0, 0);
    list.catalog(1, &["d"]);
    list.element(9, &[(6, 15), (7, 0)], &[]);
    list.element(5, &[(1, 15), (5, 15)], &[]);
    list.stream(b"\xE9\x1ATest Comment\x02");
    list.stream(b"");
    // A clue, and an index that nobody reads.
    list.element(6, &[(5, 2)], &[]);
    list.raw(&[0xA2; 2]);
    list.element(2, &[(1, 20), (2, 2), (6, 21), (7, 1)], &[]);
    list.element(2, &[(1, 22), (2, 2), (6, 21), (7, 0)], &[]);
    list.catalog(21, &["later", "last"]);
    list.fork(20, 0, 23, 0, 4);
    list.data(23, b"last");
    list.element(11, &[(1, 24), (5, 1)], &[]);
    list.stream(b"?");
    list.stream(b"");
    list.element(0, &[], &[]);
    list
}

#[test]
fn sections_and_their_catalogs() {
    let members = read(&sections().archive());
    let expected = pairs(&[("d/last", b"last"), ("d/later", b"")]);
    assert_eq!(files(&members), expected);
    assert_eq!(members.skipped_entries(), None);
    for k in [223, 247] {
        let packets = recovery::tests::wrap(&sections().bytes, k);
        let archive = [SIGNATURE, b"\xA1\x59\x05", &packets].concat();
        let members = read(&archive);
        assert_eq!(files(&members), expected);
        assert_eq!(members.skipped_entries(), None);
        let members = read(&archive[..20_000]);
        assert!(members.skipped_entries().unwrap().contains("cut off"));
    }
    let mut other = Writer::default();
    other.element(7, &[], &[(5, 1)]);
    other.p2(0);
    let archive = [SIGNATURE, &other.bytes].concat();
    assert!(is_stuffitx_archive(&archive));
    assert!(open(&archive, String::new(), 5).is_err());
}

#[test]
fn bad_members_do_not_hide_others() {
    let mut list = Writer::default();
    for (record, identifier) in (2..12).enumerate() {
        list.entry(2, identifier, 0, record as u64);
    }
    list.catalog(1, &["a", "b", "c", "d", "e", "f", "g", "h", "i", "j"]);
    for (entry, stream) in [
        (2, 20),
        (3, 21),
        (4, 22),
        (5, 23),
        (6, 24),
        (7, 25),
        (8, 26),
    ] {
        list.fork(entry, 0, stream, 0, 2);
    }
    // Two lengths for the same data, too little of it, and a damaged resource fork.
    list.fork(9, 0, 27, 0, 2);
    list.fork(8, 1, 27, 0, 1);
    list.fork(10, 0, 28, 0, 1);
    list.fork(11, 0, 29, 0, 2);
    list.fork(11, 1, 20, 0, 2);
    let packed = |list: &mut Writer, identifier, algorithms: &[(u64, u64)]| {
        list.element(1, &[(1, identifier), (5, 2)], algorithms);
        list.stream(b"ok");
        list.stream(b"\0\0\0\0");
    };
    packed(&mut list, 20, &[(2, 0)]);
    packed(&mut list, 21, &[(4, 0)]);
    packed(&mut list, 22, &[(1, 7)]);
    packed(&mut list, 23, &[(3, 0)]);
    packed(&mut list, 24, &[(3, 7)]);
    packed(&mut list, 25, &[(2, 1)]);
    // Stream 26 is missing.
    list.data(27, b"ok");
    list.data(28, b"ok");
    list.data(29, b"ok");
    list.element(0, &[], &[]);
    let members = read(&list.archive());
    assert_eq!(files(&members), pairs(&[("j", b"ok")]));
    assert_eq!(
        members.skipped_entries().as_deref(),
        Some("StuffIt X: 'a': checksum mismatch (and 9 more)")
    );

    let first_problem = |algorithms: &[(u64, u64)]| {
        let mut list = Writer::default();
        list.entry(2, 2, 0, 0);
        list.catalog(1, &["a"]);
        list.fork(2, 0, 3, 0, 2);
        packed(&mut list, 3, algorithms);
        list.element(0, &[], &[]);
        let members = read(&list.archive());
        assert!(files(&members).is_empty());
        members.skipped_entries().unwrap()
    };
    assert!(first_problem(&[(4, 0)]).contains("encrypted (AES)"));
    assert!(first_problem(&[(4, 3)]).contains("encrypted (RC4)"));
    assert!(first_problem(&[(1, 7)]).contains("JPEG"));
    assert!(first_problem(&[(3, 0)]).contains("dictionary"));
    assert!(first_problem(&[(3, 6)]).contains("TIFF"));
    assert!(first_problem(&[(3, 7)]).contains("WAV"));
    assert!(first_problem(&[(6, 0)]).contains("checksum mismatch"));
    assert!(first_problem(&[(9, 0)]).contains("property 9"));
}

#[test]
fn a_wrong_length_does_not_hide_other_files() {
    for (fork_len, stream_len) in [(1 << 40, 1 << 40), (2, 1 << 40)] {
        let mut list = Writer::default();
        list.entry(2, 2, 0, 0);
        list.entry(2, 3, 0, 1);
        list.catalog(1, &["a", "b"]);
        list.fork(2, 0, 20, 0, fork_len);
        list.fork(3, 0, 21, 0, 2);
        list.element(1, &[(1, 20), (5, stream_len)], &[]);
        list.stream(b"ok");
        list.stream(b"");
        list.data(21, b"ok");
        list.element(0, &[], &[]);
        let members = read(&list.archive());
        assert_eq!(files(&members), pairs(&[("b", b"ok")]));
        assert!(members.skipped_entries().unwrap().contains("'a'"));
    }
}

// What a stream states to unpack to is not used up if it ends early.
#[test]
fn only_decoded_bytes_of_a_failed_stream_count() {
    let len = crate::limits::BUDGET_FLOOR - 64;
    let mut list = Writer::default();
    list.entry(2, 2, 0, 0);
    list.entry(2, 3, 0, 1);
    list.catalog(1, &["a", "b"]);
    list.fork(2, 0, 20, 0, len);
    list.fork(3, 0, 21, 0, 2);
    list.element(1, &[(1, 20), (5, len)], &[]);
    list.stream(b"ok");
    list.stream(b"");
    list.data(21, b"ok");
    list.element(0, &[], &[]);
    let members = read(&list.archive());
    assert_eq!(files(&members), pairs(&[("b", b"ok")]));
    assert!(members.skipped_entries().unwrap().contains("'a'"));
}

// Each catalog takes what it decodes from the allowance of the next ones.
#[test]
#[cfg(feature = "edit")]
fn failed_catalogs_count() {
    use codecs::{Method, encode};

    const LEN: usize = 100_000;
    for (method, key) in [
        (Method::Brimstone, 0),
        (Method::Cyanide, 1),
        (Method::Darkhorse, 2),
        (Method::Deflate, 3),
        (Method::Blend, 4),
        (Method::Iron, 6),
    ] {
        let packed = encode(method, &[], &[0; LEN]).unwrap();
        let left = |count: u64| {
            let mut writer = Writer::default();
            for at in 1..=count {
                writer.element(2, &[(1, at), (6, at)], &[]);
                // One byte more than there is.
                writer.element(5, &[(1, at), (5, LEN as u64 + 1)], &[(1, key)]);
                writer.stream(&packed);
                writer.stream(b"");
            }
            writer.element(0, &[], &[]);
            let mut members = MemberList::new("StuffIt X", 0, BUDGET_RATIO);
            Contents::read(&writer.bytes, &mut BitReader::new(&writer.bytes))
                .deliver(&mut members, None)
                .unwrap();
            members.allowance()
        };
        let used = left(1) - left(4);
        assert!(
            (3 * LEN..3 * LEN + 2000).contains(&used),
            "{method:?} {used}"
        );
    }
}

#[test]
fn unknown_names_and_folders() {
    let mut list = Writer::default();
    list.entry(4, 2, 0, 0);
    list.entry(2, 3, 2, 1);
    // Its own parent, and a folder that comes later.
    list.entry(4, 4, 4, 2);
    list.entry(2, 5, 6, 3);
    list.entry(4, 6, 0, 4);
    list.element(5, &[(1, 1), (5, 9)], &[(4, 0)]);
    list.stream(&[7; 27]);
    list.stream(b"");
    list.element(0, &[], &[]);
    let members = read(&list.archive());
    let paths: Vec<String> = files(&members).into_iter().map(|file| file.0).collect();
    assert_eq!(paths, ["unnamed-2/unnamed-3", "unnamed-5"]);
    let why = members.skipped_entries().unwrap();
    assert!(why.contains("names and dates cannot be read: encrypted (AES)"));
}

#[test]
fn folders_nest_only_so_deep() {
    let mut list = Writer::default();
    for depth in 0..150 {
        list.entry(4, depth + 2, if depth == 0 { 0 } else { depth + 1 }, depth);
    }
    list.entry(2, 152, 151, 150);
    list.catalog(1, &["f"; 151]);
    list.element(0, &[], &[]);
    let members = read(&list.archive());
    assert_eq!(files(&members)[0].0.matches('/').count(), 49);
    assert!(members.skipped_entries().unwrap().contains("nested"));
}

#[test]
fn damaged_archives_do_no_harm() {
    let archive = sections().archive();
    for cut in 0..archive.len() {
        if let Ok(members) = open(&archive[..cut], "x.sitx".into(), 5) {
            assert!(members.skipped_entries().unwrap().contains("incomplete"));
        }
    }
    for original in [&archive[..], ARCHIVE] {
        for bit in 0..original.len() * 8 {
            let mut damaged = original.to_vec();
            damaged[bit / 8] ^= 1 << (bit % 8);
            let _ = open(&damaged, "x.sitx".into(), 5);
        }
    }
}

// Would take minutes if every stream were compared with every fork.
#[test]
fn streams_with_one_identifier() {
    const COUNT: usize = 60_000;
    let mut writer = Writer::default();
    writer.entry(2, 1, 0, 0);
    writer.entry(2, 2, 0, 1);
    writer.catalog(1, &["a", "b"]);
    writer.fork(1, 0, 5, 0, 3);
    writer.data(5, b"one");
    writer.data(5, b"two");
    writer.fork(2, 0, 3, 0, 0);
    for _ in 1..COUNT {
        writer.fork(2, 0, 3, 0, 0);
    }
    for _ in 0..COUNT {
        writer.data(3, b"");
    }
    writer.element(0, &[], &[]);
    let members = read(&writer.archive());
    assert_eq!(files(&members), pairs(&[("a", b"one"), ("b", b"")]));
}

#[test]
fn the_number_of_files_is_limited() {
    let mut writer = Writer::default();
    for _ in 0..=contents::MAX_ENTRIES {
        writer.element(2, &[], &[]);
    }
    writer.element(0, &[], &[]);
    let members = read(&writer.archive());
    assert_eq!(files(&members).len(), contents::MAX_ENTRIES);
    let problem = members.skipped_entries().unwrap();
    assert!(problem.contains("too many elements"), "{problem}");
}
