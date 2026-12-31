# Branch (BCJ) filters of the .xz format

Format specification for clean-room implementation. This document
describes the eight branch filters that an `.xz` Block can name in its
filter chain: x86, PowerPC, IA-64, ARM, ARM Thumb, SPARC, ARM64 and
RISC-V. Both directions are covered: *encoding* (done before
compression) and *decoding* (done after decompression).

- how a Block names a filter, its properties and its place in a chain
  (section 2);
- rules common to all filters: position, end of data, reversibility
  (section 3), and data that arrives in pieces (section 4);
- the filters one by one, each with a worked example (sections 5 to 12);
- decisions, ambiguous cases, implementation gaps, vectors and open
  points (sections 13 to 17).

The `.xz` container itself, LZMA2 and Delta are out of scope. The
document contains no program code and no pseudo-code.

## 1. How to read this document

### 1.1 Provenance

- Filter IDs, properties, alignments and chain rules come from *The .xz
  File Format* 1.2.1, sections 3.1.5 and 5 (**the format document**). It
  does not say how any filter works: it names them only.
- The transformations were derived from the filters of liblzma (0BSD;
  **the reference implementation**).
- All rules were then compared with the program `xz` 5.8.4 run as a
  **black box**, with a throwaway model written by the specification's
  author from the wording below (kept outside the repository). Data were
  passed through one branch filter alone, in both directions, by
  combining raw LZMA2 with and without that filter. Several hundred
  inputs per filter, of 0 to 300,001 bytes, with byte values chosen to
  hit the matching rules often and with random start offsets including
  ones near 2^32, gave identical bytes in both directions.

### 1.2 Evidence labels

- **FORMAT**: stated by the format document.
- **TESTED**: observed with `xz` 5.8.4.
- **REFERENCE-ONLY**: deduced from the reference implementation, not
  observed.
- **DECISION**: a choice made by this specification (section 13).

A statement without a label in sections 3 to 12 is TESTED.

### 1.3 Terms and conventions

| Term | Meaning |
|:--|:--|
| plain data | The data before encoding, which is also the data after decoding. |
| filtered data | The data after encoding. |
| offset *i* | The place of a byte in the data of one Block, counted from 0. |
| start offset *S* | The 32-bit number of section 2.2. |
| position of offset *i* | *S* + *i*, modulo 2^32. |
| scan | All filters walk the data once from low to high offsets. The *scan offset* is where they look next. |
| relative value | What an instruction stores: a distance from the instruction. |
| absolute value | Relative value plus position: what filtered data store. |

- Encoding **adds** a position-dependent amount to a field; decoding
  **subtracts** the same amount.
- Hexadecimal numbers have the prefix `0x`. Byte sequences are
  hexadecimal in data order; spaces in them have no meaning.
  Bit 0 is the least significant bit of a value or byte. "Bits 9–11"
  includes both ends.
- "Little-endian word" means four consecutive bytes, least significant
  first; "big-endian word" the opposite order.
- "Sign-extended from bit *n*" means that all bits above *n* are set to
  the value of bit *n*.
- "Left alone" means that the bytes are the same in the output.

## 2. Place in the .xz format

### 2.1 Filter IDs

FORMAT, all TESTED:

| Filter ID | Filter | Alignment | `xz` option |
|:--|:--|--:|:--|
| `0x04` | x86, 32 and 64 bit | 1 | `--x86` |
| `0x05` | PowerPC, big-endian instructions | 4 | `--powerpc` |
| `0x06` | IA-64 (Itanium) | 16 | `--ia64` |
| `0x07` | ARM, 32-bit little-endian instructions | 4 | `--arm` |
| `0x08` | ARM Thumb, little-endian instructions | 2 | `--armthumb` |
| `0x09` | SPARC | 4 | `--sparc` |
| `0x0A` | ARM64 | 4 | `--arm64` |
| `0x0B` | RISC-V, 32 and 64 bit | 2 | `--riscv` |

The byte order in the table is that of the *instructions*. It is part of
the filter and is never configured.

### 2.2 Properties: the start offset

- The Size of Properties field is **0 or 4** (FORMAT). Every other size
  is an error (TESTED with 1, 2, 3, 5 and 8).
- With size 0 the start offset is 0.
- With size 4 the properties are the start offset, an unsigned 32-bit
  little-endian integer. The value 0 stored in four bytes is valid and
  means the same as size 0 (TESTED).
- The start offset must be a multiple of the alignment of the filter;
  otherwise the file is invalid (FORMAT, TESTED for every filter). For
  x86 every value is allowed. For ARM64 a multiple of 4 is enough; the
  page size of 4096 matters for the compression ratio only.
- An encoder omits the properties when the start offset is 0 and writes
  four bytes otherwise (TESTED).

The Filter Flags field of a branch filter therefore is one of these
(both sizes are below 128, so ID and size take one byte each):

| Bytes | Meaning |
|:--|:--|
| `04 00` | x86, start offset 0 |
| `04 04 00100000` | x86, start offset 0x1000 |
| `0B 04 02000000` | RISC-V, start offset 2 |

### 2.3 Place in the chain

- A chain has 1 to 4 filters. A branch filter must **not be the last
  one** (FORMAT, TESTED); the last one is LZMA2. So there are at most
  three branch filters in a chain.
- Branch filters may be combined with each other and with Delta in any
  order, and the same one may occur more than once with equal or
  different start offsets (TESTED).
- Filter 0 is nearest to the plain data. An encoder applies filter 0
  first, a decoder undoes the last filter first and filter 0 last. Each
  filter sees the output of its neighbour as its data.
- Branch filters never change the length of the data. Offsets and
  sizes are therefore the same at every place in the chain, except for
  the compressed data behind LZMA2.
- Each filter in a chain has its own start offset, scan offset, end of
  data handling and (x86) history. They do not influence each other.
- The Check of a Block is computed over the plain data, that is after
  *all* filters are undone. The Uncompressed Size fields are the same
  before and after a branch filter.

### 2.4 Scope: one Block

A chain belongs to one Block. **At the start of every Block** the
position starts again at the start offset given in *that* Block's
header, the scan offset is 0 and the x86 history is empty (TESTED:
vector file-blocks). Nothing carries over from an earlier Block or
Stream, even if the headers are equal. The boundaries of LZMA2 chunks
inside a Block, including dictionary and state resets, have no meaning
for a branch filter.

### 2.5 What can fail

Only the checks of sections 2.2 and 2.3 can fail. The transformations
themselves accept every byte sequence of every length, including length
0, in both directions, and never report an error.

## 3. Rules common to all filters

### 3.1 The eight filters at a glance

| Filter | Scan step | Bytes needed at the scan offset | Largest untouched tail | History |
|:--|:--|--:|--:|:--|
| x86 | 1; 5 after a conversion | 5 | 4 | up to 3 bytes back (section 5.2) |
| PowerPC | 4 | 4 | 3 | none |
| IA-64 | 16 | 16 | 15 | none |
| ARM | 4 | 4 | 3 | none |
| ARM Thumb | 2; 4 after a conversion | 4 | 3 | none |
| SPARC | 4 | 4 | 3 | none |
| ARM64 | 4 | 4 | 3 | none |
| RISC-V | 2, 4, 6 or 8 (section 12.2) | 8 | 7 | none |

"None" means that the result for a unit depends only on its own bytes
and its position, and on the scan offset having reached it.

### 3.2 End of the data

A filter looks at a scan offset only if the "bytes needed" of the table
all exist before the end of the Block's data. As soon as they do not,
the scan is over, and **all remaining bytes are left alone**, in both
directions. There is no padding with zeros and no special case for a
shorter instruction. Consequences:

- Data shorter than the needed number of bytes are unchanged.
- The remaining bytes may contain something that looks convertible. For
  RISC-V it may even be a complete 4-byte instruction (section 12.2).
- The bytes needed may end exactly at the end of the data: five bytes
  are enough for x86, 16 for IA-64.

### 3.3 Position arithmetic

- The position is a 32-bit number and wraps from 0xFFFFFFFF to 0. The
  wrap is not an error and has no other effect. It can happen after 4
  GiB of data or, with a large start offset, after a few bytes.
- Every filter keeps only a number of low bits of its sums that is at
  most 32. So an implementation may count in a wider type and reduce at
  the end; the result is the same.
- Offsets count from the start of the Block, not from the start of an
  executable inside it. The filters do not parse files; they transform
  everything that looks like an instruction, also in text and pictures.
- With the 2-, 4- and 16-byte filters the scan offsets are multiples of
  the alignment from the start of the *Block*. An instruction at any
  other offset is not seen.

### 3.4 Reversibility

For every byte sequence and every permitted start offset, decoding the
encoded data gives the original data, and encoding the decoded data also
gives the original data (TESTED with random input). So:

