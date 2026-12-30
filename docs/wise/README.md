# Wise Installation System installers

How to find and read the files packed in installers made with the Wise
Installation System (WiseScript), about 1994 to 2007: 16-bit NE and 32-bit
PE programs, in one file or spanning floppy-disk parts. Section 11 covers
Wise for Windows Installer programs, which wrap an MSI database.

## 1. Provenance and evidence

Clean-room prose specification. The author could read a reference
decoder; the implementer reads only this document. No code and no
pseudo-code. All integers are little-endian; hexadecimal numbers are
written with 0x, byte sequences as pairs of hex digits.

| Label | Meaning |
|---|---|
| **Observed** | Seen in real files and confirmed by decoding them |
| **Derived** | Worked out by us from real files; differs from, or is absent in, the reference decoder |
| **Reference** | Taken from the reference decoder, not confirmed on a specimen |
| **DECISION** | A choice made by this specification |

Unmarked statements about layouts are Observed.

Sources: REWise 0.4.0 (CYBERDEV, codeberg.org) and its notes; format
notes it links to; 58 installers (81 files) of 1994 to 2004 from CD images
on discmaster.textfiles.com and archive.org. Section 14 gives the results
of the check.

## 2. Overview

A Wise installer is a small program (the *stub*) with data appended:

1. an **overlay header** (section 4);
2. **internal members**: the compressed script, the installer's own DLLs,
   the uninstall script (section 5);
3. the **data area**: files to install, dialogs and bitmaps, one after
   another without a directory;
4. only in ZIP mode, a ZIP central directory.

The file names, sizes and positions are in the **script**, a byte stream
of variable-length records without a length field (sections 6 to 8). A
reader must therefore know the length of every record type, also of those
it has no use for, and these lengths changed between Wise versions. No
version number is stored. The version is found by trying the few layouts
that fit the overlay header; a wrong one practically always fails.

The only compression method is raw deflate (RFC 1951, no zlib header),
window 32 KiB. No specimen has a stored member. Each member is an
independent stream; there are no solid groups.

| Overlay header | Approximate Wise version | Program | Script layout (section 6) |
|---|---|---|---|
| 13 bytes | before 3 (1994-95) | NE | A |
| 30 bytes | 3 and before (1995-96) | NE | A, B, C, D |
| 34 bytes | 4 (1996) | NE | E |
| 64 bytes | early 5 (1996-97) | NE | F |
| 72 bytes | 5 (1997) | NE | G, H |
| 80 bytes | 5 (1997) | NE, PE | I |
| 81 bytes | 5 to 6 (1997-99) | NE, PE | J, K, L |
| 92 bytes + texts | 7 to 9 (1998-2004) | NE, PE | M, N |
| 100 bytes + texts | 9, late builds (2004 on) | PE | O |

The version column is indicative only and must not be used in code.

## 3. Finding the overlay

**PE.** The file begins `4D 5A`; the 32-bit value at 60 is the offset of
`50 45 00 00`. The section count is the 16-bit value 6 bytes after that
offset, the size of the optional header the 16-bit value 20 bytes after
it, and the section table begins 24 bytes plus that size after it, 40
bytes per section with the raw size at 16 and the raw offset at 20. The
overlay begins at the largest sum of raw offset and raw size among
sections whose raw size is not zero.

**NE.** The value at 60 leads to `4E 45`. Relative to it: 28 number of
segments (u16), 34 offset of the segment table (u16), 36 offset of the
resource table (u16), 38 offset of the resident name table (u16), 50
alignment shift (u16, 0 meaning 9). Table offsets are relative to the
`4E 45`.

- A segment table entry is four u16: position, length, flags, minimum
  allocation. The position is in units of 1 shifted left by the alignment
  shift; a position of 0 means no data; a length of 0 means 65536.
- The resource table (absent if its offset equals that of the resident
  name table) is a u16 shift of its own, then type blocks: u16 type (0 ends
  the table), u16 count, 4 bytes, and count entries of 12 bytes that begin
  with u16 position and u16 length, **both** in units of that shift.
- The overlay begins at the largest end of any segment or resource. In
  every specimen that was the end of the last resource. Relocation data
  behind a segment may be ignored here.

If the overlay begins at or after the end of the file there is no
appended data; continue with section 10 (PE only).

**Hint, not a rule:** overlay offsets seen are NE 0x3660, 0x36E0, 0x36F0,
0x3730, 0x3770, 0x3780, 0x37B0, 0x37D0, 0x3B90, 0x3BD0, 0x3C00, 0x3C10,
0x3C20, 0x3C30, 0x3C80, 0x3C90, 0x3DB0, 0x3E10, 0x3E20, 0x3E50; PE 0x3000,
0x3800, 0x3A00, 0x5C00, 0x6E00, 0x10A00. The same offset occurs with
different layouts (0x3C10 with 30 and with 92 bytes, 0x6E00 with 80 and
with 81), so do not select or reject by offset. DECISION.

## 4. Overlay header

### 4.1 Common fields

*Script size* below always means the stored length: the member's whole
footprint as defined in section 5 (deflate data plus CRC, or ZIP local
header plus deflate data). The sizes of the other internal members are
footprints too.

**30 and 34 bytes**

