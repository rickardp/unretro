# FreeArc `tor`: Tornado

Prose specification of the decoder. Sources, evidence labels, method string syntax and common
requirements: [`entropy.md`](entropy.md). Everything without a label is SOURCE and
VERIFIED.

Contents: 1 method string; 2 stream header; 3 items; 4 byte coder; 5 bit coder; 6 distance
codes; 7 the LZ layer of the Huffman and arithmetic coders; 8 Huffman coder; 9 arithmetic
coder; 10 data tables; 11 window; 12 worked examples; 13 safety; 14 open points.

## 1. Method string

`tor[:PRESET][:BUFFER][:options]`, for example `tor:3:4mb`, `tor:16mb`, `tor:7:64kb:c1`.
**Nothing in it is needed to decode**: coder, minimum match length and window size are in the
stream header, and match finder, parser and hash settings do not affect the format.

| Parameter | Meaning (encoder) |
|---|---|
| bare integer, 0..16 | preset, default 5 (left out of canonical strings when 5) |
| `bSIZE`, or a bare value that is not an integer | buffer (window) size |
| `cN` | coder: 1 byte, 2 bit, 3 Huffman, 4 arithmetic |
| `hSIZE`, `lN`, `uN`, `ahSIZE`, `alN`, `sN` | hash size, row width, update step, auxiliary hash size and row width, hashing of 2- and 3-byte strings |
| `xN`, `pN`, `fbN` | match finder, parser, fast bytes |
| `tN` | search for data tables, 0 or 1 |

| Preset | 0 | 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8..10 | 11..16 |
|---|---|---|---|---|---|---|---|---|---|---|
| Coder | store | 1 | 2 | 3 | 3 | 4 | 4 | 4 | 4 | 4 |
| Buffer | 1 MiB | 1 MiB | 2 MiB | 4 MiB | 8 MiB | 16 MiB | 64 MiB | 256 MiB | 1 GiB | 128 MiB |
| Tables | no | no | no | yes | yes | yes | yes | yes | yes | no |

`tor:0` writes coder number 0 but **the original decoder refuses such a stream**. Reject
it as unsupported (DECISION).

## 2. Stream header

| Offset | Size | Field |
|--:|--:|---|
| 0 | 1 | coder: 1, 2, 3 or 4; anything else is unsupported |
| 1 | 1 | minimum match length ("min" below); 2 or 4 in all streams made |
| 2 | 4 | window size in bytes, unsigned little-endian |

The coded items follow. Their output is limited only by the end marker.

The first four bytes of the data are always coded as literals, so a stream for a few bytes
is all literals plus the end marker.

## 3. Items

All four coders deliver the same kinds of items:

- **Literal**: one byte.
- **Match**: length L (min already added) and distance d. Copies L bytes, one at a time in
  ascending order, from d bytes behind the output position; d may be less than L. It copies
  from the *history*, which section 10 distinguishes from the delivered output.
- **End**: a match with L = 1,073,741,823 (`3FFFFFFF`) **and** d = 1,073,741,823.
- **Table** (coders 3 and 4 only): a row size N and a row count (section 10). Produces no
  output of its own.

The stream ends with the end item: nothing follows it for coders 1 and 4, and only the unused
bits of the last byte (written as 0) for coders 2 and 3. Whole bytes left over are corrupt
(DECISION).

## 4. Byte coder (1)

Items come in groups of 16. Each group starts with a 32-bit little-endian flag word with 2
bits per item, the first item in the lowest bits. The items' data follow in order:

| Flags | Data | Item |
|--:|---|---|
| 0 | 1 byte | literal |
| 1 | 16-bit x | match, length (x >> 12) + min, distance x AND `FFF` |
| 2 | 24-bit x | match, length (x >> 18) + min, distance x AND `3FFFF` |
| 3 | see below | match with long length or distance |

