# Amiga file system (OFS/FFS) specification: index

This directory specifies two parts of the AmigaDOS file system that the
reader and editor in this repository need beyond plain reading of
`DOS\0` to `DOS\5` volumes:

- the **long name file system** (LNFS), `DOS\6` and `DOS\7`, for reading;
- the bookkeeping of `DOS\0` to `DOS\5` (bitmap, hash chains, file
  tables, directory cache, dates, checksums) that a **writer** which adds,
  deletes, renames and resizes files must keep consistent.

## 1. Purpose and provenance

- These documents are **prose specifications**. They were derived from
  published descriptions of the format (for the long name and directory
  cache modes: the description by the author of the long name mode), from
  two open implementations read for facts, and from measurements on
  volumes, most of them written by AmigaOS itself.
- The work is a **clean-room process**. The writer of these documents
  could read the sources listed below; the implementation is written
  **from these documents only**, by implementers who do not read the
  source of any implementation of the format. The documents therefore
  contain no program code and no pseudo-code, only prose, tables, worked
  byte-level examples and test vectors. Reference sources, tools and
  downloaded images are kept outside this repository.
- Where a source is wrong or incomplete, the document says so in its
  section "Observed gaps in the sources". Nothing in that section is to be
  imitated.
- Statements carry evidence labels, defined in section 4. A statement
  labelled **DECISION** is a choice made by the specification, not a fact
  about the format.
- No third-party image is in the repository.

## 2. Documents

| Document | Contents |
|---|---|
| [`lnfs.md`](lnfs.md) | `DOS\6` and `DOS\7`: how they are recognised, the shared name-and-comment field, where the date moved, comment blocks, the two root block fields that are new, hashing, links, what is unchanged, larger block sizes, worked examples, test vectors, safety requirements. |
| [`ofs-ffs.md`](ofs-ffs.md) | `DOS\0` to `DOS\7` as far as a writer needs it: block numbering and the root position, checksums, dates, protection bits, root, directory, file header, extension and data blocks, hash and chain order, links, bitmap and bitmap extension blocks, directory cache blocks, what each edit has to change, worked examples, test vectors. |

Out of scope: the track format of floppies, boot code, rigid disk block
partition tables, multi-user (`muFS`) signatures, PFS and SFS.

## 3. Sources consulted

| Source | Licence / status | Used for |
|---|---|---|
| Olaf Barthel, *DCFS and LNFS Low Level Data Structures*, 2015, `https://wiki.amigaos.net/wiki/DCFS_and_LNFS_Low_Level_Data_Structures` (read 31 December 2026) | Published documentation, copyright 2015 Olaf Barthel, who designed the long name mode and wrote the file system that ships with AmigaOS 4 | All of the long name mode; directory cache blocks; field lists of root and directory blocks. Called **the author's description**. |
| Laurent Clévy and others, *The .ADF (Amiga Disk File) format FAQ*, `http://lclevy.free.fr/adflib/adf_info.html` (read 31 December 2026) | Published documentation | All blocks of `DOS\0` to `DOS\5`, hashing, the bitmap, links. Called **the ADF FAQ**. |
| Linux kernel documentation, *Overview of Amiga Filesystems*, `https://docs.kernel.org/filesystems/affs.html` | Published documentation | Block sizes, protection bits. Called **the Linux documentation**. The driver's source was not read. |
| amitools, `https://github.com/cnvogelg/amitools`, revision `aa3e58d214a1fdecb96c6f4fa10c600412f178b3` (26 December 2026), the block, bitmap and directory classes of `amitools/fs/` | GPL-2.0-or-later | Cross-check of offsets and of behaviour. Read for facts only. |
| Hst.Amiga, `https://github.com/henrikstengaard/hst-amiga`, revision `4dbbbe9135909c82419613adb2e900e0a7003906` (20 December 2026), the long name block readers and writers, the allocator and directory cache classes and the prose pages of its `FastFileSystem` directory | MIT | Cross-check of offsets and of behaviour. |

The source code of ADFlib was not read; only disk images from its test
directory were used. Ralph Babel's *The Amiga Guru Book*, often named as
the most complete description of `DOS\0` to `DOS\5`, was not available.

## 4. Evidence labels

- **CONFIRMED (Amiga)**: observed on blocks or volumes written by the
  Amiga's own file system, as listed in section 5. Where a statement is a
  "for every" statement, it held for every block of the kind reachable
  from the root, except where the text gives counts.
