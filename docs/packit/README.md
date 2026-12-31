# PackIt (`.pit`) archives

Clean-room format specification: container and compression method.

## 1. Conventions and evidence

- Multi-byte integers are big-endian and unsigned. "Offset" tables count from 0.
- Hex values are written `50 4D`.
- **CRC-X**: 16-bit CRC, polynomial `1021`, most significant bit first,
  initial value 0, no final XOR, not reflected ("XMODEM"). Check value: the
  nine ASCII bytes `123456789` give `31C3`. (The CRC of `hello` followed by
  `01 02` is `1C90`, see section 7.)
- Labels: **VERIFIED** = confirmed on real archives whose stored CRCs match;
  **SOURCE-ONLY** = taken from the sources in section 10, no real specimen;
  **DECISION** = a choice made by this document.

PackIt (Harry Chesley, 1985 to 1986) is the archiver that StuffIt replaced.
Version I stored files, II added Huffman coding, III added two encryptions.
The format has no folders, no comments, no deleted entries, no timestamps for
the archive, no volumes and no self-extracting form that any source mentions
or any specimen shows.

## 2. Appearance and detection

The archive occupies the **data fork** of a Mac file with type `PIT ` and
creator `PIT ` (each with a trailing space); its resource fork is empty.
It is met in these forms, all with identical archive bytes:

| Form | Where the archive starts |
|:---|:---|
| raw data fork | byte 0 |
| MacBinary | byte 128; its length is the data fork length at MacBinary offset 83, the file is zero padded to a multiple of 128 |
| BinHex, StuffIt member, ... | the data fork of the decoded file |

**Rule.** The archive starts with one of the markers in section 3; the end
marker alone is an archive without members. The three letters `PMa` are weak
evidence, so (DECISION):

1. for `PMag`, require at least 98 bytes and a correct header CRC
   (section 4);
2. for `PMa4`, require that the code tree is well formed, that 94 bytes
   decode, and that their header CRC is correct;
3. for `PMa5` and `PMa6` nothing further can be checked: accept them only
   when the Finder type is `PIT ` or the name ends in `.pit`;
4. a file that begins directly with `PEnd` is claimed only when it is nothing
   but those four bytes: that is what an editor leaves after the last member
   is deleted. No specimen is empty.

The `.pit` extension alone means nothing: 41 of 249 files found under this
format's name were something else.

## 3. Archive structure (VERIFIED)

The archive is a chain of members followed by the four bytes `50 45 6E 64`
(`PEnd`). There is no archive header, count or directory. Each member begins
with a 4-byte marker:

| Marker | Bytes | Member |
|:---|:---|:---|
| `PMag` | `50 4D 61 67` | stored |
| `PMa4` | `50 4D 61 34` | Huffman coded |
| `PMa5` | `50 4D 61 35` | Huffman coded, then encrypted with a simple XOR key |
| `PMa6` | `50 4D 61 36` | Huffman coded, then encrypted with DES |
| `PMa1`, `PMa2`, `PMa3`, `PMa7` | | a format list says these digits are possible; no source describes them, no specimen exists |

The **plain member** is always this sequence of bytes:

| Part | Length |
|:---|:---|
| header (section 4) | 94 |
| data fork | D |
| resource fork | R |
| fork CRC | 2 |

The fork CRC is CRC-X over the data fork immediately followed by the resource
fork, as one run of D + R bytes. When both are empty it is 0. There is one
CRC for the two forks: a mismatch cannot be attributed to one of them.

- `PMag`: the plain member follows the marker unchanged. The next marker is
  at marker offset + 4 + 94 + D + R + 2, with no padding.
- `PMa4`: the marker is followed by one Huffman bit stream (section 5) that
  decodes to the whole plain member, header and fork CRC included. The next
  marker is at the first byte boundary after the last code used. The unused
  low bits of the last byte are zero (all 826 compressed members).

After `PEnd` nothing follows in any specimen's data fork. Ignore trailing
bytes. An archive that ends without `PEnd` exactly after a complete member is
accepted with a "truncated" note (DECISION); at any other unknown marker the
reader keeps the members already listed and reports damage.

## 4. Member header (94 bytes, VERIFIED)

| Offset | Size | Field |
|---:|---:|:---|
| 0 | 1 | name length, 1 to 63 |
| 1 | 63 | name, Mac OS Roman; the bytes after the name are **not** cleared (garbage in every specimen) |
| 64 | 4 | Finder type |
| 68 | 4 | Finder creator |
| 72 | 2 | Finder flags |
| 74 | 2 | file was locked if non-zero (0 in all 1,237 members) |
| 76 | 4 | D, data fork length |
| 80 | 4 | R, resource fork length |
| 84 | 4 | **creation** time |
| 88 | 4 | **modification** time |
| 92 | 2 | CRC-X of header offsets 0 to 91 |

