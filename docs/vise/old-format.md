# The old VISE container (`VISE`, 1992-1997)

The container used before `SVCT` ([`README.md`](README.md)): single compressed
files and folders next to an installer (`.vct`, often named "Compressed …"),
and small self-extracting archives. It has its own compression method.

## 1. Provenance and evidence

Clean-room prose, with the labels of [`README.md`](README.md) section 1.
**Everything here is Derived**: no description and no decoder was found, and
no program was run or disassembled. The method was worked out from the
compressed data alone.

Evidence: 75 headers surveyed. 9 archives (10 files) with 23 files in 41
non-empty forks unpacked. The format **has no checksum**, so the proof is indirect but
strong: every stream ends exactly at its last stored byte with exactly the
stated output size, no distance reaches before the start of the output, every
code table is complete, every unpacked resource fork has a header that agrees
with its length, and the texts are readable.

Not verified: self-extractors (2, header only), solid archives in several
parts (header only), three-part sets (one later part, header only), and nested folders.

## 2. Structure

The data fork contains, in this order: header, compressed data, catalog.
Integers are **big-endian**. Type and creator are `VCT2` / `VCT1` for plain
archives and `APPL` / `VCT3` for self-extractors, whose program is in the
resource fork; the data fork has the same layout.

### 2.1 Header

| Offset | Size | Field |
|--:|--:|---|
| 0 | 4 | `VISE` |
| 4 | 4 | identifier: a Macintosh time or 0; the same in all parts |
| 8 | 1 | version, 4 or 2 |
| 9 | 1 | part number from 1; 0 if there is only one part |
| 10 | 1 | number of parts; 0 if there is only one |
| 11 | 1 | mode: 4 = solid, 0 = separate streams |
| 12 | 4 | version 4: stored size of the solid stream over all parts; in mode 0, a size that is not needed. Version 2: 0 |

The rest depends on the version:

| Field | Version 4 | Version 2 |
|---|--:|--:|
| 0 (4 bytes) | 16 | - |
| file offset of the catalog; 0 in later parts | 20 | 16 |
| **data starts at** | **24** | **20** |

Survey: version 4 solid 66 headers, version 4 separate 8, version 2 one (only
mode 0). **DECISION**: reject other versions and modes.

### 2.2 Detection

**DECISION**. The four letters are weak, so all must hold:

1. The data fork starts with `VISE`; version 4 with mode 0 or 4, or version 2
   with mode 0.
2. Part number and number of parts are both 0, or 1 ≤ part ≤ parts, and
   parts ≥ 2.
3. Version 4: the value at 16 is 0. Version 2: the value at 12 is 0.
4. In a single file or part 1: the catalog offset lies behind the data start
   and before the end of the fork. The catalog has at least one record, and
   all its records of 80 bytes fit.
5. In solid mode with one part: the value at 12 plus 24 equals the catalog
   offset.
6. The byte 4 after the data start is `CD` (first stream, section 3). This
   does not apply to later parts and to archives without any data.

A later part passes rules 1 to 3 with catalog offset 0, and is reported as a
continuation.

### 2.3 Catalog

A 16-bit number of records, a 16-bit 0, then records of 80 bytes. In all
specimens the last record ends exactly at the end of the fork; **DECISION**:
allow further bytes.

| Offset | Size | Field |
|--:|--:|---|
| 0 | 1 | kind, below |
| 1 | 1 | unknown |
| 2 | 4 | Finder type |
| 6 | 4 | Finder creator |
| 10 | 2 | Finder flags |
| 12 | 4 | icon position |
| 16 | 2 | Finder folder field |
| 18 | 4 | created |
| 22 | 4 | modified |
| 26 | 4 | resource fork: size |
| 30 | 4 | resource fork: stored size (mode 0 only) |
| 34 | 4 | data fork: size |
| 38 | 4 | data fork: stored size (mode 0 only) |
| 42 | 2 | 0 |
| 44 | 4 | offset, below |
| 48 | 1 | name length, at most 31 |
| 49 | 31 | name; the bytes after it are garbage |

