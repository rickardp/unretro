# FreeArc filters and method streams: specification

How to decode every built-in FreeArc link except PPMd, Tornado, GRZip and LZP (`entropy.md`).
Method strings, blocks and provenance are in [`container.md`](container.md); its sources, labels
(**SOURCE**, **TESTED**, **DECISION**, **ASSUMED**) and clean-room rules apply here. Unlabelled
statements are SOURCE and TESTED: an independent decoder written from the same facts reproduces
all vectors in `testdata/freearc` and the lzma, rep, exe, delta, dict, mm, tta and 4x4:lzma blocks
of the corpus (0.39 to 0.666).

## 1. Common rules

- A link turns one byte stream into another. The input of the last link is the stored data
  block; the output of the first is the block's file contents.
- A link's input ends where its data ends. **Most formats have no end marker and no total size**: they
  are records until the end of the input, and the end is valid only between records.
- The output size of an inner link is not known in advance. Only the block's total is.
- **Empty contents.** `lzma` gives 10 bytes, `rep` 20, `4x4` 4 bytes (the version); all other links here
  give 0 bytes. An empty input decodes to an empty output for every link (DECISION; the reference
  fails on it for `mm` and `tta`, although its archives contain such blocks, TESTED).
- Integers are little-endian. "Word" means 32 bits. A signed size uses two's complement.
- No stream format changed between 0.36 and 0.67 (0.24 differs in `lzp`). A later program only adds methods:

| Method | First seen | Last checked |
|---|---|---|
| `storing`, `lzma`, `rep`, `dict`, `delta`, `exe`, `mm`, `tta` | 0.40 or earlier | 0.67 |
| `4x4` | 0.60 | 0.67 |
| `dispack` | 0.666 (its unpacker only) | 0.666 |
| `lz4` (`lz4b` in the build of 2012-12-12, same stream), `dispack070` | 0.67 (absent from 0.666 and the 0.67 build of 2011-11-12) | 0.67; the names also in FreeArc'Next 0.11 |

## 2. storing

The bytes unchanged. `fake` and `crc` store nothing (container.md section 7.4).

## 3. lzma

Raw LZMA (LZMA1): no property byte, no dictionary size, no length. The stream begins with the
five range coder start bytes, the first of which is 0.

- `lc`, `lp`, `pb` come from the string: defaults 3, 0, 2. Limits 8, 4, 4. `lc` + `lp` may exceed 4
  (TESTED: `lc8` occurs), so a decoder made for LZMA2 limits is not enough.
- The dictionary size is the size in the string (default 64mb). It may be as small as `1kb`; use at
  least 4096 (DECISION). Distances above it are errors in the reference; accepting distances up
  to the output so far is harmless.
- The writer **always writes the end marker**, in every version, for control blocks, data blocks, and
  each frame inside `4x4`. In a chain the reference requires it. Decode until the marker; when the
  output size is known, stop with an error if more bytes would be produced. DECISION: when the
  output size is known and reached exactly at the end of input without a marker, accept.
- Bytes left after the marker are an error for a chained link.

Vectors: `lzma`, `lzma-lc1-lp2-pb1`, `lzma-empty`. The empty stream is
`00 83 FF FB FF FF C0 00 00 00`: the marker alone.

## 4. rep

| Field | Size |
|---|---|
| Window size W | word |
| Chunks, each: length L of the rest of the chunk | word |
| - match count N | word |
| - N match lengths | N words |
| - N match distances | N words |
| - N + 1 literal run lengths | N + 1 words |
| - the literals of all runs | the rest of L |
| End: a chunk with L = 0 | word |

Output alternates: run 1, match 1, run 2, …, match N, run N + 1. A match copies byte by byte from
*distance* back, so it repeats when the length exceeds the distance. Distances may reach into
earlier chunks. A valid distance is 1 to W and at most the output so far. L must equal
4 + 12N + 4 + the sum of the runs.

W is authoritative; the size in the string is only informative. Writers put at most 8 MiB of
output in a chunk (SOURCE). The last chunk before the end usually has N = 0. After the end word the
input must be exhausted.

Worked example `rep-hand` (W = 16):

| Bytes (words shown as values) | Meaning |
|---|---|
| 16 | W |
| 48 | L |
| 2; 6, 8; 2, 16; 10, 6, 0 | two matches (6 from 2, 8 from 16), three runs |
| `abcdefghijKLMNOP` | literals |
| 23 | L |
| 1; 5; 10; 0, 3; `xyz` | one match (5 from 10), an empty run, a run of 3 |
| 0 | end |

Output: `abcdefghijijijijKLMNOPghijijijOPghixyz` (38 bytes).

## 5. dict

Records until the end of input. A record starts with a signed word n.

- n negative: −n bytes follow, copied unchanged.
- n positive: a coded block of n bytes. Its output is at most the string's size (default 64 MiB).

