# Installer VISE archives (classic Mac OS)

How to recognise and read the archives inside installers made with
MindVision's Installer VISE for the Macintosh, 1992 to about 2010. Two
unrelated containers carry the name:

| Signature | Years | Where | Document |
|---|---|---|---|
| `SVCT` | 1994-2010 | installer applications, their extra disks, Mac OS X bundles | this file |
| `VISE` | 1992-1997 | single compressed files (`.vct`), small self-extractors | [`old-format.md`](old-format.md) |

Installer VISE for **Windows** (a PE program with `ESIV` data) is a
different format and is not covered.

## 1. Provenance and evidence

Clean-room prose specification: the author could read reference decoders;
the implementer reads only these two documents. They contain no code and no
pseudo-code. No specification was ever published.

| Label | Meaning |
|---|---|
| **Observed** | Seen in real files, and consistent in all of them |
| **Derived** | Worked out by measurement; no description or decoder was found |
| **Reference** | Behaviour of a reference decoder, not confirmed on a specimen |
| **DECISION** | A choice made by this specification |

Unmarked statements about layouts are Observed.

Sources: ScummVM's VISE reader (GPL; two versions only), unvise by jpt (MIT),
installer-vise by mrmidi (MIT, with notes on the original program), a short
layout note on Pastebin, the Archive Team wiki, and specimens from
discmaster.textfiles.com. Where they disagree with the specimens the
specimens win; section 13 lists the cases.

Evidence for `SVCT`: about 490 headers surveyed; 42 archives (in 50
files) parsed to the last record; **1921 files in 35 of them unpacked, all
with the stored CRC-32**. The other 7 have a table but no data.

All integers are **big-endian** except inside deflate streams. Offsets are
in bytes. Unless stated otherwise, offsets in tables count from the start of
the structure, and *file offsets* count from the first byte of the data fork.

## 2. Overview

An archive occupies the **data fork** of a Macintosh file. The resource fork
holds the installer program and is not needed to read the archive.

| Piece | Signature | Contents |
|---|---|---|
| Header | `SVCT` | version, part number, offset of the table |
| Program (optional) | `Joy!peff` | the installer's PowerPC code; not part of the archive |
| Data | none | compressed forks, back to back |
| Table | `CVCT` | record count, then the records; compressed in newer versions |
| Folder record | `DVCT` | one folder |
| File record | `FVCT` | one file, **or one installer action** |

The product version does not equal the format version. The format versions
below are the values at header offset 16.

| Format version | Seen in files dated | Unpacked and checked | Notes |
|---|---|---|---|
| `00000001` | 1994 | yes, also in parts | 40-byte header |
| `80010101` | 1994 | yes | |
| `80010201` | 1995-1998 | yes, also in parts | |
| `80010202` | 1995-1996 | yes | Reference: "3.5 Lite" |
| `80010300` | 1996-1999 | yes | Reference: "3.6 Lite" |
| `80010301` | 1996-1997 | yes, 3 parts | |
| `80010302`, `80010303` | 1997-1999 | yes | |
| `80010304` | 1997-1998 | yes | |
| `80010305` | 1998 | yes | one header in the whole survey |
| `80010306`, `80010307` | 1998-2000 | yes | |
| `80010308` | 1999-2000 | yes, also in parts | first with a compressed table |
| `8001030A`, `8001030B` | 2001-2002 | yes | |
| `8001030C`, `8001030D` | 2002-2003 | yes | |
| `8001030E` | 2005-2006 | yes | long file names |
| `80010A00`, `80010A50` | 2004-2005 | yes | Mac OS X bundle, separate data file |
| `80010B00` | 2006-2008 | yes, both arrangements | Mac OS X bundle |

Not seen: `80010203`, `80010204`, `80010205`, `80010309`, and anything above
`80010B00`. **DECISION**: recognise the container when the header is
otherwise valid, report "unsupported Installer VISE version" with the value,
and do not guess record sizes.

## 3. Wrapper and file types

The data fork may arrive bare or inside MacBinary, AppleDouble, BinHex, an
HFS image and so on; the ordinary fork handling applies. The signature is at
offset 0 of the data fork.

| Type / creator | Meaning |
|---|---|
| `APPL` / `VIS3` | installer; the creator is often replaced by the publisher's own |
| `APPL` / `VISX` | installer for Mac OS X |
| `VIS4` / `VIS3`, `VIS4` / `VIS0`, `PIS4` | second and later parts |
| `VIS1` / `VIs5` | the author's project file (`in.as`), section 10 |
| `VCT2` / `VCT1`, `APPL` / `VCT3` | the old `VISE` container |

