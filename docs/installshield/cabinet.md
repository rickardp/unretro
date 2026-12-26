# InstallShield cabinet format (`ISc(`)

This document specifies how to read the cabinets written by InstallShield 5
and all later versions: `data1.hdr`, `data1.cab`, `data2.cab`, `_sys1.cab`,
`_user1.cab` and the like. They share nothing but the file extension with
Microsoft cabinets (signature `MSCF`). Older `.Z` archives and
self-extracting executables are specified in other documents of this folder.

## 1. Purpose and provenance

This is a **prose specification** for a clean-room implementation. Its writer
read the sources listed in section 15; the implementer works from this
document only. It contains no program code and no pseudo-code.

Every claim about the format carries one of these labels, on the claim or on
the paragraph or table it closes:

| Label | Meaning |
|---|---|
| PUBLIC | Stated in a public description, or common to several published readers and not contradicted by specimens. |
| OBSERVED | Measured on genuine files (section 1.1). |
| REFERENCE | Behaviour of one published reader; not confirmed on a specimen. |
| DECISION | A choice made here, not a fact about the format. Collected in section 13. |

### 1.1 Evidence base

About 1,190 distinct genuine headers with a descriptor were surveyed, holding
some 330,000 file records, with version words of major versions 5, 6, 7, 9,
12, 14, 15, 16 and 17; versions 19, 21 and 26 were studied on one set each.
Several hundred members of every one of these generations together were
decompressed. Every member whose header stores an MD5 matched it.

A later search added real sets of 5.1, 18, 20, 22 to 25 and 27 to 31, all of
which decode with matching MD5s where one is stored.

Not seen: major versions 8, 10, 11 and 13, and 32 and later. In 23,356
distinct headers the engine files show that 7.0 to 9.1 write 0x01007000 and
10.0 to 11.5 write 0x01009500, so 8, 10 and 11 have no word of their own; 12.0 is
followed by 14.0. Nothing in the layout changed from
version 6 to 31 except the string encoding (from 17 on).
DECISION: decode any major version of 6 or more with the version 6 layout.

### 1.2 Conventions

All integers are unsigned and little-endian. Offsets and sizes are in bytes.
u16, u32 and u64 are integers of 16, 32 and 64 bits. Hexadecimal values have
a `0x` prefix. **v5** means major version 5 (which includes the version word
0x01000004), **v6+** any later one. **D** is the descriptor offset and **T**
the absolute offset of the file table (section 5). "Header file" means the
file that holds the descriptor: a `.hdr`, or volume 1 itself.

## 2. The files of a set

A set consists of a **header** (directory data) and numbered **volumes**
(packed data). PUBLIC, OBSERVED

- Volumes are named *stem* + *number* + `.cab`, numbers counting from 1
  without padding: `data1.cab`, `data2.cab`, ..., `data10.cab`.
- The header is *stem* + `1.hdr`. There is never a `2.hdr`.
- If there is no `.hdr`, volume 1 carries the descriptor and also data. This
  **embedded** form is normal for 5.0 (version word 0x01000004) and was not
  observed for any later version word.
- Stems seen: `data`, `_sys`, `_user`, and names chosen by the publisher such
  as `Eng` or `Kor`. Case varies (`DATA1.CAB`, `_SYS1.CAB`); names are
  compared without case.
- `_sys` and `_user` sets belong to the installer itself but have the same
  format. A distribution often has several independent sets side by side.
- A volume can be only a header: 469 bytes in 5.2 when all members are
  external, 512 bytes in v6+ (typically `data2.cab`). OBSERVED

**Finding the companions.** Take the name of the opened file, remove the
extension, then remove exactly one trailing `1`; the rest is the stem. DECISION
(some readers cut at the first digit or dot anywhere in the name, which
breaks names such as `mp3data1.cab`.)

**What opens a set.** DECISION

- A file with the signature and a nonzero descriptor size is a header file:
  list its members and read data from the volumes.
- A volume 1 with descriptor size 0 is opened through its sibling `.hdr`.
- A volume 2 or higher is a continuation. It is not a container of its own;
  if opened alone, say that `<stem>1.hdr` or `<stem>1.cab` is needed.
- If both a `.hdr` and an embedded descriptor exist, the `.hdr` wins.
- If the header is missing, nothing can be listed: volumes contain no names.
- If a volume is missing, list everything and fail only the members whose
  data lies in it.
- A header and volumes that carry different version words are reported, and
  read with the header's version.

## 3. Common header

The first 20 bytes of every header file and every volume. PUBLIC, OBSERVED

| Offset | Size | Field |
|--:|--:|---|
| 0x00 | 4 | Signature `49 53 63 28` (`ISc(`) |
| 0x04 | 4 | Version word (section 3.1) |
| 0x08 | 4 | Volume flags (section 4.1) |
| 0x0C | 4 | D, descriptor offset. 0x200 in every file seen, also in volumes that have no descriptor |
| 0x10 | 4 | Descriptor size **S**. 0 means this file has no descriptor |

S does **not** include the file table: D + S = T in every header of 5.2 and
later. In 5.0, S is 8, 16 or 32 larger than T - D. A reader does not need S beyond
testing it for zero and must not use it to find or bound the file table.
OBSERVED

### 3.1 Version word

The top byte selects how the major version is stored. PUBLIC

| Top byte | Major version |
|---|---|
| 0x01 | Bits 12 to 15 |
| 0x02 or 0x04 | The low 16 bits, as a number, divided by 100, dropping the remainder |

A result of 0 is version 5. DECISION: any other top byte is decoded by the
second rule if that gives 5 to 99, otherwise the file is rejected as an
unknown version. A result of 1 to 4 is rejected.

