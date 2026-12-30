# Apple Installer tomes

How to read the archives used by Apple's Installer 4 on the classic Mac OS
(System 7.5 to Mac OS 9.1, and Apple and third-party software installers
of 1993 to about 2001). The files are usually called `Tome`,
`Installation Tome`, `something.cmp` or `something Archive`. Apple's own
name for the format is **InstaCompOne archive**; "tome" is the name users
know.

The catalog layout is in sections 3 to 7, the compression method in
section 8, worked examples and test vectors in sections 12 and 13.

Contents: 1 provenance; 2 overview; 3 detection; 4 archive header;
5 file archives; 6 resource archives; 7 checksum; 8 fork data;
9 sets, split files and scripts; 10 output; 11 damaged input and safety;
12 worked examples; 13 test vectors; 14 gaps in the reference
implementations; 15 open questions; 16 clean-room feedback.

## 1. Provenance and evidence

Clean-room prose specification: the author could read reference
implementations, the implementer reads only this document. No program
code and no pseudo-code.

| Label | Meaning |
|---|---|
| **Observed** | Seen in real files; counts below |
| **Derived** | Worked out by us from real files and proved by checksums; not in any source, or wrong in all of them |
| **Apple** | Stated in Apple's "InstaCompOne 1.0 Guide" (September 1994, Installer SDK) |
| **DECISION** | A choice made by this specification |

Unmarked statements about layouts are Observed.

Sources: Apple's "InstaCompOne 1.0 Guide" and the example scripts of the
Installer SDK 4.0.3 (1994) and 1.2.4 (2000), documentation only; Deark's
`tome` module and its InstaCompOne decoder (J. Summers); the
`macOSInstallTome` description of dexvert's vibeExtract; `instacomp.py`
of macresources (M. Poliakovski, E. Nunn); fileformats.archiveteam.org.

Evidence: 411 archives in 37 downloaded files (two of them are second copies
of others), created between 1993 and 2001, with 3145 non-empty forks and
resources. Every one of them decodes to
exactly its stated size, uses exactly its stated stored length and
matches its stored checksum; all 411 catalog checksums match. Files from
Apple's SDK for which the uncompressed original is on the same disc were
compared with the original (section 13.3).

## 2. Overview

An archive is one contiguous block of bytes: a 36-byte header, a catalog
of 128-byte records, then the data of the members. There are two kinds:

| Kind | Holds | Where it is stored |
|--:|---|---|
| 1, **file archive** | Mac files: name, Finder information, data fork, resource fork | the data fork of a file |
| 2, **resource archive** | single Mac resources, usually fonts or code | the data of **one resource**, normally of type `part`, in the resource fork of a file |

One Mac file can hold a file archive in its data fork and, at the same
time, any number of independent resource archives in its resource fork
(Observed: one file has 65 of them, another 78 and nothing in the data
fork).

| Mac file | Type | Creator |
|---|---|---|
| Mostly file archives, but some with only resource archives | `idcp` | `kakc` |
| Mostly resource archives, but some also with a file archive | `ircp` | `kakc` |

The type is therefore no evidence of the kind, and the two codes are only
a hint: an `idcp` file with an empty data fork, or with data that is not
an archive, is an ordinary file.

All integers are **big-endian** and unsigned unless stated otherwise. All
offsets inside an archive count from the first byte of that archive (the
`6B` of the signature), for a resource archive as well.

Only one format version is known. There is no encryption, no password, no
archive comment and no folder structure in the format.

## 3. Detection

The input is a data fork, or the data of one resource. MacBinary,
AppleDouble, BinHex or a disk image around it are handled before by their
own readers.

Accept the input as an archive only if **all** of these hold (DECISION;
each was true for all 411 archives):

1. The first 16 bytes are exactly
   `6B 63 00 01 00 00 00 10 00 00 07 FA 00 00 80 00`.
2. The kind at offset 16 is 1 or 2.
3. The catalog offset at offset 22 is 36.
4. The number of records N at offset 26 is at least 1, and
   36 + 128 × N is not larger than the input.
5. The 32-bit value at offset 32 is 0.
6. The first record is plausible: its first 16-bit value has bit 0 set;
   its name length is at most 31 (kind 1) or 63 (kind 2).

Do not require the catalog checksum for detection: a damaged tome is
still a tome (section 11). With 16 constant bytes no false positive is to
be expected.

If bytes 0 to 1 are `6B 63` and the version at offset 2 is not 1, it is
not recognised (DECISION; no such file is known, but Apple's decoder has
an error code for newer versions).

An archive with no records (N = 0) could be made by removing all members
with Apple's tool. None was seen. DECISION: not recognised.

Negative cases seen among the specimens: a MacBinary file with type
`idcp` and empty data fork; a file of type `splt`, creator `heyu`, which
is a piece of an uncompressed split file (section 9.2) without any
signature.

## 4. Archive header, 36 bytes

