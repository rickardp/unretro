# 7z: coders

Prose specification for clean-room implementation of the coders a 7z folder can use and that
this repository does not specify elsewhere: BCJ2, PPMD, Deflate64, Delta, Swap2 and Swap4,
and what 7z adds to BZip2, LZMA, LZMA2 and Zstandard. The container (folders, how coders are connected,
where sizes and checksums are stored) and the branch filters have their own documents;
encryption is not covered.

Contents: 1 how to read this document; 2 method IDs and properties; 3 rules for every coder;
4 BCJ2; 5 PPMD; 6 Deflate64; 7 Delta; 8 Swap2 and Swap4; 9 BZip2; 10 LZMA and LZMA2;
11 test vectors; 12 safety; 13 evidence; 14 open points; 15 packing.

## 1. How to read this document

### 1.1 Provenance

An implementer works from this document alone and does not consult the sources below. It holds
no program code, only prose, tables of constants, worked examples and test vectors.

| Source | Used for |
|---|---|
| LZMA SDK 26.01, `https://www.7-zip.org/a/lzma2601.7z`, public domain: the method list in `DOC`, and in `C` and `CPP/7zip/Compress` the BCJ2, PPMd, Delta, byte swap, branch filter and LZMA wrapper files | sections 2 to 5, 7, 8, 10 |
| `contrib/infback9` of zlib, `https://github.com/madler/zlib` (zlib licence): its constant tables | section 6 |
| 7-Zip 26.01 for macOS (`7zz`) and Info-ZIP `unzip`, both only as black boxes | everything marked TESTED |
| [`../rar/rar29-ppmd.md`](../rar/rar29-ppmd.md) | the PPMd variant H model |

No RAR source and no 7-Zip source outside the SDK was read.

### 1.2 Evidence labels

| Label | Meaning |
|---|---|
| SOURCE | read in a source listed above |
| VERIFIED | a decoder following the statement reproduces real archives (section 13) |
| TESTED | `7zz` 26.01 was given a purpose-built archive and behaved this way |
| DECISION | a choice made here, mostly for input that no encoder makes |

Statements without a label are SOURCE and VERIFIED.

Numbers starting with `0x` and vectors are hexadecimal. "Corrupt" means that decoding of the
folder fails.

## 2. Method IDs and properties

The ID is given as the bytes stored in the coder record. "Properties" is what the record's
property bytes must be; anything else is refused as unsupported by `7zz` (TESTED for every
row), and should be here (DECISION). A record that has the property flag but a length of
0 is the same as one without properties (TESTED for BCJ2 and all branch filters).

| ID | Coder | In / out streams | Properties | Where |
|---|---|---|---|---|
| `00` | Copy | 1 / 1 | none | |
| `03` | Delta | 1 / 1 | exactly 1 byte | section 7 |
| `21` | LZMA2 | 1 / 1 | exactly 1 byte, 0 to 40 | section 10 |
| `02 03 02` | Swap2 | 1 / 1 | none | section 8 |
| `02 03 04` | Swap4 | 1 / 1 | none | section 8 |
| `03 01 01` | LZMA | 1 / 1 | 5 bytes or more | section 10 |
| `03 03 01 1b` | BCJ2 | **4 / 1** | none | section 4 |
| `03 04 01` | PPMD | 1 / 1 | 5 bytes or more | section 5 |
| `04 01 08` | Deflate | 1 / 1 | none | RFC 1951 |
| `04 01 09` | Deflate64 | 1 / 1 | none | section 6 |
| `04 02 02` | BZip2 | 1 / 1 | none | section 9 |
| `04 f7 11 01` | Zstandard | 1 / 1 | any, ignored | section 2.2 |

### 2.1 Branch filters: properties only

Their conversion is specified in [`../xz/bcj.md`](../xz/bcj.md). All have 1 input and 1 output. The two newest have
an optional **start offset**; for all others the offset is always 0 and any property bytes, even
four zeros, make the method unsupported. (TESTED for every row with property lengths 0, 1, 2, 3, 4,
5 and 8, and with the offsets 0, 1, 2, 4, 8, 16, `0x1000` and `0xfffffffc`.)

| ID | Filter | Property bytes | Offset must be a multiple of |
|---|---|---|--:|
| `03 03 01 03` | x86 (BCJ) | none | |
| `03 03 02 05` | PowerPC, big-endian | none | |
| `03 03 04 01` | IA-64 | none | |
| `03 03 05 01` | ARM, little-endian | none | |
| `03 03 07 01` | ARM Thumb | none | |
| `03 03 08 05` | SPARC | none | |
| `0a` | ARM64 | none, or 4 | 4 |
| `0b` | RISC-V | none, or 4 | 2 |

- The four bytes are an unsigned little-endian number, the address of the first byte of the
  coder's output. No bytes means 0. A misaligned offset is unsupported, not corrupt.
- Decoding data with offset n gives the same bytes as decoding n filler bytes followed by the
  data with offset 0 and dropping the first n (TESTED: ARM64 with 4096, RISC-V with 4096 and
  4098). So the offset is simply the starting value of the filter's position counter, which
  wraps at 2^32.