- encoder and decoder make the same decisions at the same offsets: each
  matching rule looks only at bits that a conversion does not change, or
  that it changes in a controlled way (x86, RISC-V);
- each vector in section 15 is a test of both directions.

## 4. Data that arrive in pieces

The result is defined by the complete data of a Block. The way they are
cut into pieces must not be visible in the output. A streaming
implementation has to keep the following between two pieces.

1. **Unfinished bytes.** After the scan has stopped, the bytes from the
   scan offset to the end of the piece are not final. They are held back
   and put in front of the next piece. Their number is at most the
   "largest untouched tail" of section 3.1. Everything before the scan
   offset is final and may be handed on. Only when the end of the Block
   is reached are the held-back bytes handed on, unchanged.
2. **The position** of the scan offset: the start offset plus the number
   of bytes that were finished so far (not the number received).
3. **x86 only: the history**, which is for each of the three bytes before
   the scan offset whether it is a *pending* opcode (section 5.2). These
   bytes may have been handed on already, so three yes/no values are
   kept. They are all "no" at the start of a Block and directly after a
   conversion.

Further notes:

- After an instruction was skipped or converted, the scan offset may be
  the end of the piece but never lies behind it, because no step is
  longer than the number of bytes needed.
- A piece can be as small as one byte, and it can be empty. Neither
  means the end of the data. The end must be signalled separately; in an
  `.xz` file it is the LZMA2 end marker of the Block.
- When the available bytes are too few to go on, more input is needed
  before any output can be produced. This is not an error and not an
  end.
- Fixed-size buffers have no influence. (The filter of the same name in
  some other archive formats behaves differently, see section 14.)
- An implementation that has the whole Block in memory can transform it
  in place in one scan and needs none of this.

## 5. x86 (`0x04`)

### 5.1 What is looked for

The one-byte opcodes `E8` (CALL) and `E9` (JMP), followed by a 32-bit
little-endian displacement, counted from the end of the 5-byte
instruction. x86 instructions have no alignment, so every offset is
tried. In the following the opcode is at offset *p*, the operand is the
little-endian word *V* at *p*+1 to *p*+4, and the byte at *p*+4 is its
**top byte**. The **amount** *A* is the position of the opcode plus 5,
modulo 2^32.

Two-byte conditional jumps (`0F 80` to `0F 8F`) are not converted.

### 5.2 Pending opcodes

The scan offset moves up by 1 past every byte that is neither `E8` nor
`E9`. At an `E8` or `E9` the filter decides whether to convert. If it does
not convert, the opcode becomes **pending**, and the scan goes on at
*p*+1, so inside the operand. If it converts, the scan goes on at *p*+5;
the operand bytes are never themselves tried as opcodes.

A pending opcode has an influence on opcodes up to three bytes after it,
because their operands overlap. For the opcode at *p*, a **preceding
pending opcode at distance *d*** (1, 2 or 3) exists if the byte at *p*−*d*

- is `E8` or `E9`, and
- was visited by the scan and not converted: it does not belong to a
  converted 5-byte instruction and does not lie before the start of the
  Block.

Opcodes at distance 4 or more have no influence at all.

### 5.3 The decision

The opcode at *p* is converted if all of these hold; otherwise it becomes
pending.

1. The bytes *p*+1 to *p*+4 exist.
2. The top byte is `00` or `FF`.
3. There is at most one preceding pending opcode at the distances 1 to 3.
4. If there is one, at distance *d*, the byte at *p*+4−*d* is neither
   `00` nor `FF`. That byte is the place of the top byte of the pending
   opcode's own operand.

If condition 1 fails, the scan has ended (section 3.2).

### 5.4 The conversion

1. The first result is *V* + *A* when encoding, *V* − *A* when decoding,
   modulo 2^32.
2. If there is no preceding pending opcode, the first result is final.
3. If there is one at distance *d*, look at the byte of the first result
   that will be stored at *p*+4−*d*:

   | *d* | Offset of the byte looked at | Bits of the result | Low bits to invert |
   |--:|:--|:--|:--|
   | 1 | *p*+3 | 16–23 | the low 24 (0–23) |
   | 2 | *p*+2 | 8–15 | the low 16 (0–15) |
   | 3 | *p*+1 | 0–7 | the low 8 (0–7) |

   If that byte is neither `00` nor `FF`, the first result is final. If
   it is `00` or `FF`, invert the low bits given in the last column,
   leave the higher bits as they are, and then add *A* (encoding) or
   subtract *A* (decoding) **once more**, modulo 2^32. That is the final
   result.
4. Store bits 0–23 of the final result, little-endian, at *p*+1 to *p*+3.
   Store at *p*+4 the byte `FF` if bit 24 of the final result is 1, else
   `00`. Bits 25–31 are dropped.
5. The scan goes on at *p*+5 with no pending opcodes.

A third pass is never needed. The low 24, 16 or 8 bits of the final
result after step 3 are simply the inverted low bits of the operand
before the conversion: the amount is added once before and once after
the inversion and cancels out. The byte looked at was not `00` or `FF`
before (condition 4), so its inverse is not either.

The purpose of step 3 is that the pending opcode looks the same to the
decoder as to the encoder: the byte that was not `00` or `FF` in the plain
data is not `00` or `FF` in the filtered data either.

### 5.5 State

Between two scan offsets only the scan offset and the pending flags for
the distances 1, 2 and 3 are needed. When the scan moves up by one byte,
distance 1 becomes 2, 2 becomes 3, and 3 is forgotten; the new distance 1
is the byte just passed. It is not necessary to store whether the top
byte of a pending opcode was `00` or `FF`: the byte tested by condition 4
is the same byte and has not changed since.

### 5.6 Worked examples

**Ordinary call**, start offset 0, vector x86-1. Data
`90 E8 00000000 90 90`. The opcode is at offset 1. Top byte `00`, no
pending opcode. *A* is 0 + 1 + 5 = 6, *V* is 0, so the result is 6 and
the bytes become `90 E8 06000000 90 90`. The scan goes on at offset 6.
Decoding: 6 − 6 = 0.

**Bit 24**, start offset 0, vector x86-4. Data `E8 FFFFFF00`: *V* is
0x00FFFFFF, *A* is 5, the sum is 0x01000004. Bit 24 is 1, so the top byte
is `FF`: `E8 040000FF`. Decoding: 0xFF000004 − 5 = 0xFEFFFFFF; bit 24 is
0, so the top byte is `00` and the original returns.

**Second pass**, start offset 0x100, vector x86-12, data `E8 E8 10FFFE 00`:

1. Offset 0: the top byte (offset 4) is `FE`. Not converted; pending.
2. Offset 1: the top byte (offset 5) is `00`. There is one pending
   opcode at distance 1. The byte at 1 + 4 − 1 = 4 is `FE`, neither `00`
   nor `FF`, so the opcode is converted.
3. *A* is 0x100 + 1 + 5 = 0x106. *V* is 0x00FEFF10. The first result is
   0x00FF0016. Its bits 16–23 are `FF`, so a second pass is needed.
4. Inverting the low 24 bits gives 0x0000FFE9; adding 0x106 gives
   0x000100EF.
5. Stored: `EF 00 01`, and `00` because bit 24 is 0. Filtered data:
   `E8 E8 EF0001 00`.

Decoding the filtered data: at offset 1, *V* is 0x000100EF and the first
result 0x0000FFE9. Bits 16–23 are `00`; inverting the low 24 bits gives
0x00FF0016, and subtracting 0x106 again gives 0x00FEFF10.

**Consumed bytes**, start offset 0, vector x86-20, data `E8 0000E800 E8 10000000`. The
opcode at 0 is converted (`05 00 E8 00`) and the scan goes on at 5. The
byte at 3 is `E8` and lies at distance 2 from 5, but it belongs to a
converted instruction, so it is not pending. The opcode at 5 is converted
with *A* = 10: `E8 1A000000`. Had the byte counted as pending, the `00`
at offset 7 would have forbidden the conversion.

## 6. PowerPC (`0x05`)

Scan units are 4 bytes. Each unit is a **big-endian** word.

- **Match**: bits 26–31 are 18 (binary 010010) and bits 0–1 are binary
  01. This is the instruction `bl`: AA (absolute) 0, LK (link) 1. In
  bytes: the first byte is `48` to `4B` and the low two bits of the
  fourth are 01. `b`, `ba` and `bla` are left alone.
- **Field**: bits 2–25, a displacement in words (24 bits).
- **Amount**: the position of the word divided by 4.
- **Result**: field plus (encoding) or minus (decoding) amount, modulo
  2^24, stored in bits 2–25. All other bits are unchanged.

It is the same to say that the word with bits 0–1 and 26–31 cleared is a
byte displacement to which the position is added modulo 2^26.

