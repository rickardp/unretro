//! Container format definitions and detection.

/// Known container formats.
///
/// This enum is `#[non_exhaustive]`; new formats may be added in minor
/// releases without breaking existing match arms.  Always include a
/// wildcard (`_`) or `..` branch when matching.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ContainerFormat {
    /// Filesystem directory.
    Directory,

    // Common formats (WASM safe)
    /// `ZIP` archive format.
    #[cfg(feature = "common")]
    Zip,
    /// `Gzip`-compressed single file.
    #[cfg(feature = "common")]
    Gzip,
    /// `Bzip2`-compressed single file.
    #[cfg(feature = "common")]
    Bzip2,
    /// Zstandard-compressed single file.
    #[cfg(feature = "common")]
    Zstd,
    /// `TAR` archive format.
    #[cfg(feature = "common")]
    Tar,
    /// `cpio` archive format.
    #[cfg(feature = "common")]
    Cpio,
    /// Unix `compress` (`.Z`, LZW) single file.
    #[cfg(feature = "common")]
    Compress,

    /// `XZ`-compressed single file, or a legacy `.lzma` file.
    #[cfg(feature = "xz")]
    Xz,

    // Amiga formats (amiga feature)
    /// `LHA/LZH` archive format.
    #[cfg(feature = "amiga")]
    Lha,
    /// Amiga Disk File (`ADF`) or hard disk volume with an `OFS/FFS` filesystem.
    #[cfg(feature = "amiga")]
    Adf,
    /// Amiga hard disk image with a Rigid Disk Block (partitions listed as entries).
    #[cfg(feature = "amiga")]
    Rdb,
    /// Disk Masher System (`DMS`) archive of a floppy disk, or of files (`FMS`).
    #[cfg(feature = "amiga")]
    Dms,

    // RAR archive format
    /// `RAR` archive format.
    #[cfg(feature = "dos")]
    Rar,

    // Classic Macintosh formats (macintosh feature)
    /// Macintosh disk image: `HFS`, `MFS`, `HFS Plus` or `HFSX` volume.
    #[cfg(feature = "macintosh")]
    Hfs,
    /// Apple Partition Map disk image (partitions listed as entries).
    #[cfg(feature = "macintosh")]
    Apm,
    /// `StuffIt` archive (`.sit`).
    #[cfg(feature = "macintosh")]
    StuffIt,
    /// `StuffIt X` archive (`.sitx`).
    #[cfg(feature = "macintosh")]
    StuffItX,
    /// `PackIt` archive (`.pit`).
    #[cfg(feature = "macintosh")]
    PackIt,
    /// `DiskDoubler` or `AutoDoubler` file or archive (`.dd`), or a file it has split.
    #[cfg(feature = "macintosh")]
    DiskDoubler,
    /// `CompactPro` archive (`.cpt`).
    #[cfg(feature = "macintosh")]
    CompactPro,
    /// `xar` archive, such as a macOS installer package (`.pkg`).
    #[cfg(feature = "macintosh")]
    Xar,
    /// `pbzx` payload of a macOS installer package.
    #[cfg(feature = "macintosh")]
    Pbzx,
    /// `Installer VISE` archive.
    #[cfg(feature = "macintosh")]
    InstallerVise,
    /// Apple Installer tome.
    #[cfg(feature = "macintosh")]
    AppleTome,
    /// `BinHex 4.0` encoded file (`.hqx`).
    #[cfg(feature = "macintosh")]
    BinHex,
    /// `MacBinary I/II/III` encoded file.
    #[cfg(feature = "macintosh")]
    MacBinary,
    /// `AppleSingle` encoded file.
    #[cfg(feature = "macintosh")]
    AppleSingle,
    /// `AppleDouble` encoded file (resource fork only).
    #[cfg(feature = "macintosh")]
    AppleDouble,
    /// Macintosh resource fork.
    #[cfg(feature = "macintosh")]
    ResourceFork,

    // Game-specific formats
    /// `LucasArts` `SCUMM` data file.
    #[cfg(feature = "game")]
    Scumm,
    /// `LucasArts` `SCUMM` speech bundle (`MONSTER.SOU` and friends).
    #[cfg(feature = "game")]
    ScummSpeech,
    /// `DOOM/Heretic/Hexen` `WAD` file (`IWAD/PWAD`).
    #[cfg(feature = "game")]
    Wad,
    /// `Quake/Quake II` `PAK` file.
    #[cfg(feature = "game")]
    Pak,
    /// `Wolfenstein 3D` data file (`VSWAP/AUDIOT`).
    #[cfg(feature = "game")]
    Wolf3d,
    /// `LucasArts` digital iMUSE audio bundle (`*.BUN`).
    #[cfg(feature = "game")]
    ImuseBundle,
    /// `Quake` `WAD2` or `Half-Life` `WAD3` file (textures, pictures, fonts).
    #[cfg(feature = "game")]
    Wad2,
    /// `Build` engine group file (`*.GRP`, `Duke Nukem 3D` and others).
    #[cfg(feature = "game")]
    Grp,
    /// `Descent` 1 to 3 `HOG` file (also `*.MN3` missions).
    #[cfg(feature = "game")]
    Hog,

    // DOS/PC formats
    /// `FAT12/FAT16/FAT32` disk image.
    #[cfg(feature = "dos")]
    Fat,
    /// `MBR`-partitioned disk image.
    #[cfg(feature = "dos")]
    Mbr,
    /// `GPT`-partitioned disk image.
    #[cfg(feature = "dos")]
    Gpt,
    /// `ISO 9660` CD-ROM image (with `Joliet` / `Rock Ridge` names).
    #[cfg(feature = "dos")]
    Iso9660,
    /// `ARJ` archive.
    #[cfg(feature = "dos")]
    Arj,
    /// `ARC` archive (`.arc`, `.ark`), also of `PKARC`, NoGate `PAK` and `Spark`.
    #[cfg(feature = "dos")]
    Arc,
    /// `ZOO` archive (`.zoo`).
    #[cfg(feature = "dos")]
    Zoo,
    /// `CUE/BIN` CD image (cue sheet plus track files).
    #[cfg(feature = "dos")]
    CueBin,
    /// `FreeArc` archive.
    #[cfg(feature = "dos")]
    FreeArc,
    /// `7z` archive, also in volumes or inside a self-extractor.
    #[cfg(feature = "dos")]
    SevenZip,
    /// Microsoft cabinet (`.cab`), also inside a self-extractor.
    #[cfg(feature = "dos")]
    Cab,
    /// `InstallShield` 1 to 3 compressed library (`.Z`).
    #[cfg(feature = "dos")]
    InstallShieldZ,
    /// `InstallShield` 5 and later cabinet (`data1.hdr`, `data1.cab`).
    #[cfg(feature = "dos")]
    InstallShieldCab,
    /// `InstallShield` self-extracting installer.
    #[cfg(feature = "dos")]
    InstallShieldExe,
    /// File packed by Microsoft `COMPRESS.EXE` (`SZDD`, `KWAJ`).
    #[cfg(feature = "dos")]
    MsCompress,
    /// Nullsoft (`NSIS`) installer.
    #[cfg(feature = "dos")]
    Nsis,
    /// `Inno Setup` installer.
    #[cfg(feature = "dos")]
    InnoSetup,
    /// Wise installer.
    #[cfg(feature = "dos")]
    Wise,
    /// Windows Installer package (`.msi`, `.msm`).
    #[cfg(feature = "dos")]
    Msi,
    /// Nero `NRG` disc image (one entry per track).
    #[cfg(feature = "dos")]
    Nrg,
    /// `UDF` disc image (optical discs without a usable `ISO 9660` volume).
    #[cfg(feature = "dos")]
    Udf,

    // NeXT / BSD formats
    /// `NeXT` disklabel-partitioned disk image.
    #[cfg(feature = "next")]
    NextDisklabel,
    /// `UFS1` / BSD `FFS` volume (`NeXTSTEP`, `OPENSTEP`, `4.3BSD`, `4.4BSD`).
    #[cfg(feature = "next")]
    Ufs,

    // BeOS formats
    /// Be File System (`BFS`) volume.
    #[cfg(feature = "beos")]
    Bfs,

    // Apple Lisa formats
    /// Apple Lisa file system disk image (`DiskCopy 4.2`, `DART` or raw tagged blocks).
    #[cfg(feature = "lisa")]
    LisaFs,

    /// Unknown/unsupported format.
    Unknown,
}

