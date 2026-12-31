# The ZOO archive format

ZOO is Rahul Dhesi's archiver of 1986 to 1991 (versions 1.0 to 2.10) for
MS-DOS, Unix, Amiga, Atari and VMS. Extension `.zoo`; `.ozz` and arbitrary
names occur. This document is enough to write a reader without other source
code. For the LZH method it relies on `docs/lha/methods.md` of this
repository. The test archives of section 10 are in `testdata/zoo/` of this
repository.

## 1. How to read this document

- **VERIFIED**: checked by a throwaway decoder written from this text on
  real archives, with matching CRC and size. Unlabelled statements in
  sections 2 to 6 are VERIFIED.
- **SOURCE-ONLY**: from open source readers; no real file seen.
- **DECISION**: sources differ or real files need a choice; numbers refer to
  section 11.

Bytes and byte strings are hexadecimal in code type, other numbers decimal.
All multi-byte integers are little-endian and unsigned. "Low-bit-first":
the first bit read is the least significant bit of the first byte and the
least significant bit of its field. "High-bit-first": the first bit is the
most significant one of both.

**CRC-16**: reflected polynomial `A001`, initial value 0, no final
inversion. "123456789" gives `BB3D`. The same as in ARC and LHA.

## 2. Structure

An archive header, then for each member a **directory entry**, its data and
perhaps a comment. The entries form a chain by absolute file positions. The
last entry of the chain is a **trailer** without a member.

### 2.1 Archive header

| Offset | Size | Field |
|--:|--:|---|
| 0 | 20 | text, normally `ZOO 2.10 Archive.` + `1A 00 00`. **Any content is allowed** |
| 20 | 4 | tag `DC A7 C4 FD` |
| 24 | 4 | S: position of the first entry |
| 28 | 4 | two's complement of S (the sum of both is 0 modulo 2^32) |
| 32 | 1 | major version needed to change the archive |
| 33 | 1 | minor version |

Only if S is above 34 (version 2 header):

| Offset | Size | Field |
|--:|--:|---|
| 34 | 1 | header type, 1 |
| 35 | 4 | position of the archive comment |
| 39 | 2 | length of the archive comment; 0 = none |
| 41 | 1 | version flags: bit 7 = generations are kept; bits 0 to 3 = how many (default 3) |

S is 34 in archives of versions 1.x, 42 in version 2.x, and larger when the
archive comment lies between header and first entry (56 to 221 seen). Read
the additional fields only when S is at least 42 (DECISION 1). Use S,
never a fixed size.

Seen: texts `ZOO 1.20` to `ZOO 2.10`; 17 spaces; ` &&! ### *&&^&^*.`
(programs hiding their archives); versions 1.1, 1.4 and 2.0 at offset 32.
The text says nothing about the format of the entries.

### 2.2 Directory entry

| Offset | Size | Field |
|--:|--:|---|
| 0 | 4 | tag `DC A7 C4 FD` |
| 4 | 1 | entry type: 1 or 2 |
| 5 | 1 | method: 0 stored, 1 LZW, 2 LZH |
| 6 | 4 | position of the next entry; **0 = this is the trailer** |
| 10 | 4 | position of the packed data |
| 14 | 2 | date, MS-DOS format |
| 16 | 2 | time, MS-DOS format |
| 18 | 2 | CRC-16 of the unpacked data |
| 20 | 4 | unpacked size |
| 24 | 4 | packed size |
| 28 | 1 | major version needed to extract |
| 29 | 1 | minor version |
| 30 | 1 | deleted: 1, else 0 |
| 31 | 1 | file structure; meaningless, may hold garbage (34 and 99 seen) |
| 32 | 4 | position of the member comment; 0 = none |
| 36 | 2 | length of the member comment; 0 = none |
| 38 | 13 | short name, zero-terminated |

A **type 1** entry ends here: 51 bytes. A **type 2** entry goes on:

| Offset | Size | Field |
|--:|--:|---|
| 51 | 2 | V: length of the variable part |
| 53 | 1 | time zone, signed (section 4.2) |
| 54 | 2 | CRC-16 of the entry: over all 56 + V bytes, with these two bytes taken as 0 |
| 56 | V | variable part |

