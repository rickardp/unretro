# Amiga hard disk fixtures

Small images with a Rigid Disk Block and AmigaDOS volumes without one. `docs/rdb/` specifies both formats. All file contents are generated: numbered lines and chunks, mostly zeros. Nothing here comes from an Amiga; cut-down real disks are in `unretro-samples`, `data/amiga/` and `data/corpus/rdb/`.

`manifest.tsv` holds what a reader has to produce. Images are `gzip -9 -n`, 0.1 to 21 KB each.

## Building

```
AMITOOLS_BIN=<directory of rdbtool and xdftool> python3 -I make_fixtures.py <this directory>
```

`make_fixtures.py` (Python 3.15.2, no modules beyond the standard library) runs `rdbtool` and `xdftool` of amitools 0.11.0 as black boxes. They write every AmigaDOS volume except the final contents of `linux-affs`. Where no tool writes a case, the script assembles the partition table from the field tables of `docs/rdb/rdb.md`, or changes single fields and corrects the checksum. All dates are set, so two runs give the same bytes.

`linux-affs.hdf.gz` is not rebuilt; the script copies its manifest rows from the existing manifest. Its three volumes were formatted by `xdftool` and then filled by the `affs` driver of Linux 6.12.123 (Debian `linux-image-6.12.123+deb13-arm64`, busybox, in `qemu-system-aarch64`): 90 small files of which 60 are deleted again, two renames, a file grown by 700 separate writes, truncated and appended to, a 90,000-byte file, a hard link, a soft link.

## Images

Partition tables, whole AmigaDOS volumes:

| Fixture | Built by | Shows |
|---|---|---|
| `dostypes` | tools; one hard link of `T1` and `T3` turned into a link to a directory | `RDSK` in block 0, eight partitions `T0` to `T7` of type `DOS\0` to `DOS\7`. OFS, FFS, international names, directory caches, long names with inline comments and comment blocks. Each: a 40,000-byte file with an extension block, empty file and folder, comment, protection bits, ISO 8859-1 name, hard links, two soft links |
| `blocksizes` | tools | FFS with blocks of 1024 (`DOS\3`), 2048 (`DOS\1`), 4096 (`DOS\3`) and 8192 (`DOS\5`); OFS with 1024 (`DOS\0`) and 8192 (`DOS\2`); long names with 2048 (`DOS\7`) and 8192 (`DOS\6`). Extension blocks at 1024 and 2048 |
| `reserved` | table by the script, volumes by the tool | 1, 3, 8 and 40 reserved blocks, 17 sectors per track. `R8` and `R40` need the full search for the root |
| `handlers` | tools; contents of the unknown partitions by the script | partitions of type `PFS\3`, `SFS\0` and `UNI\1` that stay plain entries; three embedded handlers, two of them for `DOS\3` |
| `linux-affs` | see above | volumes written by another implementation. The headers in `LOFS` list up to nine data blocks more than the file has; a hard link without a date (1 January 1978) |
| `bb4096` | table by the script | `BlockBytes` 4096: the `PART` block is at byte 4096, `SizeBlock` 1024 |

Position and damage of the table. All but the last five start from one tool-made disk with FFS partitions `A`, `B`, `C`:

| Fixture | Shows |
|---|---|
| `rdsk-block5` | `RDSK` in block 5 behind an empty PC partition table; `PART` blocks in another order than the list |
| `rdsk-block15`, `rdsk-block16` | the last block that is searched, and one too far (rejected) |
| `rdsk-second` | damaged `RDSK` in block 0, good one in block 4 |
| `rdsk-windows` | Windows 95 signature at byte 0xDC |
| `rdsk-cdsk` | identifier `CDSK` |
| `rdsk-summed128` | checksums over 128 longs |
| `rdsk-badsum`, `rdsk-bb256` | rejected: wrong checksum, `BlockBytes` 256 |
| `part-loop`, `part-self` | the list returns to its first block; a block names itself |
| `part-badsum`, `part-badnext` | the list ends at a damaged block, and at a pointer outside the image |
| `short` | the image ends inside `B`; `C` is missing |
| `table-only` | only the 16 blocks with the table |
| `mbr-type76` | the disk inside a PC partition of type 0x76 |
| `part-around` | partition `ALL` is the whole image, `SOME` a part of it with the table; neither is opened again |
| `empty-table` | valid `RDSK` without partitions |
| `names` | names that differ in case only, an empty one, `a/b`, `..`, a colon, a line feed, `p1.img`, 31 characters, a length byte of 40, garbage after the name; two partitions with the same range |
| `geometry` | `SizeBlock` 1024, `TableSize` 15 and 100 beside nine entries that have to be skipped: zero factors, `HighCyl` below `LowCyl`, products of more than 64 bits |
| `handler-errors` | a good handler; `LSEG` lists that loop, break off or belong to another handler |