| Offset | Size | Field |
|--:|--:|---|
| 0 | 2 | Signature `6B 63` (`kc`) |
| 2 | 2 | Format version, 1 |
| 4 | 4 | 16 |
| 8 | 4 | 2042. Equals the longest copy found in any specimen (section 8.4) |
| 12 | 4 | 32768. Equals the largest distance (section 8.5) |
| 16 | 2 | Kind: 1 or 2 |
| 18 | 4 | Catalog checksum, section 7.2 |
| 22 | 4 | Offset of the catalog, 36 |
| 26 | 2 | Number of records, N |
| 28 | 4 | Highest member number given out so far |
| 32 | 4 | 0 |

The reading of the values at 8 and 12 is an interpretation; the reader
needs them only as constants. The value at offset 28 is **not** a count:
it equals the largest member number in the catalog in all archives, and
an archive with one member can have 31 there.

The catalog follows directly: N records of 128 bytes. The member data
follows the catalog.

### 4.1 Member numbers and order

Each member has a number, unique in the archive. A freshly made archive
counts 1, 2, 3, ... in catalog order, but a member that is replaced or
renewed gets a new number, so numbers can have gaps, can start above 1,
and can be out of order (Observed; one Mac OS 7.5.3 tome has 98, 307,
100, and one resource archive has 20 followed by 13). **Do not check them
for order.** They are needed for nothing. Report the members in catalog
order.

The data of the members is normally in the same order as the catalog,
data fork before resource fork, without gaps, and ends at the end of the
archive. Neither the order nor the absence of gaps is guaranteed
(Observed: one archive has 99 unused bytes, old data of a replaced
member, and its two members in the opposite order). Always use the
offsets.

## 5. File archives (kind 1)

### 5.1 Record, 128 bytes

| Offset | Size | Field |
|--:|--:|---|
| 0 | 2 | Record flags: 1 or 5, section 5.2 |
| 2 | 4 | Member number |
| 6 | 1 | Length of the name, 1 to 31 |
| 7 | 31 | Name; bytes after the name are undefined |
| 38 | 4 | File type |
| 42 | 4 | Creator |
| 46 | 4 | Creation time |
| 50 | 4 | Modification time |
| 54 | 4 | Version number of the file, section 5.4 |
| 58 | 2 | Finder flags |
| 60 | 4 | Data fork: size |
| 64 | 4 | Data fork: offset of the stored data |
| 68 | 4 | Data fork: stored size |
| 72 | 4 | Data fork: checksum of the uncompressed fork |
| 76 | 4 | Resource fork: size |
| 80 | 4 | Resource fork: offset of the stored data |
| 84 | 4 | Resource fork: stored size |
| 88 | 4 | Resource fork: checksum of the uncompressed fork |
| 92 | 2 | Region code, only valid with flag 4 |
| 94 | 2 | Localisation revision, only valid with flag 4 |
| 96 | 32 | Unused |

An empty fork has 0 in all four of its fields. Such a fork has no data
and no checksum to test (a checksum of 0, not the value of an empty
input). DECISION: a fork with size 0 is empty, whatever the other three
fields are.

A file with both forks empty was not seen; it is a valid empty file.

### 5.2 Record flags

| Bit | Meaning |
|--:|---|
| 0 (value 1) | Always set |
| 2 (value 4) | Written by a newer version of Apple's tool: unused bytes are zero, and the fields at 92 and 94 are valid. (Derived) |

Archives of 1993 to about 1999 have the value 1, those of 1999 and later
mostly 5. All records of one archive had the same value. With the value 1
everything called unused or undefined above, **including offsets 92 to
95**, holds leftovers of the packer's memory, often pieces of program
code. Never interpret or report these bytes.

DECISION: ignore other flag bits if bit 0 is set. If bit 0 is not set,
report the record as damaged and skip it.

### 5.3 Names and character sets

The name is a plain file name without a path; tomes do not store folders.
The target folder is known only to the installer script (section 9.4).

The bytes are in the Mac character set of the localised system the
installer was made for: Mac Roman for Western languages, otherwise
MacJapanese (a Shift-JIS variant), Mac Central European, Mac Cyrillic,
Mac Traditional and Simplified Chinese, Korean, and so on. Nothing in the
archive names the character set. With flag 4 the region code is a strong
hint (14 = Japan), but English files in a Japanese tome have region 0.

DECISION: decode as Mac Roman, as the crate does for its other classic
Mac formats. A reader that has a MacJapanese decoder may use it for
records with flag 4 and region code 14.

Names contain characters that are special on other systems. Observed:
`/` (common, for example `LaserWriter 300/LS`), a carriage return (the
invisible icon file `Icon` + 0D), and leading spaces. `:` is not allowed
on the Mac. DECISION: turn names into path components exactly as for
files of an HFS volume. A leading or trailing space belongs to the name.

Two members with the same name were not seen. Apple's tool regards two
members as the same only if name, type **and** creator are equal, so
equal names are possible. DECISION: keep both and treat the names as the
crate treats equal names in other archives.

### 5.4 Other fields

**Times** are seconds since 1904-01-01 00:00:00 in local time without a
time zone, unsigned, like all HFS times. 0 means unknown.

**Finder flags** are the standard 16 bits of a file's Finder information
(for example 2000 has a bundle, 4000 invisible, 0400 custom icon). The
position in the window and the folder are not stored.

