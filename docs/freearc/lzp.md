# FreeArc `lzp`: LZP preprocessor

Prose specification of the decoder. Sources, evidence labels, method string syntax and common
requirements: [`entropy.md`](entropy.md). Everything without a label is SOURCE and
VERIFIED. This codec only removes long repetitions and is normally followed by `ppmd` or `grzip` in the
chain. It is **not** the LZP stage inside `grzip` ([`grzip.md`](grzip.md) section 8).

## 1. Method string

`lzp[:BLOCK[:N%]][:MIN][:hN][:dSIZE][:sN]`, canonical for example `lzp:8mb:64:h18`,
`lzp:1mb:33:h10:d1kb:s5`. **The parameters marked "yes" are needed to decode; the stream does not contain them.**

| Parameter | Name below | Default | Needed |
|---|---|---|---|
| `bSIZE`, or a bare value that is neither an integer nor a percentage | block size | 8 MiB | as an output limit |
| a bare integer; `lN` selects the old format, section 3.3 | minimum match m | 64 | yes |
| `hN` | hash bits h | 18 | yes |
| `dSIZE` | barrier B | 2,147,483,647 | yes |
| `sN` | short minimum m' | 32 | yes |
| `N%` | store the block unless it shrinks to N percent | 100% | no |

## 2. Stream

Blocks up to the end of the data (empty data: empty stream). Each starts with a signed 32-bit little-endian number z:

- z < 0: −z plain bytes follow.
- z > 0: a compressed block of z bytes follows (section 3).
- z = 0 is corrupt (DECISION).

Blocks are independent, and each gives at most "block size" bytes. The encoder stores blocks shorter than 32 bytes.

## 3. Compressed block

The z bytes are read **from both ends**: literals and flags from the front, match lengths from the back.

### 3.1 State

- The output of this block. Its first **12** bytes are the first 12 bytes of the block, copied.
- The front pointer, at 12, and the back pointer, at z (one past the last byte). "Take a byte from the back" means: decrease the back
  pointer by 1 and read there.
- A table of 2^h output positions (relative to the start of the block's output), **all 5 at the start**.
- An interval N1 and a countdown N2, both 1.

**Hash at output position i** (i ≥ 5): c = the four output bytes that end just before i, as a little-endian 32-bit number (so the newest byte is
the most significant); e = the same for position i − 1. The slot is (c + 5 × (c rotated right by 17 bits) + 3 × e) modulo 2^h, additions modulo 2^32.

### 3.2 One item

Let i be the current output position.

1. Compute c and the slot at i; let p be the slot's content.
2. Decrease N2 by 1. If it is now 0, store i in the slot and set N2 = N1.
3. Take the byte b from the front.
4. If b ≠ `B5`, it is a literal.
5. If b = `B5` and the four output bytes that end just before p differ from the four that end just before i, it is a literal.
6. Otherwise take a byte f from the back. If f = 255, the item is the literal `B5`.
7. Otherwise it is a match:
   - store i in the slot (again, if step 2 did);
   - distance = i − p. If distance > (N1 + 1) × 2^h and N1 < 7, N1 increases by 1;
   - the length starts at m' if distance > B, else at m, minus 1. As long as the length byte (f first) is 0, add 254 and take
     the next byte from the back; then add the first byte that is not 0 (255 is an ordinary value here, though the encoder never writes it);
   - copy that many bytes from p, one at a time in ascending order. **Before copying byte number j (from 0), if j > 0 and j is a multiple of
     2 × N1 + 1**, compute the slot at the output position reached and store that position in it.
   - N2 is not changed.

The block is finished when, after an item, the front pointer is at or beyond the back pointer. (At least one item is decoded.) They must
be equal then; crossing is corrupt (DECISION).

Note that step 7 uses the new N1 for the copy, and step 2 the old one.

### 3.3 The format before 0.31

TESTED: worked out from archives that FreeArc 0.24 wrote from known contents; no source was read. Its
strings always give the minimum match as `lN` (`lzp:8mb:l4:h13`); 0.36 and later write a bare number. DECISION: `l` selects
this format, as nothing else in an archive tells them apart. Section 2 is unchanged. Differences from 3.1 and 3.2:

- Only the first **4** bytes are copied, and the front pointer starts at 4.
- The slot is (c + 5 × (c shifted right by 15 bits)) modulo 2^h. e is not used.
- An unused slot never matches, so an escape byte `B5` met there is a literal without a byte at the back. This
  matters only for the fifth byte of a block.
- N1 stays 1 for literals: each item's position is stored. Inside a match every position whose j is a multiple of **5** is
  stored, at any distance.
- There is no barrier and no short minimum.

Example (`lzp-old-escape`): `61 62 63 64` copied, `B5` literal, then 20 + 4 literals, `B5` with the length bytes `41 00 00` read
backwards: 4 − 1 + 254 + 254 + 65 = 576.

## 4. Worked examples

**Stored** (`lzp-stored`): `60 f0 ff ff` = −4,000, then 4,000 bytes. `abracadabra` with any parameters is
`f5 ff ff ff 61 62 72 61 63 61 64 61 62 72 61`.

**Compressed** (`lzp-text`, m = 5, h = 12): starts `08 15 00 00`, z = 5,384. The 12 copied bytes are `69 79 6d 66 6c 66 79 20 65 63 70 75`
(`iymflfy ecpu`), then come literals `6d 6e 70 72 20 ...`. The block ends `... 02 02 02 01 02 02 01 02 01 01`: the first match has the last
byte, 1, and so the length 5 − 1 + 1 = 5; the second again 5; the third (2) 6.

**Lengths** (DERIVED), m = 64: a length of 64 is the byte 1; 317 the byte 254; 318 is the bytes 0, 1 (in the order taken, so
`01 00` in the file).

## 5. Safety

With [`entropy.md`](entropy.md) section 5:

1. **The parameters come from an untrusted string.** Limit h (DECISION: 1 to 24), require m ≥ 1 and m' ≥ 1, block size within the implementation's limit.
   The table costs 2^h entries per block, so many tiny blocks with a large h are expensive: a 17-byte block can force clearing 2^h entries.
   Count that as work, or clear only what was used.
2. z: |z| within the remaining input; for z > 0 at least 13.
3. Before each read from the front or the back, check that the pointers have not met. A run of 0 length bytes is bounded only by this.
4. The output of a block must not exceed the block size, checked before each copy. Compute lengths in 64 bits; do not trust that p < i, though the table only ever
   holds earlier positions (or 5).
5. A match of length 0 is impossible with the minimums above.

## 6. Open points

- The `N%` parameter, positions and defaults: SOURCE. All vectors have 100%.
- Blocks above 8 MiB were not tested.

## 7. Clean-room feedback

`src/formats/dos/freearc/lzp.rs` refuses block sizes above 512 MiB (the limit of 5 item 1) and
clears only the table entries a block used, by stamping them with a block generation. All LZP
vectors decode.
