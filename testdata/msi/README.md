# Synthetic Windows Installer fixtures

All contents are generated: numbered lines, byte patterns, and the synthetic set of `../cab/`. The tables were written as text by a throw-away Python script and imported with `msibuild` of msitools 0.106 (libmsi); the cabinets were made with `gcab` 1.6. No code of this crate was involved. Real packages were used for development and are not part of this repository.

`manifest.tsv` has one row for each entry: package, path, size and FNV-1a 64 hash. Sizes and hashes are those of the script's source data; the paths follow from its tables by section 8 of `docs/msi/README.md`. `msiextract` unpacks the files of `package.msi` that are in cabinets with the same contents. It gives some of them other paths, as described in section 12 there, and keeps only one of two files with equal paths. It cannot read the other packages.

| File | Covers |
|---|---|
| `package.msi` | Code page 1252. Two cabinets in streams and `extra.cab` beside it, which the `Media` table spells `EXTRA.cab`; `loose file.txt`, stored without a cabinet, and one such file that is missing. Short and long names, source parts, system folders, two files with equal paths, keys that differ in case, an empty file, one `MsiFileHash` row. Streams of a `Binary` and an `Icon` table and one of neither |
| `module.msm` | Merge module: no `Media` table, keys with a GUID |
| `spanned.msi` | `set-1.cab` and `set-2.cab` of `../cab/` as streams; a file runs over both |
| `renamed.msi` | The same with streams called `disk.one` and `disk.two`, so that the second is only found through the `Media` table. UTF-8 names |
