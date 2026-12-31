//! Game-specific container formats.
//!
//! - **`SCUMM`** - `LucasArts` `SCUMM` engine data files
//! - **iMUSE Bundle** - `LucasArts` digital iMUSE audio bundles (`*.BUN`)
//! - **`WAD`** - `DOOM/Heretic/Hexen` data files (`IWAD/PWAD`)
//! - **`WAD2/WAD3`** - `Quake` and `Half-Life` texture and picture files
//! - **`PAK`** - `Quake/Quake II` package files
//! - **`GRP`** - `Build` engine group files (`Duke Nukem 3D`)
//! - **`HOG`** - `Descent` 1 to 3 data and mission files
//! - **`Wolf3D`** - `Wolfenstein 3D` data files (`VSWAP`)

mod flat;
pub mod grp;
pub mod hog;
pub mod imuse_bundle;
#[cfg(feature = "edit")]
mod imuse_encode;
pub mod pak;
pub mod scumm;
pub mod wad;
pub mod wad2;
pub mod wolf3d;
