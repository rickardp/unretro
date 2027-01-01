# Amiga Rigid Disk Block (`RDSK`), read-only

Format specification for clean-room implementation. This document
describes everything a reader needs to find the partitions of an Amiga
hard disk image:

- how the Rigid Disk Block is found and validated (sections 2 and 3);
- the five block types, `RDSK`, `BADB`, `PART`, `FSHD` and `LSEG`, and
  the lists that connect them (sections 4 to 8);
- how a partition's byte range is computed and what to do when the image
  is smaller than the geometry (section 9);
- what the DosTypes mean (section 10);
- disks that also carry a PC partition table, other wrappings, and
  hardfiles that have no Rigid Disk Block (section 11);
- what the reader yields, worked byte examples, test vectors, decisions
  and safety requirements (sections 12 to 17).

The AmigaDOS file system inside a partition is specified in
[`amigados.md`](amigados.md).

The document contains no program code and no pseudo-code.

## 1. How to read this document

### 1.1 Provenance

- The layout is described from Commodore's `devices/hardblocks.h` and
  `dos/filehandler.h`, from the text "HardBlocks specification"
  (Commodore, 1988) and from the RDB section of the *ROM Kernel
  Reference Manual: Devices*. Where these are silent, open
  implementations were read for facts only. [`README.md`](README.md)
  lists the exact files.
- Every structural statement that could be checked was then checked with
  a throwaway reader written by the specification's author from the
  rules below (kept outside the repository; not part of the
  specification).
- Images examined (sizes and digests are in the index):
  - **QUANTUM**: an Amiga 2500 disk, 1990.
  - **CONNER**: a dump of only the RDB area of a real disk, made with
    the Amiga tool RDBArc.
  - **TOASTER**: an Amiga 3000 disk with two partitions.
  - **M68KOS**: a 2 GiB AmigaOS 3.x disk with 1024-byte file system
    blocks.
  - **AMIX**: the first 100 MB of a disk with Amiga UNIX 2.1.
  - **AF1**, **AF14**: small bootable RDB hardfiles of the Amiga Forever
    package, written under an emulator.
  - **A590**: a 21 MB disk with six partitions, formatted, and the same
    disk not yet formatted (test data of ADFlib).
  - Crafted images written with `rdbtool` of amitools, some of them
    patched afterwards; they are named where they are used.

### 1.2 Evidence labels

- **CONFIRMED**: observed on all real images above that contain the
  structure, unless a narrower set is named.
- **CRAFTED**: observed only on images made by amitools or patched by
  the author. This shows that the rules agree with an independent
  implementation, not that an Amiga does the same.
- **REFERENCE-ONLY**: stated by, or deduced from, the sources; not
  observed.
- **INFERRED**: deduced, unconfirmed.
- **DECISION**: chosen by this specification (listed in section 15).

A statement without a label in sections 3 to 8 comes from Commodore's
definitions and is CONFIRMED.

### 1.3 Terms and conventions

| Term | Meaning |
|:--|:--|
| data | The byte sequence handed to the reader: a whole image file, or one partition of an outer partition table. |
| **L** | The number of bytes of data. Untrusted, often smaller than the geometry claims. |
| block | A unit of **BB** bytes, where BB is the field `BlockBytes` of the `RDSK` block. |
| long | A 32-bit unsigned integer, unless called signed. |
| null pointer | The value 0xFFFFFFFF. It ends every list. **Zero is not null**: it is the address of block 0. |
| BSTR | A string stored as one length byte followed by that many characters, without terminator. |
| DosType | A long of which the first three bytes are usually ASCII and the last is a small number, written `DOS\1` for `44 4f 53 01`. |

All integers are **big-endian**. Numbers are decimal unless prefixed
`0x`. Byte sequences in code style are hexadecimal, in disk order.
Offsets inside a block count from the start of that block.

## 2. Finding the Rigid Disk Block

1. The `RDSK` block lies in one of the **first 16 blocks** of the disk,
   blocks 0 to 15. The order of search is ascending, and the first valid
   one is used. CONFIRMED for block 0 (all images); CRAFTED for block 9.
2. The search uses 512-byte steps: the byte offsets to try are 0, 512,
   1024, ... 7680, whatever BB is, because BB is not known before the
   block is found (DECISION). A disk whose sectors are larger than 512
   bytes has the block at a multiple of its own sector size, which may
   be beyond byte 7680; only an `RDSK` at block 0 is known to exist on
   such images (CRAFTED, BB = 4096).
3. A candidate is valid when all of these hold:
   - bytes 0 to 3 are `52 44 53 4b` (`RDSK`) or `43 44 53 4b` (`CDSK`,
     section 2.2);
   - `SummedLongs` (offset 4) is at least 64 and at most 128 (the block
     as read at this point is 512 bytes, or fewer at the end of data; the
     summed area must lie inside the data);
   - the checksum of section 3 is right, or right after the correction
     of section 2.1;
   - BB (offset 16) is a power of two from 512 to 32,768. A `BB` of 256
     existed in an early definition and is deprecated by the header
     itself; it is rejected (DECISION).
4. A candidate that fails is skipped and the search goes on.

The position of the `RDSK` block does **not** shift anything: all block
pointers and all partition positions count from the start of the disk,
not from the `RDSK` block. REFERENCE-ONLY for real disks (all have it at
block 0); CRAFTED with the block moved to block 9.

One emulator scans 63 blocks. A block beyond 15 has not been seen in an
image and is not accepted here (DECISION).

### 2.1 Disks touched by Windows 95 or 98