Types are hints only. Many files have lost them.

## 4. Header

44 bytes. Version `00000001` has only the first 40.

| Offset | Size | Field |
|--:|--:|---|
| 0 | 4 | `SVCT` |
| 4 | 4 | part number, from 1; 0 in project files |
| 8 | 4 | length or capacity of this part's data; **not reliable**, do not use |
| 12 | 4 | set identifier; the same in all parts of one archive |
| 16 | 4 | format version |
| 20 | 4 | number of parts; 0 in every part after the first, and in the data half of a Mac OS X bundle |
| 24 | 4 | 0 |
| 28 | 4 | length of the program that follows the header, or 0; 0 does not prove that there is none |
| 32 | 4 | unknown, looks like a checksum; 0 in later parts |
| 36 | 4 | file offset of the table; 0 in later parts |
| 40 | 4 | version again; **absent in version `00000001`**, where data starts here |

At offset 40, `80010A50` and `80010B00` files have `80010A00`. All others
repeat offset 16.

The data area starts at offset 44 (40 for version `00000001`). Offsets in
records are absolute, so the length at 28 is not needed.

### Detection

**DECISION**, for a file with a table. All must hold:

1. The data fork has at least 64 bytes and starts with `SVCT`.
2. The version is `00000001`, or its upper half is `8001`.
3. The value at 24 is 0, and the part number is 0 or 1.
4. The table offset is at least the header length, and at least 20 bytes
   remain in the fork from there.
5. `CVCT` stands at the table offset.

For a **later part**: rules 1 and 2, part number 2 to 999, number of parts 0,
and table offset 0. Report it as a continuation, not as an archive.

For the **data half of a bundle**: rules 1 and 2, part number 1, number of
parts 0, version `80010Axx` or `80010Bxx`. Its table offset repeats that of
the other half. It can lie past the end of this file or, in one specimen,
inside its compressed data. Never follow it.

A search for `SVCT` elsewhere in a file is not needed and must not be done:
installer programs contain the four letters as constants.

## 5. The table

At the table offset:

| Offset | Size | Field |
|--:|--:|---|
| 0 | 4 | `CVCT` |
| 4 | 4 | size of the records: compressed size if the next field is 1 |
| 8 | 4 | 1 if the records are compressed, otherwise 0 |
| 12 | 4 | 0; 663 in project files |
| 16 | 2 | number of records |
| 18 | 2 | 0 |

Up to `80010304` the records start at offset 20. From `80010305` on the
header is 100 bytes, and the records start at offset 100:

| Offset | Size | Field |
|--:|--:|---|
| 20 | 28 | the tags `PACK` `BBrd` `CODE` `BDIR` `PROJ` `INDN` `DfIL` |
| 48 | 52 | numbers and offsets of other tables (packages, billboards, project); not needed |

`PACK` at offset 20 confirms the long header. **DECISION**: choose the
header length by version, and reject the table if the tag disagrees.

**Compressed table** (seen from `80010308` on, always 1 or 0 at offset 8).
Exactly *size* bytes follow the header. They are a deflate stream in the
form of section 8, with byte pairs exchanged **but without the
substitution**. Unpack it in full; the records are its first part. Anything
after the last record belongs to the other tables.

**Uncompressed table.** The records follow directly. The size is advisory:
in one specimen it is 6897 while the records take 6909 bytes. Bound the
records by the end of the fork, not by the size.

Read exactly the number of records given. Each starts with `DVCT` or `FVCT`.
Data after the last record is normal.

## 6. Records

### 6.1 Name position

The records grew over the years, but the fields listed below never moved,
except the name-length bytes in the `0A` and `0B` versions. Offsets count
from the record's tag.

| Versions | Name in `FVCT` | Name in `DVCT` | Name-length byte in `FVCT` | in `DVCT` |
|---|--:|--:|--:|--:|
| `00000001`, `0101`, `0201`, `0202` | 124 | 82 | 122 | 80 |
| `0300` to `0303` | 124 | 88 | 122 | 80 |
| `0304` | 140 | 104 | 122 | 80 |
| `0305` | 184 | 148 | 122 | 80 |
| `0306`, `0307` | 186 | 148 | 122 | 80 |
| `0308`, `030A`, `030B` | 190 | 152 | 122 | 80 |
| `030C`, `030D` | 198 | 160 | 122 | 80 |
| `030E` | 198 | 164 | 122 | 80 |
| `0A00`, `0A50`, `0B00` | 212 | 178 | 124 | 82 |

