"""Type stubs for unretro."""

from typing import NamedTuple, Iterator, Optional, List, Tuple, Union
from types import TracebackType

class ContainerFormat:
    """Container format enumeration."""

    Directory: ContainerFormat
    Zip: ContainerFormat
    Gzip: ContainerFormat
    Tar: ContainerFormat
    Xz: ContainerFormat
    Lha: ContainerFormat
    Hfs: ContainerFormat
    StuffIt: ContainerFormat
    CompactPro: ContainerFormat
    BinHex: ContainerFormat
    MacBinary: ContainerFormat
    AppleSingle: ContainerFormat
    AppleDouble: ContainerFormat
    ResourceFork: ContainerFormat
    Scumm: ContainerFormat
    Wad: ContainerFormat
    Pak: ContainerFormat
    Wolf3d: ContainerFormat
    Rar: ContainerFormat
    Fat: ContainerFormat
    Mbr: ContainerFormat
    Gpt: ContainerFormat
    ScummSpeech: ContainerFormat
    ImuseBundle: ContainerFormat
    Iso9660: ContainerFormat
    Adf: ContainerFormat
    Rdb: ContainerFormat
    Dms: ContainerFormat
    Bzip2: ContainerFormat
    Zstd: ContainerFormat
    Arj: ContainerFormat
    Compress: ContainerFormat
    NextDisklabel: ContainerFormat
    Ufs: ContainerFormat
    Bfs: ContainerFormat
    CueBin: ContainerFormat
    LisaFs: ContainerFormat
    Udf: ContainerFormat
    Apm: ContainerFormat
    Nrg: ContainerFormat
    FreeArc: ContainerFormat
    Cab: ContainerFormat
    InstallShieldZ: ContainerFormat
    InstallShieldCab: ContainerFormat
    InstallShieldExe: ContainerFormat
    MsCompress: ContainerFormat
    Nsis: ContainerFormat
    InnoSetup: ContainerFormat
    Wise: ContainerFormat
    Msi: ContainerFormat
    InstallerVise: ContainerFormat
    AppleTome: ContainerFormat
    Cpio: ContainerFormat
    Xar: ContainerFormat
    Pbzx: ContainerFormat
    Wad2: ContainerFormat
    Grp: ContainerFormat
    Hog: ContainerFormat
    SevenZip: ContainerFormat
    StuffItX: ContainerFormat
    PackIt: ContainerFormat
    DiskDoubler: ContainerFormat
    Arc: ContainerFormat
    Zoo: ContainerFormat
    Unknown: ContainerFormat

    @property
    def name(self) -> str:
        """Human-readable format name."""
        ...

    @property
    def is_multi_file(self) -> bool:
        """Whether the format can hold multiple files."""
        ...

class ExtendedAttribute:
    """A named value stored beside a file's content, such as a BeOS attribute."""

    @property
    def name(self) -> str:
        """Name of the attribute."""
        ...

    @property
    def type_code(self) -> Optional[int]:
        """32-bit type code (0x4D494D53 is 'MIMS'), or None when the container has none."""
        ...

    @property
    def value(self) -> bytes:
        """The value as stored, in the byte order of the volume."""
        ...

class AudioTags:
    """What a CD image says about an audio track (CD-Text or cue sheet)."""

    @property
    def track_number(self) -> Optional[int]:
        """Number of the track on the disc."""
        ...

    @property
    def title(self) -> Optional[str]:
        """Title of the track."""
        ...

    @property
    def performer(self) -> Optional[str]:
        """Performer given for the track itself."""
        ...

    @property
    def songwriter(self) -> Optional[str]:
        """Songwriter of the track, else of the disc."""
        ...

    @property
    def composer(self) -> Optional[str]:
        """Composer of the track, else of the disc."""
        ...

    @property
    def arranger(self) -> Optional[str]:
        """Arranger of the track, else of the disc."""
        ...

    @property
    def message(self) -> Optional[str]:
        """Message belonging to the track."""
        ...

    @property
    def isrc(self) -> Optional[str]:
        """International Standard Recording Code."""
        ...

    @property
    def album(self) -> Optional[str]:
        """Title of the disc."""
        ...

    @property
    def album_performer(self) -> Optional[str]:
        """Performer of the disc."""
        ...

    @property
    def catalog(self) -> Optional[str]:
        """Media catalogue number (UPC/EAN) of the disc."""
        ...

    @property
    def genre(self) -> Optional[str]:
        """Genre of the track, else of the disc."""
        ...

    @property
    def date(self) -> Optional[str]:
        """Date as written, usually a year."""
        ...


