# StuffIt X compression methods

Clean-room specification of the methods a StuffIt X data element or catalog
can name with algorithm key 1 (`container.md` section 4). Prose, tables and
test vectors only. Companion files:

| File | Contents |
|---|---|
| [`brimstone.md`](brimstone.md) | Method 0, a PPMd variant: model, memory, updates |
| [`codec-vectors.md`](codec-vectors.md) | Test vectors for every method |

| Key 1 | Name | Section | Evidence |
|---:|---|---|---|
| absent | stored | 3 | VERIFIED |
| 0 | Brimstone | [`brimstone.md`](brimstone.md) | VERIFIED |
| 1 | Cyanide | 6 | VERIFIED |
| 2 | Darkhorse | 7 | VERIFIED |
| 3 | Deflate variant | 8 | VERIFIED |
| 4 | Blend | 9 | VERIFIED, except its stored mode |
| 5 | scrambled store | 4 | VERIFIED |
| 6 | Iron | 10 | VERIFIED, except large blocks with the adaptive ranking |
| 7 | JPEG recompression | 11 | recognition only |
| 11 | PNG recompression | 11 | recognition only |
| other | unknown | | report "unsupported method" with the number |

## 1. Evidence and terms

- **VERIFIED**: a throwaway decoder following the rule was run on real archives
  and the CRC-32 stored in the element matched (section 13).
- **CROSS-CHECKED**: streams made by an encoder written for this document were
  decoded identically by our decoder and by `unar` 1.10.7 used as a black box.
  `unar` shares its origin with our main source, so this proves only that the
  source was read correctly.
- **SOURCE-ONLY**: read in a reference decoder, no real specimen.
- **DECISION**: a choice of this specification.

An unlabelled rule in the section of a VERIFIED method is VERIFIED.

**Packed data**: the concatenated payload of the element's blocks
(`container.md`). Block borders have no meaning to a codec: a field may straddle
them. **U**: unpacked length, attribute 5. All arithmetic is on unsigned
integers; "32-bit" means the result is taken modulo 2^32. Division truncates.
`floor(x / 2^k)` is a right shift.

### 1.1 End of data (all methods)

**Every compressed stream contains its own end mark, and the last byte the
decoder reads is the last packed byte.** VERIFIED on 7,400 streams of methods
0, 1, 2, 3, 4 and 6: decoding up to the end mark gives exactly the expected
length and leaves no packed byte.

A decoder can therefore run in two ways:

1. **Without a filter that changes the length**: stop as soon as U bytes exist.
   DECISION: then also read the end mark and require it, unless the stream is
   damaged after the last byte; a missing end mark with a correct CRC is not an
   error.
2. **With the English filter**, whose input length is not stored: run to the end
   mark, with a limit on the output (`filters.md` section 1).

Producing the end mark before U bytes is an error. Running out of packed data
is an error. A codec must never treat missing bytes as zero: no real stream needs
that.

### 1.2 Bit order

Where bits are read directly (sections 8 and 10), they are taken from each byte
**least significant bit first**. "Align" means: if a byte has been partly
used, drop its remaining bits.

**P2 number** (same as in the container). Read bits until a 0 is read; the number
of 1 bits before it, plus one, is n. Then read bits with weights 1, 2, 4, …
until n of them were 1; add the weights of the 1 bits; subtract 1. n above 63, or
a weight above 2^63, is an error.

## 2. The two range decoders

Both work on bytes and use 32-bit unsigned registers. They are different coders;
do not merge them.

### 2.1 Range decoder A (Brimstone, Cyanide)

State: LOW = 0, RANGE = `FFFFFFFF`, CODE = the next four packed bytes, most
significant first.

**Slot for a total T**: RANGE becomes RANGE / T (truncated). The slot is
(CODE − LOW mod 2^32) / RANGE. An encoder's stream always gives slot < T.

**Taking an interval** [a, b) with 0 ≤ a < b ≤ T: LOW becomes LOW + RANGE × a
(32-bit), RANGE becomes RANGE × (b − a). Then **normalise**, repeating:

1. Let X be LOW exclusive-or ((LOW + RANGE) mod 2^32).
2. If X is 2^24 or more:
   - if RANGE is 2^16 or more, stop;
   - otherwise set RANGE to (0 − LOW) mod 2^16 (it is never 0 here).
3. CODE becomes CODE × 256 + next packed byte; LOW and RANGE are multiplied by
   256; all 32-bit.

When X is below 2^24 the step 3 is done without touching RANGE first. The clamp
in step 2 occurs in real streams (over 240,000 times in the survey).

T is never above 2^16 for a valid model, so RANGE / T is at least 1.

