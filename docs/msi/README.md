# Windows Installer packages (`.msi`, `.msm`)

How to read the files inside a Windows Installer database, 1997 to today,
under the paths they are installed to. Three layers are involved:

1. the **compound file**, a small file system in one file (section 3);
2. the **database**, whose tables are streams of that file (sections 4 to 6);
3. Microsoft **cabinets** with the installed files, stored as streams or next
   to the package (sections 7 and 8). Cabinet members have internal keys as
   names. The database gives them their real names.

## 1. Provenance and evidence

Clean-room prose specification: the author could read reference decoders, the
implementer reads only this document. No code and no pseudo-code.

| Label | Meaning |
|---|---|
| **Public** | Published by Microsoft: [MS-CFB], or the Windows Installer database reference |
| **Observed** | Seen in the specimens of section 13 |
| **Crafted** | Confirmed with a package made for the purpose |
| **Reference** | Behaviour of a reference decoder, not confirmed on a specimen |
| **DECISION** | A choice made by this specification |

Unmarked statements about layouts are Observed. The container is Public. The
storage of the tables (sections 4 to 6) is not documented by Microsoft.

Sources: [MS-CFB]; the Windows Installer reference pages "File Table",
"Component Table", "Directory Table", "Media Table", "MsiFileHash Table",
"Filename", "Cabinet", "Column Definition Format", "System Folder Properties",
"Merge Module Database Tables" and "Word Count Summary property"; msitools
0.106 (libmsi, which descends from Wine; msiextract); 7-Zip for comparing
streams.

All integers are little-endian. Offsets in tables are decimal, byte sequences
hexadecimal. `U+` marks a UTF-16 unit.

## 2. Overview and detection

### 2.1 What is covered

| Kind | Root class identifier, first four bytes | Read |
|---|---|---|
| Package or merge module, 1999 on | `84 10 0C 00` | yes |
| Beta database, 1997-1998 | `80 10 0C 00` | yes, section 4.4 |
| Transform (`.mst`) | `82 10 0C 00` | no, not detected |
| Patch (`.msp`) | `86 10 0C 00` | no, not detected |

The other twelve bytes are always `00 00 00 00 C0 00 00 00 00 00 00 46`. A
class identifier is compared as the 16 bytes stored in the file.

There is no other version number that changes a layout. `.msi` and `.msm` have
the same class identifier; a merge module is recognised by its contents
(section 7.2). Some other files are databases too, for example `.pcp` and
`.cub`; they open and usually contain no installed files. (Public)

### 2.2 Detection

A file is a package if all of the following hold. (DECISION; true for all 38
specimens)

1. The header passes all checks of section 3.1.
2. The first directory entry can be read, has type 5, and has one of the two
   class identifiers marked "yes" above.
3. The children of the root include streams for `_StringPool`, `_StringData`,
   `_Tables` and `_Columns`, with encoded names (section 4.1) for class `84`,
   with plain names for class `80`.
4. The string pool has at least 4 bytes.

The file name plays no part. The same container holds Word, Excel and other
documents, thumbnails and installer patches; rule 2 excludes them, and rule 3
excludes empty or damaged files. Do not detect on the first eight bytes alone.

A package can also be embedded in another file, such as a `setup.exe`. That is
the business of the reader of the outer file.

## 3. The compound file

This section restates what is needed of [MS-CFB] (Public) and says where real
packages differ.

### 3.1 Header

The first 512 bytes:

| Offset | Size | Field | Check |
|--:|--:|---|---|
| 0 | 8 | `D0 CF 11 E0 A1 B1 1A E1` | exact |
| 8 | 16 | Class identifier, zero | ignore |
| 24 | 2 | Minor version, 62 in all specimens | ignore |
| 26 | 2 | Major version | 3 or 4 |
| 28 | 2 | Byte order | `FE FF` |
| 30 | 2 | Sector shift | 9 for version 3, 12 for version 4 |
| 32 | 2 | Mini sector shift | 6 |
| 34 | 6 | Reserved | ignore |
| 40 | 4 | Number of directory sectors; 0 in version 3 | ignore |
| 44 | 4 | Number of FAT sectors | see 3.2 |
| 48 | 4 | First directory sector | |
| 52 | 4 | Transaction number | ignore |
| 56 | 4 | Mini stream cutoff | 4096 |
| 60 | 4 | First mini FAT sector, or FFFFFFFE | |
| 64 | 4 | Number of mini FAT sectors | see 3.4 |
| 68 | 4 | First DIFAT sector, or FFFFFFFE | |
| 72 | 4 | Number of DIFAT sectors | see 3.2 |
| 76 | 436 | The first 109 FAT sector numbers | |

A **sector** has 2 to the power of the sector shift bytes: 512 or 4096. Sector
n begins at file offset (n + 1) times the sector size, in both versions: with
version 4 the header occupies a whole 4096-byte sector.

Version 4 is not rare: two of 38 specimens have it (2011 and 2012).

**Short last sector.** The file may end inside its last sector. Four genuine
specimens do (276, 196, 332 and 352 bytes present of 512). The missing bytes
are read as zero. A sector that starts at or after the end of the file is an
error. 7-Zip 26 cannot open one of these four files, so do not take it as
the judge.