**Variable part.** Fields follow each other; each is present only if V
reaches to its end. Absent fields have the value in the last column.

| Order | Size | Field | If absent |
|--:|--:|---|---|
| 1 | 1 | N: length of the long name, including its zero byte; 0 = none | 0 |
| 2 | 1 | D: length of the directory name, including its zero byte; 0 = none | 0 |
| 3 | N | long name | none |
| 4 | D | directory name | none |
| 5 | 2 | system: 0 Unix, 1 MS-DOS, 2 portable; others: section 4.1 | 0 |
| 6 | 3 | attributes, 24 bits (section 4.3) | 0 |
| 7 | 1 | version flags (section 5) | 0 |
| 8 | 2 | version number | 0 |

V is 0 (some writers), 2 + N + D (versions 1.4 and 1.5), or 10 + N + D
(version 2.x). All 11,544 entries with a system field have system 0.

**Versions.** Type 1 entries come from versions 1.0 to 1.3, type 2 from 1.4
on. The needed version is 1.0 for methods 0 and 1 and 2.1 for method 2
(2.0 and 2.1 also seen with method 0). Do not refuse a member because of its
version number; the method decides.

**Entry CRC.** 13,293 of 13,433 type 2 entries match. Nearly all of
the rest come from one other writer (section 2.5), which stores 0 or a wrong
value; three are damaged. A mismatch is only a warning (DECISION 2).

### 2.3 The chain

Read entries from S on: check the tag, stop at the entry whose next position
is 0. The trailer has all other fields 0; it is 51 or 52 bytes for type 0 or
1, 56 bytes or more for type 2 (V = 18 with version 1.4 and 1.5 archives).
**Its type can be 0**, so test the next position before the type. It is not
a member and may be shorter than an entry when the file was cut: only its
first 10 bytes matter.

Positions always go up in archives seen, but the order is not promised:
accept any order, and visit no position twice (section 9). Two genuine
archives end with an entry that points to **itself**, has sizes 0 and is a
leftover; treat a repeated position as the end of the archive, not as an
error of its members, and drop that last entry if its packed and unpacked
sizes are 0 (DECISION 3).

If the entry at S or a next position has no tag, the archive is damaged from
there on. The members read so far are good.

### 2.4 Member data

The packed data is at the position given, for the packed size. Between the
end of the entry and the data stands the five-byte **leader** `40 29 23 28
00` ("@)#(" + 0). It exists for recovery programs only: do not require it,
and use the stated position. (Type 1 entries sometimes have one more byte
before it.)

### 2.5 Another writer

A German Atari program writes `.ozz` files with S = 56, entry CRCs of 0 or
wrong, needed version 2.0 with method 0, V = 0, member comments **between
the entry and the leader**, ending in a zero byte, and the self-pointing
last entry described above. Reading by positions handles all of it.

## 3. Methods

Every method ends with the data's own end; the packed size is the limit for
reading. The result must match the CRC (section 3.4 on the size).

### 3.1 Stored (0)

Copy. Packed and unpacked size are equal.

### 3.2 LZW (1)

Low-bit-first codes of 9 to 13 bits. Codes 0 to 255 are bytes, **256 empties
the table, 257 ends the data**, entries are numbered from **258** to 8,191.

State: next free number F = 258, width w = 9, previous string none.

For each code c, read with w bits:

1. c = 257: end.
2. c = 256: F = 258, w = 9, previous string none. The next code follows
   directly.
3. If there is no previous string, c must be below 256. Output that byte; it
   becomes the previous string. **No entry is made.**
4. Otherwise the string of c is: that of the byte or entry c if c is below
   F; the previous string plus its own first byte if c equals F and F is
   below 8,192; anything else is damage. If F is below 8,192, entry F =
   previous string + first byte of the string of c, and F grows by 1. **If F
   is now 2^w and w is below 13, w grows by 1.** Output the string; it
   becomes the previous string.

When F is 8,192 no entries are added and w stays 13. Encoders send 256
before using a full table; no real member was seen that reads a code other
than 256 or 257 in this state.

