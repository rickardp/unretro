# NSIS: the script header

Continues [`README.md`](README.md): evidence labels, terms and the way to the
decoded script header are there. Offsets in this document count from the first
byte of the decoded script header. Words are 32-bit, little-endian, and signed
where a negative value is mentioned.

## 1. What is in it

A script header is a fixed structure, followed by tables:

- **sections**: groups of instructions that the user can select;
- **pages**: from 2.0b0;
- **entries**: the instructions, one opcode word and 5 or 6 parameter words each;
- **strings**: zero-terminated, referred to by their offset in the string block.
  Offsets can point into the middle of a string: equal endings are shared;
- **language tables**: from 2.0a3.

The reader needs four instructions: set the output folder, create a folder (to
tell it apart from the former), extract a file, write the uninstaller. Opcode
numbers, parameter counts and the fixed structure changed often. Layouts up to
2.0b3 are **compact**: fixed structure, tables one after the other, strings to
the end. From 2.0b4 on a **block table** gives the position of each table
(section 4).

## 2. Compact layouts

The tables follow each other without gaps: fixed structure of H bytes, sections,
pages (2.0b0 on), entries, string block to the end of the script header. The
language tables of 2.0a3 to 2.0a7 are separate items in the data area; those of
2.0b0 to 2.0b3 lie at the end of the string block. Neither is needed.

| Layout | Versions | H | Sections: count in word, bytes each | Entries: count in word, bytes each | Pages: count in word, bytes each |
|---|---|---|---|---|---|
| 1.1 | 1.1o | 184 | 44, 76 | 45, 28 | - |
| 1.2 | May 2001, version unknown | 120 | 19, 20 | 20, 28 | - |
| 1.3 | 1.3x to 1.4x | 148, 160 | 19, 20 | 20, 24 | - |
| 1.5 | 1.54 | 160 | 19, 20 | 20, 24 | - |
| 1.7 | 1.70 | 248 | 59, 20 | 13, 24 | - |
| 1.96 | 1.94 to 1.96 | 236 | 56, 20 | 13, 24 | - |
| 1.98 | 1.98, 2.0a0 | 240 | 56, 20 | 13, 24 | - |
| 2.0a1 | 2.0a1 | 240 | 56, 24 | 13, 24 | - |
| 2.0a2 | 2.0a2 (Source) | 244 | 57, 24 | 13, 24 | - |
| 2.0a3 | 2.0a3, 2.0a4 | 148 | 33, 24 | 2, 24 | - |
| 2.0a5 | 2.0a5, 2.0a6 | 160 | 33, 24 | 1, 24 | - |
| 2.0a7 | 2.0a7 | 152 | 33, 24 | 3, 24 | - |
| 2.0b0 | 2.0b0 | 148 | 33, 24 | 2, 28 | 4, 24 |
| 2.0b2 | 2.0b1 to 2.0b3 | 148 | 33, 24 | 2, 28 | 4, 28 |
| 2.0b4p | a snapshot of summer 2003 | 252 | 59, 24 | 2, 28 | 4, 28 |

Opcodes, and the words of the fixed structure that belong to the uninstaller
(section 7):

| Layout | Set output folder | Create folder | File | Write uninstaller | Uninstaller name | Data offset | Icon position | Icon length |
|---|---|---|---|---|---|---|---|---|
| 1.1 | 1 | 2 | 3 (and 7) | - | 42 | 43 | in the data | - |
| 1.2, 1.3 | 3 | 4 | 5 (and 9) | - | 21 | 22 | 23 | 744 |
| 1.5 | 3 | 3 | 4 | - | 21 | 22 | 23 | 744 |
| 1.7 | 11 | 11 | 17 | - | 55 | 56 | 57 | 744 |
| 1.96 | 13 | 13 | 20 | 60 | - | 52 | 53 | 54 |
| 1.98, 2.0a1 | 14 | 14 | 21 | 61 | - | 52 | 53 | 54 |
| 2.0a2 | 14 | 14 | 21 | 62 | - | 54 | list | 55 |
| 2.0a3, 2.0a5 | 14 | 14 | 21 | 62 | - | 30 | list | 31 |
| 2.0a7 | 14 | 14 | 21 | 63 | - | 30 | list | 31 |
| 2.0b0 | 14 | 14 | 21 | 66 | - | 30 | records | 31 |
| 2.0b2 | 12 | 12 | 20 | 65 | - | 30 | records | 31 |
| 2.0b4p | 11 | 11 | 20 | 63 | - | 57 | records | 58 |