An encoder ends by writing the four bytes of LOW. So the decoder, which is
always four bytes ahead, has read exactly the last byte when the last interval
is taken.

### 2.2 Range decoder B (Darkhorse, Iron)

State: skip one packed byte (0 in every stream; DECISION: ignore its value).
RANGE = `FFFFFFFF`, CODE = next four packed bytes, most significant first.
There is no LOW.

**Normalise**, after every operation below: while RANGE is below 2^24, CODE
becomes CODE × 256 + next packed byte and RANGE becomes RANGE × 256.

Operations:

- **Interval**: for total T, RANGE = RANGE / T; slot = CODE / RANGE. Taking
  [a, b): CODE −= RANGE × a; RANGE ×= (b − a); normalise.
- **Scaled bit** with weight w (0 to 4096), used by Iron: slot for T = 4096. Slot
  < w: the bit is 0, take [0, w). Else the bit is 1, take [w, 4096).
- **Threshold bit** with weight w, used by Darkhorse: H = (RANGE / 4096) × w. If
  CODE < H the bit is 0 and RANGE = H. Else the bit is 1, CODE −= H and
  RANGE −= H. Normalise. This differs from the scaled bit: the remainder of the
  division is kept on the 1 side.
- **Even bit**: interval with T = 2; the slot (0 or 1) is the bit.

In all cases w is the weight of the bit value **0**.

An empty interval (w = 0 with bit 0, or w = 4096 with bit 1) would make RANGE 0
and normalising endless: treat RANGE = 0 as corrupt.

## 3. Stored

