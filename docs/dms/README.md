# DMS specification: index

This directory specifies, as far as a **read-only** reader needs it, the
archive format of the Amiga programs Disk Masher System and
Device-Masher System (DMS): `.dms` archives of floppy disks and `.fms`
archives of files. The reader in this repository is to be implemented
from these documents rather than from existing code.

## 1. Purpose and provenance

- These documents are **prose specifications**. They were derived from
  the vendor's own description of the headers, from the behaviour of
  existing open implementations (listed in section 3), from the genuine
  DMS programs run in an emulator, and from measurements on real
  archives.
- The work is a **clean-room process**. The writer of these documents
  could read the sources listed below; the implementation is written
  **from these documents only**, by implementers who do not read the
  source of any DMS implementation. The documents therefore contain no
  program code and no pseudo-code, only prose, tables of constants,
  worked examples and test vectors. Reference sources, tool builds and
  downloads are kept outside this repository.
- Where a source is wrong, incomplete or unsafe, the document says so in
  its section "Observed implementation gaps". Nothing in that section is
  to be imitated.
- Statements carry evidence labels, defined in section 1.2 of the
  document. A statement labelled **DECISION** is a choice made by the
  specification, not a fact about the format.

## 2. Documents

| Document | Contents |
|---|---|
| [`dms.md`](dms.md) | The whole format: file header, track headers, CRC and checksum, kinds of tracks (disk, banner, boot block advert, FILE_ID.DIZ), building the disk image, the run-length stage, modes 0 to 6 with all tables, the state carried between tracks and its reset, encryption, FMS file sections, damaged archives, worked examples, test vectors, observed implementation gaps, decisions, safety requirements, open points, clean-room feedback. |

## 3. Sources consulted

| Source | Licence / status | Used for |
|---|---|---|
| Device-Masher System 2.03 and 2.04 disks (ParCon Software, 1994), from archive.org: the files `DMS_STRUCTURE` (version 1.01), `CALC_CRC_HEADERS.ASM`, `DMS.DOC`, `UPDATE.DOC`, `dmstest.doc` | Shareware, freely distributable by its documentation; the header description was published for other programmers | Names and values of the header fields, version history, the statement about a packing error before 2.04. |
| Disk Masher 1.11 (SDS Software, 1991), `dms111.run` from Aminet `util/arc`: `DMS.doc`, `Update.doc` | Freely distributable | Version history, the change from modes 2 to 4 to modes 5 and 6. |
| The programs DMS 1.11 and DMS 2.03 themselves, run as black boxes | As above | What the genuine programs accept and write (label CONFIRMED (genuine)). They were not disassembled. |
| xDMS 1.3.2 by André Rodrigues de la Rocha and Heikki Orsila; Debian source package `xdms` 1.3.2-7 (`xdms_1.3.2.orig.tar.gz`, SHA-256 `40d3a9dee3eea5ef7b8bc4015458a6d4fe7214dacd1c4e53bc12654e37dc5c8f`) | Public domain | All modes, encryption; also built and used as the tool to compare with. |
| `ancient` by Teemu Suutari, `DMSDecompressor.cpp` | BSD-2-Clause | Cross-check of modes, state and encryption. |
| Deark by Jason Summers, `modules/dms.c` | MIT-style | Cross-check of header fields and track kinds. |
| libxad, `clients/DMS.c`, as contained in XADMaster (`https://github.com/MacPaw/XADMaster`) | LGPL-2.1 | Cross-check; PC disk sizes, encrypted texts, FMS name records with comments, positions in self-extracting files. Read for facts only. |

## 4. Tools and data used for the experiments

| Tool or data | Use |
|---|---|
| Two throwaway decoders by the specification's author, kept outside the repository. The second was written from the finished text of `dms.md` | Checking every rule. The test vectors were read out of `dms.md` itself for the final check. |
| xDMS 1.3.2, built unchanged | Reference output for the corpus. |
| DMS 1.11 and 2.03 in `vamos` (amitools), inside a container without a display | Repacking real and crafted archives without compression, creating FMS archives. |
| 7,206 archive headers, 347 complete archives and the first 30,001 bytes of 936 more, from CD and floppy images on discmaster.textfiles.com | Survey and corpus. |

Result of the final check: of the 347 complete archives, 329 give the
same disk tracks as xDMS byte for byte, and so do 6 of the 7 encrypted
ones when the password is supplied. The others are archives on which
xDMS stops or loses data: 5 with really damaged tracks (all undamaged
tracks before the damage are equal), 4 with an inherited last distance
(`dms.md` section 13.6), 1 with 82 cylinders, 1 with two file headers;
and the seventh encrypted one, for which no password that xDMS accepts
was found. In these, every track not reported as damaged matches its
checksum.

A small set of real archives with expected results is in the
`unretro-samples` repository, `data/corpus/dms/`. Synthetic archives with
expected results are in `testdata/dms/`; they were made by an encoder
written from `dms.md` alone, and what that showed is in section 22
("Clean-room feedback") of `dms.md`.
