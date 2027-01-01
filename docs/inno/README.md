# Inno Setup installers

How to read the files inside installers made with Inno Setup, from the first
versions of 1997 to 7.1.1 and the 7.2.0 preview (2026). An installer is one
Windows program with the data appended, or a program with data files beside it
(`setup-1.bin`, `setup.1`).

| Document | Contents |
|---|---|
| this file | Provenance, detection, versions, blocks, slices, chunks and compression methods, call filter, checksums, member names, times, encryption, damaged input, limits, vectors |
| [`records.md`](records.md) | The header records field by field for layout versions 1.12 to 7.2.0, check tables, worked examples |
| [`early.md`](early.md) | The three layouts before 1.12 (1997 to 1999), complete in themselves |

## 1. Provenance and evidence

Clean-room prose specification: the author read reference sources, the
implementer reads only these documents. No code and no pseudo-code.

| Label | Meaning |
|---|---|
| **Observed** | Seen in the specimens of section 14 |
| **Crafted** | Confirmed with an installer built for the purpose with the compiler of the 7.2.0 preview |
| **Reference** | Taken from a source, not confirmed on a file |
| **Derived** | Worked out from real files; no source has it, or it contradicts the sources |
| **DECISION** | A choice made by this specification |

Unmarked statements about layouts are Observed.

Sources: the Inno Setup source (Jordan Russell, Martijn Laan; its own open
licence), releases 1.2.16, 1.3.26, 2.0.19, 3.0.6, 4.0.8 to 5.4.2 and the public
repository from 5.4.3 to 7.2.0; the innoextract source (Daniel Scharrer, zlib
licence) for versions whose source is not public and for the ISX extensions.
innoextract 1.9 was also used as a black box for comparison.

All integers are little-endian and unaligned. Byte sequences are hexadecimal.
CRC-32 is the usual one of zlib and ZIP (polynomial EDB88320, initial value and
final inversion FFFFFFFF); Adler-32 is that of zlib.

## 2. Terms

- **loader**: the small program at the start of a single-file installer. It
  contains or points to the **offset table** (section 4).
- **setup header**: identifier plus two compressed **blocks** with the records
  that describe the installation (sections 5 and 6).
- **file entry**: a record with a destination path. **Location**: a record that
  says where and how the contents are stored. Several file entries can share a
  location.
- **chunk**: one compressed run of data holding one or more files (section 8).
- **slice**: one of the files over which the chunks are spread (section 7).
- **layout version**: the version in the identifier (section 5). It is not the
  release number of the compiler.

Reading an installer: find the offset table, read the identifier, decompress
and parse the two blocks, and for each file entry with a location decode its
chunk, cut out the file, undo the call filter, and verify the checksum.

## 3. Detection

DECISION. A file is an Inno Setup installer if one of these holds:

1. It starts with `4D 5A`, an offset table is found and valid (section 4), and
   at Offset0 there is a valid identifier (section 5.1).
2. It starts with a valid identifier (section 5.1) at offset 0, at least 80
   bytes long: an external setup header (`setup.0`, `setup-0.bin`).
3. It fits [`early.md`](early.md), section 1.

Nothing else is accepted. In particular these are not installers:

- a program that merely contains the text `Inno Setup`, as uninstallers
  (`unins000.exe`), the compiler and the installer program itself do;
- a file with `49 6E 55 6E` (uninstaller) or `49 6E 52 53` (registration
  helper) at offset 48, from version 5.0.0;
- a program with a PE resource 11111 whose content is not an offset table;
- a data slice (`setup-1.bin`): it belongs to a set (section 7.3) and is not
  opened alone.

A program that belongs to an external setup header has no offset table and is
an ordinary program to the reader.

If the detection succeeds and the header then turns out to be damaged,
encrypted or of an unknown version, the file is still an Inno Setup installer.
Report the reason.

## 4. The offset table

### 4.1 Where it is

**Marker at offset 48** (layouts before 5.1.5, all loaders of releases before
5.1.5, 16-bit NE programs included):

| Offset | Bytes | Field |
|--:|--:|---|
| 48 | 4 | `49 6E 6E 6F` (`Inno`) |
| 52 | 4 | offset of the offset table |
| 56 | 4 | the bitwise complement of the previous field |

Before 5.1.5 the table is at the end of the file, before a signature if there
is one.

**PE resource** (from release 5.1.5): the resource of type 10 (raw data) with
the integer identifier 11111, any language. Its content is the table; its size
is 44 or 64 bytes. Reaching it: PE header offset at 60; optional header at PE
header + 24; the resource directory is entry 2 of the data directory (entries
of 8 bytes start at optional header + 96 for magic 010B, + 112 for 020B);
translate its address to a file offset through the section table. A directory
table has 16 bytes, with the numbers of named and of numbered entries as u16 at
12 and 14, then 8-byte entries: identifier, and offset counted from the start
of the resource directory. Bit 31 of the offset means a further directory
table. The levels are type, identifier, language. The final entry has address
and size (u32 each); the address is relative to the image, not to the resource
directory.

DECISION: test the marker first; if its complement does not match, or it is
absent, try the resource.

### 4.2 Its layout

