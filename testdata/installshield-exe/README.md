# Synthetic InstallShield installer fixtures

All file contents are generated: numbered lines of made-up words and pseudo-random bytes, or copies of the synthetic sets in `../installshield-cabinet/` and `../installshield-z/`. The programs consist of headers and zeros and cannot run; the signature blocks are zeros behind a genuine-looking header. The files were laid out by a throw-away Python script that follows `docs/installshield/setup-exe.md`; the script is not part of this repository. Real installers are checked in the sample repository, `corpus/installshield/exe/`.

`MANIFEST.tsv` has one row per member: installer, path, size, CRC-32 and storage, followed by the time where the format has one. Sizes and CRC-32s are those of the script's source data, not of anything this crate decoded. cabextract reads the cabinet in `web.exe`.

| File | Covers |
|---|---|
| `table.exe` | `InstallShield` table with flags 0, 2, 6 and FFFFFFFD, with and without zlib; a Windows-1252 name; an empty file |
| `table-debug-signed.exe` | the same behind a debug record, with padding and a signature block after it |
| `stream.exe` | `ISSetupStream` type 3; a name outside ASCII; signature block |
| `stream-type4-x64.exe` | the same as type 4 in a 64-bit program |
| `plain.exe` | plain single-byte table; data that starts with 00 FF; a cabinet set and a split `.Z` set inside |
| `plain-utf16.exe` | plain UTF-16 table |
| `ne-v4.exe` | 16-bit archive, information block version 4 |
| `ne-v6.exe` | version 6; a ZIP-wrapped file, a genuine archive with one entry, a name outside the source path, equal names |
| `web.exe` | PackageForTheWeb with a cabinet and its CRC-32 |
| `web-password.exe` | the same with a password; nothing can be listed |
