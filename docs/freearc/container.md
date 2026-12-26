# FreeArc container: specification

Blocks, directory, method strings, SFX, encryption recognition and recovery records of
`ArC\x01` archives, for every version from 0.24 to 0.67. The filters are in
[`filters.md`](filters.md); PPMd, Tornado, GRZip and LZP are in `entropy.md`. Statements here
replace the ASSUMED ones of [`README.md`](README.md) where they differ (section 14).

## 1. Provenance and labels

Written by the specification side of a clean-room process, in prose, from

- the FreeArc sources (Bulat Ziganshin, GPL), used as the *reference implementation*: the
  0.67 alpha tree (github.com/M-Gonzalo/FreeArc, commit e6ea6f4), the project's Subversion
  history of January to October 2009 (github.com/svn2github/freearc, 298ae5f), and two forks
  of the C++ unpacker (github.com/xredor/unarc, adc333d; github.com/despawnerer/freearc,
  b070df9);
- the author's format notes (github.com/Bulat-Ziganshin/FA, d56aeb4: `FreeArc-archive-format.md`,
  `How-to-improve-the-archive-format.md`, `Recovery-record.md`, `Compression-algorithms.md` and
  the FA 0.11 pages);
- black-box runs, without network, of the original Linux programs of 0.40, 0.51, 0.60 and
  FreeArc'Next 0.11, and of the 0.67 codec library built from source;
- the specimens in the project's corpus (headers 0.3.9 to 0.6.7);
- later, archives made by the original Windows programs of 0.24 (December 2005), 0.36 and 0.67
  (builds of November 2011, December 2012, November 2013 and March 2014), run without network.
  What they add is in section 15, from their output alone.

Implementers use only these documents. There is no program code in them.

| Label | Meaning |
|---|---|
| **SOURCE** | Read in the reference implementation. |
| **TESTED** | Confirmed with archives made by an original program, checked with an independent decoder written from this text. |
| **DECISION** | A choice of this specification, not a fact about the format. |
| **ASSUMED** | Not confirmed. |

Unlabelled statements are SOURCE and TESTED.

## 2. Primitive encodings

All fixed-width integers are little-endian. Four composite forms are used in control blocks.

**Number.** Count the low 1 bits of the first byte, up to the first 0 bit: that is the
number of further bytes. Take all bytes as one little-endian integer and drop the low
(count + 1) bits.

| First byte (binary) | Total bytes | Value bits | Largest value |
|---|---|---|---|
| `xxxxxxx0` | 1 | 7 | 2^7 - 1 |
| `xxxxxx01` | 2 | 14 | 2^14 - 1 |
| `xxxxx011` | 3 | 21 | 2^21 - 1 |
| `xxxx0111` | 4 | 28 | 2^28 - 1 |
| `xxx01111` | 5 | 35 | 2^35 - 1 |
| `xx011111` | 6 | 42 | 2^42 - 1 |
| `x0111111` | 7 | 49 | 2^49 - 1 |
| `01111111` | 8 | 56 | 2^56 - 1 |
| `11111111` | 9 | 64 | the 8 bytes after the first, as a plain 64-bit integer |

Writers use the shortest form; readers accept any (SOURCE). All nine lengths are TESTED up to
2^62. Examples:

| Bytes | Value |
|---|---|
| `00` | 0 |
| `10` | 8 |
| `FE` | 127 |
| `01 02` | 128 |
| `F9 27` | 2558 |
| `03 00 02` | 16384 |
| `FF 00 00 00 00 00 00 00 40` | 2^62 |

**String.** UTF-8 bytes ended by one zero byte. **Flag.** One byte, 0 or 1. **Checksum and
time.** 32 bits.

A *column* is one field for all records, written one record after the other, before the next
field starts.

**Checksum.** The CRC-32 of PKZIP (reflected polynomial `EDB88320`, initial value and final
XOR all ones). All official versions use it. The specimen of `README.md` with another
polynomial comes from a modified program; keep that reader behaviour.

## 3. Blocks

