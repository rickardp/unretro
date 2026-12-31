# Amiga hard disk specifications: index

This directory specifies, as far as a **read-only** reader needs them,
the Rigid Disk Block (the partition table of Amiga hard disks) and the
AmigaDOS file systems OFS and FFS on volumes larger than a floppy. The
reader in this repository is implemented from these documents rather
than from existing code.

## 1. Purpose and provenance

- These documents are **prose specifications**. They were derived from
  published descriptions of the formats, from the on-disk definitions
  and the behaviour of existing open implementations (listed in
  section 3), from the machine code of two versions of Commodore's file
  system (for the position of the root block only), from images made
  with an existing tool (amitools), and from measurements on images of
  real Amiga hard disks.
- The work is a **clean-room process**. The writers of these documents
  could read the sources listed below; the implementation is written
  **from these documents only**, by implementers who do not read the
  source of any Amiga partition or file system implementation. The
  documents therefore contain no program code and no pseudo-code, only
  prose, tables of constants and offsets, worked examples and test
  vectors. Reference sources, tool builds and downloaded images are kept
  outside this repository.
- Where a source is wrong, incomplete or unsafe, the document says so in
  its section "Observed implementation gaps" and specifies the correct
  behaviour instead. Nothing in that section is to be imitated.
- Statements carry evidence labels, defined in section 1.2 of each
  document. A statement labelled **DECISION** is a choice made by the
  specification, not a fact about the format.
- Real images are kept outside the repository and are never committed.

## 2. Documents

| Document | Contents |
|---|---|
| [`rdb.md`](rdb.md) | The Rigid Disk Block: finding and validating `RDSK`, checksums, the lists of `PART`, `FSHD`, `LSEG` and `BADB` blocks, the DosEnvec, the byte range of a partition, names and flags, DosTypes, embedded file system handlers, images smaller than their geometry, PC partition tables beside or around an Amiga disk, byte-swapped dumps, hardfiles without a Rigid Disk Block, worked examples, test vectors, safety requirements. |
| [`amigados.md`](amigados.md) | OFS and FFS volumes of any size with blocks of 512 to 32,768 bytes: what differs from floppies, finding block size and root block from the volume's bytes alone, root, directory, file, extension and data blocks, long names (`DOS\6`, `DOS\7`), directory caches, hard and soft links, dates, protection bits, worked examples, test vectors, safety requirements. |

## 3. Sources consulted

