# Audio tracks and CD-TEXT: index

How the CUE/BIN and NRG readers name and tag audio tracks, and the WAVE files they
present them as.

| Document | Contents |
|---|---|
| [`cdtext.md`](cdtext.md) | CD-TEXT packs, pack files, cue sheet commands, entry names |
| [`wav.md`](wav.md) | The WAVE file around the samples, and what an edit accepts |

## Sources

These are prose specifications; no source code of a CD-TEXT or WAVE implementation was
read for them or for the code.

| Source | Used for |
|---|---|
| libburn, `doc/cdtext.txt` (prose, based on the MMC-3 draft and Sony's CD-TEXT files) | packs, strings, TAB rule, checksum, size information, genres, sample packs |
| Wikipedia, "CD-Text" | cross-check of the pack types |
| Microsoft and IBM, *Multimedia Programming Interface and Data Specifications 1.0* (1991), from general knowledge | RIFF, `fmt `, `data` and `LIST`/`INFO` chunks |
| libcdio `test/data/p1.nrg` (`UNRETRO_SAMPLES`), image only | a real `CDTX` chunk of an NRG image; its packs pass the checksum |

The header of pack files (section 2 of `cdtext.md`) is not in these documents. It is the
data header of the MMC command READ TOC/PMA/ATIP, stated from general knowledge. It was
checked on 2026-12-31 against a pack file published with ddp-reverse-eng: the file with
the header `00c8 0000` reads the same as the one without it.

The samples (`data/dos` of `unretro-samples`, checked by `tests/sample_data.rs`) hold a
real case of each source of text: `cdtext-libcdio.tar.xz` for `CDTEXTFILE` and
`hardwarism001.min.nrg.gz` for `CDTX`.
