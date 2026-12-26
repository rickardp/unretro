# Microsoft Cabinet format specification

This directory specifies how to read Microsoft Cabinet files (`.cab`, signature
`MSCF`): single cabinets, multi-cabinet sets, cabinets inside self-extracting
programs, and all four compression methods.

## 1. Purpose and provenance

- These documents are a **prose specification** for a clean-room
  implementation. The authors could read existing decoders (libmspack, 7-Zip);
  the reader in this repository is written **from these documents only**, by
  implementers who do not read those decoders. The documents therefore contain
  no program code and no pseudo-code, only prose, tables of constants, worked
  examples and test vectors.
- The container, MSZIP and LZX are publicly documented by Microsoft. Quantum
  is not; it rests on public reverse-engineering notes and the two decoders.
- The rules were checked against about 2,900 cabinets listed and about 1,100
  decoded, dated 1994 to 2012.
- Where a public document or an existing tool is wrong, the correct behaviour is
  given and the difference recorded (section 14; `compression.md` sections 6.9
  and 8).

## 2. Documents

| Order | Document | Contents |
|--:|---|---|
| 1 | `README.md` (this file) | Container, names, dates, checksum, sets, embedded cabinets, outcomes, decisions, safety |
| 2 | [`compression.md`](compression.md) | None, MSZIP, Quantum, LZX: decoder contract, tables, traced examples, test vectors |

Specimens are in the unretro-samples repository under `data/corpus/cab/`
(`MANIFEST.tsv`: expected members, sizes, CRC-32; `SOURCES-NOTE.md`: origins).
Paths such as `sets/split/` below refer to it.

## 3. Conventions

All integers are **unsigned and little-endian** unless stated. u8, u16 and u32
have 1, 2 and 4 bytes. All offsets stored in a cabinet count from the first
byte of its signature, also when the cabinet lies inside another file.
Hexadecimal bytes are written `4D 53`; hexadecimal numbers 0x1234 or, in tables,
plain. "Must" states a requirement on the implementation.

Evidence labels:

| Label | Meaning |
|---|---|
| public spec | Stated by a published Microsoft document or RFC |
| observed | Seen in genuine cabinets |
| reference decoder | Known only from the behaviour of libmspack or 7-Zip |
| crafted | Confirmed only on files built for this work |
| DECISION, D*n* | A choice of this specification, listed in section 5 |

**Terms.** *Set*: cabinets with the same set identifier, numbered in order.
*Folder*: a unit of compression, not a directory. *Block*: one CFDATA, or a
split CFDATA after joining. *Member*: one stored file.

## 4. Outcomes a reader reports

| Outcome | When |
|---|---|
| not a cabinet | The header checks of section 6.1 fail. Nothing is listed |
| corrupt listing | The header is valid but folders or files cannot be parsed fully. Members parsed so far may be listed, marked as incomplete |
| corrupt member | The blocks a member needs are damaged, inconsistent or undecodable |
| checksum mismatch | A needed block fails its checksum (a form of corrupt) |
| missing volume | The member starts in an earlier, or ends in a later, cabinet that is not available |
| unsupported method | Type 4 to 15 |
| limit exceeded | A limit of section 12 or of the caller |

A failure affects only the members that need the damaged block or a later block
in the same folder. Members that lie completely in earlier blocks, or in other
folders, must stay readable. *(D1)*

## 5. Decisions