**The resource fork comes first**, both in the record and in the data.

Fields that do not apply are not cleared; they hold values left over from
the previous record. This concerns the stored sizes in solid mode and
**everything but the kind and the name in folder records**.

| Record | Version 4 | Version 2 |
|---|---|---|
| File | upper two bits of the kind are 0 (`33` seen) | the same |
| Start of a folder | kind bit `80` set, bit `40` clear | kind `00`, name ends with `:` |
| End of a folder | bits `80` and `40` both set (`C0`); the name repeats an earlier one | name is `::` |

**DECISION**: apply both sets of rules to both versions, end before start
before file. Remove one final `:` from a folder's name. An end without an
open folder, or a folder still open after the last record, is a warning.
Folders were seen only one deep; treat them as a stack.

Names and times are as in `SVCT` archives: MacRoman by default; seconds since
1904, local time.

### 2.4 Data

Every stream has a 4-byte unpacked size in front, which is included in all
stored sizes. After it comes the packed stream of section 3.

**Solid mode (4).** One stream for the whole archive. Its output is the forks
of all *file* records in catalog order: resource fork, data fork, resource
fork, data fork, … without gaps. The sum of the fork sizes of the file
records must equal the unpacked size.

**Separate streams (0).** Each non-empty fork has its own stream, in the same
order, back to back: the first one starts at the data start, and each occupies
its stored size. An empty fork has both sizes 0 and no stream. The unpacked
size in front must equal the catalog's.

In version 2 the offset field is the file offset of the file's first stream.
In version 4 it is 24 in solid and 0 in separate mode (seen only with one
file). **DECISION**: compute positions by adding up the stored sizes; in
version 2 use the offset field, and warn if the two differ.

### 2.5 Parts

The parts have equal identifiers, versions, modes and part counts, and
consecutive part numbers. The identifier can be 0, so also use the name:
the parts end in a number (`Compressed Toolbox Index.1`, `….2`).

The data of part 1 ends at its catalog. It continues at offset 24 of the next
part, up to the end of that part's data fork, and so on. Streams and forks
cross the boundary without regard to it. Verified on one set of two parts, in
separate mode; the data of the parts together had exactly the size the
catalog says. For solid archives, the value at 12 gives the total.

A missing part makes everything after its beginning unreadable. In separate
mode the streams before it remain good; in solid mode the output up to that
point does.

## 3. The packed stream

An LZ77 method with three static prefix codes for the whole stream. It
resembles PKZIP's *implode* but is not compatible with it.

| Bytes | Contents |
|---|---|
| 1 | `CD` |
| 1 + n | code lengths for literals |
| 1 + n | code lengths for match lengths |
| 1 + n | code lengths for distances (upper part) |
| rest | items |

There is no second set of tables, no end mark and no size of the packed data
in the stream. It ends when the unpacked size is reached. The rest of the last
byte is unused.

### 3.1 Code lengths

Each of the three tables is a count byte *n* and *n* bytes. Each of these
gives one code length for a run of consecutive symbols, from symbol 0:

- lower 5 bits: the code length, 0 to 31; 0 means that the symbol is not used;
- upper 3 bits: the number of symbols in the run, minus 1.

Example: `E0` is eight unused symbols; `22` is two symbols with codes of 2
bits. Symbols not reached have length 0. More than 256 symbols is an error.
The longest code seen has 18 bits.

### 3.2 Order of the symbols

Codes are given out in order of length. Among symbols of **equal length the
order is not the numerical one**. It is what one particular unstable sort
leaves behind, and it must be reproduced exactly.

Take a list of all 256 symbols in numerical order, **including the unused
ones** with length 0, always 256 also if the table was shorter. Sort it by
code length, ascending, with this quicksort. To sort the range from position
*l* to position *h*:

1. The pivot is the code *length* found at position (*l* + *h*) / 2, rounded
   down. Only the value counts; the entry may be moved later.
2. Put a left marker at *l* and a right marker at *h*.
3. Move the left marker right while the length there is less than the pivot.
   Move the right marker left while the length there is greater than the
   pivot. Both stop at an equal length.
4. If the left marker is not beyond the right one, exchange the two entries
   (also when both markers are on the same entry), and move the left marker
   one to the right and the right marker one to the left.
5. Repeat 3 and 4 until the left marker is beyond the right one.
6. Sort the range from *l* to the right marker if it has more than one entry,
   then the range from the left marker to *h* if it has more than one entry.

Afterwards drop the unused symbols from the front.

The depth of nesting is at most 256; sort the smaller range first or use a
fixed stack. The order in which the two ranges are sorted has no influence on
the result.

Check values. "Rest unused" means 256 entries in total.

| Code lengths from symbol 0, rest unused | Symbols in the resulting order |
|---|---|
| 2 2 2 2 | 1 0 3 2 |
| 1 2 3 3 | 0 1 3 2 |
| 3 × 8 | 2 3 0 1 6 7 4 5 |
| 4 × 16 | 5 4 7 6 1 0 3 2 13 12 15 14 9 8 11 10 |

### 3.3 Codes

Go through the sorted list and give out canonical codes: the first symbol
gets the code 0 of its length; each next one gets the previous code plus 1,
with zeros appended on the right if its length is greater. Then **invert all
bits** of every code. So the first symbol, one of the shortest, has all ones,
and the last one all zeros.

For lengths 1 2 3 3 above: symbol 0 is `1`, symbol 1 is `01`, symbol 3 is
`001`, symbol 2 is `000`.

In every table seen the codes are complete (no unused codes).
**DECISION**: an oversubscribed table is an error. An incomplete or empty one
is allowed; meeting a code that was not given out is an error.

### 3.4 Items

Bits are taken from each byte starting with the **least significant**. A
prefix code is read first bit first, that is, the leftmost bit of the codes
above comes first. A number of raw bits is read least significant bit first.

| First bit | Item | Next |
|---|---|---|
| 1 | literal | literal code: the byte itself |
| 0 | match | a length and a distance, in an order that depends on the version |

| Version | Order of the match fields |
|---|---|
| 4 | 8 raw bits (lower distance byte), distance code (upper distance byte), length code |
| 2 | length code, 8 raw bits (lower distance byte), distance code (upper distance byte) |

- **Match length** = length symbol + 3 (3 to 258).
- **Distance** = 256 × upper byte + lower byte + 3 (3 to 65,538). 3 means the
  third byte before the current position. So the window is a little over
  64 KiB.

A match can overlap its own output, which repeats it, as usual. A distance
beyond the start of the output is an error. In solid mode matches reach
across file boundaries.

A match that would exceed the unpacked size did not occur. **DECISION**:
treat it as damage. After the last item the position must be in the last byte
of the stored stream. **DECISION**: report unused bytes at the end as a
warning, and running out of input as an error.

## 4. Damaged input and limits

- There is no checksum. When a stream decodes without an error, report the
  file as good but *unverified*.
- A match needs at least 11 bits and gives at most 258 bytes, so the output is
  at most 188 times the size of the stream. Refuse larger claims before
  allocating.
- At most 65,535 records. Check all ranges against the fork.
- In solid mode an error affects all later forks; keep the forks completed
  before it.
- Encryption was not seen, and there is no field that could announce it.

## 5. Test vectors

Constructed for this document.

### 5.1 Stream, version 4

Text of 17 bytes, `¶` = `0D`: `ABCABCABCABC¶ABCD`.

| Table | Symbols and lengths |
|---|---|
| literals | 00: 3, 0D: 3, `A`: 2, `B`: 2, `C`: 3, `D`: 3 |
| match lengths | 0: 1, 6: 1 |
| distances | 0: 1, 1: 1 |