### 3.2 FAT

Sector numbers with special meanings:

| Value | Meaning |
|---|---|
| FFFFFFFF | Free |
| FFFFFFFE | End of chain |
| FFFFFFFD | The sector is part of the FAT |
| FFFFFFFC | The sector is part of the DIFAT |
| FFFFFFFB | Reserved, invalid |

The FAT is an array of 32-bit values, one for each sector: entry n holds the
number of the sector that follows sector n in its chain. It is itself stored in
sectors. Their numbers are listed, in order, in the 109 fields of the header
and then in the **DIFAT** sectors: each has as many 32-bit values as fit, the
last of which is the number of the next DIFAT sector and the others FAT sector
numbers. Unused fields are FFFFFFFF. DIFAT sectors are needed above 109 FAT
sectors, which is about 7 MB with 512-byte sectors; four specimens have one.

DECISION: take the sector numbers found in the header and the DIFAT chain,
skip the unused fields, and stop when the counted number of FAT sectors is
reached. Fewer than that number is an error.

A chain is followed until FFFFFFFE. Another special value, a number outside the
FAT, or more steps than the FAT has entries is an error.

### 3.3 Directory

The directory is the chain that starts at the sector given in the header. It is
an array of 128-byte entries, numbered from 0:

| Offset | Size | Field |
|--:|--:|---|
| 0 | 64 | Name, UTF-16, zero-terminated |
| 64 | 2 | Length of the name in bytes including the terminator: 2 to 64 |
| 66 | 1 | Type: 0 unused, 1 storage (a directory), 2 stream (a file), 5 root |
| 67 | 1 | Colour of the tree node; ignore |
| 68 | 4 | Left sibling, or FFFFFFFF |
| 72 | 4 | Right sibling, or FFFFFFFF |
| 76 | 4 | Child, or FFFFFFFF |
| 80 | 16 | Class identifier |
| 96 | 4 | State bits; ignore |
| 100 | 8 | Creation time; zero in all roots seen |
| 108 | 8 | Modification time |
| 116 | 4 | First sector |
| 120 | 8 | Size in bytes |

In version 3 only the low 32 bits of the size count; ignore the upper ones.

The entries inside a storage form a binary tree. The storage's child field
gives the top of the tree, and the sibling fields its branches. All of them,
in any order, are the children of the storage. DECISION: collect the children
by walking the tree with an explicit stack and a record of the entries visited;
do not search it by comparing names, because writers disagree about the sort
order. An entry reached twice, or a number outside the directory, ends that
branch and is reported.

### 3.4 Streams and the mini stream

- A stream of **4096 bytes or more** is a chain of the FAT that starts at its
  first sector.
- A **smaller** one is stored in 64-byte mini sectors. The **mini stream** is
  the chain that starts at the first sector of the **root** entry, with the size
  given there. Mini sector n begins at n times 64 in it. The **mini FAT**, a
  chain that starts at the sector given in the header, has the same form and
  special values as the FAT, for mini sectors.
- An empty stream has no sectors; ignore its first sector.

Only the size decides between the two. Cut the last sector to the size. A chain
with fewer bytes than the size is an error for that stream; longer chains are
normal.

## 4. Streams of the database

### 4.1 Encoded names

A name of at most 31 units would be too short for the installer, so it packs
two characters into one unit. The 64 characters that can be packed have these
values:

| Value | Characters |
|--:|---|
| 0-9 | `0` to `9` |
| 10-35 | `A` to `Z` |
| 36-61 | `a` to `z` |
| 62 | `.` |
| 63 | `_` |

Decode each unit of a stored name:

| Unit | Meaning |
|---|---|
| U+3800 to U+47FF | Two characters. Subtract 3800; the low 6 bits are the value of the **first** character, the next 6 bits that of the second |
| U+4800 to U+483F | One character: subtract 4800 |
| U+4840 | As the first unit: this stream is a table. Not part of the name |
| any other | Itself |

A unit for one character occurs at the end of a name or before a character
that cannot be packed. Names are case-sensitive.

DECISION: decode the names of all children of the root once and look streams up
in the decoded list, instead of encoding the wanted name. Table streams and
other streams are separate name spaces: a table `Icon` and a stream `Icon` are
different.

Examples (Observed, `18-pcamsm`):

| Units | Name |
|---|---|
| 4840 3F7F 4164 422F 4836 | table `_Tables` |
| 4840 3B3F 43F2 4438 45B1 | table `_Columns` |
| 4840 3F3F 4577 446C 3E6A 44B2 482F | table `_StringPool` |
| 4840 3F3F 4577 446C 3B6A 45E4 4824 | table `_StringData` |
| 4840 430F 422F | table `File` |
| 4840 448C 44F0 4472 4468 4837 | table `Component` |
| 4840 430D 4235 45E6 4572 483C | table `Directory` |
| 4216 42B5 3DA8 41F2 43F8 47A8 3A8C 430B 4231 4837 | stream `MergeModule.CABinet` |

