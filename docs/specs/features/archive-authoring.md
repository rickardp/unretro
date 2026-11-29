---
status: Implemented
maturity: Validated
module: src/formats/dos/rar/
related_adrs:
  - 002-linux-archive-replacement
---

# Dependent entries in solid RAR archives

## Overview

Replacing a member of a solid RAR archive can require rebuilding later entries, the entire archive and its enclosing containers. The amount of rewriting is an implementation cost. Other writers are described in the [writable format matrix](../../USAGE.md#editing-archives).

## User stories

An author can replace one or more files in a solid archive and recover every other file with its original contents and metadata.

## Requirements

- Determine dependencies from the format. Rebuild every affected entry and derived structure, including sizes, checksums, offsets and indexes. Copy packed records only where their meaning is independent of the edit.
- For solid RAR, decode the original group in order with its original history. Feed the original contents or staged replacements, as appropriate, to an encoder with its own output history. Preserve member order, names, supported metadata and solid grouping. Reuse original compression settings where supported.
- Apply all staged edits to the same generation. The writer may rebuild the complete archive whenever that simplifies correctness. Publish only after the entire transaction succeeds under the configured resource limits.

## Implementation state

The old-format, classic and RAR5 writers rebuild affected solid members. Integration tests cover multiple staged edits, nested archives, stored members between compressed entries, independent groups and failure while writing a successor. The ignored audit, and other tests when `UNRETRO_UNRAR` is set, verify edited archives with UnRAR. [Compression audit and scope](../../COMPRESSION-ROUNDTRIPS.md)

## Acceptance criteria

- Use a solid group where a later file actually references bytes in an earlier file. Replace the earlier file with different contents and a different length. An independent extractor must recover the replacement and the original bytes of every untouched file. Verify member order, metadata, and solid flags.
- Repeat with two staged edits in the same group and an edit inside a nested archive. Verify an untouched member between the edits and a member following both.
- For RAR5, exercise a stored file between two dependent compressed members and a subsequent group with fresh history. A stored file does not reset the original decoder's history. [RAR5 solid groups](../../rar/rar5-compression.md#112-solid-groups)
- Inject a failure while encoding a later dependent file. The published original remains intact. [Atomic archive publication](../../adrs/002-linux-archive-replacement.md)
