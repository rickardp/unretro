# StuffIt X (`.sitx`) container

Clean-room format specification: signature, element grammar, catalog, forks,
streams, the redundancy layer, encryption recognition. The compression
methods are in `codecs.md`, the preprocessing filters in `filters.md`.

## 1. Conventions and evidence

- All offsets and lengths are in bytes. An **archive offset** counts from the
  `S` of the signature.
- Byte strings are hexadecimal. Bit strings are written in reading order.
- **Stream**: the content of one data element. **U**: the number of bytes a
  stream has after decompression and filtering.

| Label | Meaning |
|---|---|
| VERIFIED | Holds on real archives, with a checksum or a full parse as proof |
| OBSERVED | Constant or consistent in real archives, but the meaning is inferred |
| BLACK-BOX | Checked by giving a hand-built archive to `lsar`/`unar` 1.10.7 |
| SOURCE-ONLY | Stated by a reference only; no specimen |
| DECISION | Chosen by this document |

**Corpus.** 3,476 files collected by format and by extension from an index of
old CD images and mirrors, 5 from the Internet Archive, and 48 test files
(StuffIt Deluxe 7 on Mac OS 9 and X, StuffIt Deluxe 2009 and 2010 on Windows,
CC0). Four self-extracting programs from the last group were examined later. 3,522 of these are complete StuffIt X archives, some of them the same
archive in different wrappers; the others are cut short or not StuffIt X. They
span about 2002 to 2023. In every complete archive the element list parses to its
end element at the last byte of the file (with a redundancy layer: see 7.3), and
all 3,527 unencrypted catalogs are consumed to their last byte. All 4,213
unencrypted streams in supported methods (about 3,800 distinct) reproduce the
stored CRC-32. "VERIFIED" without more words refers to this corpus.

## 2. Finding the archive

### 2.1 Signature

| Offset | Bytes | Meaning |
|---:|---|---|
| 0 | `53 74 75 66 66 49 74` | ASCII `StuffIt` |
| 7 | `21` (`!`) | Binary archive. VERIFIED |
| 7 | `3F` (`?`) | Text-encoded (base-N) archive. SOURCE-ONLY; the encoding is not known |
| 8 | first element | see section 3 |

**Detection rule.** The eight bytes `StuffIt!`, and the low six bits of byte 8
equal to hexadecimal 21. Those six bits are the flag bit 1 and the element
type 7 (root), which starts every real archive (byte 8 is `A1` or `61` in all
specimens). Then the root element must parse (section 3).
This rejects plain text containing the words `StuffIt!`. Do not confuse it with:

- StuffIt 5 archives, which start `StuffIt (c)1997-` (byte 7 is a space);
- classic archives, which start `SIT!`.

`StuffIt?`: recognise, and report "unsupported: text-encoded StuffIt X"
(DECISION). The reference does the same.

### 2.2 Wrappers

An archive is often inside MacBinary, BinHex 4.0 or AppleSingle, and then is
the **data fork**. Finder type is `SITX`, creator `SIT!`. VERIFIED on the
StuffIt 7 test files and about 400 BinHex files. The resource fork is not
needed. A file called `.sit` can hold StuffIt X and a file called `.sitx` can
hold a classic archive: go by content only (VERIFIED for both).

### 2.3 Self-extracting archives

StuffIt Deluxe for Windows makes self-extracting programs. VERIFIED on four
files, two from the 2009 and two from the 2010 version: a 32-bit Windows program
packed with UPX (sections `UPX0`, `UPX1`, `.rsrc`), and directly behind the raw
data of its last section an ordinary archive that runs to the end of the file.
The archive starts at offset 481,280 (2009) or 209,408 (2010), so it is found by
the end of the last section as well as by a search. Nothing in the program
refers to it otherwise. Its offsets (section 9) count from the signature.

The archives differ from others only in this: the root value is 5 (2009) or 7
(2010), with attributes 8 = 1 and 10 = 6, and the catalog is compressed with
method 6 (Iron), not 0. In two of them each fork element follows its file at
once, before the catalog.

DECISION: in a file that begins with an
executable header, search for `StuffIt!` and accept the first position where
the detection rule holds **and** the element list parses up to and including
the first catalog element. The four programs contain the word `StuffIt` but not
the signature; others may, so the parse check is needed.
Without executable header only offset 0 is accepted.

### 2.4 Split files

Two unrelated things exist:

- Element type 15 has the name "segment index" in the reference, so StuffIt X
  has a multi-part form of its own. Not understood, no specimen.
- The older StuffIt "segment" wrapper, which can carry any file. SOURCE-ONLY.
  Each part is a 100-byte header followed by payload. All integers big-endian:

| Offset | Size | Meaning |
|---:|---:|---|
| 0 | 2 | `B0 56` |
| 2 | 1 | 0 |
| 3 | 1 | Part number, from 1 |
| 4 | 1 | Name length, 1 to 63 |
| 5 | 63 | Name of the whole file, no zero byte within the name length |
| 68 | 4 | Finder type |
| 72 | 4 | Finder creator |
| 76 | 2 | Finder flags |
| 78 | 4 | Creation time, seconds since 1904-01-01 |
| 82 | 4 | Modification time, same |
| 86 | 4 | Resource fork length of the whole file |
| 90 | 4 | Data fork length of the whole file |
| 94 | 6 | Not used by the reference |

  Parts of one set have equal name length, name and bytes 68 to 93. The
  payloads joined in part order are the resource fork followed by the data
  fork; the data fork can be the `.sitx` file.

## 3. Bits, numbers and strings

VERIFIED throughout.

**Bit order.** Bits are taken from each byte starting with the least
significant. "Align" means: skip the unread bits of the current byte; nothing
is skipped at a byte boundary.

**Fixed-width integers** in the catalog are written as whole bytes, most
significant byte first, but each byte is read as 8 bits from the *current bit
position* (least significant first). They are not aligned.

**P2 number.** A variable-length unsigned number:

1. Count bits up to and including the first 0 bit. The count is n (at least 1).
2. Read bits, the first having weight 1, the next 2, then 4 and so on, until n
   of them were 1.
3. Add the weights of the 1 bits and subtract 1.

| Value | Bits | Written alone, padded to bytes |
|---:|---|---|
| 0 | `0 1` | `02` |
| 1 | `0 01` | `04` |
| 2 | `10 11` | `0D` |
| 3 | `0 001` | `08` |
| 4 | `10 101` | `15` |
| 5 | `10 011` | `19` |
| 6 | `110 111` | `3B` |
| 14 | `1110 1111` | `F7` |
| 15 | `0 00001` | `20` |
| 16 | `10 10001` | `45` |
| 255 | `0 000000001` | `00 02` |
| 1024 | `10 10000000001` | `05 10` |
| 65536 | `10 10000000000000001` | `05 00 04` |
| 4294967296 | `10 100000000000000000000000000000001` | `05 00 00 00 04` |

Limits (DECISION): n above 64, or a weight above 2 to the power 63, is
corrupt. The value plus 1 is held in 64 unsigned bits. A value with a use as
length, count or offset is range-checked before any narrowing.

**String.** A P2 length L at the current bit position, align, then L raw
bytes. No terminator. The next item starts at the byte after the string.

## 4. Elements

The archive after the signature is a list of elements. VERIFIED.

### 4.1 Element header

Every element starts at a byte boundary (align first), then without gaps:

1. one **flag** bit;
2. the **type**, P2;
3. **attributes**: pairs of P2 key and P2 value; a key 0 ends the list and has
   no value;
4. **algorithms**: pairs of P2 key and P2 value; a key 0 ends the list and has
   no value. Key 4 carries a **second** P2 value after the first.

Then the type-specific part follows at once, still at bit granularity.

The flag is 1 on every element of the corpus, except on some boundary elements
(section 4.7). Ignore it otherwise.

### 4.2 Attribute keys

| Key | Meaning |
|---:|---|
| 1 | Object identifier (entries, catalogs and streams share one number space) |
| 2 | Parent identifier. For an entry: its folder, 0 for the root. For a fork: the entry it belongs to |
| 3 | On a fork: identifier of its data stream |
| 4 | On a fork: index of the fork inside the stream, from 0 |
| 5 | Length: of the fork, or the unpacked length U of a stream or catalog; on a clue the size of its payload |
| 6 | Identifier of the catalog that describes this entry (section 5.4). Absent means the first catalog |
| 7 | Index of the entry's record in that catalog, from 0 |
| 8 | On the root only: 0 or 1. OBSERVED, 2009 and later; meaning unknown |
| 10 | On the root only: always 6, present when attribute 8 is 1. OBSERVED, unknown |

Unknown keys: keep the pair for diagnostics, continue. A repeated key within
one element: corrupt (DECISION; never seen).

