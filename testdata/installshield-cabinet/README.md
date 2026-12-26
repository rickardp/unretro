# Synthetic InstallShield cabinet fixtures

All file contents are generated: numbered lines of made-up words, xorshift bytes, empty files. No byte comes from a real cabinet. No InstallShield tool was available, so the sets were laid out by a throw-away Python script that follows `docs/installshield/cabinet.md`, with the deflate data from Python's `zlib` and the MD5s from `hashlib`. The script is not part of this repository. Real sets are checked in the sample repository, `corpus/installshield/cabinet/`.

`MANIFEST.tsv` has one row per listed member: set, path, size and CRC-32. Sizes and CRC-32s are those of the script's source data, not of anything this crate decoded.

| Set | Version word | Files | Covers |
|---|---|---|---|
| `v50` | 0x01000004 | `DATA1.CAB` to `DATA3.CAB` | file list inside volume 1; upper-case names; sync-marker data (`sync.txt`, `marker.bin`) next to chunked data (`chunks.txt`); `split.txt` in all three volumes, with no bytes in the first; an empty member; an invalid record with a junk name offset |
| `v52` | 0x01005201 | `data1.hdr`, `data1.cab`, `data2.cab` | `plain.txt` has the obfuscation flag but is plain; an uncompressed member; a Windows-1252 name; `boundary.txt` split exactly between two chunks; an external file, which is not listed |
| `v6` | 0x0100600C | `data1.hdr`, `data1.cab` to `data4.cab` | `long.txt` of three chunks; obfuscated members, compressed and not; `spread.txt` obfuscated and split inside the first chunk length; `cut.bin` uncompressed and split; `copy.txt` and `copy2.txt`, links to `spread.txt` from another volume; a group name with `/` and `\` |
| `v17` | 0x040006A4 | `data1.hdr`, `data1.cab` | UTF-16 names, Cyrillic and Japanese; an obfuscated member |

Member times are 1999-03-14 12:34:56.