| Version word | Major | Product generation | Seen in |
|---|--:|---|---|
| 0x01000004 | 0, so 5 | InstallShield 5.0 | 70 headers |
| 0x01005100 | 5 | 5.1 | 2 cabinets |
| 0x01005201 | 5 | 5.x (5.2 to 5.5) | 476 headers |
| 0x0100600C | 6 | 6.x | 500 headers |
| 0x01007000 | 7 | 7.0 to 9.1 | 79 headers |
| 0x01009500 | 9 | DevStudio 9, 10.0 to 11.5 | 29 headers |
| 0x020004B0 | 12 | 12 (1200) | 18 headers |
| 0x02000578 | 14 | 2008 (1400) | 7 headers |
| 0x020005DC | 15 | 2009 (1500) | 3 headers |
| 0x02000640 | 16 | 2010 (1600) | 2 headers |
| 0x040006A4 | 17 | 2011 (1700) | 3 headers |
| 0x04000708 | 18 | 2012 (1800) | 1 set |
| 0x0400076C | 19 | 2012 Spring (1900) | 1 header |
| 0x040007D0 | 20 | 2013 (2000) | 1 set |
| 0x04000834 | 21 | 2014 (2100) | 1 header |
| 0x04000898 | 22 | 2015 (2200) | 1 set |
| 0x040008FC | 23 | 2016 (2300) | 1 set |
| 0x04000960 | 24 | 2018 (2400) | 1 set |
| 0x040009C4 | 25 | 2019 (2500) | 1 set |
| 0x04000A28 | 26 | 2020 (2600) | 1 header |
| 0x04000A8C | 27 | 2021 (2700) | 1 set |
| 0x04000AF0 | 28 | 2022 (2800) | 1 set |
| 0x04000B54 | 29 | 2023 (2900) | 1 set |
| 0x04000BB8 | 30 | 2024 (3000) | 1 set |
| 0x04000C1C | 31 | 2025 (3100) | 2 sets |

The product names are PUBLIC knowledge and have no effect on reading. The
top byte 0x04 coincides with UTF-16 strings, but the rule is the major
version: strings are UTF-16 from 17 on. PUBLIC, OBSERVED for 17 to 31

0x01000004 and 0x01005100 differ from 0x01005201 in one structural point:
their file records have no MD5 (section 6.1). OBSERVED for 0x01005100 in
`v51-embedded-two`, whose two records are 0x2A bytes apart. DECISION: other
words below 0x01005200 have no MD5, and other 0x01005xxx words have one.

## 4. Volume header

It follows the common header at offset 0x14 in every volume. A `.hdr` file
has the same space, but the values there are not meaningful (writers put
the end of the header file in the first field). In an embedded volume 1 it is
the genuine volume header. PUBLIC, OBSERVED

| Field | v5: offset, size | v6+: offset, size |
|---|---|---|
| Offset of the first packed byte in this volume | 0x14, 4 | 0x14, 8 |
| unused, 0 | 0x18, 4 | none |
| **First index**: lowest file index of this volume | 0x1C, 4 | 0x1C, 4 |
| **Last index**: highest file index of this volume | 0x20, 4 | 0x20, 4 |
| First part: offset in this volume | 0x24, 4 | 0x24, 8 |
| First part: expanded size | 0x28, 4 | 0x2C, 8 |
| First part: stored size | 0x2C, 4 | 0x34, 8 |
| Last part: offset in this volume | 0x30, 4 | 0x3C, 8 |
| Last part: expanded size | 0x34, 4 | 0x44, 8 |
| Last part: stored size | 0x38, 4 | 0x4C, 8 |

The header ends at 0x3C in v5 and 0x54 in v6+; the space up to 0x200 is zero.

The *expanded size* fields hold the size of the **whole member**, not of the
part. The *stored size* fields hold the number of bytes of the member that lie
in this volume, for compressed **and** uncompressed members. OBSERVED: an
uncompressed member of 183,969,016 bytes in a version 9 set has stored sizes
97,067,924 and 86,901,092, which add up to it, and the expanded size
183,969,016 in both volumes. (unshield uses the expanded size for the part of
an uncompressed member; that is wrong.)

### 4.1 Volume flags

OBSERVED on every volume examined that takes part in a split, v5 and v6+ alike:

| Bit | Meaning |
|--:|---|
| 0 (value 1) | The member at *first index* is continued from the previous volume. The three "first part" fields are valid. |
| 1 (value 2) | The member at *last index* continues in the next volume. The three "last part" fields are valid. |
| 4 (value 16) | Set in some 5.2 `.hdr` files; meaning unknown. Ignore. |

If a bit is clear, the matching three fields are zero. When a member fills a
whole volume and continues on both sides, first and last index are equal, only
bit 1 is set and the "last part" fields describe the part.

A typical three-volume chain has the flags 2, 3, 1. A set without split
members has 0 everywhere.

In v6+ the first index of volume n+1 usually equals the last index of volume n
even when nothing is split. The index range is therefore not a safe way to
find a v6+ volume; the file record names it.

## 5. Descriptor

At D in the header file. All offsets inside it are relative to **D** unless
stated otherwise. PUBLIC, OBSERVED

| Offset from D | Size | Field |
|--:|--:|---|
| 0x00 | 4 | Offset of the string area |
| 0x04 | 4 | 0 |
| 0x08 | 4 | Offset of the component list (not needed) |
| 0x0C | 4 | **File table offset**: T = D + this value |
| 0x10 | 4 | 0 |
| 0x14 | 4 | File table size, everything from T to the end of the header's directory data |
| 0x18 | 4 | The same value again |
| 0x1C | 4 | **Directory count** |
| 0x20 | 4 | 0 |
| 0x24 | 4 | 4 times the directory count in 5.2 and later; 0 in 5.0. Ignore |
| 0x28 | 4 | **File count** |
| 0x2C | 4 | **Record offset**, relative to **T**. v6+: start of the file record array. v5: 4 times the directory count, that is, the position of the file pointers; not needed |
| 0x30 | 2 | Count of a component information table; not needed |
| 0x32 | 4 | Offset of that table; not needed |
| 0x36 | 8 | Four small values of unknown meaning, 0 in 5.0. Ignore |
| 0x3E | 284 | **File group buckets**: 71 list heads, 4 bytes each |
| 0x15A | 284 | **Component buckets**: 71 list heads, 4 bytes each |
| 0x276 | 8 | Offsets of setup type tables; not needed |

In all headers seen the two sizes at 0x14 and 0x18 are equal, and the header
file ends exactly at T plus that size when it is a plain `.hdr`. Do not
require either.

### 5.1 Bucket lists

