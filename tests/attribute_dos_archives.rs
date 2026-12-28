//! Attributes in RAR, ARJ and LHA archives: what each header form holds, and
//! that everything else in it stays as it was.
#![cfg(all(feature = "edit", feature = "full"))]

use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;
use unretro::{
    EditErrorKind, EditTransaction, EntryType, Error, FileAttributes, Loader, Metadata, Timestamp,
    VisitAction,
};

// 2001-02-03 04:05:06.
const DAY: i64 = 981_173_106;

type Listing = BTreeMap<String, (Vec<u8>, Metadata)>;

fn listing(bytes: &[u8], name: &str) -> Listing {
    let mut found = BTreeMap::new();
    let prefix = format!("{name}/");
    Loader::from_bytes(bytes.to_vec(), name)
        .visit(EntryType::All, |e| {
            if let Some(path) = e.path.strip_prefix(&prefix) {
                let metadata = e.metadata.cloned().unwrap_or_default();
                found.insert(path.to_owned(), (e.data.to_vec(), metadata));
            }
            Ok(VisitAction::Handled)
        })
        .unwrap();
    found
}

fn edit(bytes: &[u8], name: &str) -> EditTransaction {
    Loader::from_bytes(bytes.to_vec(), name).edit().unwrap()
}

fn set(bytes: &[u8], name: &str, path: &str, attributes: FileAttributes) -> Vec<u8> {
    let mut tx = edit(bytes, name);
    tx.set_attributes(path, &attributes).unwrap();
    tx.commit_bytes().unwrap()
}

fn kind(result: unretro::Result<()>) -> EditErrorKind {
    match result.unwrap_err() {
        Error::Edit(err) => err.kind,
        other => panic!("{other}"),
    }
}

fn new() -> FileAttributes {
    FileAttributes::new()
}

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("testdata")
            .join(name),
    )
    .unwrap()
}

fn crc16(bytes: &[u8]) -> u16 {
    bytes.iter().fold(0, |crc, &b| {
        (0..8).fold(crc ^ u16::from(b), |crc, _| {
            (crc >> 1) ^ if crc & 1 != 0 { 0xa001 } else { 0 }
        })
    })
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = flate2::Crc::new();
    crc.update(bytes);
    crc.sum()
}

// ---- RAR ----

fn vint(mut value: u64, width: usize) -> Vec<u8> {
    let mut out: Vec<u8> = (0..width)
        .map(|_| {
            let byte = value as u8 | 0x80;
            value >>= 7;
            byte
        })
        .collect();
    assert_eq!(value, 0);
    *out.last_mut().unwrap() &= 0x7f;
    out
}

// Block with a two-byte header size, as the official tool writes it.
fn rar5_block(head: &[u8]) -> Vec<u8> {
    let sized = [vint(head.len() as u64, 2), head.to_vec()].concat();
    [crc32(&sized).to_le_bytes().to_vec(), sized].concat()
}

// A stored member whose vints are wider than needed.
fn rar5_member(name: &str, data: &[u8], mtime: Option<u32>, extra: &[u8]) -> Vec<u8> {
    rar5_packed(name, data, (0, data), mtime, extra)
}

fn rar5_packed(
    name: &str,
    data: &[u8],
    (compression, packed): (u64, &[u8]),
    mtime: Option<u32>,
    extra: &[u8],
) -> Vec<u8> {
    let mut head = vint(2, 1);
    head.extend(vint(if extra.is_empty() { 2 } else { 3 }, 2));
    if !extra.is_empty() {
        head.extend(vint(extra.len() as u64, 2));
    }
    head.extend(vint(packed.len() as u64, 5));
    head.extend(vint(if mtime.is_some() { 6 } else { 4 }, 2));
    head.extend(vint(data.len() as u64, 5));
    head.extend(vint(0x20, 3));
    head.extend(mtime.iter().flat_map(|time| time.to_le_bytes()));
    head.extend(crc32(data).to_le_bytes());
    head.extend(vint(compression, 2));
    head.extend(vint(0, 2));
    head.extend(vint(name.len() as u64, 2));
    head.extend(name.as_bytes());
    head.extend(extra);
    [rar5_block(&head), packed.to_vec()].concat()
}

fn rar5(members: &[Vec<u8>]) -> Vec<u8> {
    let mut out = b"Rar!\x1a\x07\x01\x00".to_vec();
    out.extend(rar5_block(&[1, 0, 0]));
    out.extend(members.concat());
    out.extend(rar5_block(&[5, 0, 0]));
    out
}

