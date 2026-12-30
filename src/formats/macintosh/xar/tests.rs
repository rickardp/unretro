use super::*;
use crate::compat::{ToString, vec};

const GZIP: &[u8] = include_bytes!("../../../../testdata/xar/gzip.xar");
const BZIP2: &[u8] = include_bytes!("../../../../testdata/xar/bzip2.xar");
const NONE: &[u8] = include_bytes!("../../../../testdata/xar/none.xar");

// Stored blocks only.
fn zlib(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0x78, 0x01];
    let mut chunks = data.chunks(0xffff).peekable();
    while let Some(chunk) = chunks.next() {
        out.push(u8::from(chunks.peek().is_none()));
        let len = chunk.len() as u16;
        out.extend(len.to_le_bytes());
        out.extend((!len).to_le_bytes());
        out.extend(chunk);
    }
    out.extend(crate::formats::common::zlib::adler32(data).to_be_bytes());
    out
}

fn archive(toc: &str, heap: &[u8]) -> Vec<u8> {
    let text = format!("<?xml version=\"1.0\"?><xar><toc>{toc}</toc></xar>");
    let packed = zlib(text.as_bytes());
    let mut out = b"xar!\0\x1c\0\x01".to_vec();
    out.extend((packed.len() as u64).to_be_bytes());
    out.extend((text.len() as u64).to_be_bytes());
    out.extend([0; 4]);
    out.extend(packed);
    out.extend(heap);
    out
}

fn try_open(data: &[u8]) -> Result<XarContainer> {
    XarContainer::from_bytes(data, "a".to_string(), 1)
}

fn paths_of(container: &XarContainer) -> Vec<&str> {
    container.entries.iter().map(|e| e.path.as_str()).collect()
}

fn problem(data: &[u8]) -> String {
    format!("{}", try_open(data).err().unwrap())
}

#[test]
fn archives_of_the_xar_tool_are_read_in_every_encoding() {
    for data in [GZIP, BZIP2, NONE] {
        assert!(is_xar_archive(data));
        let container = try_open(data).unwrap();
        assert_eq!(container.skipped, None);
        assert_eq!(container.empty_directories, ["hollow"]);
        assert_eq!(
            paths_of(&container),
            [
                "App",
                "docs/a&b <c> \u{e9}.txt",
                "docs/first",
                "docs/second",
                "docs/third",
                "empty"
            ]
        );
        let app = &container.entries[0];
        assert_eq!(app.data, b"app data\n");
        assert_eq!(app.metadata.type_code, Some(*b"APPL"));
        assert_eq!(app.metadata.creator_code, Some(*b"TEST"));
        assert_eq!(app.metadata.finder_flags, Some(0x2100));
        assert_eq!(app.metadata.modified, Some(Timestamp::utc(981_173_106)));
        assert!(ResourceFork::is_valid(&app.resource_fork));
        assert_eq!(container.entries[1].data, b"escaped\n");
        for link in &container.entries[2..5] {
            assert_eq!(link.data, b"linked data ".repeat(20));
            assert_eq!(link.metadata.mode.as_deref(), Some("-rw-r-----"));
        }
        assert!(container.entries[5].data.is_empty());
    }
}

#[test]
fn damage_is_found_by_the_checksums() {
    // The size of the checksum, and of all the data this crate reads.
    for (whole, sum, used) in [(GZIP, 20, 120), (BZIP2, 32, 293), (NONE, 64, 602)] {
        let (_, heap) = open(whole).unwrap();
        let toc_end = whole.len() - heap.len();
        // The table of contents and its checksum are vital.
        for at in 28..toc_end + sum {
            let mut data = whole.to_vec();
            data[at] ^= 1;
            assert!(try_open(&data).is_err(), "{at}");
        }
        let mut reported = 0;
        for at in toc_end + sum..whole.len() {
            let mut data = whole.to_vec();
            data[at] ^= 1;
            reported += usize::from(try_open(&data).unwrap().skipped.is_some());
        }
        assert_eq!(reported, used);
        for len in 0..toc_end {
            assert!(try_open(&whole[..len]).is_err(), "{len}");
        }
    }
}