- `7zz` writes the property only for an offset other than 0.
- `7zz` does **not** know the one-byte IDs `04` to `09`, which `.xz` uses for the older filters,
  nor `03 03 03 01` (Alpha) and `03 03 06 05` (M68K), which the method list mentions (TESTED).
  Treat them as unsupported (DECISION).

### 2.2 Zstandard

Not a method of 7-Zip itself: `7zz` 26.01 refuses it (TESTED). The 7-Zip-zstd codecs and libarchive
write it. The input is one or more frames of RFC 8878, each with or without a checksum and a content
size; skippable frames may stand anywhere between them.

The properties name the encoder and are not needed: libarchive 3.8.11 and p7zip 17.05 write 5 bytes
(`01 05 03 00 00` and `01 04 03 00 00`: library version, level, two zeros). **DECISION**: ignore
them, whatever their length. A frame with a dictionary ID or a window over 128 MiB is unsupported, as
in `.zst` files.

VERIFIED with solid archives of both writers, also as input of LZMA2 and behind the x86 filter. The
ID `04 01 5d`, Zstandard's number in zip files, was not seen in a 7z archive and stays unsupported.

## 3. Rules for every coder

- The size of every coder output is known from the folder record, and each decoder is told it. A
  7z coder never has to find its own end.
- Each coder's input is delimited too. After the last output byte, `7zz t` requires that the
  input is used up to its last byte. A leftover byte is an error for BCJ2, PPMD, Deflate64,
  BZip2, LZMA and LZMA2 (TESTED for each).
- **DECISION**: the decoder must produce exactly the declared number of bytes; if it needs input
  that does not exist, the folder is corrupt. The stricter end conditions below are worth
  checking when a folder is decoded to its end, but the CRC-32 in the archive decides:
  when it matches, unused input is no reason to withhold a file. A folder without any
  checksum has only these end conditions; there, apply them.
- State is never reset between the files of a solid folder. A folder is one stream for every
  coder; files are cut from the final output.

## 4. BCJ2

An x86 filter that takes the 32-bit operands of `CALL`, `JMP` and long conditional jumps out of
the program into streams of their own. An operand is stored as an absolute address, most
significant byte first, so that calls to one target look alike.

### 4.1 The four inputs

In the order of the coder's input indexes:

| Input | Name | Contents |
|--:|---|---|
| 0 | main | the program without the operands that were taken out |
| 1 | call | operands of opcode `e8`, 4 bytes each |
| 2 | jump | operands of opcode `e9` and of `0f 80` to `0f 8f`, 4 bytes each |
| 3 | range | range-coded decisions: was the operand here taken out? |

The folder's connections say where each input comes from. 7-Zip usually compresses 0 with LZMA,
1 and 2 with LZMA models made for them, and stores 3 as it is: it is already
entropy-coded. Do not rely on that; `-m0=BCJ2` alone gives a folder with one coder and four
packed streams.

In valid data the output size is the sum of the sizes of main, call and jump. This may be
checked before anything is decoded.

### 4.2 Decisions

The range coder is that of LZMA, with 11-bit probabilities:

- **Start.** Read 5 bytes from the range input. The first must be 0. The other four, most significant
  byte first, are the initial code; `ffffffff` is corrupt. The initial range is
  `0xFFFFFFFF`. This happens even if the output has no branch at all or is empty, so the
  range input is never shorter than 5 bytes (TESTED).
- **Decision** with probability p: bound = floor(range / 2048) × p. If code < bound, the
  result is 0, range becomes bound, and p increases by floor((2048 − p) / 32). Otherwise the result
  is 1, code and range both decrease by bound, and p decreases by floor(p / 32).
- **After each decision**, if range is below 2^24: multiply range by 256, and
  code = code × 256 + the next byte of the range input (modulo 2^32). Once is always enough.

There are **258 probabilities**, all 1024 at the start:

| Index | Used for |
|--:|---|
| 0 | a conditional jump, `0f 80` to `0f 8f` |
| 1 | opcode `e9` |
| 2 + b | opcode `e8`, where b (0 to 255) is the output byte before the `e8` |

### 4.3 Decoding

Two values are carried along: the number of output bytes so far (modulo 2^32), the
**position**, and the **previous byte**, the last byte put out, from whichever stream.
Both are 0 at the start.

Until the output is complete:

1. Copy one byte B from main to the output.
2. B is a **marker** if it is `e8`; or `e9`; or `80` to `8f` with `0f` as the previous byte. The
   previous byte meant here, and in the choice of the probability for `e8`, is the one before B.
   If B is no marker, go on with the next byte.
3. For a marker, make one decision with the probability from 4.2. Result 0: nothing
   was taken out; go on with the next byte.
4. Result 1: read 4 bytes, most significant first, from call if B is `e8`, else from
   jump. Call this number the target. The operand is target − (position + 4) modulo 2^32, where
   position already counts B: the subtracted value is the position **after** the operand. Put
   the operand out as 4 bytes, **least significant first**. The previous byte is now the last of
   these, the operand's most significant byte.

