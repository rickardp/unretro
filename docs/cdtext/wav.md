# Audio tracks as WAVE files

The content of an audio track entry is a RIFF WAVE file. All numbers are little-endian.

| Offset | Size | Content |
|--:|--:|---|
| 0 | 4 | `RIFF` |
| 4 | 4 | Size of the file less 8 |
| 8 | 8 | `WAVEfmt ` |
| 16 | 4 | 16 |
| 20 | 16 | Format 1 (PCM), 2 channels, 44,100 Hz, 176,400 bytes per second, 4 bytes per frame, 16 bits |
| 36 | 4 | `data` |
| 40 | 4 | Size of the samples, a multiple of 2352 |
| 44 | | Samples, 16-bit signed, left before right |

A `LIST` chunk of type `INFO` follows when the disc has text for it: `INAM` title, `IART`
performer (else that of the disc), `IPRD` title of the disc, `IGNR` genre, `ICRD` date,
`ICMT` message and `ITRK` two-digit track number. The values are UTF-8 and end in a zero
byte. It is behind the samples so that they are at offset 44 in every track.

A track of more than 4,294,901,759 bytes does not fit the size fields and is reported,
not listed.

## Edits

A replacement is a RIFF WAVE file in the same format (also written as
`WAVE_FORMAT_EXTENSIBLE`) with exactly as many bytes of samples as the track. The chunks
may be in any order that has `fmt ` before `data`. Only the samples are stored: the image
keeps its own text, and tags in the replacement are not used.