These systems write a disk signature into bytes 0xDC to 0xDF of block 0
of every disk they see, which breaks the checksum of an `RDSK` block
there. If the checksum fails, repeat it with the long at offset 0xDC
taken as zero; if that succeeds the block is valid. In the original
definition the long is reserved and zero; since version 44 of the
operating system it lies in the text field `DriveInitName`, which a
reader does not need. REFERENCE-ONLY (Linux and WinUAE both do this);
CRAFTED.

### 2.2 `CDSK`

The disk of a MacroSystem Casablanca, a video editor of 1997 built on
AmigaOS, has the identifier `43 44 53 4b` (`CDSK`) in place of `RDSK`, so
that an ordinary Amiga does not take it for one of its own disks
(INFERRED). Everything else is as specified here: `SummedLongs` 64, a
right checksum, BB 512, and a list of four `PART` blocks whose identifiers
are the usual ones (CONFIRMED on one disk, CASA, section 14.3). A reader
treats `CDSK` exactly like `RDSK` (DECISION). The words from offset 160 on
hold other data on that disk, not the vendor and product texts.

## 3. The common header and the checksum

Each of the five block types starts with the same five longs (`RDSK` has
BB in place of the next pointer):

| Offset | Field | Meaning |
|--:|:--|:--|
| 0 | `ID` | Four ASCII characters. |
| 4 | `SummedLongs` | Number of longs, from offset 0, that the checksum covers. |
| 8 | `ChkSum` | Chosen so that the sum is zero. |
| 12 | `HostID` | SCSI identifier of the host, usually 7. Not needed. |
| 16 | `Next` | Block number of the next block of the same list, or null. |

**Checksum**: the sum of the first `SummedLongs` longs of the block,
including `ChkSum` itself, is 0 modulo 2^32.

| Type | `SummedLongs` seen | Accepted range |
|:--|:--|:--|
| `RDSK`, `PART` | 64 | 64 to BB ÷ 4 |
| `FSHD` | 64; 128 on M68KOS | 64 to BB ÷ 4 |
| `LSEG` | 128 for all but the last; the last 73, 83, 115, 119 | 5 to BB ÷ 4 |
| `BADB` | none seen | 6 to BB ÷ 4 |

`SummedLongs` is a **length** for `LSEG` and `BADB`: it tells how much
of the block is valid. A value outside the range makes the block
invalid. (Linux takes the value modulo 128 instead; that accepts more
and is not imitated.)

## 4. `RDSK`: the disk

| Offset | Field | Use by a reader |
|--:|:--|:--|
| 0 to 12 | common header | section 3 |
| 16 | `BlockBytes` | **BB**: the unit of every block pointer. |
| 20 | `Flags` | not needed; bits below. |
| 24 | `BadBlockList` | first `BADB`, or null |
| 28 | `PartitionList` | first `PART`, or null |
| 32 | `FileSysHeaderList` | first `FSHD`, or null |
| 36 | `DriveInit` | first `LSEG` of drive-specific start-up code, or null |
| 40 | `Reserved1[6]` | 0xFFFFFFFF each |
| 64 | `Cylinders` | number of cylinders |
| 68 | `Sectors` | sectors per track |
| 72 | `Heads` | tracks per cylinder |
| 76 | `Interleave` | not needed |
| 80 | `Park` | not needed |
| 84 | `Reserved2[3]` | |
| 96 | `WritePreComp` | not needed |
| 100 | `ReducedWrite` | not needed |
| 104 | `StepRate` | not needed |
| 108 | `Reserved3[5]` | |
| 128 | `RDBBlocksLo` | first block of the area reserved for these structures |
| 132 | `RDBBlocksHi` | last block of that area |
| 136 | `LoCylinder` | first cylinder available to partitions |
| 140 | `HiCylinder` | last cylinder available to partitions |
| 144 | `CylBlocks` | blocks per cylinder |
| 148 | `AutoParkSeconds` | not needed |
| 152 | `HighRDSKBlock` | highest block in use by these structures |
| 156 | `Reserved4` | |
| 160 | `DiskVendor[8]` | text |
| 168 | `DiskProduct[16]` | text |
| 184 | `DiskRevision[4]` | text |
| 188 | `ControllerVendor[8]` | text |
| 196 | `ControllerProduct[16]` | text |
| 212 | `ControllerRevision[4]` | text |
| 216 | `DriveInitName[40]` | text, from version 44 on; reserved before |

`Flags`: bit 0, no further disk on this controller; bit 1, no further
logical unit; bit 2, no further target; bit 3, do not use reselection;
bit 4, the disk text fields are valid; bit 5, the controller text fields
are valid; bit 6, synchronous transfer may be used.

- The text fields are padded with blanks or zeros and need not end with
  either. AF1 shows the text `UAE` followed by zeros.
- The disk geometry is **advice**. It is often invented (AMIX: 65,535
  cylinders of 64 sectors), and the image may be longer (QUANTUM: 29,696
  bytes longer) or shorter. A reader uses it for nothing but
  diagnostics. Partitions have their own geometry (section 6).
- `CylBlocks` may be less than `Sectors` × `Heads`, for drives that keep
  spare sectors in each cylinder. It is not part of the partition
  arithmetic.
- `HighRDSKBlock` and `RDBBlocksHi` are not enforced. Blocks inside the
  area that no list reaches are left over from earlier contents and are
  ignored: QUANTUM has a valid `LSEG` in block 28 that no list contains,
  and its `HighRDSKBlock` is 27 (CONFIRMED).

## 5. Lists

- A list is followed from its first pointer through `Next` until the
  null pointer.
