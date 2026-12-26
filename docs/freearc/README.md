# FreeArc format

Overview of the documents that `src/formats/dos/freearc.rs` and `src/formats/dos/freearc/`
implement, and of what the implementation adds to them.

| Document | Covers |
|---|---|
| [`container.md`](container.md) | Blocks, directory, footer, method strings, self-extractors, recognising encryption, recovery records |
| [`filters.md`](filters.md) | `storing`, `lzma`, `rep`, `dict`, `delta`, `exe`, `mm`, `lz4`, `4x4`, `dispack070`, external programs |
| [`entropy.md`](entropy.md) | What the codecs below share |
| [`ppmd.md`](ppmd.md), [`tornado.md`](tornado.md), [`grzip.md`](grzip.md), [`lzp.md`](lzp.md), [`tta.md`](tta.md) | One codec each |

Versions 0.24, 0.36 and 0.39 to 0.67 are covered by archives of the original programs. Test vectors are in `testdata/freearc/` and `testdata/freearc-codecs/`, real and synthetic
archives in `corpus/freearc` of the samples repository.

## Provenance

The first version of this reader was worked out from the bytes of one real archive: a
14,985,018,801-byte game installer volume (`setup-1.bin`, 2017) with 820 files. No FreeArc
source code or decoder was consulted. LZ4 blocks and LZMA follow their public descriptions.

Evidence: with the rules derived from it every byte of the data block is consumed, the
output has exactly the total size the directory gives (16,699,531,384 bytes), and the
checksums of all 820 files and of the control blocks match.

The other documents came later, from a specification team that did read the sources; each
states its own provenance. The implementation is written from the documents alone. They
confirm what was derived from that archive, with these additions:

- The four version bytes in the header are 0, 0, major and minor: `00 00 06 07` is 0.67. They
  select nothing.
- The bytes after the footer's records are the locked flag, the old comment, the recovery
  setting and the comment.
- The byte ending the directory is an empty list of optional fields.
- The 32-bit zero ahead of 4x4 frames and the byte `01` ahead of an LZ4 block are versions.
- LZMA's `lc`, `lp` and `pb` come from the method string.

## Modified builds

That archive does not use the usual CRC-32 polynomial but `0x1C649071` (reflected
`0x8E092638`), with initial value and final XOR of all ones, for every checksum. It was
derived from pairs of files of equal size and comes from a modified program; official
versions use the usual one. The reader picks whichever verifies the archive header.

## Layout

1. Archive header: `ArC\x01` and the version, with a descriptor.
2. Data blocks: solid, each through a chain of methods. Found by offset only.
3. Directory block and its descriptor. There may be several, each after its data blocks.
4. Recovery blocks, if any.
5. Footer block and its descriptor. It lists the control blocks and is found from the end
   of the file.

All offsets count back from the block that has them, so an archive works unchanged behind a
self-extractor's program.

## Implementation choices

- **Footer.** Looked for in the last 64 KiB rather than 4096 bytes, to allow for data
  appended to the archive. When the footer lists a header, it has to be the one at the
  start of the archive: otherwise it is the footer of an archive stored inside a damaged one.
- **Self-extractors.** Only a file that starts with `MZ` or `\x7FELF` is tried. It is claimed if
  a footer at its end leads to a header whose checksums match, or is encrypted.
- **Limits.** A block has at most 8 links and a method string 2048 characters. A stage ahead
  of the last may produce twice the block's size and 64 MiB more. LZ4 and `dict` blocks,
  `delta` records and `rep` chunks are at most 256 MiB.
- **LZMA** keeps a window of 1.25 times its dictionary (at least 5 MiB), or the whole output if
  that is smaller, and not the whole block.
- **LZ4 byte order.** A block that does not decode with little-endian distances is tried with
  swapped ones, and the order that worked is tried first from then on.
- **External programs.** A block whose data starts with byte `00` is read as stored. If the
  checksums do not match, the method is reported as unsupported.
- **Members by name** are decoded again from the start of their block (stored blocks are read
  directly). Later members of the same set in the block are kept, up to 256 MiB, as they are
  usually asked for next (not in `no_std` builds, which have no mutex). All lookups together may decode 8 times the listed size and 64 MiB.

## Not supported

Encrypted data, external programs and plug-ins, repair from recovery records, and
FreeArc'Next, which is another format. Comments are ignored.