With key 1 absent, the packed data are the U bytes. A length other than U is
corrupt (with the English filter: all packed bytes are the filter's input).

## 4. Method 5: scrambled store

| Offset | Contents |
|---|---|
| 0 | `81` in all specimens; meaning unknown, ignore |
| 1 | `24` in all specimens; meaning unknown, ignore |
| 2 | key K, any value |
| 3 | the scrambled bytes, to the end of the packed data: U of them, or with the English filter as many as there are |

This is not encryption: the key is in the stream. The bytes are combined by
exclusive-or with the keystream of the public RC4 cipher for the one-byte key K:

1. A table S of 256 bytes, S[i] = i; j = 0. For i = 0 to 255: j = (j + S[i] + K)
   mod 256, exchange S[i] and S[j].
2. i = j = 0. For each data byte: i = (i + 1) mod 256; j = (j + S[i]) mod 256;
   exchange S[i] and S[j]; the keystream byte is S[(S[i] + S[j]) mod 256].

Written for data that does not compress. A stream with algorithm key 4
(encryption) is something else and stays unsupported.

## 5. Block sorting (Cyanide, Iron)

Let L be the n decoded bytes of a block and f the start row, 0 ≤ f < n.

### 5.1 BWT

1. Make the table N of n entries: list the positions 0 to n − 1 in the order of
   their byte L[position], equal bytes in the order of their position. N[r] is
   the position in place r. (Counting sort with 256 counters.)
2. x = f. Repeat n times: x = N[x]; output L[x].

Output is in reading order, first byte first. The transform behind it: all n
rotations of the block are sorted; L holds the byte *before* each rotation;
f is the row of the unrotated block.

Worked example: `abracadabra` (11 bytes) gives L = `rdarcaaaabb`, f = 2.
N = 2 5 6 7 8 9 10 4 1 0 3. x runs 6, 10, 3, 7, 4, 8, 1, 5, 9, 0, 2.

### 5.2 ST4 (Iron only; the usual case there)

The transform: row i of L is a position p of the text; rows are sorted by the
four bytes **before** p, nearest first (text[p−1], then p−2, p−3, p−4,
cyclically); equal contexts keep the order of p. L[row] = text[p]. f is the row
of the *last* position, n − 1.

To undo it:

1. C[c] = number of bytes in L smaller than c, for each byte value c. The rows
   from C[c] up to C[c + 1] are those whose first context byte is c.
2. For every pair (s, c) count the rows with L[row] = s that lie in the region
   of c. Taken in ascending order of s × 256 + c these counts are the sizes of
   the successive **order-2 groups**: runs of rows with the same two first
   context bytes.
3. Mark the starts of the **order-3 groups**. Keep a counter per byte value,
   starting at C. Go through all rows in order, order-2 group by order-2 group.
   For a row with byte b: the target row is counter[b], which then grows by 1. If
   this is the first row of the present order-2 group with byte b, mark the
   target row.
4. Reset the counters to C and go through all rows in order again, knowing the
   order-3 group of each (a marked row starts a new group). For a row r with
   byte b, take t = counter[b] and add 1 to the counter. If r is the first row
   of its order-3 group with byte b, r is an **owner** and link[r] = t. Otherwise
   its owner is that first row; t is not used.
5. x = f. Repeat n times: let h be the owner of x (x itself if it is one);
   x = link[h]; link[h] grows by 1; if x ≥ n the block is corrupt; output L[x].

Worked example: `abracadabra`: L = `bdbacrraaaa`, f = 10. C[a] = 0, C[b] = 5,
C[c] = 7, C[d] = 8, C[r] = 9.

The references keep the link and the owner flag in 23 + 1 bits of one word. That
limits their blocks to 2^23 − 1 rows; use wide fields. The largest real block has 4,194,304.

## 6. Method 1: Cyanide

BWT, a move-to-front variant and adaptive range coding.

### 6.1 Layout

| Bytes | Contents |
|---|---|
| 1 | E, 20 to 22 seen. The largest block seen has 2^E bytes. Not needed; ignore |
| | then blocks, each: |
| 1 | `77`. `FF` here ends the stream. Anything else is corrupt |
| 4 | n, block length, most significant byte first |
| 4 | f, start row, same order |
| 1 | S, number of symbols above 2 (section 6.3) |
| … | range decoder A data, started afresh for every block |

The next block mark is the byte after the last one the range decoder has read.
Blocks are independent. n = 0, f ≥ n, or n above the output still missing is
corrupt (DECISION).

### 6.2 Decoding a block

1. Decode n symbols (6.3).
2. Turn them into bytes with the move-to-front variant (6.4).
3. Undo the BWT (5.1).

### 6.3 Symbols

A symbol is 0, 1, 2 or larger. First a **class** is decoded: 0, 1, or 2, which
stands for every symbol from 2 up. For class 2 the exact value follows.

**Contexts.** Let p1, p2, p3 be the classes of the last three symbols, p1 the
latest; all 0 at the start of a block. The context number is entry
9 × p3 + 3 × p2 + p1 of this table:

| p3, p2 | p1 = 0 | p1 = 1 | p1 = 2 |
|---|---:|---:|---:|
| 0, 0 | 0 | 1 | 2 |
| 0, 1 | 3 | 4 | 5 |
| 0, 2 | 6 | 7 | 8 |
| 1, 0 | 3 | 9 | 10 |
| 1, 1 | 3 | 4 | 5 |
| 1, 2 | 11 | 11 | 8 |
| 2, 0 | 6 | 2 | 5 |
| 2, 1 | 6 | 7 | 8 |
| 2, 2 | 12 | 12 | 13 |

Each of the 14 contexts has three counts F0, F1, F2, all 0 at the start.
A **run flag** is set at the start.

**Class order.** The three classes are placed in ascending order of count. Ties
do not follow one simple rule; use this table with a = F0, b = F1, c = F2:

| Condition | Order |
|---|---|
| a < b, a < c, b < c | 0 1 2 |
| a < b, a < c, b ≥ c | 0 2 1 |
| a < b, a ≥ c | 2 0 1 |
| a ≥ b, b < c, c < a | 1 2 0 |
| a ≥ b, b < c, c ≥ a | 1 0 2 |
| a ≥ b, b ≥ c | 2 1 0 |

So with all counts equal the order is 2 1 0.

**Decoding the class.** The weights are the counts plus 1, in that order; T is
their sum, F0 + F1 + F2 + 3. Get the slot, find the interval, take it. Call the
class y.

**Updating the context**, before anything else is decoded:

- If y = 0, the run flag is clear and the context number is 0: set the run flag;
  halve all three counts (rounding down); add 3 to F0.
- Otherwise: if y is not 0, clear the run flag. If T is above the limit, halve all
  three counts (rounding down). The limit is 4096 if the run flag is now set,
  else 128. Then add 2 to the count of y.

**Value for class 2.** S is split into groups:

- Group 0 is the single symbol 2.
- Start with g = 1 and R = S. While R > 0: group g gets K = 2^g members, but all R
  if R < 3 × 2^g; subtract K from R; next g.

S = 0 leaves only group 0. S = 255 gives the sizes 2, 4, 8, 16, 32, 64, 129.
Member m (from 0) of group g ≥ 1 is the symbol 2^g + 1 + m; so groups 1, 2, 3 start
at 3, 5, 9. A result above 255 is corrupt. Real files have S = 255 almost always
(about 15 other values from 0 to 254 were seen).

First the group number is decoded with the **group model**, whose alphabet has
one member per group including group 0; then, for g ≥ 1, the member with group g's
own model. The group model is used even when there is only one group (a total of
1: the decoder divides by 1 and changes nothing else).

All models are fresh in every block.

**Adaptive model** with K symbols: K places, each with a frequency (initially 1)
and a symbol. Initially place i holds the symbol K − 1 − i. Decode: T is the sum
of the frequencies; find the place whose interval holds the slot, places in
ascending order; the result is its symbol.

**Bump** of place i with limit Z:

1. If the sum of all frequencies is Z or more, replace every frequency q by
   (q + 1) / 2.
2. Let j be the last place, going up from i, such that all places i to j have the
   same frequency as i. Exchange the symbols of i and j (not the frequencies).
3. Add 1 to the frequency of j. The symbol is now in place j.

- Group model: after decoding place i, bump i with limit 256 giving place j, then
  bump j with limit 65,536.
- Member models: one bump, limit min(128 × K, 16,384).

### 6.4 Move-to-front variant

A table of 256 bytes, table[i] = i, and a counter A, initially 1; both per block.
For each symbol s output table[s], then:

- s = 0: set A to 0.
- s = 1: if A ≥ 2, exchange table[0] and table[1]. Otherwise nothing moves.
- s ≥ 2: move table[s] to place 1; places 1 to s − 1 shift up by one. Place 0 is
  not touched.

Then add 1 to A, in all three cases.

Example: `rdarcaaaabb` is coded as symbols 114 101 99 3 101 3 1 0 0 101 1.

## 7. Method 2: Darkhorse

LZ77 with adaptive binary coding, close to LZMA in style.

### 7.1 Layout

One byte W, then range decoder B data. The dictionary has 2^W bytes, but at
least 2^20. 17, 21, 22 and 23 seen. W above 30 is corrupt (DECISION).

Matches may overlap their own output. Bytes before the start of the output count
as 0. No specimen refers to them, or farther back than the dictionary: DECISION:
a distance larger than the dictionary, or a match that starts before the first
output byte, is corrupt.

### 7.2 Adaptive bits

Every adaptive bit has a weight, initially 2048, decoded with the threshold bit
(2.2). After a 0: w += (4096 − w) / 32. After a 1: w −= w / 32.

A **bit tree** of k bits uses weights numbered 1 to 2^k − 1. Start with v = 1; k
times: decode a bit with weight v, v = 2v + bit. The result is v − 2^k. So the
most significant bit comes first.

Weights:

| Name | Number | Used for |
|---|---|---|
| Kind | 4, by P | literal or match |
| New | 1 | new distance or repeated |
| Lit | 16 × 256 | literal bits |
| Guess | 16 × 256 × 2 | literal bits compared with the guess |
| LenSel | 1 | short or long length |
| Short | 4 trees of 4 bits, by P | |
| Long | 1 tree of 8 bits | |
| Slot | 4 trees of 6 bits | distance slot |
| Mid | 10 trees, slots 4 to 13 | distance bits |
| Low | 1 tree of 4 bits | lowest distance bits |
| R1, R2, R3 | 1 each | which repeated distance |
| One | 4, by P | single repeated byte |

P is the output position (from the start of this stream, 0 for its first byte)
modulo 4, taken before the item is output.

State: four remembered distances D0 to D3, all 0; a **guess byte**, absent at the
start. Distances here are stored minus one: D means "D + 1 bytes back".

### 7.3 Items

Decode Kind[P].

**0: literal** (7.4). Output it; the guess becomes absent.

**1: match.** Decode New:

- **0: new distance.** Decode a length value l (7.5); the length is l + 2. **If it
  is 273 (l = 271) the stream ends here**; no distance follows. Otherwise decode
  the distance D (7.6); D3 = D2, D2 = D1, D1 = D0, D0 = D.
- **1: repeated distance.** Decode R1.
  - R1 = 0: decode One[P]. If 0: a match of length 1 with D0. If 1: distance D0
    and a length.
  - R1 = 1: decode R2. If 0 the distance is D1. If 1, decode R3: 0 is D2, 1 is D3.
    Then a length.
  - The chosen distance moves to the front: those before it shift down by one.
    Then the length value l is decoded, the length is l + 2. (273 has no
    special meaning here.)

Copy length bytes from D + 1 back. Then the guess is the byte D + 1 back from the new
output position, that is, the byte that would have continued the match. This
also holds after a match of length 1.

### 7.4 Literal

H is the high half (0 to 15) of the previous output byte, 0 at the start. v = 1.

- **Guess present**: go through the guess's bits from the most significant. For
  guess bit e: decode a bit with weight Guess[H][v][e]; v = 2v + bit. If the bit
  differs from e, leave this mode; else go on with the next until 8 bits are
  done.
- For the bits still missing (all 8 without a guess): decode with Lit[H][v];
  v = 2v + bit.

The literal is v − 256.

### 7.5 Length value

Decode LenSel. 0: the tree Short[P], 0 to 15. 1: the tree Long plus 16, 16 to 271.
P is the position before the match.

### 7.6 Distance

The tree Slot[min(length − 2, 3)] gives a slot s, 0 to 63.

- s < 4: D = s.
- s ≥ 4: let k = s / 2 − 1 (truncated), base = (2 + s mod 2) × 2^k. D = base +
  extra, where extra has k bits:
  - s from 4 to 13: the tree Mid[s − 4] of k bits.
  - s from 14 up: the k − 4 high bits as even bits (2.2), most significant first,
    then the 4 low bits with the tree Low.
- s from 60 to 63 is corrupt.

Largest distance seen: 8,388,608 bytes back with W = 23, the full dictionary.

## 8. Method 3: Deflate variant

One byte W, the window exponent, always 15 in real files; then a Deflate bit
stream as in RFC 1951, LSB first, with **one difference**: in the header of a
dynamic block the number of distance codes is a **6-bit** field instead of 5 (value
+ 1). The literal field stays 5 bits (+ 257), the code-length field 4 bits (+ 4).

There is no zlib or gzip wrapper. After the last block's end symbol the rest of
the byte is unused, and it is the last packed byte. The stream always has a final
block; it can have several blocks.

Everything else is RFC 1951: the 19 code-length codes and their order, the
repeat codes (which may run from literal lengths into distance lengths), stored
blocks with their two length words, fixed codes, lengths up to 258, distances up to
32,768.

VERIFIED with dynamic blocks. Stored and fixed blocks are CROSS-CHECKED only. At
most 30 distance codes were seen, so the wider field never carried more.

DECISION: W other than 15 is reported as unsupported. The 6-bit field suggests
larger windows with more distance codes (code d ≥ 4: d / 2 − 1 extra bits, base
(2 + d mod 2) × 2^(d/2 − 1) + 1), but nothing confirms it. With W = 15 a used
distance code of 30 or more is corrupt.

## 9. Method 4: Blend

A sequence of sub-blocks, each packed with its own method:

| Bytes | Contents |
|---|---|
| 1 | `77`. `FF` here ends the stream. Anything else is corrupt |
| 1 | mode, 0 to 3 |
| 4 | n, unpacked length of the sub-block, most significant byte first |
| … | the sub-block's packed data |

| Mode | Packed data |
|---:|---|
| 0 | n stored bytes (SOURCE-ONLY) |
| 1 | a complete Darkhorse stream, from its W byte to its end mark |
| 2 | a complete Cyanide stream, from its E byte to its `FF` |
| 3 | a complete Brimstone stream, from its two parameter bytes to its end mark |

**A sub-block must be decoded up to and including its own end mark**; only then is
the position of the next mark known, since no packed length is stored. A sub-block
producing other than n bytes is corrupt. Each sub-block starts from nothing: new
models, empty dictionary, position 0. Its position and earlier output are its own,
also for the Darkhorse context P and distances.

In real streams all sub-block lengths but the last are multiples of 8,192.

VERIFIED: with this rule all 11 Blend streams of three specimens parse without a
stray byte. (The reference does not know the rule; section 14.)

## 10. Method 6: Iron

BWT or ST4, ranking, run lengths, and range decoder B.

### 10.1 Stream header

Read as bits (1.2) from the first packed byte:

| Order | Field | Seen |
|---:|---|---|
| 1 | 1 bit: transform. 0 = BWT, 1 = ST4 | both; ST4 in 99 % |
| 2 | 1 bit: ranking. 0 = plain move-to-front, 1 = adaptive | both |
| 3 to 5 | P2 numbers a1, a2, a3: limits Z1 = 2^a1, Z2 = 2^a2, Z3 = 2^a3 | 6, 6, 8 |
| 6 to 8 | P2: symbol rates r1, r2, r3 | 4, 5, 6 |
| 9 to 11 | P2: run rates q1, q2, q3 | 5, 4, 5 |

The usual headers are `ED 7B 59 F3 9E 6B 06` (ST4, plain ranking), `EC 7B 59 F3 9E 6B 06` (BWT,
plain) and `EE 7B 59 F3 9E 6B 06` (BWT, adaptive). ST4 with the adaptive ranking was not seen.

DECISION: a limit exponent above 20 or a rate above 12 is corrupt.

### 10.2 Blocks

Repeat: align; read 1 bit; if 1 the stream ends (that byte is the last packed byte,
`01`). If 0:

1. P2: n, block length.
2. 1 bit: 1 = raw, 0 = coded.
3. Raw: align, then n bytes as they are.
4. Coded: P2: f, start row, f < n; align; then range decoder B data (its first byte
   is the ignored one). Decode the n bytes of L (10.3), then undo the transform (5.1
   or 5.2). The next block starts at the byte after the last one the range decoder
   read.

The largest block seen has 4,194,304 bytes. All models and rankings are fresh in
every coded block. Raw blocks are VERIFIED on a 12-byte file.

### 10.3 Runs

L is a sequence of runs: a byte and how often it occurs. Until n bytes are made,
decode a **rank value** v, turn it into the byte, decode the run length. A run that
goes past n is corrupt.

State, all 0 at the start of a block: the last byte B; the **value history** VH (8
bits); the **run history** RH (4 bits); the last extra-bit number X.

### 10.4 Rank value

Three frequency tables of 4 numbers each:

- T1: one table, all 1.
- T2[B]: 256 tables, all 0.
- T3[RH mod 4][VH]: 4 × 256 tables, all 0.

The weight of symbol i is the sum of entry i in the three selected tables. Decode
one of 4 symbols, y, as an interval, symbol 0 first. Then add 2 to entry y in each
of the three. Then, for each table whose sum is now above its limit (Z1, Z2, Z3):
halve its entries, T1 as (q + 1) / 2, T2 and T3 as q / 2.

- y = 0, 1 or 2: v = y.
- y = 3:
  1. **Number of extra bits** X', 0 to 6: starting from X' = 0, decode a bit with
     the double weight (10.6) of G1[X'] and G2[X][X'], rates r1 and r2. A 1 adds 1 to
     X' and goes on; a 0 stops; so does X' = 6, without a bit.
  2. t = 1. X' + 1 times: decode a bit with weight G3[X'][t], rate r3;
     t = 2t + bit.
  3. v = t + 1, 3 to 256. X = X'.

