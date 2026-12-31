# StuffIt X preprocessing filters

A filter was applied to a whole stream before compression. A reader undoes it
after decompression. The filter number is the value of algorithm key 3 of the
data element (`container.md` section 4.3). Evidence labels as there.

| Value | Name | Status |
|---:|---|---|
| absent | none | |
| 0 | English text | Section 2. VERIFIED: 182 distinct streams, 72 MB of text, CRC-32 correct in all |
| 1 | BIFF (Excel) | Section 6. VERIFIED on the only specimen, 1 MB. In no reference |
| 2 | x86 | Section 3. VERIFIED: 5 distinct streams, 665 KB |
| 3 | PEFF (PowerPC programs) | Not known |
| 4 | M68k | Section 4. VERIFIED: 7 distinct streams, 1.9 MB, of which 4 contain converted instructions. In no reference |
| 5 | SPARC | Not known |
| 6 | TIFF | Section 5. VERIFIED: 42 distinct streams, 10 MB. In no reference |
| 7 | WAV | Not known |
| 8 | WRT | Not known |

A stream with a filter not specified here is "unsupported preprocessing", with
its number and name. Its compressed data must not be handed out as contents.
No identifier for a 24-bit colour filter was found in any source or specimen.

## 1. Common rules

- A filter works on the whole stream, not per fork. Its state and its position
  start at 0 at the first byte of the stream and run on across fork borders.
  (VERIFIED for filter 0 on 30 streams with several forks. The one M68k stream
  with several forks agrees too.)
- U, the length *after* undoing the filter, is attribute 5 of the data element.
  The checksum covers the final bytes.
- Filters 2 and 4 keep the length: the decompressor must deliver exactly U
  bytes.
- Filters 0, 1 and 6 change the length, and the length before undoing it is **not
  stored**. Let the decompressor run until the filter has made U bytes, or let it
  run to its own end mark. English text needs at most 2 × U + 16 bytes of filter
  input; more is corrupt (DECISION). In all specimens the filter input ends
  exactly where byte U is made.

## 2. Filter 0: English text

Common words are replaced by a code byte and a short number, and the first
letter of each sentence has its case flipped.

### 2.1 Dictionary

A text file, needed for decoding. It is not in this directory (section 2.5).

| Property | Value |
|---|---|
| Size | 881,863 bytes |
| Words | 100,366, each followed by one line feed (`0A`) |
| Characters | `a` to `z` only |
| Word length | 3 to 25 |
| Order | roughly by falling frequency; words are numbered from 0 in file order; all differ |
| CRC-32 | `FB1DCFD5` |
| SHA-256 | `6095ebdbadd794ac50fe5b53b12a744b5833e046658777ee37dcb6da82512a31` |

Checks: word 0 `the`, 1 `and`, 2 `that`, 3 `was`, 4 `for`, 52 `just`, 100 `own`,
1,000 `official`, 10,000 `nomination`, 50,000 `leetle`, 77,079 `tableland`,
100,365 `uninfluential`.

### 2.2 Input layout and state

The first four bytes are the code bytes:

| Byte | Role |
|---:|---|
| 0 | E: escape |
| 1 | L: word in lower case |
| 2 | F: word with a capital first letter |
| 3 | A: word in capitals |

They are `7F 80 81 82` in every specimen; read them all the same. DECISION: if
two of the four are equal, or one is an ASCII letter, the stream is corrupt.

State: one flag, **sentence start**, initially set.

"Terminal" means `.`, `?` or `!`. "Blank" means space, line feed, carriage
return or tab. "Letter" means ASCII `A` to `Z` or `a` to `z`; flipping case
means adding or subtracting 32 (exclusive-or with hexadecimal 20).

### 2.3 Decoding

Repeat until U bytes are made. Read a byte c.

**c = E.** Output the following input byte unchanged. Clear the flag, whatever
the byte is.

**c = L, F or A.** A word:

1. Read letters and combine them into a number, starting from 0: for each
   letter, multiply by 52 and add the letter's digit value. `a` to `z` are 1 to
   26, `A` to `Z` are 27 to 52 (there is no digit 0). No letters at all give
   number 0. Check after every letter that the number is below 100,366, else
   corrupt; so there are at most three letters.
2. The first byte that is not a letter is the **terminator**. The input can
   also end here; then there is none.
3. Take the word. For A make all its letters capital; for F the first one.
4. If the flag is set, flip the case of the first letter.
5. Output the word.
6. If there is no terminator, clear the flag. Otherwise, if the terminator is E,
   replace it by the next input byte, taken literally. Output the terminator.
   Set the flag if that byte is terminal, else clear it.

Notes: the terminator is output as it is, also when it equals L, F or A without
an escape (writers always escape them there). An escaped terminator can be a
letter; that is how a word directly followed by letters is written.

