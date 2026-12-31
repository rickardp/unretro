# Synthetic ARC archives

Made by a throw-away encoder that follows `docs/arc/README.md`; section 13 there describes the content of each file. The data is generated: two short strings, pseudo-random bytes and numbered words. The encoder is not part of this repository.

`manifest.tsv` has one row per file in the order of the archive: archive, path, method, size and CRC-16. Sizes and checksums are those of the encoder's source data, not of anything this crate decoded.

Encrypted, damaged and self-extracting archives are made by the unit tests in `src/formats/dos/arc.rs`.