Consequences that are easy to get wrong:

- The four operand bytes are not examined for markers. But the last of them is the previous
  byte for the byte that follows, for both purposes: if an operand ends in `0f` and main goes on with
  `82`, that `82` is a marker with probability 0. (VERIFIED with constructed data; second
  vector of 11.1.)
- After result 0 the marker is an ordinary previous byte: in `e8 e8` the second `e8` uses
  index 2 + `0xe8` = 234, and `0f e8` uses index 17.
- **A marker that is the very last byte of the output still has a decision**, always 0.
  Its probability update has no effect, but it can consume a byte of the range input.
- The position counts all output of the coder from its start, also across the files
  of a solid folder. Files are not at position 0. There is no start offset property.
- The arithmetic is modulo 2^32 also for outputs above 4 GiB.

### 4.4 Decoding in pieces

Output and any input may be cut anywhere. The state to keep is: position, previous byte,
range, code, the 258 probabilities, whether the current marker's decision
is still due, and up to 3 operand bytes that did not fit or up to 3 bytes of an incomplete target.
Nothing else is remembered: a piece boundary has no meaning in the format.

### 4.5 End and strictness

When the output is complete, a valid stream has: all four inputs used up exactly, and
code = 0. `7zz` checks all of this (TESTED: one byte more in main, call or range, four bytes more in
call, or a changed last range byte are errors, although the output is right). It also held in the
archives written by 7-Zip 9.20, 16.04 and 26.01.

Corrupt in any case: a missing byte in main, range, or in a target of call or jump while output
is still due; a taken-out operand that does not fit in the rest of the output (DECISION);
a wrong range start.

## 5. PPMD

PPMd variant H by Dmitry Shkarin, with the range coder replaced. The model is the one of
[`../rar/rar29-ppmd.md`](../rar/rar29-ppmd.md), called "R" below; "R §n" is its section n. **Of
R, sections 5 to 9 apply unchanged** and sections 3, 4, 10 and 11 do not apply at all. This is not
ZIP's method 98 and not FreeArc's `ppmd`, which are variant I.

### 5.1 Properties

| Bytes | Meaning | Valid |
|---|---|---|
| 0 | maximum order M | 2 to 64 |
| 1 to 4 | model memory A in **bytes**, little-endian | 2,048 to 4,294,967,259 (`0xffffffdb`) |

- Values outside these ranges are unsupported (TESTED: orders 1 and 65, 2,047 bytes, one byte above the
  maximum). Fewer than 5 bytes are unsupported; more than 5 are accepted by `7zz` and the rest is
  ignored (TESTED), so do the same (DECISION).
- A needs no rounding and must not be rounded: it can be any number, odd ones included
  (VERIFIED with 2,049, 4,095, 5,000, 65,537, 777,777, 1,000,001 and others; `7zz` agrees
  on every one). A wrong value decodes correctly up to the first restart and then fails.
- `7zz` itself only writes orders 2 to 32 and multiples of 4 from 65,536 bytes. For the size
  "4 GiB" it writes 4,294,966,272. It also lowers the memory for small inputs; the properties
  hold the lowered value, so the decoder need not know.

### 5.2 The range decoder

State: range and code, both 32 bits. There is no "low" as in R §4.

**Start.** Read 5 bytes. The first must be 0; the other four, most significant byte first, are
the code. `ffffffff` is corrupt. Range = `0xFFFFFFFF`. The model start of R §7 reads nothing.

**Full and masked steps** (R §8.3 and §8.4), with their total ("scale") T:

1. range becomes floor(range / T); then v = floor(code / range). If v ≥ T, corrupt.
2. The model chooses the interval from lo up to, not including, hi, as described in R.
3. code decreases by lo × range; range is multiplied by (hi − lo).
4. Normalise.

**Binary step** (R §8.2), with probability p of 16,384: bound = floor(range / 16,384) × p.

- code < bound: the outcome is "yes"; range becomes bound.
- otherwise "no", the escape: **code and range both decrease by bound.**

Then normalise.

**Normalise.** As long as range is below 2^24: multiply range by 256, and code = code × 256 + the
next input byte (modulo 2^32). One round is enough after a "yes" of the binary step; otherwise two can be
needed.

### 5.3 Differences from the RAR range decoder

| | RAR (R §4) | 7z |
|---|---|---|
| Bytes read at the start | 4 | 5, the first being 0 |
| Interval base "low" | kept, compared with code | does not exist: code is relative to the base |
| Carries | avoided by cutting the range short (R §4.3 step 2) | dealt with by the encoder; the decoder does nothing |
| Range after normalising | at least 2^15 | at least 2^24 |
| "No" of the binary step | range = floor(range / 16,384) × (16,384 − p) | range = range − floor(range / 16,384) × p, **which keeps the remainder of the division** |
| When to normalise | position in the input matters for what follows | position does not matter; before the next division is early enough |