**Any other c.** If the flag is set and c is a letter, flip its case and clear
the flag. Then, if c is terminal, set the flag; else if c is not blank, clear
it. Output c.

So blanks after a full stop keep the flag; digits, quotes and brackets clear it.

Output may reach U inside a word or before its terminator: stop there. If input
ends while fewer than U bytes exist: corrupt.

### 2.4 Test vector

| | |
|---|---|
| Input, 24 bytes | `7F 80 81 82 80 20 81 61 20 82 62 2C 20 80 42 7A 6F 2E 20 80 2E 20 80 63` |
| Output, 33 bytes | `The And THAT, tableland. The. Was` |

Step by step: L with no digits is `the`, flipped at the sentence start; F `a` is
number 1; A `b` is number 2; L `Bzo` is (28 × 52 + 26) × 52 + 15 = 77,079,
`tableland`; its terminator `.` sets the flag and the blank keeps it; the last
word is number 3 and ends with the input.

### 2.5 Provenance and licence of the dictionary

- The word list is a constant of the format: every writer and reader of StuffIt
  X files must have exactly this list in this order. It comes originally from
  the vendor's software, whose authors or their source for the list are unknown.
- The copy examined was obtained from the open source XADMaster library (LGPL 2.1 or
  later), which carries it as a 325,602-byte array, compressed with PPMd variant
  I revision 1, order 16, 16 MiB memory, restoration method 0. The file holding
  it has no licence or origin note. It was unpacked with 7-Zip (as method 98 of
  a ZIP file with parameter word `00FF`), not with XADMaster code. The CRC-32
  matches the one that library checks.
- 10,007 of the words are confirmed by CRC-verified streams of real archives.
  The rest rests on that copy.
- It is a list of single words, with no text, definitions or program code. It is
  still a selection and ordering made by somebody, and no licence grants its
  use. **It is therefore not in this repository**, neither here nor in the code:
  streams with filter 0 are reported as unsupported and their files left out.
  207 of 4,213 streams in the corpus use it.
- Size when packed: 374 KB with xz, 326 KB with PPMd.

## 3. Filter 2: x86

Call and jump operands were changed from relative to absolute. It resembles the
known LZMA "BCJ" filter, with other constants. The length does not change.

### 3.1 Definitions

p is the position of a byte in the stream, from 0. All arithmetic is on
unsigned 32-bit numbers with wraparound. Operands are little-endian.

State: **last**, the position of the last opcode byte met, initially −6; and
**history** h, an 8-bit number, initially 0.

### 3.2 Procedure

Take the bytes in order. A byte other than `E8` or `E9` passes unchanged. At an
`E8` or `E9` at position p:

1. If fewer than four bytes follow within the stream, this and the rest pass
   unchanged (DECISION; no specimen reaches it).
2. d = p − last; then last = p. If d is above 5, h = 0. Otherwise do d times:
   h = (h AND hexadecimal 77) × 2, kept to 8 bits.
3. Look at the fourth following byte. If it is neither `00` nor `FF`: h = h OR 1;
   the opcode passes; continue with the byte after it (the four following bytes
   are examined in turn as ordinary bytes).
4. If it is `00` or `FF` but h is none of 0, 2, 4, 8: h = h OR hexadecimal 11;
   the opcode passes; continue with the byte after it.
5. Otherwise convert. With v the four following bytes as a number,
   r = v − (p + 6).
   If h is not 0, take s = 16, 8 or 0 for h = 2, 4 or 8. If bits s to s+7 of r
   are all 0 or all 1, then replace r by
   (r XOR (2^(s+8) − 1)) − (p + 6). Do this **once** only.
6. Keep the low 25 bits of r. If bit 24 is set, set all bits above it.
7. Write r as the operand, set h = 0, continue after the operand (p + 5).

The constant is p + 6, one more than the address after the instruction. This
is right: all real streams depend on it.

Step 5, "once": the reference repeats the correction until the test fails. The
low s+8 bits return to their old value after two rounds, so a repeat either
never happens or never ends. Once gives the same result in every case that ends.

VERIFIED: about 7,500 conversions with h = 0 and 23 with h = 2, 4 or 8, of
which some need the correction.

### 3.3 Test vector

Input:
`90 E8 0B 00 00 00 90 E9 0E FE FF FF 0F E8 00 00 00 12 E8 E8 FF 00 00 00 E8 00 00 01 00 00 00 00 00`

Output:
`90 E8 04 00 00 00 90 E9 01 FE FF FF 0F E8 00 00 00 12 E8 D0 FF 00 00 00 E8 E2 FF 00 00 00 00 00 00`