class Metadata:
    """Metadata about a container entry."""

    @property
    def compression_method(self) -> Optional[str]:
        """Compression method name (e.g., 'deflate', 'lzah')."""
        ...

    @property
    def compression_level(self) -> Optional[str]:
        """Compression level (e.g., '9', 'best')."""
        ...

    @property
    def mode(self) -> Optional[str]:
        """
        Unix file mode string (e.g., '-rwxr-xr-x').

        Edits ignore its setuid, setgid and sticky bits.
        """
        ...

    @property
    def dos_attributes(self) -> Optional[int]:
        """MS-DOS attributes (1 read-only, 2 hidden, 4 system, 32 archive), or None when not stored."""
        ...

    @property
    def type_code(self) -> Optional[str]:
        """Mac file type code (e.g., 'TEXT', 'APPL')."""
        ...

    @property
    def creator_code(self) -> Optional[str]:
        """Mac creator code (e.g., 'MOSS', 'ttxt')."""
        ...

    @property
    def modified(self) -> Optional[int]:
        """Modification time in seconds since 1970-01-01 00:00:00."""
        ...

    @property
    def modified_is_local(self) -> bool:
        """True when `modified` is zone-less wall-clock time, not UTC."""
        ...

    @property
    def created(self) -> Optional[int]:
        """Creation time in seconds since 1970-01-01 00:00:00."""
        ...

    @property
    def created_is_local(self) -> bool:
        """True when `created` is zone-less wall-clock time, not UTC."""
        ...

    @property
    def finder_flags(self) -> Optional[int]:
        """
        Mac Finder flags, or None when none is set or stored.

        Edits take None as "keep", so pass 0 to clear them.
        """
        ...

    @property
    def extended_attributes(self) -> List[ExtendedAttribute]:
        """Extended attributes (BFS), sorted by name; empty when there are none."""
        ...

    @property
    def audio(self) -> Optional[AudioTags]:
        """Text of an audio track of a CD image, or None."""
        ...

    def is_empty(self) -> bool:
        """Check if any metadata is present."""
        ...

class Entry:
    """
    An entry from a container.

    Implements the IO reader interface (read, seek, tell) like BytesIO,
    so it can be used directly with functions expecting file-like objects.
    """

    # IO Reader Interface
    def read(self, size: Optional[int] = None) -> bytes:
        """
        Read bytes from the entry.

        Args:
            size: Maximum number of bytes to read. If None, reads all remaining.

        Returns:
            Bytes read from the current position.
        """
        ...

    def seek(self, offset: int, whence: int = 0) -> int:
        """
        Seek to a position in the entry.

        Args:
            offset: The offset to seek to.
            whence: 0 = from start, 1 = from current, 2 = from end.

        Returns:
            The new absolute position.
        """
        ...

    def tell(self) -> int:
        """Return the current position in the entry."""
        ...

    def readable(self) -> bool:
        """Return whether the entry is readable."""
        ...

    def writable(self) -> bool:
        """Return whether the entry is writable."""
        ...

    def seekable(self) -> bool:
        """Return whether the entry is seekable."""
        ...

    # Entry Properties
    @property
    def path(self) -> str:
        """Full path including container prefix."""
        ...

    @property
    def container_path(self) -> str:
        """Path to the container that owns this entry."""
        ...

    @property
    def relative_path(self) -> str:
        """Path relative to the container."""
        ...

    @property
    def name(self) -> str:
        """File name (last path component)."""
        ...

    @property
    def extension(self) -> Optional[str]:
        """File extension (without dot), if any."""
        ...

    @property
    def size(self) -> int:
        """File size in bytes."""
        ...

    @property
    def metadata(self) -> Optional[Metadata]:
        """Entry metadata (compression, Mac type/creator codes, etc.)."""
        ...

    def __len__(self) -> int:
        """Return the size of the entry."""
        ...

    # Context Manager Interface
    def __enter__(self) -> Entry:
        """Enter context manager."""
        ...

    def __exit__(
        self,
        exc_type: Optional[type[BaseException]],
        exc_val: Optional[BaseException],
        exc_tb: Optional[TracebackType],
    ) -> bool:
        """Exit context manager."""
        ...

    def close(self) -> None:
        """Close the entry and release resources."""
        ...

