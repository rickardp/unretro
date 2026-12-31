// What only made-up archives have; `tests/stuffitx_edit.rs` has the rest.

use super::super::codecs::{Method, encode};
use super::super::tests::{Writer, resource_fork};
use super::*;
use crate::{EditTransaction, EntryType, Loader, VisitAction};

const NAME: &str = "x.sitx";
const METHODS: [Option<u64>; 8] = [
    None,
    Some(0),
    Some(1),
    Some(2),
    Some(3),
    Some(4),
    Some(5),
    Some(6),
];

fn edit(archive: &[u8]) -> EditTransaction {
    Loader::from_bytes(archive.to_vec(), NAME).edit().unwrap()
}

fn refused(archive: &[u8]) -> String {
    let error = Loader::from_bytes(archive.to_vec(), NAME).edit();
    error.err().expect("the archive is refused").to_string()
}

fn files(archive: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut found = Vec::new();
    let report = Loader::from_bytes(archive.to_vec(), NAME)
        .with_max_depth(1)
        .visit_with_report(EntryType::All, |entry| {
            let path = entry.path.strip_prefix("x.sitx/").unwrap();
            found.push((path.into(), entry.data.to_vec()));
            Ok(VisitAction::Handled)
        })
        .unwrap();
    assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
    found
}

fn pairs(files: &[(&str, &[u8])]) -> Vec<(String, Vec<u8>)> {
    let pair = |&(path, data): &(&str, &[u8])| (path.into(), data.to_vec());
    files.iter().map(pair).collect()
}

// The elements behind the root.
fn elements(archive: &[u8]) -> Vec<(Element, Vec<u8>)> {
    let list = &archive[SIGNATURE.len()..];
    let mut bits = root(archive).unwrap().1;
    let mut found = Vec::new();
    loop {
        let element = match Item::read(list, &mut bits).unwrap() {
            Item::End => return found,
            Item::Stream(element, stream) => (element, stream.contents(list).into_owned()),
            Item::Entry(element) | Item::Fork(element, _) | Item::Mark(element) => {
                (element, Vec::new())
            }
        };
        found.push(element);
    }
}

fn packed(
    writer: &mut Writer,
    identifier: u64,
    method: Option<u64>,
    filter: Option<u64>,
    plain: &[u8],
) {
    let filtered = match filter {
        Some(filter) if filters::can_apply(filter) => filters::apply(filter, plain.to_vec()),
        _ => plain.to_vec(),
    };
    let packed = encode(Method::from_key(method), &[], &filtered).unwrap_or(filtered);
    let mut algorithms = vec![(algorithm::CHECKSUM, 0)];
    algorithms.extend(filter.map(|filter| (algorithm::FILTER, filter)));
    algorithms.extend(method.map(|method| (algorithm::COMPRESSION, method)));
    writer.element(1, &[(1, identifier), (5, plain.len() as u64)], &algorithms);
    writer.stream(&packed);
    writer.stream(&crc32(plain).to_be_bytes());
}

// Two files, "a" and "b", in one stream, and "c" alone in another one.
fn archive(method: Option<u64>, filter: Option<u64>, contents: [&[u8]; 3]) -> Writer {
    let [a, b, c] = contents;
    let mut writer = Writer::default();
    for (record, identifier) in (2..5).enumerate() {
        writer.entry(kind::FILE, identifier, 0, record as u64);
    }
    writer.catalog(1, &["a", "b", "c"]);
    writer.fork(2, 0, 5, 0, a.len() as u64);
    // A gap, as an empty file leaves.
    writer.fork(3, 0, 5, 2, b.len() as u64);
    writer.fork(4, 0, 6, 0, c.len() as u64);
    writer.element(kind::BOUNDARY, &[], &[]);
    packed(&mut writer, 5, method, filter, &[a, b].concat());
    packed(&mut writer, 6, method, filter, c);
    writer
}

fn finish(mut writer: Writer) -> Vec<u8> {
    writer.element(kind::END, &[], &[]);
    writer.archive()
}

// Bytes that all filters change.
fn code(len: usize) -> Vec<u8> {
    let step = b"\x4E\xBA\0\x10\xE8\x20\x01\0\0\x90\x41\xFA\x01\0text ";
    step.iter().copied().cycle().take(len).collect()
}

