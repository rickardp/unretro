# Synthetic ZOO archives

Made by a throw-away encoder that follows `docs/zoo/README.md`; section 10 there describes the content of each file. All data is generated. The encoder is not part of this repository.

`manifest.tsv` has one row per listed file in the order of the archive: archive, path, method, size and CRC-16. Sizes and checksums are those of the encoder's source data, not of anything this crate decoded. The deleted entry `GONE.BIN` and the first generation of `gen.txt` in `type2.zoo` are not listed.