- The block at pointer *p* occupies the bytes *p* × BB to
  *p* × BB + BB − 1 of the disk.
- The order of the list is the order of the partitions. It is not always
  the order of the blocks: in AF1 the only `PART` is in block 27 and the
  `FSHD` in block 1.
- A list ends early, keeping what was read so far, when a pointer leads
  outside the data, when the block has another `ID`, when its
  `SummedLongs` or checksum is wrong, or when a block number occurs a
  second time in the same list (DECISION). The next pointer of a block
  that fails is not followed, since it cannot be trusted. Each such end
  is reported as a warning.
- One damaged list does not affect the others.
- The statement in Commodore's text that the bad block list consists of
  `PartitionBlock`s is a copying mistake: it consists of `BADB` blocks.

## 6. `PART`: a partition

| Offset | Field | Meaning |
|--:|:--|:--|
| 0 to 16 | common header with `Next` | section 3 |
| 20 | `Flags` | bit 0: the partition is bootable; bit 1: do not mount it automatically |
| 24 | `Reserved1[2]` | |
| 32 | `DevFlags` | flags for opening the device; not needed |
| 36 | `DriveName[32]` | BSTR, the wanted AmigaDOS device name, at most 31 characters |
| 68 | `Reserved2[15]` | |
| 128 | `Environment[20]` | the DosEnvec, below |
| 208 | `EReserved[12]` | |

### 6.1 The DosEnvec

A table of longs. Entry *i* is at offset 128 + 4 × *i* of the block.

| Entry | Offset | Name | Meaning |
|--:|--:|:--|:--|
| 0 | 128 | `TableSize` | **Index of the last entry present**, not a count |
| 1 | 132 | `SizeBlock` | Longs per sector; 128 means 512 bytes |
| 2 | 136 | `SecOrg` | 0; not used |
| 3 | 140 | `Surfaces` | Heads |
| 4 | 144 | `SectorPerBlock` | Sectors per file system block |
| 5 | 148 | `BlocksPerTrack` | **Sectors** per track, in spite of its name |
| 6 | 152 | `Reserved` | File system blocks before the first usable one; usually 2 |
| 7 | 156 | `PreAlloc` | Blocks kept free at the end; usually 0 |
| 8 | 160 | `Interleave` | not needed |
| 9 | 164 | `LowCyl` | First cylinder |
| 10 | 168 | `HighCyl` | Last cylinder, **inclusive** |
| 11 | 172 | `NumBuffers` | not needed |
| 12 | 176 | `BufMemType` | not needed |
| 13 | 180 | `MaxTransfer` | not needed |
| 14 | 184 | `Mask` | not needed |
| 15 | 188 | `BootPri` | Boot priority, signed |
| 16 | 192 | `DosType` | Section 10 |
| 17 | 196 | `Baud` | not needed |
| 18 | 200 | `Control` | not needed |
| 19 | 204 | `BootBlocks` | not needed |

- `TableSize` is 16 on most disks, 17 on QUANTUM and 19 on AMIX
  (CONFIRMED). Entries with an index greater than `TableSize` are
  absent: their bytes are ignored.
- A partition whose `TableSize` is below 10 has no usable position and
  is skipped (DECISION). With `TableSize` from 10 to 15 the DosType is
  unknown, and the partition is still yielded. A `TableSize` above 19 is
  accepted and the surplus ignored.
- The file system block has `SizeBlock` × 4 × `SectorPerBlock` bytes. It
  is 512 on most disks, 1024 on M68KOS (`SizeBlock` 128,
  `SectorPerBlock` 2). `rdbtool` instead writes `SizeBlock` 1024 and
  `SectorPerBlock` 1 on a disk with BB = 4096.
- `Reserved` is 0 on the UNIX partitions of AMIX.

### 6.2 Names

- The length byte is limited to 31; characters after it are garbage.
  QUANTUM has `03 44 48 30 00 45 5f 4d 45`: the name is `DH0`, not
  `DH0` followed by `E_ME` (CONFIRMED).
- The name is a wish. If another disk already uses it the operating
  system chooses another, so names may repeat, within one disk too, and
  may be empty (REFERENCE-ONLY).
- Names may contain blanks (`OFS DirCache` on A590) and letters of ISO
  8859-1.

### 6.3 Flags

The flag "do not mount" says nothing about contents. The root and swap
partitions of AMIX carry it. Every partition is therefore yielded,
whatever its flags are (DECISION).

## 7. `BADB`: replaced blocks

| Offset | Field |
|--:|:--|
| 0 to 16 | common header with `Next` |
| 20 | reserved |
| 24 | pairs of longs: number of a bad block, number of its replacement |

There are (`SummedLongs` − 6) ÷ 2 pairs, at most 61 in a 512-byte block.
The list was meant for controllers without defect management. All images
seen have an empty list (`BadBlockList` null). A disk image was read
through the drive and shows the logical contents, so the reader does
**not** apply the replacements; it reports a list that is not empty as a
warning (DECISION). REFERENCE-ONLY.

## 8. `FSHD` and `LSEG`: embedded file system handlers

A disk can carry the executable of the file system needed to boot from
it. Each `FSHD` describes one:

| Offset | Field | Meaning |
|--:|:--|:--|
| 0 to 16 | common header with `Next` | section 3 |
| 20 | `Flags` | |
| 24 | `Reserved1[2]` | |
| 32 | `DosType` | the partitions this handler serves |
| 36 | `Version` | high 16 bits version, low 16 bits revision |
| 40 | `PatchFlags` | which of the following fields replace the defaults; 0x180 (segment list and global vector) or 0x190 seen |
| 44 | `Type` | |
| 48 | `Task` | |
| 52 | `Lock` | |
| 56 | `Handler` | |
| 60 | `StackSize` | |
| 64 | `Priority` | |
| 68 | `Startup` | |
| 72 | `SegListBlocks` | first `LSEG` of the handler, or null |
| 76 | `GlobalVec` | 0 or −1 |
| 80 | `Reserved2[23]` | |
| 172 | `FileSysName[84]` | zero-terminated text, from version 44 on; empty on older disks |

The `PatchFlags` bits number the longs from offset 44 on; a reader does
not need them.

`LSEG`: after the common header, from offset 20, come
(`SummedLongs` − 5) × 4 bytes of data. The data of all blocks of the
list, joined in list order, form one file: an Amiga executable starting
`00 00 03 f3`. The handler has no other length information, so its size
is always a multiple of 4. CONFIRMED on six disks: 24,420 bytes in 50
blocks on CONNER, 12,248 bytes in 25 blocks on QUANTUM.

`DriveInit` leads to a list of the same kind. None was seen.

## 9. The byte range of a partition

With the entries of the partition's own DosEnvec:

- bytes per sector = `SizeBlock` × 4
- bytes per cylinder = `Surfaces` × `BlocksPerTrack` × bytes per sector
- **start** = `LowCyl` × bytes per cylinder
- **size** = (`HighCyl` − `LowCyl` + 1) × bytes per cylinder

The start counts from the start of the disk. `SectorPerBlock`,
`Reserved`, `PreAlloc` and the geometry of the `RDSK` block play no
part. CONFIRMED: every partition start computed this way on QUANTUM,
TOASTER, M68KOS, AF1, AF14 and A590 begins with a boot block or, where
unformatted, with zeros; and the machine code of Commodore's FastFileSystem 39.27
and 45.16 computes the start in the same way.

Rules for untrusted values:

- If `SizeBlock`, `Surfaces` or `BlocksPerTrack` is 0, if `HighCyl` is
  less than `LowCyl`, or if the start or the size does not fit in 64
  bits, the partition is skipped with a warning. The product can need
  130 bits, so 128-bit arithmetic without an overflow check is **not**
  enough.
- `SizeBlock` × 4 is expected to be a power of two from 512 to 32,768.
  Anything else is skipped (DECISION).
- If the start is at or beyond L, the partition is not yielded, and a
  warning names it (DECISION). This is normal for a dump of only the RDB
  area: CONNER is 28,160 bytes long and describes 1,082,253,312.
- If the start is inside the data but the end is beyond L, the partition
  is yielded cut at L, with a warning.
- Partitions may overlap or lie outside `LoCylinder` to `HiCylinder`.
  Each is yielded as described. Two partitions with the same range are
  both yielded, the second one as a plain entry (section 17).

## 10. DosTypes

The DosType of a partition is the file system it was meant for. It is a
**hint for people**: the contents may be another file system or nothing
at all. AF1 has partition type `DOS\3` and a volume of type `DOS\1`
(CONFIRMED), so the contents are always detected afresh (DECISION).

| DosType | Bytes | Meaning | Evidence |
|:--|:--|:--|:--|
| `DOS\0` | `44 4f 53 00` | Original File System (OFS) | CONFIRMED |
| `DOS\1` | `44 4f 53 01` | Fast File System (FFS) | CONFIRMED |
| `DOS\2`, `DOS\3` | | OFS, FFS with international names | CONFIRMED |
| `DOS\4`, `DOS\5` | | OFS, FFS with directory cache | CONFIRMED |
| `DOS\6`, `DOS\7` | | OFS, FFS with long names | CRAFTED |
| `muF\0` to `muF\5`, `muFS` | `6d 75 46 ..` | Multi-user FFS with the same variants | REFERENCE-ONLY |
| `PFS\0` to `PFS\3` | `50 46 53 ..` | Professional File System | CRAFTED (`PFS\3`) |
| `PDS\2`, `PDS\3` | `50 44 53 ..` | the same, with direct SCSI access | REFERENCE-ONLY |
| `muPF` | `6d 75 50 46` | multi-user PFS | REFERENCE-ONLY |
| `SFS\0`, `SFS\2` | `53 46 53 ..` | Smart File System | REFERENCE-ONLY |
| `AFS\0`, `AFS\1` | `41 46 53 ..` | Ami-FileSafe | REFERENCE-ONLY |
| `UNI\0`, `UNI\1`, `UNI\2` | `55 4e 49 ..` | Amiga UNIX, below | CONFIRMED for 0 and 1 |
| `resv`, `RESV` | `72 65 73 76` | reserved; the swap area of Amiga UNIX | CONFIRMED (`resv`) |
| `SWAP`, `SWP\0`, `LNX\0`, `EXT2` | | Linux swap, Linux file systems | REFERENCE-ONLY |
| `MNX\0` | | Minix | REFERENCE-ONLY |
| `NBR\7`, `NBS\1`, `NBU\7` | `4e 42 ..` | NetBSD root, swap, other | REFERENCE-ONLY |
| `BFFS` | | Berkeley file system for AmigaOS | REFERENCE-ONLY |
| `MAC\0` | | Macintosh HFS | REFERENCE-ONLY |
| `MSD\0`, `MSH\0` | | MS-DOS disk, MS-DOS hardfile | REFERENCE-ONLY |
| `CD00`, `CD01`, `CDDA`, `CDFS`, `66 2d ab ac` | | CD-ROM file systems | REFERENCE-ONLY |
| `KICK`, `BOOU`, `BAD\0`, `NDOS` | | Kickstart disk, boot disk, unreadable, not AmigaDOS | REFERENCE-ONLY |