The fifth row is the trap: with RAR's rule, decoding is right until the first
escape from a binary context and goes wrong soon after. (Vector P1 then gives `abracc...`: the
symbol of the escape is still right, the next one is not.)

### 5.4 The model, compared item by item

Each row was compared with the SDK's source. Then this repository's variant H
model, written from R alone, was given the range decoder of 5.2 and nothing else was changed: it decoded
everything in section 13 exactly.

| Item | R | In 7z |
|---|---|---|
| States, contexts, totals, suffix links; order of the states | §5 | same |
| Units of 12 bytes, 38 size classes, free lists, slow path, split, grow, shrink, release | §6.2 to §6.6 | same |
| Merge pass and its countdown | §6.7 | same |
| Division of the arena | §6.1 | same formula with **A as in the properties**. Units area X = 12 × 7 × floor(floor(A / 8) / 12), text area the A − X bytes before it. US = A − X need not be a multiple of 12 or 4 |
| Model start: root context, order deficit D = M, run counter R0 = −(min(M, 12)) − 1, S = 0, L = 0 | §7 | same; happens once, at the start of the stream |
| Escape seeds, binary table, escape estimators (called SEE elsewhere) | §7.1 to §7.3 | same constants, widths and rows |
| Column of the binary table, confident flag S, run counter | §8.2, §8.3 | same |
| Estimator column, 16-bit sums, no estimator at 256 states | §8.4 | same |
| Rescale: ceiling 124, order of the states, removing states, back to binary | §8.5 | same |
| Updating, the successor chain, the frequencies of added symbols | §9.1 to §9.6 | same |
| Restart when memory or text space runs out | §9.7 | same: whole model started anew, range decoder untouched, L = 0 |
| Escape from the root context | §8.1: corrupt | an **end mark**, see 5.6 |

For A = 2,048, X = 1,764 and the text area has 284 bytes. After the root's 129 units only
18 units are left, so the model restarts every few dozen symbols.

**Large memory.** Offsets into the arena need all 32 bits: with A above 2 GiB, the
root context alone lies above 2^31. An implementation that marks context
references with bit 31 of the offset is wrong there. Text references are below
2^29 + 128 at any A, and context references at or above US; comparing with US distinguishes them without
a mark, as US only moves down to where no text reference points.

### 5.5 Start and end

- The packed data is the range-coded stream and nothing else: no header, no order or memory byte, no
  escape value. **There is no layer like R §10**: each decoded symbol is one output byte, all 256
  values are ordinary, there are no matches.
- One stream covers the whole coder output. An empty output is the 5 bytes `00 00 00 00 00`.
- Decoding ends when the declared number of bytes is out. In a stream from 7-Zip, after the
  normalisation that follows the last symbol, every input byte has been read and **code = 0**. `7zz`
  requires both (TESTED). Code can also become 0 some symbols earlier, so that alone does not show the
  end.

### 5.6 The end mark

An escape from the root context ends the stream; code must be 0 after normalising. The format
allows for it, but 7-Zip never writes it. If it comes before the declared size is
reached, the data is corrupt (TESTED). If a stream has one **after** the last byte, `7zz` calls it a data error
(TESTED: at the declared size code is not 0 and input is left). Under section 3 the decoder has all
bytes by then and does not look further.

### 5.7 Example: a binary escape

Vector P1 of section 11.2, fifth symbol. After `abra` the current context is that of the string "a", with the single state
`b` of frequency 2. Range = `047dbc4e`, code = `030c9dae`.

- Binary step: row 1, column 62 (S = 0; root with 256 states: 6; L = `a`: 8; `b`: 16;
  run counter negative: 32), so p = 7,664 as in R §12.1. floor(range / 16,384) = `11f6`; bound =
  `11f6` × 7,664 = `0219b4a0`. Code is not below it: escape.
