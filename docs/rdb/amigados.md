# AmigaDOS volumes on hard disks (OFS, FFS), read-only

Format specification for clean-room implementation. This document
describes the AmigaDOS file systems, the Original File System (OFS) and
the Fast File System (FFS) with their international, directory-cache and
long-name variants, for volumes of **any size and block size**. It
assumes that a reader for floppy images exists and says what must
change:

- what differs from an 880 KB floppy (section 2);
- the boot block and which type counts (section 3);
- how a reader that holds only the volume's bytes finds block size and
  root block (section 4);
- the root block, directories, headers, file data (sections 5 to 8);
- long names, `DOS\6` and `DOS\7` (section 9), directory caches
  (section 10), links (section 11), dates, protection bits and text
  (section 12);
- what the reader yields, worked examples, test vectors, gaps, decisions
  and safety requirements (sections 13 to 19).

Partition tables are specified in [`rdb.md`](rdb.md).

The document contains no program code and no pseudo-code.

## 1. How to read this document

### 1.1 Provenance

- The layout is described from the article "Low Level Differences
  Between FFS and the ROM Filing System" by Steve Beats (Amiga Mail,
  Commodore), from Laurent Clévy's description of the ADF format, and
  from "DCFS and LNFS Low Level Data Structures" by Olaf Barthel. Where
  these are silent, open implementations were read for facts only. All
  are listed in [`README.md`](README.md).
- The root block calculation was also measured in the machine code of
  two versions of Commodore's file system (39.27 and 45.16), taken from
  the `LSEG` lists of real disks.
- Every rule was checked with a throwaway reader written by the
  specification's author (kept outside the repository; not part of the
  specification) on 15 volumes from real or emulated Amigas, 6 volumes
  of ADFlib's test disk, and 27 crafted volumes. For the volumes marked
  so in section 15, its result was compared with that of amitools, file
  by file, by SHA-256.
- Images: QUANTUM, TOASTER, M68KOS, AF1, AF14 and A590 as in `rdb.md`;
  bare hardfiles OS39, OS113, BREATH, BRAIN, WORMS, BURNOUT, EXODUS and
  MYST; the floppies `cache_crash.adf` and `test_link_chains.adf` of
  ADFlib's test data. Sizes and digests are in the index.

### 1.2 Evidence labels

- **CONFIRMED**: observed on all real volumes that have the feature.
- **CRAFTED**: observed only on volumes made by amitools.
- **REFERENCE-ONLY**: stated by, or deduced from, the sources; not
  observed.
- **INFERRED**: deduced, unconfirmed.
- **DECISION**: chosen by this specification (listed in section 17).

A statement without a label in sections 5 to 8 is CONFIRMED for 512-byte
blocks and for the 1024-byte blocks of M68KOS, and CRAFTED for 2048 to
32,768 bytes.

### 1.3 Terms and conventions

| Term | Meaning |
|:--|:--|
| **L** | Number of bytes of the volume as handed to the reader. May be more or less than the partition had. |
| **BS** | Block size: 512, 1024, 2048, 4096, 8192, 16,384 or 32,768 bytes. |
| **N** | Number of blocks of the volume. |
| **R** | Number of reserved blocks at the start, usually 2. |
| **T** | Number of entries of a hash or pointer table: BS ÷ 4 − 56. |
| block *n* | Bytes *n* × BS to *n* × BS + BS − 1. Numbers count from the **first byte of the volume**, the reserved blocks included, in units of BS. |
| E − *k* | An offset counted back from the end of the block: byte BS − *k*. |
| header | The block that describes one file, directory or link. |

All integers are **big-endian** and 32 bits wide unless stated. Block
number 0 means "none". BSTR: a length byte followed by the characters.
Numbers are decimal unless prefixed `0x`.

## 2. What differs from a floppy

| Subject | Floppy (880 KB or 1.76 MB) | Hard disk volume |
|:--|:--|:--|
| Block size | 512 | 512 to 32,768 |
| Root block | 880 or 1760 | computed or searched (section 4) |
| Reserved blocks | 2 | any number from 1; normally 2 |
| Table entries | 72 | BS ÷ 4 − 56 |
| Fields after the table | fixed offsets such as 432 or 508 | fixed distances from the **end** of the block |
| Extension blocks | few | thousands per file |
| Directory depth, hash chains | short | limits must allow real trees (dozens of levels, chains of dozens) |
| Root number in the boot block (offset 8) | often right | 0 or garbage |
| Length of data | known sizes | a few sectors more than N × BS are common |
| Variants | mostly `DOS\0` to `DOS\3` | all, and long names |

The current reader (`src/formats/amiga/adf.rs` at the time of writing)
has these limits, each of which this document lifts:

- BS is 512 and T is 72 throughout; all offsets count from the start of
  the block. It accepts root blocks only with table size 72.
- It looks for the root at L ÷ 1024 rounded up and down, at the number
  given in the boot block, at 880 and at 1760. That finds the root of a
  volume with 512-byte blocks and R = 2 whose size is exact. It misses
  R of 4 and more, all larger block sizes, and volumes with trailing
  sectors that move the middle (BRAIN: root 3296, middle 3297).
- `DOS\6` and `DOS\7` are rejected; `muF` types are not known.
- Links are dropped silently; comments and protection bits are not read.
- The header of an OFS data block is not checked.
- Directories deeper than 32 levels are not read.

## 3. The boot block

The first R blocks are reserved. The first sector starts with:

| Offset | Field |
|--:|:--|
| 0 | the volume's DosType, `44 4f 53 xx` |
| 4 | checksum of the boot code; irrelevant on hard disks |
| 8 | number of the root block, historically |

- **The DosType in the volume decides** how the volume is read. The
  type in the partition table selects the handler to load and serves as
  the default when formatting. CONFIRMED: AF1 is a partition of type
  `DOS\3` that holds a `DOS\1` volume. (The article of section 1.1
  suggests the partition's type if the first cylinder is damaged. A
  reader holding only the volume cannot do that, and one that can does
  not need it; DECISION.)