fn time_record(flags: u8, fields: &[u8]) -> Vec<u8> {
    [&[2 + fields.len() as u8, 3, flags], fields].concat()
}

fn ticks(seconds: i64, fraction: u64) -> [u8; 8] {
    ((seconds + 11_644_473_600) as u64 * 10_000_000 + fraction).to_le_bytes()
}

#[test]
fn rar5_headers_keep_their_width() {
    let day = DAY as u32;
    let nanos = [day.to_le_bytes(), 123_456_789u32.to_le_bytes()].concat();
    for (mtime, extra, second) in [
        (Some(day), vec![], vec![]),
        (None, time_record(0x13, &nanos), nanos),
        (
            None,
            time_record(2, &ticks(DAY, 1_234_567)),
            ticks(DAY, 1_234_567).to_vec(),
        ),
        (
            Some(day),
            time_record(2, &ticks(DAY, 7)),
            ticks(DAY, 7).to_vec(),
        ),
    ] {
        let original = rar5(&[
            rar5_member("a", b"first", mtime, &extra),
            rar5_member("b", b"second", None, &[]),
        ]);
        let before = listing(&original, "a.rar");
        assert_eq!(before["a"].1.modified, Some(Timestamp::utc(DAY)));
        // Unchanged values, fractions included, change nothing.
        let same = FileAttributes::from(&before["a"].1);
        assert_eq!(set(&original, "a.rar", "a", same), original);

        let changed = new()
            .with_dos_attributes(0x23)
            .with_modified(Timestamp::utc(DAY + 1));
        let out = set(&original, "a.rar", "a", changed.clone());
        assert_eq!(out.len(), original.len());
        let after = listing(&out, "a.rar");
        assert_eq!(after["a"].1.modified, changed.modified);
        assert_eq!(after["a"].1.dos_attributes, Some(0x23));
        assert_eq!(after["b"], before["b"]);
        assert!(second.is_empty() || !out.windows(second.len()).any(|w| w == second));
        // No place keeps the old time.
        assert!(!out.windows(4).any(|w| w == day.to_le_bytes()));

        // A member without a time gets one.
        let time = new().with_modified(Timestamp::utc(DAY));
        let out = set(&original, "a.rar", "b", time);
        assert_eq!(out.len(), original.len() + 4);
        let after = listing(&out, "a.rar");
        assert_eq!(after["b"].1.modified, Some(Timestamp::utc(DAY)));
        assert_eq!(after["a"], before["a"]);
    }
}

fn hex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
        .collect()
}

// Runs of zeros as packed by the official tool: 16,000,000 and 777,000 bytes
// in 704 and 85 bytes.
fn packed_zeros() -> [(usize, Vec<u8>); 2] {
    let first = [
        hex("c82cbc020143fc42d7fb5b48f8b1bfb5fe00000001ffdb"),
        hex("fc000000017f800000002ff000000005fe00000000bfc0000000\
             17f800000002ff000000005fe00000000b")
        .into_iter()
        .cycle()
        .take(600)
        .collect(),
        hex(
            "e7d7f8000039f5fe00000e7d7f8000039f5fe00000e7d7f8000039f5fe00000e7d7f8000039f\
             5fe00000e7d7f8000039f5fe00000e7d7f8000039f5fe00000e7d7f8000039f5fe00000e7d7f\
             8000039f00",
        ),
    ]
    .concat();
    let second = [
        hex("c6ce524243fd1cfed7623fa4387aed7f8007ec2f"),
        hex("f000fd8dfe001fb1bfc003f637f8007ec6ff000fd8dfe001fb1bfc003f637f8007ec6f")
            .into_iter()
            .cycle()
            .take(64)
            .collect(),
        vec![0x52],
    ]
    .concat();
    [(16_000_000, first), (777_000, second)]
}

