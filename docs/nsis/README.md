# NSIS installers

How to read the files inside installers made with NSIS, the
Nullsoft Scriptable Install System, from version 1.1 (2001) to 3.13 (2026).
Everything is in one Windows executable: a stub program, then a *first header*,
a compressed *script header*, and the installed files as compressed *items*.

| Document | Contents |
|---|---|
| this file | Provenance, detection, the first header, items, solid and non-solid data, compression methods, checksums, damaged input, limits, vectors |
| [`header.md`](header.md) | The script header in all its layouts, strings and their escape codes, file names and times, the rebuilt uninstaller, unnamed fallback, a worked example |

## 1. Provenance and evidence

Clean-room prose specification: the author read the NSIS source, the
implementer reads only these documents. No code and no pseudo-code.

| Label | Meaning |
|---|---|
| **Observed** | Seen in the specimens of section 11 |
| **Crafted** | Confirmed with an installer built for the purpose with makensis 3.11 |
| **Source** | Taken from the NSIS source of that version, not confirmed on a file |
| **DECISION** | A choice made by this specification |

Unmarked statements about layouts are Observed. Sources: the NSIS source
(zlib licence), from its repository for 2.0a2 and later, and for 1.1o, 1.43,
1.44, 1.54, 1.70, 1.98 and the 2.0 alphas from the source files that each
version's own installer contains. 7-Zip was used only as a black box, for
comparison.

All integers are little-endian. Offsets in files are decimal unless marked
`0x`, byte sequences are hexadecimal. "Word *n*" is the 32-bit value at byte
4*n* of the structure in question.

## 2. Terms and generations

- **base**: file offset of the first header.
- **stub**: the bytes before base, an ordinary PE program.
- **total**: length field of the first header (section 4).
- **script header**: sections, instructions ("entries") and strings.
- **item**: one compressed file or other data block.
- **data area**: where the items are. The script header refers to an item by its
  **data offset**, counted from the start of the data area.

There are three generations of the first header. No version number is stored.
The script header may contain a text such as `Nullsoft Install System v2.46`,
but authors can replace it: never use it to choose a layout.

| Generation | Versions | Text | First header | Order after it |
|---|---|---|---|---|
| A | 1.1 | `NullSoftInst` | 28 bytes | script header, data |
| B | about 1.2 to 1.6 | `NullSoftInst` | 32 bytes | data, script header |
| C | 1.70 to 3.x | `NullsoftInst` | 28 bytes | script header, data |

The texts differ in the letter `S`/`s`. Files with the text of B and the
structure of A do not exist: the forms are told apart by the bytes before the
text (section 3).

## 3. Detection

DECISION: a file is an NSIS installer if all of this holds.

1. It begins with `MZ`.
2. At an offset that is a multiple of 512 there is one of:
   - **A**: a byte EC, ED, EE or EF, then `BE AD DE`, then `NullSoftInst`;
   - **B**: a 32-bit value below 8, then `EF BE AD DE`, then `NullSoftInst`;
   - **C**: a 32-bit value below 16, then `EF BE AD DE`, then `NullsoftInst`.
3. The whole first header is present, and its lengths are possible: the length
   of the script header is not 0 and total is larger than the first header. For
   B, script header offset + 36 is at most total.

Take the first such offset; it is base. The NSIS stub does the same search over
its own file. The other parts of the file cannot be used: the signature also
occurs at other alignments, in the stub's code as an operand and at the start of
the uninstaller item inside the data (section 7 of `header.md`).

DECISION: an uninstaller (flag in the first header, section 4) passes these tests but is not
taken for an installer. Most hold no files, and the others only what they use themselves, so
opening one would hide the program itself. In generation C with exactly one of the flags 1 and 2
set, the start of the script header has to be decoded to see which of the two meanings of 4.3
applies. If that fails, it counts as an installer.

Do not use total against the file size in detection: a truncated installer is
still one (section 9). Do not use the PE structure: stubs were packed, and their
sections, version resource and manifest vary. The rules matched all 52
specimens and 20 crafted files, and none of 147 other Windows and DOS
executables, most of them other installers.

Data after base + total is legal: digital signatures are there. Ignore it.

## 4. First header

### 4.1 Generation A

| Offset | Size | Field |
|---|---|---|
| 0 | 4 | DEADBEECh with two flags in the low bits: 1 checksum present, 2 uninstaller |
| 4 | 12 | `NullSoftInst` |
| 16 | 4 | Stored length of the script header |
| 20 | 4 | Its decompressed length; 0: it is not compressed |
| 24 | 4 | Length of everything after the first header, without the checksum |

