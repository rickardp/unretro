# Synthetic FreeArc fixtures

Everything here is synthetic. All contents are generated: pseudo-random choices from a fixed word
list, computed sine waves with small noise, counters, invented x86-like instructions, pseudo-random
bytes, and the strings printed in the worked examples. No byte comes from a real archive or file. The
generators are not part of this repository. The formats are specified in
`docs/freearc/container.md` and `docs/freearc/filters.md`; every file is below 4 KB.

## archives/

Made by the original i386 Linux programs of FreeArc 0.40, 0.51 and 0.60 (the number in the name),
in a container without network. `v040-ucs4-comment.arc` is `v051-stored.arc` after 0.40 added a comment. Each
holds the same tree; the order and the grouping into blocks vary:

| Path | Size | CRC-32 | Contents |
|---|---|---|---|
| `sub/`, `sub/void/` | 0 | 0 | folders, the second is empty |
| `a.txt` | 200 | 7B54CCD2 | first 200 bytes of `plain/text.txt` |
| `b.exe` | 700 | 7C3D8F43 | first 700 bytes of `plain/code.bin` |
| `c.dat` | 1209 | 944589F7 | `plain/table.bin` |
| `sub/d.wav` | 444 | 50351856 | `plain/tone-8x1.wav` |
| `sub/zero.txt` | 0 | 0 | |
| `sub/é.txt` | 5 | 98AD42B5 | `café` in UTF-8 |

All times are 2009-02-03 04:05:06 UTC (`4987C272`).

| Archive | Methods of the file blocks | Notes |
|---|---|---|
| `v040-ucs4-comment.arc` | `storing` | old 32-bit comment `Hello é 😀`; footer ends after the recovery setting |
| `v051-stored.arc`, `v060-stored.arc` | `storing` | |
| `v051-stored-directory.arc` | `storing` | directory and footer stored too; annotated in the specification |
| `v051-comment.arc` | `lzma` | locked, UTF-8 comment `Second line é` |
| `v051-chain.arc` | `rep+exe+delta+lzma` | `pb0:lc1:lp1` |
| `v051-default.arc` | `dict+lzp+ppmd` for `b.exe`, `rep+exe+delta+lzma` for the rest | |
| `v051-tta.arc` | `tta` | one block per file; the empty file has compressed size 0 |
| `v051-mm-lzma.arc` | `mm+lzma` | one block per file |
| `v051-data-encrypted.arc` | `lzma+aes-256/ctr` | password `secret`; listable, not extractable |
| `v051-headers-encrypted.arc` | unknown until decrypted | password `secret`; not listable |
| `v051-no-data.arc` | `fake` | sizes only, checksums 0 |
| `v051-crc-only.arc` | `crc` | sizes and checksums only |
| `v051-recovery.arc` | `storing` | two recovery blocks, setting `1*512`, two footers |
| `v060-4x4-lzma.arc` | `4x4:b1kb:lzma` | |
| `v060-dict-lzma.arc` | `dict+lzma` | |

A self-extracting archive is any of these after arbitrary leading bytes.

## streams/ and plain/

Bare method streams as they would stand in a data block, and their decoded contents. Written by the
0.67 codec library built from source for i386 Linux, with its faulty detection of the byte order for LZ4 switched off (filters.md
section 10), so that LZ4 distances are little-endian as in Windows builds. The files with `hand` or
`pad` in the name were assembled by hand and decoded by that library. An independent decoder written from the
specification reproduces every plain file.

`rep.bin` and `dict-raw.bin` contain no matches or words; `rep-hand.bin`, `dict.bin` and `dict-hand.bin` do.