| Source | Licence / status | Used for |
|---|---|---|
| Commodore, `devices/hardblocks.h` and `dos/filehandler.h` from the Native Developer Kit 3.5 (Amiga Developer CD v2.1, read on `discmaster.textfiles.com`) | Copyright Commodore-Amiga / Amiga, Inc.; published for developers | Every field of the five block types and of the DosEnvec. |
| Commodore, "HardBlocks specification" (1988), text file from a developer CD on `discmaster.textfiles.com` | Copyright Commodore-Amiga; published for developers | Meaning of the fields; search in the first 16 blocks; reserved values. |
| Commodore, *Amiga ROM Kernel Reference Manual: Devices*, chapter "SCSI Device", section on the Rigid Disk Block (online copy) | Published book | The same, with the flags and the use of embedded handlers. |
| S. Beats, "Low Level Differences Between FFS and the ROM Filing System", *Amiga Mail* volume 1 (Amiga Developer CD 1.2, `reference/amiga_mail_vol1/dos/ffsandrom`, on `discmaster.textfiles.com`) | Copyright Amiga, Inc.; published for developers | Root, directory, file and data blocks; the rule for the root block; the hash; bitmap. |
| L. Clévy, "The .ADF (Amiga Disk File) format FAQ" (`adf_info.html`) | Freely published | OFS and FFS as a whole, links, international hash, protection bits. |
| O. Barthel, "DCFS and LNFS Low Level Data Structures", `https://wiki.amigaos.net/` | Copyright 2015 O. Barthel, freely published | Directory cache and long-name layouts. |
| R. Babel, *The Amiga Guru Book*, as quoted in the documentation of `amiga-fdisk` 0.04 (Debian) | Published book; the quoting package is GPL | DosTypes; the relation of the type in the volume to that of the partition. The book itself was not available. |
| amitools, `https://github.com/cnvogelg/amitools`, commit `aa3e58d214a1fdecb96c6f4fa10c600412f178b3` | GPL-2.0 | Second description of every structure; image building; comparison. |
| ADFlib, `https://github.com/adflib/ADFlib`, commit `73880de78bf472a1cc7d60f07fc217e02d571268` | LGPL-2.1 / GPL-2.0 | Cross-check; test images. |
| AROS, `devices/hardblocks.h`, `dos/filehandler.h`, `partition.library` (`partitionrdb.c`), `afs-handler` (`volumes.c`) | AROS Public License | Validation of blocks; root block; nested disks in PC partitions of type 0x30. |
| Linux, `block/partitions/amiga.c`, `affs_hardblocks.h`, `fs/affs/`, `Documentation/filesystems/affs.rst` | GPL-2.0 | The repair for disks touched by Windows; block sizes; muFS types. |
| WinUAE, `hardfile.cpp`, `filesys.cpp`, `ide.cpp`, `a2091.cpp` | GPL-2.0 | Byte-swapped, scrambled and pre-RDB disks; hardfiles without a table; name collisions. |
| NetBSD/amiga `disksubr.c`, and a 1999 thread of the `port-amiga` mailing list | BSD; public archive | DosTypes of NetBSD and Linux. |
| disktype 9 (`amiga.c`) | MIT-style | List of DosTypes. |
| Emu68/PiStorm tutorials at `https://pistorm.github.io/` | Freely published | PC partition type 0x76. |
| Commodore FastFileSystem 39.27 and 45.16, extracted from the `LSEG` lists of the images CONNER and M68KOS and disassembled | Proprietary; not redistributed | Only the calculation of block size, block count, first and root block. |

The *AmigaDOS Manual* was not consulted directly; its account of the
original file system is covered by the article and by Clévy's text. All
source code was read for facts only.

## 4. Tools and data used for the experiments

| Tool | Use |
|---|---|
| `rdbtool` and `xdftool` of amitools (commit above) | Building the crafted images; reading all volumes for comparison. |
| `adfinfo` of ADFlib (commit above) | Confirming the block range of QUANTUM's partition. |
| capstone | Disassembling the two file system handlers. |
| A throwaway reader and a throwaway root finder, written by the specification's author from the rules of the two documents (outside the repository) | Checking every rule. On all undamaged volumes every header, extension and OFS data block had the right checksum, own number and parent, and every name its right slot; the contents agree with amitools. |

Real images. The name in the first column is the one used in the
documents.

