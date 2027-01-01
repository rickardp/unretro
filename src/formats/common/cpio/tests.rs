use super::*;
use crate::compat::{ToString, vec};

struct File<'a> {
    name: &'a [u8],
    mode: u32,
    ino: u64,
    nlink: u64,
    data: &'a [u8],
    check: Option<u32>,
}

const PLAIN: File<'_> = File {
    name: b"file",
    mode: 0o100_644,
    ino: 1,
    nlink: 1,
    data: b"data",
    check: None,
};

const ALL: [Variant; 5] = [
    Variant::BinaryLe,
    Variant::BinaryBe,
    Variant::Odc,
    Variant::Newc,
    Variant::Crc,
];

fn record(variant: Variant, file: &File<'_>) -> Vec<u8> {
    let name_size = file.name.len() as u64 + 1;
    let (mode, size) = (u64::from(file.mode), file.data.len() as u64);
    let check = if variant == Variant::Crc {
        file.check.unwrap_or_else(|| byte_sum(file.data))
    } else {
        0
    };
    let mut out = match variant {
        Variant::BinaryLe | Variant::BinaryBe => [
            0o070_707,
            0,
            file.ino,
            mode,
            0,
            0,
            file.nlink,
            0,
            981_173_106 >> 16,
            981_173_106 & 0xffff,
            name_size,
            size >> 16,
            size & 0xffff,
        ]
        .iter()
        .flat_map(|&word| {
            let word = word as u16;
            if variant == Variant::BinaryLe {
                word.to_le_bytes()
            } else {
                word.to_be_bytes()
            }
        })
        .collect(),
        Variant::Odc => format!(
            "070707000000{:06o}{mode:06o}000000000000{:06o}000000{:011o}{name_size:06o}{size:011o}",
            file.ino, file.nlink, 981_173_106
        )
        .into_bytes(),
        Variant::Newc | Variant::Crc => format!(
            "07070{}{:08x}{mode:08x}{:08x}{:08x}{:08x}{:08x}{size:08x}{:032x}{name_size:08x}{check:08x}",
            if variant == Variant::Crc { 2 } else { 1 },
            file.ino,
            0,
            0,
            file.nlink,
            981_173_106,
            0
        )
        .into_bytes(),
    };
    let align = variant.alignment();
    out.extend_from_slice(file.name);
    out.push(0);
    out.resize(out.len().next_multiple_of(align), 0);
    out.extend_from_slice(file.data);
    out.resize(out.len().next_multiple_of(align), 0);
    out
}

fn trailer(variant: Variant) -> Vec<u8> {
    record(
        variant,
        &File {
            name: TRAILER,
            mode: 0,
            data: b"",
            ..PLAIN
        },
    )
}

fn archive(variant: Variant, files: &[File<'_>]) -> Vec<u8> {
    let mut out: Vec<u8> = files.iter().flat_map(|f| record(variant, f)).collect();
    out.extend(trailer(variant));
    out.resize(out.len().next_multiple_of(512), 0);
    out
}

fn open(data: &[u8]) -> CpioContainer<Vec<u8>> {
    CpioContainer::from_bytes(data.to_vec(), "a".to_string(), 1).unwrap()
}

fn content<'a, D: AsRef<[u8]>>(container: &'a CpioContainer<D>, entry: &CpioEntry) -> &'a [u8] {
    &container.input.as_ref()[entry.content.clone().unwrap()]
}

fn listing(container: &CpioContainer<Vec<u8>>) -> Vec<(&str, &[u8])> {
    container
        .listing
        .entries
        .iter()
        .map(|entry| (entry.path.as_str(), content(container, entry)))
        .collect()
}

#[test]
fn every_variant_lists_names_data_and_metadata() {
    for variant in ALL {
        let data = archive(
            variant,
            &[
                File {
                    name: b".",
                    mode: 0o040_755,
                    data: b"",
                    ..PLAIN
                },
                PLAIN,
                File {
                    name: b"dir/odd",
                    mode: 0o104_750,
                    data: b"12345",
                    ..PLAIN
                },
                File {
                    name: b"dir/link",
                    mode: 0o120_777,
                    ..PLAIN
                },
                File {
                    name: b"hollow",
                    mode: 0o040_755,
                    data: b"",
                    ..PLAIN
                },
            ],
        );
        assert!(is_cpio_archive(&data), "{variant:?}");
        let container = open(&data);
        assert_eq!(
            listing(&container),
            [("dir/odd", b"12345".as_slice()), ("file", b"data")],
            "{variant:?}"
        );
        assert_eq!(container.skipped_entries(), None);
        assert_eq!(container.empty_directories(), ["hollow"]);
        let metadata = &container.listing.entries[0].metadata;
        assert_eq!(metadata.mode.as_deref(), Some("-rwsr-x---"));
        assert_eq!(metadata.modified, Some(Timestamp::utc(981_173_106)));
        assert_eq!(container.get_file("./file"), Some(b"data".as_slice()));

        let empty = archive(variant, &[]);
        assert!(is_cpio_archive(&empty));
        assert!(open(&empty).listing.entries.is_empty());
    }
}