### 4.3 Algorithm keys

| Key | Role | Values |
|---:|---|---|
| 1 | Compression | table below; **absent means stored** |
| 2 | Checksum of the unpacked stream | 0 = CRC-32 (VERIFIED). Others unknown |
| 3 | Preprocessing filter | table below; absent means none |
| 4 | Encryption, with key length in bytes as second value | section 8 |
| 5 | Redundancy layer, on the root element only | 0 (VERIFIED, section 7) |
| 6 | Checksum of the *stored* stream | 0 = CRC-32 (VERIFIED, section 6.2) |

Compression values:

| Value | Name in the reference | Leading parameters inside the stream | Evidence |
|---:|---|---|---|
| absent | stored | none | BLACK-BOX |
| 0 | Brimstone (PPMd) | memory exponent byte, order byte | VERIFIED |
| 1 | Cyanide | see `codecs.md` | VERIFIED |
| 2 | Darkhorse | window exponent byte | VERIFIED |
| 3 | Deflate variant | window exponent byte, 15 | VERIFIED |
| 4 | Blend (switches between 0, 1 and 2) | see `codecs.md` | VERIFIED |
| 5 | Not compressed, scrambled with RC4 under a one-byte key stored in the stream | three bytes, the third is the key | VERIFIED |
| 6 | Iron | see `codecs.md` | VERIFIED |
| 7 | JPEG recompression | | seen (2009 and later); no decoder known |
| 11 | PNG recompression | | seen in one archive from 2017; no decoder known. The stream is the PNG file with the zlib data of its chunks replaced by Iron streams |
| 8, 9, 10, 12 and up | unknown | | never seen |

Filter values: 0 English text, 1 BIFF, 2 x86, 3 PEFF, 4 M68k, 5 SPARC, 6 TIFF,
7 WAV, 8 WRT. Names from the reference. 0, 1, 2, 4 and 6 occur in the corpus and are
specified in `filters.md`. No filter value above 8 is known.

The order of the pairs varies (real archives write checksum, filter,
compression, encryption). Look the keys up; do not depend on order. When
unpacking, undo encryption, then compression, then the filter.

An unknown algorithm key on a data element makes that stream "unsupported"
(DECISION). An unknown value of a known key also does.

### 4.4 Element types

| Type | Name | Part after the header | Evidence |
|---:|---|---|---|
| 0 | End | none; ends the archive | VERIFIED |
| 1 | Data | data stream and checksum stream (4.5) | VERIFIED |
| 2 | File | none | VERIFIED |
| 3 | Fork | one P2: the fork type (5.3) | VERIFIED |
| 4 | Folder | none | VERIFIED |
| 5 | Catalog | data stream and checksum stream | VERIFIED |
| 6 | Clue | align, then as many bytes as attribute 5 says; always `A2 A2` | VERIFIED |
| 7 | Root | one P2: 0, 2, 5 or 7 seen; meaning unknown | VERIFIED |
| 8 | Boundary | none | VERIFIED |
| 9 | Archive record (no name in the reference) | none | VERIFIED (section 5.5) |
| 10 | Receipt | unknown layout | SOURCE-ONLY |
| 11 | Index | data stream and checksum stream | VERIFIED |
| 12 | Locator | same | VERIFIED |
| 13 | ID | same | SOURCE-ONLY |
| 14 | Link | same | VERIFIED |
| 15 | Segment index | same | SOURCE-ONLY |
| 16 and up | unknown | assume the same | SOURCE-ONLY |

Type 10 stops the walk: its length is unknown. Deliver what was listed so far
as **incomplete**. Types 13, 15 and above 15 are skipped with a finding.

A clue is a synchronisation mark for damaged archives; it carries no data for a
reader. Attribute 5 absent on a clue: treat as 0.

### 4.5 Data stream and checksum stream

VERIFIED. After the element header:

1. Align. Read a P2 **block size**. If it is 0 the data stream ends.
2. Otherwise align; that many raw bytes follow. Go back to step 1.

The stored stream is all block contents joined. Block boundaries have no
meaning for the decoders (writers use 65,536-byte blocks for large streams, and
the link element uses one-byte blocks).

The checksum stream follows directly in the same form (align before it). It is
empty (a single size of 0) when there is no checksum. When a checksum algorithm
is present its content is 4 bytes: the CRC-32, most significant byte first.
After both streams, align; the next element begins.

### 4.6 Order of elements

Real archives follow this order; clues may stand between any two.