Resulting codes:

| Literals, in order | `B` | `A` | 00 | 0D | `D` | `C` |
|---|---|---|---|---|---|---|
| Code | 11 | 10 | 011 | 010 | 001 | 000 |

Length symbol 0 is `1`, 6 is `0`. Distance symbol 0 is `1`, 1 is `0`.

Items: `A`, `B`, `C`, match of length 9 at distance 3, `0D`, match of length 3
at distance 4, `D`. Stream with its size prefix, 30 bytes:

```text
00 00 00 11 CD 0D 03 E0 60 03 E0 E0 E0 E0 E0 E0
40 22 23 03 01 80 01 01 21 7B 00 A8 04 9C
```

| Bytes | Meaning |
|---|---|
| `00 00 00 11` | unpacked size 17 |
| `CD` | mark |
| `0D` + 13 bytes | literal table |
| `03` `01 80 01` | length table: symbol 0 has 1 bit, five unused, symbol 6 has 1 bit |
| `01` `21` | distance table: symbols 0 and 1 have 1 bit |
| `7B 00 A8 04 9C` | items |

The items as bits, in reading order:

| Bits | Item |
|---|---|
| `1 10`, `1 11`, `1 000` | `A`, `B`, `C` |
| `0 00000000 1 0` | match: lower byte 0, upper byte 0, length symbol 6 |
| `1 010` | 0D |
| `0 10000000 1 1` | match: lower byte 1, upper byte 0, length symbol 0 |
| `1 001` | `D` |
| `0` | unused |

### 5.2 The same stream, version 2

Only the item bytes differ, because the length code moves to the front:

```text
00 00 00 11 CD 0D 03 E0 60 03 E0 E0 E0 E0 E0 E0
40 22 23 03 01 80 01 01 21 7B 00 B0 0C 98
```

### 5.3 A complete archive

Version 4, solid, one part, 138 bytes: a file `ABC`, type `TEXT`, creator
`ttxt`, no resource fork, the data fork of 5.1.

```text
0000  56 49 53 45 B0 00 00 00 04 00 00 04 00 00 00 1E
0010  00 00 00 00 00 00 00 36 00 00 00 11 CD 0D 03 E0
0020  60 03 E0 E0 E0 E0 E0 E0 40 22 23 03 01 80 01 01
0030  21 7B 00 A8 04 9C 00 01 00 00 33 00 54 45 58 54
0040  74 74 78 74 00 00 00 00 00 00 00 00 B0 00 00 00
0050  B0 00 00 3C 00 00 00 00 00 00 00 00 00 00 00 11
0060  00 00 00 1E 00 00 00 00 00 18 03 41 42 43 00 00
0070  00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00
0080  00 00 00 00 00 00 00 00 00 00
```

| Position | Contents |
|---|---|
| 000C | stored size 30; 30 + 24 = 54 |
| 0014 | catalog at 0036 (54) |
| 0018 | the stream of 5.1 |
| 0036 | 1 record |
| 003A | record: kind `33`; data size 17 at 005C; offset 24 at 0066; name at 006A |

SHA-256 of the unpacked data fork:
`9e11efada4bf03924373c685ab1b0fec922f05618741995ee58c8c574c36cb98`; of the
archive: `11db3f31be6dc2144e11bd71132d74b6de4db4ff643152d11cfa6718fe99a26f`.

### 5.4 Longer checks

These vectors use few symbols, so an error in the sort (3.2) could pass. Use
the check values in 3.2 as unit tests, and at least one real archive with
full tables: in a table of 256 used literals a wrong order gives garbage
at once.

## 6. Open points

- The second byte of the record, the lower bits of the kind byte, and the
  value at header offset 12 in mode 0.
- The offset field of version 4 archives in separate mode with more than one
  file.
- Versions 1 and 3, if they exist, and version 2 in solid mode or in parts.
- Whether the letters `VISE` were also used by the DOS or Windows products.
