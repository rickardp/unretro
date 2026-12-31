# StuffIt X method 0: Brimstone

A PPMd coder, the family's variant G ("PPMd var.G") with changed start values,
another range-coder limit and a simpler memory allocator. Every StuffIt X
catalog of the older versions uses it, so it is required for listing.

Terms, evidence labels, end-of-data rules and **range decoder A** are in
`codecs.md` sections 1 and 2.1. The rules below are VERIFIED together, on the
streams counted in `codecs.md` section 13. The model is one mechanism: a single wrong
constant destroys everything after it.

It is **not** the variant H of RAR and 7-Zip (`docs/rar/rar29-ppmd.md`): binary
contexts, estimators, frequency updates, successor handling and memory all
differ. Do not adapt that code by changing constants.

## 1. Stream

| Bytes | Contents |
|---|---|
| 1 | e: the model memory has 2^e bytes. 16, 20, 23 and 24 seen |
| 1 | M: maximum order. 16 (catalogs) and 8 (data) seen |
| … | range decoder A data |

DECISION: M below 2 is corrupt (order 1 cannot be coded by this model; the first
symbol already breaks it). e below 12 is corrupt. e above 28 is refused as too large.
Between 12 and 15 nothing real is known, but the rules work.

The stream ends with an escape out of the lowest context (section 5.4). It is the last
thing coded.

## 2. Data

### 2.1 States

A **state** is a byte (symbol), a frequency (8 bits) and a successor (a context,
or none).

### 2.2 Contexts

A context has a suffix (another context, or none for the root), and is of one of
three kinds:

- **Binary**: exactly one state, stored inside the context.
- **Full**: n states, 2 to 256, in a separate array, and a total T (16 bits).
  T is not simply the sum of the frequencies; it includes the escape share.
- **Raw**: a placeholder that was created but not finished. It has an inner
  state whose symbol and successor get filled, but no suffix yet.

A context is identified by its address in the model memory. Only equality of
addresses matters, and whether there is one.

### 2.3 Other variables

| Name | Meaning |
|---|---|
| M | maximum order |
| CUR | the context in which decoding stands |
| START | the context in which the present symbol began |
| TIP | the newest raw context, or the last one that was |
| D | drop: how many orders CUR is below the maximum |
| HIT | 1 if the last symbol step succeeded in the likely way, else 0 (section 5) |
| INIT | escape share for a context that stops being binary |
| BIN | 128 × 16 numbers of 16 bits |
| EST | 43 × 8 estimators: sum (16 bits), shift, countdown |
| MASK | the set of symbols excluded while the present symbol is decoded |
| LM | number of states of the context last escaped from |

## 3. Model memory

The memory matters because the model **restarts when it is full**: the decoder must
run out at the same allocation as the encoder.

### 3.1 Units and arena

The arena has A = floor(2^e / 12) units of 12 bytes. Each binary, full or raw
context takes one unit. An array of n states takes ceil(n / 2) units.

Two borders, both in units: LO, first 0, grows upward; HI, first A, shrinks
downward. Blocks come from LO, contexts from HI.

There is no text area and no merging of free blocks. (Differences from the other
variants of the family.)

### 3.2 Block sizes

A block has one of 38 sizes:

1, 2, 3, 4, 6, 8, 10, 12, 15, 18, 21, 24, then 28, 32, 36, … 128 in steps of 4.

A request for k units (1 to 128) gets the smallest size that is at least k. For
every size there is a list of free blocks, used last in, first out. All empty at
the start.

### 3.3 Operations

**Block of k units**, size s:

1. If the list of s has a block, take the latest.
2. Else, if LO + s ≤ HI, take the block at LO and add s to LO.
3. Else go through the larger sizes in ascending order. Take the latest block of the
   first non-empty list and **split** it: the first s units are the result.
4. Else the allocation fails.

**Split** a block of size S, keeping s: the rest, q = S − s units, starts right after the
kept part. If q is a size, put it in that list. Otherwise let c be the largest size below
q: put the first c units of the rest in the list of c, then the last q − c units (1, 2 or
3, always a size) in theirs.

