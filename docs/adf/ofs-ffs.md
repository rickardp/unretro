# OFS and FFS: what a writer has to keep consistent

Format specification for clean-room implementation. It describes the
structures of AmigaDOS volumes of type `DOS\0` to `DOS\5` that change when
files and directories are added, deleted, renamed or resized. It also
applies to `DOS\6` and `DOS\7`, except for the entry layout described in
[`lnfs.md`](lnfs.md).

The document contains no program code and no pseudo-code. Sources,
evidence labels and the corpus are listed in [`README.md`](README.md).
A statement without a label is stated by the ADF FAQ and CONFIRMED (Amiga).

## 1. Types and terms

| Type | Data blocks | Letter case in hashes and comparisons | Directory cache | Long names |
|---|---|---|---|---|
| `DOS\0` | OFS | ASCII only | no | no |
| `DOS\1` | FFS | ASCII only | no | no |
| `DOS\2` | OFS | international | no | no |
| `DOS\3` | FFS | international | no | no |
| `DOS\4` | OFS | international | yes | no |
| `DOS\5` | FFS | international | yes | no |
| `DOS\6` | OFS | international | no | yes |
| `DOS\7` | FFS | international | no | yes |

- All multi-byte integers are big-endian. "A long" is 32 bits, unsigned
  unless stated otherwise.
- **B** is the block size in bytes, 512 unless a partition was set up with
  another power of two. **S** = B/4 − 56 is the number of slots in a hash
  table and of data pointers in a header block: 72 for B = 512, 200 for
  1024, 456 for 2048, 968 for 4096.
- "B−92" is the byte 92 bytes before the end of the block. For B = 512,
  subtract from 512.
- **N** is the number of blocks of the volume, **R** the number of
  reserved blocks at its start (2 unless a partition table says
  otherwise). They hold the boot block and are not part of the file
  system's allocation.
- *Header block*: a block of type 2. *Entry*: a directory, file or link.
  *Counted string*: a length byte, then that many ISO 8859-1 characters.

## 2. Blocks

| Block | Type (offset 0) | Secondary type (B−4) | Checksum at |
|---|---|---|---|
| Root | 2 | 1 | 20 |
| Directory | 2 | 2 | 20 |
| File header | 2 | −3 | 20 |
| Soft link | 2 | 3 | 20 |
| Hard link to a directory | 2 | 4 | 20 |
| Hard link to a file | 2 | −4 | 20 |
| File extension | 16 | −3 | 20 |
| OFS data | 8 | none, file data | 20 |
| FFS data | none | none | none |
| Directory cache | 33 | none, records | 20 |
| Comment (long names only) | 64 | none, zero | 20 |
| Bitmap | none | none | 0 |
| Bitmap extension | none | none | none |

**Checksum rule.** The sum of all B/4 longs of the block, modulo 2^32, is
zero. The checksum field is the value that makes it so: the negated sum of
all the other longs. This one rule covers every block with a checksum in
the table, including the bitmap block, whose field is the first long.

The boot block has another checksum rule. File operations do not touch the
boot block, so a writer never needs it.

**Fields that are "zero".** Fields described as zero or unused are written
as zero in new blocks. In existing blocks they are kept as they are. Some
are not zero on real volumes, as noted below.

## 3. Size of the volume and place of the root block

- The root block is in the middle: its number is the sum of R and N − 1,
  halved and rounded down. That is 880 for 1,760 blocks, 1,760 for 3,520
  blocks, 15,360 for 30,720 blocks.
- The long at offset 8 of the boot block is 880 on bootable floppies of
  both densities (FAQ). It is not a pointer to the root block and must not
  be used as one.
- A hard disk image can be longer than its volume. `Ac32.HDF` is
  95,000,000 bytes, or 185,546 blocks and a remainder, but its volume has
  185,536 blocks: the partition consists of whole tracks of 32 blocks. The
  root block is 92,768, not 92,773. CONFIRMED (Amiga): bitmap, root
  position and all 7,101 files and links are consistent with 185,536.