Flags 3: read a byte b. If b = 255, the next byte is bits 24 to 31 of the distance, and b is
replaced by the byte after it. If b is then 254, the length value is a 24-bit number
times 256 plus one further byte (in this order in the stream: 3 bytes, then the byte).
Otherwise the length value is b. Last come 24 bits, the low part of the distance. The length is
the length value + min. All multi-byte numbers are little-endian.

The flag word of a group is read just before its first item; the last group may be shorter than
16 items, with the unused flags 0.

## 5. Bit coder (2)

The stream after the header is a bit stream, **least significant bit of each byte first**;
an n-bit number has its first bit as least significant bit. An item starts with a 9-bit
number x:

- x < 256: literal x.
- otherwise: length code (x >> 5) − 8, 0 to 7, and distance code x AND 31. Then come the extra bits of
  the length, then the extra bits of the distance (section 6).

| Length code | 0 | 1 | 2 | 3 | 4 | 5 | 6 | 7 |
|---|--:|--:|--:|--:|--:|--:|--:|--:|
| Base | 0 | 1 | 2 | 3 | 5 | 9 | 25 | 281 |
| Extra bits | 0 | 0 | 0 | 1 | 2 | 4 | 8 | 30 |

Length = base + extra + min. Distance = base + extra (**nothing added**).

## 6. Distance codes

| Code | Base | Extra bits | Code | Base | Extra bits | Code | Base | Extra bits |
|--:|--:|--:|--:|--:|--:|--:|--:|--:|
| 0 | 0 | 4 | 11 | 1024 | 9 | 22 | 49152 | 14 |
| 1 | 16 | 4 | 12 | 1536 | 9 | 23 | 65536 | 15 |
| 2 | 32 | 5 | 13 | 2048 | 10 | 24 | 98304 | 15 |
| 3 | 64 | 5 | 14 | 3072 | 10 | 25 | 131072 | 16 |
| 4 | 96 | 5 | 15 | 4096 | 11 | 26 | 196608 | 17 |
| 5 | 128 | 6 | 16 | 6144 | 11 | 27 | 327680 | 18 |
| 6 | 192 | 6 | 17 | 8192 | 12 | 28 | 589824 | 19 |
| 7 | 256 | 7 | 18 | 12288 | 12 | 29 | 1114112 | 21 |
| 8 | 384 | 7 | 19 | 16384 | 13 | 30 | 3211264 | 23 |
| 9 | 512 | 8 | 20 | 24576 | 13 | 31 | 11599872 | 30 |
| 10 | 768 | 8 | 21 | 32768 | 14 | | | |

## 7. The LZ layer of coders 3 and 4

Both coders deliver **symbols** 0..841 and raw bits; this section says how they are used.

| Symbol | Meaning |
|---|---|
| 0..255 | literal |
| 256 + 16 × D + C, D in 0..35, C in 0..15 | match or table, distance code D, length code C |
| 832 | coder 3: rebuild the code (section 8.3), then read another symbol. Coder 4: corrupt (DECISION) |
| 833 | match of length 1 at the most recent distance; the distance list does not change |
| 834..841 | reserved, never produced: corrupt (DECISION) |

**Length value.** After a match symbol the extra bits of the length code are read first:

| C | 0..6 | 7 | 8 | 9 | 10 | 11 | 12 | 13 | 14 | 15 |
|---|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|
| Base | C | 7 | 9 | 11 | 15 | 19 | 27 | 35 | 51 | 307 |
| Extra bits | 0 | 1 | 1 | 2 | 2 | 3 | 3 | 4 | 8 | 30 |

**Distance.** A list of the four most recent distances, all 0 at the start, is kept.

- D 0..3: the distance is entry D of the list (0 = most recent), which moves to the
  front. No bits are read.
- D ≥ 4: distance = base + extra + **1**, with the row D − 4 of section 6. It is put at the front,
  and the oldest entry is dropped.

**Interpretation** of the length value v:

