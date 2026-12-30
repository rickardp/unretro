# Inno Setup before 1.12

Three layouts of 1997 to 1999 that share nothing with the later header
records: the `IS` layout (1.0x), `i108` and `i109`. Everything here is
**Derived** from five installers (section 5); no source, description or
decoder for these versions was found. Labels and terms are those of
[`README.md`](README.md).

Strings are *short strings*: a length byte, then the text, then filler up to
a fixed field size. "short 64" is a field of 64 bytes: the length byte and up
to 63 characters. A length above the field size minus one is an error.
Integers are little-endian. All paths in the files are single-byte text
(README, section 9.2).

## 1. Recognising

| Layout | First bytes of the setup header | Where the header was found | Data |
|---|---|---|---|
| `IS` | `49 53 01 1A 01 20` | file `SETUP.0` | `SETUP.1`, no slice header |
| `i108` | `69 31 30 38 68 31 36 1A` (`i108h16`, 1A) | file `SETUP.0` | `SETUP.1`, no slice header |
| `i109` | `69 31 30 39 2D 33 32 1A` (`i109-32`, 1A) | in `SETUP.EXE` | `SETUP.1`, `SETUP.2`, with slice headers `idska32` |

In the first two cases `SETUP.EXE` is the plain installer program and
contains no reference to the data; open the set through `SETUP.0`. DECISION:
accept `SETUP.0` only if the header checks of the section concerned hold.

**`i109` in the program file.** There is no `Inno` marker at offset 48. The
offset table lies somewhere in the program's data and has this form (40 bytes):

| Offset | Bytes | Field |
|--:|--:|---|
| 0 | 12 | `72 44 6C 50 74 53 56 78 87 65 56 78` (`rDlPtSVx.eVx`) |
| 12 | 4 | TotalSize: the length of the file |
| 16 | 4 | offset of the compressed installer program |
| 20 | 4 | its compressed size |
| 24 | 4 | its uncompressed size |
| 28 | 4 | its Adler-32 |
| 32 | 4 | **Offset0**: offset of the setup header |
| 36 | 4 | zero; presumably Offset1 when the data is in the same file |

Example, at 0xC144 of a file of 220381 bytes:

    72 44 6C 50 74 53 56 78 87 65 56 78 DD 5C 03 00 00 E4 00 00
    8C 69 02 00 00 10 05 00 19 32 EF 0F 8C 4D 03 00 00 00 00 00

DECISION: in a file that starts with `4D 5A` and has neither of the two table
references of README section 4, search the first 256 KiB for the 12 bytes; take a match only
if TotalSize is at most the file length and the 8 identifier bytes are at
Offset0. If the last field is not zero, use it as Offset1. (Not observed.)

Versions 1.10 and 1.11 were not found. An identifier `i110` or `i111` in the
same style is to be reported as unsupported.

## 2. The `IS` layout

`SETUP.0` is not compressed and has no checksum.

| Offset | Bytes | Field |
|--:|--:|---|
| 0 | 6 | `49 53 01 1A 01 20` |
| 6 | 64 | short 64: application name |
| 70 | 64 | short 64: name and version |
| 134 | 64 | short 64: copyright |
| 198 | 48 | short 48: default directory name |
| 246 | 48 | short 48: default group name |
| 294 | 2 | `01 01`, options |
| 296 | 2 | u16: number of directories |
| 298 | 2 | u16: **number of files** |
| 300 | 2 | u16: number of icons |
| 302 | 2 | u16: zero in the specimens, presumably ini entries |
| 304 | 2 | u16: number of registry entries |
| 306 | | the records |

The records follow without gaps: directories of 48 bytes (short 48), files of
95 bytes, icons of 289 bytes, registry entries of 310 bytes. The length of
`SETUP.0` must be exactly 306 plus all of them. (Holds for all three
specimens; if the count at 302 is not zero, the length cannot be checked.)

File record, 95 bytes:

| Offset | Bytes | Field |
|--:|--:|---|
| 0 | 2 | `01 01` in all records |
| 2 | 4 | u32: offset of the chunk in `SETUP.1` |
| 6 | 64 | short 64: destination path |
| 70 | 4 | DOS time (low half) and date (high half) |
| 74 | 8 | file version, high and low half; all bytes `FF` if none |
| 82 | 4 | u32: original size |
| 86 | 4 | u32: compressed size |
| 90 | 4 | u32: Adler-32 of the original file |
| 94 | 1 | kind and options: 00 ordinary, 03 shared runtime, 08 uninstaller |

