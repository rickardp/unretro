# Contributing to unretro

This guide describes current contributor expectations for the Rust core, CLI, and Python bindings.

Related docs:

- [Project README](README.md)
- [Architecture](docs/ARCHITECTURE.md)
- [Usage Guide](docs/USAGE.md)
- [Python README](crates/unretro-python/README.md)
- [Agent instructions](AGENTS.md)

## Prerequisites

- Rust `1.85` (matches workspace and CI).
- Cargo, rustfmt, clippy.
- Python `3.9+` for binding work.
- `maturin` and `pytest` for Python packaging/tests.
- Docker (only needed for CI-like sample-data flow).

## Local Setup

```bash
git clone <repo>
cd unretro
rustup toolchain install 1.85
rustup override set 1.85
```

For Python binding work:

```bash
cd crates/unretro-python
python3 -m venv .venv
source .venv/bin/activate
pip install maturin pytest pytest-timeout
```

## Baseline Verification Commands

Run these before opening a PR when relevant to your changes.

### Rust checks

```bash
cargo test
cargo test --no-default-features
cargo test --no-default-features --features std,edit,common
cargo test --no-default-features --features std,edit,xz
cargo test --no-default-features --features std,edit,macintosh
cargo test --no-default-features --features std,edit,amiga
cargo test --no-default-features --features std,edit,game
cargo test --no-default-features --features std,edit,dos
cargo test --no-default-features --features std,edit,next
cargo test --no-default-features --features std,edit,beos
cargo test --no-default-features --features std,edit,lisa
cargo clippy --all-targets --all-features
cargo clippy --all-targets --no-default-features --features std,full
cargo fmt --all -- --check
cargo check --lib --target wasm32-unknown-unknown --no-default-features --features no_std,wasm
for family in common xz macintosh amiga game dos next beos lisa; do
  cargo check --lib --target wasm32-unknown-unknown --no-default-features --features "no_std,$family"
done
RUSTDOCFLAGS=-Dwarnings cargo doc --no-deps --lib --features full
```

CI runs all of these. The last one guards the `no_std` + `wasm32` build of the native
decoders (it needs `rustup target add wasm32-unknown-unknown`).

Allocation regressions live in `tests/alloc_limits.rs`: they cover rejected RAR
copies, duplicate AppleSingle descriptors, stored ZIP length mismatches and bounded
StuffIt/XA detection as well as header-driven allocations.
ADF unit tests also check retained buffer capacity for damaged entries. Run these
alongside `arj_fixtures` and `rar_native` when changing sibling-volume handling;
corrupt and standalone predecessors must not hide readable continuation volumes.

Security regressions belong alongside the affected parser or loader tests. Assert
resource limits, rejected malformed inputs and preservation of readable siblings.
Use allocation or work counters for performance bounds rather than timing thresholds.
Exercise filesystem confinement on the host platform as well as in the existing
Linux, macOS and Windows CI matrix. Report native resource-fork coverage on macOS
and the external corpus run separately from checked-in fixture results.

### Python binding checks

The Linux Python 3.9 CI job uses Ubuntu 24.04 because the Ubuntu 26.04
runner lacks a Python 3.9 build. Newer Python versions use the latest runner.

```bash
cd crates/unretro-python
maturin develop --release
pytest tests/ -v
```

## Sample Data Tests

`tests/sample_data.rs` is controlled by `UNRETRO_SAMPLES`.

- If `UNRETRO_SAMPLES` is unset/empty, sample-data tests skip.
- If set, it must point to a sample-data directory containing `.expect` fixtures.

Run sample-data tests:

```bash
UNRETRO_SAMPLES=/path/to/data cargo test --test sample_data -- --nocapture
```

Regenerate expectation files:

```bash
UNRETRO_SAMPLES=/path/to/data ./scripts/update-expect.sh
```

The listings include empty files and the empty folders that a format reports. CI tests
against the `latest` sample image, so publish it together with the code that changes them.

## StuffIt Reader

The StuffIt reader (`src/formats/macintosh/sit/`) is a clean-room implementation: it is
written only from the prose specification in `docs/stuffit/`. Do not consult the source
of other StuffIt implementations when changing it; if the specification is unclear or
wrong against the test data, fix the specification first.

- `testdata/stuffit/` holds synthetic archives with `manifest.tsv` (expected paths, fork
  lengths and FNV-1a 64 hashes) and `forks.tsv`; `tests/stuffit_fixtures.rs` checks them
  through the public API, and the unit tests under `sit/` check each decoder.