**Worked example**, start offset 0x1000, vector powerpc-2: data
`4BFFFFF1 4800000D`. First word: byte displacement 0x3FFFFF0 (−16);
position 0x1000; sum 0x0FF0; stored `48000FF1`. Second word: 0xC +
0x1004 = 0x1010; stored `48001011`.

## 7. IA-64 (`0x06`)

### 7.1 Bundle layout

Scan units are 16-byte bundles. A bundle is read as one little-endian
128-bit number, so bundle bit *n* is bit (*n* modulo 8) of byte (*n*
divided by 8, rounded down). Bits 0–4 are the **template**; three 41-bit
**slots** follow, starting at the bundle bits 5, 46 and 87.

The template decides which slots can hold a branch instruction:

| Template (hexadecimal) | Slots examined |
|:--|:--|
| `10`, `11` | 2 |
| `12`, `13` | 1 and 2 |
| `16`, `17` | 0, 1 and 2 |
| `18`, `19` | 2 |
| `1C`, `1D` | 2 |
| all others (`00`–`0F`, `14`, `15`, `1A`, `1B`, `1E`, `1F`) | none |

### 7.2 Match and conversion in one slot

Bit numbers in the second column count from the lowest bit of the slot;
the other columns are the same bits as bundle bits.

| Field | Slot bits | Slot 0 | Slot 1 | Slot 2 |
|:--|:--|:--|:--|:--|
| major opcode, must be 5 | 37–40 | 42–45 | 83–86 | 124–127 |
| branch type, must be 0 | 9–11 | 14–16 | 55–57 | 96–98 |
| low 20 bits of the displacement | 13–32 | 18–37 | 59–78 | 100–119 |
| bit 20 (sign) of the displacement | 36 | 41 | 82 | 123 |

- **Match**: major opcode 5 and branch type 0 (`br.call`, target relative
  to the bundle). No other bit is tested. In particular the slot bits
  0–5 (qualifying predicate), 6–8, 12 and 33–35 can have any value.
- **Field**: the 21-bit number made of the two displacement parts. It
  counts bundles.
- **Amount**: the position of the *bundle* divided by 16. It is the same
  for all three slots.
- **Result**: field plus or minus amount, modulo 2^21, put back into the
  two parts. All other bits of the bundle are unchanged.

The slots of a bundle do not overlap, so the order in which they are
handled does not matter. The template is never changed.

### 7.3 Worked example

Start offset 0x20, vector ia64-1:
`10000000 01000000 00020000 30120050`.

1. The low five bits of the first byte are `10`: only slot 2 is examined.
2. Bundle bits 124–127 are the high half of the last byte: 5. Bundle bits
   96–98 are the low three bits of byte 12 (`30`): 0. Match.
3. Bits 100–119 are the high half of byte 12 (3), byte 13 (`12`) and byte
   14 (`00`): 0x00123. Bit 123 is bit 3 of the last byte: 0. The field is
   0x123.
4. The amount is 0x20 / 16 = 2; the result 0x125.
5. Only byte 12 changes: `10000000 01000000 00020000 50120050`.

## 8. ARM (`0x07`)

Scan units are 4 bytes. Each is a little-endian word.

- **Match**: the fourth byte is `EB`: `BL` with the condition "always".
  `B` (`EA`), `BL` with any other condition (`0B`, `1B` and so on) and
  `BLX` (`FA`, `FB`) are left alone.
- **Field**: bits 0–23, that is the first three bytes, little-endian: a
  displacement in words.
- **Amount**: (position + 8) divided by 4. The program counter of an ARM
  instruction reads as its address plus 8.
- **Result**: field plus or minus amount, modulo 2^24. The fourth byte is
  unchanged.

**Worked example**, start offset 0x8000, vector arm-2: data
`FDFFFFEB FEFFFFEB`. First word: field 0xFFFFFD (−3), amount 0x8008 / 4 =
0x2002, result 0x1FFF: `FF1F00EB`. Second word: field 0xFFFFFE, amount
0x800C / 4 = 0x2003, result 0x2001: `012000EB`.

## 9. ARM Thumb (`0x08`)

The scan moves in steps of 2 bytes over little-endian 16-bit
*halfwords*. The instruction `BL` consists of two halfwords.

- **Match**: bits 11–15 of the halfword at the scan offset are binary
  11110 **and** bits 11–15 of the following halfword are binary 11111. In
  bytes: the second byte is `F0` to `F7` and the fourth `F8` to `FF`.
- **No match**: the scan offset moves up by 2.
- **Field**: 22 bits. The high 11 are bits 0–10 of the first halfword,
  the low 11 are bits 0–10 of the second. It is a displacement in
  halfwords.
- **Amount**: (position of the first halfword + 4) divided by 2.
- **Result**: field plus or minus amount, modulo 2^22, put back the same
  way. Bits 11–15 of both halfwords are unchanged.
- After a conversion the scan offset moves up by 4, so the second
  halfword is not tried as a first one.

Four bytes are needed at the scan offset even if the first halfword
alone shows that there is no match. This has no visible effect.
`BLX` (second halfword with binary 11101) and the longer Thumb-2 form of
`BL` (second halfword with bit 13 or bit 11 clear) are left alone.

**Worked example**, start offset 0, vector armthumb-3: data
`00F0 00F0 01F8 01F8`. The halfwords are 0xF000, 0xF000, 0xF801, 0xF801.
At offset 0 the second halfword does not match. At offset 2 the pair is
0xF000, 0xF801: field 1, amount (2 + 4) / 2 = 3, result 4: 0xF000,
0xF804. The scan goes on at offset 6, where only two bytes are left.
Filtered data: `00F0 00F0 04F8 01F8`.

## 10. SPARC (`0x09`)

Scan units are 4 bytes. Each is a **big-endian** word. The instruction
`call` has bits 30–31 equal to binary 01 and a 30-bit displacement in
words.

- **Match**: bits 30–31 are binary 01 and bits 22–29 are either all 0 or
  all 1. In bytes: the first byte is `40` and the high two bits of the
  second are 00, or the first byte is `7F` and the high two bits of the
  second are 11. This accepts the displacements from −2^22 to 2^22 − 1
  words. Longer calls are left alone.
- **Field**: the low 23 bits (0–22). Bit 22 is the sign.
- **Amount**: the position divided by 4.
- **Result**: field plus or minus amount, modulo 2^23, then sign-extended
  from bit 22 to bit 29. Bits 30–31 stay binary 01.

The sign extension keeps the result inside the accepted range, so the
other direction recognises it.

**Worked example**, start offset 0x10, vector sparc-3, first word
`403FFFFF`: field 0x3FFFFF, amount 4, result 0x400003. Bit 22 is 1, so the
bits 23–29 are set: `7FC00003`. Decoding: 0x400003 − 4 = 0x3FFFFF, bit 22
is 0: `403FFFFF`.

## 11. ARM64 (`0x0A`)

Scan units are 4 bytes. Each is a little-endian word. Two instructions
are converted.

### 11.1 BL

- **Match**: bits 26–31 are binary 100101. In bytes: the fourth byte is
  `94` to `97`.
- **Field**: bits 0–25, a displacement in words. All values are accepted.
- **Amount**: the position divided by 4.
- **Result**: field plus or minus amount, modulo 2^26.

`B` (bits 26–31 binary 000101) is left alone.

### 11.2 ADRP

- **Match**: bit 31 is 1 and bits 24–28 are binary 10000. Bits 29–30 are
  part of the field. In bytes: the fourth byte is `90`, `B0`, `D0` or
  `F0`. `ADR` (bit 31 clear) is left alone.
- **Field**: a signed 21-bit number of 4096-byte pages. Its bits 0–1 are
  the instruction bits 29–30, its bits 2–20 are the instruction bits
  5–23.
- **Range check**: only fields from −2^17 to 2^17 − 1 (−512 MiB to just
  below +512 MiB) are converted; this means that the field bits 17–20 are
  either all 0 or all 1. Others are left alone.
- **Amount**: the position divided by 4096, rounded down. The low 12 bits
  of the position are dropped *before* the addition; there is no
  rounding to the nearest page.
- **Result**: the low 18 bits of field plus or minus amount, sign-extended
  from bit 17 to bit 20, put back into the same places. Bit 31, bits 24–28
  and the register number (bits 0–4) are unchanged.

The range check looks at the field before the conversion, in both
directions. The sign extension keeps the result in the range.

### 11.3 Worked examples

**ADRP**, start offset 0x3000, vector arm64-3, second word
`FEFFFFB0` = 0xB0FFFFFE at position 0x3004. Bits 29–30 are 01, bits 5–23
are all 1: the field is 0x1FFFFD (−3). The amount is 3. The result is 0:
bits 29–30 and 5–23 are cleared and `1E000090` is stored (register 30).