A coded block has these parts:

1. **256 length bytes**, one for each byte value c: 0, c is a literal; 1, c is the first byte of a
   two-byte code; 2 to 255, c is a code for a word of that many bytes.
2. For every c with length byte 1, ascending: **256 reuse counts** (one byte each).
3. The words of the one-byte codes, ascending by c, concatenated.
4. One byte: the **separator**.
5. The words of the two-byte codes, ascending by first byte, then second byte 0 to 255. Each word is
   its *reuse count* of leading bytes from the **previous two-byte word** (in this order, across first
   bytes), followed by the bytes up to the next separator. The separator is dropped. The word may be empty.
   The first word has reuse 0.
6. One byte: the **prefix byte** P.
7. The text, to the end of the block.

From part 7 on, P is a first byte of two-byte codes, whatever its length byte was: P followed by b is
the single byte b. This is how bytes that are used as codes are written literally. In the text each byte
c is then a literal, a one-byte code, or a first byte that takes the next byte with it.

A reuse count larger than the previous word's length is an error (DECISION; the reference would copy
unrelated memory). A block that ends inside a part or in the middle of a two-byte code is an error.

Worked example `dict-hand`: the record length is `25 03 00 00` (805). The length bytes are 4 for
`80`, 1 for `81`, 0 elsewhere. Then the 256 reuse counts for `81`: 0, 5, 3, 0, 0 and zeros. Part 3 is `the ` (4 bytes),
the separator is `0A`. Part 5: `alpha 0A`, `bet 0A`, `ine 0A`, `beta 0A`, then 252 single `0A`
bytes, which gives alpha, alphabet, alpine, beta and empty words. P is `82`. The text

`80` `81 00` `20` `81 01` `20` `81 02` `2D` `81 03` `82 80` `82 0A`

decodes to `the ` `alpha` space `alphabet` space `alpine` `-` `beta` and the bytes `80 0A`. A
second record `FD FF FF FF` `end` copies `end`. Total output 35 bytes.

## 6. delta

Differences between rows of binary tables. Records until the end of input:

| Field | Size |
|---|---|
| Data length D | word |
| T: size in **bytes** of each of the next three arrays (a multiple of 4) | word |
| Skip of each table | T/4 words |
| Type of each table | T/4 words |
| Row count of each table | T/4 words |
| Data | D bytes |

Transform the D data bytes in place, then output them. Start at offset 0. For each table in order:
advance by its skip; the table's area begins there; process it; advance past it. Bytes outside
tables are unchanged. T = 0 is common: plain data.

**Type.** The position of the highest set bit is the row width w (the reference handles 1 to 30).
Bits 0 to w − 1 describe the columns: bit set, the column is *fixed* (never differenced); bit clear, it
is *differenced*. The area is w × rows bytes.

**Step 1, column order.** The area holds first all bytes of the fixed columns, row by row (within a row
in column order), then all bytes of the differenced columns in the same way. Put them back into
rows. With no fixed columns, or only fixed ones, this changes nothing.

**Step 2, addition.** For rows 1 onwards, using the restored row above it: go through the columns from
0 up with a carry that starts at 0 in each row. A differenced column becomes stored byte + byte above + carry;
keep 8 bits, the overflow is the new carry. A fixed column stays and resets the carry to 0. Neighbouring
differenced columns thus act as one little-endian integer.

Worked example `delta-hand`:

| Part | Bytes | Meaning |
|---|---|---|
| D, T | 24, 8 | two tables |
| Skips | 3, 1 | |
| Types | `14`, `04` (hex) | width 4 with column 2 fixed; width 2, none fixed |
| Rows | 3, 3 | |
| Data | `61 62 63` | skipped |
| | `41 42 43` | column 2 of rows 0 to 2 |
| | `F0 01 00`, `20 00 05`, `01 FF FF` | columns 0, 1, 3 |
| | `2D` | skipped |
| | `FE FF`, `03 00`, `FF FF` | second table |
| | `7A 7A` | after the tables |

Rows of the first table: `F0 01 41 00`; `10 02 42 05` (F0 + 20 overflows into column 1); `11 01 43 04`.
Second table: `FE FF`, `01 00`, `00 00`. A second record (2, 0, `OK`) is plain.

## 7. exe

The x86 branch filter ("BCJ") of 7-Zip with a program counter that starts at 0 and continues over
the whole stream. Same length in and out. The operand of an `E8` or `E9` byte at position p is taken
as an absolute address and made relative to p + 5.

State: a 3-bit *mask*, initially 0, and the position *last* of the last `E8`/`E9` examined, initially −1.
Scan upwards. A position is examined only if four more bytes follow it. At a byte that is `E8` or `E9`:

