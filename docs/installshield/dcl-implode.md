# PKWARE DCL implode (InstallShield usage)

How to decompress the streams made by the "implode" function of the
PKWARE Data Compression Library (DCL). The old InstallShield files use it
for every compressed member: the `.Z` library, TSComp files and
`_INST32I.EX_` ([`z-archive.md`](z-archive.md)). It is **not** ZIP
method 6, which is also called "implode" but has a different format.

## 1. Provenance and evidence

This is a clean-room prose specification: the authors read reference
decoders, the implementer reads only this document. It contains no code
and no pseudo-code.

| Label | Meaning |
|---|---|
| **Public** | Stated in Ben Rudiak-Gould's description, posted to comp.compression on 13 August 2001 |
| **Observed** | Seen in real files; the counts are in section 7 |
| **Reference** | Behaviour of a reference decoder (Mark Adler's `blast`, Deark's `dclimplode`) |
| **DECISION** | A choice made by this specification |

Sources: the comp.compression post (thread `M5P064or93o` on Google
Groups); `blast` as shipped in unshieldv3, isextract and isdecomp;
Deark 1.7.3 (`dclimplode` module); `pwexplode` as shipped with idecomp.
Every test vector in section 6 was decoded by `blast` and by Deark, used
as black boxes, with identical output.

## 2. Stream layout

| Offset | Size | Field | Values |
|--:|--:|---|---|
| 0 | 1 | Literal mode | 0 = plain literals ("binary"); 1 = coded literals ("ASCII") |
| 1 | 1 | Dictionary parameter **D** | 4 = 1024-byte, 5 = 2048-byte, 6 = 4096-byte window |
| 2 | | Bit stream | ends with the end code |

(Public, Observed.) Any other value in either byte is an error. The
stream stores no output length and no checksum. (Public.)

Bits are taken from each byte starting with the least significant bit;
the bytes are used in file order. (Public.)

- A **plain number** of n bits has its least significant bit first.
- A **code** (sections 3 and 4) is written in this document in the order
  in which its bits arrive. The leftmost digit is the first bit read.

The stream is a sequence of items. The first bit of an item selects its
kind:

- **0: literal.** In mode 0 a plain 8-bit number follows, which is the
  output byte. In mode 1 a literal code from section 3.1 follows.
- **1: copy.** A length code with its extra bits follows, then a distance
  code with its low bits, except when the length is the end code.

Unused bits after the end code, up to the end of that byte, are padding.
The end code can end exactly on a byte boundary, and then there is no
padding. Encoders write zeros; a decoder ignores the padding. (Public;
ignoring it is a DECISION.)

## 3. Codes

All three code tables are fixed; no stream carries its own. (Public.) The
bit strings below are complete, so a decoder can be built from them
directly. Section 3.4 gives the rule behind them.

### 3.1 Literal codes (mode 1 only)

Row = first byte value, column = amount added to it.