(The table shows the lower half of the version number.) The name has the
given length and no terminator. The next record follows immediately: there is
no padding, so records start at odd offsets too.

Exceptions: long names (6.4) and action records (6.5).

### 6.2 `DVCT`, a folder

| Offset | Size | Field |
|--:|--:|---|
| 20 | 4 | created |
| 24 | 4 | modified |
| 28 | 4 | folder number |
| 32 | 4 | number of the parent folder; 2 is the root |
| 72 | 2 | depth: number of folders above this one |
| 79 | 1 | long-name length, `030E` only |
| 80 | 1 | name length (82 in `0A`/`0B`) |

### 6.3 `FVCT`, a file

| Offset | Size | Field |
|--:|--:|---|
| 12 | 4 | flags, below |
| 44 | 4 | Finder type |
| 48 | 4 | Finder creator |
| 52 | 2 | Finder flags |
| 56 | 2 | text length, action records only |
| 60 | 4 | created |
| 64 | 4 | modified |
| 68 | 4 | data fork: stored size |
| 72 | 4 | data fork: size |
| 76 | 4 | resource fork: stored size |
| 80 | 4 | resource fork: size |
| 84 | 4 | CRC-32 of both forks |
| 88 | 4 | number of the folder |
| 92 | 4 | file number |
| 96 | 2 | depth: number of folders above the file |
| 98 | 2 | part that holds the data; 0 = not in the archive |
| 100 | 4 | file offset of the data within that part |
| 104 | 4 | offset of the data fork in a shared block |
| 108 | 4 | offset of the resource fork in a shared block |
| 122 | 1 | name length (124 in `0A`/`0B`) |
| 123 | 1 | length of a second text, action records only (125 in `0A`/`0B`) |
| 185 | 1 | long-name length, `030E` only |

Flags:

| Bit | Meaning |
|---|---|
| `08000000` | action record, not a file (6.5) |
| `10000000` | the forks are inside a shared block (7.2) |
| others | conditions and options for installing; ignore |

All fields not listed are installer settings or unknown. They are not
needed, and no check should depend on them.

### 6.4 Long names

In `030E` the name proper is limited to 31 characters. A longer name is
stored there in shortened form with `#` and hexadecimal digits, for example
`Action Add or substra#6CCD4.nib`. The full name follows **directly after**
the short one; its length is in the long-name byte. When that byte is not 0,
use the long name and add its length to the length of the record. It is
sometimes present although it equals the short name.

The `0A` and `0B` versions show no such field; no name over 31 characters was
seen there.

### 6.5 Action records

An `FVCT` with flag `08000000` is a step of the installer: a condition, a
message, a script, an alias, a search, a rename. Its name is often empty, and
its size, type and creator fields hold other things. It installs no file from
the archive. **DECISION**: do not list action records as members; count them.

They matter because extra text may follow the name: a second text (byte 123
or 125), a message (length at 56), button titles, a script. How these
lengths combine is only partly known (Derived: for most, but not all, the
sum of the second text and the length at 56).

**DECISION**: find the end of an action record by searching. Start at the end
of its name and look for the next `FVCT` or `DVCT` that heads a plausible
record: its fixed part lies inside the table, its name length is at most 63
(0 is allowed only for an action record), and its depth is at most the
current number of open folders. After the last record no search is needed.
For all other records the next tag must follow exactly; if it does not, the
table is damaged. This rule finds exactly the stated number of records in all
42 archives.

### 6.6 Folders and paths

The records form an outline. Keep a list of open folders, empty at first. A
record with depth *d* is inside the first *d* of them; the rest are closed.
A folder record then opens itself as folder number *d* + 1.

Example: `Docs` at depth 0, `Read Me` at depth 1, `Extras` at depth 1 (a
folder), `Notes` at depth 2, `License` at depth 0 give `Docs/Read Me`,
`Docs/Extras/Notes` and `License`.

The folder numbers usually say the same, but in 24 of the 42 archives some
are stale or duplicate, or refer to a folder that does not exist: the author
had moved or renamed folders. **Depth decides.** A depth greater than the number of
open folders is damage; attach the record to the deepest open folder and
report it.