- **DECISION**: when there is no valid root block for N taken from the
  image size, N is rounded down to a multiple of 32 and the root block is
  looked for once more. Blocks past the volume are not part of it, are
  never allocated and are kept.
- The block size is not stored in the volume. The number of hash slots at
  offset 12 of the root block (S) tells whether a guess was right.

## 4. Dates

Three longs: days since 1 January 1978, minutes since midnight (0 to
1,439), ticks since the last minute (0 to 2,999, at 50 per second). There
is no time zone; the values are the local time of the machine.

A directory cache record (section 13) stores the same three numbers as
16-bit values.

| Date | Where | Changes when |
|---|---|---|
| Entry | B−92 of the entry block | A file's contents change; an entry is added to, removed from or renamed in a directory |
| Root directory | B−92 of the root block | The same, for the entries directly in the root |
| Volume, last change | B−40 of the root block | Anything on the volume changes |
| Volume, creation | B−28 of the root block | Never |

- The meanings are from the ADF FAQ and the author's description. The
  latter adds that FFS had a defect in which it changed the root directory
  date instead of the volume date.
- CONFIRMED (Amiga): on all 20 FFS floppies of the corpus the volume date
  is equal to or later than the root directory date, on eight of them by at
  most 120 ticks; where the last change was in the root directory, the two
  were written one after the other. On `DOS\0` floppies the root directory
  date is the later one on four of 35.
- Neither the date of a directory nor that of the volume has to be later
  than the dates inside: copied files keep their old dates. In the corpus,
  209 of 271 directories that are not empty are older than their newest
  entry.
- **DECISION**: a writer sets the date of every directory whose entries
  change, and the volume date for every change, to the current time. For a
  change in the root directory that includes both dates of the root block.
  A renamed entry keeps its own date.
- **DECISION**: the editor in this repository does not read the clock, so
  that equal edits give equal images. Its "current time" is the later of
  the root directory date and the volume date that the image has. New
  entries get the zero date, 1 January 1978, and a file whose contents
  change keeps its date, unless the caller gives one.

## 5. Protection bits

One long at B−192 of the entry block. Zero is the usual value and means
that the owner may do everything.

| Bit | Letter | When set |
|---|---|---|
| 0 | D | the owner may **not** delete it |
| 1 | E | the owner may **not** execute it |
| 2 | W | the owner may **not** write it |
| 3 | R | the owner may **not** read it |
| 4 | A | archived: has not changed since the last backup |
| 5 | P | pure |
| 6 | S | script |
| 7 | H | hold |
| 8 to 11 | D, E, W, R | the group **may** |
| 12 to 15 | D, E, W, R | others **may** |
| 16 to 31 | | reserved |

- Bits 0 to 3 are inverted against bits 8 to 15.
- The archive bit is cleared when a file is written to (stated by the
  Linux documentation).
- Reserved bits are set on real volumes: 28 entries of the corpus have
  0x000D0000. A writer keeps them, and in new entries leaves them zero.

## 6. The root block

| Offset | Length | Meaning |
|---|---|---|
| 0 | 4 | type 2 |
| 4 | 8 | zero (**not** its own block number) |
| 12 | 4 | S, the number of hash slots |
| 16 | 4 | zero |
| 20 | 4 | checksum |
| 24 | 4 × S | hash table |
| B−200 | 4 | bitmap flag: 0xFFFFFFFF when the bitmap is valid, zero when it is not |
| B−196 | 100 | up to 25 bitmap block numbers; the first zero ends the list |
| B−96 | 4 | first bitmap extension block, or zero |
| B−92 | 12 | root directory date |
| B−80 | 32 | volume name, counted, at most 30 characters |
| B−48 | 8 | zero (B−44: see `lnfs.md` for `DOS\6` and `DOS\7`) |
| B−40 | 12 | volume date |
| B−28 | 12 | creation date |
| B−16 | 8 | zero (B−16: see `lnfs.md` for `DOS\6` and `DOS\7`) |
| B−8 | 4 | `DOS\4` and `DOS\5`: first directory cache block |
| B−4 | 4 | secondary type 1 |

