# NSIS fixtures

Installers of generated files, built for this test with `makensis` 3.11-1 of the Debian
package `nsis`. No byte comes from a real-world installer. The programs in front of the data
are stubs of NSIS, which is under the zlib/libpng licence.

To keep the files small, the stub is replaced by 1,024 bytes, `MZ` and zeros, in all but
`uninstaller.exe`, and the CRC-32 at the end computed anew. Those files cannot run.

`manifest.tsv` holds what a reader has to produce: path, size and FNV-1a 64 hash. Sizes and
hashes are those of the files given to `makensis`, and for `uninstall.exe` those of the
uninstaller that `makensis` passed to a `!uninstfinalize` command. 7-Zip 26.01 lists the same
paths, sizes and times for all but `amd64.exe`, which it does not open without its stub, and
unpacks the same `uninstall.exe` from `uninstaller.exe`.

## Files

| File | Data | Strings |
|---|---|---|
| `zlib.exe`, `zlib-solid.exe` | deflate | UTF-16 |
| `bzip2.exe` | bzip2 | UTF-16 |
| `bzip2-solid.exe` | bzip2 | 8-bit |
| `lzma.exe` | LZMA | 8-bit |
| `lzma-solid.exe` | LZMA | UTF-16 |
| `amd64.exe` | LZMA; 64-bit block table | UTF-16 |
| `stored.exe` | not compressed; no checksum (`CRCCheck off`) | 8-bit |
| `uninstaller.exe` | LZMA, solid; an uninstaller to be put together from the stub | 8-bit |
| `uninstaller-given.exe` | LZMA, solid; a complete uninstaller, as after signing it | 8-bit |

## Contents

Each has 3,000 bytes of numbered lines of made-up words (`readme.txt`, and again under
another name), 1,500 pseudo-random bytes, 20,000 zeros, an empty file and some short ones. The
script sets output folders below `$INSTDIR` and to `$SMPROGRAMS\Fixture $$`, gives two
files a name with `/oname`, one of them in `$TEMP`, and has two files with the path `two.txt`.
Times are 14 March, 12:34:56 UTC, of 2001 to 2009 in the order of the script, and
2001-09-09 01:46:40 UTC for the file with the longest name.

Older versions are covered by the unit tests, which build installers of every layout.
