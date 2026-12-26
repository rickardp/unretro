# FreeArc codec vectors

Packed streams for the codecs specified in [`docs/freearc/entropy.md`](../../docs/freearc/entropy.md) and the files it lists. Each `.bin` file
is one complete stream as the codec writes it, **without** any archive structure.

Origin: made by the codecs of FreeArc 0.67 alpha (32-bit x86 build, run stand-alone) from synthetic data generated for this purpose. The contents carry no
third-party material. Every stream was decoded correctly by the original and by an independent decoder written from the specification notes.

The three `lzp-old-*` streams are data blocks cut from archives that the original FreeArc 0.24 (December 2005) wrote.

- *Method*: the canonical method string. `ppmd` and `lzp` need it to decode; the other streams describe themselves.
- *CRC-32*: of the unpacked data, usual polynomial (`04C11DB7`, reflected, initial value and final XOR all ones, as in ZIP).
- *First bytes*: up to 8 bytes of the unpacked data, hexadecimal.

## Vectors

| File (`.bin`) | Method | Packed | Input | Output size | CRC-32 | First bytes | Exercises |
|---|---|--:|---|--:|---|---|---|
| `ppmd-abra` | `ppmd:4:1mb` | 12 | abra | 11 | `17eaf9b7` | `6162726163616461` | traced in `ppmd.md` |
| `ppmd-empty` | `ppmd:10:48mb` | 5 | empty | 0 | `00000000` | | end marker only |
| `ppmd-default` | `ppmd:10:48mb` | 2,952 | text12k | 12,000 | `043f08db` | `69796d666c667920` | default parameters, memory never full |
| `ppmd-mixed` | `ppmd:6:1mb` | 3,092 | mix16k | 16,000 | `078223e6` | `6d6f64736f706c6d` | order 6, memory never full |
| `ppmd-restart` | `ppmd:5:12kb` | 3,213 | mix9k | 9,000 | `aa018af4` | `6d6f64736f706c6d` | 10 restarts |
| `ppmd-restart-tiny` | `ppmd:2:2kb` | 4,964 | text6k | 6,000 | `e9d3cd30` | `69796d666c667920` | order 2, smallest memory, 132 restarts |
| `ppmd-cutoff` | `ppmd:5:40kb:r` | 3,604 | mix16k | 16,000 | `078223e6` | `6d6f64736f706c6d` | 5 cut-offs |
| `ppmd-cutoff-deep` | `ppmd:64:30kb:r` | 4,850 | mix16k | 16,000 | `078223e6` | `6d6f64736f706c6d` | order 64, 27 cut-offs |
| `ppmd-cutoff-tiny` | `ppmd:12:3000b:r` | 6,852 | text12k | 12,000 | `043f08db` | `69796d666c667920` | memory not a multiple of 12 or 1,024; 157 cut-offs |
| `ppmd-freeze` | `ppmd:6:40kb:r2` | 4,422 | mix16k | 16,000 | `078223e6` | `6d6f64736f706c6d` | freeze, then 279 failures while frozen |
| `ppmd-freeze-deep` | `ppmd:24:20kb:r2` | 3,941 | text12k | 12,000 | `043f08db` | `69796d666c667920` | freeze, order 24 |
| `tor-abra-byte` | `tor:1:1mb` | 31 | abra | 11 | `17eaf9b7` | `6162726163616461` |  |
| `tor-abra-bit` | `tor:2:2mb` | 27 | abra | 11 | `17eaf9b7` | `6162726163616461` |  |
| `tor-abra-huf` | `tor:3:4mb` | 29 | abra | 11 | `17eaf9b7` | `6162726163616461` |  |
| `tor-abra-ari` | `tor:16mb` | 33 | abra | 11 | `17eaf9b7` | `6162726163616461` |  |
| `tor-byte` | `tor:1:1mb` | 5,100 | mix16k | 16,000 | `078223e6` | `6d6f64736f706c6d` |  |
| `tor-byte-min2` | `tor:7:64kb:c1` | 2,247 | mix9k | 9,000 | `aa018af4` | `6d6f64736f706c6d` | minimum length 2 |
| `tor-byte-far` | `tor:1:20mb` | 2,456 | far | 17,003,000 | `bc75017a` | `c178bc9a051065ab` | distance above 2^24, long length; 17 MB output |
| `tor-byte-mid` | `tor:1:1mb` | 2,448 | mid | 304,500 | `3434fd3f` | `4c40cd6613717782` | long length and distance |
| `tor-bit` | `tor:2:2mb` | 4,545 | mix16k | 16,000 | `078223e6` | `6d6f64736f706c6d` |  |
| `tor-bit-min2` | `tor:7:64kb:c2` | 2,011 | mix9k | 9,000 | `aa018af4` | `6d6f64736f706c6d` | minimum length 2 |
| `tor-huf` | `tor:3:4mb` | 4,950 | text12k | 12,000 | `043f08db` | `69796d666c667920` |  |
| `tor-huf-min2` | `tor:64kb:c3` | 4,041 | mix16k | 16,000 | `078223e6` | `6d6f64736f706c6d` | minimum length 2 |
| `tor-huf-tables` | `tor:64kb:c3` | 3,011 | tables | 5,402 | `7b1cc54b` | `72206c7464656d64` | two tables, N = 4 (699 rows) and 2 (899 rows) |
| `tor-huf-tables-min4` | `tor:3:4mb` | 3,602 | tables | 5,402 | `7b1cc54b` | `72206c7464656d64` | two tables, N = 4 (699 and 449 rows) |
| `tor-ari` | `tor:64kb` | 4,102 | mix16k | 16,000 | `078223e6` | `6d6f64736f706c6d` |  |
| `tor-ari-tables` | `tor:7:64kb` | 3,040 | tables | 5,402 | `7b1cc54b` | `72206c7464656d64` | tables as in `tor-huf-tables` |
| `tor-ari-optimal` | `tor:11:64kb` | 4,721 | text12k | 12,000 | `043f08db` | `69796d666c667920` | optimal parser |
| `tor-ari-mid` | `tor:1mb` | 2,295 | mid | 304,500 | `3434fd3f` | `4c40cd6613717782` | long length and distance |
| `grzip-tiny` | `grzip:8mb:m1:l32:h15` | 54 | tiny | 26 | `f5037628` | `3031323334353637` | stored block |
| `grzip-m1` | `grzip:8mb:m1:l32:h15` | 3,233 | text12k | 12,000 | `043f08db` | `69796d666c667920` | BWT + WFC |
| `grzip-m1-strong` | `grzip:8mb:m1:l:s` | 3,233 | text12k | 12,000 | `043f08db` | `69796d666c667920` | strong BWT + WFC, no LZP |
| `grzip-m2` | `grzip:8mb:m2:l32:h15` | 3,493 | mix16k | 16,000 | `078223e6` | `6d6f64736f706c6d` | BWT + MTF |
| `grzip-m3` | `grzip:8mb:m3:l` | 3,295 | text12k | 12,000 | `043f08db` | `69796d666c667920` | ST4 + WFC, no LZP |
| `grzip-m4` | `grzip:8mb:m4:l20:h12` | 3,507 | mix16k | 16,000 | `078223e6` | `6d6f64736f706c6d` | ST4 + MTF + LZP |
| `grzip-short` | `grzip:8mb:m1:l32:h15` | 492 | text900 | 900 | `c150091f` | `69796d666c667920` | below 1,024 bytes, so ST4 |
| `grzip-rec1` | `grzip:8mb:m1:l:d` | 2,764 | rec1 | 4,000 | `b704816e` | `20086e2d79236f05` | record mode 1 |
| `grzip-rec2` | `grzip:8mb:m2:l:d` | 1,823 | rec2 | 5,202 | `ea75cf83` | `6581000763840008` | record mode 2, one nested block with a strong index |
| `grzip-rec3` | `grzip:8mb:m1:l32:h15:d` | 3,680 | rec3 | 6,001 | `c11d6155` | `3d75d6741774d073` | record mode 3, odd size |
| `grzip-rec4` | `grzip:8mb:m4:l32:h15:d` | 3,059 | rec4 | 6,403 | `854dd37f` | `cb1b0040d0240040` | record mode 4, nested LZP-only blocks |
| `grzip-incompressible` | `grzip:8mb:m1:l32:h15` | 4,028 | incomp | 4,000 | `40b1ed36` | `a142be0ce144b3fb` | stored block |
| `grzip-lzp-stored` | `grzip:8mb:m1:l32:h15` | 4,043 | lzpstore | 6,500 | `4924d489` | `a142be0ce144b3fb` | mode −1 with LZP |
| `grzip-flags` | `grzip:8mb:m2:l32:h15` | 904 | flags | 15,828 | `470892fe` | `f3f3b568656c6c6f` | LZP escapes |
| `grzip-runs` | `grzip:8mb:m1:l` | 766 | runs | 99,362 | `6077b2a9` | `c8c8c8c8c8c8c8c8` | long runs, strong index chosen by the encoder |
| `grzip-blocks` | `grzip:8kb:m1:l32:h15` | 8,186 | adapt | 17,700 | `140b497f` | `69796d666c667920` | three blocks |
| `lzp-stored` | `lzp:8mb:64:h18` | 4,004 | incomp | 4,000 | `40b1ed36` | `a142be0ce144b3fb` | stored block |
| `lzp-text` | `lzp:64kb:5:h12` | 5,388 | text6k | 6,000 | `e9d3cd30` | `69796d666c667920` | short matches |
| `lzp-escapes` | `lzp:1mb:8:h8` | 3,224 | flags | 15,828 | `470892fe` | `f3f3b568656c6c6f` | literal `B5`, small table |
| `lzp-barrier` | `lzp:1mb:33:h10:d1kb:s5` | 8,075 | mix16k | 16,000 | `078223e6` | `6d6f64736f706c6d` | barrier and short minimum in use |
| `lzp-runs` | `lzp:1mb:20:h6` | 3,234 | runs | 99,362 | `6077b2a9` | `c8c8c8c8c8c8c8c8` | long lengths, table updates inside matches |
| `lzp-far` | `lzp:1mb:16:h7` | 5,693 | mid | 304,500 | `3434fd3f` | `4c40cd6613717782` | distance far above the table size (interval grows) |
| `lzp-blocks` | `lzp:4kb:10:h11` | 4,708 | mix9k | 9,000 | `aa018af4` | `6d6f64736f706c6d` | three blocks |
| `lzp-old-text` | `lzp:6000b:l3:h7` | 5,147 | words | 6,000 | `325e103f` | `50696e6520796172` | small table, short matches |
| `lzp-old-runs` | `lzp:18865b:l4:h13` | 630 | steps | 18,865 | `73b9bd6c` | `7171717171717171` | lengths around 254, table updates inside matches |
| `lzp-old-escape` | `lzp:605b:l4:h13` | 37 | escape4 | 605 | `819ae62e` | `61626364b5303132` | `B5` as the fifth byte |
| `tta-stereo16` | `tta:2*16` | 2,642 | pcm16s | 6,003 | `5eaaa10d` | `6603c702cd033903` | level 3 |
| `tta-stereo16-m1` | `tta:m1:2*16` | 2,706 | pcm16s | 6,003 | `5eaaa10d` | `6603c702cd033903` | level 1 |
| `tta-mono8` | `tta:m2:1*8` | 1,457 | pcm8m | 5,000 | `588a337b` | `9095999ca0a1a4a5` | level 2 |
| `tta-triple24` | `tta:3*24:o7` | 4,501 | pcm24t | 8,108 | `79b4b780` | `484452484452216b` | level 3, plain prefix |
| `tta-float` | `tta:2*32f` | 2,932 | float2 | 4,000 | `5d8da1c5` | `859b443e74964d3e` | level 3, floating point |
| `tta-float-m1` | `tta:m1:2*32f` | 2,929 | float2 | 4,000 | `5d8da1c5` | `859b443e74964d3e` | level 1, floating point |
| `tta-escape` | `tta:1*16` | 2,881 | spiky | 6,000 | `eed2a581` | `0000000000000000` | escape for long unary codes |
| `tta-raw` | `tta:1*8:r1` | 3,612 | pcm900 | 900 | `0c2af1c9` | `9095999ca0a1a4a5` | filtered, not packed |
| `tta-stored` | `tta` | 4,004 | incomp | 4,000 | `40b1ed36` | `a142be0ce144b3fb` | level 0 |
| `tta-block-stored` | `tta:m2:1*16` | 4,016 | incomp | 4,000 | `40b1ed36` | `a142be0ce144b3fb` | block with Z = 0 |
| `tor-huf-rebuild` | `tor:3:4mb` | 6,384 | skew | 8,600 | `bbda8ba1` | `0f06000701030311` | two rebuilds, decay between them |
| `tor-ari-rescale` | `tor:64kb` | 7,232 | skew | 8,600 | `bbda8ba1` | `0f06000701030311` | two rescales after the initial one |

