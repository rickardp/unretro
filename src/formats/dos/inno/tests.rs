use super::chunk::{Checksum, Filter, Packed};
use super::digest::{sha1, sha256};
use super::records::{Language, Reader};
use super::version::identify;
use super::*;

macro_rules! fixture {
    ($name:literal) => {
        include_bytes!(concat!("../../../../testdata/inno/", $name)).as_slice()
    };
}

const PROGRAMS: [&[u8]; 6] = [
    fixture!("zlib-1.2.5.exe"),
    fixture!("win16-1.2.10.exe"),
    fixture!("bzip2-3.0.5.exe"),
    fixture!("lzma2-5.6.0-unicode.exe"),
    fixture!("zstd-7.2.0.exe"),
    fixture!("lzma-4.2.6.exe"),
];

fn long(text: &str) -> Vec<u8> {
    let mut identifier = text.as_bytes().to_vec();
    identifier.resize(64, 0);
    identifier
}

fn layout(version: [u16; 4], unicode: bool) -> Layout {
    Layout {
        version,
        isx: false,
        unicode,
        bits16: false,
    }
}

fn open(data: &[u8], sibling: &dyn Fn(&str) -> Option<Vec<u8>>) -> Result<InnoSetupContainer> {
    InnoSetupContainer::from_bytes_with_siblings(data, "x".to_string(), 1, "x.exe", sibling)
}

fn members(container: &InnoSetupContainer) -> Vec<(String, Vec<u8>)> {
    let mut found = Vec::new();
    container
        .visit(&mut |entry| {
            found.push((entry.path[2..].to_string(), entry.data.to_vec()));
            Ok(true)
        })
        .unwrap();
    found
}

#[test]
fn identifiers() {
    let version = |data: &[u8]| identify(data).map(|(layout, _)| layout.version);
    assert_eq!(version(b"i1.12.8--32\x1A"), Some([1, 1, 12, 8]));
    assert_eq!(version(b"i1.2.10--32\x1A"), Some([1, 2, 10, 0]));
    assert!(identify(b"i1.2.10--16\x1A").unwrap().0.bits16);
    assert_eq!(version(b"i1.2.10--64\x1A"), None);
    assert_eq!(version(b"i1.2.10--32\x1B"), None);

    let long_version = |text: &str| identify(&long(text)).map(|(layout, _)| layout);
    let found = long_version("Inno Setup Setup Data (4.0.0a)").unwrap();
    assert_eq!(found, layout([4, 0, 0, 0], false));
    let found = long_version("Inno Setup Setup Data (1.3.12) with ISX (1.3.13)").unwrap();
    assert!(found.isx && found.version == [1, 3, 13, 0]);
    let found = long_version("My Inno Setup Extensions Setup Data (3.0.6.1)").unwrap();
    assert!(found.isx && found.version == [3, 0, 6, 1]);
    assert!(
        long_version("Inno Setup Setup Data (5.5.0) (u)")
            .unwrap()
            .unicode
    );
    assert!(
        !long_version("Inno Setup Setup Data (5.5.0)")
            .unwrap()
            .unicode
    );
    assert!(
        long_version("Inno Setup Setup Data (6.3.0)")
            .unwrap()
            .unicode
    );
    for bad in [
        "Inno Setup Setup Data (5.5)",
        "Inno Setup Setup Data (5.5.0",
        "Inno Setup Setup Data (5.5.70000)",
        "Inno Setup Setup Data (5.5.0) (x)",
        "Inno Setup Setup Data (5.5.0)\0x",
        "Inno Setup Messages (5.5.0)",
    ] {
        assert_eq!(long_version(bad), None, "{bad}");
    }
}

