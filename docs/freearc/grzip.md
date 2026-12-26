# FreeArc `grzip`: GRZipII

Prose specification of the decoder. Sources, evidence labels, method string syntax and common
requirements: [`entropy.md`](entropy.md). Everything without a label is SOURCE and
VERIFIED.

Contents: 1 method string; 2 blocks; 3 order of decoding; 4 the entropy stage; 5 list
transforms MTF and WFC; 6 BWT; 7 ST4; 8 the LZP stage; 9 record filters; 10 worked examples;
11 safety; 12 open points.

## 1. Method string

`grzip[:BLOCK][:options]`, canonical for example `grzip:8mb:m1:l32:h15`, `grzip:8mb:m4:l`.
**Nothing in it is needed to decode**; each block describes itself.

| Parameter | Meaning (encoder) | Default |
|---|---|---|
| `bSIZE`, or a bare value that is not an integer | block size, at most 8 MiB − 512 (larger is lowered to that) | 8 MiB |
| `mN` | 1 BWT + WFC, 2 BWT + MTF, 3 ST4 + WFC, 4 ST4 + MTF | 1 |
| `lN`, or a bare integer | LZP minimum match | 32 |
| `l` alone | no LZP stage | |
| `hN` | log2 of the LZP hash size | 15 |
| `s` | the "strong" BWT sort | fast sort |
| `a` | adaptive block sizes | off |
| `d` | try the record filters (section 9) | off |
| `p` | no adaptive blocks, no LZP, record filters on | |
| `tN`, `iN` | threads | |

## 2. Blocks

The stream is a sequence of blocks up to the end of the data; there is no stream header and no end
marker. Empty data is an empty stream. Each block is independent, and the output is the
concatenation.

**Block header**, 28 bytes, seven signed 32-bit little-endian integers:

| Offset | Field |
|--:|---|
| 0 | size: number of bytes the block decodes to |
| 4 | mode |
| 8 | LZP size: number of bytes after the LZP stage of the encoder; other uses for modes −1 and −2 |
| 12 | index for the inverse BWT or ST4 |
| 16 | packed size: number of bytes that follow this header |
| 20 | reserved, 0 |
| 24 | reserved, 0 |

The last two were checksums in the stand-alone GRZip. **In FreeArc they are always 0 and
the original decoder fails if they are not**, so the codec has no checksum; the archive's own
one applies.

**Mode**:

- **−1, stored.** If the field at 8 is 0, the packed bytes are the output (packed size = size).
  Otherwise they are LZP-coded only (section 8), and that field holds the LZP
  parameters laid out as in bits 8 and up below; the other bits are 0.
- **−2, record filter** (section 9). The field at 8 is the record mode, 1 to 4.
- **Positive**, a set of fields:

  | Bits | Meaning |
  |---|---|
  | 0 | the encoder had record filters off; ignored by the decoder |
  | 1 | 0 BWT, 1 ST4 |
  | 2 | 0 WFC, 1 MTF |
  | 3 | the encoder used the fast sort; ignored |
  | 4..7 | 0 |
  | 8..15 | log2 of the LZP hash size, 0 = none |
  | 16..30 | LZP minimum match |

  The LZP stage is used if mode >> 8 is not 0. Examples: `0b` ST4 + WFC without LZP; `09` BWT
  + WFC without LZP; `140c0f` ST4 + MTF, hash 12 bits, minimum 20.

Other negative modes, and bits 4..7 set, are corrupt (DECISION).

Encoder habits, for information: blocks under 1,024 bytes use ST4 whatever the method says; under 32 bytes
they are stored; the LZP stage is dropped if it does not help.

## 3. Order of decoding

For a positive mode:

1. The **entropy stage** (4) with the **list transform** (5) turns the packed bytes into the
   sorted text. Its length n is the LZP size **rounded up to a multiple of 8**.
2. The **inverse BWT** (6) or **ST4** (7) over all n bytes.
3. Cut to the LZP size (what is cut off is zero bytes).
4. The **LZP stage** (8), if used, which must give exactly `size` bytes. Without it, the LZP size must equal
   `size`.

## 4. The entropy stage

An adaptive range coder delivers a sequence of (rank, run length) pairs.

### 4.1 Range decoder

- Start: one byte is skipped (its value is without meaning; real streams have various values);
  code = the next four bytes, most significant first; range = `FFFFFFFF`.
- Query with a total t: range = floor(range / t), v = floor(code / range); v ≥ t is corrupt (DECISION).
- Narrow to lo with width w: code = code − lo × range; range = range × w; while range < 2^24:
  range = range × 256, code = code × 256 + next byte.

