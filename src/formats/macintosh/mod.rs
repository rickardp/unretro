//! Classic Macintosh container formats.
//!
//! This module provides support for classic Mac file formats:
//!
//! - **`HFS`** - Hierarchical File System disk images (HFS, MFS, HFS Plus, HFSX), all
//!   opened as [`ContainerFormat::Hfs`](crate::ContainerFormat::Hfs). HFS Plus and HFSX
//!   are read-only without journal replay; hard links resolve to their content, and
//!   files using transparent compression (decmpfs) are unpacked.
//! - **`StuffIt`** - Classic Mac compression (`.sit`)
//! - **`StuffIt X`** - Its successor (`.sitx`)
//! - **`PackIt`** - The first Mac archives (`.pit`)
//! - **`DiskDoubler`** - Compressed files and archives (`.dd`), also of
//!   AutoDoubler; split files are joined
//! - **`BinHex 4.0`** - ASCII encoding for Mac files (`.hqx`)
//! - **`MacBinary I/II/III`** - Binary encoding for Mac files (`.bin`)
//! - **`AppleSingle`** - Apple's combined data+resource-fork encoding
//! - **`AppleDouble`** - Resource-fork sidecars (paired during visitation) and standalone files
//! - **`xar`** - Apple's archive format for installer packages (`.pkg`)
//! - **`pbzx`** - Compressed payloads of installer packages
//! - **`Resource Fork`** - Native Mac resource-fork parser and container

pub mod apm;
pub mod apple_double;
pub mod binhex;
pub mod compactpro;
pub mod diskdoubler;
#[cfg(feature = "edit")]
mod edit_forks;
#[cfg(feature = "edit")]
mod encode_matches;
pub mod encoding;
pub mod hfs;
#[cfg(feature = "edit")]
pub(crate) mod image_encode;
// HFS Plus/HFSX reader written from TN1150; opened through `hfs`.
mod hfsplus;
pub mod macbinary;
pub mod packit;
pub mod pbzx;
pub mod resource_fork;
// StuffIt reader written from the specification in docs/stuffit/.
mod sit;
pub mod stuffit;
pub mod stuffitx;
pub mod tome;
pub mod vise;
pub mod xar;

pub use resource_fork::ResourceForkContainer;

use crate::Timestamp;
use crate::compat::String;

// A stored file name as a path component.
fn file_name(bytes: &[u8]) -> String {
    match crate::sanitize_path_component(&encoding::decode_mac_roman(bytes)) {
        name if name.is_empty() => "_".into(),
        name => name,
    }
}

// A time stored without a zone. Clocks that were not set give values before
// 1984-01-01.
fn file_time(seconds: u32) -> Option<Timestamp> {
    Timestamp::from_mac(seconds, true).filter(|_| seconds >= EARLIEST_FILE_TIME)
}

const EARLIEST_FILE_TIME: u32 = 2_524_608_000;