class ArchiveIterator:
    """Iterator over archive entries."""

    def __iter__(self) -> Iterator[Entry]: ...
    def __next__(self) -> Entry: ...

class EditError(RuntimeError):
    """A structured Rust Error::Edit. Other root errors can raise OSError or ValueError."""
    kind: str
    path: str
    containers: List[str]

class EditLimits:
    def __init__(self, *, max_input_bytes: int = ..., max_retained_bytes: int = ...,
                 max_members: int = ..., max_name_bytes: int = ..., max_output_bytes: int = ...) -> None: ...
    @property
    def max_input_bytes(self) -> int: ...
    @property
    def max_retained_bytes(self) -> int: ...
    @property
    def max_members(self) -> int: ...
    @property
    def max_name_bytes(self) -> int: ...
    @property
    def max_output_bytes(self) -> int: ...

class EditContainer:
    """A view of one archive in a transaction. Paths are relative to it."""

    def container(self, path: str) -> EditContainer:
        """Open a child archive in the same transaction."""
        ...

    def read(self, path: str) -> bytes:
        """Read a whole member, including staged edits."""
        ...

    def add(
        self,
        path: str,
        data: bytes,
        *,
        modified: Optional[int] = None,
        modified_is_local: bool = False,
        created: Optional[int] = None,
        created_is_local: bool = False,
        mode: Union[int, str, None] = None,
        dos_attributes: Optional[int] = None,
        type_code: Union[str, bytes, None] = None,
        creator_code: Union[str, bytes, None] = None,
        finder_flags: Optional[int] = None,
    ) -> None:
        """
        Stage a new file.

        The keywords take what the Metadata properties of the same name return.
        Mac fields go to an AppleDouble file where the format has no place for
        them. Add a resource fork as '<path>/..namedfork/rsrc'.

        Raises:
            EditError: Kind 'unsupported_metadata' if the archive cannot store
                an attribute.
            ValueError: If a value is malformed or out of range, or a time is
                marked local but not given.
            TypeError: If a value has the wrong type or a keyword is unknown.

        Nothing is staged when an error is raised.
        """
        ...

    def add_directory(self, path: str) -> None:
        """
        Stage a new empty folder in a ZIP, TAR, cpio, xar, LHA, ARJ, RAR, 7z,
        ARC (of ARC 6, ARC 7 or Spark), StuffIt, StuffIt X, CompactPro, DiskDoubler,
        FAT, ADF, HFS or HFS Plus archive.

        The path has no final slash. Files can be added below the folder in the
        same transaction. Missing parents stay implied, except that
        ARC, StuffIt, StuffIt X, CompactPro, DiskDoubler, xar, FAT, ADF, HFS and
        HFS Plus store them.

        Raises:
            EditError: Kind 'already_exists' if there is a file or a folder of
                this name, also one that only its remaining members imply. Kind
                'unsupported_member' for other formats.

        Nothing is staged when an error is raised.
        """
        ...

    def replace(
        self,
        path: str,
        data: bytes,
        *,
        modified: Optional[int] = None,
        modified_is_local: bool = False,
        created: Optional[int] = None,
        created_is_local: bool = False,
        mode: Union[int, str, None] = None,
        dos_attributes: Optional[int] = None,
        type_code: Union[str, bytes, None] = None,
        creator_code: Union[str, bytes, None] = None,
        finder_flags: Optional[int] = None,
    ) -> None:
        """
        Stage replacement of an existing file.

        Attributes not given or None are kept. Raises like add().
        """
        ...

    def set_attributes(
        self,
        path: str,
        *,
        modified: Optional[int] = None,
        modified_is_local: bool = False,
        created: Optional[int] = None,
        created_is_local: bool = False,
        mode: Union[int, str, None] = None,
        dos_attributes: Optional[int] = None,
        type_code: Union[str, bytes, None] = None,
        creator_code: Union[str, bytes, None] = None,
        finder_flags: Optional[int] = None,
    ) -> None:
        """
        Stage new attributes for a file.

        Attributes not given or None are kept; finder_flags=0 and
        dos_attributes=0 clear them. Raises like add().
        """
        ...

    def delete(self, path: str) -> None:
        """
        Stage deletion of an existing file, or of an empty folder.

        Folders can be deleted from the formats of add_directory() if they have
        a record of their own. Files deleted earlier in the transaction count as gone.

        Raises:
            EditError: Kind 'conflict' if the folder is not empty, or if an
                AppleDouble file ('._name') describes it.
        """
        ...