1. Let d be p − last. If d > 3, mask becomes 0; otherwise shift mask left by d − 1 and keep 3 bits. Set last to p.
2. If mask is not 0, reject the position when mask is 3, 5, 6 or 7, or when the byte at p + 4 − k is
   `00` or `FF`, where k is 1 for mask 1, 2 for mask 2, 3 for mask 4.
3. Reject it also when the byte at p + 4 is neither `00` nor `FF`.
4. A rejected position: shift mask left by 1, keep 3 bits, set its lowest bit; go on at p + 1.
5. An accepted position: let v be the word at p + 1. Compute r = v − (p + 5) modulo 2^32. If mask is not 0,
   look at the byte of r that is k places below its top byte (k as in step 2; k = 1 is bits 16 to 23). While that byte
   is `00` or `FF`, replace v by r with its low 32 − 8k bits inverted, and compute r and look again.
   Store the low 24 bits of r at p + 1 to p + 3. Store `FF` at p + 4 if bit 24 of r is set, else `00`.
   Go on at p + 5. Mask is unchanged.

Step 2 looks at bytes that were possibly not yet converted; step 1 uses the raw distance.

**Tail quirk** (TESTED). The reference works through a buffer of 262144 bytes: it fills the buffer, converts,
outputs what is finished, keeps the unfinished tail (0 to 4 bytes) and fills up again. When a filling
leaves **5 bytes or fewer** in the buffer, they are output unconverted. So a stream of exactly 5 bytes is
never converted, and neither is an opcode exactly 5 bytes before the end if the filling before it ended 1 to 5
bytes before the end of the stream (its tail plus the rest being 5 bytes). For example, with 262145 bytes
an `E8` at 262140 is left alone; with 262146 bytes an `E8` at 262141 is converted. A decoder
that works on the whole stream must reproduce this rule.

Vector `exe`: 180 bytes with adjacent, overlapping and rejected opcodes. First bytes, coded and decoded:

| Coded | `E8 06 00 00 00 E9 F2 05 00 00 FF E8 F8 00 00 00 00` |
|---|---|
| **Decoded** | `E8 01 00 00 00 E9 E8 05 00 00 FF E8 E8 00 00 00 00` |

## 8. mm

Byte 0 of the stream selects the form:

- `00`: everything after it is copied unchanged.
- `01`: differenced samples, below.
- anything else: reject (reserved for reordering, never written).

| Field | Size |
|---|---|
| `01` | 1 |
| Channels c | 1 |
| Bits per sample b | 1 |
| Length h of the untouched head | word |
| Head | h bytes, copied to the output |
| Padding | so many bytes that 7 + h + padding is a multiple of the frame size |
| Samples | to the end of input |

Sample size s is b/8 rounded up; the frame size is c × s. For each channel separately, a sample is the
stored little-endian value plus the previous sample of that channel, modulo 2^(8s). A final part shorter than a
frame is copied unchanged. For s above 4 (not written) samples are copied. c = 0 or b = 0: reject.

The previous samples start at 0. The padding bytes are loaded over the start of these initial values. Writers
always write zeros, so skipping the padding is right for every genuine stream; a reader that wants to match the
reference loads them in channel order, s bytes each (for s = 3, 4 bytes each, the fourth ignored).

Worked example `mm-pad`: `01 01 10`, h = `02 00 00 00`, head `68 64`, one padding byte `05` (7 + 2 = 9, frame
size 2), samples `01 00`, `FF FF`, `03 00`, rest `7A`. Output: `68 64`, `06 00`, `05 00`, `08 00`, `7A`.

Whether a block has audio, a bitmap or neither is decided by the writer; the reader never analyses WAV or
BMP headers.

## 9. tta

An early form of the TTA lossless audio coder. All arithmetic is 32-bit two's complement with
wrap-around unless noted; "shift right" of signed values is arithmetic.

### 9.1 Stream

| Field | Size | Meaning |
|---|---|---|
| Level | 1 | 0 to 3. **0: everything after the 4 header bytes is copied unchanged** |
| Flags | 1 | bit 0: floating point; bits 1 to 7 as a number R: 0 normal, 1 no entropy coding, others reject |
| Channels c | 1 | |
| Bits per sample | 1 | rounded up to s bytes |
| Head length h | 4 | |
| Head | h | copied |
| Blocks | | until the end of input |

Reject integer data with s above 3, floating point with s other than 4, and c = 0 or s = 0.

A block:

1. Word: output size n of the block. It has n / (c × s) whole frames; the remaining bytes are the *rest*.
2. If R is 0, word: size z of the coded data. z = 0 means that n bytes follow unchanged; the block is complete.
3. The *lanes*: c for integers, 2c for floating point. With R = 0 they are coded one after the other in a single bit
   stream of z bytes, each lane with all its values, without alignment between lanes. With R = 1 each lane is one
   signed word for each frame, without a z field.
