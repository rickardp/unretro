# LZFSE and LZVN: format specification

This document specifies how to decode two related compressed formats from Apple:

- **LZFSE streams**: a sequence of blocks, each with a four-byte signature
  (`bvx-`, `bvx1`, `bvx2`, `bvxn`), closed by `bvx$`.
- **Bare LZVN**: the byte-oriented opcode stream found inside `bvxn` blocks, on its
  own, without header or signature. HFS+ and APFS file compression (`decmpfs`
  types 7 and 8) stores it that way.

The reader in this repository is implemented from this document and from nothing
else. It covers decoding only.

## 1. Purpose and provenance

- This is a **prose specification** without program code or pseudo-code. It is one
  half of a **clean-room process**: its writer **read the source code of the
  reference decoder and encoder** (section 2), and implementers work from this
  document alone and do not read that source.
- The document was checked by writing a throw-away decoder that follows its rules and
  comparing that with black boxes: on encoder output, on real compressed files, on
  every one of the 256 LZVN opcode bytes, and on 20,000 randomly damaged streams.
  In no case did two decoders deliver different data for a stream that both accepted.
- Evidence labels:
  - **REFERENCE**: read from the reference source. Everything without a label is
    REFERENCE and, as far as encoder output shows it, also CONFIRMED (encoder).
  - **CONFIRMED (encoder)**: holds for the output of Apple's encoders on 16 inputs
    of 0 to 1,000,000 bytes (48 `bvx2` blocks for each encoder).
  - **CONFIRMED (real)**: holds for compressed files of macOS 27 (section 7).
  - **CONFIRMED (crafted)**: the black boxes agree on streams built from the rules
    of this document.
  - **DECISION**: a choice made here, not a fact about the format. Most of them reject
    malformed input that the black boxes let through (section 8.2).
- All multi-byte numbers are little-endian. Bit 0 is the least significant bit.
  Byte values in tables and vectors are hexadecimal, other numbers decimal.

## 2. Sources consulted

| Source | Used for |
|---|---|
| Reference implementation, <https://github.com/lzfse/lzfse>, commit `e634ca58b4821d9f3d560cdc6df5dec02ffc93fd`, BSD 3-clause licence, Copyright 2015-2016 Apple Inc. **Source code read by the writer of this document.** | Everything in sections 3 to 6 |

Black boxes:

| Tool | Used for |
|---|---|
| `/usr/bin/compression_tool` of macOS 27.0, algorithm `lzfse` | LZFSE streams, encoding and decoding |
| `libcompression.dylib` of macOS 27.0, called through its buffer interface | LZFSE streams, and bare LZVN (algorithm number 900 hexadecimal, which the public header does not list) |
| The reference implementation, compiled | LZFSE streams |
| macOS 27.0 reading compressed files; `afsctool` 1.7.2 writing them | `decmpfs` data |

The first three are closely related and are not independent evidence for one another.

## 3. LZFSE stream framing

A stream is a sequence of blocks without padding between them. Each block starts with
a four-byte signature.

| Signature | Bytes | Block | Section |
|---|---|---|---|
| `bvx-` | `62 76 78 2D` | Raw data | 3.1 |
| `bvx1` | `62 76 78 31` | LZFSE, plain header | 4 |
| `bvx2` | `62 76 78 32` | LZFSE, packed header | 4 |
| `bvxn` | `62 76 78 6E` | LZVN | 3.2 |
| `bvx$` | `62 76 78 24` | End of stream; the four bytes are the whole block | 3.3 |

Any other signature is an error. Kinds of blocks may be mixed freely in a stream.

All blocks append to **one output**. A match in a `bvx1`, `bvx2` or `bvxn` block may
reach back into the output of any earlier block of the same stream, whatever its kind
(CONFIRMED (crafted)). The largest distance is 262,139 in LZFSE blocks and 65,535 in
LZVN blocks, so 262,139 bytes of history are enough. All other state (tables, bit
streams, previous distance) starts anew in each block.

### 3.1 Raw block

| Offset | Size | Contents |
|---|---|---|
| 0 | 4 | `bvx-` |
| 4 | 4 | Number of bytes, n |
| 8 | n | The data |

n may be 0.

### 3.2 LZVN block

| Offset | Size | Contents |
|---|---|---|
| 0 | 4 | `bvxn` |
| 4 | 4 | Unpacked size of the block |
| 8 | 4 | Payload size, p |
| 12 | p | LZVN opcode stream, section 6 |

The opcode stream has its own end marker of eight bytes, which is part of the payload.
The end marker must be the last thing in the payload, and the output of the block must
have exactly the unpacked size; anything else is an error. The opcodes may not read
beyond the payload even if the input goes on.

### 3.3 End of stream