#[test]
fn methods_and_filters_are_kept() {
    let (old, new) = (code(5000), code(70_001));
    for method in METHODS {
        for filter in [None, Some(2), Some(4), Some(6)] {
            let source = finish(archive(method, filter, [&old, b"the second", b"the third"]));
            assert_eq!(files(&source)[1].1, b"the second");
            let mut tx = edit(&source);
            tx.replace("a", &new[..]).unwrap();
            assert_eq!(tx.read("a").unwrap(), new);
            assert_eq!(tx.read("b").unwrap(), b"the second");
            let out = tx.commit_bytes().unwrap();
            let expected = [("a", &new[..]), ("b", b"the second"), ("c", b"the third")];
            assert_eq!(files(&out), pairs(&expected), "{method:?} {filter:?}");
            let (before, after) = (elements(&source), elements(&out));
            assert_eq!(before.len(), after.len());
            for (old, new) in before.iter().zip(&after) {
                assert_eq!(old.0.algorithms, new.0.algorithms);
                match old.0.attribute(attribute::IDENTIFIER) {
                    Some(5) => assert_ne!(old.1, new.1),
                    _ => assert_eq!(old.1, new.1),
                }
            }
        }
    }
}

#[test]
fn streams_that_cannot_be_packed_again_are_copied() {
    let text = b"text of a file";
    for (method, filter, why) in [
        (None, Some(0), "word list"),
        (Some(2), Some(1), "filter 1"),
        (None, Some(7), "filter 7"),
        (Some(7), None, "jpeg"),
        (Some(11), None, "png"),
        (Some(9), None, "unknown"),
    ] {
        let source = finish(archive(method, filter, [text, text, text]));
        let mut tx = edit(&source);
        for path in ["a", "b", "c"] {
            let error = tx.replace(path, &b"new"[..]).unwrap_err().to_string();
            assert!(error.contains(why) && error.contains(path), "{error}");
        }
        // The stream of the first two is still needed for one of them.
        tx.delete("a").unwrap();
        let error = tx.commit_bytes().unwrap_err().to_string();
        assert!(
            error.contains(why) && error.contains("other files"),
            "{error}"
        );
        let mut tx = edit(&source);
        tx.delete("c").unwrap();
        tx.add("new", &b"new"[..]).unwrap();
        let out = tx.commit_bytes().unwrap();
        let streams = |archive: &[u8]| -> Vec<_> {
            let elements = elements(archive).into_iter();
            elements.filter(|(e, _)| e.kind == kind::DATA).collect()
        };
        assert_eq!(streams(&source)[0], streams(&out)[0]);
        assert_eq!(streams(&out).len(), 2);
        let mut tx = edit(&source);
        tx.delete("a").unwrap();
        tx.delete("b").unwrap();
        let out = tx.commit_bytes().unwrap();
        assert_eq!(streams(&out), streams(&source)[1..]);
    }
}

#[test]
fn redundancy_layers_are_made_again() {
    for k in [223, 247] {
        let mut list = archive(Some(0), None, [b"one", b"two", b"three"]);
        list.element(kind::END, &[], &[]);
        let mut list = list.bytes;
        list.extend((0..k).map(|n| n as u8));
        let front = [SIGNATURE, b"\xA1\x59\x05"].concat();
        let source = [&front[..], &recovery::tests::wrap(&list, k)].concat();
        assert_eq!(files(&source).len(), 3);

        let long: Vec<u8> = (0..300_000u32)
            .map(|n| (n.wrapping_mul(n) >> 9) as u8)
            .collect();
        let mut tx = edit(&source);
        tx.replace("b", &long[..]).unwrap();
        tx.delete("c").unwrap();
        tx.add("d/e", &b"new"[..]).unwrap();
        assert_eq!(tx.read("a").unwrap(), b"one");
        let out = tx.commit_bytes().unwrap();
        let expected = [("a", &b"one"[..]), ("b", &long), ("d/e", b"new")];
        assert_eq!(files(&out), pairs(&expected));
        assert!(out.starts_with(&front));
        let packets = &out[front.len()..];
        assert_eq!(Layer::find(packets), Layer::find(&source[front.len()..]));
        // Opening checks all the parity bytes, and the end is as it was.
        let new = recovery::unwrap(packets).0;
        assert_eq!(new[new.len() - k..], list[list.len() - k..]);
        edit(&out);

        for at in [front.len(), source.len() - 2, source.len() - 200_000] {
            let mut damaged = source.clone();
            damaged[at] ^= 1;
            assert!(refused(&damaged).contains("recovery data"));
        }
        assert!(refused(&source[..source.len() - 1]).contains("recovery data"));
        assert!(refused(&[&source[..], b"tail"].concat()).contains("recovery data"));
    }
}

