# DiskDoubler and AutoDoubler files

Clean-room format specification: all container forms and compression methods.

## 1. Conventions and evidence

- Multi-byte integers are big-endian and unsigned. Offsets count from 0.
- **U** = unpacked length of a fork, **P** = its packed length, as declared.
- Bit streams take the **most significant bit of each byte first** and form
  multi-bit numbers most significant bit first, except in method 1.
- **CRC-X**: CRC-16, polynomial `1021`, initial value 0, not reflected, no
  final XOR (`123456789` gives `31C3`).
- **CRC-A**: CRC-16, polynomial `8005` reflected (`A001`), initial value 0,
  no final XOR (`123456789` gives `BB3D`; "ARC").
- **SUM16**: sum of all bytes modulo 65,536. **XOR8**: XOR of all bytes,
  start value 0.
- Labels: **VERIFIED** = decodes real files with matching checksums or, where
  the text says so, matching layout in all specimens; **SOURCE-ONLY** = from
  the sources in section 13, no real specimen; **DECISION** = choice of this
  document; **INFERRED** = deduced from specimens.

DiskDoubler (Salient Software 1989 to 1992, then Fifth Generation Systems and
Symantec) compresses single files in place. AutoDoubler does the same in the
background. "Combine" and "Create Archive" make archives.

## 2. Forms and detection

Everything described here is in the **data fork**, starting at its byte 0.

| First bytes | Form | Section | Finder type / creator seen |
|:---|:---|:---|:---|
| `AB CD 00 54` | one compressed file | 3 | `DDFL`, `DD01`, `DDF2`, `DDF3`, `DDf4`, `DDF5`, ... / `DDAP` |
| `AB CD 00 54` | self-expanding file | 3.4 | `APPL` / `DSEA` |
| `AB CD 00 54` | compressed old archive | 3.4 | `DDCR` / `DDAP` |
| `44 44 41 52` (`DDAR`) | old combined archive | 4 | `DDAR` / `DDAP`; self-expanding `APPL` / `DSEA` |
| `44 44 41 32` (`DDA2`) | new archive (DiskDoubler Pro) | 5 | `DDA2` / `DDAP`; self-expanding `APPL` / `DSE2` |
| `53 50 4C 54` (`SPLT`) | part of a split file | 6 | `DDSP` / `DDAP` |

Finder types of compressed files start with `DD` and tell the kind of the
original (`DDF3` was text, `DDFL` anything). They are for icons only: never
use them to choose a decoder, the file's real type is in the header.

**Detection rule (DECISION).** Match the four bytes and then the header:

- `ABCD0054`: at least 84 bytes, and CRC-X of bytes 0 to 81 equals the field
  at 82. If that field is 0 (older versions, 63 of 3,059 single files), accept only when all of these hold: byte 22 is `2A`, bytes 23 and 53
  are 0, both method bytes masked with `7F` are at most 10, both delta fields
  are at most 2, and 84 + both packed lengths does not exceed the data.
- `DDAR`: at least 78 bytes, CRC-X of bytes 0 to 75 equals the field at 76.
- `DDA2`: at least 62 bytes, CRC-X of bytes 0 to 59 equals the field at 60.
- `SPLT`: at least 94 bytes and `SPLT` again at bytes 90 to 93.

The extension `.dd` is also used by unrelated programs. Never detect by name.

**Wrappers.** The same data fork appears raw; at byte 128 of a MacBinary file
(length at MacBinary offset 83); or in BinHex, StuffIt and so on. Some copies
on DOS and Unix servers are MacBinary files that lost only the 128-byte
header, so the data fork is followed by the resource fork (first bytes there
`00 00 01 00`). All parsers below therefore take the end from the format's own
fields, not from the end of the file, and ignore bytes after it.

## 3. Compressed file

### 3.1 Layout (VERIFIED)

| Part | Length |
|:---|:---|
| file header | 84 |
| packed data fork | P of the data fork |
| packed resource fork | P of the resource fork |
| copy of the file header | 0 or 84 |

Older files end after the resource fork (1,022 of 3,059 single files: all
with methods 2 and 7, and part of those with 0, 1 and 8), later ones have the copy, always
so with methods 6, 9 and 10 (INFERRED: a recovery aid). In archive records it
is usual to have none (255 of 3,487 have it). It is identical except in 11
files whose Finder flags differ: in most of them the front header has the "has
bundle" flag (`2000`) cleared and the copy has it set, for example `0100` and
`2100`. DECISION: if the copy is there, has a correct CRC and equals the
front header in every byte except 40, 41, 82 and 83, take the Finder flags
from the copy. Otherwise ignore it. Inside a `DDA2` archive there is no copy.

### 3.2 File header (84 bytes)

| Offset | Size | Field |
|---:|---:|:---|
| 0 | 4 | `AB CD 00 54` (the last byte is the header size, 84) |
| 4 | 4 | data fork: U |
| 8 | 4 | data fork: P |
| 12 | 4 | resource fork: U |
| 16 | 4 | resource fork: P |
| 20 | 1 | data fork: method; use the low 7 bits (section 7) |
| 21 | 1 | resource fork: method, the same |
| 22 | 1 | **info A**; `2A` in all specimens |
| 23 | 1 | 0 |
| 24 | 4 | **modification** time |
| 28 | 4 | **creation** time |
| 32 | 4 | original Finder type |
| 36 | 4 | original Finder creator |
| 40 | 2 | Finder flags |
| 42 | 4 | Finder icon position (vertical, horizontal) |
| 46 | 2 | Finder folder id; ignore |
| 48 | 2 | data fork: checksum K (section 8) |
| 50 | 2 | resource fork: checksum K |
| 52 | 1 | **info B**; 0 in all specimens |
| 53 | 1 | 0 |
| 54 | 2 | data fork: delta type (section 9) |
| 56 | 2 | resource fork: delta type |
| 58 | 4 | 0 |
| 62 | 2 | method 10 only: compression level 1, 2 or 3; ignore |
| 64 | 14 | 0 |
| 78 | 2 | data fork: second checksum, only if info B has bit `40` |
| 80 | 2 | resource fork: second checksum, the same |
| 82 | 2 | CRC-X of bytes 0 to 81, or 0 in old files |

Times are seconds since 1904-01-01 00:00 local time, no zone; treat 0 and
values before 1984 as absent (DECISION). Note the order: modification first
here, creation first in `DDAR` and `DDA2` records.

A fork with U = 0 is empty; its P is 0 and its method byte has no
meaning (often that of the other fork, else 0). Never run a decoder for it. Fork presence (DECISION): the data
fork exists if its U > 0 or both U are 0; the resource fork if its U > 0.

### 3.3 Name

A single file stores **no name**. The name is that of the file itself,
unchanged; a final `.dd` or `.sea` (any case) is removed (DECISION). When the
file came from MacBinary or BinHex use the name found there.

### 3.4 Self-expanding files and compressed archives (VERIFIED)