Numbers in the last three columns are word indexes, except 744, which is the
length itself. A data offset of -1 means that there is no uninstaller. Where one
opcode serves for both folder instructions, parameter 2 tells: not 0 is "set
output folder", 0 is "create folder".

**Uninstallers** (flag in the first header) have a shorter fixed structure and no
sections: pages (2.0b0 on, count in word 4, sizes as above) and entries follow it.

| Layout | H | Entry count in word |
|---|---|---|
| 1.1 | 12 | 2 |
| 1.2, 1.3, 1.5 | 40; 28 where the installer has H = 148 | 2 |
| 1.7 | 132 | 13 |
| 1.96, 1.98, 2.0a1 | 120 | 13 |
| 2.0a2 | 124 | 13 |
| 2.0a3 | 76 | 2 |
| 2.0a5 | 80 | 1 |
| 2.0a7 | 76 | 3 |
| 2.0b0, 2.0b2 | 76 | 2 |
| 2.0b4p | unknown | |

An uninstaller rarely contains files other than plug-ins.

**Sections** are used only for checking a layout. The four sizes are:

- 76 bytes (1.1): name as text in 64 bytes, defaults, *number of entries*, size.
  The sections own the entries in order;
- 20 bytes: name, defaults, code, code, size;
- 24 bytes, 2.0a1 to 2.0a7: the same plus an "expanded" word at the end;
- 24 bytes, 2.0b0 on: name, install types, flags, code, code, size.

"Code, code" are two entry numbers. Up to 1.70: first entry and **end** (one
after the last). From 1.9x: first entry and **count**. In 1.3 to 1.70 one entry
with opcode 0 follows the code of each section; opcode 0 is therefore legal.

## 3. Choosing a compact layout

Nothing names the layout. DECISION: a layout is a candidate if all of the
following hold.

1. Its generation matches: 1.1 for A; 1.2, 1.3, 1.5 for B; the others for C.
2. The section count is at most 1,000, and all tables fit into the script header.
   If there are entries, the last byte of the script header is 0.
3. For every section except in 1.1, the end of its code is at most the number of
   entries, and no part is negative.
4. Every opcode is from 0 to 80.
5. Every File entry (first opcode of the column) has a data offset that is in the
   item chain, and a name offset greater than 0 and inside the string block.
6. Every "set output folder" entry has a string offset inside the string block, or
   -1.

H varied between minor versions, as fields were added at the end of the fixed
structure. DECISION: do not use only the values of the table, but try in 4-byte
steps:

| Layouts | H |
|---|---|
| 1.2, 1.3, 1.5 | 100 to 200 |
| 1.7 | 240 to 252 |
| 1.96, 1.98, 2.0a1 | 232 to 244 |
| 2.0a2 | 240 to 248 |
| others | as in the table |

Of all candidates take the one whose File entries refer to the **largest number of
different items**; at a tie, the first in the order of the first table, with the
smaller H. The number matters: for a file of layout 1.3 the layout 1.5 often
passes all tests, because "create folder" has zeros where a data offset would be.
A candidate that covers no item is right only if no other covers any.

With these rules every one of the 39 compact specimens gets the right layout. Items
that no instruction refers to are then the uninstaller's two, the two language
tables of 2.0a3 to 2.0a7, and one stray bitmap in `2003-10-13-148446`. DECISION: do
not deliver unreferenced items; mention a larger number of them in a diagnostic. If
no layout is a candidate, use section 8.

## 4. Block table, 2.0b4 to 3.x

### 4.1 Fixed structure

Word 0 holds flags. From byte 4 on there are pairs (offset, count), each giving a
table and its number of elements:

