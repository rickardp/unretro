# FreeArc `tta`: lossless audio

Prose specification of the decoder. TTA is not a general entropy codec, but its adaptive Rice coder is the only other
entropy coder built into FreeArc 0.67 besides `ppmd`, `tor`, `grzip` and the LZMA family. Sources, evidence labels, method string syntax and
common requirements: [`entropy.md`](entropy.md). Everything without a label is SOURCE and VERIFIED. This is **not** the
`.tta` file format, though the filters are related.

## 1. Method string

`tta[:mN][:CHANNELS*BITS[f]][:oOFFSET][:s][:rN]`. **Nothing in it is needed to decode.** `mN`: level 1 to 3, default 3; `2*16`: channels and sample size, `f` for floating point;
`oN`: bytes before the first sample; `rN`: 1 = filter only, do not pack; `s`: skip the detection of a wave header. FreeArc's shorthands `wav` and `wavfast` are `tta`
and `tta:m1`.

## 2. Stream

Numbers are little-endian. 4 header bytes:

| Offset | Field |
|--:|---|
| 0 | level: 0 stored, 1 to 3 |
| 1 | flags: bit 0 floating point, bit 1 "raw" (filtered but not packed) |
| 2 | channels, C |
| 3 | sample size in bits; W = ceil(bits / 8) bytes, 1 to 4 |

**Level 0**: all bytes after the header are the output. Nothing else applies.

Otherwise: a 32-bit number and as many plain bytes, output first. Then blocks to the end of the data:

1. 32-bit number of output bytes, Y. The block has floor(Y / (C × W)) frames, T, and Y mod (C × W) trailing bytes.
2. Not raw: 32-bit packed size Z. **Z = 0: Y plain bytes follow**, and the block is done. Otherwise Z bytes hold the T values of the first signal,
   then those of the second and so on, in one bit stream (section 3) that continues from signal to signal without alignment.
   Raw: for each signal T signed 32-bit values.
3. The trailing bytes, plain.

The signals are the C channels; with floating point 2 × C: first the high parts of all channels, then the low parts. Integer data have W ≤ 3, floating point data W = 4; reject other combinations (DECISION).

Each value of a signal goes through the filters (section 4) and predictor (section 5), then the signals of a frame are combined (section 6).

## 3. Adaptive Rice code

Bits are read least significant bit of each byte first; a number has its first bit as least significant bit.

For each signal of a block: k0 = k1 = 10, s0 = s1 = 16,384. For each value:

1. Count 1 bits up to the first 0 bit, which is consumed: u. **If u = 50, u is replaced by the following 32 bits.** (u above 50 is corrupt, DECISION.)
2. u = 0: v = the next k0 bits. Otherwise w = (u − 1) × 2^k1 + the next k1 bits; s1 increases by w − (s1 >> 4); then, if k1 > 0 and s1 < 2^(k1 + 4), k1
   decreases by 1, else if s1 > 2^(k1 + 5), k1 increases by 1; and v = w + 2^k0 (k0 still the old one).
3. s0 increases by v − (s0 >> 4), and k0 adapts to s0 by the same rule.
4. The signed value: v odd: (v + 1) / 2; v even: −(v / 2).

All quantities are unsigned 32-bit.

## 4. Filters

Up to three filters in cascade, all with the same structure and different size. Order in which the **decoder** applies them, "order, shift, kind" each:

| Level | W | First | Second | Third |
|--:|--:|---|---|---|
| 1 | 1 | 8, 10, A | | |
| 1 | 2 | 8, 9, A | | |
| 1 | 3 | 8, 10, A | | |
| 1 | 4 | 8, 12, B | | |
| 2 | 1 | 16, 10, B | 8, 10, A | |
| 2 | 2 | 16, 9, B | 8, 11, A | |
| 2 | 3 | 16, 10, B | 8, 10, A | |
| 2 | 4 | 16, 12, B | | |
| 3 | 1 | 32, 11, B | 8, 10, A | |
| 3 | 2 | 16, 9, B | 32, 11, B | 8, 11, A |
| 3 | 3 | 16, 10, B | 32, 11, B | 8, 10, A |
| 3 | 4 | 32, 12, B | | |