`bvx$` is required: input that ends where a signature should start, or inside one, is
truncated. The bytes after `bvx$` do not belong to the stream and are ignored by the
black boxes; a decoder should report how many bytes it consumed. An encoder writes
empty input as a raw block of size 0 and `bvx$`; `bvx$` alone is also a valid empty
stream (DECISION: the black boxes cannot express the difference between an empty
result and an error).

## 4. LZFSE blocks

A block consists of a header, then the **literal payload**, then the **LMD payload**.
Its content is a list of up to 40,000 literal bytes and a list of up to 10,000
**triplets** (L, M, D): copy the next L literals to the output, then M bytes from
D bytes back.

Four entropy codes are used, each described by a table of frequencies:

| Code | Symbols | States | Yields |
|---|--:|--:|---|
| L | 20 | 64 | Number of literals of a triplet |
| M | 20 | 64 | Length of the match |
| D | 64 | 256 | Distance of the match |
| Literal | 256 | 1,024 | A byte |

### 4.1 Plain header (`bvx1`)

772 bytes, fixed.

| Offset | Size | Contents |
|---|---|---|
| 0 | 4 | `bvx1` |
| 4 | 4 | Unpacked size of the block |
| 8 | 4 | Payload size: sum of the two payload sizes below |
| 12 | 4 | Number of literals |
| 16 | 4 | Number of triplets |
| 20 | 4 | Size of the literal payload in bytes |
| 24 | 4 | Size of the LMD payload in bytes |
| 28 | 4 | Literal bit count, signed, -7 to 0 (section 5.3) |
| 32 | 8 | Four initial literal states, 2 bytes each |
| 40 | 4 | LMD bit count, signed, -7 to 0 |
| 44 | 2 | Initial L state |
| 46 | 2 | Initial M state |
| 48 | 2 | Initial D state |
| 50 | 40 | 20 L frequencies, 2 bytes each |
| 90 | 40 | 20 M frequencies |
| 130 | 128 | 64 D frequencies |
| 258 | 512 | 256 literal frequencies |
| 770 | 2 | Padding, ignored |

No known encoder writes this kind of block. The layout is CONFIRMED (crafted).

### 4.2 Packed header (`bvx2`)

32 fixed bytes, followed by the packed frequencies.

| Offset | Size | Contents |
|---|---|---|
| 0 | 4 | `bvx2` |
| 4 | 4 | Unpacked size of the block |
| 8 | 8 | Field A |
| 16 | 8 | Field B |
| 24 | 8 | Field C |
| 32 | | Packed frequencies, up to the header size |

Each field is one little-endian 64-bit number:

| Field | Bits | Width | Contents |
|---|---|--:|---|
| A | 0-19 | 20 | Number of literals |
| A | 20-39 | 20 | Size of the literal payload in bytes |
| A | 40-59 | 20 | Number of triplets |
| A | 60-62 | 3 | Literal bit count **plus 7** (stored 0 to 7 means -7 to 0) |
| A | 63 | 1 | Unused |
| B | 0-9 | 10 | Initial literal state 0 |
| B | 10-19 | 10 | Initial literal state 1 |
| B | 20-29 | 10 | Initial literal state 2 |
| B | 30-39 | 10 | Initial literal state 3 |
| B | 40-59 | 20 | Size of the LMD payload in bytes |
| B | 60-62 | 3 | LMD bit count **plus 7** |
| B | 63 | 1 | Unused |
| C | 0-31 | 32 | Header size in bytes, counted from the signature, frequencies included |
| C | 32-41 | 10 | Initial L state |
| C | 42-51 | 10 | Initial M state |
| C | 52-61 | 10 | Initial D state |
| C | 62-63 | 2 | Unused |

The unused bits are 0 in encoder output and are ignored (CONFIRMED (crafted)). The
literal payload starts at the header size.

### 4.3 Packed frequencies

360 values follow each other in the order: 20 for L, 20 for M, 64 for D, 256 for
literals; within a table by ascending symbol. They form a bit string that is read
**forwards**: bytes in order, each from its least significant bit on. A value has
2 to 14 bits. The table shows the codes as numbers in binary, the first bit read being
the rightmost one; `x` is the variable part.

| Code | Bits | Value |
|---|--:|---|
| `00` | 2 | 0 |
| `10` | 2 | 1 |
| `001` | 3 | 2 |
| `101` | 3 | 3 |
| `xx011` | 5 | 4 + x (4 to 7) |
| `xxxx0111` | 8 | 8 + x (8 to 23) |
| `xxxxxxxxxx1111` | 14 | 24 + x (24 to 1047) |

The variable part is a number with its least significant bit first in the stream.
There is no alignment between values or tables. After value 360 the rest of the last
byte is filled up; encoders use zero bits, which are ignored.