#[test]
fn attribute_edits_keep_a_padded_rar_within_the_output_budget() {
    let zeros = vec![0; 16_000_000];
    let member = |name: &str, (len, packed): &(usize, Vec<u8>)| {
        let day = Some(DAY as u32);
        rar5_packed(name, &zeros[..*len], (0x1d80, packed), day, &[])
    };
    let [first, second] = packed_zeros();
    let archive = rar5(&[
        member("first", &first),
        member("second", &second),
        rar5_member("text", &[b't'; 1000], None, &[]),
        rar5_member("bulk", &[b'b'; 20_000], None, &[]),
    ]);
    // Without the stored member the archive is too short for its unpacked
    // size, so the writer pads it to exactly what the reader requires.
    let mut tx = edit(&archive, "a.rar");
    tx.delete("bulk").unwrap();
    let padded = tx.commit_bytes().unwrap();
    assert_eq!(padded.len(), 16_778);
    let before = listing(&padded, "a.rar");
    assert_eq!(before.len(), 3);
    for path in before.keys() {
        let changed = new()
            .with_dos_attributes(0)
            .with_modified(Timestamp::utc(1_000_000_000));
        let out = set(&padded, "a.rar", path, changed.clone());
        assert!(out.len() >= padded.len());
        let after = listing(&out, "a.rar");
        assert_eq!(after.len(), 3, "{path}");
        assert_eq!(after[path].1.modified, changed.modified);
    }
}

#[test]
fn rar4_keeps_the_fraction_of_an_unchanged_time() {
    // Odd second and two fraction bytes, from the RAR4 sample of rar_edit.
    let name = b"a.txt";
    let stamp = {
        let (date, time) = (0x2a43u16, 0x20a3u16);
        (u32::from(date) << 16) | u32::from(time)
    };
    let data = b"hello";
    let mut head = vec![0x74, 0x00, 0x90];
    let tail = [0x00, 0xf0, 0x55, 0x66, 0x77];
    head.extend((32 + name.len() as u16 + tail.len() as u16).to_le_bytes());
    head.extend((data.len() as u32).to_le_bytes());
    head.extend((data.len() as u32).to_le_bytes());
    head.push(2);
    head.extend(crc32(data).to_le_bytes());
    head.extend(stamp.to_le_bytes());
    head.extend([29, 0x30]);
    head.extend((name.len() as u16).to_le_bytes());
    head.extend([0x20, 0, 0, 0]);
    head.extend(name);
    head.extend(tail);
    let mut archive = b"Rar!\x1a\x07\x00\xcf\x90\x73\x00\x00\x0d\0\0\0\0\0\0\0".to_vec();
    archive.extend((crc32(&head) as u16).to_le_bytes());
    archive.extend(head);
    archive.extend(data);
    archive.extend(b"\xc4\x3d\x7b\x00\x40\x07\x00");

    let before = &listing(&archive, "a.rar")["a.txt"].1;
    let time = before.modified.unwrap();
    assert_eq!(time.seconds % 2, 1);
    assert_eq!(set(&archive, "a.rar", "a.txt", before.into()), archive);
    let next = Timestamp::local(time.seconds + 2);
    let out = set(&archive, "a.rar", "a.txt", new().with_modified(next));
    assert_eq!(listing(&out, "a.rar")["a.txt"].1.modified, Some(next));
    assert!(!out.windows(3).any(|w| w == [0x55, 0x66, 0x77]));
}

// ---- LHA ----

fn dos(seconds: i64) -> [u8; 4] {
    // Only for the day of `DAY`.
    let second = (seconds - (DAY - 14_706)) as u32;
    assert!(second < 86_400);
    let time = ((second / 3600) << 11) | ((second / 60 % 60) << 5) | (second % 60 / 2);
    ((((21 << 9) | (2 << 5) | 3) << 16) | time).to_le_bytes()
}

fn lha(level: u8, fixed: [u8; 4], area: &[u8], extensions: &[(u8, Vec<u8>)]) -> Vec<u8> {
    let data = b"data";
    let width = if level == 3 { 4 } else { 2 };
    let size = |i: usize| {
        let size = extensions.get(i).map_or(0, |e| e.1.len() + 1 + width);
        (size as u32).to_le_bytes()[..width].to_vec()
    };
    let mut chain = Vec::new();
    for (i, (kind, contents)) in extensions.iter().enumerate() {
        chain.push(*kind);
        chain.extend(contents);
        chain.extend(size(i + 1));
    }
    let skip = data.len() + if level == 1 { chain.len() } else { 0 };
    let mut out = vec![0, 0];
    out.extend(b"-lh0-");
    out.extend((skip as u32).to_le_bytes());
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(fixed);
    out.extend([0x20, level]);
    if level < 2 {
        out.push(1);
        out.push(b'f');
    }
    out.extend(crc16(data).to_le_bytes());
    if level > 0 {
        out.push(b'U');
    }
    out.extend(area);
    if level == 3 {
        out[0] = 4;
        out.extend((32 + chain.len() as u32).to_le_bytes());
    }
    if level > 0 {
        out.extend(size(0));
    }
    if level < 2 {
        out[0] = out.len() as u8 - 2;
        out[1] = out[2..].iter().fold(0, |sum: u8, b| sum.wrapping_add(*b));
    }
    let at = out.len();
    out.extend(chain);
    if level == 2 {
        let total = out.len() as u16;
        out[..2].copy_from_slice(&total.to_le_bytes());
    }
    if extensions.first().is_some_and(|e| e.0 == 0) {
        let crc = crc16(&out).to_le_bytes();
        out[at + 1..at + 3].copy_from_slice(&crc);
    }
    out.extend(data);
    out.push(0);
    out
}