| Image | From | Bytes | SHA-256 |
|---|---|--:|---|
| QUANTUM | archive.org `hdisk` (`hdisk.img`) | 41,998,336 | `e0fbb5b4329066907fad15ac8b475a171ff57aab8a60a1ae8f6862cb930fae11` |
| CONNER | discmaster, Amiga Format CD 26, `rdbarc/rdbs/tomash.rdb` | 28,160 | `c630ae54da3e904c8e1728eb7068dd5b4d02ec48b7e753e0215b8a0512b5c05b` |
| TOASTER | archive.org `amiga-3000-toaster-hdd` (`HD6.7z`) | 524,288,000 | `3619384f945c84044be171d4051a1852d3be6fddd91f7e4a5c19fa0869f40d56` |
| M68KOS | archive.org `m68k-os_10.hdf` | 2,147,483,648 | `e0f092c8323102192c5a7bff995d49663cd50c1e3e00dbf66db3f90b91d1cb5c` |
| AMIX | archive.org `amix-21-a-3000-ux-preconfig`, first 104,857,600 of 15,931,539,456 bytes | 104,857,600 | `971febf1ead4e974606b9cfd990617897b17842ff4c8ca4daeca2ba77480daad` |
| AF1 | discmaster, Amiga Forever 2013 | 3,145,728 | `73d75984418fab75e6db91ae4c9bf581de34f2bbac3baf58bc3d7839813eaa87` |
| AF14 | the same | 3,145,728 | `b2f1ecaab4cf0f158793e8599190cedea9625cb58c4305c4d9cecf5b33daf314` |
| A590, formatted | ADFlib test data, `a590_WD93028XA_6parts.hdd` | 21,620,736 | `42d7fb5d2cb5677e3c5426fe4eb58e38c75e92934af6f9902639b1c03695a801` |
| A590, not formatted | the same, `..._not_formatted.hdd` | 21,620,736 | `c19d912287acf566dbe27c251a1db083b4e7778376e113a29e867b3c2400ae5e` |
| OS39 | archive.org `amiga-os-39-a-4000-200mb-english-winuae-amiberry-ok` | 209,715,200 | `06624f98e7be6b6c4c7750c80b9ac462f5895fe5d3be3668370cd814637d2178` |
| OS113 | archive.org `os113` | 41,943,040 | `75f699e4d4f28252a42de28fc696542fe4a83f79abf1534d0819118b1578b63f` |
| BREATH | archive.org `breathless-v1.1-demo` | 999,936 | `7521cead87942bfff6656b0ea0f39e5d27d5432daed3b186245f7599016fc073` |
| BRAIN | archive.org `brain-killer-amiga-demo` | 3,376,128 | `392ddb4469da464ed104a733e041e73e0a3444c48a8882d6745f93842a7a1063` |
| WORMS | archive.org `worms-amiga-demo` | 1,310,720 | `87a77fff44a1cd9791f864e33a42e7c0bb84f1f72006340397e9be881d4b7726` |
| BURNOUT | archive.org `burnout-amiga-demo` | 3,457,024 | `0e9426343cc74b3dadf6164b685c3c0a8d1652120b41a5ce5ff72fcc21e2fd43` |
| EXODUS | archive.org `exodus-the-last-war-demo` | 10,846,208 | `6dbbc57c25be96ce8ed70c1d151ff5f5f19e0c3b0f515362d8d499a83f980463` |
| MYST | archive.org `myst-demo-amiga` | 31,457,280 | `4889ed6c08b1c78047d4e94b9c7ad44adc15c70be7f1a0c82d00f97dab285979` |

`test_link_chains.adf` and `cache_crash.adf` are floppy images of
ADFlib's test data (`tests/data/Dumps/`). `pfs3-handler.rdb`, a small
disk with a PFS partition, is test data of amitools.

Files kept in the `unretro-samples` repository, `data/corpus/rdb/`, each
compressed with `xz`; digests are those of the uncompressed files:

| File | Contents | SHA-256 |
|---|---|---|
| `conner-rdbarc.rdb` | CONNER, unchanged | above |
| `a590-6parts.hdd`, `a590-not-formatted.hdd` | A590, unchanged | above |
| `quantum-p40s.min.hdf` | QUANTUM at full length; file contents and free blocks zeroed | `fa923bf8f22d95f76bf50eefe8931a7c1ebc01b7db709cd563b062a019f6c8f5` |
| `toaster-wb2.min.hdf` | the first 6,684,672 bytes of TOASTER, zeroed in the same way | `d640de54ce2baf71938ddfabb0907533b316617e5c6fad89c9a17e04ae087340` |
| `types.hdf` | crafted: eight partitions, `DOS\0` to `DOS\7` | `1bc88a3ad25d056f0031f28d7f75928462f4a2c981e37db02ef8a6e8f32097bf` |
| `blocksizes.hdf` | crafted: `DOS\3` and `DOS\7` with 1024 to 32,768-byte blocks | `88af23f3bc217f68af5f61a01dfbeff2a118a9ea90fd0c2fd482f8c9ac51e0b6` |
| `ofs4k.hdf` | crafted: `DOS\0` with 4096-byte blocks | `37d04368d565deda16511433a3ec124ab6ad9eb2aa07abbde5877b0bde25bc07` |
| `reserved.hdf` | crafted: 1, 4, 16 and 63 reserved blocks | `453e43e21f635cad20db78bf66e03ef96d9694d43b139b2aa14b306d8ab98da7` |
| `oddtrack.hdf` | crafted: 1024-byte blocks on tracks of 63 sectors | `5f02d2a98a3104700cd016f689cf96f1b6ca502fd483481d8b6aa51432f2639a` |
| `rdb4k.hdf` | crafted: Rigid Disk Block with 4096-byte blocks | `9cbeb6ebfc8e48634986cb725bc7c421480769e91a208dcdba473b809f694279` |
| `manifest.tsv` | every partition, and every file, directory and link with size, SHA-256 (or link target) and comment | |