- The type stored in the volume may differ from the partition's for a
  good reason: PFS volumes start `PFS\1` in a partition of type `PFS\3`
  (CRAFTED).
- The Amiga Guru Book (as quoted in the documentation of
  `amiga-fdisk`) calls `UNI\0` the System V file system, `UNI\1` a boot
  dummy and `UNI\2` the Berkeley file system. AMIX contradicts this: the
  partition `UNIX_Root` has type `UNI\1` and holds a Berkeley file
  system (`00 01 19 54` at partition byte 8192 + 1372), `UNIX_Boot` has
  type `UNI\0`, `UNIX_Swap` has type `resv`.
- Text form: characters 0x21 to 0x7E as they are; a byte below 0x20 as a
  backslash and its decimal value; any other as a backslash, `x` and two
  hexadecimal digits.

## 11. Surroundings

### 11.1 PC partition tables

- **Side by side**: a PC partition table (MBR) occupies block 0 and the
  `RDSK` block one of blocks 1 to 15. Offsets still count from the start
  of the disk. If a valid `RDSK` is found that lists anything inside the
  data, the data is treated as an Amiga disk and the PC table is not read
  (DECISION): the signature and
  checksum of an `RDSK` are far stronger evidence than the two bytes
  `55 aa`. CRAFTED with an empty table.
- **Nested**: a PC partition of type **0x76** (used by Emu68/PiStorm,
  Amithlon and WinUAE) or **0x30** (AROS) contains a complete Amiga disk
  with its `RDSK`. All offsets then count from the start of that PC
  partition. Nothing special is needed: the PC partition reader yields
  the partition, and the Amiga reader finds the `RDSK` in it. A reader
  that yields PC partitions must therefore not drop these two types.
  CONFIRMED for 0x76 and the arithmetic on the image of a freely
  distributed PiStorm system (EMU68, section 14.3; its inner table was
  written by `rdbtool`); REFERENCE-ONLY for 0x30.

### 11.2 Data before or after the disk

- No image with foreign data before the disk was found, and the search
  of section 2 does not look for one (DECISION). Bytes before the disk
  would shift every partition, and the `RDSK` block does not say how
  far.
- Bytes after the last cylinder are common and are ignored (29,696 bytes
  on QUANTUM; the 512-byte footer of a fixed VHD image).
- A `.hdz` file is a gzip-compressed hardfile; `.hdf` is a hardfile with
  or without a Rigid Disk Block.

### 11.3 Byte-swapped and scrambled dumps

- A dump taken through an IDE interface of the wrong byte order has the
  two bytes of every 16-bit word exchanged and starts `44 52 4b 53`
  (`DRKS`). WinUAE accepts it. No real specimen was found, so it is not
  supported (DECISION). It can be added safely: the four bytes at one of
  the 16 positions, followed by a valid checksum after exchanging the
  bytes, identify it, and then the whole disk is exchanged.
- The ADIDE controller scrambles the bits of every word. Such a dump
  starts `39 10 d3 12`, its `RDSK` reads `53 10 9b 13`, and the disk's
  data starts 512 bytes later. REFERENCE-ONLY, not supported.
- Two older partition tables exist: that of the A2090 controller, with
  `ba be 00 00` at byte 0, and that of the FireBall controller, with
  `DOS\0` at byte 0 and the same word later in the block.
  REFERENCE-ONLY, not supported.

### 11.4 Hardfiles without a Rigid Disk Block

A hardfile of one volume has no `RDSK`: byte 0 is the first byte of the
volume's boot block, `44 4f 53 ..` for AmigaDOS. This is the more common
form of small `.hdf` files (eight of the images in the index). The
geometry is not stored anywhere; emulators take it from their own
settings, most often 32 sectors and 1 surface. It is not this reader's
matter: with no `RDSK` in the first 16 blocks the data is not claimed,
and the file system reader finds the volume by itself
([`amigados.md`](amigados.md), section 4). Data that starts with a
DosType **and** has an `RDSK` in blocks 1 to 15 is judged by section
11.5; a file that is a dump of a partition table can be stored there.

### 11.5 Disks used for something else

A disk that was formatted for another system keeps its `RDSK` block, and
even its `PART` blocks, where the new format does not write (the boot
areas of UFS, ISO 9660 and UDF, for example). DECISION, by what the lists
say:

| Evidence | Result |
|:--|:--|
| a partition that does not contain the `RDSK` block holds an AmigaDOS volume (`amigados.md` 4.2) or starts `PFS` or `SFS\0` | an Amiga disk |
| otherwise, a partition starts inside the data, or a handler has a valid first `LSEG` block | an Amiga disk, unless the whole data is another volume or partition table: AmigaDOS, UFS, BFS, ISO 9660, UDF, FAT, HFS, GPT, Apple or NeXT |
| neither | any other format first; an Amiga disk without entries if there is none |

Limits: an old partition whose volume survived hides the new contents,
and an unformatted Amiga disk with remains of another system opens as
that. All CRAFTED; no such disk was found.

## 12. What the reader yields

DECISIONS, except where a section is named:

1. One entry per partition, in list order, with exactly the bytes of
   section 9. The contents go through content detection again.