class EditTransaction(EditContainer):
    """A root archive and its staged edits. Created by Loader.edit()."""

    def commit_bytes(self) -> bytes:
        """
        Consume the transaction and return the complete archive.

        A failure while encoding also consumes the transaction and its views.

        Raises:
            ValueError: If the source is a directory. The transaction stays usable.
            EditError: If the edits cannot be encoded or exceed a limit.
            RuntimeError: If the transaction was already consumed.
        """
        ...

    def commit(self) -> None:
        """Atomically publish to the source path (Linux only)."""
        ...

class Loader:
    """
    Loader for container archives.

    Create a Loader with a path or bytes, optionally configure filters,
    then iterate to stream entries.

    Example:
        >>> for entry in unretro.Loader(path="archive.lha"):
        ...     print(f"{entry.name}: {entry.size} bytes")
        ...     data = entry.read()
    """

    def __init__(
        self,
        *,
        path: Optional[str] = None,
        data: Optional[bytes] = None,
        name: Optional[str] = None,
    ) -> None:
        """
        Create a new Loader.

        Args:
            path: Path to the archive file or virtual path.
            data: Raw archive data as bytes.
            name: Name/filename when loading from bytes (required with data).
        """
        ...

    def edit(self, limits: Optional[EditLimits] = None) -> EditTransaction:
        """
        Start a transaction covering the root and its nested archives.

        Raises:
            ValueError: For a filtered loader (including a virtual path into
                an archive) or an unsupported format.
            OSError: If the source cannot be read.
            EditError: If the archive cannot be opened for editing.
        """
        ...

    def with_max_depth(self, depth: int) -> Loader:
        """
        Set maximum recursion depth for nested containers.

        Args:
            depth: Maximum depth (default 32).

        Returns:
            A new Loader with the updated setting.
        """
        ...

    def with_numeric_identifiers(self, numeric: bool = True) -> Loader:
        """
        Name resources by numeric ID (`TYPE/#id`) instead of by resource name.

        Args:
            numeric: Whether to use numeric identifiers (default True).

        Returns:
            A new Loader with the updated setting.
        """
        ...

    def filter_path(self, prefix: str) -> Loader:
        """
        Filter entries by path prefix.

        Args:
            prefix: Path prefix to match.

        Returns:
            A new Loader with the filter applied.
        """
        ...

    def filter_extension(self, extensions: List[str]) -> Loader:
        """
        Filter entries by file extension(s).

        Args:
            extensions: List of extensions to match (without dots).

        Returns:
            A new Loader with the filter applied.
        """
        ...

    def __iter__(self) -> ArchiveIterator:
        """
        Iterate over entries in the archive.

        Raises:
            RuntimeError: While iterating, if the root cannot be opened, is not
                a supported container, or fails during traversal.
        """
        ...