The first 12 bytes identify the layout. `72 44 6C 50 74 53` (`rDlPtS`) starts
all of them.

| Bytes 6 to 11 | Used in releases | Size | Fields after the 12 bytes |
|---|---|--:|---|
| `30 32 87 65 56 78` (`02`...) | 1.12 to 3.x | 44 | A |
| `30 34 87 65 56 78` (`04`...) | 4.0.0 | 40 | B |
| `30 35 87 65 56 78` (`05`...) | 4.0.3 to 4.0.9 | 40 | B |
| `30 36 87 65 56 78` (`06`...) | 4.0.10 to 4.1.5 | 44 | C |
| `30 37 87 65 56 78` (`07`...) | 4.1.6 to 5.1.4 | 40 | D |
| `CD E6 D7 7B 0B 2A` | from 5.1.5 | 44 or 64 | E or F, by the version at 12 |

All fields are u32 except in F.

| Offset | A | B | C | D | E |
|--:|---|---|---|---|---|
| 12 | TotalSize | TotalSize | TotalSize | TotalSize | version: 1 |
| 16 | program offset | program offset | program offset | program offset | TotalSize |
| 20 | program compressed size | program compressed size | program compressed size | program size | program offset |
| 24 | program size | program size | program size | program checksum | program size |
| 28 | program checksum | program checksum | program checksum | **Offset0** | program CRC-32 |
| 32 | offset of messages | **Offset0** | **Offset0** | **Offset1** | **Offset0** |
| 36 | **Offset0** | **Offset1** | **Offset1** | table CRC-32 | **Offset1** |
| 40 | **Offset1** | | table CRC-32 | | table CRC-32 |

Layout F (from 6.5.0):

| Offset | Type | Field |
|--:|---|---|
| 12 | u32 | version: 2 |
| 16 | u64 | TotalSize |
| 24 | u64 | program offset |
| 32 | u32 | program size |
| 36 | u32 | program CRC-32 |
| 40 | u64 | **Offset0** |
| 48 | u64 | **Offset1** |
| 56 | u32 | zero |
| 60 | u32 | table CRC-32 |

- **Offset0**: file offset of the setup header (section 5).
- **Offset1**: file offset of the chunks; 0 if they are in external slices
  (section 7).
- **TotalSize**: length of the installer when it was made. The file is longer
  if it has been signed since. A shorter file is truncated.
- The program is the actual installer program, compressed. DECISION: it is not
  a member. A reader does not need it. (Its checksum is Adler-32 in `02` and
  `04`, CRC-32 since.)
- **Table CRC-32**: over all bytes of the table before this field.

DECISION, validity: identifier known; table CRC-32 correct where present;
Offset0 not 0 and inside the file; Offset1 inside the file. A version above 2
of the last identifier is reported as unsupported. innoextract knows a seventh
identifier, `6E 53 35 57 37 64 54 83 AA 1B 0F 6A` (`nS5W7dT`...), of a modified
loader; it is not covered.

## 5. The identifier and the version

### 5.1 Forms

At Offset0, or at the start of an external header:

- **12 bytes** (before 1.3.0): `69` (`i`), a version, `2D` characters as
  filler, `31 36` or `33 32` (`16` or `32`), `1A`. Examples: `i1.2.10--16`,
  `i1.2.5---32`, `i1.12.8--32`, each followed by 1A. `16` selects the
  **16-bit variant**.
- **64 bytes**, filled up with zeros (from 1.3.0):
  - `Inno Setup Setup Data (V)`, or
  - `Inno Setup Setup Data (V) with ISX (W)`, or
  - `My Inno Setup Extensions Setup Data (V)`,
  - each optionally followed by ` (u)` or ` (U)`.

*V* and *W* are three or four decimal numbers separated by points, optionally
with a letter after the third (`4.0.0a`), which is ignored. Anything else is
not a valid identifier. DECISION: also require that all bytes after the text
are zero.

### 5.2 Properties

- **Layout version**: *V* as a list of numbers, compared number by number; a
  missing fourth number is 0. With `with ISX (W)`: the greater of *V* and *W*.
  In the 12-byte form the version `1.12.x` is **older** than 1.2.0; it is
  called "1.12" in these documents. (Derived. Before 1.2 the second part was a
  two-digit number.)
- **ISX**: set in the second and third form of the 64-byte identifier. These
  are extensions by another author with their own additions to the records.
- **Unicode variant**: set by `(u)`, and always from 6.3.0 on. In versions
  5.2.5 to 5.6.x both variants exist. Otherwise the variant is ANSI.
- **16-bit variant**: only as stated above.

### 5.3 Versions seen, and ambiguous ones