**Range limit**, start offset 0x5000, vector arm64-5, first word
`E3FF0FF0` = 0xF00FFFE3. The field is 0x1FFFF, the largest accepted. The
amount is 5, the sum 0x20004; its bit 17 is 1, so the bits 18–20 are set:
0x1E0004. Stored: 0x90F00023 = `2300F090`.

**BL**, start offset 0x4000, vector arm64-2, first word `00F0FF97` =
0x97FFF000: field 0x3FFF000 (−0x1000 words), amount 0x1000, result 0:
`00000094`.

## 12. RISC-V (`0x0B`)

### 12.1 Instructions concerned

The filter converts `JAL` with the link registers x1 and x5, and pairs of
`AUIPC` and an instruction right after it that uses the register set by
the `AUIPC`. Unlike the other filters it also *rearranges* the bits, and
it stores absolute values in big-endian order. And it has an **escape**:
data that already look like a filtered pair before encoding are changed
into something else, so that the decoder can tell both cases apart.

Bit fields of the little-endian words that matter:

| Word | Bits | Contents |
|:--|:--|:--|
| `JAL` | 0–6 | opcode, binary 1101111 (0x6F) |
| | 7–11 | rd, the link register |
| | 12–19 | bits 12–19 of the displacement |
| | 20 | bit 11 of the displacement |
| | 21–30 | bits 1–10 of the displacement |
| | 31 | bit 20 (sign) of the displacement |
| `AUIPC` | 0–6 | opcode, binary 0010111 (0x17) |
| | 7–11 | rd |
| | 12–31 | bits 12–31 of the value added to the program counter |
| second word | 0–1 | binary 11 for every instruction that is not a 16-bit one |
| | 15–19 | rs1, the base register |
| | 20–31 | signed 12-bit immediate |

### 12.2 The scan

At every scan offset, **8 bytes** must exist up to the end of the data,
whatever stands there (section 3.2). So a `JAL` in the last 4 to 7 bytes
is left alone although it would fit. With 8 bytes available, the first
row that applies decides. "First word" and "second word" are the
little-endian words at the scan offset and 4 bytes after it.

| Case | Condition | Action | Scan offset moves by |
|:--|:--|:--|--:|
| 1 | first word bits 0–6 are 0x6F and rd is x1 or x5 | convert the `JAL` (12.3) | 4 |
| 2 | bits 0–6 are 0x6F, any other rd | none | 2 |
| 3 | bits 0–6 are 0x17, rd is neither x0 nor x2, and the second word *is a partner* | *ordinary pair* (12.4) | 8 |
| 4 | bits 0–6 are 0x17, rd is neither x0 nor x2, no partner | none | **6** |
| 5 | bits 0–6 are 0x17, rd is x2, and the first word *is in packed form* | *packed pair* (12.4) | 8 |
| 6 | bits 0–6 are 0x17, rd is x0; or rd is x2 but not packed form | none | 4 |
| 7 | anything else | none | 2 |

- The second word **is a partner** if its bits 0–1 are both 1 and its
  bits 15–19 equal the rd of the first word. Nothing else about it is
  tested; it need not be a known instruction. It can be a store, whose
  immediate is laid out differently; it is still treated as described
  here.
- The first word **is in packed form** if, besides opcode 0x17 and rd =
  x2, its bits 12–13 are both 1 and its bits 27–31, as a number, are
  neither 0 nor 2.

The same table holds for encoding and decoding. What cases 3 and 5 do
depends on the direction.

The step of 6 in case 4 is part of the format. The two bytes after the
`AUIPC` (offsets +4 and +5) are not tried as the start of an instruction,
but those at +6 are. A smaller step could change bytes that decided that
there is no partner, and the decoder would then see a different picture.
A larger one, or 4, gives different output from `xz`.

### 12.3 JAL

The displacement is a 21-bit signed number of bytes with bit 0 equal to
0. The amount is the position of the instruction. Sums are modulo 2^21.
The filtered form keeps the first byte and the low half of the second
byte, and stores the absolute value like this:

| Byte of the instruction | Bits | Plain: displacement bits | Filtered: absolute value bits |
|--:|:--|:--|:--|
| 1 | 0–3 | (rd) | (rd, unchanged) |
| 1 | 4–7 | 12–15 | 17–20 |
| 2 | 0–3 | 16–19 | 9–12 |
| 2 | 4 | 11 | 13 |
| 2 | 5–7 | 1–3 | 14–16 |
| 3 | 0–6 | 4–10 | 1–7 |
| 3 | 7 | 20 | 8 |

Bytes are numbered from 0. In each row the lowest bit of the byte part
holds the lowest of the value bits. So in the filtered form, the high half of
byte 1, then byte 2, then byte 3 hold bits 20 down to 1 of the absolute
value in big-endian order.

- **Encoding**: collect the displacement from the plain layout, add the
  position, write the filtered layout.
- **Decoding**: collect the absolute value from the filtered layout,
  subtract the position, write the plain layout.

In terms of bytes, case 1 is: byte 0 is `EF`, and the low half of byte 1
is `0` (x1) or `2` (x5). With byte 0 equal to `6F`, rd is even, so it is
always case 2.

### 12.4 AUIPC pairs

Two layouts of the 8 bytes occur.

**Ordinary pair**: first word `AUIPC` with a register R (neither x0 nor
x2), second word a partner with rs1 = R.

**Packed pair**: first word opcode 0x17 with rd = x2, whose bits 12–31
hold the **bits 0–19 of the partner**; then four bytes that hold a 32-bit
number. Because the partner has its bits 0–1 set, bits 12–13 of the
packed first word are set; because its rs1 is R, the bits 27–31 are R.
That is what the condition "in packed form" recognises, and how R is
recovered.

Four transformations follow. The first and second undo each other, and
so do the third and fourth.

| Direction | Found | Result | Number in the last four bytes |
|:--|:--|:--|:--|
| encoding | ordinary pair (case 3) | packed pair | absolute value, **big-endian** |
| decoding | packed pair (case 5) | ordinary pair | the same |
| encoding | packed pair (case 5) | ordinary pair | escape number, **little-endian**, no address |
| decoding | ordinary pair (case 3) | packed pair | the same |

**Encoding an ordinary pair.** The absolute value is the sum, modulo
2^32, of: bits 12–31 of the first word in their place (low 12 bits 0); the
12-bit immediate of the second word (its bits 20–31), sign-extended to 32
bits; and the position of the first word. The new first word has 0x17 in
bits 0–6, 2 in bits 7–11, and bits 0–19 of the old second word in bits
12–31. The absolute value is stored in the last four bytes as a
big-endian word.

**Decoding a packed pair.** Read the last four bytes as a big-endian word
and subtract the position of the first word, modulo 2^32: the distance.
The new second word has bits 12–31 of the old first word in bits 0–19 and
bits 0–11 of the distance in bits 20–31. The new first word has 0x17 in
bits 0–6, bits 27–31 of the old first word in bits 7–11, and in bits 12–31
the bits 12–31 of (distance + 0x800, modulo 2^32). The 0x800 makes up for
the sign of the 12-bit immediate.

**Encoding a packed pair (escape).** Read the last four bytes as a
**little-endian** word N. The new first word has 0x17 in bits 0–6, bits
27–31 of the old first word in bits 7–11, and bits 12–31 of N in bits
12–31, with **no** 0x800 added. The new second word has bits 12–31 of the
old first word in bits 0–19 and bits 0–11 of N in bits 20–31. The position
is not used.

**Decoding an ordinary pair (escape).** N has bits 12–31 of the first word
in bits 12–31 and bits 20–31 of the second word in bits 0–11, with **no**
sign extension. The new first word has 0x17 in bits 0–6, 2 in bits 7–11
and bits 0–19 of the old second word in bits 12–31. N is stored in the
last four bytes as a **little-endian** word. The position is not used.

All first words are written little-endian, as are the second words of
ordinary pairs.

### 12.5 Worked examples

**JAL**, start offset 0, vector riscv-1: data
`0100 EF204134 0100 0100`. Offset 0 is case 7. At offset 2, byte 0 is
`EF` and the low half of byte 1 is 0: case 1 with rd = x1.

- Byte 1 = `20`: displacement bits 12–15 are 2. Byte 2 = `41`: bits 16–19
  are 1, bit 11 is 0, bits 1–3 are 2 (value 4). Byte 3 = `34`: bits 4–10
  are 0x34 (value 0x340), bit 20 is 0. Displacement: 0x10000 + 0x2000 +
  0x340 + 4 = 0x12344.