At 1: 11 − 7 = 4. At 7: converted. At 13: fourth byte `12`, not converted, h
becomes 1. At 18: d = 5, h returns to 0; the operand is `E8 FF 00 00`, converted
to `D0 FF 00 00`, and the `E8` inside it is not an opcode. At 24: 65,536 − 30.

## 4. Filter 4: M68k

Program-counter-relative operands of 68000 code were made absolute, counted from
the start of the stream. Found by analysis of specimens; not in any reference.

### 4.1 Procedure

Take the stream as big-endian 16-bit words at even positions p. While at least
four bytes remain:

- If the word at p is `4EBA` (JSR), `4EFA` (JMP), or one of the eight LEA
  opcodes `41FA`, `43FA`, `45FA`, `47FA`, `49FA`, `4BFA`, `4DFA`, `4FFA`:
  replace the next word by (that word − p) modulo 65,536, and go on at p + 4.
- Otherwise go on at p + 2.

There is no other test: no range check, and data that looks like such an opcode
is converted too. A tail shorter than four bytes, and an odd last byte, stay.

Not converted, although PC-relative: BSR and Bcc (`6xxx`), PEA (`487A`), and
indexed forms (`4EFB`, `303B`).

| Rule | Evidence |
|---|---|
| `4EBA`, `41FA` | VERIFIED: 145 and 7 or more conversions in the first three streams studied |
| `4EFA` | VERIFIED: leaving it out breaks two streams |
| `43FA`, `49FA`, `4FFA` | VERIFIED |
| `45FA`, `47FA`, `4BFA`, `4DFA` | Inferred from the opcode pattern; no occurrence at an even position in a specimen |
| Even positions only | VERIFIED |
| `487A`, `6000`, `6100` left alone | VERIFIED |
| Skipping the operand after a conversion | DECISION; both ways give the same result on all specimens, and only this one is reversible |

The streams are resource forks. The `CODE` resources in them start on even
offsets by nature of the resource format; a stream with several forks keeps
counting from its own start.

### 4.2 Test vector

Input: `4E71 4EBA 0106 4E71 4EFA 0000 43FA 000A 487A 0008 4E75 004E BA00 0061 0000 1041 FA`

Output: `4E71 4EBA 0104 4E71 4EFA FFF8 43FA FFFE 487A 0008 4E75 004E BA00 0061 0000 1041 FA`

At 2: 0106 − 2. At 8: 0 − 8. At 12: 10 − 12. The `4E BA` at odd position 23 is not
touched. 33 bytes in all.

## 5. Filter 6: TIFF

Found by the implementer from specimens; not in any reference. The filter
changes no byte of the file. It cuts the file into pieces and puts a header
before each, which seems to serve the compressor as a hint about the image.

### 5.1 Layout

The filtered stream is a list of pieces:

| Size | Meaning |
|---:|---|
| 4 | Length n of the piece, big-endian |
| 1 | Always 0 |
| 2 | Big-endian. 0 for parts of the file that are not image data. Otherwise the width of the image in pixels (OBSERVED: 16 to 1,044) |
| n | Bytes of the file |

A piece with length 0 ends the list; its other header bytes are 0. The original
is the pieces joined.

Writers cut at positions divisible by 65,536 of the file or of the filtered
stream, so an image has pieces of up to 65,536 bytes. The first image piece
begins a few bytes before the strip data. Neither matters to a reader.

DECISION: the 3 bytes behind the length are not checked. A piece longer than the
data that is left, or a missing end, is corrupt.

VERIFIED: the CRC-32 is correct for all 42 streams, TIFF files of 2 KB to 4.4 MB,
plain and with LZW-compressed strips, with methods 0 and 1.

### 5.2 Test vector

| | |
|---|---|
| Input, 29 bytes | `00000005 00 0000 4D4D002A00 00000003 00 0414 616263 00000000 00 0000` |
| Output, 8 bytes | `4D4D002A00 616263` |

## 6. Filter 1: BIFF

Found by the implementer from the one specimen (`kennedy.xls` of the Canterbury
corpus, whose original is public); not in any reference. A worksheet stream of
Excel 2 is a list of records: type (2 bytes), length n (2 bytes), n bytes, all
integers little-endian. The filter sorts the fields of the records by kind.

### 6.1 Layout

The byte `77` (`w`), then 33 sections, each a big-endian 32-bit length and that
many bytes. The sections end the stream.

