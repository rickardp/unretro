# The long name file system: `DOS\6` and `DOS\7`

Format specification for clean-room implementation. It describes how a
volume of type `DOS\6` (OFS with long names) or `DOS\7` (FFS with long
names) differs from the older types. Everything not mentioned here is as
in `DOS\2` and `DOS\3`: section 6 lists what is unchanged, and
[`ofs-ffs.md`](ofs-ffs.md) describes those structures.

The mode is called LNFS. Olaf Barthel added it to the file system he wrote
for AmigaOS 4 in 2001; the file systems of AmigaOS 3.1.4 and 3.2 have it
too. Older file systems do not know the two types and do not mount the
volumes (AUTHOR; REFERENCE-ONLY for the 3.x versions).

The document contains no program code and no pseudo-code. Sources,
evidence labels and specimens are listed in [`README.md`](README.md).

## 1. Conventions

- All multi-byte integers are big-endian and, unless stated otherwise,
  unsigned 32-bit ("a long").
- **B** is the block size in bytes: 512 on floppies, a larger power of two
  on some hard disk partitions. "B−184" is the byte 184 bytes before the
  end of the block. The fields that differ from the older types are all
  placed relative to the end of the block; for B = 512 the absolute offset
  is given as well.
- Block numbers count blocks of B bytes from the start of the volume.
- A *counted string* is one length byte followed by that many characters,
  with no terminator. Characters are ISO 8859-1.
- *Entry block* means the header block of a directory entry: user
  directory, file, hard link to a file, hard link to a directory, or soft
  link. The root block is not an entry block.

## 2. Recognition

| Bytes 0 to 3 of the volume | Data blocks | Names |
|---|---|---|
| `44 4F 53 06` (`DOS\6`) | OFS (24-byte header, as `DOS\0`) | long, international |
| `44 4F 53 07` (`DOS\7`) | FFS (no header, as `DOS\1`) | long, international |

- The low bit still selects FFS data blocks. The other two bits of the
  last byte are **not** independent flags here: 6 and 7 have the bit that
  means "directory cache" in types 4 and 5, but there is no long name
  variant with a directory cache. A reader must treat 6 and 7 as values of
  their own (AUTHOR; CONFIRMED (crafted)).
- The root block of a long name volume repeats the four signature bytes
  (section 5).
- **DECISION**: the type in the boot block alone selects the entry layout.
  A different value in the root block is not an error for a reader; an
  editor refuses such a volume.

## 3. The entry block

### 3.1 What moved

Only the 136 bytes from B−184 to B−49 are laid out differently. The same
layout is used in all five kinds of entry block. (AUTHOR; CONFIRMED
(Amiga) for directories and files on the LNFS specimens; CONFIRMED
(crafted) for hard and soft links.)

| From the end | B = 512 | Length | `DOS\0` to `DOS\5` | `DOS\6`, `DOS\7` |
|---|---|---|---|---|
| B−184 | 328 (0x148) | 80 | comment, counted, at most 79 characters | *name-and-comment field*, 112 bytes: B−184 to B−73 |
| B−104 | 408 (0x198) | 12 | zero | (part of that field) |
| B−92 | 420 (0x1A4) | 12 | date: days, minutes, ticks | (part of that field) |
| B−80 | 432 (0x1B0) | 8 | name, counted, at most 30 characters, 32 bytes to B−49 | (last 8 bytes of that field) |
| B−72 | 440 (0x1B8) | 4 | (part of the name) | block number of the comment block, or zero |
| B−68 | 444 (0x1BC) | 8 | (part of the name) | zero |
| B−60 | 452 (0x1C4) | 12 | (part of the name) | date: days, minutes, ticks |

Consequences for a reader that treats a long name volume like an older
one: the comment is read as the name's text, the name comes out empty or
as fragments of the long name, and the date is wrong.

### 3.2 The rest of the entry block

Unchanged. For orientation, with the fields that matter for reading:

| Offset | B = 512 | Meaning |
|---|---|---|
| 0 | 0 | block type 2 |
| 4 | 4 | own block number |
| 8 | 8 | files: number of data block pointers in this block |
| 16 | 16 | files: first data block |
| 20 | 20 | checksum |
| 24 to B−201 | 24 to 311 | directories: hash table; files: data block pointers, first one at B−204, running downwards; soft links: target path, ended by a zero byte |
| B−196 | 316 | owner: user id (16 bits), group id (16 bits) |
| B−192 | 320 | protection bits |
| B−188 | 324 | files: size in bytes |
| B−44 | 468 | hard links: block number of the real entry |
| B−40 | 472 | next block in the list of hard links |
| B−16 | 496 | next entry in the same hash chain, or zero |
| B−12 | 500 | parent directory's block number |
| B−8 | 504 | files: first extension block, or zero. Directories: zero, as there is no directory cache |
| B−4 | 508 | secondary type: 2 directory, −3 file, 3 soft link, 4 hard link to a directory, −4 hard link to a file |

### 3.3 The name-and-comment field

The 112 bytes from B−184 hold two counted strings back to back: the name,
then the comment. The comment's length byte therefore sits directly after
the last character of the name, at a position that depends on the name.

| Byte of the field | Contents |
|---|---|
| 0 | *n*, the length of the name |
| 1 to *n* | the name |
| *n* + 1 | *c*, the length of the comment stored here |
| *n* + 2 to *n* + 1 + *c* | the comment |
| from *n* + 2 + *c* | unused |

- Both length bytes are always present, so the comment is stored here only
  when *n* + *c* is at most **110** (AUTHOR). CONFIRMED (crafted) at the
  boundary: with *n* = 60, a comment of 50 characters is stored in the
  field and one of 51 in a comment block. CONFIRMED (Amiga) just above it:
  *n* = 100 with a comment of 11 characters is stored in a comment block.
- When *c* is zero, the block number at B−72 decides (AUTHOR):
  - zero: the entry has no comment;
  - not zero: the comment is in that comment block (section 4). The
    comment is never split between the two places.
- When *c* is not zero, the number at B−72 is zero on every block examined
  (CONFIRMED (Amiga), two directories and two files). **DECISION**: if
  both are present, the comment in the field is used and the number is
  ignored.
- The unused bytes are zero on every block examined. Their value must not
  be relied upon.
- The field is 112 bytes long for every block size; it does not grow with
  the block (CONFIRMED (Amiga), B = 512 and 1024).

### 3.4 Name length

| Limit | Value | Evidence |
|---|---|---|
| What the field can hold | 110 | follows from section 3.3 |
| What AmigaDOS can return for a directory entry | 107 | AUTHOR |
| Longest name on an LNFS specimen | 104 | CONFIRMED (Amiga) |
| Volume name (root block) | 30, as before | AUTHOR |
| Comment | 79, as before | AUTHOR; CONFIRMED (Amiga) |

**DECISION**: a reader accepts names of 1 to 110 characters. A writer
creates names of at most 107. The characters `:` and `/` cannot occur in a
name; everything else, including spaces and accented letters, can.

## 4. The comment block

A new block type, used only by `DOS\6` and `DOS\7`. (AUTHOR; CONFIRMED
(Amiga) on four specimens, B = 512 and 1024.)

| Offset | Length | Meaning |
|---|---|---|
| 0 | 4 | block type **64** (0x40) |
| 4 | 4 | own block number |
| 8 | 4 | block number of the entry block the comment belongs to |
| 12 | 8 | zero |
| 20 | 4 | checksum (as in the other header blocks) |
| 24 | 80 | the comment, counted, at most 79 characters |
| 104 | B − 104 | zero |

- The block has no secondary type: the last long is zero, not a type code.
- Entry block and comment block point at each other. **DECISION**: a
  comment block is used only when its number lies inside the volume, its
  type is 64, its checksum is right, its own block number is its position
  and its back pointer is the entry. Otherwise the entry is listed without
  a comment and the damage is reported; the file itself is unaffected.
- The block is allocated in the bitmap like any other and is owned by one
  entry. It is in no other list: only the entry points at it.
- Links are entries with their own name and may have their own comment.

## 5. The root block

The root block keeps the old layout: its name field is still at B−80 with
at most 30 characters, and its dates are where they were. It has no
comment. Two longs that are zero in the older types are used. (AUTHOR;
CONFIRMED (crafted).)

| From the end | B = 512 | Meaning |
|---|---|---|
| B−44 | 468 | number of blocks in use, as counted from the bitmap |
| B−16 | 496 | the volume's signature, `DOS\6` or `DOS\7`, as in the boot block |

- The count is the number of blocks that the bitmap marks as allocated. It
  includes the root block and the bitmap's own blocks. It does not include
  the reserved blocks at the start of the volume, which the bitmap does
  not cover (CONFIRMED (crafted), six volumes).