The script header follows, without a length prefix. The data area begins right
after its stored bytes and ends at base + 28 + the last field. The checksum is
the 4 bytes after that.

### 4.2 Generation B

| Offset | Size | Field |
|---|---|---|
| 0 | 4 | Flags: 1 checksum present, 2 uninstaller, 4 silent |
| 4 | 4 | DEADBEEFh |
| 8 | 12 | `NullSoftInst` |
| 20 | 4 | Decompressed length of the script header |
| 24 | 4 | Offset of the script header item, counted from base + 32 |
| 28 | 4 | Total: from base to the end, with first header and checksum |

The data area begins at base + 32. Its length is the field at 24, and the script
header is an ordinary item (section 5) after the last data item. With a checksum
4 more bytes follow; they are the last 4 of total.

### 4.3 Generation C

| Offset | Size | Field |
|---|---|---|
| 0 | 4 | Flags, see below |
| 4 | 4 | DEADBEEFh |
| 8 | 12 | `NullsoftInst` |
| 20 | 4 | Decompressed length of the script header |
| 24 | 4 | Total, as in B |

| Flag | Up to 2.0b3 | From 2.0b4 |
|---|---|---|
| 1 | checksum present | uninstaller |
| 2 | uninstaller | silent |
| 4 | silent | **no** checksum |
| 8 | checksum cannot be skipped | same |

The meaning follows from the layout of the script header: block table (or the
layout 2.0b4p) means the right column (`header.md`). Until the layout is known,
use the item chain of section 5 to find out whether a checksum is there.

From here on, "end" is base + total, less 4 if a checksum is present.

## 5. Items

### 5.1 Form of the data in generation C

Three forms, chosen by the author of the installer. No field names the form. Let
W be the 32-bit value at base + 28, L the length of the script header.

1. **Stored**: W = L, and L bytes fit before the end. The script header is
   not compressed; data items follow, in the non-solid form.
2. **Non-solid**: bit 31 of W is set, W without it fits before the end, and that
   many bytes decode (section 6) to exactly L bytes.
3. **Solid**: otherwise. Everything from base + 28 to the end is one compressed
   stream. It decodes to: the value L as 32 bits, the script header, the data
   area.

Test in this order. Bit 31 of W alone proves nothing: a solid bzip2 stream can
begin `31 04 0E DE`, which has it set. In the solid case the first decoded value
must be L; if not, the method guess was wrong or the file is damaged.

### 5.2 Item

An item is a 32-bit prefix and then the bytes.

- Generations A, B, and C when non-solid or stored: bit 31 of the prefix says
  "compressed", the other bits are the stored length. An item that compression
  would not make smaller is stored, so both kinds are mixed freely.
- Solid: the prefix is the plain length and the bytes are the contents. There
  is no flag; all 32 bits are length.

The decompressed size of an item is recorded nowhere. Items have no checksum.
Two File instructions with equal contents share an item.

**Item chain.** Walk the data area from offset 0, prefix by prefix. The chain
gives the set of valid data offsets. In a sound file it ends exactly at the end
of the data area: at base + total, or 4 bytes earlier if there is a checksum.
Exceptions:

- generation A: at the uninstaller's data offset stands a bare 32-bit number
  (`header.md` section 7), so the chain breaks there. End it at that offset;
- generation B: the chain ends where the script header item begins. Between that
  item and the end there can be zeros (287 bytes in `2002-06-03-36868`, which has no
  files at all);
- a damaged file.

Empty items (length 0) are legal: an installed empty file.

## 6. Compression methods

| Method | Versions | First byte of the stream |
|---|---|---|
| zlib-wrapped deflate | A, B | 78, then DA in all specimens |
| raw deflate | C | anything |
| bzip2, changed | C from 1.9x | 31 |
| LZMA | C from 2.0x | properties, 5D by default |

One installer uses one method for everything. It is not recorded. DECISION: in A
and B use zlib. In C decide on the script header, or on the solid stream:

1. first byte 31: try bzip2, first the new form, then the old one (6.3);
2. first byte below E1 and bytes 1 to 4, read as a 32-bit number, a dictionary
   size of at most 2^30, and byte 5 zero: try LZMA;
3. raw deflate.

Accept the first that decodes and gives a length of L (solid: a first value of
L). Then use the same method for all items, and do not guess again. The solid
stream can be tested by decoding the first 4 bytes and comparing them with L
before the rest.

### 6.1 zlib-wrapped deflate (A, B)

