//! ZIP and TAR times, modes and AppleDouble companions through edit
//! transactions, on archives laid out as other tools write them.
#![cfg(all(feature = "edit", feature = "common", feature = "macintosh"))]

use std::collections::BTreeMap;
use std::process::Command;
use unretro::{
    EditErrorKind, EditTransaction, EntryType, Error, FileAttributes, Loader, Metadata, Timestamp,
    VisitAction,
};

// 2001-02-03 04:05:06.
const DAY: i64 = 981_173_106;
const UNIX_TIME: u16 = 0x5455;
const NTFS: u16 = 0x000a;
const OLD_UNIX: u16 = 0x5855;

fn listing(bytes: &[u8], name: &str) -> BTreeMap<String, (Vec<u8>, Metadata)> {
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

fn commit(bytes: &[u8], name: &str, stage: impl FnOnce(&mut EditTransaction)) -> Vec<u8> {
    let mut tx = edit(bytes, name);
    stage(&mut tx);
    tx.commit_bytes().unwrap()
}

fn set(bytes: &[u8], name: &str, wanted: &FileAttributes) -> Vec<u8> {
    commit(bytes, name, |tx| tx.set_attributes("f", wanted).unwrap())
}

fn modified(bytes: &[u8], name: &str) -> Option<Timestamp> {
    listing(bytes, name)["f"].1.modified
}

fn kind(result: unretro::Result<()>) -> EditErrorKind {
    match result.unwrap_err() {
        Error::Edit(err) => err.kind,
        other => panic!("{other}"),
    }
}

fn rejected(result: unretro::Result<()>) {
    match result.unwrap_err() {
        Error::Edit(err) => assert!(
            matches!(
                err.kind,
                EditErrorKind::UnsupportedMetadata | EditErrorKind::UnsupportedMember
            ),
            "{err}"
        ),
        other => panic!("{other}"),
    }
}

fn utc(seconds: i64) -> FileAttributes {
    FileAttributes::new().with_modified(Timestamp::utc(seconds))
}

fn mac(code: &[u8; 4]) -> FileAttributes {
    FileAttributes::new().with_type_creator(*code, *b"TEST")
}

fn field(id: u16, body: &[u8]) -> Vec<u8> {
    let size = (body.len() as u16).to_le_bytes();
    [&id.to_le_bytes(), &size, body].concat()
}

fn unix_time(seconds: i32) -> Vec<u8> {
    field(UNIX_TIME, &[&[1], &seconds.to_le_bytes()[..]].concat())
}

fn old_unix(seconds: i32) -> Vec<u8> {
    let time = seconds.to_le_bytes();
    field(OLD_UNIX, &[time, time].concat())
}

fn ticks(seconds: i64) -> u64 {
    (seconds + 11_644_473_600) as u64 * 10_000_000
}

fn ntfs(ticks: u64) -> Vec<u8> {
    let time = ticks.to_le_bytes();
    field(
        NTFS,
        &[&[0, 0, 0, 0, 1, 0, 24, 0], &time[..], &time, &time].concat(),
    )
}

// The time and date words of a wall-clock time.
fn dos(seconds: i64) -> [u8; 4] {
    let (days, clock) = (seconds.div_euclid(86_400), seconds.rem_euclid(86_400));
    let date = (1980..2108)
        .flat_map(|y| (1..13).flat_map(move |m| (1..32).map(move |d| (y, m, d))))
        .find(|&(y, m, d)| Timestamp::civil_seconds(y, m, d, 0, 0, 0) == Some(days * 86_400))
        .map(|(y, m, d)| ((y as u16 - 1980) << 9) | ((m as u16) << 5) | d as u16)
        .unwrap();
    let time = ((clock / 3600) << 11) | ((clock / 60 % 60) << 5) | (clock % 60 / 2);
    let [t, d] = [(time as u16).to_le_bytes(), date.to_le_bytes()];
    [t[0], t[1], d[0], d[1]]
}

// Name, data, local and central extra field.
type Stored<'a> = (&'a str, &'a [u8], &'a [u8], &'a [u8]);

fn zip_of(stamp: [u8; 4], members: &[Stored<'_>]) -> Vec<u8> {
    let (mut out, mut directory) = (Vec::new(), Vec::new());
    for (name, data, local, central) in members {
        let mut crc = flate2::Crc::new();
        crc.update(data);
        let size = (data.len() as u32).to_le_bytes();
        let name_len = (name.len() as u16).to_le_bytes();
        let fixed = |extra: &[u8]| {
            let extra_len = (extra.len() as u16).to_le_bytes();
            [
                &[20, 0, 0, 0, 0, 0][..],
                &stamp,
                &crc.sum().to_le_bytes(),
                &size,
                &size,
                &name_len,
                &extra_len,
            ]
            .concat()
        };
        let offset = (out.len() as u32).to_le_bytes();
        directory.extend([b"PK\x01\x02\x14\x03", &fixed(central)[..]].concat());
        directory.extend([0; 6]);
        directory.extend((0o100_644u32 << 16).to_le_bytes());
        directory.extend(offset);
        directory.extend([name.as_bytes(), central].concat());
        out.extend(
            [
                b"PK\x03\x04",
                &fixed(local)[..],
                name.as_bytes(),
                local,
                data,
            ]
            .concat(),
        );
    }
    let count = (members.len() as u16).to_le_bytes();
    let (at, len) = (out.len() as u32, directory.len() as u32);
    out.extend(directory);
    out.extend(b"PK\x05\x06\0\0\0\0");
    out.extend([count, count].concat());
    out.extend([len.to_le_bytes(), at.to_le_bytes()].concat());
    out.extend([0, 0]);
    out
}

fn one_zip(wall: i64, local: &[u8], central: &[u8]) -> Vec<u8> {
    zip_of(dos(wall), &[("f", b"data", local, central)])
}

// The DOS words and extra fields of the local and central headers of `f`,
// the first member.
fn headers(zip: &[u8]) -> [([u8; 4], Vec<u8>); 2] {
    let central = zip.windows(4).rposition(|w| w == b"PK\x01\x02").unwrap();
    [(0, 10, 26, 30), (central, 12, 28, 46)].map(|(start, time, lengths, fixed)| {
        let header = &zip[start..];
        let word = |at| usize::from(u16::from_le_bytes([header[at], header[at + 1]]));
        let extra = fixed + word(lengths);
        (
            header[time..time + 4].try_into().unwrap(),
            header[extra..extra + word(lengths + 2)].to_vec(),
        )
    })
}

fn tar_header(name: &str, size: usize, mode: u32, mtime: u64) -> tar::Header {
    let mut header = tar::Header::new_ustar();
    header.set_path(name).unwrap();
    header.set_size(size as u64);
    header.set_mode(mode);
    header.set_mtime(mtime);
    header.set_uid(7);
    header.set_cksum();
    header
}

fn tar_of(pax: &[(&str, &[u8])], mode: u32, mtime: u64) -> Vec<u8> {
    let mut writer = tar::Builder::new(Vec::new());
    if !pax.is_empty() {
        writer.append_pax_extensions(pax.iter().copied()).unwrap();
    }
    writer
        .append(&tar_header("f", 4, mode, mtime), &b"data"[..])
        .unwrap();
    writer
        .append(&tar_header("last", 4, 0o644, 1), &b"last"[..])
        .unwrap();
    writer.into_inner().unwrap()
}

// The pax records and ustar time of `f`.
fn tar_records(bytes: &[u8]) -> (Vec<(String, Vec<u8>)>, u64) {
    let mut archive = tar::Archive::new(bytes);
    for entry in archive.entries().unwrap() {
        let mut entry = entry.unwrap();
        if entry.path_bytes().as_ref() != b"f" {
            continue;
        }
        let mtime = entry.header().mtime().unwrap();
        let pax = entry.pax_extensions().unwrap();
        let records = pax.into_iter().flatten().map(|record| {
            let record = record.unwrap();
            (
                record.key().unwrap().to_owned(),
                record.value_bytes().to_vec(),
            )
        });
        return (records.collect(), mtime);
    }
    panic!("no such member");
}

#[test]
fn companions_are_written_before_their_owners_in_linear_time() {
    const COUNT: usize = 20_000;
    let started = std::time::Instant::now();
    let out = commit(&[0; 1024], "a.tar", |tx| {
        for i in 0..COUNT {
            // Both orders; the second pair comes from the attributes.
            tx.add(&format!("b{i}"), []).unwrap();
            tx.add(&format!("a{i}"), []).unwrap();
        }
        for i in 0..COUNT {
            tx.set_attributes(&format!("a{i}"), &mac(b"TEXT")).unwrap();
        }
    });
    let sidecar = listing(&out, "a.tar");
    assert_eq!(sidecar.len(), 2 * COUNT);
    let mut data = Vec::new();
    tar::Archive::new(out.as_slice())
        .entries()
        .unwrap()
        .map(Result::unwrap)
        .find(|e| e.path_bytes().as_ref() == b"._a0")
        .map(|mut e| std::io::Read::read_to_end(&mut e, &mut data))
        .unwrap()
        .unwrap();
    let out = commit(&[0; 1024], "a.tar", |tx| {
        for i in 0..COUNT {
            tx.add(&format!("._x{i}"), data.clone()).unwrap();
            tx.add(&format!("x{i}"), []).unwrap();
        }
        tx.add("._alone", data.clone()).unwrap();
    });
    let names: Vec<_> = tar::Archive::new(out.as_slice())
        .entries()
        .unwrap()
        .map(|e| String::from_utf8(e.unwrap().path_bytes().into_owned()).unwrap())
        .collect();
    let wanted: Vec<_> = (0..COUNT)
        .flat_map(|i| [format!("._x{i}"), format!("x{i}")])
        .chain(["._alone".to_owned()])
        .collect();
    assert_eq!(names, wanted);
    // Half as many pairs took 31 s in a release build when this was quadratic.
    assert!(started.elapsed().as_secs() < 60, "{:?}", started.elapsed());
}

#[test]
fn names_that_differ_in_case_keep_their_own_companions() {
    for (name, empty) in [("a.zip", zip_of([0; 4], &[])), ("a.tar", vec![0; 1024])] {
        let both = commit(&empty, name, |tx| {
            tx.add_with("README", b"1".as_slice(), &mac(b"UPPR"))
                .unwrap();
            tx.add_with("readme", b"2".as_slice(), &mac(b"lowr"))
                .unwrap();
        });
        let found = listing(&both, name);
        assert_eq!(found["README"].1.type_code, Some(*b"UPPR"), "{name}");
        assert_eq!(found["readme"].1.type_code, Some(*b"lowr"), "{name}");
        assert_eq!(found.len(), 2, "{name}");

        // Only one has a companion.
        let single = commit(&empty, name, |tx| {
            tx.add("README", b"1".as_slice()).unwrap();
            tx.add_with("readme", b"2".as_slice(), &mac(b"lowr"))
                .unwrap();
        });
        let found = listing(&single, name);
        assert_eq!(found["README"].1.type_code, None, "{name}");
        assert_eq!(found["readme"].1.type_code, Some(*b"lowr"), "{name}");
        assert_eq!(found.len(), 2, "{name}");

        // A companion in another case still counts while its owner is clear.
        let sidecar = edit(&single, name);
        let sidecar = ["__MACOSX/._readme", "._readme"]
            .iter()
            .find_map(|path| sidecar.read(path).ok())
            .unwrap();
        let folded = commit(&empty, name, |tx| {
            tx.add("README", b"1".as_slice()).unwrap();
            tx.add("._readme", sidecar.clone()).unwrap();
        });
        let found = listing(&folded, name);
        assert_eq!(found["README"].1.type_code, Some(*b"lowr"), "{name}");
        assert_eq!(found.len(), 1, "{name}");
        // Adding a second owner would silently cut the first one off.
        let mut tx = edit(&folded, name);
        assert_eq!(kind(tx.add("ReadMe", [])), EditErrorKind::Conflict);
        assert_eq!(tx.commit_bytes().unwrap(), folded);
        let unclear = commit(&empty, name, |tx| {
            tx.add("README", b"1".as_slice()).unwrap();
            tx.add("ReadMe", []).unwrap();
            tx.add("._readme", sidecar).unwrap();
        });
        let found = listing(&unclear, name);
        assert_eq!(found["README"].1.type_code, None, "{name}");
        assert_eq!(found["ReadMe"].1.type_code, None, "{name}");
        assert_eq!(found.len(), 3, "{name}");
    }
}

#[test]
fn zip_reads_and_updates_every_utc_field() {
    let local = Some(Timestamp::local(DAY));
    let time = |seconds| Some(Timestamp::utc(seconds));
    let [five, ntfs_field, old] = [unix_time(500), ntfs(ticks(600) + 7), old_unix(700)];
    let access_only = field(UNIX_TIME, &[2, 9, 9, 9, 9]);
    let cases: Vec<(Vec<u8>, Vec<u8>, Option<Timestamp>)> = vec![
        (vec![], vec![], local),
        (
            [&old[..], &ntfs_field, &five].concat(),
            five.clone(),
            time(500),
        ),
        (
            five.clone(),
            [&old[..], &ntfs_field, &five].concat(),
            time(500),
        ),
        (vec![], [&old[..], &ntfs_field].concat(), time(600)),
        (vec![], old.clone(), time(700)),
        // Only in the local header; the central one wins if both have a time.
        (old.clone(), vec![], time(700)),
        (ntfs_field.clone(), vec![], time(600)),
        (five.clone(), old.clone(), time(700)),
        (
            vec![],
            [access_only.clone(), old.clone()].concat(),
            time(700),
        ),
        (access_only.clone(), access_only, local),
        // Without a time in them.
        (vec![], ntfs(0), local),
        (vec![], field(NTFS, &[0; 4]), local),
        (vec![], field(NTFS, &[0, 0, 0, 0, 1, 0, 24, 0, 1]), local),
        (vec![], field(NTFS, &[0, 0, 0, 0, 1, 0, 255, 255]), local),
        (vec![], field(OLD_UNIX, &[1, 2, 3, 4]), local),
    ];
    for (i, (in_local, in_central, want)) in cases.into_iter().enumerate() {
        let zip = one_zip(DAY, &in_local, &in_central);
        assert_eq!(modified(&zip, "a.zip"), want, "case {i}");
        // Every time the reader reports can be written back, changing nothing.
        let mut same = FileAttributes::from(&listing(&zip, "a.zip")["f"].1);
        same.mode = None;
        assert!(set(&zip, "a.zip", &same) == zip, "case {i}");
        let out = set(&zip, "a.zip", &utc(DAY + 1000));
        assert_eq!(modified(&out, "a.zip"), time(DAY + 1000), "case {i}");
        let zone_less = FileAttributes::new().with_modified(Timestamp::local(DAY + 2));
        if want == local {
            let out = set(&zip, "a.zip", &zone_less);
            assert_eq!(modified(&out, "a.zip"), Some(Timestamp::local(DAY + 2)));
        } else {
            rejected(edit(&zip, "a.zip").set_attributes("f", &zone_less));
        }
    }
    // NTFS times reach beyond 32 bits, the other fields do not.
    let zip = one_zip(DAY, &[], &ntfs(ticks(1 << 32)));
    assert_eq!(modified(&zip, "a.zip"), time(1 << 32));
    let out = set(&zip, "a.zip", &utc(1 << 33));
    assert_eq!(modified(&out, "a.zip"), time(1 << 33));
    let zip = one_zip(DAY, &[], &five);
    rejected(edit(&zip, "a.zip").set_attributes("f", &utc(1 << 33)));
    // A 0x5455 field too short for what it announces hides an added time.
    for body in [&[][..], &[1], &[1, 2, 3]] {
        let zip = one_zip(DAY, &[], &field(UNIX_TIME, body));
        assert_eq!(modified(&zip, "a.zip"), local);
        rejected(edit(&zip, "a.zip").set_attributes("f", &utc(5)));
    }
}

#[test]
fn zip_keeps_the_zone_of_the_dos_time() {
    let far = DAY + 10_000_000;
    for (wall, want) in [
        (DAY, 0),
        (DAY + 3600, 3600),
        (DAY - 9 * 3600 - 1800, -9 * 3600 - 1800),
        (DAY + 5 * 3600 + 2700, 5 * 3600 + 2700),
        // Rounded up to the next DOS second.
        (DAY + 7202, 7200),
        // Not a zone.
        (DAY + 600, 0),
        (DAY + 15 * 3600, 0),
    ] {
        let zip = one_zip(wall, &unix_time(DAY as i32), &unix_time(DAY as i32));
        let out = set(&zip, "a.zip", &utc(far));
        for (stamp, extra) in headers(&out) {
            assert_eq!(stamp, dos(far + want), "{wall}");
            assert_eq!(extra, unix_time(far as i32));
        }
    }
    // Without an old UTC time the zone is unknown.
    let out = set(&one_zip(DAY + 3600, &[], &[]), "a.zip", &utc(far));
    assert_eq!(headers(&out)[1].0, dos(far));
}

#[test]
fn zip_leaves_an_equal_time_alone() {
    let precise = ntfs(ticks(DAY) + 1_234_567);
    let zip = one_zip(DAY, &unix_time(DAY as i32), &precise);
    let out = set(&zip, "a.zip", &utc(DAY).with_mode(0o600));
    assert_eq!(headers(&out), headers(&zip));
    // Only the field that differs changes.
    let both = [precise.clone(), unix_time(5)].concat();
    let zip = one_zip(DAY, &both, &both);
    let out = set(&zip, "a.zip", &utc(DAY));
    let want = [precise, unix_time(DAY as i32)].concat();
    assert_eq!(headers(&out)[0].1, want);
    assert_eq!(headers(&out)[1].1, want);
}

#[test]
fn zip_rejects_times_that_do_not_fit_when_staging() {
    let local = FileAttributes::new().with_modified(Timestamp::local(DAY));
    // Nine more bytes exceed the 16-bit length of the extra field.
    let filler = field(0x7855, &vec![0; 65_535 - 4 - 8]);
    for (a, b) in [(&filler[..], &[][..]), (&[], &filler[..])] {
        let zip = one_zip(DAY, a, b);
        rejected(edit(&zip, "a.zip").set_attributes("f", &utc(5)));
        set(&zip, "a.zip", &local);
    }
    let exact = field(0x7855, &vec![0; 65_535 - 4 - 9]);
    set(&one_zip(DAY, &exact, &exact), "a.zip", &utc(5));
    for one in [
        unix_time(5),
        ntfs(ticks(5)),
        old_unix(5),
        field(UNIX_TIME, &[0]),
    ] {
        let twice = [&one[..], &one].concat();
        for (a, b) in [(&twice, &one), (&one, &twice)] {
            let zip = one_zip(DAY, a, b);
            rejected(edit(&zip, "a.zip").set_attributes("f", &utc(6)));
            rejected(edit(&zip, "a.zip").set_attributes("f", &local));
        }
    }
}

#[test]
fn zip_refuses_a_backslash_before_attributes_matter() {
    let mut tx = edit(&zip_of([0; 4], &[]), "a.zip");
    let bits = FileAttributes::new().with_dos_attributes(1);
    assert!(tx.add_with(r"a\b", [], &bits).is_err());
    assert!(tx.add(r"a\b", []).is_err());
}

#[test]
fn tar_members_with_unknown_pax_keys_take_attributes() {
    let xattr = ("LIBARCHIVE.xattr.user.x", b"aGVsbG8".as_slice());
    let raw = ("SCHILY.xattr.user.x", b"he=llo\xff".as_slice());
    let tar = tar_of(&[("mtime", b"5.25"), xattr, raw], 0o644, 5);
    let before = tar_records(&tar).0;

    let out = set(&tar, "a.tar", &mac(b"TEXT"));
    assert_eq!(listing(&out, "a.tar")["f"].1.type_code, Some(*b"TEXT"));
    assert_eq!(tar_records(&out).0, before);

    let out = set(&tar, "a.tar", &utc(DAY).with_mode(0o700));
    let found = &listing(&out, "a.tar")["f"];
    assert_eq!(FileAttributes::from(&found.1), utc(DAY).with_mode(0o700));
    let (mut records, mtime) = tar_records(&out);
    assert_eq!(mtime, DAY as u64);
    assert_eq!(records.remove(0).1, DAY.to_string().as_bytes());
    assert_eq!(records, before[1..]);
    // Its data still belongs to what the records describe.
    assert!(edit(&tar, "a.tar").replace("f", b"new").is_err());

    let sized = tar_of(&[("size", b"4")], 0o644, 5);
    let out = set(&sized, "a.tar", &utc(-5));
    let found = listing(&out, "a.tar");
    assert_eq!(found["f"].0, b"data");
    assert_eq!(found["f"].1.modified, Some(Timestamp::utc(-5)));
    assert_eq!(found["last"].0, b"last");
}

#[test]
fn tar_keeps_special_mode_bits() {
    let tar = tar_of(&[], 0o4755, 5);
    let mode = |bytes: &[u8]| listing(bytes, "a.tar")["f"].1.mode.clone().unwrap();
    let out = set(&tar, "a.tar", &utc(DAY));
    assert_eq!(mode(&out), "-rwsr-xr-x");
    let out = set(&tar, "a.tar", &FileAttributes::new().with_mode(0o711));
    assert_eq!(mode(&out), "-rws--x--x");
    let out = set(&tar, "a.tar", &mac(b"TEXT"));
    assert_eq!(mode(&out), "-rwsr-xr-x");
}

#[test]
fn tar_times_outside_the_ustar_field_take_a_pax_record() {
    let plain = tar_of(&[], 0o644, 5);
    let dated = tar_of(&[("mtime", b"-4.5"), ("comment", b"kept")], 0o644, 5);
    let other = tar_of(&[("comment", b"kept")], 0o644, 5);
    assert_eq!(modified(&dated, "a.tar"), Some(Timestamp::utc(-5)));
    for tar in [&plain, &dated, &other] {
        for seconds in [-6, -1 << 40, 1 << 33, 1 << 40, i64::MAX, -i64::MAX] {
            let out = set(tar, "a.tar", &utc(seconds));
            assert_eq!(modified(&out, "a.tar"), Some(Timestamp::utc(seconds)));
            let (records, _) = tar_records(&out);
            let kept = records.iter().filter(|(key, _)| key == "comment").count();
            assert_eq!(kept, usize::from(tar != &plain));
            assert_eq!(records.len(), kept + 1);
            // And back into the field.
            let back = set(&out, "a.tar", &utc(DAY));
            assert_eq!(modified(&back, "a.tar"), Some(Timestamp::utc(DAY)));
            assert_eq!(tar_records(&back).1, DAY as u64);
        }
        rejected(edit(tar, "a.tar").set_attributes("f", &utc(i64::MIN)));
        let out = set(tar, "a.tar", &utc((1 << 33) - 1));
        assert_eq!(tar_records(&out).1, (1 << 33) - 1);
    }
    let out = commit(&plain, "a.tar", |tx| {
        tx.add_with("new", b"x".as_slice(), &utc(-5)).unwrap();
    });
    assert_eq!(
        listing(&out, "a.tar")["new"].1.modified,
        Some(Timestamp::utc(-5))
    );
    // The fraction of an unchanged time stays.
    assert!(set(&dated, "a.tar", &utc(-5)) == dated);
}

#[test]
fn tar_pax_headers_never_outgrow_their_limit() {
    // The last record counts. Updating each would exceed the 1 MiB limit.
    let records = vec![("mtime", b"1".as_slice()); 70_000];
    let out = set(&tar_of(&records, 0o644, 5), "a.tar", &utc(DAY));
    assert_eq!(modified(&out, "a.tar"), Some(Timestamp::utc(DAY)));
    let long = vec![b'c'; (1 << 20) - 40];
    let tar = tar_of(&[("comment", &long)], 0o644, 5);
    rejected(edit(&tar, "a.tar").set_attributes("f", &utc(-5)));
    set(&tar, "a.tar", &mac(b"TEXT"));
}

#[test]
fn a_new_pax_time_keeps_later_sized_links_readable() {
    let mut writer = tar::Builder::new(Vec::new());
    writer
        .append(&tar_header("f", 4, 0o644, 5), &b"data"[..])
        .unwrap();
    // Old writers repeat the size of the target on a link without data.
    let mut link = tar_header("link", 4, 0o644, 5);
    link.set_entry_type(tar::EntryType::Link);
    link.set_link_name("f").unwrap();
    link.set_cksum();
    let mut tar = writer.into_inner().unwrap();
    let last = tar_header("last", 4, 0o644, 1);
    tar.truncate(1024);
    tar.extend(link.as_bytes());
    tar.extend(last.as_bytes());
    tar.extend(b"last");
    tar.resize(1024 + 512 * 3 + 1024, 0);
    let out = set(&tar, "a.tar", &utc(-5));
    let found = listing(&out, "a.tar");
    assert_eq!(found["f"].1.modified, Some(Timestamp::utc(-5)));
    assert_eq!(found["last"].0, b"last");
}

#[test]
fn a_pax_link_with_its_own_data_blocks_changes_of_its_target() {
    // Extraction writes the link's data and attributes over the target.
    let mut writer = tar::Builder::new(Vec::new());
    writer
        .append_pax_extensions([("comment", b"x".as_slice())])
        .unwrap();
    writer
        .append(&tar_header("f", 4, 0o644, 5), &b"data"[..])
        .unwrap();
    let mut link = tar_header("link", 4, 0o644, 5);
    link.set_entry_type(tar::EntryType::Link);
    link.set_link_name("f").unwrap();
    link.set_cksum();
    writer.append(&link, &b"data"[..]).unwrap();
    let tar = writer.into_inner().unwrap();
    rejected(edit(&tar, "a.tar").set_attributes("f", &utc(DAY)));
    let out = set(&tar, "a.tar", &mac(b"TEXT"));
    assert_eq!(listing(&out, "a.tar")["f"].1.type_code, Some(*b"TEXT"));
}

fn run(tool: &str, args: &[&str], path: &std::path::Path) -> Option<String> {
    let out = match Command::new(tool)
        .args(args)
        .arg(path)
        .env("TZ", "UTC")
        .output()
    {
        Ok(out) => out,
        Err(_) => {
            println!("{tool} is not installed: skipped");
            return None;
        }
    };
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(
        out.status.success(),
        "{tool}: {text}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    Some(text)
}

#[test]
fn other_tools_read_the_results() {
    let dir = tempfile::tempdir().unwrap();
    let wall = DAY + 3600;
    for (i, (local, central)) in [
        (vec![], vec![]),
        (vec![], ntfs(ticks(DAY))),
        (old_unix(DAY as i32), old_unix(DAY as i32)),
        (unix_time(DAY as i32), field(UNIX_TIME, &[2])),
    ]
    .into_iter()
    .enumerate()
    {
        let out = set(
            &one_zip(wall, &local, &central),
            "a.zip",
            &utc(DAY + 86_400),
        );
        let path = dir.path().join(format!("{i}.zip"));
        std::fs::write(&path, out).unwrap();
        run("unzip", &["-tqq"], &path);
        run("zipinfo", &["-v"], &path);
        run("7zz", &["t"], &path);
        run(
            "python3",
            &[
                "-I",
                "-c",
                "import sys, zipfile\nassert zipfile.ZipFile(sys.argv[1]).testzip() is None",
            ],
            &path,
        );
    }
    let tar = tar_of(&[("SCHILY.xattr.user.x", b"y")], 0o644, 5);
    for (i, seconds) in [-5, 1 << 33].into_iter().enumerate() {
        let out = set(&tar, "a.tar", &utc(seconds));
        let path = dir.path().join(format!("{i}.tar"));
        std::fs::write(&path, out).unwrap();
        run("tar", &["-tvf"], &path);
        run("7zz", &["t"], &path);
        let script = format!(
            "import sys, tarfile\nm = tarfile.open(sys.argv[1]).getmembers()\nassert m[0].mtime == {seconds}, m[0].mtime\nassert len(m) == 2"
        );
        run("python3", &["-I", "-c", &script], &path);
    }
}

const ACL: &str = "user::rw-,user:1001:r--:1001,group::r--,mask::r--,other::r--";

#[test]
fn tar_modes_do_not_contradict_an_access_control_list() {
    let mode = |mode| FileAttributes::new().with_mode(mode);
    for (key, value) in [
        ("SCHILY.acl.access", ACL.as_bytes()),
        ("SCHILY.acl.ace", b"everyone@:rwx::allow"),
        ("SCHILY.xattr.system.posix_acl_access", b"\x02\0\0\0"),
        ("LIBARCHIVE.xattr.system.nfs4_acl", b"AAAA"),
    ] {
        let tar = tar_of(&[(key, value)], 0o4644, 5);
        let mut tx = edit(&tar, "a.tar");
        rejected(tx.set_attributes("f", &mode(0o600)));
        assert_eq!(tx.commit_bytes().unwrap(), tar, "{key}");
        // Copying what the reader reported changes nothing.
        let out = set(&tar, "a.tar", &utc(DAY).with_mode(0o644));
        assert_eq!(
            listing(&out, "a.tar")["f"].1.mode.as_deref(),
            Some("-rwSr--r--")
        );
    }
    for (key, value) in [
        ("SCHILY.acl.access", b"".as_slice()),
        ("SCHILY.acl.default", ACL.as_bytes()),
    ] {
        let source = tar_of(&[(key, value)], 0o644, 5);
        let out = set(&source, "a.tar", &mode(0o600));
        assert_eq!(
            listing(&out, "a.tar")["f"].1.mode.as_deref(),
            Some("-rw-------")
        );
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.tar");
        let listed = |bytes: &[u8]| {
            std::fs::write(&path, bytes).unwrap();
            run("tar", &["-tvf"], &path)
        };
        // The tar of Windows shows no permissions beside such a record.
        if listed(&source).is_some_and(|text| text.starts_with("-rw-r--r--")) {
            let text = listed(&out).unwrap();
            assert!(text.starts_with("-rw-------"), "{text}");
        }
    }
}

// What an editor writes beside `owner`.
fn companion(code: &[u8; 4], fork: Option<&[u8]>) -> Vec<u8> {
    let zip = commit(&zip_of([0; 4], &[]), "a.zip", |tx| {
        tx.add_with("x", [], &mac(code)).unwrap();
        if let Some(fork) = fork {
            tx.add("x/..namedfork/rsrc", fork).unwrap();
        }
    });
    edit(&zip, "a.zip").read("__MACOSX/._x").unwrap()
}

// A resource fork with one 'TEXT' resource, ID 128.
fn fork(text: &[u8]) -> Vec<u8> {
    let data_len = 4 + text.len() as u32;
    let mut out = Vec::new();
    for n in [256, 256 + data_len, data_len, 50] {
        out.extend(n.to_be_bytes());
    }
    out.resize(256, 0);
    out.extend((text.len() as u32).to_be_bytes());
    out.extend(text);
    out.extend([0; 24]);
    for n in [28u16, 50, 0] {
        out.extend(n.to_be_bytes());
    }
    out.extend(b"TEXT");
    for n in [0u16, 10, 128, 0xffff, 0, 0, 0, 0] {
        out.extend(n.to_be_bytes());
    }
    out
}

fn empties() -> [(&'static str, Vec<u8>); 2] {
    [("a.zip", zip_of([0; 4], &[])), ("a.tar", vec![0; 1024])]
}

#[test]
fn a_companion_below_macosx_belongs_to_one_file() {
    for (name, empty) in empties() {
        let both = commit(&empty, name, |tx| {
            tx.add("App", []).unwrap();
            tx.add("__MACOSX/App", []).unwrap();
        });
        for (path, other) in [("App", "__MACOSX/App"), ("__MACOSX/App", "App")] {
            let out = commit(&both, name, |tx| {
                tx.set_attributes(path, &mac(b"APPL")).unwrap();
            });
            let found = listing(&out, name);
            assert_eq!(found[path].1.type_code, Some(*b"APPL"), "{name}: {path}");
            assert_eq!(found[other].1.type_code, None, "{name}: {path}");
            assert_eq!(found.len(), 2, "{name}: {:?}", found.keys());
        }
    }
}

#[test]
fn the_companion_that_readers_apply_is_the_one_that_changes() {
    for (name, empty) in empties() {
        for sidecar in ["._app", "__MACOSX/._APP"] {
            let folded = commit(&empty, name, |tx| {
                tx.add("App", []).unwrap();
                tx.add(sidecar, companion(b"TEXT", None)).unwrap();
            });
            let out = commit(&folded, name, |tx| {
                tx.set_attributes("App", &mac(b"APPL")).unwrap();
                tx.add("App/..namedfork/rsrc", fork(b"one")).unwrap();
            });
            let found = listing(&out, name);
            assert_eq!(
                found["App"].1.type_code,
                Some(*b"APPL"),
                "{name}: {sidecar}"
            );
            assert_eq!(found["App/..namedfork/rsrc"].0, fork(b"one"));
            assert_eq!(found.len(), 2, "{name}: {:?}", found.keys());
        }
    }
    // The owner and its companion differ in more than case.
    let tar = commit(&[0; 1024], "a.tar", |tx| {
        tx.add("App", []).unwrap();
        tx.add("__._App", companion(b"TEXT", None)).unwrap();
    });
    let mut tar = tar;
    let at = tar.windows(7).position(|w| w == b"__._App").unwrap();
    tar[at..at + 7].copy_from_slice(b"./._App");
    let header = &mut tar[at..at + 512];
    header[148..156].fill(b' ');
    let sum: u32 = header.iter().map(|&b| u32::from(b)).sum();
    header[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
    assert_eq!(listing(&tar, "a.tar")["App"].1.type_code, Some(*b"TEXT"));
    let out = set_path(&tar, "App", &mac(b"APPL"));
    let found = listing(&out, "a.tar");
    assert_eq!(found["App"].1.type_code, Some(*b"APPL"));
    assert_eq!(found.len(), 1, "{:?}", found.keys());
}

fn set_path(tar: &[u8], path: &str, wanted: &FileAttributes) -> Vec<u8> {
    commit(tar, "a.tar", |tx| tx.set_attributes(path, wanted).unwrap())
}

#[test]
fn new_files_do_not_hide_a_companion() {
    let empty = zip_of([0; 4], &[]);
    let stored = commit(&empty, "a.zip", |tx| {
        tx.add_with("App", [], &mac(b"APPL")).unwrap();
    });
    let mut tx = edit(&empty, "a.zip");
    tx.add_with("App", [], &mac(b"APPL")).unwrap();
    for mut tx in [tx, edit(&stored, "a.zip")] {
        for path in ["._App", "._app"] {
            let result = tx.add(path, b"notes".as_slice());
            assert_eq!(kind(result), EditErrorKind::Conflict, "{path}");
        }
        // Nothing was staged, and other names are free.
        tx.add("._Other", b"notes".as_slice()).unwrap();
        tx.add("app", []).unwrap();
        let found = listing(&tx.commit_bytes().unwrap(), "a.zip");
        assert_eq!(found["App"].1.type_code, Some(*b"APPL"));
        assert_eq!(found["app"].1.type_code, None);
        assert_eq!(found["._Other"].0, b"notes");
        assert_eq!(found.len(), 3);
    }
    // Without the companion the name is free.
    let mut tx = edit(&stored, "a.zip");
    tx.delete("__MACOSX/._App").unwrap();
    tx.add("._App", b"notes".as_slice()).unwrap();
    assert_eq!(listing(&tx.commit_bytes().unwrap(), "a.zip").len(), 2);
}

#[test]
fn resources_are_edited_through_the_path_that_reads_them() {
    const RSRC: &str = "App/..namedfork/rsrc";
    const TEXT: &str = "TEXT/#128";
    for (name, empty) in empties() {
        let stored = commit(&empty, name, |tx| {
            tx.add_with("App", b"data".as_slice(), &mac(b"TEXT"))
                .unwrap();
            tx.add(RSRC, fork(b"one")).unwrap();
        });
        // Attributes can come before, between and after.
        for step in 0..3 {
            let mut tx = edit(&stored, name);
            let set = |tx: &mut EditTransaction, at| {
                if at == step {
                    tx.set_attributes("App", &mac(b"APPL")).unwrap();
                }
            };
            set(&mut tx, 0);
            assert_eq!(tx.container(RSRC).unwrap().read(TEXT).unwrap(), b"one");
            set(&mut tx, 1);
            tx.container(RSRC)
                .unwrap()
                .replace(TEXT, b"longer".as_slice())
                .unwrap();
            set(&mut tx, 2);
            assert!(tx.read(RSRC).unwrap().windows(6).any(|w| w == b"longer"));
            // As in formats with forks of their own.
            assert_eq!(kind(tx.replace(RSRC, fork(b"x"))), EditErrorKind::Conflict);
            let out = tx.commit_bytes().unwrap();
            let found = listing(&out, name);
            assert_eq!(found["App"].1.type_code, Some(*b"APPL"), "{name} {step}");
            assert_eq!(found["App"].0, b"data");
            let mut tx = edit(&out, name);
            assert_eq!(tx.container(RSRC).unwrap().read(TEXT).unwrap(), b"longer");
            // Looking inside changes nothing and blocks nothing.
            assert_eq!(tx.commit_bytes().unwrap(), out);
            let mut tx = edit(&out, name);
            tx.set_attributes("App", &mac(b"TEXT")).unwrap();
            tx.container(RSRC).unwrap();
            tx.replace(RSRC, fork(b"two")).unwrap();
            let found = listing(&tx.commit_bytes().unwrap(), name);
            assert_eq!(found[RSRC].0, fork(b"two"));
            assert_eq!(found["App"].1.type_code, Some(*b"TEXT"));
        }
        let plain = commit(&empty, name, |tx| tx.add("App", []).unwrap());
        let mut tx = edit(&plain, name);
        assert_eq!(kind(tx.container(RSRC).map(drop)), EditErrorKind::NotFound);
        // The AppleDouble file takes no level of its own.
        let shallow = |depth| {
            let loader = Loader::from_bytes(stored.clone(), name).with_max_depth(depth);
            loader.edit().unwrap().container(RSRC).map(drop)
        };
        shallow(2).unwrap();
        assert!(shallow(1).is_err());
    }
}

#[test]
fn an_empty_fork_is_refused_where_it_would_be_none() {
    const RSRC: &str = "App/..namedfork/rsrc";
    for (name, empty) in empties() {
        let mut tx = edit(&empty, name);
        tx.add("App", []).unwrap();
        assert_eq!(kind(tx.add(RSRC, [])), EditErrorKind::UnsupportedMember);
        assert_eq!(kind(tx.read(RSRC).map(drop)), EditErrorKind::NotFound);
        tx.add(RSRC, fork(b"one")).unwrap();
        assert_eq!(kind(tx.replace(RSRC, [])), EditErrorKind::UnsupportedMember);
        assert_eq!(tx.read(RSRC).unwrap(), fork(b"one"));
        tx.delete(RSRC).unwrap();
        assert_eq!(kind(tx.read(RSRC).map(drop)), EditErrorKind::NotFound);
        tx.add(RSRC, fork(b"two")).unwrap();
        let found = listing(&tx.commit_bytes().unwrap(), name);
        assert_eq!(found[RSRC].0, fork(b"two"));
    }
}