G1 has 8 weights, G2 8 × 8, G3 8 × 128.

**The place** in the ranking is (v + 1) mod 256. So 0, 1, 2 are the places 1, 2, 3;
255 is place 0 (needed only for the first run of a block, since two neighbouring
runs differ); 256 is place 1 (never written).

### 10.5 Ranking

**Plain**: a table of 256 bytes, table[i] = i. The byte at the place is moved to
place 0, the ones before it shift up.

**Adaptive** (VERIFIED on four streams of 12 to 661 bytes; CROSS-CHECKED on larger ones, but see
the last item):

- The table as above; for each byte value a score, all 0; the list of the bytes of all
  runs of this block so far.
- Take the byte b at the place. Append it to the list. Add 16,384 to its score.
  Move it to place 0, the ones before it shift up.
- Then for j = 0 to 11, while at least 2^j runs lie before this one: let e be the byte
  of the run 2^j runs earlier. Lower its score by 14,337 for j = 0, by 2048 / 2^j
  (1024, 512, … 1) for j = 1 to 11. If e is not b: while the byte in the next place
  after e has a strictly larger score, exchange e with it.
- A byte in place 255 has no next place: stop there. The reference runs on (section
  14); no real stream reaching this case is known. DECISION: stop.

Each run raises a score by 16,384 and takes exactly that away again over the
following 2,048 runs, so scores never become negative. Later items of the j loop see
the changes made by earlier ones, including when e is the same byte again.