Example: `E7 D7 5C 03` starts with `11100111`, value 8 + 14 = 22; `11010111`,
8 + 13 = 21; `00`, 0; and `11010111` again, 21.

Errors: a value that needs more bits than the header has left; eight or more bits left
after the last value.

A header size of exactly 32 means that no frequencies are stored. All are zero then,
which is valid only for a block that has neither literals nor triplets.

### 4.4 Required checks of the header

Applied to both kinds of header, before decoding anything:

1. The header lies completely inside the input. For `bvx2` the header size is at
   least 32; check it before reading the frequencies.
2. The literal payload and the LMD payload lie completely inside the input. The sizes
   are attacker-controlled 32-bit numbers in `bvx1`; add them without overflow.
3. At most 40,000 literals and at most 10,000 triplets.
4. The number of literals is a multiple of 4. (DECISION. Encoders pad the list with up
   to three zero bytes, which no triplet uses. The black boxes round up.)
5. Literal states below 1,024, L and M states below 64, D state below 256. The fields
   for L, M and D are wider than needed, so this check is needed for `bvx2` too.
6. The frequencies of each table add up to **exactly** its number of states: 64, 64,
   256 and 1,024. Encoders do this even for an unused table, by giving all states to
   symbol 0. The only exception is a table that is all zero and not needed, i.e. the
   literal table if there are no literals, the other three if there are no triplets.
   (DECISION. The black boxes reject a larger sum but accept a smaller one, which
   leaves states without meaning.)
7. Both bit counts are in -7 to 0. (Automatic for `bvx2`.)
8. For `bvx1`, the payload size at offset 8 is the sum of the other two. (DECISION;
   the black boxes ignore the field.)

## 5. Entropy coding of LZFSE blocks

The codes are of the FSE (tANS) type. A decoder has a current **state**, a number
from 0 to N-1, N being the number of states. The state alone determines the
symbol; then some bits are read, which determine the next state.

### 5.1 Decoding table

The states are dealt out to the symbols in ascending order: symbol 0 gets the first
f states, f being its frequency, symbol 1 the next ones, and so on. There is **no
spreading or shuffling** as in other FSE formats. A symbol of frequency 0 gets none.

Let f be the frequency of a symbol with f > 0, and j = 0 to f-1 the position of a
state among the states of that symbol. Then:

- k is the smallest number, 0 or more, for which f times 2^k is at least N;
- t is 2N divided by 2^k, minus f;
- if j is less than t, the state reads **k** bits, and its base is
  (f + j) times 2^k, minus N;
- otherwise the state reads **k - 1** bits, and its base is (j - t) times 2^(k-1).

The next state is the base plus the number read. It is always from 0 to N-1 if the
frequencies add up to N.

Example with N = 64 and f = 5: k = 4 and t = 8 - 5 = 3.

| j | Bits read | Base | Next states |
|--:|--:|--:|---|
| 0 | 4 | 16 | 16 to 31 |
| 1 | 4 | 32 | 32 to 47 |
| 2 | 4 | 48 | 48 to 63 |
| 3 | 3 | 0 | 0 to 7 |
| 4 | 3 | 8 | 8 to 15 |

The next states of a symbol cover 0 to N-1 exactly once, which is a good test of an
implementation. If f = N, then k = 0: no bits are read and the state never changes.

### 5.2 Values of L, M and D

Each symbol stands for a base value to which a number of extra bits is added.

L and M:

| Symbol | L base | L extra bits | L values | M base | M extra bits | M values |
|--:|--:|--:|---|--:|--:|---|
| 0 to 15 | the symbol | 0 | 0 to 15 | the symbol | 0 | 0 to 15 |
| 16 | 16 | 2 | 16 to 19 | 16 | 3 | 16 to 23 |
| 17 | 20 | 3 | 20 to 27 | 24 | 5 | 24 to 55 |
| 18 | 28 | 5 | 28 to 59 | 56 | 8 | 56 to 311 |
| 19 | 60 | 8 | 60 to 315 | 312 | 11 | 312 to 2,359 |

D, four symbols to a row:

| Symbols | Extra bits | Bases |
|---|--:|---|
| 0 to 3 | 0 | 0, 1, 2, 3 |
| 4 to 7 | 1 | 4, 6, 8, 10 |
| 8 to 11 | 2 | 12, 16, 20, 24 |
| 12 to 15 | 3 | 28, 36, 44, 52 |
| 16 to 19 | 4 | 60, 76, 92, 108 |
| 20 to 23 | 5 | 124, 156, 188, 220 |
| 24 to 27 | 6 | 252, 316, 380, 444 |
| 28 to 31 | 7 | 508, 636, 764, 892 |
| 32 to 35 | 8 | 1020, 1276, 1532, 1788 |
| 36 to 39 | 9 | 2044, 2556, 3068, 3580 |
| 40 to 43 | 10 | 4092, 5116, 6140, 7164 |
| 44 to 47 | 11 | 8188, 10236, 12284, 14332 |
| 48 to 51 | 12 | 16380, 20476, 24572, 28668 |
| 52 to 55 | 13 | 32764, 40956, 49148, 57340 |
| 56 to 59 | 14 | 65532, 81916, 98300, 114684 |
| 60 to 63 | 15 | 131068, 163836, 196604, 229372 |