**Bit** with probability p of 2,048: query with total 2,048. If v < p the bit is **0**, interval 0..p.
Otherwise it is 1, interval p..2,048.

**Adapting a probability** p with shift s: after a 0, p increases by (2,048 − p) >> s; after a 1, p
decreases by p >> s. All probabilities start at 1,024. A bit read with the mean of two
probabilities uses floor((p1 + p2) / 2), and then both adapt, each with its own shift and
from its own old value.

### 4.2 State

| Name | Start | Meaning |
|---|---|---|
| ch | 0 | byte of the last pair |
| H | 0 | history of the last four classes, two bits each, newest lowest |
| J | 0 | history of the last four runs, one bit each, newest lowest: 1 if the run's class k was ≥ 2 |
| g' | 0 | rank group of the last large rank |

### 4.3 The rank

**Class.** Three sets of four weights: one common set, starting 1, 1, 1, 1; one set for each ch (256), starting 0;
one for each value 4 × H + (J AND 3) (1,024), starting 0. The frequency of class i is the
sum of its weight in the common set, in the set of ch and in the set of the third index. Decode a class r in 0..3
with these frequencies in the order 0, 1, 2, 3. Then the weight of r increases by 2 in each of the three
sets, and each set is halved if its own sum is now too large:

| Set | Limit | Each weight x becomes |
|---|--:|---|
| common | sum > 58 | (x + 1) >> 1 |
| by ch | sum > 62 | x >> 1 |
| by history | sum > 204 | x >> 1 |

**r = 0, 1, 2**: the rank is r.

**r = 3**: a group g and a position:

1. g is unary: for i = 0, 1, ..., 5 read a bit with the mean of the probability G1(i) (shift 4) and
   G2(g', i) (shift 6). A 0 ends it with g = i; six 1 bits give g = 6. Then g' = g.
2. The position has g + 1 bits, most significant first, each with a probability from a binary tree that belongs to g (shift 7):
   the node is 1 for the first bit, then 2 × node + bit.
3. rank = base(g) + position, with base 3, 5, 9, 17, 33, 65, 129 for g = 0..6.
4. **g = 6 with position 127 is the end of the block**: stop. No run follows.

H is then H × 4 + r, modulo 256; for r = 3 that is 3 whatever the rank.

### 4.4 The byte

The list position is **(rank + 1) modulo 256**. So rank 0 is the second entry of the list, and rank 255
the first (never needed, since equal bytes are in one run). The list transform (5) gives ch for this position and
updates the list.

### 4.5 The run length

With the class r of 4.3 and the *new* ch:

1. k is unary: for i = 0, 1, 2, ... read a bit with the mean of R1(r, J, i) (shift 6) and R2(ch, i)
   (shift 3); a 0 ends it with k = i. **k above 22 is corrupt** (DECISION).
2. J becomes (2 × J + 1 if k ≥ 2, else 2 × J) modulo 16.
3. Then k bits, most significant first, bit number i (from 0) with the probability R3(k, i) (shift 6).
   The run length is 2^k + the number of those k bits.

The byte ch is output that many times.

Dimensions: G1 6; G2 7 × 6; trees 7 × 128; R1 4 × 16 × 23; R2 256 × 23; R3 23 × 23.

## 5. List transforms

Both keep a list of all 256 bytes, at first 0, 1, ..., 255 from the front.

**MTF.** The byte at the given position is the result and moves to the front.

**WFC** ("weighted frequency count"). Each byte also has a signed weight, at first 0, and the list of all bytes delivered so
far (one per run) is remembered. For a given position:

1. Take the byte c at that position, move it to the front, and increase its weight by 131,072.
2. Then for each of 12 ages, in this order: if at least that many bytes were delivered before c, let x be the byte
   delivered that long ago (age 1: the one immediately before c). The weight of x decreases by the
   amount in the table. Then, **unless x = c**, x moves towards the back, past every following
   entry whose weight is **strictly greater** than its new weight, stopping at the first that is not.

| Age | 1 | 2 | 4 | 8 | 16 | 32 | 64 | 128 | 256 | 512 | 1024 | 2048 |
|---|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|
| Decrease | 114688 | 7272 | 4240 | 2364 | 1263 | 649 | 320 | 153 | 70 | 31 | 14 | 8 |

The decreases add up to 131,072, so weights never become negative and a byte not seen for
2,048 runs is back at 0. The ages are exact positions, not limits.

## 6. Inverse BWT

n bytes L from the entropy stage, and the index field. Two variants, told apart by **bit 30** (`40000000`) of the
index; the rest is the index p.

- **Without the bit ("fast")**: L lists, for all n rotations of the text in ascending order (bytes
  unsigned), the byte before the rotation's first (cyclically). p is the row of the unrotated text.
- **With the bit ("strong")**: the text has an end sign lower than every byte. There are n + 1 rows, the
  sorted suffixes including the empty one, which is row 0. L leaves out the row that
  holds the whole text, because no byte precedes it; p is that row's number (1..n, 0 only for
  n = 0). Reinsert it as an empty row p before counting.

