# ADF edit fixtures

`notes-ofs.adf.gz` (OFS, `DOS\0`) and `notes-ffs.adf.gz` (FFS, `DOS\1`) are gzipped 880 KiB floppy images with volume name `Test`. Each holds `notes/leaf`, 4096 zero bytes.

`tests/floppy_edit.rs` replaces `notes/leaf` with the same number of bytes, checks that the bitmap block is unchanged and, when `xdftool` is installed, reads the file back and runs `fsck`.
