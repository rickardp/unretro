# DMS fixtures

Synthetic DMS and FMS archives (Amiga Disk Masher System). `make_fixtures.py` makes all of them: an encoder with its own disk image writer, written from `docs/dms/dms.md` alone, without reading the source of any DMS program. All contents are generated (word-list lines, runs of bytes, small OFS, FFS and FAT12 volumes). The output is the same on every run.

```
python3 make_fixtures.py OUTDIR [XDMS]
```

It needs nothing but Python. With the path of an xDMS 1.3.2 binary it also has xDMS unpack every archive and stops if a result is not the expected one.

## manifest.tsv

One row for each thing a reader has to find or report, in the order of the sections of the archive: first the image and its damaged cylinders, then the texts, then the files, each in archive order.

| Column | Contents |
|---|---|
| `fixture` | File name. `.gz` files are plain gzip of the archive |
| `kind` | `image`, `banner`, `advert`, `diz`, `file`: something to extract. `damaged`: a cylinder to report. `encrypted`, `header-crc`, `track-header-crc`, `data-crc`, `trailing`, `skipped`: something to report about the archive |
| `name` | Path of a `file` as stored; `cylinder N` for `damaged` |
| `size`, `fnv64` | Size and FNV-1a 64 of the contents. For an image with damaged cylinders: with whatever they decode to, zero-filled (`dms.md` section 16) |
| `fnv64_zeroed` | Only for images with damaged cylinders: the hash if those cylinders are all zeros instead |
| `note` | For `image`: the missing cylinders. Otherwise details |

- `encrypted*`: the image and texts are what comes out with the password in the note. Without one the reader reports the archive as encrypted.
- `inherited-distance`: `fnv64` is the image with the optional recovery of section 13.6. Without it cylinder 0 has the wrong checksum; `fnv64_zeroed` holds either way.

## Fixtures

"xDMS" says whether xDMS 1.3.2 gives the expected tracks. It writes tracks one after another in archive order, so that is what was compared; "merged" means that the tracks and file pieces of all sections were renumbered from 0 in one section for the comparison. "DMS" says the same of the original programs DMS 1.11 and DMS 2.03, run in an emulator (vamos of amitools 0.11) to repack the archive without compression; "-" is not comparable.

| Fixture | Shows | xDMS | DMS |
|---|---|---|---|
| `nocomp`, `simple`, `quick`, `medium`, `deep`, `heavy1`, `heavy2` | A whole disk in each mode 0 to 6. The state is kept from track 0 to 79: matches reach into earlier tracks, heavy tracks reuse code tables. Disks of modes 0, 1, 2, 4, 6 are one OFS disk, those of 3 and 5 one FFS disk | yes | yes |
| `*-resets` | State reset after tracks 0, 2, 8 and 45 | yes | yes |
| `*-independent` | State reset after every track. Heavy code tables and the last distance live on | yes | yes |
| `heavy2-mixed.dms.gz` | Tracks of modes 0 and 1 between heavy ones, keeping or resetting the state | yes | yes |
| `shared-buffer` | Modes 2, 6, 5, 6, 5 without a reset: one buffer, one heavy position | yes | yes |
| `deep-rebuild` | Adaptive tree rebuilt twice | yes | yes |
| `heavy1-tables`, `heavy2-tables` | Single-symbol codes, code lengths up to 17, all distance symbols, no run-length stage, tables and last distance used across a reset, last distance at the very start | yes | yes |
| `heavy1-long-codes`, `heavy2-long-codes` | The same with code lengths up to 28 | yes | yes |
| `rle-forms` | Every short run count, long runs of 1, 254, 255, 256 and 4,660, runs of `0x90` | yes | yes |
| `rle-cut-run` | Runs past the end of the track, cut off | no | yes |
| `rle-leftover` | Input left over after the end of the track, ignored | yes | no |
| `texts-deep`, `texts-heavy2` | Banners in modes 0 to 4 (and 6), adverts, FILE_ID.DIZ. The state is reset before each | yes | yes, except the FILE_ID.DIZ |
| `texts-between` | Texts between tracks that keep the state; banners in modes 5 and 6 | yes | no (section 9.3) |
| `banner-only` | No disk tracks, so no image | yes | yes |
| `partial` | Cylinders 0, 1, 2, 40, 79 | yes | yes |
| `order-repeats` | Order 40, 2, 0, 2, 0, 1: the last one counts | yes | yes |
| `cylinders-80-83` | Full-size tracks 80 to 83 and a text with number 80 | merged | - |
| `amiga-hd` | High-density disk, 22,528-byte cylinders | yes | no (section 22) |
| `pc-hd`, `pc-dd` | FAT12 disks of 1,440 and 720 KB | yes | yes |
| `encrypted`, `encrypted-texts.dms.gz` | Encrypted; the second with a banner that takes part in the key stream and a FILE_ID.DIZ that does not | yes, with the password | - |
| `two-disks` | Two sections with a disk each; the last distance carries over | merged | - |
| `empty-first-header` | A section without tracks before the real one | merged | - |
| `files-203.fms` | Three files, names as DMS 2.03 writes them; the second needs the last distance of the first | merged | 2.03 extracts all three correctly |
| `files-204.fms` | Name records with date, one with a comment; modes 6, 5, 0 | merged | - |
| `files-names.fms` | Names that leave the directory, twins, Latin-1 | - | - |
| `disk-and-file` | Disk section, then file section, each with a FILE_ID.DIZ | merged | disk only |
| `inherited-distance` | Last distance of an earlier archive (section 13.6) | refuses | refuses |
| `trailing-data` | Text after the last track | yes | yes, with a message |
| `truncated-data`, `truncated-header` | File ends inside packed data, inside a track header | refuses | refuses, accepts |
| `unknown-tracks` | Track 84, a short track 2, a track 3 of the wrong size: skipped | - | - |
| `bad-*` | One fault each: see `manifest.tsv`. `bad-data-crc-only` has a wrong CRC over good data, so nothing is lost | refuses | refuses |

The `bad-table-*` archives were not given to the original programs in the final form; on earlier ones they stopped or looped.

What is not checked by any other program: the names in `files-204.fms` and `files-names.fms`, the adverts, the assembly of images (missing, repeated and skipped cylinders), and the partly decoded cylinders of `bad-short-input`, `bad-short-runs` and `truncated-data`. With errors overridden (`-f`), xDMS gives the expected cylinders for the other `bad-*` archives; it cannot open `bad-file-header-crc` at all. The Amiga volumes were listed with `xdftool` (amitools), `pc-hd` with 7-Zip.