An encoder asked for the fast sort falls back to the strong one on repetitive data, so mode bit 3 says nothing.

**Inversion** (both): for each row r with byte c, next(r) = (number of bytes in L smaller than c) +
(number of rows before r with byte c), plus 1 in the strong variant. Start at row p (fast) or row 0
(strong). n times: take the row's byte as the output byte, filling the output **from the end to the front**, and go to
next(r). In the strong variant the walk must reach row p exactly after the last byte; before
that it is corrupt.

## 7. Inverse ST4

ST4 sorts by a limited context, **the four preceding bytes**. Definition: for text t of n bytes, position i has
the key (t[i−1], t[i−2], t[i−3], t[i−4]), indices cyclic modulo n, nearest byte first. Positions
are sorted by key; equal keys stay in ascending order of i. L lists t[i] in that
order. The index field is the row of position n − 1.

**Inversion**, in terms of L alone (DERIVED; equal to the original's cheaper method on all vectors and on
random data):

1. Sort the bytes of L: this gives the first key byte K(r) of each row r.
2. For a row r that is the j-th row with key byte c, let back(r) be the j-th row whose byte in L is c. The full key of
   r is K(r), K(back(r)), K(back(back(r))), K(back(back(back(r)))). These are exact although back(r) need not be
   the row of the previous position itself.
3. Consecutive rows with equal keys form a *group*.
4. The inverse of back, forth(r), leads from a row to a row **in the group** of the next position. Within a group the
   rows are used in ascending order, each once.
5. Start with r = index. n times: take the group of forth(r); r becomes the first unused row of this group, which
   is now used; output L[r]. The output is filled **from front to back**.

A group with no unused row left is corrupt. For efficiency the groups can be found in one pass from the counts of
pairs (byte in L, key byte).

## 8. The LZP stage

Parameters: hash bits h, minimum match m (section 2). Input is the block after sections 6 and 7 (or the payload for mode −1); all
of it is used.

- The first 4 bytes are copied.
- A table of 2^h positions starts empty. Before each further item: let c be the last four output bytes as a number, the
  **newest being the least significant**; the slot is ((c >> 15) XOR c XOR (c >> 3)) modulo 2^h. Remember its old content q, and
  store the present output position in it.
- Read a byte b. If the slot was empty, or b ≠ `F2`: b is a literal (also a literal `F2` when the slot was empty).
- Otherwise read further bytes: sum up (byte XOR `0C`), and continue as long as the byte just read is `F3` (which adds 255). If the sum
  is 0, the item is a literal `F2`. Otherwise it is a match: copy sum + m − 1 bytes from position q, one at a time in ascending order
  (the source may overlap the output).

No table entries are made inside a match.

## 9. Record filters (mode −2)

The packed bytes are 2 (record modes 1 and 3) or 4 (modes 2 and 4) complete blocks with headers of their own, one
after the other, filling the packed size exactly. Decode them and concatenate their outputs, which must add
up to S = `size`; then undo the filter. The encoder cuts the concatenation at multiples of S >> 1 (or S >> 2), the
last block taking the rest. In record mode 2 these cuts need not fall between planes, so rely on the concatenation
only. Nested blocks never have mode −2.

| Record mode | Contents of the concatenation |
|--:|---|
| 1 | the bytes at even positions, then those at odd positions |
| 2 | the bytes at positions 0, 4, 8, ..., then 1, 5, ..., then 2, 6, ..., then 3, 7, ... |
| 3 | 16-bit differences: S >> 1 high bytes, then S >> 1 low bytes, then the odd last byte as it is |
| 4 | 32-bit differences, with Z = S >> 2: Z bytes for bits 24..31, Z for bits **0..7**, Z for bits **8..15**, Z for bits **16..23**, then the S mod 4 last bytes as they are |

For modes 3 and 4 each number d is a folded difference: even d stands for d >> 1, odd d for the bitwise complement of d >> 1. Add it
to the previous value (0 before the first), modulo 2^16 or 2^32, and output the value little-endian.