2. The entry's name is the drive name if it can be used as a path
   component as it stands and no other partition of the disk has the
   same name without regard to case; otherwise the general form for
   partitions without a name, `p` and the number of the partition in the
   list and `.img`, as the readers of other partition tables do. The
   number counts every `PART` block of the list from 0, those that are
   not yielded included. A name cannot be used when it is empty, `.` or
   `..`, or contains `/`, `\`, `:` or a character below 0x20 or from 0x7F
   to 0x9F. A drive name that equals the general form given to another
   partition (`p1.img`) gets its own general form.
3. After the partitions, one entry per `FSHD` with a non-empty `LSEG`
   list, with the joined data of section 8, named `FileSystem-` and the
   DosType without its backslash (`FileSystem-DOS1`); a further handler
   for the same type gets a hyphen and its number in the `FSHD` list,
   counted from 0, appended (`FileSystem-DOS3-2`). The version
   belongs in the entry's metadata. A handler whose `LSEG` list ends
   early is not yielded and is reported.
4. `DriveInit` code, `BADB` lists and the boot area are not yielded.
5. Useful metadata per partition: DosType as text, bootable flag, mount
   flag, boot priority, file system block size, `Reserved`.
6. A valid `RDSK` with an empty partition list gives an empty container,
   not an error.

If the file system reader can be told anything, the file system block
size and `Reserved` are the two values worth passing on. They are not
required: `amigados.md` finds both from the volume alone.

## 13. Worked examples

### 13.1 QUANTUM: `RDSK`

Block 0, first 192 bytes:

```
     0  52 44 53 4b 00 00 00 40 fb 0c c3 8f 00 00 00 07
    16  00 00 02 00 00 00 00 17 ff ff ff ff 00 00 00 01
    32  00 00 00 02 ff ff ff ff ff ff ff ff ff ff ff ff
    48  ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff
    64  00 00 04 93 00 00 00 46 00 00 00 01 00 00 00 01
    80  00 00 04 93 00 00 00 00 00 00 00 00 00 00 00 00
    96  00 00 04 93 00 00 04 93 00 00 00 03 00 00 00 00
   112  00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00
   128  00 00 00 00 00 00 00 8b 00 00 00 02 00 00 04 92
   144  00 00 00 46 00 00 00 00 00 00 00 1b 00 00 00 00
   160  51 55 41 4e 54 55 4d 20 50 34 30 53 20 39 34 30
   176  2d 34 30 2d 39 34 78 78 36 2e 33 20 00 00 00 00
```

Bytes 192 to 255 are zero. `SummedLongs` 64; the 64 longs add up to 0
modulo 2^32. BB 512; flags 0x17; no bad block list; `PartitionList` 1;
`FileSysHeaderList` 2; no `DriveInit`. 1171 cylinders of 70 sectors and
1 head; reserved area blocks 0 to 139; partitions from cylinder 2 to
1170; highest block 27. Vendor `QUANTUM `, product `P40S 940-40-94xx`,
revision `6.3 `.

### 13.2 QUANTUM: `PART`

Block 1 (byte 512), first 208 bytes; bytes 68 to 127 and 208 to 255 are
zero:

```
     0  50 41 52 54 00 00 00 40 20 e5 ad 3b 00 00 00 07
    16  ff ff ff ff 00 00 00 01 00 00 00 00 00 00 00 00
    32  00 00 00 00 03 44 48 30 00 45 5f 4d 45 00 00 00
   ...
   128  00 00 00 11 00 00 00 80 00 00 00 00 00 00 00 01
   144  00 00 00 01 00 00 00 46 00 00 00 02 00 00 00 00
   160  00 00 00 00 00 00 00 02 00 00 04 92 00 00 00 40
   176  00 00 00 00 00 ff ff ff 00 ff ff fe 00 00 00 00
   192  44 4f 53 01 00 00 00 00 00 00 00 00 00 00 00 00
```

Last of its list, bootable, name `DH0`. `TableSize` 17, `SizeBlock` 128,
`Surfaces` 1, `SectorPerBlock` 1, `BlocksPerTrack` 70, `Reserved` 2,
`LowCyl` 2, `HighCyl` 1170, DosType `DOS\1`. Bytes per cylinder
1 × 70 × 512 = 35,840; start 2 × 35,840 = **71,680**; size
(1170 − 2 + 1) × 35,840 = **41,896,960**. The bytes at 71,680 are
`44 4f 53 01`.

### 13.3 QUANTUM: `FSHD` and `LSEG`

Block 2 has `ID` `46 53 48 44`, `SummedLongs` 64, `ChkSum`
`75 5d 62 f3`, `Next` null, DosType (32) `44 4f 53 01`, version (36) 0,
`PatchFlags` (40) 0x180, `SegListBlocks` (72) 3, `GlobalVec` (76)
0xFFFFFFFF, and is otherwise zero up to its 64th long.

Block 3:

```
     0  4c 53 45 47 00 00 00 80 00 93 65 c7 00 00 00 07
    16  00 00 00 04 00 00 03 f3 00 00 00 00 00 00 00 01