**Version number** (Derived: equal to the first four bytes of the file's
own `vers` resource number 1 in 1653 of 1654 files that have one; the
exception has 0). Byte 54 is the major version and byte 55 the minor and
bug-fix versions as two digits, all in BCD; byte 56 is the stage (20
development, 40 alpha, 60 beta, 80 final); byte 57 the pre-release
number. All zero if the file has no such resource. Example: `07 53 80 00`
is 7.5.3. Informative only.

**Region code** (Derived: equal to the region in `vers` 1 in all 607
files with flag 4 that have one): 0 United States, 1 France, 2 Britain, 3
Germany, 4 Italy, 14 Japan and so on. **Localisation revision**: the
number in version texts such as `D2-1.1`, which gives 2; 0 if there is
none. Both are informative only.

## 6. Resource archives (kind 2)

### 6.1 Record, 128 bytes

| Offset | Size | Field |
|--:|--:|---|
| 0 | 2 | Record flags, 1 |
| 2 | 4 | Member number |
| 6 | 2 | Resource ID, **signed** |
| 8 | 4 | Resource type |
| 12 | 1 | Length of the resource name, 0 to 63 |
| 13 | 63 | Resource name; bytes after the name are undefined |
| 76 | 2 | Resource attributes, in the low byte |
| 78 | 4 | Size |
| 82 | 4 | Offset of the stored data |
| 86 | 4 | Stored size |
| 90 | 4 | Checksum of the uncompressed resource |
| 94 | 34 | Unused |

The attributes are those of a resource map entry (20 = purgeable, 10 =
locked, 04 = preload, and so on). The high byte is undefined (one
specimen has D4). The four data fields have the same meaning as those of
a fork.

Nearly all resource archives have one record (383 of 385); the others
have two and three. Apple's guide allows any number, except that a font
must be alone.

### 6.2 What the resources are

Type and ID in the record are those of the original resource. In fonts
they are often **not unique within one Mac file**: system installers
store Courier, Geneva, Helvetica and others all as `sfnt` 5466, each in
its own `part` resource, and only the number of the `part` resource and
the resource name tell them apart. This is a reason to keep the outer
resource in the path (section 10.2).

Resources of type `iFND` found next to them are ordinary `FOND` resources
stored under another type, unchanged. They are not archives. DECISION:
leave them alone.

The outer type is `part` in every specimen, but Apple's tool lets the
user choose any type. DECISION: detect by content (section 3), not by
type.

## 7. The checksum

### 7.1 Calculation

(Derived. No source gives it correctly.) One algorithm is used for
members and catalog. The state is a 32-bit value that starts as
`FF FF FF FF`. For each byte: rotate the state left by 8 bits, then
exclusive-or it with the byte **sign-extended** to 32 bits; a byte of 80
or more thus also inverts the upper 24 bits. The state after the last
byte is the checksum.

| Input | Checksum |
|---|---|
| `80` | 0000007F |
| `01 80 02` | 00017F02 |
| `81 82 83` | 007E7D7C |
| `01 02 03 04 05` | FDFCFBFB |
| ASCII `123456789` | FBFBF3C2 |

Steps for `01 80 02`: FFFFFFFF; after 01, FFFFFFFE; rotated FFFFFEFF,
exclusive-or FFFFFF80 gives 0000017F; rotated 00017F00, with 02 gives
00017F02.

The checksum is weak. A wrong order of blocks of four bytes, for example,
is not noticed.

### 7.2 Catalog checksum

(Derived.) The value at offset 18 of the header is the checksum of
128 × N **+ 36** bytes, starting at the catalog offset. It covers the
whole catalog and, additionally, **the first 36 bytes of member data**
after it. It does not cover the header. (The packer evidently meant
header and catalog and started at the wrong place.)

DECISION: if the archive ends before those 36 bytes are complete, do not
test the checksum. No such archive was seen; the smallest has 51 bytes
after the catalog.

### 7.3 Member checksum

The checksum at 72, 88 or 90 covers the uncompressed fork or resource,
all of it.

## 8. Fork data

### 8.1 Segments

The stored data of a fork is a sequence of **segments**. Each segment
covers the next 65536 bytes of the fork; the last one covers the rest.
Each begins at a byte boundary with a 4-byte marker:

| Marker | Segment contents |
|---|---|
| `01 xx xx xx` | Raw |
| `00 01 00 00` | Compressed, **general** variant |
| `00 00 00 00` | Compressed, **text** variant |

- The first byte alone tells raw from compressed. The other three bytes
  of a raw marker are undefined: `01 01 00 00`, `01 FF FF FF`,
  `01 73 73 65` and others occur.
- In a compressed marker the second byte gives the variant. DECISION: any
  other value of the first or second byte is an error; ignore the third
  and fourth byte.
- **Each segment has its own kind.** (Derived.) In archives with record
  flags 1 all segments of a fork had the same kind; with flags 5, one
  fork can mix raw, general and text segments in any order. Never decide
  for the whole fork, neither from the first marker nor from the sizes.

Frequency in the specimens: 2957 raw, 2924 general and 75 text segments.
These are the only methods.

The stored size of the fork is exactly the end of its last segment,
rounded up to a full byte. A fork of size n of which all segments are raw
therefore has the stored size n + 4 × (number of segments).

