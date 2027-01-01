use super::*;
use crate::compat::{ToString, format, vec};
#[cfg(feature = "edit")]
use crate::formats::common::bzip2_container::Bzip2;
use crate::formats::common::compress::Lzw;
#[cfg(feature = "edit")]
use crate::formats::common::compress::{StringPieces, Strings};
use crate::formats::common::gzip::{Gzip, MemberMark, Members};
#[cfg(all(feature = "edit", feature = "xz"))]
use crate::formats::common::xz::Xz;
use std::io::Write;

fn gzip(data: &[u8], level: u32) -> Vec<u8> {
    let mut out = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::new(level));
    out.write_all(data).unwrap();
    out.finish().unwrap()
}

// Several members, one of them empty, and bytes that are not part of any.
fn members(data: &[u8]) -> Vec<u8> {
    let (first, rest) = data.split_at(data.len() / 3);
    let (second, third) = rest.split_at(rest.len() / 2);
    let mut out = gzip(first, 9);
    out.extend(gzip(second, 0));
    out.extend(gzip(b"", 6));
    out.extend(gzip(third, 1));
    out.extend(b"tail");
    out
}

#[cfg(feature = "edit")]
fn bzip2(data: &[u8]) -> Vec<u8> {
    let (first, rest) = data.split_at(data.len() / 3);
    let mut out = Vec::new();
    for (data, level) in [(first, 1), (&b""[..], 9), (rest, 9)] {
        let mut stream =
            ::bzip2::write::BzEncoder::new(Vec::new(), ::bzip2::Compression::new(level));
        stream.write_all(data).unwrap();
        out.extend(stream.finish().unwrap());
    }
    out.extend(b"tail");
    out
}

// Neither trivial nor impossible to compress.
fn noise(len: usize, mut seed: u32) -> Vec<u8> {
    (0..len)
        .map(|at| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            if at / 1000 % 3 == 0 {
                (at % 7) as u8
            } else {
                (seed >> 28) as u8
            }
        })
        .collect()
}

fn files() -> Vec<(String, Vec<u8>)> {
    (0..60u32)
        .map(|i| {
            let len = match i {
                7 => 5 << 20,
                20 => 0,
                _ => (i * 7919 % 90_000) as usize,
            };
            (format!("d{}/{}", i % 5, 1000 - i), noise(len, i))
        })
        .collect()
}

fn tar_of(files: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut out = ::tar::Builder::new(Vec::new());
    for (path, data) in files {
        let mut header = ::tar::Header::new_ustar();
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        out.append_data(&mut header, path, &data[..]).unwrap();
    }
    out.into_inner().unwrap()
}

// In the `crc` format, whose data is read when it is listed.
fn cpio_of(files: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    let end = ("TRAILER!!!".to_string(), Vec::new());
    for (ino, (path, data)) in files.iter().chain([&end]).enumerate() {
        let sum: u32 = data.iter().map(|&byte| u32::from(byte)).sum();
        let (size, name) = (data.len(), path.len() + 1);
        out.extend(b"070702");
        for field in [ino, 0o100_644, 0, 0, 1, 0, size, 0, 0, 0, 0, name] {
            out.extend(format!("{field:08x}").bytes());
        }
        out.extend(format!("{sum:08x}{path}\0").bytes());
        out.resize(out.len().next_multiple_of(4), 0);
        out.extend(data);
        out.resize(out.len().next_multiple_of(4), 0);
    }
    out
}

// Blocks and streams that end anywhere, and one with everything in a block.
#[cfg(all(feature = "edit", feature = "xz"))]
fn xz(data: &[u8]) -> Vec<Vec<u8>> {
    use lzma_rust2::{CheckType, XzOptions, XzWriter};
    let pack = |data: &[u8], check, block: Option<u64>| {
        let mut options = XzOptions::with_preset(1);
        // Much smaller than what is held.
        options.lzma_options.dict_size = 1 << 16;
        options.set_check_sum_type(check);
        options.set_block_size(block.and_then(core::num::NonZeroU64::new));
        let mut out = XzWriter::new(Vec::new(), options).unwrap();
        out.write_all(data).unwrap();
        out.finish().unwrap()
    };
    let (first, rest) = data.split_at(data.len() / 3);
    vec![
        pack(data, CheckType::Sha256, None),
        pack(data, CheckType::Crc64, Some(300_001)),
        [
            pack(first, CheckType::Crc32, Some(1_000_003)),
            vec![0; 8],
            // Nothing, from `xz`.
            b"\xfd7zXZ\0\0\x04\xe6\xd6\xb4F\0\0\0\0\x1c\xdfD!\x1f\xb6\xf3}\x01\0\0\0\0\x04YZ"
                .to_vec(),
            pack(rest, CheckType::Sha256, Some(700_000)),
        ]
        .concat(),
    ]
}