| Pair | Table | Element |
|---|---|---|
| 0 | pages | 64 bytes |
| 1 | sections | see below |
| 2 | entries | 28 bytes |
| 3 | strings | the count is not useful |
| 4 | language tables | see 5.5 |
| 5 | control colours | |
| 6 | background font from 2.01; data before that | |
| 7 | data, if 6 is the font | |

Offsets count from byte 0 of the script header. A pair is 8 bytes, but in
**64-bit stubs** (`amd64-unicode`, 3.x) it is 12: a 64-bit offset and a 32-bit
count (Crafted). Only the first five pairs are needed, so it does not matter
whether there are 7 or 8.

The strings end where the language tables begin. The fixed structure ends where
the pages begin.

DECISION: the layout is a block table, with a pair size P of 8 or 12, if:

- the pages offset is at least 4 + 7P;
- the offsets of pairs 0 to 5 do not decrease and lie inside the script header;
- pages offset + 64 x pages = sections offset;
- entries offset + 28 x entries = strings offset;
- for P = 12, the upper halves of the first six offsets are 0.

Test this before the compact layouts, first with P = 8. All 13 specimens and
all crafted files pass; no file with a compact layout does.

The size of a section is (entries offset - sections offset) / sections: 24 in
2.0b4 to 2.0, 1,048 later in ANSI builds, 2,072 in Unicode builds, 16,416 in
builds with long strings. Sections are not needed.

### 4.2 Opcodes

| Opcode | Instruction | Parameters |
|---|---|---|
| 11 | folder | 1 path, 2 not 0: set the output folder; 0: only create |
| 20 | File | as in section 6 |
| 25 | assign a variable | 1 variable number, 2 string, 3 maximum length, 4 start |
| 62 | write uninstaller | 1 name, 2 data offset, 3 icon block size, 4 full name in later versions |

These did not change from 2.0b4 to 3.13. In 2.0b4 the uninstaller entry has only
the name. DECISION: it is 2.0b4 if the strings have its codes (5.3), or if a section
has 24 bytes and parameters 2 and 3 of all uninstaller entries are 0. A build
with the logging option shifts opcodes above 62 only. The Unicode fork (section
5.4) has two more instructions at 58 and 59, so there "write uninstaller" is
**64**, and 62 is "find next file". (62 and 63 as the find
instructions Observed; 64 follows from that)

## 5. Strings

### 5.1 Character size

2.0b4p is treated as a block table layout in 5.3 and 5.6; its strings are 8-bit.

Block table layouts: if the first two bytes of the string block are both 0, the
strings are UTF-16LE, and string offsets count **16-bit units**. Otherwise they are
8-bit and offsets count bytes. Offset 0 is always the empty string, so the first
byte is 0 in both. Compact layouts are always 8-bit.

8-bit strings are in the code page of the machine that built the installer. It is
not recorded. DECISION: decode as the crate does for other installers, with
Windows-1252. The number of the language table (5.5) is a hint only: installers in
several languages have tables in several code pages.

Bytes above the escape codes are ordinary. In double-byte code pages the second
byte of a character can have any value; NSIS handles escape codes bytewise too,
and puts the literal code before characters that would be mistaken. (Source)

### 5.2 Escape codes, compact layouts

- **1.1 to 1.5**: none. Variables are written as text: `$INSTDIR`, `$1`, and
  `$$` for a dollar sign.
- **1.7 and later**: one byte at or above a base stands for a variable; byte FF
  makes the next byte literal.

| Layout | Base | Names in order from the base |
|---|---|---|
| 1.7 | 221 | CMDLINE HWNDPARENT 0-9 R0-R9 INSTDIR OUTDIR EXEDIR *folders* |
| 1.96, 1.98, 2.0a1, 2.0a2 | 221 | HWNDPARENT 0-9 R0-R9 CMDLINE INSTDIR OUTDIR EXEDIR *folders* |
| 2.0a3; 2.0a5 for version 2.0a5 | 220 | as before, then PLUGINSDIR |
| 2.0a5 for version 2.0a6 | 219 | as before, then LANGUAGE PLUGINSDIR |
| 2.0a7, 2.0b0, 2.0b2 | 219 | HWNDPARENT 0-9 R0-R9 CMDLINE INSTDIR OUTDIR EXEDIR LANGUAGE *folders* PLUGINSDIR |