// The data comes with the last name, as bsdcpio writes it, or with the first.
#[test]
fn names_of_one_file_share_its_data() {
    let link = |name, data| File {
        name,
        ino: 7,
        nlink: 3,
        data,
        ..PLAIN
    };
    for files in [
        [link(b"a", b""), link(b"b", b""), link(b"c", b"shared")],
        [link(b"a", b"shared"), link(b"b", b""), link(b"c", b"")],
    ] {
        for variant in [Variant::Newc, Variant::Crc] {
            let container = open(&archive(variant, &files));
            let data = b"shared".as_slice();
            assert_eq!(listing(&container), [("a", data), ("b", data), ("c", data)]);
            assert_eq!(container.skipped_entries(), None);
        }
    }
    // The old formats repeat the data, and an inode number may be reused.
    let files = [link(b"a", b""), link(b"b", b"other")];
    let container = open(&archive(Variant::Odc, &files));
    assert_eq!(listing(&container)[0], ("a", b"".as_slice()));
    let single = |name, data| File {
        nlink: 1,
        ..link(name, data)
    };
    let files = [single(b"a", b""), single(b"b", b"other")];
    let container = open(&archive(Variant::Newc, &files));
    assert_eq!(listing(&container)[0], ("a", b"".as_slice()));
    // A file that is empty under all of its names.
    let files = [link(b"a", b""), link(b"b", b"")];
    let container = open(&archive(Variant::Newc, &files));
    assert_eq!(listing(&container).len(), 2);
    assert_eq!(container.skipped_entries(), None);
}

#[test]
fn links_cannot_multiply_the_output_without_bound() {
    let data = vec![b'x'; 1 << 20];
    let mut names: Vec<_> = (0..5000).map(|i| format!("{i}").into_bytes()).collect();
    names.sort();
    let mut files: Vec<_> = names
        .iter()
        .map(|name| File {
            name,
            nlink: 9,
            data: b"",
            ..PLAIN
        })
        .collect();
    files.push(File {
        name: b"zz",
        nlink: 9,
        data: &data,
        ..PLAIN
    });
    let container = open(&archive(Variant::Newc, &files));
    let total: usize = listing(&container).iter().map(|(_, data)| data.len()).sum();
    assert!(total as u64 <= crate::MAX_DECOMPRESSED_SIZE + data.len() as u64);
    assert!(container.listing.entries.len() < 5001);
    assert!(container.skipped_entries().unwrap().contains("size budget"));
}

#[test]
fn a_wrong_checksum_withholds_the_file_and_its_links() {
    let files = [
        File {
            name: b"bad",
            nlink: 2,
            check: Some(1),
            ..PLAIN
        },
        File {
            name: b"link",
            nlink: 2,
            data: b"",
            ..PLAIN
        },
        File {
            name: b"good",
            ino: 2,
            ..PLAIN
        },
    ];
    let container = open(&archive(Variant::Crc, &files));
    assert_eq!(listing(&container), [("good", b"data".as_slice())]);
    let skipped = container.skipped_entries().unwrap();
    assert!(skipped.contains("'bad': checksum mismatch"), "{skipped}");
    assert!(skipped.contains("1 more"), "{skipped}");
}

#[test]
fn archives_that_follow_one_another_are_read_as_one() {
    let other = File {
        name: b"later",
        ..PLAIN
    };
    let mut data = archive(Variant::Newc, &[PLAIN]);
    data.extend(archive(Variant::Newc, &[other]));
    let container = open(&data);
    assert_eq!(listing(&container).len(), 2);
    assert_eq!(container.skipped_entries(), None);

    let mut data = archive(Variant::Newc, &[PLAIN]);
    data.extend(b"\x1f\x8b\x08 something else");
    let container = open(&data);
    assert_eq!(listing(&container).len(), 1);
    assert!(
        container
            .skipped_entries()
            .unwrap()
            .contains("not part of it")
    );
}