## Inputs

| Name | Contents |
|---|---|
| abra | the text `abracadabra` |
| empty | no data |
| text12k | 12,000 bytes of word-like lower-case text with spaces, commas, periods and line feeds |
| mix16k | 16,000 bytes alternating text, random bytes, byte runs and copies of earlier parts |
| mix9k | first 9,000 bytes of `mix16k` |
| text6k | first 6,000 bytes of `text12k` |
| far | 1,500 random bytes, 17,000,000 zero bytes, the 1,500 random bytes again |
| mid | 1,500 random bytes, 300,000 zero bytes, 1,000 of the random bytes, 500 bytes text, the 1,500 random bytes |
| tables | 300 bytes text, 700 ascending 32-bit numbers, 200 bytes text, 900 ascending 16-bit numbers, one byte `07`, 301 bytes text |
| tiny | the text `0123456789abcdef0123456789` |
| text900 | first 900 bytes of `text12k` |
| rec1 | 2,000 records of a text byte and a random byte below 48 |
| rec2 | 1,300 records of 4 bytes with different statistics, then `zz` |
| rec3 | 3,000 16-bit numbers in a random walk, then `q` |
| rec4 | 1,600 32-bit numbers rising at random, then `qrs` |
| incomp | 4,000 random bytes |
| lzpstore | `incomp`, then its bytes 500 to 2,999 again |
| flags | 1,500 random picks from short strings of `B5`, `F2`, `F3`, `FF`, `0C` and repeated text |
| runs | 500 runs of six byte values, average length 200 |
| adapt | 5,000 bytes text, 700 random bytes, 3,000 32-bit numbers in steps of 77 |
| pcm16s | 1,500 frames of two noisy 16-bit tones, then `xyz` |
| pcm8m | 5,000 unsigned 8-bit samples of a noisy tone |
| pcm24t | `HDRHDR!`, 900 frames of three 24-bit tones, `!` |
| float2 | 500 frames of two 32-bit floating point tones |
| spiky | 3,000 16-bit samples, almost all 0 with rare full-scale values |
| words | 6,000 bytes of sentences made of 26 words |
| steps | for each n from 230 to 299: n times `q`, two bytes depending on n, `xyz` |
| escape4 | `abcd`, the byte `B5`, then 30 times `0123456789qwertyuiop` |
| pcm900 | first 900 bytes of `pcm8m` |
| skew | 8,600 random bytes with an exponential distribution |