| v | Item |
|---|---|
| 0..100 | match, length v + min |
| 101..104 | table with N = v − 100; **its row count is the distance**, which goes through the list like any other |
| above 104 | match, length v − 4 + min |

The end marker is thus an ordinary match symbol, C = 15, D = 35.

## 8. Huffman coder (3)

### 8.1 Reading

Bits are taken as in section 5. For a symbol, start at the root of the code tree and read one bit
per step, 0 = left, 1 = right, until a leaf is reached. (Codes are therefore stored root
bit first.)

### 8.2 Counters

Each of the 842 symbols has a counter, 1 at the start. The first tree is built from
these, followed by a decay with factor 2 (which leaves all counters at 1 − floor(1 / 2) = 1).
Every symbol decoded, except 832, adds 1 to its counter. The tree is not changed until symbol
832 arrives.

### 8.3 Rebuilding

After symbol 832 read a 3-bit mode. Build a new tree from the present counters (8.4). **Then**
decay every counter c by the factor F that the mode selects:

| Mode | 0 | 1 | 2 | 3 | 4 | 5 | 6 | 7 |
|---|--:|--:|--:|--:|--:|--:|--:|--:|
| F | 2 | 3 | 4 | 6 | 8 | 10 | 12 | 16 |

c decreases by 1 if 1 < c < F, otherwise by floor(c / F). (So 0 cannot arise from 1 or more,
and 1 stays 1.) Symbol 832 itself is never counted.

The original encoder rebuilds for the first time after 1,249 symbols and later every 5,000,
with mode 3. A decoder must not depend on it.

### 8.4 Building the tree

The tie rules are part of the format.

1. Sort the 842 leaves by counter, ascending, equal counters by symbol number.
2. Keep a queue of combined nodes, empty at first; nodes are added at its end, and their
   weights never decrease along it. Let a1, a2 be the weights of the first two leaves not yet
   used, and b1, b2 those of the first two nodes in the queue; missing ones count as
   infinite.
3. Until everything is one node, combine two nodes x (left) and y (right):
   - if a2 < b1 (strictly): the two leaves, x the first;
   - otherwise, if a1 > b2 (strictly): the two queued nodes, x the first;
   - otherwise: x is the first leaf and y the first queued node.

   The new node, with the sum of the weights, goes to the end of the queue.

Check: with all 842 counters equal to 1, a complete code of lengths 9 and 10 results; bits in
reading order: `a` (97) 0111001101, `b` 0111001110, `c` 0111001111, `d` 0111010000, `r`
0111011110, and symbol 831 (D 35, C 15) 010101011.

## 9. Arithmetic coder (4)

### 9.1 Range decoder

- Start: skip one byte (it is always 0), code = the next four bytes, most significant
  first; range = `FFFFFFFF`.
- **Query** with total 2^b: range = range >> b; v = floor(code / range). If v ≥ 2^b
  the input is corrupt (DECISION).
- **Narrow** to an interval that starts at lo and is n wide: code = code − lo × range;
  range = range × n; then, while range < 2^24: range = range × 256, code = code × 256 + next byte.

There is no carry and no "low" in the decoder. The encoder ends with 5 flush bytes, so that the last
byte has been read exactly when the end item is complete.

### 9.2 Symbols

There are 842 coding counts that always sum to 16,384 and as many live counts.

- Start: live counts 20 for symbols 0..385 and 19 for symbols 386..841 (16,384 = 842 × 19 + 386).
  Then do a *rescale*.
- **Rescale**: the live counts become the coding counts. Then each live count c decreases by 1 if
  1 < c < 6, otherwise by floor(c / 6). A budget is set to 16,384 minus the sum of the reduced live counts.
- **Decode**: query with b = 14; the symbol is the one whose interval of the cumulative
  coding counts, in symbol order, contains v; narrow to it. Its live count increases by 1, the
  budget decreases by 1, and when the budget reaches 0, rescale at once (before any raw bits of the same item).

### 9.3 Raw bits