**Context**: if HI > LO, take one unit off HI. Otherwise as a block of 1 unit.
(So a freed unit is not used for a context while a gap is left.)

**Grow** an array from k to k + 1 units: if both have the same size, nothing.
Otherwise get a block for k + 1 (may fail), copy the old contents, put the old block in its
list. In this order.

**Shrink** from k to k' units: if both have the same size, nothing. Otherwise, if the list
of the new size has a block: take it, copy, and put the old block in its list.
Else split the old block in place.

**Release** a block of k units: put it in the list of its size.

### 3.4 Failure

If an allocation fails anywhere in section 6, the update is given up at that point and the
model is **restarted** (section 4). The symbol just decoded is still valid and output. The
range decoder is not touched. If a restart itself fails (arena too small for M), the
stream is corrupt.

Free choice of the implementer: real addresses, unit numbers, or 32-bit offsets.
A fast decoder needs 2^e bytes plus tables. Contexts must still be told apart from
"none".

### 3.5 Allocator example

Arena of 20 units, positions in units:

| Operation | Result | LO | HI | Free lists after (size: positions, latest first) |
|---|---|---:|---:|---|
| context | 19 | 0 | 19 | none |
| block of 5 units (size 6) | 0 | 6 | 19 | none |
| block of 1 | 6 | 7 | 19 | none |
| block of 2 | 7 | 9 | 19 | none |
| grow 7 from 2 to 3 units | 9 | 12 | 19 | 2: 7 |
| grow 9 from 3 to 4 units | 12 | 16 | 19 | 2: 7, 3: 9 |
| release 6 (1 unit) |  | 16 | 19 | 1: 6, 2: 7, 3: 9 |
| context | 18 | 16 | 18 | 1: 6, 2: 7, 3: 9 |
| block of 4 | fails | 16 | 18 | 1: 6, 2: 7, 3: 9 |
| block of 2 | 7 | 16 | 18 | 1: 6, 3: 9 |
| shrink 0 from 6 to 1 unit (moves) | 6 | 16 | 18 | 3: 9, 6: 0 |
| block of 1 | 16 | 17 | 18 | 3: 9, 6: 0 |
| block of 3 | 9 | 17 | 18 | 6: 0 |
| shrink 12 from 4 to 1 unit (splits) | 12 | 17 | 18 | 3: 13, 6: 0 |
| block of 2 (splits 3) | 13 | 17 | 18 | 1: 15, 6: 0 |
| context | 17 | 17 | 17 | 1: 15, 6: 0 |
| context | 15 | 17 | 17 | 6: 0 |
| context | 0 | 17 | 17 | 1: 5, 4: 1 |
| context | 5 | 17 | 17 | 4: 1 |

## 4. Start and restart

1. Empty all lists, LO = 0, HI = A. MASK empty. HIT = 0. D = 1.
2. Root: allocate a context, then a block of 128 units for 256 states. State i has symbol
   i, no successor, frequency **2 for i below 128, else 1**. T = **385**. (The sum
   is 384, so the escape share is 1.) No suffix.
3. A chain of M contexts. Let s be the root's state 0. For i = 1 to M: allocate a context whose
   suffix is the previous one (first the root), and make it the successor of s. For i < M the
   new context is binary with symbol 0 and frequency 1, and s becomes that inner state.
   The M-th one is raw.
4. TIP is the M-th context. CUR = START = its suffix, the (M − 1)-th.
5. BIN[r][c] = 16384 − floor(K[c] / (r + 2)) for r = 0 to 127, with K (hexadecimal):

| c | 0 | 1 | 2 | 3 | 4 | 5 | 6 | 7 |
|---|---|---|---|---|---|---|---|---|
| K | 3CDD | 1F3F | 59BF | 48F3 | 5FFB | 5545 | 63D1 | 5D9D |

| c | 8 | 9 | 10 | 11 | 12 | 13 | 14 | 15 |
|---|---|---|---|---|---|---|---|---|
| K | 64A1 | 5ABC | 6632 | 6051 | 68F6 | 549B | 6BCA | 3AB0 |

6. EST[r][c]: sum = (4 r + 10) × 8, shift = 3, countdown = 3, for r = 0 to 42, all c.

INIT needs no start value: it is always set before use.