#[test]
fn unknown_and_damaged_parts_are_refused() {
    let base = || archive(None, None, [b"one", b"two", b"three"]);
    type Change = fn(&mut Writer);
    let cases: [(&str, Change); 18] = [
        ("receipts", |w| w.element(kind::RECEIPT, &[], &[])),
        ("unknown kind 13", |w| {
            w.element(13, &[], &[]);
            w.stream(b"x");
            w.stream(b"");
        }),
        ("encrypted", |w| {
            w.element(1, &[(1, 9), (5, 1)], &[(algorithm::ENCRYPTION, 0)]);
            w.stream(b"x");
            w.stream(b"");
        }),
        ("attribute 9", |w| {
            w.element(4, &[(1, 9), (7, 3), (9, 1)], &[])
        }),
        ("used twice", |w| w.entry(4, 2, 0, 3)),
        ("no record", |w| w.element(2, &[(1, 9)], &[])),
        ("records of the catalog", |w| w.entry(2, 9, 0, 4)),
        ("records of the catalog", |w| w.entry(2, 9, 0, 2)),
        ("catalog is damaged", |w| w.entry(2, 9, 0, 3)),
        ("behind their catalog", |w| w.entry(4, 9, 0, 3)),
        ("catalog is missing", |w| {
            w.element(4, &[(1, 9), (6, 8), (7, 0)], &[])
        }),
        ("folder is not", |w| w.entry(4, 9, 7, 3)),
        ("does not belong", |w| w.fork(9, 0, 6, 1, 1)),
        ("not in the archive", |w| w.fork(2, 1, 9, 0, 1)),
        ("two forks", |w| w.fork(2, 0, 6, 0, 5)),
        ("same data", |w| w.fork(2, 1, 6, 0, 4)),
        ("add up", |w| w.fork(2, 1, 6, 1, 4)),
        ("thumbnail shares", |w| w.fork(2, 3, 6, 1, 4)),
    ];
    for (why, change) in cases {
        let mut writer = base();
        change(&mut writer);
        let error = refused(&finish(writer));
        assert!(error.contains(why), "{error} but not {why}");
    }
    let whole = finish(base());
    assert!(refused(&whole[..whole.len() - 1]).contains("cut off"));
    // Behind the end only the reader knows what it is not.
    let mut tx = edit(&[&whole[..], b"tail"].concat());
    tx.delete("a").unwrap();
    assert!(tx.commit_bytes().unwrap().ends_with(b"\x02\x55tail"));
    let other = [SIGNATURE, b"\xA1\x99\x0A"].concat();
    assert!(refused(&other).contains("property"));
}

#[test]
fn forks_of_an_unknown_kind_keep_their_file() {
    let mut writer = archive(None, None, [b"one", b"two", b"three"]);
    writer.fork(4, 7, 9, 0, 4);
    writer.data(9, b"what");
    let source = finish(writer);
    let mut tx = edit(&source);
    assert!(tx.replace("c", &b"new"[..]).is_err());
    assert!(tx.delete("c").is_err());
    tx.replace("a", &b"new"[..]).unwrap();
    let out = tx.commit_bytes().unwrap();
    let find = |archive: &[u8]| elements(archive).pop().unwrap();
    assert_eq!(find(&source), find(&out));
}

#[test]
fn a_fork_of_an_unknown_kind_with_a_wrong_length_is_refused() {
    let shared = |lens: [u64; 2]| {
        let mut writer = Writer::default();
        writer.entry(kind::FILE, 2, 0, 0);
        writer.entry(kind::FILE, 3, 0, 1);
        writer.catalog(1, &["a", "b"]);
        writer.fork(2, 5, 9, 0, lens[0]);
        writer.fork(3, 0, 9, 1, lens[1]);
        writer.data(9, b"0123456789");
        finish(writer)
    };
    for lens in [
        [1000, 5],
        [1 << 63, 1 << 63],
        [u64::MAX - 1, 11],
        [4, 5],
        [0, 11],
    ] {
        assert!(refused(&shared(lens)).contains("add up"), "{lens:?}");
    }
    let mut tx = edit(&shared([5, 5]));
    assert_eq!(tx.read("b").unwrap(), b"56789");
    // The fork that it shares the stream with cannot be packed again.
    assert!(tx.replace("b", &b"new"[..]).is_err());
    tx.delete("b").unwrap();
    assert!(tx.commit_bytes().is_err());
}