root, [link], [boundary], then one or more **sections**, [index, locator], end.

A section is: files and folders; one catalog; forks; one boundary; data
streams. Entries and forks can be interleaved, and forks can precede the
catalog (VERIFIED), so collect everything first and join by identifier at the
end. A folder always precedes the entries inside it. Forks always precede the
data stream they refer to. Data streams are **not** in identifier order.

### 4.7 Boundary and sections

VERIFIED on an archive made in three steps and on the StuffIt 7 files.
A boundary with flag 1 stands in the last section; flag 0 means that further
sections follow. A new section is what StuffIt appends when files or a comment
are added to an existing archive. An archive that began empty has a boundary
with flag 0 right after the root. A reader need not check the flag: it reads
until the end element.

How a deletion or replacement in an existing archive is recorded is unknown; no
specimen shows one.

## 5. Entries, forks and catalog

### 5.1 Files and folders

Types 2 and 4 carry attributes 1 (identifier), 2 (parent) and 7 (record
index), and 6 (catalog identifier) in later sections. In a first section the
catalog has identifier 1, the entries 2, 3 and so on in order, and streams
continue the numbering. Do not rely on that.

### 5.2 Forks and solid streams

A fork element says: "the fork of entry (attribute 2) is number (attribute 4)
in stream (attribute 3) and is (attribute 5) bytes long". A stream is the
concatenation, in index order, of its forks. So the offset of a fork is the sum
of the lengths of the forks with lower index. VERIFIED on 185 streams with two
or more forks. One stream can mix data and resource forks of different files.

- Several forks may name the same stream and index with the same length: the
  files share contents (duplicates stored once). BLACK-BOX. Different lengths
  for one slot: that stream is corrupt.
- The indexes can have gaps. An empty file has no fork element, but its index is
  left out of the numbering (VERIFIED: one stream of 822 forks has 0 to 822
  without 810, and the lengths of the forks add up to U).
- U is attribute 5 of the **data element**. It equals the sum of the fork
  lengths in every stream made of fork types 0 and 1 (VERIFIED). A mismatch
  there is corrupt.
- A stream that no fork refers to is ignored. A fork whose stream is missing:
  report the fork as truncated.
- A file without any fork is an empty file. VERIFIED on two archives. No fork
  has length 0.

### 5.3 Fork types

| Type | Meaning |
|---:|---|
| 0 | Data fork. VERIFIED |
| 1 | Resource fork. VERIFIED |
| 3 | Thumbnail of an image file, itself a small JPEG file (StuffIt 2009 and later). VERIFIED by decoding. Its attribute 5 is the length of the *image's data fork*, not of the thumbnail; the true length is attribute 5 of the data element |
| others | unknown |

DECISION: list types 0 and 1. Ignore type 3 and unknown types, with one finding
for unknown types. Every type 3 fork seen is alone in its stream; if one shares
a stream with other forks, treat that stream as corrupt.

### 5.4 Catalog

A catalog element's stream (attribute 5 = U) holds the metadata. Real ones
are compressed with method 0, those of self-extracting programs with method 6
(section 2.3). It has no checksum: the checksum stream is empty.
It can be encrypted (section 8).

It consists of one **record** for each entry that refers to it, in the order of
attribute 7. An entry refers to the catalog whose identifier is its attribute
6, or to the first catalog if it has none. All records are read as one bit
stream.

A record is a list of fields: a P2 key, then the value. Key 0 ends the record;
then align. The next record begins at that byte boundary.

| Key | Value | Meaning | Evidence |
|---:|---|---|---|
| 1 | string | Name (5.6) | VERIFIED |
| 2 | 64-bit integer | Modification time (5.7) | VERIFIED |
| 3 | 32-bit integer | Unknown | SOURCE-ONLY |
| 4 | 32 bytes, each read as 8 bits | Finder information of a file | VERIFIED |
| 5 | 32 bytes, same | Finder information of a folder | VERIFIED |
| 6 | 1 byte P, then 32-bit mode; if P is not 0 also 32-bit user and 32-bit group | Unix permissions | VERIFIED |
| 7 | P2 | Unknown | SOURCE-ONLY |
| 8 | 64-bit integer | Creation time | VERIFIED |
| 9 | string | Comment. Often present and empty | VERIFIED |
| 10 | P2 count, then for each component: **align**, string | Original path or name; always one component, equal to the name | VERIFIED |
| 11 | string | Unknown | SOURCE-ONLY |
| 12 | string | Unknown | SOURCE-ONLY |

