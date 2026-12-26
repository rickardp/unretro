# Synthetic InstallShield 1 to 3 fixtures

All file contents are generated: numbered lines of made-up words, pseudo-random bytes, empty files. No byte comes from a real archive, except the copyright line that is part of the `_INST*.EX_` signature. The files were laid out by a throw-away Python script that follows `docs/installshield/z-archive.md` and `docs/installshield/dcl-implode.md`; the script is not part of this repository. Real archives are checked in the sample repository, `corpus/installshield/z/`.

`MANIFEST.tsv` has one row per member: archive, path, size, CRC-32 and time. Sizes and CRC-32s are those of the script's source data, not of anything this crate decoded.

| File | Covers |
|---|---|
| `single/PLAIN.Z` | dictionaries of 1, 2 and 4 KiB; coded literals; a stored and an empty file; nested directories; equal names in two directories; files not in directory order; a Windows-1252 and a DOS name |
| `split/DATA.1` to `.4` | volumes of 300 data bytes; one file over all four; a stored file in the last |
| `tscomp/SAMPLE.LI$` | TSComp, style 2, with an empty file |
| `engine/_INST32I.EX_` | the small archive of the setup engine, two members |
