# unretro (Python bindings)

Python bindings for the `unretro` Rust library.

The package provides forward-only traversal over retro container formats with a Pythonic API (`Loader`, `open`, `walk`, `listdir`) and transactional [editing of existing archives](#editing-archives), backed by the Rust implementation.

Related docs:

- [Root README](../../README.md)
- [Architecture](../../docs/ARCHITECTURE.md)
- [Usage Guide](../../docs/USAGE.md)
- [Contributing](../../CONTRIBUTING.md)

## Installation

```bash
pip install unretro
```

## Supported Interfaces

The package exports:

- `Loader`
- `Entry`
- `ContainerFormat`
- `Metadata`
- `ArchiveIterator`
- `WalkResult`
- `WalkIterator`
- `EditTransaction` (returned by `Loader.edit(limits=None)`)
- `EditContainer`
- `EditLimits`
- `EditError`
- `open(path, *, max_depth=32)`
- `walk(path, *, max_depth=32, topdown=True)`
- `listdir(path)`
- `detect_format(path)`
- `__version__`

## Quick Examples

### Iterate files in a container

```python
import unretro

for entry in unretro.Loader(path="archive.lha"):
    print(f"{entry.path}: {entry.size} bytes")
    data = entry.read()
```

### Read from bytes

```python
import unretro

loader = unretro.Loader(data=b"...", name="archive.zip")
for entry in loader:
    print(entry.name)
```

### Use file-like `Entry`

```python
import json
import unretro

for entry in unretro.Loader(path="config.zip"):
    if entry.extension == "json":
        obj = json.load(entry)
        print(obj)
```

### Filter traversal

```python
import unretro

loader = unretro.Loader(path="disk.img")
loader = loader.filter_extension(["mod", "xm"])
loader = loader.filter_path("disk.img/music")

for entry in loader:
    print(entry.path)
```

### `open`, `walk`, and `listdir`

```python
import unretro

with unretro.open("archive.zip/readme.txt") as f:
    print(f.read())

for dirpath, dirnames, filenames in unretro.walk("archive.zip"):
    print(dirpath, dirnames, filenames)

print(unretro.listdir("archive.zip"))
```

`walk` follows `os.walk`: it yields a `(dirpath, dirnames, filenames)` tuple for every
folder, and `os.path.join(dirpath, name)` is a path that `open` and `walk` accept.
Containers such as nested archives and disk images are folders. With `topdown=True`,
changing `dirnames` in place selects and orders the folders to descend into.

It differs from `os.walk` in these points:

- A root that is missing or cannot be read raises `RuntimeError`.
- Empty folders are known only for ZIP, TAR, cpio, xar, LHA/LZH, ARJ, RAR, 7z, StuffIt,
  StuffIt X, CompactPro, DiskDoubler, Installer VISE, ARC and FAT. Other formats and directories on disk show the folders that hold something.
- A nested container that is not opened (damaged, or below `max_depth`) is in `dirnames`
  but gets no tuple.
- A file with a resource fork is in `filenames` only; walk the file's own path to see its
  resources.
- The whole archive is read when the first result is asked for.

`listdir` follows `os.listdir`: it returns the names directly in a folder or container,
folders first. It raises `FileNotFoundError` for a missing path and `NotADirectoryError`
for a file inside the archive. It does not open the containers it lists, so the volumes of
a multi-part set and the track files of a cue sheet, which `walk` shows as one container,
are all listed.

`Loader` iteration yields files only. A nested container that could not be opened, or of
which nothing could be read, is yielded as the file it is, besides the warning.

## Loader Construction Rules

`Loader(...)` accepts exactly one source:

- `Loader(path="...")`, or
- `Loader(data=b"...", name="archive.zip")`

Invalid combinations raise `ValueError`:

- neither `path` nor `data`
- both `path` and `data`
- `data` without `name`

## Behavior Notes

- Traversal is forward-only and optimized for streaming.
- `open(path)` returns the first matching leaf entry in traversal scope.
- `Entry` supports file-like methods: `read`, `seek`, `tell`, `readable`, `seekable`.
- `Loader` iteration and `walk` raise `RuntimeError` when the root cannot be opened, is not a supported container, or fails during traversal.
- `open` raises `FileNotFoundError` when the root path or the entry does not exist, `OSError` when the root exists but cannot be read, and `RuntimeError` when the root is unsupported or corrupt.
- `Loader` iteration, `walk` and `listdir` emit `UserWarning` for recoverable traversal issues, including skipped damaged or unsupported files. `Loader` and `walk` deliver the completion warning on the thread that exhausts the iterator. `listdir` warns before returning its list. A caller using `warnings.simplefilter("error", UserWarning)` receives an exception at that point. Stopping an iterator early skips the completion warning.

## ContainerFormat and Metadata

- `detect_format(path)` returns `ContainerFormat` or `None`.
- `ContainerFormat.name` provides a human-readable name.
- `ContainerFormat.is_multi_file` indicates whether format contains multiple files.
- `ContainerFormat.Zstd` covers `.zst`, `.tar.zst` and `.tzst`. `walk` streams large TAR and
  cpio payloads. For `a.tar.zst`, use `tx.container("a.tar")` to edit the TAR. Replacement
  preserves frame count and checksum settings. Dictionaries, windows over 128 MiB
  and edits to files containing skippable frames are unsupported.
- `ContainerFormat.Bzip2` covers `.bz2` files (and `.tar.bz2`/`.tbz2`, whose payload
  opens as TAR); bzip2 entries in ZIP archives and bzip2 blocks in UDIF disk images are
  read as well.
- `ContainerFormat.Xz` covers `.xz` files (and `.tar.xz`/`.txz`, whose payload opens as
  TAR) and legacy `.lzma` files (and `.tar.lzma`/`.tlz`), decoded natively; LZMA and XZ
  entries in ZIP archives and LZMA blocks in UDIF disk images are read as well,
  including XZ data with Delta and BCJ filters.
- Besides `max_depth`, nested containers are opened only within a cumulative size budget
  per input (64 times its size, at least 8 GiB); see "Max recursion depth" in the usage
  guide.
- `ContainerFormat.Apm` covers disk images with an Apple Partition Map: every partition
  is one entry (named after the map, or `p<n>.img`) and is opened by its content, so
  the files of an HFS or BFS volume sit under its partition entry; see the Apple
  Partition Map section of the usage guide.
- `ContainerFormat.Hfs` covers HFS, MFS, HFS Plus and HFSX volumes (bare, DiskCopy 4.2, DART,
  UDIF/NDIF, raw CD sector dumps, HFS wrappers). HFS Plus hard links
  resolve to their content; the journal is not replayed. Files using transparent
  compression (decmpfs: zlib, LZVN, LZFSE) are unpacked; see the HFS Plus section of the
  usage guide.
- Toast images (`.toast`) are sector dumps without a format of their own and open as
  what they hold: `Apm`, `Hfs`, `Iso9660` or `Udf`, from cooked 2048-byte sectors, raw
  2352-byte sectors or CD-ROM XA sectors of 2056 or 2336 bytes. A hybrid disc (a
  Macintosh volume and an ISO 9660 volume in one image) opens as `Apm` or `Hfs` and
  lists its ISO 9660 volume as one more partition, `iso9660.img`. See the Toast Images section of
  the usage guide.
- `ContainerFormat.Iso9660` covers ISO 9660 CD-ROM images (Joliet / Rock Ridge names, raw
  2352-byte sector dumps), High Sierra volumes and multi-session images (the last session
  is presented). El Torito boot images are listed under `..eltorito/<n>.img`; see the
  ISO 9660 section of the usage guide.
- `ContainerFormat.Udf` covers UDF disc images (revisions 1.02 to 2.60; physical, VAT,
  sparable and metadata partitions). A bridge disc with a usable ISO 9660 volume keeps
  opening as `Iso9660`, unless its UDF volume is a writable one (packet-written discs). Named streams and extended attributes are not read; see the UDF
  section of the usage guide.
- `ContainerFormat.Rar` covers RAR archives, decoded natively (written from the
  specifications in [docs/rar/](../../docs/rar/README.md)): the RAR 1.3/1.4 container,
  RAR 1.50 to 4.x and RAR 5/7, solid archives, self-extracting archives and multi-volume
  sets joined through their first volume. Encrypted files are left out and reported;
  see the RAR section of the usage guide.
- `ContainerFormat.Arj` covers ARJ archives (methods 0-4, decoded natively), also in DOS
  and Windows self-extractors. Garbled
  (password-protected) files are left out and reported; multi-volume sets are joined
  through their first volume when the later volumes sit next to it; see the ARJ
  section of the usage guide.
- `ContainerFormat.FreeArc` covers FreeArc archives and self-extractors, with all
  built-in methods. Encrypted files and those packed by external programs are left out
  and reported;
  see the FreeArc section of the usage guide.
- `ContainerFormat.SevenZip` covers 7z archives, their volumes (`name.7z.001`, ...) and
  self-extractors. Encrypted files and those of unsupported methods are left out and
  reported. Unencrypted archives of one volume can be edited; see the 7z sections of the
  usage guide.
- `ContainerFormat.Cab` covers Microsoft cabinets (stored, MSZIP, Quantum, LZX), cabinet
  sets and cabinets inside self-extractors.
- `ContainerFormat.InstallShieldZ`, `InstallShieldCab` and `InstallShieldExe` cover the
  compressed libraries of InstallShield 1 to 3, cabinets of version 5 and later, and
  self-extracting installers. See the InstallShield section of the usage guide.
- `ContainerFormat.Nsis`, `InnoSetup`, `Wise`, `Msi`, `InstallerVise` and `AppleTome` cover
  other installers, which are read without running them. `ContainerFormat.MsCompress` covers
  single files packed by Microsoft COMPRESS (`SETUP.EX_`). See their sections of the usage
  guide.
- `ContainerFormat.Cpio` covers cpio archives (old binary, `odc`, `newc` and `crc`), and
  `.cpgz` files through the gzip layer. `ContainerFormat.Xar` covers xar archives,
  including installer packages (`.pkg`), with resource forks and Finder info, and
  `ContainerFormat.Pbzx` the pbzx payloads of newer packages. See the cpio and xar sections
  of the usage guide.
- `ContainerFormat.CompactPro` covers CompactPro (`.cpt`) archives, both fork encodings
  (run-length, and run-length with LZH). Each file's CRC-32 is verified; files that
  fail it and encrypted files are left out. Segmented archives (`Name.cpt.#1`, `Name.cpt.#2`, ...) are read through
  their last segment, with the earlier ones found beside it; see the CompactPro section
  of the usage guide.
- `ContainerFormat.StuffItX` covers StuffIt X (`.sitx`) archives, also in self-extracting
  Windows programs and with recovery data. Files that fail their CRC-32, are encrypted, or use
  a method that is not supported are left out with a warning. Archives that are neither
  self-extracting nor encrypted can be edited; see the StuffIt X sections of the usage guide.
- `ContainerFormat.Arc` covers SEA ARC, PKARC, NoGate PAK and RISC OS Spark archives,
  `ContainerFormat.Zoo` ZOO archives, both with every compression method and also behind DOS
  programs. A few methods and versions were only tested on synthetic data. Files that fail their checksum, such as encrypted ones, are left out with a
  warning. See the ARC and ZOO sections of the usage guide.
- `ContainerFormat.PackIt` covers PackIt (`.pit`) archives, which can also be edited,
  `ContainerFormat.DiskDoubler` the compressed files, archives and split files of DiskDoubler
  and AutoDoubler (`.dd`), of which all but split and self-expanding files can be edited.
  See their sections of the usage guide.
- `ContainerFormat.Adf` covers Amiga floppy and hard disk volumes (OFS and FFS, including
  the international, directory-cache and long-name variants, blocks of 512 to 32,768
  bytes; `.adz`, `.adf.gz` and `.hdz` through the gzip layer). Hard links to files are
  listed on hard disk volumes only; see the ADF section of the usage guide.
- `ContainerFormat.Rdb` covers Amiga hard disk images with a Rigid Disk Block (`.hdf`):
  every partition is one entry (named after its drive, or `p<n>.img`) and is opened by its
  content; embedded file systems follow as `FileSystem-<type>`. Read-only; see the RDB
  section of the usage guide.
- `ContainerFormat.Dms` covers DMS (`.dms`) and FMS (`.fms`) archives, decoded natively
  (written from the specification in [docs/dms/](../../docs/dms/README.md)): the floppy
  disk as `<name>.adf`, which opens as its file system, texts, and archived files.
  Encrypted disks are left out, and missing or damaged cylinders reported, with a
  warning; see the DMS section of the usage guide.
- `ContainerFormat.StuffIt` covers classic and StuffIt 5 archives, decoded natively
  (written from the specification in [docs/stuffit/](../../docs/stuffit/README.md)).
  Files with an unreadable data fork (encrypted, corrupt, unsupported method) are left
  out with a warning; see the StuffIt section of the usage guide.
- `ContainerFormat.Lha` covers LHA/LZH archives (header levels 0-3; methods `-lh0-`,
  `-lh1-`, `-lh4-` to `-lh7-`, `-lz4-`, `-lzs-`, `-lz5-`) and self-extracting DOS,
  Windows and Amiga programs, also cut into `NAME.1`, `NAME.2`, ..., decoded natively (written from the specification in [docs/lha/](../../docs/lha/README.md)). Entries that are
  corrupt or use an unsupported method are left out with a warning; see the LHA
  section of the usage guide.
- `ContainerFormat.Compress` covers Unix `compress` (`.Z`) files, decoded natively: one
  payload named after the file without its extension; `.tar.Z` and `.taz` payloads open
  as TAR, also when cut into `NAME.Z.1`, `NAME.Z.2`, ... The format has no checksum; see the Unix compress section of the usage guide.
- `ContainerFormat.CueBin` covers CUE/BIN CD images: a `.cue` sheet lists its tracks as
  `trackNN.img` (data, cooked to 2048-byte sectors) and `trackNN.wav` or
  `trackNN - Title.wav` (audio). `Metadata.audio` is an `AudioTags` with the title,
  performer, album, ISRC and other text of an audio track, or `None`. Track files are looked up next to the sheet, so
  a sheet passed as `data=` lists nothing and reports its tracks; `WAVE`, `MP3` and
  `AIFF` track files are not read. See the CUE/BIN section of the usage guide.
- `ContainerFormat.Nrg` covers Nero NRG disc images (both footer versions, disc-at-once
  and track-at-once, multi-session): the same `trackNN.img` and `trackNN.wav` entries as
  a CUE/BIN image of the disc, from one file, so `data=` works too. An image is
  recognised by the footer and chunk chain at its end under any name, before the file
  system its first track starts with. See the Nero NRG section of the usage guide.
- `ContainerFormat.NextDisklabel` covers NeXT disk labels (`NeXT`, `dlV2`, `dlV3`) on
  NeXTSTEP, OPENSTEP and Rhapsody media; each partition is an entry (`p0.img`, or the
  label's name for a single partition) that opens as the file system it holds.
- `ContainerFormat.Ufs` covers UFS1 volumes in both byte orders and both the 4.3BSD and
  4.4BSD layouts, bare or inside a NeXT disk label. `Metadata.mode` carries the
  permission bits and `Metadata.modified` the modification time; owners are not
  exposed, symbolic links and device
  nodes are not listed, and UFS2 is not read. See the UFS section of the usage guide.
- `ContainerFormat.Bfs` covers Be File System volumes of BeOS (Intel and PowerPC) and
  Haiku, bare or inside an MBR partition. `Metadata.mode` carries the permission bits;
  `Metadata.extended_attributes` lists a file's BeOS attributes, each with `name`,
  `type_code` (an integer) and `value` (bytes in the byte order of the volume); for other
  formats it is empty. Symbolic links are not listed. See the BeOS
  section of the usage guide.
- `ContainerFormat.LisaFs` covers Apple Lisa file system volumes in DiskCopy 4.2 images
  with tag data, DART images and raw 532-byte-block ProFile dumps (with or without a BLU
  header). Images without tag data are not Lisa volumes; a Macintosh disk in a `.dc42`
  file opens as `Hfs`. Entries carry the modification date only (no file labels); see
  the Apple Lisa section of the usage guide.
- `ContainerFormat.Wad2` covers Quake `WAD2` and Half-Life `WAD3` files, `Grp` the group
  files of Build engine games and `Hog` those of Descent 1 to 3 (also `.mn3`). They are
  read-only; see the Game Archives section of the usage guide.
- `Entry.metadata` exposes optional structured metadata when available.
- `Metadata.modified` is the modification time in seconds since 1970-01-01 00:00:00, or
  `None`. `Metadata.modified_is_local` is `True` when the container stores zone-less
  wall-clock time (ZIP, LHA, ARJ, FAT, HFS, MFS, StuffIt and others) instead of UTC;
  build such a value with `datetime.fromtimestamp(m.modified, timezone.utc)` and read
  it as a naive local time. The "Modification Times" table of the usage guide lists the
  source per format. `Metadata.created` and `Metadata.created_is_local` are the same for
  the creation time, and `Metadata.finder_flags` holds the Mac Finder flags.
- A partitioned disk inside a `.dmg`, NDIF or DiskCopy 4.2 file is listed by partition
  like a raw one; `detect_format` reports the file as `Hfs`.
- Classic Mac resources are yielded as `<owner>/..namedfork/rsrc/<TYPE>/<name or #id>`
  (`with_numeric_identifiers()` forces `#id`). AppleDouble sidecars in plain directories
  are paired like in archives; standalone AppleDouble files and bare resource-fork files
  root their resources at `<file>/..namedfork/rsrc`. See
  [docs/USAGE.md](../../docs/USAGE.md#classic-mac-resource-forks).

## Local Development

From this directory (`crates/unretro-python`):

```bash
python3 -m venv .venv
source .venv/bin/activate
pip install maturin pytest pytest-timeout
maturin develop --release
pytest tests/ -v
```

Project metadata and test defaults are defined in `pyproject.toml`.

## Troubleshooting

- If `maturin develop` fails, confirm Rust toolchain and Python headers are available.
- If imports fail after rebuilding, re-activate the virtual environment and reinstall with `maturin develop`.
- If traversal returns unexpected scope, verify whether `path` is treated as a virtual path into nested containers.

## Editing archives

Open a transaction with `Loader.edit()`. Each `container()` call opens one nested archive. Each path is relative to its archive and can include directories. Root and nested views share the staged changes. Where an archive format has folders, `add` creates the missing ones in the path. In ZIP, TAR, cpio, xar, LHA, ARJ, RAR, 7z, ARC (of ARC 6, ARC 7 and Spark), StuffIt, StuffIt X, CompactPro, DiskDoubler archives, FAT, ADF, HFS and HFS Plus, `add_directory(path)` adds an empty folder and `delete(path)` also removes an empty one. For a TAR split across concatenated BZIP2, Zstandard or XZ streams, open the TAR once with `container("name.tar")`. The transaction preserves the stream count when it rebuilds the wrapper.

```python
tx = unretro.Loader(path="release.zip").edit()
assets = tx.container("data/assets.tar")
readme = assets.read("docs/readme.txt")
assets.replace("docs/readme.txt", readme + b"\nRelease 2\n")
assets.delete("docs/draft.txt")
tx.add("manifest.txt", b"release=2\n")
updated_zip = tx.commit_bytes()
```

`Loader.edit()` raises `ValueError` for a filtered loader, including a virtual path into an archive such as `release.zip/assets.tar`. Open the root file and use `container()` instead. The `data` argument of `add` and `replace` must be `bytes`.

`add` and `replace` also take the keywords `modified`, `modified_is_local`, `created`, `created_is_local`, `mode`, `dos_attributes`, `type_code`, `creator_code` and `finder_flags`. `set_attributes(path, ...)` changes them without touching the data. They accept what the `entry.metadata` properties of the same name return; `mode` can also be an integer up to `0o777`, and the codes 4 bytes. The setuid, setgid and sticky bits of a mode string are ignored. `None` or an omitted keyword keeps the stored value. `entry.metadata.finder_flags` is `None` when no flag is set, so pass 0 to clear the flags. Add a resource fork as `<file>/..namedfork/rsrc`, after the file itself. An empty fork is refused in formats that keep forks in AppleDouble files; use `delete`.

```python
tx.add("App", data, type_code="APPL", creator_code="ttxt",
       modified=1_000_000_000, modified_is_local=True)
tx.add("App/..namedfork/rsrc", fork)
```

Each format stores the fields it has. Mac fields go to an AppleDouble file elsewhere. Other attributes raise `EditError` with kind `unsupported_metadata`, as does a time of the wrong kind (local or UTC). A malformed or out-of-range value raises `ValueError`, and a wrong type or an unknown keyword `TypeError`. Nothing is staged when an error is raised. [What each format stores](../../docs/USAGE.md#dates-permissions-dos-attributes-and-mac-metadata)

To convert a time to the kind a format needs, add or subtract the zone's offset from UTC and set the flag to match:

```python
offset = 2 * 3600  # UTC+2
tx.set_attributes("App", modified=utc + offset, modified_is_local=True)
tx.set_attributes("App", modified=local - offset, modified_is_local=False)
```

`commit_bytes()` consumes the transaction and returns the entire updated archive. A failure while encoding, such as an exceeded output limit, consumes it too. A directory source raises `ValueError` before the transaction is consumed, so `commit()` can still publish it. For a filesystem source on Linux, `commit()` publishes all staged edits atomically. A failure before publication leaves the transaction and its nested views available for retry. If the directory exchange succeeds but the subsequent sync fails, `commit()` raises `EditError` with kind `published_durability_unknown`. The new directory is visible and the transaction is consumed. Using a consumed transaction or one of its views raises `RuntimeError`. The available operations depend on the archive or filesystem format. [Writable profiles and limits](../../docs/USAGE.md#editing-archives)

Supply `EditLimits` to set transaction-wide limits. Omitted fields use the Rust defaults. Each limit accepts a nonnegative integer, including zero. Failures reported by the Rust core as `Error::Edit` raise Python `EditError` with a stable snake-case `kind`, the `path` of the affected member or source, and a `containers` list ordered from the root to the innermost archive. `EditError` inherits from `RuntimeError`. The `kind` values are `already_exists`, `not_found`, `conflict`, `ambiguous`, `invalid_path`, `unsupported_member`, `unsupported_publication`, `unsupported_metadata`, `source_changed`, `resource_limit`, `invalid_archive`, `io` and `published_durability_unknown`. The `EditLimits` fields are `max_input_bytes`, `max_retained_bytes`, `max_members`, `max_name_bytes` and `max_output_bytes`. Other Rust errors keep their existing Python exception types. For example, a missing root path raises `OSError`, and opening an unsupported root format raises `ValueError`.

```python
limits = unretro.EditLimits(max_members=5_000, max_output_bytes=64 * 1024**2)
try:
    tx = unretro.Loader(path="release.zip").edit(limits=limits)
    tx.container("assets.tar").delete("maps/old.bsp")
    data = tx.commit_bytes()
except unretro.EditError as error:
    print(error.kind, error.path, error.containers)
    raise
```
