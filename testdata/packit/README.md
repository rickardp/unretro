# PackIt fixture

| File | Contents |
|---|---|
| `two-members.pit` | The test vector of section 7 of `docs/packit/README.md`, generated for that document: `a.txt` (stored, data fork `hello`, resource fork `01 02`) and `b` (Huffman coded, data fork `aaaabbc`). `lsar -t` 1.10.7 accepts it. |

`manifest.tsv` has the path, size and FNV-1a 64 hash of the data forks, from the plain text of that vector. The resource fork has no resource map, so it is not listed.
