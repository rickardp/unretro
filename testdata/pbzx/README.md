# pbzx fixtures

All contents are generated. No byte was edited after the tools wrote them.

| Fixture | Made on macOS 27.0.1 with | Holds |
|---|---|---|
| `payload.pbzx` | the `Payload` of a package from `pkgbuild --compression latest --min-os-version 12.0` | an `odc` cpio archive in one `.xz` chunk: `App` (`app data` and a line feed), `docs/readme` (`line 0` to `line 399`) and the AppleDouble files that `pkgbuild` adds |
| `blocks.pbzx` | `aa archive -a lzma -b 16k -include-field typ,pat,dat` | an Apple Archive of 99,252 bytes in seven chunks: one stored, six `.xz` |

Python's `lzma` module decodes every chunk to its declared size. The content of `blocks.pbzx` equals the output of the same `aa` command with `-a raw`; its MD5 is `21063f2262948e03f958d241b68ed4b4`.
