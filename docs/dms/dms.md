# DMS (Disk Masher System, Device-Masher System), read-only

Format specification for clean-room implementation. It describes
everything a reader needs to turn a `.dms` archive back into an Amiga
disk image, and an `.fms` archive (the same container holding files)
back into files:

- the file header, the track headers and their three check values
  (sections 3 to 5);
- which tracks are disk contents and which are texts and adverts, and
  how the disk image is put together (sections 6 and 7);
- the run-length layer and the seven compression modes, with the state
  that is carried from track to track (sections 8 to 13);
- encryption (section 14), files in FMS sections (section 15), damaged
  archives (section 16);
- worked examples and test vectors, observed gaps in other readers,
  decisions, safety requirements and open points (sections 17 to 21).

The document contains no program code and no pseudo-code.

## 1. How to read this document

### 1.1 Provenance

DMS was written by SDS Software (versions 1.00 to 1.11, 1990 to 1991)
and continued by ParCon Software (1.5x to 2.04, 1993 to 1994). The
sources are listed in [`README.md`](README.md) section 3. In short: the
vendor's own header description that shipped with DMS 2.04, the public
domain unpacker xDMS 1.3.2, three other readers read for facts, and
measurements. Three kinds of measurement were made:

- **Survey**: the first 1,501 bytes (file header, first track header) of
  7,206 different real archives.
- **Corpus**: 347 complete real archives, chosen from the survey to cover
  every mode, creator version, flag and oddity found there, and the first
  30,001 bytes of another 936. All were decoded with a throwaway decoder
  written from the rules below.
- **Genuine DMS**: the original programs DMS 1.11 and DMS 2.03, run in a
  68000 emulator. They were given real archives and crafted ones to
  repack without compression, and were used to create FMS archives.

### 1.2 Evidence labels

- **CONFIRMED (corpus)**: every track of the corpus to which the
  statement applies decodes to data with the stored checksum.
- **CONFIRMED (genuine)**: observed in what DMS 1.11 and DMS 2.03 accept
  or write.
- **VENDOR**: stated by the header description that shipped with DMS.
- **REFERENCE-ONLY**: taken from an existing reader; not observed.
- **DECISION**: chosen by this specification (listed in section 19).

A statement without a label in sections 3 to 13 is CONFIRMED (corpus).

### 1.3 Terms and conventions

| Term | Meaning |
|:--|:--|
| track | DMS's word for one **cylinder** of a floppy disk: both sides, so two physical tracks. This document uses "track" as DMS does. |
| track record | A 20-byte track header and the packed data that follows it. |
| disk track | A track record that holds contents of the disk (section 6). |
| extra track | A track record that holds a text or an advert (section 6). |
| section | A file header and all track records up to the next file header or the end of the data (section 2). |
| packed data | The bytes stored in the file after a track header. |
| intermediate data | What the dictionary stage of modes 2 to 6 produces: the input of the run-length stage. |
| unpacked data | The final contents of the track. |
| symbol, match | A decoded unit is either a literal byte or a match: a copy of earlier output, given by a length and a distance. |
| distance | How far back a match starts, counted from the next output position. Distance 1 repeats the last byte. |

"u8", "u16", "u32" are unsigned integers. **Every multi-byte integer in
the file is big-endian.** Offsets are in bytes from the start of the
structure being described. Numbers are decimal unless prefixed `0x`.
Byte sequences in code style are hexadecimal, in file order. Bit strings
are written in reading order, first bit on the left.

## 2. Overall structure

| Part | Size |
|:--|:--|
| File header | 56 |
| Track record: track header | 20 |
| Track record: packed data | u16 at offset 6 of the track header |
| further track records | |
| optionally another file header with its track records, and so on | |

There is no track directory and no end marker. The next structure starts
directly after the packed data of the previous track; there is no
padding or alignment.

After each structure the reader looks at the next bytes:

- `TR` (`54 52`) and a valid track header check value: another track
  record.
- `DMS!` (`44 4D 53 21`) and a valid file header check value: a new
  **section**. DMS 2.x can add files to a disk archive and disks to a
  file archive, so sections of both kinds occur in one file. Two real
  disk archives with FMS sections after the disk were seen, and one file
  in which an empty first header is directly followed by the header that
  the tracks belong to.
- Fewer bytes than the structure needs, or anything else: the end of the
  archive. If any bytes remain they are **trailing data**: report their
  offset and length and ignore them (DECISION). Texts, zeros, a few
  stray bytes and pieces of a file transfer protocol's padding occur in
  the wild.

A new section starts with a reset (section 9.3). As with every reset, the
code tables and the *last distance* of the heavy modes stay (section
13.6).

DMS and FMS archives also exist as Amiga executables that unpack
themselves. The archive is unchanged at the end of the program; the
known offsets are `0x45D0` and `0x58C4` (DMS 2.03, disk and file
variant; CONFIRMED (genuine)), `0x45E0` and `0x537C` (DMS 2.04;
REFERENCE-ONLY). The string `DMS!` also occurs inside the program, so
only a header with a valid check value counts. Reading self-extracting
files is optional.

## 3. File header (56 bytes)

Field names follow the vendor's description. All names and value lists
in this table are VENDOR unless marked otherwise.

| Offset | Size | Field | Meaning |
|--:|--:|:--|:--|
| 0 | 4 | signature | `DMS!` |
| 4 | 4 | identifier | ` PRO` (with a leading space) for disk archives of DMS 2.x, `FILE` for FMS sections, four zero bytes for DMS 1.x. Other tools overwrite it: `00 4D 61 50` ("MaP"), `AB 50 44 43` and `CHK0` were seen. **Never test it.** |
| 8 | 4 | info flags | Section 3.1 |
| 12 | 4 | date | Creation time in seconds, section 3.2 |
| 16 | 2 | low track | Lowest track in the archive. **Unreliable** |
| 18 | 2 | high track | Highest track in the archive. **Unreliable** |
| 20 | 4 | packed size | Usually the sum of the packed data sizes. **Unreliable** |
| 24 | 4 | unpacked size | Usually the sum of the unpacked sizes, with or without the extra tracks. **Unreliable** for disks; the size of the file for FMS sections (section 15) |
| 28 | 2 | OS version | Kickstart version of the creating machine. Bit 15 set: AGA chip set |
| 30 | 2 | OS revision | |
| 32 | 2 | CPU | 0 68000, 1 68010, 2 68020, 3 68030, 4 68040, 5 68060, 6 8086, 7 8088, 8 80188, 9 80186, 10 80286, 11 80386SX, 12 80386, 13 80486, 14 80586 |
| 34 | 2 | coprocessor | 0 none, 1 68881, 2 68882, 3 8087, 4 80287SX, 5 80387 |
| 36 | 2 | machine | 0 unknown, 1 Amiga, 2 PC, 3 Atari, 4 Macintosh. Always 1 in the survey |
| 38 | 2 | disk type 2 | Section 3.3 |
| 40 | 2 | CPU speed | In units of 0.01 MHz |
| 42 | 4 | time needed | Seconds it took to create the archive |
| 46 | 2 | creator version | DMS version times 100: 111 is 1.11, 204 is 2.04 |
| 48 | 2 | needed version | Version needed to extract, same form. 111 for most disks (also 100, 151 and 170), 200 or 204 for FMS |
| 50 | 2 | disk type | Section 3.3 |
| 52 | 2 | compression mode | The mode asked for when the archive was made: 0 to 6 as in section 8. Informational for a reader; each track has its own (but see section 13) |
| 54 | 2 | header CRC | CRC (section 5.1) of the 50 bytes at offsets 4 to 53 |

