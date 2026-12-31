# HFS Plus transparent compression (`decmpfs`)

How Mac OS X 10.6 and later store compressed files on HFS Plus, as far as the
reader in `src/formats/macintosh/hfsplus.rs` and `hfsplus/decmpfs.rs` uses it.
Apple Technical Note TN1150 does not cover this.

## Provenance

No source code of an HFS Plus or `decmpfs` implementation was consulted. The
layout was read off volumes that macOS 27 (`ditto --hfsCompression`) and
`afsctool` 1.7.2 (`-T ZLIB`, `LZVN`, `LZFSE`) had written, and off the answers of
macOS to volumes with changed attributes.

- **CONFIRMED (written)**: seen on volumes written by those tools.
- **CONFIRMED (crafted)**: macOS read the content from a changed volume.
- **INFERRED**: follows the pattern of the confirmed cases; no sample was found.

## Finding the attribute

A compressed file has bit `20` set in the owner flags of its catalog record
(byte 41 of the record) and an empty data fork. The extended attribute
`com.apple.decmpfs` describes the content.

Attributes are in the attributes file, a B-tree whose fork is at byte 352 of the
volume header and whose file ID is 8. All fields outside the attribute's value
are big-endian. A key, after its length:

| Offset | Size | Contents |
|---|---|---|
| 0 | 2 | Padding |
| 2 | 4 | File ID; for a hard link that of the indirect node file |
| 6 | 4 | Start block, 0 unless the record continues a large attribute |
| 10 | 2 | Length of the name in UTF-16 units |
| 12 | | Name |

The record data starts with a 32-bit type. Type `10` (hexadecimal) holds a small
attribute: eight reserved bytes, a 32-bit size, the value (CONFIRMED (written)).
Type `20` holds four reserved bytes and a fork structure that locates the value
(TN1150). No compression attribute of type `20` was found.

## The attribute's value

Little-endian.

| Offset | Size | Contents |
|---|---|---|
| 0 | 4 | `66 70 6D 63` (`fpmc`) |
| 4 | 4 | Type |
| 8 | 8 | Size of the content |
| 16 | | The packed content, for the types that keep it here |

| In the attribute | In the resource fork | Method | Stored behind | Evidence |
|---|---|---|---|---|
| 1 | | None | (always stored) | CONFIRMED (crafted) |
| 3 | 4 | zlib (RFC 1950) | `FF` | CONFIRMED (written) |
| 7 | 8 | Bare LZVN, see [docs/lzfse](../lzfse/README.md) | `06` | CONFIRMED (written) |
| 9 | 10 | None | `CC`, always | 9 CONFIRMED (crafted), 10 INFERRED |
| 11 | 12 | LZFSE | `FF` | 11 CONFIRMED (crafted), 12 INFERRED |

A piece of content that does not shrink is stored as it is behind the marker byte.
`afsctool` instead writes LZFSE `bvx-` blocks and long LZVN literals. Bytes
after the stored content are ignored.

Types 13 and 14 (packed content of another method, LZBITMAP) and type 5 (no content
in the file) are not supported.

## Content in the resource fork

The content is cut into chunks of 65,536 bytes, the last one shorter, each packed
for itself.

**Type 4.** The fork is a resource fork with one resource of type `cmpf`. The
big-endian number at the start of the fork is the offset of the resource data. There,
after the big-endian length of the resource, follow the number of chunks and for each
an offset and a length, little-endian. Offsets count from the chunk count.

**Types 8, 10 and 12.** The fork starts with a table of little-endian offsets from the
start of the fork; chunk i lies between offsets i and i + 1. `afsctool` adds unused
entries, so the number of chunks has to come from the content size.

macOS hides the resource fork of such a file.

## Limits of the reader

- Chunks must be in order and must not overlap.
- The content may be at most 2048 times as large as its packed form, above what any
  method reaches.
- All compressed files of a volume together may yield 64 times its size, at least
  16 MiB and at most 4 GiB.
- A file with the flag and an empty data fork but without the attribute counts as
  damaged.
