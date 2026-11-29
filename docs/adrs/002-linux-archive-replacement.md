---
status: Active
date: 2026-11-24
---

# ADR-002: Atomic replacement of an archive on Linux

## Decision

Build the new root archive in a linkable `O_TMPFILE` on the destination filesystem. Finish the archive and sync the file before giving it a name. At commit, use `linkat()` to create a fresh temporary name in the destination directory, immediately followed by `renameat()` over the original.

**Applies to:** Replacement of an existing archive on Linux filesystems supporting linkable unnamed files and atomic replacement.

**Constraints:** Keep the original in place until the rename. Skip publication for clean transactions. Preserve effective access controls on changed roots or fail before publication. A failed file commit returns the staged transaction. The caller decides whether to sync the containing directory for durability.

**Exceptions:** The publication strategy on other platforms and filesystems is open.

## Context

A crash during encoding must preserve the original archive. An unnamed file also avoids leaving a partially written staging file in the directory.

## Options Considered

A named temporary file supports more filesystems, but a crash during encoding can leave a partial temporary file behind. Linking directly to the destination works only when the name is free.

## Consequences

The rename is the single publication point. A crash between linking and renaming can leave a complete temporary archive alongside the original. If the rename fails, the writer can remove the temporary name.
