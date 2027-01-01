//! Classic HFS volumes.
use super::{
    Allocation, MacFields,
    btree::Keys,
    format::{ForkFields, Format, Header, Names},
    invalid, long, names,
    space::Geometry,
    unsupported, word,
};
use crate::{
    Result,
    formats::macintosh::encoding::{decode_mac_roman, encode_mac_roman},
};
use std::{cmp::Ordering, ops::Range};

pub(super) static HFS: Format = Format {
    wide: false,
    catalog: Keys {
        wide: false,
        padded: true,
        max: 37,
        order: catalog_order,
    },
    extents: Keys {
        wide: false,
        padded: true,
        max: 7,
        order: |a, b| {
            let fork = |key: &[u8]| (key.get(2..6).map(<[u8]>::to_vec), key.get(1).copied());
            let order = fork(a).cmp(&fork(b));
            order.then_with(|| a.get(6..8).cmp(&b.get(6..8)))
        },
    },
    inline: 3,
    header: Header {
        size: 162,
        files: 84,
        folders: 88,
        free: 34,
        next_id: 30,
        root: Some([12, 82]),
        startup: 92..116,
        fixed: &[14..16, 18..24, 28..30],
        catalog: ForkFields {
            size: 146,
            allocated: None,
            first: None,
            extents: 150,
        },
        catalog_clump: 78,
        extents: ForkFields {
            size: 130,
            allocated: None,
            first: None,
            extents: 134,
        },
        extents_clump: 74,
    },
    names: Names {
        encode: |name| encode_mac_roman(name).filter(|name| (1..=31).contains(&name.len())),
        decode: |name| Some(decode_mac_roman(name)),
        fold: names::fold,
        rule: "expected Mac Roman names of up to 31 characters without a colon",
        max_path: usize::MAX,
    },
    folder_size: 70,
    folder_id: 6,
    file_size: 102,
    file_id: 20,
    forks: [
        ForkFields {
            size: 26,
            allocated: Some(30),
            first: Some(24),
            extents: 74,
        },
        ForkFields {
            size: 36,
            allocated: Some(40),
            first: Some(34),
            extents: 86,
        },
    ],
    fields: MacFields {
        type_code: 4,
        creator: 8,
        flags: 12,
        created: 44,
        modified: 48,
        local: true,
    },
    // The Resource Manager and File Manager take sizes as signed numbers.
    max_fork: i32::MAX as usize,
    link_types: &[],
};

fn catalog_order(a: &[u8], b: &[u8]) -> Ordering {
    let name = |key: &[u8]| {
        let len = key.get(6).copied().unwrap_or(0);
        names::ranks(key.get(7..7 + usize::from(len)).unwrap_or(&[])).collect::<Vec<_>>()
    };
    let parents = a.get(2..6).cmp(&b.get(2..6));
    parents.then_with(|| name(a).cmp(&name(b)))
}

pub(super) fn geometry(mdb: &[u8]) -> Geometry {
    Geometry {
        start: word(mdb, 28) * 512,
        block: long(mdb, 20),
        count: word(mdb, 18),
    }
}

/// The allocation blocks, and where the bitmap is.
pub(super) fn space(bytes: &[u8], mdb: &[u8]) -> Result<(Allocation, Range<usize>)> {
    if word(mdb, 124) == 0x482b || bytes.len() < 2048 {
        return Err(unsupported());
    }
    super::super::MasterDirectoryBlock::parse(mdb)?;
    let geometry = geometry(mdb);
    let end = bytes.len() - 1024;
    let space = Allocation::new(geometry.start, geometry.block, geometry.count, end)?;
    let map = word(mdb, 14) * 512;
    let map = map..map + space.count.div_ceil(8);
    if map.start < 1536 || map.end > space.start {
        return Err(invalid());
    }
    Ok((space, map))
}

/// Some checksummed UDIFs captured a mounted classic volume. Its free-block
/// count and every allocated block must be accounted for before editing it.
pub(super) fn check_mounted(
    mdb: &[u8],
    alternate: &[u8],
    space: &Allocation,
    map: &[u8],
    files: usize,
    folders: usize,
) -> Result<()> {
    if word(mdb, 10) & 0x100 != 0 {
        return Ok(());
    }
    let allocated: usize = space.claimed.iter().map(|(start, end)| end - start).sum();
    let marked = (0..space.count)
        .filter(|i| map[i / 8] & (0x80 >> (i % 8)) != 0)
        .count();
    if marked != allocated
        || space.count - allocated != word(mdb, 34)
        || files != long(mdb, 84)
        || folders.checked_sub(1) != Some(long(mdb, 88))
        || [2..6, 14..16, 18..30, 130..162]
            .into_iter()
            .any(|field| mdb[field.clone()] != alternate[field])
    {
        return Err(invalid());
    }
    Ok(())
}