None of these images is in this repository. Further cut-down real disks,
with two more real partition tables and the first `CDSK` disk, are in
`unretro-samples`, `data/amiga/`; its `SOURCES.md` gives their origins and
`rdb.md` section 14.3 their partitions:

| Image | From | Bytes | SHA-256 |
|---|---|--:|---|
| PASSAP | archive.org `passap_6000` (`designworks.hdf`) | 105,250,816 | `5758c2ca6fed8f1c26e89841157f9637500ac7c7cd6d7c2023c9bee55b89f73a` |
| CASA | archive.org `macro-system-casablanca` (`Cablanca HD Image.img`) | 76,437,504 | `e981f23f5550388da736d92785581aac8abec1ab819504c0d53ba7177efb21e0` |
| EMU68 | archive.org `amigavision-pistorm-ecs`, beginning of the 5.4 GB file | | not downloaded whole |

Small crafted fixtures are in `testdata/rdb/` with their manifest and
builder.

## 5. Clean-room feedback

Changes made after the first version, from black-box evidence. A second
throwaway reader was written from the two documents alone, by someone who
had not written them. It read every image of `testdata/rdb/`, the
crafted and real images of section 4 and the three disks above; its
results were compared with `rdbtool` and `xdftool` and, for the crafted
volumes that it supports, with the Linux 6.12 `affs` driver.

| Subject | Before | Evidence | Now |
|---|---|---|---|
| Identifier `CDSK` | known from one emulator, "not seen in an image", rejected | the disk of a MacroSystem Casablanca: right checksum, ordinary `PART` list, readable `DOS\3` volume | accepted (`rdb.md` 2.2) |
| Extension block that names itself | expected to be reported, but no rule found it | `damaged.hdf`, partition `EXT`: a reader that followed the text, and the Linux driver, deliver wrong data | an extension block may occur once per file (`amigados.md` 7) |
| Surplus data pointers | not mentioned | `linux-affs.hdf`, partition `LOFS`: up to nine pointers in the header of a file of one block; `xdftool` cannot read such files | ignored, the size decides (`amigados.md` 7) |
| PC partition type 0x76 | source only | EMU68 | confirmed (`rdb.md` 11.1) |
| Which drive names are usable, where numbering starts, a drive called `p1.img`, names of further handlers | open to interpretation | `names.hdf`, `handlers.hdf` | defined (`rdb.md` 12) |
| A partition that contains its own table and is cut | not said when the range is compared | `part-around.hdf` | compared after the cut (`rdb.md` 17); replaced by the next row |
| Partitions around the partition table | only one as long as the data stayed closed; `part-around.hdf` expected `SOME/ALL` and `SOME/SOME` | 18,432 bytes with 16 partitions from cylinder 0 gave 866,016 entries | every partition that contains the `RDSK` block stays closed (`rdb.md` 17) |
| Left-over `RDSK` block | a valid block always won | an `RDSK` put into a zero sector of 108 UDF, ISO 9660, HFS, UFS, BFS, FAT and other images hid their contents; a file that is a dump of a partition table is at byte 1024 of a volume | wins only with an Amiga volume in a partition, or when nothing else claims the data (`rdb.md` 11.5) |
| Order of recognition | not mentioned | a volume whose first file starts with `BD`, `D2 D7` or `H+` was taken for HFS | the checked root comes before short signatures (`amigados.md` 4.2) |
| Small hard disk volumes | rules of section 13 for all | partitions of 1760 to 1848 and 3520 to 3696 blocks cannot be told from floppies | the reader treats them as floppies (`amigados.md` 13) |
| Multi-user types | source only | the Linux driver reads the relabelled volumes `bare-muf3.hdf` and `bare-mufs.hdf` | still no original specimen (`amigados.md` 3) |