- The rest of the first two blocks is arbitrary: zeros, the boot code of
  a floppy, or the DosType repeated over the whole block (QUANTUM). The
  checksum at 4 is not checked.
- The long at offset 8 is of no use on hard disks: it is 0 on most of
  the volumes examined and a copy of the DosType on QUANTUM and OS113.
  It is **not used** (DECISION).

| Type | Data blocks | Names hashed | Directory cache | Header layout |
|:--|:--|:--|:--|:--|
| `DOS\0` | OFS | plain | no | short |
| `DOS\1` | FFS | plain | no | short |
| `DOS\2` | OFS | international | no | short |
| `DOS\3` | FFS | international | no | short |
| `DOS\4` | OFS | international | yes | short |
| `DOS\5` | FFS | international | yes | short |
| `DOS\6` | OFS | international | no | long (section 9) |
| `DOS\7` | FFS | international | no | long (section 9) |

`muF\0` to `muF\5` (`6d 75 46 0x`) are the multi-user versions of
`DOS\0` to `DOS\5`, and `muFS` (`6d 75 46 53`) is that of FFS
international. They have the same layout (REFERENCE-ONLY; the Linux driver
reads `DOS\3` volumes relabelled `muF\3` and `muFS`). An odd last
byte means FFS throughout; `muFS` is odd as well.

**Uninitialised volumes.** A partition that was never formatted holds
zeros or remains of earlier data. A partition that was only prepared can
have a DosType in block 0 and no root block (first partition of the
unformatted A590). Neither is an AmigaDOS volume for this reader: it
does not claim them, and they stay plain entries.

## 4. Block size and root block

### 4.1 Where the file system puts the root

With the values of the partition's DosEnvec (`rdb.md`, section 6.1):

- BS = `SizeBlock` × 4 × `SectorPerBlock`
- N = (number of cylinders × `Surfaces` × `BlocksPerTrack`) ÷
  `SectorPerBlock`, rounded down, dividing **after** the multiplication
- R = `Reserved`
- **root block = (R + N − 1) ÷ 2, rounded down**

`PreAlloc` plays no part. CONFIRMED on all real volumes and in the
machine code of versions 39.27 and 45.16.

The article of section 1.1 gives the root as half the difference of the
last and the first usable block. That number counts from the first
usable block, not from the start of the volume; adding R gives the rule
above. For a floppy: (1759 − 2) ÷ 2 = 878, plus 2 = 880.

### 4.2 Recognition from the bytes alone

Usually the reader has the volume's bytes and nothing else. BS and the
root can then be found reliably, because a root block states its own
table size, which is different for every BS.

**Step 1, signature.** Bytes 0 to 3 are one of the types of section 3.
Without it the data is not claimed, and no search is made.

**Step 2, a root block.** The block of size BS at number *n* is a
*possible root* when all hold:

| Test | Value |
|:--|:--|
| long at 0 | 2 |
| long at 12 | exactly BS ÷ 4 − 56 |
| long at E − 4 | 1 |
| sum of all BS ÷ 4 longs | 0 modulo 2^32 |
| byte at E − 80 (name length) | 1 to 30 |
| position | *n* ≥ 1 and the whole block inside the data |

**Step 3, evidence that it is in use.** A possible root may be the
remains of an earlier format. It is *accepted* when its contents agree
with the rest of the volume. Take every non-zero entry *p* of its table.
An entry is *good* if block *p* lies inside the data, its long at 0 is
2, its long at 4 is *p*, its long at E − 12 is *n*, and its longs add up
to 0; otherwise it is *bad*.

- If there are entries: accepted when at least one is good and the good
  are not fewer than the bad.
- If the table is empty: accepted when the first bitmap block (long at
  E − 196) is non-zero, lies inside the data, and its longs add up to 0.

**Step 4, where to look.** For each BS from 512 upwards, with
N′ = L ÷ BS rounded down, try the numbers (N′ + 1) ÷ 2, N′ ÷ 2,
N′ ÷ 2 − 1 and (N′ + 1) ÷ 2 + 1, all rounded down. The first accepted
block is the root. These cover R from 1 to 4 and a few surplus sectors.

**Step 5, full search.** If step 4 finds nothing, look at every multiple
of 512 bytes for a possible root of every BS that divides the position.
Among the accepted ones take the one closest to L ÷ 2; at equal distance
the first. If there is none, the data is not an AmigaDOS volume.

Step 5 is needed for larger R, for a partition cut at the end of an
image, and for hardfiles with much trailing data. Looking only at the
long at 0 rejects nearly every position at once.

Results (all CONFIRMED or CRAFTED as the volumes are):

- Step 4 finds the right root on all formatted volumes of section 15
  except `R16` and `R63` of `reserved.hdf`, and the volume cut by the
  end of data; step 5 finds it on these.
- On nearly every volume exactly one block passes step 2, whatever BS is
  tried. Two others were seen: a remainder of an earlier format in the
  A590 images (volume `EmptyOFS`, at partition byte 1,327,104), and one
  in AMIX. Step 3 rejects both. In the formatted A590 the true root is
  chosen although the remainder is still there.
- Without step 3 the unformatted A590 would show a volume that does not
  exist.
- A whole disk image with an `RDSK` block fails step 1, since block 0
  does not start with a DosType.

An accepted root is checksummed and agrees with its files, so it takes
precedence over formats known by a short signature. With 512-byte blocks
and R = 2, byte 1024 is the first data block, and a file that starts `BD`,
`D2 D7` or `H+` looks like a Macintosh volume there (CRAFTED). Volumes
with a checked superblock or label (UFS, BFS, NeXT, ISO 9660, UDF) come
first, since they can leave the boot block of an earlier format alone
(DECISION).

If the reader is told BS and R, it tries section 4.1 first, with
N′ and with the partition's full size, and still applies steps 2 and 3
(optional).

### 4.3 The volume's extent