| Offset | Size | Contents |
|--:|--:|---|
| 0 | 2 | flags |
| 2 | 12 | colours of the background and other display settings |
| 14 | 4 | inflated length of the script |
| 18 | 4 | script size |
| 22 | 4 | size of WISE0001.DLL |
| 26 | 2 | size of CTL3D.DLL, or junk |
| 28 | 2 | junk |
| 30 | 2 | only in the 34-byte form: size of WISE0002.DLL, or junk |
| 32 | 2 | only in the 34-byte form: junk |

**64, 72 and 80 bytes**

| Offset, 64 | 72 | 80 | Size | Contents |
|--:|--:|--:|--:|---|
| 0 | 0 | 0 | 4 | flags |
| 4 | 4 | 4 | 20 | colours and other display settings |
| 24 | 24 | 24 | 4 | inflated length of the script |
| 28 | 28 | 28 | 4 | script size |
| 32 | 32 | 32 | 4 | size of WISE0001.DLL |
| 36 | 36 | 36 | 2+2 | size of CTL3D.DLL; junk |
| 40 | 40 | 40 | 2+2 | size of WISE0002.DLL; junk |
| 44 | 44 | 44 | 2+2 | size of OCXREG32.EXE; junk |
| 48 | 48 | 48 | 4 | size of PROGRESS.DLL |
| - | 52 | 52 | 2+2 | size of HTTPIN32.DLL; junk |
| - | 56 | 56 | 2+2 | size of CTL3DNT.DLL; junk |
| - | - | 60 | 2+2 | size of _MSRSTRT.EXE; junk |
| - | - | 64 | 2+2 | size of REBOOTNT; junk |
| 52 | 60 | 68 | 4 | size of the uninstall script |
| 56 | 64 | 72 | 4 | its inflated length |
| 60 | 68 | 76 | 4 | *end*: length of the program file, or 0 |

*End* is relative to the start of the program. It is 0 in all multi-part
sets (3 seen whose header has the field) and in the programs of
section 10. A file shorter than a nonzero *end* is truncated.

**81 bytes**: one zero byte, then the 80-byte form.

**92 bytes + texts** (offsets from the start of the header, the zero byte
included):

| Offset | Size | Contents |
|--:|--:|---|
| 0 | 1 | length of a DLL name; 0 in all specimens |
| 1 | 80 | as the 80-byte form |
| 81 | 4 | size of the colour table member, a `.dib` |
| 85 | 4 | its inflated length |
| 89 | 1 | 0 |
| 90 | 1 | font size, 8 in all specimens |
| 91 | 1 | T, length of the texts |
| 92 | T | three zero-terminated strings: font, installer title, "Initializing..." message. May be empty except for the zero |

The header length is 92 + T.

**100 bytes + texts** (one specimen, stub of 2004 or later): the same with
8 bytes inserted at offset 89: u32 size of one more internal member
(inflated length 45,218, purpose unknown) and u32 0. The three bytes 0,
font size, T then stand at 97, 98 and 99, and the header length is
100 + T.

If the first byte (DLL name length n) is not zero, Reference says that n
bytes of name and a u32 size follow it, before the 80 fields. Not seen.
DECISION: do not support it; the layout is then not recognised.

**Junk.** Several size fields hold leftovers of memory when the member is
absent, often plausible numbers. "Size, or junk" is resolved in section 5
by checking, never by the flags alone.

### 4.2 The 13-byte header

Not supported by the reference decoder; Derived from three installers,
all decoded completely.

The header starts at the first nonzero byte of the overlay (48 zero bytes
preceded it in two specimens, none in the third). DECISION: skip at most
4096 zero bytes.

| Offset | Size | Contents |
|--:|--:|---|
| 0 | 1 | flags, 0x08 and 0x1C seen; bit 0x10: CTL3D.DLL is present |
| 1 | 12 | colours; the last bytes seen are `01 FF` |
| 13 | 4 | length c1 of the deflate data of WISE0001.DLL |
| 17 | c1 | that deflate data |
| next | 4 + c2 | only with flag 0x10: the same for CTL3D.DLL |
| next | 4 | inflated length of the script |
| +4 | 4 | length c3 of its deflate data |
| +8 | c3 | that deflate data; the data area follows at once |

Members have **no CRC** in this format, in the header as in the data area,
and the order "inflated, stored" of the script differs from the DLLs,
which have the stored length only.

### 4.3 Flags

For the header forms of 30 bytes and more. Only ZIP mode is needed.

| Bit | Meaning |
|--:|---|
| 0x100 | **ZIP mode** (section 5.2); only in forms of 80 bytes and more. DECISION: ignore the bit in the shorter forms |
| 0x10 | CTL3D.DLL present (in PE stubs of version 8 and later the bit is meaningless) |
| 0x2000 | _MSRSTRT.EXE present |
| 0x8000 | WISE0002.DLL present |
| 0x20000 | OCXREG32.EXE present |

The remaining bits describe the look of the installer.

### 4.4 Recognising the header

DECISION. Try the forms in the order 30, 34, 64, 72, 80, 81, 92, 100, 13
(the last for NE only; 81, 92 and 100 only when the first byte is 0; 92
and 100 only when their byte before the font size is 0). A form is
accepted only if all of this holds:

1. for 92 and 100, the member directly after the header is a valid member
   (section 5) with exactly the footprint and the inflated length given
   for the colour table;
2. the next member (for the other forms, the one directly after the
   header) is valid with exactly the script size as footprint and exactly
   the inflated length of the script;
3. for 13 bytes, every deflate stream ends exactly at its stored length
   and the script has the stated inflated length;