#[test]
fn lengths_that_nothing_checks_do_not_overflow() {
    // Of a thumbnail, and of catalogs that no file refers to.
    let mut writer = archive(None, None, [b"one", b"two", b"three"]);
    writer.fork(4, THUMBNAIL, 9, 0, u64::MAX - 1);
    writer.data(9, b"thumbnail");
    for identifier in [20, 21] {
        writer.element(kind::CATALOG, &[(1, identifier), (5, u64::MAX - 1)], &[]);
        writer.stream(b"");
        writer.stream(b"");
    }
    let mut tx = edit(&finish(writer));
    tx.replace("a", &b"new"[..]).unwrap();
    assert!(tx.commit_bytes().unwrap_err().to_string().contains("limit"));
}

#[test]
fn an_index_that_lists_nothing_stays_empty() {
    let indexed = || {
        let mut writer = archive(None, None, [b"one", b"two", b"three"]);
        let content = index_content(&[]);
        writer.element(kind::INDEX, &[], &[(algorithm::CHECKSUM, 0)]);
        writer.stream(&content);
        writer.stream(&crc32(&content).to_be_bytes());
        writer
    };
    let index = |archive: &[u8]| {
        let elements = elements(archive);
        elements.into_iter().find(|(e, _)| e.kind == kind::INDEX)
    };
    let source = finish(indexed());
    let mut tx = edit(&source);
    tx.replace("a", &b"longer than before"[..]).unwrap();
    tx.add("d", &b"new"[..]).unwrap();
    let out = tx.commit_bytes().unwrap();
    assert_eq!(files(&out).len(), 4);
    assert_eq!(index(&out), index(&source));
    edit(&out);

    let changes: [fn(&mut Writer); 2] = [|w| w.fork(2, 1, 6, 0, 5), |w| w.data(9, b"more")];
    for change in changes {
        let mut writer = indexed();
        change(&mut writer);
        let error = refused(&finish(writer));
        assert!(error.contains("behind its index"), "{error}");
    }
}

#[test]
fn thumbnails_stay_with_their_image() {
    let mut writer = archive(None, None, [b"one", b"two", b"three"]);
    writer.fork(4, THUMBNAIL, 9, 0, 5);
    writer.data(9, b"thumbnail");
    let source = finish(writer);
    let thumbnail = |archive: &[u8]| {
        let elements = elements(archive);
        let data = elements.iter().find(|(e, _)| e.attribute(1) == Some(9))?;
        let fork = elements.iter().find(|(e, _)| e.attribute(3) == Some(9))?;
        Some((data.1.clone(), fork.0.attribute(attribute::LENGTH)))
    };
    assert_eq!(thumbnail(&source), Some((b"thumbnail".to_vec(), Some(5))));
    let mut tx = edit(&source);
    tx.replace("c", &b"another image"[..]).unwrap();
    let out = tx.commit_bytes().unwrap();
    assert_eq!(thumbnail(&out), Some((b"thumbnail".to_vec(), Some(13))));
    for empty in [false, true] {
        let mut tx = edit(&source);
        if empty {
            tx.replace("c", Vec::new()).unwrap();
        } else {
            tx.delete("c").unwrap();
        }
        let out = tx.commit_bytes().unwrap();
        assert_eq!(thumbnail(&out), None);
        assert_eq!(files(&out).len(), if empty { 3 } else { 2 });
    }
}

#[test]
fn files_that_share_contents_are_told_apart() {
    let mut writer = Writer::default();
    for (record, identifier) in (2..5).enumerate() {
        writer.entry(kind::FILE, identifier, 0, record as u64);
    }
    writer.catalog(1, &["a", "b", "c"]);
    for file in 2..5 {
        writer.fork(file, 0, 9, u64::from(file == 4), 4);
    }
    writer.data(9, b"sameelse");
    let source = finish(writer);
    let mut tx = edit(&source);
    tx.replace("a", &b"new"[..]).unwrap();
    let out = tx.commit_bytes().unwrap();
    let expected = [("a", &b"new"[..]), ("b", b"same"), ("c", b"else")];
    assert_eq!(files(&out), pairs(&expected));
    // With one of them left the stream stays as it is.
    let mut tx = edit(&source);
    tx.delete("b").unwrap();
    let out = tx.commit_bytes().unwrap();
    assert_eq!(elements(&source).last(), elements(&out).last());
    assert_eq!(files(&out), pairs(&[("a", b"same"), ("c", b"else")]));
}