Some writers and tools leave text or garbage in unused bytes (for
example "10000" as the CPU speed, or the date repeated in the time
field). Nothing but the signature, the info flags, the two disk type
fields, the creator version and the CRC may influence decoding, and
even those only as described below.

**Recognition.** A DMS archive is recognised by the signature together
with a matching header CRC (REFERENCE: two readers do the same). A file
with the signature whose header CRC does not match is a damaged DMS
archive: all 347 corpus files had a correct one, although many had been
modified by later tools.

### 3.1 Info flags

| Bit | Value | Name | Meaning |
|--:|--:|:--|:--|
| 0 | 1 | NOZERO | The whole disk was archived. If clear, sectors that the file system marks as free may have been replaced by zeros |
| 1 | 2 | ENCRYPT | Packed data is encrypted (section 14) |
| 2 | 4 | APPENDS | Tracks were appended to the archive later |
| 3 | 8 | BANNER | A banner text is present |
| 4 | 16 | HIGHDENSITY | High-density disk |
| 5 | 32 | PC | PC (MS-DOS geometry) disk |
| 6 | 64 | DMS_DEVICE_FIX | Every track was packed independently for the DMS device driver |
| 7 | 128 | (REFERENCE-ONLY) | Made by a registered copy of DMS |
| 8 | 256 | FILE_ID.DIZ | A FILE_ID.DIZ text is present |
| 9 to 15 | | | Zero, except in two damaged fields of the survey. Ignore |
| 16 to 31 | | | Overwritten by third-party tools in about one archive in eight (values `0x7553`, `0xBB53`, `0x2E34`). **Ignore** |

Only bit 1 is needed for decoding. Texts are found by looking at the
tracks, not at bits 3 and 8, which are often wrong; the disk geometry
comes from the track sizes, not from bits 4 and 5.

### 3.2 Date

The value was produced by the C library of the DMS programs from the
Amiga's clock, which holds local time, using the library's default time
zone (US Central). In archives made with the genuine programs on a
machine whose clock showed 11:13 the field was 17:13, six hours more.
Interpreted as Unix time the field is therefore the local clock time
**plus six hours** (possibly five during US daylight saving time). The
true time zone of the maker is unknown, so the date is only good to
within a day (DECISION: show it as the plain Unix time it looks like,
or not at all). A few archives have nonsense in the field.

### 3.3 Disk type fields

Both fields use these values:

| Value | Meaning |
|--:|:--|
| 0 | Unknown (also any disk that is not an AmigaDOS disk) |
| 1 | AmigaDOS OFS (boot block `DOS` 0) |
| 2 | AmigaDOS FFS |
| 3 | OFS, international |
| 4 | FFS, international |
| 5 | OFS, directory cache |
| 6 | FFS, directory cache |
| 7 | File Masher System: the section holds a file (section 15) |

DMS 2.x writes the real type to "disk type 2" and, for the sake of
DMS 1.11, usually 1 to "disk type". A section is an **FMS section** if
*either* field is 7. In every FMS section seen (written by DMS 2.03,
which records itself as 201 there, and by 2.04) it is disk type 2 that
is 7 while disk type is 0.

The fields say nothing else that a reader needs: the file system is
visible in the disk image.

## 4. Track header (20 bytes)

| Offset | Size | Field | Meaning |
|--:|--:|:--|:--|
| 0 | 2 | signature | `TR` |
| 2 | 2 | number | Track number, section 6 |
| 4 | 2 | unused | Zero, except in one corpus archive. Ignore |
| 6 | 2 | packed size | Number of packed data bytes that follow the header |
| 8 | 2 | intermediate size | Number of bytes the dictionary stage must produce (modes 2 to 6). Mode 1: equal to the packed size. **Mode 0: meaningless**, often larger than the track |
| 10 | 2 | unpacked size | Number of bytes of the finished track |
| 12 | 1 | track flags | Below |
| 13 | 1 | mode | Compression mode, section 8 |
| 14 | 2 | checksum | Checksum (section 5.2) of the **unpacked** data |
| 16 | 2 | data CRC | CRC (section 5.1) of the **packed** data as stored in the file, before decryption |
| 18 | 2 | header CRC | CRC of the first 18 bytes of the track header |

Track flags:

| Bit | Value | Meaning |
|--:|--:|:--|
| 0 | 1 | **Keep state.** The decoder state is kept for the next track. If clear, the state is reset after this track (section 9.3) |
| 1 | 2 | Modes 5 and 6: the packed data starts with new code tables (section 13.2). If clear, the tables of an earlier track are used |
| 2 | 4 | Modes 5 and 6: the run-length stage follows. If clear, the output of the dictionary stage is the finished track |
| 3 to 7 | | Ignore. Genuine DMS accepts them set (CONFIRMED (genuine)) |

Bits 1 and 2 are also set on tracks of modes 0 and 1, where they mean
nothing: they are left over from an attempt to pack the track with a
heavy mode. Bit 0 counts for every mode, including 0 and 1.

## 5. Check values

### 5.1 CRC

The CRC of file headers, track headers and packed data is the common
16-bit CRC known as CRC-16/ARC:

- 16-bit register, starting at 0;
- bit-reflected processing: each byte enters at the low end, and the
  register shifts right;
- reflected polynomial `0xA001` (normal form `0x8005`);
- no final inversion.

Check value: the CRC of the nine ASCII bytes `123456789` is `0xBB3D`.

### 5.2 Checksum

The checksum of the unpacked data is the sum of all its bytes, each
taken as a number from 0 to 255, modulo 65,536. It covers exactly
"unpacked size" bytes.

This is a weak check: it does not notice swapped bytes, and a track of
zeros always has checksum 0.

## 6. Track numbers

The kind of a track record follows from its number and its unpacked
size.

The **cylinder size** is the number of bytes in one cylinder:

| Unpacked size of a disk track | Disk |
|--:|:--|
| 11,264 | Amiga double density: 2 sides × 11 sectors × 512 |
| 22,528 | Amiga high density: 2 × 22 × 512 |
| 18,432 | PC high density, 1.44 MB: 2 × 18 × 512. Used for PC and Macintosh disks |
| 9,216 | PC double density, 720 KB: 2 × 9 × 512. VENDOR; not observed |

Every disk track of the corpus (18,510 of them) has one of the first
three sizes, and all disk tracks of one archive have the same size.

| Number | Unpacked size | Kind |
|:--|:--|:--|
| 0 to 83 | a cylinder size | **Disk track** for the cylinder with that number |
| 0 | 1,024 | **Boot block advert.** A boot block with a text that a bulletin board added; it was shown when the archive was unpacked. Not part of the disk. The unpacked data starts with `44 4F 53 00` and a 4-byte boot block checksum; the text is the other 1,016 bytes, with line feeds and padded with spaces |
| 80 | any other size | **FILE_ID.DIZ** text |
| `0xFFFF` (−1) | any | **Banner** text. Other values from `0x8000` upwards are treated alike (REFERENCE-ONLY: two readers mention −2) |
| 999, and 1000 upwards | | Parts of a file, only in FMS sections (section 15) |
| anything else | | Unknown: report and skip |

- Cylinders 80 to 83 exist on over-formatted disks. One corpus archive
  has cylinders 0 to 81; its tracks 80 and 81 have the full cylinder
  size and continue the compression state of track 79. A reader that
  takes every track 80 for a text loses them. The limit of 83 is a
  DECISION (drives do not step further).
- Texts are Latin-1 with line feeds and often contain terminal control
  sequences. A FILE_ID.DIZ is normally stored in mode 0; banners occur
  in modes 0 to 4.
