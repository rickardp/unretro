# LHA and ARJ expansion-limit edit fixtures

Synthetic archives with an empty stored `other.bin` and a `blank.bin` of 16,776,960 bytes of `A` (256 blocks of 65,535 literals from a one-symbol Huffman stream):

| File | `blank.bin` method |
|---|---|
| `blank.lha` | `-lh5-` |
| `blank.arj` | ARJ method 1 |

`tests/lha_arj_edit.rs` edits or deletes `other.bin` and checks that `blank.bin` stays readable within the reader's expansion and transaction limits.
