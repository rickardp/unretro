# Installer package fixtures

All contents are generated: `App` (`app data` and a line feed) and `docs/readme` (`line 0` to `line 399`).

`bundles.tar.gz` holds one package folder for each older layout:

| Package | Payload | Made with |
|---|---|---|
| `Next.pkg` | `Next.tar.Z`, a tar with 225-byte name and link fields that also holds a 132-byte path and a symbolic link | a script that follows the headers of NeXT's own packages, then `compress` |
| `Split.pkg` | the same file cut into `Split.tar.Z.1` and `Split.tar.Z.2` | `split` |
| `Cheetah.pkg` | `Cheetah.pax.gz`, odc cpio | `cpio`, `gzip` |
| `Jaguar.pkg` | `Contents/Resources/Jaguar.pax.gz` | the same file |
| `Leopard.pkg` | `Contents/Archive.pax.gz` | the same file |
| `Plain.pkg` | `Contents/Archive.pax`, not compressed, ustar | `tar` |
| `Meta.mpkg` | `Contents/Packages/Part.pkg/Contents/Archive.pax.gz` | the same file as in `Leopard.pkg` |

`flat.pkg` is from `productbuild` on macOS 27.0.1. It joins `legacy.pkg` (`pkgbuild --compression legacy`) and `large.pkg` (`pkgbuild --large-payload --min-os-version 12.0 --scripts`), whose payload is called `LargeSegmentedPayload`.