#[test]
fn bad_files_do_not_hide_good_ones() {
    let file = |name: &str, data: &str| {
        format!("<file id=\"1\"><name>{name}</name><type>file</type><data>{data}</data></file>")
    };
    let place = |offset: u64, length: u64, size: u64| {
        format!("<offset>{offset}</offset><length>{length}</length><size>{size}</size>")
    };
    let toc = [
        file("good", &place(1, 3, 3)),
        file("beyond", &place(2, 3, 3)),
        file("overflow", &place(u64::MAX, 3, 3)),
        file("huge", &place(0, 1, u64::MAX)),
        file("short", &place(0, 1, 2)),
        file("nowhere", "<size>1</size>"),
        file(
            "alien",
            &(place(0, 1, 1) + "<encoding style=\"application/x-new\"/>"),
        ),
        file(
            "wrong",
            &(place(0, 1, 1) + "<extracted-checksum style=\"MD5\">00</extracted-checksum>"),
        ),
        "<file id=\"9\"><name>lost</name><type link=\"77\">hardlink</type></file>".to_string(),
        file("", &place(0, 1, 1)),
    ]
    .concat();
    let container = try_open(&archive(&toc, b"zabc")).unwrap();
    assert_eq!(paths_of(&container), ["good"]);
    assert_eq!(container.entries[0].data, b"abc");
    let skipped = container.skipped.unwrap();
    assert!(skipped.ends_with("(and 8 more problems)"), "{skipped}");
}

#[test]
fn shared_heap_data_is_bounded() {
    let file = "<file id=\"1\"><name>f</name><data><offset>0</offset><length>1048576</length>\
                <size>1048576</size></data></file>";
    let data = archive(&file.repeat(5000), &vec![0; 1 << 20]);
    let container = try_open(&data).unwrap();
    assert!(container.entries.len() < 5000);
    assert!(container.skipped.unwrap().contains("size budget"));
}

#[test]
fn unusual_names_and_markup() {
    let toc = "<!-- <file> --><subdoc><file><name>no</name></file></subdoc>\
               <file id='1'><name enctype=\"base64\">YQFi</name><type>file</type>\
               <mode>0100600</mode><mtime>2001-02-03T04:05:06.5Z</mtime></file>\
               <file id=\"2\"><name>&#x41;&#66;&bogus;</name></file>\
               <file id=\"3\"><type>directory</type><name>d</name>\
               <file id=\"4\"><name>x</name></file></file>";
    let container = try_open(&archive(toc, b"")).unwrap();
    assert_eq!(paths_of(&container), ["AB&bogus;", "a\u{1}b", "d/x"]);
    let metadata = &container.entries[1].metadata;
    assert_eq!(metadata.mode.as_deref(), Some("-rw-------"));
    assert_eq!(metadata.modified, Some(Timestamp::utc(981_173_106)));
}

#[test]
fn hostile_tables_of_contents_are_rejected() {
    for toc in [
        "<file>",
        "</toc>",
        "<file></name>",
        "<![CDATA[x]]>",
        "<!DOCTYPE x>",
        "<file id=\"1",
        "",
    ] {
        assert!(try_open(&archive(toc, b"")).is_err(), "{toc}");
    }
    let deep = "<file><name>a</name>".repeat(2000) + &"</file>".repeat(2000);
    assert!(problem(&archive(&deep, b"")).contains("nests too deeply"));
    // Each path repeats those of the folders above it.
    let name = "n".repeat(1 << 16);
    let deep = format!("<file><name>{name}</name>").repeat(900) + &"</file>".repeat(900);
    assert!(problem(&archive(&deep, b"")).contains("too long"));

    let mut data = archive("<file><name>a</name></file>", b"");
    data[16..24].copy_from_slice(&u64::MAX.to_be_bytes());
    assert!(problem(&data).contains("too large"));
    data[8..16].copy_from_slice(&u64::MAX.to_be_bytes());
    assert!(problem(&data).contains("truncated"));
}
