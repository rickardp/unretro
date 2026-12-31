# StuffIt X fixtures

## Synthetic

All contents are generated: numbered lines of made-up words, resource forks with a single resource, and the test vectors of `docs/stuffitx/filters.md`. The archives were laid out by a throw-away Python script that follows `docs/stuffitx/container.md`; it is not part of this repository. All streams are stored without compression, as no free tool packs them.

`manifest.tsv` has one row per fork: archive, path, size and FNV-1a 64 hash. Sizes and hashes are those of the script's source data, not of anything this crate decoded. The same contents as in `solid.sitx`, without the second name in each catalog record (which `unar` cannot read), were unpacked correctly with `unar` 1.10.7.

| File | Covers |
|---|---|
| `solid.sitx` | nested folders, an empty one, two forks of one file in a stream with another file, two files that share their contents, a file with a resource fork only, blocks of 997 bytes, all catalog fields that archives use, a clue, streams out of order |
| `sections.sitx` | two sections with a catalog each, an archive comment between them, records out of order, the x86 and M68k filters |
| `program.exe` | the same archive behind the header of a Windows program with the signature in its text |

## Made with StuffIt

From <https://github.com/ssokolow/stuffit-test-files> (CC0 1.0), made there with StuffIt Deluxe from one set of small source files. The bytes are unchanged; only the files were renamed. Every fork in `manifest.tsv` has the SHA-256 of the source file or of what `unar` 1.10.7 extracts.

| Fixture | Original in `build/` | Covers |
|---|---|---|
| `mac9.sitx` | `testfile.stuffit7_dlx.mac9.comment.sitx` | StuffIt Deluxe 7 on Mac OS 9: Brimstone and Cyanide, resource forks, streams shared by two files, archive comment |
| `win2009.sitx` | `testfile.stuffit_deluxe_2009.win.sitx` | StuffIt Deluxe 2009 for Windows: Iron, a scrambled thumbnail, a recompressed JPEG image (not supported) |
| `win2010-compatible.sitx` | `testfile.stuffit_deluxe_2010.win.backcompat.sitx` | StuffIt Deluxe 2010 with the setting for older versions |
| `win2010-basic.sitx` | `testfile.stuffit_deluxe_2010.win.basic.sitx` | the same version with its own format |
| `win2009-aes.sitx` | `testfile.stuffit_deluxe_2009.win.password.aes.sitx` | three files encrypted with AES (not supported) |

The compression methods are tested with the vectors in `docs/stuffitx/codec-vectors.md`.
