# The ARC archive family (ARC, PKARC/PKPAK, PAK, Spark)

This document describes the archive format introduced by System Enhancement
Associates' ARC in 1985 and everything that later grew out of it, in enough
detail to write a reader without looking at other source code:

- ARC 1 to 7 (MS-DOS, OS/2, Unix, CP/M `.ark`; `.arc`),
- PKARC and PKPAK (same extension, one more method, comments),
- NoGate PAK 1.x and 2.x (`.pak`, also `.sdn`; two more methods, records
  after the end mark),
- Spark and its relatives on RISC OS (`.arc`, `.spk`),
- self-extracting archives, garbled archives, and the Macintosh variant.

The test archives named in section 13 are in `testdata/arc/` of this
repository.

## 1. How to read this document

### 1.1 Evidence labels

- **VERIFIED**: decoded by a throwaway decoder written from this text, on
  real archives from old CD-ROMs and FTP mirrors, with the member's stored
  CRC-16 and size matching.
- **SOURCE-ONLY**: taken from an open source decoder or a public document;
  no real file was available to check it.
- **DECISION**: the sources differ or are silent, or real files need a
  choice. The number refers to section 14.

Unlabelled statements in sections 2 to 9 are VERIFIED unless their section
says otherwise. Section 12 gives the counts.

### 1.2 Numbers and bit order

Numbers are decimal; `1A` in code type is a byte in hexadecimal. All
multi-byte integers are **little-endian** and unsigned unless stated.

Two bit orders occur, and each method names its own:

- **low-bit-first**: the first bit of the stream is the least significant
  bit of the first byte. A field of n bits has its first bit as its least
  significant bit. Prefix codes are written in this text with the first bit
  read on the left.
- **high-bit-first**: the first bit of the stream is the most significant
  bit of the first byte, and the first bit of a field is its most
  significant bit.

### 1.3 Contract of a decoder

A decoder receives the **packed data** P (exactly the packed size of the
member) and the **unpacked size** U from the header. It returns
U bytes whose CRC equals the stored one, or an error. It never reads beyond
P. Methods 4, 10 and 11 have their own end symbol; the others end with P.
If a decoder yields more than U bytes, stop and report an error. If it yields
fewer and the CRC matches, accept them (DECISION 13); otherwise it is an
error.

## 2. Archive structure

An archive is a sequence of **members**, each a header followed directly by
its packed data, closed by an **end mark**. There is no index and no archive
header: listing means walking from header to header.

| Offset | Size | Field |
|--:|--:|---|
| 0 | 1 | mark, always `1A` |
| 1 | 1 | method (section 3) |
| 2 | 13 | name, terminated by a zero byte |
| 15 | 4 | packed size |
| 19 | 2 | date, MS-DOS format |
| 21 | 2 | time, MS-DOS format |
| 23 | 2 | CRC-16 of the unpacked data |
| 25 | 4 | unpacked size; **absent for method 1** |
| 29 | 12 | only if bit 7 of the method is set: RISC OS attributes (section 7) |

The header is thus 29 bytes; 25 for method 1; 41 for a RISC OS member; 37
for RISC OS method `81` (SOURCE-ONLY, by the same rule). The data follows,
and the next header follows the data with no padding. For method 1 the
unpacked size is the packed size.

**End mark**: `1A` followed by a byte whose low seven bits are zero: `1A 00`
or, on RISC OS, `1A 80`. It has no further fields. RISC OS archives end
with either one (297 with `80`, 72 with `00` at the top level).

**End of a subdirectory**: `1A 1F` (section 6).

An archive holding nothing but an end mark is a valid empty archive, but far
too weak to detect (section 10).

### 2.1 Name

The bytes after the terminating zero are garbage from the encoder's buffer
and must be ignored. No file without a terminator was found in about 3,700
archives; accept all 13 bytes if there is none.

Names are MS-DOS 8.3 names without drive or directory. Decode as code page
437 (DECISION 1). Exceptions seen:

- archives made on CP/M (`.ark`) may contain `/` as an ordinary character
  (`PAR/SER.SRT`), and characters of the extension with bit 7 set (a CP/M
  file attribute, e.g. `PACK.DO` + `C3`);
- RISC OS names: section 7.