Differences from plain variant G: there all 256 frequencies are 1 and T is 257, the lower
limit of the range decoder is 2^15 instead of 2^16, and an extra memory reserve exists.

## 5. Decoding a symbol

MASK is empty at the start of each symbol.

### 5.1 Outline

1. If CUR is binary do 5.2, else 5.3. If a state was found, go to 4.
2. After an escape: add 1 to D and set CUR to its suffix. If there is none, **this is the end
   of the data**. If CUR has exactly LM states, repeat this step (every one of its symbols
   is already excluded).
3. Do 5.4 in CUR. Not found: back to 2.
4. The symbol is the found state's. If D = 0 and the state's successor is a context that is
   not raw: CUR = START = the successor. Otherwise do the update of section 6. Then empty
   MASK.

If D = 0 and the state has no successor, the stream is corrupt.

### 5.2 Binary context

One state with frequency F. Let N be the number of states of CUR's **suffix** (1 if that is
binary).

Entry: BIN[F − 1][HIT + c], where c depends on N:

| N | 1 | 2 | 3 | 4 | 5 | 6 | 7 to 50 | 51 to 256 |
|---|---|---|---|---|---|---|---|---|
| c | 0 | 2 | 4 | 6 | 8 | 10 | 12 | 14 |

HIT is the value before this step. Let P be the entry, g = floor((P + 32) / 128). Get the slot
for a total of 16,384.

- Slot < P: take [0, P). Found. HIT = 1. If F is below 128, add 1 to F. The entry
  becomes P + 128 − g.
- Otherwise: take [P, 16384). Escape. HIT = 0. LM = 1. MASK gets the symbol. The entry
  becomes P − g; then INIT is taken from this table with index floor(entry / 1024):

| Index | 0 | 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8 | 9 | 10 | 11 | 12 | 13 | 14 | 15 |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| INIT | 25 | 14 | 9 | 7 | 5 | 5 | 4 | 4 | 4 | 3 | 3 | 3 | 2 | 2 | 2 | 2 |

### 5.3 Full context, nothing excluded

The total is T. The states' intervals follow each other in array order, each as wide as its
frequency; the escape has the rest up to T.

- **State 0**, frequency F: take [0, F). HIT = 1 if 2 F > T, else 0. Add 4 to its frequency
  and 4 to T. If the frequency is now above 124, rescale (5.5).
- **State i > 0**: take its interval. HIT = 0. Add 4 to its frequency and to T. If its
  frequency is now larger than that of state i − 1, exchange the two; and then, if it is
  above 124, rescale.
- **Escape**: take [sum, T). HIT = 0. LM = number of states. MASK gets all its symbols.

### 5.4 Full context with excluded symbols

Let n be the number of states of CUR, d = n − LM the number not in MASK. (It must be so; if it
is not, the stream is corrupt.)

**Escape share E.** If n = 256: E = 1, no estimator. Otherwise the estimator EST[r][c]:

- r from g = d − 1: g for g < 4; 4 + (g − 4) / 2 for g < 12; 8 + (g − 12) / 4 for
  g < 44; else 16 + (g − 44) / 8; all truncated.
- c is the sum of: 1 if d < N − n, N being the number of states of CUR's suffix; 2 if
  T < 11 n; 4 if LM > d.

m = floor(sum / 2^shift). Subtract m from the sum. E = m modulo 1024; if that is 0, E = 1.

The total is E plus the sum Q of the frequencies of the states not in MASK, whose intervals come
first, in array order.

- **State found**: take its interval. If there is an estimator and its shift is below 7: take
  1 from its countdown; if that gives 0, double the sum (16 bits), set the countdown to
  3 × 2^shift with the old shift, and add 1 to the shift. Then add 4 to the state's frequency
  and to T. If the frequency is above 124, rescale. The array order is not changed
  otherwise. HIT stays 0.
- **Escape**: take [Q, Q + E). LM = n. Add the total Q + E to the estimator's sum (16 bits).
  MASK gets the d symbols.

An escape here in the root is the end of data as well.

### 5.5 Rescaling a full context

n states, f the found state. Let a = 1 if D is not 0, else 0.

