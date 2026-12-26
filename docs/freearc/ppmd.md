# FreeArc `ppmd`: PPMd variant I with model restoration

Prose specification for clean-room implementation of the decoder. It is written as a
**difference to [`../rar/rar29-ppmd.md`](../rar/rar29-ppmd.md)**, which specifies PPMd
variant H; "H §n" below means section n of that document. Sources, evidence labels, method
string syntax and requirements shared by all FreeArc codecs are in
[`entropy.md`](entropy.md). Everything without a label is SOURCE and VERIFIED.

Contents: 1 method string; 2 stream; 3 what is identical; 4 context flags; 5 tables;
6 decoding a symbol; 7 updating; 8 memory; 9 restoration; 10 frozen model; 11 worked
example; 12 restoration checkpoints; 13 safety; 14 open points.

## 1. Method string

`ppmd:ORDER:MEMORY[:r|:r2][:cSIZE]`, for example `ppmd:10:48mb`.

| Parameter | Forms | Default | Needed to decode |
|---|---|---|---|
| maximum order M | `oN`, or a bare integer | 10 | yes |
| model memory A, in **bytes** | `mSIZE`, `memSIZE`, or a bare value that is not a plain integer | 48 MiB | yes, exactly |
| restoration method | `r` (= 1), `rN` | 0 | yes |
| chunk | `cSIZE` | 0 | no |

Restoration methods: 0 restart, 1 cut off (`r`), 2 freeze (`r2`). Reject others
(DECISION). Accept M from 2 to 128 and A from 2,048 bytes to an implementation limit
(DECISION). A need not be a multiple of anything: `3000b` is valid and exercised by a
vector. Nothing in the stream repeats these values, so a wrong value cannot be detected
except by failure or by the archive's checksum.

FreeArc shorthands expand to chains with this codec, among them `ppmd:12:192m`,
`ppmd:16:384m` and `dict:...+lzp:64m:65:d1m:s16:h20:90%+ppmd:8:96m`.

## 2. Stream

The packed data is one range-coded stream with **no header at all**. The first four bytes
are the initial code value (H §4.2). One stream covers a whole solid block.

**End of data.** The end is an escape from the order-0 context, which has 256 states and so
can never need one. In H §8.1 step 3 "the root has no suffix" is corrupt input; **here it is
the end marker**. After the normalisation that follows the escape, the decoder has
consumed exactly the whole stream; bytes left over, or an end of input before the marker, are
corrupt (DECISION; the original program feeds `FF` bytes past the end and carries on). Empty
data packs to 5 bytes, `ff 00 ff 00 00`.

This is the same model as ZIP method 98 ("PPMd version I, revision 1"), without that
method's 2-byte parameter header.

## 3. What is identical to variant H

- The range decoder, H §4, without exception.
- States, contexts, totals, suffix links, D, R, R0, S, E, the masked set: H §5, except for
  the additions of section 4 and that **the "previous symbol" L does not exist**.
- Units, the division of the arena (H §6.1, with A as given in bytes; US is then not
  always a multiple of 12), the text area, the size classes, allocation, the slow path,
  the split rule, growing, shrinking and releasing: H §6.2 to §6.6, **except the merge
  countdown and the merge pass** (section 8 here).
- The model start, H §7, except the two tables (section 5 here).
- The outline of decoding (H §8.1), the short cut (H §9.1), the credit to the suffix context
  (H §9.2).

A model that never fills its memory needs sections 4 to 7 only.

## 4. Context flags

Every context carries a flags value, the sum of independent parts:

| Part | Meaning |
|--:|---|
| 16 | the symbol that leads from the suffix context to this one is ≥ 64 |
| 8 | some state of this context has a symbol ≥ 64 |
| 4 | the context has been rescaled or halved (section 6.4, 9.4) |

They are maintained like this, and only like this:

- A context created by section 7.3: 16 according to the found symbol s; 8 according to the
  single symbol of the new context; 4 clear.
- Appending a state sets part 8 if the new symbol is ≥ 64, and otherwise leaves it.
- A context that turns binary: part 16 is kept, part 8 is computed from the remaining
  symbol, part 4 is cleared.
- Rescaling: section 6.4. Refreshing: section 9.4.
- The root starts with 0; its flags are never used in a decision.

## 5. Tables

### 5.1 The quantiser