- **CONFIRMED (crafted)**: observed on volumes made with `xdftool` or
  `rdbtool` for this specification. This is weaker evidence: it shows that
  an independent implementation agrees, not what AmigaOS writes.
- **AUTHOR**: stated by the author's description.
- **FAQ**: stated by the ADF FAQ.
- **REFERENCE-ONLY**: stated by, or deduced from, amitools or Hst.Amiga.
- **INFERRED**: deduced, unconfirmed.
- **DECISION**: chosen by this specification.

## 5. Tools and data used for the experiments

| Tool or data | Use |
|---|---|
| `xdftool` and `rdbtool` of amitools 0.11.0 (PyPI), run as black boxes | Making volumes of types `DOS\0`, `DOS\3` and `DOS\5` to `DOS\7`: floppies, a 60 MiB hard disk image, a partition with 1024-byte blocks. |
| A throwaway checker written by the specification's author (kept outside the repository) | Walking every volume below by the rules of these documents: checksums, own and parent block numbers, hash slot of every name, file tables, OFS data block headers, directory cache against entries, link chains, bitmap against the blocks in use. |
| Twelve single blocks of `DOS\7` volumes in the Hst.Amiga test data (`src/Hst.Amiga.Tests/TestData/FastFileSystems/dos7_*.bin`): two directories, two file headers and two comment blocks from a volume with 512-byte blocks, and the same six kinds from one with 1024-byte blocks | The only `DOS\7` blocks found that a second implementation wrote. Their origin is not stated. The entries are dated 25 and 26 October 2022, the block numbers of the first volume are above seven million, and the project's first long name support was committed together with the first of these blocks on 27 October 2022, so they fit a large partition used on an Amiga or an emulated one. They are called **the LNFS specimens** and are treated as written by AmigaOS, which is INFERRED. SHA-256 values are in `lnfs.md`, section 9. |
| Images from the test directories of ADFlib (`testffs`, `testofs`, `testhd`, `links`, `test_link_chains`, `arccsh`) and Hst.Amiga (`dos1` to `dos5`, five `ffs-*-link*`) | Volumes of every type from `DOS\0` to `DOS\5` with links, comments, accented names and directory caches. |
| 55 double-density floppy images found on CD images through `https://discmaster.textfiles.com` (35 `DOS\0`, 17 `DOS\1`, 3 `DOS\5`), chosen for having many entries, and four hard disk images from 6 to 95 MB found the same way | Hash slots, chain order, block order, slack bytes, bitmap extension blocks. The floppies and the three smaller hard disk images hold 6,766 entries, the largest image 7,101 files and links. Four `DOS\0` floppies have damaged file data or a damaged bitmap; statements about data blocks and bitmaps leave them out. Called **the corpus**. |

Selected specimens of the corpus (raw files are at
`https://discmaster.textfiles.com/file/` followed by the path):

| Path | SHA-256 | Why |
|---|---|---|
| `38902/AmigaClassiX3.bin/pc/PC/install.exe/Disks/Ac32.HDF` (95,000,000 bytes) | `6badfca29ca539dc48c06ecb54397274a3b4320d3e15fec4c12db72577e57be9` | Bitmap extension block; image longer than the volume; 7,101 files and links |
| `39776/Nejlepsi-hry-04.bin/Amiga%20Programs/Games/SimonTheSorcererAGA/Simon_the_Sorcerer_AGA_Disk01.adf` | `c1fe60f8d3e7e15832015c6e5f1bb7e54dadfa854b7fd7aac93d39c003f4d6f8` | `DOS\5`, directory caches of several blocks, cached dates that lag |
| `4728/Amiga%20News%2096.iso/revendeurs/digitalpr%C3%A9cision/digitalpr%C3%A9cision.dms/digitalpr%C3%A9cision.adf` | `b46ca55ca4bea4af2bd8ff4dcea7b866d2ec209d47157fc5b01d50aaf5106e46` | Accented names hashed without the international rule |
| `1628/Software%202000%20Volume%201%20%28Disc%201%20of%202%29.iso/utilities/u130.dms/in.adf` | `f692d00f5a4bbd23c3cab177de183f37300647a5c4a15dca3cd3aee60c4f8160` | `DOS\0` with chains that are not in block order |

No volume of type `DOS\6` written by an Amiga and no complete `DOS\7`
volume written by an Amiga was found; see `lnfs.md`, section 10.
