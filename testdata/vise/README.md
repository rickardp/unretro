# Synthetic Installer VISE fixtures

All contents are generated: numbered lines of made-up words, pseudo-random bytes, and resource forks with a single resource. The archives were laid out by a throw-away Python script that follows `docs/vise/`; it is not part of this repository. It packs deflate streams with zlib and stored blocks and the old method with an encoder of its own.

`manifest.tsv` has one row per fork: archive, path, size and FNV-1a 64 hash. Sizes and hashes are those of the script's source data, not of anything this crate decoded. No independent tool that reads the format was available.

| File | Covers |
|---|---|
| `plain.vis` | version 0301; nested folders, an empty one, a shared block, stored blocks of odd length, actions with text that looks like records, a file outside the archive, an empty file, names with `/` and a carriage return |
| `long-names.vis` | version 030E; compressed table, long names |
| `split/` | version 0001 in three parts; a data fork that spans all of them, and a cut resource fork |
| `Demo.app/` | version 0B00 as a Mac OS X bundle; table and data in separate files, a long name in UTF-8 |
| `solid.vct` | old container, version 4, solid; a folder, all 256 literals |
| `version2.vct` | old container, version 2, separate streams; a folder |
| `Index.1`, `Index.2` | old container, version 4, separate streams in two parts, cut in the data fork |
