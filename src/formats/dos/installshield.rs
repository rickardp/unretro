//! `InstallShield` formats, written from the descriptions in `docs/installshield/`.
//!
//! - `z` - compressed libraries of `InstallShield` 1 to 3 (`.Z`)
//! - `cabinet` - cabinets of `InstallShield` 5 and later (`data1.hdr`, `data1.cab`)
//! - `exe` - self-extracting installers

pub mod cabinet;
mod dcl;
pub mod exe;
pub mod z;
