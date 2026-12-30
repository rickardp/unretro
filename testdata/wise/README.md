# Synthetic Wise installer fixtures

All file contents are generated: numbered lines of made-up words and pseudo-random bytes. The programs consist of headers and filler and cannot run. The files were laid out by a throw-away Python script that follows `docs/wise/README.md` and compresses with zlib; the script is not part of this repository.

`manifest.tsv` has one row per listed file: installer, path, size, FNV-1a 64 hash, method, and the modification time in seconds since 1970 without a time zone (`-` for none). Sizes and hashes are those of the script's source data, not of anything this crate decoded.

| File | Covers |
|---|---|
| `formNN-X.exe` | header form of NN bytes with script layout X, in NE and PE programs: every record type of the layout, dialogs, bitmaps and `F31` calls, a file outside the installer, one member under two paths, two files with one path, a stray byte before a CRC-32, a name outside ASCII, an empty file, a date with zero fields. D, K and N have three languages, J has a password |
| `zip-mode.exe` | members with ZIP local headers, one of them stored, and a central directory record behind them |
| `set.exe`, `set.w02`, `set.w03` | a set in three parts, cut inside a CRC-32 |
| `web.exe` | a web installer: one contained file and three to be downloaded |
| `patch.exe` | a patch that holds the new file, and one with (meaningless) instructions |
| `damaged.exe` | a wrong CRC-32 in the second of three files |
| `unknown-op.exe` | a script that ends with an unknown record type |
| `signed.exe` | an installer as a resource of another program |
| `package.exe` | Wise for Windows Installer; the database is only a signature and text |