*folders* is PROGRAMFILES SMPROGRAMS SMSTARTUP DESKTOP STARTMENU QUICKLAUNCH TEMP
WINDIR SYSDIR.

INSTDIR is F3h with base 221, F2h with 220, F1h with 219. Versions 2.0a5 and 2.0a6
have the same layout. DECISION: if any "set output folder" string begins with
byte F1, it is 2.0a6.

### 5.3 Escape codes, 8-bit strings of block table layouts

| Version | Literal | Variable | Shell folder | Language string | Number coding |
|---|---|---|---|---|---|
| 2.0b4p | FF | FD | - | - | low 12 bits of a 16-bit value, less 1; the upper 4 bits are set |
| 2.0b4 | FF | FD | - | FE | same; language: signed 16-bit string offset |
| 2.0rc1 (Source) | FF | FC | FD | FE | (16-bit value - 1), low 15 bits; language as in 2.0b4 |
| 2.0rc2 to 2.51 | FC | FD | FE | FF | 7-bit pairs |
| 3.x | 04 | 03 | 02 | 01 | 7-bit pairs |

Each code except "literal" has two bytes after it. "Literal" makes the next byte
ordinary. **7-bit pair**: number = (low 7 bits of the second byte) x 128 + low 7
bits of the first; bit 7 of both is set. A language number n means string offset
-(n + 1), see 5.5.

DECISION for telling them apart in 8-bit block table layouts:

1. Count the bytes 01, 02, 03 and the bytes FD, FE, FF in the string block. More
   of the former: 3.x.
2. Otherwise count, at every position, three patterns: FD and a 16-bit value whose
   upper 4 bits are 1111 and whose lower 12 are 1 to 37 (2.0b4); FC and a value
   with bit 15 set and the rest 1 to 63 (2.0rc1); FD and two bytes with bit 7 set,
   the second below 88h (2.0rc2 on). The most frequent wins; if all are 0, take
   2.0rc2.

### 5.4 Escape codes, UTF-16 strings

| Build | Literal | Variable | Shell folder | Language string | Coding of the next unit |
|---|---|---|---|---|---|
| 3.x | 0004 | 0003 | 0002 | 0001 | the 7-bit pair in one unit; first byte = low byte |
| Unicode fork of 2.46 | E000 | E001 | E002 | E003 | number = unit without bit 15 |

For shell folders the low byte of the unit is the first value and the high byte
the second, in both builds. DECISION: it is the fork if the string block has a unit
E000 to E003 and none from 0001 to 0004.

Firefox, Thunderbird and many others from 2009 to 2015 use the fork.

### 5.5 Language tables and negative string offsets

An offset below 0 is language string number n = -offset - 1. It is looked up in the
language table of the running system's language.

Block table layouts: pair 4 gives position and number of the tables. All have the
same size, (control colours offset - language tables offset) / count. A table is:
16-bit language number (1033 is English), 32-bit dialog offset, 32-bit
right-to-left flag, then string offsets of 32 bits. String n is at byte 10 + 4n.
Its value is a normal string offset; -1 or 0 is empty.

DECISION: use the table for 1033 if there is one, else the first. If n is outside
the table, use the text `$(n)`. In compact layouts language strings do not occur
in paths; treat a negative offset as an empty string there.

### 5.6 Variables