// With the size in the header, and with an end marker.
#[cfg(all(feature = "edit", feature = "xz"))]
fn lzma(data: &[u8]) -> Vec<Vec<u8>> {
    [Some(data.len() as u64), None]
        .into_iter()
        .map(|size| {
            let mut options = ::lzma_rust2::LzmaOptions::with_preset(1);
            options.dict_size = 1 << 16;
            let mut out =
                ::lzma_rust2::LzmaWriter::new_use_header(Vec::new(), &options, size).unwrap();
            out.write_all(data).unwrap();
            out.finish().unwrap()
        })
        .collect()
}

#[cfg(feature = "edit")]
fn lzw(data: &[u8]) -> Vec<Vec<u8>> {
    use crate::formats::common::lzw_encode::Encoder;
    [0x8c_u8, 0x90, 0x10, 0x89]
        .into_iter()
        .map(|flags| {
            let mut out = vec![0x1f, 0x9d, flags];
            let width = u32::from(flags & 0x1f);
            let mut encoder = Encoder::new(width, flags & 0x80 != 0, &mut out);
            encoder.write_all(data).unwrap();
            encoder.finish().unwrap();
            out
        })
        .collect()
}

type Seen = (Vec<(String, Vec<u8>)>, Option<String>);

fn visit(container: &dyn Container) -> Seen {
    let mut seen = Vec::new();
    container
        .visit(&mut |entry| {
            seen.push((entry.path.to_string(), entry.data.to_vec()));
            Ok(true)
        })
        .unwrap();
    (seen, container.skipped_entries())
}

fn compare<C: Codec>(packed: &[u8], name: &str, files: &[(String, Vec<u8>)]) {
    let expected: Vec<_> = files
        .iter()
        .map(|(path, data)| (format!("{name}/{path}"), data.clone()))
        .collect();
    let file = Wrapped::<C, _>::open_holding(packed, name, true, 0).unwrap();
    let (stated, archive) = file.archive().expect("read in pieces");
    let len = file.whole().unwrap().len();
    assert_eq!(stated.unwrap_or(len), len);
    for _ in 0..2 {
        assert!(visit(&*archive) == (expected.clone(), None));
        if stated.is_none() {
            assert_eq!(archive.visited_len(), Some(len));
        }
    }
    #[cfg(any(feature = "macintosh", feature = "dos"))]
    for (path, data) in files.iter().rev().step_by(7) {
        assert!(archive.has_file(path));
        assert_eq!(archive.read_file(path).as_deref(), Some(&data[..]));
    }
    // What was looked up does not change what is visited.
    assert!(visit(&*archive) == (expected.clone(), None));
    // Neither does where the first pass ended.
    for small in [100_000, len / 2] {
        let file = Wrapped::<C, _>::open_holding(packed, name, true, small).unwrap();
        let (_, archive) = file.archive().expect("read in pieces");
        for _ in 0..2 {
            assert!(visit(&*archive) == (expected.clone(), None));
        }
    }

    // Small ones are held, and so is what need not be read in pieces.
    for (in_pieces, small) in [(true, len), (false, 0)] {
        let file = Wrapped::<C, _>::open_holding(packed, name, in_pieces, small).unwrap();
        assert!(file.archive().is_none());
        assert_eq!(file.whole().unwrap().len(), len);
    }
    assert!(
        Wrapped::<C, _>::open_holding(packed, name, true, len - 1)
            .unwrap()
            .archive()
            .is_some()
    );
}

#[test]
fn tar_in_gzip_is_the_same_in_pieces() {
    let files = files();
    let archive = tar_of(&files);
    for packed in [gzip(&archive, 0), gzip(&archive, 6), members(&archive)] {
        compare::<Gzip>(&packed, "a.tar", &files);
    }
}