| Releases | Identifier says |
|---|---|
| 1.12.8 to 1.2.10 | the release |
| 1.2.16 | 1.2.10 |
| 1.3.26 | 1.3.25 |
| 2.0.19 | 2.0.18 |
| 3.0.0 beta, 3.0.2, 3.0.4, 3.0.7 | 3.0.0a, 3.0.1, 3.0.3, 3.0.5 |
| 4.0.0 preview | 4.0.0a |
| 4.2.4, 4.2.7 | 4.2.3, 4.2.6 |
| 5.1.4, 5.1.5 | 5.1.2 |
| 5.3.11, 5.4.0, 5.4.1 | 5.3.10 |
| 5.4.3 | 5.4.2 |
| 5.5.1 to 5.5.5 | 5.5.0 |
| 5.5.8 to 5.6.1 | 5.5.7 |
| 6.0.x | 6.0.0 |
| 6.1.x, 6.2.x | 6.1.0 |
| 6.3.x | 6.3.0 |
| 6.4.0, 6.4.1 | 6.4.0.1 |
| 6.5.0, 6.5.1 | 6.5.0 |
| 6.5.2 to 6.5.4 | 6.5.2 |
| 6.7.x, first 7.0.0 preview | 6.7.0 |
| second and third 7.0.0 preview | 7.0.0.1 |
| 7.0.0 to 7.1.0 | 7.0.0.3 |
| 7.1.1 | 7.1.1 |
| 7.2.0 preview | 7.2.0 |

Some identifiers were used for two layouts:

| Identifier | Second layout | Difference |
|---|---|---|
| 1.3.21 | 1.3.24 | ShowCmd in icon and run entries. Reference |
| 2.0.1 | 2.0.2 | StatusMsg in run entries. Observed |
| 3.0.3 | 3.0.4 | PrivilegesRequired replaces a header flag. Observed |
| 4.2.3 | 4.2.4 | four more header strings. Observed |
| 5.5.7 | 5.6.0 | image lists (records.md, section 8). Observed |

DECISION: parse the first block with the layout of the identifier; if that
fails, try the second layout. Failure is a value outside its enumeration, a
string or size leaving the block, a count above 200000, an image or helper
program with the wrong first bytes (records.md, section 8), or a parse that
does not end exactly at the end of the block. The attempt that succeeds gives
the layout version for everything else, including the second block. If none
succeeds, report the error of the first attempt.

DECISION, other versions: apply the layout that the tables of records.md give
for the number, known or not, up to 7.2.0. For a number above 7.2.0 use 7.2.0.
The exact end of both blocks decides. If the parse fails for a version not
listed in this section, report an unsupported version with its number. The
7.2.0 layout itself is that of a preview and may still change.

## 6. The setup header

### 6.1 Encryption header

Only from 6.5.0, directly after the 64 bytes, always present:

| Offset | Bytes | Field |
|--:|--:|---|
| 0 | 4 | CRC-32 of the following 49 bytes |
| 4 | 1 | use: 0 none, 1 files, 2 files and setup header |
| 5 | 16 | key derivation salt |
| 21 | 4 | key derivation iterations |
| 25 | 24 | base nonce |
| 49 | 4 | password test |

With use 2 nothing further can be read: the blocks are encrypted. The file is
reported as encrypted. (Crafted.) A CRC mismatch or a value above 2 is an
error.

### 6.2 The two blocks

Two blocks follow each other without a gap: the first holds all records except
the locations (records.md, sections 2 to 8), the second the locations
(records.md, section 9). Each has a head:

| Before 4.0.9 (12 bytes) | 4.0.9 to before 6.7.0 (9 bytes) | From 6.7.0 (13 bytes) |
|---|---|---|
| u32 CRC-32 of the next 8 bytes | u32 CRC-32 of the next 5 bytes | u32 CRC-32 of the next 9 bytes |
| u32 compressed size, or `FF FF FF FF`: stored | u32 stored size | u64 stored size |
| u32 uncompressed size | u8: 1 compressed, 0 stored | u8: 1 compressed, 0 stored |

**The body** is a sequence of parts, each a u32 CRC-32 and then up to 4096
bytes which the CRC-32 covers. All parts but the last have 4096 bytes. Joined,
the parts without their CRCs give the block's data.

- From 4.0.9 the **stored size** counts everything after the head, CRCs
  included.
- Before 4.0.9 neither size counts the CRCs: the data has the compressed size,
  or, if stored, the uncompressed size; on file there are 4 more bytes for each
  started 4096.

An empty block (no locations) has a stored size of 0 and no parts; seen in
setup headers of 5.1.7 and 5.1.10.

**Compression** of the joined data, if not stored:

| Layout version | Method |
|---|---|
| before 4.1.6 | one zlib stream |
| from 4.1.6 | LZMA: 5 property bytes, then the raw LZMA stream, as in section 8.3 |

The second block of a multi-slice installer is stored (seen in 1.2.10, 4.2.6
and 7.2.0). Either block may be stored in other installers too; only the head
decides. The uncompressed size before 4.0.9 must match the result.

The uncompressed size of an LZMA block is not stored. The stream ends with the
LZMA end marker, which is the end of the input too (true for all 96 blocks
examined). A stream that ends without the marker, or data after it, is damage.
DECISION: limit the output to 64 MiB for the first block and 256 MiB for the
second.

## 7. Slices

### 7.1 One file

Offset1 is not 0. A location's StartOffset is relative to Offset1. The first
and last slice are the same.