`/`, `\` and `:` in a name are never separators.

### 2.2 Date and time

Local time, zone unknown. Date: bits 0 to 4 day (1 to 31), 5 to 8 month
(1 to 12), 9 to 15 year − 1980. Time: bits 0 to 4 seconds / 2, 5 to 10
minutes, 11 to 15 hours. Date 0 (61 members) means "no date". Invalid
values must be treated as absent, not as an error.

### 2.3 CRC

CRC-16 with the reflected polynomial `A001` (0x8005 in normal form),
initial value 0, no final inversion: the CRC of LHA and ZOO. Check value of
the nine ASCII digits "123456789": `BB3D`. It covers the unpacked data,
after all steps including run-length expansion.

Some writers store 0 for a member whose CRC is not 0 (the stored members
of several `INSTALL.OLB` files). Report these as an ordinary mismatch.

### 2.4 After the end mark

Anything may follow: nothing; PAK records (section 5); PKARC comments
(section 4); padding to a block boundary with `00` or `1A`; advertising
text ("Thank you for using PKWARE!"); rubbish of a transfer. Unknown
trailing bytes are never an error.

## 3. Methods

| Method | Name | Written by | Steps to decode | Section |
|--:|---|---|---|---|
| 0 | end mark | | | 2 |
| 1 | stored, old header | ARC before 1.0 | copy | 2 |
| 2 | stored | all | copy | 2 |
| 3 | packed | all | run-length | 3.1 |
| 4 | squeezed | ARC to 5; CP/M | Huffman, then run-length | 3.2 |
| 5 | crunched, 12 bits | ARC 4.0 | hashed LZW | 3.3 |
| 6 | crunched, 12 bits | ARC 4.1 | hashed LZW, then run-length | 3.3 |
| 7 | crunched, other hash | one internal version | hashed LZW, then run-length | 3.3 |
| 8 | crunched, variable | ARC 5 on, all | LZW, then run-length | 3.4 |
| 9 | squashed | PKARC, PKPAK, PAK | LZW, 13 bits | 3.5 |
| 10 | crushed | PAK 1.x, 2.x | LZW with replacement, then run-length | 3.7 |
| 10 | trimmed | ARC 7 | LZ77 with adaptive Huffman, then run-length | 3.8 |
| 11 | distilled | PAK 2.x | LZ77 with Huffman | 3.9 |
| 20, 21, 22 | information items | ARC 6 and 7 | not files | 6 |
| 30, 31 | subdirectory, its end | ARC 6 and 7 | | 6 |
| 127 | compressed | Spark, only as `FF` | LZW, up to 16 bits | 3.6 |

RISC OS writes each of these with bit 7 set (`82`, `83`, `84`, `88`, `89`,
`FF` seen); the low seven bits give the method. Two different methods share
number 10; section 3.10 tells how to separate them. Any other number is an
unsupported member: skip it by its packed size.

### 3.1 Run-length coding (method 3, and the last step of 4, 6, 7, 8, 10)

State: a remembered byte R, 0 at the start. Read a byte b:

- b is not `90`: output b; R becomes b.
- b is `90`: read a count byte n.
  - n = 0: output one byte `90`. R does **not** change (DECISION 2).
  - n > 0: output R another n − 1 times. (The first of the n equal bytes was
    already output as a plain byte.) n = 1 outputs nothing.

If the input ends directly after a `90`, ignore that byte.

Encoders use runs of 4 or more, but n = 2 and 3 occur in real files.
Expansion is at most 254 output bytes for two input bytes.

| Input | Output |
|---|---|
| `41 42 2D 90 0C 90 00 41` | `41 42`, twelve `2D`, `90 41` |
| `41 90 01` | `41` |
| `90 03 41 90` | `00 00 41` |
| `41 90 00 41 90 03 42` | `41 90 41 41 41 42` |
| `90 00 90 03` | `90 00 00` (DECISION 2) |

### 3.2 Squeezed (method 4)

Low-bit-first. The data starts with a 16-bit **node count** N, then N nodes
of two **signed** 16-bit values each: the node to go to on bit 0 and on
bit 1. Codes follow directly after the table.

- A value v of 0 or more is the index of another node; it must be below N.
- A negative value is a leaf. Its symbol is −v − 1: 0 to 255 are bytes, 256
  is the end of the data. Larger symbols are an error.

For each symbol start at node 0 and take one bit per step. The bytes
produced before the end symbol go through the run-length step.

N is at most 256. N = 0 means empty output (SOURCE-ONLY). A file of one
symbol only (empty input) gets one node whose two values are both the end
symbol: `01 00 FF FE FF FE 01`.

Bits after the end symbol are ignored; several real encoders leave a spare
byte or more. This is the same tree that CP/M's SQ/USQ program uses,
without that program's file header.

*Worked example.* 26 bytes "ABABABABA", twelve "-", `90`, "ABAB" (called
**S1** below; CRC `53DD`) become after run-length packing `41 42 41 42 41 42
41 42 41 2D 90 0C 90 00 41 42 41 42`, and squeezed:

```
06 00  be ff 01 00  bd ff 02 00  03 00 04 00  d2 ff ff fe  6f ff 05 00
ff ff f3 ff  92 64 ee df 93 16
```

Six nodes. Node 0: bit 0 is `FFBE` = −66, symbol 65; bit 1 goes to node 1.
Node 1: −67 is symbol 66; or node 2. Node 2: node 3 or node 4. Node 3: 45,
or 256 (`FEFF` = −257). Node 4: 144, or node 5. Node 5: 0, or 12. The data
byte `92` is read as 0, 1 0, 0, 1 0, 0, 1...: "A", "B", "A", "B", "A".

### 3.3 Crunched with a hash table (methods 5, 6, 7)

LZW with 12-bit codes from the first to the last, where **the code of a
string is the position it received in a 4,096-slot hash table**. The table
is never emptied. Bits are **high-bit-first**: three bytes hold two codes,
the first code in byte 0 and the upper half of byte 1. The number of codes
is packed size × 2 div 3; a left-over half byte is ignored.

Methods 6 and 7 are followed by the run-length step, method 5 is not.
Methods 5 and 6 use hash A, method 7 uses hash B.

**An entry** consists of a prefix (a slot number, or `FFFF` for "none"), a
byte, a used mark, and a link (the next slot of a collision chain; 0 means
none).

**Adding (prefix p, byte c).** Let k = (p + c) mod 65,536.

- Hash A: k' = k with bit 11 (value `0800`) set; h = (k' × k' div 64) mod
  4,096. The square needs 32 **unsigned** bits.
- Hash B: h = (k × 15,073) mod 4,096.

Then:

1. If slot h is unused, the entry goes there.
2. Otherwise follow the links from h to the last slot e of the chain (the
   one whose link is 0). Start at slot (e + 101) mod 4,096 and go up one
   slot at a time, wrapping from 4,095 to 0, until an unused slot q is
   found. Set the link of e to q. The entry goes to q.

The new entry is marked used and its link is set to 0. (Slot 0 is taken by
the initial entries, so 0 is safe as "none".)

**Initial table**: add (none, 0), (none, 1), ... (none, 255) in that order.
3,840 slots remain free. Check values, slot in hexadecimal:

| Byte | 0 | 1 | 2 | 32 | 65 | 66 | 97 | 255 | CRC-16 of all 256 slots as 16-bit values |
|---|---|---|---|---|---|---|---|---|---|
| Hash A | 800 | 000 | 040 | 7CF | 0A5 | 082 | 890 | 370 | `FD8E` |
| Hash B | 51F | 000 | AE1 | 13F | 840 | 321 | 460 | B3E | `29A1` |

**Decoding.**

1. The first code must be one of the 256 initial slots. Output its byte.
   Remember the code as *previous* and the byte as *first*.
2. For each further code x: if slot x is used, the string is that entry's
   string (walk the prefixes to the entry without prefix, reverse). If slot
   x is unused, the string is the string of *previous* followed by *first*.
   Output the string; *first* becomes its first byte.
3. If fewer than 3,840 entries have been added since the start, add
   (*previous*, *first*). Once the table is full it stays as it is.
4. *previous* becomes x.

After step 3 in the unused case the added entry should have landed in slot
x; in damaged data it may not, and *previous* then names an unused slot.
The next string built from it is meaningless. Treat a prefix walk that
meets an unused slot as damaged data.

*Worked example* (method 6, S1): `0A 50 82 D6 69 8B 37 7B 1E 4F F2 C1 4F F8
00 03 80`. Codes: `0A5` = "A", `082` = "B", `D66`, `98B`, `377`, `B1E`,
`4FF`, `2C1`, `4FF`, `800`, `038`. `D66` is where ("A", "B") went; `98B` is
unused when it arrives, so it is "AB" + "A". `800` is byte 0.

Method 7, S1: `84 03 21 E4 2F 23 D2 2E AC 3A F7 AB 3A F5 1F 9C 50`.

Method 5, "the cat sat on the mat; the cat sat on the hat." (called **T**
below; 47 bytes, CRC `4EEE`):

```
d8 ea 65 99 c7 cf 91 68 90 d8 e7 cf d4 b5 20 7c fc 3d bf 97 cf c0 6b 08
bb 65 20 eb 41 6b 19 dd 0c e4 0b ae c8 91 e8 20 fb 08 a6 55 20 b5 f0
```

Evidence: method 6 VERIFIED on 1,169 members, 214 of which filled the table;
method 5 on one. Method 7 is SOURCE-ONLY (it seems never to have left its
authors), but the vectors above and `crunched.arc` decode in `lsar`.

### 3.4 Crunched, variable width (method 8)

The first data byte is the maximum code width and is always 12 (`0C`) in all
12,000 members seen; reject other values (DECISION 3). The rest is a
**Unix `compress` data stream in block mode with a maximum of 12 bits,
without the three-byte `1F 9D` header**: exactly sections 4 to 12 of
`docs/compress/format.md`. In short:

- low-bit-first codes, 9 bits at first; codes 0 to 255 are bytes, 256 empties
  the table, new entries start at 257;
- the width grows when the decoder's next free entry no longer fits the
  current width, up to 12; a full table stays as it is until a 256;
- codes are written in groups of eight: when the width changes, and after a
  256, the rest of the current group (counted from the last such point) is
  padding and is skipped;
- there is no end code. When fewer bits than one code are left, stop.

The result goes through the run-length step. A member of packed size 0 has
no width byte and is empty.

S1 packs to `0C 41 84 04 1C 28 B0 05 24 06 90 00 10 04` (codes 65, 66, 257,
259, 258, 45, 144, 12, 144, 0, 260).

### 3.5 Squashed (method 9)

The same stream with a maximum width of **13** bits, **no** width byte and
**no** run-length step. S1 packs to `41 84 04 1C 28 B0 85 C1 83 08 0D 42 22
08` (codes 65, 66, 257, 259, 258, 45, 262, 263, 264, 262, 144, 260).

### 3.6 Spark compressed (method `FF`)

The first byte gives the maximum width: `0C`, `0D`, `0E`, `0F` and `10` occur
(12 to 16 bits). It is the third byte of a `.Z` header, but Spark leaves
the block mode bit clear although the stream **is** in block mode. Take the
low five bits as the width, accept 9 to 16, and always use block mode. The
rest is the compress stream. No run-length step.

S1 packs to `10` followed by the bytes given for method 9.

### 3.7 Crushed (method 10 of PAK)

LZW with 8,192 entries, codes that grow from very short, two code formats,
and replacement of rarely used entries once the table is full. Low-bit-first.
Its output goes through the run-length step.

**Symbols.** 0 to 255 are bytes, 256 is the end, 257 to 8,191 are table
entries (prefix symbol, byte).

**State at the start**: number of symbols C = 257; previous symbol none;
code width w = 1; format *flagged*; growth limit G = 2; a ring of 500 marks,
all clear, with its position at 0; the count of set marks M = 0; the
replacement cursor at 257; a **use counter** for every symbol, all 0.

**Reading a symbol.**

- Format *flagged*: read one bit. If 1, read w bits; the symbol is that
  number + 256. If 0, read 8 bits; the symbol is that byte.
- Format *uniform*: read w bits. If the number is below 256, invert its low
  eight bits (XOR with 255). The symbol is the result.

**For every symbol s, in this order:**

1. If s is 256, the data ends.
2. Set the use counters of s and of all its prefixes, down to the single
   byte, to 4. (Skip this if s equals C, an entry that does not exist yet.)
3. Clear the ring mark at the ring position (reducing M if it was set), set
   it if s is above 256 (increasing M), advance the position, wrapping from
   499 to 0.
4. The format for the *next* symbol is *flagged* if M is below 375,
   otherwise *uniform*. Only if this changes the format, set G to 2^w, less
   256 when the new format is *uniform*. (The result may be 0 or negative.)
5. Update the table. For the very first symbol do nothing, except that s
   must be below C. Otherwise the new entry is (previous symbol, first byte
   of the string of s):
   - **C below 8,192**: s must be at most C. The entry becomes symbol C with
     use counter 2; C grows by 1. If s equals C (before growing), the first
     byte is that of the previous symbol's string.
   - **C equal to 8,192**: s must be below 8,192. Find a victim: move the
     cursor up by one (from 8,191 to 257); if the use counter there is lower
     than any seen in this search, that symbol is the victim so far; then
     subtract 1 from this counter. End the search if the counter is now 0,
     or if the cursor is back where this search began; else repeat. The
     cursor stays where the search ended. The victim receives the new entry
     and use counter 2.
6. s becomes the previous symbol.
7. Output the string of s (taken **after** step 5).
8. If C − 257 is at least G: w grows by 1 and G becomes 2^w, less 256 in
   format *uniform*. At most one step per symbol.

With these rules w never exceeds 13. In format *flagged* the symbol can
reach 8,447 at that width: anything from 8,192 up is an error.

After a replacement the entries that had the victim as prefix now continue
from the new entry. This is intended; the encoder does the same.

*Worked example.* S1 after run-length packing: `82 08 FD 6A 01 89 01 24 80
14 00`. Bits in reading order:

| Bits | w | Symbol | C before |
|---|--:|---|--:|
| `0` `10000010` | 1 | 65 "A" | 257 |
| `0` `01000010` | 1 | 66 "B"; entry 257 = "AB" | 257 |
| `1` `1` | 1 | 257; entry 258 = "BA" | 258 |
| `1` `11` | 2 | 3 + 256 = 259 = C: "AB" + "A" | 259 |
| `1` `01` | 2 | 258 "BA" | 260 |
| `0` `10110100` | 3 | 45 | 261 |
| `0` `00001001` | 3 | 144 | 262 |
| `0` `00110000` | 3 | 12 | 263 |
| `0` `00001001` | 3 | 144 | 264 |
| `0` `00000000` | 4 | 0 | 265 |
| `1` `0010` | 4 | 260 "ABAB" | 266 |
| `1` `0000` | 4 | 256, end | |

The first growth: once entries 257 and 258 exist, C − 257 is 2 and reaches
G = 2, so w becomes 2 (and G 4) before 259 is read. The next one follows the
symbol 258, with C − 257 = 4.

`crushed.pak` exercises 33,291 replacements and 5 changes of format.

### 3.8 Trimmed (method 10 of ARC 7)

LHarc's "-lh1-" method with small changes. High-bit-first. Follow
`docs/lha/methods.md` section 5 for the adaptive code (314 symbols, initial
tree, update and rebuild: identical) and for the fixed distance code
(identical), with these differences:

| | "-lh1-" | trimmed |
|---|---|---|
| Symbol 256 | match of length 3 | **end of the data** |
| Symbols 257 to 313 | lengths 4 to 60 | lengths **3 to 59** (symbol − 254) |
| Window | 4,096 bytes, starts as `20` | 4,096 bytes, starts as `00` (DECISION 4) |
| End | after U bytes | at symbol 256 |
| Afterwards | nothing | run-length step (3.1) |

The adaptive code is updated for the end symbol's predecessors only; what
happens after symbol 256 does not matter. U is the size after the
run-length step, so it cannot end the LZ stage.

S1 packs to `E6 F3 A4 40 3B 91 CC C6 0E 32 38 13 18`: 65, 66, match (length
7, distance 2), 45, 144, 12, 144, 0, match (4, 10), end. T packs to
`00 FA 7C 75 9E FF 6E 2E 17 FE 34 07 FB FD 5C 8E 07 7E 70 2D F1 E3 C1 13 21
7C 4B 36 F7 51 80`: "the cat s", (3, 4), "on ", (4, 15), "mat;", (5, 9),
(15, 24), "hat.", end.

### 3.9 Distilled (method 11)

LZ77 with one Huffman code for bytes and lengths, stored as a table.
Low-bit-first. No run-length step.

**Header**: 16-bit entry count N (even, 2 to 628); one byte w, the width of
an entry (9 and 10 seen; accept 1 to 12); then N entries of w bits each,
packed low-bit-first without padding. The codes follow directly after the
last entry in the same bit stream.

**Codes.** The entries form pairs at even positions. Start at the pair at
position N − 2. Read a bit b and take entry (position + b), value v:

- v below N: v is the position of the next pair (must be even and at most
  N − 2);
- otherwise the symbol is v − N.

Symbols 0 to 255 are bytes; 256 ends the data; 257 to 314 are matches of
length symbol − 254 (3 to 60). Higher symbols are an error.

**Distance.** After a match symbol comes one of 64 **slots** with this fixed
prefix code (first bit on the left; it is not the code of "-lh1-", though
its lengths are the same):

| Slots | Codes |
|---|---|
| 0 to 3 | `000` `0100` `0010` `0011` |
| 4 to 11 | `10000` `01100` `01010` `01110` `10001` `01101` `01011` `01111` |
| 12 to 17 | `101000` `100100` `101100` `101010` `100110` `101110` |
| 18 to 23 | `101001` `100101` `101101` `101011` `100111` `101111` |
| 24 to 29 | `1100000` `1110000` `1101000` `1100100` `1110100` `1101100` |
| 30 to 35 | `1100010` `1110010` `1101010` `1100110` `1110110` `1101110` |
| 36 to 41 | `1100001` `1110001` `1101001` `1100101` `1110101` `1101101` |
| 42 to 47 | `1100011` `1110011` `1101011` `1100111` `1110111` `1101111` |
| 48 to 51 | `11110000` `11111000` `11110100` `11111100` |
| 52 to 55 | `11110010` `11111010` `11110110` `11111110` |
| 56 to 59 | `11110001` `11111001` `11110101` `11111101` |
| 60 to 63 | `11110011` `11111011` `11110111` `11111111` |

(The code is complete. Its irregular order is what a canonical code looks
like when the bits after the length-determining prefix are read in reverse.)

Then x extra bits e follow, where x depends on the number of bytes produced
**before** this match:

| Bytes produced | 0 to 3 | 4 to 67 | 68 to 195 | 196 to 451 | 452 to 963 | 964 to 1,987 | 1,988 to 4,035 | 4,036 on |
|---|--:|--:|--:|--:|--:|--:|--:|--:|
| x | 0 | 1 | 2 | 3 | 4 | 5 | 6 | 7 |

The distance is slot × 2^x + e + 1, at most 8,192. Copy byte by byte; the
source may overlap the output.

**The window of 8,192 bytes initially holds spaces (`20`).** Encoders use
this: a distance beyond the start of the output yields spaces. 336 of the
1,095 verified members need it.

*Worked example.* " ABABABABA" (a space, then nine letters; CRC `056E`):

```
08 00 09 4a 10 a2 48 d2 50 00 00 02 3b 89
```

N = 8, w = 9, entries 74, 264, 40, 73, 269, 2, 0, 4 (72 bits). Codes from
`3B 89`: `110` = position 6, then 4, then 2, entry 40: symbol 32; `111`:
entry 73, symbol 65; `00`: entry 74, symbol 66; `10`: entry 269, symbol 261,
length 7. Three bytes have been produced, so x = 0; `0100` is slot 1,
distance 2. `01`: entry 264, symbol 256, end.

Three spaces followed by T (50 bytes, CRC `FB6A`) use the initial window:

```
1e 00 09 8b 18 35 8a 04 40 80 c7 90 06 fe 10 40 00 d3 07 03 49 86 3e 32
c9 12 68 90 04 0a 10 2c 38 c0 a0 40 c3 a2 f3 f3 b9 c9 2b 09 d5 01 f7 86
3f ee 11
```

Items: match (3, distance 1), "the cat s", (3, 4), "on", (5, 15), "mat;",
(20, 24), "hat.", end.

### 3.10 Method 10: crushed or trimmed

Nothing in the member tells the two apart. Hints:

- information items or subdirectories (methods 20 to 22, 30) in the archive:
  ARC 7, trimmed. No hint at all: try trimmed first;
- a non-empty PAK record list after the end mark, a method 11 member, or an
  extension `.pak` or `.sdn`: PAK, crushed.

The hints can fail (PAK 1.x writes no records; XARC self-extractors have
neither items nor PAK records). DECISION 5: decode with the hinted method; if it
fails or size or CRC do not match, decode with the other one; accept the one
whose size and CRC match. Of 7,655 verified members none matched under
both. If neither matches, report the hinted method's error.

## 4. PKARC and PKPAK comments

Comments lie after the end mark. The file ends with a trailer of 8 bytes:
`50 4B AA 55`, then the 32-bit file position D of a **descriptor**. Some
files have padding after the trailer (3 of 17 found), so search backwards
over at most the last 1,024 bytes (DECISION 6); the trailer must lie after
the end mark, and D must lie between the end of the end mark and the trailer.

The descriptor is a 32-byte record of which only the first and the fourth
byte matter:

- fourth byte `00`: there is an archive comment, in the 32 bytes **before**
  D (D − 32 must not lie before the end mark's end);
- first byte `01`: there are member comments: 32 bytes for each member in
  archive order, starting at D + 32.

`20` in these places means "none". The other two are arbitrary (`20 20 20
00`, `01 16 50 00`, `01 57 11 20` seen). Read no more member comments than
fit before the trailer. A comment is padded with spaces; strip those. Code
page 437.

Example (`tsqlpc10.arc`, end mark ending at 14,350): archive comment at
14,350 "On data transfer by Timo Salmi", descriptor `01 16 50 00` at
14,382, three member comments from 14,414, trailer at 14,510 holding 14,382.

## 5. PAK records after the end mark

PAK 2.x and some 1.x versions append records directly after `1A 00` (XARC 7
and PAK 1.51 append at least an empty list, `FE 00`):

| Offset | Size | Field |
|--:|--:|---|
| 0 | 1 | `FE` |
| 1 | 1 | record type; 0 ends the list and has no further fields |
| 2 | 2 | member number, counting from 1; 0 for the whole archive |
| 4 | 4 | length of the data |
| 8 | | data |

| Type | Meaning | Seen |
|--:|---|---|
| 0 | end (`FE 00`, two bytes) | 218 archives |
| 1 | remark (comment), CP437 text with CR LF lines | yes |
| 2 | path of the member: directory with backslashes, normally with one at each end (`\PCB\CT\FILES\`), often empty | yes |
| 3 | security envelope | yes, up to 854 bytes, never interpreted |
| 4 | error correction | never; the PAK manual reserves it |

A member's path is its directory: the full path is type 2 data + name. Strip
the leading and trailing backslash. For files saved with an absolute path it
exposes the author's disk layout, but PAK itself restores it when asked to;
DECISION 7: use it as the member's folder.

PAK numbers members by their position in the archive, all members counted.
Unknown types are skipped by their length. Stop at anything that is not
`FE`, or when a length goes beyond the file; this is not an error of the
archive.

`.sdn` files are ordinary PAK archives that carry a type 3 record.

The self-extractor of PAK 1.6 has a record of another kind **before** the
first member: `FE`, a one-byte length, that many bytes of text (152 bytes in
`PAK16.EXE`). One source reports the same short form after members in such
files (SOURCE-ONLY). A reader that scans for the first header (section 8)
needs nothing special.

## 6. Subdirectories and information items of ARC 6 and 7

**Method 30** is a subdirectory. Its header is an ordinary 29-byte header;
name is the directory's name, packed size covers all of its content, the CRC
is 0, the unpacked size is the sum of the sizes inside. The data is again a
sequence of members and ends with `1A 1F`, which lies inside the packed
size. Directories nest. Only this method opens a directory; `1A 1F` at the
top level ends the archive.

VERIFIED on `FUNHOUSE.ARC` (two directories of 28 members each, one level).

**Methods 20, 21, 22** are information about the archive (20), about the
member that follows (21), and about the operating system (22; never seen).
They have a normal 29-byte header with unpacked size 0, a valid CRC over
their data, and for 20 an empty name, for 21 the name of the member they
describe. The data is a list of items: 16-bit length including this 3-byte
item header, type byte, content (text, terminated by a zero byte; bytes
after it are garbage).

| Method | Item type | Meaning |
|--:|--:|---|
| 20 | 0 | description of the archive |
| 20 | 1 | program that created it ("ARC 7.12 by SEA, Inc.") |
| 20 | 2 | program that last changed it |
| 21 | 0 | description of the member |
| 21 | 1 | long name |
| 21 | 2 | additional times; layout unknown |
| 21 | 3 | icon |
| 21 | 4 | attributes; layout unknown |
| 21 | 5 | full path |

Types 0, 1 and 2 of method 20 and type 0 of method 21 are VERIFIED, the
others SOURCE-ONLY. Do not list these members as files. Use description as
comment and the long name in place of the short one (DECISION 8). Stop at an
item whose length is below 3 or goes beyond the data.

## 7. RISC OS archives (Spark)

Members with bit 7 of the method set carry three more 32-bit values at
offset 29 (25 for `81`): **load address**, **execution address**,
**attributes**. The CRC, sizes and methods are as above.

**File type and time.** If the upper 12 bits of the load address are `FFF`
(2,036 of 2,057 members), then:

- bits 8 to 19 are the file type (`FFF` text, `FFD` data, `FFB` BASIC,
  `FFA` module, `DDC` archive, ...);
- bits 0 to 7, followed by the 32 bits of the execution address, form a
  40-bit count of centiseconds since 1900-01-01 00:00 (UTC by RISC OS
  convention): load mod 256 × 2^32 + execution address.

This time is finer than the DOS date and should be preferred (DECISION 9).
Otherwise load and execution address are real addresses; use the DOS date.
Example: load `FFFDDC42`, execution `E73C3782`: type `DDC`,
1991-01-21 19:00:48.02 (the DOS fields `1635` `9818` say 19:00:48).

**Attributes**: bit 0 owner may read, 1 owner may write, 3 locked, 4 others
may read, 5 others may write. Higher bits were set in 5 members; ignore.

**Directories.** A directory is a member of method `82` with file type
`DDC` whose data begins with `1A`: the data is a complete nested archive
ending in `1A 80` or `1A 00`. The two conditions are both needed: three
members of other types whose data started with `1A` were plain files. An
empty member of type `DDC` was seen twice; treat it as an empty directory.
Directories nest (seven levels seen). The CRC of a directory is **not** to be
checked: 100 of 240 are 0, 134 wrong and 6 right.

A real archive stored in an archive has the same form as a directory. Spark
itself shows both the same way.

**Names** are at most 12 characters and use the RISC OS character set, which
is ISO 8859-1 with a different set in `80` to `9F`. Decode as ISO 8859-1
(DECISION 10; `A0`, hard space, is the common high character). `/` stands
for a dot of the original name in files moved from other systems and is part
of the name.

Members with and without bit 7 may be mixed in one archive.

SparkFS and ArcFS use other formats: a file starting with `Archive` + `00`
is ArcFS, not ARC.

## 8. Self-extracting archives

The archive follows the program unchanged. VERIFIED (all members decode):

| Program | Archive at | Relation to the program |
|---|--:|---|
| ARC 6.00, 6.01 | 7,746 | = end of the MZ image |
| ARC 6.02 | 7,716 or 7,726 | 480 bytes **before** the image end stated in the header |
| ARC 7.1x (XARC) | 9,935 to 10,141 | = image end; the archive usually starts with an information item (`1A 14`) |
| PAK 1.0; 1.51; 2.0 and 2.1; 2.5x | 16,252; 6,674; 8,601; 6,867 | = image end |
| PAK 1.6; 1.61 | 6,896; 6,899 | image end 6,744 + a text record of 152 or 155 bytes (section 5). Archives made with it start at 6,744 when they have no text |
| PKSFX 3.5; 3.6; 3.61 | 9,758; 13,160; 13,138 | = image end; once 482 zero bytes in between (`FLUSH.EXE`) |
| PKARC 1.0 (`.COM`) | 4,564 | COM program, no size information |
| PKX 34A20 (`.COM`) | 910 | COM program |
| ARC 5.20, 5.21 (`.COM`) | 831 or 841 | COM program that itself starts with `1A 03 EB 19`, imitating a header |
| ARC 5.1, 5.12 (`.COM`) | 3 | `E9 xx xx`, then members at once; the first, "* unpacker *", method 1, is the program and its CRC is wrong |

Some files carry two programs one after the other (`pbzpky12.exe`: a second
`MZ` image starts at the end of the first, and the archive at the end of the
second).

The end of the MZ image: 16-bit words at 2 (bytes used in the last block, 0
means 512) and 4 (number of 512-byte blocks); image end = blocks × 512 − 512
+ bytes used in the last block.

Search rule (DECISION 11): for a file starting `MZ` or `ZM`, test the
image end itself first, then every `1A` from 512 bytes before to 512 bytes
after it in rising order (a later start would lose the first members). If
another `MZ` stands exactly at the image end, repeat the search from there,
at most 4 times. For a `.com` file test the offsets 1 to 3 and then the first 16 KiB. Accept a
position only by the strong rule of section 10 with at least one real
member. Skip the member named "* unpacker *".

Files that start with `60 1A` are Atari ST programs; their packed archive
starts elsewhere and was not examined.

## 9. Garbled archives

ARC (option g), PKARC and PAK can encrypt: each packed byte is XORed with
the password's characters in turn, starting again with the first character
for each member. The header, sizes and the CRC of the clear data are not
changed, **and nothing marks the member**. PAK converts the password to
upper case.

A reader can only notice that decoding fails or the CRC is wrong. Report
such a member as damaged or possibly password-protected. VERIFIED on
`GRMRES35.ARC`, made by PAK 2: with the password `!@#$%^&*()` (known from the
specimen collection) all 37 members, 24 distilled and 13 crushed, decode with
correct CRC; without it none does. For ARC and PKARC the scheme is
SOURCE-ONLY.