Each bucket holds the offset (from D) of the first node of a chain, or 0. A
node has 12 bytes: name offset (u32, from D), descriptor offset (u32, from D),
next node offset (u32, from D, 0 ends the chain). A chain is a hash bucket: the
bucket number is the sum of the name's bytes modulo 71 (true for 311 of 314
names tested). A reader walks all buckets and does not use the hash. OBSERVED

### 5.2 Strings

Strings end with a zero. Their encoding depends only on the major version:

- **5 to 16**: bytes in the Windows code page of the machine that built the
  set. The code page is not recorded. Windows-1252, Windows-1251 and code page
  932 were all seen. OBSERVED
- **17 and later**: UTF-16LE, ended by a 16-bit zero. The strings are not
  aligned; odd offsets are normal. OBSERVED

DECISION for versions up to 16: if the bytes are valid UTF-8, take them as
UTF-8 (this covers plain ASCII); otherwise use the code page the caller
configured, by default Windows-1252. Windows-1252 is Latin-1 except for
bytes 0x80 to 0x9F, which map to, in order: U+20AC, 0081, 201A, 0192, 201E,
2026, 2020, 2021, 02C6, 2030, 0160, 2039, 0152, 008D, 017D, 008F, 0090, 2018,
2019, 201C, 201D, 2022, 2013, 2014, 02DC, 2122, 0161, 203A, 0153, 009D, 017E,
0178. Unassigned bytes become the C1 control of the same number, so that no
two names collapse. For code page 932, note that a second byte can be 0x5C:
split a path at backslashes only after decoding if the caller chose a
multi-byte code page.

DECISION for UTF-16: replace unpaired surrogates by U+FFFD.

A name offset is relative to **T** in file records and in the directory table,
but to **D** in groups, components and list nodes.

## 6. File table

The table at T begins with one u32 per directory: the offset, from T, of the
directory's name. Directory names use backslashes between components and have
no leading or trailing one. Directory 0 is usually the empty string. In
version 6 and later there is also a URL such as
`http://www.installengine.com/engine/`; no member with data uses it. OBSERVED

After the directory pointers come one u32 per file. In v5 each is the offset
of the file's record from T. In v6+ they are zero and must be ignored.

### 6.1 File record, v5

Reached through the pointer. 0x3A bytes in 5.x, **0x2A bytes in version words
0x01000004 and 0x01005100** (the MD5 is absent; the next record or the names follow
directly). PUBLIC (unshield), OBSERVED

| Offset | Size | Field |
|--:|--:|---|
| 0x00 | 4 | Name offset, from T |
| 0x04 | 2 | Directory index |
| 0x06 | 2 | 0 |
| 0x08 | 2 | Flags (section 6.3) |
| 0x0A | 4 | Expanded size |
| 0x0E | 4 | Packed size |
| 0x12 | 4 | Windows file attributes |
| 0x16 | 4 | DOS date in the low 16 bits, high half 0 |
| 0x1A | 4 | DOS time in the low 16 bits, high half 0 |
| 0x1E | 8 | File version: two u32, the high and low halves of a Windows file version; 0 if none |
| 0x26 | 4 | Data offset in the volume |
| 0x2A | 16 | MD5 of the expanded data (not in 0x01000004 and 0x01005100) |

v5 records have no volume number and no links.

### 6.2 File record, v6+

An array of 0x57-byte records at T + record offset, without padding. PUBLIC,
OBSERVED

| Offset | Size | Field |
|--:|--:|---|
| 0x00 | 2 | Flags |
| 0x02 | 8 | Expanded size |
| 0x0A | 8 | Packed size |
| 0x12 | 8 | Data offset in the volume |
| 0x1A | 16 | MD5 of the expanded data |
| 0x2A | 8 | File version, two u32 as in v5 |
| 0x32 | 8 | 0 |
| 0x3A | 4 | Name offset, from T |
| 0x3E | 2 | Directory index |
| 0x40 | 4 | Windows file attributes |
| 0x44 | 2 | DOS date |
| 0x46 | 2 | DOS time |
| 0x48 | 4 | Small number, usually 1, 2 or 3, sometimes 0; meaning unknown |
| 0x4C | 4 | Previous link: a file index |
| 0x50 | 4 | Next link: a file index |
| 0x54 | 1 | Link flags |
| 0x55 | 2 | Volume number, counting from 1 |

**Date and time.** DOS date: bits 0 to 4 day, 5 to 8 month, 9 to 15 year minus
1980. DOS time: bits 0 to 4 seconds divided by 2, 5 to 10 minutes, 11 to 15
hours. Local time of the building machine. All 320,000 valid records had
hours, minutes and months in range. OBSERVED. An impossible date is treated as
absent, not as an error. DECISION

**Attributes** are the usual Windows bits (1 read-only, 2 hidden, 4 system,
0x20 archive, 0x80 normal, 0x800 compressed on the author's disk, 0x2000 not
indexed). Informational only.

### 6.3 Flags

| Value | Name | Meaning |
|--:|---|---|
| 1 | split | The data continues in at least one further volume. |
| 2 | obfuscated | v6+: the packed bytes are obfuscated (section 9). **v5: compressed data is plain all the same**; see section 9.2. |
| 4 | compressed | The data is compressed (section 8). Without it the data is stored and the packed size equals the expanded size. |
| 8 | invalid | Placeholder record without a file. |

PUBLIC; combinations seen: 0, 1, 2, 4, 5, 6, 8, 12, 14. Other bits were never
set; ignore them, with a warning. DECISION

**Invalid records are common** (about 7,000 in the survey): one stands in for
every empty file group, so that each group has at least one index. Test the
flag first and read nothing else from such a record. In 5.0 the name offset and
other fields hold leftover memory (for example a name offset of 0xFD3100EA) and
must not be validated. In 5.2 and later the name offset is 0. Invalid records
keep their index and count toward the file count. OBSERVED

A record without flag 8 but with name offset 0 was not seen. DECISION: treat it
like an invalid record and warn.

### 6.4 External files

If the data offset is 0 and flag 8 is clear, the member is not in the cabinet:
it lies as a separate file on the installation medium. All such records had
flags 0 and equal sizes (except six with a stale packed size); their sizes and
MD5 describe the outside file. OBSERVED