In paths, `%a` stands for the application directory and `%w` for the Windows
directory; no others were seen. DECISION: `%a` becomes `app`, `%w` becomes `win`, `%s` becomes
`sys`, and only at the start of the path and before `\`; any other path is used as it is.

## 3. Stream chains: `i108` and `i109`

After the 8-byte identifier follows a chain of streams, one for each item of the
header, up to the end of `SETUP.0` or of the file (`i109`: up to TotalSize).
Each has a 16-byte head:

| Offset | Bytes | Field |
|--:|--:|---|
| 0 | 4 | Adler-32 of the next 12 bytes |
| 4 | 4 | compressed size, or `FF FF FF FF`: stored |
| 8 | 4 | uncompressed size |
| 12 | 4 | Adler-32 of the uncompressed data |

then the data: a complete zlib stream of the compressed size, or, if
stored, the uncompressed size in raw bytes. Both checksums must match and the
stream must yield exactly the stated size.

The first stream is the header:

| `i108`: offset | `i109`: offset | Field |
|--:|--:|---|
| 0 | 0 | short 64: application name |
| 64 | 64 | short 64: name and version |
| 128 | 128 | short 64: copyright |
| 192 | 192 | default directory name; short 48, `i109` short 64 |
| 240 | 256 | default group name; `i108` short 48, `i109` short 64 and 64 more bytes, zero in the specimen |
| 288 (8 x u16) | 384 (8 x u32) | counts: directories, **files**, icons, ini, registry, and three more, of which the seventh counts the run entries in `i108` |
| 304 (u32) | 416 (u32) | size of the license text |
| 308 | 420 | numbers and options |
| 317 | 434 | end |

The streams after it, in this order: the license text if its size is not zero
(then a second text if there is one), directories, files, in `i109` file
locations, icons, ini, registry and others. DECISION: identify the file and
location streams by their uncompressed sizes, and require that the number of
file streams (and of location streams) equals the count of files. Skip all
others.

| Stream | `i108` | `i109` |
|---|--:|--:|
| file | 94 | 95 |
| file location | | 12 |
| icon | | 356 |
| ini | | 289 |
| registry | | 438 |
| run | 193 | |

A text of 94, 95 or 12 bytes would be taken for a record. Therefore skip the
second stream before counting if the license size is not zero.

**File, `i108`** (94 bytes):

| Offset | Bytes | Field |
|--:|--:|---|
| 0 | 4 | u32: offset of the chunk in `SETUP.1` |
| 4 | 64 | short 64: destination path |
| 68 | 4 | DOS time (low half) and date (high half) |
| 72 | 8 | file version, high and low half; all bytes `FF` if none |
| 80 | 4 | u32: original size |
| 84 | 4 | u32: compressed size |
| 88 | 4 | u32: Adler-32 of the original file |
| 92 | 2 | options |

**File, `i109`** (95 bytes):

| Offset | Bytes | Field |
|--:|--:|---|
| 0 | 64 | short 64: destination path; empty for the uninstaller |
| 64 | 8 | FILETIME |
| 72 | 8 | file version, high and low half |
| 80 | 4 | u32: original size |
| 84 | 4 | u32: compressed size |
| 88 | 4 | u32: Adler-32 of the original file |
| 92 | 3 | options; `00 80 00` for the uninstaller |

**File location, `i109`** (12 bytes, always stored): three u32: first slice,
last slice (counted from 1), and the offset of the chunk in the first slice's
file. The *n*-th location belongs to the *n*-th file.

Paths use the constants of README section 9.1 (`{app}`, `{sys}`, `{win}`).

## 4. Chunks

`7A 6C 62 1A` (`zlb`, 1A), then a complete zlib stream of the compressed size.
It decodes to exactly the original size, and the Adler-32 must match. One chunk per file.

`i109` data files start with the 12-byte slice header `idska32` 1A and the
file's length (README, section 7), so the first chunk is at offset 12. A chunk
that crosses a file boundary was not seen in this version; DECISION: treat it as in README
section 7.

Paths, duplicate names, the uninstaller's name, limits and damaged input are
as for the later versions (README, sections 9 and 12).

## 5. Verified on

| Specimen | Layout | Files | Result |
|---|---|--:|---|
| TapEdit 2.1, January 1998 | `IS` | 15 | all Adler-32 match |
| TapEdit 2.1, August 1998 | `IS` | 17 | all Adler-32 match |
| CDEdit 1.0, September 1998 | `IS` | 9 | all Adler-32 match |
| Hellas screen saver, June 1998 (made with 1.08 by its own text) | `i108` | 52 | all Adler-32 match |
| Carlanthano 2.0 RC, January 1999 | `i109` | 13 | all Adler-32 match, 2 slices |

The `SETUP.EXE` of the three `IS` sets is the same program of September 1997,
with the text `Inno Setup version`; it contains the six bytes of the `IS`
identifier.

Example, second file record of the first specimen, at 449 (0x1C1) of
`SETUP.0`:

    01 01 AD 46 00 00 0D 25 61 5C 55 4E 49 4E 53 54 2E 49 53 30 (zeros)
    E0 68 22 23 FF FF FF FF FF FF FF FF 00 E8 00 00 AD 76 00 00
    AE 5A 7C 0A 08

that is: chunk at 0x46AD, `%a\UNINST.IS0`, 1997-09-02 13:07:00, no version,
59392 bytes from 30381, Adler-32 0A7C5AAE.