| Bytes | +0 | +1 | +2 | +3 | +4 | +5 | +6 | +7 |
|--|--|--|--|--|--|--|--|--|
| 00-07 | 00001001001 | 000001111111 | 000001111110 | 000001111101 | 000001111100 | 000001111011 | 000001111010 | 000001111001 |
| 08-0F | 000001111000 | 00011101 | 0100011 | 000001110111 | 000001110110 | 0100010 | 000001110101 | 000001110100 |
| 10-17 | 000001110011 | 000001110010 | 000001110001 | 000001110000 | 000001101111 | 000001101110 | 000001101101 | 000001101100 |
| 18-1F | 000001101011 | 000001101010 | 0000001001001 | 000001101001 | 000001101000 | 000001100111 | 000001100110 | 000001100101 |
| 20-27 | 1111 | 0000101001 | 00011100 | 000001100100 | 0000101000 | 000001100011 | 0000100111 | 00011011 |
| 28-2F | 0100001 | 0100000 | 00011010 | 000011011 | 0011111 | 100101 | 0011110 | 00011001 |
| 30-37 | 0011101 | 100100 | 0011100 | 0011011 | 0011010 | 0011001 | 00011000 | 0011000 |
| 38-3F | 0010111 | 00010111 | 00010110 | 000001100010 | 00001001000 | 0010110 | 000011010 | 00001000111 |
| 40-47 | 000001100001 | 100011 | 0010101 | 100010 | 100001 | 11101 | 0010100 | 00010101 |
| 48-4F | 00010100 | 100000 | 00001000110 | 000011001 | 011111 | 0010011 | 011110 | 011101 |
| 50-57 | 0010010 | 00001000101 | 011100 | 011011 | 011010 | 0010001 | 000011000 | 00010011 |
| 58-5F | 000010111 | 000010110 | 00001000100 | 00010010 | 00001000011 | 000010101 | 000001100000 | 00010001 |
| 60-67 | 000001011111 | 11100 | 011001 | 011000 | 010111 | 11011 | 010110 | 010101 |
| 68-6F | 010100 | 11010 | 00001000010 | 0010000 | 11001 | 010011 | 11000 | 10111 |
| 70-77 | 010010 | 0000100110 | 10110 | 10101 | 10100 | 10011 | 00010000 | 0001111 |
| 78-7F | 00001111 | 00001110 | 0000100101 | 00001000001 | 00001000000 | 000001011110 | 000001011101 | 000001011100 |
| 80-87 | 0000001001000 | 0000001000111 | 0000001000110 | 0000001000101 | 0000001000100 | 0000001000011 | 0000001000010 | 0000001000001 |
| 88-8F | 0000001000000 | 0000000111111 | 0000000111110 | 0000000111101 | 0000000111100 | 0000000111011 | 0000000111010 | 0000000111001 |
| 90-97 | 0000000111000 | 0000000110111 | 0000000110110 | 0000000110101 | 0000000110100 | 0000000110011 | 0000000110010 | 0000000110001 |
| 98-9F | 0000000110000 | 0000000101111 | 0000000101110 | 0000000101101 | 0000000101100 | 0000000101011 | 0000000101010 | 0000000101001 |
| A0-A7 | 0000000101000 | 0000000100111 | 0000000100110 | 0000000100101 | 0000000100100 | 0000000100011 | 0000000100010 | 0000000100001 |
| A8-AF | 0000000100000 | 0000000011111 | 0000000011110 | 0000000011101 | 0000000011100 | 0000000011011 | 0000000011010 | 0000000011001 |
| B0-B7 | 000001011011 | 000001011010 | 000001011001 | 000001011000 | 000001010111 | 000001010110 | 000001010101 | 000001010100 |
| B8-BF | 000001010011 | 000001010010 | 000001010001 | 000001010000 | 000001001111 | 000001001110 | 000001001101 | 000001001100 |
| C0-C7 | 000001001011 | 000001001010 | 000001001001 | 000001001000 | 000001000111 | 000001000110 | 000001000101 | 000001000100 |
| C8-CF | 000001000011 | 000001000010 | 000001000001 | 000001000000 | 000000111111 | 000000111110 | 000000111101 | 000000111100 |
| D0-D7 | 000000111011 | 000000111010 | 000000111001 | 000000111000 | 000000110111 | 000000110110 | 000000110101 | 000000110100 |
| D8-DF | 000000110011 | 000000110010 | 000000110001 | 000000110000 | 000000101111 | 000000101110 | 000000101101 | 000000101100 |
| E0-E7 | 0000000011000 | 000000101011 | 0000000010111 | 0000000010110 | 0000000010101 | 000000101010 | 0000000010100 | 0000000010011 |
| E8-EF | 0000000010010 | 000000101001 | 0000000010001 | 0000000010000 | 0000000001111 | 0000000001110 | 000000101000 | 0000000001101 |
| F0-F7 | 0000000001100 | 0000000001011 | 000000100111 | 000000100110 | 000000100101 | 0000000001010 | 0000000001001 | 0000000001000 |
| F8-FF | 0000000000111 | 0000000000110 | 0000000000101 | 0000000000100 | 0000000000011 | 0000000000010 | 0000000000001 | 0000000000000 |

### 3.2 Length codes