// Section 10 of docs/inno/records.md: file, language (ANSI and Unicode),
// directory, icon, ini, registry, delete, run, type, component, task.
#[rustfmt::skip]
const SIZES: [([u16; 4], [usize; 12]); 36] = [
    ([1, 1, 12, 0], [31, 0, 0, 17, 41, 29, 30, 17, 25, 0, 0, 0]),
    ([1, 2, 0, 0], [36, 0, 0, 17, 41, 29, 30, 17, 25, 0, 0, 0]),
    ([1, 2, 3, 0], [36, 0, 0, 17, 41, 29, 30, 17, 26, 0, 0, 0]),
    ([1, 2, 10, 0], [40, 0, 0, 17, 41, 29, 30, 17, 26, 0, 0, 0]),
    ([1, 3, 0, 0], [36, 0, 0, 13, 37, 25, 26, 13, 22, 0, 0, 0]),
    ([1, 3, 9, 0], [36, 0, 0, 13, 37, 25, 26, 13, 26, 0, 0, 0]),
    ([1, 3, 12, 0], [36, 0, 0, 13, 37, 25, 27, 13, 26, 0, 0, 0]),
    ([1, 3, 15, 0], [36, 0, 0, 13, 38, 25, 27, 13, 26, 0, 0, 0]),
    ([1, 3, 19, 0], [48, 0, 0, 25, 50, 37, 39, 25, 38, 0, 0, 0]),
    ([1, 3, 24, 0], [48, 0, 0, 25, 54, 37, 39, 25, 42, 0, 0, 0]),
    ([2, 0, 0, 0], [56, 0, 0, 33, 62, 45, 47, 33, 54, 33, 41, 37]),
    ([2, 0, 1, 0], [56, 44, 44, 33, 62, 45, 47, 33, 54, 33, 41, 37]),
    ([2, 0, 2, 0], [56, 44, 44, 33, 62, 45, 47, 33, 58, 33, 41, 37]),
    ([2, 0, 7, 0], [56, 44, 44, 33, 64, 45, 47, 33, 58, 33, 41, 37]),
    ([2, 0, 11, 0], [56, 44, 44, 37, 64, 45, 47, 33, 58, 33, 41, 37]),
    ([3, 0, 5, 0], [57, 44, 44, 37, 64, 45, 47, 33, 58, 33, 41, 37]),
    ([4, 0, 0, 0], [65, 52, 52, 41, 68, 49, 51, 37, 62, 41, 58, 46]),
    ([4, 0, 1, 0], [69, 64, 64, 45, 72, 53, 55, 41, 66, 45, 62, 50]),
    ([4, 0, 3, 0], [69, 64, 64, 45, 72, 53, 55, 41, 66, 46, 62, 50]),
    ([4, 0, 11, 0], [69, 64, 64, 49, 72, 53, 59, 41, 66, 46, 62, 50]),
    ([4, 1, 0, 0], [79, 60, 60, 55, 80, 61, 65, 49, 74, 46, 62, 50]),
    ([4, 2, 2, 0], [79, 64, 64, 55, 80, 61, 65, 49, 74, 46, 62, 50]),
    ([5, 1, 10, 0], [79, 64, 64, 55, 80, 61, 65, 49, 75, 46, 62, 50]),
    ([5, 1, 13, 0], [79, 64, 64, 55, 80, 61, 65, 49, 79, 46, 62, 50]),
    ([5, 2, 3, 0], [79, 65, 65, 55, 80, 61, 65, 49, 79, 46, 62, 50]),
    ([5, 2, 5, 0], [83, 65, 65, 55, 80, 61, 65, 49, 79, 46, 62, 50]),
    ([5, 3, 0, 0], [83, 65, 61, 55, 80, 61, 65, 49, 79, 46, 62, 50]),
    ([5, 3, 5, 0], [83, 65, 61, 55, 84, 61, 65, 49, 79, 46, 62, 50]),
    ([6, 1, 0, 0], [83, 65, 61, 55, 100, 61, 65, 49, 79, 46, 62, 50]),
    ([6, 5, 0, 0], [141, 65, 61, 55, 100, 61, 65, 49, 79, 46, 62, 50]),
    ([6, 6, 0, 0], [141, 55, 51, 55, 100, 61, 65, 49, 79, 46, 62, 50]),
    ([6, 7, 0, 0], [144, 55, 51, 55, 100, 61, 65, 49, 79, 46, 59, 47]),
    ([7, 0, 0, 1], [144, 55, 51, 55, 100, 61, 65, 49, 83, 46, 59, 47]),
    ([7, 0, 0, 3], [145, 55, 51, 55, 100, 61, 66, 49, 84, 46, 59, 47]),
    ([7, 1, 1, 0], [145, 55, 51, 55, 100, 61, 66, 49, 84, 46, 59, 47]),
    ([7, 2, 0, 0], [145, 55, 51, 55, 100, 61, 66, 49, 84, 46, 59, 47]),
];

#[test]
fn record_sizes() {
    for (version, [file, ansi, unicode, rest @ ..]) in SIZES {
        let wide = layout(version, true);
        // The table counts the size prefix, but the fields do not need it.
        let prefix = if wide.has_size_prefix() { 4 } else { 0 };
        let expected = [file, ansi].into_iter().chain(rest);
        for (kind, size) in expected.enumerate().filter(|&(_, size)| size > 0) {
            let found = Reader::size_of_empty(layout(version, false), kind);
            assert_eq!(found, Some(size - prefix), "{version:?} {kind}");
        }
        if unicode > 0 {
            assert_eq!(Reader::size_of_empty(wide, 1), Some(unicode), "{version:?}");
        }
    }
    let old = Layout {
        bits16: true,
        ..layout([1, 2, 10, 0], false)
    };
    for (kind, size) in [36, 0, 17, 39, 29, 22, 17, 26].into_iter().enumerate() {
        if size > 0 {
            assert_eq!(Reader::size_of_empty(old, kind), Some(size - 4), "{kind}");
        }
    }
}