4. The rest: (n modulo (c × s)) bytes, copied after the block's frames.

Writers use up to 2^18 frames in a block. All coder and filter state starts anew in every block and lane.

### 9.2 Values

Bits are taken from the lowest bit of each byte upwards. State for a lane: k0 = k1 = 10, sum0 = sum1 = 16384. The threshold
t(k) is 2^(k+4), at most 2^31. For each value:

1. Count 1 bits up to a 0 bit, which is consumed. If the count is exactly 50, the true count is the next 32 bits.
2. Count 0: k is k0, *deep* is false. Otherwise subtract 1 from the count, k is k1, *deep* is true.
3. u = count × 2^k + the next k bits.
4. If deep: sum1 becomes sum1 + u − (sum1 shifted right by 4). If k1 > 0 and sum1 < t(k1), decrease k1; otherwise if sum1 >
   t(k1 + 1), increase k1. Then add 2^k0 to u.
5. Always: the same update for sum0 and k0 with the new u.
6. u odd: the value is (u + 1) / 2. u even: it is −u / 2.

### 9.3 Filters

Each value passes through up to three adaptive filters, then a fixed predictor. The order is third,
second, first, predictor. Parameters are order o, shift f and mode, chosen by level and s:

| Filter | Level | s = 1 | s = 2 | s = 3 | s = 4 |
|---|---|---|---|---|---|
| first | 1 | 8, 10, 0 | 8, 9, 0 | 8, 10, 0 | 8, 12, 1 |
| first | 2 | 8, 10, 0 | 8, 11, 0 | 8, 10, 0 | 16, 12, 1 |
| first | 3 | 8, 10, 0 | 8, 11, 0 | 8, 10, 0 | 32, 12, 1 |
| second | 1 | none | none | none | none |
| second | 2 | 16, 10, 1 | 16, 9, 1 | 16, 10, 1 | none |
| second | 3 | 32, 11, 1 | 32, 11, 1 | 32, 11, 1 | none |
| third | 1, 2 | none | none | none | none |
| third | 3 | none | 16, 9, 1 | 16, 10, 1 | none |

A filter has three lists of o words, all 0 at first: weights q, history h and adjustments a. Index o − 1 is the most recent. For an
input x:

1. S = 2^(f−1) + the sum of all q[i] × h[i]. The output is y = x + (S shifted right by f).
2. If x is negative, add a[i] to every q[i]; if positive, subtract; if 0, nothing. This uses a before step 4.
3. Form four new history values, for the last three entries and y. In mode 1 they are h[o−3], h[o−2], h[o−1], y. In mode 0:
   n3 = y; n2 = n3 − h[o−1]; n1 = n2 − h[o−2]; n0 = n1 − h[o−3]; the values are n0, n1, n2, n3.
4. Shift both lists down by one place. The last four entries of h are the four values of step 3. The last four of a depend only on
   their signs: for n0 +1 or −1, for n1 +2 or −2, for n2 +2 or −2, for n3 +4 or −4. The sign is **plus for a negative value** and
   minus otherwise (0 included).

**Predictor.** With p the previous output of the predictor in this lane (0 at first): for s = 1 take m = 4, for s = 2 or 3 take m = 5. The
result is x + ((p × 2^m − p) shifted right by m), where p is sign-extended to 64 bits, the shift is done
on 64 bits and the result is cut to 32 bits. For s = 4 the result is x + p.

### 9.4 Lanes to samples

**Integers.** With c = 1 the lane is the channel. Otherwise, for each frame, with v0 to v(c−1) the lane values: add half of v(c−2),
rounded **towards zero**, to v(c−1). Then for j from c − 1 down to 1, replace v(j−1) by v(j) − v(j−1).
Store the channels in order, each as its low s bytes, little-endian; for s = 1 add 128 first.

**Floating point.** Lane j has the high part, lane j + c the low part of channel j. Add `3F80` to the high part; that is bits 16 and up. Take the
absolute value of the low part minus 1, 16 bits, and reverse the order of its 16 bits: bits 0 to 15. Bit 31 is
also set if the low part is negative. Store the word.

### 9.5 Worked example

`tta-8x1`: `03 00 01 08`, level 3, integer, one channel, 8 bits; h = 44 (a WAV head); block n = 400, z = 239, then
`00 B0 C0 03 0B 44 90 40 …`.

| Step | First eight values |
|---|---|
| after 9.2 | 0, 6, 8, 6, 9, 5, 7, 7 |
| after the filters | 0, 6, 8, 6, 9, 5, 7, 7 (too small to change yet) |
| after the predictor | 0, 6, 13, 18, 25, 28, 33, 37 |
| output bytes | 128, 134, 141, 146, 153, 156, 161, 165 |

Later in the lane the filters act. For values 196 to 199: coded −3, 2, −1, 1; after the second filter −5, 0, −3, −1; after the
first −7, −3, −5, −3; after the predictor −29, −31, −35, −36.