| Id | Decision | Where |
|---|---|---|
| D1 | Damage is confined to the affected part of one folder | 4 |
| D2 | Only version 1.3 is accepted | 6.1 |
| D3 | The file table is read at its stored offset, wherever that is | 8 |
| D4 | Member names without the UTF flag are decoded by the caller's code page rule; default Windows-1252 | 8.3 |
| D5 | Names with the UTF flag: standard UTF-8 plus paired surrogates; errors become U+FFFD | 8.3 |
| D6 | A checksum is accepted if it is right with **or** without the reserve bytes | 10 |
| D7 | A wrong checksum is an error, not a warning | 10 |
| D8 | Next and previous names are used only when a folder really continues; visited cabinets are remembered | 9 |
| D9 | Reserved bits in the compression type are ignored for None and MSZIP and must be zero for Quantum and LZX | 7.2 |
| D10 | More than 65535 blocks in a folder are read on in a single cabinet | 7.3 |
| D11 | Input running out is "corrupt"; no invented bits | compression.md 1 |
| D12 | Unused packed bytes are ignored | compression.md 1 |
| D13 | References before the folder start, or beyond the window, are "corrupt" when used | compression.md 1, 6.6 |
| D14 | Short blocks before the last: accepted for None and MSZIP only | compression.md 1 |
| D15 | An MSZIP block may lack its final mark | compression.md 4.1 |
| D16 | Incomplete deflate codes are "corrupt", apart from single or absent distance codes | compression.md 4.2 |
| D17 | MSZIP's early short stored form is accepted when the length fits exactly | compression.md 4.3 |
| D18 | A Quantum code value outside its range is "corrupt" | compression.md 5.2 |
| D19 | Quantum may look at most 16 zero bits past the block | compression.md 5.2 |
| D20 | Quantum and LZX matches crossing a block end are "corrupt" | compression.md 5.5, 6.2 |
| D21 | Empty LZX blocks are accepted | compression.md 6.4 |
| D22 | LZX trees must be complete; the length tree may be empty | compression.md 6.5 |
| D23 | The LZX pad byte may be in the next CFDATA | compression.md 6.7 |
| D24 | An LZX E8 size with the top bit set is "corrupt" | compression.md 6.8 |
| D25 | Identical entries for one continued member are listed once | 9.3 |
| D26 | Embedded cabinets are found by scanning and validating, not by reading resources | 11 |

## 6. Cabinet header

### 6.1 Fixed part

36 bytes at offset 0. *(public spec)*

| Offset | Type | Field | Rule |
|--:|---|---|---|
| 0 | 4 bytes | Signature `4D 53 43 46` ("MSCF") | Required |
| 4 | u32 | Reserved 1 | 0; see below |
| 8 | u32 | **cbCabinet**, total size of this cabinet | At least 36 |
| 12 | u32 | Reserved 2 | 0 |
| 16 | u32 | **coffFiles**, offset of the first CFFILE | At least 36, below cbCabinet |
| 20 | u32 | Reserved 3 | 0 |
| 24 | u8 | Version, minor | 3 |
| 25 | u8 | Version, major | 1 |
| 26 | u16 | **cFolders**, number of CFFOLDER entries | At least 1 |
| 28 | u16 | **cFiles**, number of CFFILE entries | At least 1 |
| 30 | u16 | **flags** | Below |
| 32 | u16 | **setID** | Same in all cabinets of a set; else arbitrary |
| 34 | u16 | **iCabinet**, position in the set | First is 0 |

| Flag | Meaning |
|---|---|
| 1 | PREV: names of the previous cabinet follow |
| 2 | NEXT: names of the next cabinet follow |
| 4 | RESERVE: reserve sizes follow |

- **Versions.** Every cabinet found, from Windows NT 3.5 (1994) on, is 1.3. No
  description of another version is known. Any other version is "not a
  cabinet". *(observed; D2)*
- The three reserved fields were zero in every genuine cabinet. For a file that
  begins with the signature, nonzero values are ignored; when scanning
  (section 11) they rule the candidate out. Other flag bits: the same.
- If the available data ends before cbCabinet, the listing is still possible
  when the tables are present; members with missing blocks are "corrupt". Do
  not refuse the file as a whole. *(D1)*
- **Trailing data** after cbCabinet is ignored. It is common: a digital
  signature (PKCS #7) follows many signed cabinets (`mixed/BRANDING.CAB`,
  `mszip/ie4sound.cab`). *(observed)*
- A file starting with "ISc(" (`49 53 63 28`) is an InstallShield cabinet, an
  unrelated format with the same extension.

### 6.2 Optional part

In this order, directly after offset 36. *(public spec)*

If RESERVE:

| Type | Field |
|---|---|
| u16 | cbCFHeader, size of the header reserve (0 to 60000) |
| u8 | cbCFFolder, reserve after each CFFOLDER (0 to 255) |
| u8 | cbCFData, reserve inside each CFDATA (0 to 255) |
| bytes | The header reserve, cbCFHeader bytes |

If PREV: the previous cabinet's file name, then the previous disk's label. If
NEXT: the next cabinet's file name, then the next disk's label. Each is a string
of up to 255 bytes and a NUL. Labels may be empty. More than 255 bytes without a NUL is
"corrupt".

Without RESERVE all three sizes are 0. The contents of reserves belong to the
application and are skipped. Real sizes: 20 bytes (location of the signature),
100, 128, 6144 (signature inside the header). *(observed)* A header reserve
above 60000 is accepted if it fits in the cabinet.

## 7. Folders

### 7.1 CFFOLDER

cFolders entries follow directly after the optional header part. *(public
spec)*

| Offset | Type | Field |
|--:|---|---|
| 0 | u32 | **coffCabStart**, offset of the folder's first CFDATA |
| 4 | u16 | **cCFData**, number of CFDATA of this folder in this cabinet |
| 6 | u16 | **typeCompress** |
| 8 | cbCFFolder bytes | Folder reserve |

A folder with cCFData 0 is valid if its members are all empty. *(crafted;
`names/`)* Its offset is then not checked.

### 7.2 Compression type

| Bits (0 is lowest) | Meaning |
|---|---|
| 0 to 3 | 0 None, 1 MSZIP, 2 Quantum, 3 LZX; others "unsupported method" (15 is reserved as an error mark) |
| 4 to 7 | Quantum: compression level 1 to 7, not needed for decoding; ignore |
| 8 to 12 | Window exponent. Quantum 10 to 21, LZX 15 to 21 |
| 13 to 15 | Reserved |

*(public spec: SDK document and SDK header constants)*

Examples: 0x0001 MSZIP; 0x1503 LZX with 2 MiB; 0x0F03 LZX with 32 KiB; 0x1572
Quantum level 7 with 2 MiB; 0x1112 Quantum level 1 with 128 KiB.

For None and MSZIP all bits above 3 are ignored. For Quantum and LZX a nonzero
reserved bit or an exponent out of range is "corrupt". Bits 4 to 7 are ignored
for LZX. *(D9)*

### 7.3 CFDATA

The folder's CFDATA entries lie one after another from coffCabStart. *(public
spec)*

| Offset | Type | Field |
|--:|---|---|
| 0 | u32 | **csum**, checksum, 0 if absent |
| 4 | u16 | **cbData**, number of packed bytes here |
| 6 | u16 | **cbUncomp**, unpacked size of the block; 0 marks the first part or a middle part of a split block |
| 8 | cbCFData bytes | Data reserve |
| 8 + cbCFData | cbData bytes | Packed bytes |

- cbUncomp is at most 32768. All blocks except the last of a folder normally
  hold exactly 32768. *(public spec; observed)* For shorter ones see
  `compression.md` section 1.
- Limits on the packed bytes of a joined block: 32768 for None (and equal to
  cbUncomp); 32780 for MSZIP; 38912 for Quantum and LZX. More is "corrupt".
  *(public spec for the first two; reference decoder for the last)*
- cbUncomp 0 is valid only in the last CFDATA of a folder that continues in the
  next cabinet (section 9.2). Anywhere else it is "corrupt".
- A CFDATA extending beyond cbCabinet, or beyond the available bytes, makes it
  and everything after it in the folder unavailable.

**More than 65535 blocks.** The count is 16 bits, but some large Microsoft
cabinets hold more blocks in a folder; Windows reads them. DECISION D10: if the
folder belongs to one cabinet only and a member needs bytes beyond the counted
blocks, and cCFData is 65535 or the counted blocks were all full, continue with
the next CFDATA while it lies inside cbCabinet and before any other folder's
coffCabStart. *(reference decoder; no specimen)* A reader may leave this out and
report "corrupt member" instead.

## 8. Files

### 8.1 CFFILE

cFiles entries, one after another from **coffFiles**. *(public spec)*