// Strings and other bytes of the header, from the same section.
#[test]
fn header_sizes() {
    #[rustfmt::skip]
    let sizes: [([u16; 4], usize, usize); 46] = [
        ([1, 1, 12, 0], 7, 80), ([1, 2, 0, 0], 7, 84), ([1, 3, 0, 0], 16, 69),
        ([1, 3, 3, 0], 17, 73), ([1, 3, 6, 0], 19, 74), ([1, 3, 14, 0], 20, 74),
        ([1, 3, 19, 0], 20, 86), ([2, 0, 0, 0], 20, 104), ([2, 0, 6, 0], 20, 136),
        ([2, 0, 7, 0], 20, 137), ([3, 0, 0, 0], 21, 138), ([3, 0, 3, 0], 21, 137),
        ([3, 0, 4, 0], 21, 138), ([4, 0, 0, 0], 23, 150), ([4, 0, 1, 0], 23, 151),
        ([4, 0, 10, 0], 23, 152), ([4, 1, 0, 0], 23, 156), ([4, 1, 5, 0], 23, 157),
        ([4, 1, 8, 0], 23, 158), ([4, 2, 0, 0], 23, 170), ([4, 2, 1, 0], 23, 174),
        ([4, 2, 2, 0], 23, 182), ([4, 2, 4, 0], 27, 182), ([5, 0, 0, 0], 27, 180),
        ([5, 0, 4, 0], 27, 176), ([5, 1, 0, 0], 27, 178), ([5, 1, 13, 0], 28, 178),
        ([5, 2, 1, 0], 29, 186), ([5, 3, 3, 0], 29, 188), ([5, 3, 6, 0], 29, 192),
        ([5, 3, 8, 0], 30, 192), ([5, 3, 9, 0], 30, 196), ([5, 3, 10, 0], 30, 188),
        ([5, 5, 0, 0], 31, 192), ([5, 5, 6, 0], 32, 192), ([5, 5, 7, 0], 32, 189),
        ([5, 6, 1, 0], 34, 189), ([6, 4, 0, 1], 36, 177), ([6, 4, 2, 0], 37, 177),
        ([6, 5, 0, 0], 38, 133), ([6, 5, 2, 0], 38, 141), ([6, 6, 0, 0], 38, 149),
        ([6, 6, 1, 0], 38, 150), ([6, 7, 0, 0], 43, 162), ([7, 0, 0, 3], 43, 166),
        ([7, 1, 1, 0], 42, 166),
    ];
    for (version, strings, other) in sizes {
        let unicode = version >= [6, 0, 0, 0];
        let layout = layout(version, unicode);
        let prefix = if layout.has_size_prefix() { 4 } else { 0 };
        assert_eq!(
            Reader::size_of_empty(layout, Reader::HEADER),
            Some(4 * strings + other - prefix),
            "{version:?}"
        );
    }
    let old = Layout {
        bits16: true,
        ..layout([1, 2, 10, 0], false)
    };
    assert_eq!(
        Reader::size_of_empty(old, Reader::HEADER),
        Some(4 * 7 + 57 - 4)
    );
}

#[test]
fn location_sizes() {
    let size = |version| {
        let method = Method::Lzma;
        (1..200).find(|&len| {
            records::read_locations(&vec![1; len], layout(version, false), 1, method).is_some()
        })
    };
    for (version, expected) in [
        ([1, 3, 0, 0], 41),
        ([4, 0, 0, 0], 49),
        ([4, 0, 1, 0], 57),
        ([4, 2, 0, 0], 69),
        ([5, 1, 13, 0], 70),
        ([5, 3, 9, 0], 74),
        ([6, 3, 0, 0], 75),
        ([6, 4, 0, 0], 87),
        ([6, 4, 3, 0], 85),
        ([6, 5, 2, 0], 89),
    ] {
        assert_eq!(size(version), Some(expected), "{version:?}");
    }
}

fn undone(filter: Filter, stored: &[u8]) -> Vec<u8> {
    let mut data = stored.to_vec();
    filter.undo(&mut data);
    data
}

fn hex(text: &str) -> Vec<u8> {
    text.split(' ')
        .map(|byte| u8::from_str_radix(byte, 16).unwrap())
        .collect()
}

