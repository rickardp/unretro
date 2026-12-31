# The 7z archive container

Format specification for clean-room implementation. It describes everything in a 7z archive except
the coding methods: finding the archive, its headers, how packed streams pass through a graph of
coders, how the result is divided into files, and what is stored about each file. It contains no
program code and no pseudo-code. Provenance is in [`README.md`](README.md).

Contents: 1 conventions; 2 overall layout; 3 signature header; 4 numbers and bit lists;
5 property IDs; 6 the header; 7 streams information; 8 folders and coder graphs; 9 substreams and
digests; 10 files information; 11 method IDs; 12 encryption; 13 volumes; 14 self-extractors and
trailing data; 15 damage; 16 hostile archives; 17 evidence; 18 open questions.

## 1. Conventions

All fixed-size integers are little-endian. Bytes in code style are hexadecimal; other numbers are
decimal unless prefixed `0x`. CRC-32 is the usual one (reflected polynomial 0xEDB88320, initial
value and final XOR of all ones; the ASCII digits `123456789` give 0xCBF43926).

| Term | Meaning |
|---|---|
| **S** | Position of the signature in the file: 0, or larger behind a self-extractor |
| **base** | S + 32, the first byte after the signature header. Every offset in the archive counts from here |
| packed stream | A run of packed bytes in the archive |
| folder | One or more coders joined into a graph with one final output. 7-Zip's user interface calls it a block |
| substream | The part of a folder's output that is one file |
| solid | Said of a folder with more than one substream |
| finding | A note on the archive or an entry. It does not stop anything |

Labels: **DECISION** is a choice made by this document, not a fact about the format.
**UNTESTED** marks a statement taken from the sources that no archive has confirmed. Unlabelled
statements were seen in archives (section 17). "7-Zip" means the behaviour of `7zz` 26.01.

## 2. Overall layout

| Part | Position |
|---|---|
| Signature header, 32 bytes | S |
| Packed streams of the files | from base, normally |
| Packed streams of the header, if it is packed | after those, normally |
| The *next header*: the header itself or a description of the packed header | base + next header offset |

The next header is normally the last thing in the archive. Files are found only through it: a
packed stream has no local header, marker or name.

## 3. Signature header

| Offset | Size | Field |
|---:|---:|---|
| 0 | 6 | Signature `37 7A BC AF 27 1C` |
| 6 | 1 | Major version, 0 |
| 7 | 1 | Minor version: 4 now; 3 in archives of 7-Zip 9.20 |
| 8 | 4 | CRC-32 of the 20 bytes at offsets 12 to 31 |
| 12 | 8 | Next header offset, from base |
| 20 | 8 | Next header size |
| 28 | 4 | CRC-32 of the next header |

- A major version other than 0 is another format: report it as unsupported. The minor version
  selects nothing. Accept every value (7-Zip opens an archive marked 0.9).
- If the CRC at offset 8 does not match, the three fields after it cannot be trusted. Section 15.1
  has the one exception.
- The next header must end within the file. The addition must not overflow; the fields are 64 bits
  wide. If the file is shorter, it is truncated or a volume is missing.
- **Empty archive.** Next header offset, size and CRC are all 0. The archive has 32 bytes and no
  entries: `37 7A BC AF 27 1C 00 04 8D 9B D5 0F` and twenty zero bytes. A size of 0 with a
  non-zero offset or CRC is malformed.

## 4. Numbers and bit lists

### 4.1 NUMBER

A NUMBER is an unsigned 64-bit value in 1 to 9 bytes. Nearly every count, size, index and property
ID in the headers is a NUMBER. The count of leading 1 bits in the first byte is the count of bytes
that follow. Those bytes are the low part of the value, little-endian. The bits of the first byte
below its first 0 bit are the **high** part, placed directly above the bytes that follow.

| First byte | Bytes after it | Bits in the first byte | Largest value |
|---|---:|---:|---|
| `00` to `7F` | 0 | 7 | 2^7 - 1 |
| `80` to `BF` | 1 | 6 | 2^14 - 1 |
| `C0` to `DF` | 2 | 5 | 2^21 - 1 |
| `E0` to `EF` | 3 | 4 | 2^28 - 1 |
| `F0` to `F7` | 4 | 3 | 2^35 - 1 |
| `F8` to `FB` | 5 | 2 | 2^42 - 1 |
| `FC` to `FD` | 6 | 1 | 2^49 - 1 |
| `FE` | 7 | 0 | 2^56 - 1 |
| `FF` | 8 | 0 | 2^64 - 1 |

| Bytes | Value |
|---|---|
| `7F` | 127 |
| `80 80` | 128 |
| `81 2C` | 300 |
| `BF FF` | 16383 |
| `C0 00 40` | 16384 |
| `D2 56 34` | 0x123456 |
| `F1 00 00 00 00` | 2^32 |
| `FF 00 00 00 00 00 00 00 01` | 2^56 |

The shortest form is not required. Writers reserve space with longer ones, and `80 0E` is a valid 14.

### 4.2 Bit lists

A **bit list** for n items takes n / 8 bytes, rounded up. The first item is the **highest** bit of
the first byte. Unused low bits of the last byte are 0 and are ignored.

An **optional bit list** begins with one byte. If it is not 0, all items are set and no bits follow.
If it is 0, a bit list follows. For three items, `01` sets all of them, and `00 A0` sets the first
and third.

A **digest list** for n items is an optional bit list that says which digests are defined, then a
4-byte CRC-32 for each defined item. Undefined items take no space.

## 5. Property IDs

An ID is a NUMBER. All defined ones fit in one byte.