N is taken as L ÷ BS, rounded down. A block number is valid when it is
at least 1 and less than N. The rule "at least R" is not enforced, as R
is unknown.

## 5. The root block

| Offset | Field | Notes |
|--:|:--|:--|
| 0 | type | 2 |
| 4 | own number | 0 |
| 8 | | 0 |
| 12 | table size | T |
| 16 | | 0 |
| 20 | checksum | all longs of the block add up to 0 modulo 2^32 |
| 24 | hash table, T longs | section 6 |
| E − 200 | bitmap valid | −1 valid, 0 not (volume was not closed properly) |
| E − 196 | 25 bitmap block numbers | the first 0 ends the list |
| E − 96 | first bitmap extension block | 0 if none |
| E − 92 | date of the last change to the root directory | three longs, section 12.1 |
| E − 80 | volume name | BSTR, at most 30 characters |
| E − 40 | date of the last change to the volume | |
| E − 28 | date of creation | |
| E − 16 | | 0; the DosType again on long-name volumes |
| E − 8 | first directory cache block | only meaningful for types 4 and 5 |
| E − 4 | secondary type | 1 |

- A volume whose bitmap is not valid is read as usual. The bitmap is not
  needed for reading.
- E − 8 is **not zero** on many volumes without a cache: on the A590
  volumes and on six of the bare hardfiles it is the root's number plus
  1, which there is the first bitmap block. It is ignored unless the
  type is 4 or 5, and may be ignored then too.
- Bitmap blocks begin with a checksum long, so their longs also add up
  to 0. Bitmap extension blocks have BS ÷ 4 − 1 block numbers and the
  number of the next extension at E − 4, and **no** checksum. The
  article says that the earliest file system used the 25 entries in
  reverse order. No volume seen does (first entry non-zero on all,
  including old floppies); if one exists and is empty, step 3 of section
  4.2 does not accept it.

## 6. Directories

### 6.1 The hash table

A directory (root or other) has T slots. A slot holds the number of the
first header whose name hashes to it, or 0. Headers in the same slot
are linked through their hash chain field (E − 16). To list a directory,
follow the chain of every slot from 0 to T − 1.

**The slot of a name.** Start with the length of the name in bytes. For
each character in turn, multiply the value by 13, add the upper-case
code of the character, and keep the lowest 11 bits. The slot is the
remainder of the final value divided by T.

Upper case means: codes 97 to 122 are lowered by 32. In the
international types (all but `DOS\0`, `DOS\1` and their `muF` versions)
codes 224 to 254 other than 247 are lowered by 32 too.

Listing a directory does not need the hash. It is a check: a name in the
wrong slot shows a damaged volume or a wrong idea of the layout (section
9.3). CONFIRMED: all names of all volumes hash to their slots.

With T above 2048 (BS of 16,384 and 32,768) the slots from 2048 on are
always empty, since the value has 11 bits.

| Name | Value before division | T = 72 | 200 | 968 | 8136 |
|:--|--:|--:|--:|--:|--:|
| `hello`, `Hello` | 793 | 1 | 193 | 793 | 793 |
| `empty` | 1060 | 52 | 60 | 92 | 1060 |
| `Dir` | 682 | 34 | 82 | 682 | 682 |
| `S` | 96 | 24 | 96 | 96 | 96 |
| `startup-sequence` | 337 | 49 | 137 | 337 | 337 |
| `e9 74 e9` (`été`), plain | 189 | 45 | 189 | 189 | 189 |
| `e9 74 e9`, international | 893 | 29 | 93 | 893 | 893 |

For `hello`: 5; 137; 1850; 1598; 370; 793. The table agrees with
amitools.

### 6.2 Headers

| Offset | Field | File | Directory | Links |
|--:|:--|:--|:--|:--|
| 0 | type | 2 | 2 | 2 |
| 4 | own number | yes | yes | yes |
| 8 | number of pointers in this block | set by some writers | 0 | 0 |
| 12 | | not needed | not needed | 0 |
| 16 | first data block | yes | 0 | 0 |
| 20 | checksum | yes | yes | yes |
| 24 | table, T longs | data pointers | hash table | target text of a soft link |
| E − 196 | owner (16 bits), group (16 bits) | yes | yes | yes |
| E − 192 | protection bits | yes | yes | yes |
| E − 188 | size in bytes | yes | 0 | 0 |
| E − 184 | comment, BSTR, at most 79 | short layout only | same | same |
| E − 92 | date, three longs | short layout only | same | same |
| E − 80 | name, BSTR, at most 30 | short layout only | same | same |
| E − 44 | real entry | 0 | 0 | target of a hard link |
| E − 40 | next link | first hard link to this entry | same | next hard link |
| E − 16 | hash chain | yes | yes | yes |
| E − 12 | parent directory | yes | yes | yes |
| E − 8 | extension | first extension block | cache block | 0 |
| E − 4 | secondary type | −3 | 2 | below |

Secondary types: 1 root, 2 directory, 3 soft link, 4 hard link to a
directory, −3 file, −4 hard link to a file.

Checks on a header reached from a table slot or chain:

- type 2, own number equal to the number it was reached by, checksum
  right, a known secondary type other than 1. If one fails, the entry is
  skipped with a warning, and so is the rest of its chain (DECISION).
- The parent should be the directory being listed. A different parent
  is reported and the entry is listed (DECISION).
- A header number met a second time in the whole volume is not listed
  again, and its chain ends there.
- A name of length 0, or longer than the layout allows, is reported; it
  is cut to the allowed length, or replaced by the block number if empty.

FFS keeps chains in ascending block order, OFS puts new entries first.
The order has no meaning to a reader.

## 7. File data: FFS

- The size at E − 188 is an **unsigned** 32-bit number; files up to
  4 GiB − 1 byte are possible.
- The table holds the numbers of the data blocks **backwards**: the
  first data block is in the last entry (E − 204), the second in the one
  before (E − 208), and so on down to offset 24.
