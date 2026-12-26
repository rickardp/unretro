# FreeArc's own entropy and LZ codecs

Clean-room specifications for decoders of the codecs that are FreeArc's own or that it uses in a form not described elsewhere. This file has
what they share; each codec has its own file:

| Name in a method string | File | What it is |
|---|---|---|
| `ppmd` | [`ppmd.md`](ppmd.md) | PPMd variant I, revision 1, with restoration; a difference to `../rar/rar29-ppmd.md` |
| `tor` | [`tornado.md`](tornado.md) | LZ77 with byte, bit, Huffman or arithmetic coding, and data tables |
| `grzip` | [`grzip.md`](grzip.md) | block sorting (BWT or ST4), MTF or WFC, LZP, record filters |
| `lzp` | [`lzp.md`](lzp.md) | long-match preprocessor |
| `tta` | [`tta.md`](tta.md) | lossless audio with an adaptive Rice coder |

Not here: container, descriptors and other filters and wrappers (`rep`, `dict`, `delta`, `4x4`, `mm`, executable filters), and LZMA. FreeArc 0.67 has no other entropy coders.
Test vectors: [`../../testdata/freearc-codecs/`](../../testdata/freearc-codecs/README.md).

## 1. Provenance

These are prose specifications, written for an implementer who has not seen the FreeArc source and must not consult it. The specification team

1. studied the source code of FreeArc 0.67 alpha,
2. built its codecs unchanged as a 32-bit x86 command line tool, used as a **black box** to make packed streams from synthetic data,
3. wrote independent decoders from its notes, not kept in the repository, and ran them against these streams.

The documents contain no source code. Constant tables are facts of the format. The arrangement of the algorithms and most names are the documents' own.

### Sources

| Source | Used for |
|---|---|
| FreeArc 0.67 alpha source, `github.com/mirror/freearc`, commit `71f3ab36df26401fff4301b4c8600a31a90d8da9` (archive SHA-256 `e3386c89ca6f80d71735f85bca0a86a6d0af6a6f4086ec25e9df038584230726`) | everything; read were the codec directories PPMD, Tornado, GRZip, LZP and MM, the method string parser and the table of method shorthands |
| `github.com/xredor/unarc`, commit `adc333d6cdd76d72da254cc80d766fbbcc683c95` (archive SHA-256 `9acc8e819e8bf839a13c0846cec81600cdc4d65bcf0e37519c92d9f3fa7b6035`) | comparison: an older Tornado and the same other codecs |
| `docs/rar/rar29-ppmd.md` | description of PPMd variant H |

PPMd is by Dmitry Shkarin (public domain, per its files), GRZip and the LZP algorithm by Ilya Grebnov, Tornado and FreeArc by Bulat Ziganshin, TTA's method by Alexander Djourik and Pavel Zhilin.

### Evidence labels

| Label | Meaning |
|---|---|
| SOURCE | read in the source |
| VERIFIED | an independent decoder built from the statement reproduces the streams of the original encoder; the vectors exercise it |
| DERIVED | worked out by reasoning or by the independent decoder, not produced by the original program |
| ASSUMED | plausible, untested |
| DECISION | chosen here, mostly for input that no encoder makes |

Statements without a label are SOURCE and VERIFIED. **Not covered**: archives written by the real FreeArc program. The codecs were run stand-alone, which is how
FreeArc calls them (one stream per solid block), but no specimen confirmed it.

### Extent of the verification

Beyond the 64 vectors kept: `ppmd` 108 streams (inputs to 300 KB, orders 2 to 64, memory 3,000 bytes to 1 MiB, all three restoration methods); `tor` presets 1 to 5, 7, 10, 11, 14 and 16 with the coders
combined; `grzip` 182 streams over all options; `lzp` 32; `tta` 29. All were reproduced exactly, and the readers ended exactly at the end of the input.

## 2. Method strings

A method is `name:parameter:parameter...`. Methods are chained with `+` (`lzp:...+ppmd:...`), in the order of compression; decode from right to left. A parameter is a letter group followed by a value, or a bare
value whose role follows from its form.

- **Integer**: an optional `=`, then decimal digits and nothing else.
- **Size**: an optional `=`, digits, then a suffix. **Only the first character after the digits is looked at**:

  | Suffix | Factor |
  |---|---|
  | `b` | 1 |
  | `k`, `kb` | 1,024 |
  | `m`, `mb` | 1,048,576 |
  | `g`, `gb` | 1,073,741,824 |
  | `^`, or none | the number is a power of two: `22` means 4 MiB |

- A bare parameter is tried as an integer first and as a size if that fails. So in `ppmd:10:48mb` 10 is the order. A bare integer never is a size.
- Sizes in named parameters without a suffix are powers of two: `ppmd:m24` is 16 MiB, `lzp:d20` a barrier of 1 MiB.
- Later parameters override earlier ones. An unknown or malformed parameter makes the whole method invalid.
- Strings stored in archives are normally canonical: every value that matters is explicit, sizes use the largest unit that divides them (`b`, `kb`, `mb`, `gb`), and parameters equal
  to a default may be missing. A decoder should accept all forms.

**Only `ppmd` and `lzp` need their parameters to decode**; the other streams describe themselves.

## 3. Common conventions

- Integers are little-endian unless a section says otherwise (range coders read their code value most significant byte first).
- "x >> n" is a right shift rounding down; "floor" is explicit where division is meant; "modulo" results are not negative.
- Numbers in `code style` without prefix, in byte dumps and ranges, are hexadecimal.
- A codec's input is one complete packed stream: the solid block, or what the codec to its right in the chain produces. Its length is known from outside. **None of the codecs stores the unpacked size or a
  checksum**; the archive's directory has both.
- No state carries over from one stream to the next.

## 4. Range coders compared

There are three, and mixing them up is an easy error:

| | `ppmd` | `tor` coder 4 | `grzip` |
|---|---|---|---|
| Initial bytes | 4, all used | 5, the first is 0 and skipped | 5, the first has any value and is skipped |
| Decoder keeps "low" | yes | no | no |
| Renormalises when | top bytes of low and low + range agree, or range < 2^15 | range < 2^24 | range < 2^24 |
| Totals | up to 16 bits, any | powers of two | any; 2,048 for bits |

## 5. Safety requirements for all codecs

1. **Memory only for real work.** Sizes in headers and method strings are untrusted. Cap each by a documented limit, checked before allocating, with an error distinct from "corrupt", and grow buffers with the data
   produced. Never quietly use a smaller model or table.
2. **Reading past the end of the input is corrupt**, always. (The original programs often deliver zeros or `FF` bytes instead.) Leftover input after the end of a stream is corrupt too.
3. **The output limit is the caller's**: the decoder takes the expected size, checks it before writing any run or match, and stops as soon as it would be exceeded. All these codecs can expand a few bytes to gigabytes.
   Ending with fewer bytes is corrupt as well.
4. **Work without output** (rebuilds, restorations, empty blocks) must be counted or bounded.
5. **Range decoders**: before a query, total ≥ 1 and range / total ≥ 1; after it v < total. Otherwise corrupt.
6. **Arithmetic**: no trap and no undefined shift on any input. Where wrapping is part of the format, the documents say so.
7. Copies check source and length first, and copy byte by byte in effect when source and destination overlap.
8. No recursion deeper than a fixed small bound.
9. A checksum mismatch in the archive is the final test. For `ppmd` and `lzp`, wrong parameters show up only there.