#[test]
fn a_wrong_checksum_is_not_made_right() {
    let mut source = finish(archive(None, None, [b"one", b"two", b"three"]));
    let at = source.windows(6).position(|w| w == b"onetwo").unwrap();
    source[at] ^= 1;
    let mut tx = edit(&source);
    assert!(tx.read("b").unwrap_err().to_string().contains("checksum"));
    tx.replace("b", &b"new"[..]).unwrap();
    assert!(
        tx.commit_bytes()
            .unwrap_err()
            .to_string()
            .contains("checksum")
    );
    // Nothing of the damaged stream is needed, or all of it is copied.
    let mut tx = edit(&source);
    tx.replace("a", &b"1"[..]).unwrap();
    tx.replace("b", &b"2"[..]).unwrap();
    let out = tx.commit_bytes().unwrap();
    assert_eq!(
        files(&out),
        pairs(&[("a", b"1"), ("b", b"2"), ("c", b"three")])
    );
    let mut tx = edit(&source);
    tx.replace("c", &b"3"[..]).unwrap();
    assert!(tx.commit_bytes().is_ok());
}

#[test]
fn the_archive_grows_with_what_it_unpacks_to() {
    let source = finish(archive(Some(1), None, [b"one", b"two", b"three"]));
    let zeros = vec![0; 40 << 20];
    let mut tx = edit(&source);
    tx.replace("a", &zeros[..]).unwrap();
    let out = tx.commit_bytes().unwrap();
    assert!((40_000..50_000).contains(&out.len()), "{}", out.len());
    let found = files(&out);
    assert!(found[0].1 == zeros && found[2].1 == b"three");
    // The mark in the archive does not get in the way later.
    let mut tx = edit(&out);
    tx.replace("a", &b"small"[..]).unwrap();
    assert_eq!(files(&tx.commit_bytes().unwrap())[0].1, b"small");
}

#[test]
fn the_number_of_files_and_folders_is_limited() {
    let mut writer = Writer::default();
    let names = vec!["n"; MAX_ENTRIES];
    for record in 0..MAX_ENTRIES as u64 {
        writer.entry(kind::FOLDER, record + 2, 0, record);
    }
    writer.catalog(1, &names);
    let mut tx = edit(&finish(writer));
    tx.add("one more", Vec::new()).unwrap();
    assert!(tx.commit_bytes().is_err());

    let mut writer = Writer::default();
    for record in 0..=MAX_DEPTH as u64 {
        writer.entry(
            kind::FOLDER,
            record + 2,
            if record == 0 { 0 } else { record + 1 },
            record,
        );
    }
    writer.catalog(1, &names[..=MAX_DEPTH]);
    assert!(refused(&finish(writer)).contains("depth"));
    let source = finish(archive(None, None, [b"one", b"two", b"three"]));
    let folders = ["f"; MAX_DEPTH].join("/");
    let mut tx = edit(&source);
    tx.add(&std::format!("{folders}/file"), &b"x"[..]).unwrap();
    assert!(
        tx.add(&std::format!("{folders}/f/file"), &b"x"[..])
            .is_err()
    );
    assert!(tx.add_directory(&std::format!("{folders}/g")).is_err());
    let out = tx.commit_bytes().unwrap();
    assert_eq!(files(&out)[3].0.matches('/').count(), MAX_DEPTH);
}

#[test]
fn names_that_are_not_paths_are_kept() {
    let mut writer = Writer::default();
    for (record, identifier) in (2..5).enumerate() {
        writer.entry(kind::FILE, identifier, 0, record as u64);
    }
    writer.catalog(1, &["in/out", "", "plain"]);
    let source = finish(writer);
    let mut tx = edit(&source);
    tx.replace("in_out", &b"new"[..]).unwrap();
    // No way to call the one without a name.
    assert!(tx.replace("unnamed-3", &b"new"[..]).is_err());
    let out = tx.commit_bytes().unwrap();
    let catalog = |archive: &[u8]| {
        let elements = elements(archive);
        let catalog = elements.into_iter().find(|(e, _)| e.kind == kind::CATALOG);
        catalog.unwrap().1
    };
    assert_eq!(catalog(&source), catalog(&out));
}

#[test]
fn resource_forks_come_and_go() {
    let source = finish(archive(Some(0), None, [b"one", b"two", b"three"]));
    let resource = resource_fork();
    let mut tx = edit(&source);
    let fork = "a/..namedfork/rsrc";
    assert_eq!(tx.read(fork).unwrap(), b"");
    tx.add(fork, &resource[..]).unwrap();
    assert_eq!(tx.read(fork).unwrap(), resource);
    let out = tx.commit_bytes().unwrap();
    assert_eq!(files(&out)[1], (fork.into(), resource));
    let mut tx = edit(&out);
    tx.delete(fork).unwrap();
    let out = tx.commit_bytes().unwrap();
    assert_eq!(files(&out), files(&source));
    assert_eq!(elements(&out), elements(&source));
}