```

`SummedLongs` 128, so 123 longs = 492 bytes of data, starting with the
executable's `00 00 03 f3`; next block 4. Blocks 3 to 26 are full; block
27 has `SummedLongs` 115 and gives 440 bytes. Together 24 × 492 + 440 =
12,248 bytes, SHA-256
`68924da60b37bf7a0563ec38766cb5baa90d6bcff4406b603e2a540c095f8bbb`. AF1
carries the identical handler.

### 13.4 M68KOS: two sectors per block

Second partition: `SizeBlock` 128, `Surfaces` 4, `SectorPerBlock` 2,
`BlocksPerTrack` 256, `LowCyl` 2558, `HighCyl` 4095. Bytes per cylinder
4 × 256 × 512 = 524,288; start 2558 × 524,288 = 1,341,128,704; size
1538 × 524,288 = 806,354,944. `SectorPerBlock` does not enter.

## 14. Test vectors

### 14.1 Partition tables

Files marked † are kept in the `unretro-samples` repository under
`data/corpus/rdb/` (index, section 4); `min` files have their file
contents zeroed.

| Image | Name | DosType | Start | Size | Note |
|:--|:--|:--|--:|--:|:--|
| QUANTUM † (min) | `DH0` | `DOS\1` | 71,680 | 41,896,960 | |
| CONNER † | `DH0` | `DOS\1` | 1,032,192 | 52,641,792 | all three beyond the 28,160 bytes of data; handler 24,420 bytes, SHA-256 `95618fafa5a27e11d63526ed23fb501775895b58dbf65c5ded04a49538294c22`, version 39.27 |
| | `DH1` | `DOS\1` | 53,673,984 | 524,353,536 | |
| | `DH2` | `DOS\1` | 578,027,520 | 504,225,792 | |
| TOASTER † (min, first partition only) | `WB_2.x` | `DOS\1` | 278,528 | 6,406,144 | the cut file ends exactly where `Work` starts |
| | `Work` | `DOS\1` | 6,684,672 | 517,505,024 | |
| M68KOS | `M68k-OS` | `DOS\3` | 1,048,576 | 1,340,080,128 | handler `L:FastFileSystem` 45.16, 26,532 bytes, `4c0bc4d4ac251d1ad00880c423aa429fc9c27c736502f35337d32f11c328bdd6` |
| | `Work` | `DOS\3` | 1,341,128,704 | 806,354,944 | |
| AF1 | `DH0` | `DOS\3` | 262,144 | 2,883,584 | volume is `DOS\1` |
| AMIX | `UNIX_Root` | `UNI\1` | 65,536 | 1,039,138,816 | flags 2 |
| | `UNIX_Swap` | `resv` | 1,039,204,352 | 31,457,280 | flags 2 |
| | `UNIX_Boot` | `UNI\0` | 1,070,661,632 | 2,097,152 | flags 1, boot priority 2 |
| A590 † (both) | `OFS` | `DOS\0` | 55,296 | 3,151,872 | |
| | `OFS INTL` | `DOS\2` | 3,207,168 | 3,151,872 | |
| | `OFS DirCache` | `DOS\4` | 6,359,040 | 3,151,872 | |
| | `FFS` | `DOS\1` | 9,510,912 | 3,151,872 | |
| | `FFS INTL` | `DOS\3` | 12,662,784 | 3,151,872 | |
| | `FFS DirCache` | `DOS\5` | 15,814,656 | 5,806,080 | |
| `types.hdf` † (crafted) | `T0` to `T7` | `DOS\0` to `DOS\7` | 32,768 + 819,200 × *i* | 819,200 | `PART` blocks 1 to 8 |
| `rdb4k.hdf` † (crafted) | `K4` | `DOS\3` | 65,536 | 3,276,800 | BB 4096, `PART` at byte 4096 |

### 14.2 Vectors derived from `types.hdf`

Each starts from the unchanged file. "Fix" means: set `ChkSum` so that
the block sums to zero again.

| Change | Expected |
|:--|:--|
| Copy block 0 to block 9; fill block 0 with zeros and set its last two bytes to `55 aa` | same 8 partitions at the same offsets |
| Copy block 0 to block 16; clear block 0 | not an Amiga disk |
| Set bytes 0xDC to 0xDF of block 0 to `12 34 56 78`, do not fix | same 8 partitions |
| Set byte 0xE0 of block 0 to 1, do not fix | not an Amiga disk |
| Put 1,048,576 zero bytes in front and read from there on | same 8 partitions, relative to byte 1,048,576; the file read from byte 0 is not an Amiga disk |
| Block 8 (`T7`): `Next` = 1, fix | 8 partitions once each, warning |
| Block 3 (`T2`): `Next` = 60 (a block of zeros), fix | `T0` to `T2`, warning |
| Block 4 (`T3`): invert bit 0 of byte 100, do not fix | `T0` to `T2`, warning |
| Block 3 (`T2`): `HighCyl` = 5 (below `LowCyl` 102), fix | all but `T2`, warning |
| Block 1 (`T0`): `Surfaces` = 0, fix | all but `T0`, warning |
| Block 1 (`T0`): `SizeBlock`, `Surfaces`, `BlocksPerTrack` and `HighCyl` = 0xFFFFFFFF, `LowCyl` = 1, fix | all but `T0`, warning, no overflow |
| Block 2 (`T1`): name changed to `t0`, fix | two names collide: `p0`/`p1` style names for both, `T2` to `T7` unchanged (numbering as in the repository's other readers) |
| Keep the first 3,000,000 bytes | `T0` to `T2` whole, `T3` cut to 509,632 bytes, `T4` to `T7` missing, warnings |
| Exchange the two bytes of every 16-bit word | not an Amiga disk |
| Set bytes 0 to 3 of block 0 to `CDSK`, fix | same 8 partitions |

All rows but the name collision and the wording of warnings were run
against a throwaway reader; `names.hdf` of `testdata/rdb/` covers the name
collision.

### 14.3 Further real disks

Cut-down copies with these names are kept in the `unretro-samples`
repository under `data/amiga/`.

| Image | Name | DosType | Start | Size | Note |
|:--|:--|:--|--:|--:|:--|
| PASSAP `passap-lp105s.min.hdf` | `WORK` | `DOS\1` | 184,320 | 52,531,200 | written with a GVP controller; first `PART` in block 2, block 1 empty; the geometry of the `RDSK` block describes 225,423,360 bytes, the image has 105,250,816; handler version 36.3, the same 12,248 bytes as QUANTUM |
| | `KNIT` | `DOS\1` | 52,715,520 | 52,531,200 | both partitions bootable, priorities 1 and −10 |
| CASA `casablanca-cdsk.min.hdf` | `BOOT` | `DOS\3` | 373,760 | 21,117,440 | identifier `CDSK`; the only partition with an AmigaDOS volume |
| | `BACKUP` | `DOS\3` | 21,491,200 | 21,117,440 | starts `34 3b 35 3b` |
| | `STB_VIDEO` | `DOS\3` | 42,608,640 | 30,461,440 | starts `CAVP` |
| | `STB_AUDIO` | `DOS\3` | 73,070,080 | 3,363,840 | starts `CAAP` |
| EMU68 `emu68-amigavision-mbr.min.img` | `DH0` | `PDS\3` | 516,096 | 184,762,368 | all numbers relative to the PC partition, which starts at byte 35,651,584; the volume starts `PFS\1`; cut to 65,536 bytes |
| | `DH1` | `PDS\3` | 185,278,464 | 15,643,901,952 | outside the cut image; handler `PDS\3` 19.2, 59,120 bytes |

The small crafted images of `testdata/rdb/` in this repository cover the
vectors of section 14.2 and more; their `manifest.tsv` is the expected
result.

## 15. Decisions

| # | Decision | Section |
|--:|:--|:--|
| 1 | Search at 512-byte steps up to byte 7680; first valid block wins; blocks beyond 15 not accepted | 2 |
| 1a | The identifier `CDSK` is treated like `RDSK` | 2.2 |
| 2 | BB of 256 rejected | 2 |
| 3 | A list ends, keeping its earlier members, at the first bad block | 5 |
| 4 | Partitions with "do not mount" are yielded | 6.3 |
| 5 | Bad block lists are reported, not applied | 7 |
| 6 | Partitions beyond the data are reported, not yielded; partly present ones are cut | 9 |
| 7 | The DosType never decides how contents are read | 10 |
| 8 | An `RDSK` beside a PC partition table wins | 11.1 |
| 8a | An `RDSK` without an Amiga volume in its partitions loses against another volume | 11.5 |
| 9 | No search for a disk behind leading data; no byte-swapped or scrambled dumps | 11.2, 11.3 |
| 10 | Embedded handlers are yielded after the partitions | 12 |

## 16. Observed implementation gaps

Not to be imitated.

- **ADFlib** computes a partition's start from the `CylBlocks` field of
  the `RDSK` block instead of the partition's own geometry. The two can
  differ.
- **Linux** takes `SummedLongs` modulo 128 and so checks fewer longs
  than the block says when the value is out of range.
- **amitools** warns about but accepts BB other than 512; there is no
  sign that an Amiga could use such a disk.
- **Commodore's text** describes the bad block list as a list of
  partition blocks (section 5).
- The published list of `UNI` types is contradicted by a real disk
  (section 10).

## 17. Safety requirements

1. Every read is checked against L before it happens. The search reads
   at most 16 × 512 bytes.
2. Block pointers are multiplied by BB in at least 64 bits
   (2^32 × 2^15 = 2^47).
3. Partition arithmetic uses checked multiplication; overflow skips the
   partition (section 9).
4. Every list has a visited set or an equivalent bound. In addition a
   list is limited to 1024 partitions, 256 handlers, and 65,536 `LSEG`
   blocks in all handlers of a disk together. The last limit bounds the
   memory for handlers to about 32 MiB at BB = 512; the total is also
   limited to L bytes, whatever BB is, since each block may be used by
   one list only. An `LSEG` block that already belongs to another
   handler ends the list, so that many handlers cannot share one long
   list and multiply its size.
5. Partitions may overlap, so their total size can exceed L. If the
   implementation copies partitions, the copies count against the
   repository's general limits.
6. Strings are read by their length byte, limited to 31, or up to the
   end of the field. Bytes outside printable ASCII and path separators
   must not reach a path unescaped.
7. A partition may itself contain an `RDSK` block, and may start at
   cylinder 0 so that it contains the disk it lies in. Nesting is bounded
   by the caller's depth limit, which must be counted down like for every
   other container. A partition whose range contains the `RDSK` block that
   was used is yielded as a plain entry and not opened again (DECISION).
   Otherwise *k* partitions from byte 0, each a little longer than the one
   before, would open each other along 2^*k* paths. For the same reason a
   partition that overlaps an earlier one of the list is only opened if it
   holds a volume, and not if it holds another disk, a partition table or
   an archive (DECISION): *k* partitions around one nested disk, which
   does the same, give *k*^*depth* paths. A volume can hold the image of
   another disk, so a partition with the same range as an earlier one is
   not opened at all (DECISION). Overlapping partitions with different
   ranges can still share such a volume; the caller's nesting budget, which
   limits the bytes and entries of all nested containers together, bounds
   that.
8. Handlers and `DriveInit` contents are data. They are never run.

## 18. Open points

1. No real disk with the `RDSK` block outside block 0, with a `BADB` or
   `DriveInit` list, with BB other than 512, with repeated or empty
   names, or beside a PC partition table was available.
2. No byte-swapped dump was found.
3. Whether an Amiga with 4096-byte sectors would look for the `RDSK`
   block in the first 16 sectors of that size is unknown.
4. The partition types `SFS`, `AFS`, `muF`, `NBR`, `LNX` and most others
   of section 10 are taken from lists and were not seen on a disk.