#[test]
fn damage_keeps_what_was_read_and_never_panics() {
    for variant in ALL {
        let whole = archive(
            variant,
            &[
                PLAIN,
                File {
                    name: b"second",
                    nlink: 2,
                    data: b"",
                    ..PLAIN
                },
            ],
        );
        let first = record(variant, &PLAIN).len();
        let end = whole.len() - whole.iter().rev().take_while(|&&b| b == 0).count();
        for len in 0..end {
            let result = CpioContainer::from_bytes(&whole[..len], String::new(), 1);
            if len < first - 3 {
                assert!(result.is_err(), "{variant:?} {len}");
            } else if len >= first {
                let container = result.unwrap();
                assert_eq!(content(&container, &container.listing.entries[0]), b"data");
                assert!(container.skipped_entries().is_some(), "{variant:?} {len}");
            }
        }
        for at in 0..end {
            for bits in [0x01, 0x80, 0xff] {
                let mut data = whole.clone();
                data[at] ^= bits;
                let _ = is_cpio_archive(&data);
                let _ = CpioContainer::from_bytes(data.as_slice(), String::new(), 1);
            }
        }
    }
}

#[test]
fn detection_wants_a_plausible_name() {
    assert!(!is_cpio_archive(b""));
    assert!(!is_cpio_archive(b"070701 is not a header"));
    assert!(!is_cpio_archive(&[0xc7, 0x71]));
    let mut noise = vec![0x55; 4096];
    noise[..2].copy_from_slice(&[0xc7, 0x71]);
    assert!(!is_cpio_archive(&noise));
    let named = |name| {
        let file = File { name, ..PLAIN };
        is_cpio_archive(&archive(Variant::BinaryLe, &[file]))
    };
    assert!(named("n\u{e4}me".as_bytes()));
    assert!(!named(b"new\nline"));
    assert!(!named(b""));
    assert!(named(b"dir/Icon\r"));
    for variant in [Variant::Odc, Variant::Newc] {
        let file = File {
            name: b"new\nline",
            ..PLAIN
        };
        assert!(is_cpio_archive(&archive(variant, &[file])));
    }
}

// An input that can be read only in places, as decoded data can be.
struct Patchy<'a> {
    data: &'a [u8],
    bad: Range<usize>,
    reads: Locked<Vec<Range<usize>>>,
}

impl Input for Patchy<'_> {
    fn len(&self) -> usize {
        self.data.len()
    }

    fn read(&self, range: Range<usize>) -> Result<Cow<'_, [u8]>> {
        self.reads.with(|reads| reads.push(range.clone()));
        if range.start < self.bad.end && self.bad.start < range.end {
            return Err(Error::decompression("bad chunk"));
        }
        Ok(Cow::Owned(self.data[range].to_vec()))
    }
}

#[test]
fn data_is_read_in_order_and_only_when_visited() {
    let link = |name, data| File {
        name,
        ino: 7,
        nlink: 2,
        data,
        ..PLAIN
    };
    let files = [
        link(b"z", b""),
        File {
            name: b"b",
            data: b"unreadable",
            ..PLAIN
        },
        link(b"y", b"shared"),
        File {
            name: b"a",
            data: b"last",
            ..PLAIN
        },
    ];
    let data = archive(Variant::Newc, &files);
    let find = |text: &[u8]| data.windows(text.len()).position(|w| w == text).unwrap();
    let bad = find(b"unreadable");
    let input = Patchy {
        data: &data,
        bad: bad..bad + 1,
        reads: Locked::default(),
    };
    let container = CpioContainer::from_bytes(input, "a".to_string(), 1).unwrap();
    assert_eq!(container.skipped_entries(), None);
    container.input.reads.with(Vec::clear);
    for _ in 0..2 {
        let mut seen = Vec::new();
        container
            .visit(&mut |entry| {
                seen.push((entry.path.to_string(), entry.data.to_vec()));
                Ok(true)
            })
            .unwrap();
        let shared = b"shared".to_vec();
        assert_eq!(
            seen,
            [
                ("a/y".to_string(), shared.clone()),
                ("a/z".to_string(), shared),
                ("a/a".to_string(), b"last".to_vec())
            ]
        );
        // The names of one file take a single read.
        let reads = container.input.reads.with(core::mem::take);
        let starts: Vec<_> = reads.iter().map(|range| range.start).collect();
        assert_eq!(starts, [bad, find(b"shared"), find(b"last")]);
        assert_eq!(
            container.skipped_entries().unwrap(),
            format!("{}", entry_error("b", "bad chunk"))
        );
    }
    #[cfg(any(feature = "macintosh", feature = "dos"))]
    {
        assert!(container.has_file("B"));
        assert_eq!(container.read_file("B"), None);
        assert_eq!(container.read_file("Z").as_deref(), Some(&b"shared"[..]));
    }
}
