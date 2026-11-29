# FAT edit fixtures

`notes-12.img.gz`, `notes-16.img.gz` and `notes-32.img.gz` are gzipped bare FAT12, FAT16 and FAT32 volumes (1.44 MB, 8 MiB and 36 MiB), created with `mformat`, `mmd` and `mcopy` (OEM name `MTOO4049`). Each holds:

| Path | Contents |
|---|---|
| `notes/keep.txt` | `keep` |
| `notes/existing-long-name.txt` (short name `EXISTI~1.TXT`) | `old` |

`tests/floppy_edit.rs` adds, grows and deletes files, fills the volume and cross-links a copy. Edited images are also checked with `mtype`, `7z` and `fsck_msdos` where installed.