First unit of `File`: 430F - 3800 = 0B0F; low six bits 0F = 15, `F`; next six
2C = 44, `i`.

### 4.2 Kinds of streams

| Name | Content |
|---|---|
| tables `_StringPool`, `_StringData` | All texts of the database, section 5 |
| tables `_Tables`, `_Columns` | Description of the tables, section 6 |
| other tables | Rows, section 6 |
| U+0005 + `SummaryInformation` | Title, author and similar, section 11 |
| U+0005 + `DocumentSummaryInformation`, `DigitalSignature`, `MsiDigitalSignatureEx` | Not needed (the last one: Reference) |
| *table*`.`*key* | Contents of an object column, section 6.4 |
| anything else | Usually a cabinet, section 7 |

The names with U+0005 are plain, not packed.

### 4.3 Storages inside the package

Children of type 1 are embedded transforms (class `82`), typically one for each
language, named by the decimal language number: the installer package of 1999 in
the corpus has 31, from `1025` to `3082`. An embedded complete package has class
`84` (Public; none seen).

DECISION: do not list or apply storages. Mention their number in a diagnostic
if the crate has a place for it. Never merge their streams with those of the
root.

### 4.4 Beta databases

Packages made with the first software development kits (1997 and 1998) have the
root class `80`, and their stream names are **plain**: `_StringPool`, `File`,
`Binary.New`. There is no marker for tables, so a stream is a table if its name
is one of the four system names or is listed in `_Tables`.

Everything else in this document applies unchanged, including the column order
and the binary form. Tables may have fewer columns or other widths than in
release versions, which section 6 covers because columns are found by name:
`Media` has no `Source` column in one specimen. Two specimens, both decoded in
full; neither contains a cabinet.

## 5. Texts

### 5.1 String pool

`_StringPool` is a list of 4-byte records. The first is a header:

| Bits | Meaning |
|---|---|
| 0 to 30 | Code page of all texts, 0 for "neutral" |
| 31 | If set, a text reference in a table takes **3** bytes, otherwise **2** |

The width of the references is taken from this bit only, never from the number
of texts. (3 bytes: Reference and Crafted; the bit is set above 65,535 texts.
The largest specimen has 31,864.)

Each further record describes one text. The first text has number 1. Number 0
stands for the null value, which is also the empty text. A record has two
16-bit fields:

| Offset | Size | Field |
|--:|--:|---|
| 0 | 2 | Length in **bytes** |
| 2 | 2 | Number of uses; not needed |

- Length and uses both 0: an unused number. It counts, and has no bytes.
- **Length 0 with uses not 0**: a text of 64 KiB or more. The **next** record
  belongs to it as well and is one 32-bit length in bytes. Both records
  together are one text with **one** number.

`_StringData` has the bytes of all texts in order of their numbers, without
separators or terminators. The sum of the lengths equals the length of the
stream in all 38 specimens, which is the best test for a correct reader.

DECISION: if a text would go beyond the end of `_StringData`, it and all later
ones are empty and a problem is reported. Surplus bytes are ignored, as are 1 to
3 surplus bytes of the pool. A reference to a number that does not exist reads
as an empty text, with a problem reported.

Example of a long text (Observed, `32-ssdt`, pool offset 2376; its number is
595):

```text
0E 00 01 00   00 00 01 00   9C 3C 02 00   11 00 1B 00
```

A text of 14 bytes; one of 23C9C hexadecimal = 146,588 bytes, used once; then
one of 17 bytes. Taking the 32-bit length apart into a length and a number of
uses gives a wrong total.

### 5.2 Code pages

Found in packages: 0, 932, 1250, 1251, 1252, and 65001 (UTF-8; Crafted).
Possible as well are 874, 936, 949, 950, 1253 to 1258 and others.

- 0 should mean ASCII only. Three specimens nevertheless have bytes above 7F,
  which make sense as Windows-1252. DECISION: read them so.
- For the others use the published Microsoft mapping tables. DECISION: at least
  0, 1252 and 65001 must be supported. For a code page without support use the
  crate's usual fallback for unknown names and report the code page number once.
  Table, column and key names are ASCII, so files can still be found.
