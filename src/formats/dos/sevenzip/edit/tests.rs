use std::path::Path;

use super::*;

fn fixtures() -> Vec<(String, Vec<u8>)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/7z");
    let mut found: Vec<_> = std::fs::read_dir(root)
        .unwrap()
        .map(|entry| entry.unwrap())
        .filter(|entry| entry.path().extension().is_some_and(|it| it == "7z"))
        .map(|entry| {
            let name = entry.file_name().into_string().unwrap();
            (name, std::fs::read(entry.path()).unwrap())
        })
        .collect();
    found.sort();
    found
}

fn parse(bytes: &[u8]) -> Result<SevenZipEditor> {
    open(bytes, &mut Budget::new(Default::default()))
}

fn written(editor: &SevenZipEditor) -> Vec<Written> {
    let mut first = 0;
    (0..editor.streams.folders.len())
        .map(|index| {
            let folder = Written::copied(&editor.streams, index, first);
            first += editor.streams.folders[index].parts;
            folder
        })
        .collect()
}

#[test]
fn headers_are_written_as_they_were_read() {
    let mut count = 0;
    for (name, bytes) in fixtures() {
        let Ok(editor) = parse(&bytes) else { continue };
        count += 1;
        let header = records::write(&written(&editor), &editor.records, &Additional::default());
        let area = Area {
            base: START_SIZE,
            len: bytes.len(),
        };
        let mut reader = Reader::new(&header);
        assert_eq!(reader.number(), Ok(HEADER));
        let mut none = |_: &Streams, _: &Folder| Err("has additional streams");
        let mut memory = Memory::new(bytes.len());
        let read = records::read(reader, area, &mut memory, &mut none).unwrap();
        let again = SevenZipEditor {
            streams: read.streams,
            records: read.records,
            ..parse(&bytes).unwrap()
        };
        assert_eq!(again.records, editor.records, "{name}");
        assert_eq!(written(&again), written(&editor), "{name}");
    }
    assert!(count > 90, "{count}");
}

#[test]
fn plain_headers_differ_in_padding_only() {
    let mut count = 0;
    for (name, bytes) in fixtures() {
        // 7-Zip has padding ahead of the names, times and attributes.
        if !["header-plain.7z", "times-all.7z"].contains(&name.as_str()) {
            continue;
        }
        let editor = parse(&bytes).unwrap();
        if editor.header.is_some() {
            continue;
        }
        let start = Start::read(&bytes).unwrap();
        let stored = start.header(&bytes).unwrap();
        let header = records::write(&written(&editor), &editor.records, &Additional::default());
        let mut rest = stored.iter();
        for &byte in &header {
            let mut next = *rest.next().unwrap();
            if next != byte {
                assert_eq!(next, 0x19, "{name}");
                let len = usize::from(*rest.next().unwrap());
                assert!(rest.by_ref().take(len).all(|&byte| byte == 0));
                next = *rest.next().unwrap();
            }
            assert_eq!(next, byte, "{name}");
        }
        assert_eq!(rest.next(), None);
        count += 1;
    }
    assert_eq!(count, 2);
}

#[test]
fn blocks_without_changes_are_copied() {
    for (name, bytes) in fixtures() {
        let Ok(editor) = parse(&bytes) else { continue };
        let changed = editor.records.iter().position(|record| {
            record.kind == Kind::Data
                && editor
                    .folder(record)
                    .is_some_and(|it| it.obstacle().is_none())
        });
        let Some(changed) = changed.filter(|_| !name.starts_with("damaged")) else {
            continue;
        };
        let (folder, _) = editor.records[changed].place.unwrap();
        let mut out = Vec::new();
        let changes = BTreeMap::from([(changed, Payload::Slice(b"other"))]);
        editor
            .write(&bytes, &changes, &[], &BTreeSet::new(), &mut out)
            .unwrap();
        let after = parse(&out).unwrap();
        assert_eq!(after.streams.folders.len(), editor.streams.folders.len());
        let packed = |editor: &SevenZipEditor, bytes: &[u8], index: usize| {
            let folder = &editor.streams.folders[index];
            let streams = &editor.streams.packed[folder.first_packed..][..folder.packed_count()];
            let data: Vec<_> = streams
                .iter()
                .map(|it| bytes[it.clone()].to_vec())
                .collect();
            data
        };
        let (old, new) = (written(&editor), written(&after));
        for index in (0..old.len()).filter(|&index| index != folder) {
            assert_eq!(old[index], new[index], "{name}");
            assert_eq!(
                packed(&editor, &bytes, index),
                packed(&after, &out, index),
                "{name}"
            );
        }
        // The changed one keeps its coders.
        assert!(old[folder].has_coders_of(&new[folder]), "{name}");
    }
}

#[test]
fn the_archive_grows_with_what_it_unpacks_to() {
    let folder = |size, inner| {
        let coders = vec![(0, Vec::new(), 1); 2];
        Written::for_tests(coders, vec![inner, size], vec![(size, None)])
    };
    let load = |size, inner| {
        let mut load = Load::default();
        load.add(&folder(size, inner));
        load
    };
    let none = Load::default;
    let packed = |size, inner| least_size(none(), load(size, inner), 100);
    assert_eq!(least_size(none(), none(), 0), 0);
    assert_eq!(packed(OUTPUT_FLOOR, OUTPUT_FLOOR), 0);
    let large = 100 * OUTPUT_FLOOR;
    let least = (large / OUTPUT_RATIO) as usize;
    assert_eq!(packed(large, 0), least);
    assert_eq!(packed(large, large), least);
    assert!(packed(large, 8 * large) > 2 * least);
    // Copied folders have what they had, whatever they claim.
    assert_eq!(least_size(load(large, 0), none(), least), least);
    assert_eq!(least_size(load(1 << 60, 0), none(), least), least);
    assert_eq!(
        least_size(load(1 << 60, 0), load(large, 0), least),
        2 * least
    );
    let most = least_size(load(1 << 60, 1 << 62), none(), least);
    assert!(most > least && most < least + least / 16);
}