- **B−8 is often not zero on volumes without a directory cache.** It is
  the root block's own number plus one, which is the number of the bitmap
  block, on 10 of 17 `DOS\1` floppies and on seven of 38 `DOS\0` volumes of
  the corpus, and the number of the root block itself on five `DOS\3`
  images of the Hst.Amiga tests. CONFIRMED (Amiga). A reader must ignore it
  unless the type is 4 or 5, and an editor must neither reject the volume
  nor change the value.
- Three `DOS\0` floppies of the corpus have text (`DOStDOSu`) at B−48. An
  editor keeps it.
- A bitmap flag of zero is normal for an image taken while the volume was
  in use; AmigaDOS then rebuilds the bitmap at the next mount. One `DOS\0`
  image (`ffdisk0049`) has the flag 1 and a correct bitmap.
- **DECISION**: an editor that allocates or frees blocks requires the flag
  0xFFFFFFFF and a bitmap that agrees with the blocks in use, or rebuilds
  the bitmap from the blocks in use when the whole volume could be walked
  without damage. It writes the flag as 0xFFFFFFFF in the finished image.

## 7. Entries

### 7.1 Fields common to all entries

| Offset | Length | Meaning |
|---|---|---|
| 0 | 4 | type 2 |
| 4 | 4 | own block number |
| 20 | 4 | checksum |
| B−196 | 4 | user id and group id, 16 bits each |
| B−192 | 4 | protection bits |
| B−184 | 80 | comment, counted, at most 79 characters |
| B−104 | 12 | zero |
| B−92 | 12 | date |
| B−80 | 32 | name, counted, 1 to 30 characters |
| B−48 | 4 | zero |
| B−44 | 4 | hard links: the real entry |
| B−40 | 4 | next block in the list of hard links |
| B−36 | 20 | zero |
| B−16 | 4 | next entry in the same hash chain, or zero |
| B−12 | 4 | block number of the directory the entry is in |
| B−8 | 4 | see below |
| B−4 | 4 | secondary type |

- The bytes after a name can hold the end of a longer, older name; more
  than 330 entries of the corpus do. They mean nothing. A writer clears
  the field.
- A name must not contain `:` or `/`. Two names in one directory must not
  be equal after case folding (section 8).

### 7.2 Directory

Bytes 8 to 19 are zero. The hash table is at 24, with S longs. B−200 and
B−188 are zero. B−8 is the first directory cache block for `DOS\4` and
`DOS\5`, and zero otherwise.

### 7.3 File header

| Offset | Meaning |
|---|---|
| 8 | number of data pointers in **this** block, 0 to S |
| 12 | zero |
| 16 | block number of the first data block, or zero for an empty file |
| 24 to B−201 | the pointer table, S longs, filled **from the end**: data block 1 is at B−204, block 2 at B−208, block S at 24 |
| B−200 | zero |
| B−188 | file size in bytes |
| B−8 | first extension block, or zero |

- Unused places of the table are zero (every file of the corpus).
- The long at 16 equals the pointer at B−204, in FFS as in OFS.
- The number of data blocks of the whole file is the size divided by the
  bytes per data block (B for FFS, B − 24 for OFS), rounded up. An empty
  file has a header block and nothing else.
- There are no holes: every data block of a file is allocated, and a zero
  pointer inside the used part of the table is damage.

### 7.4 File extension block

Needed when a file has more than S data blocks. One extension block holds
S further pointers; the header and the extension blocks form a list.

| Offset | Meaning |
|---|---|
| 0 | type 16 |
| 4 | own block number |
| 8 | number of data pointers in this block, 1 to S |
| 12 | zero |
| 16 | zero; on two `DOS\0` floppies of the corpus a copy of the block's first pointer |
| 20 | checksum |
| 24 to B−201 | the pointer table, filled from the end as in the header |
| B−200 to B−13 | zero |
| B−12 | block number of the **file header**, not of the previous block |
| B−8 | next extension block, or zero |
| B−4 | secondary type −3 |

- Only the last block of the list may have fewer than S pointers. No file
  of the corpus breaks this.