Standard zlib header, deflate with a 32 KiB window, but the stream was flushed
instead of finished. It ends in an empty stored block (`00 00 FF FF`), **has no
block marked final and no Adler-32**. The end of the item is the end of the
stream. A decoder that insists on a final block fails on every file. Accept the
end of input only at a block boundary.

### 6.2 Raw deflate (C)

No zlib header and no checksum. Two differences between versions matter.

- **1.70**: the stream is flushed, not finished, exactly as in 6.1. Later
  versions end with a normal final block.
- **Stored blocks**: from October 2002 (2.0a7 or 2.0b0) to 2.51 a stored block
  has **only the 16-bit length**. The complement that deflate puts after it is
  missing: after the 3 header bits and the padding to a byte boundary come 2
  bytes of length and then the data. 1.x, 2.0a1 and 3.x have the standard
  4 bytes. All other block types are standard. (Observed in 2.0b3, in
  `2003-10-13-148446`, for one member; standard form Observed in 3.11 and 1.70)

A stream with short stored blocks breaks every standard decoder, in the middle of
a file that otherwise decodes. The Debian packages of 2.x may have used the
system zlib and then write the standard form. DECISION: at each stored block read
4 bytes; if the last 2 are the complement of the first 2, it is the standard form.
Otherwise it is the short one: the data begins after the first 2. Use the short
form only in generation C. An empty short block at the very end can have fewer
than 4 bytes after it.

The check is not absolute: 1 short block in 65,536 with random data looks
standard. DECISION: if decoding fails after a block was taken as standard, decode
the item again with all stored blocks short.

### 6.3 bzip2 (C)

The block format of bzip2 with these changes:

- no stream header: `BZh9` is absent, the block size is always 900,000;
- a block begins with the single byte 31 in place of the 48-bit magic number;
- **no block checksum**;
- **new form, 2.0b0 and later**: no "randomised" bit. **Old form, 1.9x to
  2.0a7**: the bit is present, always 0 in the specimens;
- then the standard content: 24-bit origin pointer, the used-symbol maps, the
  number of groups, the selectors, the code lengths, the symbols;
- after the last block the byte 17, instead of the 48-bit end number, and
  **no combined checksum**.

Bits are taken from the high end as in bzip2. Blocks are packed bit after bit;
only the first begins on a byte boundary. After the 17 the last byte is filled
with zeros.

The two forms differ by one bit, so the wrong one gives an impossible group count
or selector within the first block. DECISION: if the form cannot be told by a
decoding error, use the one that gives the length L. Remember the form for the
whole file.

### 6.4 LZMA (C)

One property byte (lc, lp, pb as in `.lzma` files), the 32-bit dictionary size,
then the LZMA data at once: **the 64-bit size of `.lzma` files is absent**. The
stream always ends with an end marker. The default is `5D 00 00 80 00`, 8 MiB;
the author can choose the dictionary size. Treat a size below 4,096 as 4,096.
Nothing may follow the end marker within an item, and only the checksum may
follow a solid stream. Solid streams have one set of properties at the start.

Some third-party builds are reported to put a filter byte before the properties
and to apply an x86 filter. None was found. Not covered.

## 7. Checksums

| Generation | Algorithm | Range | Position |
|---|---|---|---|
| A | Adler-32, standard, start value **1** | from file offset 0 to the end of the data area | directly after the data area |
| B | Adler-32 with start value **0** | from file offset 0 to base + total - 4 | last 4 bytes of total |
| C | CRC-32, as in zip | from file offset **512** to base + total - 4 | last 4 bytes of total |

Start value 0 means both sums start at 0; all else is Adler-32. The range
includes the stub, whose first 512 bytes C leaves out. A build option of the C
versions includes them; no file with it was found. (Source)

| Result on the 52 specimens | Files |
|---|---|
| Value matches | 44 |
| No checksum, and the flag says so | 3 |
| Flag says present, value differs, all items decode | 5 |

DECISION: a wrong checksum is a warning, never a reason to refuse. The five files
(2001-07-07, 2001-09-14, 2002-03-15, 2003-08-12, 2015-08-24) agree with no
continuous range and none of the usual algorithms. They were probably changed
after they were built, for example by an icon editor. Where they contain an
uninstaller, the checksum of the rebuilt one is wrong too, which fits, since it is
made from the same stub.

## 8. Encryption, sets of files

Official NSIS has neither encryption nor installers in several files. There is
nothing to recognise and nothing to ask a companion file for. (Source)

Some installers download further files or run other archives they contain; those
are ordinary members. Forks that keep data in a second file (NSISBI) or change
the format were not found and are not covered. They fail in detection, in
section 5.1, or in the layout tests; report "unsupported NSIS variant".

## 9. Damaged input

