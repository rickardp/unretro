# 7z format specifications: index

This directory specifies the 7z archive format for the reader and writer in this repository. Each
document is the only source its part of them is written from.

## Documents

| Document | Covers |
|---|---|
| [`container.md`](container.md) | Signature and start header, header database, coder graphs, digests, file properties, method IDs, volumes, self-extractors, damage, resource limits, writing |
| [`codecs.md`](codecs.md) | BCJ2, PPMD, Deflate64, Delta, Swap2 and Swap4, and what 7z adds to BZip2, LZMA, LZMA2 and Zstandard |

The branch filters are those of `.xz` and specified in [`../xz/bcj.md`](../xz/bcj.md).

## Provenance and clean-room process

- The documents are prose. They contain no program code and no pseudo-code, only descriptions,
  tables, worked byte examples and test results.
- The specification team may read the format's reference material. The implementation is written
  **from these documents only**, by people who do not read the source of any 7z reader or decoder.
- Sources of the container document:
  1. `7zFormat.txt`, `Methods.txt` and `installer.txt` of the LZMA SDK 26.07, which is in the
     public domain (<https://www.7-zip.org/sdk.html>).
  2. Where these leave gaps, the public-domain container source of the same SDK (the C and the
     C++ header reader, the header writer and the self-extractor's search for the archive).
  3. The documentation, not the source, of the 7-Zip-zstd project, for the IDs it adds
     (<https://github.com/mcmilk/7-Zip-zstd>).
  4. Black-box tests with 7-Zip 26.01 (`7zz`) and py7zr 1.1.5, both as writers and as readers.
- The source of 7-Zip outside the SDK, and every RAR decoder source, were **not** consulted.
- The section on writing in `container.md` comes from black-box tests with 7-Zip 26.01 and
  bsdtar only, made for the writer.
- What was tested, and on which archives, is in section 17 of `container.md`. Archives and
  expected results are kept outside this directory.

## Scope

| Area | Target |
|---|---|
| Versions | Major version 0, any minor version |
| Headers | Plain, packed, and packed more than once; archive properties; additional streams |
| Structure | Any acyclic coder graph with one output per coder, including BCJ2 with four inputs; solid and non-solid folders |
| Methods | Copy, LZMA, LZMA2, PPMd, BZip2, Deflate, Deflate64, Delta, BCJ x86, PPC, IA64, ARM, ARMT, SPARC, ARM64, RISCV, BCJ2, Swap2, Swap4; Zstandard as forks of 7-Zip and libarchive write it |
| Entries | Files, empty files, directories, symbolic links, anti items, times, Windows and Unix attributes |
| Outer forms | Split volumes, self-extractors for Windows, Linux and macOS, data after the archive |

Not supported, but recognised and named in the report: encryption (of data or of headers) and
methods outside the table, such as Brotli, LZ4, LZ5 and Lizard. An archive with such
methods is still listed, and its other folders are still read.
