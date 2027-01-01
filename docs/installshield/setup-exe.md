# InstallShield self-extracting executables

How to find and read the files packed inside a single-file InstallShield
installer (`setup.exe`), 1996 to about 2020. The files found this way are
usually not the installed program but the installer's own files, among them
further archives: `.Z` libraries ([`z-archive.md`](z-archive.md)),
`ISc(` cabinets ([`cabinet.md`](cabinet.md)), Microsoft cabinets or `.msi`
databases.

## 1. Provenance and evidence

Clean-room prose specification: the authors could read reference
decoders, the implementer reads only this document. No code and no
pseudo-code.

| Label | Meaning |
|---|---|
| **Observed** | Seen in real files; counts below |
| **Derived** | Worked out by us from real files; no published description or decoder was found |
| **Reference** | Behaviour of a reference decoder, not confirmed on a specimen |
| **DECISION** | A choice made by this specification |

Unmarked statements about layouts are Observed.

Survey: the area after the program was fetched for about 700 distinct
Windows executables found by the search word "InstallShield" on
discmaster.textfiles.com, plus 24 complete 16-bit files. Counts of
recognised files: 464 PackageForTheWeb, 58 `InstallShield` tables (and
more behind a debug record), 44 plain tables, 15
`ISSetupStream`, 24 NE archives.

Sources: ISx 0.3.11 (lifenjoiner), stix 1.03 (V. Kannegieser), Deark
1.7.3 (NE variant), isextract (`.Z` only) and its SlackBuilds
description; the specimens. No source was found for PackageForTheWeb;
section 5 is Derived.

## 2. Overview

| Variant | Years seen | Program type | Marker | Names | Encoding | Section |
|---|---|---|---|---|---|--:|
| NE archive ("MYRESOURCE") | 1996-2001 | 16-bit NE | resource type 1024 | encoded, with source path | names only; data raw or ZIP | 4 |
| PackageForTheWeb | 1998-2004 | PE | encoded settings + `MSCF` | in the cabinet | settings; Microsoft cabinet | 5 |
| Plain table, single-byte | 2006-2016 | PE | text records | zero-terminated | none | 6.1 |
| Plain table, UTF-16 | 2017 | PE | count + text records | UTF-16 | none | 6.2 |
| `InstallShield` table | 2003-2017 | PE | `InstallShield` + 00 | 260-byte field | none, or by name; optional zlib | 7 |
| `ISSetupStream` table | 2010-2017+ | PE | `ISSetupStream` + 00 | UTF-16 | by name; zlib | 8 |

All integers are little-endian.

InstallShield 3 to 5 did not have a packer of their own for PE files: a
downloadable setup of that time is an NE archive, PackageForTheWeb, or
some unrelated packer.

## 3. Finding the appended data in a PE file

The **overlay** is everything in the file after the program image:

1. The file starts with `4D 5A`. The 32-bit value at offset 60 gives the
   offset of the PE header, `50 45 00 00`. For `4E 45` see section 4.
2. The number of sections is the 16-bit value at PE header + 6; the size
   of the optional header is at + 20; the section table starts at PE
   header + 24 + that size; each entry has 40 bytes with the raw size at
   + 16 and the raw offset at + 20.
3. The overlay starts at the **largest** raw offset + raw size of all
   sections with a raw size above zero. DECISION. (ISx takes the last
   section of the table; both agree in all specimens of the corpus.)
   There is no alignment gap after it.
4. 32-bit and 64-bit programs differ only in the size of the optional
   header, which step 2 already takes from the file. (Reference; all
   specimens are 32-bit, even installers of 64-bit software.)

**Signature at the end.** A signed file has an Authenticode block after
the table. Its file offset and size are in entry 4 of the data directory
(entries start at optional header + 96 for a 32-bit program, + 112 for
64-bit; each has 8 bytes; entry 4 holds a file offset, unlike the
others). The table ends there or up to 7 zero bytes earlier. Treat the
file as ending at the block's offset. An overlay consisting only of such
a block (32-bit size, then `00 02 02 00`) contains no files; that is the
most common case for a `setup.exe` on a CD.

**Debug record.** Some programs of 2009 to 2012 have a debug record at
the start of the overlay: `NB10`, a zero 32-bit value, a 32-bit time, a
32-bit age, then a zero-terminated path of a `.pdb` file (for example
`C:\CodeBases\isdev\src\Runtime\MSI\Shared\Setup\...\setupPreReq.pdb`).
The table begins directly after the terminating zero. If zeros or the
signature block follow instead, there is no table. DECISION: skip one
such record, with a path of at most 1024 bytes.

