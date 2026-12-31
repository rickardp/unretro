# StuffIt X format specifications: index

Specification of the StuffIt X archive format (`.sitx`), written for a
clean-room implementation: prose, tables and test vectors only, no program
code. The implementation is to be written from these documents alone.

| File | Contents |
|---|---|
| [`container.md`](container.md) | Signature, wrappers, bit order, P2 numbers, elements, sections, forks, solid streams, catalog (names, dates, Finder information, permissions, comments), checksums, the redundancy layer, encryption recognition, index and locator, test archive |
| [`filters.md`](filters.md) | Preprocessing filters: English text, BIFF, x86, M68k, TIFF; list of filters that are only known by name |
| [`codecs.md`](codecs.md) | Compression methods: range decoders, block sorting, Cyanide, Darkhorse, Deflate variant, Blend, the scrambled store, Iron; what was verified; sources |
| [`brimstone.md`](brimstone.md) | Method 0, Brimstone (PPMd variant), needed for nearly every catalog |
| [`codec-vectors.md`](codec-vectors.md) | Test vectors for all compression methods |

Reading order: `container.md` sections 2 to 6, then `codecs.md` sections 1 and 2.1 with
`brimstone.md` (nearly every catalog uses it), then the rest.

The constant word list (dictionary) of the English filter is not in this
repository, as nothing grants its use: see `filters.md` section 2.5. unretro
reports the streams that need it as unsupported and leaves their files out.

Evidence labels are defined in `container.md` section 1. Sources and their
licences are listed at the end of each document. No vendor source was used.

Unsupported on purpose, to be reported by name: compression 7 (JPEG) and 11
(PNG), filters 3, 5, 7 and 8, all encryption, `StuffIt?` files,
multi-part StuffIt X.