The coded data begins `00 B0 C0 03 0B 44`. First value: the lowest bit of `00` is 0, so count 0 and k = 10; the next ten
bits are 0, so u = 0 and the value is 0. sum0 becomes 15360, below t(10), so k0 becomes 9. Second value: 11 bits are used;
bit 3 of `B0` is 0, count 0; the next nine bits, lowest first, are 1 1 0 1 0 0 0 0 0, u = 11, odd, value 6.

## 10. lz4

As a link of its own: one byte `01` (the LZ4 stream version; others are rejected), then records until the end of
input: a signed word n. n negative: −n bytes unchanged. n positive: one LZ4 block of n bytes. Blocks are
independent and give at most the `b` size (default 1 MiB).

**LZ4 block.** Sequences of: a token byte; more literal length bytes if its high four bits are 15; the literals; a two-byte
distance; more match length bytes if the low four bits are 15. The length bytes are added up to and including the
first that is not 255. The match length is the low four bits (plus additions) plus 4. The distance is little-endian, 1 to 65535, and not beyond the block's start. The
block ends right after the literals of its last sequence.

**Byte order trap** (TESTED). The 0.67 sources, compiled on Linux with the GNU C library, take a system macro for a sign of a
big-endian machine and write distances with the **high byte first**. The Windows builds and all known real
archives use the normal order. DECISION: use the normal order; if a block fails or a checksum mismatches, an implementation may retry with swapped distances. The vectors here have the normal order.

Vector `lz4`: `01`, `98 01 00 00` (408 bytes), then token `F1`, `22` (15 + 34 = 49 literals), `holds every filter method
archive the has that to`, distance 16, length 1 + 4.

## 11. 4x4

Cuts the data into independent frames of an inner method, for parallel work.

| Field | Size |
|---|---|
| Format version, 0 | word |
| Frames until the end of input: output size n | word |
| - stored size z | word |
| - data | z bytes |

- n = `FFFFFFFF`: the z bytes are the output (a frame that did not shrink).
- Otherwise the data is a complete stream of the inner method, started anew, and must give **exactly** n bytes.
- Empty contents: only the version word. Other versions: reject.
- Frame sizes come from the `b` parameter or the inner method; do not derive them from the string. The reference requires that no
  frame is larger than what the string implies.

The inner data is the same as for the method as a link of its own (sections 3 to 12 and `entropy.md`),
with one exception, **lz4**: the data is one byte `01` followed by a single LZ4 block, without a
size word. n is needed as its output size.

Tested inner methods: lz4, lzma, exe, dict, tta. The inner parameters are found as in container.md section 7.3. The
inner method cannot be a chain, and `4x4` inside `4x4` is not meaningful: reject nesting (DECISION).

Vector `4x4-lz4`: `00 00 00 00`, then `00 04 00 00` (1024) `FA 02 00 00` (762), `01`, a block of 761 bytes, and so on.
`4x4-stored`: `00 00 00 00`, `FF FF FF FF`, `40 00 00 00`, 64 raw bytes, and so on.

## 12. dispack070

An x86 code filter by Fabian Giesen, version 0.70, framed by FreeArc. The older method name `dispack` has the
same stream format: the 0.666 unpacker decodes the three `dispack070` streams tried under that name (TESTED).

### 12.1 Records

The first word is the chunk size C (writers: 16384). Then records until the end of input. Each starts with a word t:

| t | Record |
|---|---|
| `C71B3AE1` | word n; n bytes copied unchanged |
| `C71B3AE2` | word: **output** size n; word: input size z; z bytes of filtered code |
| `C71B3AE0`, `C71B3AE3` to `C71B3AEF` | reject |
| anything else | not a tag: these four bytes are the first of C bytes copied unchanged |

C and n are at most the string's size S (default 8 MiB), z at most S + S/4 + 1024.

A *base address* starts at 2^30. After each record add its output size; if the result is 3 × 2^30 or more, subtract 2 × 2^30.

### 12.2 Filtered code

19 words with the sizes of 19 streams, then the streams in that order. The sizes plus 76 must equal z.

| No. | Stream | No. | Stream |
|---|---|---|---|
| 0 | codes: prefixes, opcodes, ModRM, table lengths | 13 | 16-bit immediates |
| 1 | SIB bytes | 14 | 32-bit immediates |
| 2 | target indexes | 15 | 32-bit displacements |
| 3 to 10 | 8-bit displacements for base register 0 to 7 | 16 | 32-bit addresses |
| 11 | short jump offsets | 17 | new targets |
| 12 | 8-bit immediates | 18 | jump targets |

16-bit and 32-bit values are **big-endian in the streams and little-endian in the output**. "Copy" below means: take from the
stream, convert, write.