| Number | 2.0b4p | 2.0b4 | 2.0rc1 to 2.25 | 2.26 on, fork, 3.x |
|---|---|---|---|---|
| 0-9 | 0-9 | 0-9 | 0-9 | 0-9 |
| 10-19 | R0-R9 | R0-R9 | R0-R9 | R0-R9 |
| 20 | CMDLINE | CMDLINE | CMDLINE | CMDLINE |
| 21 | INSTDIR | INSTDIR | INSTDIR | INSTDIR |
| 22 | OUTDIR | OUTDIR | OUTDIR | OUTDIR |
| 23 | EXEDIR | EXEDIR | EXEDIR | EXEDIR |
| 24 | LANGUAGE | LANGUAGE | LANGUAGE | LANGUAGE |
| 25 | PLUGINSDIR | TEMP | TEMP | TEMP |
| 26 | PROGRAMFILES | _CLICK | PLUGINSDIR | PLUGINSDIR |
| 27 | SMPROGRAMS | PLUGINSDIR | HWNDPARENT | EXEPATH |
| 28 | SMSTARTUP | PROGRAMFILES | _CLICK | EXEFILE |
| 29 | DESKTOP | SMPROGRAMS | _OUTDIR, not in 2.0 | HWNDPARENT |
| 30 | STARTMENU | SMSTARTUP | the author's | _CLICK |
| 31 | QUICKLAUNCH | DESKTOP | " | _OUTDIR |
| 32 | TEMP | STARTMENU | " | the author's |
| 33 | WINDIR | QUICKLAUNCH | " | " |
| 34 | SYSDIR | WINDIR | " | " |
| 35 | HWNDPARENT | SYSDIR | " | " |
| 36 | - | HWNDPARENT | " | " |

2.25 and 2.26 cannot be told apart by structure. DECISION: from 2.0rc1 on, write
numbers of 27 and above as `V` and the number, for example `$V32`. The names of
the author's variables are not stored.

### 5.7 Shell folders

The first byte is the folder for the current user, the second for all users, both
as Windows folder numbers (CSIDL). DECISION: name the folder by the first byte;
if it is not in the table, by the second; otherwise `CSIDL` and two hexadecimal
digits.

| Bytes, hex | Name | Bytes | Name |
|---|---|---|---|
| 24 24 | WINDIR | 13 13 | NETHOOD |
| 25 25 | SYSDIR | 14 14 | FONTS |
| 02 17 | SMPROGRAMS | 15 2D | TEMPLATES |
| 07 18 | SMSTARTUP | 1A 23 | APPDATA |
| 10 19 | DESKTOP | 1C 1C, 1C 23 | LOCALAPPDATA |
| 0B 16 | STARTMENU | 1B 1B | PRINTHOOD |
| 1A 1A; 1A 04 in 2.0 | QUICKLAUNCH | 20 20 | INTERNET_CACHE |
| 05 2E | DOCUMENTS | 21 21 | COOKIES |
| 09 09 | SENDTO | 22 22 | HISTORY |
| 08 08 | RECENT | 28 28 | PROFILE |
| 06 1F | FAVORITES | 30 2F | ADMINTOOLS |
| 0D 35 | MUSIC | 38 38 | RESOURCES |
| 27 36 | PICTURES | 39 39 | RESOURCES_LOCALIZED |
| 0E 37 | VIDEOS | 3B 3B | CDBURN_AREA |
| 26 26 | PROGRAMFILES, before 2.26 | 2B 2B | COMMONFILES, before 2.26 |

Test QUICKLAUNCH before APPDATA. 2.0rc1 differs: second byte 04 is QUICKLAUNCH, 0A
COMMONFILES, 03 PROGRAMFILES.

**First byte with bit 7 set** (2.26 on): not a folder number. Its low 6 bits are a
string offset, of the name of a registry value; bit 6 asks for the 64-bit view.
The second byte is the string offset of a fallback. Value name `ProgramFilesDir`
is PROGRAMFILES, `CommonFilesDir` is COMMONFILES; append `64` if bit 6 is set.
Both are among the first strings of every such installer. For another value name use
it as it is.

## 6. Files

### 6.1 The File entry

| Parameter | 1.1 to 1.5 | 1.7 to 3.x |
|---|---|---|
| 1 | overwrite mode in the low 3 bits; message box flags above | same |
| 2 | name string | same |
| 3 | data offset | same |
| 4 | **high** half of the time | **low** half |
| 5 | **low** half | **high** half |
| 6 | - | text for skipped files, from 2.0b0 |

