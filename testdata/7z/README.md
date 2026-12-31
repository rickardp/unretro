# 7z fixtures

Everything here is synthetic. Contents are generated: words from a fixed list, counters, slowly
changing records, pseudo-random bytes and invented machine instructions with calls to a few fixed
targets. No byte comes from a real program or document. `generate.py` makes the archives and both
tables, and checks them:

```
python3 testdata/7z/generate.py WORKDIR           # make and check
python3 testdata/7z/generate.py WORKDIR --check   # only check the files that are here
```

Three kinds of archive:

- Written by 7-Zip 26.01 (`7zz`, arm64 macOS) from files on disk. `method-other-*` comes from
  p7zip 17.05 with the 7-Zip-zstd codecs (`7z`), `method-zstd-libarchive.7z` from bsdtar 3.8.11
  of Homebrew's libarchive.
- Built by the script from the layout in 7-Zip's `DOC/7zFormat.txt`, for what the program does not
  write: `layout-*`, `names-*`, `times-odd`, `times-and-attributes-partial`, `attributes-windows`,
  `filter-*-offset`, `sfx-*`, `junk-after`, `empty-header-without-files`.
- Damaged on purpose: `damaged-*`.

No decoder source was used. A run gives the same bytes again, except for the encrypted archives
(random initialization vectors), `times-all.7z` and
`method-zstd-libarchive.7z` (creation or access times of the moment).

## manifest.tsv

One row per entry, in archive order.

| Column | Meaning |
|---|---|
| `archive` | file name here; for volumes the first one |
| `kind` | `file`, `dir`, `symlink` (contents are the target), `anti` and `anti-dir` (deleted by an update), `empty` (the archive has no entries), `unreadable` (the archive must be refused) |
| `path` | as stored. If it has control characters, backslashes or lone surrogates it is escaped as in JSON |
| `size`, `fnv64` | of the original contents, FNV-1a 64 |
| `mtime`, `ctime`, `atime` | raw FILETIME values (100 ns since 1601), `-` if not stored |
| `attributes` | the raw 32-bit value in hexadecimal, `-` if not stored. With bit 15 set the upper half is the Unix mode |
| `state` | `ok`, `damaged` or `unsupported` |

A `damaged` row has the original size and hash, which a reader cannot reproduce or must report as
wrong (in `damaged-wrong-crc.7z` the data are right and the stored CRC is not). Rows marked `ok` in
the same archive are intact, also behind the damaged file. Directory entries have size 0.

## archives.tsv

Size, the program that reads the archive, whether bsdtar 3.5.3 (libarchive 3.7.4) gives the same
file contents, the password (`-` for none; throwaway ones), the methods as `7zz l -slt` names them
(per block, separated by `|`), and a note.

## How the expected values were checked

Sizes and hashes come from the data before it was packed. For every archive the script compares:

1. `7zz l -slt`: number of entries, size, times, directory and anti flags.
2. `7zz x -so`: every byte of every entry. In damaged archives each file is extracted alone.
3. `bsdtar -xO`: every byte of the plain files. It cannot read all archives; `archives.tsv` says which.

For archives that 7-Zip wrote, paths, times, CRCs and attributes are read from the header by the
script itself. In `filter-*-copy.7z` the packed stream is the filtered data, and the script makes
sure that it differs from the original. The two `*-restart.7z` archives differ from the same input
packed with more memory, so the PPMd model did run out.

Not covered, because the program refuses them: PPMd memory below 64 KiB and orders above 32. An
encoded header inside an encoded header is refused by 7-Zip and bsdtar, so there is none here.

## Notes

- `split.7z.*` and `split-tiny.7z.*` are plain cuts of one archive.
- `sfx-pe-decoy.exe` has the six signature bytes inside the stub. Real 7-Zip SFX modules have them too.
- `damaged-start-header-zero.7z` has only zeros after the version. 7-Zip looks for the header at the
  end of the file and reads everything.
- `nested.7z` holds `inner.7z` (a copy of the archive in `junk-after.7z`) and `sub/inner.tar`.
- `names-hostile.7z` has names such as `../up.txt`, `/absolute.txt`, an empty name and lone
  surrogates; `symlinks.7z` has links that point outside. Do not extract them with a tool you do not trust.
- `layout-dictionary-1g.7z` and `layout-ppmd-memory-1g.7z` ask for 1 GiB for a few bytes.