- code = `00f2e90e`, range = `026407ae`. (With RAR's rule range would be `0263cb60`.) No byte is
  read, as range is at least 2^24.
- Masked step in the root: 256 states, so the escape estimate is 1; the unmasked frequencies sum to
  267, T = 268. range = floor(`026407ae` / 268) = `000248a0`, v = 106. The symbol is `c`, which has
  the interval 106 to 107.
- code = `00f2e90e` − 106 × `000248a0` = `0000d6ce`; range stays `000248a0`. Below 2^24: one byte,
  `10`, is read. Range = `0248a000`, code = `00d6ce10`.

## 6. Deflate64

Deflate (RFC 1951) with a larger window and one symbol changed. Block types, stored
blocks (length at most 65,535, with its complement), bit order, the order of the code length
codes, code construction and the fixed literal/length code are as in Deflate.

### 6.1 All differences

| | Deflate | Deflate64 |
|---|---|---|
| Window | 32,768 bytes | **65,536 bytes** |
| Length symbol 285 | length 258, no extra bits | **length 3 + a 16-bit number**: 3 to 65,538 |
| Distance symbols 30 and 31 | invalid | valid, see below |
| Number of distance codes in a dynamic block (5-bit field + 1) | at most 30 | **at most 32**: every value of the field is valid |
| Longest match | 258 | 65,538 |

| Distance symbol | Extra bits | Distances |
|--:|--:|---|
| 30 | 14 | 32,769 to 49,152 |
| 31 | 14 | 49,153 to 65,536 |

- The 16 extra bits of symbol 285 are read like all extra bits: least significant bit
  first, directly after the length code, before the distance code.
- Symbols 257 to 284 keep their lengths. Length 258 is written with symbol 284 and extra value
  31, or with symbol 285 and extra value 255; both are valid (TESTED, `7zz` and `unzip`).
- The fixed distance code has 32 codes of 5 bits, as in Deflate; the last two now have a meaning.
- A distance may not go back before the start of the output (TESTED). A match may overlap
  itself, whatever its length.
- Length symbols 286 and 287 remain invalid. `7zz` accepts 286 in a fixed block and copies 3
  bytes, `unzip` rejects it; reject it (DECISION).
- One match needs up to 15 + 16 + 15 + 14 = **60 bits**, against 48 in Deflate. A 64-bit buffer that is
  filled by whole bytes and only guarantees 56 bits must be filled again within a match.

### 6.2 End

The stream ends with the final block's end-of-block symbol. `7zz` also requires the final block and
that nothing but the unused bits of the last byte follows (TESTED). Those bits may have any value
(TESTED).

7-Zip's own encoder never uses symbol 285: its longest match is 257 bytes. **Archives made with `7zz`
do not test it**, so use vector D1. Streams from other programs, such as the Windows shell's ZIP files, use
it. The same decoder serves ZIP method 9.

## 7. Delta

One property byte P: the **distance** is d = P + 1, 1 to 256. Without a property byte, or with
more than one, the method is unsupported (TESTED), unlike in some other uses of the filter.

Each output byte is the input byte plus the **output** byte d positions earlier, modulo 256. For the first d
bytes the earlier byte counts as 0. The filter covers all bytes: there is no tail that is left
alone, and an input shorter than d comes out unchanged. State between pieces is the last d output
bytes. Input and output have the same size.

It equals the delta filter of `.xz`.

## 8. Swap2 and Swap4

No properties. The bytes of each group of 2 (Swap2) or 4 (Swap4) are put in reverse order. Groups are
counted from the start of the coder's data, not of a file.

**Tail**: at the end of the data, bytes that do not fill a group (1 for Swap2; 1 to 3 for Swap4) are copied unchanged.
An incomplete group at the end of a piece in the middle must wait for the rest.

## 9. BZip2

The coder's data is an ordinary `.bz2` file: `BZh`, level digit, blocks, end-of-stream mark with the
combined checksum.

- **7-Zip writes one stream, also with many threads.** Blocks are compressed in parallel, but are joined
  bit by bit, without alignment, under one header and one combined checksum. (VERIFIED: 13.6 MB with 1, 8 and 16
  threads gave identical data, one header, 12 blocks; at level digit 1 with 8 threads, 107 blocks, still one
  stream.)
- An empty output is a stream without blocks (14 bytes).
- `7zz` rejects a second stream, whether or not the declared size includes its output, and
  any byte after the first stream (TESTED).
- DECISION: a decoder that joins consecutive streams, as `.bz2` readers do, may be used
  unchanged; the declared size and the CRC-32 decide.

## 10. LZMA and LZMA2

**LZMA** (`03 01 01`). The data is the bare range-coded stream with its first byte 0. There is no
`.lzma` header, as properties and size are in the archive.

- Properties: byte 0 is (pb × 5 + lp) × 9 + lc, at most 224; bytes 1 to 4 are the dictionary size, little-endian.
  Fewer than 5 bytes or a larger first byte are unsupported; bytes beyond the fifth are
  ignored by `7zz` (TESTED). lc up to 8 with lp up to 4 is valid here, unlike in LZMA2. A dictionary size below 4,096
  counts as 4,096.
- **End marker**: normally absent, because the size is known. `7zz` writes one with `-m0=LZMA:eos`, and nothing in the
  properties says so. So a decoder must accept both: at the declared size, either the input is
  used up and the range decoder's code is 0, or a marker follows, then the end (TESTED: both forms are
  accepted). A marker before the declared size is corrupt (TESTED).
- An empty output is 5 zero bytes, or a marker alone.

**LZMA2** (`21`). One property byte P, the dictionary size:

| P | Dictionary size |
|---|---|
| 0 to 39 | (2 + (P modulo 2)) × 2^(floor(P / 2) + 11): 4 KiB, 6 KiB, 8 KiB, 12 KiB, ..., 3 GiB |
| 40 | 4 GiB − 1 |
| 41 and more | unsupported (TESTED, also with the upper two bits set) |

- The byte has the meaning it has in `.xz`. The chunks are those of `.xz`, too, ending with a zero control
  byte. Multithreaded output consists of runs that start with a dictionary reset, within one
  sequence of chunks and with one zero byte at the end; nothing special is needed.
