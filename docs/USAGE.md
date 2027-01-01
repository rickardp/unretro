# Usage Guide

This guide documents current usage for the Rust library, CLI, and Python bindings.

See also:

- [Architecture](ARCHITECTURE.md)
- [Contributing](../CONTRIBUTING.md)
- [Root README](../README.md)
- [Python README](../crates/unretro-python/README.md)

## Rust Library Usage

The format sections describe reading. For editing, see the [writable format matrix](#editing-archives).

### Create a Loader

#### Filesystem path

```rust,no_run
use unretro::{EntryType, Loader, VisitAction};

# fn main() -> Result<(), unretro::Error> {
Loader::from_path("archive.zip").visit(EntryType::Leaves, |entry| {
    println!("{}", entry.path);
    Ok(VisitAction::Continue)
})?;
# Ok(())
# }
```

#### Virtual path (path inside archive)

```rust,no_run
use unretro::{EntryType, Loader, VisitAction};

# fn main() -> Result<(), unretro::Error> {
Loader::from_virtual_path("archive.zip/folder/file.txt").visit(EntryType::Leaves, |entry| {
    println!("{}", entry.path);
    Ok(VisitAction::Continue)
})?;
# Ok(())
# }
```

`from_virtual_path` probes filesystem path prefixes to find the real archive file, then applies an internal prefix filter.

#### In-memory bytes

```rust,no_run
use unretro::{EntryType, Loader, VisitAction};

# fn main() -> Result<(), unretro::Error> {
let data = std::fs::read("archive.tar")?;
Loader::from_bytes(data, "archive.tar").visit(EntryType::Leaves, |entry| {
    println!("{}", entry.path);
    Ok(VisitAction::Continue)
})?;
# Ok(())
# }
```

### Configure Traversal

#### Max recursion depth

```rust,no_run
# use unretro::{EntryType, Loader, VisitAction};
# fn main() -> Result<(), unretro::Error> {
Loader::from_path("nested.sit.hqx")
    .with_max_depth(8)
    .visit(EntryType::Leaves, |_entry| Ok(VisitAction::Continue))?;
# Ok(())
# }
```

Depth is not the only bound on nesting. All entries that the containers of one input
yield, at every level together, are counted against a budget of 64 times the input size
(at least 8 GiB), and every nested container opened costs another 4 KiB. Their number is
limited as well, to 2,097,152 plus 4 per byte of the input, where opening a nested container
counts as 8 entries. Once the budget is spent no further nested container is opened: such
entries are still visited as container entries, or as leaves with `EntryType::Leaves`, their
contents are not, and the report carries one `NestedContainerOpenFailed` diagnostic naming
the first one refused. This stops inputs
whose entries all point at the same bytes from multiplying at every level. Each file
below a directory source has a budget of its own.

#### Memory mapping strategy

```rust,no_run
# use unretro::{EntryType, Loader, MmapStrategy, VisitAction};
# fn main() -> Result<(), unretro::Error> {
Loader::from_path("large.img")
    .with_mmap(MmapStrategy::Always)
    .visit(EntryType::Leaves, |_entry| Ok(VisitAction::Continue))?;
# Ok(())
# }
```

### EntryType and VisitAction Semantics

`EntryType` controls which entries trigger your callback:

- `EntryType::Leaves`: only non-container entries, and nested containers that could not be
  read.
- `EntryType::Containers`: only detected containers.
- `EntryType::All`: both containers and leaves.

A nested container cannot be read if it does not open, or if it opens and everything with
data in it is left out with a diagnostic: a damaged or encrypted archive, or an unsupported
variant. Empty files in it are visited besides. Files of a multi-volume set that cannot be
read are each visited like this, with one diagnostic for the set.
`EntryType::Leaves` visits it as the file it is, with `container_format` set, so that a
visitor that collects leaves does not lose its data. Containers that open and are empty are
not visited by it, nor are those below the maximum depth. `EntryType::All` has visited the
container already, before it was opened; the diagnostic of the report names it.

`VisitAction` controls recursion:

- `VisitAction::Continue`: continue traversal and recurse into nested containers.
- `VisitAction::Handled`: treat this entry as handled and skip recursion for it.

Use `Handled` when you intentionally process container payload yourself and do not want nested descent.

### Inspect Container Info Without Visiting

```rust,no_run
# use unretro::Loader;
# fn main() -> Result<(), unretro::Error> {
let info = Loader::from_path("archive.zip").info()?;
println!("{} {:?}", info.path, info.format);
# Ok(())
# }
```

### Best-Effort Diagnostics (`visit_with_report`)

```rust,no_run
use unretro::{EntryType, Loader, VisitAction};

# fn main() -> Result<(), unretro::Error> {
let report = Loader::from_path("archive.zip").visit_with_report(EntryType::Leaves, |_entry| {
    Ok(VisitAction::Continue)
})?;

if report.has_root_failures() {
    eprintln!("Root traversal failed");
}

if report.has_recoverable_diagnostics() {
    for d in &report.diagnostics {
        eprintln!("{:?}: {} ({})", d.code, d.message, d.path);
    }
}
# Ok(())
# }
```

Root-level failures and recoverable nested issues are separated in the report.

### Path and Data Lifetime Caveats

- `Entry::data` is borrowed and only valid during callback execution.
- Copy entry bytes if needed after callback returns.
- `path` is full virtual path; `container_path` is owning container path; `relative_path()` is path inside that container.

### Modification Times

`Metadata::modified` is an `Option<Timestamp>`: `seconds` since 1970-01-01 00:00:00 and a
`local` flag. Many retro formats record the wall-clock time of the machine that wrote
them, with no time zone; for those `local` is `true` and `seconds` is right as a calendar
date and time of day but not as an instant. With `local` false the value is Unix time
(UTC). The CLI does not print it; it is available to Rust and Python callers.

| Format | Source | `local` |
|:--|:--|:--|
| tar | header `mtime`, or the pax `mtime` record (fraction dropped) | no |
| cpio | header time | no |
| xar | `mtime` element (fraction dropped) | no |
| ZIP | Unix time field (`0x5455`), else NTFS (`0x000A`), else old Info-ZIP (`0x5855`), each from the central or else the local header; else the MS-DOS date and time | no / yes |
| gzip | `MTIME` of the first member; zero is "not set" | no |
| LHA / LZH | Unix or Windows time of an extended header, else the MS-DOS field | no / yes |
| ARJ | MS-DOS date and time; Unix time for archives written on Unix or NeXT hosts | yes / no |
| FreeArc | file time | no |
| ARC | MS-DOS date and time; RISC OS time stamp for Spark | yes / no |
| ZOO | MS-DOS date and time, with the stored [time zone](#zoo-archives) applied if there is one | yes / no |
| 7z | modification time (fraction dropped); zero is "not set" | no |
| Microsoft CAB | MS-DOS date and time | yes |
| InstallShield (`.Z`, cabinets) | MS-DOS date and time | yes |
| NSIS | file time in the script | no |
| Inno Setup | file time; UTC where the installer says so (from 4.0.10) | no / yes |
| Wise | MS-DOS date and time | yes |
| Windows Installer | MS-DOS date and time of the cabinet member | yes |
| RAR 1.5 to 4.x | file time | yes |
| RAR 5 | modification time of the file header or its time record | no |
| FAT | last write date and time | yes |
| ISO 9660 | recording date and time of the directory record, with its GMT offset applied | no |
| High Sierra | recording date and time (no offset is stored) | yes |
| UDF | modification time of the file entry; with a stored UTC offset it is applied | no / yes |
| HFS, MFS | modification date | yes |
| HFS Plus, HFSX | content modification date (a hard link has its target's) | no |
| StuffIt, CompactPro, PackIt, DiskDoubler, MacBinary, Installer VISE, Apple tomes | modification date | yes |
| StuffIt X | modification time in the catalog | no |
| AppleSingle, standalone AppleDouble | modification time of the File Dates entry | no |
| ADF | last change of the file header | yes |
| DMS | date in the name record of a file (FMS, DMS 2.04) | yes |
| UFS | i-node modification time | no |
| BFS | i-node modification time | no |
| Lisa FS | modification date of the file's hint entry; zero is "never" | yes |
| Descent 3 HOG | time in the directory; zero is "not set" | no |

Not set for: RAR 1.3/1.4 archives, bzip2, Zstandard, XZ/LZMA, Unix and Microsoft compress files, BinHex,
native resource fork entries, partitions and tracks of
partition tables and disc images (MBR, GPT, APM, RDB, NeXT labels, CUE/BIN, NRG), disk images
and texts in DMS archives (whose date is off by some hours), El Torito
boot images and the other game formats. Rock Ridge and Joliet do not change the ISO 9660
value. A date the container stores as zero or with fields out of range is not set.

### Unix Permissions and DOS Attributes

`Metadata::mode` is an `ls`-style string. It is set for TAR, cpio, xar, StuffIt X, UFS and BFS, for ZIP, ARJ, RAR and
7z files made on Unix, and for LHA and ZOO files that record permissions. The CLI shows it,
and applies it on extraction when asked to preserve permissions.

`Metadata::dos_attributes` holds the read-only (`0x01`), hidden (`0x02`), system (`0x04`)
and archive (`0x20`) bits. `Some(0)` means that the entry has none of them set, `None` that
the format does not say. It is set for FAT and CAB, for ZIP, ARJ, RAR and 7z entries made on
DOS, OS/2 or Windows, for RAR 1.3/1.4, and for LHA entries with an MS-DOS attribute header or a level 0
or 1 header from such a system. The CLI neither shows it nor applies it on extraction.
Neither value is derived from the other.

### Extended Attributes

`Metadata::extended_attributes` lists the named values that a file system keeps beside a
file's content, sorted by name, or is `None` when the file has none. It is set for BFS
(BeOS attributes). Each `ExtendedAttribute` has a `name`, the 32-bit `type_code` if the
format stores one, and the `value` as stored, with numbers in the byte order of the
volume:

```rust
let list = entry.metadata.and_then(|m| m.extended_attributes.as_deref());
for attribute in list.unwrap_or_default() {
    let kind = attribute.type_code_text(); // Some("MIMS")
    println!("{} {kind:?} {}", attribute.name, attribute.value.len());
}
```

They are not entries. The list is shared, so cloning a `Metadata` does not copy the
values. `FileAttributes::from(&metadata)` leaves them out, as no writer stores them. The
CLI lists them in `json` and stores them on extraction with
[`--preserve-attributes`](#extraction-semantics).

### CD-Text

`Metadata::audio` holds what a CUE/BIN or NRG image says about an audio track, as an
`AudioTags`: `track_number`, `title`, `performer`, `songwriter`, `composer`, `arranger`,
`message`, `isrc`, `genre` and `date` of the track, and `album`, `album_performer` and
`catalog` (the UPC/EAN) of the disc. It is `None` for data tracks and for discs without text.

```rust
if let Some(tags) = entry.metadata.and_then(|m| m.audio.as_deref()) {
    println!("{:?} by {:?}", tags.title, tags.performer.as_ref().or(tags.album_performer.as_ref()));
}
```

- Sources: the commands of a cue sheet (`TITLE`, `PERFORMER`, `SONGWRITER`, `COMPOSER`,
  `ARRANGER`, `MESSAGE`, `GENRE`, `CATALOG`, `ISRC`, `REM GENRE`, `REM DATE`,
  `REM COMPOSER`), then the CD-TEXT file it names with `CDTEXTFILE`; in an NRG image the
  CD-TEXT, then the codes of its track list.
- The title is part of the entry name (`track02 - Title.wav`), with characters that file
  names cannot have replaced by `_`. Title, performer, album, genre, date, message and
  track number are also in the WAV file, in a `LIST`/`INFO` chunk behind the samples.
- CD-TEXT is read from the first language block in ISO 8859-1 or ASCII. Japanese (MS-JIS)
  blocks are not decoded.
- `json` listings have the values in an `audio` object; other listings show performer and
  title.

See [docs/cdtext/](cdtext/README.md).

### Creation Times, Finder Flags and Empty Folders

`Metadata::created` is an `Option<Timestamp>` like `modified`. It is set for FAT, 7z, HFS, MFS,
HFS Plus and HFSX, StuffIt, StuffIt X, CompactPro, PackIt, DiskDoubler, Installer VISE, Apple tomes, MacBinary, AppleSingle and files with an
AppleDouble sidecar that holds dates. It has the same `local` flag as `modified` in the
table above; a sidecar's dates are UTC. FAT stores it to the odd second, unlike `modified`. A sidecar's modification time is used only when the
archive has none.

`Metadata::finder_flags` is the 16-bit Finder flags word (`macintosh` feature), as stored:
HFS, MFS, HFS Plus, StuffIt, StuffIt X, CompactPro, PackIt, DiskDoubler, Installer VISE, Apple tomes, xar, BinHex, MacBinary, AppleSingle and AppleDouble.
Flags without any bit set are `None`. MacBinary I stores only the high byte.

`VisitReport::empty_directories` lists the full paths of the folders in which nothing is
stored, for ZIP, TAR, cpio, xar, LHA/LZH, ARJ, RAR, 7z, StuffIt, StuffIt X, CompactPro, DiskDoubler, Installer VISE, ARC and FAT. Files that could not
be read, links and devices count as contents. The folders are not visited as entries. With
a path filter, only folders equal to or below it are listed. The list may be incomplete
when a `ContainerEntriesSkipped` diagnostic says so: a damaged archive or an incomplete
volume set may list none, and the paths of one traversal are limited to 16 MiB.
In LHA, ARJ and RAR, as in ZIP, TAR, cpio and xar, folders whose names differ only in case are told
apart; an edit refuses to delete either of two such folders with `Ambiguous`, except in
ZIP, TAR, cpio and xar.

Empty files on FAT volumes are entries with no data.

`Metadata` and `VisitReport` are `#[non_exhaustive]` since 0.5: build `Metadata` with
`Metadata::new()` and its `with_*` methods, start a `VisitReport` from its `Default`, and
end patterns for either with `..`.

## Classic Mac Resource Forks

Every resource is yielded as `<owner>/..namedfork/rsrc/<TYPE>/<name>` (or `<TYPE>/#<id>`
with `with_numeric_identifiers(true)` / `--numeric`). `<TYPE>` is the 4-character code,
or `0xXXXXXXXX` when it is not printable ASCII. `<owner>` depends on where the fork lives:

| Source | `<owner>` | Example resource path |
|---|---|---|
| MacBinary / AppleSingle / archive / HFS file `app` | the file | `app.sit/app/..namedfork/rsrc/CODE/#1` |
| AppleDouble sidecar (`._app`, `__MACOSX/<dir>/._app`) next to `app`, in an archive or a plain directory | the data file `app` | `dir/app/..namedfork/rsrc/CODE/#1` |
| Standalone AppleDouble with a valid resource fork (`app.rsrc` from `unar -k visible`, or a `._app` with no companion) | the AppleDouble file itself | `dir/app.rsrc/..namedfork/rsrc/CODE/#1` |
| Bare resource-fork file (`app.rsrc`) | the fork file itself | `dir/app.rsrc/..namedfork/rsrc/CODE/#1` |
| Native macOS fork of `app` | the file | `app/..namedfork/rsrc/CODE/#1` |

Notes:

- A paired sidecar is hidden; its companion gets the sidecar's type/creator in `metadata`
  and its resource fork. A sidecar is paired only when traversing the archive or
  directory that contains both files; opening the data file on its own does not pick up
  its sidecar.
- Beside `app` a sidecar is `._app`, or else `__MACOSX/<dir>/._app`; the first that exists
  counts, even if it is no AppleDouble file. In most archives its name may differ in case, and
  in `.` segments such as `./._app`, while only one sidecar and one owner fit. A file below
  `__MACOSX/` is not described by the `._` files there, which belong to the files outside.
- A sidecar fork with no resources (the 286-byte placeholder macOS writes on volumes
  without native forks) is not a fork: the companion gets type/creator only, and no
  `..namedfork/rsrc` entry.
- A sidecar's resources sit one nesting level below the `..namedfork/rsrc` entry, as for
  every other fork, so they need the same `max_depth` headroom.
- A standalone AppleDouble yields the container entry `<file>/..namedfork/rsrc`, which
  carries the Finder type/creator, then the resources. Python iteration yields leaves
  only, so that metadata is visible to Rust `EntryType::All`/`Containers` visitors.
- AppleDouble is detected by magic `00 05 16 07` with version `0x00010000` or
  `0x00020000`; such a file is never treated as MacBinary. A standalone AppleDouble
  is a container only if its resource fork passes the strict validation used for bare
  forks (below), which requires at least one resource. Otherwise it is a plain leaf, so
  its bytes are still listed and extracted. Such Finder-info-only sidecars are hidden
  instead when they belong to a directory in a plain directory tree, or sit under a
  Finder zip's `__MACOSX/`.
- Each fork is yielded once. When a file has both a native fork and a sidecar (macOS
  synthesizes the native fork from `._name` on FAT/exFAT/SMB volumes), the native fork
  wins and the sidecar still supplies type/creator.
- A bare resource fork has no magic. Without a `/..namedfork/rsrc` path it is detected
  only if it passes strict structural validation (header, map, type list, reference
  lists, name list and every resource's length prefix in bounds, data and map not
  overlapping, at least one resource), and it is probed after every other format.
  The file is a `ResourceFork` container that yields one container entry,
  `<file>/..namedfork/rsrc` (same bytes), which is the `container_path` of its resources.

## StuffIt Archives

Requires the `macintosh` feature (`ContainerFormat::StuffIt`). Decoded natively, also in
`no_std` and `wasm32` builds; the reader was written from the format specification in
[docs/stuffit/](stuffit/README.md).

- Classic (`SIT!`, StuffIt 1.x to 4.x) and StuffIt 5 archives, detected at offset 0 by
  structural checks rather than the signature alone. Encrypted
  forks and segmented archives are not supported. StuffIt X (`.sitx`) is a
  [format of its own](#stuffit-x-archives).
- Compression methods 0 (stored), 1 (run-length), 2 (LZW), 3 (Huffman), 13 (LZ77 with
  Huffman codes), 14 (raw deflate stream) and 15 (Arsenic).
- A classic `ST46` installer stays an ordinary file when its archive is complete
  and every nonempty fork matches the known unsupported single-block method-14
  framing. Detection checks the framing without inflating the forks. A mixed or
  uncertain layout remains a container, so later readable forks are available.
- Files are yielded as `<archive>/<folder>/.../<name>` with the data fork as the entry
  data, followed by `<file>/..namedfork/rsrc` when the resource fork holds a resource
  map. Each stored name is one path component: `/`, `\`, `:` and control characters in
  it become `_`, an empty name or `.` becomes `_`, and `..` becomes `__`. Folders
  themselves are not yielded.
- Every fork must decode to exactly its declared length and match its checksum (CRC-16
  in the entry header; the CRC-32 of the stream for method 15). A file whose data fork
  is encrypted, corrupt, truncated, of an unsupported method or over the output limit
  is left out; with an unreadable resource fork only that fork is left out. All unpacked
  forks of one archive together may not exceed 1024 times the archive size (at least
  16 MiB). An entry list that ends early (damaged links, entries that overlap, a
  truncated archive) keeps the entries found so far. In all these cases every readable
  file is still yielded and the traversal reports one recoverable
  `ContainerEntriesSkipped` diagnostic.

## CompactPro Archives

Requires the `macintosh` feature (`ContainerFormat::CompactPro`). Decoded natively, also
in `no_std` and `wasm32` builds.

- Detected at offset 0 by structural checks (the marker byte, a directory offset inside
  the file, a plausible entry count and first name), not by the `.cpt` extension alone.
- Both fork encodings are read: run-length only, and run-length with LZH. The
  `compression_method` metadata is `rle` or `rle+lzh`, or `data:<m>, rsrc:<m>` when the
  two forks differ; the Finder type and creator are reported as well.
- Files are yielded as `<archive>/<folder>/.../<name>` with the data fork as the entry
  data, followed by `<file>/..namedfork/rsrc` when the resource fork holds a resource
  map. Folders themselves are not yielded.
- When both forks decode, their combined CRC-32 must match. Encrypted files, files
  with an unreadable data fork, and files with a mismatched CRC are skipped. If only
  the resource fork fails, the data fork is yielded. The recoverable
  `ContainerEntriesSkipped` diagnostic counts data forks salvaged without a verifiable
  combined CRC. The reader does not check the directory CRC.
- Segmented archives are read through their last segment, the only one that holds the
  directory; it opens as `ContainerFormat::CompactPro` and lists every file of the set.
  The earlier segments are looked up next to it, on disk or in the same archive or
  volume, by replacing the segment number in its name: `Name.cpt.#3` reads
  `Name.cpt.#2` and `Name.cpt.#1`, `Name.#3.cpt` reads `Name.#2.cpt` and `Name.#1.cpt`,
  and `Name.cpt.3` reads `Name.cpt.2` and `Name.cpt.1`. A first segment that kept the
  plain name (`Name.cpt` beside `Name.cpt.#2`) is found too, also when it is wrapped in
  MacBinary, as self-extracting first segments often are. A file is taken only when its
  header carries the expected segment number and the set's identifier, so a renamed
  file of another set is not mixed in.
- An earlier segment that the next segment beside it reads is not listed on its own. A
  file whose data lies in a segment that is not found is left out and reported as
  `segment N of M is missing`; files stored wholly in the segments at hand are still
  read. An earlier segment opened directly is not recognised, as it has no directory.
- Limits: all forks of one archive together may unpack to at most 2048 times the
  archive length (of all its segments), and to at least 16 MiB; forks beyond that are
  left out the same way.

## StuffIt X Archives

Requires the `macintosh` feature (`ContainerFormat::StuffItX`). The format is described in
[stuffitx/README.md](stuffitx/README.md).

- Detected by `StuffIt!` and a well-formed first element, whatever the file is called, also
  within the first 4 MiB of a Windows program (self-extracting archives). MacBinary, BinHex
  and AppleSingle wrappers are opened first.
- Compression methods: stored, Brimstone (PPMd), Cyanide, Darkhorse, deflate, Blend, scrambled
  and Iron. The recompression of JPEG and PNG images is not supported.
- Filters applied before compression: x86 and M68k programs, TIFF images and worksheets of
  Excel 2. The one for English text needs a
  word list (CRC-32 `FB1DCFD5`) that is not part of this crate, as its licence is unclear;
  files packed with it are reported and left out. Others were never
  seen and are not supported.
- Solid archives, archives that were added to (several catalogs) and archives with recovery
  data ("redundancy") are read. The recovery data is not used to repair damage.
- Files are left out, with a diagnostic, if they are encrypted, use an unsupported method or
  fail the CRC-32 of the stream they are in. In a solid archive this concerns all files of the
  stream. If only the resource fork cannot be read, the data fork is still listed. When the
  catalog is encrypted too, files are named `unnamed-<number>`.
- Type, creator, Finder flags, permissions, and creation and modification times (UTC) are kept.
  File and archive comments are ignored, and so are the thumbnails that StuffIt 2009 and later
  store with images.
- Symbolic links are listed as files that hold the path of their target.
- Limits: the files of one archive may together unpack to at most 1024 times its length, at
  least 16 MiB and at most 4 GiB. Damaged streams and catalogs count with what was unpacked of
  them, not with the length they state. At most about a million files and folders are listed,
  and sorted blocks (Cyanide, Iron) above 64 MiB are refused.
- The text-encoded variant (`StuffIt?`) is recognized but not supported.
- StuffIt X archives [can be edited](#editing-stuffit-x-archives), also inside MacBinary, BinHex and
  AppleSingle files.

## PackIt Archives

Requires the `macintosh` feature (`ContainerFormat::PackIt`). The format is described in
[packit/README.md](packit/README.md).

- Stored (`PMag`) and Huffman coded (`PMa4`) members are read, with both forks, Finder type,
  creator and flags, and times. The format has no folders. One checksum covers both forks
  of a member; a member that fails it is left out and reported.
- Encrypted members (`PMa5`, `PMa6`) are reported, not decrypted. Their length is unknown,
  so the listing ends there.
- Detected by the marker and checksum of the first member. An archive that begins with an
  encrypted member has nothing to check, so it is only recognized with the extension `.pit`
  or the Finder type `PIT `.
- An archive without members, only an end marker, opens as an empty archive.
- PackIt archives [can be edited](#editing-archives), also inside MacBinary and BinHex files:
  add, replace and delete files and their resource forks, and set type, creator, Finder flags
  and dates.
  - A replaced file keeps its method, name and dates; other members are copied byte for byte.
    A coded member is packed again as a whole when a fork or an attribute changes. New files
    are Huffman coded if the archive has a coded member, else stored, as the first version of
    PackIt reads only stored ones.
  - New names have 1 to 63 Mac Roman characters without `/`, `:`, `\` or control characters.
    There are no folders, so a path with a folder and `add_directory` are refused.
  - A member whose name has a `/` is found under the name that readers show, with `_`; the
    stored name stays. Members that share a name can be neither replaced nor deleted.
  - Dates are local times from 1984 to 2040; readers take earlier ones for a clock that was
    not set. New files have no dates unless they are given.
  - A member that fails its checksum can be deleted or kept, not changed. Archives that are
    cut off, damaged elsewhere, or hold encrypted members are not edited.
  - An archive with other bytes behind its end marker must keep one file, or nothing would
    tell what it is. The commit fails otherwise.

## DiskDoubler Files

Requires the `macintosh` feature (`ContainerFormat::DiskDoubler`). The format is described
in [diskdoubler/README.md](diskdoubler/README.md).

- Compressed files of DiskDoubler and AutoDoubler, combined archives (`DDAR`, and `DDA2` of
  DiskDoubler Pro) with their folders, and the self-expanding forms of all three are read,
  with both forks and Finder metadata. The program of a self-expanding file is in its
  resource fork. The format is told by a checked header, whatever the file is called: the
  extension `.dd` alone means nothing, as raw disk images use it too.
- A compressed file stores no name. Its one entry is named after the file, without a final
  `.dd` or `.sea`. The outermost folder of a `DDA2` archive has the name of the archive and
  is not listed. Folders nested more than 100 deep are reported and not listed; their
  contents appear higher up.
- All compression methods but number 3 are read, and both kinds of delta coding. Method 3,
  of which only the name is known, is reported as unsupported. No real file is known for
  methods 3, 4 and 5.
- Every checksum is verified. A file whose data fork is damaged is left out and reported; of
  one whose resource fork is damaged only the data fork is listed, or nothing if that is
  empty. Forks that a single file or `DDA2` archive holds uncompressed under a file header
  have no checksum.
- Split files are joined. Any part opens the set; the others are found beside it by the last
  number in the name (`Name.1`, `Name.01`, `Name.dd.1.hqx`), on disk or in the parent
  container. The set has one entry, the joined file with its resource fork and Finder
  metadata, which is opened in turn if it is an archive. In a folder or archive with all
  parts, only the first one is listed. The parts may each be in BinHex, MacBinary or
  AppleSingle. Every part must have a correct checksum. If one is missing or damaged,
  the set is reported and its parts are listed as the files they are, out of their
  wrappers. A bare part opened by itself then lists nothing.
- Parts inside StuffIt and CompactPro archives are not joined.
- DiskDoubler files and archives [can be edited](#editing-archives), also inside other
  containers. In `DDAR` and `DDA2` archives files, their resource forks and empty folders can
  be added and deleted. A single compressed file holds exactly one file: both forks can be
  replaced, and the resource fork added or deleted, but no second file added. Type, creator,
  Finder flags and dates can be set in all forms.
  - A replaced fork keeps its method and delta coding, for the methods 0, 1, 2 and 6 to 10.
    Forks of methods 3 to 5 can be kept or deleted, not replaced. A fork that was
    empty gets the method of the other fork. Files that an archive holds uncompressed stay
    so; everything untouched is copied byte for byte.
  - New files get the method that most forks of the archive have, or are stored if that does
    not make them smaller or the archive has no compressed file. New names have 1 to 31
    Mac Roman characters without `/`, `:`, `\` or control characters. Folders nest at most
    100 deep.
  - Dates are local times from 1984 to 2040; readers take earlier ones for a clock that was
    not set. New files have no dates unless they are given, and new folders have none.
  - A `DDAR` file that fails the checksum of its record can be deleted or kept, not changed.
    An uncompressed file in such an archive cannot become one that readers would take for a
    compressed file; the commit fails.
  - The index at the end of forks of methods 6 and 9 counts from the start of the archive in
    some `DDA2` archives. It is then made again when its file moves, also in files that are
    not edited themselves. All other bytes of those stay the same.
  - Self-expanding files, recognized by a program in the resource fork, and the parts of split
    files are read-only. The fork is looked for in the container around the file and, on
    macOS, in the file on disk; if it cannot be read, the file is refused. So are archives that are cut off, have a broken record or other
    bytes between records, and `DDA2` archives without a matching table of contents. The
    data fork of a self-expanding file on its own cannot be told from an archive.

## Installer VISE Archives

Requires the `macintosh` feature (`ContainerFormat::InstallerVise`), decoded natively (also in
`no_std` and `wasm32` builds). It covers the archives inside installers made with MindVision's
Installer VISE for the Macintosh, 1992 to about 2010. The formats are specified in
[vise/](vise/).

| Container | Found in | Versions |
|---|---|---|
| `SVCT` | installer applications, `Segment.2` and other extra disks, `Installer.data` in Mac OS X bundles | 0001 to 030E, 0A00, 0A50, 0B00 |
| `VISE` | `.vct` files next to an installer, small self-extractors | 4 and 2 |

These are the versions of the format, not of the product. Files of versions 0203, 0204, 0205
and 0309, and of any later one, are left as plain files.

- Detection is by content, in the data fork. Names and Finder types do not matter.
- Paths are those of the folders the author packed: `Docs/Read Me`, with the resource fork as
  `Docs/Read Me/..namedfork/rsrc`. Where an installer would put a file is not interpreted.
  Alternatives for different systems can share a path; each is listed.
- Names are decoded as MacRoman, also in Japanese installers, where they come out garbled.
  Long names of Mac OS X installers are UTF-8.
- Steps of an installer other than files (messages, scripts, aliases) are not listed.
- Files that an installer takes from its disc or the network have no data in the archive. They
  are counted in the report, not listed. An archive that has no other files (a web installer or
  a project file, `in.as`) is not opened but left as a plain file.
- Type, creator, Finder flags, and creation and modification times without a time zone are
  kept. The compression method is `deflate` or, in `VISE` files, `lz77+huff`.
- `SVCT` archives store a CRC-32 over both forks of a file. A file that fails it is left out.
  `VISE` archives have no checksum, so damage there can go unnoticed.
- An archive in several parts opens through part 1, which has the file table. Later parts are
  searched for next to it, by the usual names (`Segment.2`, `Segment2`, `Disk2.dat`,
  `<name> Part 2`, `<name>.2`, or the number 1 in the name replaced), and by these names and
  the installer's own in the folder `Disk 2` beside its folder, or in one whose name differs
  only in the number (`Tools Disk 1`, `Tools Disk 2`). On disk
  they must be regular files, not symbolic links, and may total 4 GiB. A missing part leaves
  out only the files that need it. A later part without its part 1 is a plain file. In folders
  and archives, later parts are listed again as plain files unless the `dos` feature is
  enabled as well.
- The application in a Mac OS X bundle (`Contents/MacOSClassic/<name>`) reads its data from
  `Contents/InstallerData/Installer.data`.
- The search for parts ends after eight in a row that are missing.
- In-memory input has no neighbors, so only the part given is read.
- Files are decoded while the archive is visited and are not kept.
- Limits: the files of one archive together may unpack to at most 2048 times its length (of all
  its parts), at least 16 MiB and at most 4 GiB; what lies beyond is left out. All parts are
  held in memory. The archive is read-only.
- Updater VISE patches hold differences between versions of a program, not files. They are
  plain files here.
- Encryption was never seen and is not detected; an encrypted file would fail its CRC check.
- Installer VISE for Windows is a different format and is not supported.

## Apple Installer Tomes

Requires the `macintosh` feature (`ContainerFormat::AppleTome`). Decoded natively, also in
`no_std` and `wasm32` builds. The format is specified in [tome/README.md](tome/README.md).

- The archives of Apple's Installer 4 (InstaCompOne archives), used by System 7.5 to Mac
  OS 9.1 and by Apple and third-party installers of 1993 to 2001. They are called `Tome`,
  `Installation Tome`, `<name>.cmp` or `<name> Archive`. Detected by the first 36 bytes and
  the first catalog record, not by name or Finder type. Version 1, the only one known, is
  read.
- File archives, in the data fork of a tome, list each file as `<tome>/<name>` with Finder
  type, creator, flags and both dates, followed by `<file>/..namedfork/rsrc` when it has a
  resource fork. The format stores no folders; only the installer script knows them.
- Resource archives, in `part` resources of a tome's resource fork, list each resource as
  `<tome>/..namedfork/rsrc/part/#<n>/<TYPE>/<name>`, or `#<id>` without a name or with
  `--numeric`. The outer resource stays in the path because fonts often share type and ID.
- All three segment types are read: raw, general and text. `compression_method` is
  `stored` or `instacompone`, or `data:<m>, rsrc:<m>` when the two forks differ.
- Each tome of a numbered set is complete by itself. Pieces of files that were split before
  packing (type `splt`, creator `heyu`) are listed under the name of the whole file in each
  tome and reported, but not joined: their order is only in the installer script. A piece of
  a resource fork is the plain file `<name>.rsrc`.
- Checksums of all forks and of the catalog are verified. A damaged or truncated fork is
  left out alone; a wrong catalog checksum is only reported. Both appear in the recoverable
  `ContainerEntriesSkipped` diagnostic.
- Names are decoded as Mac Roman, as the character set is not recorded; Japanese, Cyrillic
  and Central European names come out garbled. `/`, `:` and control characters become `_`,
  so the invisible icon file is `Icon_`.
- Files are decoded one at a time while the tome is visited and are not kept; the tome
  itself is held in memory. All forks together may unpack to 1024 times the size of the tome
  (minimum 16 MiB), and lookups by name to as much again. Tomes are read-only.

## HFS Plus and HFSX Volumes

Requires the `macintosh` feature. HFS Plus and HFSX open as `ContainerFormat::Hfs`, like
HFS and MFS; there is no separate format value.

- Detected by the volume header signature and version at byte 1024 of the volume: `H+`
  version 4 (HFS Plus) or `HX` version 5 (HFSX). The volume is found wherever an HFS
  volume is: a bare image, behind a DiskCopy 4.2 header, in a DART image, in a partition
  of an Apple Partition Map, in a UDIF or NDIF disk image, in a raw
  2352-byte CD sector dump, and embedded in an HFS wrapper volume. For a wrapper the
  embedded volume is presented, not the wrapper's own stub files.
- UDIF images (`.dmg`) may be unpartitioned or carry an Apple Partition Map or a GUID
  partition table; the first HFS/HFS Plus partition is presented. Stored, zero-fill, ADC,
  zlib, bzip2, LZMA and LZFSE (`ULFO`) chunks are decoded; images with LZFSE chunks
  cannot be edited. An unpartitioned image can also contain an MFS volume. A GUID-partitioned image without the UDIF trailer
  opens as `ContainerFormat::Gpt` (`dos` feature) with the volume as a partition entry.
- DiskCopy 4.2 images (HFS, MFS and HFS Plus alike) are recognised by the whole header,
  not by its `01 00` magic alone: a name length of at most 63, a data size that is a
  non-zero multiple of 512, a tag size of 0, 12 or 20 bytes per block, and a file that
  holds header, data and tags and is less than 2048 bytes longer. The checksums are not
  verified. The volume is the data bytes only; tag bytes and padding are not part of it.
  A truncated image does not open. A Lisa disk in a DiskCopy 4.2 image opens as
  `ContainerFormat::LisaFs` when the `lisa` feature is enabled; see "Apple Lisa Disk
  Images".
- DART images (disk kinds 400K, 720K, 800K and 1440K; fast, best and uncompressed chunks)
  of a disk with an HFS, MFS or HFS Plus volume are decoded when the `lisa` feature is
  enabled as well, which holds the DART decoder; with `macintosh` alone they are not
  recognised. They are detected by content. A chunk that does not decode fails the open;
  the checksums, which DART keeps in the resource fork, are not verified.
- Hybrid ISO 9660 / HFS Plus discs open as HFS, as hybrid HFS discs do, or as
  `ContainerFormat::Apm` with the volume as a partition entry when they carry an Apple
  Partition Map. With the `dos` feature the ISO 9660 volume of such a disc is listed as
  one more partition, `iso9660.img`; see "Toast Images".
- Names are converted from the stored UTF-16 to UTF-8 as stored: decomposed, without
  normalisation. An unpaired surrogate becomes U+FFFD. `/` (a `:` typed in the Finder
  shows as `/` in POSIX and is stored that way), `:` and control characters in a name
  are replaced by `_`, as for HFS. On HFSX, names that differ only in case are separate
  entries; see [extraction](#extraction-semantics) for what happens on a case-insensitive
  filesystem.
- Forks: the data fork is the file entry and a non-empty resource fork is
  `<file>/..namedfork/rsrc`, as for HFS. Finder type and creator are in the entry
  metadata. Forks with more than eight extents are read through the extents overflow
  file.
- Hard links: every link is an entry with the content and the Finder type and creator of
  its target (the indirect node file). The content is held once however many links name
  it. All links together may yield up to 1024 times the volume size (at least 16 MiB,
  at most 4 GiB); links beyond that are left out and reported.
- Transparent compression (decmpfs, as written by `ditto --hfsCompression` and by macOS
  for system files): such files are entries with their unpacked content, packed with
  zlib, LZVN or LZFSE or stored. A resource fork that holds the packed content is not
  listed. All compressed files together may yield up to 64 times the volume size (at
  least 16 MiB, at most 4 GiB). Files beyond that, damaged ones and those of another
  type (LZBITMAP, for example) are left out and reported. See
  [docs/hfsplus/decmpfs.md](hfsplus/decmpfs.md).
- Not listed: the private metadata directories that hold link targets, `.journal` and
  `.journal_info_block` of a journaled volume, symbolic links, device nodes, FIFOs and
  sockets. Folders are not entries. A file whose forks are both empty is an entry of
  0 bytes, on HFS and MFS volumes too.
- Not supported:
  - Journal replay. The volume is read as it is on disk, so an image of a volume that
    was not unmounted cleanly can show the state before its last changes.
  - Extended attributes other than the one for transparent compression, and directory
    hard links.
  - Encrypted disk images.
- Damage: a fork whose extents leave the image is cut short. Left out are files with a
  fork inside the volume header, the catalog file or the extents overflow file, hard
  links without a target, compressed files that cannot be unpacked, and files whose path exceeds 1024 UTF-8 bytes. Every other
  file is still yielded and the traversal reports one recoverable
  `ContainerEntriesSkipped` diagnostic. A volume whose forks add up to more than twice
  its size, or whose catalog file is unreadable, fails to open.

## Apple Partition Map Disk Images

Requires the `macintosh` feature (`ContainerFormat::Apm`).

- Detected by the `ER` driver descriptor at byte 0 and a `PM` partition map with at
  least one listed partition that starts inside the image. The map is read with
  512-byte blocks or with the block size the driver descriptor declares, whichever
  holds its first entry (some CDs declare 2048-byte blocks around a 512-byte map). Raw
  2352-byte CD sector dumps are converted to user data first, and so are images of
  2056- or 2336-byte CD-ROM XA sectors (see "Toast Images").
- Probed before HFS: an image that used to open as its first HFS partition now opens
  as its partition map, and the volume's files are one level deeper, under the
  partition entry.
- Every partition is one entry holding the partition's bytes, and is then opened by
  its content (HFS, HFS Plus, BFS, ISO 9660, ...), not by its type string. Partitions
  of type `Apple_partition_map`, `Apple_Free`, `Apple_Void` and `Apple_Scratch` are not
  listed; driver and patch partitions are.
- An entry is named after the partition's name in the map when that name is printable
  ASCII without `/`, `\` or `:` and no other listed partition has it (compared without
  regard to case); otherwise, and always with `numeric_identifiers`, it is `p<n>.img`,
  where `n` is the zero-based position in the map.
- A partition that reaches past the end of the image is cut off there. A partition of
  zero length, one that starts at block 0 or past the end, and one that shares bytes
  with an earlier listed partition are left out, without a diagnostic. Maps declaring
  more than 128 entries are not recognised.
- A partitioned disk inside a UDIF (`.dmg`) or NDIF disk image, or behind a DiskCopy
  4.2 header, is listed the same way. `detect_format` still reports such a file as
  `ContainerFormat::Hfs` (the wrapper is recognised without decoding it); opening it
  gives a container whose `info().format` is `ContainerFormat::Apm`. A UDIF image with
  a GUID partition table, or with a bare volume, opens as `Hfs` as before.
- Exception: a wrapped image that decodes to more than 1032 times the size of its file
  (at least 16 MiB) is nearly all zero-fill; it opens as `Hfs`, presenting its first
  HFS partition, because only that reader avoids committing memory for zero-fill.

## MBR Disk Images

Requires the `dos` feature (`ContainerFormat::Mbr`).

- Each partition is one entry holding its bytes. It is named after its FAT, ISO 9660 or
  UDF volume label; without one, or with `with_numeric_identifiers`, the four slots of
  the partition table are `p0.img` to `p3.img`. A label that an earlier partition has as
  well, or that looks like `p4.img`, is not used either.
- The logical drives of extended partitions (types 0x05, 0x0F and 0x85) follow the
  primary partitions as `p4.img`, `p5.img`, ... in the order of their chain of boot
  records. The extended partition itself is not an entry.
- An extended partition stored as a file of its own opens in the same way: its first
  drive is `p0.img`, the next ones are `p4.img`, `p5.img`, ...
- A chain ends at a missing boot record, at a loop and after 256 records. That, and a
  partition behind the end of the image or cut off by it, a logical drive that overlaps
  another partition (left out), or a partition that runs
  over a boot record of the chain, is reported as
  `ContainerEntriesSkipped`; the rest stays readable. The number of a drive that is left
  out is not given to another one.
- Editing uses the names `p0.img`, ... and refuses disks with such damage.

## ISO 9660 CD-ROM Images

Requires the `dos` feature (`ContainerFormat::Iso9660`).

- Detected by a `CD001` primary volume descriptor at sector 16, in cooked 2048-byte
  images and in raw 2352-byte sector dumps (MODE1 and MODE2/XA `.bin`/`.img`). Images
  of 2056- or 2336-byte CD-ROM XA sectors (no sync pattern or header) are read through
  their user data when nothing else claims the file; see "Toast Images".
- Probe order: HFS (hybrid Mac discs), FAT, GPT and MBR are tried first and keep
  winning, so isohybrid images open as their partition table. A hybrid Mac disc lists
  its ISO 9660 volume as the partition `iso9660.img` beside the Macintosh side (see
  "Toast Images").
  A Nero NRG image is tried
  before all of them (see "Nero NRG Images"). A UDF bridge disc (ISO
  9660 and UDF over the same files) opens as ISO 9660; see "UDF Disc Images".
- Names: Rock Ridge `NM` names are used when present (including `CL`/`RE` relocated
  directories; symlinks and device nodes are not listed); otherwise the Joliet tree;
  otherwise plain ISO names with the `;1` version and a trailing `.` removed. Rock
  Ridge entries without `NM` names (as `hdiutil makehybrid` writes them) do not keep
  the Joliet tree from being used. A disc whose Rock Ridge names are not valid UTF-8
  uses its Joliet tree instead, if it has one. Plain names are presented in lower
  case, like FAT short names. A `/` inside a name is replaced by `_`.
- Multi-extent files are joined. Associated files (flag `0x04`) are not listed.
- High Sierra: a volume with `CDROM` at byte 9 of sector 16 (the May 1986 working
  paper that preceded ISO 9660) is read with the High Sierra descriptor and directory
  record layouts. Names are presented like plain ISO names. Rock Ridge, Joliet, boot
  catalogs and later sessions are not looked for on such a volume.
- El Torito: the boot images named by the boot catalog are listed as extra entries
  under the reserved directory `..eltorito/` at the disc root, as `<n>.img` with `n`
  counting the catalog's entries from 0 (the default entry first, then the section
  entries; an entry that is not listed keeps its number). The boot catalog itself is
  not listed, unless the writer also recorded it as a file. Sizes:
  - floppy emulation: 1,228,800, 1,474,560 or 2,949,120 bytes (1.2 MB, 1.44 MB,
    2.88 MB);
  - hard disk emulation: the extent covered by the partition table in the image's
    first sector;
  - no emulation: the catalog's sector count times 512. An entry with sector count 0
    names no image and is not listed.

  An image that is a file already listed is not listed twice: same start sector, and
  the file's length, rounded up either to the 512-byte sectors the catalog counts in
  or to a whole logical block (as xorriso records a no-emulation boot file), equals
  the image's. A no-emulation image that starts where a longer listed file starts is
  not listed either: its sector count only says how much of that loader the BIOS reads
  (isolinux records four sectors). A boot image hidden from the presented tree but recorded in the other
  one (primary or Joliet) is listed under `..eltorito/`. The catalog's validation
  entry must have its key bytes and a zero checksum, otherwise no boot image is listed.
- Multi-session: when one image file holds several sessions, the tree of the last
  session is presented; its directories already include the files of earlier sessions
  that were kept. There is no table of contents in a plain image, so a later session
  is looked for only at sector-aligned positions past the previous session's volume
  space, and is accepted only if its root directory lies in that session and its `.`
  record points back at it under addressing from the start of the image. An ISO file
  stored inside the first session is therefore not taken for a session. At most 99
  sessions are followed.
  - A later session's data track on its own (as a CUE sheet with one file per track
    hands it out) opens too, but only the files recorded in that track can be read;
    files kept from earlier sessions are left out and reported.
  - An image from which the gaps between sessions were removed does not hold together
    under absolute addressing; its first session is presented.
- Not supported: CD audio tracks, interleaved files, High Sierra volumes with
  descriptors other than the standard file structure descriptor, boot catalog
  metadata (platform, load segment, selection criteria), and separate access to
  earlier sessions.
- Files that cannot be read (interleaved mode, extents outside the image, directory
  loops, nesting deeper than 32 levels, output above twice the image size) and boot
  images that do not fit in the disc image, have no partition table to take a size
  from or use an unknown emulation type are left out; every readable file is still
  yielded and the traversal reports one recoverable `ContainerEntriesSkipped`
  diagnostic.

## UDF Disc Images

Requires the `dos` feature (`ContainerFormat::Udf`, extension `.udf`).

- Detected by an `NSR02` or `NSR03` descriptor in the volume recognition sequence at
  byte 32768, an anchor volume descriptor pointer at sector 256, N-1, N-257 or 512,
  and a root directory that can be reached through the main or the reserve volume
  descriptor sequence. Cooked images with logical blocks of 2048, 512, 1024 or 4096
  bytes, and raw 2352-byte sector dumps (2048-byte blocks only).
- Bridge discs: an image that also has an ISO 9660 volume keeps opening as
  `ContainerFormat::Iso9660`, whatever its extension. UDF is chosen when there is no
  ISO 9660 volume, when that volume has no root directory to read (neither the primary
  nor the Joliet root is where its descriptor says), or when the UDF partition is
  marked write-once, rewritable or overwritable: packet writers (DirectCD, InCD) keep
  the files in such a volume and leave an ISO 9660 one that holds only their reader
  software. HFS, FAT, GPT and MBR are tried before both.
- Revisions 1.02 to 2.60: file entries and extended file entries, ICB strategy 4,
  indirect entries, short, long and extended allocation descriptors, data embedded in
  the ICB, continuation extents, and unrecorded or sparse extents, which read as
  zeros.
- Partitions: physical (type 1); virtual (UDF 1.50 write-once media, with the VAT in
  the 1.50 or the 2.00 layout; the newest table is found by searching back from the
  end of the image); sparable (UDF 1.50, with its sparing table); metadata (UDF 2.50,
  with the mirror file standing in for unreadable blocks of the main file).
- Names are converted from OSTA compressed Unicode (8-bit and 16-bit) to UTF-8 as
  stored; an unpaired surrogate becomes U+FFFD and a `/` inside a name is replaced by
  `_`. The volume label is the logical volume identifier, or the name in the VAT of a
  UDF 2.00 write-once volume.
- Hard links to files are entries with the same content. Empty files are listed.
- Not listed: directories as such, symbolic links, device nodes, FIFOs and sockets,
  deleted entries, the parent entry, and the `Non-Allocatable Space` list of a UDF
  1.50 sparable volume.
- Not supported:
  - Named streams and extended attributes; only the main data stream is read.
  - ICB strategy 4096 and pseudo-overwrite partitions (UDF 2.60).
  - Raw sector dumps with a logical block size other than 2048.
  - Earlier states of a write-once volume: only the newest VAT is used.
  - Timestamps and permissions.
- Damage: every descriptor must have a valid tag checksum, CRC and recorded location
  to be trusted, and so must every directory entry (its CRC may cover the entry only).
  Files with extents outside the image or the partition, with fewer extents than their
  length needs or with a looping descriptor chain, directories nested deeper than 64
  levels, larger than 16 MiB or reachable under a second name, and files beyond twice
  the image size of output (at least 16 MiB) are left out; a single file larger than
  that budget, such as a huge sparse file, is left out on its own. Reading descriptors
  and mapping file blocks is bounded by a work budget of twice the image size (at least
  16 MiB); a volume whose entries alias one another beyond it is cut off there. Every
  other file is still yielded and the traversal reports one recoverable `ContainerEntriesSkipped`
  diagnostic.

## CUE/BIN CD Images

Requires the `dos` feature (`ContainerFormat::CueBin`). Read natively, also in `no_std`
and `wasm32` builds; the reader was written from the format specification in
[docs/cue/](cue/README.md).

- Detected only under the extension `.cue` (any case), and then by content: text of at
  most 1 MiB whose first non-empty line starts with a cue sheet command and which has a
  `FILE` command followed by a `TRACK` command. Encoding: a UTF-8 or UTF-16 byte order
  mark decides; otherwise UTF-8 when valid, else one character per byte (ISO 8859-1).
  LF, CR LF and lone CR end a line; a Ctrl-Z ends the sheet; a NUL disqualifies it.
  Command words, file types and modes are case-insensitive.
- Used: `FILE` (types `BINARY` and `MOTOROLA`; no type means `BINARY`), `TRACK`, the
  first `INDEX 00` and `INDEX 01` of each track, and the [text](#cd-text) of the disc and
  its audio tracks. Everything else is ignored: `PREGAP`
  and `POSTGAP` (they describe sectors that are not in the file), higher indexes,
  `FLAGS`, other `REM` lines and unknown commands.
- One entry per readable track, in sheet order:
  - data tracks as `trackNN.img`, cooked to the 2048 user bytes of every sector
    (`MODE1/2048`, `MODE2/2048`, `MODE1/2352`, `MODE2/2352`, `CDI/2352`, `MODE2/2336`,
    `CDI/2336`). In 2352-byte sectors the sector's own mode byte chooses between user
    data at byte 16 and byte 24; the declared mode is used for sectors without a sync
    pattern. The track is detected by content like any other file, so it opens as the
    file system or partition map it holds (ISO 9660, HFS, FAT, ...);
  - audio tracks (`AUDIO`, `CDG`) as `trackNN.wav`, or `trackNN - Title.wav` when the
    title is known: WAV files (16-bit stereo PCM at 44.1 kHz) with the stored samples.
    Samples of a `MOTOROLA` file are byte-swapped; the 96 sub-channel bytes of a `CDG`
    sector are dropped. An audio track is always a leaf: it is not detected by content
    and not descended into, whatever its samples look like.
- A track runs from its `INDEX 01` to the first index of the next track in the same
  file, or to the end of the file; a trailing partial sector is ignored. The gap between
  `INDEX 00` and `INDEX 01` is in no entry.
- Sessions are not modelled: `REM SESSION` is ignored and each track is an entry of its
  own (for a later session's data track see "ISO 9660 CD-ROM Images").
- Track files are looked up next to the sheet — in the same directory for a file on
  disk, in the same parent container when nested — and never outside that directory:
  `\` is read as `/`, a relative path without `.`/`..` components is tried as written,
  then the base name as written, in lower case and in upper case. An absolute path, a
  drive or a `..` component is never followed; only the base name is looked up beside
  the sheet. A sheet with a single track file also tries its own name with the file's
  extension and with `.bin`/`.BIN`. On disk, a link that leads out of the sheet's
  directory is not read. Data passed as bytes has no siblings: the sheet opens, lists
  nothing and reports every track.
- When a directory or archive is traversed, a track file that an opened sheet reads a
  track from is not listed again on its own. A track file that comes before its sheet
  is held back for it when the sheet has the file's name (`game.bin` and `game.cue`,
  `game (Track 2).bin` and `game.cue`) or, in a directory on disk, whatever the sheet
  is called; if that sheet is then not opened, the file is listed after the other
  entries. Inside an archive, a track file stored before a sheet with an unrelated name
  is listed on its own as well as through the sheet. A listing that does not descend
  into containers shows sheet and track files as they are, and a track file addressed
  directly opens on its own.
- Limits: 99 `FILE` commands; track numbers 1 to 99, increasing; one track at most
  4 GiB; all tracks of a sheet together at most the size of the sheet and its track
  files (at least 16 MiB, at most 4 GiB). Separately, the sheet and backing buffers
  acquired for it share one 4 GiB allowance. Filesystem loaders check the regular file
  length before reading and bound the read if the file grows.
- Not supported: track files of type `WAVE`, `MP3`, `AIFF` or any other audio container
  (never looked up), `MODE2/2324` and unknown track modes, separate `.sub` sub-channel
  files, and the audio in a gap before `INDEX 01`. Mode 2 Form 2 sectors
  contribute their first 2048 bytes only. EDC and ECC are not checked.
- Damage: a sheet with a `FILE` without a name, a `TRACK` without number or mode, a
  `TRACK` before the first `FILE`, a track number outside 1 to 99 or not above the one
  before it, or more than 99 `FILE` commands fails to open. Otherwise a track is left
  out when its file is missing or of an unsupported type, its mode is unsupported, it
  follows a track of unknown sector size, it has no `INDEX 01`, it starts beyond the end
  of its file, it is empty or over a size limit; index times that go backwards leave out
  every track of that file. Every other track is still yielded and the traversal reports
  one recoverable `ContainerEntriesSkipped` diagnostic naming the first problem and
  counting the rest.

## Nero NRG Images

Requires the `dos` feature (`ContainerFormat::Nrg`). Read natively, also in `no_std` and
`wasm32` builds; the reader was written from the format specification in
[docs/nrg/](nrg/README.md).

- Detected by content under any file name; the extension `.nrg` is not required and
  proves nothing. The file must end with a version 2 footer (`NER5` and a 64-bit chain
  offset, the last 12 bytes) or a version 1 footer (`NERO` and a 32-bit offset, the last
  8 bytes), and the chain of chunks between that offset and the footer must be valid:
  at most 1 MiB and 256 chunks, printable four-character identifiers, every chunk
  inside the chain, an `END!` chunk, and 1 to 99 track entries. A file with bytes after
  the footer, or cut short, is not an NRG image.
- Probe order: this test runs before every other format, whatever the extension. An NRG
  image has no header: it starts with whatever its first track holds, so a track-at-once
  image of a data disc and every DVD image are also valid ISO 9660 images with a few
  bytes appended. They open as `Nrg` all the same, with the volume one level down in
  `track01.img`. A `.nrg` file without a valid footer and chain (a plain sector dump
  under that name, say) is left to the other detectors.
- Used: the track chunks `DAOX` and `DAOI` (disc-at-once; 64- and 32-bit offsets),
  `ETN2`, `ETNF` and `TINF` (track-at-once). The identifier decides a chunk's layout,
  not the footer version. `CDTX` and the codes in the track chunks give the
  [text](#cd-text) of audio tracks. Everything else is skipped: `CUEX`/`CUES`, `SINF`, `MTYP`,
  `DINF`, `TOCT`, `RELO`, `AFNM`, `VOLM` and unknown chunks.
- One entry per readable track, numbered from 1 in chain order across all sessions,
  exactly like the entries of a CUE/BIN image:
  - data tracks as `trackNN.img`, cooked to the 2048 user bytes of every sector (mode
    codes `00`, `02`, `03`, `05`, `06`, `0F`, `11`; stored sectors of 2048, 2336, 2352
    or 2448 bytes). In a disc-at-once entry the sector size field gives the size and the
    mode code only the kind. In 2352- and 2448-byte sectors the sector's own mode byte
    chooses between user data at byte 16 and byte 24; the mode code is used for sectors
    without a sync pattern. The track is detected by content like any other file, so it
    opens as the file system or partition map it holds (ISO 9660, UDF, HFS, ...);
  - audio tracks (mode codes `07`, `08`, `10`) as `trackNN.wav`, or
    `trackNN - Title.wav` when the title is known: WAV files (16-bit stereo PCM at
    44.1 kHz) with the stored samples. An audio track is always a leaf: it is not detected by content and
    not descended into, whatever its samples look like.
  - The 96 sub-channel bytes of a 2448-byte sector are dropped.
- A track runs from its index 1 to its end. An end beyond the data area is cut at the
  chain offset; a trailing partial sector is ignored. Pregaps (index 0 to index 1,
  usually 150 sectors before the first track of a disc-at-once session) and bytes that
  no track covers are in no entry, so `track01.img` of a data CD starts with the
  volume's first sector. Source file names are not used.
- Sessions are not modelled: a multi-session image lists the tracks of all sessions in
  order. A data track of the first session is a complete volume. A later session's data
  track is handed out like the track file of a cue sheet (see "ISO 9660 CD-ROM
  Images"): files recorded in that session are read, files it kept from an earlier
  session lie outside the track and are reported.
- Limits: 99 tracks; one track at most 4 GiB (so the single track of a larger DVD image
  is reported, not listed); all tracks together at most the size of the image (at least
  16 MiB, at most 4 GiB). Tracks never overlap, so an image cannot yield more data than
  it holds.
- Not supported: the audio in a pregap, sub-channel data, and disc addresses
  for later sessions. Mode 2 Form 2 sectors contribute their first 2048 bytes only, so
  the video streams of a Video CD are not recoverable. EDC and ECC are not checked.
- Damage: a track is left out when its mode code is unknown, its sector size is not
  one of the four (or not 2352 or 2448 for audio), it starts beyond the data area, it is
  empty or over a size limit. Offsets that go backwards anywhere in the chain (tracks
  or pregaps that overlap, a track-at-once length that overflows) leave out every
  track. The image still opens, every readable track is yielded and the traversal
  reports one recoverable `ContainerEntriesSkipped` diagnostic naming the first problem
  and counting the rest.

## Toast Images

A `.toast` file (Roxio Toast and its predecessors) is not a format of its own but a
dump of the sectors of one data track, without header or trailer. It opens as what it
holds; the extension only puts the Macintosh probes first, and the same bytes open the
same way under any name and inside any archive. The layouts found in real files, and
the measurements behind this section, are in [docs/toast/](toast/README.md).

| The file holds | Opens as |
|---|---|
| An Apple Partition Map (Toast's own `MRKS` map, or any other; map in 512- or 2048-byte units) | `Apm`, one entry per partition; the Macintosh volume opens as `Hfs` |
| A bare HFS or HFS Plus volume | `Hfs` |
| ISO 9660 only (Toast's "ISO 9660" and "Joliet" discs) | `Iso9660` |
| ISO 9660 and UDF over the same files (DVD projects) | `Iso9660`, as any bridge disc |
| UDF only | `Udf` |
| A Macintosh volume and an ISO 9660 volume (hybrid disc) | `Apm` or `Hfs`, with the ISO 9660 volume as one more partition entry, `iso9660.img`, which opens as `Iso9660` |
| Any of these in an archive (`.toast.sit`, `.toast.zip`) | the archive, with the image as an entry that opens as above |

- Sector framings: cooked 2048-byte sectors (every real file seen), raw 2352-byte
  sectors (Mode 1, or Mode 2 Form 1; told by the sync pattern), and CD-ROM XA sectors
  without sync and header, 2056 bytes (sub-header and user data) or 2336 bytes
  (sub-header, user data, error detection and correction) each. The last two have no
  signature, so they are accepted only when no format matches the file as it is, the
  length is a whole number of at least 17 such sectors, each of the first 17 sectors
  repeats its four sub-header bytes, and the 2048 bytes at offset 8 of every sector
  together hold a partition map, a Macintosh volume, ISO 9660 or UDF. In an image of
  more than 320 sectors the first 320 must already show that volume, so that a file
  without one is never copied in full to find out, and the user data must fit the 4 GiB
  limit for a single output. 2056 is tried before 2336. A Form 2 sector contributes the first 2048 of its 2324 bytes, as for
  CUE/BIN. This applies to such images under any name, not only `.toast`.
- Hybrid discs: an image that opens as `Apm` or `Hfs` and also has an ISO 9660 volume
  with a readable root directory lists that volume as one more partition entry, after
  the partitions of the map (`dos` and `macintosh` features together). The entry is
  named `iso9660.img`, has the size of the (cooked) image and holds its bytes with the
  first 16 sectors blanked, so that it opens as `Iso9660` and not as the partition map
  again; ISO 9660 addresses count from the start of the disc, so the volume cannot be
  cut any shorter. The data track of a later session, whose addresses count from the
  start of a disc that is not part of the image, is listed the same way (see "ISO 9660
  CD-ROM Images"). Below it is what the same bytes list when opened as ISO 9660 (same
  Joliet and Rock Ridge rules, `..eltorito/` included; one tree per volume, so a file
  that only the Joliet tree of a volume with Rock Ridge names holds is not listed).
  The Macintosh side is unchanged. Where both file systems describe the same file it
  is listed on both sides; where the ISO 9660 volume precedes the Macintosh partition
  or hides files from it, `iso9660.img/` is the only way to them.
  A partition whose map name is `iso9660.img` is left out and reported as skipped.
  A hybrid without a partition map opens as `Hfs` and has no partition list, so the
  entry sits at the root of the volume under the reserved name `..iso9660.img`; a
  Macintosh file or folder of that name there is left out and reported as skipped.
  The entry is absent when the ISO 9660 root lists no file, and it is not derived
  from a partition of type `ISO` (which stays an opaque entry). The UDF tree of a
  disc that also has an ISO 9660 tree is not listed separately. The entry counts as
  one more copy of the image against memory.
- A partition whose map name cannot be a path component is listed as `p<n>.img`; that
  includes Toast's own `Toast … HFS/Joliet Builder` and `HFS+/Joliet Builder` names.
- Bytes after the last volume (Toast often appends about 150 empty sectors) are
  ignored.
- Not supported: Toast's audio CD images (`.Sd2f`: headerless audio whose track table
  is in a resource fork) are not containers. No `.toast` file with several tracks is
  known; Toast exports those as CUE/BIN.

## 7z Archives

Requires the `dos` feature (`ContainerFormat::SevenZip`), decoded natively (also in `no_std`
and `wasm32` builds). The format is described in [7z/README.md](7z/README.md).

- Detected by the signature at offset 0. An archive behind a program (Windows, Linux, macOS)
  or a shell script is found as well, with or without a configuration text between them;
  NSIS, Inno Setup and other installers that hold 7z data are opened as what they are. Data
  after the archive is ignored.
- Methods: Copy, LZMA, LZMA2, PPMd, BZip2, Deflate, Deflate64 and Zstandard (written by
  libarchive and forks of 7-Zip; windows up to 128 MiB and no dictionaries), and the filters BCJ, BCJ2, PPC, IA64, ARM, ARMT, ARM64,
  SPARC, RISC-V, Delta, Swap2 and Swap4, in any combination. `Metadata::compression_method`
  names all methods of a file in the order in which they were applied, for example
  `bcj2+lzma`; `stored` stands for Copy.
- Encrypted files and those of other methods (Brotli, LZ4 and so on) are left out
  and reported by the name of the method, except empty files, which need no data. An
  archive with an encrypted file list fails to open.
- Volumes `name.7z.001`, `name.7z.002`, ... are joined when the first one is opened. The others
  are read next to it, or from the archive that holds it, and are not listed again. All are held
  in memory together, and those after the first may have 4 GiB in total. A volume that is
  missing or too large is an error that names it. A self-extractor is taken to be whole,
  whatever its name.
- Every file is checked against its CRC-32. Damaged files are left out and reported, and the
  files before them and in other blocks are still delivered. If only a solid block as a whole
  has a CRC, its files are delivered and a mismatch is reported. If the file list is damaged,
  nothing can be read. The list of an archive that was never finished is looked for at its
  end, and the archive reported.
- Files are decoded while the archive is visited, one at a time, so archives far larger than
  memory can be read if they are not split into volumes. Blocks are solid: reaching a file means
  decoding what precedes it, and every visit starts over. An archive opened by path stays
  memory-mapped, and one inside another container is not copied. A TAR or cpio archive over 16
  MiB that is the only file is read without holding it in memory, unless it is in volumes, like
  [those in gzip files](#archives-in-compressed-files).
- Memory use is the largest file plus what the methods need: 1.25 times the dictionary of LZMA
  and LZMA2, the PPMd model or one block. Dictionaries and models of one solid block may have
  4 GiB together. A file over 4 GiB is left out. All output of an archive is limited to 8192
  times its size (minimum 16 MiB), and what the inner methods of its chains produce to 4 times
  that, with 2 KiB added for every block of compressed data; files beyond are left out and
  reported.
- Sets of files in the archive (CAB, RAR and ARJ volumes, CUE sheets) open like those in
  other archives, and AppleDouble files (`._name`) are merged with their file. Finding a file
  by name may decode its block again, so all lookups together are limited to 8 times the
  listed size plus 64 MiB. Lookups beyond are reported.
- A symbolic link is a file whose contents are its target, as in ZIP and RAR. Folders are not
  entries; the empty ones are in `VisitReport::empty_directories`. Entries that only record a
  deletion (anti-items) are not listed. A file without a name is called after the archive.
- Unencrypted archives in one piece can be [edited](#7z-archives-1). Volumes, self-extractors and
  archives with data after their end are read-only.

## FreeArc Archives

Requires the `dos` feature (`ContainerFormat::FreeArc`), decoded natively (also in `no_std`
and `wasm32` builds). The format is described in [freearc/README.md](freearc/README.md).

- Versions 0.24 to 0.67 (0.25 to 0.35 untested: no copies were found). Detected by `ArC\x01` at offset 0 and a header whose checksum
  matches, whatever the file is called; game installers often name such archives
  `setup-1.bin`. Self-extractors (Windows and Linux programs) are detected by the archive at
  their end. FreeArc'Next is not supported. The older `.arc` files of SEA ARC are
  [another format](#arc-archives).
- All built-in methods, in any combination: `storing`, `lzma`, `rep`, `4x4`, `lz4`, `dict`,
  `delta`, `exe`, `dispack070`, `mm`, `tta`, `ppmd`, `tor`, `grzip`, `lzp`.
  `Metadata::compression_method` is the method string of the archive. Files packed by an
  external program (`srep`, `precomp` and so on), encrypted files, and files whose data was
  not stored (`--nodata`, `--crconly`) are left out and reported with the reason, except
  empty files, which need no data. An archive
  with encrypted headers fails to open.
- Every file is checked against its CRC-32, including in archives of customised builds
  that use the polynomial `0x1C649071`.
- Files are decoded while the archive is visited, one at a time, so archives far larger
  than memory can be read. Data blocks are solid: reaching a file means decoding what
  precedes it, and every visit starts over. An archive opened by path stays memory-mapped
  during the visit; one passed as bytes or nested in another container is copied.
- Memory use is the largest file plus what the methods need: the REP window, 1.25 times the
  LZMA dictionary, the PPMd model or one block. A file over 4 GiB is left out. All
  output of an archive is limited to 1024 times its size (minimum 16 MiB), and what the
  inner links of its method chains produce to 4 times that; files beyond are left out and
  reported. The file list may take 1024 times the archive's size in memory (64 to 512 MiB,
  the most being about 3 million files); directory blocks beyond are left out and reported.
- Sets of files in the archive (InstallShield cabinets, CAB, RAR and ARJ volumes, CUE sheets)
  open like those in other archives, and AppleDouble files (`._name`) are merged with their
  file. Finding a file by name decodes its block again, so all lookups together are limited
  to 8 times the listed size plus 64 MiB, and to the output limit above. Lookups beyond are
  reported, and AppleDouble files not read by then are listed as files of their own.
- Folder entries are not listed, and comments and recovery records are ignored. The archive
  is read-only.

## ARC Archives

Requires the `dos` feature (`ContainerFormat::Arc`). The format is described in
[arc/README.md](arc/README.md).

- Archives of SEA ARC 1 to 7, PKARC and PKPAK, NoGate PAK 1 and 2 and RISC OS Spark, decoded
  natively (also in `no_std` and `wasm32` builds) with every method: stored, packed,
  squeezed, crunched, squashed, crushed, trimmed, distilled and Spark's compressed. Methods 1
  (from before ARC 1.0) and 7, and Spark's `81`, `85` and `86`, were only tested on synthetic data, as no real file is known.
- Folders are those of ARC 6 and 7 (method 30), Spark's directories, and the member paths
  that PAK stores behind the archive. A Spark archive inside an archive looks like a
  directory and is shown as one. `/` in a name is no separator and becomes `_`.
- Each file must match its stored checksum; others are left out with a diagnostic. A file
  that is shorter than its header says is accepted, as some programs round sizes up.
- Encrypted (garbled) files are not decrypted. The format does not mark them: if no file of
  an archive can be read, the diagnostic says that they may be encrypted.
- Damaged archives are read up to the break, and from the next intact member on if that
  follows within 1 KiB.
- Not shown: comments of all kinds, creator programs, RISC OS file types and attributes. The
  Macintosh variant ArcMac is not recognized.
- They have no signature, so detection follows the chain of members to the end mark. A
  chain that breaks off behind an intact member is only accepted in a file named `.arc`, `.ark`, `.pak`, `.spk` or
  `.sdn`. FreeArc's `.arc` and Quake's `.pak` files are told apart by their content.
- Self-extracting programs are recognized by an archive near the end of the program image,
  or in the first 16 KiB of a file named `.com`, unless a ZIP or 7z archive starts before it.
- Files can be added, replaced and deleted; see [editing ARC archives](#arc-archives-1).

## ZOO Archives

Requires the `dos` feature (`ContainerFormat::Zoo`). The format is described in
[zoo/README.md](zoo/README.md).

- Versions 1.x and 2.x and all methods (stored, LZW, LZH), decoded natively (also in
  `no_std` and `wasm32` builds). Detected by the tag and position in the header, also behind
  a DOS program. The text at the start does not matter. No archive
  of ZOO 1.00 or 1.10 was found to test with.
- Long names and folders are used where stored. Deleted entries are not listed. Of a file
  with several generations only the current one is listed; without a current one the others
  are, as `name;2`.
- Entries made by ZOO 2 may state a time zone, and `Metadata::modified` is then UTC. The
  zone is not reliable: some archives seem to have it with the opposite sign, which puts
  the time off by twice the difference to UTC.
- Each file must match its stored checksum; others are left out with a diagnostic. Archives
  made on VMS state sizes that are too large; the real size is shown.
- Comments are not shown.
- Files can be added, replaced and deleted; see [editing ZOO archives](#zoo-archives-1).

## Microsoft Cabinets

Requires the `dos` feature (`ContainerFormat::Cab`), decoded natively (also in `no_std`
and `wasm32` builds). The format is specified in [cab/README.md](cab/README.md).

- Detected by a valid `MSCF` header at offset 0, or inside an executable (IExpress and
  similar self-extractors).
- Methods stored, MSZIP (including the early form with short stored blocks), Quantum and
  LZX, with every window size. `Metadata::compression_method` is `stored`, `mszip`,
  `quantum:N` or `lzx:N`.
- Cabinet sets are read through their first available cabinet, which lists the files of
  every cabinet and joins files split across them. The others are looked up next to it by
  the names stored in the cabinets, without regard to case, and are not listed again. A
  missing cabinet leaves out only the files that need it.
- An executable has at most 1024 of its cabinets read.
- Block checksums are verified. Damage leaves out the files it affects.
- Names are UTF-8 where flagged, otherwise Windows-1252; names in other code pages, such
  as Shift-JIS, come out garbled.
- Files are decoded while the cabinet is visited and are not kept. The cabinets of a set
  are held in memory; those beside the opened one may total 4 GiB. On disk they must be
  regular files, not symbolic links. The archive is read-only.

## InstallShield Archives

Requires the `dos` feature, decoded natively (also in `no_std` and `wasm32` builds). The
formats are specified in [installshield/](installshield/).

| Format | Files | Versions |
|:--|:--|:--|
| `ContainerFormat::InstallShieldZ` | `.Z`, `.1`, `.2`, ..., `_INST*.EX_`, TSComp files | InstallShield 1 to 3 |
| `ContainerFormat::InstallShieldCab` | `data1.hdr`, `data1.cab`, `data2.cab`, `_sys1.cab`, ... | 5.0 and later (format versions up to 31 tested) |
| `ContainerFormat::InstallShieldExe` | `setup.exe` | 16-bit, PackageForTheWeb, and the `InstallShield`, `ISSetupStream` and plain tables |

- Detection goes by content. A `.Z` file of Unix `compress` still opens as `Compress`.
- `.Z`: stored and PKWARE DCL compressed files, folders, split sets.
- Cabinets: a set opens through its header file, or through `data1.cab` when there is
  none, and is listed once. Split, linked and obfuscated files and both compression forms
  are read; MD5 sums are verified where stored. Paths are `file group/folder/name`. Files
  that ship outside the cabinet are counted, not listed.
- Names before version 17 have no recorded code page and are read as UTF-8 or
  Windows-1252, so Cyrillic and Japanese ones come out garbled.
- Sets inside an installer, a cabinet or another archive are found there. The files of a
  set beside the opened one may total 4 GiB, and on disk must be regular files, not
  symbolic links.
- Missing volumes and damaged files leave out only what they affect. Password-protected
  installers are reported as encrypted. All of these are read-only.

## Microsoft COMPRESS.EXE Files

Requires the `dos` feature (`ContainerFormat::MsCompress`), decoded natively (also in
`no_std` and `wasm32` builds). The formats are specified in
[mscompress/README.md](mscompress/README.md).

- Detected by the 8-byte signature and a complete header, whatever the file is called:
  `SZDD` files, the older `SZ` files of QuickC and QuickBASIC, and `KWAJ` files.
- All methods are read: `SZDD` modes `A` and `B`, `SZ`, and `KWAJ` stored, XOR, LZSS,
  LZ with Huffman codes and MSZIP. `Metadata::compression_method` is `stored`, `xor`,
  `lzss`, `lz+huffman` or `mszip`. The formats record no dates.
- Yields one entry. Its name is the outer one with the final `_` or `$` replaced by the
  recorded last character, in the case of the letters before it: `SETUP.EX_` gives
  `SETUP.EXE`. Most files record no character, which gives `SETUP.EX`. A name stored in a
  `KWAJ` file is used instead; if only its extension is missing, that comes from the outer
  name.
- Split `SZ` files (`QC.HL$`, `QC.HL2`, ... up to 9 parts) are read through the first one.
  The others are looked up next to it, without regard to case, and are not listed again.
- A file that ends early, is damaged, lacks a part or uses an unknown method yields no
  entry but a diagnostic, never partial output. There are no checksums, so damage that still
  decodes is not noticed, nor is the lost end of a stored, XOR or LZSS `KWAJ` file that
  records no size.
- Output is limited to 1032 times the size of the file (at least 16 MiB, at most 4 GiB)
  and is held in memory. The files are read-only.

## NSIS Installers

Requires the `dos` feature (`ContainerFormat::Nsis`), decoded natively (also in `no_std`
and `wasm32` builds) and without running anything. The format is specified in
[nsis/](nsis/).

- **Detection:** a file that begins with `MZ` and has the first header of NSIS at a multiple
  of 512 bytes within the first 16 MiB. In a PE program that has to be right behind its last
  section, so an installer inside another archive is not taken for it. The file name does not
  matter. Data after the
  installer, such as a digital signature, is ignored.
- **Versions:** 1.1 to 3.x, 8-bit and Unicode, for x86 and x86-64, and the Unicode fork of 2.46
  that Firefox and many others used. The versions before 2.0 beta 4 do not name their
  structure; the reader takes the one that explains the most files.
- **Compression:** deflate, bzip2, LZMA and stored data, file by file or as one solid stream.
- **Paths** are what the script extracts, with `$INSTDIR` as the root of the archive. Other
  variables stay as folders with their name: `$PLUGINSDIR/System.dll`,
  `$SMPROGRAMS/Vector/a.txt`, `$TEMP/setup.ini`. Variables of the author of the script have
  no names in the file and appear as `$V32`. `$PLUGINSDIR` holds plug-ins and pictures that the
  installer itself uses.
- The script is not executed: files of all sections are listed, whatever their conditions.
  Two files for the same path, as for two versions of Windows, are both listed.
- **Uninstaller:** it is put together from the program and the data in the installer, as the
  installer would do it, and listed under its name like any other file. An uninstaller is
  itself not opened as an archive: most hold no files, and the others only pictures and
  plug-ins of their own.
- **Metadata:** the modification time in UTC, where the script keeps it, and the compression
  method. Names in 8-bit installers are read as Windows-1252, as their code page is not
  recorded.
- **Checksums:** NSIS has one for the whole installer and none for single files. A wrong one is
  reported in the diagnostics; the files are listed all the same. Programs changed after they
  were built, for example by an icon editor, are common.
- **Damage:** a file that cannot be read is left out and reported, and the others are still
  listed. In a solid stream nothing after the damage can be read. If the script itself cannot be
  understood, the files are listed as `data/0001.bin` and so on, with a diagnostic.
- Files are decoded while the installer is visited and are not kept; looking one up by name
  in a solid installer decodes everything in front of it. When lookups go
  forward, as for split archives, up to 64 MiB of the files behind it are kept for the next ones.
- **Limits:** a script of 64 MiB, an LZMA dictionary of 1 GiB, and decoded data of 256 times
  the size of the installer (at least 16 MiB, at most 4 GiB). NSISBI, x86-filtered LZMA and
  other forks that change the format are not supported. Read-only.

## Inno Setup Installers

Requires the `dos` feature (`ContainerFormat::InnoSetup`), decoded natively (also in
`no_std` and `wasm32` builds). The format is specified in
[inno/README.md](inno/README.md).

- Detected by the offset table inside the program and the identifier it leads to, whatever
  the file is called. A setup header in a file of its own (`setup.0`, `setup-0.bin`) is
  detected by its identifier. Uninstallers and the compiler itself are ordinary programs.
- All versions from 1.0 to 7.1 are read, and the layout of the 7.2.0 preview: ANSI and
  Unicode installers, 16-bit ones, and those made with the ISX extensions. Versions 1.10 and
  1.11 were never found. Newer versions are tried with the 7.2.0 layout, and refused if the
  header does not fit it exactly.
- Lists the stored files, with the constants of their destination in lower case and without
  braces: `{app}\readme.txt` becomes `app/readme.txt`, `{sys}\x.dll` becomes `sys/x.dll`.
  In other constants the characters that paths do not allow become `_`: `{code:GetDir|none}`
  gives `code_GetDir_none`. One path can occur several times, for example with one file for
  each version of Windows. The uninstaller, which installers before 5.0 store, is
  `app/unins000.exe`. The setup program, texts, images, icons, registry entries and
  directories are not listed.
- `Metadata::compression_method` is `stored`, `deflate`, `bzip2`, `lzma` or `lzma2`. The
  changes made to x86 call instructions before compression are undone. Dates are UTC where
  the installer says so (from 4.0.10), otherwise local time.
- Data files (`setup-1.bin`, `setup-1a.bin`, `setup.1`, ...) are read through the installer,
  or through the setup header if that is a separate file. They are looked up next to it,
  without regard to case, and are not listed again. If one is missing, only the files in it
  are left out.
- The checksum of every file is verified. A file that is damaged, encrypted, in a missing
  data file or compressed with Zstandard (from 7.2) is left out and reported in a
  diagnostic; all others are still delivered. An installer whose header is encrypted as well
  is refused. Nothing is decrypted.
- Names in ANSI installers are decoded by the language of the installer for the code pages
  1250, 1251, 1253, 1254 and 1257, and as Windows-1252 otherwise, also in East Asian
  installers.
- Files compressed together are decoded one group at a time and dropped again; groups
  compressed with zlib, bzip2 or LZMA2 are held whole meanwhile, which for a solid installer
  is all of its files. The output is limited to 256 times the size of the installer
  with its data files (at least 16 MiB, at most 4 GiB). The files are read-only.

## Wise Installers

Requires the `dos` feature (`ContainerFormat::Wise`), decoded natively (also in `no_std`
and `wasm32` builds). The format is specified in [wise/README.md](wise/README.md).

- Detected by content: a 16-bit (NE) or 32-bit (PE) program followed by an installer header
  whose script unpacks to the stated length with the right checksum. Installers inside a
  signed program are found too.
- WiseScript installers of about 1994 to 2007 are read, all nine forms of the header and 15
  layouts of the script, also those in ZIP mode. Of Wise for Windows Installer, the form that
  stores an MSI database in a `.WISE` section is read; it lists that database as
  `<program>.msi`.
- Paths are the destinations in the script. Variables stay as they are, as in
  `%MAINDIR%/sub/name.ext` or `%SYS%/name.dll`. Conditions are not evaluated: files for every
  language and Windows version are listed, so a path can occur more than once. Dialogs,
  bitmaps and the installer's own programs are not listed.
- A set (`SETUP.EXE`, `SETUP.W02`, `SETUP.W03`, ...) is read through its program and listed
  once. A missing part leaves out only the files that need it. The parts may total 4 GiB and
  on disk must be regular files, not symbolic links.
- `Metadata::compression_method` is `deflate` or `stored`; `modified` is the MS-DOS date and
  time in the script, in local time.
- CRC-32s are verified; the oldest installers have none. Damaged files are left out and
  reported.
- Files that the installer downloads are reported, not listed. Files that lie beside it on
  the medium are neither.
- A patch for an older version of a file is listed under the path with `.wisepatch` appended,
  unless it holds the whole new file. Patches are not applied.
- If the script cannot be read, the members are listed as `unnamed-00001` and so on, with
  dialogs and bitmaps among them, and this is reported.
- Password-protected installers are read like others; their data is not encrypted.
- Names are read as Windows-1252, so those in other code pages come out garbled.
- Files are decoded while the installer is visited and are not kept; the packed data is held
  in memory. The output is limited to 1100 times the size of the installer with its parts (at
  least 16 MiB, at most 4 GiB). The installer is read-only.

## Windows Installer Packages

Requires the `dos` feature (`ContainerFormat::Msi`), decoded natively (also in `no_std`
and `wasm32` builds). The format is specified in [msi/README.md](msi/README.md).

- Reads packages (`.msi`) and merge modules (`.msm`), including the beta databases of 1997
  and 1998. Detection goes by the class identifier and the tables of the compound file, not
  by name. Office documents, patches (`.msp`) and transforms (`.mst`) are not detected.
- Files are listed under their installed long names, by the `Directory` table:
  `Program Files/Maker/App/app.exe`. System folders have fixed English names, such as
  `Windows/System32`, `Program Files/Common Files` and `Start Menu/Programs`. Folders that
  an installer only sets at run time are not known; such files appear at the top.
- Several files can have the same path, for example for different versions of Windows. All
  of them are listed.
- Other streams are listed under `_Package`: `_Package/Binary/New` and
  `_Package/Icon/app.ico` for bitmaps, icons and helper programs. Cabinet members that no
  table names are under `_Package/Cabinet`.
- Cabinets are read from the package, or from the files next to it that the `Media` table
  names, without regard to case. Files stored without a cabinet are found if they are in the
  same directory with the recorded name and size, up to 64 MiB together. Companions are not
  listed again after the package; a cabinet or file that is visited before the package is
  also listed by itself.
- Missing cabinets, and files stored elsewhere on the medium, are reported and leave out only
  what they affect. Embedded packages and transforms are not opened.
- Methods and block checksums are those of [Microsoft cabinets](#microsoft-cabinets). Sizes
  and, where stored, MD5 sums of the database are compared, and differences are reported.
- Names use the code page of the database: UTF-8, 874 and 1250 to 1258. Others, such as
  Shift-JIS, come out garbled and are reported.
- Files are decoded while the package is visited and are not kept. The cabinets and the
  streams under `_Package` are held in memory. One visit yields at most 1024 times the size
  of the package and its cabinets (at least 16 MiB). The archive is read-only.

## ARJ Archives

Requires the `dos` feature (`ContainerFormat::Arj`), decoded natively (also in `no_std`
and `wasm32` builds).

- Detected by the `60 EA` header id at offset 0 followed by a main header of plausible
  size whose CRC-32 matches.
- Self-extracting archives for DOS and Windows (`.exe`) are read like the archive they
  carry; the program itself is not listed. The archive has to start within 4096 bytes
  behind the end of the program image. Programs that hold an ARJ archive elsewhere, such
  as among their resources, are plain files, and so is `ARJ.EXE`, which keeps its help
  texts in one. An ARJ archive stored inside another self-extractor (RAR, ZIP, CAB) is an
  entry of that one. Self-extracting archives cannot be edited.
- Methods 0 (stored), 1-3 (LZ77 with Huffman coding) and 4 (fastest). Every file is
  checked against its CRC-32. `Metadata::compression_method` is `stored` or
  `arj1`-`arj4`; archives written on Unix also carry the permission bits as `mode`.
- Names keep their stored case and order. Names from DOS and OS/2 hosts are converted
  from code page 437; names from other hosts are taken as UTF-8 when they are valid
  UTF-8 and as code page 437 otherwise. `\` separators become `/` unless the header
  says the writer already translated them.
- Binary and text-mode files are listed; text-mode files are yielded as stored, without
  line-ending conversion. Directory entries, volume labels and chapter labels are not
  entries. Archive and file comments, timestamps and extended headers are ignored.
- Multi-volume sets (`name.arj`, `name.a01`, `name.a02`, ... up to `.a99`) are read
  through their first volume. If that is a self-extractor, `name.exe`, the others are
  `name.e01`, `name.e02`, ..., or `name.a01`, ... when there is no `name.e01`. The first
  volume lists the files of every volume and joins files split
  across them. Later volumes are looked up next to it — in the same directory for a
  file on disk, in the same parent container when nested — and are not listed again
  when an opened archive reader consumed them. A missing volume leaves out the files that
  need it and is reported; a volume without its predecessor opens on its own and
  carries the rest of the set. Data passed as bytes has no siblings, so only whole
  files are listed.
- Not supported: garbled (password-protected) files, ARJ-PROTECT recovery data.
- A file that is garbled, incomplete, corrupt (CRC mismatch, truncated or invalid compressed
  data), of an unknown method or over the output limit is left out. All unpacked files
  of one volume set share a budget of 1024 times its accepted input size (minimum
  16 MiB once per set, maximum 4 GiB). The combined pieces of one split file must fit
  the file limit before the next piece is decoded.
  A damaged header ends the listing there and keeps the files found so far. In all
  these cases every readable file is still yielded and the traversal reports one
  recoverable `ContainerEntriesSkipped` diagnostic.

## RAR Archives

Requires the `dos` feature (`ContainerFormat::Rar`). Read and decoded natively, also in
`no_std` and `wasm32` builds; the reader was written from the format specifications in
[docs/rar/](rar/README.md). Directories are not entries.

- Supported: the RAR 1.3/1.4 container (signature `RE~^`), the RAR 1.50 to 4.x format
  (`Rar!\x1a\x07\x00`) and the RAR 5 format (`Rar!\x1a\x07\x01\x00`) with both of
  its algorithms (RAR 5 and RAR 7). In the RAR 1.50 to 4.x format the decoder is chosen
  per file by its unpack version: 13 and 15 (RAR 1.5), 20 and 26 (RAR 2.0, including
  multimedia compression), 29 and 36 (RAR 2.9 to 4.x: LZ, PPMd and filters, the six
  standard filters as well as other filter programs). Solid archives of every
  generation are read.
- Self-extracting archives are read: in a DOS, Windows or OS/2 executable (`MZ`), an
  ELF or a Mach-O file the archive is searched for in the first 1 MiB, and a signature
  counts only when a sound archive header follows it. Other files have to start with
  the archive.
- Not supported: encrypted files; archives with encrypted headers, which open with
  nothing listed and are reported; other unpack versions and methods. A RAR 5 file
  with a dictionary above 1 GiB is decoded as long as no match reaches back further
  than 1 GiB.
- A RAR 1.50 to 4.x archive whose archive header fails its checksum is rejected as
  corrupt. A file header that fails its checksum (RAR 1.50 to 4.x and RAR 5) is damage:
  the listing ends there.
- Every file is verified before it is yielded: its length against the declared size
  and its contents against the stored checksum (CRC-32; in RAR 5 also the BLAKE2sp
  hash when one is recorded; the 16-bit checksum of the RAR 1.3/1.4 container). For a
  file split across volumes the last part carries the checksum of the file, and the
  checksums the other parts carry of their own packed bytes are verified too. A RAR 5
  file that carries neither a CRC-32 nor a BLAKE2sp hash is yielded unchecked, and so
  is an empty file of the RAR 1.50 to 4.x format.
- A file that is encrypted, of an unknown unpack version or method, corrupt (decoding
  error, wrong length, checksum mismatch) or incomplete is left out; the other files
  are still yielded and the traversal reports one recoverable
  `ContainerEntriesSkipped` diagnostic that spells out the first three problems and
  counts the further ones. In a solid archive a file that cannot be decoded, or a split
  file whose pieces are not all there, also takes the later files that depend on it
  with it (in RAR 1.x every later compressed file of the archive); a file that merely
  fails its checksum does not. An empty file is yielded as an empty file whatever
  happened to the files before it. A damaged or truncated block header ends the listing
  there, keeps the files found so far, is reported, and in the RAR 1.50 to 4.x and RAR 5
  formats also ends the volume set.
- In the RAR 1.50 to 4.x format an entry is a directory by its header flags alone
  (unpack version 20 and above) or by its DOS or OS/2 directory attribute (below 20);
  an empty entry that merely has a directory attribute is yielded as an empty file.
- Links: a Unix symbolic link of the RAR 1.50 to 4.x format is yielded as a file whose
  contents are the link target, as stored. So is a RAR 5 symbolic link or junction (a
  target over 4,096 bytes is left out and reported); a RAR 5 hard link or file copy is
  yielded with the contents of the file it refers to, and one whose file could not be
  read is left out and reported. Links are never followed.
- An old version of a file kept in a RAR 5 archive is yielded under its name followed
  by `;` and the version number (`hello.txt;1`).
- The compression-ratio limit (1000:1, measured over at least 64 packed bytes) applies
  to RAR 2.9 to 7 files; for a solid archive it is applied to the files of one solid
  group together, since a file that repeats earlier ones packs to almost nothing.
  Files over the limit are still read while they total at most 16 MiB per archive, so
  that constant data such as a blank disk image is not refused. A RAR 5 file of
  undeclared size must also fit the remaining volume-set output budget. Retained files
  and copies share 1000 times the set's input size, with a 16 MiB minimum and a 4 GiB
  maximum. The over-ratio exemption also applies once across the set.
- File names of the RAR 1.3/1.4 container, and names of the RAR 1.50 to 4.x format that
  have no Unicode form and are not UTF-8, are read as code page 437.
- Multi-volume sets are read through their first volume, which lists the files of every
  volume and joins files split across them. Both naming schemes are followed:
  `name.part1.rar`, `name.part2.rar`, ... and `name.rar`, `name.r00`, `name.r01`, ....
  A self-extracting first volume (`name.part1.exe` or `name.part1.sfx`, `name.exe` or
  `name.sfx`) is followed by `name.part2.rar` or `name.r00` in the same way.
  Later volumes are looked up next to the first one — in the same directory for a file
  on disk, in the same parent container when nested — and are not listed again when
  an opened archive reader consumed them.
- A missing volume leaves out the files that need it and is reported as one recoverable
  `ContainerEntriesSkipped` diagnostic; when one of the next eight volumes is present,
  reading continues there, so files that lie entirely in later volumes are still
  yielded (in a solid set only from the next file that starts a solid group). A volume
  without its predecessor opens on its own and carries the rest of the set. Data passed as bytes has no siblings, so a file
  that continues in another volume is left out and reported rather than truncated.
  The volumes of a set are held in memory together while it is read.

## LHA / LZH Archives

Requires the `amiga` feature (`ContainerFormat::Lha`). Decoded natively, also in `no_std`
and `wasm32` builds; the reader was written from the format specification in
[docs/lha/](lha/README.md).

- Header levels 0, 1, 2 and 3, including extended headers and 64-bit sizes. Detected by
  a valid entry header at offset 0 (signature, header level and header checksum or
  CRC), not by the `-lh` / `-lz` signature alone. Files with other data before the first
  header are not detected, except self-extractors, nor are archives whose first entry
  uses a `-pm` method.
- Self-extracting archives of LHarc and LHA for DOS (`.exe`, `.com`), of Windows tools
  (`.exe`, 16-bit and 32-bit) and of LhA for the Amiga (`.run`) are read like the archive
  they carry; the program itself is not listed. In a Windows program the archive has to
  start directly behind the program image. They cannot be edited.
- An archive cut into `NAME.1`, `NAME.2`, ... (or `NAME.001`, ...) opens as one archive
  from its first file when all parts are there (with the `dos` feature as well). If a part
  is missing, the first file yields what it holds and reports the rest, and the other
  parts stay plain files. As with other sets, data passed as bytes has no siblings.
- Compression methods `-lh0-` and `-lz4-` (stored), `-lh1-`, `-lh4-`, `-lh5-`, `-lh6-`,
  `-lh7-`, `-lzs-` and `-lz5-`. The method is reported as `compression_method`
  (`lh5`, `lzs`, ...); stored entries report none.
- Files are yielded as `<archive>/<dir>/.../<name>`, sorted by path. Directory entries
  (`-lhd-`) and symbolic links are not yielded. Paths are made relative: empty, `.` and
  `..` components are removed (a level 1 to 3 name header that is only `.` or `..`
  becomes `_`, so the file does not take the path of its directory), `\`, `:` and
  control characters in a component become `_`, and a file without a name is called
  `unnamed`. Names are read as UTF-8 when they are well-formed UTF-8 and as
  ISO 8859-1 otherwise; other code pages (CP437, Shift-JIS) are not converted. Their
  bytes `80` to `9F`, which ISO 8859-1 maps to control characters, are written as
  `%80` to `%9F` so that different stored names stay different.
- Every entry must decode to exactly its declared length and match its CRC-16. An
  entry that is corrupt, truncated, over the output limit or of an unsupported method
  (`-lh2-`, `-lh3-`, `-lhx-`, `-pm0-` to `-pm2-`, ...) is left out. Everything
  decoded from one archive together may not exceed 2048 times the bytes its entries
  occupy (headers and packed data; bytes after the end marker do not count), or 16 MiB
  if that is more, so that a blank disk image, which packs to a few hundred bytes, is
  read. Entries that fail after decoding count like delivered ones, and an
  entry whose declared length is above what is left is not decoded and does not use
  any of it. An entry list that ends early (an invalid header, a truncated
  archive) keeps the entries found so far. In all these cases every readable file is
  still yielded and the traversal reports one recoverable `ContainerEntriesSkipped`
  diagnostic.

## Amiga Disk Images (ADF)

Requires the `amiga` feature (`ContainerFormat::Adf`).

- Floppies (DD, HD) and volumes of hard disks: a hardfile without a partition table
  (`.hdf`) or a partition of an [RDB disk](#amiga-hard-disk-images-rdb). Detected by a
  `DOS\0`–`DOS\7`, `muF\0`–`muF\5` or `muFS` boot block plus a checksum-valid root block.
  Gzip-wrapped images (`.adz`, `.adf.gz`, `.hdz`) work through the gzip layer.
- OFS and FFS, including the international, directory-cache and long-name variants, with
  blocks of 512 to 32,768 bytes and any number of reserved blocks. Block size and root
  block are found from the volume alone. Names are converted from Latin-1. Directory
  caches are ignored. The hard disk part was written from the format specification in
  [docs/rdb/](rdb/README.md).
- Not supported: non-DOS (trackloader) disks. Comments, protection bits and the
  volume name are not reported, nor are empty folders.
- [Editing](#amiga-volumes) covers `DOS\0` to `DOS\7` volumes with blocks of 512 bytes.
- Floppies: hard and soft links are not listed. Damaged blocks (bad checksums, pointers
  outside the image, loops) are left out, and a file is cut where its damage starts. An
  image counts as a floppy if it has 1760 to 1848 or 3520 to 3696 blocks of 512 bytes (80
  to 84 cylinders), or its root is block 880 or 1760 of 512 bytes, unless it has long names
  or a multi-user type. That holds for a hardfile or partition of such a size as well.
- Hard disk volumes: a hard link to a file is an entry with the contents of the file and
  its own date. Soft links and links to directories are not listed; their number is
  reported. A file of which a part is missing is left out. A file with a damaged OFS data
  block is yielded as stored and reported. All files and links together may yield at most
  twice the size of the volume (at least 16 MiB, at most 4 GiB); files beyond that are left
  out and reported. Folders nest up to 64 levels deep.
- All files are copied into memory when a volume is opened, also to list it or to read one
  file, so a volume needs up to its own size in memory once more, twice that with many hard
  links.
- In both cases every readable file is still yielded and the traversal reports one
  recoverable `ContainerEntriesSkipped` diagnostic.

## Amiga Hard Disk Images (RDB)

Requires the `amiga` feature (`ContainerFormat::Rdb`). Read natively, also in `no_std` and
`wasm32` builds; the reader was written from the format specification in
[docs/rdb/](rdb/README.md).

- Detected by an `RDSK` block (or `CDSK`, MacroSystem Casablanca) with a valid checksum in
  one of the first 16 sectors of 512 bytes. The extension (`.hdf`, `.hdz`) is not needed.
  Such a disk is found before a PC partition table in the same image. A block left over
  from an earlier use of the disk does not hide another volume: unless one of the partitions
  holds an AmigaDOS, PFS or SFS volume, an ADF, UFS, BFS, ISO 9660, UDF, FAT, HFS, Apple
  Partition Map, GPT or NeXT layout of the whole image is opened instead. A disk inside a PC
  partition (type `0x76` or `0x30`) opens below the MBR entry.
- Every partition is one entry with its bytes, in the order of the list, and is then
  opened by its content, not by its DosType: OFS and FFS volumes open as
  `ContainerFormat::Adf`, and UFS and other known volumes as what they are. PFS, SFS and
  anything else unknown stays a plain entry. The bytes are not copied. A partition that
  contains the partition table itself is listed but not opened, and one that overlaps an
  earlier partition is opened only if it holds a volume, not another disk or an archive. One
  with exactly the bytes of an earlier partition is listed but not opened.
- An entry is named after its drive (`DH0`) when that is a valid file name and no other
  partition has it (compared without regard to case); otherwise, and always with
  `numeric_identifiers`, it is `p<n>.img`, where `n` is the zero-based position in the list.
- File systems that the disk carries for its partitions follow as `FileSystem-DOS3`,
  `FileSystem-PFS3`, ...; a further one for the same type gets its position as suffix
  (`FileSystem-DOS3-2`). They are Amiga programs and are never run.
- Partitions that lie outside the image, or have an impossible position, are left out;
  one that ends beyond the image is cut. A damaged list keeps the partitions before the
  damage. All this, and a list of bad blocks (which is not applied), is reported as one
  recoverable `ContainerEntriesSkipped` diagnostic. At most 1024 partitions are read.
- Not supported: byte-swapped dumps, disks with older partition tables (A2090), an `RDSK`
  block beyond the first 16 sectors. DosType, flags and boot priority are not reported.
- Read-only: `edit()` refuses the disk and with it the volumes inside.

## DMS Archives

Requires the `amiga` feature (`ContainerFormat::Dms`, extensions `.dms` and `.fms`). Decoded
natively, also in `no_std` and `wasm32` builds; the reader was written from the format
specification in [docs/dms/](dms/README.md). Archives of floppy disks made by Disk Masher
System and Device-Masher System (versions 1.00 to 2.04). Read-only.

- Detected by content under any name: the signature `DMS!` and a file header with a valid
  CRC, or one with a wrong CRC directly followed by a valid track header. Self-extracting
  programs are not detected.
- The disk is yielded as `<name>.adf`, named after the archive without its last extension, and
  opens as the file system it holds: AmigaDOS, or FAT (`dos` feature) for PC disks, which get
  the same extension. It is also an entry when no file system is found.
- All compression modes: stored, simple, quick, medium, deep, heavy 1 and heavy 2. The
  method is reported as `compression_method` (`heavy1`, `deep`, ...): the highest mode among
  the tracks of the entry, as DMS mixes in simpler ones where they save space.
- The image has 80 cylinders, or up to 84 if the archive has them. Archives of single
  cylinders (patches) give an image with zeros for the others, and the missing ones are
  reported. If a cylinder is stored more than once, the last one counts.
- Banners are yielded as `banner.txt`, boot block adverts as `advert.txt` (the whole boot
  block) and `FILE_ID.DIZ` under that name, exactly as stored: usually Latin-1, often with
  terminal control sequences. Further ones, and the images of further disks, are numbered
  (`banner-2.txt`).
- Files archived by DMS 2.x (`.fms`, or added to a `.dms`) are yielded under their stored
  names, converted from Latin-1. Volume names, empty components and `..` are removed.
- The checksum of every track is verified. A damaged cylinder keeps what could be decoded,
  the rest of it is zero, and it is reported by number and cause. Damaged files and texts are left out
  and reported. A wrong CRC over data whose checksum still matches is only reported; one over
  the name of a file means that the name may be wrong.
- A track header with a wrong CRC ends the archive, as does anything that is not a track. Data
  after the last track is reported with its offset.
- An encrypted archive is reported as such, with its cylinders and the number of its texts,
  and is not decoded; there is no way to give a password. Its `FILE_ID.DIZ` is not encrypted and is yielded.
- A few archives need a match distance left over from an archive that was made before them,
  and xDMS and the original programs reject them. It is searched for, and the report says that it was
  guessed.
- Everything held may not exceed 1024 times the size of the archive (at least 16 MiB, at
  most 4 GiB), and the data decoded by the modes from quick to heavy, before runs are expanded
  and with repeated cylinders, not 64 times (at least 16 MiB); the rest is not read, and this
  is reported. At most 65,536 tracks are read, and 1024 texts for each disk or file.
- All findings are reported in one recoverable `ContainerEntriesSkipped` diagnostic.

## NeXT Disk Labels

Requires the `next` feature (`ContainerFormat::NextDisklabel`). Read natively, also in
`no_std` and `wasm32` builds; the reader was written from the format specification in
[docs/ufs/](ufs/README.md). The partition table of NeXTSTEP, OPENSTEP and Rhapsody
floppies, hard disks and CD-ROMs.

- Detected by a `NeXT`, `dlV2` or `dlV3` label with a valid checksum at byte 0, 7680,
  8192, 15360, 16384, 23040 or 24576 of the image (the copy positions for 512-, 1024-
  and 2048-byte device sectors); the first valid copy is used, so a damaged or missing
  first copy does not matter. The label must also have a sector size of 512, 1024, 2048
  or 4096, a position field that agrees with where it was found, the uninitialised flag
  clear, and at least one partition that starts inside the image. No extension is
  needed or used.
- Probed before UFS, BFS, Lisa, HFS, FAT, GPT, MBR, ISO 9660 and UDF. A label behind a
  PC boot sector (Intel floppies and whole-disk Intel installs) is used only when the
  boot sector's partition table is empty; with a partition in use the image opens as
  MBR.
- Labels are big-endian on every platform, Intel media included.
- Each partition in use is one entry holding the partition's bytes, named `p0.img` to
  `p7.img` by its index in the label. When the label has a single partition it is named
  after the label's volume name instead; `with_numeric_identifiers` keeps `p0.img`. In
  that name `/`, `\`, `:` and bytes outside printable ASCII become `_`.
- The entry is detected by content like any other file: a UFS volume opens as
  `ContainerFormat::Ufs` below it. The label's file system type string is ignored, and
  a partition that holds something unrecognised stays a plain file entry. A labelled
  image always opens as the label, also with one partition; it never opens directly as
  UFS.
- Intel hard disks may keep the label inside a PC partition of type `0xA7`. Such a disk
  opens as `ContainerFormat::Mbr` (`dos` feature) and the label is found in the
  partition entry; the label's absolute sector numbers are resolved against the
  partition. This layout is implemented from documentation and checked against a
  synthetic image only; no real disk of this kind was available.
- Not listed: the front porch (boot blocks and label copies) and unused partition
  entries.
- Not supported: labels at any other position (the image is never scanned for one), BSD
  and Sun disk labels.
- Damage: a copy with a bad checksum is passed over for the next one; an image with no
  valid copy is not a NeXT disk label. A partition that ends beyond the image is cut
  at its end; one that starts beyond it, or that contains the label copy describing
  it, is left out. A partition that overlaps an earlier one is left out and the
  traversal reports one recoverable `ContainerEntriesSkipped` diagnostic.

## UFS Volumes

Requires the `next` feature (`ContainerFormat::Ufs`, extension `.ufs`). Read natively,
also in `no_std` and `wasm32` builds; the reader was written from the format
specification in [docs/ufs/](ufs/README.md). UFS1, the Berkeley Fast File System, as
written by NeXTSTEP, OPENSTEP and Rhapsody and by 4.2BSD, 4.3BSD, 4.4BSD and NetBSD.

- Detected by the magic `0x00011954` of the superblock at byte 8192 of the volume, in
  either byte order, plus consistent superblock fields and a root directory (inode 2)
  that starts with its own `.` record. The magic alone is not enough. Found as a bare
  volume image under any name and as a partition of a NeXT disk label; probed right
  after the label and before BFS, Lisa, HFS, FAT, GPT, MBR, ISO 9660 and UDF.
- Big-endian and little-endian volumes; the byte order is the volume's, not the
  machine's (NeXTSTEP and OPENSTEP media for Intel are big-endian). Block sizes from
  4096 to 65536 bytes, fragment sizes from 512 bytes up to the block size, at most 8
  fragments per block.
- Both generations: the 4.2BSD/4.3BSD layout (NeXTSTEP, OPENSTEP) and the 4.4BSD layout
  (Rhapsody, NetBSD; directory records with a type byte).
- Regular files are entries, read through direct, single, double and triple indirect
  blocks; a last block stored as fragments is read to the file's length. Holes read as
  zeros. Empty files are listed. Entries are yielded sorted by path.
- Hard links: every name is an entry with the full content.
- Names are taken as UTF-8; bytes that are not valid UTF-8 become U+FFFD. `\`, `:` and
  control characters are replaced by `_`. Names that differ only in case are separate
  entries; see [extraction](#extraction-semantics) for what happens on a case-insensitive
  filesystem.
- `Metadata::mode` holds the permission bits as an `ls`-style string (`-rwxr-xr-x`,
  with set-user-id, set-group-id and sticky as `s`/`S` and `t`/`T`).
- Not listed: directories as such (so empty directories do not appear), `.` and `..`,
  symbolic links (they are not followed either), device nodes, FIFOs, sockets and
  whiteouts.
- Not supported:
  - UFS2: not detected as UFS.
  - Volumes that do not start at the first byte of the data: BSD and Sun disk labels
    are not interpreted, and the image is never scanned for a superblock. Backup
    superblocks are not used.
  - Owners and groups (there is no `Metadata` field for them). The modification time
    is in `Metadata::modified`.
- Limits: the contents and paths of all listed files together may not exceed twice the
  volume size (at least 16 MiB, at most 4 GiB); a file that does not fit is left out on
  its own and smaller files after it are still listed. At most 4,194,304 files and
  directories. Directories nested more than 63 levels below the root are not entered.
  A directory reachable under a second name is entered once.
- Damage: a volume whose superblock or root directory fails the checks is not detected
  at all. A truncated image is accepted. Left out are files with a block or indirect
  block outside the volume or the image, names with an inode outside the volume or of
  an unknown type, names containing `/` or a zero byte, and the rest of a directory
  from a malformed record, an unallocated block or a block outside the volume on. Every
  other file is still yielded and the traversal reports one recoverable
  `ContainerEntriesSkipped` diagnostic.

## BeOS Volumes (BFS)

Requires the `beos` feature (`ContainerFormat::Bfs`, extension `.bfs`). Read natively,
also in `no_std` and `wasm32` builds; the reader was written from the format
specification in [docs/bfs/](bfs/README.md).

- Detected by the `BFS1` superblock at byte 512 of the volume (Intel BeOS and Haiku) or
  at byte 0 (PowerPC BeOS), tried in that order, in little-endian or big-endian byte
  order at either position. All three magic numbers and the byte-order mark must match,
  the block size must be 1024, 2048, 4096 or 8192 bytes and equal the i-node size, the
  flags word must say clean or dirty, the allocation group fields must agree with the
  block count, and the root directory run must lead to a live directory i-node. The
  unrelated SCO / UnixWare "Boot File System" (`mkfs.bfs`) is not detected.
- Probed after the NeXT disk label and UFS and before Lisa, HFS, FAT, GPT, MBR and
  ISO 9660, whose signatures the boot area of a volume can imitate.
- The volume is found as a bare image (a partition dump) and inside an MBR partition,
  where it is detected by its content, not by the partition type `0xEB`: the disk opens
  as `ContainerFormat::Mbr` (`dos` feature) and the volume is the partition entry.
- Apple Partition Map discs (BeOS for PowerPC CDs) open as `ContainerFormat::Apm`
  (`macintosh` feature) and the volume is the `Be_BFS` partition entry, next to the
  disc's HFS partition. Without `macintosh` the volume is read only when its partition
  is opened on its own.
- Regular files reachable from the root directory are listed as
  `<image>/<dir>/.../<name>`, sorted by path, with the data stream as content (direct,
  indirect and double-indirect block runs). Empty files are listed. The volume name is
  not part of the path. The Trash is an ordinary directory and is listed.
- Names are taken as UTF-8 as stored: no normalisation and no case folding, so names
  that differ only in case are separate entries. Bytes that are not valid UTF-8 are
  written as `%XX`, so that different stored names stay different. `\`, `:` and control
  characters in a name are replaced by `_`; when that would give two files the same
  path, the changed name keeps those characters as `%XX` instead (`a:b` beside `a_b` is
  listed as `a%3Ab`).
- `Metadata::mode` holds the permission bits as an `ls`-style string (`-rwxr-xr-x`)
  and `Metadata::modified` the modification time. Owner, group and creation time are
  not reported.
- `Metadata::extended_attributes` holds the file's BeOS attributes (`BEOS:TYPE`, icons and
  so on), whether they are stored in the i-node or in an attribute directory. The item in
  which the i-node repeats the file name is left out. Bytes of a name that are not valid
  UTF-8 are written as `%XX`. Attributes of directories are not reported.
- Not listed: directories as such (an empty folder leaves no trace), symbolic links
  (never followed), special nodes, deleted files, attribute directories, the index
  directory and its indices.
- Not supported:
  - Log replay. The volume is read as it is on disk, so an image of a volume that was
    not unmounted cleanly can show the state before its last changes; nothing is
    reported.
  - Directory trees with a node size other than 1024 bytes.
- Damage: a truncated image, or a volume smaller than the image, still opens. Left out
  are files whose block runs leave the volume or the image, cover less than the file
  size (nothing is zero-filled or cut short) or whose size exceeds the volume; entries
  with an empty name, a name over 255 bytes or one containing a zero byte or `/`;
  entries that name a free, deleted, attribute or index i-node; a second entry with a
  path already listed; directories reached a second time (loops and cross-links),
  nested deeper than 128 levels or with an unreadable tree; and the subtree of a damaged
  tree node. File data, paths and 64 bytes per file together may not exceed the image
  size (at least 16 MiB), and neither may the directory trees read; the listing ends
  where the first limit is reached, or when more i-nodes were read than the volume has
  blocks. Attributes are read after all files, from what the files left of these limits,
  with 64 bytes per attribute on top of its name and value. A damaged attribute, a second
  one with the same name and those beyond the limit are left out and counted as skipped
  items; the file is kept.
  Every other file is still yielded and the traversal reports one recoverable
  `ContainerEntriesSkipped` diagnostic that counts the skipped items and spells out the
  first. Only a volume that fails the detection checks fails to open.

## Apple Lisa Disk Images

Requires the `lisa` feature (`ContainerFormat::LisaFs`, extension `.dc42`). Read natively,
also in `no_std` and `wasm32` builds; the reader was written from the format
specification in [docs/lisa/](lisa/README.md).

- Detected by content: one of the first 100 blocks must be tagged as the volume header
  (file ID 1, relative page 0) and pass the header checks (on-disk version 14, 15 or 17,
  512-byte blocks, consistent block counts and S-list geometry). The sector tags are
  required, so an image without tag data is never a Lisa volume.
- Probed before HFS and MFS. A DiskCopy 4.2 image is a Lisa disk only when it holds that
  tagged volume header; otherwise it falls through to the Macintosh reader, so a
  Macintosh disk named `.dc42` still opens as `ContainerFormat::Hfs`.
- Image forms:
  - DiskCopy 4.2 with 12 tag bytes per block (diskettes) or 20 (hard disks). The header
    is checked as described under "HFS Plus and HFSX Volumes"; the checksums are not
    verified.
  - Twiggy diskettes (DiskCopy 4.2 encoding byte `54`, 1702 blocks): the second side is
    put back into logical order, and the drive's bad-block table is applied.
  - DART images of the tagged disk kinds (400K and 800K), with fast (run-length), best
    (LZH) or no compression.
  - Raw ProFile dumps of 532-byte blocks, with or without a BLU header block. The tag
    may come before or after the data, and the blocks may be in logical order or in the
    ProFile's 5:1 interleaved device order; the layout is decided from the tags, not
    from the file name. A dump without a header block must be a multiple of 532 bytes
    and at least 64 blocks long. DiskCopy 4.2 images with 20-byte tags get the same
    block-order test.
- On-disk versions 14, 15 (flat catalog) and 17 (catalog tree).
- Every file the catalog names is an entry, including system files such as `system.os`
  and empty files. Entries are sorted by path. Directories of version 17 volumes become
  path components; a file whose directory chain is broken, loops or is deeper than 16
  levels is listed directly under the root.
- Names are converted from the Lisa character set to UTF-8 and keep their stored case:
  bytes 0x80 to 0xD8 as in Mac Roman, 0x7F as U+2588, bytes below 0x20 and above 0xD8
  as U+FFFD. A `/` inside a name becomes `-`; `\`, `:` and control characters become
  `_`, and a name of `..` becomes `_`. Office System disks show their internal names
  (`{T3}obj`, `{D109T3}`); the desktop names kept in the file labels are not read.
- `Metadata::modified` holds the file's modification date (zone-less). File labels,
  the other dates, file types and passwords are not surfaced. Password and protection flags are ignored and the contents are delivered as
  stored.
- All files together may not exceed twice the image size (at least 16 MiB); a decoded
  DART image counts against the same limit.
- Not listed: the boot blocks, volume header, allocation bitmap, S-list and catalog,
  file leaders, deleted entries, directories as such, and anything reachable only
  through tags and not through the catalog.
- Not supported:
  - Images without tag data, 24-byte tags and 536-byte blocks, and truncated images.
  - Lisa Monitor (UCSD p-System) and Xenix disks.
  - MacWorks disks as Lisa volumes: in a DiskCopy 4.2 or DART image they open as
    `ContainerFormat::Hfs` (`macintosh` feature); a raw 532-byte dump of one is not
    opened.
  - The backup volume header: a volume whose primary header is damaged is not
    recognised.
- Damage: left out are files whose S-list entry is stale, whose data pages are tagged
  as another file's, or whose file map has an extent outside the volume; a file whose
  map is shorter than its length, or whose catalog and S-list sizes differ, is cut to
  the smaller. An invalid catalog node ends the listing and keeps the files found so
  far. Once the size limit is reached, or reading unreadable entries has cost more than
  four times the volume's blocks, the remaining entries are not read. Every other file
  is still yielded and the traversal reports one recoverable `ContainerEntriesSkipped`
  diagnostic. A DART image with a chunk that does not decode fails to open.

## Game Archives: WAD2/WAD3, GRP and HOG

Require the `game` feature, read natively (also in `no_std` and `wasm32` builds) and
**read-only**. An archive around one can still be edited, with the inner one kept or replaced
as a whole.

| Format | Files |
|:--|:--|
| `ContainerFormat::Wad2` | `WAD2` of Quake and `WAD3` of Half-Life (textures, pictures, fonts); Doom's `IWAD` and `PWAD` open as `Wad` |
| `ContainerFormat::Grp` | group files of Build engine games (Duke Nukem 3D, Shadow Warrior, Redneck Rampage) |
| `ContainerFormat::Hog` | `DHF` of Descent 1 and 2, `HOG2` of Descent 3 (`.hog`, `.mn3`, `.d3m`) |

- Detected by content under any name. `DHF` files, whose signature has only three letters,
  must also start with sensible records.
- Members come in stored order, with empty ones and repeated names. Textures, pictures and
  sounds are given as stored, and names get no extension.
- WAD2/WAD3 lumps marked as compressed are left out as unsupported; no such file is known.
- A member that is not complete is left out, the others are listed, and the traversal reports
  one `ContainerEntriesSkipped` diagnostic. A `GRP` or `HOG2` file cut within its directory
  fails to open, and so does a WAD2/WAD3 file cut almost anywhere, as its directory is
  normally at the end.
- A `DHF` file has no directory, so a cut between two members goes unnoticed.
- Data after the last member of a `DHF` or `HOG2` file is reported by the same diagnostic.
  In WAD2/WAD3 and GRP files, data that belongs to no member is ignored.

## ZIP Archives

`common` feature (`ContainerFormat::Zip`).

- Detected by a leading `PK` signature. Archives behind prepended data (self-extractor
  stubs) are found from the end-of-central-directory record, when the name ends in
  `.zip` or no other format matches.
- Stored, deflate, bzip2 (method 12), LZMA (method 14) and XZ (method 95) entries are
  decoded natively, also in `no_std` and `wasm32` builds. An LZMA entry ends at its
  end-of-stream marker when general-purpose flag bit 1 announces one and at its declared
  size otherwise. `Metadata::compression_method` is `deflate`, `bzip2`, `lzma` or `xz`.
  An entry that is encrypted, uses another method, fails its size or CRC-32 check,
  or shares its data with other entries beyond the archive's own length is left out;
  every readable entry is still yielded and the traversal reports one recoverable
  `ContainerEntriesSkipped` diagnostic. Retained data from all entries in a ZIP shares
  a 4 GiB cap. An entry that would exceed the remainder is skipped before decoding,
  so a later, smaller member can still fit.
- All central directory headers inside the declared directory size are listed, also
  when the 16-bit entry count is smaller (writers without ZIP64 wrap it at 65536).
- Names: Info-ZIP Unicode Path field, then UTF-8 when flagged or when the bytes are
  valid UTF-8 (macOS and Unix writers omit the flag), otherwise CP437. A backslash is a
  path separator only in entries made on FAT, HPFS or NTFS hosts.

## cpio Archives

Requires the `common` feature (`ContainerFormat::Cpio`). Decoded natively, also in `no_std`
and `wasm32` builds.

- Detected by content: the old binary format in either byte order, the portable octal
  format (`odc`), the SVR4 format (`newc`, used by RPM and initramfs) and its variant with
  checksums (`crc`). The PWB format of 1976 is not supported.
- Regular files are listed. Symbolic links and devices are not. Every hard link has the
  data of its file, though `newc` and `crc` archives store it once.
- `crc` checksums are verified; a file that fails is left out with a
  `ContainerEntriesSkipped` diagnostic. The other variants have no checksums.
- Archives that follow one another, as in an initramfs, are read as one. Other data after
  the end is reported, not read.
- Compressed archives (`.cpio.gz`, `.cpio.xz`, ...) open through the compression formats.
  A `.cpgz` file, as Finder and `ditto` write it, yields `<name>.cpio`.
- The data stays in the archive until it is visited, so memory use does not grow with the
  size of an archive opened by path.
- Data yielded again for hard links is limited to 1000 times the archive size (at least 16 MiB, at
  most 4 GiB).

## xar Archives

Requires the `macintosh` feature (`ContainerFormat::Xar`). Decoded natively, also in
`no_std` and `wasm32` builds. The format is that of macOS installer packages (`.pkg`), Safari
extensions (`.safariextz`) and `.xar` files.

- Detected by content. Data can be stored or compressed with zlib, bzip2, or LZMA (`.xz` or
  `.lzma` streams).
- The table of contents must match its checksum if it has one. SHA-1, SHA-256, SHA-512 and MD5
  checksums of each file are verified; a file that fails is left out with a
  `ContainerEntriesSkipped` diagnostic. Signatures are not checked.
- Files are decoded one at a time while visiting. Stored ones, such as the payloads of
  packages, are read in place and can be of any size; compressed ones have at most 4 GiB each.
- Output is limited to 2048 times the archive size (at least 16 MiB, at most 4 GiB or 64 times
  the archive size, whichever is more). A file counts with its stored size if that is larger.
- An archive can have as many files and extended attributes together as it has bytes, but at
  least 65,536 and at most 1,000,000.
- Resource forks and Finder info appear like those of other Mac formats. Other extended
  attributes and symbolic links are not listed. A hard link has the data of its file.
- The `Payload` of an installer package is a compressed cpio archive, which opens with the
  `common` feature. Payloads in Apple's pbzx format (`ContainerFormat::Pbzx`), as
  `pkgbuild --compression latest` writes them, are chunks of `.xz` or stored data. They are
  detected by content and yield one file, named like that of a gzip file. All chunks must
  decode to their declared sizes. `pkgbuild` writes no checksums, so damage inside a chunk may
  go unnoticed.
- With `EntryType::Leaves`, and in the CLI and Python's `walk`, a cpio archive in a pbzx file
  is read chunk by chunk. Memory use is then the largest file plus one or two chunks (usually 16 MiB
  each), and only the files in a damaged chunk are left out. Its files come in the order in
  which their data is stored. With `EntryType::All` or `Containers`, the archive is an
  entry itself: it is decoded in full, up to 4 GiB.

### Installer Packages

These package layouts open down to the installed files. They need the `common` feature, and
flat packages also `macintosh`. Older packages are folders, usually inside a disk image, tar
or ZIP archive; a folder on disk can be opened as well.

| Used by | Payload | Read as |
|---|---|---|
| NeXTSTEP, OPENSTEP | `Name.pkg/Name.tar.Z` | compress, tar (V7, or NeXT's own headers with 225-byte names) |
| NeXTSTEP on several floppies | `Name.pkg/Name.tar.Z.1`, `.2`, ... | the same, [joined](#unix-compress-files) when the parts are in one folder |
| NeXT downloads | `Name.pkg.compressed`, `Name.compressed` | compress, tar with the package folder |
| Rhapsody, Mac OS X Server 1.x, Mac OS X 10.0 | `Name.pkg/Name.pax.gz` | gzip, cpio |
| Mac OS X 10.1 | `Name.pkg/Contents/Resources/Name.pax.gz` | gzip, cpio |
| Mac OS X 10.2 to 10.4 | `Name.pkg/Contents/Archive.pax.gz` or `Archive.pax` | gzip or stored, cpio or tar |
| Metapackages | packages in a `Name.mpkg` folder | as the packages in it |
| Mac OS X 10.5 and later, flat | `Payload` and `Scripts` in a xar archive, or in packages inside it | gzip, bzip2 or pbzx, cpio |
| macOS 12 and later, `pkgbuild --large-payload` | `LargeSegmentedPayload` in the same places | gzip, cpio |

- Files are named by their path in the payload, not by where the package installs them. The
  `.bom`, `.info`, `.sizes`, `PackageInfo` and `Distribution` files are listed as they are.
- gzip, bzip2 and pbzx payloads can be larger than 4 GiB where they are read in pieces; see
  [below](#archives-in-compressed-files) and above. A single file has at most 4 GiB, so a
  larger one in a `LargeSegmentedPayload` is not read.

## Archives in Compressed Files

A TAR or cpio archive in a gzip, bzip2, Zstandard, xz, `.lzma` or `.Z` file (`.tar.gz`,
`.tar.xz`, `.cpio.gz`, installer payloads) is not held in memory if it is larger than 16 MiB and is not needed as an entry:
with `EntryType::Leaves`, in the CLI and in Python's `walk`.

- bzip2 files, xz files whose blocks are at most 32 MiB each (as `xz -T0` writes with the
  default preset), `.lzma` and `.Z` files are decoded once. Each block is verified before
  anything in it is delivered; `.lzma` and `.Z` have no checksums.
- gzip and Zstandard files and xz files with larger blocks (`xz -T1` writes a single one) are
  decoded twice, once to verify and list them and once to read their files, as their checksums
  come after all of the data.
- Damage in a file that is decoded twice rejects it as a whole. In one that is decoded once,
  the files in front of the damage are delivered, and the damage is reported as a
  `RootTraversalFailed` diagnostic, or `NestedContainerTraversalFailed` if the compressed file
  is in another container. The CLI exits with status 1 for the former, but has extracted
  the files in front. Damage in the first 16 MiB of the archive
  rejects that as a whole as well.
- Memory use is that of the largest file in it plus up to about 40 MiB for gzip, bzip2 and
  `.Z`. Zstandard also needs the frame window for each active decoder, and xz and `.lzma` need
  up to about three times the dictionary (8 MiB with `xz -6`, 64 MiB with `xz -9`), or the
  largest block when they are decoded once.
- Files come in the order in which they are stored, not sorted by path. Hard links in a cpio
  archive that is decoded once come with the file that has the data, or in their own place if
  that came earlier.
- In a file that is decoded once, what comes later is not known yet. The file is decoded a
  second time only if that may matter: for cue sheets and files named like their tracks,
  parts of split archives, hard links to earlier files and AppleDouble (`._name`) files. An
  AppleDouble file that comes after its file, with no other one before that, is not applied
  to it but delivered as a file of its own. Archives made by macOS store it first.
- Finding a file out of order, such as an AppleDouble file for the one being visited, decodes
  again from the nearest restart point. So does finding the data for hard links in a cpio
  archive that come after it, once for links to the same file that follow each other within
  4 MiB, without a link to another such file in between. All such lookups together may decode
  8 times the size of the archive (at least 64 MiB). Compressed data that yields less than
  half its size counts as well, so that padding is not free. Lookups beyond find nothing,
  which is reported.
- Listings show the size of the archive, but `Entry::size` of an announced archive is 0 if
  the file does not state it (bzip2, `.Z`, some `.lzma` files).
- The archive may have 4 GiB or 64 times the size of the compressed file, whichever is more.
- With `EntryType::All` or `Containers`, the archive is an entry itself: it is decoded in full,
  up to 4 GiB. So are archives in split `.Z.1` files in every case.
- TAR archives that are not compressed are read in place, whatever the `EntryType`.

## Zstandard Files

`common` feature (`ContainerFormat::Zstd`), with `edit` for writing.

- Detection uses the frame signature. The entry name drops the last extension.
  Both `a.tar.zst` and `a.tzst` yield `a.tar`. The compression method is `zstd`.
- Standard frames concatenate into one payload. The reader skips skippable frames,
  verifies declared sizes and optional checksums, and rejects truncated or trailing data.
  External dictionaries and windows over 128 MiB are unsupported.
- Large TAR and cpio payloads use the [streaming path](#archives-in-compressed-files).
  A backwards lookup can require decoding from the beginning of a frame.

## Bzip2 Files

`common` feature (`ContainerFormat::Bzip2`).

- Detected by the `BZh1`–`BZh9` stream header followed by a block or end-of-stream
  signature, with or without a `.bz2` extension.
- Yields one entry named after the file without its last extension; `.tbz2`, `.tbz` and
  `.tb2` yield `<name>.tar`, which then opens as TAR like the payload of `.tar.bz2`.
- Concatenated streams are decoded as one file and bytes after the last stream are
  ignored. A file with a failing block or stream CRC, or one that is truncated, is
  rejected as a whole, except for [large archives](#archives-in-compressed-files).
- Randomised blocks, written by bzip2 0.9.0 and earlier, are decoded.
- bzip2-compressed blocks in UDIF disk images (`hdiutil` format `UDBZ`) are decoded with
  the `macintosh` feature alone.

## Unix compress Files

`common` feature (`ContainerFormat::Compress`). Decoded natively, also in `no_std` and
`wasm32` builds; the reader was written from the format specification in
[docs/compress/](compress/README.md).

- Detected by content, with or without a `.Z` extension: the `1F 9D` magic, a flags byte
  with both reserved bits (`0x20`, `0x40`) clear and a maximum code width of 9 to 16, a
  literal as first code and a second code the format allows. Files with a reserved bit
  set or another width are not recognised.
- Yields one entry named after the file without its last extension; `.taz` yields
  `<name>.tar`, which then opens as TAR like the payload of `.tar.Z`.
  `Metadata::compression_method` is `lzw`.
- A file cut into `NAME.Z.1`, `NAME.Z.2` and so on, as in NeXT packages on floppies, is read
  through its first part with the `dos` feature, if the parts are in one folder. The first
  part alone yields what it holds. A split file cannot be edited.
- Maximum code widths 9 to 16 are decoded, in block mode (with CLEAR codes) and in the
  older format without the block-mode bit. A file of only the three header bytes yields
  an empty entry; a zero-length file has no magic and is not recognised.
- The format carries no checksum, length or end marker, so damage that still decodes is
  not detected. A truncated file yields what the whole codes before the cut decode to,
  without an error. Bytes after the stream are decoded as further codes; left-over bits
  short of one code are ignored.
- A file with an invalid code (a CLEAR code first, a string code with no code before it,
  a code beyond the string table) or with more than 4 GiB of output is rejected as a
  whole, without partial output, except for [large archives](#archives-in-compressed-files).
- Not supported: the 9-bit dialect of newer ncompress (`compress -b 9`), which keeps
  9-bit codes once its 512-entry table is full. Maximum width 9 is read the historical
  way (10-bit codes from then on) and there is no fallback to the other reading, so such
  a file decodes correctly only when it ends before the table fills. Files without the
  magic are not recognised.

## XZ and LZMA Files

`xz` feature (`ContainerFormat::Xz`). Decoded natively, also in `no_std` and `wasm32`
builds.

- Detected by the six-byte stream header magic, with or without a `.xz` extension.
- Yields one entry named after the file without its last extension; `.txz` yields
  `<name>.tar`, which then opens as TAR (`common` feature) like the payload of `.tar.xz`.
- Concatenated streams are decoded as one file and stream padding between or after them
  is skipped. Any other bytes after a stream make the file invalid, as they do for the
  `xz` tool.
- The LZMA2 and Delta filters and the BCJ (branch/call/jump) filters for executables
  (`xz --x86`, `--powerpc`, `--ia64`, `--arm`, `--armthumb`, `--arm64`, `--sparc`,
  `--riscv`) are decoded in every combination that the format allows, with their start
  offsets. The CRC32, CRC64 and SHA-256 integrity checks,
  the header and index CRCs and the index contents are verified; a file failing any of
  them, or one that is truncated, is rejected as a whole, except for
  [large archives](#archives-in-compressed-files).
- Not supported: reserved integrity check types.
- Legacy `.lzma` files (`xz --format=lzma`, LZMA Utils) have no magic and are opened
  only under a `.lzma` or `.tlz` extension; `.tlz` yields `<name>.tar` like `.txz`. The
  stream ends at its end marker or at the size in its header, and any byte after it
  makes the file invalid, as it does for the `xz` tool. The format carries no checksum,
  so damage that still decodes is not detected. `Metadata::compression_method` is
  `lzma` for these files and `lzma2` for `.xz`.
- LZMA-compressed blocks in UDIF disk images (`hdiutil` format `ULMO`), which are `.xz`
  streams, are decoded with the `macintosh` feature alone.

## Virtual Path Behavior

Examples with `archive.zip` containing `inner.sit` containing `a` and `b`:

- `archive.zip` -> traverse full archive tree.
- `archive.zip/inner.sit` -> traversal scoped to `inner.sit` subtree.
- `archive.zip/inner.sit/a` -> scoped to one internal target path.
- `disc.toast/iso9660.img/SETUP.EXE` -> a file of the ISO 9660 volume of a hybrid disc.

## CLI Usage

### Primary Commands

```bash
unretro tvf archive.sit.hqx
unretro xvf archive.sit.hqx
unretro --list=json -f archive.sit.hqx
```

### Supported Flags (Current CLI)

- `-t`, `--list[=FORMAT]` where `FORMAT` is `tree` (default), `tsv`, or `json`.
- `-x`, `--extract`
- `-f`, `--file=ARCHIVE`
- `-v`, `--verbose`
- `-C`, `--directory=DIR`
- `--strip-components=N`
- `--numeric`
- `--preserve-permissions`
- `--preserve-resource-fork`
- `--preserve-attributes`
- `--preserve-all`
- `--exec=COMMAND`

`--list=json` nests every resource fork (`"name": "rsrc"`) in the `children` of the file
it belongs to, whichever format supplied the fork. A file with
[extended attributes](#extended-attributes) has an `extended_attributes` array of
`{"name": ..., "type_code": ..., "size": ...}`. `type_code` is a string of four characters,
or `0xXXXXXXXX` when they are not printable, or `null`; `size` is the length of the value.
An audio track with [CD-Text](#cd-text) has an `audio` object with the fields that are set.

The [empty folders](#creation-times-finder-flags-and-empty-folders) that a format reports
are listed in `tree` and `json`, after the files. The tree shows them as `name/ - 0 B`. In
JSON a folder has `"size": 0`, an empty `children` array and no `format`; like a file, it is named by its last path component and placed
directly in the container that holds it. `tsv` lists files only.

### Extraction Semantics

Output paths are relative to the virtual path target:

- `xvf archive.zip` extracts from archive root.
- `xvf archive.zip/inner.sit` extracts contents of nested `inner.sit` as root.
- `xvf archive.zip/inner.sit/a` extracts only that file target.
- `xvf archive.zip/hollow`, where `hollow` is an empty folder, creates `hollow`.

Files of one extraction never overwrite each other. Where a second one has the same name, or
one that the filesystem does not tell apart (`README.txt` and `readme.txt` on most macOS and
Windows volumes), it is written as `readme.2.txt`, the next one as `readme.3.txt`. Files that
were there before the extraction are replaced.

Files recognised as containers, including installers (`setup.exe`, `.msi`, `.pkg`), are
extracted as folders of their contents; the original file is not written. In Rust, return
`VisitAction::Handled` to keep one whole.

A nested container that cannot be opened, or of which no data can be read (encrypted,
damaged, an unsupported variant, below the maximum depth or beyond the size budget), is
written as the original file, and the reason is a warning. Empty files in it are extracted
as well, and a resource fork of an empty file counts as data. Where a folder needs the name
of the original file, that is numbered (`inner.2.rar`). If only some of its files cannot
be read, the others are extracted and the warning says what was left out. The first five
warnings are shown with the number of the others; `--verbose` shows all.

Empty folders, those of nested archives included, are created after the files
are written. `--strip-components` and the path checks apply to them as to files, and an
existing folder is left as it is. When a file has the name of the folder or of one of its
parents, the file is kept, the folder is reported and the exit status is 1. `--exec`
ignores empty folders.

With `--preserve-permissions`, files that deny their owner write access get that mode after
all files and forks are written, also when extraction stops early. Extracting again over
such files fails.

With `--preserve-attributes`, extended attributes of the archive are stored with their raw
values as `user.unretro.<name>` on macOS and Linux, so that an archive cannot set
attributes with a meaning to the system, such as `com.apple.quarantine`. Their type codes
are not stored. Attributes that the system refuses, for example because of the length of
the name or value, are reported as a non-fatal warning.

Resource forks are not exploded into per-resource files next to their owner:

- A fork attached to a file (`app/..namedfork/rsrc`) is written as the native fork of
  `app` with `--preserve-resource-fork`, and skipped otherwise. If `app` is a container that
  was extracted to a folder of that name, or the archive named on the command line, the fork
  is left out with a non-fatal warning. A container written whole gets its fork.
- A bare resource-fork file or standalone AppleDouble file inside an archive or
  directory is written as the plain file it is.
- Naming such a fork-only file as the archive (`xvf app.rsrc`) extracts its resources as
  `<TYPE>/<name>` files, the same as `xvf app.rsrc/..namedfork/rsrc`;
  `--preserve-resource-fork` has no effect on it.
- A file with an empty data fork and a native macOS resource fork (a font suitcase, for
  example) is fork-only in the same way: `xvf suitcase` extracts its resources, and
  listing it shows them instead of failing with an unsupported-format error.
- `xvf archive.zip/app/..namedfork/rsrc` extracts that fork's resources as
  `<TYPE>/<name>` files; `--exec` receives every individual resource.

The `--exec` command gets the data of each file on standard input and may ignore it. A
command that exits with a non-zero status is reported as a non-fatal warning.

A file, folder or fork that cannot be created under its name, because a parent of its path is
a file, the name is too long or unsafe, or something else is in its place, is left out with a
warning, and the others are extracted. Errors that do not belong to one path, such as a full
disk, missing permission or an unsupported resource fork, stop the extraction. The exit status
is:

- 0 when everything that could be read was written. Warnings can still name archives or files
  that could not be read, and attributes or forks that were not kept.
- 1 when something was not written, when extraction stopped, when the archive named on the
  command line could not be read, or when the arguments are wrong.

The CLI opens the selected output directory and creates files and folders relative to
that handle. A destination path that leads outside this directory through a symbolic link
fails extraction. Permission bits, Finder attributes and native resource forks are
applied through the opened file. Conflicting archive names are disambiguated.
A member named `..namedfork/rsrc` inside an ordinary archive cannot change the root
selected for extracting its siblings.

## Python Usage

Install:

```bash
pip install unretro
```

### Iterate entries

```python
import unretro

for entry in unretro.Loader(path="archive.zip"):
    print(entry.path, entry.size)
    data = entry.read()
```

### Loader construction rules

- Provide exactly one source:
  - `Loader(path="...")`, or
  - `Loader(data=b"...", name="archive.zip")`
- Providing both `path` and `data` raises `ValueError`.
- Providing `data` without `name` raises `ValueError`.

### Loader filters

```python
loader = unretro.Loader(path="disk.img").filter_extension(["mod", "xm"])
loader = loader.filter_path("disk.img/music")
loader = loader.with_numeric_identifiers()  # resources as `<TYPE>/#<id>`
```

### Module-level helpers

```python
import unretro

entry = unretro.open("archive.zip/readme.txt")
print(entry.read())

for dirpath, dirnames, filenames in unretro.walk("archive.zip"):
    print(dirpath, dirnames, filenames)

names = unretro.listdir("archive.zip")
fmt = unretro.detect_format("archive.zip")
```

Behavior notes:

- `open(path)` returns the first matching leaf entry from traversal scope.
- `walk` follows `os.walk`: one `(dirpath, dirnames, filenames)` tuple per folder, containers included, with joinable paths, and `dirnames` can be changed in place to steer a top-down walk. The [Python README](../crates/unretro-python/README.md#open-walk-and-listdir) lists the differences. The whole archive is read when the first result is asked for.
- `listdir` follows `os.listdir`: the names directly in a folder or container, folders first. `Loader` iteration yields files only.
- `Loader` iteration, `walk` and `listdir` emit Python warnings for recoverable traversal diagnostics, including damaged or unsupported files that were skipped. `Loader` and `walk` warn on the thread that exhausts the iterator. `listdir` warns before returning. Python warning filters can promote the warning to an exception. Stopping iteration early does not produce a completion warning.
- `Loader` iteration and `walk` raise `RuntimeError` for root-level failures (root missing, unreadable, unsupported, or corrupt).
- `open` and `listdir` raise `FileNotFoundError` when the root path or entry does not exist, `OSError` when the root exists but cannot be read, and `RuntimeError` when the root is unsupported or corrupt. `listdir` raises `NotADirectoryError` for a file inside the archive.

## Operational Caveats

- Resource fork preservation (`--preserve-resource-fork`) is macOS/filesystem dependent.
- Attribute preservation may warn if destination filesystem does not support requested metadata.
- Use `with_mmap(MmapStrategy::Never)` for network filesystems if page-fault I/O patterns are undesirable.

## Where to Go Next

- Architecture details: [ARCHITECTURE.md](ARCHITECTURE.md)
- Contribution workflow: [../CONTRIBUTING.md](../CONTRIBUTING.md)
- Python package details: [../crates/unretro-python/README.md](../crates/unretro-python/README.md)

## Editing archives

For which compression methods replacements are verified to retain, see [compression round trips](COMPRESSION-ROUNDTRIPS.md).

Use `Loader::edit()` with the default `edit` feature (which requires `std`) and the Cargo feature for each format in the transaction. One transaction can edit files in several nested archives. Use `container()` for one archive boundary or `container_at(&["outer.tar", "inner.zip"])` for several. Each nested view shares its root transaction. Slashes in member names refer to directories within that archive.

```rust,no_run
use unretro::Loader;

# fn main() -> unretro::Result<()> {
let mut tx = Loader::from_path("release.zip").edit()?;
tx.replace("README.txt", b"New instructions")?;
let mut assets = tx.container("bundles/assets.tar")?;
assets.replace("maps/start.bsp", std::fs::read("start.bsp")?)?;
assets.add("maps/bonus.bsp", std::fs::read("bonus.bsp")?)?;
assets.delete("maps/retired.bsp")?;
assert_eq!(tx.read("README.txt")?, b"New instructions");
tx.commit()?;
# Ok(())
# }
```

`read` returns the current member bytes, including additions, replacements and edits inside a child archive. A deleted member is immediately absent from reads. Each existing member accepts one mutation per transaction. Conflicting edits to a whole member and its descendants are rejected before publication. A staged addition reserves its name until commit.

Regular-file deletion is supported in TAR, cpio, xar, ZIP, LHA, ARJ, RAR, 7z, ARC, ZOO, StuffIt, StuffIt X, CompactPro, PackIt, DiskDoubler archives, PAK, WAD, iMUSE, FAT, ADF, HFS, HFS Plus and flat Linux directory transactions, subject to each writer’s format restrictions. A Macintosh resource map supports deletion by type and ID. Single-payload wrappers keep their required payload. Fixed-layout images and externally indexed game formats retain their existing slot and extent restrictions. WAD2/WAD3, GRP, HOG and DMS files are read-only. See the [Python transaction example](../crates/unretro-python/README.md#editing-archives).

`add` accepts a path in a folder that does not exist yet. StuffIt, StuffIt X, CompactPro, DiskDoubler archives, xar, FAT, ADF, HFS and HFS Plus store the new folders, as do archives of ARC 6, ARC 7 and Spark. ZIP, TAR, cpio, LHA, ARJ, RAR, 7z, ZOO 2, Quake PAK and NoGate PAK 2 keep only the path. Other ARC archives, ZOO 1, WAD, iMUSE, PackIt and flat Linux directories have no folders. New names are stored as given: composed and decomposed Unicode spellings are different names. HFS Plus is the exception: it stores names decomposed, so both spellings name the same file, and a reader reports the decomposed one. `add_directory("logs")` stores an empty folder in ZIP, TAR, cpio, xar, LHA, ARJ, RAR, 7z, ARC (of ARC 6, ARC 7 and Spark), StuffIt, StuffIt X, CompactPro, DiskDoubler archives, FAT, ADF, HFS and HFS Plus (with mode 755 in ZIP, TAR, cpio, xar and [most](#7z-archives-1) 7z archives), and `delete("logs")` removes a stored folder once everything in it is deleted, which can be in the same transaction. A folder that still holds something, or (with the `macintosh` feature) that an AppleDouble file (`._logs`) describes, is refused with `Conflict`. A read-only or system folder of a FAT volume, a protected or hard-linked one of an Amiga volume, or a folder record with contents of its own, cannot be deleted. Neither can a folder of an HFS or HFS Plus volume that is locked, holds the system to start up from or has unknown flags. A folder without a record of its own cannot be deleted either; it disappears with its last file, unless `add_directory` stores it after the file is deleted. Other formats refuse both calls for folders, and attributes cannot be set on folders.

| Format | Editable members and lookup | Output |
| --- | --- | --- |
| Zstandard | Replace the sole payload or edit its nested archive. Standard frames without dictionary fields, skippable frames or unused flags. | Keeps frame count, checksum and content-size presence, and window descriptors. Single-segment frames track the replacement size up to 128 MiB. Earlier frames keep their lengths where possible and the last takes the remainder. |
| TAR | Regular files and empty folders in V7, ustar, and supported GNU/pax archives. Case-sensitive names. | Copies untouched records verbatim. Replacement updates the size, checksum, and padding. Long new paths use pax when they exceed ustar limits. |
| cpio | Regular files and empty folders in old binary, `odc`, `newc` and `crc` archives. Case-sensitive names. | Copies untouched records verbatim. New records use the variant of the archive. Pads to 512 bytes if the archive was padded. |
| xar | Regular files, resource forks and empty folders in unsigned archives. Case-sensitive names. | Replacements keep zlib, bzip2, `.xz` or no compression, and the checksum type. New data is stored uncompressed. Unknown elements, other extended attributes and untouched data are kept. |
| ZIP | Regular files and empty folders in single-disk classic ZIP. Case-sensitive names. | Replacements keep Stored, Deflate, BZIP2, LZMA or XZ. New files use Stored. Untouched records retain their compressed bytes and metadata. |
| LHA/LZH and ARJ | Regular files and empty folders in supported LHA level 0–3 headers and single-volume ARJ archives. | Replacements keep the LHA header level and method (LH0, LH1, LH4–7, LZ4, LZ5 or LZS), or ARJ method 0–4. When a size change would exceed the reader’s whole-archive expansion limit, the writer may recompress a highly compressed sibling with its original method. New entries use storage mode. New folders are `-lhd-` or type 3 entries. |
| ARC, PKARC, NoGate PAK, Spark | Files, and empty folders in archives of ARC 6, ARC 7 and Spark. Names are looked up without regard to case. | Replacements keep the method, whichever it is. New files use the best method that the maker of the archive had. Untouched members are copied verbatim. Self-extractors, encrypted archives and PAK archives with a security envelope are refused. See [ARC archives](#arc-archives-1). |
| ZOO | Files in archives of ZOO 1 and 2. Names are looked up without regard to case. | Replacements keep the method: stored, LZW or LZH. Entries marked as deleted, older generations and comments are kept, and offsets and checksums updated. Self-extractors are refused. See [ZOO archives](#zoo-archives-1). |
| WAD (`IWAD`, `PWAD`) | Unique lump names, with additions appended. | Preserves directory order, duplicate names and markers. |
| iMUSE | Add raw iMUS tracks. Replace or delete existing supported tracks in LB83/LB23, including COMP tracks with block codecs 0–3. | Replacements retain the block codecs. The editor updates lengths and offsets when a track grows or shrinks. |
| SCUMM, SCUMM speech and Wolf3D VSWAP | Exact-size replacement of indexed chunks, complete VOC clips, or supported pages. | Preserves external offsets and ordinal IDs. |
| MacBinary I–III, AppleSingle, standalone AppleDouble and BinHex | Replace an existing fork or delete its resource fork. AppleSingle and standalone AppleDouble can also add missing fork descriptors, except where that would move records with unknown contents. | Preserves the other fork and supported Finder metadata. A standalone AppleDouble keeps an empty resource fork after deletion, because macOS rejects sidecars without the descriptor. Use `name/..namedfork/rsrc` for the resource fork, or `..namedfork/rsrc` in a standalone AppleDouble. |
| Resource fork | Add, replace or delete by type and signed ID, for example `TEXT/#128`. | Retains names, IDs and map attributes. Edits that make the fork larger than 16 MiB are rejected, because the Resource Manager cannot open it. |
| StuffIt and CompactPro | Add files and empty folders in classic StuffIt, StuffIt 5 and CompactPro; missing folders in the path are created. Delete empty folders. Replace individual forks, delete a resource fork, or delete a file with both forks. | StuffIt retains fork methods 0, 1, 2, 3, 13, 15, and the verified raw-Deflate variant of method 14. CompactPro retains RLE or RLE+LZH. |
| PackIt | Add, replace or delete files and their resource forks. There are no folders. Names are looked up without regard to case. | Members stay stored or Huffman coded, and untouched ones are copied byte for byte. See [PackIt archives](#packit-archives). |
| StuffIt X | Add, replace or delete files and their resource forks, and add or delete empty folders; missing folders in the path of an added file are created. Names are looked up without regard to case. | Replacements keep the method and the filter. Streams without a changed fork are copied byte for byte; the others are packed again as a whole. Catalog fields, comments, thumbnails, sections, indexes and recovery data are kept or made again. Encrypted archives and self-extractors are refused. See [StuffIt X archives](#editing-stuffit-x-archives). |
| DiskDoubler and AutoDoubler | In `DDAR` and `DDA2` archives, add, replace or delete files and their resource forks, and add or delete empty folders; missing folders in the path are created. In a single compressed file, replace either fork, or add or delete the resource fork. Names are looked up without regard to case. | Forks keep their method (0, 1, 2 and 6 to 10) and delta coding, and untouched files are copied byte for byte. Self-expanding and split files are read-only. See [DiskDoubler files](#diskdoubler-files). |
| MBR, GPT, Apple Partition Map, NeXT disk labels | Replace a partition with exactly as many bytes, or enter its filesystem. | Use zero-based slot names such as `p0.img`; the logical drives of an MBR are `p4.img` and up. Partition tables remain in place. GPT requires consistent primary and backup tables. |
| FAT12/16/32 | Add, delete or resize regular files in supported writable directories, and add or delete empty ones; missing directories in the path of an added file are created. | Retains the disk size and updates allocation metadata. Replacements keep the stored modification date. Added files are dated 1980-01-01 unless a date is given, so that edits are reproducible. Names that are not 8.3 get a unique alias such as `LONGNA~1.TXT`. Adding to a directory clears any leftover bytes after its end marker. |
| ADF | Add, delete or resize files, and add or delete empty folders, on `DOS\0` to `DOS\7` volumes of floppies and hard disks with blocks of 512 bytes; missing folders in the path of an added file are created. Names are looked up by the volume's own case rule, which covers accented letters except on `DOS\0` and `DOS\1`. | Retains the image size, comments and protection bits (except the archive bit of a replaced file) and updates the bitmap, hash chains, directory caches and checksums. Added entries are dated 1978-01-01 unless a date is given, and replacements keep the stored date. Amiga hard disk images with a partition table (RDB) are read-only. See [Amiga volumes](#amiga-volumes). |
| UFS1, BFS and Lisa FS | Same-size replacements on supported layouts. | BFS files with BeOS attributes cannot be replaced; the attributes of all files are kept. For Lisa FS, the writable layouts are tagged DiskCopy (whose checksums are updated) and direct raw dumps. |
| HFS, HFS Plus and HFSX | Add, delete or resize files and their resource forks, fragmented ones too, and add or delete empty folders; missing folders in the path of an added file are created. Names are found as the volume compares them: without regard to case, except on a case-sensitive HFSX volume. | Retains the volume size and updates the catalog, extents overflow file, attributes file, bitmap and both copies of the master directory block or volume header. New items have unset dates unless a date is given, so that edits are reproducible; replacements keep the stored dates, and folders and the volume keep theirs. See [HFS volumes](#hfs-volumes), [HFS Plus volumes](#hfs-plus-volumes) and the wrappers in the next row. An HFS Plus volume in an HFS wrapper is edited in place. |
| MFS | Same-size replacement of supported contiguous forks. | The editor preserves the volume layout. Supported wrappers of MFS, HFS and HFS Plus volumes include DiskCopy 4.2 images (whose data checksum is updated and whose tags are kept), and compressed wrappers include standalone DART data forks (with the `lisa` feature) and single-segment, single-table whole-volume UDIF with raw, ADC, zlib, bzip2 or LZMA (XZ) runs and CRC32 checksums. When recompression would exceed the reader’s expansion limit, the writer adds whitespace to the image’s XML property list. |
| RAR | Regular files and empty folders in supported old-format, classic and RAR5 single-volume archives. | Replacement retains the compression method. The editor reconstructs dependent solid members and regenerates their checksums. Supported profiles include RAR 1.5, 2.0, 2.9 LZ and PPMd, and RAR5 algorithms 0 and 1. Encrypted, split, active recovery and quick-open layouts are outside this profile. |
| 7z | Regular files and empty folders in unencrypted archives of one volume. Case-sensitive names. | Copies the packed data of untouched solid blocks. A block with a replaced or deleted file is packed again with the same methods, filters and settings. New files use the main method of the archive. See [7z archives](#7z-archives-1). |
| ISO 9660 and UDF | Same-size replacements on plain cooked, single-session ISO or closed single physical-partition UDF with supported extents. | Preserves directory and allocation metadata. Optical bridges, bootable ISO, packet writing, and multisession layouts are outside the writable profiles. A Toast sector dump uses the writer for the volume it contains. |
| Nero NRG and CUE/BIN | Replace supported cooked data or audio tracks with the same byte length. | Preserves track boundaries and pregaps. An audio track is replaced by a 44.1 kHz 16-bit stereo PCM WAV file with as many samples; only the samples are stored, and the image keeps its CD-Text. Tracks stored with raw sectors or subchannel data are reported as unsupported members. For CUE, enter the sheet in the enclosing archive or flat Linux directory; the transaction applies track changes to its single sibling BIN. |
| Quake PAK | Case-insensitive names. New paths can be up to 55 UTF-8 bytes. | Keeps original name fields and member order. |


For GZIP, BZIP2, Zstandard and Unix compress (`common`), or XZ and legacy LZMA (`xz`), use `replace` on the sole payload or enter it with `container`. For example, `tx.container("release.tar")?.add("notes.txt", b"updated")?` edits the TAR inside `release.tgz`. Concatenated BZIP2, Zstandard and XZ streams expose one logical payload. Replacements keep the stream count, each BZIP2 stream’s block-size setting, and each XZ stream’s checksum and padding. XZ retains the original filter chains and dictionary declarations when rewriting blocks. GZIP with extra fields and concatenated GZIP members remain outside the writable subset.

The TAR editor rejects sparse archives and unsupported global pax attributes. It copies members with set-ID bits, extended attributes, a local pax size override, or unknown payload-dependent attributes without letting their data be replaced; attributes can still be set on regular ones. A file cannot be replaced while a pax hard link to it stores its own copy of the data. The ZIP editor rejects ZIP64, split, prefixed, and aligned archives. Method 95 replacements preserve concatenated XZ streams and their per-stream settings. Encrypted, special, and set-ID members and members with unrecognized extra fields retain their original records unless explicitly deleted.

The TAR editor rejects the archives in NeXT packages (225-byte names). The cpio editor rejects archives of mixed variants and archives with data after their end, such as an initramfs of several parts. The xar editor rejects signed archives, whose signature would become invalid, and archives with unknown references to their data. A replacement for data in a `.lzma` stream or an unknown encoding is refused. In both formats a file with several hard links in the archive, or with set-ID bits, cannot be replaced, and attributes cannot be set on a file with several links. Any link can be deleted; the data stays as long as one is left. Only in a xar archive where another link shares its file ID with an unrelated file, the first name cannot be deleted. New files have mode 644 and, in cpio, owner 0 and time 0 unless `add_with` sets a time.

A pbzx payload or a DMS archive cannot be edited, only replaced as a whole or kept. An edit inside a gzip or bzip2 `Payload` of an installer package does not update its `Bom` or the sizes in `PackageInfo`.

Use a normalized relative path with `add`. Existing spellings such as `./notes` reserve the same name as `notes`. The editor reserves implicit directories and rejects file/directory conflicts, ambiguous targets, and overlapping edits. When an unflagged ZIP name has different UTF-8 and code page 437 spellings, both are reserved. Path-addressed edits require an unambiguous stored identity. Traversal includes empty PAK files.

`Loader::edit_with_limits` takes an `EditLimits`: start from `EditLimits::default()` and assign the fields to change. It sets transaction-wide limits for the root snapshot, retained decoded and staged data, member count, member names, and bytes emitted during a commit. Setting attributes stored by the format holds one or two extra copies of the encoded archive in memory during the commit; the output limit bounds each, the retained-data limit does not. Committing an ARC or ZOO edit can also unpack files that stay, one at a time, to check that readers still accept the archive: up to 1024 times its size (16 MiB minimum, 4 GiB maximum), whatever their headers state. Committing an edit to StuffIt X holds one stream at a time unpacked in memory, with the same limit. Edited child archives can spill to temporary storage. Dropping the transaction discards staged changes. For a single-file root, `commit_bytes()` returns the complete edited file on every platform.

### ARC archives

- Every method that is read is also written, so a replaced file keeps its method. Two of them have no real file to compare with: the encoders for method 7 and for Spark's `81`, `85` and `86` were only checked against this crate's decoder and [documented examples](arc/README.md#33-crunched-with-a-hash-table-methods-5-6-7). Trimmed (ARC 7) reproduces the documented example, but no other program was at hand to read the results.
- A new file is stored, packed or compressed, whichever is smallest. The method for compressing is the best one that the archive already shows: distilled or crushed for PAK, trimmed for ARC 7, squashed for PKARC, Spark's compressed with the same code width, and otherwise the newest crunched one. An archive of ARC 5 thus gets nothing that ARC 5 cannot read.
- New names have at most 12 characters: of code page 437, or in Spark archives of Latin-1 without `.`, `#`, `$`, `%`, `&`, `@`, `^`, `"`, `|` and spaces, which RISC OS does not use in names (it has the hard space, `U+00A0`). New folders appear in archives of ARC 6 or 7 (recognized by folders or information items in them) and Spark. In a PAK archive with a list of records, a folder is only a path. Other ARC archives refuse paths.
- Records of PAK (comments and paths) and comments of PKARC go with their files and are numbered anew. A PAK security envelope covers the whole archive, so such an archive is refused, as is one with records of an unknown type. Information items of ARC 6 and 7 go with the member they describe. A folder with information of its own cannot be deleted. The item that names the program of the last change is left as it is.
- Times are local MS-DOS ones. A Spark file with a RISC OS time stamp takes UTC and gets its MS-DOS fields from the same clock. RISC OS file types, load addresses and access attributes are kept, but cannot be set; new files have type `FFD` (data). New files have the date 0 unless one is given.
- Self-extractors are refused, as are archives in which no member can be read (encrypted, most likely), whose chain of members is broken or whose last member is cut off. A single damaged member is copied as it is. Nothing tells encrypted members from damaged ones, so an archive with only damaged files left cannot be opened for editing again either; delete those first, or together with the last good one.
- An archive that lost its last file consists of an end mark of two bytes. Only its name (`.arc`, `.ark`, `.pak`, `.spk`, `.sdn`) tells what it is, so it can be edited again under such a name, but is not recognized when reading. Under another name the last file cannot be deleted.
- An edit is refused if readers would no longer recognize the archive by its first members, for example when only one file is left before a member of an unknown method. In a Spark archive, an uncompressed file with the type of an archive (`DDC`) cannot be replaced with nothing or with a Spark archive, as that would make it a folder.
- `lsar` and `unar` (1.10.7) do not recognize an archive whose first member is larger packed than unpacked. A file keeps its method, so replacing the first one with incompressible, tiny or empty data can cause that. unretro reads such archives.
- An edit after which readers would refuse some file for its expansion limit fails with `ResourceLimit`. Highly repetitive new data is compressed a little less to stay below it.

### ZOO archives

- LZW and LZH are both written. A new file uses LZH in archives that contain LZH and LZW in others, or is stored if that is not larger. Its entry is of the kind that the archive has.
- Names in archives of ZOO 2 are Latin-1 without `;`, with at most 254 bytes each for the name and the folder; a short MS-DOS name is derived. In archives of ZOO 1.0 to 1.3, names have at most 12 characters of code page 437, and paths are refused. ZOO stores no empty folders.
- Deleting removes the entry with its data and the comment stored beside it, instead of only marking it. Entries that are already marked are kept, though not shown. When the current generation of a file is deleted, older ones appear as `name;2`; delete those as well to be rid of the file. In an archive that keeps generations, a new file of the same name gets the next number.
- Times are local MS-DOS ones, except that an entry with a time zone takes UTC and keeps the zone. New entries of ZOO 2 archives take either. A mode can be set where the entry has the field and does not hold something else in it.
- Self-extractors are refused, as are archives with a broken chain, and those whose data or comments do not lie within or after their entries in the usual order. No intact archive of the latter kind was found among 1,600.

### 7z archives

- A replaced or deleted file means that its whole solid block is decoded and packed again, one block at a time and through temporary storage. The time depends on the size of the block, not of the file. All other blocks keep their packed bytes. The file list is always written anew, packed if it was packed. Archives of 2001 and 2002 pack names, times and attributes separately, as additional streams; they keep that layout.
- Every method and filter that the reader decodes can be packed again, with its stored settings. The LZMA and LZMA2 dictionaries of a block together use at most 8 MiB, of which small ones get all they declare and larger ones share the rest. Dictionaries over that are declared as before but not used in full, which can make a block larger.
- Added files are packed together in blocks of up to 64 MiB, or each on its own if the archive has two or more files with data and no block with several. They use the compression method of the largest block that can be decoded, without its filters, or LZMA2 if there is none.
- Files keep their order, and added ones follow. A block whose files are all deleted goes. An archive that loses everything is the empty one that 7-Zip writes.
- A file of a method that cannot be decoded, such as Brotli, is copied. It cannot be replaced, and deleted only if it is alone in its block. An empty file between two files of such a block cannot be replaced either. Links, anti-items and other special files can only be deleted, and files with set-ID bits take no new contents.
- If a file in a block that has to be packed again is damaged, the commit fails, also for an empty file with a wrong checksum.
- The reader decodes up to 8192 times the size of an archive (at least 16 MiB). If the new contents pack better than that, zero bytes ahead of the file list make up the size, about 1 MiB for 8 GiB of contents. Blocks that are only copied get at most the allowance that they had in the old archive: if the old archive exceeded it, files may stay out of reach of this library, added ones included.
- Not opened for editing: volumes, self-extractors, data after the archive, encrypted files or file lists, unfinished or damaged archives, archive properties, additional streams that no property refers to, unknown fields and bytes in the archive that nothing refers to.
- New files have mode 644 and new folders 755, unless the entries of the archive have no attributes: then new ones have none either. Setting a mode or DOS attributes in such an archive leaves entries with and without attributes, and libarchive (`bsdtar`) up to at least 3.7 cannot read an archive like that. 7-Zip can.
- Setting a mode also sets the read-only attribute if nobody may write to the file, and clears it otherwise, as 7-Zip does.
- New files have no time unless `add_with` sets it. Access times are kept, but cannot be set.

### Amiga volumes

- New names have up to 30 characters, or 107 on long-filename volumes. They are stored in Latin-1 and cannot contain `:`, `\` or control characters. An accented letter must be one character: a decomposed one (letter and combining mark) is refused with `InvalidPath`, like every other character outside Latin-1.
- Edits do not read the clock. A folder whose entries change, and the volume itself, get the date of the volume's last change that is already stored in its root block. Set the date of a file with `add_with`, `replace_with` or `set_attributes`; the volume stores no creation date for files.
- A file or folder that is a link or has hard links to it cannot be replaced or deleted, and nothing can be added to or deleted from a folder with hard links. The rest of such a volume is writable. Whether a soft link points at an entry is not checked.
- A file protected against writing cannot be replaced, one protected against deletion cannot be deleted, and a write-protected folder is locked with everything in it.
- A volume is refused when its bitmap is marked invalid, when the bitmap, a directory cache or a list of links does not match the entries, or when any block in use is damaged. Values that have no meaning, such as the long at offset 504 of the root block on volumes without directory caches, are kept as they are.
- A commit that needs more space than the volume has fails with an I/O error of the kind `StorageFull`. Space freed in the same transaction counts.
- Traversal does not report empty Amiga folders, so a folder added with `add_directory` shows up once it holds a file.

### HFS volumes

Edits that change a size, add or delete rebuild parts of the volume within its size:

- New data goes into the smallest free run that holds it, or else into several. When the volume has no room, for the data or for its catalog, the commit fails with an I/O error of the kind `StorageFull` and publishes nothing. Space that a transaction frees can be used in the same one.
- Names have 1 to 31 characters of the Mac Roman set, without colons or control characters. `Read Me` and `READ ME` are the same name, `Cafe` and `Café` are not.
- A fork holds up to 2 GiB − 1 byte, and folders nest up to 128 levels.
- A locked file cannot be replaced or deleted. A file whose name or folder a path cannot express (such as `A/B`) is kept as it is.
- Such edits need a consistent volume: both trees in order, a thread record for each folder, and counts, bitmap and alternate master directory block that match. Otherwise they are refused with the reason, and only replacements of the same size and attributes remain possible. A wrong count of the files in the root, which some tools write, is corrected.
- A volume that was not unmounted cleanly is not edited, except in a UDIF image whose checksums match.

### HFS Plus volumes

HFS Plus and HFSX volumes are edited like [HFS volumes](#hfs-volumes), with the same rules for free space, folder depth and consistency. The differences:

- Names have 1 to 255 UTF-16 units as stored, that is decomposed: `é` takes two. A path can have 1024 bytes in that form, the most that the reader shows. Colons, control characters and the few characters that systems decompose in different ways are refused. A volume that ignores case also ignores zero-width characters, and takes no names of only those.
- Such edits mark a volume without a journal as last changed by `unrt`. New files have no owner or permissions, as on a volume from Mac OS 9.
- A volume with a journal is edited when the journal is empty, which it stays. Otherwise the volume does not open for editing.
- Deleting a file or folder deletes its extended attributes. Replacing a fork keeps them.
- Hard links, symbolic links, devices, locked files, files with unknown flags and the files of the journal can be neither replaced nor deleted. A file with transparent compression or a set-ID mode can be deleted but not replaced. The data of hard links and compressed files is not in the file itself, so a transaction refuses to `read` it; traversal shows it. A locked folder keeps its items. The private folders behind hard links are not listed, as in traversal.
- Encrypted volumes, volumes with attributes or extents of an unknown kind and those with names that are not decomposed take only replacements of the same size and attributes. A volume whose file IDs have wrapped around (`kHFSCatalogNodeIDsReused`) is not edited.

### Editing StuffIt X archives

- A stream can hold the forks of several files (solid archives). When one of them changes or goes, the whole stream is unpacked, checked and packed again with its method (stored, Brimstone, Cyanide, Darkhorse, deflate, Blend, scrambled or Iron) and its filter (x86, M68k or TIFF). The results are not as small as those of StuffIt in every case. All other streams stay the same bytes.
- Some streams can only be copied: those with the filter for English text, which needs the word list that this crate lacks, or for Excel worksheets, and recompressed JPEG and PNG images. Replacing a file in one is refused. Deleting one is refused at the commit while another file still needs the stream. Otherwise, delete such a file and add the new one instead.
- New files are packed with Brimstone, or scrambled if that is smaller, each fork in a stream of its own. They go into the last section of the archive.
- Files keep all fields of their catalog record, and the archive its comment. A thumbnail stays with its image, also when the image is replaced, and goes with it.
- Times are UTC, from 1601 to 9999. The moment 1904-01-01 stands for no time and cannot be set. New files have no time, mode or Finder information unless it is given.
- New names have 1 to 255 UTF-16 units, and folders nest at most 100 levels.
- The index that newer versions of StuffIt add is made again, and so are the parity bytes of recovery data. If an archive's recovery data shows damage, it is refused, as the damage would be made permanent.
- Archives are refused if they are encrypted, even if only in part, are behind a program or text-encoded, are cut off, have fields or elements that are not known, store a folder behind the catalog with its name, or have an index that does not match. An index that lists nothing, which some archives have, stays empty.
- An archive that packs better than the [reader accepts](#stuffit-x-archives) gets a block of zero bytes in front of its end, which readers pass over.

### Dates, permissions, DOS attributes and Mac metadata

`add_with` and `replace_with` take a `FileAttributes`, and `set_attributes` changes an existing or staged file without touching its data. A field left at `None` keeps the stored value. `FileAttributes::from(&metadata)` copies what a reader reported, except set-ID and sticky bits, and clears the Finder flags when a type or creator is present without flags. The resource fork is the path `<file>/..namedfork/rsrc`, as in traversal. Add the file before its fork, and set attributes on the file, not on the fork.

```rust,no_run
use unretro::{FileAttributes, Loader, Timestamp};

# fn main() -> unretro::Result<()> {
let attributes = FileAttributes::new()
    .with_type_creator(*b"APPL", *b"ttxt")
    .with_finder_flags(0x2000)
    .with_modified(Timestamp::local(1_000_000_000));
let mut tx = Loader::from_path("release.sit").edit()?;
tx.add_with("App", std::fs::read("App.data")?, &attributes)?;
tx.add("App/..namedfork/rsrc", std::fs::read("App.rsrc")?)?;
# Ok(())
# }
```

| Format | Modified | Created | Mode | DOS attributes | Type, creator, flags and resource fork |
| --- | --- | --- | --- | --- | --- |
| StuffIt, CompactPro, MacBinary | local | local | no | no | native |
| PackIt, DiskDoubler | local, from 1984 | local, from 1984 | no | no | native |
| StuffIt X | UTC | UTC | yes | no | native |
| AppleSingle, standalone AppleDouble | UTC | UTC | no | no | native |
| BinHex | no | no | no | no | native |
| HFS | local | local | no | no | native |
| MFS | local | local | no | no | native; existing forks only |
| HFS Plus, HFSX | UTC | UTC | no | no | native |
| TAR | UTC | no | yes | no | AppleDouble |
| cpio | UTC, from 0 to the largest the field holds | no | yes | no | AppleDouble |
| xar | UTC | no | yes | no | native |
| ZIP | UTC if the entry has a UTC time field, else local; new entries take either | no | Unix and new entries | DOS and new entries | AppleDouble |
| gzip | UTC | no | no | no | no |
| LHA | UTC with a Unix or Windows time, else local; new entries take either | no | entries that record it, and new ones | entries that record them, and new ones | AppleDouble |
| ARJ | UTC on Unix hosts, else local; new entries take either | no | Unix and new entries | DOS and new entries | AppleDouble |
| ARC, PKARC, PAK | local | no | no | no | AppleDouble, where the name fits |
| Spark | UTC with a RISC OS time stamp, else local | no | no | no | no |
| ZOO 1 | local | no | no | no | AppleDouble, where the name fits |
| ZOO 2 | UTC with a time zone, else local; new entries take either | no | entries with the field, and new ones | no | AppleDouble |
| RAR 1.5 to 4.x | local | no | Unix and new entries | DOS and new entries | AppleDouble |
| RAR 5 | UTC | no | Unix and new entries | Windows and new entries | AppleDouble |
| 7z | UTC | UTC | Unix and new entries | Windows and new entries | AppleDouble |
| FAT | local | local | no | yes | AppleDouble |
| ADF | local, from 1978 | no | no | no | AppleDouble |
| RAR 1.3/1.4 | no | no | no | yes | AppleDouble |
| PAK, WAD, Linux directories | no | no | no | no | AppleDouble, where the name fits |

Other writable formats take no attributes. An attribute that cannot be stored fails with `UnsupportedMetadata` and stages nothing.

- "Local" and "UTC" are the `local` flag of `Timestamp`. The other kind is rejected, because the format records no time zone; convert with `Timestamp::to_local` or `to_utc`. MS-DOS times round down to two seconds. Setting the time that is already stored keeps its fraction.
- ZIP and LHA entries can record a UTC time beside an MS-DOS one. Both are updated, and the MS-DOS time keeps its offset from UTC when that is a plausible time zone.
- Writes take the permission bits `0o777`. Changing the mode of a TAR, cpio, xar or ZIP entry keeps set-ID and sticky bits it already has, where that entry can be edited. A TAR entry with an access control list keeps its mode, which the list would contradict.
- An AppleDouble file is `._name` beside its owner, or `__MACOSX/<dir>/._name` in ZIP. An existing one is updated. It never gets dates: macOS `ditto` and `tar` ignore the whole file when it has a dates record, losing the type and fork too. A creation date is therefore rejected in formats without a field for it.
- The AppleDouble file that changes is the one [readers apply](#classic-mac-resource-forks), such as `._app` for `App`. An `add` that would hide it or leave its owner unclear fails with `Conflict`.
- `container("App/..namedfork/rsrc")` opens the resources of a stored file for editing, wherever the fork is kept. An AppleDouble file cannot tell an empty fork from none, so `add` and `replace` refuse empty data there; use `delete`.
- In TAR, a new AppleDouble file is placed directly before its owner, where macOS `tar` needs it.
- Deleting a file leaves its AppleDouble file. Delete that by its own name.
- A new ZIP, RAR, 7z, ARJ or LHA entry takes a mode or DOS attributes, not both: the choice marks it as made on Unix or on DOS. A new ARJ entry with a mode or a UTC time is a Unix entry, so it takes no local time or DOS attributes.
- HFS Plus rejects the types `hlnk` and `fdrp`, which would turn the file into a link.
- AppleSingle and AppleDouble version 1 files keep dates in a record the editor does not write, so dates are rejected there. An AppleSingle file without a data fork takes attributes once an empty one is added with `add_with`.
- On FAT, a read-only or system file cannot be replaced or entered. Clear those bits with `set_attributes` first, or in the same `replace_with`; the replacement can be part of the same transaction, and the bits can be set again afterwards. Deleting needs a commit in between. A file in a read-only or system directory stays locked.

### Publishing a file

For a regular file on Linux, `commit()` stages a changed root in an unnamed file on the destination filesystem, checks access controls, syncs the staged file, then links and immediately renames it over the original. A clean path transaction leaves the original inode intact. For changed files, other hard links still refer to the old inode. The publisher preserves ownership, permissions, POSIX access ACLs, supported security labels and user extended attributes. It refuses unsupported visible metadata and special mode bits before publication.

Use a trusted parent directory and coordinate all writers. Unretro editors take an advisory lock. After a process forks, only the process that opened the transaction can publish it. The source identity, size and timestamps are checked before publication, but an independent writer can still change the file between the check and rename. The caller controls directory syncing for crash durability. A crash between link and rename can leave a complete temporary archive.

A failed file commit returns the staged transaction. This also applies when atomic file publication is unavailable on the platform or filesystem. For example, a caller can export the edited bytes after inspecting the error:

```rust,no_run
# fn example(tx: unretro::EditTransaction) -> unretro::Result<()> {
if let Err(failure) = tx.commit() {
    let (cause, tx) = failure.into_parts();
    let Some(tx) = tx else { return Err(cause) };
    eprintln!("Could not publish archive: {cause}");
    let edited = tx.commit_bytes()?;
    // Hand the complete archive to the caller's chosen destination.
    # drop(edited);
}
# Ok(()) }
```

Member operations return `Error::Edit` for edit-specific failures. Its `kind` distinguishes a missing member, a conflicting edit, an ambiguous path, and a resource limit. Its `containers` and `path` identify the failing member without parsing an error message. Python accepts `loader.edit(limits=unretro.EditLimits(...))` and exposes these fields on `unretro.EditError`.

### Editing a directory of related files on Linux

Open the named directory with `Loader::from_path(directory).edit()?` to add, replace or delete sibling files in one publication. This works for loose pairs such as a data file and its AppleDouble sidecar, or prebuilt segments of an archive. Use a dedicated flat directory containing only regular files with a single hard link. The caller must control the directory and its parent and coordinate writers. The directory and its files acquire new inodes on a changed commit. Existing files keep their ownership, permissions and supported attributes. New files are owned by the publishing process with mode `0600`.

The filesystem must support unnamed temporary files and atomic directory exchange. The publisher stages and syncs the complete set, exchanges directories, and attempts to sync both parent directories before removing the previous generation. If either sync fails, the new directory is already visible. The error kind is `PublishedDurabilityUnknown`, the previous generation is retained, and `into_parts()` returns `None` for the transaction. Replaying the edits would apply them twice. A failure before the exchange removes the staged copy. A directory that denies its owner write access cannot be exchanged by an unprivileged process. A crash may leave a hidden sibling staging directory. `commit_bytes()` applies to single-file sources. [Directory publication decision](adrs/003-linux-directory-exchange.md)