A useful hint for the message: the archive's chain of headers is intact and
**every** member with packed data fails (DECISION 14).

## 10. Detection

### 10.1 The rule

There is no real magic number. `1A` + small byte is common in random data, so
**walk the chain**:

1. Byte 0 is `1A`; low seven bits of byte 1 are 1 to 11, 20 to 22, 30, or
   the byte is `FF`.
2. The name has a zero byte within 13 bytes, at least one character before
   it (except method 20 and, in practice, 22), and no control character
   below `20` in it.
3. The packed data lies within the file. For methods 1 and 2 (with or
   without bit 7) packed and unpacked size are equal. For the others the
   unpacked size is at most (packed size + 1) × 2^20. Method 8 and `88`
   data starts with `0C`; `FF` data with 9 to 16 in the low five bits. Do
   not test the date: ten sound archives have an impossible one in every
   member.
4. After the data comes another valid header or an end mark.

**Strong**: at least one member, and the walk reaches an end mark. **Weak**:
at least two members passed and then the file breaks off (a truncated or
damaged archive), or at least one passed and the file ends exactly there (an
end mark was lost) or goes on with a header whose data is cut off. Accept
strong always; accept weak only with a fitting extension (`.arc`, `.ark`,
`.pak`, `.spk`, `.sdn`). A lone end mark is never accepted. Bound the walk to
64 headers for detection; if all are good, accept.

