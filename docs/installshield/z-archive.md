# InstallShield 1 to 3 compressed library (`.Z`, `.1`, `.2`)

How to read the archives made by Stirling Technologies' ICOMP compressor
and used by InstallShield 2 and 3 (1993 to about 2005), including sets
split over several files, and the small related formats of the same
products. Member data is PKWARE DCL implode, specified in
[`dcl-implode.md`](dcl-implode.md). The later `ISc(` cabinets are in
[`cabinet.md`](cabinet.md), self-extracting programs in
[`setup-exe.md`](setup-exe.md).

## 1. Provenance and evidence

Clean-room prose specification: the authors could read reference
decoders, the implementer reads only these documents. No code and no
pseudo-code.

| Label | Meaning |
|---|---|
| **Observed** | True in the specimens; the count is given or is the survey of section 1.1 |
| **Reference** | Behaviour or field name taken from a reference decoder |
| **Public** | Stated in public descriptions or tool documentation |
| **DECISION** | A choice made by this specification |

### 1.1 Survey

1806 distinct `.Z`-type files from public CD-ROM images, created 1993 to
2005, were parsed completely (27,797 member records). In 1806 of 1806 all
structural rules labelled Observed below hold. All 6424 members that were
whole in their file were decompressed to exactly their declared size.
About 390 of the files are pieces of split sets; four split sets were
studied complete (2, 2, 3 and 7 volumes).

### 1.2 Sources

unshieldv3 (W. Frank), isextract (OmniBlade), isdecomp (putara), idecomp
(Python, with `pwexplode`), stix 1.03 (V. Kannegieser), Deark 1.7.3
(modules `is_z`, `is_instarch`, `tscomp`, `is_ibt`), and specimens from
discmaster.textfiles.com. "Reference" without a name means that at least
one of these does it.

## 2. Conventions and detection

All integers are little-endian. All offsets in headers and records count
from the start of the file (volume) they refer to.

**Signature:** the four bytes `13 5D 65 8C`, followed by header length
`3A`. Real files continue `01 02 00`; these eight bytes were identical in
all 1806 files, so no format variant is known. (Observed.)

| Situation | Rule (DECISION) |
|---|---|
| Bytes 0-4 are `13 5D 65 8C 3A` and the file has at least 255 bytes | Recognised |
| Bytes 5-7 are not `01 02 00` | Accept, if section 3.4 passes |
| Header length is not `3A` | Reject as unsupported |

The file name says little: `.Z` is usual, but the archives also appear as
`_SETUP.LIB`, `*.LIB`, `_SETUP.1`, `*.IN_`, `*.PAK`, `*.CCL`, `*.HP_` and
many others. (Observed.)

**Not Unix compress.** Files made by the Unix program `compress` also end
in `.Z`, but begin `1F 9D`, hold one unnamed member and use LZW. The two
share nothing. Decide by signature, never by extension.

**Not TSComp.** The bytes `65 5D 13 8C` belong to an older sibling format
(section 7).

## 3. Main header

The header area is 255 bytes. Bytes 63 to 254 are zero, and member data
starts at offset 255. (Observed, all files. DECISION: do not require the
zeros.)

| Offset | Size | Field | Notes |
|--:|--:|---|---|
| 0 | 4 | Signature | `13 5D 65 8C` |
| 4 | 1 | Length of the fields that follow | 58 (`3A`); the fields end at 63 |
| 5 | 2 | Version bytes | 1, 2 |
| 7 | 2 | Zero | |
| 9 | 1 | Password flag | 0 in all files. Non-zero: section 3.3 |
| 10 | 2 | Flags | 0001 = split set; 0002 = "split contiguously" (Reference; never observed) |
| 12 | 2 | Number of files | of the whole set |
| 14 | 2 | DOS date of creation | section 5.2 |
| 16 | 2 | DOS time of creation | |
| 18 | 4 | Total size | section 3.1 |
| 22 | 4 | Sum of original sizes | **unreliable**: wrong in 5 to 10 % of files. Ignore it |
| 26 | 4 | "Space taken" bookkeeping | section 3.2. Ignore it |
| 30 | 1 | Number of volumes | only in volume 1; 0 in later volumes and in unsplit files |
| 31 | 1 | This volume's number | 1, 2, ...; 0 in unsplit files |
| 32 | 1 | Check byte | if flag 0001 is set: total size modulo 253; otherwise 0 |
| 33 | 4 | Start of the member that continues in the next volume | section 3.2 |
| 37 | 4 | End of the data continued from the previous volume | section 3.2 |
| 41 | 4 | Offset of the directory table | also the end of the member data |
| 45 | 4 | Size of the directory table | |
| 49 | 2 | Number of directories | |
| 51 | 4 | Offset of the file table | = directory table offset + size |
| 55 | 4 | Size of the file table | the table ends at the end of the file |
| 59 | 4 | Unknown | "password" in one reference. 0, or, in some split sets from 1994 to 1996, the length of the volume file. Ignore it |