fn windows(seconds: i64) -> Vec<u8> {
    [1, seconds, 3]
        .iter()
        .flat_map(|&s| ticks(s, 1_234_567))
        .collect()
}

#[test]
fn lha_times_change_in_every_place() {
    let unix = |seconds: i64| (seconds as u32).to_le_bytes().to_vec();
    let build = |level: u8, seconds: i64, fraction: bool| {
        // An hour and a half ahead of UTC at levels 0 and 1.
        let fixed = if level < 2 {
            dos(seconds + 5400)
        } else {
            unix(seconds).try_into().unwrap()
        };
        let mut file_times = windows(seconds);
        if !fraction {
            file_times[8..16].copy_from_slice(&ticks(seconds, 0));
        }
        let mut name = vec![(0, vec![0, 0])];
        if level > 1 {
            name.push((1, b"f".to_vec()));
        }
        let with = |more: &[(u8, Vec<u8>)]| {
            let all = [name.as_slice(), more].concat();
            lha(level, fixed, b"", &all)
        };
        if level == 0 {
            let mode = 0o100_644u16.to_le_bytes();
            let area = [b"U\0".as_slice(), &unix(seconds), &mode, &[0; 4]].concat();
            vec![lha(0, fixed, &area, &[])]
        } else {
            vec![
                with(&[(0x54, unix(seconds))]),
                with(&[(0x41, file_times.clone())]),
                with(&[(0x41, file_times), (0x54, unix(seconds))]),
            ]
        }
    };
    for level in 0..=3 {
        for (old, expected) in
            build(level, DAY, true)
                .into_iter()
                .zip(build(level, DAY + 3601, false))
        {
            let before = &listing(&old, "a.lha")["f"].1;
            assert_eq!(before.modified, Some(Timestamp::utc(DAY)), "{level}");
            assert_eq!(set(&old, "a.lha", "f", before.into()), old);
            let time = Timestamp::utc(DAY + 3601);
            let out = set(&old, "a.lha", "f", new().with_modified(time));
            assert_eq!(listing(&out, "a.lha")["f"].1.modified, Some(time));
            assert_eq!(out, expected, "level {level}");
            let local = new().with_modified(Timestamp::local(DAY));
            assert_eq!(
                kind(edit(&old, "a.lha").set_attributes("f", &local)),
                EditErrorKind::UnsupportedMetadata
            );
        }
    }
}

#[test]
fn lha_dos_time_follows_utc_when_no_zone_explains_it() {
    let unix = |seconds: i64| (seconds as u32).to_le_bytes().to_vec();
    let time = Timestamp::utc(DAY + 60);
    for (fixed, expected) in [
        (dos(DAY + 7 * 60), dos(DAY + 60)),
        ([0; 4], dos(DAY + 60)),
        // Rounded up instead of down.
        (dos(DAY + 902), dos(DAY + 960)),
    ] {
        let old = lha(1, fixed, b"", &[(0x54, unix(DAY + 1))]);
        let out = set(&old, "a.lha", "f", new().with_modified(time));
        assert_eq!(
            out,
            lha(1, expected, b"", &[(0x54, unix(DAY + 60))]),
            "{fixed:?}"
        );
    }
    // A DOS date cannot go back this far.
    let old = lha(1, dos(DAY), b"", &[(0x54, unix(DAY))]);
    let time = Timestamp::utc(86_400);
    let out = set(&old, "a.lha", "f", new().with_modified(time));
    assert_eq!(out, lha(1, [0; 4], b"", &[(0x54, unix(86_400))]));
}