**Order of tests** at the resulting position (DECISION):

1. `InstallShield` + 00: section 7.
2. `ISSetupStream` + 00: section 8.
3. A 32-bit length L followed by `DC ED BD A9`: section 5.
4. A first record that satisfies all of section 6.1.
5. A first record that satisfies all of section 6.2.

Otherwise it is not an InstallShield file. Overlays of other products
that look similar: `FF FE` + UTF-16 `[GeneralOptions]` (Advanced
Installer), the text `Smart Install Maker` followed by zero-terminated
numbers, `NullsoftInst`, `MSCF` directly.

## 4. The 16-bit NE archive

### 4.1 Finding it

At offset 60 is the offset of the NE header (`4E 45`). The 16-bit value
at NE header + 36 is the offset of the resource table, counted from the
NE header. The resource table holds a 16-bit alignment shift, then type
blocks: 16-bit type (0 ends the list), 16-bit number of entries, 4 bytes
reserved, then 12-byte entries: offset, length, flags, identifier, 4
bytes reserved, all 16-bit except the last. Offset and length are in
units of 2 to the power of the shift.

The archive's **information block** is the resource with the integer type
1024 (`00 84` in the file) and the name `MYRESOURCE`. A name is stored as
a length byte and text, at the entry's identifier counted from the start
of the resource table; when bit 15 of the identifier is set it is a
number instead. DECISION: accept any resource of type 1024 whose content
passes section 4.2.

### 4.2 Information block

Two versions are known:

| Offset, version 4 (1996) | Offset, version 6 (1996-2001) | Size | Field |
|--:|--:|--:|---|
| 0 | 0 | 4 | Length of the meaningful part: 272 or 404 |
| 4 | 4 | 4 | Version: 4 or 6 |
| 8 | 8 | 4 | File offset of the first member record |
| 12 | 12 | 4 | Number of members |
| | 16 | 4 | End of the archive = file length |
| 16 | 20 | 4 | Number of 8 KiB blocks: for each member its stored size divided by 8192, rounded up; the sum |
| 20 | 24 | 4 | Zero |
| 24 | 28 | 40 | Encoded text 1, empty in all specimens |
| 64 | 68 | 128 | Encoded command to run, for example `SETUP.EXE ` |
| 192 | 196 | 80 | Encoded title |
| | 276 | 128 | Encoded source path that all member names begin with, with final `\` |

After the meaningful part the resource is filled with placeholder digits
(`1234567890...`). The encoded area is one run of the cipher in section
4.4, starting at its beginning (offset 24 or 28), not per field. All
field sizes are multiples of 8, so each field can also be decoded alone.
Texts end at the first zero byte.

Checks: version 4 with length 272, or version 6 with length 404; the
first record inside the file; for version 6 the end equal to the file
length (DECISION: accept a longer file, reject a shorter one).

### 4.3 Member records

They follow each other from the first record:

| Offset | Size | Field |
|--:|--:|---|
| 0 | 4 | Name length N |
| 4 | N | Encoded name; the cipher starts anew for each name; no zero byte |
| 4+N | 2 | DOS date |
| 6+N | 2 | DOS time |
| 8+N | 4 | Stored size |
| 12+N | | Data |

In all 24 specimens the last member ends exactly at the end of the file.

Names are **full paths on the packager's computer**, mostly in 8.3 form,
such as `D:\APOLLO\INSTAL~1\V1.0US\SETUP.PKG` or
`..\..\product\W32x86R\CD\plugin\license.txt`. To get the archive's own
name: with version 6, remove the source path if the name begins with it
(compare without regard to case), which can leave subdirectories;
otherwise, and always with version 4, keep only the part after the last
`\`. (DECISION.) If two names become equal, keep both entries.

### 4.4 Name cipher

The key is eight bytes, numbered 0 to 7: `B3 F2 EA 1F AA 27 66 13`.

For the byte at position p, let a be p modulo 8. The plain byte is
obtained in three steps: exclusive-or the encoded byte with key byte
7 - a; rotate the result **right** by 7 - a bits (as an 8-bit value);
exclusive-or with key byte a.

An all-zero text is encoded as `CA DA 7A 5B 4A 76 3E A0`, repeated, which
is why this sequence fills the information block. This is a good
self-test for the implementation.

Worked example, first byte of the name in section 11.1: encoded E8,
a = 0. E8 xor 13 = FB; FB rotated right by 7 = F7; F7 xor B3 = 44, `D`.

### 4.5 Member data

A member is stored in one of two ways, and the record does not say which:

- **Raw:** the data is the file.
- **Wrapped:** the data is a complete ZIP file with exactly one entry,
  method 8, whose name is the last component of the member's name.

A genuine `.jar` or `.zip` member is also ZIP data. DECISION: unwrap only
if the data starts with `50 4B 03 04`, the central directory lists
exactly one entry, that entry's name equals the last component of the
member name (without regard to case), and the entry decompresses with a
correct CRC-32. Otherwise deliver the bytes as they are.

The date and time inside the ZIP can differ from the record in the hours
(a time-zone effect). Use the record.

## 5. PackageForTheWeb

A free InstallShield tool that wraps any setup into one file with a
licence page. (Derived. The program files carry versions 2.03 and
2.04, or have a different size that points to versions 3 and 4; see 5.1
for version 2.02.)

Overlay layout:

| Offset | Size | Field |
|--:|--:|---|
| 0 | 4 | Length L of the settings |
| 4 | L | Settings, encoded |
| 4+L | C | A complete Microsoft cabinet (`MSCF`) |

### 5.1 Settings cipher

For the byte at position p of the settings: swap its two halves, invert
all bits, and exclusive-or with the ASCII code of the lower-case letter
number (p modulo 26): `a` = 61 for 0, `b` = 62 for 1, up to `z` = 7A for
25.

Example: `DC ED BD A9` becomes 53 43 47 01. First byte: DC, halves
swapped CD, inverted 32, xor 61 = 53.

Early versions only do the last step, the exclusive-or: there the settings
start with `32 21 24 65`. (Observed in one program of 1998, file version
2.02.001: the demo of Descent 3, `D3DEMO.EXE`, 26461330 bytes. Its
305 settings bytes at 130564 decode to items that use them up exactly, and
the cabinet length in them, 26330461, reaches from 130869 to the end of the
file.)

### 5.2 Settings content

| Offset | Size | Field |
|--:|--:|---|
| 0 | 4 | `SCG` and 01 |
| 4 | 4 | Length C of the cabinet |
| 8 | | Items until L is used up exactly |

Each item starts with a tag byte:

- tag 80 or higher: one value byte follows;
- tag 12: a 32-bit value follows, the **CRC-32** (ZIP polynomial) of the
  C cabinet bytes. Not present in version 2;
- any other tag: a 16-bit length and that many bytes of text or data.

| Tag | Content |
|--:|---|
| 01 | Welcome text |
| 02 | Licence text, plain or RTF |
| 03, 04, 05 | Company, product, version |
| 06, 0A, 0B, 11 | Comments, description, copyright, contact |
| 07, 08 | Command to run after unpacking, its arguments |
| 09 | Default target folder; can contain `%1%` style placeholders |
| 0C | Password check value, eight hexadecimal digits as text |
| 0D | Source folder on the packager's computer |
| 0F, 10 | Dialog texts |
| 12 | CRC-32 of the cabinet |
| 13 | A GUID in braces |
| 14 | Build time, a 16-byte Windows SYSTEMTIME |
| 15 | A web address |
| 94, 95, 96, 97, 99, 9A | Option bytes, meaning unknown |

A reader needs only C, tag 0C and tag 12. DECISION: the meanings of the
others are informative; skip unknown tags by their form.

### 5.3 The cabinet

Pass the C bytes to the Microsoft cabinet reader as one independent file.
If tag 12 is present and does not match, report a checksum error.

- With **tag 0C** the cabinet is encrypted and does not start with
  `MSCF`. The algorithm is unknown. DECISION: report "encrypted, not
  supported".
- If fewer than C bytes remain, the file is truncated or is a small "web
  installer" that downloads the rest. DECISION: report truncation; do
  not guess.
- With the settings cipher of the early versions, of which one specimen is
  known, a failure does not rule out that the program is something else.
  DECISION: report it, and list the cabinets that the search of the
  cabinet reader finds in the file. After a wrong checksum or with tag 0C
  search the program only, so that the cabinet in question is never read.

## 6. Plain tables

Records follow each other from the start of the overlay without count,
signature or end marker. The files are those of an InstallScript setup:
`data1.cab`, `data1.hdr`, `setup.inx`, `ISSetup.dll` and so on.

### 6.1 Single-byte text

| Part | Content | Example |
|--:|---|---|
| 1 | File name, zero-terminated | `data1.cab` |
| 2 | Target path, zero-terminated | `Disk1\data1.cab` |
| 3 | File version, zero-terminated | `0.0.0.0` or `14.0.0.162` |
| 4 | Size in decimal digits, zero-terminated | `795922` |
| 5 | The file, not encoded | |

DECISION, to avoid false matches; a record is valid if:

- parts 1 and 2 are 1 to 259 bytes, all at least 20 (hexadecimal);
- part 2 equals part 1 or ends in `\` + part 1;
- part 3 is 1 to 31 bytes, only digits and dots;
- part 4 is 1 to 10 digits with a value that fits into the rest of the
  file.

The list ends at the end of the file, at the signature block (section 3)
or at the first invalid record. If the first record is invalid the format
is not recognised. Use part 2 as the member's name.

The data can begin with any byte, including 00 and FF. ISx skips such
leading bytes by mistake; the data starts right after the zero of part 4.

### 6.2 UTF-16 text (Reference)

ISx also reads this variant, and one specimen has it. The overlay begins
with a 32-bit number of files. Records follow as in section 6.1, with
all four texts in UTF-16LE and terminated by a 16-bit zero, and the data
unencoded after it. DECISION: implement with the same validity rules,
counted in 16-bit units, and require the number of files to match.

## 7. The `InstallShield` table

### 7.1 Header, 46 bytes

| Offset | Size | Field |
|--:|--:|---|
| 0 | 14 | `InstallShield` and a zero byte |
| 14 | 2 | Number of files |
| 16 | 4 | Type; 0 |
| 20 | 26 | Zero |

### 7.2 File record, 312 bytes, then the data

| Offset | Size | Field |
|--:|--:|---|
| 0 | 260 | Name, single-byte, zero-terminated and zero-filled |
| 260 | 4 | Flags |
| 264 | 4 | Zero |
| 268 | 4 | Stored size |
| 272 | 8 | Zero |
| 280 | 2 | 1 = the data is a zlib stream (after decoding); 0 = not |
| 282 | 30 | Zero |
| 312 | | Data |

The next record starts directly after the data. The last ends at the end
of the file or at the signature block.

### 7.3 Flags

| Flags | Meaning | Seen in programs dated |
|---|---|---|
| 0 | Data as it is | 2003-2005 |
| 2 | Encoded, one continuous key (section 9) | 2003-2010 |
| 6 | Encoded, key restarts every 1024 bytes | 2006-2017 |
| FFFFFFFD | Data as it is (bit 1 clear, all others set) | one file, 2006 |

Rule: **bit 1 (value 2) means encoded; bit 2 (value 4) selects the
restart, and has no effect without bit 1.** The last row settles this:
its `splash.bmp` is a valid bitmap without decoding (it starts `42 4D`
and its own length field equals the stored size), and the other files in
the same program have flags 2. ISx decodes it by mistake.

DECISION: with bits 1 and 2 as above ignore all other bits.

### 7.4 Names

Single-byte in the ANSI code page of the packager's computer, not
recorded. A Czech specimen has `Objednávka Fotografií.msi` in Windows-1250
(E1 and ED). DECISION: default Windows-1252 for display. The key is always
made from the **raw bytes**, never from converted text.

## 8. The `ISSetupStream` table

### 8.1 Header, 46 bytes

| Offset | Size | Field |
|--:|--:|---|
| 0 | 14 | `ISSetupStream` and a zero byte |
| 14 | 2 | Number of files |
| 16 | 4 | Type: 2 or 3 seen; 4 in newer versions (Reference) |
| 20 | 26 | Zero |

### 8.2 File record

| Offset | Size | Field |
|--:|--:|---|
| 0 | 4 | Name length N in **bytes** |
| 4 | 4 | Flags, 6 in all specimens |
| 8 | 2 | Zero |
| 10 | 4 | Stored size |
| 14 | 8 | Zero |
| 22 | 2 | 1 = zlib |
| 24 | N | Name, UTF-16LE, no terminator |
| 24+N | | Data |

With **type 4**, 24 further bytes stand between offset 24 and the name:
three Windows FILETIME values. (Observed in two specimens; the reader
skips them.)

DECISION: types 0 to 4 are accepted, others rejected. N must be even and
2 to 520. The flags mean the same as in section 7.3.

The key is made from the name converted to **UTF-8**. All specimens have
ASCII names, for which this equals the characters themselves; for others
it is Reference.

## 9. Encoding by file name

The key has as many bytes as the name (raw bytes in section 7, UTF-8 in
section 8), without terminator. Key byte i is name byte i exclusive-or
byte (i modulo 4) of the constant `13 35 86 07`.

To decode the data byte at position p of a file:

1. Find the position in the key: with the continuous form (flags 2) it is
   p modulo the key length; with the restarting form (flags 6) it is
   (p modulo 1024) modulo the key length.
2. Swap the two halves of the encoded byte.
3. Exclusive-or with the key byte.
4. Invert all bits.

The size does not change. If the zlib field is 1, the result is one zlib
stream (RFC 1950, seen with header `78 9C`) which must be decompressed
after decoding. An empty name is an error (DECISION).

Worked example, name `Setup.ini`:

| | Bytes |
|---|---|
| Name | `53 65 74 75 70 2E 69 6E 69` |
| Constant, repeated | `13 35 86 07 13 35 86 07 13` |
| Key | `40 50 F2 72 63 1B EF 69 7A` |
| Encoded | `4E 6E 36 BE 3F 9B D1 C9 BC ED 2C 86 0B 5D AA 44` |
| Decoded | `5B 49 6E 66 6F 5D 0D 0A 4E 61 6D 65 3D 49 4E 54` = `[Info]` CR LF `Name=INT` |

First byte: 4E, halves swapped E4, xor 40 = A4, inverted 5B.

The point where the two forms differ, name `0x0409.ini` (key
`23 4D B6 33 23 0C A8 6E 7D 5C`), file positions 1016 to 1031:

| Flags | Encoded | Decoded |
|---|---|---|
| 6 | `76 9A FB 68 FA FB 34 DF DE 78 97 1F F8 69 32 4E` | `08=%s` CR LF `1150=Setu` |
| 2 | `42 1B 6E 6C 8A 7D A2 8B 9B 79 77 0F CE 38 5B CD` | `s detected an in` |

With flags 6, position 1024 (`DE`) uses key byte 0; with flags 2 it uses
key byte 4.

Encoded beginnings of common files, useful as tests:

| Name | Raw content starts | zlib content starts |
|---|---|---|
| `0x0409.ini` | `1D 8B 21 CF` | `4A E2 4A` |
| `Setup.ini` | `4E 6E 36 BE` | `7C 33` |

## 10. Safety requirements

1. **Offsets and sizes:** all come from the file. Add in 64 bits and
   check against the end (section 3) before use. A record or data range
   that passes the end is an error; members before it stay readable.
2. **Counts:** never reserve memory by a count. The smallest record is 312
   bytes in section 7, 26 in section 8, 12 in section 4.3; a count that
   cannot fit in the rest of the file is an error.
3. **Section table:** at most 96 sections; ignore sections whose raw range
   passes the end of the file, and give up if none is left. (DECISION.)
4. **NE resource table:** bounds-check each step, limit it to 4096
   entries, and stop at the type 0.
5. **Names:** at most 260 bytes (section 4.3 and 7), 259 (section 6) or
   260 UTF-16 units (section 8). Convert `\` to the reader's separator;
   neutralise drive letters, leading separators, `.`, `..` and embedded
   zeros. The NE names contain all of these legitimately, which is why
   section 4.3 shortens them.
6. **zlib and ZIP data:** the size after decompression is not stored in
   sections 7 and 8. Apply the caller's output limit while decompressing
   (zlib can expand about 1000 times), check the Adler-32, and treat an
   incomplete stream as an error. Ignore bytes after its end.
7. **Nesting:** members often are archives or further installers. Use the
   reader's general nesting limit.
8. Never run anything. The commands in the NE and PackageForTheWeb
   settings are data only.
9. There is **no checksum** in sections 4, 6, 7 and 8 besides those of
   ZIP and zlib.

## 11. Worked examples

Files are in `installshield/exe/` of the sample repository.

### 11.1 NE version 4: `ne/1996-v4-raw/AP10US.EXE`

The information block is at 4C20 hexadecimal and begins:

```text
10 01 00 00 04 00 00 00 A0 54 00 00 03 00 00 00
03 00 00 00 00 00 00 00 CA DA 7A 5B 4A 76 3E A0
```

Length 272, version 4, first record at 54A0 = 21664, 3 members, 3
blocks. First record:

```text
23 00 00 00 E8 54 F1 4F C8 4B A6 EC 6D CD 53 BF
D0 27 BC EC F5 96 F1 3E C3 CE 5E F5 63 CD 10 0F
E8 23 9E 8E E2 08 92 AA 20 96 AA C8 00 00 00
```

35-byte name `D:\APOLLO\INSTAL~1\V1.0US\SETUP.PKG`; date 20AA =
1996-05-10; time AA96 = 21:20:44; size C8 = 200. The data starts at
21711 and the next record at 21911.

### 11.2 PackageForTheWeb: `pftw/2001-v2.04/AnarchyOnlinePatch.exe`

Overlay at 130048:

```text
74 02 00 00 DC ED BD A9 73 E8 89 79 10 49 20 89
```

L = 628. Decoded settings begin `53 43 47 01` `AD 17 00 00` `97 01`
`96 0B` `10 8A 01`: cabinet length 6061, two option bytes, and a text of
394 bytes with tag 10. The cabinet is at 130048 + 4 + 628 = 130680 and
ends at 136741, the end of the file.

### 11.3 `InstallShield`: `installshield/2006-flag6/setup.exe`

Overlay at 1536: the 46-byte header with 2 files. First record at 1582:
`0x0409.ini` in the name field, flags 6 at 1842, stored size 158B = 5515
at 1850, zlib field 0 at 1862, data at 1894 (`1D 8B 21 CF`). Second
record at 1894 + 5515 = 7409, data at 7721, 1896 bytes, end 9617 = file
length.

### 11.4 `ISSetupStream`: `stream/2013-type3-signed/setup.exe`

```text
49 53 53 65 74 75 70 53 74 72 65 61 6D 00 0A 00
03 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00
00 00 00 00 00 00 00 00 00 00 00 00 00 00
1E 00 00 00 06 00 00 00 00 00 47 01 00 00
00 00 00 00 00 00 00 00 01 00
53 00 65 00 6E 00 74 00 69 00 6E 00 65 00 6C 00
37 00 36 00 32 00 2E 00 70 00 72 00 71 00  7C 33 ...
```

10 files, type 3. First record: name length 30 bytes, flags 6, stored
size 0147 = 327, zlib, name `Sentinel762.prq`, data at 1536 + 46 + 24 +
30 = 1636. The table ends at 8008, where the signature block starts.

## 12. Corpus

`installshield/exe/` in the sample repository has 21 programs with
`MANIFEST.tsv` and `SOURCES-NOTE.md`. All programs have their code
replaced by zeros or removed. There is no specimen of a
64-bit program.

## 13. Observed implementation gaps

- ISx decodes files whose flags have bit 2 without bit 1 (section 7.3).
- ISx skips leading 00 and FF bytes of the data in plain tables.
- Deark extracts NE members without their names, and does not unwrap
  the ZIP layer.

## 14. Open questions

The PackageForTheWeb password cipher and option bytes; the 40-byte first
text of the NE block; the exact meaning of the
type number in section 8.

## 15. Clean-room feedback

Notes of the implementer, who worked from this document and the specimens
only. All 66 members of the 21 corpus programs decode as listed in the
manifest, and the program with a password is refused.

- **Names of 16-bit archives (4.3).** The manifest lists the full stored
  paths. After the source path is removed, all version 6 specimens keep the
  bare file name, so no real example of a remaining subdirectory was seen.
- **Counts (6.2, 10.2).** A table with fewer files than its count is read as
  far as it goes and the missing files are reported. Rejecting it would lose
  the readable members, which section 10.1 wants to keep.
- **Plain tables (6.1).** Up to 7 zero bytes after the last record are
  padding. Anything else is reported as a damaged record, because a file cut
  short inside its last member looks the same. A cut exactly between two
  records cannot be noticed.
- **zlib field (7.2, 8.2).** Values above 1 are reported as unsupported.
- **PackageForTheWeb (5).** The members of the cabinet are listed as those of
  the installer. If tag 12 does not match, the cabinet is left out.
- **Untested on specimens:** 64-bit programs were tried with files made from
  this document only.