(Observed unless marked.)

### 3.1 Total size

- Unsplit file: the length of the file. (Observed.)
- Split set: the sum of the lengths of all volumes, minus, for each
  volume after the first, its 255-byte header and its two tables. In
  other words, one header, all member data, one copy of the tables.
  (Observed in all complete sets.) Every volume stores the same value.

Example, `WB16`: volumes of 4416 and 11450 bytes, tables of 11 + 54
bytes: 4416 + 11450 - 255 - 65 = 15546. Check byte: 15546 modulo 253 =
113.

### 3.2 Volume bookkeeping fields

These fields are redundant with the file records. A reader does not need
them. (DECISION: do not reject a file because of them.) The values seen
in the complete 7-volume and 2-volume sets:

| Volume contains | Start of continuing member (33) | End of continued data (37) | Taken (26) |
|---|--:|--:|--:|
| Volume 1, last member continues | its offset | 0 | 255 |
| Volume 1, only one member, which continues | 255 | directory table offset | 255 |
| Volume 1, nothing continues, volume full | 255 | 0 | 255 |
| Later volume whose member starts at 255 and fills it | 0 | directory table offset | 255 |
| Middle volume entirely inside one member | 0 | directory table offset | 0 |
| Middle volume: a member ends, another one starts and continues | its offset | end of the first | 255 + tables + leading fragment |
| Last volume | 0 | end of the continued data | 255 + tables + leading fragment |
| Unsplit file, or a set of one volume | 255 | 0 | 255 |

### 3.3 Password

Offset 9 is a password flag according to idecomp. ICOMP 3.00.062 with
option `-p` sets it to 1 (Observed). No reference decoder can read such an
archive and the cipher is unknown. DECISION: list the members, and report "encrypted, not
supported" when their data is requested.

### 3.4 Checks before use

All of the following held in every surveyed file. DECISION: failing any
of them rejects the archive.

1. The directory table lies between offset 255 and the end of the file.
2. The file table starts at the end of the directory table or later, and
   ends inside the file.
3. The directory table size is at least 11 times the number of
   directories; the file table size is at least 43 times the number of
   files.

## 4. Directory table

One record per directory, packed without alignment:

| Offset | Size | Field |
|--:|--:|---|
| 0 | 2 | Number of files in the directory |
| 2 | 2 | Record size: name length + 11 |
| 4 | 2 | Name length N |
| 6 | N | Name, without final separator |
| 6+N | 1 | Zero byte |
| 7+N | 4 | Zero |