Fields appear in ascending key order, but do not require that. The alignment
in key 10 *before the length* of each component is essential, and unlike all
other strings: without it the record is misread (section 10).

An unknown key cannot be skipped. One source says that keys above 12 begin with
a P2 length followed by that many bytes, without evidence. DECISION: on an
unknown key, stop reading this catalog, keep the fields read so far, name the
remaining entries by identifier, and mark the listing incomplete. The data is
still reachable, because forks do not depend on the catalog.

A record without a name, and an encrypted catalog, give generated names (for
example `unnamed-2`), marked as such.

**Finder information.** For files (key 4): bytes 0 to 3 type, 4 to 7 creator,
8 to 9 Finder flags, 10 to 13 icon position (vertical, horizontal), 14 to 15
window, 16 to 31 the extended part (byte 24 script, 25 extended flags). For
folders (key 5): 0 to 7 window rectangle, 8 to 9 Finder flags, 10 to 13
position, 14 to 15 view, 16 to 31 extended. These are the ordinary 16 + 16 byte
Finder structures, big-endian. All zero is normal on Mac OS X files.

**Symbolic links.** Type `slnk`, creator `rhap`: the data fork is the link
target. BLACK-BOX for the recognition; no specimen.

**Permissions.** Mode is an ordinary Unix mode. Mac archives store only the
permission bits (for example octal 755) with user and group; Windows archives
store file type bits too (octal 100666, 40777) and no user or group. Mask with
octal 7777 and take the kind of entry from the element type.

### 5.5 Archive comment

VERIFIED on 4 wrapped copies of one archive from two systems. An element of
type 9 has attributes 6 (a catalog identifier) and 7 (0). It claims a record of
that catalog, exactly like a file, but describes the archive as a whole. The
record in the specimens has only key 9: the comment. Such a catalog, here with
identifier 15, follows the data streams of the first section.

So when assigning records, elements of type 9 take part along with types 2 and
4. A second catalog without any claimant is ignored.

### 5.6 Names

UTF-8, as stored by Mac OS X with accents decomposed (VERIFIED: `Macinto`,
combining acute accent, `shico...`; `Snood 3.0` followed by a florin sign as
`C6 92`). Classic Mac OS names contain ordinary control characters (`Icon` +
carriage return). Invalid UTF-8: DECISION, decode as Mac Roman.

A name is one path component. The path comes from the chain of parents.
A name that is empty, `.` or `..`, or contains `/`, a backslash or a zero byte
must be neutralised before use as a path.

### 5.7 Times

