# Architecture

This document describes the current architecture of `unretro` based on the code in `src/` and `crates/unretro-python/src/`.

See also:

- [Usage Guide](USAGE.md)
- [Contributing](../CONTRIBUTING.md)
- [Root README](../README.md)
- [Python README](../crates/unretro-python/README.md)

## Goals

- Provide a unified traversal API across many retro container formats.
- Keep container traversal forward-only and callback-driven.
- Support nested containers without format-specific user code.
- Preserve useful metadata (compression details, Mac metadata, permissions).
- Keep CLI and Python bindings thin wrappers over the Rust core.

## Layered Design

```text
Rust core (src/)
  ├─ Loader + traversal recursion
  ├─ Format detection + container open
  ├─ Entry model + metadata + diagnostics
  ├─ Source abstraction (mmap vs loaded bytes)
  └─ Format implementations (common/macintosh/amiga/game/dos/next/beos/lisa)

CLI (src/bin/unretro.rs + src/cli/*)
  └─ Argument parsing, list/extract UX, preserve-* behavior

Python bindings (crates/unretro-python/src/)
  └─ PyO3 wrappers for Loader/Entry/functions + iterator thread handoff
```

## Module Map (Rust Core)

| Module | Role |
|---|---|
| `src/lib.rs` | Public API types (`Loader`, `Entry`, `EntryType`, `VisitAction`, exports). |
| `src/loader.rs` | Loader construction, container opening, recursion, diagnostics, virtual path parsing. |
| `src/format.rs` | `ContainerFormat` enum, extension mapping, format characteristics. |
| `src/source.rs` | `Source` abstraction and `MmapStrategy` (Auto/Always/Never). |
| `src/metadata.rs` | Structured metadata attached to entries. |
| `src/path_utils.rs` | Path sanitization helpers for generic and HFS-style paths. |
| `src/error.rs` | Unified error type and crate `Result<T>`. |
| `src/attributes.rs` | Optional filesystem attribute preservation helpers (std-only). |
| `src/fs_access.rs` | Shared `cap-std` directory capabilities for confined CUE reads and CLI writes (std-only). |
| `src/formats/*` | Concrete container implementations grouped by format family. |
| `src/cli/*` | Tree presentation helpers used by the CLI binary. |

## Traversal Data Flow

Primary path for Rust API calls:

1. Construct loader (`Loader::from_path`, `Loader::from_virtual_path`, or `Loader::from_bytes`).
2. Loader resolves source (filesystem path or in-memory bytes).
3. `open_container()` detects root container and opens format-specific implementation.
4. `visit_container_recursive()` drives depth-limited DFS traversal.
5. For each entry, loader detects whether it is a nested container.
6. Entry is sent to user callback based on `EntryType` filtering.
7. Callback returns `VisitAction` to continue recursion or mark handled.
8. `visit_with_report()` accumulates diagnostics (`VisitReport`) for root and nested failures.
9. A nested container that did not open, or gave only diagnostics and empty files, is visited as a file for `EntryType::Leaves` and the CLI. So are the other files of its set, which are not opened again.

Important internals:

- For `from_path`, data access can be memory-mapped using `MmapStrategy`.
- Root file opening reuses its detected format. StuffIt installer detection checks the
  framing of each nonempty fork without inflating it. XA probes use sector views.
  Opening materializes the disc only after the selected format matches the view.