1. Add 4 to f's frequency (not to T). Set R = T + 4.
2. For each state in array order: subtract its frequency from R; the frequency becomes
   (frequency + a) / 2, truncated. If it is now larger than the state before it, move it up
   past every state with a strictly smaller frequency; the ones passed shift down by one.
   (Insertion sort, stable, falling.)
3. Let V be the sum of the new frequencies.
4. If the last state has frequency 0: let z be the number of zeros at the end. Add z to R,
   drop those states. Then:
   - **One state left**: repeat, at least once: its frequency becomes (frequency + 1) / 2, R
     becomes R / 2; until R is 1 or less. Release the array (size by the old n). The context
     is binary now, with this state inside. Done; T no longer exists. The found state is
     the inner one.
   - Otherwise shrink the array to its new number of units.
5. T = V + (R + 1) / 2. The found state is now the first.

## 6. Update

The found state f has symbol s, frequency F and successor S' **as they are now**, after
5.2 to 5.5. Keep a copy: F and S' below mean the copy. X is a state or nothing, at first
nothing.

### 6.1 Credit the suffix

Only if F < 31 and CUR has a suffix Y:

- Y full: find the state with symbol s; it is X. If it is not the first and its frequency is
  **not smaller** than that of the state before it, exchange the two (X moves with it). Then
  if its frequency is below 108, add 2 to it and 2 to Y's T.
- Y binary: X is its state. If its frequency is below 32, add 1.

### 6.2 Which case

