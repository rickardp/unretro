# .xz branch filters specification: index

This directory specifies the branch (BCJ) filters of the `.xz` format:
x86, PowerPC, IA-64, ARM, ARM Thumb, SPARC, ARM64 and RISC-V. The filters
in this repository are implemented from the document listed in section 2
and from nothing else.

The `.xz` container, LZMA2 and the Delta filter are not described here.
They are defined by the format document of section 3.

## 1. Purpose and provenance

- The document is a **prose specification**. It was derived from the
  public format document and the source code of the reference
  implementation (section 3), and checked against the `xz` program run as
  a black box (section 4).
- The work is a **clean-room process**. The writer of the document could
  read the sources of section 3; the implementation is written **from the
  document only**, by an implementer who does not read the source of any
  implementation of these filters. The document therefore contains no
  program code and no pseudo-code, only prose, tables of constants and
  bit fields, worked examples and test vectors. The consulted sources and
  the throwaway model used for the checks are kept outside this
  repository.
- Statements carry evidence labels, defined in section 1.2 of the
  document. A statement labelled **DECISION** is a choice made by the
  specification, not a fact about the format.
- All test vectors are generated content: hand-made instruction words and
  the output of a stated linear congruential generator. No file from the
  internet is involved.

## 2. Documents

| Document | Contents |
|---|---|
| [`bcj.md`](bcj.md) | Filter IDs, properties, start offset, alignment and place in the chain; position counting, end of data, reversibility; data arriving in pieces; for each of the eight filters what is matched, how it is converted in both directions and a worked byte-level example, including the pending opcodes of x86 and the packed form and escape of RISC-V; decisions, ambiguous cases, implementation gaps; test vectors for every filter (short ones, digests over generated data, complete `.xz` files, accepted and rejected headers); open points. |

Other documents in this directory add their own row here.

## 3. Sources consulted

| Source | Licence | Used for |
|---|---|---|
| *The .xz File Format*, version 1.2.1 (2024-04-08), <https://tukaani.org/xz/xz-file-format.txt>, sections 0.3, 3.1.5 and 5; read from the copy in the XZ Utils repository, tag v5.8.1 | Public domain | Filter IDs, properties, alignment, chain rules, version history. Called **the format document**. |
| XZ Utils, `src/liblzma/simple/` (`x86.c`, `powerpc.c`, `ia64.c`, `arm.c`, `armthumb.c`, `sparc.c`, `arm64.c`, `riscv.c`, `simple_coder.c`, `simple_decoder.c`, `simple_encoder.c`, `simple_private.h`), `src/liblzma/common/filter_common.c` and `NEWS`, <https://github.com/tukaani-project/xz>, tag v5.8.1; the eight filter files are the same in v5.8.4 | 0BSD | The transformations, the behaviour with pieces and at the end of data, the versions that introduced ARM64 and RISC-V. Called **the reference implementation**. |

## 4. Tools run as black boxes

| Tool | Version | Use |
|---|---|---|
| `xz` | XZ Utils 5.8.4, Homebrew, macOS arm64 | Every vector; comparison of random data in both directions; verdicts on crafted headers |
| `7zz` | 7-Zip 26.01, Homebrew, macOS arm64 | Second opinion on the complete files and the crafted headers |