Each base is the base before it plus 2 to the power of that symbol's extra bits. The
largest distance is 262,139.

### 5.3 The bit streams

Each of the two payloads is one bit stream that is read **backwards**, from the end of
the payload towards its start:

- Bytes are taken from the last one to the first one, and the bits of each byte from
  the **most** significant one to the least significant one.
- A number of n bits has its most significant bit first in this order.
- In the last byte some bits at the top are padding. Their number is the bit count of
  the header without its sign, 0 to 7. They are skipped before the first read, and
  must be zero; otherwise the block is an error (CONFIRMED (crafted)).

Seen as a whole, the payload is one large little-endian number, from whose top the
padding is removed and numbers are then split off.

Example: a payload that ends in `34 56 FF 3F` with a bit count of -2 starts with the
bits `111111 11111111 01010110 00110100`.

A read may never go beyond the first byte of its own payload. A read that would is an
error, as is a bit count other than 0 with an empty payload. (DECISION for the literal
payload: there the black boxes would go on into the bytes before it.)

How a decoder buffers bits does not matter for the result. Between two refills these
are the most bits that can be needed: 40 for four literals; 14 for L (6 for the state,
8 extra), 17 for M (6 and 11), 23 for D (8 and 15), 54 for a triplet. A 64-bit buffer
that is refilled bytewise to 56 bits or more is therefore enough for four literals or
one triplet, and a refill near the start of the payload must be able to stop there:
it is only an error if a read lacks bits, not if a refill does.

### 5.4 Decoding the literals

All literals of a block are decoded into a list before the triplets are looked at.

There are four literal states, which share the literal table and the bit stream. The
literals are produced in order, in groups of four: literal 0 comes from state 0,
literal 1 from state 1, literal 2 from state 2, literal 3 from state 3, literal 4 from
state 0 again, and so on. For each: the symbol of the current state is the literal;
then the bits for the next state are read, before the next literal's.

With one literal value only, its frequency is 1,024 and the payload may be empty.

### 5.5 Decoding the triplets

The triplets are decoded in order, from the bit stream of the LMD payload. For each one,
first L, then M, then D is decoded. Each of these three steps reads first the bits of the
**next state**, then the **extra bits** of the symbol that the state stood for before.
The value is base value plus extra bits.

**Previous distance.** A D of 0 means the distance of the triplet before it in the same
block. Any other D is used and becomes the previous distance, also in a triplet with
M = 0. At the start of each block there is no previous distance, so that a D of 0 in the
first triplet is an error, also if its M is 0 (CONFIRMED (crafted)).

Then the triplet is executed:

1. Append the next L bytes of the literal list to the output.
2. Append M bytes, each copied from D bytes before the position it is written to, one
   at a time in ascending order. With D less than M the copy reads bytes it has just
   written, and so repeats a pattern of D bytes.

L and M may both be 0. Encoders use M = 0 with D = 1 for literals without a match, at
the end of the data and for runs of more than 315 literals.

Errors:

- L is larger than the number of literals left in the list. (DECISION; the black boxes
  deliver undefined bytes.)
- D is larger than the whole output so far, from the start of the stream, **including**
  the L literals of this triplet. This is checked also if M is 0 (CONFIRMED (crafted)).
- The output of the block would exceed its unpacked size. (DECISION, see below.)

### 5.6 End of a block

The block ends after the given number of triplets. The next block starts after the LMD
payload, at the header size plus the two payload sizes; how much of the payloads was
read has no influence.

The output of the block must have exactly the unpacked size of the header. (DECISION:
this holds for all encoder output, but the black boxes do not check it.)

Literals that no triplet has used are ignored. Encoder output has at most three of
them, the padding of section 4.4.

In encoder output the following also holds (CONFIRMED (encoder)). It is useful for tests
of a decoder, but DECISION: a decoder does not check it.

- All seven states are 0 after their last use.
- The bits of the literal payload are used up exactly.
- The LMD payload starts with eight zero bytes which are never used, so that exactly 64
  bits are left. They let a decoder load eight bytes at a time. The black boxes reject
  blocks without this padding; a decoder built from this document accepts them.

## 6. LZVN opcode stream

A sequence of opcodes, each a first byte, 0 to 2 argument bytes, and 0 to 271 literal
bytes. An opcode stands for L literals followed by a match of length M at distance D.
Either part may be missing.