- The code page also applies to `_Tables` and `_Columns`.
- **Trap:** in code pages 932, 936, 949 and 950 the second byte of a character
  can be 5C (`\`) or 7C (`|`). Decode first, then split names (section 8). If
  the page is not supported, a byte 81 to FE (932: 81 to 9F and E0 to FC) and
  the byte after it must be kept together when splitting.

Embedded zero bytes and invalid sequences occur in long texts such as licences.
They matter only in names; section 10 deals with them.

## 6. Tables

### 6.1 Storage by columns

A table stream has no header. All values of the first column come first, for all
rows, then all values of the second column, and so on. With R rows and the
column widths W1, W2, ..., the value of row r (from 0) in column c begins at

R times (the sum of the widths before c), plus r times Wc.

The number of rows is the stream length divided by the sum of all widths. A
remainder means that the widths are wrong or the file is damaged: DECISION:
treat this table as unreadable. No remainder occurs in any table of the corpus.

A table without rows has **no stream**. That is normal and not an error. The
order of rows has no meaning; it follows text numbers.

### 6.2 `_Tables` and `_Columns`

These two describe the others and have fixed columns:

| Table | Columns, in order |
|---|---|
| `_Tables` | `Name`: text reference |
| `_Columns` | `Table`: text reference; `Number`: 2-byte integer; `Name`: text reference; `Type`: 2-byte integer |

One row of `_Columns` is 8 bytes with 2-byte references, 10 with 3-byte ones.
A table's columns are the rows with its name in `Table`, **sorted by
`Number`**, which counts from 1 without gaps. DECISION: a gap, a repeated
number, or a table with more than 255 columns makes that table unreadable; the
others stay usable.

`_Tables` is needed only as a list of names. The two system tables, the string
pool and `_Streams` are not listed in it.

### 6.3 Column types

The `Type` word, **after** the integer offset of section 6.4 has been removed:

| Bits (hexadecimal) | Meaning |
|---|---|
| 00FF | Size: characters for a text (0 or FF: unlimited), bytes for an integer |
| 0100 | Always set |
| 0200 | Can be localised |
| 0400 | Set for texts and 2-byte integers, clear for objects and 4-byte integers |
| 0800 | Text or object, otherwise integer |
| 1000 | Can be null |
| 2000 | Part of the primary key |

What a reader needs is the kind and the width in the stream:

| Kind | Test | Width |
|---|---|--:|
| Text | 0800 set, 0400 set | 2 or 3, section 5.1 |
| Object | 0800 set, 0400 clear | 2 |
| Integer | 0800 clear, size 4 | 4 |
| Integer | 0800 clear, any other size | 2 |

Sizes 0 and 1 are rare and take 2 bytes. Object columns stay at 2 bytes with
3-byte references. (Reference)

Example types from a `File` table: 2D48 text key, 0D48 text, 0FFF localisable
text, 0104 4-byte integer, 1502 2-byte integer that can be null.

Widths of the same column **differ between packages**: `Sequence` and
`LastSequence` have 2 bytes in most and 4 in some, and authors add columns of
their own. Always use `_Columns`, and find columns by their names. A needed
column that is missing makes the table unusable for that purpose; a missing
optional one reads as null.

### 6.4 Values

| Kind | Stored | Value |
|---|---|---|
| Text | Number of the text | 0 is null, equal to the empty text |
| 2-byte integer | value + 8000 hexadecimal | 0 is null |
| 4-byte integer | value + 80000000 hexadecimal | 0 is null |
| Object | 0 or 1 | 1: the contents are in a separate stream |

So the stored word `01 80` is 1, `00 80` is 0, and `00 00` is null. The offset
also applies to `Number` and `Type` in `_Columns`.

The stream with the contents of an object is named after the table and the
primary key of the row, joined by dots: `Binary.New`, `Icon.spy.ico`. Several
key columns are joined the same way. (Several: Public)

## 7. Where the files are

### 7.1 Tables used

Only these columns are needed. Names are case-sensitive.

| Table | Column | Use |
|---|---|---|
| `File` | `File` | Key; the name of the member in the cabinet |
| | `Component_` | Key into `Component` |
| | `FileName` | Real name, section 8.1 |
| | `FileSize` | Uncompressed size in bytes |
| | `Attributes` | Bits below; often null |
| | `Sequence` | Position, which decides the cabinet |
| `Component` | `Component` | Key |
| | `Directory_` | Key into `Directory` |
| `Directory` | `Directory` | Key |
| | `Directory_Parent` | Key of the parent, section 8.2 |
| | `DefaultDir` | Name, section 8.2 |
| `Media` | `DiskId` | Key |
| | `LastSequence` | Highest `Sequence` in this cabinet |
| | `Cabinet` | Where the cabinet is |
| `MsiFileHash` | `File_`, `HashPart1` to `HashPart4` | Checksum, section 7.6; optional |

`File.Attributes` (Public): 1 read-only, 2 hidden, 4 system, 200 vital, 400
checksum, 1000 added by a patch, 2000 stored outside a cabinet, 4000 stored in
a cabinet (hexadecimal). DECISION: do not use 2000 and 4000 to find a file:
often neither is set, and then the default is in the summary information.
`Media.Cabinet` is sufficient.

### 7.2 Which cabinet

**Packages** have a `Media` table. Sort its rows by `LastSequence`. A row covers
the files whose `Sequence` is greater than the `LastSequence` of the row before
(0 for the first) and at most its own. (Public; no exception in the 19 packages with
cabinets.)
A null `LastSequence` counts as 0.

`Media.Cabinet` has three forms:

| Value | Meaning |
|---|---|
| null | The files are not in a cabinet, section 7.4 |
| `#` + name | The stream with that name, compared with regard to case |
| other | A file in the directory of the package, compared **without** regard to case |

**Merge modules** (`.msm`) have no `Media` table. All files are in the stream
`MergeModule.CABinet`, spelled exactly so. DECISION: use this rule whenever there
is no `Media` table in `_Columns` and the stream exists.

Do not rely on extensions: streams of cabinets can be called
`_14239_Microsoft_VC80_ATL_x86.msm` or `_EDBC8C93740BA024A2C54A00934AC86E`, and
still be plain cabinets.

One package can use many cabinets, both kinds mixed: `37-vssetup` has 12 in
streams, 105 as files, and one row without a cabinet.

### 7.3 Reading a cabinet

The stream or file is a complete Microsoft cabinet with any method (stored,
MSZIP, Quantum, LZX; all four occur in the corpus); see
[`../cab/README.md`](../cab/README.md). Nothing in it
differs from the standard. Its member names are the keys of the `File` table.

- Match keys **with** regard to case. `16-msiradio` has the two different keys
  `ForMpcLcd.dll` and `ForMpclcd.dll` in one cabinet. DECISION: only if there is
  no exact match and exactly one key matches without regard to case, take that.
- The keys in a merge module end with a dot and the module's GUID, written with
  underscores; they are complete keys and need no treatment.
- The order of the members does not matter for the reader.
- DECISION: match a member against the whole `File` table, not only against the
  range of its `Media` row. If a key was already delivered from an earlier
  cabinet, the later one is delivered too and a problem is reported.
- DECISION: a member without a row in `File` is delivered under the directory
  `_Package/Cabinet/` with its own name, and a problem is reported. None seen.
- A row in `File` whose range has a readable cabinet but no such member is
  reported as missing.

**Cabinets that continue.** A file can continue from one cabinet into the next.
(Public; none seen) The cabinet then names its successor. DECISION: resolve that
name first among the streams of the package (exact name), then as a file in the
same directory; and, when neither exists, take the cabinet of the next `Media`
row. A cabinet reached this way is read once, as part of its set.

### 7.4 Files outside of cabinets

In a row without a cabinet the files lie uncompressed on the installation
medium, in a directory tree that follows the source names of section 8.2, with
long or short names. Installation points created with an "administrative
installation" are of this kind, and many packages for CDs. 10 of 38 specimens
have such rows, and 9 of them nothing else.

DECISION: the reader does not collect them. They are ordinary files that remain
visible beside the package. Report once how many files of the package are stored
outside it; it is not damage.

### 7.5 External cabinets

If a cabinet file is missing, report its name, once for each cabinet, and go on
with the others: installers are often found without their companions. DECISION:
this makes the listing incomplete but the package still opens.

Cabinet files that are found belong to the package, in the way continuation
volumes do. Only names without `\`, `/` and `:` are looked up; anything else is
reported as missing.

### 7.6 Checks

- The size of the unpacked member should equal `FileSize`. It did for all
  2,727 unpacked files. DECISION: a difference is reported, and the member is
  delivered as unpacked.
- `MsiFileHash` has the **MD5** of files without a version resource: its four
  parts, each written as a 32-bit little-endian integer, are the 16 bytes of the
  digest in order. (Public; the two files that could be checked agree.)
  DECISION: check it when the row exists, with the MD5 the crate already has for
  InstallShield cabinets, and report a difference like one in the size.
- The cabinet has its own checksums.
- There is no checksum of the database itself. An Authenticode signature is in
  the stream U+0005 `DigitalSignature`; ignore it.

## 8. Names and paths

A path is the path of the component's directory, plus the file name.

### 8.1 File names

`FileName` is either one name or `short|long`: an 8.3 name, a bar, and the long
name. Use the part after the bar if there is one. If the long part is empty, use
the short one.

### 8.2 Directories

`DefaultDir` is `target` or `target:source`. Each of the two parts is a name in
the form of section 8.1, or `.`:

| `DefaultDir` | Name when installed |
|---|---|
| `System` | `System` |
| `PFiles\|Program Files` | `Program Files` |
| `.` | none: the same directory as the parent |
| `.:PROGRA~1\|program files` | none |
| `LIBREO~1\|LibreOffice 3.4:.` | `LibreOffice 3.4` |
| `5ooagtnh\|x86_policy:mi3i-_yb\|dlpCRTx86` | `x86_policy` |

Split at the first `:` **before** looking for the bar. The source part describes
the layout on the medium and is not used. (Reference decoder msiextract does not
split at the colon; section 12.)

**Path of a directory key.** (Public in substance; the names and fallbacks are
DECISIONs.) In this order:

1. **System folders.** Take the key up to its first `.`; this removes the suffix
   that merge modules add, as in
   `SystemFolder.21022.08.policy_9_0_Microsoft_VC90...`. If the result is in the
   table below, the path is the one given there, whatever the row says or
   whether there is a row at all. The installer replaces these keys with the
   real folders of the computer, so `DefaultDir` is meaningless for them:
   authors write `.`, `PFiles`, `USER'S~1|User's Programs Menu`, or a
   localised text.
2. If there is no row for the key, the path is the key itself, as one directory,
   and a problem is reported.
3. If the parent is null or the key itself, the row is the root of the tree
   (`TARGETDIR` with the name `SourceDir`). Its path is empty, whatever its name.
   There can be several roots: five in `05-daemon`.
4. Otherwise it is the path of the parent, followed by the target name unless
   that is `.` or empty. If the parent is neither a system folder nor a row,
   treat it as an empty path.

Keys are case-sensitive. A chain of parents that returns to a key already
visited, or has more than 64 steps, ends there with an empty path and a reported
problem.

If a file has no row in `Component`, put it in the top directory and report it.

| Key | Path |
|---|---|
| `ProgramFilesFolder` | `Program Files` |
| `CommonFilesFolder` | `Program Files/Common Files` |
| `ProgramFiles64Folder` | `Program Files 64` |
| `CommonFiles64Folder` | `Program Files 64/Common Files` |
| `WindowsFolder` | `Windows` |
| `SystemFolder` | `Windows/System32` |
| `System16Folder` | `Windows/System` |
| `System64Folder` | `Windows/System64` |
| `FontsFolder` | `Windows/Fonts` |
| `TempFolder` | `Temp` |
| `WindowsVolume` | empty |
| `AppDataFolder` | `Application Data` |
| `LocalAppDataFolder` | `Local Application Data` |
| `CommonAppDataFolder` | `Common Application Data` |
| `PersonalFolder` | `Personal` |
| `MyPicturesFolder` | `My Pictures` |
| `FavoritesFolder` | `Favorites` |
| `DesktopFolder` | `Desktop` |
| `StartMenuFolder` | `Start Menu` |
| `ProgramMenuFolder` | `Start Menu/Programs` |
| `StartupFolder` | `Start Menu/Programs/Startup` |
| `AdminToolsFolder` | `Start Menu/Programs/Administrative Tools` |
| `SendToFolder` | `SendTo` |
| `RecentFolder` | `Recent` |
| `NetHoodFolder` | `NetHood` |
| `PrintHoodFolder` | `PrintHood` |
| `TemplateFolder` | `Templates` |

(DECISION: fixed English names. The names with "64" keep the two sets of folders
of a 64-bit computer apart.)

Installers often set `TARGETDIR` or `INSTALLDIR` at run time with custom actions
or let the user choose. That is not evaluated; such files appear at the top or
under the names in the table.

### 8.3 Equal paths

Several files with the same path are common: the same file for different versions
of Windows, or alternatives chosen by a component's condition. `16-msiradio` has
14 such pairs, all with different contents. DECISION: deliver all of them with
the same path, in the order of section 9. Do not drop, merge or rename.

### 8.4 Time and attributes

The database has no times. Use the DOS date and time of the cabinet member. No
time for the streams of section 9.

## 9. What the reader lists

DECISION for the whole section.

1. The installed files, cabinet by cabinet in the order of section 7.2, and in
   the order of the members inside each cabinet.
2. The other streams of the root, under the directory `_Package`: dialog
   bitmaps, icons, programs used during installation, and whole setup programs in
   `ISSetupFile`. For packages without a cabinet they are the only contents.

A stream is listed under 2 unless it is a table or system stream, begins with
U+0005, or is a cabinet named by a `Media` row or by section 7.2. Its path is
`_Package/` followed by

- *table*`/`*rest*, when the text before the first `.` in the name is a table
  with an object column and the rest is not empty: `Binary.New` becomes
  `_Package/Binary/New` and `Icon.spy.ico` becomes `_Package/Icon/spy.ico`;
- otherwise the whole decoded name.

In a beta database, where cabinets and tables are not marked, streams of the
names in `_Tables` and the four system names are tables.

If the `File`, `Component` or `Directory` table cannot be read, unpack the
cabinets nevertheless, with the keys as names, under `_Package/Cabinet/`, and
report it.

If a cabinet stream cannot be opened as a cabinet, report that and list the
stream under `_Package/` with its name.

**Encryption.** The format has none. Packages can only contain files that are
encrypted on their own.

## 10. Damaged and hostile input

1. All sector numbers, chain lengths, directory references, text numbers and row
   positions are checked against the real sizes. All arithmetic is checked for
   overflow. Loops are cut as described in 3.2, 3.3 and 8.2.
2. The sizes and counts in the header are not trusted for allocations. A stream
   cannot be larger than the number of sectors in the file times the sector
   size.
3. Different entries may point to the same sectors, which lets a small file
   describe a large output. The bytes of all streams delivered count towards the
   output limit of the reader, like unpacked bytes.
4. Errors in the FAT, the directory, the string pool or `_Columns` make the
   package unreadable. Errors in a single stream, table or cabinet affect only
   that part (section 7.5 and 9).
5. Paths: convert `\` and `/` inside a name to separators, then neutralise empty
   parts, `.`, `..`, drive letters, leading separators and control characters
   with the crate's usual function. An empty file name becomes `_`.
6. Look up files, components and directories with a map. The corpus has 5,859
   files in one package; comparing every member with every row is too slow.
   Computing the path of each directory once is enough.
7. A truncated download typically keeps the header and loses the directory or
   the end of the cabinet. If the directory is present, everything before the
   break can be read.
8. Never run anything from a package; custom actions are data.

## 11. Summary information (informative)

The stream U+0005 `SummaryInformation` is a property set in the published
[MS-OLEPS] format. The reader does not need it. Property 1 is the code page of
this stream only, which can differ from that of the database. Property 7 is
`platform;languages`, for example `x64;1033`. Property 14 is the lowest
installer version times 100. Property 15 has flags: 1 short names on the medium,
2 files compressed by default, 4 administrative installation. Property 18 names
the authoring program.

## 12. Observed implementation gaps

Not to be imitated:

- msiextract splits `DefaultDir` at the first bar without regard to the colon.
  It turns `.:PROGRA~1|program files` into `program files`, although the target
  is `.`, and `AKEDEM~1|Name:src` into a directory called `Name:src`.
- msiextract writes files with equal paths over each other, and cannot read
  merge modules, because it requires a `Media` table.
- libmsi, when writing, puts the upper half of a long text's size into the first
  of the two records, but reads it from the second as section 5.1 describes. The
  second is right.
- libmsi rejects beta databases because of their class identifier.
- 7-Zip 26 does not open two of the genuine specimens (`03-instmsi21` and
  `09-visio-dvs`); libgsf does.

## 13. Corpus and verification

38 packages of 1997 to 2014 from discmaster.textfiles.com, four of them merge
modules, plus one patch as a counterexample. Made with InstallShield, Wise,
Visual Studio, WiX, InstallAware, Orca and tools of Microsoft and others. Names
such as `18-pcamsm` in this document are specimen directories. The list with
sources is kept outside the repository.

| What | Result |
|---|---|
| Length of `_StringData` equal to the sum of the lengths | 38 of 38 |
| Table streams with a whole number of rows | all tables of 38 |
| Streams compared with 7-Zip | 1,800 of 1,800 in the 36 files it opens |
| Files unpacked from cabinets | 2,727 from 23 packages, all with the size in `FileSize` |
| The same compared with msiextract by name and SHA-256 | 2,694 of 2,694; the other 33 it cannot deliver (section 12), or its cabinet library lacks Quantum compression |
| MD5 from `MsiFileHash` | 2 of 2 |
| Files beside an uncompressed package (`03-instmsi21`) | 10 of 10 with the size in `FileSize` |

The unpacking itself was done with cabextract. The paths of section 8.2 were
checked against the tables, not against a real installation.

Crafted with msibuild and decoded: 3-byte references with 92,167 texts,
code page 65001 with names outside the Basic Latin range, two cabinets in
streams.

### Not verified

- 3-byte references and UTF-8 in a genuine package.
- Cabinets that continue in the next one.
- Object columns together with 3-byte references; objects with several keys.
- Embedded complete packages.
- Beta databases with cabinets: whether their cabinet names use `#`.
- Code pages other than those in section 5.2; none of the genuine file paths has
  a character outside ASCII.
- Patches and transforms, which are out of scope.

## 14. Worked example

`F7255_pcAWinNT4SysHooks.MSM`, a merge module of 2001 with 72,192 bytes
(`18-pcamsm`).

**Header:** `D0 CF 11 E0 ...`, at 24 `3E 00 03 00 FE FF 09 00 06 00`: version 3,
512-byte sectors. Two FAT sectors, 0 and 127. The directory starts at sector 1,
file offset 1024. The mini FAT starts at sector 50.

**Root entry**, file offset 1024, second half:

```text
16 00 05 00 FF FF FF FF FF FF FF FF 08 00 00 00
84 10 0C 00 00 00 00 00 C0 00 00 00 00 00 00 46
00 00 00 00 00 00 00 00 00 00 00 00 40 20 13 AB
02 A9 C0 01 33 00 00 00 00 1F 00 00 00 00 00 00
```

Name length 22, type 5, child 8, the class of a package. The mini stream starts
at sector 51 and has 7,936 bytes.

**String pool**, 2,944 bytes, begins

```text
E4 04 00 00  04 00 0A 00  05 00 04 00  0D 00 05 00  04 00 06 00  CA 00 01 00
```

Code page 1252, 2-byte references. Text 1 has 4 bytes, `Name`; text 2 has 5,
`Table`; text 3 has 13, `InstallShield`; text 4 has 4, `Type`; text 5 has 202.
`_StringData` has 28,262 bytes and begins `NameTableInstallShieldTypeText;`.

**`_Tables`**, 22 bytes, 11 tables:

```text
03 00 13 00 5A 00 6C 00 8F 00 02 01 A5 01 06 02 28 02 2A 02 37 02
```

Text 3 is `InstallShield`, 5A = 90 is `File`, 6C = 108 `Component`, 8F = 143
`Directory`.

**`_Columns`**, 424 bytes: 53 rows of 8 bytes. Rows 12 to 19 have 5A 00 in the
first column and describe `File`:

| Number | Name | Stored type | Type | Width |
|--:|---|---|---|--:|
| 1 | `File` | AD48 | 2D48 | 2 |
| 2 | `Component_` | 8D48 | 0D48 | 2 |
| 3 | `FileName` | 8FFF | 0FFF | 2 |
| 4 | `FileSize` | 8104 | 0104 | 4 |
| 5 | `Version` | 9D48 | 1D48 | 2 |
| 6 | `Language` | 9D14 | 1D14 | 2 |
| 7 | `Attributes` | 9502 | 1502 | 2 |
| 8 | `Sequence` | 8502 | 0502 | 2 |

**`File`**, 36 bytes, so 36 / 18 = 2 rows:

```text
79 02 7D 02  71 02 72 02  82 02 83 02  B0 29 00 80 60 77 00 80
81 02 81 02  80 02 80 02  00 80 00 80  01 80 02 80
```

| Column | Row 0 | Row 1 |
|---|---|---|
| `File` | 0279: `F218_awvideo.dll.`*G* | 027D: `F252_AW_HOST.sys.`*G* |
| `Component_` | 0271: `WinNT4Sys.`*G* | 0272: `WinNT4SysDrv.`*G* |
| `FileName` | 0282: `awvideo.dll` | 0283: `AW_HOST.sys` |
| `FileSize` | 800029B0: 10,672 | 80007760: 30,560 |
| `Attributes` | 0 | 0 |
| `Sequence` | 1 | 2 |

*G* is `BEEE9242_903B_4074_BBFD_9610742D6057`.

**Directories:** component `WinNT4Sys.`*G* is in `SystemFolder`, a system folder.
`WinNT4SysDrv.`*G* is in `Dir26.`*G*, whose row has the parent `SystemFolder` and
the name `Drivers`.

**Cabinet:** there is no `Media` table. The stream `MergeModule.CABinet` has
19,178 bytes, starts with `MSCF`, and has two members with the keys above.

**Result:**

| Path | Size | SHA-256 |
|---|--:|---|
| `Windows/System32/awvideo.dll` | 10,672 | `15139a00de4f66571811e305d6bc57cc1d8a66e72755696d58c2ba7985a795a7` |
| `Windows/System32/Drivers/AW_HOST.sys` | 30,560 | `eb21190f90e38a8d7da2bbaa5869e583f6e588d7e92cd7f65602dfe4188ca0e7` |

There are no other streams to list.

### 14.1 Three-byte references

From the crafted package. Pool header `E9 FD 00 80`: code page 65001, bit 31
set. Its `Directory` table has three text columns and 27 bytes, so 3 rows of 9:

```text
87 38 01 89 38 01 8B 38 01   00 00 00 87 38 01 89 38 01   88 38 01 8A 38 01 8C 38 01
```

| `Directory` | `Directory_Parent` | `DefaultDir` | Path |
|---|---|---|---|
| 13887: `TARGETDIR` | null | 13888: `SourceDir` | empty |
| 13889: `ProgramFilesFolder` | 13887 | 1388A: `PFiles` | `Program Files` |
| 1388B: `D1` | 13889 | 1388C: `AKEDEM~1\|Ökedémia 日本:src` | `Program Files/Ökedémia 日本` |

Its `Media` table has two rows of 18 bytes; `LastSequence` is a 4-byte integer:

```text
01 80 02 80   01 00 00 80 02 00 00 80   00 00 00 00 00 00
A6 38 01 A7 38 01   00 00 00 00 00 00   00 00 00 00 00 00
```

Disks 1 and 2, last sequences 1 and 2, no prompt, cabinets `#one.cab` and
`#two.cab`, no label and no source.

## 15. Clean-room feedback

Notes of the implementer, from black-box tests. The document was sufficient:
all 3,226 expected members of the corpus came out with the right path, size and
SHA-256, and the files of cabinets in the order of section 9.

- **Section 7.4, files outside of cabinets.** The reader goes further than the
  decision there. A file whose row has no cabinet is taken from the directory of
  the package if a file with its long or short name is there and has the size in
  `FileSize`, and the MD5 sum where there is one. The source directory is not
  looked at, which is why the name alone does not count. `03-instmsi21` is such a
  package; its 10 files are found and listed by their installed paths. At most
  64 MiB are read this way for one package, since these files have to be held in
  memory. All others are counted and reported as before.
- **Section 7.3, continued cabinets.** Checked with two crafted packages, which
  hold a set of two cabinets in streams. In one, the streams have the names
  stored in the cabinets. In the other they have different names, so that the
  second is only found through the next `Media` row. Both rules work. msiextract
  0.106 refuses both packages.
- **Section 4.3, storages.** Embedded transforms are not reported. They hold
  changes to tables and no files, and many sound packages have them. Embedded
  packages are counted in the diagnostic.
- **Section 7.5, missing cabinets.** Up to eight names are given, then the
  number of others: `37-vssetup` lacks 105. The number of files in them is
  reported too.
- **Section 5.2, code pages.** The pages 874, 1250, 1251 and 1253 to 1258 are
  supported as well. Pages with characters of two bytes are not.
- **Section 7.2, sequence numbers.** A file whose number is above every
  `LastSequence` is looked for in all cabinets, then counted as stored outside.
- **Section 10, shared sectors.** Tables are read once. All streams together may
  have four times the size of the package (at least 16 MiB). Cabinets are
  limited in number (256, plus one for each 16 KiB of input), because even a
  tiny one can take 16 MiB of work.