Two uses exist. Every v6+ header lists the installer's own files this way
(`setup.inx`, `setup.exe`, `layout.bin`, `data1.hdr`, `data1.cab`, often with
size 0, in groups named `<Disk1>...` or `<Support>Script`). And publishers can
leave their whole payload uncompressed next to the set.

Flags 0 with a **nonzero** offset means the data is stored uncompressed inside
the volume. The offset, not the flags, tells the two apart. (Some readers call
flags 0 "external" as such; that is wrong.)

unshield can open an external file at *directory of the set* / *directory
name* / *file name*. DECISION: this reader does not list external files as
members and does not look outside the set; the files are already visible as
siblings. It records how many there are, so that an empty listing (set
`v52-external`) is explained.

### 6.5 Link chains (v6+)

Identical files are stored once. Link flag bit 0 (value 1) means *previous
link* is valid, bit 1 (value 2) that *next link* is valid. The records of one
content form a doubly linked chain in ascending index order. The record whose
bit 0 is clear is the **owner**; the others are **aliases**. PUBLIC, OBSERVED
in versions 6 to 19

In all 47,700 aliases examined, the previous index was lower than the own
index, the previous record pointed back, and flags, sizes, data offset and MD5
were equal. **The volume number can differ**: an alias placed in volume 6 can
have its data in volume 2. The data offset always belongs to the owner's
volume. OBSERVED

Rule: follow the previous link while bit 0 is set, then use the owner's
volume, offset, sizes, flags and MD5. The next link is not needed. The link
fields of a record whose link flags are 0 can hold stale numbers; ignore them.

DECISION: a previous index that is not lower than the current one, is out of
range or leads to an invalid record makes the member corrupt. Ascending order
excludes cycles, so no other check is needed. If the alias's expanded size
differs from the owner's, use the owner's and warn.

### 6.6 v5 duplicates

v5 has no links. A file placed in several groups has several ordinary records,
each with its own copy of the data: 47 of the 5.2 headers list the same content
more than once, and none shares a data offset. OBSERVED. No special treatment
is needed.

## 7. File groups and components

A **file group** is a contiguous range of file indices. A **component** is what
the user selects in the installer; it names one or more groups. PUBLIC

File group descriptor (the descriptor offset of a list node, from D):

| Field | v5: offset, size | v6+: offset, size |
|---|---|---|
| Name offset, from D | 0x00, 4 | 0x00, 4 |
| Sum of the expanded sizes of its members | 0x04, 4 | 0x04, 8 |
| Sum of the packed sizes | 0x08, 4 | 0x0C, 8 |
| Attributes: 1 shared, 2 encrypted, 4 compressed, 0x10 self-registering, 0x20 potentially locked, 0x40 uninstall | 0x0C, 2 | 0x14, 2 |
| **First file index** | 0x4C, 4 | 0x16, 4 |
| **Last file index**, inclusive | 0x50, 4 | 0x1A, 4 |

The remaining fields (target directory, language, operating system, FTP and
HTTP locations) are not needed. The attribute names are PUBLIC; attribute 2 is
the authoring option that leads to file flag 2.

OBSERVED in every header: each file index belongs to exactly one group; ranges
are ascending and inside the file count; group names are unique within a set.

Component descriptor (from D):

| Field | v5 | v6+ |
|---|---|---|
| Name offset, from D | 0x00, 4 | 0x00, 4 |
| Number of file groups | 0x70, 2 | 0x6F, 2 |
| Offset, from D, of a table of u32 name offsets (from D), one per group | 0x72, 4 | 0x71, 4 |

A component refers to groups by name. Component names use backslashes for
subcomponents (`<Data>\Program Files`). One group may belong to several
components, or to none. Components are not needed to list or extract; DECISION:
do not parse them.

DECISION: a group whose first index exceeds its last, or whose last index is
not below the file count, is ignored with a warning. If a hostile file puts an
index in several groups, the first group in bucket order wins. A file in no
group is listed without a group prefix.

## 8. Member data

Let P be the packed size, U the expanded size, both from the owner's record.
The number of stored bytes to read is P if flag 4 is set, otherwise U.

### 8.1 Where the bytes are

**v6+.** The volume is the record's volume number. If flag 1 is clear and that
volume's flags do not mark the member as split, the bytes are one run at the
data offset.

**v5.** The record has no volume number. The volume is the lowest-numbered one
whose range *first index* to *last index* contains the member's index.
PUBLIC, OBSERVED. DECISION for ties at a boundary: if bit 1 of that volume's
flags is clear and the run does not fit into the volume, try the next volume
whose range also contains the index.

**Split members.** Start at the volume found above:

1. In the starting volume the member is at *last index* and bit 1 is set. The
   part is the "last part": its offset and its stored size.
2. In every following volume, if bit 1 is set and *last index* is the member,
   the part is the "last part" again and the chain goes on. Otherwise bit 0
   must be set and *first index* must be the member; the part is the "first
   part" and is the final one.
3. The parts joined in volume order must have exactly the total length (P, or
   U if uncompressed).

The volume flags are authoritative; file flag 1 is only a hint. All split
members seen had flag 1 set, in v5 as well, but older readers derive v5 splits
from the sizes instead. DECISION: use the volume flags whether or not file flag
1 is set; if file flag 1 is set and the volume flags do not confirm a split,
read one run at the record's offset and fail if it does not fit.

**Special cases, all OBSERVED:**

- A part can be **zero bytes** long. In `v50-split` member 0 has its first part
  at the very end of volume 1 with stored size 0 and all its data in volume 2.
- A part can end exactly between two chunks (`v52-split`, member 3), in the
  middle of a chunk, or, as nothing rules it out, inside a chunk length.
- The record's data offset equals the offset of the first part.

Treat the joined parts as one byte sequence before deobfuscating and
decompressing. Nothing restarts at a volume boundary.

**Empty members.** U = 0 occurs with flags 4, P = 0 and a nonzero offset, which
may equal the size of the volume. The result is empty data; read nothing and
do not require the offset to be inside the volume. OBSERVED

### 8.2 Chunked compression

The normal form in all versions. PUBLIC, OBSERVED