### 6.1 Opcodes

Bits of a byte are written from the most significant to the least significant one;
`L`, `M` and `D` mark the bits of a number with its most significant bit first.

| First byte | Name | First byte in bits | Further bytes before the literals | L | M | D |
|---|---|---|---|---|---|---|
| 00-6F, 80-9F, C0-CF with low three bits 0 to 5 | small distance | `LLMMMDDD` | 1: low eight bits of D | 0 to 3 | MMM + 3 | DDD times 256, plus the byte: 0 to 1,535 |
| the same ranges, low three bits 7 | large distance | `LLMMM111` | 2: D, little-endian | 0 to 3 | MMM + 3 | 0 to 65,535 |
| 40-6F, 80-9F, C0-CF with low three bits 6 | previous distance | `LLMMM110` | none | 1 to 3 | MMM + 3 | previous distance |
| A0-BF | medium distance | `101LLMMM` | 2, see below | 0 to 3 | 3 to 34 | 0 to 16,383 |
| E0 | large literal | `11100000` | 1: n | n + 16 (16 to 271) | none | |
| E1-EF | small literal | `1110LLLL` | none | 1 to 15 | none | |
| F0 | large match | `11110000` | 1: n | 0 | n + 16 (16 to 271) | previous distance |
| F1-FF | small match | `1111MMMM` | none | 0 | 1 to 15 | previous distance |
| 06 | end of stream | | 7 | | | |
| 0E, 16 | no operation | | none | | | |
| 1E, 26, 2E, 36, 3E | undefined | | | | | |
| 70-7F, D0-DF | undefined | | | | | |

The L literal bytes follow directly after the further bytes.

**Medium distance.** The two further bytes form a little-endian 16-bit number. Its bits
2 to 15 are D. Its bits 0 and 1 are the low two bits of the length: M is the three M bits
of the first byte times 4, plus these two bits, plus 3.

The ranges of the first three rows are what is left of the pattern `LLMMMxxx` after the
other opcodes have taken theirs. So M is 3 to 10 with no literals, 3 to 8 with one
literal, 3 to 6 with two, and 3 or 4 with three. The previous-distance form without
literals does not exist: its eight bytes are 06, 0E, 16 and five undefined ones, and
F1-FF does its work. In total 219 first bytes are defined and 37 are undefined.

### 6.2 Execution

- Literals first, then the match. The match is copied as in section 5.5: one byte at a
  time, so that it may overlap its own output.
- **Previous distance**: the D of the last opcode that contained one (small, medium or
  large distance). Opcodes with literals only, no-operations and opcodes that use the
  previous distance leave it unchanged. At the start of each `bvxn` block and of each
  bare stream there is none.
- A distance may reach back over the start of the block, into earlier output of the same
  LZFSE stream (section 3). A bare stream has nothing before it.
- An undefined opcode is an error.
- D must be at least 1 and at most the size of the output so far, including the literals
  of this opcode. That includes an opcode that uses the previous distance when there is
  none. (`libcompression` rejects that in a bare stream. In a `bvxn` block the black
  boxes do not check it for F0-FF and deliver undefined bytes. DECISION: an error in all
  cases.)

### 6.3 End of stream

The end marker is eight bytes: `06` and seven more, which are zero in all encoder output
and all real files. All eight must be present. The values of the seven are ignored
(CONFIRMED (crafted)).

The end marker is required. A stream that ends without it, or in the middle of an opcode
or its literals, is truncated, even if the output has reached the expected size. As it
is always present, each other opcode is followed by at least one more byte.

After the end marker:

- in a `bvxn` block nothing may follow inside the payload (section 3.2);
- after a bare stream **any bytes may follow and are ignored**. This is needed for real
  files (section 7).

### 6.4 Output size

An LZVN stream does not contain its unpacked size; it comes from the block header or from
the container. An opcode that would exceed it is an error, and so is an end marker before
it has been reached.

## 7. Bare LZVN in `decmpfs` files

This is not part of the LZVN format, but belongs to every use of the bare stream. It is
restricted to what is needed to find the streams.

A file is cut into chunks of 65,536 bytes, the last one being shorter, each of which is
compressed for itself.

- Type 7: the only chunk follows the 16-byte `decmpfs` header in the extended attribute.
- Type 8: the resource fork starts with a table of 32-bit little-endian offsets, counted
  from the start of the fork. The first is also the size of the table. Chunk i lies
  between offset i and offset i + 1, so that there is one more offset than chunks.
  `afsctool` writes further entries which describe empty chunks after the last one;
  they are to be ignored. The number of chunks follows from the size of the file.