// ---- New entries ----

fn fixtures(dir: &str, extension: &str) -> Vec<(String, Vec<u8>)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("testdata")
        .join(dir);
    let mut found: Vec<_> = std::fs::read_dir(root)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.ends_with(extension))
        .map(|name| (name.clone(), fixture(&format!("{dir}/{name}"))))
        .collect();
    found.sort();
    found
}

#[test]
fn an_entry_can_be_copied_with_its_metadata() {
    let mut copied = 0;
    for (name, archive) in [fixtures("arj", ".arj"), fixtures("lha", ".lha")].concat() {
        if Loader::from_bytes(archive.clone(), &name).edit().is_err() {
            continue;
        }
        for (path, (_, metadata)) in listing(&archive, &name) {
            let copy = "sub/Copy of it";
            let mut tx = edit(&archive, &name);
            let attributes = FileAttributes::from(&metadata);
            // One fixture has a made-up Windows time in the year 5038.
            if metadata
                .modified
                .is_some_and(|t| t.seconds > i64::from(u32::MAX))
            {
                continue;
            }
            tx.add_with(copy, b"copy".as_slice(), &attributes)
                .unwrap_or_else(|err| panic!("{name}: {path}: {metadata:?}: {err}"));
            let out = tx.commit_bytes().unwrap();
            let (data, found) = &listing(&out, &name)[copy];
            assert_eq!(data, b"copy");
            assert_eq!(found.modified, metadata.modified, "{name}: {path}");
            if metadata.mode.is_some() {
                assert_eq!(found.mode, metadata.mode, "{name}: {path}");
            }
            if metadata.dos_attributes.is_some() {
                assert_eq!(found.dos_attributes, metadata.dos_attributes);
            }
            copied += 1;
        }
    }
    assert!(copied > 100, "{copied}");
}

#[test]
fn new_entries_take_the_form_that_holds_everything_staged() {
    let utc = new().with_modified(Timestamp::utc(DAY + 1));
    let local = new().with_modified(Timestamp::local(DAY));
    let mode = new().with_mode(0o751);
    let dos = new().with_dos_attributes(3);
    for (name, archive) in [
        ("a.arj", fixture("arj/m0.arj")),
        ("a.lha", fixture("lha/hdr-l0-dos.lha")),
    ] {
        let lha = name == "a.lha";
        for (parts, allowed) in [
            ([&utc, &mode], true),
            ([&mode, &utc], true),
            ([&local, &dos], true),
            ([&local, &mode], lha),
            ([&utc, &dos], lha),
            ([&mode, &dos], false),
        ] {
            let mut tx = edit(&archive, name);
            tx.add_with("d/new", b"data".as_slice(), parts[0]).unwrap();
            let result = tx.set_attributes("d/new", parts[1]);
            // Refused when staged, and then only the first part is stored.
            let staged = if allowed {
                result.unwrap();
                parts.as_slice()
            } else {
                assert_eq!(
                    kind(result),
                    EditErrorKind::UnsupportedMetadata,
                    "{parts:?}"
                );
                &parts[..1]
            };
            let out = tx.commit_bytes().unwrap();
            let (data, metadata) = &listing(&out, name)["d/new"];
            assert_eq!(data, b"data");
            for part in staged {
                if part.modified.is_some() {
                    assert_eq!(metadata.modified, part.modified, "{name}: {parts:?}");
                }
                if part.mode.is_some() {
                    assert_eq!(metadata.mode.as_deref(), Some("-rwxr-x--x"));
                }
                if part.dos_attributes.is_some() {
                    assert_eq!(metadata.dos_attributes, Some(3), "{name}: {parts:?}");
                }
            }
            // The new entry is an ordinary one afterwards.
            let mut tx = edit(&out, name);
            tx.replace_with("d/new", b"longer data".as_slice(), staged[0])
                .unwrap();
            let again = tx.commit_bytes().unwrap();
            let entry = &listing(&again, name)["d/new"];
            assert_eq!(entry.0, b"longer data");
            assert_eq!(entry.1.modified, metadata.modified);
        }
        // The times of the 1970s fit too.
        let early = new().with_modified(Timestamp::utc(i64::from(!lha)));
        let mut tx = edit(&archive, name);
        tx.add_with("early", b"".as_slice(), &early).unwrap();
        let out = tx.commit_bytes().unwrap();
        assert_eq!(listing(&out, name)["early"].1.modified, early.modified);
    }
}