**Segment boundaries and overrun.** (Derived.) Boundaries are at the fork
positions 65536, 131072 and so on, always counted from the start of the
fork. A copy in a compressed segment **may run past the boundary**
(248 forks have at least one; the largest overrun seen is 2020 bytes). The segment ends as soon as
the position has reached or passed the boundary. The next segment then
starts at that later position and still ends at the next multiple of
65536, so it is shorter than 65536 bytes. This also holds for a raw
segment: it contains the bytes from the current position up to its
boundary or the end of the fork, for example 65534 bytes after an overrun
of 2. A literal run crossing a boundary was not seen; handle it the same
way (DECISION).

If an overrun passed the end of the fork, the fork would be damaged
(section 11); it never happens in intact data.

### 8.2 Raw segments

The bytes of the segment, unchanged. They become part of the history that
later compressed segments copy from.

### 8.3 Compressed segments: the bit stream

A Lempel-Ziv method with fixed codes. After the marker, bits are read from
each byte **starting with the most significant bit**. Multi-bit values
have their most significant bit first. After the last item of a segment
the rest of the current byte is skipped (normally zero bits); the next
marker follows.

The segment is a sequence of items. An item starts with a **length
code**, value c:

- c = 0 and the previous item was **not** an open literal run: a literal
  run follows (8.6).
- Otherwise it is a copy of c + 2 bytes; or of c + 3 bytes if the previous
  item **was** an open literal run. A distance follows (8.5). The shortest
  copy is therefore always 3 bytes.

A literal run is **open** if it has fewer than 63 bytes. After a run of 63
bytes another run may follow, so c = 0 again means a literal run. At the
start of every segment, also in the middle of a fork, the previous item
counts as "not an open literal run". (Derived: ignoring this breaks 140 of
696 larger forks.)

The two variants differ in three things: the length code, the limits for
choosing the distance class, and the bits per literal (8 or 7).

### 8.4 Length code

Count one-bits until a zero bit, but at most ten; the zero bit is
consumed, and there is none after ten ones. The number of ones selects a
line; the extra bits are added to the base.

| Ones | General: base, extra bits | Values | Text: base, extra bits | Values |
|--:|---|---|---|---|
| 0 | 0, 1 bit | 0-1 | 0, 2 bits | 0-3 |
| 1 | see below | 2-4 | 4, 2 bits | 4-7 |
| 2 | see below | 5-10 | 8, 2 bits | 8-11 |
| 3 | 11, 3 bits | 11-18 | 12, 3 bits | 12-19 |
| 4 | 19, 3 bits | 19-26 | 20, 4 bits | 20-35 |
| 5 | 27, 5 bits | 27-58 | 36, 5 bits | 36-67 |
| 6 | 59, 6 bits | 59-122 | 68, 6 bits | 68-131 |
| 7 | 123, 7 bits | 123-250 | 132, 7 bits | 132-259 |
| 8 | 251, 8 bits | 251-506 | 260, 8 bits | 260-515 |
| 9 | 507, 9 bits | 507-1018 | 516, 9 bits | 516-1027 |
| 10 | 1019, 10 bits | 1019-2042 | 1028, 10 bits | 1028-2051 |

Note line 4 of the general variant: three extra bits, not four.

General variant, one 1: the next bit 0 gives 2; the next bit 1 is followed
by one more bit, added to 3. The complete codes are `100` = 2, `1010` = 3,
`1011` = 4.

General variant, two 1s: the next bit 0 is followed by one bit, added to
5; the next bit 1 is followed by two bits, added to 7. The complete codes
are `11000` = 5, `11001` = 6, `110100` = 7, `110101` = 8, `110110` = 9,
`110111` = 10.

All lines were observed except line 10 of the text variant (not once in
73,766 length codes; line 9 once). It follows from the regular pattern
and from one reference.

### 8.5 Distance

The distance is counted from the current end of the output: 1 is the last
byte written. Its code depends on the **position** p, the number of bytes
of the fork written so far, before this copy (over all segments, raw ones
included). First p selects a class w from 0 to 11:

| Class w | General variant: p up to | Text variant: p up to |
|--:|--:|--:|
| 0 | 10 | 10 |
| 1 | 20 | 20 |
| 2 | 40 | 40 |
| 3 | 80 | 80 |
| 4 | 160 | 160 |
| 5 | 672 | 320 |
| 6 | 1000 | 832 |
| 7 | 2688 | 1280 |
| 8 | 5376 | 2560 |
| 9 | 10752 | 5120 |
| 10 | 21504 | 10240 |
| 11 | no limit | no limit |

Take the first line whose limit is not below p. The limits do not depend
on the size of the fork. (Derived: every general limit is proved exactly,
with copies decoded at the limit and one byte after it. The text limits
from 80 to 5120 are proved to within one byte; 10, 20, 40 and 10240 fit
all data but could be off by a few bytes.)

Then one or two bits select one of three ranges:

| Bits | Range | Extra bits | Smallest distance |
|---|---|---|---|
| `0` | near | w | 1 |
| `10` | middle | w + 2 | 2^w + 1 |
| `11` | far | x, see below | 5 × 2^w + 1 |

The distance is the smallest distance of the range plus the value of the
extra bits. In numbers:

| w | Near | Middle | Far starts at |
|--:|---|---|--:|
| 0 | 1 (no extra bits) | 2-5 | 6 |
| 1 | 1-2 | 3-10 | 11 |
| 2 | 1-4 | 5-20 | 21 |
| 3 | 1-8 | 9-40 | 41 |
| 4 | 1-16 | 17-80 | 81 |
| 5 | 1-32 | 33-160 | 161 |
| 6 | 1-64 | 65-320 | 321 |
| 7 | 1-128 | 129-640 | 641 |
| 8 | 1-256 | 257-1280 | 1281 |
| 9 | 1-512 | 513-2560 | 2561 |
| 10 | 1-1024 | 1025-5120 | 5121 |
| 11 | 1-2048 | 2049-10240 | 10241 |

**Extra bits of the far range.** Let L be the start of the far range. The
number of possible far distances at position p is p - L + 1. x is the
smallest number of bits, **at least 1**, for which 2^x is not less than
that number, and x is never more than 15. Two examples: p = 69, w = 3, L =
41: 29 distances, x = 5. p = 21505 or more, w = 11: x = 14 up to p =
26624, then always 15.

**One exception** (an error in Apple's encoder that became part of the
format): in the general variant, for p from **1645 to 1664**, x is 11
instead of 10. The class is 7 there. The start is proved exactly: copies at
1644 use 10 bits, copies at 1645 use 11. From 1665 the normal rule gives 11
as well.

If p is smaller than L, a far distance cannot be valid (possible only in
class 0 with p below 6). A distance larger than p is an error. The largest
distance seen is 32767, and the encoder's window is 32768 bytes; a reader
needs no more history than that. DECISION: accept any distance up to p if
the whole fork is in memory, otherwise reject distances above 32768.

The copy proceeds byte by byte from the old position to the end of the
output, so a distance smaller than the length repeats the copied bytes.
History includes everything written before in the fork, across segment
boundaries, whatever the kind of those segments. It does not extend
across forks or members: every fork is independent.

### 8.6 Literal runs

The run length is one of these codes. Count one-bits until a zero bit, but
at most five (no zero bit after five ones). With j ones, j further bits
follow; the length is 2^j plus their value:

| Ones | Extra bits | Length |
|--:|--:|---|
| 0 | 0 | 1 |
| 1 | 1 | 2-3 |
| 2 | 2 | 4-7 |
| 3 | 3 | 8-15 |
| 4 | 4 | 16-31 |
| 5 | 5 | 32-63 |

Then the bytes follow, 8 bits each in the general variant, **7 bits each in
the text variant** (the top bit of the byte is 0). In a text segment only
raw text below 80 can therefore occur. The end of line is 0D as stored; do
not convert it.

## 9. Sets, split files and scripts

### 9.1 Sets of tomes

A floppy or CD installer can have `Tome 1`, `Tome 2` and so on. **Each is a
complete, independent archive** with its own catalog. No field links them,
and no member continues in the next file by format rules. Open each file
alone; no sibling is needed. (Observed in every numbered tome.)

### 9.2 Split files

Large files were split **before** compression with a separate Apple tool,
and every piece was put into another tome as a member of its own (Apple;
Observed in three archives). A piece looks like this:

- Its name is the name of the complete file, the same in every tome.
- Its type and creator are `splt` and `heyu`; the real ones are only in the
  installer script. Version, region and Finder flags are 0 or meaningless.
- One tome has one piece. A piece has only one non-empty fork: a piece of
  the data fork or a piece of the resource fork. All pieces of a resource
  fork are in the resource fork fields although no single one is a valid
  resource fork.