- A self-expanding file has exactly the layout of 3.1 in its data fork. The
  expander program is the **resource fork** of the same file (`CODE`, `DLOG`,
  ... resources). There is no program before the archive bytes and nothing to
  search for. The reader treats the data fork like any other and ignores the
  resource fork.
- `DDCR` files: the packed "original" is itself an old archive with original
  type `DDAR` and creator `DDAP`. Unpack the fork and read the result as
  section 4, subject to the general nesting limit.

### 3.5 The outer resource fork

Compressed files and archives may have a small resource fork with `SitC` 0
and `FCMT` 0: both hold the Finder comment of the file, `SitC` as plain text,
`FCMT` as a length byte followed by text. It is optional to show it as the
comment. It is not the original's resource fork.

## 4. Old combined archive (`DDAR`, DiskDoubler 3.x)

### 4.1 Archive header (78 bytes, VERIFIED)

| Offset | Size | Field |
|---:|---:|:---|
| 0 | 4 | `DDAR` |
| 4 | 2 | 0 |
| 6 | 2 | number of files (folders not counted); advisory |
| 8 | 4 | total length of the archive, this header included |
| 12 | 4 | 0 |
| 16 | 20 | window data of the folder that was combined (rectangle 8, flags 2, position 4, view 2, scroll position 4); 0 for loose files |
| 36 | 40 | 0 |
| 76 | 2 | CRC-X of bytes 0 to 75 |

The records end where the total length says (1,037 of 1,039 archives; the
other two are copies of one damaged file), or at the end of the data if that comes first.

### 4.2 Record (124 bytes, VERIFIED)

| Offset | Size | Field |
|---:|---:|:---|
| 0 | 4 | `DDAR` |
| 4 | 4 | 0 |
| 8 | 1 | name length, at most 63; clamp |
| 9 | 63 | name, Mac OS Roman |
| 72 | 1 | not 0: a folder starts |
| 73 | 1 | not 0: the current folder ends |
| 74 | 4 | length of the first body part, A |
| 78 | 4 | length of the second body part, B |
| 82 | 4 | creation time |
| 86 | 4 | modification time |
| 90 | 8 | files: Finder type and creator **as they were on disk**; folders: window rectangle |
| 98 | 2 | Finder flags |
| 100 | 4 | icon position |
| 104 | 14 | folders: view and scroll position, then 0; files: 0 |
| 118 | 2 | SUM16 of the first body part |
| 120 | 2 | SUM16 of the second body part |
| 122 | 2 | CRC-X of bytes 0 to 121 |

- **Folder start**: no body. Following records are inside it. A and B are 0.
- **Folder end**: test this byte first. The record repeats the fields of the
  last file, including A and B, but **has no body**: the next record follows
  its 124 bytes. Its name is meaningless. More ends than starts: ignore the
  surplus. Folders still open at the end are closed.
- **File**: A + B body bytes follow, then the next record.

### 4.3 Is the member compressed?

The body is one of:

1. a compressed file as in section 3, complete with its optional header copy,
   in the first part; B is 0; type starts with `DD`, creator is `DDAP`;
2. an uncompressed file: first part = data fork, second = resource fork.

Rule (DECISION): it is form 1 if B is 0, the record's creator is `DDAP`, A is
at least 84, the body starts with `ABCD0054`, and that header passes the test
of section 2; otherwise form 2. Real specimens of form 2 (49 members, for
example outline fonts of type `LWFN`, PackIt files and folder icons) have no special Finder flag; the flag
tests used by both reference programs are wrong (section 12).

Form 1: name from the record; type, creator, flags, times and forks from the
inner header. A must be at least 84 + both P. **Advance by A**, not by the
inner lengths, because A includes the header copy when there is one.
Form 2: everything from the record; verify both forks with SUM16.

The SUM16 fields cover the packed bytes of form 1, so damage can be reported
even for methods without a checksum. If it does not match, report the member
as damaged.

An `ABCD0054` header standing where a record is expected (one source skips
such headers; they are the header copies of form 1. With A honoured none is
seen in 1,039 archives) is skipped as 84 bytes.

## 5. New archive (`DDA2`, DiskDoubler Pro 1.x / 4.x)

### 5.1 Archive header (62 bytes, VERIFIED)

| Offset | Size | Field |
|---:|---:|:---|
| 0 | 4 | `DDA2` |
| 4 | 2 | `003E`, the header size |
| 6 | 2 | 1 |
| 8 | 2 | number of files |
| 10 | 2 | number of folders, the root not counted |
| 12 | 4 | next unused folder id, that is number of folders + 3 |
| 16 | 6 | 0 |
| 22 | 2 | options used (compression choice); ignore |
| 24 | 4 | 0 |
| 28 | 4 | total unpacked length |
| 32 | 4 | 0 |
| 36 | 4 | length of the archive |
| 40 | 4 | offset of the end record |
| 44 | 2 | options; ignore |
| 46 | 14 | 0 |
| 60 | 2 | CRC-X of bytes 0 to 59 |

Counts and offsets are advisory; the record chain is authoritative.

### 5.2 Records (VERIFIED)

All records start alike; the next one begins at record offset + S.

| Offset | Size | Field |
|---:|---:|:---|
| 0 | 4 | `DDA2` |
| 4 | 2 | kind, see below |
| 6 | 1 | name length, at most 31; clamp |
| 7 | 31 | name, Mac OS Roman |
| 38 | 4 | **id of the parent folder**; 1 for the root record |
| 42 | 4 | S, size of the whole record, its body included |
| 46 | 8 | 0 |

| Kind | Meaning | Rest of the record |
|:---|:---|:---|
| bit `8000` set (`8000`, `9000`) | folder | table A; S is 88 |
| bit `4000` set (`4000`, `5000`, `7000`) | compressed file | CRC-X of bytes 0 to 53 at 54; at 56 a file header and forks as in section 3 **without** the copy; S = 140 + both P |
| neither (`0000`, `1000`) | uncompressed file | table B |
| `BBBB` | end record | section 5.3; test this first |

Bits `1000` and `2000` have no known meaning and change nothing.

Table A, folder:

| Offset | Size | Field |
|---:|---:|:---|
| 54 | 4 | creation time |
| 58 | 4 | modification time |
| 62 | 4 | **id of this folder** |
| 66 | 20 | window data as in 4.1 |
| 86 | 2 | CRC-X of bytes 0 to 85 |

Table B, uncompressed file:

| Offset | Size | Field |
|---:|---:|:---|
| 54 | 4 | creation time |
| 58 | 4 | modification time |
| 62 | 4 | Finder type |
| 66 | 4 | Finder creator |
| 70 | 2 | Finder flags |
| 72 | 4 | icon position |
| 76 | 2 | 0 |
| 78 | 4 | D, data fork length |
| 82 | 4 | R, resource fork length |
| 86 | 1 | XOR8 of the data fork |
| 87 | 1 | XOR8 of the resource fork |
| 88 | 2 | CRC-X of bytes 0 to 87 |
| 90 | D + R | the forks, data first; S = 90 + D + R |