| ID | Name in this document | Where |
|---|---|---|
| `00` | end | Ends every structure |
| `01` | header | First byte of a plain header |
| `02` | archive properties | Header |
| `03` | additional streams | Header |
| `04` | main streams | Header |
| `05` | files information | Header |
| `06` | pack information | Streams information |
| `07` | coder information | Streams information |
| `08` | substreams information | Streams information |
| `09` | sizes | Pack and substreams information |
| `0A` | digests | Pack, coder and substreams information |
| `0B` | folders | Coder information |
| `0C` | coder unpack sizes | Coder information |
| `0D` | substream counts | Substreams information |
| `0E` | empty streams | Files information |
| `0F` | empty files | Files information |
| `10` | anti items | Files information |
| `11` | names | Files information |
| `12`, `13`, `14` | creation, access, modification times | Files information |
| `15` | attributes | Files information |
| `16` | comment | Files information; reserved, layout undefined |
| `17` | packed header | First byte of the next header |
| `18` | start positions | Files information |
| `19` | padding | Files information |

IDs of private extensions are eight bytes long and begin with 0x3F: 0x3F, a 5-byte developer number,
a 2-byte number.

**Unknown IDs.** In files information, archive properties, and in the three structures inside
streams information, an unknown ID is followed by a NUMBER giving its size, then that many bytes.
Step over them. The parts of a streams information itself (`06`, `07`, `08`) and of the header
(`02` to `05`) have no size, so an unknown ID among those is an error. An unknown property in files
information is worth a finding: 7-Zip gives a warning and reads the archive.

## 6. The header

### 6.1 Plain and packed

Check the next header's CRC before parsing it. Its first byte is one of:

- `01`: the header follows, as in 6.2.
- `17`: a streams information follows (section 7). It describes one folder whose output is the
  header, beginning with its own ID byte. The packed stream is found like any other, relative to
  base.

Rules for a packed header:

- Exactly one folder. With none, there is nothing to read. More than one is malformed.
- Decode it as in section 8 and check its size, and its folder digest **if one is defined**. 7-Zip
  always writes the digest. py7zr does not, so its absence is not an error.
- The output's first ID may in principle be `17` again. The format description allows for one level
  only and 7-Zip refuses a second. **DECISION**: accept up to 4 levels, then stop. Every level
  counts against the budgets of section 16.
- If a coder is the encryption method, the names are encrypted as well: report the archive as
  encrypted (section 12), not as damaged.

Example, the 35 bytes of a real next header:

| Bytes | Meaning |
|---|---|
| `17` | packed header |
| `06` | pack information |
| `B0 A7 01` | pack position 0x30A7 = 12455 |
| `01` | one packed stream |
| `09 81 6E` | sizes: 0x16E = 366 |
| `00` | end of pack information |
| `07 0B` | coder information, folders |
| `01 00` | one folder, not external |
| `01` | one coder |
| `23 03 01 01` | flags 0x23: 3-byte ID, has properties; the ID is LZMA |
| `05 5D 00 10 00 00` | 5 property bytes |
| `0C 83 2E` | unpack size 0x32E = 814 |
| `0A 01 2B 06 ED FB` | digests, all defined: 0xFBED062B |
| `00` | end of coder information |
| `00` | end of streams information |

There is no substreams information here.

### 6.2 Contents of the header

After the byte `01` come these parts. Each is optional; the order is fixed.

1. `02` archive properties: properties, each an ID, a size and data, until ID `00`. None is defined.
   Skip them.
2. `03` additional streams: a streams information. Each of its folders is decoded into memory. The
   outputs, numbered from 0, are what an *external* switch refers to (6.3).
3. `04` main streams: a streams information describing the files' data. Absent if no file has data.
4. `05` files information (section 10).
5. `00` end.

Bytes after the end are a finding. 7-Zip reports an error for them but shows the files. Without
files information there are no entries, even if there are folders.

### 6.3 The external switch

The folder list, names, times, attributes and start positions are each preceded by a byte. If it is
0, the data follows in place. If not, a NUMBER follows: the index of the additional stream that
holds the data. The data then has the same form as it would in place. The stream must exist and be
used up exactly. For a property with an optional bit list, the bit list stays in place, before the
switch. For the folder list, only the folder descriptions are external; the unpack sizes and digests
follow in place.

Archives of format version 0.1 from 2001 and 2002 use this: their three additional streams, packed with
LZMA behind the files' data, hold the names, the attributes and the modification times. No archive
with an external folder list, start positions or other times is known, but 7-Zip reads all of it.

## 7. Streams information

The parts, each optional and in this order, then ID `00`:

### 7.1 Pack information (`06`)

- NUMBER: pack position, the offset of the first packed stream from base.
- NUMBER: count of packed streams.
- `09`, then one NUMBER per stream: its size.
- Optionally `0A`, then a digest list over the **packed** bytes.
- `00`.

The streams are contiguous and in order. The first starts at the pack position and each following
one where the previous ends. There is no other way to place one, so within one streams information
two packed streams cannot overlap or leave a gap.

The end of the last stream must not lie beyond the next header offset. Sum with overflow checks.

Packed digests are rare: py7zr writes them for encrypted archives. 7-Zip reads and ignores them.
**DECISION**: do not check them either, as they add nothing when an output digest exists. If a
folder fails to decode, a mismatch may be used to say that the packed data itself is damaged.

### 7.2 Coder information (`07`)

- `0B`, NUMBER count of folders, an external switch, then the folders (section 8.1).
- `0C`, then the unpack sizes: one NUMBER per **coder**, for all coders of the first folder in the
  order they are stored, then the second, and so on.
- Optionally `0A` and a digest list with one item per folder. The digest covers the folder's final
  output.
- `00`.

Folders use the packed streams in order. The first folder takes as many as it needs from the start
of the list, the next continues from there. If a folder needs more than are left, the header is
malformed. Unused streams at the end are harmless.

### 7.3 Substreams information (`08`)

See section 9.

## 8. Folders and coder graphs

### 8.1 Description of a folder