| Offset | Type | Field |
|--:|---|---|
| 0 | u32 | **cbFile**, unpacked size |
| 4 | u32 | **uoffFolderStart**, offset of the member in the unpacked folder |
| 8 | u16 | **iFolder** |
| 10 | u16 | **date** |
| 12 | u16 | **time** |
| 14 | u16 | **attribs** |
| 16 | bytes | **szName**: 1 to 255 bytes and a NUL |

The table normally follows the folders directly, but it may be elsewhere; the
stored offset decides. *(D3; `layout/gap-before-files.cab` lists hidden1.txt
and hidden2.txt)*

| iFolder | Meaning |
|---|---|
| 0 to cFolders - 1 | That folder |
| 0xFFFD | Folder 0; the member began in the previous cabinet |
| 0xFFFE | The last folder; the member continues in the next cabinet |
| 0xFFFF | The only folder; began before and continues after. cFolders must be 1 |
| other | Corrupt |

A member's data are the bytes uoffFolderStart to uoffFolderStart + cbFile of
the folder's unpacked stream. The sum must not overflow and must not exceed
65535 times 32768 (2147450880); members needing more than the folder yields are
"corrupt". Members are normally in ascending order without gaps. Gaps, overlaps and
other orders are accepted. An empty member needs no folder data at all.

A single bad entry (folder index out of range) does not hide the others. An
entry that cannot be parsed (missing NUL, end of data) ends the list.

### 8.2 Date, time and attributes

*(public spec)*

- date: bits 9 to 15 year minus 1980, bits 5 to 8 month (1 to 12), bits 0 to 4
  day (1 to 31).
- time: bits 11 to 15 hour, bits 5 to 10 minute, bits 0 to 4 seconds divided by 2.
- Local time of the packer, zone unknown. An impossible value (month 0, day 0,
  hour above 23 and so on) means "no date", not an error.

| Attribute | Meaning |
|---|---|
| 0x01 | Read-only |
| 0x02 | Hidden |
| 0x04 | System |
| 0x20 | Archive |
| 0x40 | To be run after extraction. **Never act on it** |
| 0x80 | The name is UTF-8 |

Other bits are ignored.

### 8.3 Names

- The path separator is the backslash (0x5C). There are no entries for
  directories. *(public spec, observed)*
- **With attribute 0x80** the name is UTF-8. The SDK describes the 1 to
  3 byte forms only, so a writer following it stores a character above U+FFFF
  as two 3-byte surrogates. DECISION D5: accept 1 to 4 byte UTF-8; combine a
  high and a following low surrogate, each in 3-byte form; replace every other
  invalid sequence (single surrogates, overlong forms, stray bytes) by U+FFFD.
- **Without it** the name is in the packer's code page, which is not recorded.
  Shift-JIS, Windows-1252 and others occur; in Shift-JIS the second byte of a
  character can be 0x5C, so split paths only **after** decoding. DECISION D4:
  bytes below 0x80 are ASCII; if there are others, decode by the caller's code
  page, by default Windows-1252. Do not guess UTF-8 without the flag.
- Forward slashes occur in some cabinets as separators too; treat both as
  separators. *(crafted)*
- Names are hostile input: absolute paths, drive letters and `..` parts must be
  made harmless with the rest of the library's path rules. Two members can have
  the same name. `names/dirwalk-vulns.cab` has examples.

## 9. Multi-cabinet sets

### 9.1 Structure

*(public spec, observed)*

A set is a series of cabinets with equal setID and iCabinet 0, 1, 2 and so on.
Each has its own complete header, folders, files and blocks. A folder can run
over two or more cabinets. It is then the **last** folder of one cabinet and the
**first** of the next; a cabinet in the middle can consist of a single folder
that does both.

A folder continues from cabinet k to cabinet k+1 when cabinet k has members
with iFolder 0xFFFE or 0xFFFF, and cabinet k+1 has members with 0xFFFD or
0xFFFF. The complete folder is the CFDATA series of the last folder in k followed by
that of folder 0 in k+1, and so on. Compression type must be equal in all
pieces; otherwise the member is "corrupt". Reserve sizes can differ.