The stream always starts with code 256 (4,230 of 4,230 checked); do not
require it. Bits after the end code are ignored. If the data ends without
code 257, the member is damaged.

**Difference from Unix `compress`** (`docs/compress/format.md`): code 257 is
an end code and entries start at 258; there is **no padding** to groups of
eight codes, neither at a width change nor after 256; and there is
no header. The rule for the width is the same.

*Example.* 26 bytes "ABABABABA", twelve "-", `90`, "ABAB" (**S1**, CRC
`53DD`):

```
00 83 08 11 48 70 60 8b 83 08 13 1e 84 54 30 20
```

Codes 256, 65, 66, 258, 260, 259, 45, 263, 264, 265, 263, 144, 261, 257,
all of 9 bits. 260 arrives when F is 260: "AB" + "A". Empty input is `00 03
02`: 256, 257.

### 3.3 LZH (2)

The method of LHarc 2's "-lh5-": high-bit-first, window 8,192, blocks of a
16-bit symbol count and three tables. `docs/lha/methods.md` section 4
applies in full, with the parameters of "-lh5-" (main code 510 symbols, code
length code 19, distance code 14, count fields 9, 5 and 4 bits). Two
differences:

1. **A block count of 0 ends the data.** Nothing follows it. (For "-lh5-" it
   is an error.) All sound members end this way; 4,036 were
   checked for leftovers and have not one byte more. The end is not found from the unpacked size.
2. **Do not stop at the unpacked size** (section 3.4).

If the data ends without a block count of 0, the member is damaged, unless
all bytes have been produced and the CRC matches.

Initial window: `20`, as for "-lh5-" (DECISION 4). No sound member refers to
it.

*Example 1.* Eight "A" (CRC `AE13`): `00 02 20 04 30 50 B6 57 40 10 00 00`.

| Bits | Meaning |
|---|---|
| `0000000000000010` | two symbols in this block |
| `00100` | table T: 4 lengths |
| `000` `000` `001` | symbols 0, 1: unused; 2: length 1 |
| `00` | skip none after the third |
| `001` | symbol 3: length 1. T: 2 = `0`, 3 = `1` |
| `100000101` | table C: 261 lengths |
| `0` `000101101` | 45 + 20 = 65 unused |
| `1` | symbol 65: length 1 |
| `0` `010101110` | 174 + 20 = 194 unused |
| `1` | symbol 260: length 1 |
| `0000` `0000` | table P: the single symbol 0, no bits |
| `0` | 65 "A" |
| `1` | 260: length 7, distance 1 |
| `0000000000000000` | end |

*Example 2.* "the cat sat on the mat; the cat sat on the hat." (**T**, 47
bytes, CRC `4EEE`):

```
00 18 43 6e 69 43 70 33 da 6c b8 23 e3 19 0a 2a 50 3e 3b 81 58 60 10 29
37 47 0a 11 35 fe 29 bc 56 ec 33 76 2b 40 00 00
```

24 symbols: "the cat s", (length 3, distance 4), "on ", (4, 15), "mat;",
(5, 9), (15, 24), "hat.", end. Empty input is `00 00`.

### 3.4 Size

In 63 members (58 LZH, 5 LZW) of three archives made on VMS (`lgdata.zoo`,
`blk.zoo`, `portmantxt.zoo`) the unpacked size in the entry is
**larger** than what the data produces (956 against 904, for example), while
the CRC of the produced data matches: the field holds the size of the VMS
file with its record overhead. So:

- the decoder runs to the end of the data (code 257, block count 0);
- a CRC match with **fewer** bytes than stated is a success, with a note;
  the size to report is the produced one (DECISION 5);
- more bytes than stated is damage: stop.

Never fill the difference with zeros. Listing without decoding can only show
the stated size.

### 3.5 Other methods

Any other number is unsupported; report the member and go on.

## 4. Names, times and attributes

### 4.1 Name and directory

- Name: the long name if N is above 0 and system is 0, 1 or 2; otherwise the
  short name.
- Path: directory name + `/` + name, if the directory name is not empty. For
  another system value, whose directory syntax is unknown, use the
  directory too but do not interpret it.
- Cut both names at the first zero byte. All real ones end with exactly one.

