# Synthetic cabinet fixtures

Every cabinet here is synthetic: all contents are generated (numbered text, x86-like byte patterns, zeros, seeded pseudo-random bytes) and no byte comes from a real cabinet or file. The cabinets were written by purpose-made Python scripts with their own MSZIP (through zlib), Quantum and LZX encoders, built from the format description in `docs/cab/`. The scripts are deliberately not part of this repository.

`MANIFEST.tsv` lists the members of each cabinet in stored order with size, CRC-32 and compression method, all taken from the generated contents. `cabextract` 1.11 and 7-Zip 26.01 extract the same bytes, except where noted.

| File | Covers |
|---|---|
| `methods.cab` | One folder each: stored, MSZIP (two blocks with shared history), Quantum with a 64 KiB window, LZX with a 64 KiB window (verbatim, aligned and uncompressed blocks, an odd one with its pad byte, translated calls, blocks running over frames) |
| `windows.cab` | One folder for every Quantum window from 2^10 to 2^21 and every LZX window from 2^15 to 2^21, each with matches at the largest distance (the window size, less 3 for LZX) |
| `set-1.cab`, `set-2.cab` | Two-part set, reserve areas in the first part only. An MSZIP folder runs over both, its first block split between them. `third.txt` lies in the continued folder but is listed in the second cabinet alone; `cabextract` leaves it out, 7-Zip extracts it. The second cabinet stores the name of the first in upper case |
| `program.exe` | A 512-byte inert stub that contains the signature once more, a cabinet, and seven bytes after it. One name is UTF-8, one Windows-1252. 7-Zip does not open it, `cabextract` lists both members |
| `quantum-wrap.cab` | One folder for each Quantum window from 2^10 to 2^16, unpacking to more than twice the window. All 256 literals, all seven selectors, every length slot and every position slot of all three position models with the smallest and largest extra bits, distances of exactly the window size after it has wrapped, sources and (up to 2^14) targets that straddle its end, two to five blocks |
| `quantum-models.cab` | Quantum, window 2^12, 11 blocks, about 14,400 symbols: each of the nine models is halved and sorted at least once, the selector model sorted a second time |
| `lzx-wrap.cab` | LZX windows 2^15 to 2^17, each unpacking to 2.2 times the window: every position slot, all three repeated distances, verbatim and aligned blocks, distances up to the maximum, the window size less 3, with lengths that 7-Zip copies correctly |
| `lzx-max-distance.cab` | The same with matches of any length at the maximum distance. 7-Zip gives wrong bytes without an error where such a match is longer than 8 bytes and its length modulo 8 is 1 to 4; `cabextract` gives the source data |
| `lzx-pad.cab` | Uncompressed LZX blocks of odd size that end exactly with a 32 KiB block: pad byte in the same CFDATA, pad byte as the first byte of the next CFDATA, and no pad byte at the end of the folder |
| `reserve.cab` | One folder for each method, 13 nonzero reserve bytes in every CFDATA. The bytes are chosen so that they do not alter the checksum |
| `reserve-summed.cab`, `reserve-not-summed.cab` | Five nonzero reserve bytes, included in the checksum in the first (accepted by 7-Zip only) and left out in the second (accepted by `cabextract` only) |