| Section | Contents | Bytes for each record |
|---:|---|---|
| 0, 1 | Record type, low and high byte | 1 each |
| 2, 3 | Record length, low and high byte | 1 each |
| 4 | Row of a cell, low byte, as difference from that of the cell before | 1 |
| 5 | Row, high byte, as it is | 1 |
| 6 | Column, low byte, as difference | 1 |
| 7 | Column, high byte, as it is (always 0 in the specimen) | 1 |
| 8 | The three attribute bytes of a cell | 3 |
| 9, 10 | Value of an integer cell, low and high byte | 1 each |
| 11 | Value of a number cell | 8 |
| 12 | Length byte of a text cell | 1 |
| 13 | Its text | as section 12 says |
| 14 | Unknown, empty | |
| 15, 16 | The two last bytes of a truth or error cell | 1 each |
| 17 to 19 | Unknown, empty | |
| 20, 21 | First and last column of a column width record, each as difference from that of the record before | 1 each |
| 22, 23 | The width, low and high byte | 1 each |
| 24 to 31 | Unknown, empty | |
| 32 | Contents of all other records, and what follows the last whole record | as the record length says |

### 6.2 Decoding

Take one byte each from sections 0 to 3 until section 0 is empty, and output
type and length. Then, by type and length:

| Type | Length | Output from sections |
|---:|---:|---|
| 2 (integer) | 9 | cell, 9, 10 |
| 3 (number) | 15 | cell, 11 |
| 4 (text) | 8 and more | cell, 12, 13 |
| 5 (truth or error) | 9 | cell, 15, 16 |
| 36 (column width) | 4 | 20, 21, 22, 23 |
| any other | n | 32 |

"Cell" is: row, column (sections 4 to 7), attributes (8). Differences are
added to the last value modulo 256, starting from 0; the four cell types share
one row and one column. At the end output the rest of section 32.

DECISION: a type with another length than given counts as "any other". If one
of the unknown sections has contents, report the filter as unsupported: they
probably hold the fields of row, formula or later record types.

VERIFIED: 79,241 records, output equal to the original file.

### 6.3 Test vector

Records (output, 77 bytes; `abc` stands for `61 62 63`):

```
0900 0400 02001000
2400 0400 01 02 A009
0400 0A00 FF00 0300 abc 02 5131
0200 0900 0001 0000 abc 1905
0300 0F00 0001 0100 abc 3132333435363738
0500 0900 0001 0200 abc 0001
05 00 09
```

Sections, all others empty: 0 `09 24 04 02 03 05`; 1 `00` × 6;
2 `04 04 0A 09 0F 09`; 3 `00` × 6; 4 `FF 01 00 00`; 5 `00 01 01 01`;
6 `03 FD 01 01`; 7 `00` × 4; 8 `abc` × 4; 9 `19`; 10 `05`;
11 `31 32 33 34 35 36 37 38`; 12 `02`; 13 `51 31`; 15 `00`; 16 `01`; 20 `01`;
21 `02`; 22 `A0`; 23 `09`; 32 `02 00 10 00 05 00 09`.

## 7. Safety

- Filter 0: the word number check after each digit prevents overflow; bound the
  input as in section 1; keep the longest word (25) plus terminator in mind when
  output ends inside a word.
- Filter 2: correction at most once (3.2 step 5).
- Filters 2 and 4 are done in place in one pass, with no output growth.
- Filters 1 and 6 give fewer bytes than they take. Check every length against
  the bytes that are left.

## 8. Observed implementation gaps

In the reference:

1. x86: the correction loop can run for ever on hostile input (3.2).
2. x86: it reads four bytes past the end of input at an opcode near the end.
3. x86: a table of eight shifts is indexed by a value tested only against 15;
   the state machine happens never to reach the bad values.
4. English: code bytes are not checked.
5. M68k and all others missing: unsupported.

## 9. Clean-room feedback

- Filters 1 and 6 were listed as not known. Sections 5 and 6 were added after
  the streams had been decompressed and compared with their CRC-32.
- All rules of sections 2 to 4 were confirmed on the specimens again, by an
  implementation made from this text alone.
- Without the word list, a reader can still name the affected files. unretro
  ships none and reports them; `filters.rs` has the place to supply it.
- Section 1: a stream whose filter input has bytes left after byte U was not
  met. unretro ignores such bytes, as the checksum decides.

- Filters 2 and 4 can be applied exactly. The filter is the reverse with every
  subtraction of the place replaced by an addition, in the same order of steps:
  the opcodes and the top bytes that steer it are the same on both sides. For filter 2
  this relies on section 3's history: a set bit means that this byte of the operand is
  neither 00 nor FF before filtering.
- Filter 6 can be applied without looking at the image: pieces of up to 65,536 bytes
  with width 0 give back the file. This serves the compressor less well. unar has no filter 6
  or 4, so only unretro's own reader has read such streams.

## 10. Provenance

| Source | Licence | Used for |
|---|---|---|
| XADMaster, StuffIt X English and x86 filters, and the dictionary array | LGPL 2.1 or later | Sections 2 and 3 |
| XADMaster wiki, page `SitxSpecs` | no licence stated | Names of the filters |
| Specimens listed in `container.md` | | Sections 4 to 6, and all verification |
