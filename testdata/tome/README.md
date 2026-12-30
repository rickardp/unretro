# Synthetic Apple Installer tomes

All contents are generated: numbered lines of made-up words, runs of one character, and pseudo-random bytes. The archives were laid out and compressed by a throw-away Python script that follows `docs/tome/README.md`; the script is not part of this repository. No other tool that writes this format is freely available.

`manifest.tsv` has one row per member in the order of the archive: archive, path, size and FNV-1a 64 hash. Sizes and hashes are those of the script's source data, not of anything this crate decoded.

| File | Covers |
|---|---|
| `files.tome` | File archive with record flags 1: text and general segments, a copy that crosses a segment boundary into a raw and a text segment, all segment kinds in one fork, 99 unused bytes, member numbers out of order, leftovers in unused fields, a file without a data fork, an empty file, a name with special characters |
| `flags5.tome` | Record flags 5 with region code and revision |
| `split-1.tome`, `split-2.tome` | One file split over two tomes before compression |
| `resources.rsrc` | Bare resource fork with three resource archives of type `part` (one with three members, one with unnamed resources, two with equal type and ID) and a resource that is no archive |