- The count is meaningful only when the bitmap flag at B−200 says the
  bitmap is valid. A count of **zero** means "not known": the blocks must
  then be counted from the bitmap (AUTHOR).
- The long at B−44 has a meaning on `DOS\6` and `DOS\7` only. Three
  `DOS\0` floppies of the corpus have other data there.
- The long at B−8 is the directory cache pointer of `DOS\4` and `DOS\5`.
  It has no meaning here.
- A reader needs neither field. An editor that allocates or frees blocks
  must update the count, or set it to zero. Updating is preferred.

## 6. What is unchanged

- **Hash function and table size**: as in the international mode, over the
  whole name, however long. The hash table has B/4 − 56 entries, 72 for
  B = 512. Letter case is folded by the international rule in both types;
  see `ofs-ffs.md`, section 8. (AUTHOR; CONFIRMED (crafted) for names of
  up to 107 characters.) No complete volume written by an Amiga was
  available to check the slot of a long name.
- **Hash chains, parent pointers, hard and soft links**: only the position
  of name, comment and date in the entry block differs.
- **File header pointers, extension blocks, data blocks**: `DOS\6` has the
  same OFS data blocks as `DOS\0`, `DOS\7` the same bare data blocks as
  `DOS\1` (AUTHOR; CONFIRMED (crafted)). Extension blocks have no name and
  no comment and are not affected.
- **Checksums, date format, bitmap, bitmap extension blocks, position of
  the root block**: unchanged.
- **Directory cache**: does not exist. Blocks of type 33 do not occur.
- A `DOS\2` or `DOS\3` volume can be converted in place: every entry block
  gets its name, comment and date moved, the hash slots stay valid, and no
  block has to be allocated, as 30 + 79 characters always fit into the
  field (AUTHOR).

## 7. Reading: what an existing reader has to change

1. Accept the types 6 and 7; select OFS or FFS data blocks by the low bit;
   use international case folding; use no directory cache.
2. For every entry block, take the name and the comment from the field at
   B−184 and the date from B−60.
3. When the field has no comment and B−72 is not zero, read the comment
   block.
4. Count comment blocks as blocks in use when the bitmap is checked.

The volume name and the volume dates are read as before.

## 8. Changing an entry

For the editor. Everything in `ofs-ffs.md`, section 14, applies; in
addition:

| Change | Consequence |
|---|---|
| New entry, or new name or comment, where both fit (*n* + *c* ≤ 110) | Both go into the field. The number at B−72 becomes zero. A comment block the entry had is freed. |
| They do not fit | The field gets the name and a zero comment length. The comment goes into a comment block: the one the entry has, or a newly allocated one. Its number goes to B−72. |
| Renaming alone | Can move the comment in either direction, as the limit depends on both lengths. |
| Comment removed | Zero comment length, zero at B−72, comment block freed. |
| Deleting an entry | Its comment block is freed too. |
| Any allocation or release | The count in the root block (section 5) changes with the bitmap. |

- Bytes of the field after the second string are written as zero.
- What AmigaOS does with an existing comment block when the comment would
  fit again is not known. The rows above always produce a state that the
  author's description allows. **DECISION**

## 9. Examples and test vectors

### 9.1 A complete small volume

Made with `xdftool` (format as `DOS\7`, 1,760 blocks of 512 bytes, volume
name "Example"), then checked as described in `README.md`. The root
directory holds the file "A name that is longer than thirty
characters.txt" (48 characters, contents `hello world` and a line feed,
12 bytes) with the comment "This comment does not fit beside the name, so
it is kept in a block of its own." (79 characters), and the empty
directory "docs" with the comment "short". 48 + 79 is more than 110, so
the first comment needs a block; 4 + 5 is not.

All longs that are not listed are zero. The volume starts with
`44 4F 53 07`.

Block 866 (0x362), the file:

| Offset | Bytes | Meaning |
|---|---|---|
| 0 | `00 00 00 02` | header block |
| 4 | `00 00 03 62` | own number |
| 8 | `00 00 00 01` | one data block pointer |
| 16 | `00 00 03 63` | first data block |
| 20 | `03 56 74 7D` | checksum |
| 308 | `00 00 03 63` | pointer to data block 1 (B−204) |
| 324 | `00 00 00 0C` | size 12 |
| 328 | `30 41 20 6E 61 6D 65 20 74 68 61 74 20 69 73 20 6C 6F 6E 67 65 72 20 74 68 61 6E 20 74 68 69 72 74 79 20 63 68 61 72 61 63 74 65 72 73 2E 74 78 74` | length 48, the name |
| 377 | `00` | no comment in the field |
| 440 | `00 00 03 64` | the comment is in block 868 |
| 452 | `00 00 45 E1 00 00 04 56 00 00 03 07` | day 17,889, minute 1,110, tick 775: 24 December 2026, 18:30:15.5 |
| 500 | `00 00 03 70` | parent 880, the root |
| 508 | `FF FF FF FD` | −3, file |

Block 867 holds the 12 bytes of the file, then zeros.

Block 868 (0x364), the comment:

| Offset | Bytes | Meaning |
|---|---|---|
| 0 | `00 00 00 40` | comment block |
| 4 | `00 00 03 64` | own number |
| 8 | `00 00 03 62` | belongs to block 866 |
| 20 | `7E 41 65 CD` | checksum |
| 24 | `4F`, then the 79 characters | length 79, the comment |

Block 869 (0x365), the directory:

| Offset | Bytes | Meaning |
|---|---|---|
| 0, 4 | `00 00 00 02`, `00 00 03 65` | header block, own number |
| 20 | `19 23 55 1E` | checksum |
| 328 | `04 64 6F 63 73 05 73 68 6F 72 74` | length 4, "docs", length 5, "short" |
| 452 | `00 00 45 E1 00 00 04 56 00 00 03 07` | date, as above |
| 500, 508 | `00 00 03 70`, `00 00 00 02` | parent, directory |

Block 880 (0x370), the root:

| Offset | Bytes | Meaning |
|---|---|---|
| 0, 12 | `00 00 00 02`, `00 00 00 48` | header block, 72 hash slots |
| 20 | `46 F9 D3 D5` | checksum |
| 124 | `00 00 03 65` | slot 25: "docs" |
| 228 | `00 00 03 62` | slot 51: the file |
| 312, 316 | `FF FF FF FF`, `00 00 03 71` | bitmap valid, bitmap block 881 |
| 420, 472, 484 | `00 00 45 E8 00 00 02 92 00 00 05 78` | the three dates: day 17,896, minute 658, tick 1,400 |
| 432 | `07 45 78 61 6D 70 6C 65` | volume name |
| 468 | `00 00 00 06` | six blocks in use: 866, 867, 868, 869, 880, 881 |
| 496 | `44 4F 53 07` | signature |
| 508 | `00 00 00 01` | root |

Block 881, the bitmap: every long is `FF FF FF FF` except the checksum at
offset 0, `00 00 C0 8E`, and the long at offset 112, `FF FF 3F F0`.

### 9.2 Hash vectors

Slot of a name in the hash table, by block size. The first two names are
those of section 9.1.

| Name | Length | B = 512 | 1024 | 2048 | 4096 |
|---|---|---|---|---|---|
| `A name that is longer than thirty characters.txt` | 48 | 51 | 99 | 243 | 699 |
| `docs` | 4 | 25 | 65 | 97 | 497 |
| `12345678901234567890123456789012345678901234567890.txt` | 54 | 1 | 57 | 289 | 689 |
| `1234567890` ten times, then `.txt` | 104 | 64 | 136 | 112 | 0 |
| `xxxx`, then `0123456789` ten times, then `012` | 107 | 56 | 184 | 416 | 816 |

The slots for B = 512 of the first, second and last name were confirmed on
crafted volumes; the rest are computed by the rule of `ofs-ffs.md`,
section 8.

### 9.3 The LNFS specimens

What each block holds. All twelve have a longword sum of zero.