| Symbol | Code bits | Base length | Extra bits | Lengths covered |
|--:|--|--:|--:|--|
| 0 | 11 | 3 | 0 | 3 |
| 1 | 101 | 2 | 0 | 2 |
| 2 | 100 | 4 | 0 | 4 |
| 3 | 011 | 5 | 0 | 5 |
| 4 | 0101 | 6 | 0 | 6 |
| 5 | 0100 | 7 | 0 | 7 |
| 6 | 0011 | 8 | 0 | 8 |
| 7 | 00101 | 9 | 0 | 9 |
| 8 | 00100 | 10 | 1 | 10-11 |
| 9 | 00011 | 12 | 2 | 12-15 |
| 10 | 00010 | 16 | 3 | 16-23 |
| 11 | 000011 | 24 | 4 | 24-39 |
| 12 | 000010 | 40 | 5 | 40-71 |
| 13 | 000001 | 72 | 6 | 72-135 |
| 14 | 0000001 | 136 | 7 | 136-263 |
| 15 | 0000000 | 264 | 8 | 264-518; 519 = end code |

The extra bits are a plain number that follows the code at once. The
length is the base plus that number. Note the order: symbol 0 is length 3
and symbol 1 is length 2. (Public.)

Symbol 15 with all eight extra bits set gives 519, which is not a length:
it is the **end code**. No distance follows. The end code with its copy
flag is always the 16 bits `1 0000000 11111111`. The longest real copy is
therefore 518. (Public.)

### 3.3 Distance codes

| Symbols | +0 | +1 | +2 | +3 | +4 | +5 | +6 | +7 |
|--|--|--|--|--|--|--|--|--|
| 0-7 | 11 | 1011 | 1010 | 10011 | 10010 | 10001 | 10000 | 011111 |
| 8-15 | 011110 | 011101 | 011100 | 011011 | 011010 | 011001 | 011000 | 010111 |
| 16-23 | 010110 | 010101 | 010100 | 010011 | 010010 | 010001 | 0100001 | 0100000 |
| 24-31 | 0011111 | 0011110 | 0011101 | 0011100 | 0011011 | 0011010 | 0011001 | 0011000 |
| 32-39 | 0010111 | 0010110 | 0010101 | 0010100 | 0010011 | 0010010 | 0010001 | 0010000 |
| 40-47 | 0001111 | 0001110 | 0001101 | 0001100 | 0001011 | 0001010 | 0001001 | 0001000 |
| 48-55 | 00001111 | 00001110 | 00001101 | 00001100 | 00001011 | 00001010 | 00001001 | 00001000 |
| 56-63 | 00000111 | 00000110 | 00000101 | 00000100 | 00000011 | 00000010 | 00000001 | 00000000 |

The distance symbol holds the high six bits. Low bits follow it as a plain
number: **2 bits if the copy length is 2**, otherwise **D** bits (4, 5 or
6). (Public.) The distance is the symbol multiplied by 4 (length 2) or by
2 to the power D, plus the low number, plus 1. The table shows the
result:

| Copy length | D | Smallest distance | Largest distance |
|--:|--:|--:|--:|
| 2 | any | 1 | 256 |
| 3 or more | 4 | 1 | 1024 |
| 3 or more | 5 | 1 | 2048 |
| 3 or more | 6 | 1 | 4096 |

Distance 1 is the most recent output byte. The copy proceeds byte by
byte, so a distance smaller than the length repeats the bytes just
written. (Public.)

### 3.4 The rule behind the codes

The codes are canonical Huffman codes with every bit inverted. (Public.)
Order the symbols by code length, then by symbol number. The first symbol
gets a code of all ones. Each following code of the same length is one
less, read as a binary number; when the length grows, first subtract one,
then append a one bit for each added length step. All three codes are
complete: no bit sequence is unassigned.

Number of codes of each length, as a check:

| Code length | Literals (256) | Lengths (16) | Distances (64) |
|--:|--:|--:|--:|
| 1 | 0 | 0 | 0 |
| 2 | 0 | 1 | 1 |
| 3 | 0 | 3 | 0 |
| 4 | 1 | 3 | 2 |
| 5 | 11 | 4 | 4 |
| 6 | 20 | 3 | 15 |
| 7 | 21 | 2 | 26 |
| 8 | 16 | 0 | 16 |
| 9 | 7 | 0 | 0 |
| 10 | 5 | 0 | 0 |
| 11 | 10 | 0 | 0 |
| 12 | 91 | 0 | 0 |
| 13 | 74 | 0 | 0 |