The folders are those the author packed. Where a file ends up on the target
disk is decided by package settings that are not interpreted here.

The same path can occur more than once (9 times in the specimens), as
alternatives for different systems or languages. List each one.

### 6.7 Names, times, numbers

- Names are in the script of the author's system: MacRoman, or MacJapanese
  in Japanese installers. Nothing in the header names the script.
  **DECISION**: decode as MacRoman unless the caller chooses otherwise, and
  keep the raw bytes.
- `:` cannot occur in a Mac file name; `/` can and does, and so does a
  carriage return (`Icon` + `0D`). Treat `/` as part of the name and apply
  the crate's usual mapping for HFS names. Refuse `.`, `..` and names with a
  zero byte as path components in the usual way.
- Times are seconds since 1904-01-01 00:00 local time, without a zone; 0
  means none.

## 7. Where the data is

### 7.1 Ordinary files

The data fork starts at the file's offset and takes its stored size. The
resource fork starts right after it and takes *its* stored size. A stored
size of 0 with a size of 0 means that the fork is empty; there is no stream
to read. Each fork is a separate stream (section 8).

### 7.2 Shared blocks

With flag `10000000` several small files share one stream. Their records all
have the same part and offset, and the size fields change meaning:

| Offset | Meaning in a shared block |
|--:|---|
| 68 | stored size of the whole block |
| 76 | unpacked size of the whole block |
| 72 | size of this file's data fork |
| 80 | size of this file's resource fork |
| 104 | offset of the data fork in the unpacked block |
| 108 | offset of the resource fork in the unpacked block |

Unpack the block once and cut the forks out of it. Check that both ranges lie
inside it. Records of one block normally follow one another. Files in one
block whose block sizes disagree: damaged.

### 7.3 Checksum

The CRC-32 is the one of zlib and ZIP, over the unpacked data fork followed
by the unpacked resource fork, as one run. A file with two empty forks has
0. There is no checksum of the table or of single forks.

### 7.4 Several parts

The offset in a record is a file offset **in the part named at offset 98**,
not in the joined archive. A fork that does not fit in its part continues in
the next one:

- Part 1 ends at its table offset; every later part ends at the end of its
  data fork.
- The continuation starts at the header length (44, or 40 for version
  `00000001`) of the next part.
- This can happen in the middle of a fork, or between the data fork and the
  resource fork, and may in principle span more than two parts.

A stream is simply the concatenation; byte pairs (section 8) are counted from
the start of the stream, also across a boundary.

The table is always in part 1. **Finding the other parts**: their names
follow no rule (`Segment.2`, `Segment2`, `Disk2.dat`, `… Part 2`, or the same
name in a folder `Disk 2`). **DECISION**: offer the caller's sibling files
as candidates and accept one if its header is a valid later part with the
wanted number and the same set identifier and version. If two candidates
fit, prefer the longer one if the shorter is its beginning; otherwise report
an ambiguity. The part count in the header tells how many are wanted.

If a part is missing, files wholly in the available parts stay readable; the
others are listed and reported as "data in part *n*, not available".

### 7.5 Data not in the archive

A file with part number 0 is listed only. The installer takes it from the
distribution disc or from the network. Its sizes and checksum may be 0. List
it and report "stored outside the archive". Whole installers can be like
this: QuickTime's web installer, provider sign-up discs, and all project
files.

### 7.6 Mac OS X bundles (`0A00`, `0A50`, `0B00`)

An installer is a folder `….app` with

- `Contents/MacOSClassic/<name>`: header, program and table; the program
  sometimes lies one folder deeper, in a bundle of its own;
- `Contents/InstallerData/Installer.data`: a 44-byte header and the data.

Both headers have the same set identifier and version. The part number in the
records is 1 and their offsets are file offsets **in `Installer.data`**, the
first one 44. Data ends at the end of that file.

In the second arrangement (`0B00`, 2008) `Installer.data` is a complete
archive with header, data and table, and is read like any other. Its number
of parts is 1.

**DECISION**: if the program half is opened, look for the data half among the
files the caller offers, by header. Without it, list the table and report the
data as unavailable. If the data half alone is opened, report that its table
is in the application file.

How to tell a program half from a complete archive: the first file offset
in its records is 44, while its own data fork has `Joy!peff` at 44, and the
version is `0A` or `0B`. Reference: an arrangement is described in which one
file holds program and data and the offsets do not count the program; not
seen, so not specified.