#[test]
fn cpio_in_gzip_is_the_same_in_pieces() {
    let files = files();
    let archive = cpio_of(&files);
    for packed in [gzip(&archive, 1), members(&archive)] {
        compare::<Gzip>(&packed, "a.cpio", &files);
    }
}

#[cfg(feature = "edit")]
#[test]
fn tar_in_bzip2_is_the_same_in_pieces() {
    let files = files();
    compare::<Bzip2>(&bzip2(&tar_of(&files)), "a.tar", &files);
}

#[cfg(feature = "edit")]
#[test]
fn cpio_in_bzip2_is_the_same_in_pieces() {
    let files = files();
    compare::<Bzip2>(&bzip2(&cpio_of(&files)), "a.cpio", &files);
}

#[cfg(all(feature = "edit", feature = "xz"))]
#[test]
fn archives_in_xz_and_lzma_are_the_same_in_pieces() {
    let files = files();
    for (name, archive) in [("a.tar", tar_of(&files)), ("a.cpio", cpio_of(&files))] {
        for packed in xz(&archive).into_iter().chain(lzma(&archive)) {
            compare::<Xz>(&packed, name, &files);
        }
    }
}

#[cfg(feature = "edit")]
#[test]
fn archives_in_lzw_are_the_same_in_pieces() {
    let files = files();
    for (name, archive) in [("a.tar", tar_of(&files)), ("a.cpio", cpio_of(&files))] {
        for packed in lzw(&archive) {
            compare::<Lzw>(&packed, name, &files);
        }
    }
}

#[test]
fn other_content_is_held() {
    for content in [&b""[..], &noise(300_000, 1), &[0; 200_000]] {
        for name in ["a", "a.tar"] {
            let file = Wrapped::<Gzip, _>::open_holding(gzip(content, 6), name, true, 0).unwrap();
            assert!(file.archive().is_none());
            assert_eq!(*file.whole().unwrap(), *content);
        }
    }
}

// Many archives in a row, and records of all kinds that span pieces.
#[test]
fn listing_never_goes_back_too_far() {
    let names: Vec<_> = (0..3000).map(|i| (format!("{i}"), Vec::new())).collect();
    let mut archive = Vec::new();
    for file in names.chunks(1) {
        archive.extend(cpio_of(file));
    }
    compare::<Gzip>(&gzip(&archive, 6), "a.cpio", &names);

    // The first name is short, as the archive could not be told otherwise.
    let long: Vec<_> = (0..5)
        .map(|i| {
            (
                format!("{i}{}", "x".repeat(i as usize * 220_000)),
                noise(9, i),
            )
        })
        .collect();
    compare::<Gzip>(&gzip(&cpio_of(&long), 6), "a.cpio", &long);
}

#[test]
fn sparse_files_are_expanded_in_pieces() {
    // A map that takes more than one block, in front of the data.
    let chunk = noise(3000, 5);
    let mut expected = vec![0; 400 * 5000];
    let mut body = b"400\n".to_vec();
    for i in 0..400 {
        body.extend(format!("{}\n3000\n", i * 5000).bytes());
        expected[i * 5000..][..3000].copy_from_slice(&chunk);
    }
    body.resize(body.len().next_multiple_of(512), 0);
    for _ in 0..400 {
        body.extend(&chunk);
    }
    let mut out = ::tar::Builder::new(Vec::new());
    out.append_pax_extensions([
        ("GNU.sparse.major", &b"1"[..]),
        ("GNU.sparse.minor", b"0"),
        ("GNU.sparse.name", b"holes"),
        ("GNU.sparse.realsize", b"2000000"),
    ])
    .unwrap();
    let mut header = ::tar::Header::new_ustar();
    header.set_size(body.len() as u64);
    out.append_data(&mut header, "x", &body[..]).unwrap();
    let archive = out.into_inner().unwrap();
    compare::<Gzip>(
        &gzip(&archive, 6),
        "a.tar",
        &[("holes".to_string(), expected)],
    );
}

// Marks at every opportunity, of which few are kept.
struct Tight;

impl Codec for Tight {
    type Mark = MemberMark;
    type Pieces<'a> = Members<'a>;

    const SPACING: u64 = 1;
    const MARKS: usize = 8;