### 10.6 Weights and rates

All bit weights start at 2048.

**Single weight** w, rate r: scaled bit with w. After 0: w += (4096 − w) / 2^r. After
1: w −= w / 2^r.

**Double weight** w, w', rates r, r': scaled bit with (w + w') / 2 truncated. Each is
then changed by its own rate as above.

### 10.7 Run length

sv = min(v, 3).

1. **Number of bits** k: from k = 0, decode a bit with the double weight of
   M1[sv][RH][k] and M2[b][k], rates q1 and q2, b being this run's byte. A 1 adds 1
   to k and goes on, a 0 stops. k = 24 is corrupt.
2. c = 1. For i = 0 to k − 1: decode a bit with weight M3[k][i], rate q3; c = 2c +
   bit. The run has c bytes.

M1 has 4 × 16 × 24 weights, M2 256 × 24, M3 24 × 24.

Afterwards: VH = (4 × VH + sv) mod 256. RH = (2 × RH) mod 16, with bit 0 set if
k > 1. B = b.

## 11. Methods without a specification

| Key 1 | What | Recognition |
|---:|---|---|
| 7 | JPEG recompression | Element has algorithm key 6 = 0 and no key 2 (no CRC-32). Data starts with `02 81`, then parameters, then `FF D2 6A 75 74 CD` in all specimens |
| 11 | PNG recompression | As above, but data starts with a PNG signature and `IHDR` chunk |

No open description exists; `container.md` section 4 has what is known (method 11 seems to embed Iron
streams). Such streams must be listed and reported as unsupported.
Only the vendor's 2009 and later versions are known to write them.

## 12. Requirements for hostile input

- Never allocate from a declared size alone: U, n of a block, 2^W, and the
  Brimstone memory are free for an attacker to choose. Cap them by the caller's
  limits and grow with the output. A block needs about 5 n bytes of work memory
  (BWT), 9 n for ST4. DECISION: refuse a block above 64 MiB.
- Cyanide, Iron: check n against U (or against the output cap when U is not known)
  **before** decoding.
- A few bytes can expand enormously: an Iron run reaches 2^24 − 1 bytes, a
  Darkhorse match gives 272 bytes for a fraction of a bit, a Brimstone or Cyanide run
  costs almost nothing. Apply the caller's output limit while decoding.
- A Blend stream can hold any number of sub-blocks of length 0 (each a few bytes);
  every one costs a model setup (Darkhorse about 20,000 weights, Brimstone its memory
  start). DECISION: n = 0 is corrupt.
- An Iron stream can have empty blocks: n = 0 raw. They advance by at least one byte,
  so the loop ends. DECISION: n = 0 is corrupt too.
- Range decoder: slot ≥ T (coder A and intervals of B) is corrupt (DECISION; the
  references take the last symbol). RANGE = 0 is corrupt.
- Start rows, links and distances must be checked before use (5.1, 5.2, 7.1).
- All loops above consume packed bytes or produce output, except inside a symbol,
  where they are bounded by constants.
- Sub-block nesting: Blend's modes contain no Blend; there is no recursion.

## 13. What was verified

A decoder written from these rules was run on every distinct data element and
catalog of the collected archives. Data elements were checked by CRC-32, catalogs
(which have none) by their length and their parse.

| Method | Filter | Distinct streams | Unpacked bytes (method) | Result |
|---|---|---:|---:|---|
| Brimstone, catalogs | none | 3,515 | 0.5 MB | length and parse correct |
| Brimstone, data | none | 43 | 51 MB | CRC-32 correct |
| Brimstone, data | English | 159 | | CRC-32 correct |
| Cyanide | none | 1,682 | 426 MB | CRC-32 correct |
| Cyanide | TIFF | 2 | 8.8 MB | end mark in place; CRC-32 with the filter: `filters.md` |
| Darkhorse | none | 35 | 138 MB | CRC-32 correct |
| Darkhorse | English, x86 | 16 | | CRC-32 correct |
| Darkhorse | M68k | 7 | | end mark in place; CRC-32 with the filter: `filters.md` |
| Deflate variant | none | 25 | 27 MB | CRC-32 correct |
| Deflate variant | English | 3 | | CRC-32 correct |
| Blend | none, English | 10 | 4.5 MB | CRC-32 correct |
| Blend | BIFF | 1 | 1.0 MB | end mark in place; CRC-32 with the filter: `filters.md` |
| Scrambled store | none, English | 103 | 116 MB | CRC-32 correct |
| Iron, catalogs | none | 2 | 252 B | length and parse correct |
| Iron, data | none | 1,905 | 119 MB | CRC-32 correct |

No stream of methods 0 to 6 failed. A second decoder in another language, written section by
section from the text of these documents, gave the same results on all vectors and on 240 of these
streams (every method and every Iron variant).

Named specimens for the rarer methods:

| Method | Specimen |
|---|---|
| Blend | `Canterbury.sitx`, 390,035 bytes, archived 2003-08-11 from the vendor's site (`www.stuffit.com/compression/`). Stream 1: 868,352 Brimstone, 516,096 Darkhorse, 8,192 Brimstone, 16,384 Darkhorse, 18,818 Brimstone bytes; then the English filter; the stored CRC-32 `FF9D779A` matches. Stream 2: five Cyanide sub-blocks, 1,029,744 bytes, then the BIFF filter (the stored CRC-32 `43E6DC8C` is that of the corpus file `kennedy.xls`) |
| Blend, English and unfiltered | discmaster `33353/NETGUID0404N.iso/mac/games/Mac/Downfall/DownfallMac.sitx` (760,608 bytes) and `23282/CHIP_CD_2005-01.iso/macos/pack1/files/DownfallMac.sit/Downfall.sitx` (984,262 bytes); 22 and more sub-blocks |
| Iron, ST4 | discmaster `27080/MF_UK_166_2.iso/pc/DiscContents/How To/Delicious Library 1.5.3/Delicious Library/Delicious Library.app.sitx`: 149 streams; many `.sitx` press files of 2007 from `www.allume.com/company/artwork/files/`, up to 14,921,672 bytes per stream |
| Iron, plain, BWT | `Mormonoids 1.25.sitx.bin` (archive.org): 402,296 and 650,490 bytes |
| Iron, adaptive | `testfile.stuffit_deluxe_2009.win.backcompat.exe` and the 2010 file of that name (ssokolow `stuffit-test-files`): 12 to 661 bytes |
| Scrambled | the same collections |
| Deflate variant | among others one stream of 8,452,460 bytes |

Seen parameters: Brimstone (memory exponent, order): catalogs 16, 16; data 20, 8, 23, 8 and
24, 8. Cyanide E 20 to 22. Darkhorse W 17 and 21 to 23. Deflate W 15.

No real specimen: ST4 with adaptive ranking; Blend mode 0; Deflate with W other than 15, fixed or stored
blocks; Iron adaptive ranking with 256 different bytes in 2,048 runs; methods 8 to 10
and above 11.

## 14. Observed implementation gaps

Of the reference decoder (XADMaster at the revision of section 15) and `unar` 1.10.7:

- **Blend**: does not decode to the end mark of a sub-block. It stops at n bytes and then
  searches for the next `77` followed by a value up to 3, with a size heuristic. That
  can lock onto a wrong place. Its mode 0 fails: `unar` returned nothing for any test
  with a stored sub-block.
- **Iron, adaptive ranking**: the sentinel after place 255 compares as larger than any
  score, so a byte that should come to rest in place 255 runs past the table. `unar`
  gives wrong output for our streams that reach this case (random data of 6,000 bytes).
- **Iron**: no check of rates and limits; shift amounts from the file are used unchecked.
- **ST4**: 23-bit indexes, while blocks can be longer.
- **Cyanide**: start row and S not checked; a block length near 2^32 overflows the
  size computation; a symbol above 255 wraps.
- **Darkhorse**: slots 60 to 63 decode as short distances.
- **Deflate variant**: distance codes 30 to 63 read outside the base table.
- **Brimstone**: orders 0 and 1 are accepted; see `brimstone.md`.
- Slots beyond the total are taken as the last symbol instead of an error.

## 15. Provenance

| Source | Licence | Used for |
|---|---|---|
| XADMaster (The Unarchiver), `github.com/MacPaw/XADMaster`, branch `master` as fetched 2026-12-31 (files for StuffIt X, the BWT, LZSS, RC4, range coder and PPMd helpers) | LGPL 2.1 or later | main source for all methods |
| RFC 1951 | public | Deflate |
| `unar` 1.10.7 | black box | cross-check |
| Real archives (discmaster.textfiles.com, archive.org, web.archive.org, `ssokolow/stuffit-test-files`) | data only | verification |

No vendor source was read and no vendor program was run. The end-mark rules (1.1, 9),
the group and tie tables as given here, the ST4 forward definition and the ranking's end
rule were worked out here. Test vectors were made with an encoder written for this
document.

## 16. Clean-room feedback

Notes of the implementation team, which had only these documents and the archives.

- All streams of methods 0 to 6 in the collected archives (about 3,800 distinct) decode to their own end mark. Every one
  without filter, or with filter 0, 2 or 4, matches its stored CRC-32.
- Filters 1 (BIFF) and 6 (TIFF) **change the length**, unlike section 13 suggests. Read to the end mark, the `kennedy.xls` stream of
  `Canterbury.sitx` has 1,029,877 bytes, 133 more than U. The two Cyanide streams with filter 6 have 483 more than U. All but one of
  the 48 Brimstone streams with filter 6 have 21 more, the other 28 more. The input of filter 6 begins with a big-endian 32-bit number and three
  zero bytes, then the TIFF header (`4D 4D 00 2A`). So a decoder that stops after U bytes loses the end of the filter's input.
- `brimstone.md` section 6.4 step 5: for a binary Z take the frequency of its state without comparing its symbol.
- ST4 needs no table of 65,536 pairs (section 5.2 step 2). The marking of step 3, applied to the regions of
  C instead of the order-2 groups, gives the starts of the order-2 groups, which matters for streams of many tiny blocks.
- Brimstone contexts are never freed, so contexts and arrays can live in two stores that grow with use. Only
  the counting of units has to follow the allocator of the document.
- Undoing a BWT block larger than the processor's cache waits for memory at every byte; about 10 MB/s for
  incompressible blocks of 8 MiB is normal.
- Section 12 first allowed sorted blocks up to 2^30 bytes. A made-up file of 1 MB then took about 7 GiB of
  work memory, so the limit is now 64 MiB, 16 times the largest real block.
- For editing, unretro has an encoder for each of methods 0 to 6. The Brimstone encoder
  gives the packed vectors of `codec-vectors.md` byte for byte. The others choose matches and blocks
  in their own way; `lsar -t` 1.10.7 accepts the results of all of them, for contents
  from 1 byte to 12 MB.
- Method 1 packs less well than StuffIt's own streams where those use sorted blocks above
  1 MiB, as the encoder keeps to that size.