// Section 13.3 of docs/inno/README.md.
#[test]
fn call_filters() {
    for [stored, whole, low, signed] in [
        [
            "90 E8 00 01 00 00 E8 15 00 00 00",
            "90 E8 FA 00 00 00 E8 0A 00 00 00",
            "90 E8 FA 00 00 00 E8 0A 00 00 00",
            "90 E8 FA 00 00 00 E8 0A 00 00 00",
        ],
        [
            "E8 03 00 00 00 E8 E8 10 00 00 00 C3",
            "E8 FE FF FF FF E8 DE 10 00 00 00 C3",
            "E8 FE FF FF 00 E8 DE 10 00 00 00 C3",
            "E8 FE FF FF FF E8 DE 10 00 00 00 C3",
        ],
        [
            "E8 03 00 00 FF C3",
            "E8 FE FF FF FE C3",
            "E8 FE FF FF FF C3",
            "E8 FE FF FF 00 C3",
        ],
        [
            "55 E8 F0 FF FF 00 C3 90",
            "55 E8 EA FF FF 00 C3 90",
            "55 E8 EA FF FF 00 C3 90",
            "55 E8 EA FF FF FF C3 90",
        ],
        [
            "E8 78 56 34 12 E9 10 00 00 00",
            "E8 73 56 34 12 E9 06 00 00 00",
            "E8 78 56 34 12 E9 06 00 00 00",
            "E8 78 56 34 12 E9 06 00 00 00",
        ],
        [
            "55 E8 10 00 00 00 C3 E9 05 00",
            "55 E8 0A 00 00 00 C3 E9 F9 FF",
            "55 E8 0A 00 00 00 C3 E9 05 00",
            "55 E8 0A 00 00 00 C3 E9 05 00",
        ],
    ] {
        assert_eq!(undone(Filter::Whole, &hex(stored)), hex(whole));
        assert_eq!(undone(Filter::Low24, &hex(stored)), hex(low));
        assert_eq!(undone(Filter::Low24Signed, &hex(stored)), hex(signed));
    }
    for (lead, result) in [
        (65531, "E8 10 00 00 00 E8 1B 00 00 00"),
        (65532, "E8 10 00 01 00 E8 1A 00 00 00"),
    ] {
        let mut data = vec![0x90; lead];
        data.extend(hex("E8 10 00 01 00 E8 20 00 01 00"));
        for filter in [Filter::Low24, Filter::Low24Signed] {
            assert_eq!(undone(filter, &data)[lead..], hex(result));
        }
    }
}

