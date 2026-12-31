//! Python bindings for ContainerFormat enum.

use pyo3::prelude::*;
use unretro::ContainerFormat;

/// Container format enumeration.
///
/// Represents the type of container/archive format.
#[pyclass(name = "ContainerFormat", eq, eq_int, from_py_object)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PyContainerFormat {
    /// Filesystem directory.
    Directory = 0,
    /// ZIP archive format.
    Zip = 1,
    /// Gzip-compressed single file.
    Gzip = 2,
    /// TAR archive format.
    Tar = 3,
    /// XZ-compressed single file, or a legacy `.lzma` file.
    Xz = 4,
    /// LHA/LZH archive format.
    Lha = 5,
    /// Classic Macintosh HFS disk image.
    Hfs = 6,
    /// StuffIt archive (.sit).
    StuffIt = 7,
    /// CompactPro archive (.cpt).
    CompactPro = 8,
    /// BinHex 4.0 encoded file (.hqx).
    BinHex = 9,
    /// MacBinary I/II/III encoded file.
    MacBinary = 10,
    /// AppleSingle encoded file.
    AppleSingle = 11,
    /// AppleDouble encoded file.
    AppleDouble = 12,
    /// Macintosh Resource Fork.
    ResourceFork = 13,
    /// LucasArts SCUMM data file.
    Scumm = 14,
    /// DOOM WAD file.
    Wad = 15,
    /// Quake PAK file.
    Pak = 16,
    /// Wolfenstein 3D data file.
    Wolf3d = 17,
    /// RAR archive format.
    Rar = 18,
    /// FAT12/FAT16/FAT32 disk image.
    Fat = 19,
    /// MBR-partitioned disk image.
    Mbr = 20,
    /// GPT-partitioned disk image.
    Gpt = 21,
    /// LucasArts SCUMM speech bundle (MONSTER.SOU and friends).
    ScummSpeech = 22,
    /// LucasArts digital iMUSE audio bundle (*.BUN).
    ImuseBundle = 23,
    /// ISO 9660 CD-ROM image (with Joliet / Rock Ridge names).
    Iso9660 = 24,
    /// Amiga Disk File (ADF) or hard disk volume with an OFS/FFS filesystem.
    Adf = 25,
    /// Bzip2-compressed single file.
    Bzip2 = 26,
    /// ARJ archive.
    Arj = 27,
    /// Unix compress (.Z) single file.
    Compress = 28,
    /// NeXT disklabel-partitioned disk image.
    NextDisklabel = 29,
    /// UFS1 / BSD FFS volume.
    Ufs = 30,
    /// Be File System (BFS) volume.
    Bfs = 31,
    /// CUE/BIN CD image (cue sheet plus track files).
    CueBin = 32,
    /// Apple Lisa file system disk image.
    LisaFs = 33,
    /// UDF disc image (optical discs without a usable ISO 9660 volume).
    Udf = 34,
    /// Apple Partition Map disk image (partitions listed as entries).
    Apm = 35,
    /// Nero NRG disc image (one entry per track).
    Nrg = 36,
    /// FreeArc archive.
    FreeArc = 37,
    /// Microsoft cabinet (.cab), also inside a self-extractor.
    Cab = 38,
    /// InstallShield 1 to 3 compressed library (.Z).
    InstallShieldZ = 39,
    /// InstallShield 5 and later cabinet (data1.hdr, data1.cab).
    InstallShieldCab = 40,
    /// InstallShield self-extracting installer.
    InstallShieldExe = 41,
    /// File packed by Microsoft COMPRESS.EXE (SZDD, KWAJ).
    MsCompress = 42,
    /// Nullsoft (NSIS) installer.
    Nsis = 43,
    /// Inno Setup installer.
    InnoSetup = 44,
    /// Wise installer.
    Wise = 45,
    /// Windows Installer package (.msi, .msm).
    Msi = 46,
    /// Installer VISE archive.
    InstallerVise = 47,
    /// Apple Installer tome.
    AppleTome = 48,
    /// cpio archive format.
    Cpio = 49,
    /// xar archive, such as a macOS installer package (.pkg).
    Xar = 50,
    /// pbzx payload of a macOS installer package.
    Pbzx = 51,
    /// Quake WAD2 or Half-Life WAD3 file.
    Wad2 = 52,
    /// Build engine group file (*.GRP).
    Grp = 53,
    /// Descent 1 to 3 HOG file.
    Hog = 54,
    /// Zstandard-compressed single file.
    Zstd = 55,
    /// 7z archive.
    SevenZip = 56,
    /// Amiga hard disk image with a Rigid Disk Block (partitions listed as entries).
    Rdb = 57,
    /// Disk Masher System (DMS) archive of a floppy disk, or of files (FMS).
    Dms = 58,
    /// StuffIt X archive (.sitx).
    StuffItX = 59,
    /// PackIt archive (.pit).
    PackIt = 60,
    /// DiskDoubler or AutoDoubler file or archive (.dd), or a file it has split.
    DiskDoubler = 61,
    /// ARC archive (.arc, .ark), also of PKARC, NoGate PAK and Spark.
    Arc = 62,
    /// ZOO archive (.zoo).
    Zoo = 63,
    /// Unknown format.
    Unknown = 99,
}

