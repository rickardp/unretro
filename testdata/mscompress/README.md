# `COMPRESS.EXE` fixtures

Every file here holds generated text and was packed for this test. No byte comes from a
real-world file. The packer is not part of this repository; it follows
`docs/mscompress/README.md`. `debian.txt_` alone was written by an existing program,
`mscompress` of the Debian package `mscompress` 0.4-10.

`manifest.tsv` holds what a reader has to produce: the name, size and FNV-1a 64 hash of the
unpacked file, or `-` for a fixture that yields only a diagnostic. Sizes and hashes were
taken from the output of `deark` 1.7.3-1, which equals the packed text for each of
them. `msexpand` of libmspack 0.12alpha gave the same output for all but `Okumura.da_` and
the split file, which it does not support, and `msexpand` of the Debian package did for the
files with `SZDD` mode `A`. The names follow section 7 of the specification.

## Generated content

A generator keeps a 32-bit state that starts at a seed. For each byte it replaces the state
by state XOR (state shifted left 13), then XOR (state shifted right 17), then XOR (state
shifted left 5), all kept to 32 bits; the byte is the low 8 bits of the state.

`TEXT(seed, n)` has lines numbered from 0: the number in five digits, seven times a space
and a word, then CR LF, cut to n bytes. The low five bits of a generator byte choose the
word: amber basin cedar delta ember fjord glade harbor island jungle kettle lagoon meadow
nectar orchard pebble quarry ripple summit timber upland valley willow xenon yonder zephyr
anchor beacon canyon dynamo engine falcon.

A is `TEXT(0x2545F491, 9000)`, B is `TEXT(0x9E3779B9, 70000)`.

## Files

| Fixture | Contents | Covers |
|---|---|---|
| `LETTER.TX_` | A | `SZDD` mode `A`; recorded `t` becomes `T` |
| `debian.txt_` | A | The same from another packer, no recorded character |
| `Okumura.da_` | A | `SZDD` mode `B`; recorded `T` becomes `t` |
| `spaces.do_` | 700 spaces, `left margin`, 5000 spaces, CR LF | Matches with bytes before the start |
| `empty.tx_` | nothing | Size 0, no data |
| `BASIC.BA$` | A | `SZ` |
| `SPLIT.TX$`, `.TX2`, `.TX3` | B | Split `SZ` file, cut after 8989 and 16988 packed bytes |
| `stored.bi_`, `xor.bi_` | First 600 bytes of A | `KWAJ` methods 0 (with size) and 1 (without) |
| `KLZSS.TX_` | A | `KWAJ` method 2 without size |
| `named.xx_` | A | `KWAJ` method 2 with every header extension |
| `LZH0.TX_` to `LZH3.TX_` | A | `KWAJ` method 3 with all code lengths stored in the way 0 to 3; 1 and 2 with size |
| `LZHMIX.DA_` | 900 generator bytes from seed 7, then the first 900 of A | Method 3 with the ways 3, 2, 1, 2, 1; runs of 32 literals |
| `MSZIP.TX_` | B | `KWAJ` method 4: three blocks with shared history, no size |
| `MSZIPSZ.TX_` | First 32768 bytes of B | Method 4: one full block, name `BLOCK` without extension |
| `cut.tx_` | First 1500 bytes of `LETTER.TX_` | Ends early |
| `mode.tx_` | `LETTER.TX_` with mode `C` | Unknown mode |
| `damaged.tx_` | `MSZIP.TX_` with byte 4000 XOR 55 | Damaged block |
| `LOST.TX2` | First 200 bytes of `SPLIT.TX2` | Later part without the first |