In layouts 1.12 to 2.0.7 the data begins with a slice header (section 7.2) and
the first StartOffset is 12. Its size field is 0 up to 1.3.1 and later the
length of the data; do not check it. From 2.0.17 at the latest the first chunk
is directly at Offset1. A reader need not distinguish: the sum Offset1 +
StartOffset always points at the chunk magic.

### 7.2 Several files

Offset1 is 0, or the setup header is an external file. The chunks are in slice
files, each with a header:

| Magic | Used | Size field | Header length |
|---|---|---|--:|
| `69 64 73 6B 61 31 36 1A` (`idska16`, 1A) | 16-bit variant (seen only inside a single file) | u32 | 12 |
| `69 64 73 6B 61 33 32 1A` (`idska32`, 1A) | before 6.5.2 | u32 | 12 |
| `69 64 73 6B 62 33 32 1A` (`idskb32`, 1A) | from 6.5.2 (Crafted) | u64 | 16 |

The size field is the length of the file, header included. DECISION: a shorter
file is an error for the chunks that reach beyond its end; a longer one is
accepted.

StartOffset counts from the start of the file of the first slice. If the chunk
does not end in that file, it goes on in the next slice directly after its
header, up to the last slice of the location. The chunk magic of 4 bytes is
never divided: the compiler starts a new slice if fewer than 5 bytes are left.
(Reference.) A chunk over 3 or 4 slices was Crafted for stored, zlib and LZMA2,
and is Observed in 4.2.6.

### 7.3 Names

*n* is the slice number counted from 0; *base* is the name of the installer
without its extension.

| Layout version | SlicesPerDisk | Name of the file |
|---|---|---|
| before 2.0.0 | 1 | `<base>.<n+1>`, for example `setup.1` |
| from 2.0.0 (seen in 4.2.6 and 7.2.0, otherwise Reference) | 1 | `<base>-<n+1>.bin`, for example `setup-1.bin` |
| from 4.0.0 | *k* above 1 | `<base>-<d><letter>.bin`, *d* = *n* div *k* + 1, letter `a` + *n* mod *k*: `setup-1a.bin`, `setup-1b.bin` |

The external setup header is named `setup.0`, whatever the base is, up to at
least 4.1.4, and `<base>-0.bin` from 4.2.1 at the latest. It begins with the
identifier; the installer program beside it then has no offset table. The base
of a `-0.bin` file is its name without `-0.bin`. The name `setup.0` does not
tell the base: take BaseFilename from the header, then `setup`.

DECISION, finding the files:

