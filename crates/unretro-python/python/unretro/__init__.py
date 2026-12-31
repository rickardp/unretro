"""
unretro: Python bindings for retro container formats.

Open, iterate through and edit files in classic archive formats:
- ZIP, TAR, GZIP, BZIP2, Zstandard, XZ
- LHA/LZH, ADF and hard disk images (Amiga)
- DMS (Amiga floppy disks)
- HFS disk images, StuffIt, BinHex, MacBinary (Classic Mac)
- SCUMM, WAD, WAD2/WAD3, PAK, GRP, HOG, Wolf3D (Game formats)

Example:
    >>> import unretro

    # Open a specific file (like Python's open())
    >>> with unretro.open("archive.zip/readme.txt") as f:
    ...     content = f.read()

    # Iterate through all files
    >>> for entry in unretro.Loader(path="archive.lha"):
    ...     print(f"{entry.name}: {entry.size} bytes")
    ...     data = entry.read()

    # Walk through archive tree (like os.walk())
    >>> for dirpath, dirnames, filenames in unretro.walk("archive.zip"):
    ...     for name in filenames:
    ...         print(f"{dirpath}/{name}")

    # List directory contents (like os.listdir())
    >>> unretro.listdir("archive.zip")
    ['folder', 'readme.txt', 'data.bin']

    # Entry implements file-like IO interface
    >>> import json
    >>> for entry in unretro.Loader(path="config.zip"):
    ...     if entry.name.endswith(".json"):
    ...         config = json.load(entry)

    # Edit an existing archive and get the updated bytes
    >>> tx = unretro.Loader(path="release.zip").edit()
    >>> tx.container("assets.tar").replace("readme.txt", b"v2")
    >>> updated = tx.commit_bytes()

    # Filter by extension
    >>> loader = unretro.Loader(path="disk.img").filter_extension(["mod", "xm"])
    >>> for entry in loader:
    ...     process_module(entry)
"""

from unretro._unretro import (
    ArchiveIterator,
    AudioTags,
    ContainerFormat,
    EditContainer,
    EditError,
    EditLimits,
    EditTransaction,
    Entry,
    ExtendedAttribute,
    Loader,
    Metadata,
    WalkIterator,
    WalkResult,
    __version__,
    detect_format,
    listdir,
    open,
    walk,
)

__all__ = [
    # Classes
    "Loader",
    "EditContainer",
    "EditError",
    "EditLimits",
    "EditTransaction",
    "ArchiveIterator",
    "Entry",
    "Metadata",
    "ExtendedAttribute",
    "AudioTags",
    "ContainerFormat",
    "WalkResult",
    "WalkIterator",
    # Functions
    "open",
    "walk",
    "listdir",
    "detect_format",
    # Metadata
    "__version__",
]