    fn decode(data: &[u8]) -> Result<Vec<u8>> {
        Gzip::decode(data)
    }
}

#[cfg(feature = "edit")]
struct TightLzw;

#[cfg(feature = "edit")]
impl Codec for TightLzw {
    type Mark = Strings;
    type Pieces<'a> = StringPieces<'a>;

    const SPACING: u64 = 1;
    const MARKS: usize = 8;

    fn decode(data: &[u8]) -> Result<Vec<u8>> {
        Lzw::decode(data)
    }
}

fn scan<C: Codec>(data: &[u8]) -> (Arc<Index<C::Mark>>, Listing) {
    let scan = Scan::<C>::new(data, 0);
    let listing = read_listing(&scan, Kind::Tar, "a.tar");
    let (index, listing) = scan.finish(listing).unwrap().unwrap();
    (Arc::new(index), listing)
}

fn check_ranges<C: Codec>(packed: &[u8], whole: &[u8]) {
    let (index, _) = scan::<C>(packed);
    assert_eq!(index.len, whole.len());
    assert!(!index.marks.is_empty() && index.marks.len() <= C::MARKS);
    let content = Content::<C>::new(packed, index.clone());
    let mut at = 1;
    for len in [0, 1, 100, 40_000, 700_000].into_iter().cycle().take(40) {
        at = (at * 48_271) % (whole.len() - len);
        let range = at..at + len;
        assert!(*content.read(range.clone()).unwrap() == whole[range.clone()]);
        assert!(*content.lookup(range.clone()).unwrap() == whole[range]);
    }
    assert!(content.read(whole.len() - 1..whole.len() + 1).is_err());
    // Every mark is a place to start from.
    for (at, _) in &index.marks {
        let content = Content::<C>::new(packed, index.clone());
        let end = (at + 1000).min(whole.len());
        assert!(*content.read(*at..end).unwrap() == whole[*at..end]);
    }
}

#[test]
fn decoding_can_start_at_any_mark() {
    let archive = tar_of(&files());
    for packed in [gzip(&archive, 0), gzip(&archive, 6), members(&archive)] {
        check_ranges::<Tight>(&packed, &archive);
    }
    #[cfg(feature = "edit")]
    {
        check_ranges::<Bzip2>(&bzip2(&archive), &archive);
        for packed in lzw(&archive) {
            check_ranges::<TightLzw>(&packed, &archive);
        }
        // The first one is a single block.
        #[cfg(feature = "xz")]
        for packed in &xz(&archive)[1..] {
            check_ranges::<Xz>(packed, &archive);
        }
    }
}

#[test]
fn damage_is_found_as_when_decoding_all_of_it() {
    fn check<C: Codec>(packed: &[u8]) {
        let same = |data: &[u8]| {
            let pieces = Wrapped::<C, _>::open_holding(data, "a.tar", true, 0);
            let pieces = pieces.and_then(|file| match file.archive() {
                Some((_, archive)) => archive.visit(&mut |_| Ok(true)),
                None => Ok(()),
            });
            let whole = C::decode(data);
            if let (Ok(content), Err(_)) = (&whole, &pieces) {
                // Not found in the compressed data, but in the archive.
                assert!(C::verifies_along(data));
                assert!(TarContainer::from_bytes(content, "a.tar".into(), 0).is_err());
                return;
            }
            assert_eq!(pieces.is_ok(), whole.is_ok());
            if let (Err(pieces), Err(whole)) = (pieces, whole) {
                assert_eq!(pieces.message(), whole.message());
            }
        };
        for at in (0..packed.len()).step_by(packed.len() / 60) {
            let mut data = packed.to_vec();
            data[at] ^= 0x10;
            same(&data);
            same(&packed[..at]);
        }
    }
    let files = &files()[..5];
    check::<Gzip>(&members(&tar_of(files)));
    #[cfg(feature = "edit")]
    {
        check::<Bzip2>(&bzip2(&tar_of(files)));
        for packed in lzw(&tar_of(files)) {
            check::<Lzw>(&packed);
        }
        #[cfg(feature = "xz")]
        for packed in xz(&tar_of(files)).into_iter().chain(lzma(&tar_of(files))) {
            check::<Xz>(&packed);
        }
    }
}