Tested as written: of 3,640 archives starting with `1A`, 3,615 are strong,
12 weak and 13 (all damaged) are rejected. No strong or weak result among
some 17,000 other files, 2,700 of which start with `1A 01` (compiled
terminfo entries, the most common confusion).

Do **not** demand packed ≤ unpacked size: small members grow under methods
3, 4, 8 and 11 (11 seen).

One to three bytes before the first `1A` occur in `.com` self-extractors
only (section 8).

### 10.2 Telling neighbours apart

| Start of file | Format |
|---|---|
| `1A` + method, chain as above | this family |
| `41 72 43 01` ("ArC" + 1) | FreeArc (`src/formats/dos/freearc.rs`); also `.arc` |
| `50 41 43 4B` ("PACK") | Quake `.pak` (`src/formats/game/pak.rs`) |
| `41 72 63 68 69 76 65 00` ("Archive" + 0) | ArcFS (RISC OS) |
| `1B` + method, `1A` + same method at 59 | ArcMac (section 11) |
| `50 4B 03 04` | ZIP, sometimes misnamed `.arc` |
| other `.pak` | many unrelated game and program formats |

Of 200 files named `.pak` 53 were not NoGate archives. FreeArc files today
own the extension `.arc` in unretro: the content must decide first. An
extension must never be enough to choose this format.