The short name is an 8.3 form of the long name with the extension's dot
moved (`ChangeLo.g` for `ChangeLog`), so never prefer it. Long names appear
only when the short name does not say it all (1,446 of 13,430 entries).

The separator is `/`. A directory can be `.`, start with `/` (222 entries),
end with `/` (36) or contain `..` (1): the usual path cleaning applies. The
archive has no entries for directories themselves, no links and no empty
folders.

Character set: not stated. Amiga archives use ISO 8859-1 (`Skr` `E4` `bel`).
DECISION 6: if the bytes are valid UTF-8 take them as such; otherwise decode
long and directory names as ISO 8859-1 and short names of entries without
any long name as code page 437.

### 4.2 Date and time

Local time of the writer. Date: bits 0 to 4 day, 5 to 8 month, 9 to 15
year − 1980. Time: bits 0 to 4 seconds / 2, 5 to 10 minutes, 11 to 15 hours.
Invalid values mean "none".

Time zone (type 2): signed number of **quarter hours west of UTC**; 127 =
unknown. UTC = local time + zone × 15 minutes. 20 is US Eastern standard
time, 16 the same in summer, 32 US Pacific, −4 (`FC`) Central Europe, −40
(`D8`) Eastern Australia: all of these occur. Some writers seem to use the opposite
sign, see section "Clean-room feedback".
Type 1 has no zone. One value of 1 was seen, and two of −13 and 13, so do not
trust it blindly; ignore zones beyond ±56 (14 hours).

### 4.3 Attributes

If bits 22 and 23 of the 24-bit value are `01` (bit 22 set, bit 23 clear),
bits 0 to 8 are the Unix permission bits `rwxrwxrwx`; bits 9 to 21 are to be
ignored (some Amiga archives set bits 20 and 21). Example: `A4 01 40` =
0644. This form is in 7,195 entries; the other 4,352 are 0, "no attributes".
Other forms are undefined; ignore them.

### 4.4 Comments

Archive comment and member comments are plain text at the given position and
length, anywhere in the file: in the header area, after a member's data
(before the next entry), after the last member, or before a member's data.
Lines end with LF or CR LF; drop a final zero byte. The position is only
valid when the length is above 0.

## 5. Deleted entries and generations

**Deleted.** ZOO only marks a member as deleted; it stays in the chain with
all its data until the archive is packed. 26 such entries were found, all
sound. DECISION 7: they are not listed by default. A reader may offer them
as recoverable; it must not mix them up with the live member of the same
name (which is typically the next one).

**Generations.** Archives of version 2 can keep several versions of a
member. Version flags of an entry (variable part, field 7):

| Bit | Meaning |
|---|---|
| 7 | the version number is valid |
| 6 | this is the latest version of the member |
| 0 to 3 | number of generations to keep for this member; 0 = default of the archive |

The version number (field 8) counts from 1 up. Zoo shows it as `name;3` and
normally extracts only entries that are not versioned or are the latest.

DECISION 8: an entry with bit 7 clear, or with bit 6 set, has its plain
name; any older version gets `;` and its number appended. If the latest is
missing the older ones still show their numbers. If two live entries have
the same path without versions, keep both; the reader's rule for equal
names applies.

VERIFIED on four archives (`gnused.zoo`, `chasseur.zoo`, `gnum4.zoo`,
`crypdisk.zoo`: 164 entries with flags `C0`, numbers 1 to 6; archive flags
`83`). Several live versions of the same member were not found by either
search, so flags `80` are SOURCE-ONLY.

## 6. Self-extracting archives and other uses

VERIFIED on four files (`ZOO210.exe`, `QANA102.EXE`, `PDZIP20.EXE`,
`ZOOX2EXE.EXE`; 13 members): an MZ program of 2,492 bytes, then the archive,
starting exactly at the end of the MZ image (16-bit number of blocks at 4,
times 512, less 512, plus the 16-bit number of bytes in the last block at 2).
**All positions count from the start of the
archive**, not of the file.

DECISION 9, for programs of other sizes: for the tag at t, the
header starts at t − 20. If t − 20 + S holds the tag of an entry, add t − 20
to all positions; otherwise, if S itself does, use the positions as they
are; otherwise it is not an archive.