(Observed.) The separator is `\` and names can be nested
(`dbms\rthm`). The root directory has an empty name; it is present only
if it has files. Records are numbered from 0. There is no parent link.

Advance by the record size. (DECISION: a size below N + 7 or past the end
of the table is an error.)

The file counts add up to the number of files. (Observed.) DECISION: do
not use them to assign files; use the directory number in each file
record. In three surveyed archives the files are not in directory order,
and a reader that counts would put files in the wrong directory (stix
does this).

## 5. File table

One record per file:

| Offset | Size | Field | Notes |
|--:|--:|---|---|
| 0 | 1 | Last volume | 0 in unsplit files |
| 1 | 2 | Directory number | |
| 3 | 4 | Original size | |
| 7 | 4 | Compressed size | of the whole member, over all volumes |
| 11 | 4 | Data offset | in the volume where the member starts |
| 15 | 2 | DOS date | |
| 17 | 2 | DOS time | |
| 19 | 4 | Attributes | section 5.3 |
| 23 | 2 | Record size | name length + 43 |
| 25 | 2 | Flags | section 5.1 |
| 27 | 1 | Unknown | 0, 1 or 2; the same in a whole archive; ignore it |
| 28 | 1 | First volume | 0 in unsplit files, and see section 6.2 |
| 29 | 1 | Name length N | |
| 30 | N | Name | |
| 30+N | 1 | Zero byte | |
| 31+N | 4 | File version, high part | from a Windows version resource; two 16-bit halves (major in the upper) |
| 35+N | 4 | File version, low part | |
| 39+N | 4 | Zero | |

(Observed; the names of the version fields are from idecomp.) Advance by
the record size. DECISION: a size below N + 31 or past the end of the
table is an error; missing version fields count as zero.

In an unsplit file the data areas follow each other from 255 to the
directory table without gaps. (Observed.) DECISION: do not require it,
but require each member's data to lie between 255 and the directory table
offset.

### 5.1 Flags

| Bit | Meaning | Records in the survey |
|---|---|--:|
| 0010 | **Stored**: data is a plain copy, compressed size = original size | 24 |
| 0020 | Deleted; used inside ICOMP (Reference) | 0 |
| 0040 | Version fields are meaningful. Not always set when they are | 4665 |
| 0100 | Member continues over several volumes | 652 |

A record without 0010 is a DCL stream. DECISION: skip records with 0020;
ignore other unknown bits.

A stored member can also be recognised when compressed size and original
size agree and the first two bytes are not a valid DCL header, but this
is never needed: the flag was correct in all files.

### 5.2 Date and time

The DOS format, local time without zone: date = bits 0-4 day, 5-8 month,
9-15 years since 1980; time = bits 0-4 seconds divided by two, 5-10
minutes, 11-15 hours. Note that the date comes **first**. (Observed.)
Invalid values (month 0, day 0) mean "no date". (DECISION.)

### 5.3 Attributes

The Windows file attributes: 0001 read-only, 0002 hidden, 0004 system,
0010 directory, 0020 archive, 0080 normal, 0800 compressed on NTFS.
Values in the survey: 0020 (79 %), 0820, 0000, 0080, 0021, 0800, 0001,
0022, 0821, 0801, 0002. (Observed.) DECISION: keep the low byte and
ignore the rest.

unshieldv3 reads the byte at offset 25 as the attributes; that is the
flags field.

### 5.4 Names

No character set is recorded. Names are in the ANSI code page of the
computer that made the archive: Windows-1252 in most (`Marmor grün.BMP`
with byte FC), code page 932 in Japanese ones. One archive has a DOS name
(`LÉEME.TXT` with É = 90, code page 850 or 437). (Observed.) DECISION:
decode as the caller chooses, default Windows-1252, and keep the raw
bytes available.

Two files may have the same name in different directories. The full path
is the directory name, `\` and the file name; empty directory name means
no prefix.

## 6. Split sets

### 6.1 File names

The volumes have one base name and the extensions `.1`, `.2`, ..., `.9`,
`.10`, `.11`. (Observed; sets of up to 23 volumes.) Volume 1 is the entry point. The
volume number is also in the header at offset 31. (stix also continues
`.A` with `.B`; not observed.)

A file `NAME.1` need not be split: many are ordinary unsplit archives,
and `DATA.1` and `DATA.2` may be two independent ones. Conversely an
archive with flag 0001 can consist of one volume (number of volumes 1).
Test the flag, not the name. (Observed.)

### 6.2 Tables in each volume

Each volume repeats the complete directory table and file table, but the
copies are **not equal**. A volume is written with what the compressor
knew at that moment. (Observed in the sets of 3 and 7 volumes.) In a
later volume a file that has not been placed yet has:

- first volume and last volume = 0;
- a data offset that counts through the whole archive as if it were not
  split, and therefore points nowhere;
- flag 0100 not set.

A member that continues beyond the current volume has a last volume that
is only "the next one". Volume 1 is written again at the end, so only it
has complete information (it alone also has flag 0040).

DECISION: use the tables of **volume 1 only**. Without volume 1, use the
tables of the present volume with the highest number, and treat records
whose first volume is 0 as unavailable.

### 6.3 Where the data is

For a member with first volume F, last volume L, offset O and compressed
size C:

- in volume F the data begins at O and runs to the directory table offset
  of that volume, or for C bytes if that is shorter;
- in each following volume it continues at 255 and again runs to that
  volume's directory table offset, or to the end of C;
- it is finished when C bytes have been collected, which happens in
  volume L.

The fragments are simply joined; a DCL stream can break anywhere, even
inside a code. (Observed.) The directory table offset must be read from
each volume's own header, because volumes differ in size.

A member can start exactly at 255 of a volume, and one member can fill
several middle volumes completely. (Observed.)

DECISION: the member is an error if a needed volume is missing, if a
volume's header disagrees with volume 1 in total size or number of files,
if its volume number is wrong, or if C is not reached at the end of
volume L. Members that do not touch the missing volume remain readable.

### 6.4 Worked example

`multi/2000-pkcs11-ten-volumes` in the corpus. Every volume except the
last holds 1400 data bytes, so its directory table is at 255 + 1400 =
1655. Records in volume 1:

| Member | Volumes | Offset | Compressed | Pieces |
|---|--|--:|--:|---|
| `RSATools.jib33` | 1-1 | 255 | 760 | 760 |
| `LICENSE.txt` | 1-4 | 1015 | 3876 | 640 + 1400 + 1400 + 436 |
| `RSATools.jib36` | 4-4 | 691 | 760 | 760 |
| `vsauthd.vxd` | 4-7 | 1451 | 3392 | 204 + 1400 + 1400 + 388 |
| `RSATools.jib41` | 7-7 | 643 | 760 | 760 |
| `DS1410d.SYS` | 7-10 | 1403 | 3534 | 252 + 1400 + 1400 + 482 |

All data is 13,082 bytes; the tables are 51 + 333 bytes; total size 255 +
13,082 + 384 = 13,721 (`99 35`), check byte 13,721 modulo 253 = 59
(`3B`). The first 63 bytes of volume 4:

```text
13 5D 65 8C 3A 01 02 00 00 00 01 00 06 00 46 27
CA 68 99 35 00 00 7C 6E 00 00 33 04 00 00 00 04
3B AB 05 00 00 B3 02 00 00 77 06 00 00 33 00 00
00 03 00 AA 06 00 00 4D 01 00 00 00 00 00 00
```

Split flag 1; 6 files; volume number 4; the member at 1451 (`AB 05`)
continues in the next volume; continued data ended at 691 (`B3 02`).

## 7. TSComp ("The Stirling Compressor")

The predecessor, used from 1991 to about 1997, often as `*.LIB`, `*.$`,
`*.??$` or `*.??_`. (Observed: 150 files, 837 members.)

| Offset | Size | Field | Notes |
|--:|--:|---|---|
| 0 | 4 | Signature `65 5D 13 8C` | note the different byte order |
| 4 | 4 | `08 01 03 00` | constant |
| 8 | 1 | Style | 1 = one file, 2 = made with a wildcard; 0 = an older version (Reference; never observed) |
| 9 | 4 | Zero | |
| 13 | | First member record | |

Each member:

| Offset | Size | Field |
|--:|--:|---|
| 0 | 1 | `12` |
| 1 | 4 | Compressed size |
| 5 | 4 | File offset of the next record; 0 = last member |
| 9 | 2 | DOS date |
| 11 | 2 | DOS time |
| 13 | 2 | Zero |
| 15 | 1 | Name length N |
| 16 | N | Name (8.3, no directory) |
| 16+N | 1 | Zero byte |
| 17+N | | Data: a DCL stream |

(Observed.) The next offset always equals the end of this member's data.
There is **no original size**; it is known only after decompression.
DECISION: styles other than 1 and 2 are unsupported. The next offset must
be larger than the end of the current record's header and at least the
end of its data, or the archive is damaged; this also prevents loops.

Worked example, `tscomp/1995-support-lib/SUPPORT.LIB` (1612 bytes):

```text
65 5D 13 8C 08 01 03 00 02 00 00 00 00
12 49 01 00 00 73 01 00 00 6D 1E 8A 81 00 00 0C
46 41 56 4F 52 49 54 45 2E 44 41 54 00  00 06 04 2C ...
```

First record at 13: compressed size 0149 = 329, next record at 0173 =
371, date 1E6D = 1995-03-13, time 818A = 16:12:20, name `FAVORITE.DAT`.
The data is at 13 + 17 + 12 = 42, and 42 + 329 = 371.

## 8. `_INST16.EX_` and `_INST32I.EX_`

Despite the extension this is neither a Microsoft-compressed file nor a
program, but a small archive with the setup engine itself (InstallShield
3, 1995 to 1997). (Observed: 8 files.)

| Offset | Size | Field |
|--:|--:|---|
| 0 | 4 | Signature `2A AB 79 D8` |
| 4 | 4 | `00 01 00 00` |
| 8 | 70 | Text `Copyright (c) 1990-1995 Stirling Technologies, Inc. All Rights Reserve`, not terminated |
| 78 | 2 | Number of members |
| 80 | 2 | Zero |
| 82 | | Member records |

Member record:

| Offset | Size | Field |
|--:|--:|---|
| 0 | 4 | Data offset from the start of the file |
| 4 | 4 | Compressed size |
| 8 | 4 | Original size |
| 12 | 8 | Zero |
| 20 | 2 | Length N of name 1 |
| 22 | N | Name 1, the original name (`boot32.exe`) |
| 22+N | 2 | Length M of name 2 |
| 24+N | M | Name 2, the temporary name given on the user's disk (`_ink0433._mp`) |

The data starts directly after the last record, in order, as DCL streams.
(Observed.) DECISION: use name 1; recognise the format by the first 6
bytes and a member count from 1 to 64; bounds-check each record and data
range. Dates are not stored.

Worked example, `instarch/1995-16bit/_INST16.EX_`: count 1; record at 82:
offset 0080 = 128, compressed 19D7 = 6615, original 3800 = 14336, names
of 10 and 12 bytes; the record ends at 82 + 24 + 22 = 128 and the file at
128 + 6615 = 6743.

## 9. Other files on InstallShield 3 to 6 disks

| File | What it is | Evidence |
|---|---|---|
| `_SETUP.LIB` | An ordinary `.Z` archive with the setup author's support files; on some early disks TSComp | Observed |
| `_SETUP.1`, `_SETUP.2` | Volumes of the main `.Z` archive (section 6) | Observed |
| `_SETUP.DLL`, `_ISDEL.EXE`, `SETUP.EXE`, `UNINST.EXE` | Plain Windows programs, not packed (`MZ`) | Observed |
| `SETUP.INS` | The compiled setup script (begins `B8 C9 0C 00`), not an archive | Observed |
| `SETUP.PKG` | A list of the archives with their file names and sizes (begins `4A A3`), no data | Observed |
| `DISK1.ID`, `SETUP.INI`, `SETUP.ISS` | Small text files | Observed |
| `SETUP.IBT`, `SETUP.BOOT` (version 6 and later) | See below | Observed; Deark |
| `DATA1.CAB`, `_SYS1.CAB`, `_USER1.CAB`, `DATA1.HDR` | InstallShield 5 and later: [`cabinet.md`](cabinet.md) | |
| `*.ex_`, `*.dl_` with `SZDD` or `KWAJ` | Microsoft COMPRESS, not an InstallShield format | Public |

**`SETUP.IBT` / `SETUP.BOOT`**: members one after another from offset 0,
each with four zero-terminated texts (packed name, original name,
version, packed length in decimal digits) followed by that many bytes in
the Microsoft `SZDD` format. The first texts are `setup.dl_` and
`setup.dll`. The layout is the same as the plain table in
[`setup-exe.md`](setup-exe.md) section 6, with other text meanings. It is
out of scope here. (DECISION.)

## 10. Safety requirements

1. **Counts:** at most 65,535 files and directories are possible. Reserve
   memory by what the table size can hold (section 3.4), not by the
   counts.
2. **Offsets** are attacker-controlled 32-bit values. Do sums in 64 bits
   and check them against the real file length before reading.
3. **Directory number** must be below the number of directories; else the
   record is an error.
4. **Overlapping members** are possible in crafted files. They are
   harmless for reading, but limit the total output (rule 6).
5. **Paths:** replace `\` by the separator of the reader's model. Reject
   or neutralise empty components, `.`, `..`, drive letters (a colon),
   leading separators and embedded zero bytes. Names are limited to 255
   bytes, directory names to 65,535; DECISION: refuse directory names
   over 1024 bytes.
6. **Sizes:** the output of a member must equal its original size exactly
   (`dcl-implode.md` section 4). Refuse a stored member whose two sizes
   differ. Apply the caller's limits per member and per archive.
7. **Volumes:** at most 255. Build the volume names from the name of
   volume 1 in the same directory only; never from data in the archive.
   Open each volume at most once.
8. There is **no checksum** in any of these formats. The only integrity
   evidence is the DCL end code and the exact size.

## 11. Worked example: a very small real archive

`single/1993-install/INSTALL.Z`, 328 bytes. Header:

```text
0000: 13 5D 65 8C 3A 01 02 00 00 00 00 00 01 00 96 1B
0010: 8D 81 48 01 00 00 07 00 00 00 FF 00 00 00 00 00
0020: 00 FF 00 00 00 00 00 00 00 0B 01 00 00 0B 00 00
0030: 00 01 00 16 01 00 00 32 00 00 00 00 00 00 00
```

Not split; 1 file; created 1B96 = 1993-12-22, 818D = 16:12:26; total 0148
= 328, equal to the file length; original sizes 7; directory table at
010B = 267, size 11, 1 directory; file table at 0116 = 278, size 50,
ending at 328.

```text
00FF: 00 06 88 24 99 B2 C4 85 9D 98 80 7F
010B: 01 00 0B 00 00 00 00 00 00 00 00
0116: 00 00 00 07 00 00 00 0C 00 00 00 FF 00 00 00
0125: 94 1B 8F 8A 20 00 00 00 32 00 00 00 02 00 07
0134: 44 49 53 4B 2E 56 31 00 00 00 00 00 00 00 00 00
0144: 00 00 00 00
```

- Data, 12 bytes: a DCL stream, plain literals, 4K dictionary.
- Directory 0: 1 file, record size 11, name length 0: the root.
- File: directory 0, original size 7, compressed size 12, offset 255,
  date 1B94 = 1993-12-20, time 8A8F = 17:20:30, attributes 20, record
  size 50 = 7 + 43, flags 0, unknown byte 2, name `DISK.V1`, no version.
- Output: 7 bytes, CRC-32 2CB10A37.

## 12. Corpus

`installshield/z/` in the sample repository, with `MANIFEST.tsv` (sizes
and CRC-32 of every member) and `SOURCES-NOTE.md`. It covers stored
members, all three dictionary sizes, empty files, hidden and read-only
files, nested directories, equal names in two directories, non-ASCII
names, a one-volume split set, two genuine two-volume sets, a ten-volume
set, TSComp and `_INST*.EX_`. In the ten-volume set the later volumes
carry exact copies of the volume 1 table, unlike genuine ones (section
6.2).

The original ICOMP 2.10.817, 3.00.055 and 3.00.062 were also run. Their
options `-sh`, `-sm`, `-sl` and `-sn` write 4K, 2K and 1K dictionaries and
stored data, all of which the reader returns unchanged. No option writes
coded literals, and none of about 25,750 `.Z` files in a disc collection
starts with a coded stream.

## 13. Observed implementation gaps

- Deark, unshieldv3 and stix (partly) do not join split members.
- isdecomp failed on stored members in our tests; three other decoders
  agreed on them.
- stix assigns files to directories by counting (section 4).
- unshieldv3 takes the flags for the attributes (section 5.3).

## 14. Open questions

The password cipher; the byte at record offset 27; flags 0002 (header)
and 0020 (record) in real files; the header field at offset 59.

## 15. Clean-room feedback

Notes of the implementer, who worked from this document and the specimens
only. All 86 members of the 28 corpus archives decode as listed in the
manifest, and split sets open through every one of their volumes.

- **Names (5.4).** Windows-1252 assigns nothing to 81, 8D, 8F, 90 and 9D.
  A name with one of these bytes is read in code page 437, which gives
  `LÉEME.TXT` as in the manifest. Japanese names stay unreadable either way.
- **Recognition (2).** A file whose version bytes are the usual ones is
  recognised even if its tables fail section 3.4, and then reported as
  damaged. This makes truncated files visible.
- **Damaged records (4, 5).** A record with a bad size ends its table, since
  the next one cannot be found. Files before it stay readable, and a file
  that names a directory beyond the damage is left out.
- **Looking for volumes (6.1).** Volume 1 tells how many there are. Without
  it, the search ends after eight missing numbers in a row.
- **Volume numbers (6.1, 6.3).** A file is treated as part of a set only if
  its extension equals its header's volume number.
- **Later volumes without volume 1 (6.2).** The corpus has no set with
  genuine, incomplete later tables. The rule for them is implemented as
  written but was only tried with exact copies of the tables of volume 1.
