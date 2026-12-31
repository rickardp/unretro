//! WAD2/WAD3, Build GRP and Descent HOG archives through the public API:
//! synthetic ones, and real ones from the directory `UNRETRO_SAMPLES` names.
#![cfg(all(feature = "std", feature = "game"))]

mod common;

use std::io::Write;

use unretro::{
    ContainerFormat, EntryType, Loader, Timestamp, TraversalDiagnosticCode, VisitAction,
    VisitReport, detect_format,
};

type Members<'a> = &'a [(&'a str, &'a [u8])];

fn field<const N: usize>(name: &str) -> [u8; N] {
    let mut field = [0; N];
    field[..name.len()].copy_from_slice(name.as_bytes());
    field
}

fn le(value: usize) -> [u8; 4] {
    u32::try_from(value).unwrap().to_le_bytes()
}

// PAK, WAD2 and WAD3: the data and then a directory.
fn wad(magic: &[u8; 4], members: Members) -> Vec<u8> {
    let mut data = Vec::new();
    let mut directory = Vec::new();
    for (name, member) in members {
        let (offset, size) = (le(12 + data.len()), le(member.len()));
        data.extend(*member);
        if magic == b"PACK" {
            directory.extend(field::<56>(name));
            directory.extend([offset, size].concat());
        } else {
            directory.extend([offset, size, size, [0x43, 0, 0, 0]].concat());
            directory.extend(field::<16>(name));
        }
    }
    let count = if magic == b"PACK" {
        [le(12 + data.len()), le(directory.len())]
    } else {
        [le(members.len()), le(12 + data.len())]
    };
    [&magic[..], &count.concat(), &data, &directory].concat()
}

fn grp(members: Members) -> Vec<u8> {
    let mut out = [&b"KenSilverman"[..], &le(members.len())].concat();
    for (name, member) in members {
        out.extend(field::<12>(name));
        out.extend(le(member.len()));
    }
    members.iter().for_each(|(_, member)| out.extend(*member));
    out
}

fn dhf(members: Members) -> Vec<u8> {
    let mut out = b"DHF".to_vec();
    for (name, member) in members {
        out.extend(field::<13>(name));
        out.extend(le(member.len()));
        out.extend(*member);
    }
    out
}

fn hog2(members: Members) -> Vec<u8> {
    let count = members.len();
    let mut out = [&b"HOG2"[..], &le(count), &le(68 + 48 * count), &[0xFF; 56]].concat();
    for (name, member) in members {
        out.extend(field::<36>(name));
        out.extend([le(0), le(member.len()), le(925_974_752)].concat());
    }
    members.iter().for_each(|(_, member)| out.extend(*member));
    out
}

const MEMBERS: Members = &[
    ("SKY", b"clouds"),
    ("NOTHING", b""),
    ("+0lamp", &[0, 1, 2, 3]),
];