#[test]
fn lookups_are_bounded() {
    let archive = tar_of(&files());
    let packed = gzip(&archive, 6);
    let (index, _) = scan::<Gzip>(&packed);
    let content = Content::<Gzip>::new(&packed, index);
    let last = archive.len() - 5000..archive.len();
    content.looked_up.with(|(_, left)| *left = 100_000);
    let error = content.lookup(last.clone()).unwrap_err();
    assert!(error.message().unwrap().contains("budget"));
    // What is held for the visit costs nothing.
    assert!(content.read(last.clone()).is_ok());
    assert!(content.lookup(last).is_ok());
}

// A DEFLATE block with tables but without content, and an empty stored one.
const TABLES: &[u8] = b"\x04\xc0\x81\x08\x00\x00\x00\x00\x20\x7f\xeb\x07\x00\x00\xff\xff";

// Looks up the end of `whole` and returns what that has cost beyond it.
fn hidden_work<C: Codec>(packed: &[u8], whole: &[u8]) -> u64 {
    let (index, _) = scan::<C>(packed);
    assert!(index.marks.iter().all(|mark| mark.0 == 0));
    let content = Content::<C>::new(packed, index);
    let left = || content.looked_up.with(|(_, left)| *left);
    let before = left();
    let last = whole.len() - 10..whole.len();
    assert!(*content.lookup(last.clone()).unwrap() == whole[last]);
    before - left() - whole.len() as u64
}

// `between` decodes to nothing.
fn check_hidden<C: Codec>(parts: [&[u8]; 2], between: &[u8], whole: &[u8], least: usize) {
    assert_eq!(hidden_work::<C>(&parts.concat(), whole), 0);
    let packed = [parts[0], &between.repeat(50_000), parts[1]].concat();
    let hidden = hidden_work::<C>(&packed, whole);
    let (all, least) = (hidden as usize + whole.len() + 4096, least * 50_000);
    assert!((least..2 * least + whole.len()).contains(&all), "{all}");
}

#[test]
fn lookups_pay_for_input_without_content() {
    use crate::formats::common::zstd::Zstd;
    let archive = tar_of(&[("a".to_string(), noise(90_000, 4))]);
    let (first, second) = archive.split_at(40_000);
    for level in [0, 9] {
        let parts = [gzip(first, level), gzip(second, level)];
        let parts = [&parts[0][..], &parts[1]];
        check_hidden::<Gzip>(parts, &gzip(b"", 6), &archive, 10);

        // Empty blocks in the first member.
        let [head, body] = [&parts[0][..10], &parts[0][10..]];
        let parts = [head, &[body, parts[1]].concat()];
        check_hidden::<Gzip>(parts, b"\0\0\0\xff\xff", &archive, 2);
        // One with tables and one without.
        check_hidden::<Gzip>(parts, TABLES, &archive, 1030);
    }

    let frame = |data: &[u8]| {
        let header = ((data.len() << 3) | 1).to_le_bytes();
        [b"\x28\xb5\x2f\xfd\x00\x50", &header[..3], data].concat()
    };
    let parts = [frame(first), frame(second)];
    check_hidden::<Zstd>([&parts[0], &parts[1]], &frame(b""), &archive, 4);
    let (head, body) = parts[0].split_at(6);
    let body = [body, &parts[1]].concat();
    check_hidden::<Zstd>([head, &body], &[0; 3], &archive, 1);
    // Only skipped.
    let skipped = [&b"\x50\x2a\x4d\x18\0\0\x10\0"[..], &[7; 1 << 20]].concat();
    let packed = [&skipped[..], &parts[0], &skipped, &parts[1]].concat();
    assert_eq!(hidden_work::<Zstd>(&packed, &archive), 0);

    // A group of codes of 9 bits with `CLEAR` at the end.
    let group = |bytes: &[u8]| {
        let codes = bytes.iter().map(|&byte| u128::from(byte)).chain([256]);
        let bits = codes
            .enumerate()
            .fold(0, |bits, (i, code)| bits | (code << (9 * i)));
        bits.to_le_bytes()[..9].to_vec()
    };
    let whole = [&archive[..], &[0; 7][..(7 - archive.len() % 7) % 7]].concat();
    let groups: Vec<u8> = whole.chunks(7).flat_map(group).collect();
    let (first, second) = groups.split_at(9 * 5000);
    let first = [b"\x1f\x9d\x90", first].concat();
    check_hidden::<Lzw>([&first, second], &group(&[]), &whole, 4);
}