- **Truncated file.** Use min(base + total, file size) as the end, and report it.
  Non-solid: items that are complete are delivered. In generation B the script
  header is at the end and is lost; deliver unnamed items. Solid: decode as far as
  the stream goes and deliver the items that are complete.
- **An item does not decode**: report it with its path and go on. In a solid
  stream nothing after the error can be read.
- **A script header that does not decode** or fits no layout: unnamed items
  (`header.md` section 8). If no item is valid either, fail.
- **An offset outside the item chain**: skip that member and report it. DECISION:
  in a truncated file, offsets beyond the point where the chain stopped are not
  held against a layout.

Never trust counts and lengths from the file before a bounds check. All additions
of offsets can overflow 32 bits.

## 10. Limits

DECISION:

- Script header: at most 64 MiB decoded. The largest seen is 246 KB.
- Decoded bytes: count each decoded item, or the solid stream once, against the
  output limit that the crate applies to installers. Decode an item once, however
  many instructions use it; deliver it once per different path.
- LZMA: refuse a dictionary above 1 GiB. Allocate the window as output arrives,
  not from the property field.
- Strings: stop at 8,192 characters after expansion and at 8 levels of nested
  language strings. A string can contain itself.
- Entries: at most 10^6. Their number is bounded by the script header anyway.

## 11. Verification

| Checked | How |
|---|---|
| 52 specimens, 2001 to 2026, 4,868 members | throwaway reader written from the facts above: every item of every file decoded to its end, every member named, no item chain with an unexplained rest |
| Stored checksum of 44 of them | section 7 |
| 42 rebuilt uninstallers (`header.md` section 7) | 35: their own stored checksum matches; it covers stub, icon patches and uninstaller data. 3 have none, 4 belong to the five files of section 7 |
| 12 specimens from 2.10 to 3.13 | 7-Zip 26.01: same contents (SHA-256) and same names for every file it extracts. It cannot open anything older |
| 40 members of 1.1o, 1.43, 1.44, 1.54, 1.70, 1.96, 1.98 and 2.10 | BLAKE3 values published by the Discmaster index: all equal |
| 17 installers built with 3.11 | all three methods, solid and not, ANSI and Unicode, stored, CRC off and forced, amd64: 13 of 14 members equal the input files, the 14th is the plug-in added by makensis |

Specimens by script header layout (`header.md` section 2): 1.1: 1; 1.2: 1; 1.3:
11; 1.5: 1; 1.7: 1; 1.96: 5; 1.98: 4; 2.0a1: 1; 2.0a3: 2; 2.0a5: 2; 2.0a7: 1;
2.0b0: 2; 2.0b2: 6; 2.0b4p: 1; block table: 13.

### Not verified

- 2.0a2 and 2.0rc1: from the source only. Versions before 1.1, and 1.55 to 1.69.
- Short stored blocks in 2.x after 2.0b3, and inside solid streams.
- A checksum that covers the first 512 bytes; big installers above 2 GiB.
- Netscape plug-in instructions of 1.x; WriteUninstaller in the Unicode fork.
- ARM64 stubs; third-party forks other than the 2.46 Unicode one.
- User variables and language strings in file names: Crafted with 3.11 only.

## 12. Test vectors

### 12.1 First headers

| File | Base | Bytes from base |
|---|---|---|
| `nsis11o.exe` (A) | 21,504 | `ED BE AD DE 4E 75 6C 6C 53 6F 66 74 49 6E 73 74 FC 06 00 00 A9 13 00 00 28 5F 03 00`, then `78 DA` |
| `2001-06-19-86070` (B) | 36,352 | `01 00 00 00 EF BE AD DE 4E 75 6C 6C 53 6F 66 74 49 6E 73 74 EC 09 00 00 7E BD 00 00 36 C2 00 00`, then the item prefix `59 3C 00 80` |
| `2003-03-01-65682` (C, non-solid) | 34,816 | `01 00 00 00 EF BE AD DE 4E 75 6C 6C 73 6F 66 74 49 6E 73 74 5D 09 00 00 92 78 00 00`, then `2E 04 00 80` |
| `2002-08-11-249489` (C, solid, no checksum) | 35,840 | `00 00 00 00 EF BE AD DE 4E 75 6C 6C 73 6F 66 74 49 6E 73 74 C8 07 00 00 91 42 03 00`, then `31 01 67 C6` |
| `2013-01-05-666192` (C, stored) | 64,000 | `00 00 00 00 EF BE AD DE 4E 75 6C 6C 73 6F 66 74 49 6E 73 74 86 C1 03 00 1A 12 09 00`, then `86 C1 03 00` |