Code length of every literal byte, for those who build the table by rule:

| Bytes | Code lengths of the 16 bytes |
|--|--|
| 00-0F | 11 12 12 12 12 12 12 12 12 8 7 12 12 7 12 12 |
| 10-1F | 12 12 12 12 12 12 12 12 12 12 13 12 12 12 12 12 |
| 20-2F | 4 10 8 12 10 12 10 8 7 7 8 9 7 6 7 8 |
| 30-3F | 7 6 7 7 7 7 8 7 7 8 8 12 11 7 9 11 |
| 40-4F | 12 6 7 6 6 5 7 8 8 6 11 9 6 7 6 6 |
| 50-5F | 7 11 6 6 6 7 9 8 9 9 11 8 11 9 12 8 |
| 60-6F | 12 5 6 6 6 5 6 6 6 5 11 7 5 6 5 5 |
| 70-7F | 6 10 5 5 5 5 8 7 8 8 10 11 11 12 12 12 |
| 80-8F | 13 13 13 13 13 13 13 13 13 13 13 13 13 13 13 13 |
| 90-9F | 13 13 13 13 13 13 13 13 13 13 13 13 13 13 13 13 |
| A0-AF | 13 13 13 13 13 13 13 13 13 13 13 13 13 13 13 13 |
| B0-BF | 12 12 12 12 12 12 12 12 12 12 12 12 12 12 12 12 |
| C0-CF | 12 12 12 12 12 12 12 12 12 12 12 12 12 12 12 12 |
| D0-DF | 12 12 12 12 12 12 12 12 12 12 12 12 12 12 12 12 |
| E0-EF | 13 12 13 13 13 12 13 13 13 12 13 13 13 13 12 13 |
| F0-FF | 13 13 12 12 12 13 13 13 13 13 13 13 13 13 13 13 |

## 4. Ending and errors

- **Truncated input:** the input ends before the end code is complete.
  Error. (DECISION; matches Reference.)
- **Distance too large:** a copy that reaches before the first output
  byte. Error. (Reference: `blast` stops with an error. DECISION: never
  substitute zeros.)
- **Declared size:** in the `.Z` archive and in `_INST32I.EX_` the output
  must have exactly the size stored in the record. More output is an
  error and must be detected before it is written. Less output is an
  error. (DECISION. All 6424 compressed members of 1806 real `.Z` files
  satisfy it.)
- **Input left over** after the end code but inside the compressed size
  of the member: ignore it. (DECISION. None of the same 6424 members has any.)
- An **empty file** is the four bytes `00 06 01 FF` (Observed, in
  `ODBC.Z`). A zero-length compressed member with original size 0 is also
  accepted. (DECISION.)

## 5. Safety requirements

- **Memory:** one window of 4096 bytes is enough. A decoder that keeps
  the whole output must grow it as data arrives and not allocate a
  declared size up front.
- **Expansion:** a copy of 518 bytes can cost 22 bits (D=4), so output is
  bounded by about 190 times the input. This is low enough to use as a
  sanity check: a declared size above 256 times the compressed size, plus
  518, cannot be genuine and should be rejected. (DECISION. Derivation:
  flag 1 + length code 7 + extra 8 + distance code at least 2 + low bits
  at least 4 = 22 bits when the length is 264 to 518, and 518 x 8 / 22 is
  188.)
- **No size stored:** TSComp members have no original size. Apply the
  caller's output limit while decoding. (DECISION.)
- Every read of the input is bounds checked; no read goes past the end of
  the member's compressed data even if the archive continues.
- Each item consumes at least 5 bits, so decoding time is linear in the
  input plus the output. No other limit is needed.

## 6. Test vectors

All values are hexadecimal. CRC is the CRC-32 used by ZIP. Vectors V2 to
V11 were made for this document; V1 is from a real archive and V0 is the
example from the public post.