**Raw chunks.** A chunk whose **first byte is 06** is not an opcode stream: the rest of
it is the content as it is. An opcode stream that starts with 06 would be empty, and a
chunk is never empty, so that there is no ambiguity. This test must be made before the
LZVN decoder is called.

**Trailing bytes.** The last chunk of a file is often followed by up to tens of
thousands of further bytes, mostly zeros, inside its range of offsets; this was also
seen in a few chunks that are not the last one.

Evidence, CONFIRMED (real), from macOS 27 system files:

- 1,027 LZVN chunks of 157 files of type 8 decode by the rules of this document to what
  the system delivers for the file, and all end markers are `06` and seven zeros. 161 of
  them have bytes after the end marker.
- Of 229,290 chunks in 76,959 files, 3,275 start with 06. All of these are one byte
  longer than their content, and for the 200 that were compared the content is the same.
- 213 different opcode bytes occur in them. The no-operations are not among them.

CONFIRMED (crafted): macOS reads files of type 7 with a raw chunk, with an opcode stream,
and with an opcode stream followed by four other bytes. Two files of type 7 and 187
chunks of type 8 written by `afsctool` decode as well.

## 8. Requirements for hostile input

### 8.1 Rules

- Every length and size is checked against what is left of the input, the payload and
  the output before use, in arithmetic that cannot overflow.
- All errors listed in sections 3 to 6 end the decoding with an error; there is no
  recovery at a later block. No part of the result is reported as good.
- Memory is never reserved merely because a header announces a size. The unpacked size
  is a 32-bit number under the control of the attacker.
- The output is limited to what the caller expects or permits. Highest possible
  expansion, for the choice of limits:

  | Form | Highest expansion |
  |---|---|
  | LZVN | 135.5 (271 bytes from 2) |
  | LZFSE block | About 1,700 (at most 23,630,000 bytes from one block, which then takes about 13,900) |

- Work is bounded by the size of the input plus that of the output, each times a constant:
  - An LZFSE block takes at least 32 bytes of input and costs at most the building of
    1,408 table entries, 40,000 literals and 10,000 triplets, besides its output. These
    limits matter, as literals and triplets can take **zero bits**, and triplets can be
    empty. Check them first.
  - LZVN reads at least one byte for each opcode.
  - Blocks without output (empty raw blocks, empty LZFSE blocks) consume input, so that
    any number of them ends with the input.

### 8.2 Observed gaps of the black boxes

These are not to be imitated. They are listed so that a difference in a test is not taken
for an error of this document. The black boxes accept:

- an LZFSE block whose unpacked size is wrong, or a `bvx1` payload size that is wrong;
- L values that exceed the literals of the block (undefined bytes are delivered);
- a number of literals that is not a multiple of 4;
- frequencies that add up to less than the number of states;
- literal bits beyond the start of the literal payload;
- F0-FF in a `bvxn` block before any distance was set (undefined bytes are delivered).

In the test with 20,000 damaged streams these were the only reasons for a difference
(1,424 cases, all of them accepted by `libcompression` and rejected by these rules).

They reject, unlike this document, LZFSE blocks without the padding of section 5.6, and
do not tell an empty result from an error.

## 9. Test vectors

All vectors were decoded by `libcompression` and, except the bare streams, by
`compression_tool`, with the result shown. Line breaks and spaces have no meaning.

### 9.1 Raw block

```
62 76 78 2D 05 00 00 00 68 65 6C 6C 6F 62 76 78 24
```

Decodes to the five bytes `hello`.

### 9.2 LZVN block

Written by Apple's encoder.

```
62 76 78 6E 2E 00 00 00 28 00 00 00 E9 74 68 65 20 63 61 74 20 73 00 04
C8 0F 6F 6E 20 E4 6D 61 74 2C 10 09 68 18 72 F6 E3 63 61 74 06 00 00 00
00 00 00 00 62 76 78 24
```

Decodes to the 46 bytes `the cat sat on the mat, the rat sat on the cat`.

| Bytes | L | M | D | Output |
|---|--:|--:|--:|---|
| `E9` + 9 | 9 | | | `the cat s` |
| `00 04` | 0 | 3 | 4 | `at ` |
| `C8 0F` + 3 | 3 | 4 | 15 | `on ` `the ` |
| `E4` + 4 | 4 | | | `mat,` |
| `10 09` | 0 | 5 | 9 | ` the ` |
| `68 18` + 1 | 1 | 8 | 24 | `r` `at sat o` (first byte `68` is followed by `18`, then the literal) |
| `F6` | 0 | 6 | 24 | `n the ` |
| `E3` + 3 | 3 | | | `cat` |
| `06` + 7 | | | | end |

### 9.3 Bare LZVN with all classes of opcodes

