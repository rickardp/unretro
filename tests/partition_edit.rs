//! Partition replacement keeps both disk geometry and opaque bytes intact.
#![cfg(all(
    feature = "edit",
    feature = "dos",
    feature = "macintosh",
    feature = "next"
))]
use unretro::Loader;
fn verify(image: Vec<u8>, slot: &str, begin: usize, end: usize) {
    let mut tx = Loader::from_bytes(image.clone(), "disk.img")
        .edit()
        .unwrap();
    assert!(tx.replace(slot, b"bad size").is_err());
    tx.replace(slot, vec![0x77; end - begin]).unwrap();
    let result = tx.commit_bytes().unwrap();
    assert_eq!(result[..begin], image[..begin]);
    assert!(result[begin..end].iter().all(|&b| b == 0x77));
    assert_eq!(result[end..], image[end..]);
}
fn mbr(kind: u8, start: u32, size: u32) -> Vec<u8> {
    let mut disk = vec![0; 128 * 512];
    disk[450] = kind;
    disk[454..458].copy_from_slice(&start.to_le_bytes());
    disk[458..462].copy_from_slice(&size.to_le_bytes());
    disk[510..512].copy_from_slice(&[0x55, 0xaa]);
    disk
}
#[test]
fn primary_mbr() {
    verify(mbr(0x83, 2, 3), "p0.img", 1024, 2560);
}
#[test]
fn primary_and_backup_gpt() {
    let mut disk = mbr(0xee, 1, 127);
    let mut table = [0; 512];
    table[..32].fill(0x33);
    table[32..40].copy_from_slice(&4u64.to_le_bytes());
    table[40..48].copy_from_slice(&5u64.to_le_bytes());
    let crc = |b: &[u8]| {
        let mut c = flate2::Crc::new();
        c.update(b);
        c.sum()
    };
    for (lba, backup, loc) in [(1usize, 127u64, 2usize), (127, 1, 126)] {
        disk[loc * 512..(loc + 1) * 512].copy_from_slice(&table);
        let h = &mut disk[lba * 512..][..92];
        h[..8].copy_from_slice(b"EFI PART");
        h[8..12].copy_from_slice(&0x10000u32.to_le_bytes());
        h[12..16].copy_from_slice(&92u32.to_le_bytes());
        h[24..32].copy_from_slice(&(lba as u64).to_le_bytes());
        h[32..40].copy_from_slice(&backup.to_le_bytes());
        h[40..48].copy_from_slice(&3u64.to_le_bytes());
        h[48..56].copy_from_slice(&125u64.to_le_bytes());
        h[72..80].copy_from_slice(&(loc as u64).to_le_bytes());
        h[80..84].copy_from_slice(&4u32.to_le_bytes());
        h[84..88].copy_from_slice(&128u32.to_le_bytes());
        h[88..92].copy_from_slice(&crc(&table).to_le_bytes());
        let sum = crc(h);
        h[16..20].copy_from_slice(&sum.to_le_bytes());
    }
    verify(disk.clone(), "p0.img", 4 * 512, 6 * 512);
    disk[126 * 512] ^= 1;
    assert!(Loader::from_bytes(disk, "disk.img").edit().is_err());
}
#[test]
fn apple_map() {
    let mut disk = vec![0; 32 * 512];
    disk[..4].copy_from_slice(&[0x45, 0x52, 2, 0]);
    for (i, start, size, kind) in [
        (0, 1u32, 2u32, b"Apple_partition_map".as_slice()),
        (1, 3, 8, b"Apple_HFS"),
    ] {
        let e = &mut disk[(1 + i) * 512..][..512];
        e[..2].copy_from_slice(b"PM");
        e[4..8].copy_from_slice(&2u32.to_be_bytes());
        e[8..12].copy_from_slice(&start.to_be_bytes());
        e[12..16].copy_from_slice(&size.to_be_bytes());
        e[48..48 + kind.len()].copy_from_slice(kind);
    }
    verify(disk, "p1.img", 3 * 512, 11 * 512);
}
#[test]
fn next_label() {
    use std::io::Read;
    let mut disk = Vec::new();
    flate2::read::GzDecoder::new(&include_bytes!("../testdata/ufs/label-68k.img.gz")[..])
        .read_to_end(&mut disk)
        .unwrap();
    let word = |at| u32::from_be_bytes(disk[at..at + 4].try_into().unwrap()) as usize;
    let sector = word(92);
    let front = u16::from_be_bytes([disk[112], disk[113]]) as usize;
    let start = sector * (front + word(190));
    let end = start + sector * word(194);
    verify(disk, "p0.img", start, end);
}
