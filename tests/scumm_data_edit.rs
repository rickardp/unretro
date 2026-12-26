//! Layout-preserving SCUMM chunk replacement.
#![cfg(all(feature = "edit", feature = "game"))]
use unretro::Loader;

#[test]
fn chunk_batch_keeps_offsets_and_cipher() {
    let plain = b"LECF\0\0\0\x1dSCRP\0\0\0\x0babcSOUN\0\0\0\x0axy";
    for key in [0, 0x69] {
        let wrap = |p: &[u8]| p.iter().map(|b| b ^ key).collect::<Vec<_>>();
        let mut tx = Loader::from_bytes(wrap(plain), "room.001").edit().unwrap();
        assert!(tx.replace("SCRP/0000", b"long").is_err());
        tx.replace("SCRP/0000", b"123").unwrap();
        tx.replace("SOUN/0000", b"45").unwrap();
        let out = wrap(&tx.commit_bytes().unwrap());
        assert_eq!(&out, b"LECF\0\0\0\x1dSCRP\0\0\0\x0b123SOUN\0\0\0\x0a45");
    }
}