#[cfg(feature = "edit")]
#[test]
fn lookups_pay_for_streams_without_content() {
    let archive = tar_of(&[("a".to_string(), noise(90_000, 4))]);
    let (first, second) = archive.split_at(40_000);
    let pack = |data: &[u8]| {
        let mut out = ::bzip2::write::BzEncoder::new(Vec::new(), ::bzip2::Compression::new(9));
        out.write_all(data).unwrap();
        out.finish().unwrap()
    };
    let parts = [pack(first), pack(second)];
    check_hidden::<Bzip2>([&parts[0], &parts[1]], &pack(b""), &archive, 7);

    #[cfg(feature = "xz")]
    {
        let empty =
            b"\xfd7zXZ\0\0\x04\xe6\xd6\xb4F\0\0\0\0\x1c\xdfD!\x1f\xb6\xf3}\x01\0\0\0\0\x04YZ";
        for at in 0..3 {
            let parts = [xz(first).remove(at), xz(second).remove(at)];
            check_hidden::<Xz>([&parts[0], &parts[1]], empty, &archive, 16);
        }
        for packed in lzma(&archive) {
            let (index, _) = scan::<Xz>(&packed);
            let content = Content::<Xz>::new(&packed, index);
            let before = content.looked_up.with(|(_, left)| *left);
            content.lookup(archive.len() - 9..archive.len()).unwrap();
            let after = content.looked_up.with(|(_, left)| *left);
            assert_eq!(before - after, archive.len() as u64);
        }
    }
}

#[test]
fn zstd_restarts_at_frame_boundaries_in_tar_and_cpio() {
    use crate::formats::common::zstd::Zstd;
    let files = files();
    for (name, archive) in [("a.tar", tar_of(&files)), ("a.cpio", cpio_of(&files))] {
        let mut packed = Vec::new();
        for frame in archive.chunks(1 << 20) {
            packed.extend(b"\x28\xb5\x2f\xfd\x00\x50");
            for (i, chunk) in frame.chunks(128 << 10).enumerate() {
                let last = (i + 1) * (128 << 10) >= frame.len();
                let header = (chunk.len() << 3) | usize::from(last);
                packed.extend(&header.to_le_bytes()[..3]);
                packed.extend(chunk);
            }
        }
        compare::<Zstd>(&packed, name, &files);
        if name == "a.tar" {
            check_ranges::<Zstd>(&packed, &archive);
        }
    }
}

#[cfg(all(feature = "edit", feature = "xz"))]
#[test]
fn the_loader_announces_archives_in_xz_lzma_and_lzw() {
    use crate::{EntryType, Loader, VisitAction};
    let archive = tar_of(&[
        ("b".to_string(), vec![7; SMALL]),
        ("a".to_string(), noise(5000, 3)),
    ]);
    for (name, packed) in [
        ("x.tar.xz", xz(&archive).remove(0)),
        ("x.tlz", lzma(&archive).remove(0)),
        ("x.tar.Z", lzw(&archive).remove(1)),
    ] {
        let mut seen = Vec::new();
        let report = Loader::from_bytes(packed, name)
            .announcing_wrapped_archives()
            .visit_with_report(EntryType::All, |entry| {
                seen.push((entry.path.to_string(), entry.size(), entry.data.len()));
                Ok(VisitAction::Continue)
            })
            .unwrap();
        for (path, size) in report.late_sizes {
            assert_eq!((seen[0].0.as_str(), seen[0].1), (path.as_str(), 0));
            seen[0].1 = size;
        }
        let expected = [
            (format!("{name}/x.tar"), archive.len() as u64, 0),
            (format!("{name}/x.tar/b"), SMALL as u64, SMALL),
            (format!("{name}/x.tar/a"), 5000, 5000),
        ];
        assert_eq!(seen, expected);
    }
}

// Everything goes through the loader, with 16 MiB in front of `files`.
#[cfg(feature = "edit")]
mod in_one_pass {
    use super::*;
    use crate::{EntryType, Loader, VisitAction, VisitReport};

