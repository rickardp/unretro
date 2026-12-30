# Inno Setup fixtures

Every file here is written by `make.py` from generated contents. It follows
`docs/inno/` and uses only the Python standard library (`zlib`, `bz2`, `lzma`).
No byte comes from the Inno Setup compiler or a real installer: the programs are
inert stubs that hold the offset table, and cannot be run.

    python3 make.py OUTPUT_DIRECTORY

`manifest.tsv` lists what a reader has to deliver: path, size, FNV-1a 64 hash and
compression method of each member, or `-` for a fixture that yields only a
diagnostic. The values are those of the generated contents. innoextract 1.9
extracts the same contents (compared by SHA-256) from `lzma-4.2.6.exe`,
`lzma2-5.6.0-unicode.exe`, `win16-1.2.10.exe` and, with its slices renamed to
`slices-1.2.10-1.bin` and so on, `slices-1.2.10.exe`; it leaves out the
uninstaller of the last two. It stops at the damaged file of `bzip2-3.0.5.exe` and does
not support the other versions.

All members have the time 2004-02-29 12:34:56.

| Fixture | Covers |
|---|---|
| `zlib-1.2.5.exe` | Records with a size prefix, license text, stored uninstaller, two files with one path, slice header inside the program |
| `win16-1.2.10.exe` | The 16-bit variant |
| `slices-1.2.10.exe`, `.1` to `.3` | Chunks over several slices, named with a number, second block stored |
| `bzip2-3.0.5.exe` | bzip2 and zlib by the flag of the location, one damaged chunk, `{code:...}` and `{{` in a path |
| `lzma-4.2.6.exe`, `-1.bin` to `-4.bin` | LZMA, solid chunk over several slices, MD5, first form of the call filter, Cyrillic path in code page 1251 |
| `lzma2-5.6.0-unicode.exe` | LZMA2, SHA-1, Unicode, offset table in a PE resource, last form of the call filter over more than one block, an identifier (5.5.7) used for two layouts, an empty file |
| `external-7.2.0-0.bin`, `-1a.bin`, `-1b.bin`, `-2a.bin` | Setup header in a file of its own, lettered slices, stored and LZMA2 chunks, SHA-256, one encrypted chunk |
| `zstd-7.2.0.exe` | Zstandard, which is not supported |
| `is/`, `i108/`, `i109/` | The three layouts before 1.12 |