## 8. The compressed stream

A fork, shared block or table is one **raw deflate** stream (no zlib or gzip
header) with these differences.

1. **Byte pairs are exchanged.** In the stored bytes, the 1st and 2nd, 3rd
   and 4th, and so on are swapped. If the number of bytes is odd, the last
   one stays in place.
2. **Each byte is replaced** by the entry of the table below at the byte's
   value. This applies to forks and shared blocks. It does **not** apply to a
   compressed table. The order of steps 1 and 2 does not matter.
3. **Stored blocks are aligned to 16 bits**, not to 8. After the three header
   bits, skip to the next *even* byte position, counted from the start of the
   stream. Then come length and complement as usual, then the bytes. If the
   length is odd, one filler byte follows, so that the next block header
   starts at an even position.

Everything else is ordinary: least significant bit first, dynamic Huffman
tables, 32 KiB window, final-block bit, no end marker beyond it.

Steps 1 and 2 undo the storage form for the whole stream, stored blocks
included.

A decoder for ordinary deflate gives wrong results on this data only in
stored blocks, so the error is easily missed; step 3 needs its own support in
the decoder. 126 stored blocks were seen, 73 of them with an odd
length.

Fixed-Huffman blocks never occur in the specimens, and the original program
is said to refuse them (Reference). **DECISION**: accept them. Block type 3
is an error.

**End of the stream.** The stored size is the position after the final block,
rounded up to even. When the final block is a stored one, up to 2 further
bytes can remain (seen: an 8-byte `PkgInfo` stored in 16 bytes, of which 14
are used). **DECISION**: ignore up to 3 remaining bytes, whatever their
value; report more as a warning; the CRC decides. The unpacked size must
equal the size in the record exactly.

### Substitution table

Entry for byte value `00` first; 16 entries a row; hexadecimal. It is a
permutation of all 256 values.

| | x0 | x1 | x2 | x3 | x4 | x5 | x6 | x7 | x8 | x9 | xA | xB | xC | xD | xE | xF |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| **0x** | 6A | B7 | 36 | EC | 15 | D9 | C8 | 73 | E8 | 38 | 9A | DF | 21 | 25 | D0 | CC |
| **1x** | FD | DC | 16 | D7 | E3 | 43 | 05 | C5 | 8F | 48 | DA | F2 | 3F | 10 | 23 | 6C |
| **2x** | 77 | 7C | F9 | A0 | A3 | E9 | ED | 46 | 8B | D8 | AC | 54 | CE | 2D | 19 | 5E |
| **3x** | 6D | 7D | 87 | 5D | FA | 5B | 9B | E0 | C7 | EE | 9F | 52 | A9 | B9 | 0A | D1 |
| **4x** | FE | 78 | 76 | 4A | 3D | 44 | 5A | 96 | 90 | 1F | 26 | 9D | 58 | 1B | 8E | 57 |
| **5x** | 59 | C3 | 0B | 6B | FC | 1D | E6 | A2 | 7F | 92 | 4F | 40 | B4 | 06 | 72 | 4D |
| **6x** | F4 | 34 | AA | D2 | 49 | AD | EF | 22 | 1A | B5 | BA | BF | 29 | 68 | 89 | 93 |
| **7x** | 3E | 32 | 04 | F5 | DE | E1 | 6F | FB | 67 | E4 | 7E | 08 | AF | F0 | AB | 41 |
| **8x** | 82 | EA | 50 | 0F | 2A | C6 | 35 | B3 | A8 | CA | E5 | 4C | 45 | 8A | 97 | AE |
| **9x** | D6 | 66 | 27 | 53 | C9 | 1C | 3C | 03 | 99 | C1 | 09 | 2E | 69 | 37 | 8D | 2F |
| **Ax** | 60 | C2 | A6 | 18 | 4E | 7A | B8 | CF | A7 | 3A | 17 | D5 | 9E | F1 | 84 | 51 |
| **Bx** | 0D | A4 | 64 | C4 | 1E | B1 | 30 | 98 | BB | 79 | 01 | F6 | 62 | 0E | B2 | 63 |
| **Cx** | 91 | CB | FF | 80 | 71 | E7 | D4 | 00 | DB | 75 | 2C | BD | 39 | 33 | 94 | BC |
| **Dx** | 8C | 3B | B6 | 20 | 85 | 24 | 88 | 2B | 70 | 83 | 6E | 7B | 9C | BE | 14 | 47 |
| **Ex** | 65 | 4B | 56 | 81 | F8 | 12 | 11 | 28 | EB | 55 | 74 | A1 | 31 | F7 | B0 | 13 |
| **Fx** | 86 | DD | 5F | 42 | D3 | 02 | 61 | 95 | 0C | 5C | A5 | CD | C0 | 07 | E2 | F3 |