- A file with exactly S data blocks has no extension block: 36,864 bytes
  in FFS for B = 512, 35,136 bytes in OFS.

### 7.5 OFS data block

| Offset | Meaning |
|---|---|
| 0 | type 8 |
| 4 | block number of the file header |
| 8 | number of this data block within the file, from **1** |
| 12 | number of data bytes in this block: B − 24, or less in the last block |
| 16 | next data block of the file, or zero in the last |
| 20 | checksum |
| 24 | the data |

- The sequence numbers run through the whole file, across extension
  blocks.
- The bytes after the end of the data in the last block are part of the
  checksum. They can hold anything: old memory contents are there in most
  files of the corpus. The same is true for the last FFS data block. A
  writer sets them to zero.

### 7.6 Links

| Kind | Fields |
|---|---|
| Hard link (−4, 4) | B−44 is the block number of the real file or directory. The table area and the size are zero. |
| Soft link (3) | The target path is at offset 24, ended by a zero byte, at most 4 × S − 1 characters (the length is REFERENCE-ONLY). B−44 and B−40 are zero. |

- The real entry's B−40 starts the list of its hard links, and each link's
  B−40 continues it. **The newest link comes first.** CONFIRMED (Amiga) by
  dates and names in `test_link_chains.adf`. Every link points at the real
  entry, never at another link.
- A link has its own name, comment, date and protection bits, and its own
  place in a directory.
- **Deleting a link**: it leaves its hash chain and the link list, and its
  block is freed.
- **Deleting a file that has links**: the data must survive under one of
  the remaining names. In `test_link_chains.adf` the real file, block 889,
  has the name of what was the newest link and is in that link's
  directory; the two older links still point at 889. So the file system
  kept the file's own header block, gave it the name, parent and hash
  position of the first link in the list, and freed that link's block.
  INFERRED from that one volume. (Hst.Amiga's notes describe the opposite:
  the link's block becomes the header. That would need new pointers in all
  data and extension blocks and in the other links.)
- **DECISION**: an editor uses the first of the two ways, or refuses to
  delete an entry with hard links. It must never free the header and leave
  links behind.

## 8. Hashing and comparing names

### 8.1 Case folding

| Rule | Types | Characters that are folded |
|---|---|---|
| ASCII | `DOS\0`, `DOS\1` | 0x61 to 0x7A become 0x41 to 0x5A |
| International | `DOS\2` to `DOS\7` | the same, and 0xE0 to 0xFE become 0xC0 to 0xDE, **except 0xF7** (÷) |

0xFF (ÿ), 0xDF (ß) and 0xD7 (×) are not changed by either rule.

### 8.2 The hash value

The value starts as the length of the name in characters. Then, for each
character in order: the value is multiplied by 13, the folded character's
code is added, and only the low 11 bits are kept. The slot is the remainder
of the final value divided by S.

CONFIRMED (Amiga): all 6,766 entries of the floppies and small hard disk
images and all 7,101 files and links of the largest image are in the slot
this rule gives. The accented names among them confirm both folding rules:

| Name | Type of its volume | Slot found | The other rule would give |
|---|---|---|---|
| `français` (`66 72 61 6E E7 61 69 73`) | `DOS\2` and `DOS\5` | 47 | 71 |
| `Cartes Accélératrices` (é = 0xE9) | `DOS\0` | 45 | 29 |

A consequence for `DOS\0` and `DOS\1`: "É" and "é" are different letters,
so two names that differ only there can exist side by side.

### 8.3 Order in a hash chain

A slot of the table holds the first entry with that hash value; each
entry's B−16 leads to the next.

- **FFS keeps chains in ascending order of block number**, whatever the
  order of creation or the dates. CONFIRMED (Amiga): all 420 chains with
  more than one entry on the 20 FFS floppies of the corpus are ascending;
  in 114 of them the dates fall along the chain. The four hard disk
  images are of type `DOS\0` but were made between 2001 and 2005, so by
  later versions of the file system (INFERRED); their 1,971 chains are all
  ascending.