State for the record: a list of 256 *targets*, all 0, and a flag *function start*, initially set.

**Taking a target:** take an index byte from stream 2. If 0, take a new target from stream 17 and insert it at the front of the list; the last
entry drops out. If i > 0, take entry i − 1 (counting from 0) and move it to the front.

Repeat until stream 0 is empty. Let A be the base address plus the output of this record so far. Take a byte x from
stream 0:

1. x = `CE`: a table. Take one more byte from stream 0; that number plus 1 is the count. Take that many targets and write each as a word.
   Start over; nothing else changes, not even *function start*.
2. If *function start* is set and x is not `CC`: insert A at the front of the target list and clear the flag.
3. x = `F1`: copy one more byte from stream 0. Start over.
4. Write x. If x = `66`: remember *short operands*, copy the next byte of stream 0 and call it x from now on.
5. If x is `C2`, `C3` or `CC`, set *function start*.
6. If x = `0F`: copy a second byte y from stream 0; the class is entry y of table 2. Otherwise it is entry x of table 1. Class F: reject.
7. If x is `9A`, `EA` or `C8`: copy 16 bits from stream 13.
8. The class is a hexadecimal digit: its low two bits are the *form*, its high two bits the *kind*. If the form is 2 or 3:
   - copy the ModRM byte m from stream 0;
   - if the form is 3, the class is replaced by entry reg + 8 × (bit 0 of x) + 16 × (bit 3 of x) of table 3, reg being bits 3 to 5 of m; class F: reject;
   - if the low three bits of m are 4 and m is below `C0`: copy a SIB byte from stream 1;
   - if the top two bits of m are 01: copy a byte from stream 3 + (low three bits of m);
   - if the top two bits of m are 10, or m AND `C7` is 5, or m is below `40` and there is a SIB byte whose low three bits are 5: copy 32 bits, from stream 16 if m AND `C7`
     is 5, else from stream 15.
9. If the form (after step 8) is 1:
   - kind 0: copy 32 bits from stream 16;
   - kind 1: copy 32 bits from stream 18;
   - kind 2: copy a byte from stream 11;
   - kind 3: a 32-bit relative branch. If x = `E8`, take a target; otherwise take 32 bits from stream 18. Write target − (address just after these four bytes), modulo 2^32.
10. For any other form: kind 1 copies a byte from stream 12; kind 2 copies 16 bits from stream 13; kind 3 copies 32 bits from stream 14, or with short
    operands 16 bits from stream 13; kind 0 nothing.

In step 9 addresses are base address plus output position. All streams must be used up at the end and the output must be exactly n (DECISION; the reference
checks only that no stream is overrun).

**Table 1**, class by opcode (row: high digit, column: low digit):

| |0|1|2|3|4|5|6|7|8|9|A|B|C|D|E|F|
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| **0** |2|2|2|2|4|C|0|0|2|2|2|2|4|C|0|0|
| **1** |2|2|2|2|4|C|0|0|2|2|2|2|4|C|0|0|
| **2** |2|2|2|2|4|C|0|0|2|2|2|2|4|C|0|0|
| **3** |2|2|2|2|4|C|0|0|2|2|2|2|4|C|0|0|
| **4** |0|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0|
| **5** |0|0|0|0|0|0|0|0|0|0|0|0|0|0|0|0|
| **6** |0|0|2|2|0|0|0|0|C|E|4|6|0|0|0|0|
| **7** |9|9|9|9|9|9|9|9|9|9|9|9|9|9|9|9|
| **8** |6|E|6|6|2|2|2|2|2|2|2|2|2|2|2|2|
| **9** |0|0|0|0|0|0|0|0|0|0|5|0|0|0|0|0|
| **A** |1|1|1|1|0|0|0|0|4|C|0|0|0|0|0|0|
| **B** |4|4|4|4|4|4|4|4|C|C|C|C|C|C|C|C|
| **C** |6|6|8|0|2|2|6|E|4|0|8|0|0|4|F|0|
| **D** |2|2|2|2|4|4|0|0|2|2|2|2|2|2|2|2|
| **E** |9|9|9|9|4|4|4|4|D|D|1|9|0|0|0|0|
| **F** |0|F|0|0|0|0|3|3|0|0|0|0|0|0|3|3|

**Table 2**, class by second byte after `0F`:

| |0|1|2|3|4|5|6|7|8|9|A|B|C|D|E|F|
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| **0** |F|F|F|F|F|F|0|F|0|0|F|F|F|F|F|F|
| **1** |2|2|2|2|2|2|2|2|2|F|F|F|F|F|F|F|
| **2** |2|2|2|2|F|F|F|F|2|2|2|2|2|2|2|2|
| **3** |0|0|0|0|0|0|F|0|F|F|F|F|F|F|F|F|
| **4** |2|2|2|2|2|2|2|2|2|2|2|2|2|2|2|2|
| **5** |2|2|2|2|2|2|2|2|2|2|2|2|2|2|2|2|
| **6** |2|2|2|2|2|2|2|2|2|2|2|2|2|2|2|2|
| **7** |6|6|6|6|2|2|2|0|F|F|F|F|F|F|2|2|
| **8** |D|D|D|D|D|D|D|D|D|D|D|D|D|D|D|D|
| **9** |2|2|2|2|2|2|2|2|2|2|2|2|2|2|2|2|
| **A** |0|0|0|2|6|2|2|2|F|F|F|2|6|2|F|2|
| **B** |2|2|2|2|2|2|2|2|F|F|F|2|2|2|2|2|
| **C** |2|2|2|2|2|2|2|2|0|0|0|0|0|0|0|0|
| **D** |2|2|2|2|2|2|2|2|2|2|2|2|2|2|2|2|
| **E** |2|2|2|2|2|2|2|2|2|2|2|2|2|2|2|2|
| **F** |2|2|2|2|2|2|2|2|2|2|2|2|2|2|2|F|

**Table 3**, rows by opcode, columns by reg:

| Opcode |0|1|2|3|4|5|6|7|
|---|---|---|---|---|---|---|---|---|
| `F6` |6|F|2|2|2|2|2|2|
| `F7` |E|F|2|2|2|2|2|2|
| `FE` |2|2|F|F|F|F|F|F|
| `FF` |2|2|2|F|2|F|2|F|

### 12.3 Worked example

`dispack070-hand`: C = 8; `RAWCHUNK` (no tag); tag `C71B3AE2`, n = 50, z = 122; tag `C71B3AE1`, 3, `end`. The base address of the code
is `40000008`.

Streams: 0 = `E8 C3 CC 55 E8 74 8B 45 83 04 F1 0B 0F 84 E8 66 B8 C8 CE 01`, 1 = `24`, 2 = `00 02 01 01 00`, 8 = `FC`, 11 = `05`, 12 = `09 01`,
13 = `12 34 00 10`, 17 = `40 00 01 00 40 00 02 00`, 18 = `40 00 00 0D`.

| Output offset | Output | Explanation |
|---|---|---|
| 0 | `E8 F3 00 00 00` | insert 40000008; index 0: new target 40000100, less 4000000D |
| 5 | `C3` | sets function start |
| 6 | `CC` | flag stays |
| 7 | `55` | insert 4000000F |
| 8 | `E8 EB 00 00 00` | index 2: entry 1 is 40000100, less 40000015 |
| 13 | `74 05` | short jump |
| 15 | `8B 45 FC` | displacement from stream 8 (register 5) |
| 18 | `83 04 24 09` | SIB, 8-bit immediate |
| 22 | `0B` | escaped by `F1` |
| 23 | `0F 84 E8 FF FF FF` | jump target 4000000D, less 40000025 |
| 29 | `E8 D6 00 00 00` | index 1: 40000100, less 4000002A |
| 34 | `66 B8 34 12` | short operand |
| 38 | `C8 10 00 01` | 16 bits, then 8 bits |
| 42 | `00 01 00 40`, `00 02 00 40` | table of 2: index 1; index 0 with 40000200 |

Vector `dispack070` covers ordinary code and a sweep over all opcode bytes with random operands, so most branches of the tables and many escapes.

## 13. External programs and plug-ins: out of scope

FreeArc runs other programs for methods declared in `arc.ini`, and loads `cls-*.dll` plug-ins. Their names appear in method strings like
built-in ones. Report the method as unsupported. None has a public format description in FreeArc.

**srep** and **bmf** (`bmf2`) are such external programs. They were never built in: no srep or BMF decoder exists in any version, and BMF is
closed source. `pmm` (PPMonstr) is declared inside the program but also runs an external one.

| Kind | Names in the stock configurations of 0.40 to 0.60 |
|---|---|
| Preprocessors | `precomp`, `precomp04`, `precomp038`, `precomp037`, `pprec`, `ecm`, `srep`, `bcj2`, `bcj1`, `e89`, `tiffprec030`, `mtf`, `tar`, `tarlzp`, `xwrt`, `lzp21`, `lzp22` |
| Pictures, audio | `jpg`, `bmf2`, `mma1` to `mma3`, `tak`, `ofr`, `ofrmax`, `ofraw`, `mac`, `la04b`, `la03c`, `acwav`, `rkau` |
| Archivers | `7z`, `7z7`, `7zx`, `7z0`, `rar`, `rarb`, `rart`, `rar0`, `rara`, `uharc`, `uharcx`, `nz2` to `nz70`, `sbc`, `zip7`, `zip25`, `slug`, `slugx`, `thor`, `csc21` to `csc31`, `44`, `444` |
| PPM and mixing | `pmm`, `pmmJ`, `pmmi`, `pmmh`, `ppms`, `ppmdsh7`, `ppmds8`, `dul`, `dul0`, `dult`, `dur`, `dur0`, `durt`, `ccm…`, `ccmx…`, `cmm…`, `lpaq…`, `paq8…`, `paq9…`, `lpq1`, `uda`, `slim…`, `hook…`, `bee`, `o2…`, `mix…` |
| BWT and LZ | `dark`, `bbb`, `bssc`, `dc99`, `ybs`, `uhbc`, `bcm…`, `bwt110`, `obwt…`, `quad`, `balz…`, `tc`, `lzpxj`, `quick…`, `qpress…`, `fzip…`, `rzm007`, `sr2`, `sr3a`, `torn`, `pbzip2`, `pigz`, `chile`, `mcomp` |