## 11. ArcMac (Macintosh)

SOURCE-ONLY; no specimen. Each member starts with a 59-byte prefix, followed
by an ordinary header whose mark is `1A`:

| Offset | Size | Field |
|--:|--:|---|
| 0 | 1 | `1B` |
| 1 | 1 | method, repeated in the real header at 60 |
| 2 | 32 | name, zero-terminated, at most 31 characters, MacRoman |
| 34 | 4 | file type |
| 38 | 4 | creator |
| 42 | 2 | Finder flags, **big-endian** |
| 44 | 6 | rest of the Finder information (location, folder) |
| 50 | 4 | data fork length, little-endian |
| 54 | 4 | resource fork length, little-endian |
| 58 | 1 | padding |
| 59 | | ordinary header from its `1A` on |

The unpacked data is the data fork followed by the resource fork; their
lengths must add up to the unpacked size. The CRC covers both. The end mark
is `1B 00`. DECISION 12: recognising the format and reporting it as
unsupported is enough until a specimen turns up.

## 12. Evidence

Real members decoded with matching size and CRC, by the decoder written from
this text (about 3,700 archives, from CD-ROM and FTP collections):

| Method | Members | Example |
|---|--:|---|
| 1 | 0 | only "* unpacker *" in `arc512.com`, whose CRC is wrong; header size confirmed by the chain |
| 2, `82` | 853; 119 | all sets |
| 3, `83` | 543; 14 | `PAK16.ARC` |
| 4, `84` | 537; 4 | archives of 1985 to 1987 |
| 5 | 1 | an archive of 1985 |
| 6 | 1,169, 214 of them filled the table | archives of 1985 to 1987 |
| 7, `81`, `85`, `86` | 0 | vectors only |
| 8, `88` | 11,120; 955 | all sets; 1,179 with code 256 |
| 9, `89` | 303; 67 | `PK36.EXE` and others; 65 with code 256 |
| 10 crushed | 883, 48 with replacement, 127 with a change of format | `DEMO.PAK`: `DEMO.DWG` with 93,138 replacements and 222 changes of format |
| 10 trimmed | 6,772 | `ARCDOS.ARC` of ARC 7.12 |
| 11 | 1,095, 336 of them using the initial window | `IMDOC.PAK` |
| `FF` | 654 | 12, 13, 14 and 16 bits; 15 in the specimen collection |
| 20, 21 | 1,026; 9 | "From a Mid-America Digital CD-Rom" |
| 22 | 0 | |
| 30 | 2 | `FUNHOUSE.ARC` |
| Spark directories | 244 | |
| PKARC comments | 17 archives | `tsqlpc10.arc`, `tscdar10.arc`, `gtutl117.arc` |
| PAK records 0 to 3 | 218 archives | `TTMODEMS.PAK`, `sublim2.sdn` |