- Position 2; absolute value 0x12346.
- Bits 17–20 are 0: byte 1 is `00`. Bits 9–16 are 0x91: byte 2 is `91`.
  Bits 1–8 are 0xA3: byte 3 is `A3`.

Filtered: `0100 EF0091A3 0100 0100`.

**Ordinary pair**, start offset 0x2000, vector riscv-6: data
`97503412 E78060FD`: `auipc ra,0x12345` and `jalr ra,-42(ra)`.

- First word 0x12345097: opcode 0x17, rd 1. Second word 0xFD6080E7: bits
  0–1 set, bits 15–19 are 1: a partner.
- Absolute value: 0x12345000 − 42 + 0x2000 = 0x12346FD6.
- Bits 0–19 of the second word are 0x080E7. New first word: 0x080E7117,
  bytes `17710E08`. Last four bytes: `12346FD6`.

Decoding `17710E08 12346FD6`: the first word 0x080E7117 has rd 2, bits
12–13 set and bits 27–31 equal to 1: packed form. The distance is
0x12346FD6 − 0x2000 = 0x12344FD6. Second word: 0x080E7 with 0xFD6 above
it: 0xFD6080E7. First word: 0x12344FD6 + 0x800 = 0x123457D6, of which bits
12–31 are 0x12345; with rd 1 and the opcode: 0x12345097.

**Escape**, start offset 0x2000, vector riscv-15, data `17F1080A 78563412 13000000`.

- First word 0x0A08F117: opcode 0x17, rd 2, bits 12–13 set, bits 27–31
  equal to 1: packed form, found while *encoding*.
- N is 0x12345678. New first word: bits 12–31 of N, rd 1, opcode:
  0x12345097, bytes `97503412`. New second word: 0x0A08F with 0x678 above
  it: 0x6780A08F, bytes `8FA08067`.

Decoding finds an ordinary pair with rd 1 and rs1 1 and puts back
0x0A08F117 and 0x12345678.

**Step of 6**, start offset 0, vector riscv-10: data
`17051000 EF00 EF001200 1300 0000 1300 0000`. The first word 0x00100517 is
`AUIPC` with rd 10. The second word 0x00EF00EF has bits 15–19 equal to 30:
no partner. The scan goes on at offset 6, where `EF001200` is a `JAL` with
rd x1 and displacement 0x20800. The absolute value is 0x20806, stored as
`EF100403`. The `EF` at offset 4 is never tried and stays as it is.

## 13. Decisions

| No. | Decision |
|:--|:--|
| D1 | A properties size other than 0 or 4, a misaligned start offset and a branch filter in the last place make the file **invalid**. They are not reported as "unsupported": the format document rules them out for these filter IDs. (`xz` prints "Unsupported options" for all three.) |
| D2 | A 4-byte properties field with the value 0 is accepted on reading. A writer uses the empty form. |
| D3 | The wrap of the position is silent. |
| D4 | An unknown filter ID stays unsupported. IDs that experimental versions of a filter used before its release are not accepted under the released name. |

## 14. Ambiguous cases and implementation gaps

Points where a plausible reading gives wrong output:

| Case | Correct behaviour | Vectors |
|:--|:--|:--|
| Is an opcode or instruction inside a converted one tried? | No. The scan continues behind the converted instruction. | x86-20, armthumb-3, riscv-13 |
| Does an `E8`/`E9` inside a converted operand count as pending? | No. | x86-20 |
| x86 opcode refused for its top byte only | It is pending all the same. | x86-11 to x86-16 |
| x86 opcode with top byte `00`/`FF` that was refused for another reason | It is pending, and because its top byte is `00`/`FF` it blocks the opcodes up to 3 bytes after it. | x86-19 |
| x86: from which sum is the top byte made? | From bit 24 of the *final* result, not of the first. | x86-13 |
| x86: exactly five bytes left | Converted. | x86-4 |
| x86 history at the start of a Block | The history is empty, whatever the previous Block ended with. | file-blocks |
| PowerPC on little-endian code, ARM on big-endian code | No special handling; the words are read as this document says and will rarely match. | |
| IA-64: predicate and reserved bits | Not tested. | ia64-5 |
| SPARC, ARM64 `ADRP`: result leaves the accepted range | Wraps around inside the range (sign extension); never left alone after a match. | sparc-3, arm64-5 |
| ARM64: page of the position | Rounded down before the sum. | arm64-4 |
| RISC-V: `JAL` with 4 to 7 bytes left | Left alone. | riscv-4, riscv-5 |
| RISC-V: `AUIPC` without partner | Six bytes on, not 2, 4 or 8. | riscv-10 |
| RISC-V: `AUIPC` with rd x0, or x2 without packed form | Four bytes on. | riscv-12, riscv-16 |
| RISC-V: byte order of the last four bytes | Big-endian if they are an absolute value, little-endian if they are an escape number. | riscv-6, riscv-15 |
| RISC-V: 0x800 and sign extension | Only with absolute values, never with escape numbers. | riscv-6, riscv-15 |

Implementation gaps and differences:

- **Other formats' x86 filter.** The filter of the same name in FreeARC
  archives ([`../freearc/filters.md`](../freearc/filters.md), section 7)
  uses the same conversion but leaves alone an opcode with exactly five
  bytes left after a buffer refill, and data of five bytes in total. This
  must not be done for `.xz`, where nothing depends on a buffer. Code
  shared between both needs that difference as an option.
- **Old tools.** The ARM64 filter came with version 1.1.0 of the format
  document (2022, `xz` 5.4.0) and the RISC-V filter with 1.2.0 (2024, `xz`
  5.6.0). Older programs reject files that use them. A writer that wants
  to be read everywhere avoids both.
- **Flushing.** The reference encoder refuses to flush in the middle of
  the data (`LZMA_SYNC_FLUSH`) if a branch filter is in the chain, because
  the held-back bytes cannot be finished (REFERENCE-ONLY). A writer
  avoids the matter by writing whole Blocks.

## 15. Vectors: transformation only

Every row is one Block's data for one filter alone. **Encoding "Data"
gives "Filtered" and decoding "Filtered" gives "Data".** All rows were
made by `xz` 5.8.4 in both directions. The start offset is hexadecimal.
In the last column, byte, halfword and 8-digit values and IA-64 templates
are hexadecimal without a prefix; everything else without `0x` is
decimal.

### 15.1 x86

| Name | Start | Data | Filtered | What it shows |
|:--|:--|:--|:--|:--|
| x86-1 | `00000000` | `90E80000 00009090` | `90E80600 00009090` | An ordinary call; the next instruction is at 6. |
| x86-2 | `00000000` | `90909090 90E9F6FF FFFF` | `90909090 90E90000 0000` | E9, displacement -10, next instruction at 10: target 0. |
| x86-3 | `00000000` | `E8000000 01909090 90` | unchanged | Fourth operand byte is neither 00 nor FF. |
| x86-4 | `00000000` | `E8FFFFFF 00` | `E8040000 FF` | Sum 01000004: bit 24 is set, so the top byte becomes FF. |
| x86-5 | `00000010` | `E8F0FFFF 01E8F0FF FFFF` | `E8F0FFFF 01E80A00 0000` | First operand has top byte 01 and is left; the second, at position 0x15, sums to 0000000A. |
| x86-6 | `00401000` | `E8FB0F00 00C3` | `E8002040 00C3` | Start offset 00401000. |
| x86-7 | `FFFFFFFE` | `E8100000 00E9FCFF FFFF` | `E8130000 00E90400 0000` | Position passes 2^32 inside the first instruction. |
| x86-8 | `00000007` | `CCE80102 0300` | `CCE80E02 0300` | x86 accepts any start offset. |
| x86-9 | `00000000` | `E8000000` | unchanged | Four bytes: too short, unchanged. |
| x86-10 | `00000000` | `E8000000 00E80000 00` | `E8050000 00E80000 00` | Second opcode has only three operand bytes. |
| x86-11 | `00000000` | `E8E81020 3000` | `E8E81620 3000` | First opcode is pending (top byte 30) at distance 1; no second pass. |
| x86-12 | `00000100` | `E8E810FF FE00` | `E8E8EF00 0100` | Distance 1: the first sum is 00FF0016. |
| x86-13 | `00010000` | `E8E8FFFF FE00` | `E8E80000 0100` | Distance 1: sums 01000005, then 02010000; bit 24 is that of the second. |
| x86-14 | `00000100` | `E890E8F9 FE2200` | `E890E806 012400` | Distance 2: the first sum is 00230000. |
| x86-15 | `00000100` | `E89090E8 F8223300` | `E89090E8 07263300` | Distance 3: the first sum is 00332400. |
| x86-16 | `00000000` | `E89090E8 F7FFFFFF` | `E89090E8 08FFFFFF` | Distance 3: the first sum is FFFFFFFF. |
| x86-17 | `00000100` | `E8909090 E8F72233 00` | `E8909090 E8002433 00` | An opcode four bytes back is not pending: the sum 00332400 is stored. |
| x86-18 | `00000000` | `E8E8E810 203000` | unchanged | The third opcode has top byte 00 but two pending opcodes before it. |
| x86-19 | `00000000` | `E8E8E810 20E80044 3300` | unchanged | As before; then the opcode at 5 is refused because the pending one at 2 has top byte 00. |
| x86-20 | `00000000` | `E80000E8 00E81000 0000` | `E80500E8 00E81A00 0000` | The E8 inside a converted operand is not pending. |