    fn load(packed: Vec<u8>, name: &str) -> (Vec<(String, Vec<u8>)>, VisitReport) {
        let mut seen = Vec::new();
        let report = Loader::from_bytes(packed, name)
            .omitting_wrapped_archives()
            .visit_with_report(EntryType::All, |entry| {
                let path = entry.path.rsplit_once(".tar/").unwrap().1;
                seen.push((path.to_string(), entry.data.to_vec()));
                Ok(VisitAction::Continue)
            })
            .unwrap();
        (seen, report)
    }

    fn after_much(files: &[(&str, &[u8])]) -> Vec<(String, Vec<u8>)> {
        let first = ("first".to_string(), noise(SMALL + 5_000_000, 9));
        let rest = files
            .iter()
            .map(|(path, data)| ((*path).to_string(), data.to_vec()));
        core::iter::once(first).chain(rest).collect()
    }

    fn paths(seen: &[(String, Vec<u8>)]) -> Vec<&str> {
        seen.iter().map(|(path, _)| path.as_str()).collect()
    }

    #[test]
    fn files_in_front_of_damage_are_intact() {
        let files = after_much(&[("a", &noise(3_000_000, 1)), ("b", &noise(3_000_000, 2))]);
        let archive = tar_of(&files);
        let packed = [
            (bzip2(&archive), "x.tar.bz2"),
            #[cfg(feature = "xz")]
            (xz(&archive).remove(1), "x.tar.xz"),
        ];
        for (mut packed, name) in packed {
            assert!(load(packed.clone(), name).1.diagnostics.is_empty());
            let at = packed.len() - 200_000;
            packed[at] ^= 0x10;
            let (seen, report) = load(packed, name);
            assert!(seen == files[..seen.len()]);
            assert_eq!(paths(&seen), ["first", "a"]);
            let codes: Vec<_> = report.diagnostics.iter().map(|it| it.code).collect();
            assert_eq!(codes, [crate::TraversalDiagnosticCode::RootTraversalFailed]);
        }
    }

    #[test]
    fn sizes_become_known() {
        let archive = tar_of(&after_much(&[]));
        let mut sizes = Vec::new();
        let report = Loader::from_bytes(bzip2(&archive), "x.tar.bz2")
            .announcing_wrapped_archives()
            .visit_with_report(EntryType::Containers, |entry| {
                sizes.push(entry.size());
                Ok(VisitAction::Continue)
            })
            .unwrap();
        assert_eq!(sizes, [0]);
        let expected = ("x.tar.bz2/x.tar".to_string(), archive.len() as u64);
        assert_eq!(report.late_sizes, [expected]);
    }

    #[cfg(feature = "macintosh")]
    #[test]
    fn sidecars_are_found_when_they_come_first() {
        let sidecar = b"\0\x05\x16\x07\0\x02\0\0                \0\x01\0\0\0\x09\0\0\0\x26\0\0\0\x20TEXTttxt\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0";
        let with = |files: &[(&str, &[u8])]| {
            let mut types = Vec::new();
            Loader::from_bytes(bzip2(&tar_of(&after_much(files))), "x.tar.bz2")
                .omitting_wrapped_archives()
                .visit(EntryType::Leaves, |entry| {
                    let path = entry.path.rsplit_once('/').unwrap().1.to_string();
                    types.push((path, entry.metadata.and_then(|it| it.type_code)));
                    Ok(VisitAction::Continue)
                })
                .unwrap();
            types.split_off(1)
        };
        let text = Some(*b"TEXT");
        assert_eq!(
            with(&[("._a", sidecar), ("a", b"1"), ("b", b"2"), ("._b", sidecar)]),
            [("a".to_string(), text), ("b".to_string(), text)]
        );
        // Not known in time, but not lost.
        assert_eq!(
            with(&[("a", b"1"), ("._a", sidecar)]),
            [("a".to_string(), None), ("._a".to_string(), None)]
        );
    }

    #[cfg(feature = "dos")]
    #[test]
    fn tracks_wait_for_their_cue_sheet() {
        let sheet = b"FILE \"a.bin\" BINARY\r\n  TRACK 01 MODE1/2352\r\n    INDEX 01 00:00:00\r\n";
        let files = after_much(&[("a.bin", &[1; 2352]), ("a.cue", sheet)]);
        let (whole, _) = load(gzip(&tar_of(&files), 1), "x.tar.gz");
        let (seen, _) = load(bzip2(&tar_of(&files)), "x.tar.bz2");
        assert!(seen == whole);
    }

