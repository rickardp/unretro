# Microsoft `COMPRESS.EXE` files (`SZDD`, `SZ`, `KWAJ`): format specification

This document specifies the files that Microsoft's `COMPRESS.EXE` and its
relatives wrote for installation disks from about 1988 to the late 1990s, and
that `EXPAND.EXE` and the setup programs unpacked. Each holds one packed file.
The reader in this repository is implemented from this document and from
nothing else. It covers reading only.

## 1. Purpose and provenance

- This is a **prose specification** without program code. It was derived from
  the published descriptions in section 2, and from black-box experiments with
  existing decoders on purpose-built and on real files. No decoder source code
  was read.
- Evidence labels:
  - **DOCUMENTED**: stated by a description of section 2.
  - **CONFIRMED (real)**: holds for the 347 real files that were examined, or
    for those of them that show it: 72 `SZDD` mode `A`, 3 mode `B`, 171 `SZ`,
    101 `KWAJ` (7 with method 2, 78 with method 3, 16 with method 4).
  - **CONFIRMED (crafted)**: two black-box decoders agree on a file built from
    the rules of this document.
  - **DECISION**: a choice made here, not a fact about the format.
- Numbers are little-endian unless stated otherwise. Values such as `1F` in
  tables of bytes are hexadecimal.

## 2. Sources consulted

| Source | Used for |
|---|---|
| "COMPRESS.EXE file formats: SZDD and KWAJ", documentation of libmspack, <https://www.cabextract.org.uk/libmspack/doc/szdd_kwaj_format.html> | Headers, header extensions, methods 0 to 4 |
| "MS-DOS installation compression", "Microsoft SZ installation compression" and "Microsoft KWAJ installation compression", <http://fileformats.archiveteam.org> | Mode `B`, split `SZ` files, naming, where to find files |
| RFC 1951 | DEFLATE, inside method 4 |

Tools run as black boxes:

| Tool | Version | Reads |
|---|---|---|
| `msexpand` | libmspack 0.12alpha example program | `SZDD` mode `A`, `SZ`, `KWAJ` |
| `deark` | 1.7.3-1 | everything here, split files included |
| `mscompress`, `msexpand` | Debian package `mscompress` 0.4-10 | `SZDD` mode `A` (writes and reads) |

## 3. The three kinds of file

### 3.1 `SZDD`

| Offset | Size | Contents |
|---|---|---|
| 0 | 8 | `53 5A 44 44 88 F0 27 33` (`SZDD`...) |
| 8 | 1 | Mode: `A` (41) or `B` (42) |
| 9 | 1 | Last character of the original name, 0 if not recorded |
| 10 | 4 | Unpacked size |
| 14 | | Packed data, section 4 |

Mode `A` is the common one (DOCUMENTED). Mode `B` is rare and differs only in
the starting position of section 4 (CONFIRMED (real)).

### 3.2 `SZ`

An older form, found from 1988 on with QuickC, QuickBASIC and OS/2 samples. File names end in `$`.

| Offset | Size | Contents |
|---|---|---|
| 0 | 7 | `53 5A 20 88 F0 27 33` (`SZ `...) |
| 7 | 1 | `D1` in a whole file and in the first part of a split one |
| 8 | 4 | Unpacked size |
| 12 | | Packed data, section 4 |

**Split files.** A file that did not fit on a disk goes on in further files.
Later parts have an 8-byte header: the same seven bytes, then the number of the
part, 2 for the second, and packed data from offset 8. The packed data of all
parts, joined in order, is one stream; it is cut at any byte, also inside a
match. The size in the first part is that of the whole file. The name of a later
part has its number in place of the final `$`: `QC.HL$`, `QC.HL2`. (CONFIRMED
(real) for one set of two parts, CONFIRMED (crafted) by one decoder for three.)

DECISION: part numbers 2 to 9 are recognised, as one character of the name has
to hold them.

### 3.3 `KWAJ`

| Offset | Size | Contents |
|---|---|---|
| 0 | 8 | `4B 57 41 4A 88 F0 27 D1` (`KWAJ`...) |
| 8 | 2 | Method |
| 10 | 2 | Offset of the packed data in the file |
| 12 | 2 | Flags: which header extensions are present |
| 14 | | Header extensions |

| Method | Packed data |
|---|---|
| 0 | The file as it is |
| 1 | The file with every byte XORed with FF |
| 2 | LZSS, section 4 |
| 3 | LZ77 with Huffman codes, section 5 |
| 4 | MSZIP blocks, section 6 |

Extensions follow each other in this order, without padding:

| Flag | Size | Contents |
|---|---|---|
| 01 | 4 | Unpacked size |
| 02 | 2 | Purpose unknown |
| 04 | 2 + n | Length n, then n bytes of unknown purpose |
| 08 | 1 to 9 | Name without extension, at most 8 characters, and a zero byte |
| 10 | 1 to 4 | Extension of the name, at most 3 characters, and a zero byte |
| 20 | 2 + n | Length n, then n bytes of text |

Real files have the flags 00, 01, 08 or 19. Methods 0 and 1 and the flags 02, 04
and 20 did not occur in the files examined, but both decoders accept crafted
files that have them.

## 4. LZSS

A ring buffer of 4096 bytes, at first full of spaces (20), receives every byte
that is put out. The first byte goes to this position:

| File | Position |
|---|---|
| `SZDD` mode `A` | 4080 (4096 - 16) |
| `SZDD` mode `B`, `SZ`, `KWAJ` method 2 | 4078 (4096 - 18) |

The data is a sequence of groups: a control byte, then one item for each of its
bits, the least significant bit first.

- Bit 1: a literal, one byte.
- Bit 0: a match, two bytes. The first byte holds the low eight bits of a position
  in the ring buffer; the high four bits of the second byte are bits 8 to 11 of
  it. The low four bits of the second byte are the length minus 3, so that
  matches have 3 to 18 bytes.

A match is copied one byte at a time, each byte being stored before the next one
is read, with both positions wrapping around at 4096. It may overlap its own
output, and may reach positions not written yet, which hold spaces.

The data ends after the last item: when the recorded size is reached or, if no
size is recorded, when the input ends before a control byte or an item. The rest
of the last group's control bits mean nothing.

## 5. LZ77 with Huffman codes (`KWAJ` method 3)

Bits are taken from each byte starting with the most significant one, and
numbers are stored most significant bit first.

### 5.1 Codes

The data starts with six 4-bit numbers. The first five say how the lengths of the
five codes are stored, the sixth is padding. Then come the lengths, code after
code, without alignment:

| Code | Symbols | Meaning of a symbol |
|---|---|---|
| 1 | 16 | Match length, or a run of literals |
| 2 | 16 | The same, right after a short run |
| 3 | 32 | Length of a run of literals |
| 4 | 64 | High six bits of a distance |
| 5 | 256 | Literal |

| Stored as | Code lengths, in the order of the symbols |
|---|---|
| 0 | Nothing is stored; all symbols have the same length: 4, 5, 6 or 8 bits for 16, 32, 64 or 256 symbols |
| 1 | The first length in 4 bits. For each other symbol: `0` for the length before it; `10` for that plus 1; `11` and 4 bits for any length |
| 2 | The first length in 4 bits. For each other symbol two bits: 0, 1, 2 for the length before it minus 1, plus 0, plus 1; 3 and 4 bits for any length |
| 3 | 4 bits for each symbol |

A symbol of length 0 does not occur. The codes are canonical: shorter codes come
first, codes of equal length are in the order of their symbols, and each is the one
before plus 1, extended with zeros to its length.

DECISION: another storage number than 0 to 3, a length outside 0 to 15, and lengths
that need more codes than exist are errors. Lengths that leave codes unused are not;
such a code in the data is an error.

### 5.2 Data

Read a symbol with code 1, or with code 2 right after a run of fewer than 32
literals.

- Symbol 1 to 15: a match of that length plus 2, so 3 to 17 bytes. The distance
  is a symbol of code 4 times 64 plus a 6-bit number; 0 means 4096. The
  bytes are copied as in section 4, and what lies before the start of the file is
  spaces.
- Symbol 0: a run of literals. A symbol of code 3 plus 1 is their number, 1 to
  32; that many symbols of code 5 follow.

A run of 32 literals can be followed by another run, so the symbol after it is read
with code 1 again. The libmspack document says only that code 2 is *not* selected;
the two decoders disagree on what happens when the long run itself was read with
code 2. That needs a run directly after a short one, which no encoder has reason to
write and which does not occur in any of the 78 real files (12921 long runs), so
this is a DECISION.

### 5.3 End

If the size is recorded, the data ends there. Otherwise it ends with the input: the
last byte is filled up with one-bits (CONFIRMED (real)). Fewer than eight one-bits
are never a valid item: a match takes eight bits or more, and a run of literals does
not start with all bits set, as symbol 0 comes first in its length. Any other rest is
the sign of a file that was cut off.

## 6. MSZIP blocks (`KWAJ` method 4)

| Offset | Size | Contents |
|---|---|---|
| 0 | 2 | Length n of what follows |
| 2 | 2 | `43 4B` (`CK`) |
| 4 | n - 2 | A DEFLATE stream (RFC 1951) |