### 15.2 PowerPC

| Name | Start | Data | Filtered | What it shows |
|:--|:--|:--|:--|:--|
| powerpc-1 | `00000000` | `60000000 48000101` | `60000000 48000105` | bl +0x100 at position 4. |
| powerpc-2 | `00001000` | `4BFFFFF1 4800000D` | `48000FF1 48001011` | Negative displacement, then a second call directly after it. |
| powerpc-3 | `03FFFFF0` | `48000021 4BFFFFE1` | `48000011 4BFFFFD5` | The sum is taken modulo 2^26. |
| powerpc-4 | `00000100` | `48000010 48000012 48000013 4C000011 4BFFFFF1` | `48000010 48000012 48000013 4C000011 48000101` | AA/LK combinations 00, 10 and 11 and another opcode are left; the last word is converted. |
| powerpc-5 | `00000004` | `48000001 480000` | `48000005 480000` | Three trailing bytes unchanged. |
| powerpc-6 | `FFFFFFFC` | `48000009 48000009` | `48000005 48000009` | Position wraps to 0. |

### 15.3 IA-64

| Name | Start | Data | Filtered | What it shows |
|:--|:--|:--|:--|:--|
| ia64-1 | `00000020` | `10000000 01000000 00020000 30120050` | `10000000 01000000 00020000 50120050` | Template 10: slot 2 only. |
| ia64-2 | `00000010` | `12001400 00140028 00002800 F0FFFF58` | `12001400 00140030 00002800 00000050` | Template 12: slot 0 holds the same bit pattern but is not a branch slot. |
| ia64-3 | `00000100` | `16000400 001400F8 FF7FA8FF F0FFFF58` | `16004400 00140078 0000ACFF F0000050` | Template 16: all slots; slot 1 carries into the sign bit; slot 2 wraps to 0F. |
| ia64-4 | `00000100` | `08000400 00140008 00002800 10000050` | unchanged | Template 08 has no branch slot. |
| ia64-5 | `00000100` | `17000400 00108008 0000A81F 10000057` | `17000400 00108008 0000A81F 10010057` | Opcode 4 and btype 1 left; bits 0-5 and 33-35 are not tested and are kept. |
| ia64-6 | `FFFFFFF0` | `11000000 01000000 00020000 20000050 1D000000 01000000 00020000 20000050` | `11000000 01000000 00020000 10000050 1D000000 01000000 00020000 20000050` | Position wraps to 0 at the second bundle. |
| ia64-7 | `00000040` | `10000000 01000000 00020000 00000050 10000000 01000000 00020000 000000` | `10000000 01000000 00020000 40000050 10000000 01000000 00020000 000000` | The 15 trailing bytes are unchanged. |

### 15.4 ARM

| Name | Start | Data | Filtered | What it shows |
|:--|:--|:--|:--|:--|
| arm-1 | `00000000` | `0000A0E1 FE0000EB` | `0000A0E1 010100EB` | bl at position 4. |
| arm-2 | `00008000` | `FDFFFFEB FEFFFFEB` | `FF1F00EB 012000EB` | Negative displacements. |
| arm-3 | `00000100` | `100000EA 1000000B 100000FB 100000EB` | `100000EA 1000000B 100000FB 550000EB` | B, BLNE and BLX are left; BL is converted. |
| arm-4 | `03FFFFF0` | `040000EB 030000EB` | `020000EB 020000EB` | The sum is taken modulo 2^24. |
| arm-5 | `FFFFFFFC` | `010000EB 010000EB` | `020000EB 030000EB` | Position wraps to 0. |
| arm-6 | `00000000` | `000000EB 0000EB` | `020000EB 0000EB` | Three trailing bytes unchanged. |

### 15.5 ARM Thumb

| Name | Start | Data | Filtered | What it shows |
|:--|:--|:--|:--|:--|
| armthumb-1 | `00000000` | `00BF00F0 00F800BF` | `00BF00F0 03F800BF` | bl at position 2. |
| armthumb-2 | `00000100` | `FFF7FEFF 00F010F8` | `00F080F8 00F094F8` | Negative and positive displacement. |
| armthumb-3 | `00000000` | `00F000F0 01F801F8` | `00F000F0 04F801F8` | F000 F000 F801: the first halfword is no pair, the next two are; the trailing F801 is not reused. |
| armthumb-4 | `00000100` | `00F000E8 00F000F0 00F801F8 00F000F8` | `00F000E8 00F000F0 85F801F8 00F088F8` | Halfwords F000 E800 (BLX) and F000 F000 are left, the pair at 6 is converted, the single F801 at 10 is left, the pair at 12 is converted. |
| armthumb-5 | `FFFFFFFC` | `FFF7FFFF 00F000F8` | `FFF7FFFF 00F002F8` | Position wraps to 0. |
| armthumb-6 | `00000000` | `00F000` | unchanged | Three bytes unchanged. |
| armthumb-7 | `00000010` | `00F000F8 00F000` | `00F00AF8 00F000` | Seven bytes: only the first pair is converted. |
| armthumb-8 | `003FFFFE` | `FFF3FFFF FFF3FFFF` | `00F000F8 00F002F8` | The sum is taken modulo 2^22. |

### 15.6 SPARC

| Name | Start | Data | Filtered | What it shows |
|:--|:--|:--|:--|:--|
| sparc-1 | `00000000` | `01000000 40000040` | `01000000 40000041` | Call at position 4. |
| sparc-2 | `00004000` | `7FFFFFFE 7FFFFF00` | `40000FFE 40000F01` | Negative displacements. |
| sparc-3 | `00000010` | `403FFFFF 40400000 7FC00000 7FBFFFFF 41000000` | `7FC00003 40400000 7FC00006 7FBFFFFF 41000000` | Largest and smallest convertible displacement; one step outside each, and another top byte, are left. |
| sparc-4 | `FFFFFFFC` | `40000000 40000000` | `7FFFFFFF 40000000` | Position wraps to 0. |
| sparc-5 | `00000008` | `40000000 400000` | `40000002 400000` | Three trailing bytes unchanged. |

### 15.7 ARM64

| Name | Start | Data | Filtered | What it shows |
|:--|:--|:--|:--|:--|
| arm64-1 | `00000000` | `1F2003D5 40000094` | `1F2003D5 41000094` | BL at position 4. |
| arm64-2 | `00004000` | `00F0FF97 FEFFFF97` | `00000094 FF0F0094` | Negative displacements. |
| arm64-3 | `00003000` | `000000B0 FEFFFFB0 010000D0` | `20000090 1E000090 210000B0` | Pages +1, -3, +2; position page 3. |
| arm64-4 | `00000FFC` | `02000090 02000090` | `02000090 020000B0` | The page number of the position changes from 0 to 1 between the two. |
| arm64-5 | `00005000` | `E3FF0FF0 03001090 0300F090 E3FFEFF0` | `2300F090 03001090 2300F0B0 E3FFEFF0` | Range limits: the first wraps to the negative side, the second and fourth are left. |
| arm64-6 | `00005000` | `03000030 01000014 01000094` | `03000030 01000014 03140094` | ADR and B are left; BL is converted. |
| arm64-7 | `FFFFFFFC` | `01000094 01000094 040000B0` | `00000094 01000094 040000B0` | Position wraps to 0 at the second word. |
| arm64-8 | `FFFFF000` | `240000B0 00000094` | `24000090 01FCFF97` | Page FFFFF counts as -1. |
| arm64-9 | `00000004` | `00000094 000094` | `01000094 000094` | Three trailing bytes unchanged. |

### 15.8 RISC-V