Unsigned count of 100-nanosecond units since 1601-01-01 00:00:00 UTC
(VERIFIED for the scale and epoch; UTC is supported by files whose times are
exactly 05:00:00 on 2001-01-01, midnight in the United States' Eastern zone).
Mac files have whole seconds; Windows files have fractions.

- 95616288000000000 is 1904-01-01 00:00:00, the Mac zero date. It means "not
  set" and is common as creation time.
- 126227988000000000 is 2001-01-01 05:00:00.
- 0, and values beyond year 9999: treat as absent.

## 6. Checksums

### 6.1 Unpacked data (key 2, value 0)

CRC-32 as in ZIP: reflected polynomial `EDB88320`, initial value `FFFFFFFF`,
final inversion. `123456789` gives `CBF43926`. It covers the U bytes of the
whole stream after decompression **and** after the filter. There is no checksum
per fork, so a fork is proven only when its whole stream has been decoded.

DECISION: a reader that delivers a fork of a multi-fork stream decodes the
stream to its end and verifies, or reports the fork as unverified.

### 6.2 Stored data (key 6, value 0)

Used in place of key 2 on methods 7 and 11. Same CRC-32, but over the stored
stream as it is in the archive. With encryption (section 8) the 2-byte prefix and
the initialisation block are left out, and the ciphertext is what is covered.
VERIFIED on 9 plain streams and one DES stream. Such a stream has no check
of the unpacked result.

### 6.3 Others

The catalog has none. The index has key 2. The redundancy layer has its own.
An absent or empty checksum gives "unverified", not an error.

## 7. Redundancy layer

StuffIt's "recovery" option. No existing open decoder reads it. VERIFIED on 11
archives (5 distinct, from StuffIt 7, 2009 and 2010) with every CRC inside correct.

### 7.1 Recognition

The root element has algorithm key 5. Value 0 is specified here; other values:
"unsupported". The root element's P2 follows as usual, then align. What follows
is **not** elements but packets. The payload recovered from them is the element
list, beginning with the element after the root.

### 7.2 Packets

Packets are packed without gaps, to the end of the file. Integers are
big-endian.

| Offset | Size | Meaning |
|---:|---:|---|
| 0 | 1 | Tag: `B1` data packet, `B2` data packet with parameters |
| 1 | 3 | Sequence number, 0 to 255, restarts at 0 in each group |
| 4 | 8 | Parameters, only with tag `B2` |
| 4 or 12 | 4 | CRC-32 (section 6.1) of everything from offset 1 up to here |
| 8 or 16 | 1020 | Payload |
| 1028 or 1036 | 1 | `B3` |

So packets are 1,029 or 1,037 bytes. Packet 0 of each group has tag `B2`, as
has every 8th or every 32nd packet after it; all copies in a group are equal.

Parameters:

| Size | Meaning |
|---:|---|
| 3 | Number of codewords in the group, always 1024 |
| 3 | F: number of full codewords holding data |
| 1 | k: data bytes in a codeword (223 or 247 seen) |
| 1 | R: number of data bytes in codeword F, the partial one |

### 7.3 Groups

A group is 256 packets. Their payloads joined are 261,120 bytes = 1024
codewords of 255 bytes, interleaved: byte j of codeword c is at position
j × 1024 + c, with j from 0 to 254 and c from 0 to 1023.

In each codeword, bytes 0 to k−1 are data, bytes k to 254 parity.

The payload of the group is: the k data bytes of codeword 0, then of codeword
1, up to codeword F−1, then the first R data bytes of codeword F. A full group
has F = 1024 and R = 0 and is followed by another group. F × k + R bytes in
all. Join the payloads of all groups.

The element list ends inside this data. Behind the end element, exactly k
further bytes without meaning follow; ignore them.

Example, first packet of a real file (k = 223): `B2 000000 000400 00000A DF 37
2C426CF6`: sequence 0, 1024 codewords, 10 full ones, k = 223, R = 55, CRC. The
payload is 10 × 223 + 55 = 2,285 bytes, and the end element is at byte 2,061.

### 7.4 Parity

Reed-Solomon code over the field of 256 elements with reduction polynomial
x^8+x^7+x^2+x+1 (hexadecimal 187); the generator is a = 2. With codeword bytes
c(0) to c(254), for every i from 1 to 255−k the sum over j of c(j) × a^(i×j) is
zero. VERIFIED by recomputing the parity of real codewords for both k.

Test vectors:

| k | Data bytes | Parity bytes |
|---:|---|---|
| 247 | `01`, then 246 zeros | `57 C9 7D 1C 1B 03 A9 79` |
| 247 | `00 01 02` ... `F6` | `0A 47 2E 9A 22 C6 17 64` |
| 223 | `01`, then 222 zeros | `3B B6 87 77 CD DB B3 FB C5 AC E8 4C F2 54 0D 85 82 0D FE B1 37 AB B5 99 E5 B9 3C F2 97 9E 3F 95` |
| 223 | `00 01 02` ... `DE` | `31 4F 1F C5 94 77 64 C2 2C 17 9A 0A A0 51 22 3D 61 D8 9C 2C 09 73 E6 A0 95 AA 9F 58 C9 18 B8 B9` |

Correction is optional (DECISION). A minimal reader ignores the parity and
relies on the stream checksums. A reader may correct up to (255−k)/2 wrong bytes
in a codeword at unknown places, or up to 255−k bytes of packets known to be
missing. Interleaving puts each packet's damage in different codewords.

### 7.5 Errors

A wrong tag, header CRC, sequence number, closing `B3`, parameter mismatch
within a group, k outside 1 to 254, codeword count other than 1024, F above
1024, F = 1024 with R not 0, or R above k: report the
archive as damaged. A minimal reader stops at the group concerned and lists
what earlier groups give, as incomplete. A missing last group (one specimen is
cut short this way) gives an incomplete listing.

## 8. Encryption

Recognition only. A data or catalog element with algorithm key 4 is encrypted.
VERIFIED against test files whose cipher is known:

| Value | Cipher | Second value (key bytes) | Block after the prefix |
|---:|---|---:|---:|
| 0 | AES (also the default of StuffIt 7) | 32 | 16 |
| 1 | Blowfish | 16 | 8 |
| 2 | DES | 8 | 8 |
| 3 | RC4 | 64 | 64 |

The stored stream is a 2-byte prefix (`45 45`, `55 7B`, `45 60`, `CD 6A` in the
order of the table), a block that differs per stream (initialisation vector or
salt), then ciphertext as long as the unencrypted stored stream. The checksum
of key 2 is still that of the unpacked plain data. How the key derives from the
password was not studied.

- Report every fork in the stream as "encrypted, unsupported". Names, sizes and
  dates remain available when the catalog is not encrypted (the usual case).
- When the catalog is encrypted too (one specimen), files, folders, sizes and
  the tree are known, but not names. List with generated names.
- Method 5 is not encryption: the key is in the stream.

## 9. Index, locator, link

Not needed for reading. Do not trust them. OBSERVED in every archive that has
them:

- **Index** content: a P2 count of streams, then for each, in the order of the
  identifiers: P2 1, the stream's identifier, P2 1, the archive offset of its data
  element, P2 2, a length, P2 0. The length is 6 plus the length of the data stream
  with all its sizes (the closing size 0 included, the checksum stream excluded).
  The 6 stands for the element header, whatever its real length is (VERIFIED on 2,404
  streams; headers have 5 to 10 bytes).
- **Locator** content: P2 numbers 3, 9, 2, 1056, 3 and D. D is the distance
  from the first content byte of the locator back to the start of the index
  element.
- **Link**: contains a file name that ends in `.sidx` (a separate search index
  of StuffIt Deluxe).

## 10. Observed implementation gaps

In the reference (and in `lsar`/`unar` 1.10.7, confirmed by running it):

1. Catalog key 10: the alignment before each component is not done. The record
   is misread; depending on the bits that follow, listing fails ("unknown tag",
   "attempted to read more data"), or a damaged string is read without notice.
   All StuffIt 7 test files and many small archives fail this way.
2. Attributes 6 and 7 of entries are not used: every catalog is applied to all
   entries from the first. Archives with several sections or a comment fail.
3. The redundancy layer is not recognised: garbage is parsed as elements.
4. Filter 4 (M68k) is unsupported.
5. The length of streams with thumbnails is taken from the fork.
6. Lengths are narrowed to 32 bits or signed types without a check; the second
   P2 reader has no limit on the bit count; block and string sizes are not
   compared with the file size before allocation.
7. Encrypted streams are recognised only when a fork is opened, without the
   cipher's name.

## 11. Safety requirements

1. Bound every P2 as in section 3, and every length by the bytes that remain
   before reading or allocating.
2. Each element takes at least one byte, so the walk ends; still limit the
   number of entries, forks, attributes per element and sections. Each attribute
   pair consumes bits, but duplicates are errors.
3. Parent chains can be cyclic, self-referring, or name a file or a missing
   identifier. Resolve with a depth limit and a visited check; put orphans at
   the root with a finding. Duplicate entry identifiers: corrupt.
4. Fork index (attribute 4) is untrusted: do not allocate up to it; sort and
   check for gaps instead. Fork offsets are sums with overflow checks.
5. U and the sum of fork lengths are untrusted; apply the caller's per-fork and
   per-archive output limits. Many forks may share one slot: count what is
   delivered, not only what is decoded.
6. Solid streams: reading fork after fork must not decode the stream anew each
   time (quadratic work). Keep a decoder position or cache.
7. Key 10's count is bounded by the bytes left in the catalog. Catalog U is
   limited (DECISION: 256 MiB, and no more than the caller's limit).
8. The redundancy layer never yields more than its input; no recursion: a root
   element inside its payload is an error.
9. Search for a signature in executables with a bound on candidates.

## 12. Test vectors

**A. One file, catalog and data stored without compression** (synthetic, 136
bytes). Name `a.txt`, modification time 127205722630303750, type `TEXT`,
creator `ttxt`, mode octal 644, user 501, group 20, comment `Hi`, one key 10
component, 18 bytes of data `Hello, StuffIt X!` + LF.

```
53 74 75 66 66 49 74 21 A1 0A 9B DD 42 15 33 99 6F A9 B7 04 CC 61 2E 74 78 74
1D 30 CC EE 6E 64 0C 6B 50 A9 8A B0 A8 E8 E8 F0 E8 00 00 00 00 00 00 00 00 00
00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 F6 00 00 80 00 52 00 80 80 7A 00
00 00 8A B4 01 48 69 5B 02 19 61 2E 74 78 74 02 02 02 B1 1B B1 9A 37 55 4B 05
49 CC 9B B6 02 9B 48 65 6C 6C 6F 2C 20 53 74 75 66 66 49 74 20 58 21 0A 02 15
EF 62 F3 1C 02 55
```

| Offset | Element |
|---:|---|
| 8 | Root, no attributes, value 0 |
| 10 | File: identifier 2, parent 0, record 0 |
| 14 | Catalog: identifier 1, length 74, no algorithms; 74 bytes; empty checksum |
| 96 | Fork: entry 2, stream 3, index 0, length 18; type 0 |
| 102 | Boundary |
| 104 | Data: identifier 3, length 18, checksum algorithm 0; CRC-32 `EF62F31C` |
| 135 | End (`55`) |

**B. Real headers.** `A1 0A` is a root with value 0; `A1 36` root with value 2;
`61 C9 ED AE` begins a root with attributes 8 = 1 and 10 = 6; `F7 DC 0A A2 A2` a
clue; `9B DD 42 15` a file with identifier 2, parent 0, record 0; `55` the end
element; `A1 59 05` a root with algorithm 5 = 0 (redundancy).

**C. Archive comment.** The unpacked second catalog of a real file, 15 bytes,
`E9 1A 54 65 73 74 20 43 6F 6D 6D 65 6E 74 02`: key 9, length 12,
`Test Comment`, key 0.

## 13. Not known

Multi-part StuffIt X, the text-encoded form, receipts, deletions, catalog keys
3, 7, 11, 12, the root's values, key derivation,
duplicate files stored once, symbolic links: no specimen in 3,522
archives.

## 14. Clean-room feedback

Notes of the implementer, from the specimens:

- Self-extracting programs, gaps in the fork indexes and empty files were not
  known when this document was written. Sections 2.3, 5.2, 5.4 and 13 have been
  corrected.
- Folders come before their contents in every archive, as section 4.6 says. The
  implementation relies on it: an entry whose folder has not been seen is put at
  the root, which also rules out cycles.
- A catalog can be longer than the records that entries claim only in made-up
  files; reading stops at the last claimed record.
- The payload check of section 7.3 can be relaxed for a file that is cut off in
  the parity bytes: the data is complete once the first (k - 1) × 1024 + F bytes
  of a group (one more if R is not 0) are there.
- The limits for P2 numbers here (64 one bits) and in `codecs.md` (63) differ. No
  file comes near either.
- A file without attributes takes two bytes in the archive and several hundred in
  memory, so files and folders have a limit of their own, 2^20.

- Section 9 gave the length in the index as that from the start of the element. It
  is not: a header counts as 6 bytes. An editor has to make the index again, as
  all offsets behind a change move.
- Four intact archives of the corpus have another index. In one an entry has no length.
  One lists 46 streams although the archive has 3, and none of the entries fits any of
  them. Two list nothing (a count of 0) although they hold 23 and 24 streams. An editor can
  leave an empty index empty; what the others should become is not known.

Notes on writing, from the implementer of the editor (unretro):

- Catalog records do not depend on their place, so the bytes of unchanged ones can be
  copied into a new catalog. All records of the corpus are the same bytes
  again after reading and writing them.
- The redundancy layers of the 5 distinct specimens are reproduced byte for byte by
  this: parameters on packets 0, 8, 16 and so on for k = 223 and on every 32nd for
  k = 247; zeros in the unused part of the last codeword, and unused codewords
  all zero. Archives with the layer have no index.
- unar reads what the editor writes: new entries whose record has only a name, new
  sections, entries of an earlier section with renumbered records, and clues of any
  length. The behaviour of StuffIt itself on such archives was not tested.

## 15. Provenance

| Source | Licence | Used for |
|---|---|---|
| XADMaster (The Unarchiver), StuffIt X and split-file parsers and their utilities | LGPL 2.1 or later | Element grammar, catalog keys, names of algorithms, split wrapper |
| XADMaster wiki, page `SitxSpecs` | no licence stated | same, prose |
| `ssokolow/stuffit-test-files` | CC0 / public domain | Specimens for ciphers, comment, redundancy |
| `discmaster.textfiles.com`, Internet Archive | specimens only | Corpus |

No vendor source or program was read or run. Sections 4.7, 5.4 (attribute 6
and the alignment in key 10), 5.5, 6.2, 7, 8 and 9 come from the study of
specimens and are in no reference.