- After T blocks the list goes on in an extension block (E − 8), whose
  table is filled in the same way.
- Every data block is BS bytes of file data; the last is used as far as
  the size says. The number of data blocks is size ÷ BS, rounded up.
- A file of size 0 has no data blocks.
- There are no holes. A pointer of 0 before the end is an error.

The extension block:

| Offset | Field |
|--:|:--|
| 0 | 16 |
| 4 | own number |
| 8 | number of pointers in this block |
| 20 | checksum |
| 24 | table, T longs |
| E − 12 | number of the **file header** (not of the previous extension) |
| E − 8 | next extension block, or 0 |
| E − 4 | −3 |

The pointer count at offset 8 is not relied on; the size decides how
many pointers are used (DECISION). Pointers beyond that number, and an
extension block beyond the last one needed, may exist and are ignored: the
Linux driver leaves up to nine pointers to unused blocks in the header of
a small OFS file, counted in the field at offset 8 (CONFIRMED on
`linux-affs.hdf` of `testdata/rdb/`).

An extension block that occurs twice in one file means a damaged file. The
tests of the table above do **not** find this: an extension block whose
`next` field holds its own number has the right type, own number, file
header and checksum, and would deliver the same data again.

| BS | T | FFS bytes per table | OFS bytes per block | OFS bytes per table |
|--:|--:|--:|--:|--:|
| 512 | 72 | 36,864 | 488 | 35,136 |
| 1024 | 200 | 204,800 | 1000 | 200,000 |
| 2048 | 456 | 933,888 | 2024 | 922,944 |
| 4096 | 968 | 3,964,928 | 4072 | 3,941,696 |
| 8192 | 1992 | 16,318,464 | 8168 | 16,270,656 |
| 16,384 | 4040 | 66,191,360 | 16,360 | 66,094,400 |
| 32,768 | 8136 | 266,600,448 | 32,744 | 266,405,184 |

## 8. File data: OFS

The pointers are the same as in FFS, but every data block begins with a
header of 24 bytes:

| Offset | Field |
|--:|:--|
| 0 | 8 |
| 4 | number of the file header |
| 8 | number of the block within the file, from **1** |
| 12 | bytes of file data in this block |
| 16 | next data block, or 0 |
| 20 | checksum, all longs of the block |
| 24 | data, at most BS − 24 bytes |

- Every block but the last is full.
- The reader takes the pointers of the table, not the chain at 16, and
  derives the length from the file size. It compares type, file header
  number, sequence number and checksum. A mismatch means a damaged file:
  the data is still delivered, with a warning (DECISION).
- On volumes of type 6 the data blocks are the same (CRAFTED).

OFS on hard disks was limited to about 53 MB in early versions, by an
error that wrote over the bitmap extension number. It does not affect
reading.

## 9. Long names: `DOS\6` and `DOS\7`

### 9.1 Layout

The type of the data blocks is that of OFS (6) or FFS (7). Names are
always hashed in the international way. There is no variant with a
directory cache. Root block, table, extension blocks and data blocks are
unchanged, but headers of files, directories and links differ between
E − 184 and E − 48:

| Offset | Field |
|--:|:--|
| E − 184 | name and comment, 112 bytes |
| E − 72 | number of the comment block, or 0 |
| E − 60 | date, three longs |

All other fields of section 6.2, those before E − 184 and those from
E − 44 on, stay where they are.

- The 112 bytes hold the name as a BSTR and **directly after its last
  character** the comment as a second BSTR. Nothing aligns the second.
- A name has at most 107 characters (the limit of the operating system).
  amitools can write up to 110; a reader accepts what fits (DECISION).
- If name and comment together are longer than 110 characters, the
  second length byte is 0 and the comment is in a block of its own.

The comment block:

| Offset | Field |
|--:|:--|
| 0 | 64 |
| 4 | own number |
| 8 | number of the header it belongs to |
| 20 | checksum |
| 24 | comment, BSTR, at most 79 |

The comment block is used only when the inline comment is empty and its
number is not 0. If it fails one of the checks (type, both numbers,
checksum), the entry is listed without comment, with a warning.

The volume name in the root block stays at E − 80 with at most 30
characters. The root block has two more fields: E − 44, number of blocks
in use, and E − 16, the DosType again (`44 4f 53 06` or `..07`).

All of this is CRAFTED and REFERENCE-ONLY: no long-name volume written
by an Amiga was available.

### 9.2 Which block sizes

The published text shows only 512-byte blocks. amitools applies the
distances from the end of the block to the other sizes, as everywhere
else in the format, and so does this document (CRAFTED).

### 9.3 Volumes that say `DOS\6` and are not

`cache_crash.adf`, a floppy image of 1997, has `DOS\6` in its boot block
and headers in the **short** layout, years before long names existed.
Its root block has 0 at E − 16. Read with the long layout it gives names
that are wrong. Rule for types 6 and 7 (DECISION):

1. If the long at E − 16 of the root is `DOS\6` or `DOS\7`, the layout is
   long.
2. Otherwise take the first 16 headers reachable from the root's table,
   read their names in both layouts, and count for each layout how many
   non-empty names hash to the slot they are in. The layout with more
   wins; at a tie it is the long one.

On `cache_crash.adf` this gives the short layout and the names
`MOON.GIF` and `français`, each in its slot.

## 10. Directory caches: `DOS\4` and `DOS\5`

Each directory has in addition a list of cache blocks that repeat the
names, sizes and dates of its entries. The list starts at E − 8 of the
root or directory header.

| Offset | Field |
|--:|:--|
| 0 | 33 (32 in an early revision) |
| 4 | own number |
| 8 | number of the directory |
| 12 | number of records |
| 16 | next cache block, or 0 |
| 20 | checksum |
| 24 | records |

The cache repeats what the hash table and the headers say, and may be
out of date. The reader **ignores it** (DECISION) and reads the volume
like `DOS\2` or `DOS\3`. CONFIRMED on the two cache volumes of A590.

## 11. Links