If only one side marks the folder as continued, do not join. Its members are
"missing volume".

### 9.2 Split blocks

A CFDATA can be divided at any byte:

- Each part except the last has cbUncomp 0. The last part has the real unpacked size
  of the whole block.
- A part with cbUncomp 0 is the last CFDATA of its folder in its cabinet; its
  continuation is the first CFDATA of folder 0 in the next cabinet.
- **Join the packed bytes of all parts first, then decompress once.** The
  "CK" of an MSZIP block is only in the first part.
- A block can have more than two parts (`sets/basic/`: 190 bytes in five
  parts of 38, U = 190 in the last).
- Each part has its own checksum over its own bytes and its own sizes
  (section 10).
- The division can also fall between two blocks. The last cbUncomp is then
  not 0 and the next cabinet starts with a new block.

Example `sets/win95/`: the last CFDATA of WIN95_02.CAB has cbData 1420,
cbUncomp 0 and checksum 0; the first of WIN95_03.CAB has cbData 10620 and
cbUncomp 32768. The joined block has 12040 packed bytes.

### 9.3 Listing a set

- Every member that touches a cabinet is in that cabinet's file table, so a
  continued member appears in each cabinet it spans, with the **same** cbFile and
  uoffFolderStart. DECISION D25: after joining, entries of the same folder with
  equal offset, size, name and date are one member.
- Offsets count from the start of the complete folder, not from its part in this
  cabinet.
- A cabinet opened alone is legal. Members of folders that began earlier are
  "missing volume", because decoding needs the folder's first block. Other
  folders are readable (`sets/last/IENT_5.CAB`: one member unavailable, five
  readable).
- Members of a folder that continues in a missing next cabinet are readable up
  to the last complete block.

### 9.4 Finding the other cabinets

- The stored names are plain file names in the same directory. Compare without
  regard to case (`win95_03.cab` in the header, `WIN95_03.CAB` on disk). Reject
  names with separators.
- Accept a candidate only if its setID is equal and its iCabinet is one more
  (or one less) than the current one.
- **Only open another cabinet when a folder really continues into it.** The NEXT
  flag alone proves nothing: `mszip/comcat.cab` names a non-existing "OrcF.tmp",
  and `lzx/HotStrip-w21-self-next.cab` names itself. *(observed)*
- Remember the cabinets already used. The self-naming example puts
  cabextract 1.11 into an endless loop. *(D8)*
- The PREV name is less reliable than NEXT. It names the cabinet where the
  continued member **began**, or is stale. Prefer to look for all cabinets
  with the same setID and order them by iCabinet. *(observed)*
- A set can also have cabinets with no continued folder between them; they are
  then independent and need not be joined.

## 10. Checksum

*(public spec; the reserve question from the reference decoders)*

The checksum is an exclusive OR of 32-bit words. Two runs are made, the second
starting with the result of the first (the first starts with 0):

1. The cbData packed bytes of this CFDATA entry as stored (its own part only,
   not the joined block).
2. The bytes from cbData up to the packed bytes: 4 bytes (cbData, cbUncomp) and,
   if present, the data reserve.

In each run, whole groups of four bytes are little-endian numbers. The 1 to 3
bytes left at the end of a run form one more number **in the opposite order**:

| Left over | Number |
|---|---|
| b0 | b0 |
| b0 b1 | b0 times 256 + b1 |
| b0 b1 b2 | b0 times 65536 + b1 times 256 + b2 |

A stored value of 0 means "no checksum" and is always accepted. *(public
spec)* Windows 95 setup cabinets have it in the first part of split blocks.
*(observed)*

**Reserve bytes.** The SDK text and 7-Zip include the data reserve in run 2;
libmspack uses only the four bytes. All reserves seen were filled with zeros,
which makes the two equal. DECISION D6: accept if either is right. Crafted
cabinets with nonzero reserves confirm the difference: 7-Zip 26.01 rejects a
checksum without them, cabextract 1.11 one with them, and both read a cabinet
whose reserve bytes cancel out (`testdata/cab/reserve*.cab`). *(crafted)*