- TAR, cpio, gzip, bzip2, Zstandard, xz, compress, xar and pbzx readers are generic over the bytes they read: they own the root source or
  borrow the entry of the container above, and decode files while visiting. The `Input` trait
  (`formats/common/input.rs`) lets the TAR and cpio readers work on content that is decoded in pieces.
  `Container::open_streamed` opens the archive in a pbzx, gzip, bzip2, Zstandard, xz, `.lzma` or `.Z` file that way. The
  loader uses it when the visitor is not to receive that archive as an entry, or only its name,
  size and metadata (`Loader::announcing_wrapped_archives`, for listings and Python's `walk`).
- `formats/common/pieces.rs` does this for all of those but pbzx. A first pass (`Scan`) verifies the
  file, lists the archive and notes places to restart from; `Content` then decodes from the
  nearest one. The archive's `Listing` holds offsets only, so it outlives the first pass. A
  format needs a `Codec` and its `Pieces`. Archives of up to 16 MiB are held whole instead,
  as the first pass decoded them. Lookups out of order have a budget, charged with the content
  decoded and with input that yields little of it (`Pieces::input_read`).
- `formats/common/pieces/forward.rs` visits an archive in the first pass instead, for codecs that
  verify what they return as they go (`Codec::verifies_along`). `visit_forward` in `tar.rs` and
  `cpio.rs` steps through the records and hands out each file from the cursor. Questions
  about other files decode and list everything on the side, once. So that not every file
  leads to that, the loader asks for sidecars and cue sheets only where
  `Container::is_partly_known` is false or the name suggests a set. Sizes and empty folders that only
  the visit tells come from `visited_len` and `late_empty_directories`.
- An xz file restarts only at a block (`xz_decode/pieces.rs`) and a `.lzma` file only at its
  start, as anything else would take a copy of the dictionary. `compress.rs` decodes pieces
  from chains of codes, since its other table refers to the output. Without `common`, `xz`
  holds the content.
- Zstandard (`formats/common/zstd.rs`) decodes one block at a time. Only frame boundaries
  provide restart points, since later blocks can reuse earlier tables and match history.
  The native writer streams the transaction payload in blocks of at most 128 KiB, using
  predefined FSE tables, raw blocks or run-length encoding.
- ARJ and RAR readers identify the volumes they consumed. Directory and archive traversal
  use those identities to suppress duplicates. A later volume remains available if an
  earlier reader failed, was skipped, or stopped before reaching it.
- Python `Loader` and `walk` workers send completion warnings through their result channels.
  Warning filters run on the consumer thread when iteration is exhausted.
- `from_virtual_path` uses `parse_virtual_path` to split filesystem archive path and internal path filter.
- Macintosh special handling includes AppleDouble integration and optional native resource-fork traversal.
- AppleDouble sidecar pairing runs in `visit_container_recursive` for every container, including `DirectoryContainer`. It looks siblings up through `Container::has_file`/`has_dir`/`read_file` (relative to the container root); the defaults wrap `get_file` (`has_dir` is false), and `DirectoryContainer` checks the disk. A sidecar is skipped when the container also has a native fork for the same file.

## Path Model

Each `Entry` has two path fields and one derived path helper:

| Field | Meaning | Example |
|---|---|---|
| `path` | Full virtual path from traversal root. | `archive.zip/folder/file.txt` |
| `container_path` | Path to the immediate owning container. | `archive.zip` |
| `relative_path()` | Portion of `path` after `container_path`. | `folder/file.txt` |

### Named Fork Paths

Resource fork paths use `..namedfork/rsrc` conventions in virtual path space, for example:

- `file.app/..namedfork/rsrc`
- `file.app/..namedfork/rsrc/SOUN/#128`

These paths are exposed consistently so CLI/Python/Rust consumers can reason about them uniformly.
Sources without a native fork use the same shape: a paired AppleDouble sidecar puts the
resources under its data file, and a standalone AppleDouble or a bare resource-fork file
puts them under `<file>/..namedfork/rsrc` (a content-detected `ResourceFork` container
whose path does not already end in the suffix yields that fork entry, and the loader
descends into it).
The loader marks a root file’s own fork with `Entry::is_root_resource_fork()`. CLI
extraction uses that provenance when selecting the root, so a similarly named member
cannot redirect extraction. See [USAGE.md](USAGE.md#classic-mac-resource-forks).

## Path Sanitization Contracts

Sanitization helpers exported/used by core:

- `sanitize_path_component`: sanitize a single filename component.
- `sanitize_archive_path`: sanitize slash-separated archive paths.
- `sanitize_hfs_path`: convert HFS `:` separators to `/` and sanitize components.

Rules include replacement of path-breaking or control characters with `_` to keep extraction portable.

## Error and Diagnostic Model

Two layers are used:

- Hard API errors (`Error`) for immediate failures (I/O, invalid format, unsupported format, etc.).
- Traversal diagnostics (`VisitReport`) for resilient traversal and partial-success reporting.

`VisitReport` includes:

- Root metadata (`root_path`, `root_container_path`, `root_format`).
- Visitation counters.
- Diagnostic list with machine-readable `TraversalDiagnosticCode`.
- Empty folders of ZIP, TAR, cpio, xar, LHA/LZH, ARJ, RAR, 7z, StuffIt, StuffIt X, CompactPro, DiskDoubler, Installer VISE, ARC and FAT (`empty_directories`), at most 16 MiB of paths per traversal.

Root vs recoverable behavior:

| Category | Codes |
|---|---|
| Root failures | `RootOpenFailed`, `RootUnsupportedFormat`, `RootTraversalFailed` |
| Recoverable nested/resource issues | `NestedContainerOpenFailed` (also reported once when the nesting budget of an input is spent), `NestedContainerTraversalFailed`, `ResourceForkTraversalFailed` |
| Recoverable at any depth, root included | `ContainerEntriesSkipped` (damaged or unsupported entries left out; the readable ones were visited) |

## Feature Layering

Public feature toggles in `Cargo.toml`:

- `std`, `edit`, `common`, `xz`, `macintosh`, `amiga`, `game`, `dos`, `next`, `beos`, `lisa`,
  `full`, `all`, `wasm`.

There are no internal backend toggles: every reader is native and part of its public
feature.

What the features add:

- `edit` (implies `std`): the edit transaction (`src/edit/`), the format writers and the
  third-party encoders they use. Readers never depend on it.
- `common` alone: ZIP, GZIP, BZIP2, TAR and cpio, with native readers (`formats/common/zip.rs`,
  `gzip.rs`, `bzip2_container.rs`, `tar.rs`, `cpio.rs`) over native inflate and bzip2 decoders
  (`formats/common/inflate.rs`, `bzip2.rs`) that have no dependencies and build for
  `no_std` + `alloc`. Unix `compress` and Zstandard files likewise.
- `common` or `macintosh`: the inflate decoder, the zlib wrapper
  (`formats/common/zlib.rs`) and the bzip2 decoder, which UDIF disk images use for
  zlib- and bzip2-compressed blocks.
- `xz`: XZ and legacy `.lzma` files (`formats/common/xz.rs`).
- `common`, `xz` or `macintosh`: the native `.xz` stream decoder
  (`formats/common/xz_decode.rs`) and LZMA/LZMA2 decoder (`formats/common/lzma.rs`),
  which have no dependencies and build for `no_std` + `alloc`. ZIP uses them for
  LZMA and XZ entries and UDIF disk images for LZMA blocks.
- `common`, `xz`, `macintosh` or `dos`: the branch (BCJ) filters
  (`formats/common/bcj.rs`), in both directions and independent of any container. The
  `.xz` decoder runs them in place over each decoded block, the XZ writer over a small
  buffer in front of its LZMA2 encoder. They are written only from `docs/xz/`
  (clean-room; see its README).

StuffIt has no backend toggle: its reader (`formats/macintosh/sit/`) has no dependencies,
builds for `no_std` + `alloc` and is part of `macintosh`, including method 14, which
uses the native inflate decoder. The public `stuffit` feature is a no-op kept
for existing feature lists.

LHA has no backend toggle either: its reader (`formats/amiga/lzh/`) has no dependencies,
builds for `no_std` + `alloc` and is part of `amiga`.

`next` (NeXT disk labels and UFS1 volumes), `beos` (Be File System volumes) and `lisa`
(Apple Lisa file system volumes and the tagged disk images that hold them) have no
backend toggle either: their readers have no dependencies and build for `no_std` +
`alloc`. All three are part of `full` and `wasm`. The DART decoder lives in `lisa`
(`formats/lisa/image.rs`); `macintosh` uses it for DART images of Macintosh disks only
when `lisa` is enabled too. CUE/BIN (`formats/dos/cue.rs`) and Nero NRG
(`formats/dos/nrg.rs`) are part of `dos` and build for `no_std` + `alloc` as well, and
so does RAR (`formats/dos/rar.rs`, `formats/dos/rar_native/`).

Design intent:

- Public features stay stable and user-facing.
- Internal backend feature wiring can change without breaking API commitments.

## Format Family Structure

`src/formats/` is grouped by domain:

- `common/`: directory, zip, gzip, bzip2, Zstandard, tar, cpio, xz, compress
  - `compress.rs` reads Unix `compress` (`.Z`) files, with the output measured before it is
    allocated. Its LZW code stream is in `lzw.rs`, for formats that use it without a header.
    Written only from the prose specification in `docs/compress/` (clean-room; see its README).
- `members.rs`: the container for readers that hold all readable members unpacked (paths,
  forks, metadata, empty folders, problems, sibling lookup, output budget). `MemberList` is
  filled by the reader. Used by stuffitx, packit, diskdoubler, arc and zoo.
- `macintosh/`: hfs, apm, stuffit, stuffitx, packit, diskdoubler, compactpro, binhex, macbinary, apple_double, resource_fork, xar, pbzx, vise, tome
  - `vise.rs` looks for the other parts of a set also in folders beside its own;
    `open_mac_installer` in `src/loader.rs` resolves those names. `tome.rs` lists the files of a
    data fork, or the resources of the `part` resource it was opened from. Both are clean-room.
  - `xar/toc.rs` parses the XML table of contents and records where each value stands in
    the text. The editor (`xar/edit.rs`) patches those places, so that everything it does
    not know is kept.
  - `apm.rs` is the Apple Partition Map container: like `dos/mbr.rs` it yields each
    partition as an entry and leaves the content to the loader's detection. It is
    probed before HFS; `hfs.rs` keeps its own map lookup for images it decodes first
    (UDIF/NDIF, DiskCopy 4.2).
  - `hfs.rs` locates the volume (UDIF/NDIF decoding, raw CD sectors, DiskCopy 4.2,
    DART through `lisa/image.rs` when `lisa` is enabled, partition maps, HFS wrapper), reads HFS and MFS, and is the container for all four
    volume formats. `hfsplus.rs` is the HFS Plus/HFSX volume reader it dispatches to on
    the volume signature (clean-room, from Apple Technical Note TN1150); it has no
    container of its own and shares `ForkBudget` with the HFS reader. `hfsplus/decmpfs.rs`
    unpacks files with transparent compression through `common/zlib.rs` and
    `common/lzfse.rs`.
  - `compactpro.rs` reads segmented archives from their last segment, the only one with
    a directory (`CompactProContainer::from_bytes_with_segments`). The loader passes a
    lookup for the earlier segments, files beside the archive on disk or entries of the
    parent container, as for ARJ and RAR volumes, and leaves an earlier segment out of
    the listing when the next one beside it reads it.
  - `diskdoubler/split.rs` joins the parts of a split file, bare or in BinHex, MacBinary or
    AppleSingle. The loader opens the set from any part and hides the later parts of a set that
    can be joined. It checks each set once per container. The parts of any other set are
    listed as files, out of their wrappers.
  - `stuffitx.rs` finds the archive; `stuffitx/recovery.rs` takes the element list out of
    recovery data, `elements.rs` parses it, `catalog.rs` the names and dates, and
    `contents.rs` joins entries, forks and streams by their identifiers. Each stream is
    unpacked once, checked and cut into the forks of its files. `stuffitx/codecs.rs`
    dispatches to one decoder per compression method in `stuffitx/codecs/`, which gets the
    packed bytes and an output limit; `filters.rs` undoes the filter applied before it. The
    word list of the English text filter is not part of the crate, as its licence is
    unclear: `filters::dictionary` is the only place to supply it. For the editor
    (`stuffitx/edit.rs`) each codec also has an encoder. Methods with an adaptive model use
    one model for both directions, which takes its range coder as a parameter.
    The editor copies elements and packs only changed streams and catalogs again.
  - `stuffitx.rs`, `packit.rs`, `diskdoubler.rs`, `dos/arc.rs` and `dos/zoo.rs` follow the
    specifications in `docs/` (clean-room).
  - `diskdoubler.rs` reads the file header and the two archive forms;
    `diskdoubler/codecs.rs` has the compression methods, checksums and delta coding of one
    fork. It uses `common/lzw.rs`, `sit/huffman.rs` and the LZH and run-length decoders of
    `compactpro.rs`. `packit.rs` reads its members through `sit/huffman.rs`.
  - `diskdoubler/edit.rs` turns all three forms into one tree of files and folders, and
    writes it in order with new counts, checksums and end record. `diskdoubler/encode.rs` has
    the encoders; it shares those of `compactpro/edit.rs`, `common/lzw_encode.rs` and
    `common/lzh_encode.rs`. A self-expanding file is told by the resource fork beside it, so
    `edit/container.rs` looks at that fork before it enters one.
  - `stuffit.rs` is the container glue (paths, forks as entries, output budget,
    skipped-entry diagnostics); `sit/` holds the classic and StuffIt 5 parsers and one
    decoder per compression method. `sit/` is written only from the prose specification
    in `docs/stuffit/` (clean-room; see its README).
- `amiga/`: lha, adf, rdb, dms
  - `rdb.rs` lists the partitions of a disk with a Rigid Disk Block, like `dos/mbr.rs`,
    but reads them in place. It is probed before the PC partition tables. A partition around
    the partition table is not opened again (`Container::is_opaque`). `amiga_disk_format` in
    `loader.rs` decides between it, a plain volume and another volume on a reused disk.
  - `adf.rs` reads floppies and hard disk volumes. `Volume::find` tells block size, root
    and which of the two it is; floppies keep their older rules for links and damage.
    Volumes with blocks of 512 bytes can be edited. `rdb.rs` and the hard disk part of `adf.rs` are written only
    from the prose specification in `docs/rdb/` (clean-room; see its README).
  - `lha.rs` is the container glue (paths, sorting, the per-archive decoding budget,
    skipped-entry diagnostics); `lzh/` holds the header parser for levels 0 to 3 and one decoder per
    method family. `lzh/` is written only from the prose specification in `docs/lha/`
    (clean-room; see its README). It is also compiled with `dos`, for the methods that
    ARC and ZOO share with LHA.
  - `adf.rs` walks a volume once and keeps the file contents; `adf/edit.rs` changes
    volumes: `edit/scan.rs` checks one against its bitmap, caches and link lists, and
    `edit/disk.rs` keeps the changed blocks until they are written over a copy of the image.
    The editor is written only from the prose specification in `docs/adf/` (clean-room; see
    its README).
  - `dms.rs` walks the track records, assembles disk images, texts and files, and collects
    the diagnostics; everything is decoded when the archive is opened. `dms/unpack.rs`
    holds the compression modes and the state they carry from track to track,
    `dms/code.rs` the code tables of the heavy modes. The bit reader, the CRC, the adaptive
    tree and the position code are those of `lzh/`. The image is an ordinary entry that the
    loader opens as ADF or FAT. Clean-room, from `docs/dms/`.
- `game/`: scumm, imuse_bundle, wad, wad2, pak, grp, hog, wolf3d
  - `wad2.rs`, `grp.rs` and `hog.rs` parse a listing and share the container in `flat.rs`,
    which reads members in place. They have no editor.
    The loader probes them before the Apple partition map and HFS, whose two-byte
    signatures their names and data can imitate.
- `dos/`: fat, mbr, gpt, iso9660, udf, rar, sevenzip, arj, arc, zoo, freearc, cab, installshield, mscompress, nsis, inno, wise, msi, cue, nrg
  - `arc.rs` first follows the whole chain of members, as the records behind it name folders
    and tell the two methods 10 apart, and then decodes with `arc/codecs.rs`. `zoo.rs` holds
    its LZW decoder; its LZH is that of `amiga/lzh/`.
    `arc/edit.rs` checks the whole chain when it opens and writes an archive as a list of
    pieces, copied or new; the encoders are in `arc/codecs/encode.rs`. `zoo/edit.rs`
    moves entries and updates their absolute offsets. LZW and LZH output shares
    `common/lzw_encode.rs` and `common/lzh_encode.rs` with other formats.
  - `cab.rs` and `installshield/cabinet.rs` decode members during `visit` and again on
    demand for sibling lookups. `installshield/z.rs` and `installshield/exe.rs` decode when
    opened. All are written only from `docs/cab/` and `docs/installshield/` (clean-room).
  - `nsis.rs`, `inno.rs`, `wise.rs` and `msi.rs` parse the script or tables of an installer
    when opened and decode members during `visit`. `msi.rs` reads its cabinets through
    `cab.rs`. `exe.rs` (data behind a program) and `listing.rs` (fields, names, decoded
    members) are shared by the installer readers. `detect_format` probes installers before
    the archives they may carry unpacked. All, and `mscompress.rs`, are clean-room.
    `loader.rs` opens their sets through `open_file_set`; each module's `volume_position`
    says which files are read through another one.
  - `freearc.rs` keeps the archive's bytes (the loader hands over the mapping) and decodes
    its solid blocks during `visit`, so members left out are known only afterwards.
    `freearc/codec.rs` chains the method decoders as pull streams; `freearc/lookup.rs`
    decodes members by name, for sets of volumes stored in the archive. All follow
    `docs/freearc/`.
  - `sevenzip.rs` keeps the archive's bytes in the same way. `sevenzip/header.rs` parses the
    header database, `sevenzip/folder.rs` turns a folder's graph of coders into one pull
    stream (`sevenzip/stream.rs`), `sevenzip/solid.rs` cuts it into files for visits and
    lookups, and `sevenzip/locate.rs` finds the archive in a self-extractor and joins
    volumes. `sevenzip/wrapped.rs` offers a large TAR or cpio archive that is the only file
    as a streamed archive. The decoders are in
    `formats/common/`, except BCJ2 (`bcj2.rs`) and the range coder of PPMd (`ppmd.rs`);
    `deflate.rs`, `delta.rs` and `swap.rs` make streams of the others, and
    `in_place.rs` one of any filter that keeps the length, such as the branch filters in
    `common/bcj.rs` (`docs/xz/bcj.md`). All others follow `docs/7z/`.
    With `edit`, `sevenzip/edit.rs` plans which folders to copy, pack again or add,
    `edit/files.rs` feeds the files of one folder to the packer and spools its output,
    `edit/method.rs` picks the method of added files, and `header/records.rs` reads the
    header without leaving anything out and writes it. `sevenzip/encode.rs` packs a stream
    with a given graph of coders.
  - `iso9660.rs` reads ISO 9660 and High Sierra volumes, picks the last session of a
    multi-session image and lists El Torito boot images under `..eltorito/`.
    `udf.rs` reads UDF volumes (ECMA-167 as profiled by OSTA UDF 1.02 to 2.60):
    partition maps are resolved to image sectors first (physical, VAT, sparable,
    metadata), then the directory tree is walked from the file set descriptor.
    Windows VAT directory identifiers may retain the virtual ICB location or zero
    when stored in the backing physical partition; those tags never select a read
    address. Both
    are clean-room, written from the standards only. The loader probes ISO 9660 before
    UDF, so bridge discs stay ISO 9660 unless their ISO root directory is unreadable or
    their UDF partition is a writable one (packet-written discs).
  - `rar.rs` is the container glue for all three RAR layouts (RAR 1.3/1.4, RAR 1.50 to
    4.x, RAR 5): volume joining, the choice of decoder by unpack version, solid-chain
    state, size and checksum verification, skipped-entry diagnostics, and the search
    for the archive inside a self-extracting executable. It reads the RAR 1.3/1.4
    container itself and drives the modules of `rar_native/` for everything else:
    `container4.rs` and `container5.rs` walk the RAR 1.50 to 4.x and RAR 5 containers
    (members, their pieces in the volumes, classification, solid-chain plans,
    BLAKE2sp), `rar15.rs`, `rar20.rs`, `rar29.rs` (with `ppmd.rs` over the PPMd model in
    `common/ppmd.rs`, which 7z shares, and
    the filter programs and virtual machine `filters.rs`) and `rar5.rs` are the
    decoders, and `extract.rs` is a test-only end-to-end path with the regression
    suite of the specifications' vectors. All of it is written only from the prose
    specifications in `docs/rar/` (clean-room; see its README), has no dependencies
    and builds for `no_std` + `alloc`; there is no vendored RAR code.
  - `mbr.rs` lists the primary partitions and, behind them, the logical drives of the
    extended ones. Reader and editor share one walk along the chain of boot records:
    drives count from their own record, links from the first one.
  - `arj.rs` finds the archive of a self-extractor behind the program image, whose end
    `common/program.rs` works out for MZ, NE and PE programs (LHA uses it as well). The
    loader tries both directly after the installers and before the formats that search a
    whole program (RAR, CAB).
  - `cue.rs` parses a cue sheet and cuts the track files it names into one entry per
    track (data cooked to 2048-byte sectors, audio as WAVE files). It never opens
    a file itself: candidate names go to a lookup closure
    with the remaining acquisition allowance. On disk both the direct loader and
    `DirectoryContainer::read_cue_file` open backing files relative to the sheet's
    directory handle. An archive parent checks the borrowed entry length before copying
    it. The public `from_bytes_with_siblings` adapter checks the caller's returned buffer. A consumed track file cannot be
    told from its name, so `visit_container_recursive` keeps a `cue::SheetIndex` per
    container that holds back and hides the track files of the sheets it opens. Written
    only from the prose specification in `docs/cue/` (clean-room; see its README).
  - `nrg.rs` reads Nero NRG images: it validates the footer at the end of the file,
    walks the chunk chain it points to and yields each track as the same kind of entry
    as `cue.rs` (`trackNN.img`, `trackNN.wav`), holding the cooked data of each
    readable track and nothing else of the image. Audio tracks of either reader are
    opaque (`Container::is_opaque`), so the loader does not run content detection on them.
    `cdtext.rs` turns CD-TEXT packs and cue sheet commands into `Metadata::audio` and entry
    names, and `wav.rs` builds the WAVE file and finds the samples in a replacement; both
    readers and editors share them (`docs/cdtext/`). The choice of the user-data offset in a raw
    sector is shared through `formats/cd_sector.rs`. `detect_format` probes NRG before
    every other format, extension hints included, because the image starts with
    whatever its first track holds; the whole image is never given to the ISO 9660
    reader. Written only from the prose specification in `docs/nrg/` (clean-room; see
    its README).
- `next/`: disklabel, ufs
  - `disklabel.rs` finds a checksummed NeXT disk label at one of its fixed offsets and
    yields each partition's bytes as a plain entry; it knows nothing about file systems,
    and the loader's content detection opens the entry again. `ufs.rs` validates the
    UFS1 superblock at byte 8192, walks the directory tree once at open under an output
    budget and yields regular files; it is reached directly for a bare volume or through
    a label's partition entry. Both are written only from the prose specifications in
    `docs/ufs/` (clean-room; see its README).
- `beos/`: bfs
  - `bfs.rs` reads Be File System volumes: superblock probe (byte 512 or 0, either byte
    order), B+tree directory walk by descent and block-run data streams, with budgeted,
    loop-safe traversal and skipped-entry diagnostics. File attributes are read after all
    files and go into `Metadata::extended_attributes`. Written only from the prose
    specification in `docs/bfs/` (clean-room; see its README).
- `lisa/`: image, lisafs
  - `image.rs` recognises the tag-preserving wrappers (DiskCopy 4.2, DART, raw
    532-byte-block dumps), undoes the Twiggy and ProFile block orders and hands blocks
    plus tags to `lisafs.rs`, which finds the volume header through the tags and walks
    the flat catalog or the catalog tree. `image.rs` also holds the only DART decoder,
    which `macintosh/hfs.rs` calls for DART images of Macintosh disks. Both are written
    only from the prose specifications in `docs/lisa/` (clean-room; see its README).
  - The loader probes the NeXT label, UFS, BFS and Lisa (in that order) before HFS and
    the boot-sector formats (FAT, GPT, MBR), whose signatures their boot areas can
    imitate; a Lisa disk in a DiskCopy 4.2 wrapper is not an HFS image.
- `cd_sector.rs`: raw 2352-byte CD sector access shared by hfs, iso9660 and udf, and
  the test and cooking of CD-ROM XA sectors without sync and header (2056 and 2336
  bytes). The loader applies the latter (`xa_framed_volume` in `loader.rs`): when no
  probe matches a file as it is, the Macintosh and optical probes run on its user data,
  and the container is then opened from that cooked copy.
- `hybrid.rs` (`macintosh` and `dos` together): wraps the `Apm` or `Hfs` container of
  a hybrid disc and lists the ISO 9660 volume of the same bytes after it as one more
  partition entry, `iso9660.img` (the image with its system area blanked, so that it
  opens as ISO 9660). The loader applies it wherever it opens those two formats; the
  readers themselves do not know about each other.

Each implementation provides container open/visit behavior and metadata extraction matching core contracts.

## CLI Architecture

- CLI entrypoint: `src/bin/unretro.rs`.
- Shared tree formatting helpers: `src/cli/tree.rs`.
- CLI relies on library loader and does not duplicate format logic.
- Listing supports `tree`, `tsv`, and `json` outputs.
- CLI extraction normalizes virtual paths and resolves output relative to an open
  `cap_std::fs::Dir`. Permissions and macOS attributes are applied to the opened file.
  The filesystem dependency is enabled by `std`. Byte-only readers also build with `no_std`.

## Python Binding Architecture

Binding crate: `crates/unretro-python`.

- Exposes `Loader`, `Entry`, `ContainerFormat`, `Metadata`, plus `open`, `walk`, `listdir`, `detect_format`.
- Uses PyO3 and wraps Rust core API rather than reimplementing format logic.
- Iterator flow uses background thread + crossbeam channel:
  - Rust visitor sends entry snapshots/pointers.
  - Python receives `Entry` objects and controls lifecycle.
  - Release channels coordinate safe handoff for borrowed data windows.
- Walk/list helpers build on `visit_with_report` and propagate root failures while warning on recoverable issues.

## Extension Notes (New Format Implementations)

When adding formats, preserve core contracts:

- Emit full relative paths from container root.
- Respect path sanitization rules.
- Keep `container_path` accurate for each yielded entry.
- Integrate with recursive traversal and diagnostics model.
- Add tests for direct parsing, nested traversal, and feature-gated behavior.

## Non-Goals

- In-place modification of archive bytes or a writable mounted view. Edits are transactions that serialize a new copy ([Archive editing](#archive-editing)).
- Creating an archive from scratch through the public API.
- Format-specific APIs in the top-level Rust/Python user interface.

## Archive editing

`Loader::edit()` selects a format backend using the loader’s content detection. The transaction indexes names per container and tracks replacements and deletions by original member index. Backends serialize surviving records with corrected counts and offsets. Reads resolve staged files or serialize a changed child without publishing the transaction. Python child views resolve their archive path against the same root transaction. A staged empty folder is an addition without data whose name ends in `/`. The StuffIt, CompactPro, FAT, ADF, HFS and HFS Plus writers derive missing parent folders from the staged paths when they serialize, so the member and name limits of these folders are checked at commit. Untouched stored members reference a shared source snapshot. Entering a compressed ZIP member decodes it on demand. RAR solid groups carry decoder state between files. The editor retains their original decoded contents under the transaction budget so a replacement can rebuild dependent members ([requirements](specs/features/archive-authoring.md)). At commit, each edited child is serialized once into a seekable temporary payload. Encoders receive its length and can stream the payload or request bytes for a codec that needs random access. One shared transaction budget covers indexed members, name bytes and retained payloads across the tree. The commit also limits total serialized bytes across levels. The root is written directly to the destination buffer or unnamed staging file. The iMUSE writer reserves space for the bundle directory and unchanged tracks, then spools compressed replacements one block at a time within the remaining output allowance. Opening the bundle applies the same aggregate block-table scan limit as traversal.

File attributes are a second pass. The backend first serializes the archive as usual, then `set_attributes` reparses those bytes and patches the date, mode, DOS attribute and Finder fields and their checksums, so added, replaced and untouched members share one path. Such a commit holds the encoded archive in memory, within the output limit. HFS and HFS Plus volumes write attributes in the same pass, and a volume in a disk image is patched before that is encoded, so that it is decoded and encoded once. A backend’s `check_attributes` returns the fields it cannot store. The transaction puts leftover Mac fields, and forks of formats without them, in an AppleDouble member that it stages like any other file, and rejects the rest. `src/edit/companions.rs` finds that member by the rules of the readers’ `PathIndex`.

The Macintosh volume editors are in `src/formats/macintosh/hfs/edit/`. `volume.rs` edits HFS and HFS Plus volumes: it checks the whole volume when it opens, and at commit turns the edits into record changes, allocates blocks, and copies the volume with the patches applied. What the two formats store differently is described by a `Format` (`format.rs`): record sizes and offsets, key order, name encoding. `classic.rs` and `plus.rs` hold these descriptions and the parts that only one format has, such as the journal, the attributes file and the file flags of HFS Plus; `names.rs` and `unicode.rs` hold their name rules. `btree.rs` changes a B-tree file in memory (one pass over the leaves, with splits and merges; the index is packed anew when a leaf changes its first key) and knows nothing of the records; `space.rs` holds the allocation bitmap and the patches. `mfs.rs` finds fixed extents for replacements of the same size. `image.rs` and `udif.rs` decode and encode the disk images around a volume.

Single-file compression wrappers share the same member indexing and transaction machinery. Wrappers derive their payload names with the traversal naming rules. Concatenated BZIP2, Zstandard and XZ streams share a logical file. Their writers divide the edited bytes among the original streams and retain each stream’s encoding settings. XZ and ZIP method 95 share a block writer that reads the original filter chains and rebuilds the block checks, index and footer.

TAR and cpio retain unchanged records, xar patches its table of contents and cuts replaced data out of its heap, 7z copies unchanged folders and decodes and packs changed ones one at a time, writing the header anew, ZIP copies unchanged local records, streams Deflate replacements with a data descriptor, and adjusts central-directory offsets, and PAK retains original name fields. The shared Linux publisher syncs the completed root before linking and renaming it. [Publication decision](adrs/002-linux-archive-replacement.md)

Linux directory transactions snapshot members of one flat directory and use the same archive nodes for nested edits. They stage each output as a complete file and exchange the directory in one operation. After exchange, a sync failure consumes the transaction and leaves the previous generation available for recovery. [Directory publication decision](adrs/003-linux-directory-exchange.md)