4. the script parses with one of the layouts for this header form
   (section 6.3), from the first byte to exactly the last.

Conditions 1 to 3 alone include, except in the 13-byte form, a CRC-32
match, so the order of trials does not matter. Rejecting is cheap: a size
beyond the end of the file or below 6 rejects a form without inflating
anything. DECISION: also reject a script whose inflated length is over
16 MiB (the largest seen is 153,010).

Result of the test on 144 other executables (136 with an overlay; Inno
Setup, NSIS, InstallShield and other self-extractors): no match.

## 5. Members

### 5.1 Normal mode

A member is raw deflate data directly followed by the CRC-32 (the one of
ZIP and PNG) of the inflated data. Its *footprint* is both together, and
every size or range in header and script covers the footprint, thus
includes the 4 CRC bytes.

In some files **one extra byte** stands between the deflate data and the
CRC. The footprint includes it. Seen in 40 of 2,482 plain files, in eight
installers, only in members listed by op 0x00. Its cause is unknown. So: the CRC is always the last 4 bytes of the
footprint, and the deflate data must end 4 or 5 bytes before the end of
the footprint; anything else is damage.

### 5.2 ZIP mode

A member is a ZIP local file header (`50 4B 03 04`, 30 bytes, name, extra
field) and raw deflate data, without a CRC behind it. The footprint is
both together. The CRC-32, the compressed and the inflated length are in
the local header (offsets 14, 18, 22), no data descriptors are used. Method
was always 8; DECISION: accept 0 as well. General flags seen: 0x8000. The
name in the local header is empty for internal members and otherwise the
upper-case base name of the installed file; do not use it.

After the last member come a ZIP central directory and the end record with
the comment `Windows Self-Installing Executable`. The directory is not
needed. A generic ZIP reader sees such an installer as a ZIP file with
bare names only, so the Wise reader should be tried first. DECISION.

In ZIP mode the CRC in the script (section 7.1) is often of something
else: it was wrong in 7 of 41 cases. Ignore it and use the one in the
local header.

### 5.3 Order of the internal members

After the script (and, in the 92 and 100 forms, colour table and script)
follow, each only if present and without padding:

WISE0001.DLL, CTL3D.DLL, WISE0002.DLL, OCXREG32.EXE, PROGRESS.DLL,
CTL3DNT.DLL, HTTPIN32.DLL, _MSRSTRT.EXE, REBOOTNT, the extra member of the
100 form, uninstall script.

In the 30, 34, 64 and 72 forms the ones without a field are left out.
HTTPIN32 and CTL3DNT are never seen together, so their order is Reference.

**Finding the data area** (Derived; the reference decoder relies on
version-dependent flag tests instead). Go through the list with a
position that starts after the script. If the size field is at least 6
and a valid member with exactly that footprint stands at the position,
advance by the size; otherwise treat the member as absent. The position
after the list is the **base** of the data area. This gave the right base
in all specimens.

Cross-check. With U the *total* field of the script (section 6.1) and X
the sum of the inflated lengths of all op 0x12 records (section 7.4), the
data area has the length U - X, so base + U - X is the end of the file, or
in ZIP mode the offset of the central directory (web files count in
neither). This held exactly for
every complete file that is not one of section 10 (there up to 509 bytes
of padding follow). DECISION: if the check fails only because the file is
shorter, treat the installer as truncated or as missing parts (section 9);
if it is longer, accept.

## 6. Script

### 6.1 Start

| Offset | Size | Contents |
|--:|--:|---|
| 0 | 5 | flags and unknown values; not needed |
| 5 | 4 | **total** U: length of the data area plus the external files |
| 9 | 4 | split size: intended length of each part in bytes, mostly 1,454,080 (0x163000), or 0 = not split. Often set in unsplit installers; see section 9.1 |
| 13 | F - 13 | F is the length of the fixed part, section 6.3. Contains a Unix time (u32) of the build: at offset 13 in layout J, at 17 in H, I and K to O. Elsewhere zero |

Then, in this order:

1. **Header strings** (zero-terminated): password, web address, path of
   the installation log, font name. In layouts A and B only three, all
   empty. In L to O five bytes (`00 00 00 00 01` or all zero) stand between
   the password and the web address.
2. **Middle bytes**, 0, 1 or 6 bytes; the first is the font size.
3. **Number of languages** N, one byte. DECISION: valid 1 to 64.
4. E strings, always empty in the specimens.
5. If N is more than 1: two strings (title and text of the language
   choice), then N pairs of strings (language name; three-letter code such
   as `DEU`). If N is 1: one string, the language name, possibly empty.
6. **Text strings**: L strings per language, all of the first language,
   then all of the second, and so on. The first is the installer's title.
7. Records (section 7) to the end of the script.

The password is stored with every byte complemented (`B0 BE AC B6 AC` is
"OASIS"). It is only asked for by the installer; **the data is not
encrypted**: the two specimens with a password decode like all others. No
form of real encryption is known. DECISION: do not ask for a password,
at most report that the installer is protected by one.

### 6.2 Strings

Zero-terminated bytes in the Windows code page of the author's machine;
Windows-1252 in all specimens. Not marked anywhere. DECISION: decode as
Windows-1252 with the crate's shared rule for installer names.

### 6.3 Layouts

F is the length of the fixed part, S the number of header strings, M the
middle bytes, E the empty strings, L the texts per language. The last
column names the records that differ from the newest forms given in
section 7, by the marks defined there.