| File | SHA-256 | B | Name length | Comment |
|---|---|---|---|---|
| `dos7_file-header-block-1.bin` | `a9bdfea15dc2bc512151e6ee3b1c7bb2f24d4351838bd3ae18ad0b3473e2c8c0` | 512 | 54 | 8 characters, in the field |
| `dos7_file-header-block-2.bin` | `e60432d20ee2c58b20bffe523a8c0419889fc5099ca21aaed2b9ca90867b89ea` | 512 | 104 | comment block 7,319,204 |
| `dos7_dir-block-1.bin` | `df796039c35d25b5579643d1ae06b7f2c902de5b95f74a11b7fb1acfd96ac6cc` | 512 | 51 | 12 characters, in the field |
| `dos7_dir-block-2.bin` | `2713116996df0de6483a23d7ecd70625b0622a330df8b5ab83afe9bb7f7cd4cc` | 512 | 100 | comment block 7,319,207 |
| `dos7_comment-block-1.bin` | `f11997c6eef6ab814d8b4abf7398a24e53e01c55f09e9194c34645cfecec4d52` | 512 | | 79 characters, for block 7,319,202 |
| `dos7_comment-block-2.bin` | `842886985a02dabcdd4795aa60fac823089b079d3fd5e5e5dfafd5fa178b4586` | 512 | | 11 characters, for block 7,319,206 |
| `dos7_bs1024_file-header-block-1.bin` | `4ca92f344f24c7b8e0078f46bfe1e1db2aa9d825f1265c069f2eb24a0657169d` | 1024 | 54 | 8 characters, in the field |
| `dos7_bs1024_file-header-block-2.bin` | `e4f1a8abb33298a244ea2a4a42c7807a9422fce8cdd70ba185b5e44dc0fd4cf8` | 1024 | 104 | comment block 48,159 |
| `dos7_bs1024_dir-block-1.bin` | `11994f96354beed54c1f78ba2209654c70b1c7315798ad11d9b9a5d2ace61e5c` | 1024 | 51 | 12 characters, in the field |
| `dos7_bs1024_dir-block-2.bin` | `a82303ff5d882a1f26c3d25aafa6f4bb3394ed64a6348a74a28da5cd9f66396a` | 1024 | 100 | comment block 48,160 |
| `dos7_bs1024_comment-block-1.bin` | `f28dd3052160d71c631e4f60ecc316fd93d5416a8d29b0ece8d22915876e9bc7` | 1024 | | 79 characters, for block 48,154 |
| `dos7_bs1024_comment-block-2.bin` | `580593133876884ebf538a4431f8dd76cd5137c166cc6f9f872f38f0fe13090a` | 1024 | | 11 characters, for block 48,157 |

The name-and-comment field of `dos7_bs1024_dir-block-1.bin` begins at
offset 840 (1024 − 184): `33`, the 51 characters
"DirectoryWithLongName123456789012345678901234567890", `0C`, the 12
characters "dir-comment1". Its date is at offset 964 (1024 − 60):
`00 00 3F F1 00 00 03 39 00 00 02 AA`, day 16,369, minute 825, tick 682:
26 October 2022, 13:45:13.64.

## 10. Not confirmed

- No volume of type `DOS\6` written by an Amiga was seen. The statement
  that it is `DOS\0` data blocks plus long name entries rests on the
  author's description and on `xdftool`.
- The root block fields of section 5 were not seen on a volume written by
  an Amiga.
- Long name hard and soft links written by an Amiga were not seen.
- Whether AmigaOS creates names of 108 to 110 characters. The API limit of
  107 suggests that it does not. (Hst.Amiga's notes give 106 as the
  practical limit and say that Workbench must be set up for long names.)

## 11. Safety requirements

All values come from the image and may be wrong or hostile.

- The name length must be 1 to 110. A larger value would place the
  comment's length byte, and then the comment, outside the field.
- The comment length must be at most 79, and *n* + 2 + *c* at most 112. If
  it is not, the entry keeps its name and is listed without a comment.
- A comment block number is checked against the volume size before the
  block is read, and at most one comment block is read per entry. Two
  entries that name the same comment block cannot both be right: the back
  pointer check (section 4) rejects one of them.
- A comment block's length byte must be at most 79.
- The count in the root block is never used to size memory.

## 12. Observed gaps in the sources

- amitools takes the name length as it is. A length of 111 or more makes
  it look for the comment length outside the field.
- Hst.Amiga reads the comment string at the position the name length
  gives without checking that it lies in the field, and its long name
  entry reader rejects soft links (secondary type 3).
- `xdftool fsck` (amitools 0.11.0) reports every hard link to a file as an
  invalid block in a hash chain. It does the same on a `DOS\3` volume; it
  is not a sign of a wrong long name layout.
- ADFlib's test image `cache_crash.adf` has the signature `DOS\6` but holds a
  `DOS\2` volume with a damaged bitmap: its entries have the old layout and
  its root block has no signature. A reader that trusts the boot block, as section
  2 asks, finds broken names there and must reject the entries quietly.