#[test]
fn digests() {
    let text = |bytes: &[u8]| -> String { bytes.iter().map(|b| format!("{b:02x}")).collect() };
    let long = b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq";
    assert_eq!(text(&sha1(b"")), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
    assert_eq!(
        text(&sha1(b"abc")),
        "a9993e364706816aba3e25717850c26c9cd0d89d"
    );
    assert_eq!(
        text(&sha1(long)),
        "84983e441c3bd26ebaae4aa1f95129e5e54670f1"
    );
    assert_eq!(
        text(&sha256(b"abc")),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(
        text(&sha256(long)),
        "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
    );
    // Lengths around the padding, by Python's hashlib.
    let lengths = [55, 56, 63, 64, 119, 120].map(|len| vec![b'a'; len]);
    let mut joined = Vec::new();
    for data in &lengths {
        joined.extend(sha1(data));
        joined.extend(sha256(data));
    }
    assert_eq!(text(&sha256(&joined)), PADDING_DIGEST);
}

const PADDING_DIGEST: &str = "72ade355c157c75ca7cddbf4f1af4cc25e61a9f56c4ebe1a49471d7b15309d66";

#[test]
fn paths_from_names() {
    for (name, path) in [
        ("{app}\\a\\b.txt", "app/a/b.txt"),
        ("{commonpf32}/x", "commonpf32/x"),
        ("{APP}x", "appx"),
        ("{app}\\{{x}.txt", "app/{x}.txt"),
        ("{code:GetDir|none}\\x", "code_GetDir_none/x"),
        (
            "{reg:HKLM\\Software\\X,Path|{pf}}\\x",
            "reg_HKLM_Software_X_Path__pf_/x",
        ),
        ("{%TEMP|x}\\..\\y:z\u{1}", "_TEMP_x/_/y_z_"),
        ("{app\\x", "{app/x"),
        ("a}b", "a}b"),
        ("{}\\\\.\\x", "x"),
        ("{}", "_"),
        ("C:\\x", "C_/x"),
    ] {
        assert_eq!(names::member_path(name), path, "{name}");
    }
    let deep = "{".repeat(100_001);
    assert_eq!(names::member_path(&deep).len(), 50_001);
    assert_eq!(
        names::uninstaller_path(Some("{app}\\u")),
        "app/u/unins000.exe"
    );
    assert_eq!(names::uninstaller_path(Some("")), "app/unins000.exe");
}

#[test]
fn a_huge_uninstaller_path_is_not_repeated_for_every_file() {
    let files = |directory: &[u8]| -> Vec<_> {
        let files = (0..100).map(|location| records::FileEntry {
            destination: b"",
            location: Some(location),
            kind: 1,
        });
        names::paths(files.collect(), &Encoding::Bytes(None), Some(directory)).collect()
    };
    assert_eq!(files(b"{app}\\u")[1], ("app/u/unins000.exe".into(), 1));
    let long = files(&vec![b'd'; 1 << 20]);
    assert_eq!(long.len(), 100);
    assert!(long.iter().all(|(path, _)| path == "app/unins000.exe"));
}

#[test]
fn encodings() {
    let ansi = layout([4, 2, 6, 0], false);
    let decode = |languages: &[(u32, Option<u32>)], raw: &[u8]| {
        let languages: Vec<_> = languages
            .iter()
            .map(|&(id, code_page)| Language { id, code_page })
            .collect();
        Encoding::of(&ansi, &languages).decode(raw)
    };
    assert_eq!(decode(&[], b"\xCF\x80"), "\u{CF}\u{20AC}");
    assert_eq!(decode(&[(0x419, None)], b"\xCF"), "\u{41F}");
    assert_eq!(decode(&[(0x409, Some(1251))], b"\xCF"), "\u{41F}");
    assert_eq!(
        decode(&[(0x409, Some(0)), (0x419, None)], b"\xCF"),
        "\u{CF}"
    );
    assert_eq!(decode(&[(0x0C1A, None)], b"\xCF"), "\u{41F}");
    assert_eq!(decode(&[(0x415, None)], b"\xB3"), "\u{142}");
    assert_eq!(decode(&[(0x6469_3F70, None)], b"\xCF"), "\u{CF}");
    let unicode = Encoding::of(&layout([6, 3, 0, 0], true), &[]);
    assert_eq!(unicode.decode(b"a\0\0\xD8b\0"), "a\u{FFFD}b");
}

#[test]
fn slices_belong_to_their_program() {
    let slice = b"idska32\x1A\0\0\0\0";
    let position = |name: &str, data: &[u8], beside: &str| {
        volume_position(name, data, &|wanted| wanted.eq_ignore_ascii_case(beside))
    };
    assert_eq!(position("setup-2.bin", slice, "setup.exe"), Some(64));
    assert_eq!(
        position("Setup-2.BIN", b"idskb32\x1A\0\0\0\0\0\0\0\0", "SETUP-0.BIN"),
        Some(64)
    );
    assert!(position("a-1a.bin", slice, "a.exe") < position("a-1b.bin", slice, "a.exe"));
    assert_eq!(position("setup.3", slice, "setup.exe"), Some(3));
    assert_eq!(position("SETUP.1", b"zlb\x1A...", "SETUP.0"), Some(1));
    assert_eq!(position("setup-2.bin", slice, "other.exe"), None);
    assert_eq!(position("setup-2.bin", b"something", "setup.exe"), None);
    assert_eq!(position("setup-0.bin", slice, "setup.exe"), None);
    assert_eq!(position("setup-x.bin", slice, "setup.exe"), None);
    assert_eq!(position("setup.exe", slice, "setup.exe"), None);
    assert_eq!(position("\u{e9}.bin", slice, "setup.exe"), None);
}

#[test]
fn detection_is_strict() {
    for data in PROGRAMS {
        assert!(is_inno_setup(data));
        // An uninstaller has the texts but no table.
        let mut other = data.to_vec();
        for at in 0..other.len() - 6 {
            if other[at..].starts_with(b"rDlPtS") {
                other[at] = b'x';
            }
        }
        assert!(!is_inno_setup(&other));
    }
    assert!(!is_inno_setup(b""));
    assert!(!is_inno_setup(b"MZ"));
    let identifier = long("Inno Setup Setup Data (5.5.0)");
    assert!(!is_inno_setup(&identifier));
    // A version this reader does not know is still Inno Setup.
    let mut newer = long("Inno Setup Setup Data (9.0.0)");
    newer.resize(500, 0);
    assert!(is_inno_setup(&newer));
    assert!(open(&newer, &|_| None).is_err());
    let unknown = b"i110h16\x1A";
    assert!(is_inno_setup(unknown));
    assert!(open(unknown, &|_| None).is_err());
}

#[test]
fn depth_and_encrypted_headers() {
    let data = PROGRAMS[0];
    assert!(matches!(
        InnoSetupContainer::from_bytes_with_siblings(data, String::new(), 0, "x", &|_| None),
        Err(Error::MaxDepthExceeded)
    ));
    let mut data = long("Inno Setup Setup Data (6.5.0)");
    let mut head = [0; 49];
    head[0] = 2;
    data.extend(crate::formats::common::crc32::crc32(&head).to_le_bytes());
    data.extend(head);
    let error = open(&data, &|_| None).err().unwrap();
    assert!(error.to_string().contains("encrypted"), "{error}");
}

#[test]
fn missing_and_present_slices() {
    let program = fixture!("lzma-4.2.6.exe");
    let slices = [
        fixture!("lzma-4.2.6-1.bin"),
        fixture!("lzma-4.2.6-2.bin"),
        fixture!("lzma-4.2.6-3.bin"),
        fixture!("lzma-4.2.6-4.bin"),
    ];
    let present = |numbers: &[usize]| {
        let wanted: Vec<_> = numbers.iter().map(|n| format!("x-{n}.bin")).collect();
        open(program, &|name| {
            let index = wanted.iter().position(|wanted| wanted == name)?;
            Some(slices[numbers[index] - 1].to_vec())
        })
        .unwrap()
    };
    let all = present(&[1, 2, 3, 4]);
    assert_eq!(
        all.consumed_siblings(),
        ["x-1.bin", "x-2.bin", "x-3.bin", "x-4.bin"]
    );
    let expected = members(&all);
    assert_eq!(expected.len(), 4);
    assert_eq!(all.skipped_entries(), None);
    for (path, data) in &expected {
        assert!(all.has_file(path));
        assert_eq!(
            all.read_file(&path.to_uppercase()).unwrap(),
            data.as_slice()
        );
        assert!(all.replay_matches(path, data));
    }
    assert!(all.read_file("app/none").is_none());
    assert!(all.read_cue_file("app/x.cue", "last.txt", 999).is_none());
    assert!(all.read_cue_file("app/x.cue", "last.txt", 1000).is_some());

    let some = present(&[1, 2]);
    let found = members(&some);
    assert!(!found.is_empty() && found.len() < 4);
    assert!(found.iter().all(|member| expected.contains(member)));
    let skipped = some.skipped_entries().unwrap();
    assert!(
        skipped.contains("'x-3.bin'") && skipped.contains("not available"),
        "{skipped}"
    );

    let none = present(&[]);
    assert!(members(&none).is_empty());
    assert!(none.skipped_entries().unwrap().contains("'x-1.bin'"));
}

#[test]
fn damaged_input_does_not_panic() {
    for data in PROGRAMS {
        for len in (0..data.len()).step_by(37) {
            if let Ok(container) = open(&data[..len], &|_| Some(data[..len].to_vec())) {
                members(&container);
            }
        }
        for at in (0..data.len()).step_by(23) {
            let mut bad = data.to_vec();
            bad[at] ^= 1 << (at % 8);
            if let Ok(container) = open(&bad, &|_| None) {
                members(&container);
                container.skipped_entries();
            }
        }
    }
}

// Both blocks of a program, and its layout.
fn blocks_of(data: &[u8]) -> (Layout, Vec<u8>, Vec<u8>) {
    let header = locate(data).unwrap();
    let Kind::Records(layout) = header.kind else {
        panic!("{:?}", header.kind);
    };
    let (_, len) = identify(&data[header.start..]).unwrap();
    let extra = if layout.from(6, 5, 0) { 53 } else { 0 };
    let at = header.start + len + extra;
    let (first, at) = blocks::read_block(data, at, &layout, 1 << 20).unwrap();
    let (second, at) = blocks::read_block(data, at, &layout, 1 << 20).unwrap();
    assert!(at <= data.len());
    let limited = blocks::read_block(data, header.start + len + extra, &layout, 100);
    assert!(limited.is_err());
    (layout, first, second)
}

#[test]
fn damaged_records_do_not_panic() {
    for data in PROGRAMS {
        let (layout, first, second) = blocks_of(data);
        let layouts = [Some(layout), layout.second()];
        let read = |first: &[u8]| {
            layouts
                .iter()
                .flatten()
                .any(|&layout| records::read_first(first, layout).is_some())
        };
        assert!(read(&first));
        for len in 0..first.len() {
            assert!(!read(&first[..len]));
        }
        for at in 0..first.len() {
            for value in [0xFF, 0x7F, 1] {
                let mut bad = first.clone();
                bad[at] ^= value;
                read(&bad);
            }
        }
        let mut longer = first.clone();
        longer.push(0);
        assert!(!read(&longer));
        for len in 0..second.len() {
            assert!(records::read_locations(&second[..len], layout, 4, Method::Zlib).is_none());
        }
    }
}

#[test]
fn no_layout_reads_past_the_end() {
    for (version, _) in SIZES {
        for fill in [0, 1, 0xFF] {
            for unicode in [false, true] {
                let data = vec![fill; 3000];
                records::read_first(&data, layout(version, unicode));
            }
        }
    }
}

fn location(first: u32, last: u32, start: u64, offset: u64, size: u64, packed: u64) -> Location {
    Location {
        slices: Some((first, last)),
        start,
        offset,
        size,
        packed,
        checksum: Checksum::Crc32(0),
        modified: None,
        method: Method::Stored,
        filter: None,
        encrypted: false,
    }
}

fn container(locations: Vec<Location>, files: usize, data: &[u8]) -> InnoSetupContainer {
    let mut container = InnoSetupContainer {
        prefix: "x".to_string(),
        consumed: Vec::new(),
        members: Vec::new(),
        locations,
        chunks: Vec::new(),
        storage: Storage::Inside {
            data: data.to_vec(),
            start: 0,
        },
        damage: Vec::new(),
        names: FastMap::default(),
        input_len: data.len(),
        lookup_work: AtomicUsize::new(1024),
        cache: Mutex::new(None),
        skipped: AtomicUsize::new(0),
        first_skipped: AtomicUsize::new(0),
        first_reason: AtomicUsize::new(0),
        visited: AtomicBool::new(false),
    };
    let files = (0..files).map(|n| (format!("f{n}"), u32::try_from(n).unwrap()));
    container.add_members(files.collect(), true);
    container.index_names();
    container
}

#[test]
fn impossible_locations_are_reported() {
    let huge = u64::MAX >> 1;
    let hostile = container(
        vec![
            location(0, 0, huge, 0, 5, 5),
            location(0, 0, 0, huge, huge, 5),
            location(0, 0, 0, 0, huge, huge),
            location(0, 3, 0, 0, 5, 5),
            Location {
                slices: None,
                ..location(0, 0, 0, 0, 5, 5)
            },
            Location {
                method: Method::Lzma,
                ..location(0, 0, 0, 0, huge, 9)
            },
            location(0, 0, 0, 0, 0, 0),
        ],
        9,
        b"zlb\x1Ahello, world",
    );
    // Only the empty file, whose checksum is zero, can be read.
    assert_eq!(members(&hostile), [("f6".to_string(), Vec::new())]);
    let skipped = hostile.skipped_entries().unwrap();
    assert!(skipped.contains("'f3' has an impossible"), "{skipped}");
    assert!(skipped.contains("3 more files were left out"), "{skipped}");
    for n in 0..6 {
        assert!(hostile.read_file(&format!("f{n}")).is_none());
    }
}

#[test]
fn output_and_work_are_bounded() {
    // Every file decodes the same megabyte of zeros anew.
    let zeros = vec![0; 1 << 20];
    let mut packed = b"zlb\x1A".to_vec();
    packed.extend({
        use std::io::Write as _;
        let mut encoder =
            flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(&zeros).unwrap();
        encoder.finish().unwrap()
    });
    let len = packed.len() as u64 - 4;
    let locations = (0..300u32)
        .map(|n| Location {
            method: Method::Zlib,
            checksum: Checksum::Crc32(crate::formats::common::crc32::crc32(&zeros)),
            // Different chunks for the reader, the same data.
            ..location(0, 0, 0, 0, 1 << 20, len + u64::from(n))
        })
        .collect();
    let bomb = container(locations, 300, &packed);
    let found = members(&bomb).len();
    assert_eq!(found, 16);
    let skipped = bomb.skipped_entries().unwrap();
    assert!(skipped.contains("size budget"), "{skipped}");
    // One lookup uses up what is allowed.
    assert!(bomb.read_file("f0").is_none() || bomb.read_file("f1").is_none());
}

#[test]
fn putting_chunks_together_counts_as_work() {
    let place = Place {
        first: 0,
        last: 1,
        start: 12,
        packed: 1000,
    };
    let set = Set {
        bases: vec!["x".to_string()],
        naming: Naming::Dash,
        plain: false,
        sibling: &|_| Some([&b"idska32\x1A\0\0\0\0zlb\x1A"[..], &[7; 300]].concat()),
    };
    let storage = set.load([place].into_iter()).storage;
    let mut work = 1000;
    // The second slice has no chunk of its own, so its magic is data.
    let packed = storage.packed(&place, &mut work).ok().unwrap();
    assert_eq!((packed.data.len(), work), (604, 396));
    assert_eq!(packed.shortage, Some(Reason::Truncated));
    let again = storage.packed(&place, &mut work);
    assert_eq!(again.err(), Some(Reason::OverBudget));
}

#[test]
fn files_before_the_damage_are_kept() {
    let text: Vec<u8> = (0..60_000u32).flat_map(|n| (n * n).to_le_bytes()).collect();
    let zlib = {
        use std::io::Write as _;
        let mut encoder =
            flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(&text).unwrap();
        encoder.finish().unwrap()
    };
    let cut = &zlib[..zlib.len() / 2];
    for (method, data) in [(Method::Zlib, cut), (Method::Stored, &text[..100_000])] {
        let packed = Packed {
            data: Cow::Borrowed(data),
            shortage: Some(Reason::Truncated),
        };
        let mut contents = Contents::open(method, packed, text.len() as u64).unwrap();
        assert_eq!(contents.file(10, 1000).unwrap(), &text[10..1010]);
        assert_eq!(contents.file(239_000, 1000), Err(Reason::Truncated));
    }
}

#[test]
fn early_layouts() {
    for (header, data) in [
        (fixture!("is/SETUP.0"), fixture!("is/SETUP.1")),
        (fixture!("i108/SETUP.0"), fixture!("i108/SETUP.1")),
    ] {
        let read = |header: &[u8], data: &[u8]| {
            InnoSetupContainer::from_bytes_with_siblings(
                header,
                "x".to_string(),
                1,
                "SETUP.0",
                &|name| (name == "SETUP.1").then(|| data.to_vec()),
            )
        };
        let set = read(header, data).unwrap();
        assert_eq!(members(&set).len(), 2);
        assert_eq!(set.consumed_siblings(), ["SETUP.1"]);
        for len in 0..header.len() {
            assert!(!is_inno_setup(&header[..len]) || read(&header[..len], data).is_err());
        }
        for at in 0..header.len() {
            let mut bad = header.to_vec();
            bad[at] ^= 0x81;
            if let Ok(set) = read(&bad, data) {
                members(&set);
            }
        }
    }
    let program = fixture!("i109/SETUP.EXE");
    for at in 0..program.len() {
        let mut bad = program.to_vec();
        bad[at] ^= 0x81;
        if let Ok(set) = open(&bad, &|_| Some(fixture!("i109/SETUP.1").to_vec())) {
            members(&set);
        }
    }
}

#[test]
fn bases_of_a_set() {
    let base = |text: &str| Some(text.to_string());
    assert_eq!(
        bases("My.exe", false, base("Other")),
        ["My", "Other", "setup"]
    );
    assert_eq!(bases("SETUP.0", true, base("Other")), ["Other", "SETUP"]);
    assert_eq!(bases("app-0.bin", true, None), ["app", "setup"]);
    let long = "b".repeat(1000);
    for bad in ["..\\x", "a/b", "c:x", "", long.as_str()] {
        assert_eq!(bases("Setup.exe", false, base(bad)), ["Setup"]);
    }
}

// Each chunk needs one byte but leads to a whole block or piece.
#[test]
fn what_is_decoded_past_the_last_file_is_work() {
    // `ab` 449,000 times.
    let bzip2 = "42 5A 68 39 31 41 59 26 53 59 08 01 27 3C 03 6C F3 81 00 30 00 20 00 30 80 \
        4D 46 A9 05 11 35 48 28 89 C5 DC 91 4E 14 24 02 00 49 CF 00";
    // LZMA takes zeros for zeros, here 2 MiB of them.
    let mut lzma2 = vec![24, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x5D];
    lzma2.resize(lzma2.len() + (1 << 16), 0);
    for (method, stream, least) in [
        (Method::Bzip2, hex(bzip2), 890_000),
        (Method::Lzma2, lzma2, (1 << 21) - 1),
    ] {
        let len = stream.len() as u64;
        let data = [b"zlb\x1A".as_slice(), &stream, &[0; 200]].concat();
        let locations = (0..200)
            .map(|n| Location {
                method,
                ..location(0, 0, 0, 0, 1, len + n)
            })
            .collect();
        let bomb = container(locations, 200, &data);
        let mut effort = Effort {
            delivered: OutputBudget::for_input(0, 1),
            work: LOOKUP_FLOOR,
        };
        let _ = bomb.open_chunk(&bomb.chunks[0], &mut effort);
        let spent = LOOKUP_FLOOR - effort.work;
        assert!(spent >= least, "{method:?}: {spent}");
        // The chunk that goes past the limit is the last one.
        effort.work = len + 300;
        let _ = bomb.open_chunk(&bomb.chunks[0], &mut effort);
        let next = bomb.open_chunk(&bomb.chunks[1], &mut effort);
        assert_eq!(next.err(), Some(Reason::OverBudget), "{method:?}");
    }
}

#[test]
fn many_small_chunks_cost_no_more_than_their_size() {
    let bzip2 = "42 5A 68 39 31 41 59 26 53 59 19 31 65 3D 00 00 00 81 00 02 44 A0 00 21 9A \
        68 33 4D 07 33 8B B9 22 9C 28 48 0C 98 B2 9E 80";
    for (method, stream) in [
        (Method::Bzip2, hex(bzip2)),
        (Method::Lzma2, hex("18 01 00 04 68 65 6C 6C 6F 00")),
    ] {
        let chunk = [b"zlb\x1A".as_slice(), &stream].concat();
        let count = 3000;
        let locations = (0..count)
            .map(|n| Location {
                method,
                checksum: Checksum::Crc32(crate::formats::common::crc32::crc32(b"hello")),
                ..location(0, 0, n * chunk.len() as u64, 0, 5, stream.len() as u64)
            })
            .collect();
        let installer = container(locations, count as usize, &chunk.repeat(count as usize));
        let mut effort = Effort {
            delivered: OutputBudget::for_input(0, 1),
            work: LOOKUP_FLOOR,
        };
        assert!(
            installer
                .open_chunk(&installer.chunks[0], &mut effort)
                .is_ok()
        );
        assert_eq!(LOOKUP_FLOOR - effort.work, stream.len() as u64 + 5);
        assert_eq!(members(&installer).len(), count as usize);
        assert!(installer.skipped_entries().is_none());
    }
}