Damaged volumes, `damaged`: eight partitions.

| Partition | Damage |
|---|---|
| `LINKS` | a hard link that names itself |
| `CHAIN` | a hash chain that returns to the same header |
| `EXT` | an extension block that names itself; every other field of it is right |
| `SIZE` | file size 0xFFFFFFFF |
| `DATA` | OFS data block with a wrong checksum; the file is delivered |
| `HEADER` | file header with a wrong checksum |
| `CUTPTR` | data pointer outside the volume |
| `PARENT` | wrong parent number; the file is delivered |

Volumes without a partition table:

| Fixture | Shows |
|---|---|
| `bare-ofs` | `DOS\0`, 100 files in the root |
| `bare-ffs4096` | 4096-byte blocks, three foreign sectors at the end |
| `bare-long2048` | `DOS\7` with 2048-byte blocks |
| `bare-trailing` | 60 foreign sectors at the end: only the full search finds the root |
| `bare-dos7-short` | `DOS\7` in the boot block, short header layout. Relabelled `DOS\3` |
| `bare-muf3`, `bare-mufs` | multi-user types. Relabelled `DOS\3` |
| `bare-stale-root` | root of an earlier format left beside the current one |
| `bare-empty` | formatted, no entries: an empty container |
| `bare-only-stale-root`, `bare-no-bitmap`, `bare-unformatted` | rejected: a root without a valid entry, an empty root with a damaged bitmap block, no root |

## manifest.tsv

Columns `image`, `kind`, `path`, `size`, `fnv64` (FNV-1a 64, hex), `mtime` (as stored, without time zone), `detail`. UTF-8. Paths start with the partition's entry name (`docs/rdb/rdb.md`, section 12) unless the image has no table.

| Kind | Meaning |
|---|---|
| `partition` | bytes of the partition as delivered; `detail` has its table fields |
| `handler` | embedded file system, after the partitions |
| `file`, `empty`, `hard` | file, file of size 0, hard link with the contents of its target |
| `dir`, `softlink`, `dirlink` | exist in the volume; `docs/rdb/amigados.md`, section 13, says how they are treated |
| `damaged` | must not be delivered; `size` and `fnv64` are empty |
| `warning` | something a reader should report; `path` is the partition if there is one |
| `container` | valid but without entries |
| `reject` | neither an Amiga disk nor an AmigaDOS volume |

## Verification

1. A throwaway reader written from `docs/rdb/` alone (not in this repository) gives every row, dates included. For `reject` and `warning` rows it reports the condition named. `HEADER/hello.txt` in `damaged` it cannot name, since the header is unusable.
2. `xdftool` lists the same names and dates and reads the same contents on all volumes of `dostypes`, `blocksizes`, `reserved`, `handlers`, `bb4096`, `bare-stale-root`, the first partition of `short` and the disks with `RDSK` in block 5 or 15, a second `RDSK` or 128 summed longs. On `LFFS` and `LFFS1K` of `linux-affs` the names and contents agree; it shows the dates of June one hour later. `rdbtool` finds the handlers and partitions of these images, and of `names` and `geometry` (where it also lists the impossible ones).
3. The `affs` driver of Linux mounts the volumes of types 0 to 5 with up to 4096-byte blocks, `R3` of `reserved`, all partitions of the disks with damaged tables (cut out by hand), the bare volumes with `DOS\0`, `DOS\1`, `DOS\3`, `muF\3` and `muFS`, and `linux-affs`. Names, contents and dates agree, except that its `tar` output gives all hard links of a file one date. `bare-trailing` it mounts when the 60 sectors are removed.
4. Confirmed by `xdftool` only: 8192-byte blocks, long names, 1, 8 and 40 reserved blocks. Confirmed by Linux only: `LOFS` (`xdftool` refuses the surplus pointers) and the multi-user types.
5. Confirmed by no other tool, only by the throwaway reader: `rdsk-windows`, `rdsk-cdsk`, `mbr-type76`, `part-loop`, `part-self`, `part-badsum`, `part-badnext` and `table-only` as whole disks (`rdbtool` refuses them), `handler-errors`, the entry names in `names`, `bare-dos7-short`, and the expected results for `damaged`. `xdftool` stops at the damaged block in `DATA`, delivers the wrong pointer's file name in `CUTPTR` and does not end on `EXT`; Linux delivers wrong contents for `EXT` and loses `last` in `CHAIN`.
