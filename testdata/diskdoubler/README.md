# DiskDoubler fixtures

From <https://github.com/ssokolow/diskdoubler-test-files> (CC0 1.0), made there on real Macs with DiskDoubler 3.7.7 and DiskDoubler Pro 4.1.1 from one set of source files. The bytes are unchanged; only the files were renamed.

| Fixture | Original in `build/` | Form |
|---|---|---|
| `dda.dd` | `sources.dd377.dda/testfile.txt` | single file, method 1 |
| `ddb.dd` | `sources.dd377.ddb/testfile.txt` | single file, method 8 |
| `ads.dd` | `sources.dd377.ads/testfile.txt` | single file, method 6 |
| `ad.dd` | `sources.dd377.ad/testfile.txt` | single file, method 9 |
| `dd1.dd`, `dd2.dd`, `dd3.dd` | `sources.ddpro411.dd1/testfile.txt` and so on | single file, method 10 |
| `ddar.dd.hqx` | `sources.dd377.ddb.dd.hqx` | `DDAR` archive |
| `dda2.dd.hqx` | `sources.ddpro411.dd3.dd.hqx` | `DDA2` archive with uncompressed members |
| `split.dd.1.hqx`, `split.dd.2.hqx` | `sources.ddpro411.ad1.dd.1.hqx`, `.2.hqx` | `DDA2` archive split in two |

`manifest.tsv` has the path in the archive, size and FNV-1a 64 hash of each fork, as `unar` 1.10.7 extracts them from the single files of the same set. It reads neither split files nor `DDA2` archives with uncompressed members.

The other methods, delta coding and damaged input are covered by the vectors in `src/formats/macintosh/diskdoubler/`.
