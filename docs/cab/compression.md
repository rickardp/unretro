# Cabinet compression methods

Specification of the four ways cabinet folders are packed: None, MSZIP,
Quantum and LZX. [`README.md`](README.md) specifies the container, the
evidence labels (its section 3), the outcomes a reader reports (section 4) and
the numbered decisions (section 5). Read those first.

## 1. What a decoder receives and returns

The container layer gives a decoder, for one folder, the method, the window
exponent **w** (Quantum and LZX), and the folder's **blocks** in order. A
block is the packed bytes of one CFDATA, or of all parts of a split CFDATA
joined together (`README.md` section 9), with its unpacked length **U**
(1 to 32768). The decoder returns exactly U bytes for each block or an error.

Rules common to all methods:

- State is created at the start of a folder and is kept from block to block.
  Nothing is shared between folders. Therefore a folder is decoded from its
  first block; a file in the middle needs everything before it. *(public spec)*
- The packed bytes of each block start at a byte boundary with an empty bit
  reservoir. No method carries bits from one CFDATA to the next. *(public spec;
  observed)*
- A decoder that needs bits beyond the end of the block's packed bytes reports
  "corrupt". It must not invent zero bits, except as stated for Quantum
  (section 5.2). *(decision D11)*
- Packed bytes left over after U bytes were produced are not an error.
  *(decision D12)* In real cabinets there are none, except the trailers noted
  per method. *(observed)*
- **Window** W = 2^w bytes. For MSZIP W is 32768. A match may refer only to
  bytes already produced in this folder. A reference before the first byte of
  the folder is "corrupt", never zeros. *(decision D13)*
- Copying is byte by byte in effect: when the distance is less than the
  length, the copied bytes repeat. *(public spec)*

Blocks shorter than 32768 bytes that are not the last block of the folder:
accept for None and MSZIP, reject for Quantum and LZX. *(decision D14;
`layout/reserve-HFD.cab` has such stored blocks)*

## 2. Bit orders

| Method | Order |
|---|---|
| MSZIP | As RFC 1951: bytes in order, each byte from its least significant bit; Huffman codes most significant bit first |
| Quantum | Bytes in order, each byte from its most significant bit |
| LZX | 16-bit little-endian words in order, each word from its most significant bit. In byte terms: the second byte of a pair is used first, both from the top bit |

Multi-bit numbers in Quantum and LZX are stored most significant bit first.

## 3. None

The packed bytes are the output. The packed length must equal U; otherwise
"corrupt". *(public spec; decision D14 for short blocks)*

## 4. MSZIP

### 4.1 Block format

*(public spec, observed in about 960 cabinets)*

Every block is the two bytes `43 4B` ("CK") followed by one complete deflate
stream as defined by RFC 1951 (stored, fixed and dynamic sub-blocks; the
last one marked final). It is not wrapped in zlib or gzip framing.

- Output of a block is at most 32768 bytes and must equal U.
- **History is kept.** Matches may refer to the previous 32768 bytes of the
  folder, including bytes from earlier blocks. This is common in real files. A
  decoder that resets its window for each block fails on most cabinets larger
  than one block. Huffman codes are not kept.
- Any signature other than `43 4B` is "corrupt".
- Stored sub-blocks as long as 32768 bytes occur (packed block 32775 bytes,
  `mszip/icwscrpt-6blocks.cab`).

Once U bytes are produced the block is finished, whether or not a final
sub-block was seen. Some third-party writers omit the final mark. *(reference
decoder; decision D15)* Output that would exceed U is "corrupt". A stream
whose final sub-block ends before U bytes is "corrupt".

### 4.2 Deflate details to get right

*(public spec, RFC 1951)*

- Length symbol 285 means 258 with no extra bits. Symbols 286 and 287, and
  distance symbols 30 and 31, are invalid when used.
- The code length runs (16, 17, 18) cross from the literal table into the
  distance table, but must not pass the end of both.
- One distance code of length 1 is allowed though incomplete. A block with
  literals only may have no distance code. Any other incomplete or
  over-subscribed code is "corrupt". *(decision D16)*

### 4.3 The short stored sub-block of early cabinets

*(observed in five cabinets from Windows NT 3.5 to 4.0; decision D17)*

RFC 1951 stores a stored sub-block as: 3 header bits, padding to a byte
boundary, a 16-bit length, its 16-bit complement, the bytes. The compressor of
early Windows NT sometimes wrote **no complement**: the bytes follow directly
after the length. It is seen only as the last sub-block of a block, in some
cases after ordinary compressed sub-blocks in the same block.

Rule for each stored sub-block, with LEN the length and *rest* the number of
packed bytes of the block after the length field:

1. If at least two bytes follow and they are the complement of LEN, the
   sub-block has the normal form.
2. Otherwise, if LEN equals *rest* exactly, the sub-block has the short form
   and its data start directly after LEN.
3. Otherwise the block is "corrupt".