- Older versions did not sort. On 16 of the 35 `DOS\0` floppies, 193 of 896
  chains are in another order.
- A reader accepts every order.
- **DECISION**: a writer inserts a new entry before the first entry of the
  chain that has a higher block number, or at the end. It does not reorder
  what is there.
- A renamed or moved entry keeps its block, leaves the old chain and is
  inserted in the new one, even if the name changes only in case.

## 9. The bitmap

### 9.1 Bitmap blocks

One bit for each block from R to N − 1. **One means free, zero means in
use.** A bitmap block has its checksum at offset 0 and then B/4 − 1 longs
of bits, 127 for B = 512. The longs of all bitmap blocks, in list order,
form one array:

- The bit of block *b* has the index *b* − R. The index divided by 32 is
  the number of the long; the remainder is the number of the bit, counted
  from the **least** significant bit.
- For B = 512 and R = 2, block 880 is bit 14 of long 27, at byte 112 of the
  first bitmap block. Blocks 2 to 33 are in the first long.
- One bitmap block covers 32 × (B/4 − 1) blocks: 4,064 for B = 512, 8,160
  for B = 1024. The number of bitmap blocks is (N − R) divided by that,
  rounded up.
- In the last used long, the bits past the end of the volume have no
  meaning; both 0 and 1 occur. The longs after it have no meaning either
  and hold old memory contents on 45 of the 55 floppies. They are part of
  the checksum. A writer keeps them, and never takes them for free blocks.

In use are: the root block, every header, extension, data, directory cache
and comment block that can be reached from it, the bitmap blocks and the
bitmap extension blocks. The reserved blocks have no bit.

CONFIRMED (Amiga): on every undamaged volume of the corpus the set of
blocks in use is exactly the set of zero bits.

### 9.2 Bitmap extension blocks

The root block has room for 25 bitmap blocks. That is enough for 101,602
blocks (about 49.6 MiB) with B = 512 and R = 2. Larger volumes continue
the list in bitmap extension blocks:

| Offset | Meaning |
|---|---|
| 0 | up to B/4 − 1 bitmap block numbers (127 for B = 512); the first zero ends the list |
| B−4 | next bitmap extension block, or zero |

- The block has **no type and no checksum**. CONFIRMED (Amiga): the longs of
  the one in `Ac32.HDF` do not add up to zero.
- The root block's B−96 points to the first one.
- Example, `Ac32.HDF`: 185,536 blocks need 46 bitmap blocks. The root block
  92,768 lists 92,769 to 92,793; the extension block is 92,794 and lists
  92,795 to 92,815.
- Adding and deleting files never changes the number or the place of these
  blocks.

### 9.3 Where the bitmap is

On most floppies the bitmap block follows the root block; with a directory
cache, the root's first cache block comes between them (881 and then 882).
On half of the `DOS\0` floppies it is somewhere else. Only
the pointers count.

## 10. Allocation

- Any free block can serve any purpose. There are no groups, no reserved
  areas besides the first R blocks and no alignment.
- What AmigaDOS does is a matter of speed only. In the corpus and
  the test images, the first data block directly follows the file header in four
  fifths of the FFS files; in all 72 FFS files with an extension block, the
  first extension block directly follows the data block of the last pointer
  in the header.
- **DECISION**: a writer looks for free blocks upwards from the root block,
  then from R upwards to the root block, and takes them in the order
  header, data blocks 1 to S, first extension block, the next S data
  blocks, and so on.
- The needed number of blocks for a file is one header, the data blocks,
  one extension block for each started group of S data blocks after the
  first, and possibly a directory cache block or a comment block. Free
  space is checked before anything is written.
- When blocks are freed, only the bitmap changes. AmigaDOS leaves their
  contents. **DECISION**: so does the editor.

## 11. File size limits

The size is one 32-bit long. A size of 2 GiB or more is treated as negative
by some software (INFERRED). **DECISION**: a writer refuses files of 2 GiB
or more.

## 12. Order of the entries

There is no order of entries other than that of the hash slots and chains.
A directory listing in AmigaDOS shows entries by slot, then by chain. No
count of entries is stored, except in directory cache blocks.