Check values: the sum of all entries is 32640; the CRC-32 of the 256 bytes in
order is `F8B7CB20`.

## 9. Encryption

No encrypted specimen was found. Reference: the original program can ask for
a password when its resource fork has a `PsWd` resource with number 500, and
contains code for ZIP-style and DES encryption of data (the latter for
purchase through eSellerate). The layout is unknown.

**DECISION**: do not decrypt. If a stream is invalid or its CRC fails, and
the caller supplies a resource fork with `PsWd` 500, report "possibly
encrypted" instead of "damaged". The resource alone is no reason to refuse
the archive.

## 10. Project files (`in.as`)

The author's project file is an `SVCT` file with part number 0, a table and
no data: the header's table offset is 44, the version `030B` or `030C`, and
all records have part number 0. They are found in source distributions
(Python 2.2 contains one). Recognise them, list the names, and report the
data as unavailable.

## 11. Updater VISE

A sister product, Updater VISE (1996 to 2000 and later), makes **patches**:
its files hold differences between two versions of a program, not files. They
use neither `SVCT` nor `VISE`. Recognise and report them only.

| Kind | Type / creator | Start of the data fork |
|---|---|---|
| Updater application | `APPL` / `VSPT` | `03 F1`, `03 F2`, `03 F3` or `03 F4`, then `00 00` |
| Updater project | `VSUP` / `VSU1` or `VSUP` / `VIs5` | `00 0C 00 00` |
| Self-contained updater | `APPL` / `VSSP` | empty; data in resources |
| The authoring program | `APPL` / `VSU1` | a PowerPC program |

In about 35 updater applications and 10 projects, bytes 4 to 11 are two 32-bit
numbers that are multiples of 80000 hexadecimal, bytes 12 to 15 are mostly
`00 38 78 80`, and bytes 21 to 23 are `03 01 00` or `01 01 00`.

**DECISION**: report "Updater VISE patch" only when type and creator match
*and* the data fork starts as listed. The starting bytes alone are too weak.

Many programs called "Updater" are ordinary installers with creator `VIS3`
and an `SVCT` data fork; they are read normally.

## 12. Limits and damaged input

All fields are untrusted.

- Check every offset and size against its part before reading, with
  arithmetic that cannot overflow.
- At most 65,535 records are possible. Refuse folder depths over 100.
- Deflate cannot expand more than 1032 times. Refuse a fork, block or table
  that claims more. Unpack with the size in the record as a hard limit. For
  the table, which has no unpacked size, use the crate's general limit; the
  largest one seen is under 1 MB.
- A deflate distance reaching before the start of the output is an error.
- Many records may name the same range or the same shared block. Decode a
  block once, and count all output against the total limit.
- A damaged file does not affect the others. A damaged table ends the list:
  keep the records read so far, and report how many are missing.
- If the table offset is invalid in an otherwise good part 1, the archive is
  truncated. There is no second copy of the table and no header before the
  data, so nothing can be recovered.

## 13. Differences from the reference decoders

- ScummVM derives a folder's contents from the depth field as if it were the
  index of the parent record. That is wrong in all nested archives; it is the
  depth.
- unvise joins the parts and treats offsets as positions in the joined data.
  They are positions in the named part.
- unvise assumes a 44-byte header for version `00000001`; it is 40.
- Long names of `030E` are ignored by all of them.

## 14. Test vectors

The archive and streams here are constructed for this document. They were
decoded with the scripts that decode the real specimens.

### 14.1 Dynamic block

Text, 89 bytes, where `¶` is the byte `0D`:

`She sells sea shells on the sea shore.¶The shells she sells are sea shells, she is sure.¶`

As ordinary raw deflate (65 bytes and one filler byte):