Evidence that this reading is right: block checksums match, output lengths
match U in all five, and in one file (`mszip-short-stored/CRTDLL.DL_`,
161280 bytes) the PE header checksum inside the decoded DLL (0x28EDE) agrees
with the decoded contents. cabextract 1.11 and 7-Zip 26.01 both fail on these
files, so no independent tool confirms it.

An ambiguity remains when the first two data bytes happen to be the complement
of LEN. The normal form then wins, and the block ends two bytes short and is
reported "corrupt". This was not observed.

### 4.4 Example, short form

The whole block from `mszip-short-stored/PSCRIPT.SE_`, 56 bytes, U = 51:

`43 4B 01 33 00` `5C 0D 0A 5C 48 31 42 5C 4C 25 2D 31 32 33 34 35 58 40 50 4A
4C 20 45 4E 54 45 52 20 4C 41 4E 47 55 41 47 45 3D 50 4F 53 54 53 43 52 49 50
54 5C 30 0D 0A`

`01`: final, stored. `33 00`: LEN 51. The next two bytes `5C 0D` are not
`CC FF`, and 51 bytes remain: short form. Output is the second group, CRC-32
5BE7DBA3.

### 4.5 Example, normal form

The block of `mszip/RASSETUP.CN_`, 63 bytes, U = 97, one fixed-Huffman
sub-block:

`43 4B B3 72 4A 2C 4E 55 28 4A 2C 2E 4E 2D 29 2D D0 CB C8 29 E0 E5 B2 0A C9 2C
C9 49 55 08 4A CD CD 2F 49 55 70 4C 4E 4E 2D 2E 56 08 06 C9 2B 78 A4 82 15 78
E6 A5 A4 56 E0 54 60 8B 6C 1C 00`

Output CRC-32 1A78608A. The first two bytes after the signature (`B3 72`) give,
from the low bits: final 1, type 1 (fixed), then the literal ":" (3A).

## 5. Quantum

Quantum was licensed from Cinematronics. Microsoft published no description.
The rules come from public reverse-engineering notes and two decoders, and were
checked on 21 real cabinets with windows 2^10, 2^15, 2^17, 2^18, 2^20 and 2^21
(and one block of 2^19), on output of Microsoft's 1997 `diantz.exe` for 2^11 to
2^14 and 2^16, and on crafted files for all twelve windows.

The packed data is an arithmetic-coded sequence of symbols from nine adaptive
models, mixed with uncoded extra bits, all in one bit stream.

### 5.1 Parameters

w is 10 to 21; any other value is "corrupt". The compression level in the
folder's type field has no influence. *(public spec for the range; observed)*

At the start of the **folder**: the window is empty and all models are set to
their initial state. At the start of **each block**: the coder is restarted
(section 5.2). Models and window continue. *(reference decoder; observed)*

### 5.2 The arithmetic decoder

Three 16-bit values: **H** (high), **L** (low), **C** (code). At the start of
each block H = FFFF, L = 0, C = the first 16 bits of the block.

Decoding one symbol from a model with n symbols. A model is a list of n
entries, each with a symbol value and a cumulative count. Entry 0 has the
largest count, called **T** (total). After the last entry there is a sentinel
with count 0. All divisions are integer divisions rounding down.

1. Range R = H - L + 1, between 1 and 65536.
2. F = ((C - L + 1) times T, minus 1) divided by R.
3. Find the first entry, going from entry 0, whose **successor** has a count
   less than or equal to F. Call it entry k, its own count A, its successor's
   count B. Its symbol is the result.
4. New H = L + (A times R divided by T) - 1. New L = L + (B times R divided by
   T). Both use the old L.
5. Update the model (section 5.3).
6. Renormalise. Repeat until neither case applies:
   - If the top bits (value 8000) of H and L are equal: shift L left one place
     and fill with 0; shift H left and fill with 1; shift C left and fill with
     the next bit of the stream. Keep 16 bits of each.
   - Otherwise, if L has bit 4000 set and H has bit 4000 clear: invert bit
     4000 of C, clear bits 8000 and 4000 of L, set bit 4000 of H; then do the
     same shift as in the first case. (In this situation L's bit 8000 is
     already clear.)

The products need up to 32 bits: (65536 times 3808) fits in 32 bits unsigned.

Required checks: C must lie between L and H before step 1 (otherwise F is
meaningless), and T is never 0. Report "corrupt" if C is outside. *(decision
D18)* It cannot happen when the arithmetic is right, except through the initial
values and damaged input.

**Extra bits** are taken from the same bit stream at the current read position,
which is after the 16 bits of look-ahead already in C. They do not touch H, L
or C, and are most significant bit first.

**End of a block.** Decoding stops when U bytes are produced. The
remaining bits are zero, and one zero byte may follow; that is not data. Never read further. The public notes and libmspack allow for up to four
trailing zero bytes; only none or one was observed. In no real cabinet did a
decoder need bits past the end of the block. *(observed)* DECISION D19: up to
16 zero bits may be supplied past the end, because the last look-ahead could
theoretically pass it; any demand beyond them is "corrupt".