A curated set of 108 real archives was decoded as well: every member is right except the garbled ones, the
"* unpacker *" and "unpacker" pseudo members, and the three with a rounded
size. That set adds PAK 1.0 and 1.51, ARC 6.02, 7.0 and 7.1, and MacBinary
wrapped archives.

In the large set 30 members failed and 14 were cut off. They lie in files with other signs of
damage, or fail in `lsar` as well. Ten are stored members, most of them
with a stored CRC of 0.

## 13. Test archives

In `testdata/arc/`, made with a separate small encoder. S1 and T as above. All
members are dated 1993-01-01 12:00:00. "lsar" says whether `lsar -t` 1.10.7
accepts them.

| File | Content | lsar |
|---|---|---|
| `small.arc` (512 bytes) | T with methods 1, 2, 5; S1 with 3, 4, 6, 7, 8, 9 | all OK |
| `small.pak` (229) | S1 crushed (`CRUSHED.BIN`); T distilled (`DISTILL.TXT`); three spaces + T distilled (`SPACES.TXT`); records: remark "HELLO", path `\DIR\` for member 2, end | crushed OK; the distilled ones fail (bug) |
| `small7.arc` (231) | archive description "test archive"; S1 trimmed, `TRIMMED.BIN` with long name "Trimmed member.bin"; directory `DIR` with T trimmed (`INNER.TXT`) | not recognised (bug) |
| `small.spk` (261) | directory `Dir` with `Text` (T, `FF`, 16 bits, type `FFF`); `Data` (S1, `88`, type `FFD`); `Old` (T, `81`, type `FFF`) | OK but for `81`, whose header lsar takes as 41 bytes |
| `crunched.arc` (262,124) | the same 129,000 bytes, CRC `280E`, with methods 5, 6, 7; the table fills up | all OK |
| `crushed.pak` (62,346) | the same 129,000 bytes crushed; 33,291 replacements, 5 changes of format | OK, but sometimes crashes (section 15) |
| `trimmed.arc` (17,397) | 40,000 bytes of text, CRC `6949` | fails (bug) |
| `distilled.pak` (8,477) | 40 spaces and 20,000 bytes of text, CRC `487C`; uses the initial window | fails (bug) |

SHA-256 (first 16 digits): small.arc 2e82081f081bb497, small.pak
f1db4d83b4c165db, small7.arc f2e8b067879bdf07, small.spk d8077a4e82a7603e,
crunched.arc c5036916679b3981, crushed.pak e253fa8084422419, trimmed.arc
337956ee71134c97, distilled.pak bf6e026e2d9d6b74.

## 14. Safety requirements and decisions

### 14.1 Hostile input

1. Compute every position in 64 bits and check it against the file (and
   against the enclosing directory's data) before use. A packed size beyond
   the end: report the member as truncated, stop the walk.
2. Every header advances by at least 25 bytes, so the walk ends; limit the
   number of members by the reader's usual entry limit all the same.
3. Limit the nesting of directories (method 30, type `DDC`) by the reader's
   depth limit; do not recurse without one. A nested walk must not leave the
   packed data of its directory.
4. Never allocate the unpacked size from the header. Grow the output, and
   stop at the smaller of U and the reader's limit. Possible expansion per
   packed byte: run-length 128, applied on top of LZW it can exceed
   100,000.
5. The intermediate data between the first step and the run-length step must
   be limited too, or better streamed. It is at most 2 × U + 2 bytes for
   sensible encoders; a hostile stream such as repeated `90 01` pairs
   produces nothing and can be arbitrarily long, though never longer than
   the first step's own limits allow. Cap it at 2 × U + 4,096.
6. Squeezed: check node indices; stop a walk after N steps without a leaf.
7. Distilled: check that a pair position is even and at most N − 2; stop a
   walk after N div 2 steps; check N and w before reading the table.
8. Crushed: prefix chains can become **cycles** through replacement in
   hostile data. Limit every walk (use counters, first byte, output) to
   8,192 steps and report damage. The victim search is limited to one turn
   (7,935 steps) per symbol; with 9 bits per symbol this can cost some
   7,000 steps per packed byte, which is acceptable but should be counted
   in any time limit.
9. Crunched 5 to 7: the probe for a free slot is bounded because additions
   stop at 3,840; prefixes always refer to earlier entries unless
   *previous* names an unused slot (3.3); limit walks to 4,096 steps.
10. Trimmed: use the rebuild of the adaptive code exactly; distances are
    always inside the window.
11. Comments, PAK records and information items: check every length; limit
    the text kept.
12. Names go through the reader's normal path cleaning; PAK paths may hold
    `..`, drive letters and absolute paths.

### 14.2 Decisions

1. Names are code page 437. ARC has no field for it.
2. An escaped `90` does not change the remembered byte. This follows the
   original program. One decoder sets the byte to `90`. No encoder produces
   a run directly after an escaped `90`: the two readings agree on all 7,870
   real members compared.
3. Reject method 8 with a width byte other than 12.
4. Window of trimmed data starts as `00`. No real member refers to it.
5. Method 10: try the likely one, then the other; the CRC decides.
6. PKARC trailer: search in the last 1,024 bytes.
7. PAK path records become the member's folder.
8. Long name and description of method 21 are used; other items ignored.
9. A RISC OS time stamp has priority over the DOS date.
10. RISC OS names are decoded as ISO 8859-1.
11. Search window for self-extractors: 512 bytes around the image end.
12. ArcMac: recognise only.
13. Fewer bytes than declared are accepted when their CRC matches. An Atari
    archive (`msxrel.arc`, three members) states sizes rounded up to 512
    bytes; the CRC covers the real, shorter data.
14. When all members of a sound chain fail, report "possibly encrypted".
    unretro has no passwords; such members are skipped.

## 15. Observed implementation gaps

In XADMaster / `lsar` 1.10.7 (seen by running it or in its source):

- Distilled data: the initial window is zeros, not spaces. Members using it
  (most text files) fail with a checksum error: all of `IMDOC.PAK`.
- Method 10 is always taken as crushed; every trimmed member fails.
- Archives beginning with an information item are not recognised.
- Crushed: when a symbol refers to the entry about to be made, the walk that
  sets use counters reads that entry's uninitialised prefix. `crushed.pak`
  crashes it in some runs and passes in others. Hence the condition in step
  2 of section 3.7.
- Method `81` is given a header of 41 bytes.
- Detection rejects archives whose first member grew by packing.
- A nested Spark directory ending in `1A 00` is reported to end the whole
  listing; seen again after adding files behind such a directory in
  `spark-012316`, which then stay unlisted.
- A run count of 1 is an error, and an escaped `90` becomes the remembered
  byte.
- PKARC comments, PAK records and information items are ignored.

Deark reads comments and records but not crushed data. The original ARC
source knows neither methods 9 (in older versions), 10, 11 nor PAK records.
nomarch supports methods up to 9 and `FF`.

## Clean-room feedback

Notes of the implementation team, from running the reader over about 4,000 real
archives.

- 10.1: `3by5.arc`, `NL10.ARC` and `IMEXE.PAK` of the survey have one intact member and are
  cut off in the second. The weak rule now covers them.
- 8 and 10.1: in `3dtet.exe` the first member holds a doubled 128-byte block of a
  transfer, so its chain breaks 128 bytes before the next header. The reader goes on at the
  next position within 1,024 bytes that passes the strong rule, and a program whose
  archive starts exactly at the image end may have such a break behind its first member.
- 8: five programs of the survey (`ARC601.EXE`, `PKX35A35.EXE` in three copies, `PAK251.EXE`)
  are cut off, so their chain has no end mark. The weak rule of section 10 is enough for an
  archive that starts exactly at the image end.
- 14.2, 13: shorter data with a matching CRC is accepted without a message.
- 9: a stored CRC of 0 is a sign of a writer that did not fill it in, so such members are
  not called possibly encrypted. `THESTORY.PAK` (one crushed member that fails from its
  first bytes) may be a second encrypted archive.
- 6: items of method 21 other than type 0 did not occur in the survey either.
- 5: the longest list of paths and all numbers in it fit the count of members, information
  items not being counted.

Notes from writing archives, checked against the same archives:

- 3.4, 3.6: an empty member of method 8 or `FF` still needs its byte with the code width.
  `lsar` calls one without it unsupported. Real empty members, all without packed data,
  occur with methods 2, 3, 4, 9 and `82`.
- 3.3: the decoder adds a string for every code but the first. The hash decides only where it goes,
  so an encoder must run the same table; strings that the table has twice are harmless.
- 3.7: when nearly every entry is in use, a replacement can change the string of a symbol
  just sent. The encoder checks for that and falls back to single bytes.
- 5: all 18 envelopes found belong to member 0, the whole archive. In 176 of 223 lists every
  member has a path record, many of them empty. A list always ends with `FE 00`.
- 6: a change inside a folder changes the packed and unpacked size of each folder around it.
- 7: of 275 Spark folders 125 have the CRC 0, 6 the right one of their data and 144 a wrong
  one. The editor leaves 0 alone and otherwise writes the right one. No name in 384
  Spark archives has a `.`.
- 6: a reader keeps the long name of a method 21 item until the next member, also past an
  item of method 20 or 22 between them. An editor must keep the two together, and must put
  no new member behind an item at the end of the chain.
- 7: a stored member of type `DDC` turns into a folder when its new data is empty or starts
  like an archive, so such data is refused.
- 10.1: removing a member can move one that fails the rule to the second place, or into the
  first 64, and then no reader takes the file for an archive. Editors have to check the rule
  on the result.
- 7: none of 1,306 names in the specimens and the survey has a space (`20`); 5 have the hard
  space `A0`. The editor accepts no space in new names.

## 16. Provenance

Read for this document (facts only; no text or code taken over):

| Source | Licence |
|---|---|
| ARC 5.21 for Unix, SEA's source as published | GPL 2 |
| nomarch 1.4 | GPL 2 |
| XADMaster, ARC parser and codecs | LGPL 2.1 |
| Deark, ARC module and LZ codecs | MIT |
| PKPAK 3.6 `APPNOTE.TXT`, `MANUAL.DOC` | public documents of the vendor |
| PAK 1.6 and 2.51 `PAK.DOC` | public documents of the vendor |
| ARC 6.02 `ARC.DOC`; ARC 7.12 distribution (as specimens) | public documents of the vendor |

No program of the family was run or disassembled. The start value of the
distilled window, the CRC behaviour of RISC OS directories, the trailer
offsets and the self-extractor offsets come from the specimens, not from a
source. Specimens came from discmaster.textfiles.com. The
index of the specimen collection was read too: it supplied the password of
the garbled archive and more self-extractors; every fact taken from it was
checked again with the decoder of this document.
