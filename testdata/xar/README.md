# xar fixtures

The tree is that of [the cpio fixtures](../cpio/README.md). `App` also has a resource fork (one `TEXT` resource, ID 128, `one`) and Finder info (`APPL`, `TEST`, flags 0x2100).

`/usr/bin/xar` of macOS 27.0.1 wrote the archives. No byte was edited afterwards.

| Fixture | Compression | Checksums |
|---|---|---|
| `gzip.xar` | zlib | SHA-1 |
| `bzip2.xar` | bzip2 | SHA-256 |
| `none.xar` | none | SHA-512 |

The `com.apple.provenance` attributes come from macOS. The archives hold no user, group or device fields.