The time is a Windows FILETIME: 100-nanosecond steps from 1601-01-01, UTC. It is
absent if both halves are FFFFFFFF or both are 0. From 1980 to 2100 the high half
is between 01A8xxxx and 022Fxxxx. File attributes are separate instructions (opcode 10 in
block table layouts); DECISION: ignore them.

**Netscape plug-ins** (opcode 7 in 1.1, 9 in 1.2 and 1.3): parameter 1 name, 2 not
0 for removal, 3 data offset, 4 and 5 the time as above. DECISION: if parameter 2
is 0, deliver the file as `$NETSCAPE_PLUGINS/` and the name. (Source)

### 6.2 Paths

The instructions are not executed. DECISION: go through all entries once, from the
first to the last, ignoring jumps, calls and sections, and keep a current output
folder. It starts as `$INSTDIR`. In a string, write a variable or shell folder as
`$` and its name.

- "Set output folder" sets it to the expanded string. An empty string means
  `$INSTDIR`. In the string `$OUTDIR` stands for the folder up to now.
- Block table layouts only: "assign a variable" with a value of exactly `$OUTDIR`
  stores the current folder under that variable. If a later output folder begins with
  that variable, put the stored folder in its place. The compiler produces this for
  recursive `File /r` and around plug-in calls, with the variable `$_OUTDIR`.