#[test]
fn long_lha_names_fit_the_extended_form() {
    let archive = fixture("lha/hdr-l0-dos.lha");
    let attributes = new().with_mode(0o600).with_modified(Timestamp::utc(DAY));
    for path in [
        "n".repeat(230),
        "n".repeat(233),
        format!("d/{}", "n".repeat(231)),
    ] {
        let mut tx = edit(&archive, "a.lha");
        tx.add_with(&path, b"data".as_slice(), &attributes).unwrap();
        let out = tx.commit_bytes().unwrap();
        let found = &listing(&out, "a.lha")[&path];
        assert_eq!(found.0, b"data");
        assert_eq!(found.1.modified, attributes.modified);
    }
}

// ---- Other tools ----

fn run(tool: &str, args: &[&str], path: &Path) -> Option<String> {
    let output = Command::new(tool)
        .args(args)
        .arg(path)
        .env("TZ", "UTC")
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(output.status.success(), "{tool}: {text}");
    Some(text)
}

#[test]
fn other_tools_read_the_new_attributes() {
    let dir = tempfile::tempdir().unwrap();
    let time = new().with_modified(Timestamp::utc(DAY + 1));
    let clock = "2001-02-03 04:05:07";
    for (name, archive, mode) in [
        (
            "a.arj",
            fixture("arj/m0.arj"),
            time.clone().with_mode(0o751),
        ),
        ("a.lha", vec![0], time.clone().with_mode(0o751)),
        (
            "a.rar",
            rar5(&[rar5_member("seed", b"x", Some(1), &[])]),
            time.clone().with_mode(0o751),
        ),
    ] {
        let mut tx = edit(&archive, name);
        tx.add_with("d/both", b"both".as_slice(), &mode).unwrap();
        tx.add_with("d/utc", b"utc".as_slice(), &time).unwrap();
        if name == "a.lha" {
            let dos = time.clone().with_dos_attributes(3);
            tx.add_with("d/dos", b"dos".as_slice(), &dos).unwrap();
            let long = format!("d/{}", "n".repeat(231));
            tx.add_with(&long, b"n".as_slice(), &mode).unwrap();
        }
        if name == "a.rar" {
            tx.set_attributes("seed", &time).unwrap();
        }
        let path = dir.path().join(name);
        std::fs::write(&path, tx.commit_bytes().unwrap()).unwrap();
        run("7zz", &["t"], &path);
        run("lsar", &["-t"], &path);
        if let Some(text) = run("7zz", &["l", "-slt"], &path) {
            // 7-Zip takes the Unix time of an ARJ entry for a DOS one.
            if name != "a.arj" {
                let entries = text.matches("Path = ").count() - 1;
                assert_eq!(text.matches(clock).count(), entries, "{text}");
            }
        }
        if name == "a.rar" {
            run("unrar", &["t"], &path);
            if let Some(text) = run("unrar", &["lt"], &path) {
                assert_eq!(text.matches(clock).count(), 3, "{text}");
                assert!(text.contains("-rwxr-x--x"), "{text}");
            }
        }
        if name == "a.lha" {
            run("lha", &["t"], &path);
            if let Some(text) = run("lha", &["l"], &path) {
                assert_eq!(text.matches("-rwxr-x--x").count(), 2, "{text}");
            }
        }
    }

    // Tools that only know the DOS time of a level 0 entry see the new one.
    let old = fixture("lha/hdr-l0-unix.lha");
    let path = dir.path().join("l0.lha");
    std::fs::write(&path, set(&old, "a.lha", "readme.txt", time)).unwrap();
    if let Some(text) = run("7zz", &["l", "-slt"], &path) {
        assert_eq!(text.matches("2001-02-03 04:05:06").count(), 1, "{text}");
    }
}