- NUMBER: count of coders, at least 1.
- Per coder:
  - one flag byte;

    | Bits | Meaning |
    |---|---|
    | 0 to 3 | Length of the method ID in bytes, 0 to 8 |
    | 4 (0x10) | Counts of input and output streams follow the ID. If clear, both are 1 |
    | 5 (0x20) | Properties follow |
    | 6, 7 | 0. Anything else is unsupported |

  - the method ID, highest byte first. Leading zero bytes do not matter, and an ID of length 0 is
    method 0. 7-Zip reads a Copy coder written in each of these ways;
  - if bit 4 is set, NUMBER count of inputs and NUMBER count of outputs;
  - if bit 5 is set, NUMBER size of the properties, and the properties.
- The bonds. Their count is the count of coders minus 1. Each is two NUMBERs: an **input index**
  and an **output index**.
- If the folder has more than one packed stream, one NUMBER for each: the input index it feeds. If
  it has exactly one, nothing is stored, and it feeds the only input without a bond.

The count of packed streams is the count of all inputs minus the count of bonds.

### 8.2 What the indices mean

Coders are described from the reader's side: an *input* takes packed data, the *output* gives
unpacked data. Inputs are numbered through the whole folder: those of the first coder, then those of
the second, and so on. Outputs are numbered the same way. Every coder must have exactly one output
(more are allowed on paper, but no method has them and 7-Zip refuses the archive). So an output index
is simply a coder's position.

A bond says that the input receives the data of that output. The **main coder** is the one whose
output appears in no bond. Its output is the folder's output, and its unpack size is the folder's
unpack size.

A valid folder meets all of these conditions:

- every coder has at least one input, and there are at least as many inputs as bonds;
- every bond's indices are in range;
- no input appears twice among the bonds and the packed stream list, and no output twice among the
  bonds. The counts then make every input fed exactly once and leave exactly one main coder;
- following the bonds from the main coder reaches all coders, and no cycle exists. A cycle beside a
  separate main coder satisfies the first two conditions, so it needs its own check.

The order in which coders are stored means nothing. 7-Zip usually stores the coder nearest the
packed data first, but reads the reverse order as well.

### 8.3 Sizes on each connection

- An input fed by a bond has exactly as many bytes as the unpack size of the coder that feeds it.
- An input fed by a packed stream has exactly that stream's size.
- Each coder produces exactly its unpack size. A coder that ends early is damaged. If a coder has
  input left over when its output is complete, deliver the output and add a finding.
- Filters keep the size: their unpack size equals their input's size. Copy is the same.
- For encryption the output may be up to 15 bytes shorter than the input (padding).

Decoders need these sizes. An LZMA stream in 7z normally has no end marker, so only the unpack size
says where it ends.

### 8.4 Common graphs

**One coder.** The unpack size and the packed stream belong to it. `01 21 21 01 09` is one coder,
flags 0x21, ID 0x21 (LZMA2), one property byte 0x09.