**One recoverable case** (SOURCE). For these programs (for `pmm` the source leaves it undefined; not if the user's configuration says `header = 0`) the data begins with one byte: `01`, the rest is
the program's output; `00`, **the rest is the unchanged data**, because the program failed or was missing. A reader may decode the `00` case of a method it does
not know (DECISION: only if the checksums of the files then match). Archives of very old versions lack this byte.

FreeArc'Next also has `zstd` (Zstandard 1.1) as a built-in method; it was not seen in an `ArC\x01` archive.

## 14. Test vectors

`testdata/freearc/README.md` lists method string, stream file, plain file, sizes and checksum. `streams/x.bin` with the listed string must give the `plain/` file.
Archives with several of these methods are listed there as well. Vectors ending in `-hand` and `mm-pad` were assembled by hand from the rules above and decoded by the
reference.

## 15. Safety requirements

- Every size field is hostile. Compare it with the bytes left in the input before allocating or reading; treat signed sizes of −2^31 as errors.
- Give each link an output limit. The last known limit is the block's total; links that only transform (`exe`, `delta`, `mm`, `tta`, `dict`,
  `dispack070`) must stop when the outer limit is passed. DECISION: allow an intermediate stream at most 2 × the block's total + 64 MiB. Expanding links (`lzma`, `rep`, `dict`, `lz4`) are the ones that can explode.
- `rep`: N is up to 2^32 − 1; check 12N + 8 against L in 64 bits. W up to 4 GiB: do not allocate it, a history as long as the output so far is enough. Matches of length 0 are allowed and must not loop.
- `dict`: check each part against the block's end; the number of words is at most 65536. Total word storage can grow through reuse: at most 255 reused bytes each.
- `delta`: T must be a multiple of 4 and 3T must fit; width × rows is computed in 64 bits and must stay inside D, as must every skip. Reject type 0 and widths above 30; width 0 (type 1) with any row count is a no-op, reject it.
- `mm`, `tta`: c × s can be 0; a head length can be 4 GiB; a `tta` block of size 0 is legal but must consume its 8 bytes.
- `tta`: the unary count may run into the end of the data: stop with an error, never read zeros forever. Number of frames is limited by the bits available, as each value takes at
  least one bit when k is 0. Do not allocate lanes before checking n against the output limit. n above 2^30 and z above 2^30: reject, like the reference. Clamp k0 and k1 to at most 31; a shift by k of a count that overflows 32 bits wraps.
- `lz4`: distance 0 and distances before the block start are errors; the output may not exceed the block limit.
- `4x4`: check n against the output limit before allocating; z = 0 is an error unless n is 0. A stream of frames with n = 0 must terminate.
- `dispack070`: C = 0 with an untagged record cannot be right (four bytes are already taken): require C to be at least 4. A final untagged chunk shorter than C is an error.
  Every stream access and every write must be checked.
- `exe`: no expansion; the inner loop of step 5 ends after at most two rounds for real data, limit it to 4.

### Observed implementation gaps

Not to be imitated: the reference does not check a `dict` reuse count or word ends, the row counts of `delta`, or the final output size of `dispack070`; its TTA code gives
wrong results on 64-bit Linux because it relies on a 32-bit "long"; its `mm` encoder crashes on some short inputs; the byte-order trap of section 10.

## Clean-room feedback

From the implementation side, settled with the vectors:

- Section 7: the tail quirk is the only place where the buffer size matters. Buffers overlap by the 4 bytes of the
  tail, so later refills end at multiples of 262140 plus 4, not of 262144: an `E8` at 524280 in a stream of
  524285 bytes is left alone. The state (mask, last position) goes on across refills.
- Sections 5 and 10: a record with n = 0 is not described. In `lz4` it is read as an empty block, in `dict` it is an error.
- Section 8: it is not said what happens if the input ends inside the padding. The reader takes it for a stream without samples.
- Section 15: for `lz4` and `dict` the block limit comes from the method string. The reader accepts blocks up to the default
  (`lz4`) or 1 MiB (`dict`) even if the string says less.