- The same tests also check `corpus/stuffit` of the samples repository when
  `UNRETRO_SAMPLES` is set: real archives with a manifest of what `unar` found in
  them. Unset, they print a skip notice and pass, so a green default run says nothing
  about real archives:

```bash
UNRETRO_SAMPLES=/path/to/unretro-samples/data cargo test --all-features --test stuffit_fixtures
UNRETRO_SAMPLES=/path/to/unretro-samples/data cargo test --all-features --lib sit::
```

- The reader builds for `no_std` + `alloc`, but its unit tests (like the rest of the
  crate's) use `std`: `cargo test --no-default-features --features no_std,...` does
  not compile. Run them with `std` enabled (`--all-features` is fine) and check the
  `no_std` build with `cargo check --no-default-features --features no_std,macintosh`.

The ARJ reader (`src/formats/dos/arj.rs`) is clean-room as well: it is written from
ARJ's `TECHNOTE` header description and from black-box experiments with the `arj`
tool, without consulting the source of any ARJ or LHA implementation. Keep it that
way. `testdata/arj/` holds synthetic archives (see its `README.md`);
`tests/arj_fixtures.rs` checks them through the public API. Self-extractors are built in
the tests, with dummy programs of the documented shape
(`src/formats/common/program.rs`).

The FreeArc reader (`src/formats/dos/freearc.rs`) is clean-room as well: it is written
only from the specifications in `docs/freearc/`, without consulting FreeArc's source or
another decoder. Keep it that way, and extend the specification first. `testdata/freearc/`
and `testdata/freearc-codecs/` hold synthetic archives and streams (see their `README.md`);
`tests/freearc_fixtures.rs` checks archives through the public API.

The 7z reader and writer (`src/formats/dos/sevenzip.rs`, `sevenzip/edit.rs`,
`sevenzip/encode.rs`) are clean-room as well: they are written only from the specifications in
`docs/7z/`, without consulting 7-Zip's source or another implementation.
Keep it that way, and extend the specification first. `testdata/7z/` holds synthetic
archives and what they contain (see its `README.md`); `tests/sevenzip_fixtures.rs` checks
them through the public API.

The Microsoft CAB (`src/formats/dos/cab.rs`) and InstallShield
(`src/formats/dos/installshield/`) readers are clean-room implementations of the
specifications in `docs/cab/` and `docs/installshield/`, written like the StuffIt reader's.
Do not consult the source of other decoders when changing them. `testdata/cab/` and
`testdata/installshield-*/` hold synthetic archives with manifests; real ones are in
`corpus/cab`, `corpus/installshield` and `corpus/freearc` of the samples repository and are
checked when `UNRETRO_SAMPLES` is set:

```bash
UNRETRO_SAMPLES=/path/to/unretro-samples/data cargo test --all-features --test cab_fixtures \
  --test installshield_z --test installshield_cabinet --test installshield_exe
```

The HFS Plus/HFSX reader (`src/formats/macintosh/hfsplus.rs`) is clean-room as well: it
is written from Apple Technical Note TN1150 "HFS Plus Volume Format" and from black-box
experiments with `hdiutil` and mounted volumes, without consulting the source of any
HFS Plus implementation. Keep it that way. Transparent compression (`hfsplus/decmpfs.rs`)
follows `docs/hfsplus/decmpfs.md`, which rests on black-box experiments alone. The LZFSE
and LZVN decoders (`src/formats/common/lzfse.rs`) are written only from the prose
specification in `docs/lzfse/`. `testdata/hfsplus/` holds images made by
macOS with `manifest.tsv` (expected paths, sizes and FNV-1a 64 hashes; see its
`README.md`); `tests/hfsplus_fixtures.rs` checks them through the public API, and the
unit tests in `hfsplus.rs` and `hfs.rs` cover synthetic and hostile volumes.

The HFS and HFS Plus editor (`src/formats/macintosh/hfs/edit/`) is written the same way,
from Inside Macintosh: Files and TN1150. The order of characters in
`names.rs` was measured: hfsutils stored files with every one-character name, and their
order in the catalog was read back. The case folding, decompositions and ignored
characters in `unicode_tables.rs` were measured in the same way, with volumes that
`hdiutil makehybrid -hfs` made from folders of files named after every BMP character; the
classes of combining marks are from the Unicode Character Database. The volume flags
newer than TN1150 are as seen on volumes made by macOS.

The UDF reader (`src/formats/dos/udf.rs`) and the High Sierra, El Torito and
multi-session support of the ISO 9660 reader (`src/formats/dos/iso9660.rs`) are
clean-room as well: they are written from ECMA-167, the OSTA UDF specifications,
ECMA-119, the El Torito specification 1.0 and the High Sierra Group working paper of
May 1986, and from black-box experiments with `hdiutil makehybrid`, `newfs_udf` on
regular files, `xorriso` and `7z`, without consulting the source of any implementation
of these formats. Keep it that way. `testdata/udf/` and `testdata/iso/` hold the images
with a `manifest.tsv` each (expected paths, sizes and FNV-1a 64 hashes; see their
`README.md`; the `syn-*` UDF images and the High Sierra images are synthetic, written
by `make_synthetic.py` and `make_highsierra.py` next to them); `tests/udf_fixtures.rs` and `tests/iso_extension_fixtures.rs` check them
through the public API, and the unit tests in `udf.rs` and `iso9660.rs` cover synthetic
and hostile volumes. Do not mount or attach a UDF image on macOS to make or check a
fixture: use tools that write to and read from regular files.

## RAR Reader

The whole RAR reader is clean-room: the container readers and decoders in
`src/formats/dos/rar_native/` (`container4.rs`, `container5.rs`, `rar15.rs`, `rar20.rs`,
`rar29.rs` with its PPMd blocks `ppmd.rs`, whose model is `src/formats/common/ppmd.rs`,
and its filters `filters.rs`, `rar5.rs`) and
the glue in `src/formats/dos/rar.rs` (the RAR 1.3/1.4 container, volume sets, limits,
diagnostics) are written only from the prose specifications in `docs/rar/` (see its
`README.md`). Do not consult the source of any RAR implementation when changing them;
if a specification is unclear or wrong against real archives, settle it by black-box
experiment and record the outcome in the "Clean-room feedback" section of the
specification. There is no vendored RAR code.

- Unit tests in `rar.rs` and in the modules of `rar_native/` use the specifications'
  test vectors and hand-built archives; `rar_native/extract.rs` is a test-only
  end-to-end path whose suite holds the vectors printed in the documents. Hand-built
  archives need valid header checksums, and a part of a split file its own checksum.
  Real archives are never committed.
- `tests/rar_native.rs` is the regression suite through the public API
  (`cargo test --test rar_native`): one small archive per kind, every one made of bytes
  printed in the specifications, each constant naming its document and vector.
- The reader builds for `no_std` + `alloc`; check it with
  `cargo check --lib --target wasm32-unknown-unknown --no-default-features --features no_std,dos`.
- With `UNRETRO_SAMPLES` set, the RAR 5 and RAR 2.9 tests decode `rar/test.rar` and
  `rar/win311.rar` of the samples. The RAR 1.5 tests also check `corpus/rar` there
  (`archives/<id>/`, `old13/archives/<id>/`, `MANIFEST.tsv` with paths relative to the
  corpus) and skip silently while it is absent; the RAR 2.0 corpus test is `#[ignore]`d
  (`cargo test --lib rar20 -- --include-ignored`).

## LHA Reader

The LHA reader (`src/formats/amiga/lzh/`) is a clean-room implementation too: it is
written only from the prose specification in `docs/lha/`. Do not consult the source of
other LHA implementations when changing it; if the specification is unclear or wrong
against the test data, fix the specification first.

- `testdata/lha/` holds synthetic archives with `manifest.tsv` (expected paths, lengths,
  CRC-16 and FNV-1a 64 hashes, confirmed by independent tools; see its `README.md`);
  `tests/lha_fixtures.rs` checks them through the public API, and the unit tests under
  `lzh/` check the header parser and each decoder. Forms the specification describes
  that no fixture holds (and hostile inputs) are built byte by byte in those tests.
  Self-extractors are built there too, with a dummy program of the documented shape.
- The same tests also check `corpus/lha` of the samples repository when
  `UNRETRO_SAMPLES` is set (a manifest of what other tools found in the samples' LHA
  archives). Unset, they print a skip notice and pass:

```bash
UNRETRO_SAMPLES=/path/to/unretro-samples/data cargo test --all-features --test lha_fixtures
UNRETRO_SAMPLES=/path/to/unretro-samples/data cargo test --all-features --lib lzh::
```

- Check the `no_std` build with
  `cargo check --no-default-features --features no_std,amiga`.

## Compress, CUE/BIN, NRG, DMS, Amiga Hard Disk, NeXT/UFS, BFS and Lisa Readers

These readers are clean-room implementations too, each written only from the prose
specification in its `docs/` directory or from the published descriptions named below. Do not consult the source of other
implementations of these formats when changing them; if a specification is unclear or
wrong against the test data, fix the specification first.

| Reader | Source | Specification | Fixtures and tests |
|---|---|---|---|
| Unix `compress` | `src/formats/common/compress.rs` | `docs/compress/` | `testdata/compress/`, `tests/compress_fixtures.rs` |
| Branch (BCJ) filters of `.xz` | `src/formats/common/bcj.rs` | `docs/xz/` | unit tests with the vectors of the specification; `cargo test --test wrapper_edit -- --ignored` compares with `xz` |
| cpio | `src/formats/common/cpio.rs` | [cpio(5)](https://man.freebsd.org/cgi/man.cgi?query=cpio&sektion=5) | `testdata/cpio/`, `tests/cpio_edit.rs`, unit tests |
| xar | `src/formats/macintosh/xar.rs`, `xar/` | [xar wiki](https://github.com/mackyle/xar/wiki/xarformat) | `testdata/xar/`, `tests/xar_edit.rs`, unit tests |
| pbzx | `src/formats/macintosh/pbzx.rs` | none; derived from the output of `pkgbuild` and `aa`, see the comments in the source | `testdata/pbzx/`, `tests/pbzx_fixtures.rs`, unit tests |
| Installer package layouts, NeXT tar | `src/formats/common/tar.rs`, `compress.rs` | none for NeXT's 225-byte names and split `.tar.Z`; derived from packages, see the comments in the source | `testdata/pkg/`, `tests/pkg_fixtures.rs`, unit tests |
| WAD2/WAD3 | `src/formats/game/wad2.rs`, `flat.rs` | [Quake Specs 3.4, chapter 7](https://www.gamers.org/dEngine/quake/spec/quake-spec34/qkspec_7.htm), [WAD3 at TWHL](https://twhl.info/wiki/page/Specification:_WAD3), [Unofficial WAD3 specification](https://yuraj.ucoz.com/half-life-formats.pdf) | `tests/game_archive_fixtures.rs`, unit tests, `unretro-samples` `data/game/` |
| Build GRP | `src/formats/game/grp.rs`, `flat.rs` | [Ken Silverman's Build page](https://advsys.net/ken/build.htm), [ModdingWiki](https://moddingwiki.shikadi.net/wiki/GRP_Format) | as WAD2/WAD3 |
| Descent HOG | `src/formats/game/hog.rs`, `flat.rs` | Descent Developer Network for [Descent 1 and 2](https://web.archive.org/web/20041205130651/http://www.descent2.com/ddn/specs/hog/) and [Descent 3](https://web.archive.org/web/2005/http://www.descent-3.com/ddn/specs/hog/), [ModdingWiki](https://moddingwiki.shikadi.net/wiki/HOG_Format) | as WAD2/WAD3 |
| Long-filename ADF volumes (`DOS\6`, `DOS\7`) and the ADF editor | `src/formats/amiga/adf.rs`, `adf/edit.rs`, `adf/edit/` | `docs/adf/` | `testdata/adf/`, `tests/adf_folder_edit.rs` (with a volume checker of its own; also runs `xdftool` of amitools where installed), `tests/floppy_edit.rs`, unit tests |
| CUE/BIN | `src/formats/dos/cue.rs` (track-file lookup in `src/loader.rs`) | `docs/cue/` | `testdata/cue/`, `tests/cue_fixtures.rs` |
| CD-TEXT and WAVE audio tracks | `src/formats/dos/cdtext.rs`, `src/formats/dos/wav.rs` | `docs/cdtext/` | `tests/cd_audio.rs`, `tests/optical_track_edit.rs`, unit tests |
| Nero NRG | `src/formats/dos/nrg.rs` (probe order in `detect_format`, `src/loader.rs`) | `docs/nrg/` | `testdata/nrg/` (generated from the specification alone, independently of the reader), `tests/nrg_fixtures.rs` (those fixtures, and NRG images built around `testdata/iso/`), unit tests built from the specification's test vectors |
| Microsoft COMPRESS | `src/formats/dos/mscompress.rs`, `mscompress/` | `docs/mscompress/` | `testdata/mscompress/`, `tests/mscompress_fixtures.rs`, unit tests |
| NSIS (variant deflate and bzip2 streams in `src/formats/common/inflate.rs` and `bzip2.rs`) | `src/formats/dos/nsis.rs`, `nsis/` | `docs/nsis/` | `testdata/nsis/`, `tests/nsis_fixtures.rs`, unit tests |
| Inno Setup | `src/formats/dos/inno.rs`, `inno/` | `docs/inno/` | `testdata/inno/`, `tests/inno_fixtures.rs`, unit tests |
| Wise | `src/formats/dos/wise.rs`, `wise/` | `docs/wise/` | `testdata/wise/`, `tests/wise_fixtures.rs`, unit tests |
| Windows Installer | `src/formats/dos/msi.rs`, `msi/` | `docs/msi/` | `testdata/msi/`, `tests/msi_fixtures.rs`, unit tests |
| Installer VISE (part names looked up from `src/loader.rs`) | `src/formats/macintosh/vise.rs`, `vise/` | `docs/vise/` | `testdata/vise/`, `tests/vise_fixtures.rs`, unit tests |
| Apple Installer tome | `src/formats/macintosh/tome.rs`, `tome/` | `docs/tome/` | `testdata/tome/`, `tests/tome_fixtures.rs`, unit tests |
| StuffIt X | `src/formats/macintosh/stuffitx.rs`, `stuffitx/` | `docs/stuffitx/` | `testdata/stuffitx/`, `tests/stuffitx_fixtures.rs`, `tests/stuffitx_edit.rs` (also edits `mac-classic/stuffitx` of the samples when `UNRETRO_SAMPLES` is set), unit tests |
| PackIt | `src/formats/macintosh/packit.rs`, `packit/edit.rs` | `docs/packit/` | `testdata/packit/`, `tests/packit_fixtures.rs`, `tests/packit_edit.rs` (also edits `mac-classic/packit` of the samples when `UNRETRO_SAMPLES` is set), unit tests, `tests/archive_detection.rs` |
| DiskDoubler (parts of split files looked up from `src/loader.rs`) | `src/formats/macintosh/diskdoubler.rs`, `diskdoubler/` | `docs/diskdoubler/` | `testdata/diskdoubler/`, `tests/diskdoubler_fixtures.rs`, `tests/diskdoubler_edit.rs` (also edits `mac-classic/diskdoubler` of the samples when `UNRETRO_SAMPLES` is set), unit tests, `tests/archive_detection.rs` |
| ARC (also uses `src/formats/amiga/lzh/`) | `src/formats/dos/arc.rs`, `src/formats/dos/arc/` | `docs/arc/` | `tests/arc_zoo_fixtures.rs` (`testdata/arc/`), `tests/arc_zoo_edit.rs` (also `dos/arc` of the samples), `tests/archive_detection.rs`, unit tests |
| ZOO (also uses `src/formats/amiga/lzh/`) | `src/formats/dos/zoo.rs`, `zoo/` | `docs/zoo/` | `tests/arc_zoo_fixtures.rs` (`testdata/zoo/`), `tests/arc_zoo_edit.rs` (also `dos/zoo` of the samples), `tests/archive_detection.rs`, unit tests |
| Toast images, hybrid discs, XA sector framings | `src/loader.rs` (`xa_framed_volume`, probe order), `src/formats/hybrid.rs`, `src/formats/cd_sector.rs` | `docs/toast/` | `testdata/toast/`, `tests/toast_fixtures.rs`, unit tests |
| DMS | `src/formats/amiga/dms.rs`, `dms/` (bit reader, CRC and adaptive tree in `lzh/`) | `docs/dms/` | `testdata/dms/` (generated from the specification alone, independently of the reader), `tests/dms_fixtures.rs` (also `corpus/dms` of the samples), unit tests with the specification's test vectors |
| NeXT disk label, UFS1 | `src/formats/next/` | `docs/ufs/` | `testdata/ufs/`, `tests/ufs_fixtures.rs` |
| Amiga hard disks: Rigid Disk Block, OFS and FFS volumes | `src/formats/amiga/rdb.rs`, `adf.rs` | `docs/rdb/` | `testdata/rdb/`, `tests/rdb_fixtures.rs` (with `UNRETRO_SAMPLES` also `corpus/rdb`), unit tests, `unretro-samples` `data/amiga/` |
| Be File System | `src/formats/beos/bfs.rs` | `docs/bfs/` | `testdata/bfs/`, `tests/bfs_fixtures.rs` |
| Lisa file system and tagged images, DiskCopy 4.2 and DART | `src/formats/lisa/` (DiskCopy 4.2 header rule also in `src/formats/macintosh/hfs.rs`) | `docs/lisa/` | `tests/diskcopy_fixtures.rs`, unit tests, `unretro-samples` `data/lisa/` |

- Each `testdata/` directory holds generated images or streams with a `manifest.tsv`
  (expected paths, sizes and FNV-1a 64 hashes, confirmed by independent tools, not
  taken from this crate; see its `README.md` for the columns and how the fixtures were
  made).
  The fixture tests check them through the public API; forms that no fixture holds and
  hostile inputs are built byte by byte in the unit tests next to each reader.
- No Lisa image is committed here: the Lisa reader is covered by unit tests on
  synthetic structures (`src/formats/lisa/lisafs_tests.rs`, `image.rs`), by the
  hand-built DiskCopy 4.2 and DART cases in `tests/diskcopy_fixtures.rs`, and by the
  real images of `unretro-samples`.
- Real media is covered through the sample-data process above: the `unretro-samples`
  repository holds small real images under `data/next/`, `data/beos/`, `data/lisa/`,
  `data/mac-classic/` (DiskCopy 4.2 and DART) and `data/dos/` (among them audio and
  mixed-mode discs with CD-TEXT) with `.expect` listings, checked by
  `tests/sample_data.rs` when `UNRETRO_SAMPLES` is set. Large images do not go there
  as they are: cut them down first (a prefix of the image where the volume still
  opens, or file contents zeroed while the listing stays the same) and say so in the
  file name (`.min`, `-first16m`).
- `UNRETRO_SAMPLES` is the only place a test may read data from outside this
  repository. A checked-in test never names a cache directory, a home directory, a
  temporary directory or a second environment variable that holds a path. Use
  `tests/common/mod.rs` (`samples_dir`, `corpus`) in integration tests and
  `src/test_samples.rs` in unit tests.
- Besides the `.expect` listings, the samples hold `corpus/<family>/`: data that tests
  check byte for byte against a manifest or a digest. Paths in a corpus manifest are
  relative to the corpus directory. A test whose corpus is absent prints a notice and
  passes. `scripts/update-expect.sh` writes no `.expect` file there.
  - `corpus/nrg/`: `libcdio-testdata/` and `crafted/`, the whole images of
    `docs/nrg/nrg.md` (sections 11.2 and 12), each checked against the SHA-256 the
    document gives.
  - `corpus/lha/`, `corpus/stuffit/`: `manifest.tsv` (and `forks.tsv`) in the layout of
    `testdata/lha/` and `testdata/stuffit/`.
  - `corpus/toast/`: `full/<item>/<file>` (real images; top-level format, file counts
    and the ISO 9660 side of hybrids as `docs/toast/README.md` records them) and
    `synthetic/` (purpose-built images; a framed image must list what its cooked image
    lists). The samples hold one real image; an image that is absent is not checked.
  - `corpus/rar/`: see the RAR notes above; `sets.tsv` lists the sets for the ignored
    end-to-end drivers.
- The single-feature runs (`--features std,edit,next`, `std,edit,beos`, `std,edit,lisa`) compile each
  reader without the other families. Tests that reach a fixture through another layer
  are gated on that layer's feature (`common` for the gzip-packed BFS fixtures and the
  nested checks, `dos` for the MBR cases, `macintosh` for `tests/diskcopy_fixtures.rs`),
  so the complete fixture checks run under the default features.
- Check the `no_std` builds with
  `cargo check --no-default-features --features no_std,next`, `no_std,beos`,
  `no_std,lisa`, and `no_std,common` / `no_std,dos` for the compress, CUE/BIN and NRG readers.

## Adding a New Format

When adding a format implementation:

1. Place implementation in the correct family under `src/formats/`.
2. Wire format detection and open logic through `src/loader.rs` and `src/format.rs`.
3. Ensure entries expose correct `path` and `container_path` semantics.
4. Preserve folder hierarchy (full relative paths from container root).
5. Apply sanitization rules (`sanitize_path_component`, `sanitize_archive_path`, `sanitize_hfs_path` where applicable).
6. Attach metadata consistently when available.
7. Add tests for:
   - direct parsing
   - nested traversal
   - format detection
   - feature-gated behavior
8. Update user-facing docs (README/USAGE/Python README) for new format support.

## Testing Expectations by Change Type

- Core traversal or detection changes: run full Rust checks.
- CLI behavior changes: validate `cargo run -- --help` and relevant list/extract scenarios.
- Python API changes: run Python binding tests across at least one local Python version.
- Format additions: include sample-data coverage when fixtures are available.

## Documentation Sync Rules

Any user-visible change to API, CLI flags, formats, or behavior must update:

- `README.md`
- `docs/USAGE.md`
- `docs/ARCHITECTURE.md` (if architectural behavior changed)
- `crates/unretro-python/README.md` (if Python surface/behavior changed)
- `AGENTS.md` (if contributor/agent process expectations changed)

## Pull Request Checklist

- Scope is focused and justified.
- Tests/checks were run and results are summarized.
- New or changed behavior has tests.
- Documentation is updated and internally consistent.
- Backward compatibility impacts are noted.
- No unrelated files were modified.

## Code and Review Guidelines

- Prefer small, composable changes.
- Keep feature gating explicit and minimal.
- Avoid adding format-specific behavior to the top-level API unless broadly applicable.
- Preserve existing error and diagnostic separation (hard failures vs recoverable diagnostics).
- Call out tradeoffs and failure modes clearly in PR description.

## Releasing

Releases are driven by [`cargo-release`](https://github.com/crate-ci/cargo-release). Install it once per machine:

```bash
cargo install cargo-release
```

Cut a release from `main` with a clean working tree:

```bash
# Dry run first (no side effects); LEVEL is `minor` or `patch`:
cargo release LEVEL

# When it looks right, execute:
cargo release LEVEL --execute
```

While the version is below 1.0, choose the level by what users will notice since the last tag:

- `minor` (0.6.2 to 0.7.0): changed behaviour or API, including newly supported formats. A file
  that was one entry before then opens as a container and is extracted as a folder.
- `patch` (0.6.2 to 0.6.3): only fixes, documentation and internal changes, after which existing
  callers and scripts get the results they already relied on.

If one change calls for `minor`, the release is `minor`. An explicit `X.Y.Z` also works. What happens:

1. Workspace version in `Cargo.toml` is bumped — both the `unretro` crate and the `unretro-python` wheel inherit it (via `version.workspace = true` and `pyproject.toml`'s `dynamic = ["version"]`), so crates.io, PyPI, and Python's `__version__` stay in lockstep automatically.
2. `cargo publish --dry-run` runs locally to catch packaging regressions before the tag lands.
3. A single bump commit is created with message `chore: release v{version}`.
4. An annotated `v{version}` tag is created.
5. The commit and tag are pushed to `origin/main`, which triggers `.github/workflows/release.yml`:
   - The `wait-for-ci` job waits for the **CI** and **Sample Data Tests** runs of the release commit on `main`. Nothing is built or published until both pass.
   - A draft GitHub release is created.
   - `cargo publish` ships `unretro` to crates.io.
   - Wheels + sdist are built and uploaded to PyPI via Trusted Publishing.
   - Cross-platform CLI binaries are built and attached to the release.
   - The release is un-drafted once every step succeeds.

### When CI is red on the release commit

`wait-for-ci` fails as soon as either run finishes without success, or after 75 minutes if they have not both passed. Nothing has been published at that point.

- **Flaky or infrastructure failure:** rerun the failed CI jobs, wait until the run is green, then use "Re-run failed jobs" on the release run. The gate reads the latest attempt.
- **Real failure:** the tag points at a broken commit, so a rerun cannot help. Fix it on `main` and release the next version. The unused version number is skipped, and its tag can be deleted.

### First publish of a new crate name

The CI crates.io token is scoped to "update existing crates" only — it **cannot** claim a new crate name on crates.io. This is intentional: it prevents a compromised workflow from squatting names. The first `cargo publish` for any new crate name (or a brand-new fork) must be run locally by someone whose token has the `publish-new` scope:

```bash
cargo publish --package unretro
```

After that, subsequent releases flow through `cargo release` + CI as normal. The `publish-crate` job is idempotent — it detects when the tagged version is already on crates.io and skips the upload rather than failing, so a local publish followed by a tag push Just Works.

### Guardrails

- Workstations never publish for ongoing releases. `cargo release` has `publish = false` configured in `release.toml`; CI is the only publisher for versions after the first.
- `unretro-python` has `publish = false` in its `Cargo.toml`, so `cargo publish` refuses to push it to crates.io.
- `cargo release` refuses to run unless the branch is `main` and the tree is clean.
- The release workflow's `verify` job double-checks that the tag matches `Cargo.toml`'s workspace version before any publishing happens, and its `wait-for-ci` job requires green CI and sample data runs for exactly the tagged commit.

If you need to yank a bad crates.io release, use `cargo yank --version X.Y.Z --package unretro`. Wheels on PyPI can be yanked via the project's web UI; the release on GitHub can be deleted or re-drafted.

## Commenting and Rustdoc Policy

Keep comments terse and high-signal.

- Use `///`/`//!` for public API and module-level public context only.
- Private items should default to no docs unless there is non-obvious intent.
- Use inline `//` only for invariants, binary-format quirks, edge-case behavior, or safety constraints.
- Do not add comments that restate what the code already shows.
- Put architecture and operational explanations in markdown docs (`docs/ARCHITECTURE.md`, `docs/USAGE.md`), not long source comments.
- Keep `SAFETY:` comments explicit and local to each `unsafe` block.

## Archive editing

Run for any writer change:

```bash
cargo test --test common_edit --test pak_edit
cargo test --all-features --test gzip_edit --test compress_edit --test wrapper_edit --test zstd -- --include-ignored
```

The second command needs system `gzip`, `tar`, `uncompress`, `bzip2`, `xz` and `zstd`.
The Zstandard reader and writer are native Rust. The system tool only provides independent test vectors and verifies output. Run `cargo test --lib formats::common::pieces` for streamed TAR and cpio reads.

Each writer has format-specific tests for its admitted layouts. A writer rejects what it cannot preserve. Keep the [writable format matrix](docs/USAGE.md#editing-archives) current.

| Change | Also check |
|---|---|
| Transactions | Mixed add, replace and delete across archive boundaries; staged reads and the committed result |
| Resource limits or name handling | A nested case |
| Compression | The [method-preservation audit](docs/COMPRESSION-ROUNDTRIPS.md#reproduce) (recorded method and recovered bytes) |
| Concatenated streams | Per-stream settings; independent extraction of the complete logical file |
| UDIF | Compressed run types and the recovered volume |
| ARC and ZOO | `cargo test --all-features --test arc_zoo_edit` with `unar` installed; with `UNRETRO_SAMPLES`, it edits every archive in `dos/arc` and `dos/zoo`, if present. `lsar` misreads some intact archives ([ARC](docs/arc/README.md#15-observed-implementation-gaps)) |
| StuffIt X | `cargo test --all-features --test stuffitx_edit` with `unar` installed, whose walker checks elements, index and recovery data on its own; `cargo test --lib stuffitx` for each method and filter. `unar` misreads catalogs that StuffIt 7 wrote ([key 10](docs/stuffitx/container.md#10-observed-implementation-gaps)) |
| DiskDoubler | `cargo test --all-features --test diskdoubler_edit` with `unar` installed, and with `UNRETRO_SAMPLES`. `unar` does not read uncompressed files in archives, split files or delta type 2 |
| cpio and xar | `cargo test --all-features --test cpio_edit --test xar_edit` on macOS, so that `cpio`, `ditto` and `xar` read the output; `7zz` as well |
| 7z | `cargo test --all-features --test sevenzip_edit` with `7zz` installed, which tests and lists the output; blocks without changes stay the same bytes |
| Dates, modes, DOS attributes and Mac metadata | `cargo test --test 'attribute_*'` on macOS with `unar` installed, so that `lsar`, `ditto` and `/usr/bin/tar` read the output |
| New or removed folders | `cargo test --all-features --test '*folder_edit'` with `unar` and `7zz` installed; a new folder shared by several added files |
| Filesystem writers | Changed bytes with an independent tool; the allocation map |
| HFS and HFS Plus volumes | `cargo test --all-features --test hfs_volume_edit --test hfsplus_volume_edit --test mac_volume_edit`, whose auditors read the volume on their own; `hls` and `hcopy` of hfsutils (HFS) or `7zz t` (HFS Plus) on an edited image file. Never mount an image to check it |
| Publication (Linux) | Access-control preservation, clean commits, atomic publication |
| Directory publication | `cargo test --all-features --test directory_edit --test optical_track_edit` on a filesystem with unnamed temporary files and directory exchange; post-exchange sync failures in the Linux unit tests |

New codecs are clean-room: write them from prose specifications, interface descriptions and binary vectors, not from other implementations' source, and use independent executables as black boxes for interoperability checks.