// Unix archives can hold names that differ only in case.
#[test]
fn names_that_differ_in_case_keep_their_own_companions() {
    let companion = |kind: &[u8; 4]| {
        let mut file = vec![0, 5, 0x16, 7, 0, 2, 0, 0];
        file.resize(24, 0);
        file.extend([0, 1]);
        for field in [9u32, 38, 32] {
            file.extend(field.to_be_bytes());
        }
        file.extend(kind);
        file.extend(b"ttxt");
        file.resize(70, 0);
        file
    };
    let members = [
        ("README", b"1".to_vec()),
        ("readme", b"2".to_vec()),
        ("._readme", companion(b"lowr")),
        ("._README", companion(b"UPPR")),
    ];
    let types = |bytes: &[u8], name: &str| {
        let found = listing(bytes, name);
        assert_eq!(found.len(), 2, "{name}: {:?}", found.keys());
        ["README", "readme"].map(|path| found[path].1.type_code)
    };
    for count in [3, 4] {
        let upper = (count == 4).then_some(*b"UPPR");
        let members = &members[..count];
        let rar: Vec<_> = members
            .iter()
            .map(|(name, data)| rar5_member(name, data, None, &[]))
            .collect();
        let expected = [upper, Some(*b"lowr")];
        assert_eq!(types(&rar5(&rar), "a.rar"), expected);

        let mut lzh = Vec::new();
        for (name, data) in members {
            let size = (data.len() as u32).to_le_bytes();
            let mut header = [b"-lh0-", &size[..], &size, &[0; 4], &[0x20, 0]].concat();
            header.push(name.len() as u8);
            header.extend(name.as_bytes());
            header.extend(crc16(data).to_le_bytes());
            let sum = header.iter().fold(0, |sum: u8, b| sum.wrapping_add(*b));
            lzh.extend([header.len() as u8, sum]);
            lzh.extend(header);
            lzh.extend(data);
        }
        lzh.push(0);
        assert_eq!(types(&lzh, "a.lha"), expected);
    }
}

// Readers take a zero mode without a file type for a missing one.
#[test]
fn all_permissions_can_be_cleared() {
    let mode = |bytes: &[u8], name: &str, path: &str| listing(bytes, name)[path].1.mode.clone();
    for (level, stored) in [(1, 0o644u16), (2, 0o100_644), (1, 1)] {
        let fixed = if level == 1 {
            dos(DAY)
        } else {
            (DAY as u32).to_le_bytes()
        };
        let extensions = [(0x01, b"f".to_vec()), (0x50, stored.to_le_bytes().to_vec())];
        let extensions = &extensions[usize::from(level == 1)..];
        let source = lha(level, fixed, &[], extensions);
        let out = set(&source, "a.lha", "f", new().with_mode(0));
        assert_eq!(
            mode(&out, "a.lha", "f").as_deref(),
            Some("----------"),
            "{level}"
        );
        let out = set(&out, "a.lha", "f", new().with_mode(0o640));
        assert_eq!(
            mode(&out, "a.lha", "f").as_deref(),
            Some("-rw-r-----"),
            "{level}"
        );
    }
    // A Unix host, attributes of 1.
    let member = |attributes: u64| {
        let mut head = [2u8, 2, 4, 4, 4].to_vec();
        head.extend(vint(attributes, if attributes < 128 { 1 } else { 3 }));
        head.extend(crc32(b"data").to_le_bytes());
        head.extend([0, 1, 1, b'f']);
        rar5(&[[rar5_block(&head), b"data".to_vec()].concat()])
    };
    assert_eq!(
        mode(&member(1), "a.rar", "f").as_deref(),
        Some("---------x")
    );
    for attributes in [0u32, 1, 0o644, 0o100_644] {
        let mut head = [0x74, 0, 0x80, 33, 0].to_vec();
        head.extend([4u32.to_le_bytes(), 4u32.to_le_bytes()].concat());
        head.push(3);
        head.extend([crc32(b"data").to_le_bytes(), dos(DAY)].concat());
        head.extend([20, 0x30, 1, 0]);
        head.extend(attributes.to_le_bytes());
        head.push(b'f');
        let mut source = hex("526172211A0700CF907300000D00000000000000");
        source.extend(&crc32(&head).to_le_bytes()[..2]);
        source.extend(head);
        source.extend(b"data");
        source.extend(hex("C43D7B00400700"));
        let out = set(&source, "a.rar", "f", new().with_mode(0));
        assert_eq!(mode(&out, "a.rar", "f").as_deref(), Some("----------"));
        assert_eq!(listing(&out, "a.rar")["f"].0, b"data");
    }
    for source in [member(1), member(0), member(0o100_644)] {
        let out = set(&source, "a.rar", "f", new().with_mode(0));
        assert_eq!(mode(&out, "a.rar", "f").as_deref(), Some("----------"));
        assert_eq!(listing(&out, "a.rar")["f"].0, b"data");
    }
}