#[pymethods]
impl PyContainerFormat {
    /// Human-readable format name.
    #[getter]
    fn name(&self) -> &'static str {
        match self {
            Self::Directory => "Directory",
            Self::Zip => "ZIP Archive",
            Self::Gzip => "Gzip Compressed",
            Self::Tar => "TAR Archive",
            Self::Xz => "XZ Compressed",
            Self::Lha => "LHA Archive",
            Self::Hfs => "HFS Disk Image",
            Self::StuffIt => "StuffIt Archive",
            Self::CompactPro => "CompactPro Archive",
            Self::BinHex => "BinHex Encoded",
            Self::MacBinary => "MacBinary Encoded",
            Self::AppleSingle => "AppleSingle Encoded",
            Self::AppleDouble => "AppleDouble Encoded",
            Self::ResourceFork => "Resource Fork",
            Self::Scumm => "SCUMM Data File",
            Self::Wad => "DOOM WAD File",
            Self::Pak => "Quake PAK File",
            Self::Wolf3d => "Wolf3D Data File",
            Self::Rar => "RAR Archive",
            Self::Fat => "FAT Disk Image",
            Self::Mbr => "MBR Disk Image",
            Self::Gpt => "GPT Disk Image",
            Self::ScummSpeech => "SCUMM Speech",
            Self::ImuseBundle => "iMUSE Bundle",
            Self::Iso9660 => "ISO 9660 Disc Image",
            Self::Adf => "Amiga Disk Image",
            Self::Rdb => "Amiga Hard Disk Image",
            Self::Dms => "DMS Archive",
            Self::Bzip2 => "Bzip2 Compressed",
            Self::Zstd => "Zstandard Compressed",
            Self::Arj => "ARJ Archive",
            Self::Compress => "Unix Compress",
            Self::NextDisklabel => "NeXT Disk Image",
            Self::Ufs => "UFS Disk Image",
            Self::Bfs => "BFS Disk Image",
            Self::CueBin => "CUE/BIN Disc Image",
            Self::LisaFs => "Lisa Disk Image",
            Self::Udf => "UDF Disc Image",
            Self::Apm => "Apple Partition Map Disk Image",
            Self::Nrg => "Nero NRG Disc Image",
            Self::FreeArc => "FreeArc Archive",
            Self::Cab => "Microsoft Cabinet",
            Self::InstallShieldZ => "InstallShield Archive",
            Self::InstallShieldCab => "InstallShield Cabinet",
            Self::InstallShieldExe => "InstallShield Installer",
            Self::MsCompress => "Microsoft Compress",
            Self::Nsis => "NSIS Installer",
            Self::InnoSetup => "Inno Setup Installer",
            Self::Wise => "Wise Installer",
            Self::Msi => "Windows Installer Package",
            Self::InstallerVise => "Installer VISE Archive",
            Self::AppleTome => "Apple Installer Tome",
            Self::Cpio => "cpio Archive",
            Self::Xar => "xar Archive",
            Self::Pbzx => "pbzx Compressed",
            Self::Wad2 => "Quake WAD2/WAD3 File",
            Self::Grp => "Build GRP File",
            Self::Hog => "Descent HOG File",
            Self::SevenZip => "7z Archive",
            Self::StuffItX => "StuffIt X Archive",
            Self::PackIt => "PackIt Archive",
            Self::DiskDoubler => "DiskDoubler File",
            Self::Arc => "ARC Archive",
            Self::Zoo => "ZOO Archive",
            Self::Unknown => "Unknown",
        }
    }

    /// Whether the format can hold multiple files.
    #[getter]
    fn is_multi_file(&self) -> bool {
        match self {
            Self::Directory
            | Self::Zip
            | Self::Tar
            | Self::Lha
            | Self::Hfs
            | Self::StuffIt
            | Self::CompactPro
            | Self::ResourceFork
            | Self::Scumm
            | Self::Wad
            | Self::Pak
            | Self::Wolf3d
            | Self::Rar
            | Self::Fat
            | Self::Mbr
            | Self::Gpt
            | Self::ScummSpeech
            | Self::ImuseBundle
            | Self::Iso9660
            | Self::Adf
            | Self::Rdb
            | Self::Dms
            | Self::Arj
            | Self::NextDisklabel
            | Self::Ufs
            | Self::Bfs
            | Self::CueBin
            | Self::LisaFs
            | Self::Udf
            | Self::Apm
            | Self::Nrg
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
            | Self::InstallerVise
            | Self::AppleTome
            | Self::Cpio
            | Self::Xar
            | Self::Wad2
            | Self::Grp
            | Self::Hog
            | Self::StuffItX
            | Self::PackIt
            | Self::DiskDoubler
            | Self::Arc
            | Self::Zoo => true,
            Self::Gzip
            | Self::MsCompress
            | Self::Compress
            | Self::Bzip2
            | Self::Zstd
            | Self::Xz
            | Self::Pbzx
            | Self::BinHex
            | Self::MacBinary
            | Self::AppleSingle
            | Self::AppleDouble
            | Self::Unknown => false,
        }
    }

    fn __repr__(&self) -> String {
        format!("ContainerFormat.{:?}", self)
    }
}