Times are seconds since 1904-01-01 00:00:00 in the local time of the machine
that made the file; there is no zone. 149 of 1,237 members hold one or two
absurdly small values (for example `00015FFE`) because the Mac's clock was
not set. DECISION: treat a value below 2,524,608,000 (1984-01-01 00:00:00,
29,220 days after the epoch) as "no time".

The name is a single file name; a colon cannot occur in it, a slash can (73
members) and must be mapped the same way as in other Mac archives. Names may
be longer than the 31 characters of HFS in principle (none is). Two members
may have the same name.

Fork presence (DECISION): a data fork exists if D > 0 or R = 0; a resource
fork exists if R > 0.

## 5. Huffman stream of `PMa4` (VERIFIED)

Bits are taken from each byte starting with the most significant bit. The
stream has two parts, with no alignment between them.

**Code tree.** Read recursively from the root:

- a bit 1 means a leaf; the next 8 bits, most significant first, are its byte
  value;
- a bit 0 means an inner node; the complete description of its zero branch
  follows, then that of its one branch.

The description ends by itself when the root is complete.

**Symbols.** For each output byte start at the root and take one bit per
level, 0 to the zero branch and 1 to the one branch, until a leaf is reached.

There is no end code. The reader decodes 94 bytes, checks the header CRC,
learns D and R from the header, and continues in the same stream (same tree,
same bit position) for D + R + 2 more bytes.

This is the same coding as StuffIt method 3
(`docs/stuffit/lz-methods.md`, section 5), and the same decoder can be used.
The differences are only in framing: here the output length is not known
beforehand, and the consumed byte count must be returned to find the next
member.

## 6. Encrypted members (SOURCE-ONLY, recognition only)

`PMa5` and `PMa6` encrypt everything after the marker, header and code tree
included, in blocks of 8 bytes counted from the byte after the marker. The
encrypted data is padded so that the next marker is a multiple of 8 bytes
after that point. Neither the name nor the length is readable without the
password, so the next member cannot be located directly.

DECISION: list one encrypted, skipped entry (name: "encrypted member N") and
then either stop with the note that later members could not be read, or
search on. When searching, test only positions that are a multiple of 8 from
the byte after the marker, and accept a position only if it holds `PEnd` as
the last four bytes of the archive, or a `PMag`/`PMa4` member whose header
CRC is correct. The number of `PMa4` trial decodings must be limited (64).

## 7. Test vector (generated for this document; accepted by `lsar -t` 1.10.7)

162 bytes, two members:

```
50 4d 61 67 05 61 2e 74 78 74 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00
00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00
00 00 00 00 54 45 58 54 74 74 78 74 01 00 00 00 00 00 00 05 00 00 00 02 a0 00 00 01 a0 00 00 02
bd fb 68 65 6c 6c 6f 01 02 1c 90 50 4d 61 34 05 e3 5d 01 58 ae 85 85 54 d0 08 14 1d 1f 96 14 5a
4a b1 63 80 09 7f ff ff ff ff ff ff fe a7 1e 51 98 0c 7f 67 d7 8a f6 1a 6d 11 10 89 f7 42 50 45
6e 64
```

| Member | Marker offset | Name | D | R | Header CRC | Fork CRC | Next |
|:---|---:|:---|---:|---:|:---|:---|---:|
| `PMag` | 0 | `a.txt` | 5: `hello` | 2: `01 02` | `BDFB` | `1C90` | 107 |
| `PMa4` | 107 | `b` | 7: `aaaabbc` | 0 | `1F2C` | `49AE` | 158 (`PEnd`) |

Both have type `TEXT`, creator `ttxt`, flags `0100`, created `A0000001`,
modified `A0000002`. The coded member is 47 bytes and decodes to 103 bytes.

Its tree starts `05 E3 5D ...`, in bits `00000 1 01111000 1 10101110 ...`:
five zero bits descend to depth 5, then come the leaf `78` (code `00000`) and
the leaf `AE` (code `00001`). The full code:

| Byte | Code | Byte | Code | Byte | Code |
|:---|:---|:---|:---|:---|:---|
| `78` | `00000` | `54` | `01010` | `49` | `011101` |
| `AE` | `00001` | `A0` | `01011` | `58` | `011110` |
| `01` | `0001` | `02` | `011000` | `63` | `011111` |
| `62` | `0010` | `07` | `011001` | `00` | `1` |
| `74` | `0011` | `1F` | `011010` | | |
| `61` | `0100` | `2C` | `011011` | | |
| | | `45` | `011100` | | |

## 8. Safety requirements

- Every length is untrusted. Compute offsets in at least 64 bits; for `PMag`
  check 94 + D + R + 2 against the bytes that remain before reading.
- Tree: at most 256 leaves can be meaningful and no path needs more than 255
  bits. Reject a deeper path or more than 256 leaves; do not recurse without
  that limit. A tree that is a single leaf uses no bits per byte and would
  give unlimited output: reject it (no valid header consists of one repeated
  byte). A byte value on two leaves is harmless.