A mismatch is an error for every member that needs the block. *(D7)* Real
example: an altered Windows CE installer has one stale block checksum, and
cabextract and 7-Zip both reject it.

Worked examples:

| Specimen | Packed bytes | XOR of whole words | Tail bytes, number | Result of run 1 | Run 2 word | Checksum |
|---|--:|---|---|---|---|---|
| `none/hello-2files.cab` | 151 | 303B5720 | `0A 0D 0A`, 0A0D0A | 30315A2A | 00970097 | **30A65ABD** |
| `none/Data1.cab` | 1 | 00000000 | `31`, 31 | 00000031 | 00010001 | **00010030** |
| `mszip/RASSETUP.CN_` | 63 | 4DAAFDF7 | `6C 1C 00`, 6C1C00 | 4DC6E1F7 | 0061003F | **4DA7E1C8** |
| `lzx/dat255-raw-odd.cab` | 114 | DF0AE916 | `32 00`, 3200 | DF0ADB16 | 005D0072 | **DF57DB64** |
| `lzx/ccc-raw-even.cab` | 48 | 81549B7D | none | 81549B7D | 001C0030 | **81489B4D** |

## 11. Cabinets inside other files

### 11.1 Where they are

| Kind | Location | Specimen |
|---|---|---|
| IExpress / WEXTRACT programs (1996 on) | A PE resource of type RCDATA (10) named "CABINET". Neighbours: TITLE, RUNPROGRAM, POSTRUNPROGRAM, EXTRACTOPT, FILESIZES, LICENSE, FINISHMSG, REBOOT, SHOWWINDOW, UPROMPT, PACKINSTSPACE, ADMQCMD, USRQCMD | `sfx/ieakicw.exe` |
| Earliest stub (August 1995) | Resource with the string type "CABINET" and name "CABINET", with DISKTABLE and UNCOMPSIZE | none kept |
| Windows NT service pack programs | In the raw bytes of the last section (.rsrc) after the resources, not named in the resource directory; a few bytes may follow the cabinet | `sfx/iehelp.exe` |
| EXTRACT.EXE joined with a cabinet (documented method) | Directly after the DOS program; later cabinets of the set are separate files | `sfx/dos-stub-plus-cab.exe` (crafted) |
| Signed programs | As above; a certificate table can follow the cabinet | none kept |

*(observed, except where marked)*

### 11.2 How to find them

DECISION D26: scan for the signature `4D 53 43 46` from the start of the file and
validate each hit. This covers all the kinds above. Reading the PE resource
directory is optional.

The stub programs contain the signature in their own code (in both real
specimens twice, for example at 0x48FA and 0x4CEC of `sfx/ieakicw.exe`), so
validation is essential. A hit is a cabinet only if all hold:

1. Reserved 1, 2 and 3 are 0; version is 1.3; flags is at most 7.
2. cFolders and cFiles are at least 1; cbCabinet is at least 36 and fits in the
   remaining bytes; coffFiles is at least 36 and below cbCabinet.
3. The optional header part, all folder entries and the first CFFILE parse
   inside cbCabinet, and the first iFolder is valid (including 0xFFFD to
   0xFFFF).

After a valid cabinet continue the search at its end (offset plus cbCabinet).
After a false hit continue 4 bytes further on. The search must skip cabinets nested in
a valid one: those are members or parts of members. A program can hold more than one
cabinet; list each.

A truncated download fails rule 2. A reader may accept a cabinet that is cut
off when the file itself starts with the signature (section 6.1), but not when
scanning.

Expected results:

| Specimen | File size | False hits | Cabinet at | cbCabinet |
|---|--:|---|--:|--:|
| `sfx/ieakicw.exe` | 108544 | 0x48FA, 0x4CEC | 0x14F04 | 16244 |
| `sfx/iehelp.exe` | 49221 | 0x1437, 0x184E | 0x5400 | 27713 |
| `sfx/dos-stub-plus-cab.exe` | 656 | none | 0x200 | 144 |

`layout/search.cab` holds 24 top-level cabinets by this rule, the first at 0x6,
the second at 0xAE; twelve others are nested in them and are not hits.