impl From<ContainerFormat> for PyContainerFormat {
    fn from(format: ContainerFormat) -> Self {
        match format {
            ContainerFormat::Directory => Self::Directory,
            ContainerFormat::Zip => Self::Zip,
            ContainerFormat::Gzip => Self::Gzip,
            ContainerFormat::Tar => Self::Tar,
            ContainerFormat::Xz => Self::Xz,
            ContainerFormat::Lha => Self::Lha,
            ContainerFormat::Hfs => Self::Hfs,
            ContainerFormat::StuffIt => Self::StuffIt,
            ContainerFormat::CompactPro => Self::CompactPro,
            ContainerFormat::BinHex => Self::BinHex,
            ContainerFormat::MacBinary => Self::MacBinary,
            ContainerFormat::AppleSingle => Self::AppleSingle,
            ContainerFormat::AppleDouble => Self::AppleDouble,
            ContainerFormat::ResourceFork => Self::ResourceFork,
            ContainerFormat::Scumm => Self::Scumm,
            ContainerFormat::Wad => Self::Wad,
            ContainerFormat::Pak => Self::Pak,
            ContainerFormat::Wolf3d => Self::Wolf3d,
            ContainerFormat::Rar => Self::Rar,
            ContainerFormat::Fat => Self::Fat,
            ContainerFormat::Mbr => Self::Mbr,
            ContainerFormat::Gpt => Self::Gpt,
            ContainerFormat::ScummSpeech => Self::ScummSpeech,
            ContainerFormat::ImuseBundle => Self::ImuseBundle,
            ContainerFormat::Iso9660 => Self::Iso9660,
            ContainerFormat::Adf => Self::Adf,
            ContainerFormat::Rdb => Self::Rdb,
            ContainerFormat::Dms => Self::Dms,
            ContainerFormat::Bzip2 => Self::Bzip2,
            ContainerFormat::Zstd => Self::Zstd,
            ContainerFormat::Arj => Self::Arj,
            ContainerFormat::Compress => Self::Compress,
            ContainerFormat::NextDisklabel => Self::NextDisklabel,
            ContainerFormat::Ufs => Self::Ufs,
            ContainerFormat::Bfs => Self::Bfs,
            ContainerFormat::CueBin => Self::CueBin,
            ContainerFormat::LisaFs => Self::LisaFs,
            ContainerFormat::Udf => Self::Udf,
            ContainerFormat::Apm => Self::Apm,
            ContainerFormat::Nrg => Self::Nrg,
            ContainerFormat::FreeArc => Self::FreeArc,
            ContainerFormat::Cab => Self::Cab,
            ContainerFormat::InstallShieldZ => Self::InstallShieldZ,
            ContainerFormat::InstallShieldCab => Self::InstallShieldCab,
            ContainerFormat::InstallShieldExe => Self::InstallShieldExe,
            ContainerFormat::MsCompress => Self::MsCompress,
            ContainerFormat::Nsis => Self::Nsis,
            ContainerFormat::InnoSetup => Self::InnoSetup,
            ContainerFormat::Wise => Self::Wise,
            ContainerFormat::Msi => Self::Msi,
            ContainerFormat::InstallerVise => Self::InstallerVise,
            ContainerFormat::AppleTome => Self::AppleTome,
            ContainerFormat::Cpio => Self::Cpio,
            ContainerFormat::Xar => Self::Xar,
            ContainerFormat::Pbzx => Self::Pbzx,
            ContainerFormat::Wad2 => Self::Wad2,
            ContainerFormat::Grp => Self::Grp,
            ContainerFormat::Hog => Self::Hog,
            ContainerFormat::SevenZip => Self::SevenZip,
            ContainerFormat::StuffItX => Self::StuffItX,
            ContainerFormat::PackIt => Self::PackIt,
            ContainerFormat::DiskDoubler => Self::DiskDoubler,
            ContainerFormat::Arc => Self::Arc,
            ContainerFormat::Zoo => Self::Zoo,
            ContainerFormat::Unknown => Self::Unknown,
            // `ContainerFormat` is `#[non_exhaustive]`; future variants
            // surface as `Unknown` until the Python bindings are extended.
            _ => Self::Unknown,
        }
    }
}