- Several banners, several adverts and several FILE_ID.DIZ texts in one
  archive are common; bulletin boards added them at each upload. They
  occur before, between and after the disk tracks. A disk track can
  follow a FILE_ID.DIZ.
- Extra tracks never disturb the disk tracks around them (section 9.3).

What a reader does with texts is its own affair (DECISION: offer them as
separate small items beside the disk image, or ignore them).

## 7. Building the disk image

- **Position.** Track *n* goes to byte *n* × cylinder size of the image.
  Within a track the bytes are in image order: side 0 sectors first,
  then side 1. This is exactly the layout of an `.adf` file.
- **Order.** Track records are decoded strictly in file order, because
  of the carried state, but their numbers need not ascend: archives with
  the orders 74, 0 and 57, 29, 0 and 0, 40, 23 are in the corpus.
- **Duplicates.** If a disk track number occurs more than once, **the
  last one wins**. DMS wrote each track to the disk as it came, so later
  tracks replaced earlier ones. Two corpus archives have a full-size
  advert as a first track 0 and the real track 0 after it.
- **Missing tracks** are normal: archives with one, two or three tracks
  were used to distribute patches for a disk the user already had. DMS
  left the other cylinders of the target disk alone. DECISION: the image
  has zeros there, and the reader reports which cylinders are missing.
- **Image size.** DECISION: 80 cylinders, or up to the highest disk
  track if that is above 79. So the image of a complete archive is
  901,120 bytes (Amiga double density), 1,802,240 (Amiga high density),
  1,474,560 (PC high density) or 737,280 (PC double density), and a
  partial archive gives an image of the same size.
- The cylinder size is that of the first disk track of the section. A
  disk track of a different size in the same section is reported and
  skipped (DECISION).
- A section without any disk track gives no image. This happens: some
  archives hold only a banner.
- The low track, high track and unpacked size fields of the file header
  are not used, and disagreement is not reported. In 58 of 347 corpus
  archives the track range does not describe the tracks that are there.
- Two sections that both have disk tracks give two images (DECISION).
  Four real archives are like this (section 21.2). An empty section gives
  nothing.

## 8. Compression modes

| Mode | Vendor's name | Dictionary stage | Then |
|--:|:--|:--|:--|
| 0 | NOCOMP | none | the packed data is the track |
| 1 | SIMPLE | none | run-length stage on the packed data |
| 2 | QUICK | section 10 | run-length stage |
| 3 | MEDIUM | section 11 | run-length stage |
| 4 | DEEP | section 12 | run-length stage |
| 5 | HEAVY1 | section 13, 4 KiB window | run-length stage if track flag bit 2 is set |
| 6 | HEAVY2 | section 13, 8 KiB window | run-length stage if track flag bit 2 is set |

The vendor's description also reserves 7 HEAVY3, 8 HEAVY4 and 9 HEAVY5.
No version of DMS is known to write them and they were not seen. Any
mode above 6 is unsupported.

Modes 2 to 4 were written by DMS 1.00 to 1.03 only, modes 5 and 6 from
1.10 on. Modes 0 and 1 are used by all versions, also for single tracks
of an archive that is otherwise packed with another mode, whenever that
gave a shorter result.

Decoding a track, in order:

1. Check the header CRC; read the packed data; check the data CRC.
2. If the archive is encrypted, decrypt the packed data (section 14).
3. Modes 2 to 6: run the dictionary stage until the intermediate size is
   reached. Modes 0 and 1 have no dictionary stage.
4. Modes 1 to 4, and modes 5 and 6 with track flag bit 2: run the
   run-length stage until the unpacked size is reached. Modes 5 and 6
   without bit 2: the intermediate data is the track; the two sizes are
   then equal.
5. Compare the checksum with the unpacked data.
6. If track flag bit 0 is clear, reset the state (section 9.3).

Mode 0: the track is the first "unpacked size" bytes of the packed data.
The two sizes are equal in genuine archives; if the packed data is
shorter, the track is damaged.

A packed size of 0 is possible in theory (section 13.5: a track that
needs no bits and reuses tables). It was not seen, and genuine DMS stops
with a read error when it meets it (CONFIRMED (genuine)); xDMS decodes
such a track. DECISION: decode it like any other.

### 8.1 Run-length stage

The input is read byte by byte. The escape byte is `0x90`.

| Input | Output |
|:--|:--|
| *v* (not `0x90`) | *v* |
| `90 00` | one byte `0x90` |
| `90` *n* *v*, with *n* from 1 to 254 | *n* bytes of value *v* |
| `90 FF` *v* *h* *l* | 256 × *h* + *l* bytes of value *v* |

Note the order: the count comes first, then the value, then, for the
long form, the 16-bit count. The value may itself be `0x90`. The run is
the only place where the output grows; the smallest full track of zeros
is the five bytes `90 FF 00 2C 00`.

- A long run may have any count, also one below 255 (CONFIRMED
  (genuine) for 1, 2, 3 and 254; DMS itself writes only longer ones).
  DECISION: a count of 0 writes nothing. Genuine DMS counts nothing in
  its checksum but fills the rest of the track with the value, so its
  output is wrong although it reports no error. No archive has it.
- The stage ends when the unpacked size is reached. The runs of one
  track never continue in the next.
- A run that would pass the unpacked size is cut off there (DECISION).
  Genuine DMS adds the surplus to its checksum, so it accepts such a
  track only if the surplus does not change the sum, in practice a run
  of zeros (CONFIRMED (genuine)). xDMS rejects it. No undamaged corpus
  track has one.
- Input that is left over is ignored (DECISION; genuine DMS goes on
  unpacking it and then finds a wrong checksum, and no undamaged corpus
  track has any).
- If the input ends first, the track is damaged.

## 9. Common to modes 2 to 6

### 9.1 Bit order

Bits are taken from each packed byte **most significant bit first**, and
the bytes are taken in file order. A field of *n* bits read as a number
has its first bit as the most significant one. The bits of a prefix code
are also read in this order.

The bit stream starts at the first byte of the packed data of each
track. Bits left at the end of a track are discarded: up to 7 padding
bits, and in genuine archives up to 2 further bytes. No undamaged corpus
track needs more bits than its packed data has. If a decoder does run
past the end, the track is damaged; a decoder may supply zero bits for
looking ahead, but must stop once a symbol has *used* bits that do not
exist.

### 9.2 Dictionary

All modes use **one shared buffer** of 16,384 bytes, but each has its
own window size (the part of the buffer it uses, always from the start
of the buffer) and its own position:

| Mode | Window size W | Position at reset | Added to the position after each track |
|:--|--:|--:|--:|
| 2 quick | 256 | 251 | 5 |
| 3 medium | 16,384 | 16,318 | 66 |
| 4 deep | 16,384 | 16,324 | 60 |
| 5 heavy 1 | 4,096 | 0 | 0 |
| 6 heavy 2 | 8,192 | 0 (one position shared by modes 5 and 6) | 0 |

- Every output byte of the dictionary stage, literal or copied, is also
  stored in the buffer at the position, and the position then advances
  by one, modulo W.
- A match of length *L* and distance *D* copies *L* bytes, one at a
  time, from the buffer position (position − *D*) modulo W. Source and
  destination may overlap, and then the copy repeats bytes it has just
  written.
- The dictionary holds *intermediate* data, not unpacked data.
- "Added after each track" means: when the dictionary stage of a track
  is finished, the position moves on by this amount without writing
  anything. The buffer keeps whatever was there. So for these modes
  distances into an earlier track are larger by 5, 66 or 60 than the
  amount of data suggests. The number is the longest match of the mode.
- After a reset the buffer is all zeros, and matches **do** reach into
  that area: corpus archives have up to six matches that start before the
  first byte written.
