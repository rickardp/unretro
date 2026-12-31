//! The `PackIt` archive in `testdata/packit/` read through the public API.
#![cfg(all(feature = "std", feature = "macintosh"))]

use std::path::Path;

use unretro::{ContainerFormat, EntryType, Loader, VisitAction};

fn fnv1a64(data: &[u8]) -> u64 {
    data.iter().fold(0xcbf2_9ce4_8422_2325, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

#[test]
fn archive_matches_the_manifest() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/packit");
    let manifest = std::fs::read_to_string(folder.join("manifest.tsv")).unwrap();
    let mut rows = Vec::new();
    let mut methods = Vec::new();
    let report = Loader::from_path(folder.join("two-members.pit"))
        .visit_with_report(EntryType::All, |entry| {
            let name = entry.path.rsplit(['/', '\\']).next().unwrap();
            let (size, hash) = (entry.data.len(), fnv1a64(entry.data));
            rows.push(format!("two-members.pit\t{name}\t{size}\t{hash:016x}"));
            methods.push(entry.metadata.unwrap().compression_method.clone().unwrap());
            Ok(VisitAction::Continue)
        })
        .unwrap();
    assert_eq!(report.root_format, Some(ContainerFormat::PackIt));
    assert_eq!(rows, manifest.lines().skip(1).collect::<Vec<_>>());
    assert_eq!(methods, ["stored", "huffman"]);
    // The resource fork that is no resource map.
    assert_eq!(report.diagnostics.len(), 1);
}
