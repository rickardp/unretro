//! Common archive formats.
//!
//! - **Directory** - Filesystem directory traversal (always available)
//! - **ZIP** - Universal archive format (`common` feature)
//! - **GZIP** - Single-file compression (`common` feature)
//! - **Zstandard** - Single-file compression (`common` feature)
//! - **BZIP2** - Single-file compression (`common` feature)
//! - **compress** - Unix `.Z` single-file compression (`common` feature)
//! - **TAR** - Tape archive format (`common` feature)
//! - **cpio** - Unix copy-in/copy-out archive format (`common` feature)
//! - **XZ** - Single-file compression (`xz` feature)

#[cfg(any(
    feature = "common",
    feature = "xz",
    feature = "macintosh",
    feature = "dos"
))]
// Only the XZ editor encodes.
#[cfg_attr(
    not(all(
        feature = "edit",
        any(feature = "common", feature = "xz", feature = "macintosh")
    )),
    allow(dead_code)
)]
pub(crate) mod bcj;
#[cfg(any(feature = "common", feature = "macintosh", feature = "dos"))]
pub(crate) mod bzip2;
#[cfg(feature = "common")]
pub mod bzip2_container;
#[cfg(feature = "common")]
pub mod compress;
#[cfg(feature = "common")]
pub mod cpio;
#[cfg(any(feature = "amiga", feature = "dos", feature = "macintosh"))]
pub(crate) mod crc16;
#[cfg(any(
    feature = "common",
    feature = "dos",
    feature = "xz",
    feature = "macintosh"
))]
pub(crate) mod crc32;
#[cfg(any(feature = "dos", all(feature = "common", feature = "xz")))]
pub(crate) mod delta;
#[cfg(feature = "std")]
pub mod directory;
#[cfg(feature = "common")]
pub mod gzip;
#[cfg(any(feature = "common", feature = "macintosh", feature = "dos"))]
pub(crate) mod inflate;
#[cfg(any(feature = "common", feature = "macintosh", feature = "dos"))]
#[cfg_attr(not(all(feature = "common", feature = "macintosh")), allow(dead_code))]
pub(crate) mod input;
#[cfg(feature = "macintosh")]
pub(crate) mod lzfse;
#[cfg(all(
    feature = "edit",
    any(feature = "amiga", feature = "dos", feature = "macintosh")
))]
#[cfg_attr(
    not(any(feature = "amiga", feature = "dos", feature = "lisa")),
    allow(dead_code) // DiskDoubler and StuffIt X need only the Huffman codes
)]
pub(crate) mod lzh_encode;
#[cfg(any(
    feature = "common",
    feature = "xz",
    feature = "macintosh",
    feature = "dos"
))]
pub(crate) mod lzma;
#[cfg(all(
    feature = "edit",
    any(
        feature = "common",
        feature = "xz",
        feature = "macintosh",
        feature = "dos"
    )
))]
pub(crate) mod lzma2_encode;
#[cfg(any(feature = "common", feature = "dos", feature = "macintosh"))]
#[cfg_attr(not(feature = "common"), allow(dead_code))]
pub(crate) mod lzw;
#[cfg(all(
    feature = "edit",
    any(feature = "common", feature = "dos", feature = "macintosh")
))]
pub(crate) mod lzw_encode;
#[cfg(any(feature = "dos", feature = "macintosh"))]
pub(crate) mod md5;
#[cfg(feature = "common")]
#[cfg_attr(not(any(feature = "macintosh", feature = "dos")), allow(dead_code))]
pub(crate) mod pieces;
#[cfg(feature = "dos")]
pub(crate) mod ppmd;
#[cfg(any(feature = "amiga", feature = "dos"))]
pub(crate) mod program;
#[cfg(feature = "macintosh")]
pub(crate) mod sha;
#[cfg(feature = "common")]
pub mod tar;
#[cfg(any(feature = "common", feature = "dos", feature = "macintosh"))]
#[cfg_attr(not(feature = "common"), allow(dead_code))]
pub(crate) mod unix_mode;
#[cfg(feature = "xz")]
pub mod xz;
#[cfg(any(feature = "common", feature = "xz", feature = "macintosh"))]
pub(crate) mod xz_decode;
#[cfg(feature = "common")]
pub mod zip;
#[cfg(any(feature = "common", feature = "macintosh", feature = "dos"))]
pub(crate) mod zlib;
#[cfg(any(feature = "common", feature = "dos"))]
pub mod zstd;

#[cfg(all(feature = "edit", any(feature = "common", feature = "xz")))]
fn wrapper_decode_error(error: crate::Error) -> crate::Error {
    if error
        .message()
        .is_some_and(|message| message.ends_with("output exceeds the size limit"))
    {
        crate::edit::budget::limit_error("decoded wrapper payload")
    } else {
        error
    }
}

#[cfg(all(
    feature = "edit",
    any(feature = "common", feature = "xz", feature = "macintosh")
))]
struct CountingWriter<'a> {
    out: &'a mut dyn std::io::Write,
    bytes: u64,
}

#[cfg(all(
    feature = "edit",
    any(feature = "common", feature = "xz", feature = "macintosh")
))]
impl<'a> CountingWriter<'a> {
    fn new(out: &'a mut dyn std::io::Write) -> Self {
        Self { out, bytes: 0 }
    }
}

#[cfg(all(
    feature = "edit",
    any(feature = "common", feature = "xz", feature = "macintosh")
))]
impl std::io::Write for CountingWriter<'_> {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        let n = self.out.write(data)?;
        self.bytes += n as u64;
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.out.flush()
    }
}