| Name | Start | Data | Filtered | What it shows |
|:--|:--|:--|:--|:--|
| riscv-1 | `00000000` | `0100EF20 41340100 0100` | `0100EF00 91A30100 0100` | JAL ra, +0x12344 at position 2. |
| riscv-2 | `00100000` | `EFF21FF0 13000000` | `EF72FF80 13000000` | JAL t0, -0x100. |
| riscv-3 | `00001000` | `6F008000 EF018000 EF038000 13000000 13000000` | unchanged | rd = x0, x3 and x7 are left. |
| riscv-4 | `00000000` | `13000000 EF000000 010001` | unchanged | JAL with only seven bytes left is unchanged. |
| riscv-5 | `00000000` | `13000000 EF000000 13000000` | `13000000 EF000002 13000000` | The same with eight bytes left. |
| riscv-6 | `00002000` | `97503412 E78060FD` | `17710E08 12346FD6` | AUIPC ra + JALR ra,-42(ra). |
| riscv-7 | `00000010` | `13000000 17150000 9305F57F` | `13000000 17315950 00001813` | AUIPC a0 + ADDI a1,a0,0x7FF at position 0x14. |
| riscv-8 | `00000800` | `97070000 A3A15700` | `17311A7A 00000805` | A store is handled as if it were an I-type instruction. |
| riscv-9 | `00000000` | `17051000 93851400 13000000` | unchanged | Second instruction uses another register. |
| riscv-10 | `00000000` | `17051000 EF00EF00 12001300 00001300 0000` | `17051000 EF00EF10 04031300 00001300 0000` | After an AUIPC without partner six bytes are skipped: EF at 4 is not looked at, EF at 6 is. |
| riscv-11 | `00000000` | `17051000 92051500 13000000` | unchanged | Low two bits of the second word are not 11. |
| riscv-12 | `00000000` | `1700EF00 EF001000 13000000 13000000` | `1700EF00 EF000402 13000000 13000000` | AUIPC x0 skips four bytes: EF at 2 is not looked at, EF at 4 is. |
| riscv-13 | `00000000` | `EF00EF00 13000000 13000000` | `EF708007 13000000 13000000` | JAL at 0 consumes four bytes. |
| riscv-14 | `00000000` | `EF01EF00 10001300 00001300 0000` | `EF01EF00 04011300 00001300 0000` | EF with another rd at 0 advances by two bytes only. |
| riscv-15 | `00002000` | `17F1080A 78563412 13000000` | `97503412 8FA08067 13000000` | Input that already looks filtered: rd = x2, bits 12-13 set, bits 27-31 = 1; position plays no part. |
| riscv-16 | `00000000` | `17110E08 13000000 17310E00 13000000 17310E10 13000000 13000000` | unchanged | rd = x2 but bits 12-13 not both set, or bits 27-31 equal to 0 or 2: skipped by four. |
| riscv-17 | `00000000` | `97503412 13018167 13000000` | unchanged | rs1 = x2 does not match rd = x1. |
| riscv-18 | `FFFFFFFE` | `010017F3 FFFF6700 837F0100` | `01001771 0630FFFF F7F80100` | Position wraps to 0 before the pair. |
| riscv-19 | `00000000` | `97000000 E78000` | unchanged | Seven bytes unchanged. |

### 15.9 Generated data

These catch differences that short vectors miss. The data are 65,536
bytes made as follows. Let X start at 1. For every byte, replace X by X
times 1103515245 plus 12345, modulo 2^32; then take bits 16–19 of X as a
number from 0 to 15 and append the byte at that place (counted from 0) of
the filter's alphabet A.

| Filter | Alphabet A | Start | CRC32 of the data |
|:--|:--|:--|:--|
| x86 | `E8E8E9E9 000000FF FFFF01FE 107F8090` | `FFFFC003` | `B590A275` |
| powerpc | `48494A4B 48010105 FD00FF02 03804B7F` | `FFFFC000` | `FC4FC1BE` |
| ia64 | `10121617 5054142C 0008A858 FF541228` | `FFFFC000` | `1A5634F5` |
| arm | `EBEBEBEB 00FF0180 FEEA7F10 EFBE0840` | `FFFFC000` | `AD3D5D38` |
| armthumb | `F0F7F3F8 FFFA0001 80EFF1F9 7FFF1040` | `FFFFC002` | `9D62B143` |
| sparc | `40407F7F 003FC0FF 8001407F 1720C1BF` | `FFFFC000` | `C9EEEAA1` |
| arm64 | `949790B0 D0F0001F E0FFF00F 10209590` | `FFFFC000` | `FFDDD921` |
| riscv | `EF179717 97000113 8233EF0F 31F19267` | `FFFFC002` | `0C0A1698` |

The start offsets make the position pass 2^32 at about a quarter of the
data. The same data are used as input for encoding and for decoding,
separately. "Bytes changed" is the number of offsets whose byte differs
from the input. "Prefix CRC32" tests the end of the data: transform the
first 0, 1, 2, … 256 bytes, each time as complete data from the same start
offset, put the 257 results behind each other (32,896 bytes) and take the
CRC32. All CRC32 values are those of `.xz` and gzip, written as numbers.

| Filter | Direction | CRC32 of result | SHA-256 of result | Bytes changed | Prefix CRC32 |
|:--|:--|:--|:--|--:|:--|
| x86 | encode | `3C737A6E` | `6b5df0f0a42e8307968dd3770cf4a8420c4e4a7da0da264d1398b116e6c75d90` | 11,226 | `8EAB90FA` |
| x86 | decode | `77F95281` | `e0259db78504126ea0f7d5455609bb84829aa2f6fd3e0e2cc51560f2628509aa` | 10,767 | `2305E0E6` |
| powerpc | encode | `50904EBE` | `266d71faddddbbc6bb019a5edae33cc25a63056fcf4af113cbad08776992744e` | 4,246 | `4F6BDF5B` |
| powerpc | decode | `9DF29BD7` | `730fb5a46be60896428114910fd7786999685dc9042001bd0ede514106e63921` | 4,841 | `65DEB033` |
| ia64 | encode | `0312E2AB` | `429dc5968438dca4f76333546687a1569644c927aeeada7b52ffb00dd30ecfa4` | 857 | `56928D5E` |
| ia64 | decode | `0035D7B1` | `eff48a859683394cea7130d0d481a90451f5634facac3a5969435fd4598f264b` | 1,004 | `224D30A9` |
| arm | encode | `BE68D303` | `e4cd802ff5a58078105edbd17fecde76acd7dadd6b3cfb8dc020a0a56921afd0` | 9,380 | `4F54E7C7` |
| arm | decode | `FFF2E230` | `4e919f32c3f8779ae39ea2fcee75c6ec9a7ddd67705635fbe7c4f4cbe0960955` | 8,922 | `2E7A6582` |
| armthumb | encode | `CE1ADBE5` | `ab87485ecb8375f29d2fc061e790bff2c3050dd443c12adde9372b48ab7c0d82` | 7,789 | `3E74F7B7` |
| armthumb | decode | `AFAEDF29` | `5454c7c3c52d6d43576bb1f2f9aab7f2534db6f389c312483781cb6ec03df600` | 7,518 | `F6004699` |
| sparc | encode | `5E50017E` | `4ea2c2094d4ea8c7e41f6e5a2701ef9f54354020dc4a196593efc315c9275418` | 3,155 | `2119CB79` |
| sparc | decode | `6E2A5191` | `d358717a31e4319f4748eca238ad48902afb6d632c149a71f2bf397a4b0152e9` | 3,306 | `78345D6B` |
| arm64 | encode | `6DAE233E` | `603e262820acf872b6201e9b04e3055d1bf64cb4ade2b83d6e001b4253e21826` | 9,947 | `B4C19A2C` |
| arm64 | decode | `2D252DB1` | `247b05fe3049bc8cc48d721969e10a8150eb054fde737c53488baf861387c384` | 9,980 | `742EA25D` |
| riscv | encode | `33B7876A` | `21bbf3a345cf9fdb8af090a68da39bf878ccf75cad4823d47cdefea83b3935cf` | 5,184 | `94F86678` |
| riscv | decode | `2FA2A27F` | `4838ddebe2be06d2f470b994d7e2bb10e02a3b92ebdbec46cc326fd5d5dc2570` | 5,218 | `C544E087` |

What happens in these data, as a help for finding errors (counts for the
whole 65,536 bytes):

| Filter | Encoding | Decoding |
|:--|:--|:--|
| x86 | 4,427 conversions, 1,497 of them with one pending opcode (distance 1: 545, 2: 492, 3: 460); second pass 28, 2 and 3 times for distance 1, 2 and 3. Of the opcodes with top byte `00`/`FF`, 433 were refused for more than one pending opcode and 51 for condition 4 | the same, but second pass 18, 5 and 3 times |
| powerpc | 1,921 conversions | the same |
| ia64 | 91, 114 and 202 conversions in slot 0, 1 and 2 | the same |
| arm | 4,107 conversions | the same |
| armthumb | 2,587 conversions | the same |
| sparc | 1,531 conversions | the same |
| arm64 | 3,101 `BL`, 1,923 `ADRP`; 4,172 `ADRP` out of range | the same |
| riscv | cases of section 12.2: 1: 455, 3: 299, 4: 4,424, 5: 239, 6: 411 | the same |

