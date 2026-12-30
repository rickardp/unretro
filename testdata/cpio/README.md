# cpio fixtures

`newc.cpio`, `odc.cpio` and `bin.cpio` hold the same generated tree in three variants, written by `bsdcpio` of macOS 27.0.1 with `-o -H <variant> -R 0:0`. No byte was edited afterwards.

| Path | Content |
|---|---|
| `App` | `app data` and a line feed |
| `docs/`, mode 0750 | |
| `docs/first`, mode 0640 | `linked data ` 20 times |
| `docs/second`, `docs/third` | hard links to `docs/first` |
| `docs/link` | symbolic link to `first` |
| `docs/a&b <c> é.txt` | `escaped` and a line feed |
| `empty` | nothing |
| `hollow/` | empty folder |

All times are 2001-02-03 04:05:06 UTC. In `newc` the shared data is stored with the last link only.