A filter of order O has three rows of O signed 32-bit numbers, all 0 at the start of each signal in each block: weights q, history h and steps g; the last element is the newest. All arithmetic wraps
at 32 bits, and shifts of negative numbers round down. For an input x:

1. P = (2^(shift − 1) + sum of q[j] × h[j]) >> shift. The output is y = x + P.
2. If x > 0, each q[j] increases by g[j]; if x < 0, it decreases by g[j]; if x = 0, nothing changes. This uses g as it was before step 4.
3. h drops its oldest element and takes y as its newest. **Kind A only**: then, from the newest backward, the three elements before it are replaced one after the other: element −2 (the one before
   the newest) becomes newest − itself; element −3 becomes (the new element −2) − itself; element −4 becomes (the new element −3) − itself.
4. g drops its oldest element and takes a new one; then the four newest are set from the signs of the four newest in h: magnitude 4, 2, 2, 1 for elements −1, −2, −3, −4,
   sign + if the h element is ≥ 0, else −.

## 5. Predictor

After the last filter: value = y + ((prev × (2^e − 1)) >> e), prev being the previous value of this signal (0 at the start of the block), e = 4, 5, 5 for W = 1, 2, 3. For W = 4: value = y + prev. The result is `prev` for the next one.

## 6. Combining the signals of a frame

**Integer.** With C ≥ 2: the last channel increases by half of the one before it, rounded **toward zero**. Then for j from the last channel down to the second: channel j − 1 becomes channel j − channel j − 1
(each time with the new channel j). For W = 1 add 128. Output the W low bytes of each channel, channels in order.

**Floating point.** For channel j with high part a and low part b: let r be the low 16 bits of |b| − 1 **in reversed bit order**. The sample is the 32-bit number ((a + `3F80`) << 16) OR r OR
(the sign bit of b, bit 31).

## 7. Example

`tta-stereo16` starts `03 00 02 10`: level 3, integer, 2 channels, 16 bits; `00 00 00 00`: no plain bytes; `73 17 00 00`: Y = 6,003, so 1,500 frames and 3 trailing bytes;
`3f 0a 00 00`: Z = 2,623; then the bit stream. `tta-float` starts `03 01 02 20`.

The Rice parameters start at 10, so with the first bytes `7c d2 00`: the first bit is 0, u = 0, v = the next 10 bits = 318, even, so the first value is −159.

## 8. Safety

With [`entropy.md`](entropy.md) section 5:

1. Reject level above 3, flags above 3, C = 0, W outside 1 to 4 and the combinations of section 2.
2. Y is untrusted; T values per signal are needed at once. In a packed block each value takes at least one bit, so T × (number of signals) ≤ 8 × Z must hold: check before allocating. For raw blocks 4 × T × signals ≤ the rest of the input.
3. Compute shifts and sums of section 3 so that no k can reach 32; with 32-bit s0 and s1 the rule itself stops k at 27. u after the escape is a free 32-bit number: (u − 1) × 2^k1 wraps.
4. All sums wrap; no overflow traps.
5. A block with Y = 0 is corrupt (DECISION).

## 9. Open points

- Raw mode with several channels, level 2 with 2, 3 or 4 bytes, and 12-bit samples were decoded in tests but have no vector.

## 10. Clean-room feedback

Decisions taken in `src/formats/dos/freearc/tta.rs`; all TTA vectors decode:

- Empty input is an empty stream, as the original writes nothing for no data. Section 2 does
  not say so.
- Y is capped at 256 MiB per block.
- After the last value of a packed block, only the bits of a partial final byte may remain;
  a whole unused byte inside Z is corrupt.
