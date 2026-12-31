# StuffIt X codec vectors

Packed streams for the compression methods in [`docs/stuffitx/codecs.md`](../../docs/stuffitx/codecs.md) and
[`brimstone.md`](../../docs/stuffitx/brimstone.md). Each `.bin` file is the complete packed data of one element, **without** any
archive structure. They are the vectors printed in [`codec-vectors.md`](../../docs/stuffitx/codec-vectors.md), which also tells how to
generate the contents.

Origin: made from synthetic data by an encoder written for the specification, and decoded alike by two separate decoders
and, except for `x1.bin`, by `unar` 1.10.7. No byte comes from a real archive.

`manifest.tsv` has the columns *file*, *method* (algorithm key 1 of the element), *size* and *crc32* of the
unpacked data (CRC-32 as in ZIP) and *contents*.