A test for section 4 uses the same data cut into pieces of changing
length (0 to 20 bytes, and all one byte long); the output must equal the
output for the whole.

## 16. Vectors: complete files

All files have CRC32 checks and were written by `xz` 5.8.4 with the given
options plus `-T1 --check=crc32 --lzma2=preset=0`; `xz` and 7-Zip 26.01
both unpack them to the data given. In most of them LZMA2 stores the
filtered data uncompressed, so they can be seen in the dump after the
chunk header `01`, size (2 bytes).

**file-x86** (60 bytes): vector x86-1. Options `--x86`. Data (8 bytes, CRC32 `FBA39AB6`): `90E80000 00009090`.

```text
FD377A58 5A000001 6922DE36 02010400 21010C00 D67C18AF 01000790 E8060000
00909000 B69AA3FB 00011C08 44602AC8 9042990D 01000000 0001595A
```

**file-powerpc** (60 bytes): vector powerpc-1. Options `--powerpc`. Data (8 bytes, CRC32 `85750ED7`): `60000000 48000101`.

```text
FD377A58 5A000001 6922DE36 02010500 21010C00 73AF4464 01000760 00000048
00010500 D70E7585 00011C08 44602AC8 9042990D 01000000 0001595A
```

**file-ia64** (72 bytes): vector ia64-3. Options `--ia64=start=256`. Data (16 bytes, CRC32 `BE8AB12A`): `16000400 001400F8 FF7FA8FF F0FFFF58`.

```text
FD377A58 5A000001 6922DE36 03010604 00010000 21010C00 C00CB98E 01000F16
00440000 14007800 00ACFFF0 00005000 2AB18ABE 00012810 E50B6C60 9042990D
01000000 0001595A
```

**file-arm** (64 bytes): vector arm-2. Options `--arm=start=32768`. Data (8 bytes, CRC32 `54675A3B`): `FDFFFFEB FEFFFFEB`.

```text
FD377A58 5A000001 6922DE36 03010704 00800000 21010C00 B8861A4F 010007FF
1F00EB01 2000EB00 3B5A6754 00012008 BB19D9BB 9042990D 01000000 0001595A
```

**file-armthumb** (64 bytes): vector armthumb-2. Options `--armthumb=start=256`. Data (8 bytes, CRC32 `4B2C7992`): `FFF7FEFF 00F010F8`.

```text
FD377A58 5A000001 6922DE36 03010804 00010000 21010C00 733C7090 01000700
F080F800 F094F800 92792C4B 00012008 BB19D9BB 9042990D 01000000 0001595A
```

**file-sparc** (64 bytes): vector sparc-2. Options `--sparc=start=16384`. Data (8 bytes, CRC32 `8F442AC0`): `7FFFFFFE 7FFFFF00`.

```text
FD377A58 5A000001 6922DE36 03010904 00400000 21010C00 8029CE9D 01000740
000FFE40 000F0100 C02A448F 00012008 BB19D9BB 9042990D 01000000 0001595A
```

**file-arm64** (68 bytes): vector arm64-3. Options `--arm64=start=12288`. Data (12 bytes, CRC32 `810A5CD3`): `000000B0 FEFFFFB0 010000D0`.

```text
FD377A58 5A000001 6922DE36 03010A04 00300000 21010C00 A842919A 01000B20
0000901E 00009021 0000B000 D35C0A81 0001240C A618D8D8 9042990D 01000000
0001595A
```

**file-riscv** (64 bytes): vector riscv-6. Options `--riscv=start=8192`. Data (8 bytes, CRC32 `EA158D68`): `97503412 E78060FD`.

```text
FD377A58 5A000001 6922DE36 03010B04 00200000 21010C00 58B58D12 01000717
710E0812 346FD600 688D15EA 00012008 BB19D9BB 9042990D 01000000 0001595A
```

**file-blocks** (100 bytes): two Blocks. In the second one the position is back at the start offset and the `E8` two bytes before it, in the first Block, is not pending. Options `--block-size=8 --x86=start=256`. Data (16 bytes, CRC32 `86154932`): `E8000000 0090E890 E8100000 00909090`.

```text
FD377A58 5A000001 6922DE36 03010404 00010000 21010C00 FDDC4C8A 010007E8
05010000 90E89000 EDB3ACAE 03010404 00010000 21010C00 FDDC4C8A 010007E8
15010000 90909000 DDDC942E 00022008 20080000 317E406B 3E300D8B 02000000
0001595A
```

**file-delta-x86** (72 bytes): Delta is filter 0 and x86 is filter 1, so a decoder undoes LZMA2, x86, Delta in this order. Options `--delta=dist=4 --x86`. Data (12 bytes, CRC32 `E138AB8E`): `90E81000 90E81000 90E81000`.

```text
FD377A58 5A000001 6922DE36 03020301 03040021 010C0000 5BB9AC9F E0000B00
095D0048 39FEC00D 09580000 00000000 8EAB38E1 0001250C E729C3C1 9042990D
01000000 0001595A
```

**file-x86-delta** (72 bytes): x86 is filter 0 and Delta is filter 1, so a decoder undoes LZMA2, Delta, x86. Options `--x86 --delta=dist=4`. Data (16 bytes, CRC32 `A3610E9F`): `E8000000 00909090 E8F8FFFF FF909090`.

```text
FD377A58 5A000001 6922DE36 03020400 03010321 010C0000 68EBA7BE 01000FE8
05000018 8B9090E8 75707018 8B909000 9F0E61A3 00012810 E50B6C60 9042990D
01000000 0001595A
```

**file-three** (84 bytes): three branch filters, one of them twice with different start offsets. Options `--x86 --arm=start=4096 --x86=start=16`. Data (17 bytes, CRC32 `A87AF7B0`): `E8000000 000000EB E8000000 00000000 00`.

```text
FD377A58 5A000001 6922DE36 05030400 07040010 00000404 10000000 21010C00
CC0C66D2 010010E8 05000003 0400EBE8 2A000000 00000000 00000000 B0F77AA8
00013111 6B926B8C 9042990D 01000000 0001595A
```

**file-empty** (32 bytes): no data; this file has no Block at all. Options `--riscv`. Data (0 bytes, CRC32 `00000000`): none.

```text
FD377A58 5A000001 6922DE36 00000000 1CDF4421 9042990D 01000000 0001595A
```

### 16.1 Accepted and rejected headers

Tried by writing Block headers with a correct CRC32 by hand around the
Filter Flags given (24 zero bytes of data) and running `xz -d`. 7-Zip
26.01 gave the same verdicts. `21 01 0C` is LZMA2.

| Filter Flags of the Block | Verdict |
|:--|:--|
| `04 00`, `21 01 0C` | accepted |
| `04 04 00000000`, `21 01 0C` | accepted |
| `04 04 01000000`, `21 01 0C` | accepted (x86 has alignment 1) |
| `08 04 02000000`, `21 01 0C`; `0B 04 02000000`, `21 01 0C` | accepted |
| `08 04 01000000`, `21 01 0C`; `0B 04 01000000`, `21 01 0C` | rejected: misaligned |
| `05`, `07`, `09` or `0A`, each with `04 02000000`, then `21 01 0C` | rejected: misaligned |
| the same with `04 04000000` | accepted |
| `06 04 08000000`, `21 01 0C` | rejected: misaligned |
| `06 04 10000000`, `21 01 0C` | accepted |
| `04 01 00`, `21 01 0C`; also with 2, 3, 5 or 8 bytes of properties | rejected: properties size |
| `04 00` alone | rejected: last filter |
| `21 01 0C`, `04 00` | rejected: LZMA2 not last, x86 last |
| `03 01 00`, `04 00`, `21 01 0C` | accepted |
| `04 00`, `04 00`, `04 00`, `21 01 0C` | accepted |
| `0C 00`, `21 01 0C` | rejected: unknown filter |

## 17. Safety and open points

- All filters are linear in the data length: each scan offset costs a
  constant amount of work, and the scan always moves forward.
- Nothing in a properties field is a size, an offset into the data or an
  amount of memory. The start offset only enters into sums.
- Sums must be computed modulo 2^32 (or wider and then reduced), so that
  no input can cause an arithmetic overflow error.
- The wrap of the position was tested with start offsets just below 2^32
  and, for encoding with x86, ARM64 and RISC-V, with 4,336,910,336 bytes
  of data from start offset 0. Data of more than 4 GiB were not tested
  with the other filters.
- The behaviour with pieces (section 4) follows from the rules for whole
  data. `xz` itself works with pieces inside and agrees; the state named
  in section 4 was checked to be sufficient with the author's model, on
  the first 20,000 bytes of the data of section 15.9 cut into random
  pieces of 0 to 599 bytes, in both directions.