**Method and filter.** `02 21 21 01 09 04 03 03 01 03 01 00` has two coders, LZMA2 and BCJ x86, and
one bond: input 1 (the filter's) receives output 0 (LZMA2). Coder 1 is main. Input 0 has the packed
stream.

**BCJ2 as 7-Zip writes it.** The coders are LZMA, LZMA, LZMA, BCJ2. Inputs 0, 1 and 2 belong to the
LZMA coders, inputs 3 to 6 to BCJ2.

| Stored | Meaning |
|---|---|
| Bond 5, 0 | BCJ2's third input comes from coder 0 |
| Bond 4, 1 | BCJ2's second input comes from coder 1 |
| Bond 3, 2 | BCJ2's first input comes from coder 2 |
| Packed list 2, 6, 1, 0 | Packed stream 0 feeds coder 2; stream 1 feeds BCJ2's fourth input directly; stream 2 feeds coder 1; stream 3 feeds coder 0 |

The four inputs of BCJ2 are, in order: the main stream, the CALL addresses, the JUMP addresses, and
the range-coded decisions. The first three sizes add up to the unpack size, and the second and third
are multiples of 4.

**BCJ2 with one LZMA coder.** An actual folder, with packed sizes 15198, 1112, 1056 and 47:

| Bytes | Meaning |
|---|---|
| `02` | two coders |
| `23 03 01 01 05 5D 00 80 01 00` | LZMA with properties |
| `14 03 03 01 1B 04 01` | BCJ2: 4-byte ID, 4 inputs, 1 output, no properties |
| `01 00` | bond: input 1 receives output 0 |
| `00 02 03 04` | the packed streams feed inputs 0, 2, 3 and 4 |
| `0C C1 F9 08 C1 71 11` | unpack sizes 67833 and 70001 |

67833 + 1112 + 1056 = 70001.

Deeper graphs occur. 7-Zip wrote, on request, a BCJ2 folder of six coders in which every input came
from a different method and one passed through a Delta filter. Implement the graph, not a list of
known shapes.

## 9. Substreams and digests

### 9.1 Substreams information (`08`)

In this order, each part optional, then `00`:

- `0D`: one NUMBER per folder, its count of substreams. If absent, every folder has one.
- `09`: sizes. For each folder with n substreams, n - 1 NUMBERs. The last size is not stored: it is
  the folder's unpack size minus the others. Folders with 0 or 1 substreams store nothing.
- `0A`: a digest list. Its items are described in 9.2.

If the whole structure is absent, every folder has one substream of the folder's size.

| Substreams | Sizes stored | Effect |
|---:|---:|---|
| 0 | 0 | The folder belongs to no file. Skip it, with its packed streams |
| 1 | 0 | The file is the folder's output |
| n | n - 1 | The files follow one another in the output |

If a folder has more than one substream and there is no `09` part, the header is malformed. It is
also malformed if the stored sizes of a folder exceed its unpack size. Substreams of size 0 are
valid: 7-Zip does not write them but py7zr does, for empty files.

### 9.2 Which digest applies to which file

The digest list of substreams information does **not** have one item per substream. It leaves out
folders whose digest is already known:

- A folder with exactly one substream and a defined folder digest contributes no item. The folder's
  digest is the file's.
- Every other folder contributes one item per substream, in order.

The count of items must be computed by this rule before the list can be read, as the length of the
bit list depends on it.

| Situation | Digest of a file |
|---|---|
| 1 substream, folder digest defined | The folder digest |
| 1 substream, folder digest not defined | Its item in the list, if there is one |
| n > 1 substreams | Their items. A folder digest covers all of them together |
| Not defined anywhere | None. The file is unverified |

7-Zip ignores a folder digest when there are several substreams, and also when substreams
information is missing altogether. **DECISION**: use the folder digest for the single file in the
second case. In the first case check it when the whole folder is decoded anyway and none of the
files has a digest; a mismatch is a finding on all of them.

7-Zip itself writes folder digests for packed headers only. For files it writes the digests in
substreams information, even with one file per folder.

Example: two folders with sizes 6 and 8, one substream each. The first folder has the digest
0x363A3020. The coder information ends with `0A 00 80 20 30 3A 36 00`: not all defined, bits
`80`, one value. The substreams information is `08 0A 01 CA 07 D8 2A 00`: one item only, for the
second folder.

## 10. Files information (`05`)

A NUMBER, the count of entries, then properties until ID `00`. Each property is an ID, a NUMBER
giving the size of its data, and the data. The size allows any property to be skipped, and a known
one must use up its data exactly.

The properties may come in any order, with these exceptions: empty streams comes before empty files
and anti items, as their length depends on it. A repeated property is malformed; **DECISION**: keep
the first and add a finding.

### 10.1 Which entries have data

- `0E` empty streams: a plain bit list (no leading byte), one bit per entry. A set bit means that the
  entry has no substream. If absent, all entries have one.
- `0F` empty files: a plain bit list with one bit per entry **that has its empty stream bit set**.
  A set bit means an empty file, a clear one a directory. If absent, all of these are directories.
- `10` anti items: a plain bit list of the same length. A set bit means an anti item.

Entries that are not empty streams take the substreams in order: the first such entry the first
substream of the first folder that has any, and so on across folders. Their count must equal the
count of substreams. 7-Zip refuses the archive otherwise. **DECISION**: do the same.

Example with three entries: `0E 01 E0` (all without data), `0F 01 C0` (the first two are files, the
third a directory), `10 01 E0` (all are anti items).

| Empty stream | Empty file | Kind |
|---|---|---|
| clear | - | File, or link (10.5) |
| set | set | Empty file |
| set | clear | Directory |

**Anti items** say that a file or directory is to be deleted when an incremental archive is extracted
over an older copy. They have a name and no content, and normally no time or attributes. List them as
anti items; do not deliver them as empty files or directories.

### 10.2 Names (`11`)

An external switch, then for each entry its name in UTF-16LE, ended by a 16-bit zero. The data must
hold exactly as many names as entries. Its size without the switch is even.

- Characters outside the 16-bit range are surrogate pairs. Unpaired surrogates are possible in names
  from Windows and must not stop the reader: replace them for display.
- The path separator is `/` on all systems. A name has no leading or trailing separator, and a
  directory is told by its kind, not by its name.
- A backslash is a character of a Unix file name: 7-Zip on macOS stores `back\slash` unchanged. On
  Windows, 7-Zip turns the system's separators into `/` when writing. **DECISION**: keep a backslash
  as an ordinary character in the listing. Code that creates files on Windows must not take it as a
  separator.
- Names are not checked by the format. `../a`, `/b`, `C:x`, `.`, an empty name, and two entries with
  the same name can all occur and must be listed. Apply the reader's common rules for unsafe paths
  before anything is written. Duplicates stay separate entries: they are addressed by position, and
  the later one wins on extraction to disk.
- If the property is absent, the entries have no names. 7-Zip then uses the archive's file name
  without its extension. **DECISION**: do the same and, if there are several entries, add the entry's
  number.
- Parent directories need not have entries.

### 10.3 Times (`12`, `13`, `14`)

An optional bit list (which entries have the time), an external switch, then 8 bytes per defined
entry: a count of 100-nanosecond units since 1601-01-01 00:00 UTC. The Unix epoch is
116444736000000000. Example: `80 D8 67 A5 C5 54 BF 01` is 2000-01-02 02:04:05 UTC.

Modification time is usually the only one stored. Values can lie far outside the range of the
system's time type: convert with range checks and treat what does not fit as absent.

### 10.4 Attributes (`15`)

An optional bit list, an external switch, then 4 bytes per defined entry. The low 16 bits are Windows
file attributes:

| Bit | Meaning |
|---|---|
| 0x0001 | Read-only |
| 0x0002 | Hidden |
| 0x0004 | System |
| 0x0010 | Directory |
| 0x0020 | Archive |
| 0x0400 | Reparse point (link) |
| 0x8000 | **Unix extension**: the high 16 bits are the Unix mode |

If 0x8000 is set, the high 16 bits are the whole `st_mode` value: file type in its top four bits (4
directory, 8 regular file, 10 symbolic link, others for devices, pipes and sockets), then set-user,
set-group and sticky bits, and permissions. If 0x8000 is clear, ignore the high half.

| Value | Meaning |
|---|---|
| 0x81ED8020 | Regular file, 0755 |
| 0x41ED8010 | Directory, 0755 |
| 0xA1ED8020 | Symbolic link, as 7-Zip writes it |
| 0xA1ED8420 | The same from py7zr |
| 0x11A48020 | Named pipe |

The kind from section 10.1 takes precedence. An entry with a substream is a file even if the
directory attribute is set, and an empty file is not made a directory by it. 7-Zip treats both the
same way.

### 10.5 Links

A symbolic link is an ordinary entry with data. The data is the target path in UTF-8, without an end
mark, and it has a digest like any file. The entry is known as a link only by the Unix file type 10
in its attributes. 7-Zip follows links by default when it adds files and stores them as links only
with its switch for that.

- A link with an empty stream has no target. List it as an empty file with a finding.
- A target can point anywhere. Apply the common rules for unsafe link targets.
- An entry with attribute 0x0400 and no Unix extension is a Windows link. Its data is the binary
  reparse data of Windows, not a path (**UNTESTED**). Deliver it as an ordinary file.
- Hard links are not recorded. Each name is a full copy, which costs little in a solid folder.
- A pipe, device or socket has no data. List it under its kind and do not create it.

### 10.6 Other properties

- `18` start positions: an optional bit list, an external switch, 8 bytes per defined entry. Meant
  for files stored in part. Not seen in any archive. Skip it.
- `19` padding: zero bytes, any count, also none. 7-Zip uses it to align the names, times and
  attributes that follow in memory. It can occur many times. Bytes other than zero make 7-Zip report
  a header error but still read the files; for this reader they are a finding at most.
- `16` comment: reserved. Skip it like an unknown property.

### 10.7 A complete archive

One file, `a.txt`, with the six bytes `hello` and a line feed, 125 bytes in total.

| Offset | Bytes | Meaning |
|---:|---|---|
| 0 | `37 7A BC AF 27 1C 00 04` | Signature, version 0.4 |
| 8 | `6D 6C 71 80` | CRC-32 of the next 20 bytes |
| 12 | `0B 00 00 00 00 00 00 00` | Next header offset 11 |
| 20 | `52 00 00 00 00 00 00 00` | Next header size 82 |
| 28 | `D0 73 BC B7` | CRC-32 of the next header |
| 32 | `00 34 19 49 EE 8D DC F5 30 00 00` | The packed stream |
| 43 | `01 04` | Header, main streams |
| 45 | `06 00 01 09 0B 00` | Pack position 0, 1 stream, sizes: 11, end |
| 51 | `07 0B 01 00` | Coder information, 1 folder, not external |
| 55 | `01 23 03 01 01 05 5D 00 10 00 00` | 1 coder: LZMA, properties `5D`, dictionary 4096 |
| 66 | `0C 06 00` | Unpack size 6, end |
| 69 | `08 0A 01 20 30 3A 36 00` | Substreams: digests, all defined, 0x363A3020, end |
| 77 | `00` | End of streams information |
| 78 | `05 01` | Files information, 1 entry |
| 80 | `19 06 00 00 00 00 00 00` | Padding, 6 bytes |
| 88 | `11 0D 00` | Names, 13 bytes, not external |
| 91 | `61 00 2E 00 74 00 78 00 74 00 00 00` | `a.txt` |
| 103 | `14 0A 01 00 80 D8 67 A5 C5 54 BF 01` | Modification time, all defined, not external |
| 115 | `15 06 01 00 20 80 ED 81` | Attributes 0x81ED8020 |
| 123 | `00 00` | End of files information, end of header |

There is no substream count and no size, as the only folder has one file.

## 11. Method IDs

### 11.1 Methods to read

"Properties" is the content of the coder's property field. Reject other lengths as unsupported
unless a row says otherwise. An empty field equals an absent one.

| ID | Method | Inputs | Properties |
|---|---|---:|---|
| `00` | Copy | 1 | None |
| `03` | Delta | 1 | 1 byte: distance minus 1 (`03` is distance 4) |
| `0A` | ARM64 | 1 | None, or 4 bytes: start address, a multiple of 4 |
| `0B` | RISCV | 1 | None, or 4 bytes: start address, a multiple of 2 |
| `21` | LZMA2 | 1 | 1 byte: dictionary size code, 0 to 40 (below) |
| `02 03 02` | Swap2 | 1 | None. Reverses each 2-byte unit; an odd byte at the end stays |
| `02 03 04` | Swap4 | 1 | None. Reverses each 4-byte unit; 1 to 3 bytes at the end stay |
| `03 01 01` | LZMA | 1 | 5 bytes: one of parameters (below), 4 of dictionary size. Ignore any more |
| `03 03 01 03` | BCJ x86 | 1 | None |
| `03 03 01 1B` | BCJ2 | 4 | None |
| `03 03 02 05` | PPC, big-endian | 1 | None |
| `03 03 04 01` | IA64 | 1 | None |
| `03 03 05 01` | ARM | 1 | None |
| `03 03 07 01` | ARMT (Thumb) | 1 | None |
| `03 03 08 05` | SPARC | 1 | None |
| `03 04 01` | PPMd (variant H, 7z form) | 1 | 5 bytes: order, 4 of memory size. Ignore any more: py7zr writes 7 |
| `04 01 08` | Deflate | 1 | None. Raw stream without wrapper |
| `04 01 09` | Deflate64 | 1 | None. Raw stream |
| `04 02 02` | BZip2 | 1 | None. A complete bzip2 stream, `BZh` included. Accept several in a row (**UNTESTED**) |
| `04 F7 11 01` | Zstandard | 1 | Any, ignored (`codecs.md`, section 2.2). Written by 7-Zip-zstd and libarchive, not by 7-Zip |

- **LZMA parameters.** The first byte is (pb * 5 + lp) * 9 + lc, at most 224. `5D` is lc 3, lp 0,
  pb 2. The dictionary size may be any 32-bit value; use 4096 if it is smaller.
- **LZMA2 dictionary.** For an even code c the size is 2 to the power c / 2 + 12. For an odd one it is
  3 times 2 to the power (c - 1) / 2 + 11. Code 40 means 4 GiB minus 1. Larger codes are
  unsupported. `00` is 4 KiB, `09` is 96 KiB, `18` is 16 MiB.
- **PPMd.** Order 2 to 64, memory from 2048 bytes to 4 GiB minus 37. The model's behaviour depends on
  the exact memory size, so a smaller buffer gives wrong output, not slower output.
- **Filter start address.** The filters add the position in the data to this address. It is 0 when
  absent, and always 0 for the filters with IDs under `03 03`: 7-Zip refuses properties for those.
- **Second numbers.** The method list also gives the filters the short IDs of the xz format: `04` BCJ
  x86, `05` PPC, `06` IA64, `07` ARM, `08` ARMT, `09` SPARC. 7-Zip neither writes nor reads them in
  a 7z archive. **DECISION**: report them as unsupported (see `codecs.md`, section 2).

Filters carry their state through the whole folder. They are not restarted at file boundaries.

### 11.2 IDs to name when reporting

An unknown method does not harm the rest of the archive. List all files, mark those in the affected
folders as unsupported with the method's name, or its ID in hexadecimal if it is not known, and read
the other folders.

| ID | Name |
|---|---|
| `03 03 03 01` | Alpha filter |
| `03 03 06 05` | M68 filter |
| `03 7F 01` | 7z experimental method |
| `04 01 01`, `04 01 06`, `04 01 0A` | Shrink, Implode, Imploding (zip methods) |
| `04 01 0E` | LZMA in zip form |
| `04 01 5D` | Zstandard (zip number) |
| `04 01 5F`, `04 01 60`, `04 01 61`, `04 01 62`, `04 01 63` | xz, Jpeg, WavPack, PPMd in zip form, WinZip AES |
| `04 03 01`, `04 03 02`, `04 03 03`, `04 03 05` | RAR 1, 2, 3, 5 methods |
| `04 04 01`, `04 04 02` | ARJ methods 1 to 3, ARJ method 4 |
| `04 05`, `04 06`, `04 08` | Z, LZH, CAB groups |
| `04 09 01`, `04 09 02` | NSIS Deflate, NSIS BZip2 |
| `04 F7 10 01` | LZHAM |
| `04 F7 11 02` | Brotli |
| `04 F7 11 04` | LZ4 |
| `04 F7 11 05` | LZ5 |
| `04 F7 11 06` | Lizard |
| `04 F7 12 01` | WavPack 2 |
| `04 F7 12 FE`, `04 F7 12 FF` | eSplitter, RawSplitter |
| `04 F7 13 01` | Transpose |
| `06 F0 01 01`, `06 F0 01 41`, `06 F0 01 81` and others under `06 F0 01` | AES without key derivation: the last byte's high digit 0, 4, 8, C is AES-128, 192, 256 or unspecified; the low digit 0 to 4 is ECB, CBC, CFB, OFB, CTR |
| `06 F1 01 01` | ZipCrypto |
| `06 F1 03 03` | RAR 3 AES |
| `06 F1 07 01` | 7z AES-256 with SHA-256 |
| `06 F1 07 02`, `06 F1 07 03` | XChaCha20, XChaCha20-Poly1305 (7-Zip-zstd) |
| `06 F1 07 04` to `06 F1 07 06` | AES-256-CTR with XChaCha20 combinations (7-Zip-zstd) |
| `3F` and 7 more bytes | Private method; show the number |

**FLZMA2** (Fast LZMA2) has no ID of its own. It is another encoder for LZMA2 and uses `21`, so its
archives are read like any other.

py7zr writes 5 property bytes for Zstandard (`01 06 03 00 00`: library version 1.6, level 3, two
zeros) and 3 for Brotli (`01 00 05`). They are not needed to read or name the method.

## 12. Encryption

A folder is encrypted if one of its coders has an ID beginning with `06`. There is no flag
elsewhere. Look at all coders, not just the first.

7-Zip's method, `06 F1 07 01`, has one input and usually these 18 property bytes:

| Offset | Meaning |
|---:|---|
| 0 | Bits 0 to 5: power of two of the hash rounds (19 in 7-Zip's archives). Bit 6: an initialisation vector is present. Bit 7: a salt is present |
| 1 | High 4 bits: salt size, less 1 if bit 7 is set. Low 4 bits: vector size, less 1 if bit 6 is set |
| 2 | Salt, then vector |

`53 0F` and 16 bytes means 2^19 rounds, no salt, a 16-byte vector. The meaning of byte 1 was not
tested with a salt. A reader needs none of this to say "encrypted".

- **Data only.** The header is readable. Names, sizes, times and digests are listed, and each file in
  such a folder is reported as encrypted. Files in other folders and empty files are not affected.
- **Header too.** The next header is `17` with a folder that uses the method. Nothing can be listed.
  Report the archive as valid 7z with an encrypted header.

Decryption is outside the scope.

## 13. Volumes

A split archive is the bytes of one ordinary archive cut into pieces. There are no volume headers and
no marks in the pieces. The pieces are named with a number after the full name: `x.7z.001`,
`x.7z.002`, up to `.999`, then `.1000`.

- Join the pieces in the order of their numbers, beginning with 1, and read the result as one file.
  All offsets then work without change. A cut can fall anywhere, also within the signature header.
- Pieces normally have one size except the last, but nothing guarantees it: use the actual sizes.
- Only the first piece starts with the signature. The next header is usually in the last one, so
  nothing can be listed without it.
- The signature header tells the total: 32 + next header offset + next header size. If the joined
  length is smaller, pieces are missing at the end; name the next expected file in the report. The
  format cannot tell a missing middle piece from a short one; a gap in the numbers does.
- If a later piece is opened, look for its `.001` neighbour.
- A split self-extractor is a program `x.exe` and the pieces `x.exe.001` and so on. The program holds
  no archive data, and the pieces have the plain archive.

## 14. Self-extractors and trailing data

### 14.1 Form

A self-extractor is a program file with an archive appended, unchanged:

1. the program (PE for Windows, ELF for Linux, Mach-O for macOS);
2. optionally a configuration text;
3. the archive, beginning with its signature at S;
4. optionally other data, for example a digital signature.

All offsets in the archive count from S + 32, so nothing needs to be adjusted.

The configuration text of 7-Zip's installer module starts with `;!@Install@!UTF-8!` and ends with
`;!@InstallEnd@!`. Between them are lines of the form name="value" in UTF-8. A byte order mark or line
ends may stand before and after it. Known names are `Title`, `BeginPrompt`, `Progress`,
`RunProgram`, `Directory`, `ExecuteFile` and `ExecuteParameters`. The text is not needed to read the
archive.

### 14.2 Finding the archive

Compute where the program ends, and search from there:

| Program | End of the program |
|---|---|
| PE | The largest raw data offset plus raw data size in the section table |
| ELF | The largest of: the end of the section header table, the end of the program header table, and offset plus file size of each segment |
| Mach-O | The largest file offset plus file size of its segments, which includes the code signature |
| Mach-O for several processors | The largest offset plus size of its parts |

In every self-extractor examined the archive or its configuration text began exactly there.

A match of the six signature bytes is not enough. Most of the programs themselves contain them as a
constant: one false match lies in the program part of 7-Zip's own installers, and others in its Linux
and macOS programs. Accept a position only if all of these hold:

1. the major version is 0;
2. the CRC-32 at offset 8 matches;
3. the next header lies within the file;
4. the next header's CRC-32 matches;
5. the next header's first byte is `01` or `17`.

With both checksums right, a false match is out of the question. An empty archive has no next header,
and so passes with fewer checks. Accept it only directly at the program's end.

Order of the search (**DECISION**):

1. at the program's end;
2. from there to the end of the file, taking the **first** valid position. Later ones may be archives
   that are stored in the first without compression;
3. if there is none, within the program from its start. Some installers keep the archive as a resource
   inside the program (**UNTESTED**).

Checks 1 to 3 cost almost nothing. Check 4 reads the next header, so it must be limited: a hostile
file can contain many positions that pass the first three and point to one large area. Use a total
budget for all attempts, for example the file's size plus 64 MiB.

If a program is recognised but no archive is found, it is simply not a self-extractor.

### 14.3 Data after the archive

The archive ends at S + 32 + next header offset + next header size. Bytes after that are allowed and
ignored; for a file that is not a self-extractor they are worth a finding. For a signed Windows program
they are the certificate table. Its place is in the program's data directory entry for security, whose
address field is a file offset.

The archive is never found from the end of the file, so trailing data of any length does no harm.

## 15. Damage

### 15.1 Start header

- **Wrong checksum.** The next header's position is unknown. The archive cannot be read.
- **All zeros.** 7-Zip writes the signature and version first, then 24 zero bytes, and fills them in
  at the end. An interrupted run leaves them zero (bytes 8 to 31, unlike an empty archive, whose
  checksum field is not zero). The next header is usually missing then as well. If it is there, it can
  be found: 7-Zip looks in the last 512 bytes of the file, when the last byte is 0, for the last
  occurrence of `17 06` or `01 04`, and takes everything from there to the end as the next header.
  **DECISION**: do the same, accept it only if it parses to its last byte and, when it is a packed
  header, decodes with the right digest. Mark the archive as damaged.

### 15.2 What stays readable

| Damage | Lost | Still readable |
|---|---|---|
| End of the file cut off | Everything: the header is at the end | Nothing |
| Next header damaged | Everything | Nothing |
| Packed header's data damaged | Everything | Nothing |
| Packed data of one folder damaged | In that folder, files from the damage on | Files before the damage, and all other folders |
| Same, with Copy | Only the files that contain the damage | All others |
| Same, with BZip2 | Damaged blocks and, as the size of the gap is unknown, all after them | Files before |
| Folder with unsupported or encrypted coder | That folder | All other folders |
| A size or digest wrong in an intact header | That folder or file | The others |

- Deliver a file only when its digest matches, or say clearly that it does not.
- In a solid folder check the digest of each file as it is completed. Decoding stops at the first
  error, but files before it are good. In a test with one changed byte in a folder of 693 files, 383
  were intact.
- Some methods do not detect errors at once: LZMA can produce wrong data for a long time. The digest
  finds the first bad file; all files after it in the folder are then suspect until their own digest
  matches.
- If a filter follows, the error reaches the output through it with a delay of a few bytes only.

## 16. Hostile archives

All values in the header are chosen by whoever made the archive. The checksums protect against
accidents, not against intent.

### 16.1 Bounds that follow from the format

These hold for every valid archive. Check them before allocating anything. H is the size of the
unpacked header that is being parsed.

| Value | Bound |
|---|---|
| Next header size | The rest of the file |
| Packed streams in a list | One byte each: no more than the bytes left in the header |
| Sum of packed sizes | Next header offset |
| Folders | At least 2 bytes each for the description and 1 for a size |
| Coders in a folder, inputs in a folder | 7-Zip refuses more than 64 of either. **DECISION**: at most 32 coders and 64 inputs |
| Substreams | The folders plus the bytes left in the header |
| Entries with a substream | The count of substreams |
| Entries without one | 8 per byte of the empty stream list |
| Names | 2 bytes per entry, if the property is present |

A count can be a huge number in nine bytes. The entry count comes before any property that would
justify it: do not reserve memory for it, or cap the reservation by the bounds above.

An index or size must be checked against the 64-bit value read. Never narrow it first.

### 16.2 Expansion

- **Packed header.** LZMA can shrink uniform data about 7000 to 1, so a small file can describe a
  header of gigabytes. With four levels this multiplies. Set a limit on the unpacked header (for
  example 256 MiB for all levels and additional streams together), and stop decoding there, whatever
  the unpack size says.
- **Header in memory.** An entry may cost 1 bit in the header, and over 100 bytes in a program. Limit
  the count of entries, or hold the properties in their stored form.
- **Folder output.** The unpack size can be up to 2^64 - 1. It is a claim, and a reason neither to
  allocate nor to trust. Grow buffers with the data that is produced.
- **Shared data.** Packed streams of one streams information cannot overlap (7.1), so the trick of
  letting many entries share the same packed data does not exist here. The additional streams and the
  header's own stream have pack positions of their own and may point into the files' data. That is
  harmless, as only these few folders can do so. Folders with a packed size of 0 are possible in large
  numbers; each still costs header bytes.
- **Chained coders.** Each stage may expand its input, so stages of LZMA multiply their ratios. Limit
  the output of the inner stages as well: a filter's input is as large as its output, and BCJ2's
  inputs together are too. For a chain of real compression methods set a budget over the sum of all
  coders' output.

### 16.3 Solid folders

A file in a solid folder can be reached only by decoding all before it. Reading n files one at a time
from the start costs time in proportion to n squared. Do one of these: decode in order and deliver
all wanted files in one pass; keep the decoder's state and go on from there; or keep the output of a
folder of moderate size. Set a budget for repeated decoding.

Folders are independent of each other, so they can be decoded in any order or in parallel.

### 16.4 Memory of the methods

| Method | Memory | Limit |
|---|---|---|
| LZMA, LZMA2 | The dictionary, up to 4 GiB | The window never has to be larger than the coder's unpack size. Grow it with the output |
| PPMd | The stated memory, up to 4 GiB | Cannot be reduced. Refuse above a limit |
| BZip2 | About 4 MB | None needed |
| Deflate, Deflate64 | 32 or 64 KiB | None needed |
| Zstandard | The frame's window | 128 MiB |
| BCJ2 | Four inputs at once, usually three of them LZMA decoders, each with a dictionary | Count the sum of the folder, not each coder |

Four inputs are read at different speeds from different places of the file. Either decode all of them
in step, or decode the smaller ones into memory first, within the budget.

The count of coders multiplies all of this: 32 PPMd coders of 1 GiB are a valid folder. Add up the
memory of the whole folder before starting.

### 16.5 Time

- A folder with an unpack size but no substreams needs no decoding. Skip it.
- Files of size 0 at the start of a folder need no decoding either.
- A coder that neither consumes input nor produces output must end the decoding with an error.

## 17. Evidence

A throwaway reader was written from the rules above: it parses the header, follows any coder graph,
and decodes Copy, LZMA, LZMA2, BZip2, Deflate, Swap2, Swap4, Delta, five branch filters and BCJ2. The
checksums of all files it could decode match.

| Archives | Result |
|---|---|
| LZMA SDK 16.04 and 26.07; 7-Zip extra 9.20, 16.04, 26.00; the LZMA specification; the codec package of 7-Zip-zstd 26.05 | 1419 of 1419 files verified. All have packed headers. Six contain BCJ2 folders of the four-coder form, 9.20 (version 0.3) included |
| Installers of 7-Zip 19.00 and 26.00 (ARM64) and 7-Zip-zstd 26.05 | Archive exactly at the end of the PE sections; false signature earlier in each. 311 files verified, 6 in an ARM64 folder parsed only |
| About 40 archives made with 7zz 26.01: each method, each filter, chains of 4, three BCJ2 graphs, plain and packed headers, all times, no times, links, pipe, empty files and directories, anti items, encryption with and without header, volumes, self-extractor | Parsed to the last byte. Every folder with a method in the list above verified. PPMd, Deflate64, ARM64 and RISCV folders parsed only |
| Seven archives made with py7zr 1.1.5 | Parsed; those with known methods verified. Source of the missing header digest, zero-size substreams, packed digests, 7-byte PPMd properties |
| About 70 crafted archives, one per rule: digest placement, zero substreams, external names, times and folders, archive properties, unknown properties, start positions, long NUMBERs, second-level packed header, wrong checksums, trailing data, versions, IDs, cycles, flags | Behaviour of 7zz recorded and used where this text says "7-Zip" |
| Four archives of format version 0.1 from 2001 and 2002 with additional streams (gtk+ 1.3.0, gettext 0.10.40, libiconv 1.8, glib 2.0.6) | Names, times, attributes and contents as 7zz shows them, before and after editing |
| Programs with an archive appended: ELF, single and multi-processor Mach-O, three SDK modules with a configuration text, one with trailing bytes | Position found as in 14.2 |

## 18. Open questions

- Archives of 7-Zip before 9.20 were not available. One comment in the SDK says that some versions
  before 4.59 (format version up to 0.2) handled the size of unknown properties wrongly, without
  details. Their BCJ2 folders may store their coders in another order; the rules of section 8 cover
  any order.
- Archives larger than 4 GiB were not tested.
- No archive with an external folder list, start positions or archive properties from a real writer
  was found. The rules for them were confirmed with crafted archives only.
- The format of Windows reparse data in link entries was not examined.
- Whether some writer on Windows stores backslashes as separators is unknown.

## 19. Writing an archive

What a writer may choose, where the sections above leave it open. Found by black-box tests with
7zz 26.01 and bsdtar.

- **Order in the header.** 7zz writes the streams information before the files information, and the
  properties of the files in the order empty streams, empty files, anti items, names, creation,
  access and modification time, attributes. A property that no entry has is left out. A header
  written like this equals the plain header of 7zz byte for byte, except for `19` padding, which is
  optional.
- **Connections.** 7zz lists the pairs of a BCJ2 folder from the highest input index to the lowest.
- **Counts and sizes.** The count of substreams is left out if every folder has one. An entry
  without data is no substream.
- **Digests of a folder.** For a folder with one substream the digest stands with the folder or
  with the substream, not both.
- **Attributes of some entries only.** 7zz accepts an attribute list with undefined entries. bsdtar
  (libarchive 3.7.4) then refuses the whole archive as damaged. It accepts undefined times, and an
  archive without the attribute property.
- **Read-only attribute.** With the Unix extension, 7zz on Unix also sets 0x0001 if none of the three
  write permissions is set: for modes 0400, 0444 and 0555, but not for 0446, 0464 or 0422.
- **Zeros before the header.** Both programs accept 5000 zero bytes between the last packed stream
  and the header, plain or packed, without a warning. A writer can use this to stay below a
  reader's limit for the expansion of an archive (section 16.2).
- **The empty archive.** When 7zz deletes the last entry it leaves the 32 bytes of the signature
  header alone, with zero for the offset, the size and the digest of the header.