**Paths (VERIFIED on 53 archives, 118 folders, 403 files).** The number at 38
is not a nesting depth, although it looks like one in archives with a single
chain of folders. Folder records are numbered in order of appearance: the root
is 2, the next folder record 3, and so on. Every record names its parent by
that id, and the parent's record always comes earlier. The first record is the
root: parent 1, id 2, named after the archive. No other record has parent 1.

DECISION: do not show the root as a folder. Keep a map from id to path, with
id 2 as the top. A member whose parent id is unknown goes to the top and is
reported. An id that is already in the map is an error; keep the first. Since
parents must already be known, cycles cannot arise.

Example (specimen "Mortal Kombat Folder Icons"):

| Kind | Parent | Id | Name | Path without the root |
|:---|---:|---:|:---|:---|
| `8000` | 1 | 2 | `Mortal Kombat ƒ.sea` | (root) |
| `8000` | 2 | 3 | `Mortal Kombat ƒ` | `Mortal Kombat ƒ` |
| `8000` | 3 | 4 | `Goro` | `Mortal Kombat ƒ/Goro` |
| `4000` | 4 | | `Icon` + CR | `Mortal Kombat ƒ/Goro/Icon` + CR |
| `8000` | 3 | 5 | `Johnny Cage` | `Mortal Kombat ƒ/Johnny Cage` |
| `4000` | 5 | | `Icon` + CR | `Mortal Kombat ƒ/Johnny Cage/Icon` + CR |
| `8000` | 3 | 6 | `Kano` | `Mortal Kombat ƒ/Kano` |

### 5.3 End record (VERIFIED)

`DDA2`, the constant `BB BB BE CD`, then a 4-byte table length T, a 2-byte
CRC-X of the table, 8 zero bytes and T bytes of table. Reading stops here.
The table repeats the folder structure as 4-byte values, in the order of the
records: for a folder `80000000` + its id and its record offset, then its
members, then 0. A member that is a file is its record offset; one that is a
folder is written in full at this place, its own members and its 0 included.
The table thus starts with the root and ends with the zeros of all folders open
at the last record (equal in all 50 archives that were compared). A reader does
not need it. An archive that ends without an end record is truncated; keep what
was read.

## 6. Split files (`SPLT`, VERIFIED on three CC0 sets)

"Split" cuts any file into parts named by the user, by default *name*`.1`,
*name*`.2`, ... Each part is a file of type `DDSP` with one 94-byte header:

| Offset | Size | Field |
|---:|---:|:---|
| 0 | 4 | `SPLT` |
| 4 | 4 | set identifier, equal in all parts |
| 8 | 4 | data fork length of the whole file, D |
| 12 | 4 | resource fork length of the whole file, R |
| 16 | 4 | Finder type of the whole file |
| 20 | 4 | Finder creator |
| 24 | 2 | Finder flags |
| 26 | 6 | icon position, folder id |
| 32 | 4 | modification time (INFERRED from three sets) |
| 36 | 4 | creation time (INFERRED) |
| 40 | 2 | number of parts, N |
| 42 | 2 | index of this part, from 0 |
| 44 | 4 | number of payload bytes in this part, B |
| 48 | 2 | CRC-X of the payload bytes of this part |
| 50 | 40 | 0 |
| 90 | 4 | `SPLT` |
| 94 | B | payload |

Joining: concatenate the payloads of parts 0 to N - 1. The result is D bytes
of data fork directly followed by R bytes of resource fork, no padding. The
joined file can be of any kind; `DDAR`, `DDA2` and self-expanding files
occur, whose data fork is then read by the sections above.

Parts belong together when bytes 4 to 41 are equal. DECISION: search sibling
files whose name differs only in the final number, verify equality, index,
B and CRC, and require that the sum of all B is D + R. If a part is missing,
report the set as incomplete; no original name is stored, so the joined name
is the part's name without the number.

## 7. Methods

Method byte modulo 128:

| Method | Name in the programs | Section | Status |
|---:|:---|:---|:---|
| 0 | stored | 10.1 | VERIFIED |
| 1 | LZW ("DD A") | 10.2 | VERIFIED |
| 2 | adaptive tree, 256 trees ("Old B") | 10.3 | VERIFIED |
| 3 | run-length | 10.9 | SOURCE-ONLY, undetermined |
| 4 | static Huffman | 10.4 | SOURCE-ONLY |
| 5 | adaptive tree, variable number of trees | 10.3 | SOURCE-ONLY |
| 6 | AutoDoubler B, "ADS", "AD2" | 10.5 | VERIFIED |
| 7 | Stac LZS ("Sigma", DoubleUp card) | 10.6 | VERIFIED |
| 8 | Compact Pro LZH ("DD B") | 10.7 | VERIFIED |
| 9 | AutoDoubler A, "AD1" | 10.5 | VERIFIED |
| 10 | "DD1", "DD2", "DD3" of version 4 | 10.8 | VERIFIED |

Bit `80` of the method byte is set exactly when the delta type is not 0. The
delta field decides; ignore the bit. The pairings of name and method for 2
and 7 are INFERRED; the others come from labelled files.

**Obfuscation.** For methods 1, 2, 4 and 5 let X = `5A` if info A is at least
`2A` and info B has bit `80` clear, else X = 0. X is `5A` in every specimen.
X is applied to the **output** of the decoder: every decoded byte is XORed
with X. The packed stream is not XORed, with one exception in method 1.

**Order of operations**: decode, XOR with X, verify K, undo delta, verify the
second checksum if present.

## 8. Checksums

K is the 16-bit field at 48 or 50. "Bytes" are the U bytes after the XOR with
X and **before** delta is undone.

| Method | Check |
|:---|:---|
| 0 | none; K is 0 (one specimen has an unrelated value). Report as unverified |
| 1 | K = SUM16 of the bytes + the three (de-XORed) prefix bytes, modulo 65,536 |
| 2, 4, 5 | K = SUM16 of the bytes |
| 6, 9, 10 | K is 0 and unused; each block has its own XOR8 values |
| 7 | K = XOR8 of the bytes, and additionally XOR `FF` if U is **even**; the high byte is 0 |
| 8 | K = CRC-A of the bytes |

If info B has bit `40` and U > 0, the field at 78 or 80 is CRC-A of the final
fork, after delta (SOURCE-ONLY; the bit is never set in specimens).

## 9. Delta preprocessing

Applied to the whole fork after decoding. All sums are modulo 256.

| Delta type | Meaning | Status |
|---:|:---|:---|
| 0 | none | |
| 1 | each byte from the second on = stored byte + previous **final** byte | VERIFIED: 17 forks (sounds, pictures) |
| 2 | each byte from the fourth on = stored byte + the final byte **three** positions earlier; the first three bytes are unchanged | VERIFIED: one 24-bit TIFF of 3,240,196 bytes, which becomes a valid and visibly correct picture |
| other | unsupported: report and skip the fork | |

| Stored | Type | Final |
|:---|---:|:---|
| `0A 01 01 FF 05 00 80 80` | 1 | `0A 0B 0C 0B 10 10 90 10` |
| `0A 01 01 FF 05 00 80 80` | 2 | `0A 01 01 09 06 01 89 86` |

