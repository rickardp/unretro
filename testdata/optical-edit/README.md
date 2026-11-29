# ISO 9660 edit fixture

`plain.iso.gz` is a gzipped single-session ISO 9660 image without boot records, volume `ISOIMAGE`, written by xorriso 1.5.8. It holds `DOCS/NOTE.TXT` (`original`) and `KEEP.BIN` (`keep`).

`tests/optical_edit.rs` replaces the note with the same number of bytes, reads it back with `7z` where installed, and corrupts its directory record to check rejection.