| Id | Mode, D | Stream | Output | CRC-32 |
|---|---|---|---|---|
| V0 | 0, 4 | `00 04 82 24 25 8F 80 7F` | `AIAIAIAIAIAIA` (13 bytes) | 506B8690 |
| V1 | 0, 6 | `00 06 01 FF` | empty | 00000000 |
| V2 | 1, 4 | `01 04 62 D4 80 7F` | `AB` | 30694C07 |
| V3 | 1, 6 | `01 06 62 66 3E 20 22 0E F8 07` | `AbAbAbAbAb` CR LF (12 bytes) | 382E02AB |
| V4 | 0, 6 | `00 06 82 08 19 42 B4 AF 28 E0 1F` | `ABCDABE` | 83049848 |
| V5 | 0, 5 | `00 05 B0 64 D1 0A F0 1F 04 F8 6B E6 74 B7 00 07 FC 03` | 1044 bytes | 9ECB941D |
| V6 | 0, 6 | `00 06 00 02 FC 07 02 FE 01` | 519 zero bytes | 94E8DC66 |
| V7 | 0, 6 | `00 06 02 02 FC 07 02 FC 07 02 FC 07 02 FC 07 02 FC 07 02 FC 07 02 FC 07 44 05 30 0F 1C E0 3F C0 1F F0 0F` | 4102 bytes | 1005B3D8 |
| V8 | 0, 4 | `00 04 C2 88 19 0B F0 5F 02 DE 97 08 00 1F F0 0F` | 1040 bytes | AD356605 |
| V9 | 0, 5 | `00 05 90 A4 05 F8 1F 02 FC 0F 01 FE 87 00 FF 43 18 00 7E C0 3F` | 2098 bytes | D857A273 |
| V10 | 1, 6 | below | bytes 00 to FF in order | 29058C73 |
| V11 | 0, 4 | below | 1694 bytes, all `a` | B2775705 |

With `C7` in place of `8F`, V0 asks for a distance beyond the output and
must fail (section 6.2).

What the longer vectors contain:

| Id | Items in order (copy = length, distance) |
|---|---|
| V5 | `X` `Y` `Z`, (518, 1), (518, 519), (3, 1039), (2, 256), end |
| V6 | byte 00, (518, 1), end |
| V7 | byte 01, seven times (518, 1), `Q`, (468, 1), twice (3, **4096**), end. Tests the largest 4K distance |
| V8 | `a` `b` `c`, (518, 3), (503, 3), (16, **1024**), end |
| V9 | `H` `i`, four times (518, 2), (24, **2048**), end |
| V11 | `a`, then copies at distance 1 with the lengths 3 2 4 5 6 7 8 9 10 11 12 15 16 23 24 39 40 71 72 135 136 263 264 518, end. Reaches both ends of every length symbol |

V10 (every literal code):

```text
01 06 20 09 fc 81 1f f0 05 3e c0 1b 78 01 4f e0 01 97 18 b8 03 37 22 e0
0a 5c 80 33 70 02 8e c0 01 d8 03 3b 60 0b 6c 80 35 b0 02 24 81 25 b0 00
e6 c0 0c 98 7a 50 c2 01 26 a0 00 c6 20 87 4d 48 00 0b 6c 7c 29 1e 4c 5c
09 0e 36 16 26 0c 0c 74 e8 d0 80 11 48 a0 81 05 e2 c0 50 8c 2a 12 ba 28
50 a1 08 40 0c 4c 3e 32 8f 8b 04 a2 1c 36 0b 11 0c c8 a0 83 06 22 90 40
18 54 60 00 11 e8 3b 4c 06 dd a6 51 29 16 08 21 98 64 43 27 81 4c 53 15
19 02 3c 78 70 20 05 41 10 00 7a 40 17 e8 00 12 80 38 20 06 88 02 22 80
30 20 04 08 02 02 00 3f c0 07 f0 02 3c 00 37 c0 05 70 02 1c 00 3b c0 06
b0 02 2c 00 33 c0 04 30 02 0c 00 3d 40 07 d0 02 34 00 35 40 05 50 02 14
00 39 40 06 90 02 24 00 31 40 04 10 02 04 00 3e 80 07 e0 02 38 00 36 80
05 60 02 6d a0 05 34 81 06 50 07 6a 40 15 a8 00 65 a0 04 14 81 02 90 07
72 40 16 c8 00 69 20 05 24 81 04 10 07 62 40 14 88 00 61 20 04 04 81 00
e0 07 7c 80 17 f0 00 6e c0 05 38 01 07 60 07 6c 80 15 b0 00 66 c0 04 18
01 03 a0 07 74 80 16 d0 00 18 80 1a 40 07 d0 00 54 40 05 a0 00 c8 00 12
a0 04 10 01 04 00 1e 80 03 14 00 2c 00 03 40 03 72 40 06 48 01 28 00 12
80 00 c0 01 30 00 14 00 01 80 01 20 00 10 00 08 f8 07
```