- `7zz` accepts data that lacks only the final zero byte (TESTED). DECISION: accept that too, as all bytes
  are there.

## 11. Test vectors

Coder data only, without the archive around it. "CRC-32" is the usual one, of the output.

### 11.1 BCJ2

**B1**, made by `7zz -m0=BCJ2`: 30 bytes, CRC-32 `ec7909fb`.

| Stream | Bytes |
|---|---|
| main | `90 e8 0f 84 e9 55 e8 0f e8 90 90 90 90 e9` |
| call | `00 00 00 1a 00 00 00 01` |
| jump | `00 00 00 06 00 00 00 1b` |
| range | `00 ef ff fc 00` |
| output | `90 e8 14 00 00 00 0f 84 fa ff ff ff e9 0a 00 00 00 55 e8 ea ff ff ff 0f e8 90 90 90 90 e9` |

"Offset" is that of the marker in the output; probability, range and code are the values after the decision.

| Offset | Marker | Index | Result | Probability | Range | Code |
|--:|---|--:|--:|--:|---|---|
| 1 | `e8` | 146 | 1 | 992 | `800003ff` | `70000000` |
| 7 | `84` | 0 | 1 | 992 | `400003ff` | `30000000` |
| 12 | `e9` | 1 | 1 | 992 | `200003ff` | `10000000` |
| 18 | `e8` | 87 | 1 | 992 | `100003ff` | `00000000` |
| 24 | `e8` | 17 | 0 | 1056 | `08000000` | `00000000` |
| 29 | `e9` | 1 | 0 | 1025 | `03e00000` | `00000000` |

First operand: target `0000001a` = 26; the operand ends at position 6; 26 − 6 = 20 = `14 00 00 00`.
The second is 6 − 12 = −6.

**B2**, constructed, accepted by `7zz`: 28 bytes, CRC-32 `027489ce`. An operand that
ends in `0f` followed by `82`, repeated markers, and a marker as the last byte.

| Stream | Bytes |
|---|---|
| main | `e8 82 e8 0f 0f 8f 00 00 00 e9 e9 e8` |
| call | `0f 03 02 06 ff ff ff ff` |
| jump | `e8 00 00 1a 80 00 00 1a` |
| range | `00 e3 fe fc 00` |
| output | `e8 01 02 03 0f 82 10 00 00 e8 e8 f0 ff ff ff 0f 0f 8f 00 00 00 e9 e9 ff ff ff 7f e8` |

| Offset | Marker | Index | Result | Probability | Range | Code |
|--:|---|--:|--:|--:|---|---|
| 0 | `e8` | 2 | 1 | 992 | `800003ff` | `63ff0000` |
| 5 | `82` | 0 | 1 | 992 | `400003ff` | `23ff0000` |
| 10 | `e8` | 234 | 1 | 992 | `200003ff` | `03ff0000` |
| 17 | `8f` | 0 | 0 | 1025 | `0f800000` | `03ff0000` |
| 21 | `e9` | 1 | 0 | 1056 | `07c00000` | `03ff0000` |
| 22 | `e9` | 1 | 1 | 1023 | `03c10000` | `00000000` |
| 27 | `e8` | 129 | 0 | 1056 | `01e08000` | `00000000` |

(The `e8` at offset 9 belongs to the operand of the jump at offset 5.)

**B3**, one byte `e9`, by `7zz`: main `e9`, call and jump empty, range `00 00 00 00 00`.

### 11.2 PPMD

**P1**, by `7zz -m0=PPMd:o=4:mem=20`: properties `04 00 00 10 00`, packed
`00 61 03 7c 3b 10 5f ee 10 33 f6 d0 cf 00 00`, output the 23 bytes `abracadabra abracadabra`.

State before each symbol (after normalising); "read" is the number of input bytes used:

| Symbol | Range | Code | Read |
|---|---|---|--:|
| 1 `a` | `ffffffff` | `61037c3b` | 5 |
| 2 `b` | `ff00ff00` | `641b9c10` | 6 |
| 3 `r` | `fa1e6600` | `737f6c5f` | 7 |
| 4 `a` | `f19fc700` | `594789ee` | 8 |
| 5 `c` | `047dbc4e` | `030c9dae` | 8 |
| 6 `a` | `0248a000` | `00d6ce10` | 9 |
| 7 `d` | `12feb500` | `0e4d7d33` | 10 |
| 8 `a` | `0779fb00` | `027f19f6` | 11 |
| 9 `b` | `574de500` | `07d308d0` | 12 |
| 10 `r` | `1366a4a8` | `07d308d0` | 12 |
| 11 `a` | `0a2d1bd4` | `07d308d0` | 12 |
| 12 space | `08ef2a74` | `07d308d0` | 12 |
| 13 `a` | `012cfa00` | `0062f6cf` | 13 |
| 14 `b` | `11581f00` | `00000000` | 14 |
| 17 `c` | `030db549` | `00000000` | 14 |
| 18 `a` | `c36d5200` | `00000000` | 15 |
| end | `459e4ec1` | `00000000` | 15 |