```
E4 61 62 63 64 48 04 58 A9 15 00 59 0E 57 05 00 5A 46 51 F2 F0 00
E0 00 30 31 32 33 34 35 36 37 38 39 61 62 63 64 65 66 16 06 00 00 00 00 00 00 00
```

Decodes to these 62 bytes:

```
abcdXbcdXYbcdXYbcdZYbcdZQbcdZQbcdZQbcdZQbcdZQb0123456789abcdef
```

| Bytes | Class | L | M | D |
|---|---|--:|--:|--:|
| `E4` + 4 | small literal | 4 | | |
| `48 04` + 1 | small distance | 1 | 4 | 4 |
| `A9 15 00` + 1 | medium distance | 1 | 8 | 5 |
| `0E` | no operation | | | |
| `57 05 00` + 1 | large distance | 1 | 5 | 5 |
| `46` + 1 | previous distance | 1 | 3 | 5 |
| `F2` | small match | | 2 | 5 |
| `F0 00` | large match | | 16 | 5 |
| `E0 00` + 16 | large literal | 16 | | |
| `16` | no operation | | | |
| `06` + 7 | end of stream | | | |

The medium distance in detail: `A9` is `101 01 001`, so L is 1 and the high part of the
length 1. The further bytes are the number 15 hexadecimal, `10101`: low two bits 1, so
M is 1 times 4, plus 1, plus 3, which is 8; the rest is 5.

### 9.4 Match into an earlier block

```
62 76 78 2D 04 00 00 00 77 78 79 7A
62 76 78 6E 08 00 00 00 0B 00 00 00 00 04 F5 06 00 00 00 00 00 00 00
62 76 78 24
```

Decodes to `wxyzwxyzwxyz`: a raw block `wxyz`, then an LZVN block with a match of 3 at
distance 4 and one of 5 at the previous distance.

### 9.5 Small `bvx2` block

Written by Apple's encoder, which uses `bvx2` for inputs of 4,096 bytes or more. 147 bytes.

```
62 76 78 32 00 10 00 00 04 00 00 00 00 03 00 70 00 00 00 00 00 0C 00 50
83 00 00 00 24 90 00 0C E7 D7 5C 03 00 00 00 5C 03 00 00 00 C0 4F F0 93
7C 0F 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00
00 00 00 00 00 00 00 00 00 C0 A3 0F 00 00 00 00 00 00 00 00 00 00 00 00
00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00
00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 34 56 FF 3F 62
76 78 24
```

Decodes to 4,096 times the byte 41 (`A`).

Header: unpacked size 4,096; 4 literals in 0 bytes, bit count 0, all four states 0;
3 triplets in 12 bytes, bit count -2; header size 131; states L 36, M 36, D 192.

Frequencies that are not 0:

| Table | Symbol: frequency |
|---|---|
| L | 0: 22, 1: 21, 3: 21 |
| M | 0: 21, 19: 43 |
| D | 0: 171, 1: 85 |
| Literal | 41 (hexadecimal): 1,024 |

The only literal has all states, so that the four literals take no bits. The bits of the
LMD payload are, without the padding, `111111 11111111 01010110 00110100`, and then 64
zero bits which are not used.

| Triplet | Value | State | Symbol | State bits | Next state | Extra bits | Result |
|--:|---|--:|--:|---|---|---|---|
| 1 | L | 36 | 1 | `1` | 6 + 1 = 7 | | 1 |
| 1 | M | 36 | 19 | `1` | 52 + 1 = 53 | `11111111111` | 312 + 2,047 = 2,359 |
| 1 | D | 192 | 1 | `10` | 168 + 2 = 170 | | 1 |
| 2 | L | 7 | 0 | `10` | 52 + 2 = 54 | | 0 |
| 2 | M | 53 | 19 | none | 11 | `10110001101` | 312 + 1,421 = 1,733 |
| 2 | D | 170 | 0 | none | 85 | | 0: distance 1 again |
| 3 | L | 54 | 3 | `0` | 0 | | 3 |
| 3 | M | 11 | 0 | `0` | 0 | | 0 |
| 3 | D | 85 | 0 | none | 0 | | 0: distance 1 again |

1 + 2,359 + 1,733 + 3 = 4,096. One literal is left over.

### 9.6 `bvx2` block with varied tables

Written by Apple's encoder. 235 bytes.