| Layout | Header form | F | S | M | E | L | Record variants |
|---|---|--:|--:|--:|--:|--:|---|
| A | 13, 30 | 17 | 3 | 0 | 0 | 38 | file-1, bitmap-1, dialog-old, menu-old, call-2, short |
| B | 30 | 17 | 3 | 0 | 0 | 42 | as A |
| C | 30 | 17 | 4 | 1 | 0 | 42 | file-2, bitmap-2, dialog-old, menu-old, call-2, short |
| D | 30 | 17 | 4 | 6 | 0 | 42 | as C |
| E | 34 | 17 | 4 | 6 | 0 | 44 | file-3, bitmap-2, dialog-old, menu-old, call-2, short |
| F | 64 | 17 | 4 | 6 | 6 | 44 | file-3, bitmap-2, call-2, short |
| G | 72 | 18 | 4 | 6 | 6 | 44 | bitmap-2, call-2 |
| H | 72 | 22 | 4 | 6 | 6 | 45 | bitmap-2, call-2 |
| I | 80 | 22 | 4 | 6 | 7 | 45 | bitmap-2, call-2 |
| J | 81 | 17 | 4 | 6 | 7 | 46 | bitmap-2, call-2 |
| K | 81 | 37 | 4 | 6 | 7 | 53 | bitmap-2 |
| L | 81 | 37 | 1 + 5 bytes + 3 | 6 | 7 | 53 | bitmap-2 |
| M | 92 | 37 | 1 + 5 bytes + 3 | 6 | 7 | 55 | ops-18-0 |
| N | 92 | 37 | 1 + 5 bytes + 3 | 6 | 7 | 55 | none |
| O | 100 | 37 | 1 + 5 bytes + 3 | 6 | 7 | 55 | registry-3 |

"short" covers four things at once: op 0x17 without its 4 extra bytes, op
0x18 empty, op 0x30 with one string, op 0x0A with 2 leading bytes. G to L
have op 0x17 in the long form, op 0x18 empty, op 0x30 with one string. M
has op 0x18 empty and op 0x30 with two strings.

Reference also knows two more layouts for 30-byte headers, not seen: as C
with M = 2, and either L = 38 with file-1 and bitmap-1, or L = 42.
DECISION: try them last.

### 6.4 Choosing the layout

Parse the script with every layout listed for the header form. A layout
fits if N is valid, every record type is known, no string or field passes
the end, and the last record ends exactly at the end of the script. Then:

1. discard layouts that give a range whose start is after its end, unless
   the web address is not empty (section 9.2);
2. of those left, prefer one whose ranges *tile* the data area. Take the
   distinct nonempty ranges of ops 0x00, 0x06, 0x14 and of the `F31` calls
   (section 7.5), without web files, sorted by start: the first starts at
   0, each next one starts where the one before it ends, and the last ends
   at U - X (section 5.3), all with the values this layout gives;
3. if several remain, take the first in the table's order.

The right layout tiled in all 57 specimens, also in the truncated
and the web ones. Step 2 decides between M and N (three specimens) and
between A and B (two; the wrong layout takes the first records for texts,
and in one of the two even gives the right largest end). M and N both pass
only when op 0x18 does not occur, and then give identical records. If none
is left after step 1, the file is not recognised; if none tiles, take the
first one left and report the inconsistency. DECISION.

## 7. Records

A record is one type byte ("op") followed by the fields below. N is the
number of languages. "str" is a zero-terminated string. No op stores its
length, so an unknown op ends the parse with an error.

### 7.1 Op 0x00: a file

| Field | Size | Contents |
|---|--:|---|
| flags | 2 (1 in file-1) | meaning unknown, not needed |
| start | 4 | start of the member, relative to the base |
| end | 4 | end of its footprint |
| date | 2 | DOS date |
| time | 2 | DOS time; note the order, **date first** |
| length | 4 | inflated length |
| version | 20 | not in file-1 to file-3; Windows file version, below |
| CRC | 4 | not in file-1 to file-3; CRC-32 of the inflated data, 0 = not known |
| path | str | destination |
| texts | N str | description per language |
| source | str | not in file-1 and file-2; empty, or for a patch (section 8.2) the file to be patched |

*Version* holds the first fields of the Windows version resource: file
version high (u32) and low (u32), operating system (u32), file type (u32),
file subtype (u32). For example `1E 00 02 00 01 00 A9 10 04 00 04 00
02 00 00 00 00 00 00 00` is version 2.30.4265.1 of a DLL. Derived; the
reference takes the field for patch data. Ignore it.

If the CRC in the script is not 0 it equals the one stored with the
member, in all specimens in normal mode.

Several records may share one range, for example the same DLL for several
destinations, or one file per language that is the same in all.

### 7.2 Op 0x06: background bitmaps (billboards)

Flags (2 bytes, 1 in bitmap-1), 4 bytes, then N times start, end, inflated
length (4 bytes each), then one str (not in bitmap-1 and bitmap-2). All
three 0 for a language without a bitmap. The data is a DIB with a private
prefix, see section 8.3.

### 7.3 Op 0x14: dialog

Start, end, inflated length (4 bytes each), str (group name such as
`DISPLAY`), str (title). In dialog-old: one byte, then start, end,
inflated length, and no strings.

### 7.4 Op 0x12: copy a file from the installation medium