```text
05 C1 D1 09 80 30 00 43 C1 09 DC 21 03 48 97 D1
05 FA 11 88 10 14 FA 74 7F EF 8E 58 B8 45 78 8A
B8 45 CF AD 37 16 9E 22 CF F2 D8 CE 58 C4 2D 22
16 6E D1 5C 16 9E 22 6E D9 45 AC 0B F1 2D 8F ED
07 00
```

As a **stored fork** (pairs exchanged, bytes substituted):

```text
99 16 9A 3F B6 C3 15 C7 9A 99 0C 11 19 97 3F 8E
34 16 D6 E6 DE 1D EA 34 66 58 4C 4E 8C A6 8D 41
8C A6 65 A7 12 9D 67 AC 1B A7 2C 29 B3 4C 67 2D
DA 12 F9 3F AC 12 DA 67 8C 05 52 2A 2D AD 26 18
C7 FD
```

As a **compressed table** would be stored (pairs exchanged only):

```text
C1 05 09 D1 30 80 43 00 09 C1 21 DC 48 03 D1 97
FA 05 88 11 14 10 74 FA EF 7F 58 8E 45 B8 8A 78
45 B8 AD CF 16 37 22 9E F2 CF CE D8 C4 58 22 2D
6E 16 5C D1 9E 16 6E 22 45 D9 0B AC 2D F1 ED 8F
00 07
```

Step by step for the first two bytes of the stored fork, `99 16`: exchanged
`16 99`; the table's entries for 16 and 99 are `05` and `C1`.

### 14.2 Stored block of odd length

`ABCDE` as a single final stored block. Deflate form, with the alignment byte
after the header byte and the filler after the data:

```text
01 00 05 00 FA FF 41 42 43 44 45 00
```

Stored fork:

```text
C7 BA C7 16 C2 34 F3 7F 45 15 C7 8C
```

### 14.3 A complete archive

Version `80010301`, one part, uncompressed table, 365 bytes. It holds a folder
`Docs` with a file `Read Me`, type `TEXT`, creator `ttxt`. The data fork is
14.1 and the resource fork is 14.2. (The latter is not a valid resource fork;
it only tests the stream.)

```text
0000  53 56 43 54 00 00 00 01 00 00 00 00 B0 00 00 00
0010  80 01 03 01 00 00 00 01 00 00 00 00 00 00 00 00
0020  00 00 00 00 00 00 00 7A 80 01 03 01 99 16 9A 3F
0030  B6 C3 15 C7 9A 99 0C 11 19 97 3F 8E 34 16 D6 E6
0040  DE 1D EA 34 66 58 4C 4E 8C A6 8D 41 8C A6 65 A7
0050  12 9D 67 AC 1B A7 2C 29 B3 4C 67 2D DA 12 F9 3F
0060  AC 12 DA 67 8C 05 52 2A 2D AD 26 18 C7 FD C7 BA
0070  C7 16 C2 34 F3 7F 45 15 C7 8C 43 56 43 54 00 00
0080  00 DF 00 00 00 00 00 00 00 00 00 02 00 00 44 56
0090  43 54 00 00 00 00 00 00 00 00 00 00 00 00 00 00
00A0  00 00 B0 00 00 00 B0 00 00 3C 00 00 00 03 00 00
00B0  00 02 00 00 00 00 00 00 00 00 00 00 00 00 00 00
00C0  00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00
00D0  00 00 00 00 00 00 00 00 00 00 00 00 00 00 04 00
00E0  00 00 00 00 00 00 44 6F 63 73 46 56 43 54 00 00
00F0  00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00
0100  00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00
0110  00 00 00 00 00 00 54 45 58 54 74 74 78 74 00 00
0120  00 00 00 00 00 00 B0 00 00 00 B0 00 00 3C 00 00
0130  00 42 00 00 00 59 00 00 00 0C 00 00 00 05 E0 68
0140  07 BF 00 00 00 03 00 00 00 04 00 01 00 01 00 00
0150  00 2C 00 00 00 00 00 00 00 00 00 00 00 00 00 00
0160  00 00 00 00 07 00 52 65 61 64 20 4D 65
```

| Position | Contents |
|---|---|
| 0000 | header; table offset `0000007A` at 0024 |
| 002C | data fork, 66 bytes |
| 006E | resource fork, 12 bytes |
| 007A | `CVCT`, 223 bytes of records, not compressed, 2 records |
| 008E | `DVCT`, folder 3 in 2, depth 0, name length 4 at 00DE, name at 00E6 |
| 00EA | `FVCT`, depth 1, part 1, offset 44, name length 7 at 0164, name at 0166 |