Q maps 0..259 to small numbers: Q(0) = 0, Q(1) = 1, Q(2) = 2, Q(3) = 3, Q(4) = 4; after
that value 5 occurs once, 6 twice, 7 three times, and so on, value m occurring m − 4 times.
First index of each value:

| m | 5 | 6 | 7 | 8 | 9 | 10 | 11 | 12 | 13 | 14 | 15 | 16 | 17 | 18 | 19 | 20 | 21 | 22 | 23 | 24 | 25 | 26 | 27 |
|--|--|--|--|--|--|--|--|--|--|--|--|--|--|--|--|--|--|--|--|--|--|--|--|
| first | 5 | 6 | 8 | 11 | 15 | 20 | 26 | 33 | 41 | 50 | 60 | 71 | 83 | 96 | 110 | 125 | 141 | 158 | 176 | 195 | 215 | 236 | 258 |

### 5.2 The binary table

**25 rows** (H: 128) of 64 columns. The initial value is 16,384 − floor(B[c mod 8] / d(r)),
with the same eight B as H §7.2 and the row's divisor d(r):

| Row | 0 | 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8 | 9 | 10 | 11 | 12 | 13 | 14 | 15 | 16 | 17 | 18 | 19 | 20 | 21 | 22 | 23 | 24 |
|--|--|--|--|--|--|--|--|--|--|--|--|--|--|--|--|--|--|--|--|--|--|--|--|--|--|
| d | 2 | 3 | 4 | 5 | 6 | 7 | 9 | 12 | 16 | 21 | 27 | 34 | 42 | 51 | 61 | 72 | 84 | 97 | 111 | 126 | 142 | 159 | 177 | 196 | 216 |

Check values:

| Row | c=0 | c=1 | c=2 | c=3 | c=4 | c=5 | c=6 | c=7 |
|--:|--:|--:|--:|--:|--:|--:|--:|--:|
| 0 | 8594 | 12385 | 4897 | 7047 | 3504 | 4770 | 3303 | 4056 |
| 1 | 11191 | 13718 | 8726 | 10159 | 7797 | 8642 | 7664 | 8165 |
| 6 | 14653 | 15496 | 13832 | 14309 | 13522 | 13804 | 13478 | 13645 |
| 7 | 15086 | 15718 | 14470 | 14828 | 14238 | 14449 | 14204 | 14330 |
| 24 | 16312 | 16347 | 16278 | 16298 | 16265 | 16277 | 16263 | 16270 |

### 5.3 The escape estimators

**24 rows** of **32 columns**; sum (16 bits), shift 3, and **count 7** (H: 4) everywhere.
Initial sum by row, the same in all columns:

56, 72, 88, 120, 168, 232, 312, 408, 520, 648, 792, 952, 1128, 1320, 1528, 1752, 1992, 2248,
2520, 2808, 3112, 3432, 3768, 4120.

## 6. Decoding a symbol

### 6.1 Binary step

As H §8.2, with these differences:

- Row: Q(f − 1).
- Column: S, plus 0/2/4/6 by the number of states of the suffix (1; 2; 3..11; 12 or more),
  plus **the context's flags** (8 and 16; part 4 is never set in a binary context), plus 32
  if R < 0.
- On "yes", f increases by 1 if f < **196** (H: 128).

### 6.2 Full step

As H §8.3, except that for the first state S becomes 1 (and R increases) if 2 × f0 **≥** T
(H: >).

### 6.3 Masked step

As H §8.4, except for the choice of the estimator, for n < 256:

- Row: Q(n + 1) − 3, n being **all** states of F, masked or not.
- Column: 1 if T > 11 × n; plus 2 if 2 × n < (states of F's suffix) + m, m being the
  number of masked symbols; plus F's flags (4, 8, 16).

For n = 256 the estimate is 1, as in H.

### 6.4 Rescaling

As H §8.5, except:

- step 3: a = 1 if D ≠ 0 **or the model is frozen** (section 10), else 0;
- step 5, one state left: with f its halved frequency and esc including z, the new frequency is
  **the smaller of 41 and floor((2 × f + esc − 1) / esc)**, computed once; the context turns
  binary (section 4) and the block of states is released to its class's free list. Part 4 is
  not set;
- step 5, more than one state left after a removal: part 8 is recomputed from the
  remaining symbols;
- step 6: T increases by esc − (esc >> 1), which is the same as H;
- at the end, unless the context became binary, part 4 is set.

## 7. Updating the model

### 7.1 Order of events

F, X, s, q, V, W and "start context" are as in H §9. Every "fails" below leads to section 9,
**where, unlike H, the half-finished state matters**: do the steps in the order given and
undo nothing.

1. Short cut (H §9.1).
2. Credit to the suffix context, giving V (H §9.2, identical).
3. **D = 0 and X has a successor** (necessarily a text reference): build the chain without X
   (7.3); on success it becomes X's successor and the current context; done. No text byte is
   written.
4. Otherwise (this includes D = 0 with no successor, impossible in H) write s at TP,
   increase TP, and **fail if TP ≥ US**. W is the text reference TP.
5. Determine N:
   - X's successor is a context: N is that context.
   - It is a text reference: N is the chain built including X (7.3).
   - None: N is the result of **order reduction** (7.2), which replaces case C of H §9.3.
6. Decrease D by 1. If D is now 0: W becomes a reference to N, and TP decreases by 1 if the
   start context is not the found context. If D is not 0 but the model is frozen: W becomes a
   reference to N, TP = 0, D = 0.
7. Add the symbol to the contexts that escaped (7.4).
8. N becomes the current context.

### 7.2 Order reduction

It finds the longest shorter context in which s already leads somewhere, and marks
all states on the way with the present text position. W is the text reference of step 4.

1. X's successor becomes W; D increases by 1. X is the first entry of a list.
2. Walk to the suffix of F, then to the suffix of that, and so on. If there is no
   further suffix, the result is the context reached (the root); finished (frozen model: see
   section 10).
3. In each context visited take the state of s. **For the first one, if V exists, it is V,
   used without a further credit.** Otherwise credit it: in a context with n ≥ 2, its
   frequency and T increase by 2 each if the frequency is below 115; in a binary context,
   the frequency increases by 1 if below 32. (No exchange of places.)
4. If the state has no successor: it becomes W, D increases by 1, the state joins the list,
   and the walk continues with step 2.
5. If it has one, the walk ends in this context, call it G, with this state Y. In a frozen model
   see section 10. If Y's successor is a text reference, build the chain (7.3) for Y with
   found context G, including Y, without a V; on success it becomes Y's successor, on failure
   the update fails. The result is Y's successor.
6. If D is now exactly 1 and the found context F is the start context: X's successor
   becomes the result as well, and TP decreases by 1.

### 7.3 Building the successor chain

As H §9.4 steps 1 to 5, with these differences:

- In step 4, each state visited **by the loop** (not V) is credited before its successor is
  examined: in a context with n ≥ 2, its frequency and T increase by 1 each if the frequency
  is below 115; in a binary context, the frequency increases by 1 if it is below 24 **and
  the suffix of that context is binary too**.
- The frequency g for a K with n ≥ 2, with a and b as in H: if 2a ≤ b, g = 2 if 5a > b,
  else 1 (as H); otherwise **g = 1 + floor((a + 2b − 3) / b)**.
- The new contexts get flags (section 4).
- If an allocation fails part-way, entries already linked to new contexts stay linked.

### 7.4 Adding the symbol to the contexts that escaped

As H §9.5 with nF and s0 the same, but:

- For a context K with n ≥ 2: grow the block if n is even (as H), then T(K) increases by
  **1 if 3 × n − 1 < nF**; nothing else.
- K binary: as H.
- cf = 2 × q × (T(K) + 6) and sf = s0 + T(K) as H, but other limits and increments:

  | Condition | New frequency | T(K) increases by |
  |---|--:|--:|
  | cf ≤ sf | 1 | 4 |
  | sf < cf < 4 sf | 2 | 4 |
  | 4 sf ≤ cf < 6 sf | 3 | 4 |
  | 6 sf ≤ cf ≤ 9 sf | 4 | 4 |
  | 9 sf < cf ≤ 12 sf | 5 | 5 |
  | 12 sf < cf ≤ 15 sf | 6 | 6 |
  | 15 sf < cf | 7 | 7 |

- The state is appended, and part 8 of K's flags updated.

If an allocation fails at context K, K itself is unchanged and the contexts between the start
context and K (without K) already have the new state.

## 8. Memory: the differences

- The merge countdown is set to **8,192** (H: 255). It is 0 at a model start, so the first
  slow-path request runs a merge pass. Step 1 of H §6.5 is otherwise the same.
- **Merge pass.** Collect and join are one step. Go through the classes 0 to 37. Pop
  each free list, top first, until it is empty. A popped block that has already been absorbed is
  dropped. Any other popped block absorbs, again and again, the free block that begins exactly
  where it ends, wherever that block is: still on any free list, or already collected (it
  then disappears from the working list). There is no limit on the joined size. Then the
  block goes to the **end** of the working list. Redistribute from the **front**, by
  exactly the rule of H §6.7 step 3.
- **Contexts can be freed.** *Special release* of one unit at offset p (a context, or a
  1-unit block): if p = US, US increases by 12 and the unit belongs to the text side
  again; otherwise it is pushed on the list of class 0.
- **Used memory** = A − (HI − LO) − (US − TP) − (bytes in all free lists).

## 9. Restoration

It runs when step 3, 4, 5 or 7 of section 7.1 fails. The symbol being processed is
delivered as usual. Let P be the context at which 7.4 failed, or the start context if the
failure came earlier. F and N are as in 7.1. "Current" still is the start context.

### 9.1 Undo and damp

1. TP = 0.
2. For each context from the start context along the suffix links up to but not including
   P: remove its last state (the one just appended). If one state is left, the context turns
   binary, its 1-unit block of states gets a *special release*, and the frequency f becomes
   (f + 11) >> 3. Otherwise *refresh* it (9.4) without halving, the old size being
   floor((n + 2) / 2) units with n counted after the removal.
3. For each context from P up to but not including F: if binary, its frequency decreases by
   half of itself, rounded down. Otherwise T increases by 4, and if T is then greater than
   124 + 4 × n, refresh it with halving (old size: its present size).

### 9.2 By method

- **Restart (0)**: a full model start, as H §9.7.
- **Cut off (1)**: if the used memory is less than floor(A / 2), a full model start.
  Otherwise the root becomes the current context, and then repeat, at least once: cut off
  the tree (9.3) from the root with depth 0; reclaim text space (9.5); until the used memory is
  at most 3 × floor(A / 4). Finally the merge countdown becomes 0 and D = M. **R, S, E,
  the binary table and the estimators are kept.**
- **Freeze (2)**, the first time: the root becomes the current context; prune
  (9.6); the merge countdown becomes 0, D = M, and the model is **frozen** from now on. R, S
  and the tables are kept.
- **Frozen already**: the current context becomes N as far as it was determined: X's
  successor at the start of the update, or the result of step 5. If that is not a context, the
  input is corrupt (DECISION; not observed). The merge countdown increases by 1 if the
  number of free 2-unit blocks is even. D is not changed.

### 9.3 Cutting off

A recursive walk; for a context C at depth k (the root has 0) the outcome is "kept" or "none",
and "none" means C's own unit has been given back. "Cut the successor" of a state
means: if k < M, walk the context it designates with depth k + 1 and, if the outcome is none,
clear the successor; if k ≥ M, clear the successor without walking. Every text reference is
treated as "no successor".

**C binary.**

- Its successor is a context: cut it. If the successor is now none and k > 9, special release
  of C; outcome none. Otherwise kept.
- Otherwise: special release of C; outcome none.

**C with n ≥ 2.** Let u = ceil(n / 2).

1. *Move up* the block of states: with c the class of u, the block **stays** if its offset is
   greater than US + 16,384, or the free list of c is empty, or its offset is greater than that of
   the top block of that list. Otherwise pop that top block, move the contents there, and give the
   old block back: if its offset is US, US increases by its size; otherwise push it on the
   list of c.
2. Let i = n − 1. For p from n − 1 down to 0, look at the state at position p: if its
   successor is a context, cut it. Otherwise clear the successor, exchange the
   states at positions p and i, and decrease i by 1.
3. If something was moved to the end in step 2 (i < n − 1) and k ≠ 0, drop all states after
   position i, so n = i + 1:
   - n = 0: push the block (size of c) on its free list, special release of C; outcome none.
   - n = 1: C turns binary; push the block on its free list; the frequency f becomes
     (f + 11) >> 3.
   - otherwise refresh C (9.4), old size u, with halving if T > 16 × i.

   At the root nothing is dropped, but the states stay in their new order.
4. Outcome kept.

US can change during the walk; each comparison uses its present value.

### 9.4 Refreshing

For a context with n ≥ 2, an old size in units, and h = 1 with halving or 0 without:

1. Shrink the block of states from the old size to ceil(n / 2) units.
2. Flags: part 16 is kept; part 4 is **kept if h = 1 and cleared if h = 0**; part 8 is
   recomputed from all symbols.
3. e = T − (sum of the frequencies). Each frequency f becomes (f + h) >> h.
   T = (sum of the new frequencies) + ((e + h) >> h).

### 9.5 Reclaiming text space

While the block that begins at offset US is free: take it off its free list, wherever in the
list it is, and increase US by its size. The other blocks of the lists keep their order.

### 9.6 Pruning for a frozen model

A recursive walk like 9.3, but nothing is moved or resized. For each state, from the last to the
first: if its successor is a context and k < M, walk that with depth k + 1, clearing the
successor if the outcome is none; otherwise clear the successor. Then, if the context is
binary, its successor is none, and its suffix is binary **or was binary and has been given back
in this pass**: push its unit on the free list of class 0 (a plain push, never the special
release) and the outcome is none. Contexts with n ≥ 2 are always kept.

## 10. The frozen model

Differences while frozen, in addition to the one in 6.4:

- There are no text references any more. When order reduction ends in step 2 (at the root)
  or in step 5 (at Y), the context it found, the root or Y's successor, becomes the
  successor of **every state on the list**; TP = 1, D = 1; and that context is the result.
  The rest of steps 5 and 6 of section 7.2 does not apply.
- Step 6 of section 7.1 sets W to N in every case and D to 0.

So states are still added to existing contexts, but new contexts are never made.

## 11. Worked example

`ppmd:4:1mb`, packed `61 03 7c 12 0c e5 13 af 4a b5 39 00`, output `abracadabra`
(vector `ppmd-abra`). One line per query; "c" is the binary-table row and column, or for a
masked step the masked set.

| Symbols done | Context | Scale | v | Interval | Result |
|--:|---|--:|--:|---|---|
| 0 | root | 257 | 97 | 97..98 | `a` |
| 1 | root | 261 | 102 | 102..103 | `b` |
| 2 | root | 265 | 122 | 122..123 | `r` |
| 3 | root | 269 | 99 | 96..101 | `a` (exchanged with byte 96) |
| 4 | "a", binary `b`, f = 2; row 1, column 62 (S 0, suffix 6, flags 24, R < 0) | 16384 | 11124 | 7664..16384 | escape |
| 4 | root, masked `b` | 268 | 106 | 106..107 | `c` |
| 5 | root | 277 | 101 | 95..104 | `a` |
| 6 | "a", states `b`, `c` | 13 | 9 | 7..13 | escape |
| 6 | root, masked `b`, `c` | 271 | 110 | 110..111 | `d` |
| 7 | root | 285 | 95 | 94..107 | `a` |
| 8 | "a" | 18 | 1 | 0..4 | `b` |
| 9 | "ab", binary `r`, row 0 | 16384 | 7542 | 0..8594 | `r` |
| 10 | "abr", binary `a`, row 2, S = 1 | 16384 | 14378 | 0..14385 | `a` |
| 11 | "abra", binary `c`, row 0, S = 1 | 16384 | 16377 | 12385..16384 | escape |
| 11 | "a", masked `c` | 20 | 19 | 11..20 | escape |
| 11 | root, masked `c`, `b`, `d` | 276 | 275 | 275..276 | escape from the root: end |

## 12. Restoration checkpoints

State at the first restorations of some vectors: "symbols" includes the one just decoded; TP,
US, LO, HI in front of 9.1; TP, US, used memory, passes of 9.3, D and total number of
free blocks after 9.2. TP is 0 afterwards.

| Vector | Symbols | TP | US | LO | HI | US after | Used after | Passes | D | Free blocks |
|---|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|
| `ppmd-restart` | 916 | 417 | 420 | 6768 | 6768 | 1536 | 1548 | 0 | 5 | 0 |
| | 1517 | 324 | 324 | 5364 | 5364 | 1536 | 1548 | 0 | 5 | 0 |
| `ppmd-cutoff-tiny` | 99 | 99 | 108 | 2640 | 2640 | 204 | 2028 | 1 | 12 | 41 |
| | 171 | 72 | 96 | 2640 | 2640 | 252 | 1908 | 1 | 12 | 47 |
| | 271 | 100 | 108 | 2640 | 2640 | 276 | 1920 | 1 | 12 | 46 |
| | 365 | 94 | 120 | 2640 | 2640 | 324 | 1800 | 1 | 12 | 52 |
| | 427 | 62 | 72 | 2640 | 2640 | 192 | 2112 | 2 | 12 | 43 |
| `ppmd-cutoff` | 4336 | 1438 | 1504 | 18892 | 18892 | 1744 | 23376 | 2 | 5 | 1092 |
| | 7247 | 1286 | 1288 | 18892 | 18892 | 1348 | 27384 | 1 | 5 | 820 |
| `ppmd-cutoff-deep` | 243 | 240 | 252 | 7692 | 7692 | 3252 | 9588 | 1 | 64 | 1439 |
| | 907 | 657 | 660 | 7692 | 7692 | 1320 | 13944 | 1 | 64 | 1155 |
| `ppmd-freeze` | 3597 | 1340 | 1348 | 17416 | 17416 | 1348 | 28188 | 0 | 6 | 952 |
| | 5332 | 1 | 124 | 17416 | 17416 | 124 | 30648 | 0 | 0 | 357 |
| | 6099 | 0 | 124 | 17416 | 17416 | 124 | 31308 | 0 | 0 | 344 |

Totals: `ppmd-restart` 10 restarts, `ppmd-restart-tiny` 132, `ppmd-cutoff` 5 restorations
with 6 passes, `ppmd-cutoff-deep` 27 restorations, `ppmd-cutoff-tiny` 157 with 175 passes,
`ppmd-freeze` 280.

## 13. Safety

H §14 applies as a whole, with [`entropy.md`](entropy.md) section 5. In addition:

1. **Memory from the method string.** A is text in an untrusted file and may name
   gigabytes. Limit it, and back the arena on demand (H §14 item 1). Never substitute a
   smaller arena.
2. **Recursion** in 9.3 and 9.6 is at most M + 1 deep. Enforce it by the depth
   counter, not by trust in the tree.
3. **The loop of 9.2** cannot end if the root alone (129 units, 1,548 bytes) exceeds
   3 × floor(A / 4), that is for A < 2,064 with method 1 (DERIVED, and seen in the independent decoder). Reject such a string, and
   in any case fail when a pass frees nothing.
4. **A successor may be missing** almost anywhere after a restoration. Where a step
   requires a context or a text reference and finds something else, the input is corrupt.
   In particular all states with the same text reference on one suffix chain are assumed to
   hold it down to the first that does not.
5. Row index: f must be 1..196 in a binary context, so that Q(f − 1) ≤ 24.
6. b in 7.3 and e in 9.4 and 6.4 must be at least 1 where they are a divisor, else corrupt.
7. **Cost.** One restoration walks the whole tree, so it costs time proportional to A. A
   cut off frees at least a quarter of A in normal data, but a small A makes restorations
   frequent. Count the work, or bound output and time from outside.
8. Offsets of freed units must not be used again through a stale reference. Clearing
   successors as described guarantees this for well-formed trees; a decoder must keep it a
   checked lookup.

## 14. Open points

- Orders above 64 were not exercised, though nothing depends on the value.
- In a frozen model, the case "failure while no successor context is known" (9.2) never
  occurred.
- Data beyond 300 KB was not tested with the restoration methods.

## 15. Clean-room feedback

From the implementation in `src/formats/dos/freearc/ppmd.rs`, checked against the vectors of
`testdata/freearc-codecs`:

- **7.3, b is one larger than stated.** With b = T(K) − n(K) − a, as in H, 8 of the 11 vectors
  fail early. With **b = T(K) − n(K) − a + 1**, used both in the test 2a ≤ b, 5a > b and in
  g = 1 + floor((a + 2b − 3) / b), all 11 decode with the right size and CRC-32, and the
  restoration checkpoints of section 12 match. Using the +1 only in one of the branches left
  `ppmd-cutoff` wrong at byte 11,461 or earlier.
- **9.3, a successor below US is no successor.** "Cut the successor" must test not only that the
  successor is a context but that its offset is at or above the current US (the start of the
  units area, which grows during the same walk as text space is given back). A binary context at
  depth M can point to a context whose unit was already handed back to the text side earlier in
  the walk; walking it gave US 1,336 / used 27,396 at the second restoration of `ppmd-cutoff`
  against the checkpoint's 1,348 / 27,384. Treating such successors as cleared, both for binary
  contexts and in step 2 for n ≥ 2, matches every checkpoint. Pruning (9.6) gives the same
  results with the plain test.
- **Limits chosen:** A is accepted up to 2^31 − 1 bytes, backed on demand; method 1 refuses
  A < 2,064 (13 item 3); orders up to 128.
