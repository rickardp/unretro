//! DOS/PC disk image formats.
//!
//! - **FAT12/FAT16/FAT32** - MS-DOS/Windows FAT filesystem disk images
//! - **MBR** - MBR-partitioned disk images
//! - **GPT** - GPT-partitioned disk images
//! - **ISO 9660** - CD-ROM images (Joliet and Rock Ridge names, High Sierra, El Torito
//!   boot images, multi-session, raw 2352-byte sectors)
//! - **RAR** - Widely-used archive format (RAR 1.3 to 7)
//! - **ARJ** - ARJ archives (methods 0-4)
//! - **ARC** - SEA ARC, PKARC, NoGate PAK and RISC OS Spark (all methods)
//! - **ZOO** - ZOO archives (all methods)
//! - **`FreeArc`** - `FreeArc` archives and self-extractors (all built-in methods)
//! - **7z** - `7z` archives, volumes and self-extractors
//! - **CAB** - Microsoft cabinets, multi-cabinet sets and self-extractors
//! - **`InstallShield`** - compressed libraries, cabinets and self-extracting installers
//! - **CUE/BIN** - CD images described by a cue sheet (audio tracks as WAV, CD-TEXT)
//! - **NRG** - Nero disc images (both footer versions, disc-at-once and track-at-once)
//! - **UDF** - optical disc images without a usable ISO 9660 volume (UDF 1.02 to 2.60;
//!   physical, VAT, sparable and metadata partitions)

use crate::compat::{String, ToString};

pub mod arc;
pub mod arj;
pub mod cab;
pub mod cue;
pub mod fat;
pub mod freearc;
pub mod gpt;
pub mod inno;
pub mod installshield;
pub mod iso9660;
pub mod mbr;
pub mod mscompress;
pub mod msi;
pub mod nrg;
pub mod nsis;
pub mod sevenzip;
pub mod udf;
pub mod wise;
pub mod zoo;

mod cdtext;
pub(crate) mod exe;
pub(crate) mod listing;
pub(crate) mod wav;

pub mod rar;

pub(crate) mod rar_native;

/// Try to extract a volume label from partition data by probing the filesystem.
///
/// Supports FAT12/FAT16/FAT32 labels from the boot sector, ISO 9660 volume
/// identifiers and UDF logical volume identifiers. Returns `None` if the
/// data is not a recognized filesystem or has no label.
pub fn partition_label(data: &[u8]) -> Option<String> {
    fat_volume_label(data)
        .or_else(|| iso9660::volume_label(data))
        .or_else(|| udf::volume_label(data))
}

/// Extract the volume label from a FAT boot sector.
///
/// FAT12/FAT16 store the label at offset 43 (with extended boot sig at 38).
/// FAT32 stores the label at offset 71 (with extended boot sig at 66).
fn fat_volume_label(data: &[u8]) -> Option<String> {
    if !fat::is_fat_boot_sector(data) {
        return None;
    }

    // Determine FAT type by checking sectors_per_fat_16
    // If zero, it's FAT32 (uses the 32-bit field instead)
    let spf16 = u16::from_le_bytes([data[22], data[23]]);
    let (sig_offset, label_offset) = if spf16 != 0 {
        // FAT12/FAT16
        (38, 43)
    } else {
        // FAT32
        (66, 71)
    };

    // Check extended boot signature (0x28 or 0x29)
    if data.len() <= label_offset + 11 {
        return None;
    }
    let sig = data[sig_offset];
    if sig != 0x28 && sig != 0x29 {
        return None;
    }

    let raw = &data[label_offset..label_offset + 11];
    let label = String::from_utf8_lossy(raw).trim_end().to_string();

    // "NO NAME" is the default/empty label
    if label.is_empty() || label == "NO NAME" {
        return None;
    }

    Some(label)
}