- Compare names without regard to case, in the directory of the opened file.
- Try *base* from the opened file's name; then the header's BaseFilename
  (records.md, section 3.1, absent from 7.1.1) if it is different and contains
  no `\`, `/` or `:`; then `setup`.
- For each base try the form for the version, then, for SlicesPerDisk 1, the
  other of the two forms with `.` and `-`.
- The installer also looks for slice *n* in the sibling directory `..\DISK<d>`,
  *d* counted from 1. (Reference.) A reader opened on one file does not.
- The set is opened through the installer, or, if the setup header is external,
  through the `.0` or `-0.bin` file. A file `<base>-<n>.bin`,
  `<base>-<d><letter>.bin` or `<base>.<n>`, n from 1, that starts with a slice
  magic belongs to the set if `<base>.exe` (or `<base>-0.bin`, `setup.0`)
  exists beside it.
- Files used: only those that a location refers to.

A missing slice affects only the locations that need it. They are reported with
the name of the missing file; all others are read.

## 8. Chunks

### 8.1 Place and length

At the place given by FirstSlice and StartOffset are the four bytes
`7A 6C 62 1A` (`zlb`, 1A), then **ChunkCompressedSize** bytes of data. The
magic is not counted. (For encrypted chunks see section 11.)

All locations with the same FirstSlice and StartOffset are files of the same
chunk. Their ChunkCompressedSize is equal. The decompressed chunk is the
concatenation of the files; a file is **OriginalSize** bytes from
**ChunkSuboffset**. Before 4.0.1 every chunk has one file at 0. Empty files
have a location like all others, possibly with a suboffset at the end of the
chunk; an empty file alone in its chunk has ChunkCompressedSize 0 (stored) and
no data after the magic. (Crafted.)

DECISION: decode a chunk once and as far as the last file in it requires. Bytes
beyond the last file are ignored.

### 8.2 Method

| Layout version | Method of a chunk |
|---|---|
| before 2.0.17 | zlib |
| 2.0.17 to before 4.0.1 | by the location flag BzipUsed: bzip2 or zlib |
| 4.0.1 to before 4.1.5 | by the header flag BzipUsed: bzip2 or zlib |
| 4.1.5 to before 4.2.5 | CompressMethod |
| from 4.2.5 | stored if the location flag ChunkCompressed is clear, otherwise CompressMethod |

CompressMethod: records.md, section 3.4.

### 8.3 The compressed data

The algorithms are standard. What surrounds them:

| Method | ChunkCompressedSize bytes are |
|---|---|
| stored | the files, one after the other |
| zlib | one complete zlib stream with its 2-byte head and Adler-32 |
| bzip2 | one complete bzip2 stream, from `42 5A 68` on |
| LZMA | 5 property bytes: one byte (pb x 5 + lp) x 9 + lc, below 225, and the dictionary size as u32; then the raw LZMA stream. No uncompressed size as `.lzma` files have. The stream ends with the LZMA end marker (all 38 chunks examined) |
| LZMA2 | 1 property byte, then LZMA2 chunks up to the zero control byte |
| Zstandard | one standard frame, from `28 B5 2F FD` on. Crafted |

LZMA2 property byte *p*, 0 to 40: dictionary size (2 + (*p* and 1)) x 2 to the
power (*p* div 2 + 11); for 40 it is 4 GiB - 1. A greater value is an error.

For LZMA the end of the output is known twice: from the end marker and from the
locations, as the maximum of ChunkSuboffset + OriginalSize in the chunk. The
two agreed in all specimens, and no method left unused bytes in
ChunkCompressedSize. DECISION: stop at whichever comes first; do not require
the marker of a chunk whose files are complete.

DECISION: the dictionary size in the stream may be up to 1 GiB or more;
allocate only as much as the chunk's output needs. If Zstandard is not
available, list the files and report the method as unsupported.

DECISION: compressed data that ends before the last file is complete is damage
of the files not yet complete; files before that point are delivered if their
checksum matches.

### 8.4 The call filter

Location flag **CallInstructionOptimized**, from 4.1.8. The compiler replaces
the relative addresses of x86 call and jump instructions (`E8`, `E9`) by
absolute ones to improve compression, for files that look like programs. The
reader undoes it **on each file alone**, after cutting it out of the chunk;
positions count from the start of the file.

In all forms: scan the stored bytes from the start. A byte that is not `E8` or
`E9` is copied. After an `E8` or `E9` its 4 operand bytes are handled as below,
and the scan goes on **after** them; operand bytes are never opcodes, whether
they were changed or not. *P* is the position of the first operand byte (opcode
position + 1).

| Layout version | Rule |
|---|---|
| 4.1.8 to before 5.2.0 | All operands. New operand = operand - (*P* + 4), as 32-bit numbers modulo 2 to the 32. If the file ends inside an operand, the bytes that exist are changed as the low bytes of this difference |
| 5.2.0 to before 5.3.9 | The file is taken in blocks of 65536 bytes. If fewer than 4 bytes follow the opcode in its block, the opcode is copied and nothing is changed: the scan goes on with the next byte. Otherwise only if the 4th operand byte is `00` or `FF`: the first three bytes, as a 24-bit number, become (number - (*P* + 4)) modulo 2 to the 24. The 4th byte is kept |
| from 5.3.9 | As before, and if bit 23 of the new 24-bit number is set, all bits of the 4th byte are inverted |

*P* + 4 is taken modulo 2 to the 24 in the last two; the position counts from
the start of the file, not of the block.

"Fewer than 4 bytes follow" case: after the opcode the scan does **not** skip
anything, so a following byte in the same block may be an opcode again (and is
then also too close to the end). The next block starts afresh. The last block
of the file is shorter, and its end counts in the same way.

Test vectors are in section 13.3.

## 9. Members

### 9.1 Which entries, and their path

DECISION. For each file entry in order:

1. Entry without a location (LocationEntry is all ones): nothing is stored;
   skip it silently. Any other LocationEntry that is not below the number of
   locations is an error of this entry.
2. Take **DestName**. If it is empty: for FileType 1 (uninstaller; before 5.0.0
   its program is stored, normally as location 0) use the header's
   UninstallFilesDir, or `{app}` if that is empty or absent, then
   `\unins000.exe`; for FileType 2 use `{app}\regsvr.exe`; otherwise `file` and
   the location number in decimal.
3. Replace the constants, from left to right:
   - `{{` is a literal `{`.
   - `{` starts a constant that ends at the matching `}`, counting nested
     braces. If there is none, the rest of the name is taken as it is.
   - If the text between the braces consists only of ASCII letters and digits,
     it is replaced by itself in lower case: `{app}` gives `app`, `{commonpf32}`
     gives `commonpf32`.
   - Otherwise (`{code:GetDir|none}`, `{reg:HKLM\Software\X,Path|{pf}}`,
     `{param:...}`,
     `{%NAME|x}`) it is replaced by itself with each of the characters `\ / { } : | , % < > " ? *`
     replaced by `_`: `code_GetDir_none`.
   - A `}` outside a constant is literal.
4. Split at `\` and `/`; drop empty parts and `.`; replace `..` by `_`; replace
   `:` and control characters in a part by `_`. Join with `/`. If nothing is
   left, the path is `_`.

An entry with the same path **and** the same location as an earlier one is
dropped. Entries with the same path and different contents are common (one file
for each Windows version, processor or language) and are all delivered, in
order, with the same path. Entries with different paths and the same location
are all delivered.

Files with the flag DontCopy have paths such as `{tmp}\name`; they are ordinary
members. DestName is a complete file name for all stored files; a trailing `\`
occurs only in entries without a location.

Directory entries, icons, ini and registry entries, texts and images are not
members. (DECISION: an installer's directory entries only name directories to
be created; they are not listed.)

In all specimens the path of a stored file began with a constant, mostly
`{app}`.

### 9.2 Character set

- Unicode variant: UTF-16LE. DECISION: replace unpaired surrogates by U+FFFD.
- ANSI: the code page of the machine that made the installer, which is not
  stored directly. DECISION: determine a code page for each language:
  LanguageCodePage if present and not 0; otherwise from the table below by
  LanguageID; otherwise 1252. If there is no language or any language has 1252,
  use 1252; else the first language's. An implementation without tables for
  that code page uses 1252. For a byte that the code page does not
  define, do what the crate's shared name decoder does.

| LanguageID, low 10 bits | Code page |
|---|--:|
| 005, 00E, 015, 018, 01A, 01B, 01C, 024 | 1250 |
| 002, 019, 022, 023, 02F | 1251 |
| 008 | 1253 |
| 01F, 02C | 1254 |
| 00D | 1255 |
| 001, 020, 029 | 1256 |
| 025, 026, 027 | 1257 |
| 02A | 1258 |
| 01E | 874 |
| 011 | 932 |
| 012 | 949 |
| 004 | 936, but 950 for the full values 0404, 0C04, 1404 |

Serbian in Cyrillic script, full value 0C1A, has 1251.

LanguageID is not always meaningful: one specimen of 4.1.0 has the value
64693F70 there. A value above FFFF counts as unknown.

In the double-byte code pages 932, 936, 949 and 950 the second byte of a
character may be `5C`, `7B` or `7D`. Decode the name first and look for `\`,
`{` and `}` afterwards. The header's LeadBytes, if present, is a check only.

No specimen has a path outside ASCII in an ANSI installer; this section is
unverified for it.

### 9.3 Checksum

The location's checksum covers the finished file: after decompression and after
the call filter. Kind by version: records.md, section 9. A file that does not
match is reported as damaged and not delivered.

The flag DontVerifyChecksum tells the installer not to check. DECISION: check
anyway. (Not seen in a specimen.)

## 10. Time stamps

| Variant | Value |
|---|---|
| 16-bit | DOS time in the low 16 bits, DOS date in the high 16 bits; local time |
| all others | Windows FILETIME: units of 100 ns since 1601-01-01 |

If the location flag TimeStampInUTC (from 4.0.10) is set, the FILETIME is UTC;
otherwise it is local time of an unknown zone, written as if it were UTC. Zero
means no time. The compiler can be told to store rounded or fixed times, so
many files of one installer with the same time are normal. The time comes from
the author's file, not from the build.

## 11. Encryption

DECISION: encrypted files are recognised and reported, never decrypted.

| Layout version | What is encrypted | Recognised by |
|---|---|---|
| before 4.2.2 | nothing; a password only guards the installer | |
| 4.2.2 to before 6.5.0 | chunks | location flag ChunkEncrypted |
| from 6.5.0 | chunks | the same flag; encryption header use 1 |
| from 6.5.0 | chunks and both blocks | encryption header use 2 |

The header flag Password alone says nothing: the files of such an installer are
read normally. A chunk is either wholly encrypted or not at all; read the
others. List encrypted files with their path, size and time as far as the
interface allows it, and report them as encrypted. In encrypted chunks before
6.4.0 an 8-byte salt stands between the magic and the data and is not counted
in ChunkCompressedSize. (Reference.)

The ciphers are RC4 with a key from MD5 (before 5.3.9) or SHA-1 (before 6.4.0)
of salt and password, and XChaCha20 with a PBKDF2-HMAC-SHA-256 key since.
(Reference.)

## 12. Damaged input and limits

DECISION, all of this section.

| Damage | Result |
|---|---|
| file shorter than TotalSize | read what is there; files whose chunk is incomplete are reported |
| offset table or its CRC wrong | not an Inno Setup installer |
| block head CRC, part CRC, or end of file inside a block | the header is unreadable: error for the whole file |
| parse does not end at the end of the block, for all layouts of section 5.3 | the same |
| second block not a multiple of the record size, or not the stated number | the same |
| chunk magic absent, or chunk outside its file | error for the files of that chunk |
| decompression fails | error for files not complete by then |
| checksum mismatch | error for that file |
| FirstSlice above LastSlice, or not 0 when Offset1 is not 0 | error for that file |

Errors of single files do not stop the others.

Safety:

- Every size, count and offset comes from the file. Check each against the data
  that is present before allocating; add and multiply with overflow checks.
  Sizes are 64-bit since 4.0.0, and a value with bit 63 set is an error.
- Reserve no memory by counts: a record has a minimum size (records.md, section
  10), so a count times that must fit into the block.
- The resource directory of a PE file can contain loops; three levels are read
  and no more.
- Bound the decompressed output by the locations: a chunk never needs more than
  its last file's end. Stop there. Apply the crate's output budget to the sum
  of all files delivered, counting shared locations each time.
- A bzip2 block (900,000 bytes) or an LZMA2 piece (2 MiB) is decoded whole, even
  if the locations need one byte of it. Count what is decoded past the last file
  as work too: many chunks can lead to the same few bytes.
- Many locations can refer to one chunk. Decode it once, not once per file:
  otherwise the time grows with the square of the number of files.
- Slice file names are built from the opened file's name or the BaseFilename
  and must never leave the directory.
- Nested braces in paths need a counter, not recursion.

## 13. Test vectors

### 13.1 Offset tables

Release 4.2.7, file of 1011323 bytes; at 48:
`49 6E 6E 6F 53 6E 0F 00 AC 91 F0 FF`, so the table is at 0xF6E53:

    72 44 6C 50 74 53 30 37 87 65 56 78 7B 6E 0F 00 52 4D 0C 00
    00 F2 08 00 6A 99 72 28 3E AB 0B 00 00 C6 00 00 2C 1C 9D B7

TotalSize 1011323, Offset0 764734 (0xBAB3E), Offset1 50688, table CRC-32
B79D1C2C.

Release 5.5.6, resource 11111:

    72 44 6C 50 74 53 CD E6 D7 7B 0B 2A 01 00 00 00 A8 73 1D 00 89 C1 19 00
    00 E3 0A 00 2C 8F CE C9 41 FE 17 00 00 DE 00 00 95 26 7C C3

TotalSize 1930152 (the signed file has 1935016), Offset0 1572417, Offset1
56832, table CRC-32 C37C2695.

Release 6.7.1, resource 11111:

    72 44 6C 50 74 53 CD E6 D7 7B 0B 2A 02 00 00 00 F9 D9 A1 00 00 00 00 00
    CE 05 8C 00 00 00 00 00 90 80 4E 00 33 F5 B2 52 22 99 89 00 00 00 00 00
    00 80 0E 00 00 00 00 00 00 00 00 00 22 F5 85 41

TotalSize 10607097, Offset0 9017634, Offset1 950272, table CRC-32 4185F522.

Release 1.2.5, at the end of a file of 406863 bytes:

    72 44 6C 50 74 53 30 32 87 65 56 78 4F 35 06 00 AC D5 03 00 16 4D 02 00
    00 D2 04 00 81 70 31 65 C2 22 06 00 42 2E 06 00 00 EA 00 00

TotalSize 406863, Offset0 405058, Offset1 59904. At Offset1:
`69 64 73 6B 61 33 32 1A 00 00 00 00 7A 6C 62 1A 78 DA`, a slice header without
size and the first chunk at StartOffset 12.

### 13.2 Block heads

The bytes after the identifier:

| Version | Bytes | Meaning |
|---|---|---|
| 1.2.5 | `70 67 22 B7` `71 06 00 00` `11 21 00 00` / `50 46 56 5C` `78 DA` | CRC-32; 1649 compressed; 8465 uncompressed / CRC-32 of the first (only) part; zlib |
| 4.2.6 | `F1 66 B0 F3` `E0 9B 00 00` `01` / `01 0A 87 75` `5D 00 00 20 00` `00 05` | CRC-32; 39904 stored; compressed / CRC-32 of 4096 bytes; LZMA properties 5D, dictionary 2 MiB |
| 6.7.0 | `B2 89 92 DC` `00`, 16 zeros, `60 5B 03 00`, 28 zeros / `81 01 92 C8` `9B 58 02 00 00 00 00 00` `01` / `2D 4D B5 47` `5D 00 00 20 00` | encryption header, use 0, 220000 iterations / head: 153755 stored; compressed / part |

(4.2.6: the stored size of 39904 is made of 9 parts of 4100 bytes and one of
3004.)

### 13.3 Call filter

Stored bytes and the restored file, positions from 0:

| Stored | 4.1.8 | 5.2.0 | 5.3.9 |
|---|---|---|---|
| `90 E8 00 01 00 00 E8 15 00 00 00` | `90 E8 FA 00 00 00 E8 0A 00 00 00` | same | same |
| `E8 03 00 00 00 E8 E8 10 00 00 00 C3` | `E8 FE FF FF FF E8 DE 10 00 00 00 C3` | `E8 FE FF FF 00 E8 DE 10 00 00 00 C3` | `E8 FE FF FF FF E8 DE 10 00 00 00 C3` |
| `E8 03 00 00 FF C3` | `E8 FE FF FF FE C3` | `E8 FE FF FF FF C3` | `E8 FE FF FF 00 C3` |
| `55 E8 F0 FF FF 00 C3 90` | `55 E8 EA FF FF 00 C3 90` | same | `55 E8 EA FF FF FF C3 90` |
| `E8 78 56 34 12 E9 10 00 00 00` | `E8 73 56 34 12 E9 06 00 00 00` | `E8 78 56 34 12 E9 06 00 00 00` | as 5.2.0 |
| `55 E8 10 00 00 00 C3 E9 05 00` | `55 E8 0A 00 00 00 C3 E9 F9 FF` | `55 E8 0A 00 00 00 C3 E9 05 00` | as 5.2.0 |

"Same" is the result of the column to the left.

Block limit, for 5.2.0 and later:

- 65531 bytes `90`, then `E8 10 00 01 00 E8 20 00 01 00`: the first call just
  fits into the block. Result `E8 10 00 00 00 E8 1B 00 00 00`.
- 65532 bytes `90`, then the same ten bytes: the first call does not fit and
  stays, the second one is changed. Result `E8 10 00 01 00 E8 1A 00 00 00`.

### 13.4 Chunk starts

| Method | Bytes from the magic |
|---|---|
| stored | `7A 6C 62 1A` `6C 69 6E 65` ... (text) |
| zlib | `7A 6C 62 1A` `78 DA` |
| bzip2 | `7A 6C 62 1A` `42 5A 68 39 31 41 59 26 53 59` |
| LZMA | `7A 6C 62 1A` `5D 00 00 80 00` `00` |
| LZMA2 | `7A 6C 62 1A` `16` `E1` (dictionary 8 MiB) |

In a slice file of 840384 bytes, 7.2.0:
`69 64 73 6B 62 33 32 1A C0 D2 0C 00 00 00 00 00 7A 6C 62 1A 16 E2`. The second
file of the set goes on after its 16-byte header with compressed data.

## 14. Verification

Checked with a throwaway reader written from the same facts as these documents:

- **Official installers of Inno Setup itself**, 53 releases and variants from
  1.2.16 (16-bit) to the 7.2.0 preview.
- **Third-party installers** from CD-ROM images, 1999 to 2004: 18 complete ones
  with layouts 1.12.8 to 2.0.17, three ISX ones among them, and two multi-slice
  sets (1.2.10 and 4.2.6, five slices each). One more, of 1.3.9 or so, is
  truncated before its offset table and is rejected.
- **Setup headers alone** (13 with file entries, 2 without), layouts 1.3.20 ISX
  to 5.1.10. Both blocks were read to their exact end; the data was not
  available.
- **Crafted installers** of the 7.2.0 preview: each method, solid or not, three
  multi-slice sets, an external setup header, both kinds of encryption
  (recognition only).
- **Early layouts**: five sets, see early.md.

In all complete ones every location decoded to its size with a matching
checksum (Adler-32, CRC-32, MD5, SHA-1 or SHA-256). innoextract 1.9 extracted
the same contents, compared by SHA-256, from all 40 official releases up to
6.2.2 and from 11 of the others; there it only leaves out the uninstaller. It
could not read the 13 installers from 6.3.3 on, nor those of 1.12.8 to 1.2.6.

Not verified on a file:

- layout versions not named above or in section 5.3, in particular 5.2.1,
  5.2.5, 5.3.3, 5.3.6 and 5.6.0 pre-releases: their tables are Reference;
- the 16-bit variant beyond one specimen, and its slice files;
- an external setup header together with its data, except in 7.2.0;
- ANSI paths outside ASCII;
- encrypted chunks of versions before 6.5.0;
- stored chunks before 7.2.0, and zlib and bzip2 chunks between 4.2.5 and 7.2.0
  (the values of CompressMethod are Reference there);
- Zstandard in a released version;
- slice files with letters before 7.2.0;
- modified builds of the compiler that write an official identifier with extra
  fields: such files fail the exact-end test and are reported as unsupported.

## 15. Observed implementation gaps

Behaviour of innoextract 1.9 that is not to be imitated:

- It rejects the identifiers of 1.12 to 1.2.6 and has no layout for them; the
  ExternalSize and size prefix rules of records.md are Derived.
- It omits the uninstaller stored before 5.0.0.
- It continues after unknown versions with warnings even when the parse has
  gone wrong. An exact end is required here.
- It looks for a slice named `setup-1.bin` also in the 1.2.10 set, whose slice
  is `setup.1`.

## 16. Clean-room feedback

Findings of the implementer, made with a reader written from these documents
alone and the specimens of section 14:

- **PNG images before 6.6.0.** records.md, section 8, allows PNG images from
  6.6.0. The official installer 6.5.4 (identifier 6.5.2) has them already, so
  the statement that an image other than BMP is a wrong layout rejects it. With
  PNG accepted from 6.5.2 both of its blocks end exactly and all 115 members
  match. Whether 6.5.0 and 6.5.1 can have them is not known; the 6.5.0 specimen
  has BMP only.
- Everything else held: 4287 of 4292 members have the expected contents, and
  the other five are in the Zstandard build, whose method the crate does not
  support. The size tables of records.md, section 10, agree with its field
  tables for every row.
- **Order of delivery.** The reader delivers chunk after chunk, in the order of
  the location records, not in the order of the file entries (section 9.1), so
  that one chunk at a time is decoded. The files are the same; entries of equal
  path keep the order of their chunks.
- **Damaged bzip2 chunks.** The crate's bzip2 decoder gives nothing for a
  damaged stream, so the files before the damage are lost as well (section 8.3
  asks for them). It matters only for solid bzip2 chunks, from 4.0.1. For all
  other methods they are delivered.
- **Oldest data files.** `SETUP.1` of the `IS` and `i108` layouts has no slice
  header, only the chunk magic. It is recognised as part of a set if
  `SETUP.0` is beside it.
- Empty files are delivered even if the rest of their chunk is missing or of an
  unsupported method, unless they are encrypted.
- In installers made for the tests, innoextract 1.9 confirms the code page rule of section 9.2 for
  Cyrillic (LanguageCodePage 1251) in an ANSI installer of 4.2.6, slices named
  `<base>-<n>.bin` there, and the filter forms of 4.1.8 and 5.3.9 over 65536
  bytes and more.