## 13. Directory cache blocks (`DOS\4` and `DOS\5`)

Every directory, including the root, has a list of cache blocks that
repeats the metadata of its entries. The hash table is still there and is
the authority.

### 13.1 The block

| Offset | Meaning |
|---|---|
| 0 | type 33 (0x21) |
| 4 | own block number |
| 8 | block number of the directory |
| 12 | number of records in this block |
| 16 | next cache block of the directory, or zero |
| 20 | checksum |
| 24 to B−1 | records |

- The directory's B−8 points at its first cache block. It is never zero:
  an empty directory has one cache block with no records (AUTHOR;
  CONFIRMED (Amiga)). A new directory therefore needs two blocks.
- Type 32 existed in a test version, with records that lack the owner
  field (AUTHOR). **DECISION**: it is not supported.

### 13.2 The record

| Offset | Length | Meaning |
|---|---|---|
| 0 | 4 | block number of the entry; of the link itself for links |
| 4 | 4 | file size; zero for directories and links |
| 8 | 4 | protection bits |
| 12 | 4 | user id and group id |
| 16 | 6 | date: days, minutes, ticks, 16 bits each |
| 22 | 1 | secondary type, as a signed byte: `FD` for files, `02` for directories, `03`, `04`, `FC` for links |
| 23 | 1 + *n* | name, counted |
| 24 + *n* | 1 + *c* | comment, counted |
| 25 + *n* + *c* | 0 or 1 | a zero byte if the length would otherwise be odd |

- Records follow each other without gaps, starting at offset 24. A record
  is never split between blocks. For B = 512 a block has 488 bytes for
  them; the longest record is 134 bytes.
- The number of records at offset 12 ends the list. If four or more bytes
  are left, the long after the last record should be zero (AUTHOR). On two
  of the test images it is not, so a reader must go by
  the count.
- There is exactly one record per entry. The records are in no particular
  order, neither within a block nor across blocks (CONFIRMED (Amiga)).
- **The date of a directory in its parent's cache can be old.** On three
  volumes the directory's own block has a later date than the record. This
  is what happens when a directory's contents change: the directory's date
  is set, but the parent's record is not. All other fields agreed on every
  record examined, and so did all dates of files and links.
- **DECISION**: a reader takes metadata from the entry blocks, not from the
  cache.

### 13.3 Changing the cache

| Change | Consequence |
|---|---|
| Entry added | One record is added to any block of the directory's list with enough room. If none has room, a new cache block is allocated and appended to the list. |
| Entry deleted | Its record is removed, the following ones move up, the count goes down, and the rest of the block becomes zero. |
| Name, comment, size, date, protection bits or owner changed | The record is rewritten. If it no longer fits, it is removed and added elsewhere. |
| Entry moved to another directory | Removed from one list and added to the other. |
| Directory deleted | All its cache blocks are freed with it. |

- AmigaDOS does not merge blocks and keeps cache blocks that have become
  empty (AUTHOR). An editor may also free an empty block, except the last
  one of the list, by taking it out of the list.
- **DECISION**: the simplest correct way is to write the complete list of
  an affected directory anew, reusing its blocks in order. It gives the
  same information and always closes gaps.

## 14. What each edit changes

Every block that changes gets a new checksum. "Directory dates" are those
of section 4. The cache rows apply to `DOS\4` and `DOS\5`. For `DOS\6`
and `DOS\7`, see also `lnfs.md`, section 8.