## 10. Method details

A decoder receives P bytes and must produce exactly U bytes. Packed bytes left
over are ignored unless stated. Too little input is truncation.

### 10.1 Method 0: stored

The first U packed bytes. P equals U; reject P < U.

### 10.2 Method 1: LZW

The packed fork is a complete Unix `compress` file: three prefix bytes, then
codes, as specified in `docs/compress/format.md`.

- Each of the three **prefix** bytes is XORed with X before use. They read
  `1F 9D` and a flag byte: `90` (up to 16-bit codes, CLEAR enabled) in 4,209
  forks, `8E` (up to 14 bits) in four. DECISION: do not insist on `1F 9D`.
- The code stream after them is plain and **not** XORed; the decoded bytes are.
- Identical to Unix `compress` in: low-bit-first packing, start width 9, first
  entry 257 with CLEAR or 256 without it, width change, groups of eight
  codes, the padding after CLEAR, and the frozen table when full. CLEAR occurs
  and its padding rule is confirmed (4 forks).
- Different: the end is known. Stop at U bytes even if the last string is
  longer; do not decode the final padding bits. Reject widths outside 9 to 16.

### 10.3 Methods 2 and 5: adaptive prefix trees

Order-1 coding with a self-adjusting ("splay") tree per context.

**Trees.** T trees. Method 2 always has T = 256. Method 5 has one leading
byte (not XORed) with T, where 0 means 256; the bit stream starts after it.

Each tree has nodes 1 to 511. Node 1 is the root, 1 to 255 are inner nodes,
256 to 511 are leaves; leaf 256 + v stands for byte value v. At the start, in
every tree, inner node n has left child 2n and right child 2n + 1; thus the
parent of node m is m / 2 rounded down.

**Reading a byte.** The current tree is number 0 at first. Start at the root;
bit 0 goes to the left child, bit 1 to the right child, until a leaf is
reached. Its value v is the decoded byte (before the XOR with X). Then update
the current tree for v, and make tree number (v modulo T) current. Note that
v before the XOR is used.

**Update for v.** Start with node N = 256 + v and repeat:

1. Let Q be the parent of N. If Q is the root, the update is finished.
2. Let G be the parent of Q and W the other child of G, the sibling of Q.
3. Exchange the subtrees N and W: N becomes the child of G on the side where W
   was, W becomes the child of Q on the side where N was. Q itself stays.
   Correct the parents of both.
4. If G is the root, the update is finished; else set N = G and repeat.

The shape is always a full binary tree with 256 leaves, so every bit sequence
is valid and damage shows only through K. The deepest possible leaf is 255
levels down.

Vectors (method 2, X = `5A`; `unar` agrees):

| U | Packed | Output | K |
|---:|:---|:---|:---|
| 11 | `3B 38 28 3B 89 DD C7 7B 30` | `abracadabra` | `0454` |
| 5 | `5A 5A CE 95 68` | `00 00 00 FF 00` | `00FF` |

In the first, the eight bits `00111011` are the value `3B` = `a` XOR `5A`
from the untouched tree 0. In the second the first byte is likewise `5A`.
Tree `5A` is untouched when the second byte is read, so it is again the plain
8 bits `5A`; the third is read in the same tree after one update.

Vector for method 5 with T = 3 (generated; confirmed only against the
untested code of the reference): `03 3B 38 D0 77 8C 1C 91 46 00`, U = 11,
`abracadabra`, K `0454`.

### 10.4 Method 4: static Huffman (SOURCE-ONLY)

The same stream as StuffIt method 3 (`docs/stuffit/lz-methods.md`, section
5): a tree in prefix form (bit 1 + 8-bit value for a leaf, bit 0 + zero
branch + one branch for an inner node), followed directly by U codes. Output
is XORed with X, K is SUM16. One source has untested code for it, the other
only the name. DECISION: implement it, but release a fork only if K matches;
otherwise report "method 4 not understood".

Generated vector: `4E C9 CC F9 28 9C 3E 45 7C`, U = 11, `abracadabra`, K
`0454`. Codes, for the bytes before XOR: `3B` = `0`, `39` = `100`, `3E` =
`101`, `28` = `110`, `38` = `111`.

### 10.5 Methods 6 and 9: AutoDoubler blocks (VERIFIED)

Both methods have the same format. They differ only in the block size used by
the packer: 4,096 bytes for method 9, 8,192 for method 6. The packed fork is a
chain of blocks followed by an index.

**Block header, 12 bytes:**

| Offset | Size | Field |
|---:|---:|:---|
| 0 | 2 | packed length of the block, C (header not counted; a multiple of 4) |
| 2 | 2 | unpacked length of the block, V |
| 4 | 4 | 0 |
| 8 | 1 | XOR8 of the C packed bytes, before decoding |
| 9 | 1 | flags |
| 10 | 1 | 0 |
| 11 | 1 | XOR8 of header bytes 0 to 10 |

Flags: bit 0 = the block is stored; bits 1 and 2 = number of padding bytes at
the end of the C bytes (ignore); bit 3 is
set in method 6 and clear in method 9 (ignore).

All blocks but the last have the full size. The next block begins C bytes
after the header. Blocks are independent: a match never reaches into the
previous block. Decoding stops when the sum of V reaches U.

**Stored block:** its first V bytes are the output.

**Coded block:** a bit stream of items until V bytes are produced:

| Bits | Item |
|:---|:---|
| `0` + 8 bits | literal byte |
| `1` `0` + 8 bits, then length | match, distance 1 to 255 |
| `1` `1` + 12 bits, then length | match, distance 1 to 4,095 |

| Length bits | Length |
|:---|:---|
| `0` | 2 |
| `1 0 0` | 3 |
| `1 0 1` | 4 |
| `1 1` + 4 bits n | 5 + n (5 to 20) |

A match copies bytes from *distance* back in the block's output. The last
match may be longer than the room left in the block; it is cut there without
error. This is normal. A distance of 0, or one beyond the start of the block,
is corrupt. In more than 1,000 forks no match is longer than its distance;
still, copy byte by byte so that it would repeat (DECISION).

**Checks:** a wrong header XOR8 or data XOR8 means damage. Verify both; the
reference verifies only the header. Six forks with damaged blocks were
found: the data XOR8 exposes five, the header XOR8 the sixth.

**Index after the last block** (ignore, or use as a check): number of blocks
twice (4 bytes each), block size (4 bytes: 4,096 or 8,192), one byte XOR8 of
all offset bytes, three zero bytes, then for each block its offset counted
from the start of the *file header* (4 bytes), the offset just after the last
block, and last the length of the index without this final field. With n
blocks the index has 4n + 24 bytes and that final field. In 29 of 200 `DDA2`
members the offsets count from the start of the archive instead.

Generated vector (method 9, data fork alone, U = 17, output
`abcabcabcdabcabca`), 48 bytes:

`00 0C 00 11 00 00 00 00 79 04 00 60 30 98 8C 70 1C 80 E1 92 0A C8 00 00`
(block) `00 00 00 01 00 00 00 01 00 00 10 00 38 00 00 00 00 00 00 54 00 00 00 6C 00 00 00 18` (index)

Items: `a`, `b`, `c`, match 3/3, match 3/3, `d`, match 10/7. The same as
method 6 has header bytes 9 to 11 `0C 00 68` and `00 00 20 00` in the index.

### 10.6 Method 7: Stac LZS (VERIFIED)

**Prefix:**

| Offset | Size | Field |
|---:|---:|:---|
| 0 | 2 | CRC-X of the prefix from offset 2 to its end |
| 2 | 4 | chunk size, `00003000` |
| 6 | 4 | number of chunks, n = U / chunk size rounded up |
| 10 | 8 | 0 |
| 18 | 2n | packed size of each chunk |

The bit stream starts at 18 + 2n. Chunks are only bookkeeping: the stream is
**one** continuous LZS stream over all of them, with a single end mark and no
alignment between chunks. The chunk sizes add up to the length of the stream.

**The stream is stored inverted.** First complement every byte of it. In the
result:

| Bits | Item |
|:---|:---|
| `0` + 8 bits b | literal: the output byte is the complement of b |
| `1 1` + 7 bits, then length | match, distance 1 to 127 |
| `1 0` + 11 bits, then length | match, distance 1 to 2,047 |
| `1 1` + `0000000` | end mark |

Equivalently: a literal is the 8 bits as they stand in the file. A match
copies output bytes unchanged.

| Length bits | Length |
|:---|:---|
| `00`, `01`, `10` | 2, 3, 4 |
| `1100`, `1101`, `1110` | 5, 6, 7 |
| `1111`, then groups of 4 bits | 8 + the sum of all groups; a group of `1111` (15) is followed by another group, any other value is the last |

Matches overlap (distance 1 repeats a byte) and may be far longer than the
2 KiB window. Window contents before the start do not exist: a distance beyond
the output produced so far is corrupt, and so is an 11-bit distance of 0
(DECISION; the reference treats a zero in its first 7 bits as the end).

Every specimen produces exactly U bytes and then has the end mark, after which
the rest of the last byte is one-bits in the file. Stop at U bytes; a missing
end mark is not an error. An end mark before U bytes is.

Generated vectors:

| U | Packed fork | Output | K |
|---:|:---|:---|:---|
| 12 | `2C 7E 00 00 30 00 00 00 00 01 00 00 00 00 00 00 00 00 00 09 B0 D8 AC 67 C2 B2 1D 73 FF` | `abcabcabcdab` | `00F8` |
| 41 | `DD 91 00 00 30 00 00 00 00 01 00 00 00 00 00 00 00 00 00 06 BC 1F 80 03 4F FF` | 41 times `x` | `0078` |

First vector: literals `a` `b` `c`, match 3/6, literal `d`, match 10/2, end.
Its stream begins `B0`: inverted `4F` = `0` `1001111`..., a literal whose
inverted value `9E` is `61`. K: XOR8 of the output is `07`, and U is even.

### 10.7 Method 8: Compact Pro LZH and run-length (VERIFIED)

The fork is a 16-byte prefix and a payload. If all 16 bytes are 0, the
payload is LZH data whose output is a run-length stream. If the prefix is not
all 0 (always `00 01` and 14 zero bytes in specimens: eight small resource
forks), the payload is the run-length stream itself.

**What equals Compact Pro** (`src/formats/macintosh/compactpro.rs`): the
run-length code, the code tables, the items, the 8,192-byte window, the
padding rule between blocks. **What differs:**

| | Compact Pro | DiskDoubler method 8 |
|:---|:---|:---|
| block limit | `1FFF0` (131,056) | **`FFF0` (65,520)** |
| run-length only or LZH | entry flag | the 16-byte prefix |
| checksum | CRC-32 over both forks | CRC-A per fork, K |
| afterwards | nothing | possibly delta |

The block limit must be a parameter; with the wrong one, every fork of more than
one block fails at the first block change. (3 specimens with several blocks: up to
3,240,196 unpacked and 294,138 packed bytes.)

**LZH block.** At a byte boundary three code tables follow each other: 256
literal symbols, 64 length symbols, 128 distance symbols. Each table is a
count byte n and n bytes with two 4-bit code lengths each, high half first,
for symbols 0, 1, 2, ...; the remaining symbols have length 0. 2n must not
exceed the number of symbols.

Codes are canonical: sort symbols with a length above 0 by length, then by
symbol number; the first gets the all-zero code; each following code is the
previous plus 1, extended with zero bits when the length grows. Length is at
most 15. An over-full set of lengths is corrupt. (All real tables are
complete.)

Directly after the third table the items start, most significant bit first.
A block counter starts at 0:

| Bits | Item | Counter |
|:---|:---|---:|
| `1` + literal code | one byte | + 2 |
| `0` + length code + distance code + 6 bits | match: length = length symbol (0 to 63); distance = distance symbol × 64 + the 6 bits; a distance of 0 means 8,192 | + 3 |

After an item, if the counter is at least 65,520 and more output is needed,
the block ends: skip to the next byte boundary; let L be the number of bytes
from the first item byte to there; skip 2 more bytes if L is even, 3 if it is
odd. The next block's tables follow. The window continues across blocks and
is zero at the start; a distance reaching before the start reads zeros.
A last block is followed by the same 2 or 3 bytes; ignore them.

**Run-length code.** Keep a *last byte*, 0 at the start.

| Input | Output | Last byte |
|:---|:---|:---|
| any byte except `81` | that byte | that byte |
| `81 82 n`, n from 1 to 255 | the last byte n - 1 more times | unchanged |
| `81 82 00` | `81 82` | `82` |
| `81`, then a byte other than `82` | `81`; then the second byte is processed as if newly read (it may be another `81`) | `81`, then as for that byte |

If exactly one output byte is missing, an `81` is that byte, and nothing after
it is needed. A run or the pair `81 82` that exceeds U is cut.

Generated vector (run-length only): `00 01`, 14 zero bytes,
`41 81 82 05 42 81 82 00 81 43 81 81 82 03`; U = 13; output
`41 41 41 41 41 42 81 82 81 43 81 81 81`; K `83ED`.

### 10.8 Method 10: DD1, DD2, DD3 (VERIFIED)

LZ77 with Huffman codes, in blocks. The three levels differ only in the
packer's effort. The packed fork is a chain of blocks with nothing after it.
Matches may reach into earlier blocks, up to 65,536 bytes back.

**Block header, 22 bytes:**