- With at least one bit per byte the output is at most 8 times the remaining
  input. Reject D + R + 2 above that before decoding, and apply the general
  output budget.
- Running out of bits is truncation of that member. Without its length the
  chain cannot be continued.
- Each member uses at least 5 bytes, so the chain always advances; still
  apply the general entry limit.
- If the header CRC is wrong the lengths are not usable: stop, keeping
  earlier members. If only the fork CRC is wrong the next member can still be
  located; report the member and continue.

## 9. Evidence

249 files that the discmaster.textfiles.com index lists as PackIt were
fetched and read with a decoder written from this document's rules.

| What | Result |
|:---|:---|
| Real PackIt files | 208 (64 begin with `PMag`, 144 with `PMa4`); 205 end in `PEnd` exactly at the end of the data fork |
| Stored members | 411, header CRC and fork CRC correct in all |
| `PMa4` members | 826, header CRC and fork CRC correct in all (591 data only, 90 resource only, 145 both) |
| Failures | 3 copies of one file, `PS186.pit` in the UCSD packet radio archive: the header decodes to nearly readable text with a wrong CRC; the file was damaged in transfer |
| `PMa1` to `PMa3`, `PMa5` to `PMa7` | no specimen |
| Order of the two times | field 84 is not later than field 88 in 1,224 of 1,237 members |

Examples (index paths): `6950/carousel.iso/mactosh/patches/zap.sit/Patches-2of4(Zap-4.1).pit`
(`PMa4`, both forks), `15476/Otherware_1_SB_Development.iso/mac/sysext/init/menutim.pit/MenuClock.pit`
(`PMag`), `6428/C.A.R.R.S. CD-ROM (1990).ISO/026a/cldec87.zip/DARMAC.BIN` (MacBinary).

### Observed implementation gaps

- The Unarchiver's library labels the two times the wrong way round
  (modification first). The unPACKIT documentation, macutils, Deark and the
  specimens agree on creation first.
- The same library never checks the header CRC, checks the archive only by
  the 4-byte marker and recurses through the tree without a limit.
- Deark refuses to extract a member whose fork CRC is wrong and stops there.
- A 1990s collection of format notes ("Archive Formats and Data") lists
  compressed lengths at offsets 86 and 90 instead of the times. That is wrong
  for every specimen.

## 10. Provenance

| Source | Licence | Used for |
|:---|:---|:---|
| XADMaster, PackIt parser and StuffIt Huffman reader | LGPL 2.1 | structure, tree, block size of encryption |
| Deark, `packit` module | permissive (MIT style) | header, CRCs, marker list |
| macutils 2.0b3, `pit` module (Debian source package) | freely distributable, from Allan G. Weber's `unpit` | header |
| unPACKIT 1.0 documentation, R. S. McGinnis, 1986 (Simtel `UNPAKIT.ZIP`) | document | header, markers, versions |
| "Just Solve the File Format Problem" wiki, PackIt page | CC0 | marker digits 1 to 7 |

The author later published the source of PackIt III. It was **not** read.
`unar`/`lsar` 1.10.7 were used as black boxes.

## 11. Clean-room feedback

Notes of the reader's author, from the reader in `src/formats/macintosh/packit.rs`.

- The reader opens all 208 real archives of the survey: 411 stored and 826
  Huffman coded members, every header and fork checksum correct. Nothing in
  sections 2 to 5 had to be guessed.
- After an encrypted member the reader stops with a note (the first choice of
  section 6). No specimen mixes kinds of members, so searching on had nothing
  to be tested with.
- The damaged `PS186.pit` fails rule 2 of section 2 and is therefore listed as
  a plain file, not as a damaged archive.

Notes of the editor's author, from `src/formats/macintosh/packit/edit.rs`.

- Of the 205 undamaged archives of the survey, 200 were edited: one member
  replaced, one added and, where there was another, one deleted. The other 5 are
  refused by the editor of the MacBinary file around them (4 have data in its
  padding, 1 has a name that is no path). All other members were copied byte for byte, and
  `lsar -t` and `unar` read every result: 97 archives from the specimens and
  200 from the survey, which overlap.
- A member written with other tree shapes than those of PackIt is accepted by
  `unar`. The format gives no rule for ties between equal counts, and the code
  is described in full, so none is needed.
- The Huffman tree of a member never has one leaf only: the header would have to
  be 94 equal bytes, and the CRC-X of 92 equal bytes `b` is `b b` for `b` = 0
  only, which is no valid name length.
- One archive has two members named `9/8`. Editors that find members by name
  cannot tell them apart.
- Whether PackIt itself opens an archive that is only `PEnd`, or one that mixes
  `PMag` and `PMa4`, was not tested. No specimen mixes them, so the editor adds
  members of the kind that is there.