| Item | Value |
|---|---|
| Created, modified | `B0000000`, `B000003C`: 1997-07-26 19:26:56, and one minute later |
| Data fork | 89 bytes, SHA-256 `396fe52cceea6d579144fdc4f1749ea48336aa99e436ad77f970edd53bf0d23c` |
| Resource fork | 5 bytes, SHA-256 `f0393febe8baaa55e32f7be2a7cc180bf34e52137d99e056c817a9c07b8f239a` |
| CRC-32 of both | `E06807BF` |
| Whole archive | SHA-256 `5657565d0b432b2578c4683c61e0d03247e89b8c29690d2b6dc8b1ae74bcff58` |

Further tests that need no new vectors: cut this archive at 0050 and move the
rest of the data into a second part with its own header; set the part number
of the file to 0; change one data byte (CRC error); raise the depth to 5
(damage report); raise the data size to 1 GiB (refused before unpacking).

## 15. Open points

- Header fields 8 and 32, the numbers in the long table header, and the
  fields of the records that are not listed.
- The exact layout of the texts after action records.
- Encryption (section 9): never seen.
- Versions `0203`, `0204`, `0205` and `0309`. Reference: `0205` has the name
  positions of `0300`.
- Files split over more than two parts within one fork, and `0A`/`0B` files
  in several parts.
- Whether `0A`/`0B` files with names over 31 characters exist.

## 16. Clean-room feedback

Found while writing the reader, by experiment on the specimens. Where this
section differs from the ones above, it holds.

- **Bundles (7.6).** In all program halves (`0A00`, `0A50`, `0B00`) the
  `Joy!peff` stands at offset 48, not 44; four zero bytes come first. The
  program half is recognised by it together with a first record offset of 44.
- **Long names in `0A` and `0B` (6.4, 15).** They exist. As with the other
  name fields the length byte is 2 higher than in `030E`: 187 in `FVCT`. The
  full name follows the short one and is in **UTF-8**, while `030E` has it in
  MacRoman. Seen once, in an installer that is itself a member of the `0A00`
  specimen: short name `InterLok` + `A8` + ` Engine` (16 bytes), then the
  17 bytes `InterLok® Engine`. A reader that ignores it loses all later
  records. With it all 33 records are read and all checksums hold. For
  `DVCT` the corresponding byte is 81 (by analogy; always 0 so far).
- **Action records (6.5).** The text after one can contain the letters `FVCT`
  or `DVCT` before what passes for a record. The search should also demand
  that a candidate that is a file or folder, and is not the last record, is
  followed by another tag. The specimens give the same result either way.
- **Short later parts (4).** The last part can hold only a few bytes of data,
  so the minimum of 64 bytes should apply to files with a table only.
- **Paths for later parts (7.4).** Disks are also separate folders whose names
  differ in the number (`BJ F360 Disk 1`, `BJ F360 Disk 2`), so the number in
  the name of the installer's folder is worth replacing too.
- **Updater VISE (11).** The type and creator are often not at hand. The
  start of the data fork is specific enough when all of these hold: `03 F1`
  to `03 F4` or `00 0C`, then `00 00`; two multiples of 80000 hexadecimal at 4
  and 8; `00 38 78 80` or `00 50 78 80` at 12; and `01` or `03`, `01 00` at
  21. This finds the four updater specimens that have a data fork, and
  neither of the two copies of the authoring program. The reader does not use
  it, for the next reason.
- **What is not claimed (2, 4, 7.5, 10, 11).** A file that is recognised but
  gives no files would be lost to a caller who asks for contents only. So the
  detection of the crate leaves these as plain files: updater patches, unknown
  versions, later parts and data halves without the file that has their table,
  and archives in which every record has part number 0 (project files and web
  installers). Opened directly by the reader, all but the first still give the
  reports asked for above. The table must be read to know this: a program can
  stand between header and table (`030A` specimen), and the
  header does not tell.
- **Cost of decoding (12).** An empty dynamic block takes 13 bytes and an
  empty fixed one 10 bits. Limits on output alone do not bound the time spent
  on such streams when many records name them.
- **Checked.** All 2,266 forks of the 44 sets with data agree in path, size
  and SHA-256 with the values of the specification's scripts, and in addition
  the `80010307` specimen "ATM Updater" and the installer nested in the
  `0A00` specimen match their CRC-32.