The file is **not** in the installer. Fields: those of op 0x00 up to the
path, in the same variant (thus 1 or 2 flag bytes; with version and CRC
where op 0x00 has them); then the destination str; then, where op 0x00 has
a source, one str; then N str; then str, the source path, often
`%INST%\...`. The inflated length counts towards the total U. Start is some
position in the data area and *end* 0 where looked at; neither
means a range, so do not use them.

### 7.5 Op 0x09: DLL call

One flag byte, two str (DLL path, function name) in call-2 or four str
otherwise, then N str of arguments. In the arguments, fields are separated
by the byte 0x7F.

**A range is hidden here.** For the function `F31` or `f31` (compare
without case), fields 7, 8 and 9 (counting from 1) of each argument string
are decimal numbers: start, footprint and inflated length of the bitmap at
the side of the wizard dialogs. One bitmap per language. A footprint of 0
or empty fields mean none. Without them the data area seems to have gaps
before the first dialog. Derived.

### 7.6 The other records

Only the lengths matter. The meanings are partly guesses. "Seen" is
whether the op occurred in the specimens.

| Op | Fields | Meaning | Seen |
|--:|---|---|---|
| 0x03 | 1 byte, 2 N str | message box: per language title and text | yes |
| 0x04 | 1 byte, N str. In menu-old: exactly one str, regardless of N, with no leading byte | program group command; the old form begins with `[` | yes |
| 0x05 | 3 str | INI file: file, section, lines | yes |
| 0x07 | 1 byte, 3 str | run a program | yes |
| 0x08 | 1 byte | end of a block | yes |
| 0x0A | 2 bytes (3 in registry-3), 3 str | registry | yes |
| 0x0B | 1 byte, str | delete a file | yes |
| 0x0C | 1 byte, 2 str | if: variable, value | yes |
| 0x0D | none | else | yes |
| 0x0F | none | start of the user's part | yes |
| 0x10 | none | end of the user's part | yes |
| 0x11 | str | text for the log or a comment | yes |
| 0x15 | 1 byte, 2 str | set a variable | yes |
| 0x16 | str | name of a temporary file, into a variable | yes |
| 0x17 | 5 bytes (1 byte in "short"), str | play or show a file | once |
| 0x18 | 6 bytes; none in all layouts before N | unknown | yes |
| 0x19 | 1 byte, 3 str | unknown | no, Reference |
| 0x1A | 1 byte, 2 str | unknown | no, Reference |
| 0x1B | none | no operation; runs of thousands occur as padding | yes |
| 0x1C | str | unknown | yes |
| 0x1D | 2 str | variable assignment | twice |
| 0x1E | 1 byte, str | unknown | yes |
| 0x23 | 1 byte, 2 str | else if | twice |
| 0x24 | none | unknown | no, Reference |
| 0x25 | none | unknown | no, Reference |
| 0x30 | 1 byte, 2 str (1 str in layouts A to L) | unknown | no, Reference |

Ops 0x01, 0x02, 0x0E, 0x13, 0x1F to 0x22, 0x26 to 0x2F and those above
0x30 are unknown.

Conditions (0x0C, 0x0D, 0x23, 0x08) are **not** evaluated: every op 0x00
is listed, whichever block it is in. DECISION. A reader that listed only
what one configuration installs would hide data.

## 8. Extracting

### 8.1 Files

The member of an op 0x00 is at base + start with footprint end - start.
Inflate it, check that the deflate data ends as section 5 requires, that
the inflated length is the one in the record, and the CRC. In the 13-byte
format the deflate data must end exactly at the end of the range, and
the only other check is the length.

A record with start = end = 0 or an inflated length of 0 has no data;
DECISION: for op 0x00 with an empty range and length 0 list an empty
file (not seen).

### 8.2 Patches

If the *source* string of an op 0x00 is not empty, the member is not the
file but a patch for an installed older version; the record's length is
that of the patched file and does not match the inflated member. The CRCs
in the member and in the script are of the patch data. Derived: in the 5
installers with such records (203 patches) this was true for all of them
and for no others.

The patch data begins (Derived):

| Offset | Size | Contents |
|--:|--:|---|
| 0 | 1 | 1 |
| 1 | 2 | DOS date of the new file |
| 3 | 2 | DOS time |
| 5 | 4 | CRC-32 of the new file |
| 9 | 4 | length of the new file |
| 13 | 4 | 25, the length of this header; or 0 |
| 17 | 4 | CRC-32 of the old file |
| 21 | 4 | length of the old file |
| 25 | ... | patch instructions; or, if the value at 13 is 0, the new file itself, uncompressed |

One specimen has the value 0 at 13; the 35 bytes from 25 on have the
stated length and CRC. The coding of the instructions is unknown.

DECISION: when the value at 13 is 0 and length and CRC fit, deliver the
new file under its path. Otherwise deliver the patch data as it is, under
the path with `.wisepatch` appended, and do not call the difference in
length an error.

### 8.3 Dialogs and bitmaps

The members of ops 0x06, 0x14 and 0x09 (`F31`) and the internal members
belong to the installer itself. DECISION: do not list them. They are
useful for checking: together with the files they cover the data area
without gap or overlap, from 0 to U - X, in every specimen. If the
implementer offers them for debugging, note that the bitmaps are not BMP
files: a prefix of 10 bytes (width u16, height u16, offset of the pixels
u32, u16) stands before the usual 40-byte DIB header.

### 8.4 Paths and times