n = 0: nothing is done. n from 1 to 24: query with b = n, the value is v, narrow to (v, width 1). n above
24: first the **low 15 bits** that way, then the remaining n − 15 as the upper bits.

## 10. Data tables

The encoder may replace a table of fixed-size records by differences between rows. A table item gives N (1..4;
only **2 and 4** are ever produced, 2 only when min < 4) and a number of rows R, and says that
the N × R bytes that start at the **current output position** are such a table.

- The items that follow produce the *differenced* bytes. These, not the restored ones, are what
  **matches copy from**, for the rest of the stream. So the history and the delivered output differ.
- Delivered output: the first row of the table is as decoded. Each later row, taken as an
  N-byte little-endian number, is the decoded row plus the **delivered** previous row, modulo 2^(8N).
- Matches may cross the start or end of a table freely. Tables do not overlap.

Example, N = 2, R = 4, decoded bytes `01 10 ff 00 02 00 00 ff`: rows `1001`, `00ff`,
`0002`, `ff00`; delivered `1001`, `1100`, `1102`, `1002`, that is `01 10 00 11 02 11 02 10`
(DERIVED).

A decoder can keep the history as decoded and apply the addition on the way out, with the previous
delivered row and a carry as state.

## 11. Window

A match reaches at most the window size of the header back. The original decoder keeps at least
256 KiB whatever the header says, so distances up to the larger of the two decode there;
streams from its encoder stay within the header value. A decoder should accept distances up
to the larger of the two that lie within the output so far (DECISION).

Original limits, which valid streams obey: match length ≤ 2 × window size, N × R ≤ 2 × window size.

## 12. Worked examples

All give `abracadabra`; no matches occur, as the only candidate is shorter than min.

**Byte coder** (`tor-abra-byte`): `01 04 00001000` header (min 4, window 1 MiB); `0000c000`
flag word: items 0..10 are 0, item 11 is 3; the 11 literals; `ff 3f`: distance bits
24..31 = `3f`; `fe`: long length; `ffff3f` and `fb`: length value `3FFFFF` × 256 + `FB` =
`3FFFFFFB`, plus 4 = `3FFFFFFF`; `ffffff` distance low part. End.

**Bit coder** (`tor-abra-bit`): `02 04 00002000 61 c4 c8 09 33 26 0c 99 30 62 e4 84 f9 2f ee ff ff ff ff 3b fd`.
The first 9 bits are the value `061`. The twelfth item is 9 bits (length code 7, distance code
31), then 30 bits (length `3FFFFFFB`, that is 281 + extra), then 30 bits.

**Huffman** (`tor-abra-huf`): `03 04 00004000 ce 3a e7 9e b3 ce 3b eb 82 b3 ce b9 e7 ac 6a 66 ff ff df ff df e9 07`.
The first byte `ce` gives bits 0,1,1,1,0,0,1,1 and the next two 0,1: `a`. After eleven symbols: symbol
831 (010101011), length extra 1,073,741,516 in 30 bits (307 + extra = v; v − 4 + 4 = `3FFFFFFF`),
distance extra 1,062,141,950 in 30 bits (base 11,599,872 + extra + 1 = `3FFFFFFF`).

**Arithmetic** (`tor-abra-ari`): `04 02 00000001 00 1e 59 8d df dc 2d 03 59 7f 98 92 6d 81 1f b6 b9 d3 2e ff ff 90 49 7d e8 00 00`.