## 10. Worked examples

**Stored block** (`grzip-tiny`): `1a000000 ffffffff 00000000 00000000 1a000000 00000000 00000000`, then the 26 bytes
`0123456789abcdef0123456789`.

**A compressed block** (`grzip-short`): header `84030000 0b000000 84030000 01000000 d0010000 00000000 00000000`: size 900,
ST4 + WFC, no LZP, index 1, 464 packed bytes. n = 904. Payload `fe 9c 29 70 6d 47 9f c2 eb fe 38 3e ...`; `fe` is
skipped. First pair:

| Query total | v | Interval | Meaning |
|--:|--:|---|---|
| 4 | 3 | 3..4 | class 3 |
| 2048 | 2003, 1959, 1870, 1692, 1336 | 1024..2048 each | five 1 bits |
| 2048 | 624 | 0..1024 | 0 bit: g = 5 |
| 2048 | 1249, 451, 903, 1807, 1567, 1087 | | bits 1 0 0 1 1 1 = 39: rank 65 + 39 = 104, list position 105 = `i` |
| 2048 | 127 | 0..1024 | k = 0: run 1 |

The second: total 6, v 0, 0..1: class 0, list position 1 = byte 0 (`i` having moved to the front); bits 1, 0 with intervals
1024..2048 and 0..1024: k = 1; one bit 1 (v 2037): run 3. Output so far `69 00 00 00`. The third starts with total 10,
v 9, 5..10: class 3.

**BWT** (DERIVED), text `abracadabra` padded with five zero bytes, n = 16:

- fast: L = `61 00 00 00 00 72 64 00 72 63 61 61 61 61 62 62`, index 7;
- strong: L = `00 00 00 00 00 61 72 64 72 63 61 61 61 61 62 62`, index `40000008`.

**ST4** (DERIVED), text `banana bandana!!`, n = 16: L = `bb!nnnn! aaadaaa`, index 2 (row 2 has position 15, key `!ana`). All keys differ,
so every group is a single row; rows 0 to 3 have the keys ` ana`, `!!an`, `!ana`, `ab a`. The walk visits the rows
of positions 0, 1, 2, ...: 1, 10, 4, 13, 6, 15, 8, ...

**LZP** (DERIVED), h = 15, m = 32: a literal `F2` in a context seen before is `F2 0C`; a match of 32 bytes is `F2 0D`; of 286 bytes,
sum 255: `F2 F3 0C`.

## 11. Safety

With [`entropy.md`](entropy.md) section 5:

1. **Header**: size and packed size must not be negative; the packed size must not exceed what is left; the LZP size must be 0 to size
   (positive modes); size at most 8 MiB, the original's limit (DECISION; the archive cannot need more). Check before allocating.
2. Working memory for one block is about 4 to 8 times its size. Blocks are independent, so this is the bound.
3. The entropy stage must stop when the output would exceed n, and must end with the end code having produced exactly n. A run can be up to 2^23 − 1 bytes, so
   check before writing.
4. Frequencies of the class step sum to at least 4 and to far below 2^16; no division by zero is possible as long as the common set keeps weights ≥ 1.
5. Index: below n (fast and ST4), 1..n (strong; 0 only if n = 0). Every row number is checked or proven in range; a permutation is guaranteed by construction for BWT, but
   its cycle may be short: count to n, do not wait for a return to the start.
6. ST4: a group used up is corrupt.
7. LZP: h at most 24 (DECISION; the encoder uses 15 by default, the field can say 255). With m = 0, sum + m − 1 may be 0: the item still consumed input. Check each match against `size`; the
   continuation bytes `F3` may run to the end of the input.
8. **Nesting**: allow mode −2 only at the outermost level (DECISION). Otherwise 28 bytes of input per level give unbounded recursion.
9. A stream of blocks with size 0 consumes 28 bytes each: harmless, but accept a zero-size block only with packed size 0 or as the encoder would write it (DECISION).

## 12. Open points

- Checksums: FreeArc never fills them; streams from the stand-alone GRZip program (nonzero fields) are out of scope and would be refused.
- The adaptive block mode `a` only changes where blocks are cut (SOURCE; decoded in tests, no vector kept).

## 13. Clean-room feedback

Decisions taken in `src/formats/dos/freearc/grzip.rs`; all GRZip vectors decode:

- The packed size is capped at 16 MiB (twice the block limit); section 11 bounds only the
  output size.
- Packed bytes left over after the entropy stage has produced its block are corrupt.
