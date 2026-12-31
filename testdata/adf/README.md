# ADF edit fixtures

`notes-ofs.adf.gz` (OFS, `DOS\0`) and `notes-ffs.adf.gz` (FFS, `DOS\1`) are gzipped 880 KiB floppy images with volume name `Test`. Each holds `notes/leaf`, 4096 zero bytes.

`tests/floppy_edit.rs` replaces `notes/leaf` with the same number of bytes, checks that the bitmap block is unchanged and, when `xdftool` is installed, reads the file back and runs `fsck`.

`long-ofs.adf.gz` (`DOS\6`) and `long-ffs.adf.gz` (`DOS\7`) are long name volumes of the same size, made with `xdftool` of amitools 0.11.0 (`create`, `format Test DOS6` or `DOS7`, `makedir`, `write`, `comment`, `time`). Each holds one directory of 54 characters whose comment is stored beside its name, and in it:

- a file with a name of 88 characters and a comment of 79, which needs a comment block: 4096 zero bytes, dated 2026-12-24 18:30:15;
- `short`: `hello world` and a line feed.

`tests/floppy_edit.rs` reads them, replaces and deletes files and checks that damaged long name volumes are not editable. The unit tests in `src/formats/amiga/adf.rs` build further volumes and the worked example of `docs/adf/lnfs.md`.