The first byte after the cabinet can belong to anything; do not require it to
be the end of the file.

## 12. Safety requirements

| Id | Requirement |
|---|---|
| C1 | Check every offset and count against both the available bytes and cbCabinet, with arithmetic that cannot overflow, before reading |
| C2 | Allocate in proportion to bytes present, not to declared counts or sizes. cbFile, cFiles, cFolders and cCFData are claims |
| C3 | Many members can point at the same folder range (overlaps are legal), so total output can be far larger than the folder. Apply the caller's total output limit to delivered bytes |
| C4 | Decoding a folder again for each of its members costs quadratic time. Decode each folder once in order of offset, or keep the decoder between members |
| C5 | Bound the number of cabinets in a set (iCabinet is 16 bits), of joined parts per block (stop when the joined length exceeds the limit of section 7.3) and of scan hits. Every step must advance |
| C6 | Many folders can share the same coffCabStart. Do not decode a folder no member asks for |
| C7 | Cabinets inside cabinets count against the caller's nesting limit |
| C8 | Never run a program from a cabinet or act on attribute 0x40 or RUNPROGRAM resources |
| C9 | A folder can unpack to almost 2 GiB. Produce it as a stream or within a limit; never reserve that size at once |

The decoders' requirements are in `compression.md` section 7. `bad/` holds
malformed files; each must end quickly with an error or a partial listing.

## 13. Worked example

`none/hello-2files.cab`, the example of the public SDK document, 253 bytes.

| Offset | Bytes | Meaning |
|--:|---|---|
| 0x00 | `4D 53 43 46` `00 00 00 00` | Signature, reserved |
| 0x08 | `FD 00 00 00` `00 00 00 00` | cbCabinet 253 |
| 0x10 | `2C 00 00 00` `00 00 00 00` | coffFiles 0x2C |
| 0x18 | `03 01` | Version 1.3 |
| 0x1A | `01 00` `02 00` `00 00` | 1 folder, 2 files, no flags |
| 0x20 | `22 06` `00 00` | setID 0x0622, iCabinet 0 |
| 0x24 | `5E 00 00 00` `01 00` `00 00` | Folder 0: blocks at 0x5E, 1 block, None |
| 0x2C | `4D 00 00 00` `00 00 00 00` `00 00` | File: 77 bytes at 0 in folder 0 |
| 0x36 | `6C 22` `BA 59` `20 00` | 1997-03-12, 11:13:52, archive |
| 0x3C | `68 65 6C 6C 6F 2E 63 00` | "hello.c" |
| 0x44 | `4A 00 00 00` `4D 00 00 00` `00 00` | File: 74 bytes at 77 in folder 0 |
| 0x4E | `6C 22` `E7 59` `20 00` | 1997-03-12, 11:15:14, archive |
| 0x54 | `77 65 6C 63 6F 6D 65 2E 63 00` | "welcome.c" |
| 0x5E | `BD 5A A6 30` | Checksum 0x30A65ABD (section 10) |
| 0x62 | `97 00` `97 00` | 151 packed, 151 unpacked |
| 0x66 | 151 bytes | Data. hello.c has CRC-32 7CCF384B, welcome.c 5559FA01 |

UTF-8 names, `names/utf8-contents.cab`: attribs `A0 00`, name bytes
`C3 9C 62 75 6E 67 5C 47 72 C3 BC C3 9F 65 20 E2 82 AC 2E 74 78 74 00`:
directory "Übung", file "Grüße €.txt", 7 bytes "first" CR LF, CRC-32 A6EA1331.

## 14. Observed implementation gaps

Not to be imitated.

| Tool | Observation |
|---|---|
| cabextract 1.11 | Endless loop on a cabinet that names itself as next |
| cabextract 1.11 | Ignores coffFiles and reads the file table directly after the folders |
| 7-Zip 26.01 | Rejects a short stored block that is not the last |
| 7-Zip 26.01 | Reports a missing next volume because of the NEXT flag though no member continues |
| both | See `compression.md` section 8 for decoder faults |

## 15. Unverified points

- Versions other than 1.3 and folders with more than 65535 blocks: no
  specimen.