```
62 76 78 32 00 10 00 00 48 00 90 02 00 05 00 40 B6 A0 23 52 74 11 00 30
AD 00 00 00 39 58 80 06 47 00 5C 5D 01 00 57 70 C5 15 C0 15 57 00 00 C0
07 F0 1C FC 06 00 BF 01 00 BF 01 C0 6F 00 00 00 00 00 00 00 00 00 00 00
00 0F CD D9 D9 D9 4F F0 13 FC 04 67 3F C1 13 F0 13 F0 21 70 76 F6 04 F0
21 F0 04 9C C1 13 70 C6 D9 19 3F 01 67 70 F6 04 00 4F 00 67 70 06 67 9C
01 67 00 9C 01 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00
00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00
00 00 00 00 00 00 80 2A D8 90 5D A8 A6 E4 27 B7 33 EB 1B D7 B0 8B 47 E8
FA D0 7A 88 F5 0A DA 7B AB E3 DE 36 B4 36 C5 8F 09 A0 57 C1 FA 10 00 00
00 00 00 00 00 00 40 3D 4D F0 FF 77 B2 13 02 62 76 78 24
```

Decodes to 4,096 bytes: byte i, for i from 0 to 4,095, is the remainder of i divided by 7
times the remainder of i divided by 11. The first bytes are `00 01 04 09 10 19 24 00 08 12
1E 00 05 0C`, the sum of all bytes is 61,379, and their SHA-256 is
`a2023798092741fd7a87a80116c72268e7d3ff423e5e2ee6a581e9b1bf4bd311`.

Header: 72 literals in 41 bytes, bit count -3, states 182, 232, 290, 465; 5 triplets in 17
bytes, bit count -4; header size 173; states L 57, M 22, D 104.

First literals:

| Literal | State | Value (hex) | Bits | Base | Number read | Next state |
|--:|--:|--:|--:|--:|--:|--:|
| 0 | 182 | 00 | 2 | 632 | 2 | 634 |
| 1 | 232 | 01 | 7 | 768 | 15 | 783 |
| 2 | 290 | 04 | 5 | 864 | 21 | 885 |
| 3 | 465 | 09 | 5 | 32 | 16 | 48 |
| 4 | 634 | 10 | 5 | 448 | 10 | 458 |

Triplets as stored: (44, 5, 9), (6, 7, 34), (15, 2359, 77), (0, 1653, 0), (7, 0, 1).

### 9.7 `bvx1` block

Made from vector 9.5 by a change of header; 788 bytes. It consists of these 50 bytes,

```
62 76 78 31 00 10 00 00 0C 00 00 00 04 00 00 00 03 00 00 00 00 00 00 00 0C
00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 FE FF FF FF 24 00 24 00 C0 00
```

the 360 frequencies of 9.5 as 16-bit numbers in the order of section 4.3, two zero bytes,
and the last 16 bytes of 9.5 (LMD payload and `bvx$`). It decodes to the same result. The
SHA-256 of the 788 bytes is
`0620485c1196d64cdd64f28ebf57c085b50dcbddd3ff5fc9e2b42859c889e665`.

### 9.8 Malformed streams

All of these are errors. The last column tells whether the black boxes reject them too.

| Stream | Fault | Rejected |
|---|---|---|
| `62 76 78 2D 09 00 00 00 61 62 63` | Raw block cut off | yes |
| `62 76 78 2D 01 00 00 00 61` | No `bvx$` | yes |
| `62 76 78 6E 0C 00 00 00 0E 00 00 00 E3 61 62 63 38 03 06 00 00 00 00 00 00 00 62 76 78 24` | LZVN block delivers 13 bytes instead of 12 | yes |
| `62 76 78 6E 0D 00 00 00 0F 00 00 00 E3 61 62 63 38 03 06 00 00 00 00 00 00 00 00 62 76 78 24` | A byte after the end marker inside an LZVN block | yes |
| `E1 61 00 02 06 00 00 00 00 00 00 00` | Bare LZVN: distance 2 after 1 byte of output | yes |
| `E1 61 00 00 06 00 00 00 00 00 00 00` | Bare LZVN: distance 0 | yes |
| `E1 61 1E 06 00 00 00 00 00 00 00` | Bare LZVN: undefined opcode | yes |
| `E3 61 62 63 38 03 06 00 00 00 00` | Bare LZVN: end marker cut off | yes |
| `E3 61 62 63 F6 06 00 00 00 00 00 00 00` | Bare LZVN: previous distance without one | yes |
| `62 76 78 6E 09 00 00 00 0D 00 00 00 E3 61 62 63 F6 06 00 00 00 00 00 00 00 62 76 78 24` | The same in an LZVN block | no |
| 9.5 with byte 32 (`E7`) changed to `F7` | L frequencies add up to 65 | yes |
| 9.5 with byte 32 changed to `D7` | L frequencies add up to 63 | no |
| 9.5 with byte 5 (`10`) changed to `0F` | Output exceeds the unpacked size | no |
| 9.5 with byte 142 (`3F`) changed to `7F` | Padding bit that is not zero | yes |
| 9.5 without its last 5 bytes | Payload cut off | yes |

Bytes are counted from 0. A valid relative of the third and fourth streams has the
unpacked size 13 and the payload size 14, and decodes to `abcabcabcabca`.