- **D = 0** (then S' is raw): build the chain (6.4) with *start mode* "skip two" and no X. Then
  CUR = START = the successor f has now. The update is finished.
- Otherwise subtract 1 from D.
  - D is now 0: S = S' (corrupt if there is none). The start mode is "skip found".
  - Else S = a newly allocated context, raw, without suffix. The start mode is "all".

If TIP is raw: its inner state gets the symbol s and the successor S.

### 6.3 Add the symbol to the contexts that escaped

Let n1 be the number of states of CUR (1 if binary), T1 its T. s0 = T1 − n1 − (F − 1).

Go from START along the suffixes until CUR, CUR excluded. (If START is CUR, nothing happens
here. If it is not, CUR is always full, so T1 exists.) For each context Z, with n states:

1. Make room:
   - n > 1: if n is even, grow the array from n / 2 to n / 2 + 1 units. If 4 n ≤ n1 **and**
     T ≤ 8 n, add 2 to T. Then if 2 n < n1, add 1 to T.
   - n = 1: allocate a block of 1 unit and move the inner state there. Its frequency
     doubles if it is below 30, else it becomes 120. T = that frequency + INIT + (1 if n1 > 3).
2. With this T: p = 2 F (T + 6) and w = s0 + T. The new state's frequency:

| Condition, first that holds | Frequency | Add to T |
|---|---:|---:|
| p ≥ 15 w | 7 | 7 |
| p ≥ 12 w | 6 | 6 |
| p ≥ 9 w | 5 | 5 |
| p ≥ 6 w | 4 | 4 |
| p ≥ 4 w | 3 | 3 |
| p > w | 2 | 3 |
| otherwise | 1 | 3 |

3. Append a state with symbol s, that frequency, successor S. Z has n + 1 states.

Then:

- S' exists: if it is raw, build the chain (6.4) with the start mode from 6.2 and X. In any case
  CUR = the successor f has **now**.
- S' does not exist: f's successor becomes S. Add 1 to D. CUR stays.

Finally START = CUR, TIP = S.

### 6.4 Build the chain

Turns the raw context U = f's successor into real contexts for all orders between.
The result is a list of states whose successors must be replaced, and a base context Z.

Start with Z = CUR.

1. Mode "all": put f in the list. If Z has no suffix, go to 5.
   Mode "skip two": Z = its suffix. Mode "skip found": nothing.
2. If X is given: Z = its suffix. If X's successor is not U: Z = X's successor, go to 5. Else
   put X in the list; if Z has no suffix, go to 5.
3. Z = its suffix (corrupt if none). Find the state with symbol s in Z (it is always there).
   If its successor is not U: Z = that successor, go to 5. Else put it in the list.
4. If Z has a suffix, repeat 3.
5. Let u be the symbol of U's inner state. The new inner state has u's symbol and
   U's inner successor, and this frequency:
   - Z binary: the frequency of its state.
   - Z full: let h be the frequency of its state with symbol u, minus 1, and
     w = T − n − h (n states, T its total; w is above 0). If 2 h ≤ w: 2 if 5 h > w, else 1.
     Otherwise 1 + (2 h + 3 w − 1) / (2 w), truncated.
   Store that frequency in U's inner state too.
6. Go through the list **from the last to the first**: allocate a context, binary, suffix Z, with a
   copy of the new inner state. It becomes the successor of the listed state, and the new Z.
7. If D is 0: U becomes binary (its inner state is ready), with the suffix Z.

Z must not be raw in step 5, else the stream is corrupt.

"D" in step 7 is its value after 6.2.

## 7. Requirements for hostile input

- Contexts and states are found by following stored links. With the rules above a corrupt
  stream cannot make a link invalid, but it can lead to states the encoder never reaches. Check:
  symbol not found in a suffix context (6.1, 6.4), missing suffix or successor, raw context where a
  finished one is needed, n above 256, w = 0, d < 1, more than 255 list entries. All are corrupt.
- Slot ≥ total is corrupt.
- Memory: up to 2^e bytes. LO and HI grow from both ends, so a lazily grown buffer
  must grow in two parts. Apply the caller's memory limit before allocating.
- The first restart touches 128 + M + 1 units only. Zero-filling 2^e bytes per stream is
  a cost worth avoiding: an archive can contain thousands of small streams.
- The output of a few bytes can be unlimited: apply the output limit per symbol.
- All loops inside one symbol are bounded by M and 256.

## 8. Worked example

`abracadabra` with e = 20, M = 8: `14 08 C3 A0 A6 85 C7 9D F3 17 5A 9C 48 00`.

Start: CUR is the binary context of order 7 (symbol 0, frequency 1), D = 1, CODE =
`C3A0A685`. BIN[0][0] = 16384 − 15581 / 2 = 8594 (`2192`).

| # | Total | Slot | Taken | LOW before | Meaning |
|---:|---:|---:|---|---|---|
| 1 | 16384 | 12520 | 8594–16384 | `00000000` | order 7, binary: escape, symbol 0 excluded; the entry becomes 8527. Orders 6 to 1 have one state each, all excluded; skipped |
| 2 | 384 | 193 | 192–194 | `8647DE6E` | root, 256 states, E = 1: 1 + 385 − 2 = 384; `a`. All 7 binary contexts get `a` added |
| 3 | 389 | 201 | 200–202 | `4C7CEE00` | root, nothing excluded: `b` (`a` has frequency 6 now, T = 389) |
| 4 | 393 | 236 | 236–238 | `255F6000` | root: `r` |
| 5 | 397 | 197 | 194–200 | `A5FAEE40` | root: `a`, frequency 6 |
| 6 | 16384 | 9746 | 2587–16384 | `83459400` | order 1, binary: escape |

The remaining steps, as total, slot, taken: 395, 204, 204–206 (`c`); 405, 198, 192–202 (`a`);
15, 9, 4–15 (escape); 393, 208, 208–210 (`d`); 409, 190, 190–204 (`a`); 24, 0, 0–2 (`b`); then
three binary hits and misses 16384: 6442 in 0–8527 (`r`), 12379 in 0–12385 (`a`), 16377 in
12416–16384 (escape); 22, 21, 8–22 (escape); 399, 398, 398–399 (escape from the root: end).

## 9. Observed implementation gaps

Of the reference (`codecs.md` section 15), not to be imitated:

- Orders 0 and 1 are accepted. Order 0 loops until memory runs out, order 1 stops with an error at the
  first symbol.
- When a full context's escape is decoded in 5.3 while no state had ever been found, the step
  returns without taking the interval. This can only be met by a broken stream.
- A slot beyond the total counts as an escape.
- The memory of 2^31 bytes (e = 31) becomes a negative size.
- For a binary CUR in 6.3, T would be read from the bytes of the inner state. This does not happen in valid
  streams (never in the survey); the case is excluded above.