- Data reserves with nonzero bytes: none seen in genuine files. Whether the
  checksum covers them stays open, because the two tools disagree (section 10).
- Quantum windows 2^11 to 2^14 and 2^16, and LZX windows 2^16 and 2^17, in
  genuine files: none among about 32,900 cabinets whose type was looked up. All
  are covered by crafted files that cabextract and 7-Zip also read.
- The LZX pad byte in the following CFDATA (D23): never seen in genuine files;
  confirmed with both tools on a crafted one (`compression.md` section 6.7).
- The short stored form of MSZIP (D17) has no confirmation from another tool.

## 16. Sources

- Microsoft Cabinet SDK documentation (Microsoft Cabinet Format, MSZIP, LZX,
  MakeCAB, FCI/FDI), learn.microsoft.com, previous versions, bb417343. Public.
- The type constants of the public SDK header fci.h, checked in the Wine
  project's own include file of that name (constants only).
- libmspack and cabextract, github.com/kyz/libmspack, commit 4df0e3d2 (cabd.c,
  system headers, test files and their notes). Read by the authors only.
- 7-Zip 26.01, Archive/Cab. Read by the authors only.
- cabextract 1.11 and 7-Zip 26.01 as black boxes.
- Genuine cabinets found through discmaster.textfiles.com.
- Compression sources: `compression.md` section 9.

## 17. Clean-room feedback

Added by the implementers, who worked from these documents, the specimens and
black-box runs of cabextract 1.11 and 7-Zip 26.01 only. All 147 members of the
corpus manifest decode as listed, and no rule had to be corrected. The
following was unclear or is new.

- **Where to look for embedded cabinets (section 11.2).** Scanning a whole file
  for the signature also finds cabinets stored in other archives, for example
  behind the stub of a ZIP self-extractor. The reader therefore looks only at
  the part of a program that its own headers account for (sections of a PE
  file, segments and resources of an NE file, pages of a plain DOS program) and
  directly after it or after a cabinet found, with a gap of at most 16 bytes.
  All three `sfx/` specimens satisfy this. In a file that is no program the
  first cabinet must begin within the first 64 bytes; `layout/search.cab` has it
  at 6.
- **Direction of joining (section 9.4).** A cabinet whose first folder began
  earlier is joined backwards by its PREV name, accepting any lower iCabinet
  because that name can be the one where the member began, and then forwards
  through the NEXT names. If that chain does not reach the cabinet that was
  opened, the earlier ones are given up.
- **Members of a joined folder that begin in the later cabinet.** They have
  iFolder 0 there, not 0xFFFD, if they do not themselves cross the boundary.
  7-Zip 26.01 extracts such a member; cabextract 1.11 leaves it out without a
  message (crafted, `testdata/cab/set-2.cab`).
- **Zero-length members** are listed even when their folder is damaged or its
  method is unknown, following section 8.1.
- **End of a Quantum block (`compression.md` section 5.2).** Counting the 16
  bits of look-ahead, 7-Zip 26.01 accepts a block only if between two and nine
  bits remain unread: the block is one byte longer than the bits need when these
  end at a byte boundary or one bit before it. This explains the zero byte
  that sometimes follows. cabextract does not check it, and neither does this
  reader.
- **Quantum windows 2^11 to 2^16 (section 15).** Crafted blocks for every window
  from 2^10 to 2^21, with matches at the distance W, decode alike in cabextract,
  7-Zip and this reader (`testdata/cab/windows.cab`). So do longer ones that
  wrap every window and use every symbol of every model
  (`testdata/cab/quantum-*.cab`, corpus `quantum-crafted/`); for 2^10 to 2^16
  all nine models are also halved and sorted. A genuine cabinet with 2^15 was
  found later (`quantum/CNMSTSR-w15.SM_`) and decodes alike too.
- **Final mark of MSZIP (`compression.md` section 4.1).** The two rules "finished
  once U bytes are produced" and "output that would exceed U is corrupt" meet in
  a block that goes on after exactly U bytes. The reader stops there and does
  not look at the rest; only a match that itself crosses U is an error.