| Offset | Size | Field |
|---:|---:|:---|
| 0 | 4 | V, unpacked length of the block (largest seen 65,518) |
| 4 | 2 | NL, number of literals |
| 6 | 2 | NM, number of matches |
| 8 | 2 | size of the command part, PC |
| 10 | 2 | size of the literal part, PL |
| 12 | 2 | size of the distance part, PD |
| 14 | 1 | flags: `80` = literals are Huffman coded; `40` = stored block |
| 15 | 1 | 0 |
| 16 | 1 | XOR8 of the command part |
| 17 | 1 | XOR8 of the literal part |
| 18 | 1 | XOR8 of the distance part |
| 19 | 1 | XOR8 of the V unpacked bytes (before delta) |
| 20 | 1 | 0 |
| 21 | 1 | XOR8 of header bytes 0 to 20 |

The parts follow the header in the order **distances (PD), literals (PL),
commands (PC)**, not in the order of the size fields. The next block begins
after them. Each part is its own bit stream starting at a byte boundary.

**Code table.** It starts with a 32-bit descriptor:

| Bits (31 = highest) | Meaning |
|:---|:---|
| 31 to 24 | number of symbols - 1 |
| 23 to 13 | Z, number of bytes that the code lengths occupy |
| 12 to 8 | largest code length |
| 7 to 3 | w, width of a stored code length |
| 2 | 1 = lengths with zero flag |
| 1 to 0 | undefined (not always 0); ignore |

The lengths follow, one per symbol in symbol order. Without the zero flag each
is w bits. With it, each is one bit 0 (length 0) or a bit 1 followed by w bits.
A length above the declared maximum is corrupt. The coded data starts exactly
Z bytes after the descriptor, whatever has been used; using more than Z bytes
is corrupt. The codes are canonical as in 10.7, with this maximum. Up to 15
occurs. The descriptor allows 31 (DECISION: accept up to 31).

| Part | Symbols in all specimens | Contents |
|:---|---:|:---|
| distances | 32 | code table, then NM distances |
| literals | 256 | with flag `80`: code table, then NL codes, each giving a byte. Without: NL plain bytes |
| commands | 136 | code table, then commands until V bytes are produced |

**Distance.** Symbol s, then extra bits:

- s from 0 to 3: distance s + 1, no extra bits;
- s from 4 to 31: e = s / 2 rounded down, minus 1, extra bits; distance =
  (2 + (s mod 2)) × 2^e + 1 + the value of the extra bits.

Examples: s = 4 is 5 to 6 (e = 1), 5 is 7 to 8, 6 is 9 to 12 (e = 2), 31 is
49,153 to 65,536 (e = 14). Symbols above 31 are corrupt.

**Command.** Symbol c:

| c | Action |
|:---|:---|
| 0 | output the next literal |
| 1 to 127 | output a match of length c + 2 (3 to 129) with the next distance |
| 128 to 135 | output the next 2^(c - 128) literals (1 to 128) |
| above 135 | corrupt (DECISION) |

The last command of a block may exceed V and is cut there; for a literal run
only the literals still needed are taken. This is normal (88 of 434 forks). Taking more literals than NL or distances than NM, or a distance
beyond the output so far, is corrupt. All specimens use up both lists.

**Stored block** (flag `40`, SOURCE-ONLY): V plain bytes follow the header.
DECISION: the next block begins after them; the header sizes are ignored, and
the fork is released only if the XOR8 at 19 matches.

### 10.9 Method 3: run-length (undetermined)

Only the name is known. One source contains untested code with an impossible
marker value (hexadecimal `144`); decimal 144 is `90`, and the rest of its rule
(marker + 0 = the marker itself, marker + n = n - 1 more copies) is StuffIt's
method 1. DECISION: report method 3 as unsupported. An implementation may try
the rule of `docs/stuffit/lz-methods.md`, section 3, with the XOR of X, and
release the fork only if SUM16 equals K.

## 11. Worked examples from public files

The CC0 repository `ssokolow/diskdoubler-test-files` holds the same files
packed by DiskDoubler 3.7.7 and Pro 4.1.1 with methods 1, 6, 8, 9 and 10 (all
levels), as single files, `DDAR` and `DDA2` archives, self-expanding archives
and split sets. It is suitable as test data. The following is the resource
fork of its `testfile.txt`: U = 332, CRC-A `0E18`, CRC-X `58E8`, SUM16 `0A48`.

Output: 332 bytes that are all 0 except these ranges:

| Offset | Bytes |
|---:|:---|
| 2 | `01 00 00 00 01 1A 00 00 00 1A 00 00 00 32` |
| 259 | `16 00 01 00 00 00 00 00 10 00 0C 00 01` |
| 284 | `01 00 00 00 01 1A 00 00 00 1A 00 00 00 32 53 4F 52 54 02 3A 00 80 00 1C 00 32 00 00 73 74 79 6C 00 00 00 0A 00 80 FF FF 00 00 00 00 3E B5 DB D0` |

Method 1, P = 84, K `0B94`:

```
45 c7 ca 5a b4 6c 09 28 10 08 41 83 01 d1 10 5c c8 b0 a1 c3 87 10 23 4a 9c 48 b1 a2 c5 8b 18 33
6a dc c8 d1 22 13 81 0c 95 68 b1 02 52 e2 c0 80 5b 10 6a 51 89 26 41 05 04 0e b0 80 d1 a2 4d 8b
11 2d 0a b5 a4 70 31 c2 06 41 28 34 4b 95 5a 48 e6 5d 20 45
```

`45 C7 CA` XOR `5A` is `1F 9D 90`; their sum is `014C`, and `0A48` + `014C` =
`0B94`.

Method 6, P = 128:

```
00 58 01 4c 00 00 00 00 e6 0a 00 f9 00 00 00 30 1a 04 06 a0 59 02 51 94 09 20 39 03 63 06 6f 0a
7f 0a 7f 0a 7f 0a 7f 0a 7f 0a 7f 0a 7f 0a 7f 0a 7f 0a 7f 09 fc 16 c4 0f 08 08 10 00 03 20 ac a1
9c b1 1a e4 a6 4f 29 15 00 43 a0 02 00 00 1c c4 9a 9c ce 87 93 64 2d 01 50 81 fe ff 8b 28 f9 6a
db 68 73 74 00 00 00 01 00 00 00 01 00 00 20 00 a4 00 00 00 00 00 00 60 00 00 00 c4 00 00 00 18
```

Method 9, P = 132:

```
00 5c 01 4c 00 00 00 00 65 02 00 76 00 00 00 30 1a 04 06 a0 59 02 51 94 11 20 39 03 63 06 6f 0c
7f 0a 7f 0a 7f 0a 7f 0a 7f 0a 7f 0a 7f 0a 7f 0a 7f 0a 7f 0a 7c 16 bf d0 b6 01 00 00 32 0a ca 0f
c2 05 62 35 c9 4c 9e 52 2a 00 87 40 04 00 00 38 00 c4 9a 1c ce 87 93 64 44 00 02 a1 03 fd ff 04
40 00 f9 6a db 68 67 20 00 00 00 01 00 00 00 01 00 00 10 00 a8 00 00 00 00 00 00 60 00 00 00 c8
00 00 00 18
```

Method 8, P = 202, K `0E18`:

```
00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 80 35 50 56 00 00 60 40 00 50 00 00 60 00 60 50
00 00 00 00 00 00 00 00 00 00 60 00 00 00 60 00 50 00 00 00 00 00 00 00 05 00 56 60 00 00 00 00
00 00 00 00 00 00 00 50 00 00 04 60 00 06 00 00 00 34 50 00 00 00 00 00 00 00 00 00 00 00 00 00
00 00 00 00 00 00 00 00 00 00 00 05 00 00 00 00 00 00 00 00 00 00 00 00 00 60 00 00 00 00 06 00
00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 05 08 00 01 23 00 00 00 00 30 01 10 88 b9 04 ee
05 41 3c 45 b7 90 25 7b 06 2d bf 4c 62 8c 26 8e 9b d6 9a fb bf cc 4c 64 32 8a fc fb b0 5b ac 4f
3c 8b 30 cf 8f ff 80 00 00 00
```

Method 10, P = 113:

```
00 00 01 4c 00 24 00 0e 00 23 00 24 00 14 00 00 47 85 79 9e 00 51 1f 00 e4 1c b2 b3 32 f0 05 00
00 30 12 20 b9 94 4c a9 7e ec 00 00 01 00 1a 32 16 00 00 10 00 0c 53 4f 52 54 02 3a 00 80 00 1c
73 74 79 6c 0a 00 80 ff ff 00 3e b5 db d0 87 02 85 1c 9b bc 61 a0 00 00 00 00 00 00 00 00 00 00
00 01 a0 00 0c 00 08 95 3b ec 06 ed f0 01 42 02 00
```

Its header: V = 332, NL = 36, NM = 14, PC = 35, PL = 36, PD = 20, flags 0
(plain literals). The distance table descriptor `1F 00 E4 1C` means 32
symbols, Z = 7, largest length 4, w = 3, with zero flag.

A single-file header (method 8 version of the same file):

```
ab cd 00 54 00 00 00 0c 00 00 00 0c 00 00 01 4c 00 00 00 ca 00 08 2a 00 e0 03 3d 26 b6 75 79 00
54 45 58 54 74 74 78 74 00 00 00 00 00 00 00 00 00 00 0e 18 00 00 00 00 00 00 00 00 00 00 00 00
00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 c3 f5
```

U = P = 12 for the data fork,
U = 332 and P = 202 for the resource fork, methods 0 and 8, modified
`E0033D26`, created `B6757900`, type `TEXT`, creator `ttxt`, K 0 and `0E18`,
CRC `C3F5`.

## 12. Safety requirements and observed gaps

### 12.1 Safety

- Compute all offsets in 64 bits and check them against the available data
  before use. Reject P that runs past the container (single file: truncation
  of that fork only; the other fork may still be readable).
- U is untrusted: apply the output budget before allocating, and grow output
  as it is produced. Upper bounds of U for given P: method 0: P; methods 2, 4,
  5: 8 × P (a one-leaf tree in method 4 has no bound; it may only fill U
  within the budget); 6 and 9: 8,192 bytes per block of at least 12 bytes;
  method 7 and 1 can exceed 1,000:1.
- Methods 6 and 9: reject V = 0 and V above 8,192, or above the bytes still
  missing. Method 10: reject V = 0 and V above the bytes still missing. This
  guarantees progress. Limit V of a coded block to 65,536 (DECISION).
- Method 8: a match of length 0 adds no output. The counter still advances,
  but a stream of them only consumes input, so it is bounded.
- Method 7: accumulate long lengths with a limit of the bytes still missing.
- `DDA2`: parent ids are untrusted; use the map rule of 5.2. Reject S below the minimum of its kind (88, 140 or 90), else the
  chain could stand still. `DDAR` records always advance by 124 or more.
- Limit folder depth, path length and entry count as for other archives.
  Names may contain a slash, may be empty, `.` or `..`: apply the common Mac
  name rules.
- `DDCR`, split sets and archives in archives count towards the nesting limit.
- A wrong checksum: report the fork as damaged and do not release it as good.
  A wrong record header CRC: the lengths cannot be trusted; stop there.

### 12.2 Encryption

