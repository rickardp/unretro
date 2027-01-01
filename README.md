# unretro

Traverse and edit retro containers, disk images and game data files.

`unretro` is a Rust library and CLI for traversing classic archives, disk images, and game data files with a single visitor-based API.

Rust and Python transactions also edit existing archives:

- Add, replace and delete files across nested archives in one commit, where the format allows it.
- Set dates, permissions, DOS attributes, Mac type, creator and Finder flags, and add resource forks, stored as each format does. Formats without Mac fields get an AppleDouble file.
- Replacements retain the original compression method on supported entries.
- Linux publishes a changed file or flat directory atomically; elsewhere, `commit_bytes()` returns the edited file.

Rust and Python can edit 7z archives, and replace a Zstandard payload or edit the archive inside it.
The CLI only lists and extracts. See [writable formats and limits](docs/USAGE.md#editing-archives).

## Documentation Map

- [Architecture](docs/ARCHITECTURE.md)
- [Usage Guide (Rust, CLI, Python)](docs/USAGE.md)
- [Contributing](CONTRIBUTING.md)
- [Python bindings README](crates/unretro-python/README.md)
- [Agent instructions (canonical)](AGENTS.md)

## Quick Start

### Rust library

```rust,no_run
use unretro::{EntryType, Loader, VisitAction};

# fn main() -> Result<(), unretro::Error> {
let report = Loader::from_path("archive.sit.hqx").visit_with_report(EntryType::Leaves, |entry| {
    println!("{} ({} bytes)", entry.path, entry.data.len());
    Ok(VisitAction::Continue)
})?;

if report.has_recoverable_diagnostics() {
    eprintln!("Traversal completed with recoverable issues");
}
# Ok(())
# }
```

### CLI

```bash
# List contents (tree format)
unretro tvf archive.sit.hqx

# List as TSV or JSON
unretro --list=tsv -f archive.sit.hqx
unretro --list=json -f archive.sit.hqx

# Extract to current directory
unretro xvf archive.sit.hqx

# Extract to a target directory
unretro xvf archive.sit.hqx -C /tmp/output
```

### Python

```python
import unretro

for entry in unretro.Loader(path="archive.sit.hqx"):
    print(entry.path, entry.size)
```

## Supported Formats and Features

Default features are `std` + `edit` + `full`. `edit` adds [archive editing](docs/USAGE.md#editing-archives)
(`Loader::edit`) and its extra dependencies. For reading only, use `default-features = false`
with `std` and the format features you need.

| Feature | Formats |
|---|---|
| `common` | ZIP, GZIP, BZIP2, [Zstandard](docs/USAGE.md#zstandard-files) (`.zst`, `.tar.zst`, `.tzst`), TAR, cpio, Unix compress (`.Z`) |
| `xz` | XZ, legacy LZMA (`.lzma`) |
| `macintosh` | HFS (incl. MFS, HFS Plus, HFSX), Apple Partition Map, StuffIt, StuffIt X, CompactPro, PackIt, DiskDoubler/AutoDoubler, BinHex, MacBinary, AppleSingle, AppleDouble, Resource Fork, xar (`.xar`, installer `.pkg` with gzip, bzip2 or pbzx payloads), Installer VISE, Apple Installer tomes |
| `amiga` | LHA/LZH (also self-extracting), ADF (OFS/FFS disk images, incl. long filenames), DMS (`.dms`, `.fms`), hard disk images (RDB partition tables, OFS/FFS volumes of any block size; `.hdf`, `.hdz`) |
| `game` | SCUMM (incl. `MONSTER.SOU` speech bundles), iMUSE bundles, Doom WAD, Quake WAD2, Half-Life WAD3, Quake PAK, Build GRP, Descent HOG (Descent 1 to 3, `.mn3`), Wolf3D |
| `dos` | FAT, MBR (with logical drives), GPT, ISO 9660 (Joliet, Rock Ridge, High Sierra, El Torito boot images, multi-session, raw 2352-byte and XA 2056/2336-byte sectors), UDF, RAR, 7z, ARJ (also self-extracting), ARC (also PKARC, PAK, Spark), ZOO, FreeArc, Microsoft CAB, InstallShield (`.Z`, cabinets, self-extractors), NSIS, Inno Setup, Wise and Windows Installer (`.msi`, `.msm`) installers, Microsoft COMPRESS (`SZDD`, `KWAJ`), CUE/BIN CD images, Nero NRG disc images |
| `next` | NeXT disk labels, UFS (UFS1: NeXTSTEP, OPENSTEP, Rhapsody, BSD) |
| `beos` | Be File System (BFS) |
| `lisa` | Apple Lisa file system (DiskCopy 4.2 with tags, DART, raw ProFile dumps) |
| `full` / `all` | `common` + `xz` + `macintosh` + `amiga` + `game` + `dos` + `next` + `beos` + `lisa` |

Feature flags are described in [Cargo.toml](Cargo.toml). ZIP (stored, deflate, bzip2, LZMA
and XZ entries), GZIP, BZIP2, Zstandard, TAR and cpio are decoded natively and are available wherever `common`
is enabled, including `no_std` and `wasm32` builds. XZ files (`.xz`, `.tar.xz`, `.txz`) and
legacy LZMA files (`.lzma`, `.tar.lzma`, `.tlz`) are decoded natively wherever `xz` is
enabled, likewise including `no_std` and `wasm32`. `.xz` data that uses the Delta filter or a
BCJ filter for executables (`xz --x86`, `--arm64`, ...) is decoded too; the BCJ filters were
written from the specification in [docs/xz/](docs/xz/README.md). zlib-, bzip2- and
LZMA-compressed UDIF disk image blocks are decoded natively wherever `macintosh` is enabled.
StuffIt (classic `SIT!` and StuffIt 5; methods 0, 1, 2, 3, 13 and 15, and 14 with `common`)
is likewise decoded natively wherever `macintosh` is enabled, including `no_std` and
`wasm32`. The reader was written from the format specification in
[docs/stuffit/](docs/stuffit/README.md). The `stuffit` feature is a no-op kept for
existing feature lists. ARJ (methods 0-4) is decoded natively wherever `dos` is enabled,
including `no_std` and `wasm32`, and so is FreeArc (every built-in method of
versions 0.24 to 0.67, and self-extractors; not encryption or external programs), from the
specification in [docs/freearc/](docs/freearc/README.md). 7z archives, volumes and
self-extractors (every method of 7-Zip, and Zstandard; not encrypted files) are decoded natively there too, from the specification in
[docs/7z/](docs/7z/README.md); see [docs/USAGE.md](docs/USAGE.md#7z-archives). LHA/LZH (header levels 0-3; methods `-lh0-`, `-lh1-`,
`-lh4-` to `-lh7-`, `-lz4-`, `-lzs-`, `-lz5-`; also self-extracting DOS, Windows and Amiga programs) is decoded natively wherever `amiga` is
enabled, including `no_std` and `wasm32`; the reader was written from the format
specification in [docs/lha/](docs/lha/README.md).

Amiga hard disk images are read natively wherever `amiga` is enabled, including `no_std`
and `wasm32`, from the specification in [docs/rdb/](docs/rdb/README.md): a disk with a
Rigid Disk Block opens as `ContainerFormat::Rdb`, which lists its partitions; OFS and FFS
volumes in them, or in a hardfile without a partition table, open as
`ContainerFormat::Adf`. Other file systems (PFS, SFS) stay plain partition images. See
[docs/USAGE.md](docs/USAGE.md#amiga-hard-disk-images-rdb).

DMS archives of Amiga floppy disks (Disk Masher System 1.00 to 2.04; all compression modes,
partial and damaged archives, file archives) are decoded natively wherever `amiga` is enabled,
including `no_std` and `wasm32`, as `ContainerFormat::Dms`. The disk image opens as its file
system. Encrypted archives are reported and not decoded. The reader was written from the
format specification in [docs/dms/](docs/dms/README.md); see
[docs/USAGE.md](docs/USAGE.md#dms-archives).

Microsoft cabinets (stored, MSZIP, Quantum, LZX) and InstallShield archives (compressed
libraries of versions 1 to 3, cabinets of version 5 and later, self-extracting installers)
are read natively wherever `dos` is enabled, including `no_std` and `wasm32`, from the
specifications in [docs/cab/](docs/cab/README.md) and
[docs/installshield/](docs/installshield/).

NSIS, Inno Setup, Wise and Windows Installer packages, and files packed by Microsoft
COMPRESS (`dos`), and Installer VISE archives and Apple Installer tomes (`macintosh`) are read
natively as well, including `no_std` and `wasm32`, from the specifications in
[docs/nsis/](docs/nsis/README.md), [docs/inno/](docs/inno/README.md),
[docs/wise/](docs/wise/README.md), [docs/msi/](docs/msi/README.md),
[docs/mscompress/](docs/mscompress/README.md), [docs/vise/](docs/vise/README.md) and
[docs/tome/](docs/tome/README.md). Installers are never run. See
[docs/USAGE.md](docs/USAGE.md#nsis-installers) for versions and limits.

HFS Plus and HFSX volumes are read natively wherever `macintosh` is enabled, including
`no_std` and `wasm32`, through the same `ContainerFormat::Hfs` as HFS and MFS: bare
images, DiskCopy 4.2, DART (with `lisa` also enabled), UDIF/NDIF
disk images, raw CD sector dumps and HFS wrappers. A disk image with an Apple Partition
Map opens as `ContainerFormat::Apm`, which lists its partitions as entries; the volumes
(HFS, HFS Plus, BFS, ...) are found inside them. Hard links resolve to their content. Files using
transparent compression (decmpfs: zlib, LZVN, LZFSE) are unpacked. The journal is not replayed; see
[docs/USAGE.md](docs/USAGE.md#hfs-plus-and-hfsx-volumes) for the full list.

UDF disc images (revisions 1.02 to 2.60; physical, virtual/VAT, sparable and metadata
partitions) are read natively wherever `dos` is enabled, including `no_std` and
`wasm32`, as `ContainerFormat::Udf`. A bridge disc with a usable ISO 9660 volume keeps
opening as ISO 9660, unless its UDF volume is a writable one (packet-written discs). ISO 9660 images also cover High Sierra volumes, El Torito boot
images (listed under `..eltorito/`) and multi-session images (the last session is
presented); see [docs/USAGE.md](docs/USAGE.md#udf-disc-images) and
[docs/USAGE.md](docs/USAGE.md#iso-9660-cd-rom-images).

Installer packages of NeXTSTEP, OPENSTEP, Rhapsody and all versions of Mac OS X (`.pkg`,
`.mpkg`; folders and flat files) open down to the installed files; see
[docs/USAGE.md](docs/USAGE.md#installer-packages).

Unix `compress` files (`.Z`, `.tar.Z`, `.taz`; maximum code widths 9 to 16, with and
without block mode) are decoded natively wherever `common` is enabled, including `no_std`
and `wasm32`, as `ContainerFormat::Compress`. The reader was written from the format
specification in [docs/compress/](docs/compress/README.md); see
[docs/USAGE.md](docs/USAGE.md#unix-compress-files).

RAR archives (the RAR 1.3/1.4 container, RAR 1.50 to 4.x and RAR 5/7; the RAR 1.5, 2.0,
2.9 and 5/7 compression methods, solid archives, multi-volume sets and self-extracting
archives) are read natively wherever `dos` is enabled, including `no_std` and `wasm32`,
as `ContainerFormat::Rar`. Encrypted files are reported and left out. The reader was
written from the format specifications in [docs/rar/](docs/rar/README.md); see
[docs/USAGE.md](docs/USAGE.md#rar-archives).

CUE/BIN CD images are read natively wherever `dos` is enabled, including `no_std` and
`wasm32`, as `ContainerFormat::CueBin`: a `.cue` sheet lists one entry per track, data
tracks cooked to 2048-byte sectors (`trackNN.img`, which open as the file system they
hold) and audio tracks as WAV files (`trackNN.wav`, or `trackNN - Title.wav` when the
sheet or its CD-TEXT file has a title, tagged with title and performer). Track files are
looked up next to the sheet, on disk or in the same archive; `WAVE`, `MP3` and `AIFF`
track files are not read. The reader was written from the format specification in
[docs/cue/](docs/cue/README.md); see [docs/USAGE.md](docs/USAGE.md#cuebin-cd-images).

Nero NRG disc images (`NERO` and `NER5` footers, disc-at-once and track-at-once, CD and
DVD, multi-session) are read natively wherever `dos` is enabled, including `no_std` and
`wasm32`, as `ContainerFormat::Nrg`. They list the same entries as a CUE/BIN image of the
same disc: one `trackNN.img` per data track, cooked to 2048-byte sectors and opened as
the file system it holds, and one WAV file per audio track, named and tagged from the image's
CD-TEXT ([docs/cdtext/](docs/cdtext/README.md)). An image is recognised
by the footer and chunk chain at its end, under any file name, before the file system
its first track starts with. The reader was written from the format specification in
[docs/nrg/](docs/nrg/README.md); see [docs/USAGE.md](docs/USAGE.md#nero-nrg-images).

Toast images (`.toast`) have no format of their own: they are sector dumps of one data
track and open as what they hold, an Apple Partition Map, a bare HFS or HFS Plus volume,
ISO 9660 or UDF, as cooked 2048-byte sectors, raw 2352-byte sectors or CD-ROM XA sectors
of 2056 or 2336 bytes. On a hybrid disc (a Macintosh volume and an ISO 9660 volume in
one image, under any extension) the Macintosh side keeps its paths and the ISO 9660
volume is listed as one more partition, `iso9660.img`. See
[docs/USAGE.md](docs/USAGE.md#toast-images) and the findings in
[docs/toast/](docs/toast/README.md).

NeXT disk labels (`NeXT`, `dlV2`, `dlV3`) on NeXTSTEP, OPENSTEP and Rhapsody floppies,
hard disks and CD-ROMs, and UFS1 volumes inside them or on their own (4.2BSD/4.3BSD and
4.4BSD layouts, big- and little-endian), are read natively wherever `next` is enabled,
including `no_std` and `wasm32`, as `ContainerFormat::NextDisklabel` and
`ContainerFormat::Ufs`. Symbolic links and device nodes are not listed and UFS2 is not
read. The readers were written from the format specifications in
[docs/ufs/](docs/ufs/README.md); see [docs/USAGE.md](docs/USAGE.md#next-disk-labels) and
[docs/USAGE.md](docs/USAGE.md#ufs-volumes).

Be File System volumes written by BeOS (Intel and PowerPC) and Haiku (little- and
big-endian, block sizes 1024 to 8192, bare or inside an MBR partition) are read natively
wherever `beos` is enabled, including `no_std` and `wasm32`, as `ContainerFormat::Bfs`.
BeOS attributes of files are reported as metadata. Symbolic links are not read and the
log is not replayed. The reader
was written from the format specification in [docs/bfs/](docs/bfs/README.md); see
[docs/USAGE.md](docs/USAGE.md#beos-volumes-bfs).

Apple Lisa file system volumes (on-disk versions 14, 15 and 17) are read natively
wherever `lisa` is enabled, including `no_std` and `wasm32`, as
`ContainerFormat::LisaFs`: DiskCopy 4.2 images with tag data (3.5-inch, Twiggy and
hard-disk images), DART images, and raw 532-byte-block ProFile dumps with or without a
BLU header. Images without tag data cannot be read; file labels are not surfaced. The reader was written from the format specification in
[docs/lisa/](docs/lisa/README.md); see
[docs/USAGE.md](docs/USAGE.md#apple-lisa-disk-images).

Segmented Compact Pro archives (`Name.cpt.#1`, `Name.cpt.#2`, ...) are read through their
last segment, which finds the earlier ones next to it; see
[docs/USAGE.md](docs/USAGE.md#compactpro-archives).

StuffIt X archives (`.sitx`, `macintosh`) are read natively, also in self-extracting programs,
and can be edited unless they are self-extracting or encrypted; see
[docs/USAGE.md](docs/USAGE.md#stuffit-x-archives) for what is not supported.

SEA ARC, PKARC, NoGate PAK and RISC OS Spark archives (`.arc`, `.ark`, `.pak`, `.sdn`,
`.spk`; [no real file](docs/USAGE.md#arc-archives) was found for a few methods) and ZOO archives (`.zoo`) are read natively wherever `dos`
is enabled, also behind self-extracting programs, and can be edited unless they are self-extracting. Reader and writer follow the specifications in
[docs/arc/](docs/arc/README.md) and [docs/zoo/](docs/zoo/README.md). See
[docs/USAGE.md](docs/USAGE.md#arc-archives).

PackIt archives (`.pit`) and the files of DiskDoubler and AutoDoubler (`.dd`), compressed
files, archives and split sets, are read natively wherever `macintosh` is enabled. Both can
also be edited, except split and self-expanding files; see docs/USAGE.md for
[PackIt](docs/USAGE.md#packit-archives) and [DiskDoubler](docs/USAGE.md#diskdoubler-files).

Classic Mac resources always appear as `<owner>/..namedfork/rsrc/<TYPE>/<name or #id>`,
whether the fork comes from MacBinary/AppleSingle/archives/HFS, an AppleDouble sidecar
(`._name`, `__MACOSX/.../._name`, paired in archives and plain directories alike), a
standalone AppleDouble file, or a bare resource-fork file. See
[docs/USAGE.md](docs/USAGE.md#classic-mac-resource-forks).

## Stability and Scope

- Traversal is visitor-based (`Loader::visit`, `Loader::visit_with_report`).
- Nested containers are discovered and recursed into automatically up to `max_depth`, within a cumulative size budget per input ([docs/USAGE.md](docs/USAGE.md#max-recursion-depth)).
- `visit_with_report` is best-effort: root-level failures are surfaced distinctly from recoverable nested diagnostics.
- A nested archive that cannot be opened, or of which no data can be read, is not lost: the CLI extracts the original file, and `EntryType::Leaves` and Python iteration yield it.
- Folders in which nothing is stored are not entries. The formats ZIP, TAR, cpio, xar, LHA/LZH, ARJ, RAR, 7z, StuffIt, StuffIt X, CompactPro, DiskDoubler, Installer VISE, ARC and FAT report them: the CLI extracts them and shows them in tree and JSON listings, Python shows them in `walk` and `listdir`, and Rust lists them in `VisitReport::empty_directories`.
- Python `Loader` and `walk` emit a `UserWarning` on the calling thread at exhaustion when traversal skipped damaged or unsupported files. Warning filters can turn incomplete results into errors.
- The CLI writes files beneath the selected extraction directory.
- Documentation in `docs/` is the source of truth for architecture and operational behavior.

## License

Licensed under either:

- MIT license ([LICENSE](LICENSE))
- Apache-2.0 license ([LICENSE-APACHE](LICENSE-APACHE))