### 11.1 Hard links

- A hard link has its own header with its own name, comment, date and
  protection bits, and secondary type −4 (to a file) or 4 (to a
  directory). Its size field is 0.
- E − 44 is the number of the header of the **real object**. A link made
  to another link also points to the real object, never to the link
  (CONFIRMED on `test_link_chains.adf`: three generations of links to
  block 887 all have 887 there).
- E − 40 of the real object is the first of the links to it; E − 40 of
  each link is the next, newest first. The list is needed for deleting
  only. If the real object is deleted, a link takes its place and
  becomes a file or directory.

Reading a link to a file: check that E − 44 is a valid number, that the
block there passes the checks of a header, and that its secondary type
is −3. The contents and size are those of the real file. If the target
is itself a link, or anything else, the link is broken: report it and
yield no contents. One step is enough, so there can be no cycle.

A link to a directory can point to a directory that contains it. It is
**not followed**.

### 11.2 Soft links

A soft link (secondary type 3) has its target as text at offset 24,
ended by a zero byte or by E − 200.

Resolution, for a reader that shows targets:

- The path is relative to the directory that **contains the link**.
- `/` between names separates directories. A `/` at the start, or after
  another `/`, means the **parent** directory: `/dir1/x` in the
  directory `sl` is `dir1/x` beside `sl` (CONFIRMED by the target texts
  on `test_link_chains.adf`).
- `:` at the start means the root of the same volume; `Name:` a volume,
  device or assigned directory, which may be another one.
- Names are compared without regard to case, by the rule of the hash.
- Soft links can point to soft links, and can form cycles.

DECISION: soft links are not followed. Their target text is metadata.

## 12. Dates, protection bits, text

### 12.1 Dates

Three longs: days since 1 January 1978, minutes since midnight, and
ticks of 1/50 second. Local time without time zone. Valid when minutes
are below 1440 and ticks below 3000; otherwise the entry has no date.
Days are untrusted; a date beyond the year 9999 counts as invalid.

QUANTUM's root: 0x112F = 4399 days, 0x3D0 = 976 minutes, 0x83A = 2106
ticks: 17 January 1990, 16:16:42.

### 12.2 Protection bits

| Bit | Letter | Meaning when set |
|--:|:--|:--|
| 0 | D | deleting is **denied** |
| 1 | E | executing is **denied** |
| 2 | W | writing is **denied** |
| 3 | R | reading is **denied** |
| 4 | A | archived |
| 5 | P | pure |
| 6 | S | script |
| 7 | H | hold |
| 8 to 11 | | group: delete, execute, write, read **allowed** |
| 12 to 15 | | others: delete, execute, write, read **allowed** |
| 31 | | set user identifier (multi-user systems) |

The four owner bits are inverted, the others are not. The value 0 is the
normal one, `----rwed`. A reader delivers a file whose R bit denies
reading. Bits 8 to 31 are REFERENCE-ONLY, and other bits above 15 occur:
OS39 has a file with the value 0x073A0000. Unknown bits are ignored.

### 12.3 Text

Names, comments and link targets are ISO 8859-1. `/` and `:` cannot
occur in a name written by the system. If one does, it must not create a
path level; the existing reader's replacement by `_` is kept for `/`
(DECISION). Two names in a directory that differ only in case cannot be
made by the system; if they occur both are listed.

## 13. What the reader yields

DECISIONS, except where a section is named:

1. One entry per file, with its path from the root, size, date and
   contents. The volume name is not part of the path.
2. One entry per hard link to a file, with the link's own path and date
   and the contents of the real file, as for the UFS reader of this
   repository.
3. Hard links to directories and soft links yield no entries. Their
   number is reported, not each one.
4. Empty directories are treated as by the repository's other readers.
5. Comment, protection bits (as `hsparwed` letters) and the volume name
   are metadata where the interface has room for them.
6. A file with a damaged table or extension chain is reported, not
   delivered shortened. This includes files that lie partly beyond the
   end of a cut image.
7. An accepted volume with an empty root yields an empty container.
8. A volume of 1760 to 1848 or 3520 to 3696 blocks of 512 bytes, or whose
   root is block 880 or 1760 of 512 bytes, cannot be told from a floppy by
   its bytes. This repository's reader treats it like a floppy, as before:
   links are not listed and a damaged file is delivered up to the damage.

## 14. Worked examples

### 14.1 QUANTUM: a 40 MB volume

L = 41,896,960. BS 512: N = 81,830; root (2 + 81,830 − 1) ÷ 2 = 40,915.
In step 4, (81,830 + 1) ÷ 2 = 40,915, the first number tried. Block
40,915 (volume byte 20,948,480):

```
     0  00 00 00 02 00 00 00 00 00 00 00 00 00 00 00 48
    16  00 00 00 00 2c ae f3 6d 00 00 00 00 00 00 9f d4
    32  00 00 9f d7 00 00 00 00 00 00 a0 0e 00 00 9f b5
   ...
   304  00 00 a0 0b 00 00 00 00 ff ff ff ff 00 01 03 38
   320  00 01 03 39 00 01 03 3a 00 01 03 3b 00 01 03 3c
   ...
   400  (zero to 415)
   416  00 00 00 00 00 00 11 2f 00 00 03 d0 00 00 08 3a
   432  09 57 6f 72 6b 62 65 6e 63 68 00 00 00 00 00 00
   448  (zero)
   464  00 00 00 00 00 00 00 00 00 00 11 2f 00 00 03 d0
   480  00 00 0a 4d 00 00 11 22 00 00 03 43 00 00 01 be
   496  00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 01
```

Table size 0x48 = 72 = 512 ÷ 4 − 56; slot 0 empty, slot 1 block 0x9FD4;
bitmap valid (312 = E − 200); first bitmap block 0x10338 = 66,360; no
extension (416 = E − 96); date at 420 = E − 92; name `Workbench`;
created on day 0x1122 = 4386. The table has 41 entries, all good.