impl ContainerFormat {
    /// Get a human-readable display name for this format (e.g., `"ZIP Archive"`, `"HFS Disk Image"`).
    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Directory => "Directory",
            #[cfg(feature = "common")]
            Self::Zip => "ZIP Archive",
            #[cfg(feature = "common")]
            Self::Gzip => "Gzip Compressed",
            #[cfg(feature = "common")]
            Self::Bzip2 => "Bzip2 Compressed",
            #[cfg(feature = "common")]
            Self::Zstd => "Zstandard Compressed",
            #[cfg(feature = "common")]
            Self::Tar => "TAR Archive",
            #[cfg(feature = "common")]
            Self::Cpio => "cpio Archive",
            #[cfg(feature = "common")]
            Self::Compress => "Unix Compress",
            #[cfg(feature = "xz")]
            Self::Xz => "XZ Compressed",
            #[cfg(feature = "amiga")]
            Self::Lha => "LHA Archive",
            #[cfg(feature = "amiga")]
            Self::Adf => "Amiga Disk Image",
            #[cfg(feature = "amiga")]
            Self::Rdb => "Amiga Hard Disk Image",
            #[cfg(feature = "amiga")]
            Self::Dms => "DMS Archive",
            #[cfg(feature = "dos")]
            Self::Rar => "RAR Archive",
            #[cfg(feature = "macintosh")]
            Self::Hfs => "HFS Disk Image",
            #[cfg(feature = "macintosh")]
            Self::Apm => "Apple Partition Map Disk Image",
            #[cfg(feature = "macintosh")]
            Self::StuffIt => "StuffIt Archive",
            #[cfg(feature = "macintosh")]
            Self::StuffItX => "StuffIt X Archive",
            #[cfg(feature = "macintosh")]
            Self::PackIt => "PackIt Archive",
            #[cfg(feature = "macintosh")]
            Self::DiskDoubler => "DiskDoubler File",
            #[cfg(feature = "macintosh")]
            Self::CompactPro => "CompactPro Archive",
            #[cfg(feature = "macintosh")]
            Self::Xar => "xar Archive",
            #[cfg(feature = "macintosh")]
            Self::Pbzx => "pbzx Compressed",
            #[cfg(feature = "macintosh")]
            Self::InstallerVise => "Installer VISE Archive",
            #[cfg(feature = "macintosh")]
            Self::AppleTome => "Apple Installer Tome",
            #[cfg(feature = "macintosh")]
            Self::BinHex => "BinHex Encoded",
            #[cfg(feature = "macintosh")]
            Self::MacBinary => "MacBinary Encoded",
            #[cfg(feature = "macintosh")]
            Self::AppleSingle => "AppleSingle Encoded",
            #[cfg(feature = "macintosh")]
            Self::AppleDouble => "AppleDouble Encoded",
            #[cfg(feature = "macintosh")]
            Self::ResourceFork => "Resource Fork",
            #[cfg(feature = "game")]
            Self::Scumm => "SCUMM Data File",
            #[cfg(feature = "game")]
            Self::ScummSpeech => "SCUMM Speech",
            #[cfg(feature = "game")]
            Self::Wad => "DOOM WAD File",
            #[cfg(feature = "game")]
            Self::Pak => "Quake PAK File",
            #[cfg(feature = "game")]
            Self::Wolf3d => "Wolf3D Data File",
            #[cfg(feature = "game")]
            Self::ImuseBundle => "iMUSE Bundle",
            #[cfg(feature = "game")]
            Self::Wad2 => "Quake WAD2/WAD3 File",
            #[cfg(feature = "game")]
            Self::Grp => "Build GRP File",
            #[cfg(feature = "game")]
            Self::Hog => "Descent HOG File",
            #[cfg(feature = "dos")]
            Self::Fat => "FAT Disk Image",
            #[cfg(feature = "dos")]
            Self::Mbr => "MBR Disk Image",
            #[cfg(feature = "dos")]
            Self::Gpt => "GPT Disk Image",
            #[cfg(feature = "dos")]
            Self::Iso9660 => "ISO 9660 Disc Image",
            #[cfg(feature = "dos")]
            Self::Arj => "ARJ Archive",
            #[cfg(feature = "dos")]
            Self::Arc => "ARC Archive",
            #[cfg(feature = "dos")]
            Self::Zoo => "ZOO Archive",
            #[cfg(feature = "dos")]
            Self::FreeArc => "FreeArc Archive",
            #[cfg(feature = "dos")]
            Self::SevenZip => "7z Archive",
            #[cfg(feature = "dos")]
            Self::Cab => "Microsoft Cabinet",
            #[cfg(feature = "dos")]
            Self::InstallShieldZ => "InstallShield Archive",
            #[cfg(feature = "dos")]
            Self::InstallShieldCab => "InstallShield Cabinet",
            #[cfg(feature = "dos")]
            Self::InstallShieldExe => "InstallShield Installer",
            #[cfg(feature = "dos")]
            Self::MsCompress => "Microsoft Compress",
            #[cfg(feature = "dos")]
            Self::Nsis => "NSIS Installer",
            #[cfg(feature = "dos")]
            Self::InnoSetup => "Inno Setup Installer",
            #[cfg(feature = "dos")]
            Self::Wise => "Wise Installer",
            #[cfg(feature = "dos")]
            Self::Msi => "Windows Installer Package",
            #[cfg(feature = "dos")]
            Self::CueBin => "CUE/BIN Disc Image",
            #[cfg(feature = "dos")]
            Self::Nrg => "Nero NRG Disc Image",
            #[cfg(feature = "dos")]
            Self::Udf => "UDF Disc Image",
            #[cfg(feature = "next")]
            Self::NextDisklabel => "NeXT Disk Image",
            #[cfg(feature = "next")]
            Self::Ufs => "UFS Disk Image",
            #[cfg(feature = "beos")]
            Self::Bfs => "BFS Disk Image",
            #[cfg(feature = "lisa")]
            Self::LisaFs => "Lisa Disk Image",
            Self::Unknown => "Unknown",
        }
    }

    /// Detect format from a file extension (without the leading dot).
    ///
    /// The match is case-insensitive. Returns `None` if the extension
    /// is not recognized or its feature is not enabled.
    ///
    /// Extensions that several formats share name one of them: `arc` is also
    /// used by SEA `ARC` and `pak` by its NoGate variant.
    ///
    /// # Examples
    ///
    /// ```
    /// use unretro::ContainerFormat;
    ///
    /// #[cfg(feature = "common")]
    /// assert!(ContainerFormat::from_extension("zip").is_some());
    /// #[cfg(not(feature = "common"))]
    /// assert!(ContainerFormat::from_extension("zip").is_none());
    /// #[cfg(feature = "common")]
    /// assert!(ContainerFormat::from_extension("ZIP").is_some());
    /// #[cfg(not(feature = "common"))]
    /// assert!(ContainerFormat::from_extension("ZIP").is_none());
    /// assert!(ContainerFormat::from_extension("unknown").is_none());
    /// ```
    #[must_use]
    pub fn from_extension(ext: &str) -> Option<Self> {
        match ext.to_lowercase().as_str() {
            #[cfg(feature = "common")]
            "zip" => Some(Self::Zip),
            #[cfg(feature = "common")]
            "gz" | "gzip" | "hdz" => Some(Self::Gzip),
            #[cfg(feature = "common")]
            "bz2" | "bzip2" => Some(Self::Bzip2),
            #[cfg(feature = "common")]
            "zst" | "zstd" | "tzst" => Some(Self::Zstd),
            #[cfg(feature = "common")]
            "tar" => Some(Self::Tar),
            #[cfg(feature = "common")]
            "cpio" => Some(Self::Cpio),
            #[cfg(feature = "common")]
            "z" => Some(Self::Compress),
            #[cfg(feature = "xz")]
            "xz" | "lzma" | "tlz" => Some(Self::Xz),
            #[cfg(feature = "amiga")]
            "lha" | "lzh" | "lzs" => Some(Self::Lha),
            #[cfg(feature = "amiga")]
            "adf" => Some(Self::Adf),
            // With or without a partition table.
            #[cfg(feature = "amiga")]
            "hdf" => Some(Self::Rdb),
            #[cfg(feature = "amiga")]
            "dms" | "fms" => Some(Self::Dms),
            #[cfg(feature = "dos")]
            "rar" => Some(Self::Rar),
            #[cfg(feature = "macintosh")]
            "dsk" | "hfs" | "image" | "toast" | "iso" => Some(Self::Hfs),
            #[cfg(feature = "macintosh")]
            "sit" => Some(Self::StuffIt),
            #[cfg(feature = "macintosh")]
            "sitx" => Some(Self::StuffItX),
            #[cfg(feature = "macintosh")]
            "pit" => Some(Self::PackIt),
            #[cfg(feature = "macintosh")]
            "dd" => Some(Self::DiskDoubler),
            #[cfg(feature = "macintosh")]
            "cpt" => Some(Self::CompactPro),
            #[cfg(feature = "macintosh")]
            "xar" | "pkg" => Some(Self::Xar),
            #[cfg(feature = "macintosh")]
            "pbzx" => Some(Self::Pbzx),
            #[cfg(feature = "macintosh")]
            "hqx" => Some(Self::BinHex),
            #[cfg(feature = "macintosh")]
            "bin" => Some(Self::MacBinary),
            #[cfg(feature = "game")]
            "wad" => Some(Self::Wad),
            #[cfg(feature = "game")]
            "pak" => Some(Self::Pak),
            #[cfg(feature = "game")]
            "wl1" | "wl3" | "wl6" | "sod" | "sdm" => Some(Self::Wolf3d),
            #[cfg(feature = "game")]
            "lec" | "la0" | "la1" | "la2" => Some(Self::Scumm),
            #[cfg(feature = "game")]
            "sou" => Some(Self::ScummSpeech),
            #[cfg(feature = "game")]
            "bun" => Some(Self::ImuseBundle),
            #[cfg(feature = "game")]
            "grp" => Some(Self::Grp),
            #[cfg(feature = "game")]
            "hog" => Some(Self::Hog),
            #[cfg(feature = "dos")]
            "ima" | "flp" | "vfd" => Some(Self::Fat),
            #[cfg(feature = "dos")]
            "arj" => Some(Self::Arj),
            #[cfg(feature = "dos")]
            "arc" => Some(Self::FreeArc),
            #[cfg(feature = "dos")]
            "7z" => Some(Self::SevenZip),
            #[cfg(feature = "dos")]
            "ark" | "sdn" => Some(Self::Arc),
            #[cfg(feature = "dos")]
            "zoo" => Some(Self::Zoo),
            #[cfg(feature = "dos")]
            "cab" => Some(Self::Cab),
            #[cfg(feature = "dos")]
            "msi" | "msm" => Some(Self::Msi),
            #[cfg(feature = "dos")]
            "cue" => Some(Self::CueBin),
            #[cfg(feature = "dos")]
            "nrg" => Some(Self::Nrg),
            #[cfg(feature = "dos")]
            "udf" => Some(Self::Udf),
            #[cfg(feature = "next")]
            "ufs" => Some(Self::Ufs),
            #[cfg(feature = "beos")]
            "bfs" => Some(Self::Bfs),
            #[cfg(feature = "lisa")]
            "dc42" => Some(Self::LisaFs),
            // With `macintosh`, "iso" hints at HFS first (hybrid Mac discs).
            #[cfg(all(feature = "dos", not(feature = "macintosh")))]
            "iso" => Some(Self::Iso9660),
            _ => None,
        }
    }

    /// Returns `true` if this format is a multi-file container (archive, disk image, etc.).
    ///
    /// Single-file wrappers like `Gzip`, `Bzip2`, `Zstd`, `Compress`, `XZ`, `MacBinary`, and `BinHex` return `false`
    /// since they encode a single file rather than a directory structure.
    #[must_use]
    pub const fn is_multi_file(&self) -> bool {
        match self {
            Self::Directory => true,
            #[cfg(feature = "common")]
            Self::Zip => true,
            #[cfg(feature = "common")]
            Self::Gzip | Self::Bzip2 | Self::Zstd | Self::Compress => false,
            #[cfg(feature = "common")]
            Self::Tar | Self::Cpio => true,
            #[cfg(feature = "xz")]
            Self::Xz => false,
            #[cfg(feature = "macintosh")]
            Self::Pbzx => false,
            #[cfg(feature = "amiga")]
            Self::Lha | Self::Adf | Self::Rdb | Self::Dms => true,
            #[cfg(feature = "dos")]
            Self::Rar => true,
            #[cfg(feature = "dos")]
            Self::MsCompress => false,
            #[cfg(feature = "macintosh")]
            Self::Hfs
            | Self::Apm
            | Self::StuffIt
            | Self::StuffItX
            | Self::PackIt
            | Self::DiskDoubler
            | Self::CompactPro
            | Self::Xar
            | Self::InstallerVise
            | Self::AppleTome => true,
            #[cfg(feature = "macintosh")]
            Self::BinHex | Self::MacBinary | Self::AppleSingle | Self::AppleDouble => false,
            #[cfg(feature = "macintosh")]
            Self::ResourceFork => true,
            #[cfg(feature = "game")]
            Self::Scumm | Self::ScummSpeech => true,
            #[cfg(feature = "game")]
            Self::Wad
            | Self::Pak
            | Self::Wolf3d
            | Self::ImuseBundle
            | Self::Wad2
            | Self::Grp
            | Self::Hog => true,
            #[cfg(feature = "dos")]
            Self::Fat
            | Self::Mbr
            | Self::Gpt
            | Self::Iso9660
            | Self::Arj
            | Self::Arc
            | Self::Zoo
            | Self::FreeArc
            | Self::SevenZip
            | Self::Cab
            | Self::InstallShieldZ
            | Self::InstallShieldCab
            | Self::InstallShieldExe
            | Self::Nsis
            | Self::InnoSetup
            | Self::Wise
            | Self::Msi
            | Self::CueBin
            | Self::Nrg
            | Self::Udf => true,
            #[cfg(feature = "next")]
            Self::NextDisklabel | Self::Ufs => true,
            #[cfg(feature = "beos")]
            Self::Bfs => true,
            #[cfg(feature = "lisa")]
            Self::LisaFs => true,
            Self::Unknown => false,
        }
    }
}