The stored bytes are a sequence of chunks. A chunk is a u16 length N followed
by N bytes, which are one complete raw deflate stream (RFC 1951, no zlib
header, no checksum) ending with a final block. There is no chunk count and no
end marker: the chunks end when the P bytes are used up. Each chunk is
independent; nothing refers back to an earlier chunk.

Every chunk except the last expands to exactly **10,240 bytes in v5** and
**32,768 bytes in v6+**; the last expands to the rest. In about 4,900 chunks checked
there were no exceptions, and no byte of N was left unused. OBSERVED

An N of 0 is an error. DECISION: accept a chunk that expands to a different
nonzero size up to 65,536 bytes, and unused bytes inside N, with a warning.
The hard conditions are: every chunk reaches its final block inside N bytes,
the chunks use exactly P bytes, and the output has exactly U bytes.

Small files grow: 12 bytes can take 16 (2 length bytes and 14 of deflate).

### 8.3 Sync-marker compression (5.0)

Some sets with version word 0x01000004 store the deflate data without lengths.
PUBLIC (unshield's "old" mode), OBSERVED

The file is cut into blocks of 10,240 bytes as above. Each block is compressed
into a raw deflate stream that is ended by a **sync flush** instead of a final
block: an empty stored block, whose bytes 2 to 5 are `00 00 FF FF`. The streams
follow each other directly. So P bytes always end in `00 00 FF FF`, no final
block occurs, and there is a marker about every 10,240 output bytes.

**Decoding rule.** Feed all P bytes to **one** raw deflate decoder with one
continuous window, and stop when the input is used up; the missing final block
is not an error. The empty stored block is legal deflate and needs no special
handling. The blocks do not refer back across a marker, so a continuous window
gives the same result as a restart. If a final block does occur before the
input is used up, restart the decoder at the next byte. The output must have
exactly U bytes.

Do **not** search for `00 00 FF FF` to cut the stream. The same four bytes can
occur inside compressed data; unshield does search and carries a workaround
for a published game (The Feeble Files) where this fails. PUBLIC

### 8.4 Telling the two forms apart

Nothing in the header says which form is used, and both occur under the same
version word 0x01000004. OBSERVED. DECISION:

1. v6+: always chunked.
2. v5: if the last four stored bytes are `00 00 FF FF`, try the sync form
   first, then the chunked form. Otherwise try the chunked form only.
3. A form is accepted if it consumes all P bytes, yields exactly U bytes and,
   where an MD5 exists, matches it. If only the MD5 fails, keep the result of
   the first form that met the other two conditions and report the mismatch.

For a streaming reader it is enough to inspect the last four bytes and the
first chunk length (nonzero, not beyond P - 2).

In all sync members seen the test in step 2 was right; no chunked member ended
in that marker.

## 9. Obfuscation

### 9.1 The transform

Applies to the stored bytes (chunk lengths included) of a member whose owner's
record has flag 2, in v6+, compressed or not. PUBLIC, OBSERVED in versions 6
(uncompressed), 7, 9 and 16 (compressed)

For the stored byte with value B at position K of the member (K counts from 0
over the whole joined sequence):

1. Combine B with 0xD5 by exclusive or.
2. Rotate the 8-bit result right by 2 bits (its two lowest bits become the two
   highest).
3. Subtract K modulo 71 and keep the low 8 bits.

K starts at 0 for each member and runs on across chunks and volumes. It does
not depend on the offset in the volume. There is no key and no password.

After the transform the data is what section 8 describes. The MD5 is that of
the final expanded data.

### 9.2 v5

**In v5, compressed data with flag 2 is not obfuscated.** Four 5.2 sets with
the flag were tested (one completely, 59 members; samples from the others).
All members decompress and match their MD5 **without** the transform, and none
does with it. OBSERVED. unshield and ScummVM apply the transform here and fail
on such sets.

DECISION: for v5, decode without the transform. If that fails (section 8.4 for
compressed members, the MD5 for uncompressed ones), try once with the
transform, and use the result only if the MD5 then matches. The second attempt
is needed for stored data: in `v52-obfuscated-stored` a member with flag 2 and
without flag 4 is really obfuscated. OBSERVED. In v6+ do not try the other way round.

### 9.3 Passwords

A password-protected medium only makes the setup program ask for a password.
Component records have a field for one (PUBLIC, field name only). No published
reader needs a password to extract, and no specimen was found whose data
depends on one. If such a set exists it fails with a decompression or MD5
error. Uncertain; see section 14.

## 10. Checking

| Version | MD5 in the record | Rule |
|---|---|---|
| 0x01000004, 0x01005100 | none | Check only that the output has exactly U bytes. The 16 bytes after the record belong to something else. |
| 0x01005201 | yes | Verify. Correct for all 95 members tested. OBSERVED (unshield does not verify it and calls v5 MD5 unsupported.) |
| v6+ | yes | Verify. |

The MD5 covers the expanded, deobfuscated data. An empty file has
`d41d8cd98f00b204e9800998ecf8427e`; invalid records often hold this value too.

DECISION: if the 16 bytes are all zero, there is nothing to check. A mismatch
is reported as a checksum error of that member; the bytes are still available
to a caller that asks for damaged data. For an alias use the owner's MD5. For
v5 with record sizes in doubt, a record that would run past the end of the
header file is an error.

## 11. What a reader presents

DECISION, for the whole section.

**Path.** A member is presented as *file group name* / *directory name* /
*file name*. The group prefix is always there, also when the set has only one
group. Reason: in most sets the same directory and file name occurs in several
groups with different contents (languages, operating systems); with the group
prefix all paths were unique in every header examined.

Building the path:

1. The group name is **one** path component. It can contain `/` and `\`
   (seen: `[VB Runtime Object/OLE Automation]S_SR_PL_1`,
   `[FPUPDATERco]..._<TARGETDIR>\FP-Updater_1`); replace each by `_`.
   Characters such as `<`, `>`, `[` and spaces stay.
2. The directory name is split at `\` and `/`; empty parts are dropped.
3. The file name is one component; replace `/` and `\` by `_`.
4. Any component that is `.` or `..`, empty, or contains a zero character is
   handled like the same case in other formats of this library: it never
   escapes the output directory.
5. If two members still have the same path (hostile or damaged files), all are
   listed, in index order, and disambiguated the way the library does for other
   formats. They are never merged, not even as "the one in the lowest volume".

**Listed:** every record without flag 8, with a nonzero name offset and a
nonzero data offset, in ascending index order. That includes aliases (as
independent members with the owner's content) and empty members.

**Not listed:** invalid records and external files (section 6.4). Report the
number of external files as information.

**Metadata.** Size U, packed size P, DOS date and time, attributes,
compressed or stored. For aliases the packed size may be given as P although
the data is stored once.

**Errors.** One damaged member never stops the listing or other members.

## 12. Safety requirements and limits

The whole header is untrusted. Values marked "limit" are DECISIONS.

1. All offset arithmetic is done in 64 bits with overflow checks. Every read
   (table, record, node, string) is checked against the header file's real
   length. D, T, record offset and name offsets can point anywhere.
2. The header file is read whole; limit 64 MiB (largest seen: 3.8 MB). In the
   embedded form read only up to T plus the file table size, within the same
   limit, and at least all pointed-to records and strings.
3. Before allocating by count: 4 times (directory count + file count) must fit
   between T and the end of the file; for v6+ also 0x57 times the file count
   from T + record offset. This bounds both counts by the file size. If the
   table does not fit, reject the set. Counts are not limited otherwise.
4. Bucket chains: at most 71 heads, and in total no more nodes than the header
   length divided by 12. Remember visited node offsets; a repeated one ends
   the chain with a warning.
5. v5 file pointers may repeat. Many records pointing to the same long string
   must not multiply memory: limit each name to 4,096 characters and share or
   cap total name memory (limit 64 MiB per set). Without a terminator inside
   the file, the name is an error for that member.
6. Assigning groups to files must not cost groups times files: use sorted
   ranges or fill an index table once, skipping indices already assigned.
7. Directory index not below the directory count: list the member without a
   directory and warn.
8. Volumes are opened by constructed names in the set's own directory only.
   The volume number comes from the file and may be up to 65,535: open on
   demand, never by probing all numbers. Volume 0 is an error in v6+.
9. A split chain advances one volume per step and ends when the total is
   reached, when a volume is missing, or at the first volume that does not
   name the member. For v5 the search for the starting volume ends at the
   first missing number.
10. Part sizes must not exceed what is still missing, and each part must lie
    inside its volume.
11. U and P are claims. Never reserve U bytes in advance. Stop as soon as the
    output would exceed U. Deflate cannot expand by more than about 1,032
    times; if U is greater than 1,032 times P plus 1,032, the member is
    corrupt. Apply the caller's output limits on top.
12. A chunk may produce at most 65,536 bytes; stop the decoder there.
13. The attempts of sections 8.4 and 9.2 are bounded: at most two forms, and in
    v5 with flag 2 at most two transforms. Their work counts against the
    caller's limits.
14. Aliases can make a small file list a large total. Count output per member
    extracted, not per content stored.

A set may be larger than 4 GiB, and in v6+ members too: use 64-bit sizes and
offsets for volumes.

## 13. Decisions

| No. | Section | Decision |
|---|---|---|
| D1 | 1.1 | Any major version of 6 or more uses the version 6 layout. |
| D2 | 2 | Stem = name without extension and without the final `1`. |
| D3 | 2 | Which files open a set; `.hdr` wins over an embedded descriptor. |
| D4 | 3.1 | Unknown top bytes; versions 1 to 4 rejected. |
| D5 | 5.2 | Names up to version 16: UTF-8 if valid, else the configured code page, default Windows-1252. |
| D6 | 6.4 | External files are counted, not listed. |
| D7 | 6.5 | A previous link must point to a lower index. |
| D8 | 7 | Components are not parsed; first group in bucket order wins. |
| D9 | 8.1 | Volume flags decide about splits. |
| D10 | 8.2, 8.3 | Tolerances for chunk sizes; one continuous decoder for the sync form. |
| D11 | 8.4 | How the two v5 forms are told apart. |
| D12 | 9.2 | v5 flag 2: plain first, transform only if the MD5 then matches. |
| D13 | 10 | MD5 verified for 0x01005201 too; all-zero MD5 is not checked. |
| D14 | 11 | Path = group / directory / file; no merging of equal paths. |
| D15 | 12 | The limits. |

## 14. Unknowns and gaps

- Versions 32 (InstallShield 2026) on were not available. The layout is assumed, not checked.
- No v5 set with several volumes and an unsplit boundary was found; the tie
  rule in section 8.1 is a guess on the safe side.
- What a media password changes.
- The small number at 0x48 of a v6+ record, bit 4 of the volume flags and the
  four values at descriptor offset 0x36.
- Sync-marker compression under version word 0x01005201 is not excluded
  (section 8.4 covers it).
- Sets larger than 4 GiB were seen only through their headers.

### 14.1 Observed implementation gaps

Faults of published readers. They explain some rules above; do not copy them.

| Reader | Fault |
|---|---|
| unshield | Applies the transform to v5 members with flag 2 and fails. Does not verify the MD5 in 5.2. |
| unshield | Fails when a volume part ends exactly at a chunk boundary (`v52-split`) and when a part has zero length (`v50-split`). |
| unshield | Uses the expanded size as the part size of uncompressed split members. |
| unshield | Does not join split members of 0x01000004 sets. Needs a command line switch for the sync form, and finds blocks by searching for the marker. |
| unshield | Treats an empty member at the end of a volume as "not inside the cabinet" (`v19`). |
| unshield | Trusts offsets, list links and string ends in the header; a cyclic list does not end. Uses 32 bits for remaining sizes. |
| ScummVM | Accepts versions 5 to 13 only. Ignores directories and groups, and merges equal names, keeping the lowest volume. Ignores links. Applies the obfuscation transform after decompression, which works for stored members only. 32-bit sizes. |
| ClamAV | v6+ layout only; handles flags 4, skips everything else, and does not follow links (it skips aliases). |

## 15. Sources

- **unshield**, github.com/twogood/unshield, main branch, December 2026
  (`lib/` and `src/`): layouts, chunked and old compression, obfuscation. Also
  built and used as a black box. MIT licence.
- **ScummVM**, `common/compression/installshield_cab.cpp` (derived from
  unshield): the tail test for the sync form.
- **ClamAV**, `libclamav/ishield.c`: independent names for descriptor and
  record fields.
- **SabreTools.Serialization**, `InstallShieldCabinet` models, which quote
  field names from the i6comp utility: group and component fields, attribute
  values, the password field.
- **unshield-rs**, github.com/H0ttDogg/unshield-rs: only its corpus notes and
  test report (locations and versions of real sets), not its decoder.
- **ext.format.ms-is_cab**, github.com/Mashrien/ext.format.ms-is_cab: a further
  reader, for comparison of volume and link rules.
- **file(1)**, `magic/Magdir/archive`: list of version words.
- RFC 1951 for deflate. It is not restated here.
- Discmaster (discmaster.textfiles.com), one ASUS driver package and one
  archived Sony package: real files.

i6comp itself and InstallShield's own software were not consulted or run.

## 16. Worked examples

### 16.1 A 5.2 pair

`v52-user1`: `_user1.hdr` (4,281 bytes) and `_user1.cab` (1,560 bytes).

- Common header: `49 53 63 28`, version `01 52 00 01` = 0x01005201, major 5; D =
  0x200; S = 0xD74. The `.cab` has S = 0.
- Descriptor at 0x200: file table offset 0xD74, so T = 0xF74. File table size
  0x145: 0xF74 + 0x145 = 0x10B9 = 4,281, the end of the file. Directory count
  1, file count 5.
- At T: `44 01 00 00` (directory 0, name at 0x10B8, empty), then the file
  pointers 0x18, 0x52, 0x8C, 0xC6, 0x100. Their distance is 0x3A.
- Record 0 at 0xF8C begins `00 00 00 00 00 00 00 00 0C 00`: flags 12, invalid.
  Records 1 to 3 likewise.
- Record 4 at 0x1074:
  `3A 01 00 00 | 00 00 | 00 00 | 04 00 | 01 08 00 00 | 18 04 00 00 | 20 00 00 00 | 11 2B 00 00 | 90 BA 00 00 | 00 00 00 00 00 00 00 00 | 00 02 00 00 | 46 E5 88 24 50 37 7D 49 55 BA 7E CF 2B 8C A1 F3`.
  Name at 0xF74 + 0x13A = 0x10AE: `value.shl`. Flags 4, U = 2,049, P = 1,048,
  date 2001-08-17 (0x2B11), time 23:20:32 (0xBA90), data offset 0x200.
- The volume has P bytes at 0x200, to its end at 1,560. They begin `16 04`:
  one chunk of 0x416 = 1,046 bytes. 2 + 1,046 = P.
- Result: 2,049 bytes, MD5 as in the record, CRC-32 96D9A059. The group with
  range 4 to 4 is `English String Tables`, so the path is
  `English String Tables/value.shl`.

A list node: descriptor bucket 1 holds 0x91D; at 0x200 + 0x91D stand
`CF 0C 00 00 39 04 00 00 00 00 00 00`: name at 0xECF (`English Intel 32
Files`), group descriptor at 0x639, no next node. In that descriptor, bytes
0x4C to 0x53 are `03 00 00 00 03 00 00 00`: files 3 to 3 (an invalid record,
so the group is empty).

### 16.2 A 5.0 embedded cabinet

`v50-sync`: `_user1.cab`, 7,546 bytes, version 0x01000004, S = 0x1901, T =
0x1AF9, 1 directory, 5 files. The pointers are 0x18, 0x42, 0x6C, 0x96, 0xC0:
distance **0x2A**. Record 0 at 0x1B11 is
`EA 00 31 FD 00 00 00 00 08 00 ...`: invalid, with a junk name offset.

Record 4 at 0x1BB9:
`EA 00 00 00 | 00 00 | 00 00 | 04 00 | 83 02 00 00 | 84 01 00 00 | 20 00 00 00 | 51 23 00 00 | 06 75 00 00 | 00 00 00 00 00 00 00 00 | F6 1B 00 00`.
Name at 0x1BE3 `value.shl`, U = 643, P = 388, 1997-10-17 14:40:12, data at
0x1BF6 to the end of the file. The data ends `00 00 00 FF FF` and is decoded
by section 8.3. Result: CRC-32 CEC21998, starting `[Data]`, CR LF,
`TITLE_MAIN=SchizoPing!`.

### 16.3 v6+ records

Version 7 (`v7`), record 10 at 0x1E18 (T = 0x1AAA, record offset 8, 10 times
0x57):
`04 00 | FF 00 00 00 00 00 00 00 | B5 00 00 00 00 00 00 00 | 00 02 00 00 00 00 00 00 | C3 B6 58 C6 70 8F 26 73 01 27 35 49 E5 2F F7 3D | 00 (16 times) | 53 09 00 00 | 00 00 | 80 00 00 00 | 08 2F | 55 82 | 01 00 00 00 | 00 (8 times) | 00 | 01 00`:
`license.txt`, U = 255, P = 181, offset 0x200, volume 1, no links.

Version 17 (`v17`), record 5: `04 00`, U = 37, P = 41, offset 0x98B, name offset
0xD1E. T = 0x2DF6, so the name is at 0x3B14: `46 00 6F 00 6E 00 74 00 44 00 61
00 74 00 61 00 ...`, `FontData.ini` in UTF-16LE.

Code page 932 (`v12-cp932`), record 123: name bytes
`82 A8 93 C7 82 DD 82 AD 82 BE 82 B3 82 A2 2E 74 78 74`, in Japanese
"please read" followed by `.txt` (U+304A U+8AAD U+307F U+304F U+3060 U+3055
U+3044).

### 16.4 Split members

`v52-split`, member 3, `License.txt`, flags 5, U = 20,650, P = 7,752, record
offset 512. Volume 5 has flags 2, last index 3 and last part offset 512, stored
size 3,717. Volume 6 has flags 1, first index 3 and first part offset 512,
stored size 4,035. 3,717 + 4,035 = 7,752. The chunks have N = 3,715, 3,896 and
135 and expand to 10,240, 10,240 and 170 bytes. The first chunk ends exactly
with volume 5. CRC-32 20EC06A2.

`v50-split`, volume headers from 0x08 (flags) on:

| Volume | Flags | First, last index | First part (offset, expanded, stored) | Last part |
|--:|--:|---|---|---|
| 1 | 2 | 0, 0 | 0, 0, 0 | 7,332, 10,303, 0 |
| 2 | 3 | 0, 34 | 512, 10,303, 5,638 | 6,600, 115,161, 86,180 |
| 3 | 1 | 34, 66 | 512, 115,161, 12,151 | 0, 0, 0 |

Volume 1 is 7,332 bytes long, so member 0 (`AYUDA_UK.HLP`) starts at its end
with no bytes. CRC-32 of member 0: C665F1E9; of member 34 (`Pavw_it.hlp`):
1522C86E.

`v6-split-links`, members 30, 149 and 173 are all `ESTW5.ds`, U = 262,144, P =
103,903, flags 5:

| Index | Volume | Link flags | Previous | Next |
|--:|--:|--:|--:|--:|
| 30 | 2 | 2 | 0 | 149 |
| 149 | 6 | 3 | 30 | 173 |
| 173 | 6 | 1 | 149 | 0 |

All three deliver the data of member 30: 14,693 bytes at the end of volume 2
and 89,210 bytes from 512 in volume 3. CRC-32 D71F7894.

## 17. Test vectors

**Obfuscation, bytes only.** Input `00 01 02 03 04 05 06 07` at positions 0 to
7 gives `75 34 F3 B2 70 2F EE AD`. An input of zeros gives `75 74 73 72` at
positions 0 to 3; at positions 68 to 75 it gives `31 30 2F 75 74 73 72 71`
(position 71 starts over). 256 zeros give an output with MD5
`57fff1886af4ced901eac98c4afa952d`.

**Obfuscated and chunked** (version 16, `SWIPEGO.TXT`, U = 12, P = 16):

- stored: `ED D1 E1 04 34 0A 08 66 62 38 2A 2C 62 1E 95 E9`
- deobfuscated: `0E 00 0B 71 74 F2 71 E5 E5 72 F5 73 E1 E5 02 00`
- result: `TABLE`, CR LF, `END`, CR LF; CRC-32 998682EA, MD5
  `8bd03c5e3e7c3795ba22e201a770ba5e`

**Obfuscated and chunked, past position 71** (version 7, `pref.ini`, U = 101, P =
76):

- stored:
  `fcd1e31165e8989c01988a8cbc3da70602d9dba6d4d8295244c8fa57ee54f47d1c5cedd9f5135d59c46180a2056e2501b229d53a58c7dfd1484c7a1425cb5c808a323c267379ce061a04c5c5`
- deobfuscated:
  `4a008b2e284a4d4b2d4acd4b4e2d8ee5e5f271c92c2e29ca4c2eb185b2432a0b5241ece0e48cfcfc1c042bb208c10e06a90ecec82f4f4cca2f2db135004a241697b838b965e680f4f2720100`
- result: CRC-32 84A3AF26, MD5 `cedad4fd8c81077f721c9c0e31cca76a`, text
  starting `[preferences]`

**Sync form** (synthetic, two blocks, 38 bytes):
`4acb2c2a2e5148cac94fced65300000000ffff2a4e4dcecf4b5148cac94fced603000000ffff`
gives the 26 bytes `first block. second block.`

**Sync form with the marker inside a stored block** (synthetic, 16 bytes):
`000600f9ff410000ffff42000000ffff` gives `41 00 00 FF FF 42`. A reader that cuts
at the marker fails here.

**Chunked form** (synthetic, two chunks, 34 bytes):
`0f004bcb2c2a2e5148cac94fced65300000f002b4e4dcecf4b5148cac94fced60300` gives
`first block. second block.`

**Real sets.** 26 small sets covering the versions of section 1.1 are kept
outside this repository, in the sample repository's
`corpus/installshield/cabinet/`, with sizes and CRC-32 of 401 members
(`MANIFEST.tsv`) and their origin (`SOURCES-NOTE.md`). The set names used in
this document are the directory names there.

## 18. Clean-room feedback

Written by the implementer, who worked from this document and the specimens
only. The specimens confirmed every rule they exercise: all 401 members of the
26 sets have the size, CRC-32 and, where stored, the MD5 expected. Below are
the points where the text left a choice, or where the reader departs from it.

- **Ending the sync form (8.3).** A decoder that insists on a final block can
  be used unchanged: a sync flush leaves the stream at a byte boundary, so
  appending an empty final stored block (`01 00 00 FF FF`) to the P bytes
  completes it.
- **Missing volumes in version 5 (8.1, 12 item 8).** Ending the search at the
  first missing number would lose the members of every later volume, although
  their index ranges are readable. The reader looks up to eight numbers past a
  gap. In version 6 and later it also asks for each volume that a record names.
- **A missing first part (8.1).** If the lowest version 5 volume that covers a
  member marks it as continued from the previous volume, its start is missing
  and the member fails. If the missing volume held none of its bytes and the
  next volume carries only bit 1, the member can still be read whole.
- **Look-alike volumes (2).** `data11.cab` is volume 11 of the stem `data` or
  volume 1 of the stem `data1`. A file numbered 2 or higher that has a file
  list of its own is not taken for a volume.
- **Repeated version 5 pointers (12 items 3 and 5).** Genuine records do not
  overlap, so the reader requires the pointers and as many whole records to fit
  into the header file. That bounds the count for repeated pointers too.
- **Names (5.2, 11).** The library has no code page setting, so names that are
  not UTF-8 are always read as Windows-1252. Its path rules also replace `:` and
  control characters by `_`, including C1 controls from unassigned bytes, so
  two such names can become equal. Equal paths are listed as they are, in index
  order; the command-line tool makes them unique when it extracts.
- **External files (6.4).** Every set of version 6 or later has some, so their
  number is reported only if nothing else is listed.
- **Warnings.** Harmless oddities are accepted silently: unknown flag bits,
  chunks of unusual size, unused bytes in a chunk, and sizes of an alias that
  differ from the owner's. Damaged groups, folders, names and records, volumes
  of another version and missing volumes are reported.
- **MD5 mismatches (10).** The member is left out and reported. The library has
  no way to hand out data known to be damaged.