### 14.2 M68KOS: 1024-byte blocks

First partition: `SectorPerBlock` 2, size 1,340,080,128. N = 2556
cylinders × 4 × 256 ÷ 2 = 1,308,672; root (2 + 1,308,672 − 1) ÷ 2 =
654,336, at partition byte 670,040,064:

```
     0  00 00 00 02 00 00 00 00 00 00 00 00 00 00 00 c8
    16  00 00 00 00 8b 0f 5e 3a 00 00 00 00 00 0b 3a 59
   ...
   816  00 09 fc a6 00 00 00 00 ff ff ff ff 00 09 fc 01
   832  00 09 fc 02 00 09 fc 03 00 09 fc 04 00 09 fc 05
   ...
   928  00 09 fc 1a 00 00 43 8a 00 00 00 f0 00 00 07 82
   944  07 4d 36 38 6b 2d 4f 53 00 00 00 00 00 00 00 00
   ...
  1008  00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 01
```

Table size 0xC8 = 200. The bitmap flag is at 824 = E − 200, the bitmap
extension 0x9FC1A at 928 = E − 96, the name `M68k-OS` at 944 = E − 80.

### 14.3 OFS: a small file with a comment

`types.hdf`, partition `T0` (`DOS\0`), header block 770 of the file
`hello`:

```
     0  00 00 00 02 00 00 03 02 00 00 00 01 00 00 00 00
    16  00 00 03 03 a7 05 aa c7 00 00 00 00 00 00 00 00
   ...
   304  00 00 00 00 00 00 03 03 00 00 00 00 00 00 00 00
   320  00 00 00 00 00 00 00 0c 09 41 20 63 6f 6d 6d 65
   336  6e 74 00 00 00 00 00 00 00 00 00 00 00 00 00 00
   ...
   416  00 00 00 00 00 00 45 e8 00 00 02 d0 00 00 08 66
   432  05 68 65 6c 6c 6f 00 00 00 00 00 00 00 00 00 00
   ...
   464  00 00 00 00 00 00 00 00 00 00 04 b3 00 00 00 00
   496  00 00 00 00 00 00 03 20 00 00 00 00 ff ff ff fd
```

The only pointer, 0x303 = 771, is in the last table entry (308 =
E − 204). Protection 0, size 12, comment `A comment`, name `hello`;
first hard link 0x4B3 = 1203 (472 = E − 40); no chain; parent 0x320 =
800, the root; secondary type −3. Data block 771:

```
     0  00 00 00 08 00 00 03 02 00 00 00 01 00 00 00 0c
    16  00 00 00 00 04 2c 4f 21 48 65 6c 6c 6f 2c 20 52
    32  44 42 21 0a 00 00 00 00 00 00 00 00 00 00 00 00
```

Block 1203 is the hard link `Dir/hard`: size 0, 0x302 = 770 at 468
(E − 44), parent 0x305 = 773, secondary type `ff ff ff fc`. Block 1204
is the soft link `soft`: `44 69 72 2f 62 69 67 00` (`Dir/big`) at 24,
secondary type 3.

(Dates and checksums differ if the image is built again; the kept file
has the bytes shown.)

### 14.4 Long names

`types.hdf`, partition `T7` (`DOS\7`), header block 1186, bytes 320 to
511:

```
   320  00 00 00 00 00 00 00 0c 69 41 5f 66 69 6c 65 5f
   336  6e 61 6d 65 5f 74 68 61 74 5f 69 73 5f 6d 75 63
   ...
   416  5f 31 30 30 5f 62 79 74 65 73 5f 6c 6f 6e 67 5f
   432  78 79 00 00 00 00 00 00 00 00 04 a4 00 00 00 00
   448  00 00 00 00 00 00 45 e8 00 00 02 d0 00 00 08 98
   464  (zero to 495)
   496  00 00 00 00 00 00 03 20 00 00 00 00 ff ff ff fd
```

Name length 0x69 = 105, from 329 to 433; the byte at 434 is the length
of the inline comment, 0; comment block 0x4A4 = 1188 at 440 (E − 72);
date at 452 (E − 60). Block 1188:

```
     0  00 00 00 40 00 00 04 a4 00 00 04 a2 00 00 00 00
    16  00 00 00 00 bc f9 21 98 4f 41 20 63 6f 6d 6d 65
```

Type 64, own number 1188, header 0x4A2 = 1186, comment of 0x4F = 79
characters.

Header block 1189 has an inline comment, bytes 328 to 369:

```
   328  22 53 68 6f 72 74 5f 62 75 74 5f 62 65 79 6f 6e
   344  64 5f 74 68 69 72 74 79 5f 63 68 61 72 61 63 74
   360  65 72 73 06 69 6e 6c 69 6e 65
```

A name of 0x22 = 34 characters, `Short_but_beyond_thirty_characters`, a
second length byte 6 at 363, and `inline`.

## 15. Test vectors

**Manifest digest**: for every regular file (links not counted) make one
line of its path, a zero byte, the SHA-256 of its contents in lower-case
hexadecimal, and a line feed; the path is the raw bytes of the names
joined with `/`, without the volume name. Sort the lines by path as
bytes. The digest is the SHA-256 of all lines.

† marks files kept in `unretro-samples`, `data/corpus/rdb/` (index,
section 4); `manifest.tsv` there lists every file, directory and link
with size, SHA-256 and comment. "min" files have their file contents
zeroed; their digests are those of the zeroed contents and are found in
`manifest.tsv`, not here.

### 15.1 Real volumes

All were compared with amitools and agree.