def detect_format(path: str) -> Optional[ContainerFormat]:
    """
    Detect the container format of a readable file path.

    Args:
        path: Path to the file to detect.

    Returns:
        The detected ContainerFormat, or None if unknown/not readable.
    """
    ...

class WalkResult(NamedTuple):
    """
    A walk result: the tuple (dirpath, dirnames, filenames), as os.walk() yields.
    """

    dirpath: str
    """The path of the folder or container."""

    dirnames: List[str]
    """Names of its folders and nested containers."""

    filenames: List[str]
    """Names of its files."""

class WalkIterator:
    """Iterator for walk() results."""

    def __iter__(self) -> Iterator[WalkResult]: ...
    def __next__(self) -> WalkResult: ...

def open(path: str, *, max_depth: int = 32) -> Entry:
    """
    Open a file within an archive for reading.

    Similar to Python's built-in open(), but works with virtual paths
    that can traverse into archives.

    Args:
        path: Virtual path to the file (e.g., "archive.zip/folder/file.txt").
        max_depth: Maximum recursion depth for nested containers (default 32).

    Returns:
        An Entry object that can be read like a file.

    Raises:
        FileNotFoundError: If the path doesn't exist or contains no files.
        OSError: If the root file exists but cannot be read.
        RuntimeError: If the root file is not a supported container or is corrupt.

    Example:
        >>> with unretro.open("archive.zip/readme.txt") as f:
        ...     content = f.read()
    """
    ...

def walk(
    path: str,
    *,
    max_depth: int = 32,
    topdown: bool = True,
) -> WalkIterator:
    """
    Walk through an archive tree like os.walk().

    Yields (dirpath, dirnames, filenames) for every folder. Archives, disk
    images and other containers are folders too. `dirpath + "/" + name` is the
    full path of a name, which open() and walk() accept.

    When topdown is True, dirnames may be modified in place: walk() only
    descends into the names left in it, in that order.

    A path inside the archive that does not exist, or is a file, yields
    nothing. Unlike os.walk(), a root that is missing or cannot be read raises
    RuntimeError. A nested container that is not opened, because it is damaged
    or below max_depth, is named in dirnames but gets no tuple.

    A file with a resource fork is listed as a file only. Walk the path of the
    file itself to see its resources.

    The whole archive is read when the first result is asked for.

    Args:
        path: Path to the archive or directory to walk.
        max_depth: Maximum recursion depth for nested containers (default 32).
        topdown: If True (default), walk top-down; if False, bottom-up.

    Yields:
        WalkResult tuples of (dirpath, dirnames, filenames).

    Example:
        >>> for dirpath, dirnames, filenames in unretro.walk("archive.zip"):
        ...     for name in filenames:
        ...         print(f"{dirpath}/{name}")
    """
    ...

def listdir(path: str) -> List[str]:
    """
    List the names in a folder or container, like os.listdir().

    Folders and nested containers come first, then files. Only direct contents
    are listed, and joining a name to the path gives a path that open(), walk()
    and listdir() accept.

    Args:
        path: Path to an archive, or to a folder or container inside it.

    Returns:
        List of names.

    Raises:
        FileNotFoundError: The path does not exist.
        NotADirectoryError: The path is a file inside the archive.
        OSError: The root exists but cannot be read.
        RuntimeError: The archive or container is unsupported or damaged.

    Example:
        >>> unretro.listdir("archive.zip")
        ['folder', 'data.bin', 'readme.txt']
    """
    ...

__version__: str