ZOO's filter mode writes a single LZW or LZH stream that starts with `5A 32`
("Z2"). It is not an archive and is not described here. SOURCE-ONLY.

ZOO has no encryption and no volumes.

## 7. Detection

The tag `DC A7 C4 FD` at offset 20, **and** the values at 24 and 28 adding up
to 0 modulo 2^32, **and** S between 34 and the file size. That is 64 bits of
evidence; the tag is enough to tell the format, the rest shows damage. All
1,603 specimens satisfy it. Do not test the text: 17 archives have none.
With a wrong complement but the tag of an entry at S, accept with a warning.

The same tag starts every entry, so it appears often inside a file; only
offset 20 identifies an archive.

## 8. Evidence

About 1,600 archives (discmaster.textfiles.com):

| Item | Count | Example |
|---|--:|---|
| Stored | 1,005 members | |
| LZW | 6,271 | 333 of 4,230 checked fill the table at least once |
| LZH | 6,166, of which 58 with a wrong size field | `gzip107st.zoo`; `lgdata.zoo` (VMS) |
| Type 1 entries | 37, in 7 archives | `testlib.zoo` (1.20), `lar.zoo` (1.30) |
| Type 2 entries | 13,433 | |
| Header of 34 / 42 / more bytes | 181 / 1,373 / about 50 | |
| Archive comments | 155 | `src6.zoo` |
| Member comments | 144, 137 of them in `.ozz` files | `uguide.zoo` |
| Deleted entries | 26 | `mstuffpr.zoo` |
| Long name, directory, or both | 945, 3,253, 501 | `bison1-14.zoo` |
| Generations | 164 entries | `gnused.zoo` |
| Self-extracting | 4 files | `ZOO210.exe` |

Failures: 27 members in 20 archives, all of them files with other damage
(chain broken, data shifted, cut off).

## 9. Safety requirements

1. All positions are absolute and unverified: compute in 64 bits, check each
   range against the file before use. V must fit in the file.
2. **Loops**: the chain can point backwards. Keep the set of positions
   visited, and limit the number of entries. A file of n bytes cannot hold
   more than n / 51 entries that do not overlap; more is hostile.
3. Entries may share data, comments may overlap anything: count the total of
   packed bytes read, or limit the total output as for other formats.
4. Do not allocate from the unpacked size; grow the output, stop at the
   stated size or the reader's limit.
5. LZW: entries refer only to earlier ones, so a string is at most 7,935
   bytes; a member can expand by about 4,000 to 1.
6. LZH: the rules of `docs/lha/methods.md` section 8. Every block consumes at
   least 16 bits; a block whose codes all have length 0 produces up to 65,535
   symbols of up to 256 bytes from a few bytes: check the output limit inside
   the block.
7. Names: remove zero bytes and what follows, control characters, `..`,
   absolute paths.
8. Limit comments to their 65,535 bytes, and the total text kept.

## 10. Test archives

Made with a separate small encoder; all dates 1993-01-01 12:00:00; all
accepted by `lsar` 1.10.7.

| File | Content |
|---|---|
| `type1.zoo` (260 bytes) | header of 34 bytes; type 1 entries `STORED.TXT` (T, stored) and `LZW.BIN` (S1, LZW); trailer of 51 bytes |
| `type2.zoo` (618) | header of 42 bytes, flags `83`, archive comment "archive comment" + LF at 42; `STORED.TXT` (T, stored, zone 20); `a_long_n.txt` = `sub/dir/a_long_name.text` (T, LZH, zone −4, mode 0644, comment "member comment" + LF); `GONE.BIN` (S1, LZW, deleted); `gen.txt` version 1 ("one") and version 2, latest ("two") |
| `large.zoo` (99,137) | `BIG.BIN`: 129,000 bytes, CRC `280E`, LZW with seven codes 256; `TEXT.TXT`: 50,000 bytes, CRC `A763`, LZH in blocks of 4,000 symbols |

SHA-256 (first 16 digits): type1.zoo 18b2755147c8b1f9, type2.zoo
8716a665d87620ed, large.zoo c941ffb3f9e8322a.