| Volume | L | BS | N | Root | Files | Dirs | Manifest digest |
|:--|--:|--:|--:|--:|--:|--:|:--|
| QUANTUM `DH0` | 41,896,960 | 512 | 81,830 | 40,915 | 1105 | 87 | `e595927d0376d39aadc5dcdb5f09b3a9ec73da6aca552ff77c72073fd5254674` |
| TOASTER `WB_2.x` | 6,406,144 | 512 | 12,512 | 6256 | 376 | 40 | `30e2ec17014092d05e049b52579ae3ce07bb97ffefaefc9c0ccd649f6de6fb49` |
| TOASTER `Work` | 517,505,024 | 512 | 1,010,752 | 505,376 | 3923 | 220 | `a64ffc02ec03c2b817f4b768dfed4bdb0dc4525af2fbf1b6032d6da475368b18` |
| OS39 | 209,715,200 | 512 | 409,600 | 204,800 | 2685 | 340 | `f313431c96f4f878f907d45cde16c690111839d396bacd5098beb8900ccf6d4e` |
| OS113 | 41,943,040 | 512 | 81,920 | 40,960 | 337 | 30 | `5c15a8887c4dc5ae919d986c5dd7a006e6c50e1542e24bc4e0a3f28af1a1a7d5` |
| M68KOS `M68k-OS` | 1,340,080,128 | 1024 | 1,308,672 | 654,336 | 5134 | 378 | `6883dd5a1af5d1a99848648a954ba6ae6bfa758f511a57eca72bb90b1a717f61` |
| M68KOS `Work` | 806,354,944 | 1024 | 787,456 | 393,728 | 2 | 1 | `91429596c3535d50ee14b6c43ba3685d2dffef32071d45223d57f7145eaac2b5` |
| AF1 `DH0` | 2,883,584 | 512 | 5632 | 2816 | 2 | 1 | `e4a4dfc7e23b37e6d32cb8ca978f2ccd9761cc1fb7cd8a1e73307bc326d4235b` |
| A590 † `OFS` | 3,151,872 | 512 | 6156 | 3078 | 1 | 1 | `78bc433af855f8b8ce490b6bc7a5fabe1cfc1030023a46a1e8229044bdd02024` |
| A590 † `OFS INTL` | 3,151,872 | 512 | 6156 | 3078 | 1 | 1 | `4db67bc8971d25c48a540f983830d4b2c37d9b8e5a893fa3f99bc8946e6f675c` |
| A590 † `OFS DirCache` | 3,151,872 | 512 | 6156 | 3078 | 1 | 1 | `345b654bf3b49d33939f31687f48480bffeb965b389dc0fc53ae54600c9a62a8` |
| A590 † `FFS` | 3,151,872 | 512 | 6156 | 3078 | 1 | 1 | `6b4ed53daee34d90e2e1d66cfcc518580ef0f10dec1575cbc7cb5581bdf74824` |
| A590 † `FFS INTL` | 3,151,872 | 512 | 6156 | 3078 | 1 | 1 | `443b86f129b9896353757ec9cb476c30c40c034ca3fd8a7c7440e182f9cf3a82` |
| A590 † `FFS DirCache` | 5,806,080 | 512 | 11,340 | 5670 | 1 | 1 | `980221ef07de2cd51e988b8e1b3796d578be65cb79975f9e0fbc042f509bab09` |

Bare hardfiles for the root search: WORMS 1280, BURNOUT 3376, EXODUS
10,592, MYST 30,720; and two whose length is not that of the volume:

| Volume | L ÷ 512 | Root | Found by |
|:--|--:|--:|:--|
| BREATH | 1953 | 976 | N′ ÷ 2; the volume has 1952 blocks |
| BRAIN | 6594 | 3296 | N′ ÷ 2 − 1; the volume has 6592 blocks |

### 15.2 Crafted volumes

Every volume of `types.hdf`, `blocksizes.hdf` and `ofs4k.hdf` holds:

| Path | Kind | Size | SHA-256 or target |
|:--|:--|--:|:--|
| `hello` | file, comment `A comment` | 12 | `779f278006e3c97f75d4da55c9ec629559d6b88377a7d1d13cf6e4e23b0241ec` |
| `empty` | file | 0 | `e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855` |
| `Dir/big` | file | 200,000 | `57689ffa7212c8c9540317e5095306f2fafa4f251c08a26fc5ab9c27d2498b66` |
| `Dir/Sub/exact` | file | 4096 | `bbe08866d93e150ba094a648b55a05c67c32fc46d7f5e45d4565a0b2918f533b` |
| `Dir/hard` | hard link to a file | | `hello` |
| `soft` | soft link | | `Dir/big` |
| `Dir/soft2` | soft link | | `:hello` |

Volumes of types 6 and 7 hold two more copies of `hello`: one with a
name of 105 characters and a comment of 79 (in a comment block), and
`Short_but_beyond_thirty_characters` with the comment `inline`.

Manifest digests: types 0 to 5
`17be99dbbbc4afc9f919d10ed1c30ad9fd329d506e6bb99997ff91ac93f1cf5e`,
types 6 and 7
`4e48fbb5e7dda6a522da1ccc8cca36afe622be52793484f2e0f446073350f66b`.

| File † | Volumes | BS | Root |
|:--|:--|--:|--:|
| `types.hdf` | `T0` to `T7`, types 0 to 7, N 1600 | 512 | 800 |
| `blocksizes.hdf` | `B1024` type 3, `L1024` type 7 | 1024 | 2560 |
| | `B2048`, `L2048` | 2048 | 1280 |
| | `B4096`, `L4096` | 4096 | 640 |
| | `B8192`, `L8192` | 8192 | 320 |
| | `B16384`, `L16384` | 16,384 | 160 |
| | `B32768`, `L32768` | 32,768 | 80 |
| `ofs4k.hdf` | `O4K`, type 0, N 1568 | 4096 | 784 |

The next volumes hold only `hello` and `big` (the 200,000 bytes above)
in the root; manifest digest
`11f5f1b162e56f1b6d9203ddafd03fe24c1c91985012ec2270ab5dedcd10c198`.

| File † | Volume | R | N | Root | Found by |
|:--|:--|--:|--:|--:|:--|
| `reserved.hdf` | `R1` | 1 | 1320 | 660 | step 4 |
| | `R4` | 4 | 1353 | 678 | step 4 |
| | `R16` | 16 | 1386 | 700 | step 5 |
| | `R63` | 63 | 1419 | 740 | step 5 |
| `oddtrack.hdf` | `ODD`, 1024-byte blocks on tracks of 63 sectors | 2 | 3181 | 1591 | step 4 |