- **The number of the piece is not stored.** The member numbers do not give
  it either (first piece 31, second piece 30 in Apple's own example).

The complete fork is the plain concatenation of the uncompressed pieces in
the order given by the installer script.

DECISION: list each piece as an ordinary member. Do not join, do not ask
for siblings, and do not try to parse the resource fork of a member of type
`splt` as resources. A diagnostic "piece of a split file" is useful.

For a person who joins by hand: the first piece of a resource fork starts
with the resource header, whose map offset + map length gives the size of
the complete fork.

The same tool can leave pieces uncompressed. These are files of type `splt`,
creator `heyu` with the raw piece in the data fork. They have no signature
and are not recognised.

### 9.3 Split resources

Resources can be split in the same way. The pieces are in separate resource
archives, in one or several files, mostly with consecutive numbers of the
outer resource. Type and ID of the pieces should be equal, but in one of
Apple's examples the IDs count up (9100 and 9101). There is no mark that a
resource is a piece. DECISION: do not join.

### 9.4 The installer script

The program or script file beside the tomes (type and creator are
installer-specific, for example `kajr`) maps members to target folders,
lists the pieces of split files and holds the real type and creator of
split files. It is not needed to extract members. Reading it is out of
scope.

## 10. Output

### 10.1 File archives

One entry per record, in catalog order, with the name of section 5.3, no
folder, type, creator, Finder flags and both times. The data fork is the
entry's data; the resource fork is delivered in the way the crate delivers
the resource fork of any archived file. A file with an empty data fork is
still an entry (most control panels and extensions are like that).

### 10.2 Resource archives

One entry per record, named like the entries of a resource fork: a folder
with the type, then the resource name, or `#` and the ID if it has no name
(DECISION: the same rules, escapes and options as in "Classic Mac Resource
Forks" of [`../USAGE.md`](../USAGE.md)). The resource archive itself is the
container, so that `part` 200 of a file `Installation Data` that holds the
font `sfnt` 16033 "Helvetica" gives the path
`Installation Data/..namedfork/rsrc/part/#200/sfnt/Helvetica`.

The outer resources are found by the existing resource fork reader; the
tome reader only gets the data of one resource. A tome's data fork and
resource fork are thus independent of each other. DECISION: the tome reader
does not search a resource fork by itself.

A member can itself be anything, for example a resource fork with
resources, an application, or an archive of another format. Tomes inside
tomes were not seen but need no special rule.

## 11. Damaged input and safety

- **Bad catalog checksum**: report it and go on. The record checks below and
  the member checksums decide what is usable. (DECISION)
- **Trailing data** after the last member: ignore. Some containers pad the
  data fork.
- **Truncated file**: members whose stored data is complete are delivered
  normally; the others are reported as truncated. If the catalog itself is
  cut, the file is not recognised (section 3).
- **A record is invalid** if a name length is above the limit of its kind,
  or a non-empty fork has an offset below 36 + 128 × N, or offset + stored
  size (calculated without overflow) is beyond the end of the archive. Skip
  the fork or record, report it, continue with the next. Overlapping data of
  two members is suspicious but not an error.
- **Decoding errors**: a marker of unknown kind; a distance of more than the
  position; an item that writes past the size of the fork; the end of the
  stored data inside an item. A reader must never read past the stored size
  into the data of the next member. Fewer bytes used than the stored size is
  worth a diagnostic, not an error, if the checksum is right. (DECISION)
- **Bad member checksum**: report a checksum error for that fork only.
- **Size bombs**: a copy of about 2050 bytes needs at least 20 bits, so
  output is always less than 1024 times the stored size. Reject a fork that
  claims more before allocating memory. (DECISION; the highest ratio seen is
  71.) The crate's usual limits on output size and entry count apply as
  well. N is at most 65535.
- The loop always ends: every item writes at least one byte.
- Do not zero-fill missing history. A distance beyond the start of the fork
  is an error.

## 12. Worked examples

All numbers in byte dumps are hexadecimal.

### 12.1 A complete small file archive

From Apple's SDK example `Installation Data` (data fork, 1323 bytes). It has
one member with both forks. Header and catalog, 164 bytes:

```
0000  6B 63 00 01 00 00 00 10 00 00 07 FA 00 00 80 00
0010  00 01 86 F1 A8 C8 00 00 00 24 00 01 00 00 00 01
0020  00 00 00 00 00 05 00 00 00 01 0C 45 78 61 6D 70
0030  6C 65 20 46 69 6C 65 00 00 00 00 00 00 00 00 00
0040  00 00 00 00 00 00 00 00 00 00 74 74 72 6F 74 74
0050  78 74 A6 C3 C5 C0 AE 70 72 98 00 00 00 00 01 00
0060  00 00 00 55 00 00 00 A4 00 00 00 37 5C 59 50 3B
0070  00 00 0B F9 00 00 00 DB 00 00 04 50 5E 1D 47 30
0080  00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00
0090  00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00
00A0  00 00 00 00
```

Kind 1, catalog checksum 86F1A8C8, catalog at 36, one record, highest number
1. The record: flags 5, number 1, name of 12 bytes `Example File`, type
`ttro`, creator `ttxt`, created A6C3C5C0, modified AE707298, version 0,
Finder flags 0100. Data fork: size 85, offset 164, stored 55, checksum
5C59503B. Resource fork: size 3065, offset 219, stored 1104, checksum
5E1D4730. 219 + 1104 = 1323, the end. Region and revision are 0.

The data of the data fork, 55 bytes from offset 00A4:

```
00 01 00 00 26 50 6C 00 9E C3 E9 43 68 61 6E 67
69 6E 67 20 74 68 65 20 77 6F 72 6C 64 20 6F 6E
65 20 69 6E 73 74 61 6C 6C 20 61 74 20 61 20 74
69 6D 65 2E AF 7A 80
```

The catalog checksum covers the 128 bytes of the record and the first 36 of
these 55 bytes.

Decoding (general variant). The first item bit by bit; the stream after the
marker starts `0010 0110 0101 0000 0110 1100 0000 0000`:

- `0` `0`: no ones, extra bit 0, so c = 0 at the start of a segment: a
  literal run.
- `10` `0`: one 1, extra bit 0: length 2.
- `11001010` `00001101`: the bytes CA 0D. The run is open.
- `10` `0`: one 1, next bit 0: c = 2. After an open run: copy 5 bytes.
- `0`: near; p = 2, class 0, no extra bits: distance 1.

| Item | Position | Meaning | Bits |
|--:|--:|---|--:|
| 1 | 0 | Literal run, 2 bytes: CA 0D | 21 |
| 2 | 2 | Copy 5, distance 1 (class 0, near) | 4 |
| 3 | 7 | Literal run, 1 byte: 09 | 11 |
| 4 | 8 | Copy 20, distance 1 (class 0, near) | 8 |
| 5 | 28 | Literal run, 41 bytes: `Changing the world one install at a time.` | 340 |
| 6 | 69 | Copy 6, distance 68 (class 3, far, 5 extra bits) | 11 |
| 7 | 75 | Copy 10, distance 1 (class 3, near) | 10 |

The total is 405 bits, so the last of the 51 bytes has 3 unused bits. The
result has 85 bytes: CA, six 0D, twenty-one 09, the sentence, sixteen 0D.
SHA-256
`3506924bf15dc5a2e3e7b0f346b2b58beb57e7a3fc307285896ee40f08bae96d`.

### 12.2 A text segment

Data fork of 96 bytes, stored in 73 bytes, checksum 84FCCDDE (from a modem
script archive of 1999):

```
00 00 00 00 1F 84 1A 95 22 CE A9 26 7C E7 B0 6A
0D 93 3A 4D 47 A3 61 CF 9D 1A 4C 77 A9 A3 31 AE
C9 5C DA 6F 58 B1 1B 4A 2D 3A 8F 6D 0D 91 22 F8
C1 A0 2A 69 6C E2 8A 94 24 68 CE 58 30 89 63 35
69 D2 62 F4 94 56 4F 46 80
```

| Position | Item | Distance: class, range, extra bits |
|--:|---|---|
| 0 | Literal run, 48 | |
| 48 | Copy 3, distance 41 | 3, far, 3 |
| 51 | Copy 3, distance 25 | 3, middle |
| 54 | Literal run, 3 | |
| 57 | Copy 7, distance 26 | 3, middle |
| 64 | Copy 4, distance 19 | 3, middle |
| 68 | Literal run, 2 | |
| 70 | Copy 6, distance 20 | 3, middle |
| 76 | Literal run, 1 | |
| 77 | Copy 7, distance 20 | 3, middle |
| 84 | Literal run, 5 | |
| 89 | Copy 4, distance 6 | 4, near |
| 93 | Literal run, 3 | |

The result, with 0D shown as line ends:

```
ATTENTION=AT
INIT=
CONFIG=&F1W2+MS=11
REST=Z
HH_ON=&F1&K3+MS=11
HH_OFF=&F1&K0+MS=11
USR1=
USR2=
```

SHA-256
`3c0e4c5d0957c5f2a65ca867e27d891fb42d0c6d191703e0383dbe6d6b3ec235`.

### 12.3 A resource archive with two records

From Apple's resource example, `SplitCompRsrcTome1`, resource `part` 9100
(589 bytes). Header: kind 2, checksum 97A0DE8B, 2 records, highest number
20.

| Record | Flags | Number | ID | Type | Name | Attributes | Size | Offset | Stored | Checksum |
|--:|--:|--:|--:|---|---|--:|--:|--:|--:|---|
| 1 | 1 | 20 | 9100 | `STR#` | none | 0 | 7000 | 490 | 99 | A389CAC1 |
| 2 | 1 | 13 | 9100 | `temp` | none | 0 | 7000 | 391 | 99 | A389CAC1 |

The catalog ends at 292; the 99 bytes from 292 to 390 are unused. Both
members have the same data, 99 bytes:

```
00 01 00 00 3C 00 06 5D 48 4E AE 85 84 0D ED C4
0E 8D 0C A4 0D E4 8E 8E 44 0D 0C 2D CC 85 84 0C
ED 2E CC B5 88 63 2C 3C AC 6C A5 84 09 24 ED A4
0D CD EE 84 0E 6E AE 4C A4 0E ED 0C 2E 84 93 C0
C8 40 C2 C6 E8 EA C2 D8 D8 F2 40 E6 C2 F2 5C 41
FC 7A F7 FF FF 79 5F FF FB DC 2F FF FD EE 17 FE
40 1D 40
```

This is a good test of long copies and of large classes at small cost:

| Position | Item | Distance: class, range, extra bits |
|--:|---|---|
| 0 | Literal run, 16 | |
| 16 | Copy 3, distance 5 | 1, middle |
| 19 | Literal run, 12 | |
| 31 | Copy 6, distance 22 | 2, far, 4 |
| 37 | Literal run, 1 | |
| 38 | Copy 3, distance 17 | 2, middle |
| 41 | Literal run, 21 | |
| 62 | Copy 3, distance 18 | 3, middle |
| 65 | Literal run, 16 | |
| 81 | Copy 156, distance 78 | 4, middle |
| 237 | Copy 2042, distance 235 | 5, far, 7 |
| 2279 | Copy 2042, distance 2115 | 7, far, 11 |
| 4321 | Copy 2042, distance 4230 | 8, far, 12 |
| 6363 | Copy 637, distance 235 | 9, near |

SHA-256 of the 7000 bytes:
`667388290af83343638be9dfd729785151cc9ba0ab021ffcaf870c9cb7f7e975`.

## 13. Test vectors

### 13.1 Points that need their own test

Small inputs do not reach these; the specimens named do. SHA-256 is of the
uncompressed fork.

| Case | Specimen and member | Fork, size | SHA-256 |
|---|---|---|---|
| Copy crosses a segment boundary | Video Extension 1.0 `Tome`: `Video Extension` | resource, 66280 | `e68f5c42033397d3e2ce83f8bf0efa87ebf9aae4d4e821a394dcb2b278ba9713` |
| General segments, last one raw | Mac OS 9.1 (German) `Installation Tome`: `Extra Green` | data, 71183 | `80f819525a9aaa3088a1fc6992c51c68b4df8f86d13d997187347dbfc21d8544` |
| General segments, last one text | the same: `Apple DVD Player` | resource, 262636 | `410103675189c2282debfe0cda3281b40a2a166ed3eac0fdc6bc11d31dc82cab` |
| Raw segment of 65534 bytes after an overrun of 2 | the same: `Mac OS ROM` | data, 2448470 | `c29a225cc44916a541d11b42d1a60d5db33ab022e3cf1692e86fc833dc0d15bc` |

A synthetic tome for the unit tests can be built from the vectors of section
12, with a raw segment (marker plus bytes), and with the checksums of
section 7.

### 13.2 Expected results

The results for all specimens (specimen, archive, member, fork, size,
SHA-256) are kept outside the repository. Names there are decoded as Mac
Roman.

### 13.3 How this document was verified

- A throwaway decoder written for the survey decoded all 3145 forks and
  resources; every checksum matched and every stored byte was used.
- A second one, written separately with only the rules of section 8, gave
  identical output for 2061 of them.
- **Comparison with originals** on Apple's SDK discs: eight Helvetica font
  resources (type, ID, name, attributes and data), the file `Example File`,
  and the `STR#` resource of 11752 bytes joined from two archives are
  byte-identical. The three `TeachText` samples (whole; split and
  compressed; split only) have the right length and all 80 resources
  identical; only 6 to 10 bytes in the reserved area after the resource
  header differ, which the Mac file system changes by itself.
- The limits of 8.5 were tested by recording every position at which a copy
  starts, separately for the variants and ranges.

Products covered: Installer SDK examples of 1994 and 2000, System 7.5
Update 2.0, System 7.5.3 (German, Spanish, Japanese), Mac OS 8.0 (Italian),
Mac OS 8.1 Simplified Chinese components, Mac OS 9.1 (German), QuickTime
2.5, LaserWriter 8.4.1, HyperCard 2.3.5, Cyrillic Language Kit, a Korean
Language Kit prerelease, Apple Telecom, Remote Access, Internet Access,
iBook and video updates, and third-party installers (Timbuktu, EGWORD,
Global Village, SAGEM).

## 14. Gaps in the reference implementations

Not to be imitated.

- dexvert's description uses classes 12 to 14 for positions above 43008 and
  30000 and makes the classes depend on the fork size. Both are wrong; larger
  forks and many text forks come out corrupted. It takes the variant from the
  first marker only, calls the field at offset 16 a total size and the field
  at 28 a count, and gives no checksum algorithm.
- Deark uses an unsigned exclusive-or for the checksum and accepts any
  combination of inverted bytes. It decides raw or compressed for the whole
  fork from the sizes, always copies 65536 bytes for a raw segment, does not
  decode text segments, takes the record count from offset 28, and refuses
  member numbers that do not count up from 1.
- macresources handles only classes 2 to 9 and only the first segment.
- None of them reads resource archives; they accept the signature and show
  nonsense.

## 15. Open questions

- Tomes of other format versions, and empty archives (N = 0): never seen.
- The text length code with ten ones, and the exact text limits 10, 20, 40
  and 10240 (section 8.5).
- Whether bits other than 0 and 2 of the record flags exist, and whether
  resource archives with flags 5 have further fields. All seen have 1.
- What the catalog checksum covers if less than 36 bytes of data follow.
- The meaning of the constant 16 at offset 4.
- Mac OS 8.5, 8.6 and 9.0 tomes were not decoded; those before (8.1) and
  after (9.1) were.
- Reading the installer script, which would allow joining split files and
  rebuilding the target folders.

## 16. Clean-room feedback

Written by the implementer, who had only sections 1 to 15. The reader
decodes all 3145 forks and resources of the specimens to the listed sizes
and SHA-256 values, and all catalog checksums match. Nothing in the layout
or the compression method needed correction. Notes:

- **The impossible-size check of section 11 must come before the fork is
  counted against any limit for the whole archive.** Otherwise one damaged
  size field uses up what the other members need.
- **Unused stored bytes** (section 11) are not reported by the reader. No
  specimen has any, and the member checksum already proves the data.
- **A name of length 0** is outside the stated range of a file record, but
  section 11 calls only names above the limit invalid. The reader lists such
  a file as `_`.
- **Pieces of split resource forks**: at the usual resource fork path the
  crate would open a piece as a resource fork, fail, and lose its bytes. The
  reader delivers it as a file `<name>.rsrc` instead, unless its header is
  that of a complete fork (one specimen).
- **Mac Roman D2 and D3** are the curly quotes U+201C and U+201D. The
  crate's table has the straight quote for both, so names with them (seven
  members of three specimens) differ from the expected list in that
  character.
- The text line with ten ones (section 8.4) remains unconfirmed by real
  data; it is only covered by a hand-made stream.