    fn record(ino: usize, links: usize, path: &str, data: &[u8]) -> Vec<u8> {
        let mut out = b"070701".to_vec();
        let (size, name) = (data.len(), path.len() + 1);
        for field in [ino, 0o100_644, 0, 0, links, 0, size, 0, 0, 0, 0, name, 0] {
            out.extend(format!("{field:08x}").bytes());
        }
        out.extend(format!("{path}\0").bytes());
        out.resize(out.len().next_multiple_of(4), 0);
        out.extend(data);
        out.resize(out.len().next_multiple_of(4), 0);
        out
    }

    // More of them than lookups can pay for one by one.
    #[test]
    fn many_links_after_a_large_file_get_its_data() {
        let large = vec![7; 9_000_000];
        // So much that the data is gone.
        let other = noise(200_000, 1);
        let mut archive = record(1, 30, "large", &large);
        for i in 0..28 {
            archive.extend(record(
                2,
                1,
                &format!("other{i}"),
                &other[..i % 2 * 200_000],
            ));
            archive.extend(record(1, 30, &format!("link{i}"), b""));
        }
        // Until here the data is kept, but not along with this.
        archive.extend(record(3, 1, "next", &large));
        archive.extend(record(1, 30, "last", b""));
        archive.extend(record(0, 1, "TRAILER!!!", b""));
        let packed = lzw(&archive).remove(1);
        let file = Wrapped::<Lzw, _>::open_holding(&packed[..], "a.cpio", true, 0).unwrap();
        let (seen, skipped) = visit(&*file.archive().unwrap().1);
        assert_eq!(skipped, None);
        let links = seen
            .iter()
            .filter(|(path, data)| !path.contains("other") && *data == large);
        assert_eq!((links.count(), seen.len()), (31, 59));
    }

    // Each is near the one before it, but not near the first.
    #[test]
    fn links_in_a_row_get_data_that_was_decoded_once() {
        let large = vec![7; 9_000_000];
        let gap = vec![1; 2_200_000];
        let mut archive = record(1, 90, "large", &large);
        archive.extend(record(3, 1, "other", &noise(6_000_000, 1)));
        for i in 0..6 {
            archive.extend(record(1, 90, &format!("link{i}"), b""));
            archive.extend(record(4, 1, &format!("gap{i}"), &gap));
        }
        archive.extend(record(0, 1, "TRAILER!!!", b""));
        let packed = lzw(&archive).remove(1);
        let begun = Locked::new(None);
        let forward = Forward::<Lzw>::new(&packed, Kind::Cpio, "a.cpio", &begun);
        let left =
            |known: &forward::Known<'_, Lzw>| known.content.looked_up.with(|(_, left)| *left);
        let before = left(&forward.known().unwrap());
        let (seen, skipped) = visit(&forward);
        assert_eq!((seen.len(), skipped), (14, None));
        let spent = before - left(&forward.known().unwrap());
        assert!(spent < 2 * large.len() as u64, "{spent}");
    }

    // The names of a file come with its data, wherever that is.
    #[test]
    fn hard_links_get_their_data() {
        let (early, late) = (noise(900, 1), noise(2_000_000, 2));
        let much = noise(9_000_000, 3);
        let archive = [
            record(1, 2, "early", &early),
            record(2, 2, "z", b""),
            record(3, 1, "much", &much),
            record(2, 2, "late", &late),
            record(1, 2, "again", b""),
            record(4, 2, "none", b""),
            record(0, 1, "TRAILER!!!", b""),
        ]
        .concat();
        let packed = bzip2(&archive);
        let file = Wrapped::<Bzip2, _>::open_holding(&packed[..], "a.cpio", true, 0).unwrap();
        let (seen, skipped) = visit(&*file.archive().unwrap().1);
        let mut whole = visit(&CpioContainer::from_bytes(&archive, "a.cpio".into(), 0).unwrap());
        assert_eq!(skipped, whole.1);
        let names: Vec<_> = seen.iter().map(|(path, _)| &path[7..]).collect();
        assert_eq!(names, ["early", "much", "late", "z", "again", "none"]);
        let mut sorted = seen;
        sorted.sort();
        whole.0.sort();
        assert!(sorted == whole.0);
    }
}