V11 (every length symbol):

```text
00 04 c2 3e ec cc d0 43 1d ca 90 87 74 48 0c c9 21 66 88 1f 22 0c d1 87
30 0c e1 1f 42 60 08 fd 21 08 0c c1 7f 08 04 0c 81 ff 21 00 60 08 f0 1f
02 fe 01
```

### 6.1 Bit traces

Bits are numbered from 0 at the lowest bit of the first byte after the
two header bytes. Each group is shown in reading order.

V0, body `82 24 25 8F 80 7F`:

| Bits | Read | Meaning |
|--|--|---|
| 0-8 | `0` `10000010` | literal 41, `A` |
| 9-17 | `0` `10010010` | literal 49, `I` |
| 18-24 | `1` `00011`, then extra bit `1` | length symbol 9, base 10 + 1 = 11 |
| 25-30 | `11`, then `1000` | distance symbol 0, low bits 1: distance 2 |
| 31-46 | `1` `0000000` `11111111` | end code; bit 47 is padding |

V4, showing the two-bit low part of a length-2 copy, body
`82 08 19 42 B4 AF 28 E0 1F`:

| Bits | Read | Meaning |
|--|--|---|
| 0-35 | four times `0` + 8 bits | `A` `B` `C` `D` |
| 36-39 | `1` `101` | length symbol 1: length 2, no extra bits |
| 40-43 | `11` `11` | distance symbol 0, **two** low bits = 3: distance 4 |
| 44-52 | `0` + 8 bits | `E` |
| 53-68 | end code | |

V2, coded literals, body `62 D4 80 7F`:

| Bits | Read | Meaning |
|--|--|---|
| 0-6 | `0` `100011` | `A` |
| 7-14 | `0` `0010101` | `B` |
| 15-30 | end code | |

### 6.2 Vectors that must fail

| Stream | Reason |
|---|---|
| `02 06 01 FF` | literal mode 2 |
| `00 03 01 FF`, `00 07 01 FF` | dictionary parameter outside 4 to 6 |
| `00 06 01` | truncated in the end code |
| `00 06` | no bit stream |
| `00 04 82 24 25 C7 80 7F` | distance before the start of the output |
| `00 06 00 02 FC 07 02 FE 01` with declared size 518 | output longer than declared |

## 7. What real files use

| Property | Observed |
|---|---|
| Literal mode | always 0: 6424 members of `.Z` files, 837 TSComp members, and all 8 `_INST*.EX_` files examined |
| D = 6 | 6417 of the 6424 `.Z` members; all TSComp and `_INST*.EX_` members |
| D = 5 | none in the survey; written by the ICOMP "medium" setting (one test archive) |
| D = 4 | 7 of the 6424 (archives from 1999 and 2000); written by the ICOMP "fast" setting |

Mode 1 has **never** been seen in an InstallShield file. It is specified
because the header byte allows it and because other DCL users rely on it;
its tables are confirmed only by the reference decoders and the vectors
above.

## 8. Observed implementation gaps

- `blast` treats a copy that would start before the output as an error
  only during the first window; this is sufficient because later
  distances cannot exceed the window. An implementation must size the
  check by the output produced, not by the dictionary parameter.
- Some front ends copy the output without comparing it with the declared
  size. Compare it.

## 9. Clean-room feedback

Notes of the implementer, who worked from this document only. All vectors
of section 6 decode with the stated sizes and CRC-32s, and every truncation
of them fails. The code tables were built from the lengths in section 3.4;
an encoder built from the bit strings in sections 3.1 to 3.3 agrees with
them. No correction was needed.