Each block except the last one unpacks to 32768 bytes, the last one to 1 to 32768.
The streams are complete by themselves, but distances reach back into the 32768
bytes that the blocks before produced. A length of 0 follows the last block.

DECISION: a missing end mark is accepted if the last block is shorter than 32768 bytes
or the recorded size is reached.

## 7. Decisions for the reader

- **Detection**: the eight signature bytes (the eighth of an `SZ` file being `D1` or 2
  to 9), a complete fixed header, and for `KWAJ` a data offset from 14 to the file
  size. Neither the file name nor the packed data is looked at.
- **Names**: file names end in `_` or `$` in place of their last character. An
  extension-less file `README` becomes `README._` or `README.$`.
  1. The mark is dropped. If a character is recorded, it takes the place of the mark,
     in the case of the last letter before it (real files called
     `X.EX_` record `e` as well as `E`). A name without a mark stays as it is.
  2. A `KWAJ` name and extension replace those parts of the outer name. Many files
     record only the name, so that the extension still lacks its last character.
  3. A final `.` is dropped.
- **Damage**: data that ends before the recorded size, an invalid code or block, an
  unknown mode or method leave out the file as a whole, with a reason. Several
  existing decoders deliver what they have.
- Input after the last byte of a file with a recorded size is ignored.
- There are no checksums and no dates in any of the formats, so damage that still
  decodes is not noticed.
- **Limits**: a recorded size reserves at most 1 MiB in advance. Output is limited to
  1032 times the size of the input, the best that DEFLATE reaches, but at least
  16 MiB and at most 4 GiB.

## 8. Test vectors

The unpacked file is five spaces followed by `tick tock tick tock`, 24 bytes, except
for methods 0 and 1, where it is `abc`. All vectors were read by both `deark` and
libmspack's `msexpand` with this result, except mode `B`, which only `deark` reads.

| File | Bytes |
|---|---|
| `SZDD` mode `A`, missing character `t` | `53 5A 44 44 88 F0 27 33 41 74 18 00 00 00 FE ED F2 74 69 63 6B 20 74 6F 00 F7 F1 F6 F5` |
| `SZDD` mode `B`, none | `53 5A 44 44 88 F0 27 33 42 00 18 00 00 00 FE EB F2 74 69 63 6B 20 74 6F 00 F5 F1 F4 F5` |
| `SZ` | `53 5A 20 88 F0 27 33 D1 18 00 00 00 FE EB F2 74 69 63 6B 20 74 6F 00 F5 F1 F4 F5` |
| `KWAJ` 0, size | `4B 57 41 4A 88 F0 27 D1 00 00 12 00 01 00 03 00 00 00 61 62 63` |
| `KWAJ` 1 | `4B 57 41 4A 88 F0 27 D1 01 00 0E 00 00 00 9E 9D 9C` |
| `KWAJ` 2, `TICK.TXT` | `4B 57 41 4A 88 F0 27 D1 02 00 17 00 18 00 54 49 43 4B 00 54 58 54 00 FE EB F2 74 69 63 6B 20 74 6F 00 F5 F1 F4 F5` |
| `KWAJ` 3 | `4B 57 41 4A 88 F0 27 D1 03 00 0E 00 00 00 00 00 00 30 03 03 3A 34 B1 B5 90 3A 37 90 02 B0 05 7F` |
| `KWAJ` 4 | `4B 57 41 4A 88 F0 27 D1 04 00 0E 00 00 00 12 00 43 4B 53 50 00 82 92 CC E4 6C 85 92 7C 10 01 63 01 00 00 00` |

The mode `A` vector in detail: the control byte `FE` announces a match and seven
literals, the control byte `00` two matches.

| Item | Position | Length | Output |
|---|---|---|---|
| `ED F2` | 4077 | 5 | five spaces, to 4080 to 4084 |
| 7 literals | | | `tick to`, to 4085 to 4091 |
| `F7 F1` | 4087 | 4 | `ck t`, to 4092 to 4095 |
| `F6 F5` | 4086 | 8 | `ick tock`, to 0 to 7 |

The `KWAJ` 3 vector in detail: the six numbers are 0, so that all codes have a fixed
length and a symbol is its own code. `0011` is a match of 5 bytes, `000000 000011` its
distance 3, before the start of the file; `0000 00110` starts a run of 7 literals of
8 bits each; `0010 000000 000101` copies 4 bytes from a distance of 5; `0110 000000
001010` copies 8 from a distance of 10; seven one-bits fill up the last byte.