Text in the DiskDoubler Pro self-expander ("wrong password or file is
damaged") shows that password-protected archives exist. No source describes
how they are marked and no specimen was found. An encrypted member would most
likely fail its block XOR8 checks or carry an unknown method. DECISION:
nothing to recognise; report such members as damaged or unsupported.

### 12.3 Not covered

AutoDoubler's "internal compression" of applications changes the program's own
resources and has none of the markers above. It is not an archive.

### 12.4 Observed implementation gaps

The Unarchiver (XADMaster, `unar` 1.10.7):

- decides that a `DDAR` member is uncompressed by Finder flag `0020`; real ones
  do not have it, and parsing the whole archive fails there;
- fails on every `DDA2` archive with an uncompressed member, because it
  expects a file header in each non-folder record;
- takes the parent folder id of `DDA2` records for a nesting depth, so from the
  second folder of a level on it puts folders and files in the wrong place (in
  the example of 5.2 it lists `Kano` at the top);
- does not know delta type 2 and refuses the fork;
- does not read `SPLT` files;
- never checks the data XOR8 of methods 6 and 9 and reports success on
  damaged blocks; rejects matches longer than their
  distance;
- in method 10, a stored block switches the decoder to stored mode for the
  rest of the fork and does not find the next block;
- advances through a `DDAR` file by the inner packed lengths and then has to
  skip the header copy as a stray record.

macutils 2.0b3:

- tests Finder flag `8000` for uncompressed members (wrong as well);
- method 7: takes the start of the stream from the chunk count and does not
  complement literals, so its result is wrong;
- delta type 2: its loop writes past the end when U modulo 3 is 2;
- fails on a header CRC field of 0.

## 13. Evidence and provenance

### 13.1 Specimens

About 4,200 files that the discmaster.textfiles.com index lists as DiskDoubler
or that have the name extension `.dd`
(from CD-ROM images of 1990 to 1999 and archived AOL libraries), and the CC0
repository above. A decoder written from this document's rules gave:

| Method byte | Forks decoded with correct check | Failures |
|:---|---:|:---|
| 0 | 305 (no check exists) | |
| 1 / 129 | 4,206 / 7 | 2: one damaged archive (`NoteBk2.5.dd`, listed twice; its record sum is wrong too) |
| 2 / 130 | 516 / 3 | 0 |
| 6 | 503 | 5: wrong data XOR8 or truncated |
| 7 | 218 | 0 |
| 8 / 136 | 2,103 / 2 | 0; includes the 8 run-length-only forks |
| 9 | 847 | 1: wrong data XOR8 |
| 10 / 138 | 426 / 6 | 2: one truncated, one with wrong part XOR8 |

(Files occur more than once on different discs. A few forks above 400,000
bytes were not decoded.) For 134 forks of all these methods (delta 2 excepted) the output is
identical to that of `unar`. In all files info A is `2A` and info B is 0, so
the rules for other values are SOURCE-ONLY.

Containers: 3,059 single files (of those with Finder type kept, 14
self-expanding and 21 `DDCR`), 1,039 `DDAR` (18 known self-expanding), 53 `DDA2`, 3 split sets of two parts.

Useful specimens (index paths, shortened to item number and file name):

| Feature | File |
|:---|:---|
| delta 2, method 136 | 2259, `Laser Printer Files/Color Frames/A4 Rosa Mex. CLR.TIFF` |
| delta 1, method 129 | 1963, `Files/Util/C-Cm/CheapBeep.dd` |
| delta 1, method 130 | 1963, `Files/MacTechNotes/.../Tech Note PICTs` |
| delta 1, method 136 | 12772, `11000.zip/.../Excellent!.sea` |
| delta 1, method 138 | 34909, `.../Kaboom 3.0/Disk 2/Swarm of Flies` |
| run-length only | 1963, `Files/Game/B/Billiards.dd` |
| method 7 | 1967, `Files/Game/U-Z/Vocab Test.dd` |
| method 2, header CRC 0 | 14334, `DTP/.../Software License` |
| 14-bit LZW | 46524, `.../PR.School.Rept.S90.submd` |
| LZW with CLEAR | 1967, `Files/MIDI/A-G/Encore™ Demo.dd` |
| uncompressed members and folders in `DDAR` | 1963, `Files/Font/H/Harquil Laser Font.dd` |
| `DDCR` | 1967, `Files/Prog/T/Think⁄macsbug ƒ.dd` |
| self-expanding single file | 43151, `.../Removing Fonts (7.0.x) QRG.sea` |
| self-expanding `DDAR` | 13263, `.../Steve's Folder Collection.sea` |
| self-expanding `DDA2` | 21252, `.../Apple HD SC Setup 7.3.5.sea` |
| subfolders and uncompressed members in `DDA2` | 12798, `.../PowerKeys by ARK.sea` |
| true Finder flags in the header copy | 21430, `.../Lock⁄Unlock/Unlock` |

No real specimen: methods 3, 4, 5; stored blocks of method 10; info B bits
`40` and `80`; info A below `2A`; encrypted archives; `ABCD0054` headers between
`DDAR` records.

### 13.2 Sources

| Source | Licence | Used for |
|:---|:---|:---|
| XADMaster: DiskDoubler parser and its method decoders | LGPL 2.1 | file header, archives, all methods |
| macutils 2.0b3, `dd` module, Dik T. Winter, 1992 (Debian source package) | freely distributable | header fields, sums, delta 2, second checksum |
| `ssokolow/diskdoubler-test-files` | CC0 | labelled specimens, names of the methods |
| "Just Solve the File Format Problem" wiki, DiskDoubler page | CC0 | Finder types |

From specimens alone (in no source): the `SPLT` header, uncompressed members of
`DDA2`, its header and end record, the AutoDoubler index and data XOR8, the
method 7 prefix, the role of the header copy, the test for uncompressed `DDAR`
members, and the proof of delta 2. `unar`/`lsar` 1.10.7 were used as black
boxes.

## 14. Clean-room feedback

Notes of the reader's author, from the reader in
`src/formats/macintosh/diskdoubler.rs`.

- Info B (offset 52) is not always 0: it is `20` in the `DDA2` members of three
  self-expanding or combined archives (`SrcCompare 1.2.1`, `SrcModify 1.0.1`,
  `LHA Expander 1.0.3`, all method 10). The bit has no effect; all blocks pass
  their checks.
- The path rule of 5.2 is right and matters: in `Hot Icons LE.sea` 65 forks
  are in the wrong folder if the number at 38 is taken for a depth.
- The three-byte prefix of method 1 is honoured in full, so a flag byte without
  `80` selects codes without CLEAR. No specimen has one.
- A stored fork under a file header (method 0) has no checksum. It is delivered
  without a message, as nearly every archive has one. In `DDAR` the sum in the
  record covers it. If that sum is wrong the whole member is left out, also if
  its forks would pass their own checks.
- A compressed file keeps the name of its content, and a stored ZIP archive its
  directory at the end, so the header has to be tested before other formats are
  looked for by extension (`NN93SH.zip`).
- Section 5.2 is all that uncompressed files in `DDA2` need: all 45 of them in
  the specimens pass their XOR8 values, and those of the CC0 set equal the same
  files packed alone.
- Nothing contradicts the document otherwise. Methods 4 and 5, delta type 2 in
  other methods than 8, the second checksum and stored blocks of method 10 are
  tested with generated data only.
- Folder depth is limited to 100. In `DDAR` the contents of a deeper folder go to
  the deepest one kept, and end records are still counted; in `DDA2` they go to
  the top.

Notes of the editor's author, from `diskdoubler/edit.rs` and `encode.rs`,
checked on the 283 specimens and about 4,000 further files of the same discs.

- **Counts.** All advisory fields of the `DDA2` header are exact: files, folders
  without the root, next id (number of folders + 3), total length (uncompressed
  files included), archive length and offset of the end record.
- **Folder ends in `DDAR`** copy the record written last, with byte 72 set to 0,
  73 to 1 and a new CRC. After an empty folder that is its own start record. Ten
  end records in two archives differ. All real archives have as many ends as
  starts.
- **Body of a compressed file in `DDAR`**: behind the forks is nothing or exactly
  the 84-byte copy of the file header (about 1 in 9). Times of record and file
  header are equal, with two exceptions; the Finder flags often differ, as the
  packer clears some.
- **Record type**: `DDF` and the digit of the method, but also `DDFL`, `DD01` and
  others; it does not tell the method reliably.
- **Empty forks** have P = 0, and as method that of the other fork or 0.
- **Method 6 and 9**: the offsets of the index are counted from two places (10.5).
  In 10 archives all 38 are counted from the start of the archive, exactly; no
  archive has both kinds. Whether a program depends on them is not known, so the
  editor keeps the kind and makes them again when a file moves. A stored block is as long as its
  data; bits 1 and 2 of its flags are the number of padding bytes.
- **Method 7**: a chunk ends with the last whole byte before the item in which the
  output crosses a multiple of 12,288 bytes. Items are not cut there. The largest
  distance seen is 2,039 and the longest match 1,952 bytes.
- **Method 10**: real blocks end when NL + NM reaches 5,121 or V reaches 65,404;
  the largest V is 65,518 and the largest distance 65,534. All code tables are
  complete codes with at most 15 bits; w is 3 if no length exceeds 7, else 4.
  Runs of literals are written as powers of two in ascending order. A block
  without any match, or a stored one, was not seen; the editor writes the first
  for data that does not repeat, and `unar` accepts it.
- **`unar` 1.10.7** refuses a match of methods 6 and 9 that is longer than its
  distance. No real file has one, so the editor writes none.
- **Not tested**: whether any version of DiskDoubler opens the written files. They
  were read by this crate, by `unar` (4,047 of the 4,099 edited files; it reads the
  originals of the others no better) and by an auditor written from this document.
- **Self-expanding files** of which only the data fork is left look like archives.
  Often the resource fork follows the archive in the same file; it is then
  recognized by its `CODE` resources.