amitools itself cannot open `oddtrack.hdf`: it divides 63 by 2 first
(section 16). The volume was written on a disk of another geometry with
the same number of blocks and moved.

### 15.3 Negative and derived vectors

| Input | Expected |
|:--|:--|
| A590 not formatted, first partition (`DOS\0`, no root) | not a volume |
| The same, fourth partition (`FFS`), all but its first bytes unchanged, first four bytes set to `DOS\1` | not a volume: the possible root at byte 1,327,104 has two entries, both bad |
| `T0` of `types.hdf`, bytes 0 to 3 zeroed | not a volume |
| `T3` of `types.hdf` cut to 509,632 bytes | root 800 by step 5; the entries whose headers or data lie beyond the end are reported; `hello` and `empty` are delivered |
| `T0`, one byte of data block 771 changed | `hello` delivered as stored, with a warning |
| `T1`, long at 468 (E − 44) of block `Dir/hard` set to its own number, checksum corrected | link reported as broken; no loop |
| `T1`, hash chain (E − 16) of `hello` set to its own number, checksum corrected | every entry once, warning |
| `T1`, extension (E − 8) of the first extension block of `Dir/big` set to its own number, checksum corrected | `Dir/big` reported as damaged; no loop |
| `T1`, size of `hello` set to 0xFFFFFFFF, checksum corrected | `hello` reported as damaged; no allocation of 4 GiB |
| `cache_crash.adf` | `DOS\6` in the boot block, short layout; names `MOON.GIF`, `français` |

All rows were run against a throwaway reader, the one on the broken hard
link on `damaged.hdf` of `testdata/rdb/`.

## 16. Observed implementation gaps

Not to be imitated.

- **amitools** divides `BlocksPerTrack` by `SectorPerBlock` before it
  multiplies, and finds the wrong root when the division has a
  remainder. It limits `SectorPerBlock` to 16. It takes a leading `/` in
  a soft link as the root instead of the parent directory.
- **ADFlib** ignores the number of reserved blocks in the root
  calculation, and reads only 512-byte blocks.
- **Linux** tries the computed root and the block after it; the second
  try is a workaround and is not a rule of the format.
- **The article of section 1.1** labels offset 4 of an OFS data block as
  the block's own number. It is the number of the file header
  (CONFIRMED: every OFS volume). It gives the secondary type of an
  extension block as 16; 16 is the type at offset 0 and the secondary
  type is −3 (CONFIRMED).
- Some descriptions say that the root is always in the middle. With R
  other than 1 and 2, or a length that is not exact, it is not.

## 17. Decisions

| # | Decision | Section |
|--:|:--|:--|
| 1 | The DosType in block 0 is required and decides; the partition's type and the root number in the boot block are not used | 3 |
| 2 | Recognition by steps 1 to 5, including the test that the root agrees with the volume | 4.2 |
| 3 | A bad header ends its chain; a wrong parent is only reported | 6.2 |
| 4 | The size, not the pointer count, decides how many pointers are used | 7 |
| 5 | OFS data with a wrong block header is delivered with a warning | 8 |
| 6 | Long-name layout confirmed by the root block or by hashing | 9.3 |
| 7 | Directory caches ignored | 10 |
| 8 | Hard links to files listed with contents; links to directories and soft links not followed | 11, 13 |
| 9 | Files with a broken table are not delivered shortened, except on volumes of a floppy's size | 13 |
| 10 | An accepted root comes before formats with a short signature | 4.2 |

## 18. Safety requirements

1. Every block number is compared with N before use, and offsets are
   computed in at least 64 bits.
2. **Every** walk is bounded by a visited set or an equivalent count:
   hash chains and directories by one set of header numbers for the
   whole volume, extension blocks by the number the size calls for and
   by the rule that none occurs twice in a file (section 7).
   There are at most N headers.
3. A file's size is checked against the volume before anything is
   allocated: a file needs at least size ÷ BS data blocks, so a size
   above N × BS is an error. Buffers grow with the data read, not with
   the size claimed.
4. Different files, and different entries of one table, may name the
   same data blocks in a crafted volume, so the total delivered can
   exceed L by far. The repository's general limits on total output must
   apply. The same is true of hard links, each of which repeats the
   contents of its target.
5. The full search of step 5 reads 4 bytes per 512 and tests a whole
   block only where these are 2 and the long at 12 fits. The table test
   of step 3 costs up to T blocks of BS bytes per candidate. It is
   limited to 64 candidates per volume; when more pass step 2, those
   closest to L ÷ 2 are tested first (DECISION).
6. Directory depth is limited by the repository's general limit for
   nested directories; a deeper tree is reported as cut. Walking must
   not use the call stack without a limit.
7. Name and comment lengths are bytes from 0 to 255 and are limited to
   their fields before use. In the long layout the second length byte
   may lie at the end of the 112 bytes or beyond them: a name of 111
   characters leaves no room for it, and a longer one is damaged.
8. A soft link target has no length; it is searched for its zero byte
   within E − 200 only.
9. Paths are built from sanitised names; `..`, `.`, empty names, path
   separators and control characters must not reach the file system
   unchecked.

## 19. Open points

1. No long-name volume written by an Amiga was available, and no real
   volume with blocks above 1024 bytes. Both rest on amitools and on
   published text.
2. No volume written by a multi-user file system was seen.
3. No real volume with R other than 2 was seen; the calculation is taken
   from the machine code and from crafted volumes.
4. No file system was run in an emulator for this document.
5. One source gives 65,536 bytes as the largest block size. Commodore's
   versions examined here allow 32,768. A volume with 65,536-byte blocks
   would have T = 16,328 and the same distances from the end of the
   block; a reader may add it to the sizes tried.