**P2**, order 64, memory 2,050 (properties `40 02 08 00 00`), made with the SDK's encoder. It covers a
size that is no multiple of 4, one restart, a merge pass and units taken from the text area. Packed, 46 bytes:

`00 61 05 63 41 1f 8d db d4 b8 3e 29 dd 72 b6 59 16 75 01 e1 a9 7e 41 12 9e 83 ad 5e 21 b7 f7 fe 0c 75 4d ec 9a 9f 53 f3 27 63 90 78 4a 00`

Output, 60 bytes, CRC-32 `cca5c868`:
`adcabbafcdfcfeafcfcefcfdaeafefacddcaccfdaceaabfbbdbedcabdada`. At the end the model has been
started twice, the merge countdown is 248 and US has moved down by 96 bytes since the last start.

**P3**: an empty output with an end mark (5.6): `00 ff 00 ff 00 00`.

### 11.3 Deflate64

**D1**, constructed, accepted by `7zz` and `unzip`; one fixed block, 22 bytes:

`4b 4c 1a fd ff 87 c9 a0 ff ff 8f 02 00 bc ff 7f 54 00 e0 01 00 00`

| Item | Meaning |
|---|---|
| literals | `a`, `b` |
| 285, extra 65,535; distance symbol 1 | 65,538 bytes from distance 2 |
| literal | `c` |
| 258; distance symbol 31, extra 16,383 | 4 bytes from distance 65,536 |
| 285, extra 0; distance symbol 30, extra 16,383 | 3 bytes from distance 49,152 |
| 285, extra 2; distance symbol 30, extra 0 | 5 bytes from distance 32,769 |
| 256 | end |

Output 65,553 bytes, CRC-32 `dc85af63`; the last 13 are `cbabababbabab`.

**D2**, one fixed block each, `a` followed by one match of distance 1:

| Stream | Length symbol, extra | Output |
|---|---|---|
| `4b 1c 05 00 00 00` | 285, 0 | 4 × `a` |
| `4b 1c fd 07 00 00` | 285, 255 | 259 × `a` |
| `4b 1c f9 00 00` | 284, 31 | 259 × `a` |
| `4b 1c fd ff 07 00` | 285, 65,535 | 65,539 × `a` |

### 11.4 Delta and byte swaps

All decode to the 9 bytes `abcabcabc` and were made by `7zz`.

| Coder | Properties | Data |
|---|---|---|
| Delta | `00` | `61 01 01 fe 01 01 fe 01 01` |
| Delta | `03` | `61 62 63 61 01 01 fe 01 01` |
| Delta | `ff` | `61 62 63 61 62 63 61 62 63` |
| Swap2 | | `62 61 61 63 63 62 62 61 63` |
| Swap4 | | `61 63 62 61 62 61 63 62 63` |

## 12. Safety

- BCJ2 needs its four inputs at the same time. Three of them are usually outputs of other decoders whose
  declared sizes come from the archive: bound their sum by the output size (4.1) before any is allocated.
- PPMD declares up to 4 GiB of model memory in 5 bytes. Back the arena with memory only where
  it is written, or refuse sizes above a limit before allocating; never allocate the declared
  size up front for small data. R §14 applies to the model, except what concerns the
  RAR layer. In particular a total T of 0, or a sum of frequencies not below T at an escape, is
  corrupt input.
- With the smallest memory a restart comes every few dozen symbols, and each one sets up the root, 8,192 binary
  probabilities and 400 estimators. One packed byte can stand for several thousand output bytes in long runs, so limit the output size.
- A Deflate64 match can produce 65,538 bytes from about 3 bytes of input. Check the output limit per
  match, not per block.
- IDs, property lengths and declared sizes are untrusted; section 2 lists what to refuse.

## 13. Evidence

Throwaway decoders for BCJ2 and Deflate64 followed the rules above; for PPMD see 5.4. Unless noted, the results were
compared with the original file, or by the archive's CRC-32.

| Coder | Material | Result |
|---|---|---|
| BCJ2 | 8 files packed by `7zz` 26.01 with BCJ2 alone: x86-64 programs of 48 KB and 640 KB; 1.5 MB of mixed data; 4 files of 58 to 300,001 bytes dense in `e8`, `e9`, `0f` and `8x`; one byte. One solid folder of 3 files with LZMA behind BCJ2 | exact; all inputs used up, code 0 |
| BCJ2 | `lzma2601.7z`, `lzma1604.7z`, `7z1604-extra.7z`, `7z920_extra.7z` from 7-zip.org: solid folders of 1.5 to 3.3 MB, encoders from 2010 to 2026 | equals what `7zz` extracts; all inputs used up, code 0 |
| PPMD | 15 archives by `7zz`: orders 2 to 32, memory 64 KB to 64 MB, files of 48 KB to 8.1 MB (text, programs, random bytes, zeros); up to 1,743 restarts | exact; all input used, code 0 |
| PPMD | 38 streams by the SDK's encoder in hand-made archives that `7zz` accepted: orders 2 to 64, memory 2,048 to 100,000,001 bytes, odd sizes; up to 75,001 restarts, merge passes, text space turned into units | exact; all input used, code 0 |
| PPMD | about 2,500 random inputs of 60 to 150 bytes with 2,048 to 2,111 bytes of memory, SDK's encoder | exact |
| Deflate64 | 10 archives by `7zz`, up to 1.2 MB, stored, fixed and dynamic blocks, distances to 65,536 (more than 35,000 matches with symbols 30 and 31), 32 distance codes | exact |
| Deflate64 | constructed streams for symbol 285 and the ends of symbols 30 and 31 | exact; accepted by `7zz` and `unzip` |
| BZip2 | 4 archives of a 13.6 MB file | one stream each, decoded by libbzip2 |
| Delta, Swap2, Swap4 | the forward direction checked by hand on small files | |