fn archives() -> [(ContainerFormat, &'static str, Vec<u8>); 5] {
    [
        (ContainerFormat::Wad2, "gfx.wad", wad(b"WAD2", MEMBERS)),
        (ContainerFormat::Wad2, "decals.wad", wad(b"WAD3", MEMBERS)),
        (ContainerFormat::Grp, "duke3d.grp", grp(MEMBERS)),
        (ContainerFormat::Hog, "descent.hog", dhf(MEMBERS)),
        (ContainerFormat::Hog, "level.mn3", hog2(MEMBERS)),
    ]
}

struct Seen {
    path: String,
    data: Vec<u8>,
    format: Option<ContainerFormat>,
    modified: Option<Timestamp>,
}

fn visit(loader: Loader) -> (Vec<Seen>, VisitReport) {
    let mut seen = Vec::new();
    let report = loader
        .visit_with_report(EntryType::All, |entry| {
            seen.push(Seen {
                path: entry.path.to_string(),
                data: entry.data.to_vec(),
                format: entry.container_format,
                modified: entry.metadata.and_then(|metadata| metadata.modified),
            });
            Ok(VisitAction::Continue)
        })
        .unwrap();
    (seen, report)
}

fn expected(prefix: &str) -> Vec<(String, Vec<u8>)> {
    MEMBERS
        .iter()
        .map(|(name, data)| (format!("{prefix}/{name}"), data.to_vec()))
        .collect()
}

fn contents(seen: &[Seen]) -> Vec<(String, Vec<u8>)> {
    seen.iter()
        .map(|entry| (entry.path.clone(), entry.data.clone()))
        .collect()
}

#[test]
fn archives_are_recognised_by_content() {
    for (format, name, data) in archives() {
        assert!(format.is_multi_file());
        for hint in [name, "a", "a.wad", "a.grp", "a.hog", "a.pak", "a.zip"] {
            assert_eq!(detect_format(hint, Some(&data)), Some(format), "{hint}");
        }
        let (seen, report) = visit(Loader::from_bytes(data, name));
        assert_eq!(report.root_format, Some(format));
        assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
        assert_eq!(contents(&seen), expected(name));
        for entry in seen {
            assert_eq!(entry.format, None);
            let written = (name == "level.mn3").then_some(Timestamp::utc(925_974_752));
            assert_eq!(entry.modified, written);
        }
    }
    let doom = b"IWAD\0\0\0\0\x0c\0\0\0";
    assert_eq!(
        detect_format("a.wad", Some(doom)),
        Some(ContainerFormat::Wad)
    );
    let by_extension = ContainerFormat::from_extension;
    assert_eq!(by_extension("wad"), Some(ContainerFormat::Wad));
    assert_eq!(by_extension("GRP"), Some(ContainerFormat::Grp));
    assert_eq!(by_extension("hog"), Some(ContainerFormat::Hog));
}

// The signatures of HFS and of the Apple partition map are two bytes at 1024
// and 512, where these hold names and data.
#[test]
fn names_and_data_do_not_look_like_mac_volumes() {
    let names: Vec<_> = (0..100).map(|index| format!("F{index:03}.VOC")).collect();
    let voices = |changed: &[(usize, &'static str)]| {
        let mut members: Vec<_> = names
            .iter()
            .map(|name| (&name[..], &b"voice"[..]))
            .collect();
        for &(index, name) in changed {
            members[index].0 = name;
        }
        grp(&members)
    };
    let filled = |signature: &[u8; 2]| signature.repeat(1000);
    let mut archives = vec![(
        ContainerFormat::Grp,
        100,
        voices(&[(31, "PMOVE.VOC"), (63, "BDOOR.VOC")]),
    )];
    for signature in [b"BD", b"H+", b"PM"] {
        let data = filled(signature);
        // Whether the offsets of the members are even or odd.
        for members in [
            [("a.txt", &b""[..]), ("b", &data)],
            [("a.txt", b"1"), ("b", &data)],
        ] {
            archives.extend([
                (ContainerFormat::Wad2, 2, wad(b"WAD2", &members)),
                (ContainerFormat::Wad2, 2, wad(b"WAD3", &members)),
                (ContainerFormat::Grp, 2, grp(&members)),
                (ContainerFormat::Hog, 2, dhf(&members)),
                (ContainerFormat::Hog, 2, hog2(&members)),
            ]);
        }
    }
    for (format, count, data) in archives {
        for name in ["a", "stuff.dat", "level.mn3"] {
            assert_eq!(detect_format(name, Some(&data)), Some(format), "{name}");
        }
        let (seen, report) = visit(Loader::from_bytes(data, "stuff.dat"));
        assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
        assert_eq!(seen.len(), count);
    }
}

#[test]
fn archives_open_from_files() {
    let dir = std::env::temp_dir().join(format!("unretro-game-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for (_, name, data) in archives() {
        let path = dir.join(name);
        std::fs::write(&path, data).unwrap();
        let (seen, report) = visit(Loader::from_path(&path));
        assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
        assert_eq!(contents(&seen), expected(&path.display().to_string()));
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn nested_archives_open() {
    let archives = archives();
    let doom = wad(b"WAD2", &[]);
    let mut members: Vec<_> = archives
        .iter()
        .map(|(_, name, data)| (*name, &data[..]))
        .collect();
    members.push(("empty.wad", &doom));
    for outer in [
        wad(b"PACK", &members),
        wad(b"WAD3", &members),
        grp(&members),
        dhf(&members),
        hog2(&members),
    ] {
        let (seen, report) = visit(Loader::from_bytes(outer, "outer"));
        assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
        assert_eq!(seen.len(), archives.len() * 4 + 1);
        for (group, (format, name, data)) in seen.chunks(4).zip(&archives) {
            assert_eq!(group[0].path, format!("outer/{name}"));
            assert_eq!((&group[0].data, group[0].format), (data, Some(*format)));
            assert_eq!(contents(&group[1..]), expected(&format!("outer/{name}")));
        }
    }
}

#[test]
fn damage_is_reported() {
    // The last member is cut. It is the first one in a WAD, whose directory
    // is at the end, so there its offset is made wrong.
    let cut_wad = {
        let mut data = wad(b"WAD2", MEMBERS);
        let entry = data.len() - 32;
        data[entry..entry + 4].copy_from_slice(&[0xFF, 0xFF, 0, 0]);
        data
    };
    let cut = |mut data: Vec<u8>| {
        data.pop();
        data
    };
    for data in [
        cut_wad,
        cut(grp(MEMBERS)),
        cut(dhf(MEMBERS)),
        cut(hog2(MEMBERS)),
    ] {
        let outer = wad(b"PACK", &[("inner", &data), ("after", b"!")]);
        let (seen, report) = visit(Loader::from_bytes(outer, "a.pak"));
        let mut whole = expected("a.pak/inner");
        whole[2] = ("a.pak/after".into(), b"!".to_vec());
        assert_eq!(contents(&seen[1..]), whole);
        let [diagnostic] = &report.diagnostics[..] else {
            panic!("{:?}", report.diagnostics);
        };
        assert_eq!(
            diagnostic.code,
            TraversalDiagnosticCode::ContainerEntriesSkipped
        );
        assert_eq!(diagnostic.path, "a.pak/inner");
        assert!(diagnostic.message.contains("'+0lamp': truncated"));
    }
}

#[test]
fn a_lost_directory_is_reported() {
    let short = |data: Vec<u8>| data[..70].to_vec();
    for data in [
        wad(b"WAD2", MEMBERS)[..40].to_vec(),
        grp(MEMBERS)[..40].to_vec(),
        short(hog2(MEMBERS)),
    ] {
        let (seen, report) = visit(Loader::from_bytes(data.clone(), "a"));
        assert!(seen.is_empty() && report.has_root_failures());
        let outer = wad(b"PACK", &[("inner", &data), ("after", b"!")]);
        let (seen, report) = visit(Loader::from_bytes(outer, "a.pak"));
        assert_eq!(seen.len(), 2);
        assert_eq!(report.diagnostics.len(), 1);
        assert_eq!(
            report.diagnostics[0].code,
            TraversalDiagnosticCode::NestedContainerOpenFailed
        );
    }
}

#[cfg(feature = "edit")]
#[test]
fn archives_cannot_be_edited_but_their_surroundings_can() {
    for (format, name, data) in archives() {
        let refused = |error: unretro::Error| {
            let message = error.to_string();
            assert!(message.contains("cannot edit archive"), "{message}");
            assert!(message.contains(name), "{message}");
        };
        refused(Loader::from_bytes(data.clone(), name).edit().err().unwrap());

        let outer = wad(b"PACK", &[(name, &data), ("notes", b"old")]);
        let mut tx = Loader::from_bytes(outer, "a.pak").edit().unwrap();
        refused(tx.container(name).err().unwrap());
        assert_eq!(tx.read(name).unwrap(), data);
        tx.replace("notes", b"longer than before".to_vec()).unwrap();
        tx.add("copy", data.clone()).unwrap();
        let edited = tx.commit_bytes().unwrap();
        let (seen, report) = visit(Loader::from_bytes(edited, "a.pak"));
        assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
        assert_eq!((&seen[0].data, seen[0].format), (&data, Some(format)));
        assert_eq!(contents(&seen[1..4]), expected(&format!("a.pak/{name}")));
        assert_eq!(seen[4].data, b"longer than before");
        assert_eq!(contents(&seen[6..]), expected("a.pak/copy"));
    }
}

fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(u32::MAX, |crc, &byte| {
        (0..8).fold(crc ^ u32::from(byte), |crc, _| {
            (crc >> 1) ^ (0xEDB8_8320 & 0_u32.wrapping_sub(crc & 1))
        })
    })
}

// Sizes and CRC-32 sums come from a separate reader of the formats.
#[test]
fn real_archives_match_their_manifest() {
    // Written to the stream itself, as the harness captures `eprintln!`.
    let notice = |text: &str| {
        let _ = writeln!(std::io::stderr(), "{text}");
    };
    let Some(samples) = common::samples_dir() else {
        notice("UNRETRO_SAMPLES not set, skipping real game archives");
        return;
    };
    type Row = (&'static str, usize, u32, Option<i64>);
    let manifest: [(&str, ContainerFormat, &[Row]); 4] = [
        (
            "ZHLT.WAD",
            ContainerFormat::Wad2,
            &[
                ("HINT", 1152, 0x2F83_D2E6, None),
                ("SKIP", 1152, 0x767E_3DC3, None),
            ],
        ),
        (
            "NORMAL.GRP",
            ContainerFormat::Grp,
            &[("NORMAL.MAP", 87_354, 0xDD80_8323, None)],
        ),
        (
            "CDEATH.HOG",
            ContainerFormat::Hog,
            &[
                ("ModerneSWHOG", 0, 0, None),
                ("cdeath.rl2", 42_386, 0xD0ED_573E, None),
            ],
        ),
        (
            "dementia.mn3",
            ContainerFormat::Hog,
            &[("DEMENTIA.MSN", 394, 0x5C6E_104A, Some(925_974_752))],
        ),
    ];
    for (name, format, rows) in manifest {
        let path = samples.join("game").join(name);
        // Older sample sets do not have these files.
        let Ok(data) = std::fs::read(&path) else {
            notice(&format!("{} not found, skipping it", path.display()));
            continue;
        };
        let (seen, report) = visit(Loader::from_bytes(data, name));
        assert_eq!(report.root_format, Some(format));
        assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
        let seen: Vec<_> = seen
            .iter()
            .map(|entry| {
                (
                    entry.path[name.len() + 1..].to_string(),
                    entry.data.len(),
                    crc32(&entry.data),
                    entry.modified,
                )
            })
            .collect();
        let rows: Vec<_> = rows
            .iter()
            .map(|&(name, size, crc, time)| (name.into(), size, crc, time.map(Timestamp::utc)))
            .collect();
        assert_eq!(seen, rows, "{name}");
    }
}