- A match may be longer than what is left of the intermediate size. No
  corpus track does this. If it happens, the surplus is not passed on,
  but it is written to the buffer and counted in the position
  (CONFIRMED (genuine)). The stage then ends.
- The heavy position is shared: mode 6 continues at the position that
  mode 5 reached, counted modulo 8,192, while mode 5 uses the same
  counter modulo 4,096.

Sharing one buffer between modes matters only if two different modes
with a dictionary follow each other without a reset. That does not occur
in the corpus. The rule above is CONFIRMED (genuine) for mode 2 followed
by 6 and for modes 5 and 6 in alternation (with the restriction of
section 13 on the header's compression mode); the genuine programs hang when an archive
starts with a mode 3 track that keeps its state and continues with mode
4, so nobody can have used that.

### 9.3 State and reset

The state that is carried from track to track:

| State | Used by | Cleared by a reset |
|:--|:--|:--|
| Buffer contents | 2 to 6 | yes, to zeros |
| The four positions | 2 to 6 | yes, to the values of section 9.2 |
| Adaptive tree | 4 | yes, to the initial tree of section 12.1 |
| Literal/length code table and distance code table | 5, 6 | **no** |
| Last distance | 5, 6 | **no** |

A reset takes place

- before the first track of a section, and
- after every disk track whose track flag bit 0 is clear, whatever its
  mode.

At no other time: a change of mode or a gap in the track numbers does
not reset anything.

The two "no" entries: code tables survive a reset (CONFIRMED (genuine);
no corpus archive relies on it, since DMS sends new tables on the first
heavy track after a reset). That they also survive the reset at the
start of a section follows from this and was not checked on its own. The
last distance survives a reset; one corpus archive decodes only this
way, and both genuine programs decode it. At the very start of a file
there are no code tables, and the last value is 0.

**Extra tracks are isolated.** An extra track (section 6) is decoded
with a fresh state of its own, all of it as at the start of a file. It
neither uses nor changes the state of the disk tracks, and its track
flag bit 0 has no effect on them. This was tested: decoding banners with
the common state makes three corpus archives with deep banners fail. As
far as seen, extra tracks do not depend on each other either.

Genuine DMS 1.11 and 2.03 differ in one point: after an extra track they
also start the *disk* tracks from a reset state, whatever the mode and
the flags of the extra track (CONFIRMED (genuine)). It matters only if
an extra track stands between two disk tracks of which the first kept
its state. xDMS goes on with the kept state. One archive of that kind
was found (`shadowfightAGA_tr+11.dms`, tracks 0, banner, 27, 28, 29,
with the appended flag); it unpacks the same way in both. DECISION: keep
the state, as xDMS does. If the first disk track after such an extra
track fails its checksum, a reader may try it again from a reset state.

A reader that does not want the texts can therefore skip extra tracks
without decoding them. Disk tracks cannot be skipped, unless a reset
lies between them and the track that is wanted; and even then the last
distance is missing.

## 10. Mode 2: quick

Window 256. Each item starts with one bit:

| Bits | Meaning |
|:--|:--|
| `1`, then 8 bits | Literal byte |
| `0`, then 2 bits *a*, then 8 bits *b* | Match of length *a* + 2 (2 to 5) and distance *b* + 1 (1 to 256) |

Items are read until the intermediate size is reached; then 5 is added
to the position.

## 11. Mode 3: medium

Window 16,384. The mode uses one fixed prefix code, the **position
code**, both for lengths and for the upper part of distances.

### 11.1 The position code

64 values, code lengths 3 to 8:

| Values | Number | Code length | First code | Last code |
|:--|--:|--:|:--|:--|
| 0 | 1 | 3 | `000` | `000` |
| 1 to 3 | 3 | 4 | `0010` | `0100` |
| 4 to 11 | 8 | 5 | `01010` | `10001` |
| 12 to 23 | 12 | 6 | `100100` | `101111` |
| 24 to 47 | 24 | 7 | `1100000` | `1110111` |
| 48 to 63 | 16 | 8 | `11110000` | `11111111` |

Within a row the codes are consecutive binary numbers. The code is
complete. As a check, looking at the next 8 bits as a number: `0x00` to
`0x1F` is value 0, `0x20` to `0x4F` values 1 to 3 (16 numbers each),
`0x50` to `0x8F` values 4 to 11 (8 each), `0x90` to `0xBF` values 12 to
23 (4 each), `0xC0` to `0xEF` values 24 to 47 (2 each), `0xF0` to `0xFF`
values 48 to 63 (1 each).

### 11.2 Items

| Bits | Meaning |
|:--|:--|
| `1`, then 8 bits | Literal byte |
| `0`, then a position code *a*, then a position code *b*, then 8 bits *c* | Match of length *a* + 3 (3 to 66) and distance 256 × *b* + *c* + 1 (1 to 16,384) |

Items are read until the intermediate size is reached; then 66 is added
to the position.

## 12. Mode 4: deep

Window 16,384. Literals and lengths are coded with one adaptive prefix
code (the scheme known as LZHUF) with 314 symbols:

| Symbol | Meaning |
|:--|:--|
| 0 to 255 | Literal byte |
| 256 to 313 | Match of length symbol − 253 (3 to 60), followed by a distance: a position code *b* (section 11.1), then 8 bits *c*; the distance is 256 × *b* + *c* + 1 |

There is no flag bit. The adaptive code is updated after each symbol,
before the distance bits are read or not read; the order does not matter
since distances do not touch it. Items are read until the intermediate
size is reached; then 60 is added to the position.

The adaptive tree persists across tracks and is only set back by a
reset.

### 12.1 The tree

The tree has 627 nodes in places 0 to 626: 314 leaves (one per symbol)
and 313 inner nodes. Each node has a **weight**. The places are kept in
order of weight, never decreasing from place 0 to place 626. The root is
always in place 626. Each inner node has two children, which are always
in two neighbouring places *p* and *p* + 1; the child in place *p* is
taken on bit 0, the child in place *p* + 1 on bit 1.

**Initial tree.**

- Places 0 to 313: the leaves for symbols 0 to 313 in order, each with
  weight 1.
- Places 314 to 626: inner nodes. Place 314 + *k* has the nodes in
  places 2*k* and 2*k* + 1 as children, and its weight is the sum of
  theirs.

The root's weight is then 314.

**Decoding a symbol.** Start at the root. Read a bit, go to the child it
selects, and repeat until a leaf is reached. In the initial tree the
codes have 8 or 9 bits.

### 12.2 Update after each symbol

1. If the weight of the root is exactly 32,768, rebuild the tree
   (section 12.3) first.
2. Start with the leaf of the symbol, in its current place.
3. Let *w* be the weight of the current node before the change and *p*
   its place. Find the **highest** place *q* ≥ *p* such that all places
   from *p* to *q* have weight *w*.
4. If *q* is not *p*, exchange the two nodes in places *p* and *q*. An
   exchange moves whole subtrees: the nodes trade places together with
   their children, and the children's parent becomes the new place.
   The children themselves stay where they are.
5. Add 1 to the weight of the node now in place *q* (the node that
   started in place *p*).
6. If it is the root, the update is finished. Otherwise continue with
   step 3 for its parent, that is, for the inner node whose children
   include place *q* **after** the exchange.

Step 3 can never select an ancestor of the current node, because a
parent always weighs more than either child.

### 12.3 Rebuilding

When the root has reached 32,768:

1. Take the 314 leaves in the order of their places. Replace each weight
   *w* by (*w* + 1) / 2, rounded down. The order stays the same, and it
   is still ordered by weight. These are the first 314 entries of a new
   list.
2. For *k* = 0, 1, 2, … 312: take the entries in places 2*k* and
   2*k* + 1 of the new list as it is at that moment, and make an inner
   node with those two as children and the sum of their weights. Insert
   it into the list **directly after the last entry whose weight is not
   greater than** the new weight. Entries behind it move up by one place.
3. The list, now with 627 entries, is the new tree.

The insertion place is always behind place 2*k* + 1, so the children's
places do not change any more.

Then the update of section 12.2 continues with step 2: the symbol that
triggered the rebuilding is counted in the new tree, starting from its
leaf's new place.

Rebuilding happens in real archives when many tracks are packed without
a reset; two corpus archives need it 28 and 30 times.

## 13. Modes 5 and 6: heavy 1 and heavy 2

The two modes are the same except for the constants here. Both are close
relatives of the `-lh4-`/`-lh5-` methods of LHA.

| | Mode 5 | Mode 6 |
|:--|--:|--:|
| Window W | 4,096 | 8,192 |
| Number of distance symbols P | 14 | 15 |
| Distance symbol that means "last distance" (P − 1) | 13 | 14 |

**The mode of the track decides, not that of the file header.** Genuine
DMS 1.11 and 2.03 take the meaning of the last-distance symbol from the
compression mode field of the *file header* (section 3): with a 6 there,
symbol 13 of a mode 5 track is not the last distance to them, and with a
5 there, mode 6 tracks go wrong; with any other value both do
(CONFIRMED (genuine)). In real archives this makes no difference: in all
451 archives with heavy tracks examined for the test files, the two
modes are equal. xDMS uses the mode of the track, and so should a reader
(DECISION).

### 13.1 Items

The literal/length code has 510 symbols:

| Symbol | Meaning |
|:--|:--|
| 0 to 255 | Literal byte |
| 256 to 509 | Match of length symbol − 253 (3 to 256), followed by a distance |

The distance follows as a distance symbol *s* and extra bits. It gives a
value *v*; the distance is *v* + 1.

| *s* | *v* |
|:--|:--|
| 0 | 0 |
| 1 to P − 2 | 2^(*s* − 1) + the next *s* − 1 bits (none for *s* = 1) |
| P − 1 | the **last distance** value (section 13.6) |

So *v* reaches 4,095 in mode 5 and 8,191 in mode 6. Items are read until
the intermediate size is reached. There are no blocks and no end symbol,
and nothing is added to the position.

### 13.2 Code tables at the start of a track

If track flag bit 1 is set, the packed data starts with the
literal/length code table and then the distance code table. Otherwise
the items start immediately, and both tables of the most recent track
that had any are used.

**Literal/length table.**

- 9 bits: the count *n*.
- If *n* is 1 to 510: *n* code lengths of 5 bits each, for symbols 0,
  1, 2 and so on. Symbols from *n* on have length 0, meaning unused.
- If *n* is 0: 9 more bits give the only symbol in use. Its code has
  **no bits**.
- *n* above 510: malformed.

**Distance table.**

- 5 bits: the count *n*.
- If *n* is 1 to P: *n* code lengths of 4 bits each, for symbols 0, 1, 2
  and so on. The rest have length 0.
- If *n* is 0: 5 more bits give the only symbol in use, with a code of
  no bits. This is common when a track has no matches or few.
- *n* above P: malformed.

Unlike in LHA there is no third table that packs the lengths, no unary
escape for long lengths and no field for skipping zeros. The lengths
stand in the stream as they are. A single symbol above 509, or a single
distance symbol above P − 1, is malformed.

The tables stay valid across tracks and resets (section 9.3). If a track
without tables comes before any track with tables, it is damaged. If a
mode 6 track uses tables that came with a mode 5 track, or the reverse,
only the meaning of the symbols changes (CONFIRMED (genuine); not
observed in the corpus).

### 13.3 From code lengths to codes

Codes are assigned in the usual canonical way:

- Codes of one length are consecutive binary numbers, given to the
  symbols in ascending order of symbol number.
- The first code of length 1 is 0. The first code of length *l* + 1 is
  twice the number that follows the last code of length *l*, or twice
  the first unused code of length *l* if there are none of that length.

Example: lengths 2, 1, 0, 2 for symbols 0 to 3 give symbol 1 the code
`0`, symbol 0 the code `10` and symbol 3 the code `11`.

### 13.4 Valid codes

The code must be **complete**: the sum over all used symbols of
2^(−length) must be exactly 1. All tables of the corpus are. A table
whose sum is above or below 1, including one with a count above 0 but
only zero lengths, is malformed.

Lengths go up to 31 in the literal/length table and 15 in the distance
table as far as the fields allow. The longest seen are 17 and 12.
Genuine DMS and xDMS decode literal/length codes of up to 28 bits;
tracks with codes of 29, 30 or 31 bits come out wrong in both
(CONFIRMED (genuine)). An optimal code for at most 65,535 symbols is
never longer than 22 bits, so no packer produces such lengths. A decoder
must support 28 bits; DECISION: 29 to 31 are decoded in the obvious way,
or rejected as malformed.

### 13.5 Single-symbol codes

With a single literal/length symbol the decoder produces it without
reading any bits. A single literal 65 with an intermediate size of 100
is 100 times `A` from no input at all. This is valid but not seen;
single distance symbols are.

### 13.6 The last distance

The decoder keeps the value *v* of the most recent match whose distance
symbol was not P − 1. Distance symbol P − 1 uses it unchanged.

- It starts at 0 when the first section of a file is opened.
- It is **not** reset between tracks, not by a reset (section 9.3), not
  by a change between modes 5 and 6, and not at the start of a new
  section. CONFIRMED (genuine) for resets and for file sections: an FMS
  archive in which the second file starts with symbol P − 1 is unpacked
  correctly by DMS 2.03 only if the value of the first file is still
  there.
- The start value 0 is CONFIRMED (genuine) for both modes, against one
  reader that uses another value for mode 5.

**Archives with an inherited value.** The packing side of DMS keeps the
value in the same way, also from one *archive* to the next when several
are made in one run. A few archives (4 of 1,283 checked) therefore start
with a value that belonged to the archive made before. They use symbol
P − 1 before any distance has been given and fail their checksum with 0.
xDMS and both genuine DMS versions reject all four. They are otherwise
sound: with the right value every track decodes.

A reader may recover them (DECISION, optional). The condition is that

- a disk track fails (its checksum, its run-length stage, or its end of
  input), and
- in this file no heavy disk track up to that point has given a distance
  explicitly before the first use of symbol P − 1; in other words the
  start value was used.

Then try start values from 1 to W − 1 for the first heavy track that
used the start value, and take the smallest with which that track and
the failing track are both right. In all four archives exactly one value
out of 8,192 works (4, 4, 7 and 7). Because the checksum has only
16 bits, a wrong value can pass by chance; report that the track was
recovered by guessing. The same applies to a section added to an
existing archive: its packer started with 0, so if the value carried
over from the section before fails, try 0 first.

## 14. Encryption

An archive is encrypted if bit 1 of the info flags is set (section 3.1).
About one archive in a thousand is. Headers are never encrypted, and the
data CRC covers the encrypted bytes, so an archive can be listed and its
file integrity tested without the password.

**DECISION: a reader without a password reports the archive as
encrypted, lists what the headers show, and does not decode the disk
tracks.** The rest of this section is for a reader that accepts one.

- The key is a single 16-bit number: the CRC (section 5.1) of the
  password's bytes, without a terminator. Case matters.
- Decryption runs over the packed data of a track, before
  decompression. The state is a 16-bit register *K*, set to the key at
  the start of the section.
- For each stored byte *c*: the plain byte is *c* exclusive-or the low 8
  bits of *K*. Then *K* becomes (*K* shifted right by one bit) + *c*,
  modulo 65,536. Note that it is the **stored** byte *c* that is added.
- *K* continues from one track to the next through the whole section and
  is not reset with the decoder state. All of a track's packed bytes
  pass through it, also those the decompressor does not need. Skipping a
  track is not possible without running its bytes through *K*.
- The text track 80 is not encrypted, and its bytes do not pass through
  *K*. REFERENCE-ONLY. One reader notes that some texts are encrypted
  all the same: if the plain text fails its checksum, try it decrypted.
- Banners and other extra tracks count as ordinary tracks here
  (REFERENCE-ONLY; no encrypted archive with one was seen).

There is no password check. A wrong password shows as malformed tables
or wrong checksums, normally in the first track.

The rules are CONFIRMED (corpus) for the disk tracks of seven encrypted
archives. Their passwords are unknown; the keys were found by trying all
65,536 values on the first track, which gave exactly one that produced
the right checksum, and with it all 80 tracks of each archive decoded.
The same holds for all 40 encrypted ones among 497 further real archives,
and xDMS makes the same disks of them when it gets a password with that
key. Such a search is quick, but whether a reader should offer it is a
question for the project, not for this specification.

FMS sections were never seen encrypted, and the genuine programs offer
no option for it.

## 15. FMS sections: archived files

DMS 2.x can also pack files. The result has the extension `.fms`, or is
added to a `.dms`. Each file is a section of its own: a file header with
identifier `FILE` and disk type 2 equal to 7 (section 3.3), then:

| Track number | Contents |
|:--|:--|
| 999 | File name record, always **stored as it is** |
| 1000, 1001, 1002, … | The file's contents in pieces of up to 11,264 bytes unpacked; every piece but the last is full |

- The file's size is the "unpacked size" of the file header. In the FMS
  archives seen it equals the sum of the unpacked sizes of the pieces.
  For disks the field may also count the texts (section 3); a file
  section with a text was not seen. DECISION: accept the sum of the
  pieces with or without the texts of the section (`disk-and-file` in
  `testdata/dms/` counts them); any other size means a damaged file.
- **The name record ignores its header.** Its mode, track flags and
  checksum fields are left over from the last piece of the *previous*
  file and must not be used: read the packed data as plain bytes. Packed
  size and unpacked size are equal, and the data CRC and header CRC are
  right.
- The pieces are ordinary track records in modes 0 to 6 and are decoded
  like disk tracks, with state carried from piece to piece under track
  flag bit 0. Each file starts with a reset, but the last distance is
  carried from file to file (section 13.6).
- A piece number that does not follow the previous one means a damaged
  file.
- Track 80 and banner records can follow or precede the pieces and have
  their usual meaning.
- A file of size 0 is not stored by DMS 2.03: it writes no section.

### 15.1 Name record

Two forms exist. They are told apart by the **first byte**:

**First byte not zero** (DMS 2.03, CONFIRMED (genuine); presumably all
versions before 2.04): the
whole record is the name.

**First byte zero** (DMS 2.04; observed in two archives with four
files). The vendor calls the first 4 bytes protection bits; the first of
them is zero for ordinary files:

| Offset | Size | Field |
|--:|--:|:--|
| 0 | 4 | AmigaDOS protection bits |
| 4 | 12 | AmigaDOS date: three u32 (days since 1 January 1978, minutes since midnight, 1/50 seconds since the minute), local time |
| 16 | 1 | Length *n* of the string that follows, bits 0 to 6; bit 7 set: that string is a comment, not the name |
| 17 | *n* | Name, or comment |
| 17 + *n* | 1 | Only if bit 7 was set: length of the name |
| 18 + *n* | | Only if bit 7 was set: the name |

The comment form is REFERENCE-ONLY. If a length passes the end of the
record, the record is malformed.

Names use `/` between directories, have no leading volume name in what
was seen, and are Latin-1. They come from the archive's maker and can
contain anything: treat them as untrusted paths (section 20).

## 16. Damaged archives

Every disk track is judged on its own; a reader should give what can be
given and say what is wrong.

| Finding | Action (DECISION) |
|:--|:--|
| Signature right, file header CRC wrong at the start of the file | Report; the file is a damaged DMS archive. Continue with the track records |
| Track header CRC wrong | The packed size cannot be trusted: end of the archive here. Report the offset |
| File ends inside packed data | The last track is damaged; end of the archive |
| Data CRC wrong | Report, then decode as usual. If the checksum still matches, the track is good. If not, report both: the archive was damaged after it was made |
| Data CRC of a file name record wrong | The name may be wrong, and nothing else covers it: its checksum field is not its own (section 15). Report it as damaged |
| Unknown mode, malformed tables, input exhausted, checksum wrong | The track is **damaged**. Report it with its number |
| Disk track missing | Section 7 |

- For a damaged disk track, put into the image whatever was decoded, as
  much as there is, followed by zeros up to the cylinder size. The
  report must name the cylinder. With nothing decoded the cylinder is
  all zeros. In detail: if the input of the dictionary stage ends early
  (also because the file ends there), the output of all items whose bits
  are complete goes through the run-length stage. A run whose escape
  sequence is incomplete writes nothing.
- Continue with the next track afterwards. The rule for the reset
  (track flag bit 0) applies as if the track had been good. If a damaged
  track kept its state, the following tracks up to the next reset may
  come out wrong; their own checksums tell. A heavy track that fails
  while its tables are read leaves the tables unusable until the next
  track with tables.
- Archives damaged when they were made exist. The vendor's release notes
  for DMS 2.04 describe a packing error in earlier versions that
  corrupted tracks without any message. In the corpus one such track
  lacks its last input byte and one has a wrong last byte. Genuine DMS
  rejects them too. Report them like any other damage.

## 17. Worked examples

### 17.1 The smallest complete archive

81 bytes; track 0 is a full cylinder of zeros in mode 1:

`44 4D 53 21 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 4F 00 00 00 00
00 00 00 00 00 00 00 00 00 00 00 00 00 01 00 01 00 00 00 00 00 00 00 6F
00 6F 00 01 00 01 55 A1` (file header),
`54 52 00 00 00 00 00 05 00 05 2C 00 00 01 00 00 C9 EC 9D 8B` (track
header), `90 FF 00 2C 00` (packed data).

- Header CRC `0x55A1` over 50 bytes. High track 79 although only track 0
  is there.
- Track 0: packed 5, intermediate 5, unpacked 11,264, flags 0, mode 1,
  checksum 0, data CRC `0xC9EC`, header CRC `0x9D8B`.
- The single run is `0x2C00` = 11,264 zeros. The track has SHA-256
  `5309e677c79cffae49a65728c61b436d3cdc2a2bab4c81bf0038415f74a56880`;
  the image is 901,120 zeros, and cylinders 1 to 79 are missing.

### 17.2 Quick, bit by bit

Packed `A0 D0 90 08 09`, intermediate size 8, fresh state:

| Bits | Item | Output |
|:--|:--|:--|
| `1 01000001` | literal `0x41` | `A` |
| `1 01000010` | literal `0x42` | `B` |
| `0 10 00000001` | match, length 2 + 2, distance 1 + 1 | `ABAB` |
| `0 00 00001001` | match, length 0 + 2, distance 9 + 1 | two zeros |

The last match starts four bytes before the first output, in the part of
the buffer that is still zero. The position went from 251 over 255 and
0 to 3; after the track 5 is added, giving 8. In a following track that
keeps the state, distance 13 therefore reaches the first `A` again: it
is at buffer position 251, and 8 − 13 modulo 256 is 251.

### 17.3 Medium, bit by bit

Packed `A0 D0 A8 60 00 84 40 60`, intermediate size 10, fresh state:

| Bits | Item | Output |
|:--|:--|:--|
| `1 01000001`, `1 01000010`, `1 01000011` | literals | `ABC` |
| `0 000 000 00000010` | *a* = 0, *b* = 0, *c* = 2: length 3, distance 3 | `ABC` |
| `0 0010 0010 00000011` | *a* = 1, *b* = 1, *c* = 3: length 4, distance 260 | four zeros |

### 17.4 Deep, bit by bit

Packed `E6 E2 F3 B0 C6 00 18 D3 00`, intermediate size 11, fresh state.
In the initial tree symbol 65 is in place 65 and has the code
`111001101`.

| Bits | Symbol | Exchanges of places in the update | Output |
|:--|--:|:--|:--|
| `111001101` | 65 | 65 with 313 | `A` |
| `11000101` | 65 | 313 with 469 | `A` |
| `111001110` | 66 | 66 with 312 | `B` |
| `1100001` | 65 | none | `A` |
| `10001100`, then `000` `00000001` | 256, distance 2 | 256 with 311, 313 with 468 | `BAB` |
| `10001101`, then `0011` `00000000` | 257, distance 513 | 257 with 310 | four zeros |

In the first update the leaf in place 65 has weight 1, as have all
places up to 313, so it moves to 313 and gets weight 2. Its parent there
is place 470 with weight 2; places 314 to 470 all weigh 2, and place 471
(two inner nodes of weight 2) weighs 4, so nothing moves.

In the second update the leaf in place 313 has weight 2, the same as
places 314 to 469, but place 470 is now 3. So the leaf changes places
with the inner node in 469. That is why its next code has 7 bits.

### 17.5 Deep, rebuilding

From a fresh state, decode the symbol 65 32,454 times. The root then
weighs 314 + 32,454 = 32,768, the leaf of 65 weighs 32,455, symbol 65
has the code `1` and symbol 66 the code `001001110`. If 66 comes next,
it is still read with that code. Then its update first rebuilds the
tree: the leaf weights become 16,228 for symbol 65 and 1 for the 313
others, the root weighs 16,541, and symbol 66 would have the code
`0111010000`. After counting it, the root weighs 16,542, and the codes
are `1` for 65, `011000110` for 66, `0110001110` for 0 and `0111001111`
for 313.

## 18. Test vectors

### 18.1 Single tracks

Each row is one track decoded with fresh state. "Mid" is the
intermediate size. All were built by hand and are accepted by xDMS.

| Mode | Flags | Packed data | Mid | Unpacked data |
|--:|--:|:--|--:|:--|
| 1 | 0 | `41 90 00 90 03 42 90 FF 43 00 05` | 11 | `41 90 42 42 42 43 43 43 43 43` |
| 2 | 0 | `A0 D0 90 08 09` | 8 | `41 42 41 42 41 42 00 00` |
| 3 | 0 | `A0 D0 A8 60 00 84 40 60` | 10 | `41 42 43 41 42 43 00 00 00 00` |
| 4 | 0 | `E6 E2 F3 B0 C6 00 18 D3 00` | 11 | `41 41 42 41 42 41 42 00 00 00 00` |
| 6 | 2 | `00 40 00 00` | 9 | nine zeros |

The last row has single-symbol codes for both tables: literal/length
symbol 256 and distance symbol 0. Its items have no bits.

Checksums, for checking the harness: `0x02E6`, `0x0189`, `0x018C`,
`0x01CA`, `0`; data CRCs: `0xD0A3`, `0x327F`, `0x9433`, `0xECE1`,
`0xD401`.

### 18.2 Heavy tables and all distance forms

Modes 5 and 6 with track flags 2 and intermediate size 12. The
literal/length table has count 257 with length 2 for symbols 65 and 66
and length 1 for symbol 256; the distance table has count P with length
1 for symbol 1 and length 2 for symbols 3 and P − 1. So the codes are
`0` for 256, `10` for 65 and `11` for 66; `0` for distance symbol 1,
`10` for 3 and `11` for P − 1.

Packed data, with zero bytes counted instead of written out:

- Mode 5: `80 80`, 40 zero bytes, `42`, 118 zero bytes, `05 C0 20 40 00
  00 00 00 56 39 40` (172 bytes, CRC `0x43DD`).
- Mode 6: the same up to the 118 zero bytes, then `05 E0 20 40 00 00 00
  00 05 63 94` (172 bytes, CRC `0xC716`).

The items, after the tables:

| Bits | Item | Output |
|:--|:--|:--|
| `10` | literal 65 | `A` |
| `11` | literal 66 | `B` |
| `0 0` | length 3, distance symbol 1: *v* = 1, distance 2 | `ABA` |
| `0 11` | length 3, last distance: 2 | `BAB` |
| `10` | literal 65 | `A` |
| `0 10 10` | length 3, distance symbol 3, extra bits 2: *v* = 6, distance 7 | `ABA` |

Unpacked: `41 42 41 42 41 42 41 42 41 41 42 41`, checksum `0x0311`.

### 18.3 Tables kept from track to track

Three pieces written by genuine DMS 2.03 for a file of 30,000 zeros,
mode 6, decoded in this order from fresh state:

| Flags | Mid | Unpacked size | Packed data |
|--:|--:|--:|:--|
| 7 | 5 | 11,264 | `81 0C`, 17 zero bytes, `08`, 9 zero bytes, `C0 00 10`, 59 zero bytes, `08`, 68 zero bytes, `01 8C 6F 00 01`, 5 zero bytes, `12 26 80` (173 bytes in all, CRC `0x1001`) |
| 5 | 5 | 11,264 | `30` |
| 5 | 5 | 7,472 | `BE F0` |

Each gives `90 FF 00 hh ll` and then zeros. The second track is a single
match from the first track, with the tables of the first; the third has
literals for the changed count.

### 18.4 A complete FMS section

288 bytes, written by genuine DMS 2.03 for the file `hello.txt`, which
holds the word `hello` six times, separated by spaces and ending with a
line feed (36 bytes):

- File header: `44 4D 53 21 46 49 4C 45 00 00 00 00 6B 36 8D 1A 00 00 00
  4F 00 00 00 B7 00 00 00 24 FF D0 FF FF 00 01 00 00 00 01 00 07 00 00
  00 00 00 00 00 C9 00 C8 00 00 00 06 FE 85`
- Name record: `54 52 03 E7 00 00 00 09 00 09 00 09 00 00 00 00 A3 13 1B
  CE` and the 9 bytes `hello.txt`
- Track 1000: `54 52 03 E8 00 00 00 B7 00 24 00 24 03 06 0D 22 2C 68 E0
  D1` and 183 bytes: `8D 80`, 5 zero bytes, `03`, 13 zero bytes, `0C`,
  42 zero bytes, `06 00 0C 00 00 80 01 80`, 105 zero bytes, `03 00 EC 0C
  FA 80`

Track 1000 has flags 3, so there is no run-length stage.

### 18.5 Real archives

Expected results for real archives are kept outside this repository (in
the `unretro-samples` repository, `data/corpus/dms/`, with a manifest).
The set has all seven modes, among them six archives of one and the same
track in modes 0, 1, 2, 5 and 6, whose unpacked data must be identical.

## 19. Decisions

- Trailing data is reported and ignored; nothing is searched for behind
  it (section 2).
- The date is shown as plain Unix time or not at all (section 3.2).
- Disk tracks are numbers 0 to 83 with a known cylinder size (section 6).
- Texts are separate items (section 6).
- Images have at least 80 cylinders; missing ones are zeros and are
  reported; the last duplicate wins (section 7).
- Leftover run-length input is ignored (section 8.1).
- Recovery of an inherited last distance is optional and must be
  reported (section 13.6).
- Without a password, encrypted disk tracks are not decoded
  (section 14).
- Damaged tracks are kept as far as decoded, zero-filled and reported
  (section 16).

## 20. Safety requirements

Every number in an archive is untrusted. A valid CRC proves nothing:
anyone can compute one.

- **Reading.** Never read past the end of the file or of a track's
  packed data. Packed, intermediate and unpacked sizes are 16-bit
  numbers, so buffers of 65,535 bytes always suffice; but check the
  unpacked size of a disk track against the cylinder sizes before
  decoding.
- **Output.** Limit the dictionary stage to the intermediate size plus
  the surplus of one match (at most 255 bytes more, and those go to the
  buffer only), and the run-length stage to the unpacked size. Cut long
  runs before writing them.
- **Expansion.** A track of 21 bytes can unpack to 65,535, and an item
  can cost no bits at all (section 13.5), so the amount of input does
  not limit the work. Work per track is limited by the intermediate
  size. The image is limited by section 6 to 84 × 22,528 = 1,892,352
  bytes per section, however many records there are. Bound the total
  over all sections, all texts and all FMS files by the reader's general
  output limit.
- **Repeated records.** A file can hold many thousands of records for
  the same track, or many empty sections. Limit the number of records
  (DECISION: 65,536) and of texts per section, and keep one image per
  section instead of one buffer per record. Limit the sum of the
  intermediate sizes too (DECISION: 64 times the size of the file, at
  least 16 MiB): with items that cost no bits, tracks for one cylinder
  otherwise take seconds for each megabyte. Runs are taken out before
  the dictionary stage, so real disks are far from the limit.
- **Malformed codes.** Check the counts of the two heavy tables before
  storing lengths, reject incomplete and oversubscribed codes and single
  symbols out of range, and never use a table that failed. A decoding
  loop over code lengths must end after 31 bits.
- **Distances** need no check against the amount of data written: they
  are taken modulo the window, and the buffer always has contents. All
  buffer indices must be reduced modulo the window, also after the
  5, 60 or 66 is added.
- **Adaptive tree.** With the rules of section 12 all places stay below
  627 whatever the input. Weights stay at or below 32,768 and fit in
  16 bits. Keep the state consistent if a track is abandoned in the
  middle.
- **Recovery** (section 13.6) decodes a track up to 8,191 times, and with
  it all tracks since the start value was used. Do it at most once per
  file, and count it against a work limit. Tracks without any output count
  too: reading their code tables and the reset take time.
- **Names** in FMS sections: remove volume names, leading slashes and
  parent references (in AmigaDOS an empty component, as in `//` or a
  leading `/`, means the parent directory), and do not let a name escape
  the output directory. Two files can have the same name.
- **Texts** contain terminal control sequences. Do not print them raw.
- A damaged or hostile archive must end in a report, never in a panic,
  an endless loop or unbounded memory use.

## 21. Observed implementation gaps and open points

### 21.1 Gaps in existing readers

Nothing here is to be imitated.

- **xDMS 1.3.2** joins the disk tracks in file order. For archives with
  missing, repeated or unordered tracks the result is not a usable disk
  image. It treats every track 80 and up as a text, losing cylinders
  above 79. Its FMS test looks only at the disk type field, not at disk
  type 2, so it takes real FMS files for empty disks and reports
  success. It reports success for a file whose first header is followed
  by a second one, with an empty result. It stops at the first damaged
  track unless told otherwise. It reads past its input buffers and
  writes past its output buffer for malformed data, accepts code counts
  above the table size, and can follow uninitialised tree links.
- **xDMS** clears only 16,328 of the 16,384 buffer bytes in a reset. The
  other 56 bytes keep old data. Only the most distant matches at the
  start of a deep track could see the difference; none in the corpus
  does.
- **ancient** (Teemu Suutari) starts mode 5 with a different last
  distance; genuine DMS uses 0. It rejects archives with the PC flag. It
  changes the last byte of a heavy track to make the checksum fit, which
  hides damage.
- **Deark** requires tracks to be complete and in order, and gives up on
  most partial archives. **libxad** starts a new disk whenever the
  numbers do not follow one another.

### 21.2 Open points

- 720 KB PC disks (cylinder size 9,216): not seen.
- Encrypted archives with a banner or a FILE_ID.DIZ: not seen, so how
  those tracks take part in the key stream is REFERENCE-ONLY. The
  crafted `encrypted-texts` in `testdata/dms/` follows section 14, and
  xDMS unpacks its disk tracks.
- FMS name records with a comment: not seen.
- Banners in a heavy mode, and modes 7 to 9: not seen.
- Tracks appended to an archive in a later run of DMS: all six corpus
  archives with unordered or repeated numbers decode with the plain
  rules, but none was found in which it matters that the packer of the
  later run had started with a last distance of 0.
- Two sections that both hold disk tracks: seen in four of 497 further
  real archives, all made with DMS 2.02 and each with one track, a
  cylinder 0, per section. xDMS unpacks only the first section; given
  the second one as a file of its own, it makes the same disk of it as
  the rules above. So none of the four shows whether the last distance or
  the code tables carry over between disk sections.
- DMS 2.04 itself could not be run; its archives are covered by the
  corpus only.

## 22. Clean-room feedback

Found while writing an independent encoder from sections 1 to 21 for the
fixtures of `testdata/dms/`, without looking at any DMS source. The
archives were given to xDMS 1.3.2 and, for repacking without
compression, to DMS 1.11 and DMS 2.03 in an emulator. The sections named
have been corrected. The rows for sections 2, 7, 15 and for name records
were found later, by writing and reviewing a reader and running it over
497 real archives.

| Section | Was | Now |
|:--|:--|:--|
| 13, 3 | The header's compression mode is informational | True for readers, but genuine DMS uses it to interpret the last-distance symbol. Fixtures that mix modes 5 and 6 must respect this to be accepted by DMS |
| 13.4 | All lengths up to 31 must be supported | Genuine DMS and xDMS stop at 28 bits for literal/length codes |
| 8.1 | A long run with count 0 writes nothing, "confirmed" | Only the checksum agrees with that; genuine DMS overwrites the rest of the track. The rule is now a decision |
| 8.1 | Genuine DMS accepts a run past the end "if the checksum is right" | Its checksum includes the surplus, so only surplus zeros pass |
| 8 | Nothing about packed size 0 | Genuine DMS cannot read such a track |
| 9.3 | Extra tracks never touch the state of the disk tracks | In genuine DMS they reset it |
| 2, 9.3 | A new section keeps only the last distance | It keeps the code tables too, like any reset |
| 7, 21.2 | Two sections with disk tracks were not observed | Four real archives have them |
| 15 | The size of a file equals the sum of its pieces | It may count the texts of the section |
| 16 | Nothing about a name record with a wrong data CRC | Its name is doubtful |
| 16 | "Whatever was decoded" left open what happens to intermediate data of a track whose input ends | It goes through the run-length stage; incomplete items and runs give nothing |

Two limits of the tools, not of the format:

- DMS 1.11 and 2.03 fail on a high-density cylinder that has a run of
  zeros longer than about 20,480 bytes followed by other data
  (`amiga-hd` in `testdata/dms/`, cylinder 15). The numbers they print
  fit an output buffer that overwrites its own input. xDMS unpacks it.
- When repacking, DMS 1.11 and 2.03 end the job at a FILE_ID.DIZ record,
  so nothing behind one could be checked with them.

Everything else in sections 3 to 15 that the fixtures exercise was
confirmed as written: see the table in `testdata/dms/README.md`.
