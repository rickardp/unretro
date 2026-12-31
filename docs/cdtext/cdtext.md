# CD-TEXT

Statements marked **DECISION** are choices of this reader, not facts about the format.

## 1. Packs

CD-TEXT is a sequence of 18-byte packs, at most 256 in each of at most eight language
blocks.

| Offset | Size | Content |
|--:|--:|---|
| 0 | 1 | Type, `80` to `8F` |
| 1 | 1 | Track of the first string that has bytes in the pack; 0 is the disc |
| 2 | 1 | Sequence number, counted in each block |
| 3 | 1 | Bit 7: double-byte characters. Bits 4 to 6: block. Bits 0 to 3: characters of the first string that are in earlier packs, 15 for 15 or more |
| 4 | 12 | Payload |
| 16 | 2 | Checksum, big-endian: CRC with polynomial `1021`, initial value 0, over bytes 0 to 15, inverted |

| Type | Content | Used as |
|---|---|---|
| `80` | Title | title, album |
| `81` | Performer | performer |
| `82` | Songwriter | songwriter |
| `83` | Composer | composer |
| `84` | Arranger | arranger |
| `85` | Message | message |
| `87` | Genre: a big-endian 16-bit number, then text | genre: the text, else the name of the number |
| `8E` | Catalogue number (disc), ISRC (track) | catalogue number, ISRC |
| `8F` | Size information; its first byte in the pack of "track" 0 is the character set of the block: `00` ISO 8859-1, `01` ASCII, `80` MS-JIS | character set |
| others | Disc identification, tables of contents, reserved | ignored |

Strings of one type follow each other through its packs, for the disc and then for each
track, each ended by a zero byte. A string that is a single TAB repeats the one before.

Reading (**DECISION**):

- A pack with a wrong checksum is left out. The string it breaks and those lost with it
  have no value; the next pack says which track it continues with.
- The first block in a single-byte character set that has any text is used. MS-JIS and
  other double-byte blocks are not decoded, so a disc with only such a block has no text.
- Control characters are removed and values cut at 512 characters: a value of the disc is
  repeated in every track, and an image must not be able to multiply its size.
- A catalogue number must be 13 digits, not all zero, an ISRC 12 letters and digits.

## 2. Where it is stored

- **NRG:** the `CDTX` chunk is packs. The catalogue number and the ISRCs of the `DAOI` and
  `DAOX` chunks are used where the CD-TEXT has none.
- **Cue sheet, commands:** `TITLE`, `PERFORMER`, `SONGWRITER`, `COMPOSER`, `ARRANGER`,
  `MESSAGE` and `GENRE`, for the disc before the first `TRACK` and for a track after its
  own; `CATALOG` before the first `TRACK`, `ISRC` after one; `REM GENRE`, `REM DATE` and `REM COMPOSER`, which rippers write. The first
  of several equal commands counts.
- **Cue sheet, `CDTEXTFILE`:** a file of packs beside the sheet, found by the rules for
  track files. It may start with a four-byte header and end with a zero byte. Values of
  the sheet's commands go first (**DECISION**). A file that is missing, larger than eight
  full blocks or not of this form is ignored. It is still listed as a file of its own.

## 3. Names

**DECISION.** An audio track is `trackNN.wav`, or `trackNN - Title.wav` when it has a
title. The title is cut at 120 bytes, and characters that are separators, control
characters or not allowed in Windows file names become `_`. The number keeps names
unique. Data tracks are always `trackNN.img`.