| Type | Block | Contents | Has a descriptor |
|---|---|---|---|
| 0 | descriptor | never appears as a type in a file | - |
| 1 | header | section 4 | yes |
| 2 | data (solid block) | file contents through a method chain | no: described only by the directory |
| 3 | directory | section 6 | yes |
| 4 | footer | section 5 | yes |
| 5 | recovery | section 11 | yes |
| 6 to 8 | reserved, never written | | |

An ordinary archive is header, then for each directory its data blocks followed by the
directory block, then the footer. A *control block* (types 1, 3, 4, 5) is followed directly by
its **descriptor**:

| Field | Encoding |
|---|---|
| Signature `41 72 43 01` | 4 bytes |
| Block type | number |
| Method | string |
| Original size | number |
| Compressed size | number |
| Checksum of the original contents | 32 bits |
| Checksum of all descriptor bytes before this field | 32 bits |

The descriptor has no length field: its fields delimit it. The block's stored bytes start
*compressed size* bytes before the descriptor's signature. The size limit of a descriptor is
4096 bytes (SOURCE).

Early versions also wrote a descriptor after each solid block (the author's notes); 0.24 and later do
not (TESTED). DECISION: nothing depends on it, because data blocks are located by offset.

Header, recovery blocks and all descriptors are always stored and never encrypted. Directory
and footer use the *directory method*, by default a small LZMA; with `-dm0` it is `storing`.

## 4. Header block

Eight bytes: the signature `41 72 43 01` and four version bytes `00 00 major minor`. Its
method is `storing`, its original and compressed size are 8. Header and descriptor together
take 31 bytes.

| Version bytes | Written by |
|---|---|
| `00 00 02 05` | 0.24 and 0.36 |
| `00 00 03 09` | 0.40 pre-releases (also the empty archive shipped with 0.40) |
| `00 00 04 00` | 0.40, early 0.50 alpha |
| `00 00 04 09` | 0.50 alpha |
| `00 00 05 01`, `00 00 05 02` | 0.51 and its successors |
| `00 00 05 09` | 0.60 release candidates |
| `00 00 06 00`, `00 00 06 01`, `00 00 06 06`, `00 00 06 07` | 0.60, 0.61, 0.666, 0.67 |

No reader checks the version, and **the version does not select any layout**. When an archive
is modified, the header of the program that modified it is written, but old data blocks are
copied unchanged. DECISION: never reject an archive by its version bytes; show them.

## 5. Finding and reading the footer

1. Take the last 4096 bytes of the file (all of it if shorter).
2. Search them **backwards** for the signature. The candidate must parse as a descriptor and
   its last checksum must match. If not, continue the search towards the start.
3. The last valid descriptor must have type 4.

The reference requires the descriptor to end exactly at the end of the file and fails with
"corrupted" when bytes follow (TESTED). DECISION: accept trailing bytes, since the descriptor
delimits itself; report them. DECISION: if the 4096 bytes hold no valid descriptor, the file is
not a FreeArc archive or is damaged; an optional repair mode may search the whole file for
descriptors of type 3 (each directory is usable on its own, because its offsets are relative
to itself).

Decoded footer contents:

| Field | Encoding |
|---|---|
| Number of control blocks | number |
| For each block, one full record after the other: | |
| - type | number |
| - method | string |
| - distance from the start of that block to the start of the footer block | number |
| - original size | number |
| - compressed size | number |
| - checksum of the original contents | 32 bits |
| Locked | flag; 1 means the archive must not be changed |
| Old comment: number of characters n | number |
| Old comment: n characters | n × 32 bits, one Unicode code point each |
| Recovery setting | string |
| Comment: length in bytes | number |
| Comment | that many UTF-8 bytes, no terminator |

These records are **not** columns, unlike the directory. The list has the header, directory
and recovery blocks in file order, not the footer itself. Data blocks are not listed.

Differences between versions, all TESTED:

- Up to 0.40 (and the 0.50 alpha of June 2008) the comment is the *old comment*; the contents
  end after the recovery setting.
- From 0.50 on the old comment count is 0 and the comment is the last field.
- 0.24 footers end after the old comment (TESTED).

So after the old comment and again after the recovery setting, test whether the contents are
exhausted; missing fields are empty. Ignore bytes after the comment. If both comments exist,
use the new one (DECISION).

The recovery setting is the option text that made the recovery record (`1%`, `10%`, `1*512`,
`0*4096`, `10%;512`), empty without one. It is only information.

An archive with a recovery record contains **two** footers: the one written before the
recovery blocks were added, and the final one. Use only the last.

## 6. Directory block

There may be several (more than 100,000 files, or an archive that was appended to). Process
them in footer order and concatenate their file lists. Contents, all as columns:

| No. | Field | Count | Encoding |
|---|---|---|---|
| 1 | number of data blocks B | 1 | number |
| 2 | files in the block | B | numbers |
| 3 | method | B | strings |
| 4 | distance from the start of the data block to the start of **this directory block** | B | numbers |
| 5 | compressed size | B | numbers |
| 6 | number of folder names D | 1 | number |
| 7 | folder name | D | strings |
| 8 | file name without folder | F | strings |
| 9 | index of the folder name, from 0 | F | numbers |
| 10 | size | F | numbers |
| 11 | modification time, Unix seconds | F | 32 bits each |
| 12 | is a folder | F | flags |
| 13 | checksum of the contents | F | 32 bits each |
| 14 | optional fields | | see below |

F is the sum of column 2.

- **Optional fields.** Designed as records of tag (number), mandatory (flag), size (number)
  and data, ended by tag 0. No version writes any; every file ends with the single byte `00`.
  Later readers ignore everything after column 13. DECISION: ignore it too.
- **Original size of a data block** is not stored: it is the sum of its files' sizes.
- **Files in a data block** are concatenated in directory order. A file starts at the sum of
  the sizes of the files before it in the same block.
- **Compressed size 0** occurs for blocks of folders and empty files and for blocks without
  data (section 7.4). Several blocks may share a position.
- **Paths** use `/`. A name's path is folder name, `/`, file name; with an empty folder name
  it is the file name alone. A folder entry is a file record with flag 1, size 0 and checksum
  0; usually all folders sit in the first block, with method `storing`. Folders that are only
  implied by a file path need not have an entry. Folder names made with some path options
  start with `.` or `..` (`./sub`): drop `.` parts; treat `..` as unsafe.
- **Times** are 32-bit seconds since 1970, UTC. With `--nodates` all are a fixed minimum.
- **Not stored:** file attributes, owners, links, creation times.
- **Checksum 0 with a non-zero size** in a `fake` block is not a real checksum.

### 6.1 Method strings in the directory

A recorded method is the program's canonical text of what was really used, after memory
limits and after the dictionaries were reduced to the size of the data. All aliases and
levels (`4x`, `max`, `$text`) are expanded before that and never appear. Buffering steps
(`tempfile`) are removed. In 0.67 parameters that do not matter to a decoder are dropped too.

## 7. Method strings

### 7.1 Grammar

`+` (in 0.24 `,`) joins links in the order they were applied, so a decoder runs the **last** link first.
`:` separates a link's name from its parameters. Names are lower case. Limits (SOURCE): 100
links, 200 parameters, 512 characters a link, 2048 characters in all.

Parameter forms:

| Form | Examples |
|---|---|
| Letters followed by an integer | `mc16`, `lc3`, `c2` |
| Integer alone: the method's main numeric parameter | `32` in `lzma` |
| Memory size, bare or after a letter | `96mb`, `h64kb`, `512b`, `b7mb`, `d1m` |
| Percentage | `80%` |
| Word | `normal`, `bt4`, `a` |

A memory size is digits and a unit whose **first letter** counts: `b` bytes, `k` 2^10, `m`
2^20, `g` 2^30; `^` makes it that power of two. Canonical strings always write `b`, `kb`, `mb`
or `gb`. Some parameters are written in either case or with `=` before the integer on the
command line only.

DECISION: a parameter that this document calls irrelevant to decoding, or that is unknown, is
ignored. Only a syntactically broken relevant parameter is an error. An unknown method *name*
is reported as unsupported with its full string.

### 7.2 Names in archives

| Name | Kind | Where |
|---|---|---|
| `storing` | copy | here |
| `lzma` | compressor | filters.md |
| `rep` | long matches | filters.md |
| `dict`, `delta`, `exe`, `dispack070` (0.666: `dispack`), `mm`, `tta` | filters | filters.md |
| `lz4`, in the build of December 2012 `lz4b` | compressor | filters.md |
| `4x4` | framing around one inner method | filters.md |
| `ppmd`, `tor`, `grzip`, `lzp` | compressors | entropy.md |
| `fake`, `crc` | no data stored | 7.4 |
| `aes-…`, `blowfish-…`, `serpent-…`, `twofish-…` | encryption | section 10 |
| anything else, e.g. `pmm`, `srep`, `bmf2`, `ecm`, `precomp04`, `7z`, `lpaq8` | external program or plug-in | filters.md section 13 |

`dispack` and `dispack070` have the same format. DECISION: also accept `bcj` for `exe` and `copy`
for `storing`, which are command-line aliases.

### 7.3 Parameters

Defaults apply when a parameter is absent. "R" marks the ones a decoder needs.

| Method | Canonical form | Defaults |
|---|---|---|
| `lzma` | `lzma:DICT[:hHASH]:MODE[:FINDER]:FAST[:mcN][:pbN][:lcN][:lpN]` | R: DICT 64mb, `pb` 2, `lc` 3, `lp` 0. MODE is fast, normal, max or ultra; FINDER bt2, bt3, bt4, hc4 or ht4 |
| `rep` | `rep:SIZE[:N%][:MINLEN][:cN][:dSIZE][:sN][:hN][:aN]` | SIZE 64mb, but the stream carries it |
| `dict` | `dict:SIZE[:N%][:cN][:lN][:mN][:sN][:rN]`; `p` and `f` are presets | SIZE 64mb: largest decoded record |
| `delta` | `delta[:SIZE][:x]` | SIZE 8mb |
| `exe` | `exe` | none |
| `dispack070` | `dispack070[:SIZE][:x]` | SIZE 8mb |
| `mm` | `mm[:dN][:C*W[f]][:oN][:s][:rN]` | the stream carries what matters |
| `tta` | `tta[:mN][:C*W[f]][:oN][:s][:rN]` | the stream carries what matters |
| `lz4` | `lz4[:cN][:bSIZE][:hSIZE][:N%]`; `hc` means `c2` | R: `b` 1mb |
| `4x4` | `4x4[:tN][:iN][:bSIZE][:rN][:INNER…]` | INNER `tor:3:1mb` |

**Reading `4x4`.** Go through the parameters from the left. A parameter whose first or second
character is a digit belongs to `4x4` (`b64kb`, `t2`, `16mb`, `8`). The first other parameter is
the inner method's name, and everything after it belongs to the inner method. Thus
`4x4:b1kb:lzma:32kb:normal:32` is `4x4` with 1 KiB frames around `lzma:32kb:normal:32`. A `+`
always ends the whole `4x4` link: the inner method cannot be a chain.

**Real examples** from archives: `lzma:13kb:h64mb:normal:32:mc16`,
`lzma:62kb:normal:32:pb1:lc0:lp2`, `rep:35kb+exe+delta+lzma:35kb:max:bt4:128`,
`dict:2kb:80%:l8192:m400:s100+lzp:2kb:90%:65:h11:d1mb:s16+ppmd:8:96mb`, `mm+tta`,
`rep:4kb+tor:3:4kb:h16kb`, `4x4:b1kb:tor:3:13kb:h64kb`.

### 7.4 Blocks without data

`fake` (option `--nodata`) and `crc` (option `--crconly`) blocks have compressed size 0. The
directory lists names, sizes and times; `crc` also has true checksums, `fake` has zeros. List
them; on extraction report "contents not stored in the archive", not a corruption. Files of
size 0 in such a block may be created.

### 7.5 What the standard levels produce

For coverage planning only; the reader never needs it.

| Group | 0.40 | 0.51 to 0.67 |
|---|---|---|
| default, executables | rep, exe, delta, lzma; or tor | the same; "x" methods and 0.67 `ex` levels use 4x4 |
| object files (`$obj`) | without exe | the same |
| `$text` | dict, lzp, ppmd; or grzip | the same; "x": dict, lzma or tor |
| `$bmp` | mm, grzip; or mm, tor | the same |
| `$wav` | tta | the same |
| `$compressed` | (0.51 on) | rep, tor; or storing |
| `$iso`, `$precomp`, `$jpg` | external programs, if installed | the same |

## 8. Self-extracting archives

A self-extracting archive is a program (Windows PE or Linux ELF) followed directly by an
ordinary archive that ends at the end of the file. All offsets count backwards from the footer
or directory, so no adjustment is needed. The program's length is the position of the first
control block in the footer list, the header (type 1).

Do not search forwards for the signature: the Linux stubs contain it as data long before the
archive starts (TESTED: at 5825 while the archive starts at 29260). A normal file signature test
at offset 0 fails for these files; use section 5 for files recognised as executables.

## 9. Volumes

Multi-volume archives do not exist in any version; the author's list of plans mentions them.
An installer that cuts an archive into pieces produces plain byte ranges to be joined.

## 10. Encryption: recognition

Encryption is one or more ordinary links at the **end** of a chain. The link's name has the form
`cipher-bits/mode`:

| Part | Values |
|---|---|
| cipher | `aes`, `blowfish`, `serpent`, `twofish` |
| bits | key size; defaults 256, blowfish 448 |
| mode | `ctr` (default), `cfb` |

Parameters are recognised by their first letter. **Their order differs**: up to 0.60 it is
n, r, s, c, i; in 0.666 it is n, r, i, s, c.

| Parameter | Meaning |
|---|---|
| `nN` | key derivation iterations (default 1000) |
| `rN` | cipher rounds, 0 for the default |
| `sHEX` | salt, as many bytes as the key |
| `cHEX` | check code, 2 bytes |
| `iHEX` | initial vector, one cipher block (16 bytes; blowfish 8) |
| `f` | newer key text handling; not seen in a released version |

Recognition rule: a link whose name, up to the first `-` or `/`, is one of the four ciphers.

Two cases:

- **Data encrypted** (`-p`): directory and footer are readable. Every data block has the link,
  also an empty block of folders (`storing+aes-256/ctr:…`, compressed size 0). List all files, mark
  them encrypted; folders and files of size 0 can still be created.
- **Headers encrypted** (`-hp`): the footer's descriptor is readable and its method ends with
  the cipher link, e.g. `lzma:1mb:normal:bt4:32+aes-256/ctr:n1000:…`. Nothing can be listed.
  Report "encrypted archive". The header block stays readable. It is also possible that only a
  directory block carries the link; then report the same.

With several ciphers (`serpent-256/cfb:…+twofish-256/ctr:…`) each has its own link.
Decrypting is out of scope. (The key comes from PBKDF2 with HMAC-SHA-512 over password and
key file, SOURCE, not tested.)

## 11. Recovery records

Two consecutive type 5 blocks at the end, before the final footer, both `storing`. A reader
skips them. Contents, for information:

- First block: the recovery sectors, each the XOR of a set of archive sectors. May be empty.
- Second block: version string (`0.36`, or `0.39` when there are no recovery sectors), protected
  archive size (number), position of this block (number), number of sector groups (number)
  and for each group sector size and sector count (numbers); then a 32-bit checksum for every
  archive sector and for every recovery sector.

Example, `v051-recovery.arc`: `30 2E 33 36 00` "0.36", `A9 2C` 2858 protected bytes, `0D 35` 3395,
`02` one group, `01 08` 512-byte sectors, `02` one recovery sector, then 6 + 1 checksums.

## 12. Worked example

`testdata/freearc/archives/v051-stored-directory.arc`, 2852 bytes, nothing compressed.

| Offset | Bytes | Meaning |
|---|---|---|
| 0 | `41 72 43 01 00 00 05 01` | header, version 5.1 |
| 8 | `41 72 43 01` | descriptor |
| 12 | `02` | type 1 |
| 13 | `73 74 6F 72 69 6E 67 00` | `storing` |
| 21 | `10 10` | sizes 8 and 8 |
| 23 | `B9 49 3E 45` | checksum of bytes 0 to 7 |
| 27 | `69 8C AE CC` | checksum of bytes 8 to 26 |
| 31 | 2558 bytes | the data block |
| 2589 | 174 bytes | the directory, below |
| 2763 | `41 72 43 01 06` `storing` `B9 02 B9 02 11 64 4E F7 E8 68 7D 84` | descriptor, type 3, sizes 174 |
| 2788 | 41 bytes | the footer, below |
| 2829 | `41 72 43 01 08` `storing` `52 52 DE 58 A3 A1 FA 85 9F 13` | descriptor, type 4, sizes 41 |

Directory (from 2589):

| Bytes | Meaning |
|---|---|
| `04` | 2 data blocks |
| `04 0C` | 2 and 6 files |
| `storing 00 storing 00` | methods |
| `F9 27 F9 27` | both start 2558 before 2589, at 31 |
| `00 F9 27` | compressed sizes 0 and 2558 |
| `04`, `00`, `sub 00` | 2 folder names: empty, `sub` |
| `sub 00 void 00 c.dat 00 b.exe 00 a.txt 00 é.txt 00 zero.txt 00 d.wav 00` | names |
| `00 02 00 00 00 02 02 02` | folder indexes 0 1 0 0 0 1 1 1 |
| `00 00 E5 12 F1 0A 21 03 0A 00 F1 06` | sizes 0 0 1209 700 200 5 0 444 |
| 8 × `72 C2 87 49` | 2009-02-03 04:05:06 |
| `01 01 00 00 00 00 00 00` | the first two are folders |
| 8 × 4 bytes | checksums 0, 0, 944589F7, 7C3D8F43, 7B54CCD2, 98AD42B5, 0, 50351856 |
| `00` | no optional fields |

Footer (from 2788):

| Bytes | Meaning |
|---|---|
| `04` | 2 control blocks |
| `02 storing 00 91 2B 10 10 B9 49 3E 45` | header, 2788 back, 8, 8 |
| `06 storing 00 1D 03 B9 02 B9 02 11 64 4E F7` | directory, 199 back, 174, 174 |
| `00` | not locked |
| `00` | old comment: 0 characters |
| `00` | recovery setting: empty |
| `00` | comment: 0 bytes |

Trailing footer fields of other vectors:

| Archive | Bytes after the last record | Meaning |
|---|---|---|
| `v040-ucs4-comment.arc` | `00 12`, `48 00 00 00` … `E9 00 00 00` `20 00 00 00` `00 F6 01 00`, `00` | 9 code points `Hello é 😀`, no setting, end |
| `v051-comment.arc` | `01 00 00 1C 53 65 …6C 69 6E 65 20 C3 A9` | locked, comment of 14 bytes `Second line é` |
| `v051-recovery.arc` | `00 00 31 2A 35 31 32 00 00` | setting `1*512` |

## 13. Test vectors and safety

`testdata/freearc/README.md` lists the archives with their expected contents.

Required checks (DECISION where the reference lacks them):

- Verify a descriptor's own checksum before using any field, and the checksum of decoded
  control blocks before parsing them.
- Every number is up to 64 bits. Check additions and subtractions: a compressed size larger
  than the descriptor position, an offset larger than the footer or directory position, and
  data blocks reaching beyond the start of their directory block are errors.
- Compare every count with the bytes left before allocating. Each file takes at least 12 bytes
  of columns, each data block at least 4.
- Limit the declared original size of control blocks (DECISION: 256 MiB)
  and stop decoding when it is exceeded. Decoded
  length must equal the declared length.
- Folder indexes must be below D. The sum of file sizes must not overflow.
- `fake` files may declare any size up to 2^64 - 1: never allocate or preallocate for them.
- Names are untrusted: apply the usual rules for absolute paths, drive letters, `..`, back
  slashes and control characters. Non-UTF-8 names: replace the bad bytes, do not fail.
- For each decoded data block the output must be exactly the sum of its file sizes; stop at
  that size. Check each file's checksum.
- Dictionary sizes in method strings can be up to 4 GiB. A window need not be larger than the
  block's output.
- Limits on links and lengths: section 7.1.

### Observed implementation gaps

Not to be imitated: the reference trusts folder indexes, does not compare sizes across blocks,
and refuses files with trailing bytes. The unpacker program reads only the first signature
found backwards.

## 14. FreeArc'Next, and corrections to README.md

**FreeArc'Next** (`fa` 0.11) writes a *different* container, although it uses the same method
strings: no `ArC\x01` signature anywhere, data from offset 0, a table of 64-bit fields at the
end. The files examined end with the 8 bytes `0B 3A F9 85 0C 4F B5 1E` (TESTED on two archives;
whether they are constant is ASSUMED). Out of scope; may be reported as "FreeArc'Next". The proposed
`ArC\x02` format was never implemented.

Corrections to `README.md`:

1. The version field: `00 00 06 07` is 0.67; bytes 3 and 4 are major and minor.
2. The "four zero bytes" ending the footer are locked, old comment count, recovery setting,
   comment length. They are not always four and not always zero.
3. Number lengths 6 to 8 and the `FF` form are confirmed. The usual polynomial is confirmed.
4. LZMA parameters come from the method string; lc, lp, pb may differ from 3, 0, 2.
5. The 32-bit zero before 4x4 frames is a format version, and the byte `01` before an LZ4 block
   is the LZ4 stream version.
6. The zero byte ending the directory is the end of an empty list of optional fields.
7. Self-extracting archives need no offset correction. Volumes do not exist.

## 15. Versions 0.24 and 0.36

Everything here is TESTED with archives those programs wrote.

- The container is the one described above, except for two things in 0.24: links are joined by `,`
  (`exe,lzma:61864b:normal:bt4:32`), and the footer has no recovery setting.
- Both write the version bytes `00 00 02 05`, so these do not tell them apart.
- Directory and footer are packed with `lzma:512kb:normal:bt4:32`. 0.24 puts folders in the first
  block, whatever its method; 0.36 gives them a `storing` block of their own.
- Sizes in method strings are in bytes where they are not whole units: `lzma:61864b:…`.
- `lzp` of 0.24 is another codec: [`lzp.md`](lzp.md) section 3.3. The other codecs of 0.24 (`lzma`,
  `ppmd`, `grzip`, `exe`) and all of 0.36 use the streams of later versions.
- The recovery blocks of 0.36 are those of section 11; 0.24 has none.
- `dict` of 0.36, alone and before `lzma` and `lzp+ppmd`, uses the stream of later versions.
- Not tested: compressed blocks of its `dict:p` settings, which gained nothing on the test texts, and
  versions 0.25, 0.30 to 0.33 and 0.35, of which no copy was found.
  By the program's change log 0.30 brought the new `lzp`, 0.33 `rep`, 0.35 recovery blocks, and 0.36 restored
  compatibility with the archive format of 0.35. It names no version 0.26 to 0.29 or 0.34.

## Clean-room feedback

From the implementation side, settled with the vectors and the corpus:

- Section 5: the rule "the last valid descriptor must have type 4" is not enough for damaged files. If
  an uncompressed archive is stored last in an archive whose own footer is damaged, the inner footer
  is found and all its offsets are consistent. Comparing the position of the listed header with the
  start of the outer archive tells them apart.
- Section 7.3: `4x4` is itself a name with a digit first, so the rule for its parameters would skip a
  nested `4x4` instead of finding it. The name has to be tested first.
- Section 7.4: `fake` files of size 0 have the checksum 0, which is that of no data, so they need no exception.
- Section 6 says to drop `.` parts of folder names. The library keeps `./` for all archive formats and
  replaces `..`; the reader follows the library.