Checks: the first file is 242,504 bytes long; 21,504 + 28 + 35F28h = 242,500 is
where its checksum `30 B6 2C 40` stands. In the second, 36,352 + C236h = 86,070 is
the file size. In the fourth, the solid stream decodes to a first value of 7C8h.

### 12.2 Items

The text `NSIS ` (with the space) 40 times, 200 bytes, with prefix:

| Method | Bytes |
|---|---|
| Raw deflate, Crafted | `0A 00 00 80` `F3 0B F6 0C 56 F0 1B FA 04 00` |
| bzip2, new form, Crafted | `1A 00 00 80` `31 00 00 77 2C 00 80 00 00 42 10 00 40 00 61 9A 68 14 A0 E0 98 26 89 C2 78 B8` |
| bzip2, old form, made from the above by inserting the bit | `1B 00 00 80` `31 00 00 3B 96 00 40 00 00 21 08 00 20 00 30 CD 34 0A 50 70 4C 13 44 E1 3C 5C 00` |
| LZMA, Crafted | `17 00 00 80` `5D 00 00 80 00` `00 27 14 C5 35 B9 51 15 68 F0 D7 17 FF FF A7 CE 00 00` |

The word `hello` in one final stored block, made by hand: standard `01 05 00 FA FF
68 65 6C 6C 6F`, short form `01 05 00 68 65 6C 6C 6F`.

A flushed stream (generations A and B, and without `78 DA` in 1.70) of the same
word as a non-final stored block: `78 DA 00 05 00 FA FF 68 65 6C 6C 6F 00 00 00 FF
FF`. It has no final block and must decode to 5 bytes.

Expected results for real files (path, size, SHA-256, time) are kept outside the
repository.

## 13. Clean-room feedback

From the implementer, who read only these documents. A reader written from them gave all
4,868 members of the 52 specimens with the expected path, size, SHA-256 and time at the first
attempt. No statement above was found to be wrong. These points were added or decided
differently:

- **Ties between compact layouts** (`header.md`, section 3). A header whose first section
  has no contents and whose last entry has opcode 0 can also be read with H smaller by the size
  of one entry: the File entries stay the same, so the number of items is a tie, and names come
  out cut. This was met with synthetic installers, not with a specimen. The implementation
  breaks a tie first by the number of file names that begin where a string begins, that is,
  directly behind a zero byte and not with one. Only then the order of the table and the
  smaller H decide.
- **2.0a5 and 2.0a6**: the test for the byte F1 applies to the 2.0a5 layout alone. In 2.0a3 the
  same byte is `$CMDLINE`.
- **Short stored blocks** (section 6.2). Checking each block on its own fails for 1 block in
  65,536, which matters in large installers of packed files. A stream has one form throughout,
  so the implementation settles it at the first stored block. If that was read as standard and
  the stream then fails, or the first value of a solid stream is not L, it decodes the stream
  again as short. A separate item read as short has to use up its input. Tested with
  synthetic data only.
- **Item chain of a solid stream**. With a block table it is not needed to choose the layout,
  and walking it would mean to decode the stream twice. Offsets are then checked while the
  members are read.
- **Order**. Members are delivered in the order of their data, not of the script. Only that
  allows a solid stream to be decoded once without keeping it.
- **Assignments** (`header.md`, section 6.2): a value other than `$OUTDIR` assigned to the same
  variable ends the replacement.
- **Detection** looks for the first header in the first 16 MiB only, so that large other
  programs are not read to their end. The highest base in a specimen is far below that.
- **Uninstallers** are not opened, so `header.md` says more about them than the reader needs.
  The flags of the first header are ambiguous without the script header: 1 is a checksum in
  the installers up to 2.0b3, but the uninstaller of a later version. The first 76 decoded
  bytes tell whether there is a block table. All 44 uninstallers in or beside the specimens but
  one are recognised; that of the 2.0b4p snapshot has a compact header and so looks like
  an older installer with a checksum.
- **Repeated uninstallers**: two instructions can write the same uninstaller under two names. In
  a solid stream it has to be kept, as its items cannot be read again.
- **Damaged items** count against the output limit with what they produced, or with a whole
  block for bzip2, and are not tried again for another name.
- **Unreferenced items** are mentioned when there are more than 8.
- **Rebuilt uninstaller**: for an installer built with makensis 3.11 the result equals, byte for
  byte, the uninstaller that makensis hands to `!uninstfinalize`, and what 7-Zip 26.01 extracts.
- **64-bit block table** and a data area that ends in a complete uninstaller were confirmed
  with installers built for the purpose (`testdata/nsis/`).
