//! Amiga archive and disk image formats.
//!
//! - **LHA/LZH** - Common compression format on Amiga and DOS
//! - **ADF** - Amiga Disk File with an OFS/FFS filesystem, or a hard disk volume
//! - **RDB** - Hard disk images with a Rigid Disk Block
//! - **DMS** - Disk Masher System archive of a floppy disk or of files

#[cfg(feature = "amiga")]
pub mod adf;
#[cfg(feature = "amiga")]
pub mod dms;
#[cfg(feature = "amiga")]
pub mod lha;
#[cfg_attr(not(feature = "amiga"), allow(dead_code, unused_imports))]
pub(crate) mod lzh;
#[cfg(feature = "amiga")]
pub mod rdb;