- "Create folder" changes nothing. DECISION: do not list empty folders.
- A File name is relative to the current folder, unless it is absolute: a leading
  variable or shell folder followed by `\`, a drive letter with `:`, or `\\`.

Then turn `\` into `/`, drop empty and `.` components, remove a leading
`$INSTDIR/`, and pass the path through the sanitising function of the crate, which
deals with `..`, drive letters and control characters. Other variables stay as
folder names: `$PLUGINSDIR/System.dll`, `$SMPROGRAMS/Vector/a.txt`, `$1/out_ramp.dll`.
This gives the names that 7-Zip shows.

DECISION on repeats: one path with the same data offset is delivered once, at its
first place. The same path with different data offsets is legal (two versions of a file
for two systems); deliver all, in order, with the same path. Compare paths exactly.

`$PLUGINSDIR` holds plug-ins and pictures of the installer itself. Deliver them;
they are often the interesting part.

## 7. The uninstaller

An uninstaller is the same stub with other icons and with its own first header and
script header, whose uninstaller flag is set. The installer stores only what
differs. DECISION: rebuild it and deliver it as a member, without a time.

1. Take the first **base** bytes of the installer.
2. Patch the icons as described below.
3. Append the contents of the uninstaller item, which begins with a first header.
   Nothing is changed in it; its checksum was computed for the result.

Where the two items are:

- **1.1**: at the data offset stands a bare 32-bit number, the file position of the
  icon, not an item. The icon item follows, 734 decoded bytes in 1.1o, and then the
  uninstaller item. Write the icon at that position.
- **1.2 to 1.7**: at the data offset is the icon item, 744 decoded bytes. Write it at
  the icon position of the fixed structure. The uninstaller item is the next one.
- **1.96 to 2.0a1**: the same, with the length in the fixed structure. If the icon
  position is 0, do not patch.
- **2.0a2 to 2.0a7** ("list"): the item at the data offset is an icon block: a 32-bit
  count, then that many of: 32-bit length, 32-bit file position, the bytes. Write each
  at its position. The uninstaller item is the next one.
- **2.0b0 on** ("records"): the same without the count; a length of 0 ends the list.
- **2.0b4**: data offset and icon block size are the **last two words of the fixed
  structure**, just before the pages.
- **2.0rc1 on**: data offset and icon block size are parameters 2 and 3 of the
  instruction.
- **3.08 on, uninstaller signed at build time** (`!uninstfinalize`): the icon block size
  is 0, and the item at the data offset is the **complete** uninstaller. Deliver it as
  it is. (Crafted)

The name is in the fixed structure up to 1.7 (one uninstaller, present if the data
offset is not -1), and later the first parameter of the "write uninstaller" entry.
There can be several such entries. A name without a leading variable or drive is
relative to `$INSTDIR`, not to the output folder.

DECISION: check that the data offset is in the item chain, that an icon block has the
stated size, that a complete uninstaller begins with `MZ`, and that no patch goes
beyond base. If a check fails, skip the uninstaller and report it. If its own first
header is not at base in the result, deliver it with a warning.

An uninstaller file, found alone or rebuilt, is not opened as an installer (`README.md`
section 3).

## 8. Unnamed items

If no layout fits, deliver every item of the chain. DECISION: the names are `data/`
and the number of the item from 1, with at least 4 digits and the ending `.bin`:
`data/0001.bin`. Note that the script header was not understood. Leave out items of
length 0. This also applies when the script header is lost.

## 9. Worked example

A script that sets the output folder to `$INSTDIR` and extracts `r.txt`, built with
makensis 3.11, raw deflate, non-solid (Crafted). Base is 18800h, the script header has
3,850 bytes. It begins:

| Offset | Bytes | Meaning |
|---|---|---|
| 0 | `00 00 00 80` | flags |
| 4 | `2C 01 00 00` `02 00 00 00` | pages at 300, 2 |
| 12 | `AC 01 00 00` `01 00 00 00` | sections at 428, 1 |
| 20 | `C4 09 00 00` `03 00 00 00` | entries at 2,500, 3 |
| 28 | `18 0A 00 00` `00 00 00 00` | strings at 2,584 |
| 36 | `44 0E 00 00` `01 00 00 00` | language tables at 3,652, 1 |
| 44 | `0A 0F 00 00` `00 00 00 00` | control colours at 3,850, 0 |
| 52 | 16 zero bytes | font, data |

Tests: 300 + 2 x 64 = 428; 2,500 + 3 x 28 = 2,584. A section has 2,500 - 428 = 2,072
bytes. The strings begin with `00 00`, so they are UTF-16.

The entries, as signed words:

| Entry | Words | Meaning |
|---|---|---|
| 0 | 11, 71, 1, 0, 0, 0, 0 | set the output folder to string 71 |
| 1 | 20, 83886224, 74, 0, -59189760, 31299559, -37 | File: name 74, data offset 0, time |
| 2 | 1, 0, 0, 0, 0, 0, 0 | return |

The strings, by offset in units:

| Offset | Units | Text |
|---|---|---|
| 1 | | `ProgramFilesDir` |
| 17 | | `CommonFilesDir` |
| 32 | | `C:\Program Files` |
| 49 | 0002 2081 | shell folder, first byte 81h: value name at 1, fallback at 20h = 32: `$PROGRAMFILES` |
| 52 | 0002 2081, then text | `$PROGRAMFILES\Common Files` |
| 68 | 0002 3491 | value name at 11h = 17, fallback at 34h = 52: `$COMMONFILES` |
| 71 | 0003 8095 | variable 15h = 21: `$INSTDIR` |
| 74 | | `r.txt` |

The path is `r.txt`. The data area begins at base + 28 + 4 + 2AAh; its first item is
the deflate vector of `README.md` section 12.2. The file is 101,084 bytes long, which
is base + the total of 2DCh, and its last 4 bytes, `23 ED 53 62`, are the checksum
6253ED23h.

The language table at 3,652 begins `09 04`, 1033, `00 00 00 00`, `00 00 00 00`, then
the string offsets `50 00 00 00`, `70 00 00 00` and so on, 198 bytes in all.

Escape codes in other files:

| File | String bytes | Text |
|---|---|---|
| 2.0b1, `2003-03-01-65682` | `F1 00` | `$INSTDIR` |
| | `F5 5C 78 70 2D 41 6E 74 69 53 70 79 00` | `$PROGRAMFILES\xp-AntiSpy` |
| 1.96, `2002-03-25-499872` | `F7 5C 4E 53 49 53 00` | `$SMPROGRAMS\NSIS` |
| 2.0b4p, `2003-08-12-159428` | `FD 1A F0 5C ...` | `$PLUGINSDIR\...` |
| 2.46 fork, `2013-01-05-666192` | units E001 8013 | `$R9` |
| | units E002 1181 | `$PROGRAMFILES` |