| Edit | Blocks written | Blocks allocated or freed |
|---|---|---|
| Add a file | Header (own number, pointer count, first data block, table, size, date, name, parent, hash link), extension blocks, data blocks; the slot in the directory or the hash link of the preceding entry; directory dates; cache record | One header, data and extension blocks |
| Add a directory | Directory block with an empty table, name, date, parent; link into the parent; dates; cache record in the parent; own empty cache block | One, or two with a cache |
| Delete a file | The slot or hash link that led to it now leads to its successor; dates; cache record removed | Header, all extension and data blocks |
| Delete an empty directory | The same | The directory block and its cache blocks |
| Rename in place | Entry block (name, hash link); both chains; dates; cache record | None, or a cache block |
| Move | The same, and the entry's parent; for directories, nothing inside changes, as children point at the unchanged block | None, or cache blocks |
| Replace contents, same number of blocks | Data blocks; header size and date | None |
| Grow a file | New pointers in the last header or extension block, further extension blocks, counts, size, date. OFS: also the size of the old last data block and its next pointer | Added blocks |
| Shrink a file | Pointers past the end become zero, counts, size, date; extension blocks that are no longer needed leave the list. OFS: also the size and next pointer of the new last data block. To zero length: first data block becomes zero | Removed blocks |

In all cases:

- the bitmap blocks whose bits changed, the volume date in the root block
  and, on `DOS\6` and `DOS\7`, the count of used blocks are updated;
- the archive bit of a file is cleared when its contents change;
- user id, group id, comment, reserved protection bits, the creation date,
  the boot block and everything that belongs to no changed entry are kept.

A finished image must pass these checks: every block reachable from the
root is reached once; own numbers, parents and back pointers are right;
every name is in its slot; the zero bits of the bitmap are exactly the
blocks in use; with a cache, the records match the entries one to one; every
link's real entry exists and has the link in its list.

## 15. Examples and test vectors

Made with `xdftool`: volumes of 1,760 blocks of 512 bytes, checked as
described in `README.md`. Longs that are not listed are zero.

### 15.1 A file on `DOS\0`

The root directory holds "t.bin", 516 bytes: the values 00 to FF twice,
then "tail".

Block 866 (0x362), file header:

| Offset | Bytes | Meaning |
|---|---|---|
| 0, 4 | `00 00 00 02`, `00 00 03 62` | header, own number |
| 8 | `00 00 00 02` | two pointers |
| 16 | `00 00 03 63` | first data block |
| 20 | `91 1D 71 5F` | checksum |
| 304 | `00 00 03 64` | data block 2 |
| 308 | `00 00 03 63` | data block 1 |
| 324 | `00 00 02 04` | 516 bytes |
| 420 | `00 00 45 E1 00 00 04 56 00 00 03 07` | 24 December 2026, 18:30:15.5 |
| 432 | `05 74 2E 62 69 6E` | "t.bin" |
| 500, 508 | `00 00 03 70`, `FF FF FF FD` | parent 880, file |

Headers of the data blocks (offsets 0 to 23):

| Block | Bytes | Meaning |
|---|---|---|
| 867 | `00 00 00 08 00 00 03 62 00 00 00 01 00 00 01 E8 00 00 03 64 71 F7 74 87` | file 866, block 1, 488 bytes, next 868 |
| 868 | `00 00 00 08 00 00 03 62 00 00 00 02 00 00 00 1C 00 00 00 00 D9 E6 D5 4E` | file 866, block 2, 28 bytes, last |

Block 868 goes on with the 28 bytes `E8` to `FF` and `74 61 69 6C`, then
zeros.

In the root block, slot 16 (offset 88) is `00 00 03 62`. The bitmap block
881 has `FF FF 3F F8` at offset 112 and `FF FF FF FF` in all other longs;
its checksum is `00 00 C0 86`. The zero bits 0, 1, 2, 14 and 15 of long 27
are the blocks 866, 867, 868, 880 and 881.

### 15.2 A directory cache on `DOS\5`

The root directory holds the file "hello.txt" (block 867, 12 bytes,
comment "note") and the empty directory "docs" (block 869). The root
block's B−8 is `00 00 03 62`.

Block 866, the root's cache:

| Offset | Bytes | Meaning |
|---|---|---|
| 0 | `00 00 00 21 00 00 03 62 00 00 03 70 00 00 00 02 00 00 00 00 89 E6 F7 93` | cache block, own number, directory 880, two records, no next block, checksum |
| 24 | `00 00 03 63 00 00 00 0C 00 00 00 00 00 00 00 00` | entry 867, 12 bytes, protection 0, owner 0 |
| 40 | `45 E1 04 56 03 07 FD` | date, file |
| 47 | `09 68 65 6C 6C 6F 2E 74 78 74 04 6E 6F 74 65` | "hello.txt", "note"; the record is 38 bytes long |
| 62 | `00 00 03 65 00 00 00 00 00 00 00 00 00 00 00 00` | entry 869 |
| 78 | `45 E1 04 56 03 07 02` | date, directory |
| 85 | `04 64 6F 63 73 00 00` | "docs", no comment, one byte of padding: 30 bytes |

Block 870, the cache of "docs", is the shortest checksum example: the
longs are 0x21, 0x366, 0x365, 0, 0, the checksum and zeros. The sum of the
others is 0x6EC, so the checksum is `FF FF F9 14`.

### 15.3 Hash vectors

Value after the last character, and slot for B = 512, by folding rule:

| Name | ASCII value | ASCII slot | International value | International slot |
|---|---|---|---|---|
| `a`, `A` | 78 | 6 | 78 | 6 |
| `docs` | 1465 | 25 | 1465 | 25 |
| `file_1a` | 1928 | 56 | 1928 | 56 |
| `file_24` | 1928 | 56 | 1928 | 56 |
| `file_5u` | 2000 | 56 | 2000 | 56 |
| `Disk.info` | 198 | 54 | 198 | 54 |
| `français` | 791 | 71 | 119 | 47 |
| `FRANÇAIS` | 119 | 47 | 119 | 47 |
| `Cartes Accélératrices` | 621 | 45 | 1325 | 29 |
| `à` (0xE0) | 237 | 21 | 205 | 61 |
| `À` (0xC0) | 205 | 61 | 205 | 61 |
| `÷` (0xF7) | 260 | 44 | 260 | 44 |
| `×` (0xD7) | 228 | 12 | 228 | 12 |
| `þ` (0xFE) | 267 | 51 | 235 | 19 |
| `ÿ` (0xFF) | 268 | 52 | 268 | 52 |
| `ß` (0xDF) | 236 | 20 | 236 | 20 |

`file_1a`, `file_24` and `file_5u` share a slot and are a chain in
`testffs.adf`. For another block size, divide the value by that S.

## 16. Not confirmed

- When exactly AmigaDOS changes which date (section 4) was not observed in
  a controlled way; the table is what the documentation says and what the
  corpus does not contradict.
- What AmigaDOS does with the links of a deleted directory. The rule for
  files (section 7.6) is assumed to apply.
- Volumes with blocks larger than 512 bytes were examined only as crafted
  `DOS\7` volumes and single blocks. For `DOS\0` to `DOS\5` the formulas
  with B and S rest on the ADF FAQ.
- How the place of a new entry was chosen by the older file systems that
  did not sort their chains.

## 17. Safety requirements

- Every block number is checked against R and N before use. Zero ends a
  list; it is not a block.
- Hash chains, extension lists, link lists, cache lists and the list of
  bitmap extension blocks can be cyclic. An editor claims every block once
  and stops at the second claim.
- A pointer count above S, a name of zero or more than 30 characters, a
  comment of more than 79, or a cache record that runs over the end of its
  block is damage.
- The parent field can lie. An editor walks down from the root and
  compares it, and never walks up.
- An editor refuses a volume with any damage or disagreement in the parts
  it would have to change. Repairing is not its task.

## 18. Observed gaps in the sources

- The ADF FAQ leaves the order of hash chains open ("added at the tail",
  then "sorted by block number"). Section 8.3 settles it for FFS.
- The ADF FAQ and the author's description say that B−8 of the root block
  is zero on volumes without a directory cache. It often is not (section
  6).
- The ADF FAQ says that links exist only in FFS. Nothing in the layout
  depends on that; no `DOS\0` or `DOS\2` volume with links was examined.
- The author's description gives the range of the cached date as 179 years
  and speaks of seconds and microseconds; the fields are days, minutes and
  ticks, and the 16-bit day number is unsigned.
- amitools, when it renames an entry, puts it at the head of its new
  chain. The result is readable but not in the order FFS uses.