| Item | v | Interval | Range after | Code after | Bytes read after header |
|---|--:|---|---|---|--:|
| start | | | `ffffffff` | `1e598ddf` | 5 |
| `a` | 1942 | 1940..1960 | `4fffec00` | `099573dc` | 6 |
| `b` | 1962 | 1960..1980 | `18ffec00` | `037b842d` | 7 |
| `r` | 2282 | 2280..2300 | `07cfec00` | `00ed1503` | 8 |
| `a` | 1942 | 1940..1960 | `0270ec00` | `004b9759` | 9 |
| `c` | 1982 | 1980..2000 | `c33c0000` | `17257f98` | 11 |
| `a` | 1942 | 1940..1960 | `3d02c000` | `0774d892` | 12 |
| `d` | 2002 | 2000..2020 | `1310dc00` | `0242a26d` | 13 |
| `a` | 1942 | 1940..1960 | `05f53c00` | `00b6b181` | 14 |
| `b` | 1962 | 1960..1980 | `01dc9000` | `0042611f` | 15 |
| `r` | 2282 | 2280..2300 | `94e80000` | `11cfb6b9` | 17 |
| `a` | 1959 | 1940..1960 | `2e888000` | `2dfe39d3` | 18 |
| symbol 831 | 16193 | 16175..16194 | `0dd08600` | `0daf952e` | 19 |
| length bits 0..14 | 32462 | width 1 | `1ba10000` | `1ba0ffff` | 21 |
| length bits 15..29 | 32767 | width 1 | `37420000` | `37419049` | 23 |
| distance bits 0..14 | 32766 | width 1 | `6e840000` | `6d517de8` | 25 |
| distance bits 15..29 | 32413 | width 1 | `dd080000` | `00000000` | 27 |

Length value = 307 + 32462 + 32767 × 32768 = 1,073,741,825; minus 4 plus 2 = `3FFFFFFF`.

## 13. Safety

With [`entropy.md`](entropy.md) section 5:

1. **The window field is untrusted** and can say 4 GiB from a 6-byte input. Cap it by a
   documented limit and allocate only as output grows.
2. Reject a match with distance 0, or beyond the output so far, or beyond the window; a repeated distance
   taken from the initial zeros is such a case. Only the exact pair of section 3 is the end;
   L = `3FFFFFFF` with another distance is corrupt, and so is any larger length. Compute lengths in 64
   bits.
3. **Lengths are huge by design**: one item of a few bytes can ask for 1 GiB. Apply the
   original limit (2 × window size) and the caller's output limit before copying, in pieces.
4. Tables: R ≥ 1, N × R ≤ 2 × window size, and a new table must not begin inside one that is still open
   (DECISION). A table that extends past the end item is corrupt (DECISION).
   Table items give no output: they consume input, but bound the number that wait.
5. Every bit and byte read is checked against the end of input. The bit coders may look ahead, but
   not *use* bits beyond the end.
6. A Huffman code can be longer than 32 bits only with counters that grow like Fibonacci numbers.
   Counters decay only when the stream asks, so hostile input can approach this: use a tree walk,
   or a table with a tree fallback, not a fixed-width code. Counters must be at least 32 bits wide.
7. A stream of symbols 832 alone rebuilds an 842-leaf tree for every 12 bits or so, without output. The
   cost is bounded by the input but high; count rebuilds as work.
8. The header's min is added to every length. Accept 0..255 as given, as nothing else depends on it
   (DECISION), but a zero-length match must still count as work.

## 14. Open points

- Row sizes 1 and 3, and more than 4, are possible in the original table routine but not expressible or not produced;
  1 and 3 follow the same rule (ASSUMED).
- Symbols 834..841 have no meaning in version 0.6 (FreeArc 0.67).
- Older Tornado versions back to the one bundled with an earlier FreeArc unpacker read the same
  bit stream (SOURCE only); the presets differ.

## 15. Clean-room feedback

Decisions taken in `src/formats/dos/freearc/tornado.rs`; all Tornado vectors decode:

- **Window cap**: headers above 1 GiB are refused. The ring buffer starts at 64 KiB and grows
  with the output up to max(window, 256 KiB), the reach of section 11. Match lengths are
  limited to twice that value.
- **Rebuild work (13 item 7)**: a rebuild costs 64 units of a credit that starts at 4,096 and
  gains one per decoded symbol; a stream that runs out is corrupt. No vector comes close.