`type1.zoo` in full (entries at 34 and 137, LZW data at 193, trailer at 209):

```
5a4f4f20312e323020417263686976652e1a0000dca7c4fd22000000deffffff
0101dca7c4fd0100890000005a000000211a0060ee4e2f0000002f0000000100
000000000000000053544f5245442e5458540000004029232800746865206361
7420736174206f6e20746865206d61743b207468652063617420736174206f6e
20746865206861742edca7c4fd0101d1000000c1000000211a0060dd531a0000
0010000000010000000000000000004c5a572e42494e00000000000040292328
00008308114870608b8308131e84543020dca7c4fd0100000000000000000000
0000000000000000000000000001000000000000000000000000000000000000
00000000
```

## 11. Decisions

1. Additional header fields are read from S ≥ 42 on. One source uses "S is
   not 34". Values between never occur.
2. A wrong entry CRC is a warning.
3. A chain that returns to a visited position has ended; a last entry with
   both sizes 0 that points to itself is dropped.
4. The LZH window starts as `20`.
5. A CRC match with fewer bytes than stated is accepted.
6. Character sets as in section 4.1.
7. Deleted entries are hidden by default.
8. Naming of generations as in section 5.
9. Positions in an embedded archive: search the tag within 512 bytes of the
   image end and apply the rule of section 6.

## 12. Observed implementation gaps

XADMaster / `lsar` 1.10.7:

- Takes the version **flag** byte for the generation number and appends it:
  `ChangeLog;192`. (`type2.zoo` shows `gen.txt;128` and `gen.txt;192`.)
- Lists deleted members as ordinary ones, under the same name as the live
  one.
- Applies the time zone with the opposite sign.
- Reports the VMS members of section 3.4 as failed, because it reads to the
  stated size.

The original program aborts on some values it does not expect (entry type
above 2, large V).

## Clean-room feedback

Notes of the implementation team, from running the reader over about 1,600 real
archives.

- 5: only the current generation is listed. A superseded one is treated like a deleted
  entry; if there is no current one of the same path, the older ones appear with `;` and
  their number.
- 3.4: shorter data with a matching CRC is accepted without a message.
- 2.2: a wrong entry CRC is not reported, since the writer of section 2.5 does not fill it
  in and the data has its own.
- 9: besides the output, the packed bytes read must be limited, as an LZW stream can consist
  of codes 256 and yield nothing. Four times the file size is ample.
- 4.2: the zone is unreliable. Of 1,428 distinct archives, 581 state one other than 0 in some entry.
  Many values fit the documented direction (16 in 161 archives, 20 in 114, 28 in 104,
  −4 in 24), but others make sense only with the opposite sign: 4 (UTC−1) is in 99
  archives with 1,097 entries, −20 (UTC+5) in 19 and −28 (UTC+7) in 22. `bookpage.zoo`, by
  an author in Berkeley, has −28, and `memspeed.zoo`, by one in Giessen, has −20. No other
  field tells such writers apart, so the reader keeps to the documented direction.

Notes from writing archives, checked against the same archives:

- 2.3: in every intact archive the chain rises, and data and comment of an entry lie between
  its header and the next entry, or the comment behind the last one. The editor relies on
  that, moves an entry as a whole and refuses other layouts.
- 2.3: the last entry can point to itself, and its other offsets can be those of its
  own end. They move with it.
- 2.2: a type 1 entry has one byte more between its fields and the leader than its header states. It
  is kept, and not written for new entries.
- 3.3: LZH data ends with an empty block, a count of 0.
- 2.2: a header CRC that is wrong (section 2.5) is left wrong when offsets change, so that
  an edit does not vouch for a header it did not make.

## 13. Provenance

Facts only; no text or code was taken over.

| Source | Licence |
|---|---|
| zoo 2.10 source (Rahul Dhesi and others) | most files dedicated to the public domain; the rest under the author's own terms that allow free copying |
| unzoo (Martin Schönert) | public domain |
| XADMaster, ZOO parser | LGPL 2.1 |
| Deark, ZOO module | MIT |

The size rule for VMS members, the self-pointing last entry, the placement
of comments, the zone statistics and the `.ozz` variant come from the
specimens.