| Stream | Method | Bytes | Decoded | Bytes | CRC-32 |
|---|---|---|---|---|---|
| `streams/4x4-empty.bin` | `4x4:lz4` | 4 | `plain/empty.bin` | 0 | 00000000 |
| `streams/4x4-exe.bin` | `4x4:b64b:exe` | 208 | `plain/branches.bin` | 180 | FB65310E |
| `streams/4x4-lz4.bin` | `4x4:b1k:lz4` | 3065 | `plain/words.txt` | 4000 | 6865C3BD |
| `streams/4x4-lzma.bin` | `4x4:b1k:lzma:64k` | 2029 | `plain/words.txt` | 4000 | 6865C3BD |
| `streams/4x4-stored.bin` | `4x4:b64b:lz4` | 236 | `plain/noise.bin` | 200 | 7F498F9B |
| `streams/chain.bin` | `rep:1mb+exe+delta+lzma:1mb` | 2716 | `plain/code.bin` | 3424 | A12BF2BA |
| `streams/delta.bin` | `delta` | 1229 | `plain/table.bin` | 1209 | 944589F7 |
| `streams/delta-hand.bin` | `delta` | 66 | `plain/delta-hand.bin` | 26 | E2549567 |
| `streams/dict.bin` | `dict:64k:l100:m2:s2` | 3481 | `plain/words.txt` | 4000 | 6865C3BD |
| `streams/dict-hand.bin` | `dict` | 816 | `plain/dict-hand.bin` | 35 | 69BFCA2C |
| `streams/dict-raw.bin` | `dict:64k` | 705 | `plain/text.txt` | 701 | D5AA0321 |
| `streams/dispack070.bin` | `dispack070` | 3563 | `plain/code.bin` | 3424 | A12BF2BA |
| `streams/dispack070-hand.bin` | `dispack070` | 157 | `plain/dispack070-hand.bin` | 61 | 5D3DDC34 |
| `streams/exe.bin` | `exe` | 180 | `plain/branches.bin` | 180 | FB65310E |
| `streams/lz4.bin` | `lz4` | 413 | `plain/text.txt` | 701 | D5AA0321 |
| `streams/lz4-blocks.bin` | `lz4:b1k` | 3042 | `plain/words.txt` | 4000 | 6865C3BD |
| `streams/lz4-hc.bin` | `lz4:hc` | 543 | `plain/repeat.bin` | 1828 | 491B272D |
| `streams/lz4-stored.bin` | `lz4` | 205 | `plain/noise.bin` | 200 | 7F498F9B |
| `streams/lzma.bin` | `lzma:1mb` | 266 | `plain/text.txt` | 701 | D5AA0321 |
| `streams/lzma-empty.bin` | `lzma:1mb` | 10 | `plain/empty.bin` | 0 | 00000000 |
| `streams/lzma-lc1-lp2-pb1.bin` | `lzma:64k:lc1:lp2:pb1` | 270 | `plain/text.txt` | 701 | D5AA0321 |
| `streams/mm-16x2.bin` | `mm:o3:2*16` | 412 | `plain/pcm-16x2.bin` | 403 | E0D02CF3 |
| `streams/mm-24x3.bin` | `mm:o1:3*24` | 459 | `plain/pcm-24x3.bin` | 451 | A72CB103 |
| `streams/mm-8x1.bin` | `mm` | 451 | `plain/tone-8x1.wav` | 444 | 50351856 |
| `streams/mm-pad.bin` | `mm` | 17 | `plain/mm-pad.bin` | 9 | 40E0EA83 |
| `streams/mm-stored.bin` | `mm` | 702 | `plain/text.txt` | 701 | D5AA0321 |
| `streams/rep.bin` | `rep:1mb:32` | 1848 | `plain/repeat.bin` | 1828 | 491B272D |
| `streams/rep-empty.bin` | `rep:1mb` | 20 | `plain/empty.bin` | 0 | 00000000 |
| `streams/rep-hand.bin` | `rep:16b` | 87 | `plain/rep-hand.bin` | 38 | 1AFDBCA6 |
| `streams/tta-16x2.bin` | `tta` | 607 | `plain/tone-16x2.wav` | 847 | F39214EA |
| `streams/tta-24x3.bin` | `tta` | 863 | `plain/tone-24x3.wav` | 945 | 16556065 |
| `streams/tta-8x1.bin` | `tta` | 299 | `plain/tone-8x1.wav` | 444 | 50351856 |
| `streams/tta-float-32x1.bin` | `tta:1*32f` | 589 | `plain/float-32x1.bin` | 722 | 6AC09A4F |
| `streams/tta-m1-16x2.bin` | `tta:m1` | 632 | `plain/tone-16x2.wav` | 847 | F39214EA |
| `streams/tta-m2-16x2.bin` | `tta:m2` | 612 | `plain/tone-16x2.wav` | 847 | F39214EA |
| `streams/tta-raw-16x2.bin` | `tta:2*16:o44:r1` | 1659 | `plain/tone-16x2.wav` | 847 | F39214EA |
| `streams/tta-stored.bin` | `tta` | 705 | `plain/text.txt` | 701 | D5AA0321 |