## 14. Open points

- No real archive with Deflate64 symbol 285, with Swap2 or Swap4, or with a PPMD end mark was at hand.
- PPMD memory above 2 GiB: three archives by `7zz` of one 236 MB file, mostly zeros, with orders 6, 12 and
  24 and 3 GiB, 2,100 MiB and 4,294,966,272 bytes, are decoded exactly. No model that ran out of so much
  memory was tried.
- A PPMD total T can in principle pass 32,768 in a context whose escapes were scaled many times. RAR's coder would
  fail there; 7z's cannot, as range is at least 2^24. It was not provoked.
- Archives from encoders before 9.20 were not examined.

## 15. Packing

What an encoder has to add to the sections above, which describe the reader's side. Everything here
is a consequence of them or was settled with the programs named, as black boxes.

### 15.1 The range encoder of BCJ2 and PPMD

It undoes both decoders (4.2 and 5.2). State: **low**, 0 at the start and below 2^33 between steps;
**range**, `ffffffff` at the start; one **held** byte, 0 at the start; and a count of bytes `ff`
after it.

- **Step.** The outcome owns a part of the range that begins at s and is w wide: low increases by s,
  range becomes w. For BCJ2 and the binary step of PPMD that is s = 0, w = bound for the first
  outcome and s = bound, w = range − bound for the second. For the other steps of PPMD, range is first divided by T,
  and then s = lo × range and w = (hi − lo) × range.
- **Normalise.** As long as range is below 2^24: multiply range by 256 and move a byte out of low.
- **Moving a byte.** Bit 32 of low is a carry, bits 24 to 31 are the byte. Without a carry and with the byte `ff`, only the count
  grows, because a later carry would turn it into 0. Otherwise put out the held byte plus the carry, then
  as many bytes `ff` plus the carry as were counted (`ff` or `00`), and hold the new byte. Then low = its bits 0 to 23
  × 256.
- **End.** Move five bytes. The decoder then ends with code = 0 and all input read, as 4.5 and 5.5
  demand, and the first byte of all is the 0 that was held at the start.

### 15.2 PPMD

Nothing is left to the encoder: symbols, properties and size determine every byte. The writer here
gives the same bytes as `7zz` 26.01 (TESTED: orders 2, 6, 16 and 32, memory of 64 KiB to 16 MiB, text, program-like
data, random bytes and zeros, up to 3.9 MB).

`7zz` lowers the memory for small files: 200,000 bytes with `mem=24` give 4 MiB in the
properties (TESTED). A larger value is valid as well.

### 15.3 BCJ2

Which operands are taken out is free: the decoder follows any choice, and `7zz` accepts any (TESTED
with none, those within the data, and all that end in `00` or `ff`).
DECISION: take an operand out if its last byte is `00` or `ff` and its target, the sum of
operand and position after it, lies within the folder's data. For vector B1 this gives exactly the bytes of `7zz`.
A marker with fewer than 4 bytes after it has decision 0.

### 15.4 Deflate64

- Matches longer than 258 bytes need symbol 285. `7zz` accepts it with any extra value (TESTED: runs up to 2.5 MB).
- A code of a single word is legal for distances only, and not every decoder takes it. DECISION: every
  code of a dynamic block gets at least two words.

### 15.5 LZMA, BZip2 and Zstandard

- lc + lp above 4 is accepted by `7zz` in LZMA (TESTED: lc 8 with lp 0 and 4) but not by libarchive.
- An encoder may stay below the dictionary size in the properties; they need not be changed.
- The level digit of BZip2 and the checksum of a Zstandard frame are not in the properties. To keep them, read them from
  the old data: byte 3 and bit 2 of byte 4.

### 15.6 Libarchive

`bsdtar` reads only some of the methods: no Deflate64, Delta, byte swap, filter without a packer, or chain
of two packers, and it ignores the start offset of ARM64 and RISC-V. Two faults also show with archives made by `7zz`: libarchive 3.7.4
reports some PPMD folders as truncated within the last 64 KiB (3.8.11 reads them), and 3.8.11 damages
some x86-filtered files whose size is a little above 65,536. Its verdict on these is no evidence against an archive.
