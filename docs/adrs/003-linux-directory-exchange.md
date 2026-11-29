---
status: Active
date: 2026-11-25
---

# ADR-003: Atomic exchange of a directory containing a file set

## Decision

Publish edits to a set of sibling files by exchanging the named directory with a prepared sibling using Linux `renameat2(RENAME_EXCHANGE)`.

**Applies to:** Transactions opened on a named, flat directory of regular files. The caller controls the directory and its parent and coordinates writers.

**Constraints:** Stage each output in an unnamed inode, reproduce its supported access controls, sync it, then link it into the staging directory. Sync the completed directory and check the source identities and versions before the exchange. Sync both directories participating in the exchange before reclaiming the previous generation. Attempt both syncs. If either fails, preserve the previous generation and report that publication occurred with durability unknown. The caller cannot retry the consumed transaction. Directory sources have no single-file byte representation.

**Exceptions:** Refuse unsupported metadata, hard-linked files, symbolic links and subdirectories. Ordinary archive publication continues to use ADR-002.

**Enforced by:** `tests/directory_edit.rs`.

## Context

Formats such as CUE/BIN and AppleDouble can store related bytes under separate names. Readers opening the named directory after a crash need a complete generation of the set.

## Options considered

Sequential file renames can expose a mixture after a crash. A generation manifest requires each reader to understand the manifest; existing archive tools and emulators open ordinary file names.

## Consequences

The directory and its files acquire new inodes. A changed transaction requires enough space to stage the complete directory. A crash can leave a hidden sibling directory for later cleanup. A reader needing a stable view across multiple independent opens must coordinate with the writer.

## Related

[ADR-002](002-linux-archive-replacement.md)