### 5.3 The adaptive models

Initial state of a model with n symbols: entry i (0 to n-1) has the i-th symbol
in ascending order and the count n - i. A **reorder counter** starts at 4.

After decoding entry k:

1. Add 8 to the counts of entries 0 to k (inclusive).
2. If the count of entry 0 is now greater than 3800, rescale the model:
   - Subtract 1 from the reorder counter.
   - **Counter not zero: halve.** Going from the last entry to entry 0, halve
     each count (round down); if the result is not greater than the count of
     the successor (already processed; sentinel 0), set it to the successor's
     count plus 1.
   - **Counter zero: halve and sort.** Set the counter to 50. For each entry
     take its own frequency (count minus the successor's count), add 1, halve,
     round down. Sort the entries (frequency and symbol together) by frequency
     in descending order **with exactly the exchange method below**. Then
     rebuild the counts from the last entry to entry 0, each being its own
     frequency plus the successor's count.

The exchange method decides the order of equal frequencies, so any other
sort gives wrong output later. For each position i from 0 to n-2 in turn, and
for each position j from i+1 to n-1 in turn: if the frequency at i is strictly
less than the frequency at j, exchange the two entries at once and continue
with the next j. It is not a stable sort.

The effect of the first counter value: the first three rescalings halve, the
fourth sorts, and then every fiftieth sorts.

### 5.4 The nine models

| Model | Number of symbols | Symbol values |
|---|---|---|
| Selector | 7 | 0 to 6 |
| Literal 0 | 64 | 0 to 63 |
| Literal 1 | 64 | 64 to 127 |
| Literal 2 | 64 | 128 to 191 |
| Literal 3 | 64 | 192 to 255 |
| Position for length 3 | smaller of 2w and 24 | 0 up |
| Position for length 4 | smaller of 2w and 36 | 0 up |
| Position for longer matches | 2w (20 to 42) | 0 up |
| Length | 27 | 0 to 26 |

### 5.5 Symbols

Decode a selector, then:

| Selector | Meaning |
|---|---|
| 0, 1, 2, 3 | A literal: decode one symbol from the literal model of that number. The symbol value is the output byte |
| 4 | A match of length 3. Decode a position slot from the "length 3" model |
| 5 | A match of length 4. Decode a position slot from the "length 4" model |
| 6 | Decode a length slot from the length model, read its extra bits; length = base + extra + 5. **Then** decode a position slot from the last position model |

In all three match cases the position slot's extra bits follow it, and
distance = position base + extra + 1. The smallest distance is 1.

Length slots (length before adding 5):

| Slot | 0 | 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8 | 9 | 10 | 11 | 12 | 13 |
|---|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|
| Base | 0 | 1 | 2 | 3 | 4 | 5 | 6 | 8 | 10 | 12 | 14 | 18 | 22 | 26 |
| Extra bits | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 1 | 1 | 1 | 2 | 2 | 2 | 2 |

| Slot | 14 | 15 | 16 | 17 | 18 | 19 | 20 | 21 | 22 | 23 | 24 | 25 | 26 |
|---|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|
| Base | 30 | 38 | 46 | 54 | 62 | 78 | 94 | 110 | 126 | 158 | 190 | 222 | 254 |
| Extra bits | 3 | 3 | 3 | 3 | 4 | 4 | 4 | 4 | 5 | 5 | 5 | 5 | 0 |

The longest match is 259 bytes.

Position slots:

| Slots | Base | Extra bits |
|---|---|--:|
| 0, 1, 2, 3 | 0, 1, 2, 3 | 0 |
| 4, 5 | 4, 6 | 1 |
| 6, 7 | 8, 12 | 2 |
| 8, 9 | 16, 24 | 3 |
| 10, 11 | 32, 48 | 4 |
| 12, 13 | 64, 96 | 5 |
| 14, 15 | 128, 192 | 6 |
| 16, 17 | 256, 384 | 7 |
| 18, 19 | 512, 768 | 8 |
| 20, 21 | 1024, 1536 | 9 |
| 22, 23 | 2048, 3072 | 10 |
| 24, 25 | 4096, 6144 | 11 |
| 26, 27 | 8192, 12288 | 12 |
| 28, 29 | 16384, 24576 | 13 |
| 30, 31 | 32768, 49152 | 14 |
| 32, 33 | 65536, 98304 | 15 |
| 34, 35 | 131072, 196608 | 16 |
| 36, 37 | 262144, 393216 | 17 |
| 38, 39 | 524288, 786432 | 18 |
| 40, 41 | 1048576, 1572864 | 19 |

The slots of a window cover exactly the distances 1 to W. A distance equal to
W occurs in real files (`quantum/xlview1-w10.cab` uses 1024) and must be
accepted. *(observed)*

A match never runs past the U bytes of its block (*observed in every real
cabinet*); if one does, report "corrupt". *(decision D20)*

### 5.6 Worked example

Folder 2 of `mixed/mszip-lzx-qtm.cab`: type 0x1222 (w = 18), one block, 48
packed bytes, U = 59:

`D6 06 69 0B CB 47 F0 2C 2A 3A 8F 2C AB BB 3C B9 33 01 8B D8 58 4B 7B 01 BA 6F
6D 51 6E 3A C3 67 42 4B EB 02 36 43 D6 66 56 CA 9E 72 CC 30 00 00`

Output: "If you can read this, the Quantum decompressor is working!" and a line
feed (0A), CRC-32 E4CF865D.

First symbol, step by step. H = FFFF, L = 0000, C = D606. The selector model
has counts 7, 6, 5, 4, 3, 2, 1 and T = 7.

- R = 65536. F = (54791 times 7, minus 1) / 65536 = 5.
- The first entry whose successor has a count of at most 5 is entry 1
  (successor count 5). Symbol 1, A = 6, B = 5.
- H = 6 times 65536 / 7, minus 1 = DB6C. L = 5 times 65536 / 7 = B6DB.
- The counts become 15, 14, 5, 4, 3, 2, 1.
- Renormalise. Top bits equal: H = B6D9, L = 6DB6, C = AC0C (next bit 0). Now
  L has bit 4000 and H does not: C becomes EC0C, L 2DB6, H F6D9, and after the
  shift H = EDB3, L = 5B6C, C = D819 (next bit 1). H also has bit 4000 now, so
  stop.

Selected states, each after step 4 and before renormalising. "Entry" is the
index in the model.

| Step | Model | T | Entry | H | L | C | Meaning |
|--:|---|--:|--:|---|---|---|---|
| 1 | Selector | 7 | 1 | DB6C | B6DB | D606 | literal model 1 |
| 2 | Literal 1 | 64 | 9 | D920 | D6D8 | D819 | 73, "I" |
| 3 | Selector | 15 | 1 | BE7F | 66C0 | 8669 | literal model 1 |
| 4 | Literal 1 | 72 | 38 | 8CDF | 8A70 | 8CD2 | 102, "f" |
| 5 | Selector | 23 | 0 | B7FF | B137 | B485 | literal model 0 |
| 6 | Literal 0 | 64 | 32 | 936F | 900B | 90BC | 32, space |
| 7 | Selector | 31 | 1 | 9CEC | 25CA | 2F2D | literal model 1 |
| 8 | Literal 1 | 80 | 57 | 3035 | 2EB9 | 2F2D | 121, "y" |

After "If you can read this," (21 literals; the output so far is 21 bytes):

| Step | Model | T | Entry | H | L | C | Meaning |
|--:|---|--:|--:|---|---|---|---|
| 43 | Selector | 175 | 4 | 762C | 75B3 | 7616 | match of length 3 |
| 44 | Position, length 3 | 24 | 4 | 98A9 | 9395 | 9612 | slot 4, one extra bit, value 1: distance 4 + 1 + 1 = 6. Copies " th" |
| 45 | Selector | 183 | 1 | 7867 | 3F16 | 612D | literal model 1 |
| 46 | Literal 1 | 192 | 37 | C2D5 | BD76 | C25B | 101, "e" |

This block is too
short to reach a rescaling; use `quantum/` for that. Every full 32768-byte
block there passes many halvings and sorts.

## 6. LZX

Public descriptions: Microsoft's LZX document in the Cabinet SDK, and the LZX
part of [MS-PATCH]. The SDK document contains errors; section 6.9 lists them.
Checked on 162 real LZX cabinets with windows 2^15 and 2^18 to 2^21, on output of
Microsoft's 1997 `cabarc.exe` for 2^16 and 2^17, and on
crafted files for all seven windows, which use every position slot and wrap
the window.

### 6.1 Parameters and state

w is 15 to 21; any other value is "corrupt". The number of **position slots**
N depends on it:

| w | 15 | 16 | 17 | 18 | 19 | 20 | 21 |
|---|--:|--:|--:|--:|--:|--:|--:|
| Position slots N | 30 | 32 | 34 | 36 | 38 | 42 | 50 |
| Main tree symbols, 256 + 8N | 496 | 512 | 528 | 544 | 560 | 592 | 656 |

State at the start of a folder: window empty; repeated distances
R0 = R1 = R2 = 1; the code lengths of the main tree and of the length tree
(249 symbols) all 0; no block in progress; E8 size not yet read.

Everything in this list persists over CFDATA blocks **and** over LZX blocks.
To avoid confusion this section says **frame** for the output of one CFDATA
(32768 bytes, the last one shorter) and **LZX block** for the units inside the
stream. An LZX block may cover many frames, and a frame may hold many LZX
blocks.

### 6.2 Frames

*(public spec; observed)*

- Each CFDATA holds the packed bits of exactly one frame. When the frame's U
  bytes are complete the rest of the current 16-bit word is discarded (0 to 15
  bits, always 0 in real files; do not check). The next frame starts with an
  empty bit reservoir at its own first byte. If the frame ends inside an
  uncompressed LZX block no bits are in progress and nothing is discarded.
- The packed length of a frame is even, except possibly when the frame contains
  bytes of an uncompressed block (section 6.7). A final single byte must not be
  treated as half a word; asking for it as bits is "corrupt".
- No match crosses the end of a frame or the end of an LZX block. One that does
  is "corrupt". *(observed; decision D20)*

### 6.3 Start of the folder

The first bit of the first frame is the **E8 flag**. If it is 1, 32 more bits
follow: the E8 size, high 16 bits first, each half most significant bit first.
This occurs once per folder. In all 160 real cabinets where the flag was set
the size was 12000000 (0x00B71B00). *(public spec; observed)*

### 6.4 LZX block header

3 bits type, 24 bits size (the number of output bytes of the LZX block, before
E8 translation).

| Type | Meaning |
|--:|---|
| 1 | Verbatim |
| 2 | Aligned offset |
| 3 | Uncompressed |
| 0, 4 to 7 | Invalid: "corrupt" |

Size 0 is accepted for every type and simply produces nothing. *(decision D21;
never observed)* Each such block consumes bits, so this cannot loop for ever.

What follows the header:

- **Type 1**: main tree lengths, length tree lengths, then symbols.
- **Type 2**: the aligned tree (eight 3-bit code lengths, for symbols 0 to 7 in
  order), **then** the main tree lengths, the length tree lengths, then
  symbols. The aligned tree comes first.
- **Type 3**: section 6.7.

A header or tree may itself be interrupted by no frame boundary: a frame ends
only after its last output byte, so a new LZX block's header is in the same
frame as its first output byte, that is at the beginning of the next frame if
the previous block ended exactly with a frame. *(observed)*

### 6.5 Trees

**Canonical codes.** Codes are assigned by increasing length and, within a
length, by increasing symbol number; the first code is all zeros. Length 0
means the symbol does not occur. The longest code is 16 bits (main and length
trees), 15 (pretree), 7 (aligned tree).

**Completeness.** *(public spec; decision D22)* Every tree must be complete: the
sum of 2^-length over its symbols must be exactly 1. Exceptions:

- The length tree may have no symbols at all; it is then an error only to use
  it. This occurs in real files.
- A main tree, aligned tree or pretree with no symbols is "corrupt".
- A tree with a single symbol of length 1 is incomplete and is "corrupt". It was
  not observed.

**Transmission of lengths.** The lengths of the main tree and the length tree
are sent as differences from the lengths of the previous LZX block of type 1
or 2 (zeros for the first). Uncompressed blocks between do not change them.
There are three sections, each starting with its own **pretree**:

1. Main tree symbols 0 to 255.
2. Main tree symbols 256 to 255 + 8N.
3. Length tree symbols 0 to 248.

A pretree is twenty 4-bit code lengths for symbols 0 to 19. The section is
then a sequence of pretree symbols:

| Symbol | Meaning |
|---|---|
| 0 to 16 | New length = (old length - symbol) modulo 17, for one tree symbol. Symbol 0 means unchanged |
| 17 | Read 4 bits, add 4: that many tree symbols (4 to 19) get length 0 |
| 18 | Read 5 bits, add 20: that many (20 to 51) get length 0 |
| 19 | Read 1 bit, add 4: a run of 4 or 5. Then decode one more pretree symbol, which must be 0 to 16. Compute the new length from it and from the old length of the **first** tree symbol of the run; all symbols of the run get this same length |

A run that would pass the end of its section is "corrupt". So is a symbol 17,
18 or 19 after a 19. Runs do not continue from section 1 to section 2.

Zero runs set lengths to 0; they do not mean "unchanged".

### 6.6 Symbols in type 1 and 2 blocks

Decode a symbol S from the main tree.

- S below 256: a literal byte.
- S of 256 or more: a match. Let M = S - 256. The low 3 bits of M are the
  **length header**, M divided by 8 is the **position slot**.

Length: if the length header is below 7, length = header + 2 (2 to 8). If it is
7, decode a symbol from the length tree; length = symbol + 9 (9 to 257).
The length symbol comes **before** the position bits.

Distance:

| Position slot | Distance | Change to the repeated distances |
|---|---|---|
| 0 | R0 | none |
| 1 | R1 | exchange R0 and R1 |
| 2 | R2 | exchange R0 and R2 (R1 stays) |
| 3 and above | base + footer - 2 | R2 = old R1, R1 = old R0, R0 = this distance |

Base and number of extra bits E per slot:

| Slot | Base | E | | Slot | Base | E | | Slot | Base | E |
|--:|--:|--:|---|--:|--:|--:|---|--:|--:|--:|
| 0 | 0 | 0 | | 17 | 384 | 7 | | 34 | 131072 | 16 |
| 1 | 1 | 0 | | 18 | 512 | 8 | | 35 | 196608 | 16 |
| 2 | 2 | 0 | | 19 | 768 | 8 | | 36 | 262144 | 17 |
| 3 | 3 | 0 | | 20 | 1024 | 9 | | 37 | 393216 | 17 |
| 4 | 4 | 1 | | 21 | 1536 | 9 | | 38 | 524288 | 17 |
| 5 | 6 | 1 | | 22 | 2048 | 10 | | 39 | 655360 | 17 |
| 6 | 8 | 2 | | 23 | 3072 | 10 | | 40 | 786432 | 17 |
| 7 | 12 | 2 | | 24 | 4096 | 11 | | 41 | 917504 | 17 |
| 8 | 16 | 3 | | 25 | 6144 | 11 | | 42 | 1048576 | 17 |
| 9 | 24 | 3 | | 26 | 8192 | 12 | | 43 | 1179648 | 17 |
| 10 | 32 | 4 | | 27 | 12288 | 12 | | 44 | 1310720 | 17 |
| 11 | 48 | 4 | | 28 | 16384 | 13 | | 45 | 1441792 | 17 |
| 12 | 64 | 5 | | 29 | 24576 | 13 | | 46 | 1572864 | 17 |
| 13 | 96 | 5 | | 30 | 32768 | 14 | | 47 | 1703936 | 17 |
| 14 | 128 | 6 | | 31 | 49152 | 14 | | 48 | 1835008 | 17 |
| 15 | 192 | 6 | | 32 | 65536 | 15 | | 49 | 1966080 | 17 |
| 16 | 256 | 7 | | 33 | 98304 | 15 | | | | |

**Footer:**

- Type 1 blocks, and type 2 blocks with E below 3: read E bits.
- Type 2 blocks with E of 3 or more: read E - 3 bits (none if E is 3),
  multiply by 8, then decode a symbol from the aligned tree and add it.

**Limits.** The distance must be at least 1, at most W - 3, and at most the
number of bytes produced in the folder so far; otherwise "corrupt". Check at the
moment of use, for repeated distances too: an R value that is never used is
never an error. *(public spec for W - 3; decision D13)*

### 6.7 Uncompressed blocks (type 3)

*(public spec; observed)*

After the 27 header bits:

1. Skip to the next 16-bit word boundary. If the reservoir is exactly at a word
   boundary, skip a whole word. So 1 to 16 bits are skipped, never none. They
   are zero; do not check.
2. Twelve bytes: R0, R1, R2, each a 32-bit little-endian number. They replace
   the repeated distances and stay in force for later blocks.
3. The block's bytes, copied to the output as plain bytes, not as swapped
   words. The run is interrupted at the end of a frame and continues at the
   first byte of the next CFDATA, without header or alignment.
4. If the block **size** is odd, one zero pad byte follows the last byte. Then
   the bit stream resumes with an empty reservoir at the next byte. Words are
   counted from that byte; it can be at an odd offset in its CFDATA when the
   block began in an earlier frame.

The pad byte was in the same CFDATA as the end of the block in all nine real
cases. If the block ends exactly at the end of a frame and that CFDATA has no
byte left, the pad byte could be the first byte of the next CFDATA. DECISION
D23: when an odd block ends a frame, take the pad byte from this CFDATA if a
byte is left there; otherwise drop the first byte of the next CFDATA. If the
folder ends there, nothing is missing. cabextract 1.11 and 7-Zip 26.01 read all
three forms the same way (`testdata/cab/lzx-pad.cab`). *(crafted)*

Raw bytes enter the window like other output and can be referenced later.

### 6.8 E8 translation

*(public spec; observed on real x86 programs)*

The compressor replaced the relative targets of x86 CALL instructions (byte
`E8` and a 32-bit little-endian number) by absolute ones. The decoder reverses
it as a last step on each frame, on a **copy** of the frame given to the
reader. The window keeps the untranslated bytes, because later matches refer
to them.

It is applied to a frame when all of these hold: the E8 size **Z** is not 0;
the frame is one of the first 32768 frames of the folder (index 0 to 32767);
the frame has more than 10 bytes.

Within the frame, let U be its length and P the folder offset of its first
byte. Examine positions i from 0 while i is less than U - 10. If the byte at i is
not `E8`, go to the next position. If it is:

- Let V be the four bytes after it as a signed little-endian number, and
  cur = P + i.
- If V is at least -cur and less than Z: when V is 0 or more, replace it by
  V - cur; when V is negative, replace it by V + Z. Store as 32 bits, little-endian.
- Otherwise leave it.
- In both cases continue at i + 5.

An `E8` in the last ten bytes of a frame is not translated, and an instruction
never spans two frames. All types of LZX blocks are translated, including
uncompressed ones. The offset counts from the start of the folder, not of the
file.

Z is taken as a signed number for the comparison. A value with the top bit set
was never seen; treat it as "corrupt". *(decision D24)* cur stays below 2^30, so
nothing overflows.

### 6.9 Errors in the public documents

Verified against real cabinets; use the rules above.

| Public text | Correct |
|---|---|
| SDK: position slot counts 40 and 42 for the two largest windows | 42 and 50 |
| SDK: the aligned tree is described after the other trees | It is sent first |
| SDK: new length = (old + code) modulo 17 | (old - code) modulo 17 |
| SDK: E8 scan stops 6 bytes before the end | 10 bytes ([MS-PATCH] agrees) |
| [MS-PATCH]: a 16-bit chunk size precedes each 32 KiB chunk | Not in cabinets; CFDATA has that role |
| [MS-PATCH]: windows up to 2^25 (LZX DELTA) and the longer match lengths | Not in cabinets |

### 6.10 Worked example: verbatim block

w = 15, one frame of 50 packed bytes, U = 18. Output "abc" six times
(CRC-32 DC26C004). *(crafted; cabextract 1.11 gives the same output)*

`00 10 22 01 00 00 00 00 00 00 20 00 07 01 FD DA DF F7 00 A8 00 00 00 00 00 00
00 04 37 43 FF FF 00 D8 00 00 00 00 00 00 10 01 8C 85 EF FB 90 BE 00 DE`

The first 28 bits are `0 001 000000000000000000010010`: no E8 size, type 1,
size 18.

**Section 1, main tree symbols 0 to 255.** The pretree's twenty 4-bit values are
0 except symbol 0: 2, symbol 15: 2, symbol 18: 1. Codes: 18 is `0`, 0 is `10`,
15 is `11`.

| Bits | Meaning |
|---|---|
| `0 11111` | 18: 51 zeros, symbols 0 to 50 |
| `0 11010` | 18: 46 zeros, symbols 51 to 96 |
| `11` `11` `11` | 15 three times: (0 - 15) modulo 17 = 2 for 97, 98, 99 ("a", "b", "c") |
| `0 11111` three times | 153 zeros, symbols 100 to 252 |
| `10` `10` `10` | 0 three times: unchanged (0), symbols 253 to 255 |

**Section 2, main tree symbols 256 to 495.** Pretree: symbol 15: 1, symbol 18: 1.
Codes: 15 is `0`, 18 is `1`.

| Bits | Meaning |
|---|---|
| `1 10011` | 39 zeros, symbols 256 to 294 |
| `0` | Symbol 295 gets length 2 |
| `1 11111` three times | 153 zeros, symbols 296 to 448 |
| `1 11011` | 47 zeros, symbols 449 to 495 |

**Section 3, length tree.** Pretree: symbol 16: 2, symbol 17: 2, symbol 18: 1.
Codes: 18 is `0`, 16 is `10`, 17 is `11`.

| Bits | Meaning |
|---|---|
| `10` | Symbol 0: (0 - 16) modulo 17 = 1 |
| `11 0001` | 17: 5 zeros, symbols 1 to 5 |
| `10` | Symbol 6 gets length 1 |
| `0 11111` four times | 204 zeros, symbols 7 to 210 |
| `0 10010` | 38 zeros, symbols 211 to 248 |

**Symbols.** Main codes: "a" `00`, "b" `01`, "c" `10`, 295 `11`. Length codes: 0
is `0`, 6 is `1`.

| Bits | Meaning |
|---|---|
| `00` `01` `10` | "abc" |
| `11` | 295: M = 39, position slot 4, length header 7 |
| `1` | Length symbol 6: length 6 + 9 = 15 |
| `1` | Slot 4: base 4, one extra bit, footer 1. Distance 4 + 1 - 2 = 3. Copies 15 bytes |

### 6.11 Test vector: E8, uncompressed, aligned, repeated distances

w = 16, one frame of 88 packed bytes, U = 36, E8 size 100. *(crafted;
cabextract 1.11 gives the same output)*

`00 80 32 00 00 30 30 00 01 00 00 00 01 00 00 00 01 00 00 00 61 62 63 00 00 40
24 04 00 02 00 00 00 00 00 00 40 00 62 00 29 76 BE 4F F7 7D 83 C1 00 20 00 00
00 00 00 02 20 02 FE 91 53 03 FF FF 80 FC 00 00 00 00 00 00 02 00 07 02 FF FF
E4 FE AC 68 35 F1 30 7D 7E 43`

Output:
`61 62 63 30 31 32 33 34 35 36 37 38 39 30 31 32 33 34 35 36 37 38 39 E8 F0 FF
FF FF 30 31 32 33 34 35 36 37`, CRC-32 4985555A.

Events:

1. E8 flag 1, size 100.
2. Type 3 block, size 3: R0, R1, R2 = 1; raw bytes `61 62 63`; pad byte `00`.
3. Type 2 block, size 33. Aligned tree lengths: symbols 0 and 3 have 1, others 0.
4. Main tree: sixteen symbols of length 4: 0, 7, 48 to 57, 232, 264, 319, 334.
   Length tree: symbols 0 and 1 of length 1.
5. Literals "0123456789".
6. Symbol 319: slot 7 (base 12, E 2), length 10, distance 10. R = 10, 1, 1.
7. Literals `E8 07 00`.
8. Symbol 264: slot 1, length 2, distance R1 = 1. R = 1, 10, 1. The window now
   ends in `E8 07 00 00 00`.
9. Symbol 334: slot 9 (base 24, E 3: aligned symbol 3 only), length 8,
   distance 24 + 3 - 2 = 25. R = 25, 1, 10.
10. E8 step: at i = 23 (below 36 - 10 = 26) V = 7 becomes 7 - 23 = -16, stored
    `F0 FF FF FF`.

### 6.12 Test vector: genuine uncompressed block

The only block of `lzx/ccc-raw-even.cab` (type 0x1503, w = 21), 48 packed
bytes, U = 28:

`5B 80 80 8D 00 30 C0 01 01 00 00 00 01 00 00 00 01 00 00 00 63 63 63 20 75 74
69 6C 69 74 79 20 33 32 62 69 74 20 69 6E 73 74 61 6C 6C 2E 0D 0A`

E8 flag 1, size 0x00B71B00, type 3, size 28, then padding. R0, R1, R2 = 1.
Output: "ccc utility 32bit install." with CR LF, CRC-32 26A6B112. There is no
pad byte because the size is even. `lzx/dat255-raw-odd.cab` has an odd size (93) and a
pad byte.

### 6.13 Test vector: genuine verbatim block

Folder 1 of `mixed/mszip-lzx-qtm.cab`: 114 packed bytes giving 187 bytes with
CRC-32 1B19678C.

## 7. Safety requirements

| Id | Requirement |
|---|---|
| S1 | Every read of packed bytes is bounded by the block. Every write is bounded by U and every copy source by the bytes produced |
| S2 | Allocate at most the window (2 MiB), one frame and the fixed models or tables per folder. Prefer a window that grows with the output over one of full size for tiny folders. Never allocate from a declared file or folder size |
| S3 | Every loop must consume input or produce output. Critical cases: deflate sub-blocks of length 0, LZX blocks of size 0, pretree runs, Quantum renormalisation (each pass uses a bit). `bad/` holds regressions for each decoder |
| S4 | Output can be about 1000 times the input for MSZIP and much more for LZX and Quantum (`lzx/large-files-w21.cab`: 26 KB to 14.7 MB). The container layer's output limits must apply while decoding |
| S5 | After an error the folder's state is unusable: all later blocks of the folder fail. Do not restart at the next block |
| S6 | Build Huffman tables only from lengths already checked for completeness. An unassigned code must be unreachable or reported, never an index |
| S7 | No panics or arithmetic overflow on any input. The widest intermediate products are the Quantum ones (32 bits unsigned) |

## 8. Observed implementation gaps

Faults of existing tools, not to be imitated.

| Tool | Observation |
|---|---|
| cabextract 1.11, 7-Zip 26.01 | Fail on the short stored sub-block (section 4.3) |
| 7-Zip 26.01 | Wrong output without an error for an LZX distance of exactly W - 3 when the match is longer than 8 bytes and its length modulo 8 is 1 to 4 (`lzx-crafted/lzx15-max-offset.cab`, `testdata/cab/lzx-max-distance.cab`; crafted files show it for all seven windows). Other lengths at W - 3 are right (`testdata/cab/lzx-wrap.cab`) |
| libmspack | Supplies two zero bytes past the end of the input before it reports an error. No valid cabinet examined needs them |

## 9. Sources

- Microsoft Cabinet SDK: "Microsoft MSZIP Data Compression Format" and
  "Microsoft LZX Data Compression Format" (public,
  learn.microsoft.com, previous versions, bb417343).
- [MS-PATCH] LZX DELTA Compression and Decompression; [MS-MCI] Microsoft ZIP
  Compression and Decompression Data Structure (public Microsoft open
  specifications).
- RFC 1951.
- Matthew Russotto, "Quantum compression" notes, russotto.net/quantumcomp.html
  (public).
- Reference decoders, read only by the authors of this document: libmspack
  (qtmd.c, lzxd.c, mszipd.c; commit 4df0e3d2) and 7-Zip 26.01
  (QuantumDecoder.cpp, LzxDecoder.cpp, the MSZIP part of CabHandler and the
  deflate decoder).
- Black-box runs of cabextract 1.11 and 7-Zip 26.01, and a separate checking
  decoder written by the authors, on the specimens in the unretro-samples
  repository, `data/corpus/cab/`.