Paths are relative to installer variables: `%MAINDIR%\sub\name.ext`,
`%SYS%\...`, `%WIN%\...`, `%TEMP%\...`, or a variable alone such as
`%UNINSTALL_PATH%`. The separator is `\`; doubled separators occur.

DECISION:

- Convert to a relative path with the crate's shared cleaning of installer
  paths (separators, empty parts, `.`, `..`, drive letters, characters not
  allowed). Keep `%NAME%` parts literally; do not try to resolve them.
- If the same path occurs again **with the same range**, list it once.
  With a different range (41 of 3,007 distinct paths, mostly files per
  language or per Windows version) keep both entries, in script order, and
  leave telling them apart to the crate's general handling of equal names.
- The timestamp is the DOS date and time as local time without a zone;
  a month or day of 0 means no timestamp.
- Entries are listed in script order.

## 9. Sets, external and web files

### 9.1 Parts

A set is `NAME.EXE`, `NAME.W02`, `NAME.W03` and so on, without a `.W01`.
The parts are plainly concatenated, in order, before anything else is
done: the later parts have no header, and any member, even the CRC, may
cross the border. All offsets, base and ranges, are relative to the
start of the program file. The first file, and all but the last, normally
have the length of the split size; in one set of eight the first was shorter
(1,402,880 against 1,454,080), so the length is no criterion. DECISION:
join parts in numeric order, stop at the first number missing, compare
names without case.

If base + U - X is more than the bytes available, parts are missing or the
file is truncated. DECISION: list all files; extract those whose range is
complete; report the others as "continues in a missing part".

A `.W02` file alone has no signature; do not recognise it.

### 9.2 Web installers

If the web address in the script header is not empty (a URL prefix such as
`http://.../name.`), some files are loaded from there and are not in the
installer. Their records have a normal length, CRC and path, but *end* is
the compressed length and *start* is not an offset: 65,536 plus a running
number, or another value whose low 16 bits are 0 or a number and whose high
16 bits are not 0. U does not count them.

DECISION: in a script with a web address, an op 0x00 is a web file if its
start is 65,536 or more and there is no valid member at that range (section
5; with start after end or end beyond U this needs no trial). List it as a
file whose data is not present. Do not download anything.

In both specimens the only file really contained is the helper DLL in
`%TEMP%`.

### 9.3 External files

Op 0x12 records are not entries. DECISION: at most mention them in a
diagnostic. Installers without any contained file exist (uninstallers,
starters for a program on the same CD); they are recognised as Wise with
an empty list.

## 10. Installer inside a signed stub

When the author had the program signed, a small PE holds the complete
installer as a resource, so that the signature covers it. Its own overlay
is empty or holds only the signature.

DECISION: if a PE file has no valid Wise header in its overlay, look
through the resources (data directory entry 2; the tree has three levels:
type, name, language). For each leaf whose data begins `4D 5A`, take
everything from that position to the **end of the raw data of the section**
as a program of its own and apply sections 3 to 5 to it, with offsets
relative to it. Do not repeat this inside. Accept it only if section 4.4
succeeds.

Do not use the size in the resource entry: it is wrong. In both specimens
it says 32 while the installer has 444,288 and 1,106,452 bytes, padding
included. The resource was type 10 (RCDATA), name 101, language 1033.
Reference also saw the types with the names `BINARY` and `BLOB`; the rule
above covers them.

*End* in the overlay header is 0. After the data area comes padding with
zeros (53 and 509 bytes).

## 11. Wise for Windows Installer

A PE file with a section named `.WISE` (8 bytes, zero-padded) wraps an MSI
database. It has nothing to do with the format above. One specimen.
Layout of the section's raw data (Derived):

| Offset | Size | Contents |
|--:|--:|---|
| 0 | 12 | 0 |
| 12 | 8 | `0A 00 01 00 01 00 05 04`, unknown |
| 20 | 4 | 0 in the specimen |
| 24 | 4 | P, length of the payload including 4 bytes of CRC |
| 28 | 4 or more | lengths of strings, unknown |
| ... | | strings: temporary file name, product GUID, font, product name, messages |
| 620 | P - 4 | the MSI database, stored without compression |
| then | 4 | CRC-32 of the database |
| then | | zero padding |

DECISION: do not parse the strings. Look for the MSI signature
`D0 CF 11 E0 A1 B1 1A E1` in the first 65,536 bytes of the section; take
the first occurrence at which P - 4 bytes and the CRC fit in the section
and the CRC-32 is right. The entry is one file with the program's base name
and the extension `.msi`; its content is then read as any MSI database (the
cabinet is a stream in it, usually). If no occurrence fits, do not
recognise the file. Forms with a compressed payload or the MSI outside the
section may exist and are not covered.

## 12. Damaged input and limits

- Every range, size and count must be checked against the bytes present
  before use; ranges with 64-bit arithmetic, since base + end may pass 32
  bits in damaged files.
- An unknown op or a string without terminator makes the layout fail; no
  attempt at resynchronising.
- A member that does not inflate, ends at the wrong place, or fails length
  or CRC: report this entry as damaged and go on with the others; members
  are independent.
