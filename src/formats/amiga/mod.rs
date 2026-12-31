//! Amiga archive and disk image formats.
//!
//! - **LHA/LZH** - Common compression format on Amiga and DOS
//! - **ADF** - Amiga Disk File with an OFS/FFS filesystem, or a hard disk volume
//! - **RDB** - Hard disk images with a Rigid Disk Block
//! - **DMS** - Disk Masher System archive of a floppy disk or of files

pub mod adf;
pub mod dms;
pub mod lha;
mod lzh;
pub mod rdb;