- Never allocate by the inflated length of a record. Inflate with that
  length (for a patch, the crate's general limit) as the maximum and stop
  one byte after it. Many records may point at one range, and N times the
  number of op 0x06 records can be large: count output against the crate's
  budget per entry read, not per range.
- DECISION: at most 1,000,000 records in a script.
- Truncated file: header, internal members and script are at the start,
  so the list is available; see section 9.1.

## 13. Worked examples

### 13.1 Header of the 92 form

A PE installer of 112,319 bytes, overlay at 0x3800. The header:

```
00 AA 3C 01 04 00 00 00 00 FF 00 00 00 00 00 01
FF 00 00 00 00 00 00 00 00 BF 1A 00 00 31 09 00
00 C8 48 01 00 AA 38 4F 00 00 00 00 00 1C A9 A3
00 00 00 00 00 80 16 00 00 00 00 00 00 00 00 00
00 00 00 00 00 2A 01 00 00 DF 01 00 00 BF B6 01
00 C5 13 00 00 B8 41 00 00 00 08 38 4D 53 20 ...
```

Name length 0; flags 0x04013CAA, no ZIP mode; script 0x1ABF = 6,847 bytes
inflated, footprint 0x0931 = 2,353; WISE0001.DLL 0x0148C8 = 84,168; CTL3D
field 0x38AA and OCXREG32 field 0xA91C are junk; HTTPIN32 0x1680 = 5,760;
uninstall script 0x12A = 298, inflated 0x1DF = 479; end 0x1B6BF = 112,319,
the file length; colour table 0x13C5 = 5,061, inflated 0x41B8 = 16,824; T =
0x38 = 56, header length 148.

Internal members at 0x3800 + 148: 5,061 + 2,353 + 84,168 + 5,760 + 298
bytes, so the base is 0x1B5FC = 112,124.

Its script begins

```
04 00 28 1F 00  0B 0C 1F 00  00 30 16 00  00 00 00 00
66 62 41 39  00 (16 times)
00  00 00 00 00 01  00  00  "MS Sans Serif" 00
08 00 00 00 00 00  01  00 00 00 00 00 00 00  "U.S. English" 00
```

U = 0x1F0C0B = 2,034,699; split size 0x163000; time 0x39416266; empty
password; the five bytes; empty web address and log path; font; font size
8 and five bytes; N = 1; seven empty strings; the language; then 55 texts.
At 0xC8E is a dialog:

```
14  00 00 00 00  C3 00 00 00  08 01 00 00  00  "%APPTITLE%" 00
```

range 0 to 195, inflated 264, empty group. At 0x1494 an external file:

```
12  40 00  C3 00 00 00  00 00 00 00  8A 28  44 2A  48 0B 1F 00
00 (24 times)  "%INST%\aim95.exe" 00  "Upgrade" 00  00  "%UPGRADE_EXE%" 00
```

of 0x1F0B48 = 2,034,504 bytes. X = 2,034,504, U - X = 195, and base + 195
is the end of the file: the installer contains no files at all.

### 13.2 A member

The first dialog of another installer, footprint 191 bytes:

```
E3 61 60 60 C8 60 80 80 03 0C 27 04 40 34 13 98
77 83 C1 13 2A CE C1 E0 C1 90 CA 90 C3 50 06 E1
06 80 08 76 A0 E8 05 06 45 06 66 86 FF FF 9B A0
EA 18 19 18 C1 72 11 0C 66 0C 3A 0C FC 0C 2C 40
B9 06 A8 1C 83 4B 6A 66 5E 71 49 62 4E 4E 66 6A
51 AA 82 AA 63 40 40 88 67 88 8F AB 2A C8 3E 4E
20 51 0C 52 C4 CC 02 53 1E 55 5A A4 00 D7 92 58
92 99 9F A7 50 06 C4 08 7D 0A E5 4F 32 72 52 F3
14 82 33 53 15 92 32 4B 4A 52 15 52 80 3C 9F CC
BC 6C 85 AA D2 5C 64 85 A1 79 25 A9 45 65 A9 45
55 A9 99 C9 19 79 99 C5 7A 20 2B 59 58 81 CE 05
03 7F 6F A8 95 FF FF 33 30 00 00 51 7D F9 49
```

The deflate data has 187 bytes; the last four bytes are the CRC-32
0x49F97D51 of the 271 inflated bytes, whose SHA-256 is
`da53779f224c8225f6cb8f1a2ac5bdf2f32b67501b4361dd5b03f050dd3beaa4`.

### 13.3 Old header and file-1 record

An NE installer with overlay at 0x3E20 and the 30-byte header

```
08 00 | 00 00 00 00 FF 00 00 00 00 00 01 FF | 51 11 00 00
B1 07 00 00 | 75 98 00 00 | 24 41 08 01
```

Script 4,433 bytes inflated, footprint 1,969 (CRC-32 0x81730AF0),
WISE0001.DLL 39,029; the CTL3D field 0x4124 is junk (no member of that
size follows). Base 0xDE64 = 56,932; U = 0x115301 = 1,135,361; their sum is
the file length 1,192,293. Script start:

```
14 00 6C 1C 00  01 53 11 00  00 30 16 00  00 00 00 00
00 00 00  01  00  "Boyden and Loos Interactive Office" 00 ...
```

(17 fixed bytes, three empty strings, N = 1, empty language name, 38
texts.) At 0xDAF an old dialog, then the first file:

```
14  01  00 00 00 00  93 01 00 00  44 03 00 00
00  00  93 01 00 00  78 42 11 00  30 21  44 51  8F 2E 1C 00
"%MAINDIR%\LOOSBOYD.EXE" 00  "Main Executable File" 00
```

range 403 to 1,131,128; date 0x2130 (1996-09-16), time 0x5144 (10:10:08);
1,846,927 bytes inflated.

### 13.4 13-byte header

NE program, overlay at 0x3C90, 48 zero bytes, then at 0x3CC0

```
08 00 00 00 00 FF 00 00 00 00 00 01 FF  05 96 00 00  ED FD 0B 78 ...
```

WISE0001.DLL has 38,405 bytes of deflate data (69,216 inflated). Behind it
`CD 0C 00 00 4F 06 00 00`: script of 3,277 bytes inflated, 1,615 stored.
Base 0xD92D = 55,597; U = 0x0FEB4B = 1,043,275; the sum is the file length.
The script starts like the one in 13.3. A file record at 0x824:

```
00  02  E3 02 00 00  A7 4B 00 00  EC 1E  62 61  15 73 01 00
"%MAINDIR%\qol.exe" 00  00
```

The range 739 to 19,367 is deflate data to the last byte; there is no CRC.
Inflated: 94,997 bytes, CRC-32 0x3C93D11D.

### 13.5 ZIP mode

Flags 0x00012D2A. The first member after the header:

```
50 4B 03 04 14 00 00 80 08 00 58 B6 4F 26 3F 14 C4 0E
08 13 00 00 B8 41 00 00 00 00 00 00  ED 5B CD ...
```

Compressed length 0x1308 = 4,872, no name; footprint 4,902 = 0x1326, the
value in the header field at 81. The file ends with 56 bytes: end record
`50 4B 05 06` and its comment.

### 13.6 A stored patch

Inflated member of an op 0x00 with path and source
`%MAINDIR%\Version.txt` and length 35:

```
01  89 25  7A 43  2D 0D 95 16  23 00 00 00  00 00 00 00
74 B3 D3 14  23 00 00 00  "Return to Krondor" 0D 0A "Version 1.00.6" 0D 0A
```

The 35 bytes after the header have the CRC-32 0x16950D2D.

### 13.7 Test material without specimens

An installer for unit tests can be made from any NE or PE program without
overlay: append a 30-byte header, a script in layout A with a few records
and two or three members compressed by any deflate encoder. Set U and
the sizes as described. Vary: one byte before a CRC, a wrong CRC, junk in
the CTL3D field, an unknown op, a set cut in two parts in the middle of a
CRC.

## 14. What was checked

Throwaway scripts written from the rules above decoded the specimens. Of
58 installers, 55 are complete WiseScript installers, two are first parts
or truncated files, one is Wise for Windows Installer (payload CRC
right).

| Item | Result |
|---|---|
| Header form, base and layout found | 57 of 57 |
| Data area covered from 0 to U - X without gap, by files, dialogs, bitmaps | 55 of 55 complete installers |
| Members decoded, not counting internal ones | 3,372 records, none failed: 2,482 plain files, 203 patches, 366 dialogs, 321 bitmaps |
| CRC-32 with the member | right for all, except the members of the three installers with 13-byte headers, which have none (length and end of the deflate data checked) |
| Comparison with REWise 0.4.0 by SHA-256 | 2,245 distinct contents identical, all with the same path; no difference in a complete file |
| Not comparable with REWise | six WiseScript installers it does not read (the 13-byte forms, the 100-byte form, one with layout C, one with layout M), and files it overwrites because two entries have the same path; these are checked by CRC only |

By header form: 13: 3; 30: 10; 34: 4; 64: 2; 72: 3; 80: 4; 81: 11; 92: 19;
100: 1. By layout: A 6, B 2, C 1, D 4, E 4, F 2, G 1, H 2, I 4, J 6, K 2,
L 3, M 15, N 4, O 1. Among them ZIP mode 5, complete multi-part sets 8,
several languages 13, web 2, signed 2, password 2.

**Not verified**

- A nonzero DLL name length in the header; the two extra 30-byte layouts;
  ops 0x19, 0x1A, 0x24, 0x25 and 0x30; stored ZIP members.
- The coding of patch instructions.
- Code pages other than Windows-1252. Japanese versions of Wise existed.
- The 100-byte form, layouts C, G and O, and section 11 rest on one
  specimen each.
- Wise installers before the 13-byte form, and MSI wrappers of other
  versions.

## 15. Clean-room feedback

Written by the implementer, who worked from sections 1 to 14 only.

- The rules held for all 58 specimens. The header form and the layout were
  right in each, and every file and patch came out with the expected size
  and SHA-256.
- Section 7.4 and the example in 13.1 do not agree on the order of the
  strings of op 0x12. In the example the first string is the source on the
  medium (`%INST%\...`) and the last one a variable for the destination. The
  number of strings, which is all that matters here, is the same.
- Section 6.4 leaves a file unrecognised if no layout fits. The reader
  recognises it nevertheless when the header is one of the forms with a
  CRC-32 and the script matches it, since both lengths and the checksum
  cannot fit by chance. It then lists the members of the data area by number:
  they follow each other without gaps, and each ends 4 or 5 bytes after its
  deflate data, where the CRC-32 is right. Dialogs and bitmaps cannot be told
  from files this way. No specimen needs this.
- Section 9.2, tiling in web installers: whether a record is a web file can
  need a trial. The reader accepts the layout if the ranges tile either
  without the records that point outside the data, or without all records
  that start at 65,536 or later.
- Section 9.1: a member of the installer itself can also cross the border of
  the first part. The size of the set must therefore be worked out again
  after parts have been joined.
- Section 5.3: a size field of junk makes the reader try a member that is not
  there. The trial fails after a few bytes in practice; a limit on the total
  work of such trials is still needed for hostile files.
