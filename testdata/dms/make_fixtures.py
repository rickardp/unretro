#!/usr/bin/env python3
"""Builds the fixtures of this directory; see README.md.

usage: make_fixtures.py OUTDIR [XDMS]

An encoder for DMS archives, written from docs/dms/dms.md alone; section
numbers below refer to it. No tool is needed to build. With XDMS, the path of
an xDMS 1.3.2 binary, every archive is also unpacked with it and compared with
what was packed.
"""

import gzip
import heapq
import os
import random
import struct
import subprocess
import sys
import tempfile

DD, HD, PC_HD, PC_DD = 11264, 22528, 18432, 9216
SIMPLE, QUICK, MEDIUM, DEEP, HEAVY1, HEAVY2 = 1, 2, 3, 4, 5, 6
BANNER, DIZ = 0xFFFF, 80
KEEP, TABLES, RLE = 1, 2, 4
WINDOW = {QUICK: 256, MEDIUM: 16384, DEEP: 16384, HEAVY1: 4096, HEAVY2: 8192}


def crc16(data):
    crc = 0
    for byte in data:
        crc ^= byte
        for _ in range(8):
            crc = crc >> 1 ^ (0xA001 if crc & 1 else 0)
    return crc


def fnv64(data):
    value = 0xCBF29CE484222325
    for byte in data:
        value = (value ^ byte) * 0x100000001B3 & 0xFFFFFFFFFFFFFFFF
    return "%016x" % value


# --- run-length stage (8.1) --------------------------------------------------


def rle(data):
    out = bytearray()
    i = 0
    while i < len(data):
        value = data[i]
        n = 1
        while i + n < len(data) and data[i + n] == value and n < 0xFFFF:
            n += 1
        if n > 254:
            out += bytes([0x90, 0xFF, value, n >> 8, n & 255])
        elif n > 3 or (value == 0x90 and n > 1):
            out += bytes([0x90, n, value])
        elif value == 0x90:
            out += b"\x90\0"
        else:
            out += bytes([value]) * n
        i += n
    return bytes(out)


# --- bit output and prefix codes ---------------------------------------------


class Bits:
    def __init__(self):
        self.text = []
        self.count = 0

    def put(self, value, n):
        assert 0 <= value < 1 << n or n == value == 0
        if n:
            self.text.append(format(value, "0%db" % n))
            self.count += n

    def bytes(self):
        text = "".join(self.text)
        text += "0" * (-len(text) % 8)
        return int("1" + text, 2).to_bytes(len(text) // 8 + 1, "big")[1:] if text else b""


def position_code():
    """11.1: value -> (code, length)."""
    table = {}
    for first, last, length, code in (
        (0, 0, 3, 0b000), (1, 3, 4, 0b0010), (4, 11, 5, 0b01010),
        (12, 23, 6, 0b100100), (24, 47, 7, 0b1100000), (48, 63, 8, 0b11110000),
    ):
        for value in range(first, last + 1):
            table[value] = (code + value - first, length)
    return table


POSITION = position_code()


def huffman_lengths(counts):
    """Code lengths of a complete code for at least two symbols."""
    heap = [(n, s, (s,)) for s, n in sorted(counts.items())]
    heapq.heapify(heap)
    lengths = dict.fromkeys(counts, 0)
    while len(heap) > 1:
        a, b = heapq.heappop(heap), heapq.heappop(heap)
        for s in a[2] + b[2]:
            lengths[s] += 1
        heapq.heappush(heap, (a[0] + b[0], min(a[1], b[1]), a[2] + b[2]))
    return lengths


def canonical(lengths):
    """13.3: symbol -> (code, length)."""
    assert sum(2 ** (31 - n) for n in lengths.values()) == 2 ** 31
    codes, code, last = {}, 0, 0
    for n, s in sorted((n, s) for s, n in lengths.items()):
        code <<= n - last
        codes[s] = (code, n)
        code, last = code + 1, n
    return codes


class Tree:
    """12: the adaptive code, as places holding ('leaf', symbol) or a child pair."""

    def __init__(self):
        self.weight = [1] * 314
        self.node = [~s for s in range(314)]  # ~symbol for a leaf, else first child place
        for k in range(313):
            self.weight.append(self.weight[2 * k] + self.weight[2 * k + 1])
            self.node.append(2 * k)
        self.rebuilds = 0
        self.link()

    def link(self):
        self.leaf = [0] * 314
        self.parent = [0] * 627
        for place in range(627):
            self.attach(place)

    def attach(self, place):
        node = self.node[place]
        if node < 0:
            self.leaf[~node] = place
        else:
            self.parent[node] = self.parent[node + 1] = place

    def code(self, symbol):
        place, bits = self.leaf[symbol], []
        while place != 626:
            bits.append(place & 1)
            place = self.parent[place]
        return int("".join(map(str, reversed(bits))), 2), len(bits)

    def update(self, symbol):
        if self.weight[626] == 32768:
            self.rebuild()
        p = self.leaf[symbol]
        while True:
            q = p
            while q < 626 and self.weight[q + 1] == self.weight[p]:
                q += 1
            if q != p:
                self.node[p], self.node[q] = self.node[q], self.node[p]
                self.attach(p)
                self.attach(q)
            self.weight[q] += 1
            if q == 626:
                return
            p = self.parent[q]

    def rebuild(self):
        self.rebuilds += 1
        entries = [((w + 1) // 2, n) for w, n in zip(self.weight, self.node) if n < 0]
        for k in range(313):
            weight = entries[2 * k][0] + entries[2 * k + 1][0]
            at = max(i for i, e in enumerate(entries) if e[0] <= weight) + 1
            entries.insert(at, (weight, 2 * k))
        self.weight = [w for w, _ in entries]
        self.node = [n for _, n in entries]
        self.link()


# --- dictionary stage (9 to 13) ----------------------------------------------


class Packer:
    """The state of a decoder, kept in step with it. A token is an int for a
    literal, or (length, distance)."""

    def __init__(self):
        self.last = 0
        self.lit = self.dist = None
        self.stats = {}
        self.spell_out = False  # never use the "last distance" symbol
        self.reset()

    def reset(self):
        self.buffer = bytearray(16384)
        self.position = {QUICK: 251, MEDIUM: 16318, DEEP: 16324, HEAVY1: 0}
        self.tree = Tree()
        self.written = 0

    def note(self, what, n=1):
        self.stats[what] = self.stats.get(what, 0) + n

    def view(self, mode):
        """The window, oldest byte first."""
        w = WINDOW[mode]
        p = self.position[min(mode, HEAVY1)] % w
        return bytes(self.buffer[p:w] + self.buffer[:p])

    def tokens(self, mode, data, shortest=None, longest=None):
        w = WINDOW[mode]
        low = {QUICK: 2, MEDIUM: 3, DEEP: 3, HEAVY1: 3, HEAVY2: 3}[mode]
        high = {QUICK: 5, MEDIUM: 66, DEEP: 60, HEAVY1: 256, HEAVY2: 256}[mode]
        low, high = shortest or low, longest or high
        full = self.view(mode) + data
        out, i = [], 0
        while i < len(data):
            best = None
            n = low
            while n <= min(high, len(data) - i):
                at = full.rfind(data[i:i + n], i, i + w + n - 1)
                if at < 0:
                    break
                best = (n, i + w - at)
                while n < min(high, len(data) - i) and full[at + n] == data[i + n]:
                    n += 1
                best = (n, i + w - at)
                n += 1
            out.append(best or data[i])
            i += best[0] if best else 1
        return out

    def store(self, mode, tokens):
        """Runs the tokens through the dictionary and returns what they give."""
        w, key = WINDOW[mode], min(mode, HEAVY1)
        p, out = self.position[key], bytearray()
        for token in tokens:
            if isinstance(token, int):
                length, distance = 1, None
            else:
                length, distance = token
                assert 1 <= distance <= w
                if distance > len(out):
                    self.note("matches into an earlier track or before the start")
            for _ in range(length):
                value = token if distance is None else self.buffer[(p - distance) % w]
                self.buffer[p % w] = value
                out.append(value)
                p += 1
        gap = {QUICK: 5, MEDIUM: 66, DEEP: 60}.get(mode, 0)
        self.position[key] = (p + gap) % (8192 if key == HEAVY1 else w)
        return bytes(out)

    def encode(self, mode, tokens, flags=0, lit=None, dist=None):
        """Packed bytes and, per token, the number of bits used after it."""
        bits, ends = Bits(), []
        if mode >= HEAVY1:
            self.heavy(mode, tokens, bits, ends, flags, lit, dist)
        for token in tokens if mode < HEAVY1 else ():
            literal = isinstance(token, int)
            if mode == DEEP:
                symbol = token if literal else token[0] + 253
                bits.put(*self.tree.code(symbol))
                self.tree.update(symbol)
            else:
                bits.put(literal, 1)
                if literal:
                    bits.put(token, 8)
            if not literal:
                length, v = token[0], token[1] - 1
                if mode == QUICK:
                    bits.put(length - 2, 2)
                else:
                    if mode == MEDIUM:
                        bits.put(*POSITION[length - 3])
                    bits.put(*POSITION[v >> 8])
                bits.put(v & 255, 8)
            ends.append(bits.count)
        return bits.bytes(), ends

    def heavy(self, mode, tokens, bits, ends, flags, lit, dist):
        special = 13 if mode == HEAVY1 else 14
        items, last = [], self.last
        for token in tokens:
            if isinstance(token, int):
                items.append((token, None, 0, 0))
                continue
            v = token[1] - 1
            if v == last and not self.spell_out:
                s, extra = special, 0
                self.note("last distance used")
            else:
                s = v.bit_length()
                extra = max(s - 1, 0)
                last = v
            items.append((token[0] + 253, s, v & (1 << extra) - 1, extra))
        self.last = last
        if flags & TABLES:
            self.lit = self.table(bits, [i[0] for i in items], 9, 5, lit)
            self.dist = self.table(bits, [i[1] for i in items if i[1] is not None], 5, 4, dist)
        for symbol, s, value, extra in items:
            bits.put(*self.lit[symbol])
            if s is not None:
                bits.put(*self.dist[s])
                bits.put(value, extra)
            ends.append(bits.count)

    @staticmethod
    def table(bits, used, count_bits, length_bits, lengths):
        counts = {}
        for s in used:
            counts[s] = counts.get(s, 0) + 1
        if lengths is None:
            if len(counts) < 2:
                symbol = next(iter(counts), 0)
                bits.put(0, count_bits)
                bits.put(symbol, count_bits)
                return {symbol: (0, 0)}
            lengths = huffman_lengths(counts)
        n = max(lengths) + 1
        bits.put(n, count_bits)
        for s in range(n):
            bits.put(lengths.get(s, 0), length_bits)
        return canonical(lengths)

    def fits(self, mode, tokens):
        """Whether the tables of an earlier track have codes for the tokens."""
        if self.lit is None:
            return False
        special, last = 13 if mode == HEAVY1 else 14, self.last
        for token in tokens:
            if isinstance(token, int):
                if token not in self.lit:
                    return False
                continue
            v = token[1] - 1
            s = special if v == last else v.bit_length()
            last = v
            if token[0] + 253 not in self.lit or s not in self.dist:
                return False
        # With single-symbol tables the track might have no packed bytes at all,
        # which DMS does not read back.
        return len(self.lit) > 1

    def track(self, mode, data, keep):
        """One whole track: (packed, intermediate size, flags)."""
        flags = KEEP if keep else 0
        if mode == 0:
            result = data, len(data), flags
        elif mode == SIMPLE:
            result = rle(data), len(rle(data)), flags
        else:
            middle = rle(data)
            if mode >= HEAVY1:
                if len(middle) < len(data):
                    flags |= RLE
                else:
                    middle = data
            tokens = self.tokens(mode, middle)
            if mode >= HEAVY1:
                if self.fits(mode, tokens):
                    self.note("tracks without tables")
                else:
                    flags |= TABLES
            packed, _ = self.encode(mode, tokens, flags)
            assert self.store(mode, tokens) == middle
            result = packed, len(middle), flags
        if not keep:
            self.note("rebuilds of the tree", self.tree.rebuilds)
            self.reset()
        return result


# --- archives (3, 4, 6, 7, 14, 15) -------------------------------------------


def track_header(number, packed, middle, size, flags, mode, checksum):
    head = struct.pack(">2sHHHHHBBHH", b"TR", number, 0, len(packed), middle, size,
                       flags, mode, checksum & 0xFFFF, crc16(packed))
    return head + struct.pack(">H", crc16(head))


class Section:
    """A file header, its records, and what a reader has to find in them."""

    def __init__(self, size=DD, info=0, creator=204, disk_type=1, disk_type2=1,
                 identifier=b" PRO", key=None, carry=None, mode=6):
        self.size, self.info, self.creator, self.key = size, info, creator, key
        self.types, self.identifier, self.mode = (disk_type, disk_type2), identifier, mode
        self.packer = Packer()
        if carry:
            self.packer.last = carry.packer.last
        self.records, self.cylinders, self.joined = [], {}, bytearray()
        self.damaged, self.texts, self.files, self.unpacked = [], [], [], 0

    def record(self, number, packed, middle, data, flags, mode, checksum=None):
        packed = bytes(packed)
        if self.key is not None and number != DIZ:
            stored = bytearray()
            for byte in packed:
                stored.append(byte ^ self.key & 255)
                self.key = (self.key >> 1) + stored[-1] & 0xFFFF
            packed = bytes(stored)
        checksum = sum(data) if checksum is None else checksum
        self.records.append(
            track_header(number, packed, middle, len(data), flags, mode, checksum) + packed)
        self.unpacked += len(data)

    def disk(self, number, data, mode, keep=True):
        assert len(data) == self.size
        packed, middle, flags = self.packer.track(mode, data, keep)
        self.record(number, packed, middle, data, flags, mode)
        self.put(number, data)

    def put(self, number, data):
        self.cylinders[number] = data
        self.joined += data

    def text(self, number, data, mode=0):
        packed, middle, flags = Packer().track(mode, data, False)
        self.record(number, packed, middle, data, flags, mode)
        kind = {BANNER: "banner", DIZ: "diz", 0: "advert"}[number]
        self.texts.append((kind, data, self.records[-1]))

    def file(self, name, data, mode=6, record=None, reset_every=0, leftover=(3, 6, 0x1234)):
        record = record or name
        self.record(999, record, len(record), record, *leftover)
        for i in range(0, len(data), DD):
            piece = data[i:i + DD]
            keep = i + DD < len(data) and not (reset_every and (i // DD + 1) % reset_every == 0)
            packed, middle, flags = self.packer.track(mode, piece, keep)
            self.record(1000 + i // DD, packed, middle, piece, flags, mode)
        self.files.append((name, data))
        self.unpacked = len(data)

    def header(self, **change):
        numbers = [n for n in self.cylinders] or [0]
        head = struct.pack(
            ">4s4sIIHHIIHHHHHHHIHHHH", b"DMS!", self.identifier, self.info, 0x2D9D6280,
            min(numbers), max(numbers), sum(len(r) - 20 for r in self.records), self.unpacked,
            40, 68, 2, 0, 1, self.types[1], 1418, 60, self.creator,
            200 if 7 in self.types else 111, self.types[0], self.mode)
        return head + struct.pack(">H", crc16(head[4:]))

    def bytes(self):
        return self.header() + b"".join(self.records)

    def image(self, without=()):
        out = bytearray(self.size * max(80, max(self.cylinders) + 1))
        for number, data in self.cylinders.items():
            if number not in without:
                out[number * self.size:(number + 1) * self.size] = data.ljust(self.size, b"\0")
        return bytes(out)


# --- contents ----------------------------------------------------------------

WORDS = """amiga blitter copper paula denise agnus chip fast sector cylinder boot block kick
start work bench shell disk drive track head motor index gap sync raster sprite audio
channel sample volume period modulo""".split()


def prose(seed, size):
    r = random.Random(seed)
    out, n = "", 1
    while len(out) < size:
        out += "%d %s\n" % (n, " ".join(r.choice(WORDS) for _ in range(r.randint(4, 9))))
        n += 1
    return out[:size].encode()


def binary(seed, size):
    """Bytes with short and long runs and many 0x90."""
    r = random.Random(seed)
    out = bytearray()
    while len(out) < size:
        value = r.choice((0x90, 0, 0xFF, r.randrange(256), r.randrange(256)))
        out += bytes([value]) * r.choice((1, 1, 1, 2, 3, 4, 7, 254, 255, 256))
    return bytes(out[:size])


def files(seed):
    return [
        ("notes.txt", prose(seed, 2600), 17),
        ("runs.bin", binary(seed, 7000), 44),
        ("again.txt", prose(seed, 1900) + b"\x90 end\n", 505),
        ("empty", b"", 700),
        ("last.txt", prose(seed + 1, 700), -4),
    ]


def amigados(name, contents, sectors=11, dostype=0):
    """An OFS (dostype 0) or FFS (1) volume; the number after each file is its
    first block, counted from the end if negative."""
    total = 160 * sectors
    root, bitmap = total // 2, total // 2 + 1
    blocks = [bytearray(512) for _ in range(total)]
    used = {0, 1, root, bitmap}

    def longs(block, *pairs):
        for index, value in pairs:
            struct.pack_into(">I", blocks[block], 4 * index if index >= 0 else 512 + 4 * index,
                             value & 0xFFFFFFFF)

    def seal(block, index):
        longs(block, (index, 0))
        longs(block, (index, -sum(struct.unpack(">128I", blocks[block]))))

    def pascal(block, offset, text):
        blocks[block][offset:offset + 1 + len(text)] = bytes([len(text)]) + text

    date = (-23, 5000), (-22, 720), (-21, 0)
    for file_name, data, at in contents:
        header = block = at % total
        size = 488 if dostype == 0 else 512
        parts = [data[i:i + size] for i in range(0, len(data), size)]
        assert len(parts) <= 72
        spots = range(header + 1, header + 1 + len(parts))
        assert used.isdisjoint([header, *spots])
        used.update([header, *spots])
        key = file_name.encode("latin-1")
        value = len(key)
        for c in key.upper():
            value = value * 13 + c & 0x7FF
        slot = 6 + value % 72
        chain = struct.unpack_from(">I", blocks[root], 4 * slot)[0]
        longs(root, (slot, header))
        longs(header, (0, 2), (1, header), (2, len(parts)), (4, parts and header + 1 or 0),
              (-47, len(data)), *date, (-4, chain), (-3, root), (-1, -3))
        pascal(header, 512 - 80, key)
        for i, part in enumerate(parts):
            block = header + 1 + i
            longs(header, (77 - i, block))
            if dostype == 0:
                longs(block, (0, 8), (1, header), (2, i + 1), (3, len(part)),
                      (4, block + 1 if i + 1 < len(parts) else 0))
                blocks[block][24:24 + len(part)] = part
                seal(block, 5)
            else:
                blocks[block][:len(part)] = part
        seal(header, 5)
    longs(root, (0, 2), (3, 72), (-50, -1), (-49, bitmap), *date, (-10, 5000), (-9, 720),
          (-7, 5000), (-6, 720), (-1, 1))
    pascal(root, 512 - 80, name.encode())
    seal(root, 5)
    for i in range(total - 2):
        if i + 2 not in used:
            at = 4 + 4 * (i // 32)
            word = struct.unpack_from(">I", blocks[bitmap], at)[0] | 1 << i % 32
            struct.pack_into(">I", blocks[bitmap], at, word)
    seal(bitmap, 0)
    boot = bytearray(b"DOS" + bytes([dostype, 0, 0, 0, 0]) + struct.pack(">I", root)).ljust(1024, b"\0")
    value = 0
    for word in struct.unpack(">256I", boot):
        value += word
        value = (value & 0xFFFFFFFF) + (value >> 32)
    struct.pack_into(">I", boot, 4, value ^ 0xFFFFFFFF)
    blocks[0][:], blocks[1][:] = boot[:512], boot[512:]
    return b"".join(blocks)


def fat12(sectors, media, per_cluster, fat_size, entries, name, data):
    """An MS-DOS floppy with one file."""
    total = 160 * sectors
    boot = bytearray(512)
    boot[:3] = b"\xEB\x3C\x90"
    boot[3:11] = b"MSDOS5.0"
    struct.pack_into("<HBHBHHBHHHII", boot, 11, 512, per_cluster, 1, 2, entries, total, media,
                     fat_size, sectors, 2, 0, 0)
    boot[36:62] = struct.pack("<BBBI11s8s", 0, 0, 0x29, 0x12345678, b"DMS PC     ", b"FAT12   ")
    boot[510:] = b"\x55\xAA"
    clusters = -(-len(data) // (512 * per_cluster))
    chain = [0xF00 | media, 0xFFF] + [i + 3 for i in range(clusters - 1)] + [0xFFF]
    fat = bytearray(512 * fat_size)
    for i, value in enumerate(chain):
        at = i * 3 // 2
        word = value << 4 if i & 1 else value
        fat[at] |= word & 255
        fat[at + 1] |= word >> 8
    directory = struct.pack("<11sBBBHHHHHHHI", name, 0x20, 0, 0, 0, 0x1C5C, 0, 0, 0x6000, 0x1C5C,
                            2, len(data)).ljust(32 * entries, b"\0")
    return (bytes(boot) + bytes(fat) * 2 + directory + data).ljust(512 * total, b"\0")


# --- fixtures ----------------------------------------------------------------

rows, archives, checks = [], {}, []


def add(name, data, *sections, zipped=False, xdms="disk", joined=None, password=None, notes=(),
        damaged="", stats=()):
    """Writes the archive and its rows. `xdms` says how it can be checked."""
    archives[name] = data, zipped
    fixture = name + (".gz" if zipped else "")
    for section in sections:
        bad = [n for n, _ in section.damaged]
        if section.cylinders:
            image = section.image()
            missing = [n for n in range(80) if n not in section.cylinders]
            rows.append((fixture, "image", "", len(image), fnv64(image),
                         fnv64(section.image(bad)) if bad else "", spans(missing)))
            for n, why in section.damaged:
                rows.append((fixture, "damaged", "cylinder %d" % n, "", "", "", why))
        for kind, data_, _ in section.texts:
            rows.append((fixture, kind, "", len(data_), fnv64(data_), "", ""))
        for path, data_ in section.files:
            rows.append((fixture, "file", path.decode("latin-1"), len(data_), fnv64(data_), "", ""))
    for kind, note in notes:
        rows.append((fixture, kind, "", "", "", "", note))
    if joined is None:
        joined = b"".join(bytes(s.joined) for s in sections)
    checks.append((name, xdms, joined, password, sections))
    for section in sections:
        text = ", ".join("%d %s" % (n, k) for k, n in section.packer.stats.items() if n)
        if text:
            print("%-28s %s" % (name, text))


def spans(numbers):
    out = []
    for n in numbers:
        if out and out[-1][1] == n - 1:
            out[-1][1] = n
        else:
            out.append([n, n])
    return ("missing " + ",".join("%d" % a if a == b else "%d-%d" % (a, b) for a, b in out)
            if out else "")


def cylinders(image, size=DD):
    return [image[i:i + size] for i in range(0, len(image), size)]


OFS = cylinders(amigados("DmsOFS", files(1)))
FFS = cylinders(amigados("DmsFFS", files(2), dostype=1))


def whole(name, tracks, modes, reset=lambda n: False, texts=(), zipped=False, password=None, **header):
    """An archive of a whole disk; `texts` maps a track number to texts before it."""
    s = Section(size=len(tracks[0]), key=None if password is None else crc16(password), **header)
    for n, data in enumerate(tracks):
        for where, number, text, mode in texts:
            if where == n:
                s.text(number, text, mode)
        s.disk(n, data, modes[n % len(modes)], not reset(n) and n + 1 < len(tracks))
    for where, number, text, mode in texts:
        if where == len(tracks):
            s.text(number, text, mode)
    return s


def modes():
    s = whole("", OFS, [0], mode=0, creator=111, identifier=bytes(4))
    add("nocomp.dms", s.bytes(), s, zipped=True)
    s = whole("", OFS, [SIMPLE], mode=1, creator=111, identifier=bytes(4))
    add("simple.dms", s.bytes(), s)
    for name, mode, disk, creator in (("quick", 2, OFS, 102), ("medium", 3, FFS, 102),
                                      ("deep", 4, OFS, 103), ("heavy1", 5, FFS, 111),
                                      ("heavy2", 6, OFS, 204)):
        ident = b" PRO" if creator > 200 else bytes(4)
        s = whole("", disk, [mode], mode=mode, creator=creator, identifier=ident)
        add(name + ".dms", s.bytes(), s)
        # A reset inside the text files, so that later tracks may not look back.
        s = whole("", disk, [mode], lambda n: n in (0, 2, 8, 45), mode=mode, creator=creator,
                  identifier=ident)
        add(name + "-resets.dms", s.bytes(), s)
        s = whole("", disk, [mode], lambda n: True, mode=mode, creator=creator, identifier=ident,
                  info=64)
        add(name + "-independent.dms", s.bytes(), s)
    # Modes 0 and 1 between heavy tracks leave the state alone, or reset it.
    s = whole("", FFS, [6, 0, 6, 1, 6, 6, 1], lambda n: n in (3, 9))
    add("heavy2-mixed.dms", s.bytes(), s, zipped=True)


def shared_buffer():
    """9.2: one buffer for all modes, one position for both heavy modes. DMS
    itself needs a header mode of 6 for the last distance of mode 6, and then
    gets that of mode 5 wrong: the mode 5 tracks here do without."""
    text = [prose(40 + i, 600) for i in range(6)]
    s = Section()
    for n, (mode, data) in enumerate((
        (QUICK, text[0] + text[1]), (HEAVY2, text[1][-200:] + text[2]),
        (HEAVY1, text[2] + text[3]), (HEAVY2, text[2] + text[4]),
        (HEAVY1, text[4] + text[2] + text[5]),
    )):
        s.packer.spell_out = mode == HEAVY1
        s.disk(n, data.ljust(DD, b"\0"), mode, n < 4)
    add("shared-buffer.dms", s.bytes(), s)


def deep_rebuild():
    """12.3: long tracks of literals until the weights are halved twice."""
    r = random.Random(9)
    s = Section(creator=103, identifier=bytes(4), mode=4)
    for n in range(5):
        data = bytes(r.choice(b"CDEFGH\0") if r.random() < 0.1 else 65 + i % 2 for i in range(DD))
        middle = rle(data)
        # Matches of the shortest kind only, to keep the number of symbols high.
        tokens = s.packer.tokens(DEEP, middle, 3, 3) if n == 4 else list(middle)
        packed, _ = s.packer.encode(DEEP, tokens)
        assert s.packer.store(DEEP, tokens) == middle
        s.record(n, packed, len(middle), data, KEEP if n < 4 else 0, DEEP)
        s.put(n, data)
    s.packer.note("rebuilds of the tree", s.packer.tree.rebuilds)
    add("deep-rebuild.dms", s.bytes(), s)


def heavy_tables():
    """13: tables and last distances that natural data does not give."""
    for mode, longest in (HEAVY1, 17), (HEAVY2, 17), (HEAVY1, 28), (HEAVY2, 28):
        s = table_tracks(mode, longest)
        add("heavy%d-%s.dms" % (mode - 4, "tables" if longest == 17 else "long-codes"),
            s.bytes(), s)


def table_tracks(mode, longest):
    p = 14 if mode == HEAVY1 else 15
    s = Section(mode=mode)

    def put(n, tokens, flags, lit=None, dist=None):
        middle = s.packer.store(mode, tokens)
        packed, _ = s.packer.encode(mode, tokens, flags, lit, dist)
        data = middle
        if flags & RLE:
            data = unrle(middle)
        assert len(data) == DD, len(data)
        s.record(n, packed, len(middle), data, flags, mode)
        s.put(n, data)
        if not flags & KEEP:
            s.packer.reset()

    # Track 0: no bits at all, only the last distance 0 on an empty buffer.
    put(0, [(256, 1)] * 44, KEEP | TABLES)
    # Track 1: one literal symbol, no run-length stage.
    put(1, [65] * DD, KEEP | TABLES)
    # Track 2: code lengths 2 to `longest`; every distance symbol.
    top = 95 + longest
    lit = {95 + n: n for n in range(2, longest + 1)}
    lit.update({top + 1: longest, 256: 2, 299: 3, 300: 4, 509: 4})
    dist = {i: i + 1 for i in range(p)}
    dist[p - 1] = p - 1
    body = list(range(97, top + 2)) * 3
    tokens = body + [t for i in range(p - 1) for t in ((3, 1 << i), 97, (47, 1 << i), (256, 1 << i))]
    size = sum(1 if isinstance(t, int) else t[0] for t in tokens)
    tokens += [97 + i % 9 for i in range(DD - size)]
    put(2, tokens, KEEP | TABLES, lit, dist)
    # Track 3: resets the state but not the tables or the last distance.
    tokens = [97, 98, 99, (3, s.packer.last + 1), 100, (256, 2)]
    size = sum(1 if isinstance(t, int) else t[0] for t in tokens)
    put(3, tokens + [97 + i % 5 for i in range(DD - size)], 0)
    # Track 4: the tables of track 2 and the last distance of track 3.
    tokens = [101, 102, (46, 2), (3, 2), 103]
    size = sum(1 if isinstance(t, int) else t[0] for t in tokens)
    put(4, tokens + [97 + i % 7 for i in range(DD - size)], 0)
    # Track 5: 0x90 followed by a table with one distance symbol.
    put(5, [0x90, 0xFF, 7, 0x2B, 0xF0, 1, 2, (3, 2), (3, 2), (8, 2)], TABLES | RLE)
    return s


def unrle(data):
    """Only for the hand-made streams of this script."""
    out, i = bytearray(), 0
    while i < len(data):
        if data[i] != 0x90:
            out.append(data[i])
            i += 1
        elif data[i + 1] == 0:
            out.append(0x90)
            i += 2
        elif data[i + 1] < 255:
            out += bytes([data[i + 2]]) * data[i + 1]
            i += 3
        else:
            out += bytes([data[i + 2]]) * (data[i + 3] << 8 | data[i + 4])
            i += 5
    return bytes(out)


def run_lengths():
    """8.1: every form of a run, and the edges."""
    s = Section(mode=1)
    cases = [
        # every count from 1 to 254, escape bytes as values
        b"".join(bytes([0x90, n, n]) for n in range(1, 127)) + b"\x90\0\x90\x01\x90\x90\xFE\x90\x41",
        # long runs with counts 1, 254, 255, 256 and of 0x90
        bytes.fromhex("90FF120001 90FF1300FE 90FF1400FF 90FF150100 90FF901234 9000"),
        # single escapes all the way
        b"\x90\0" * 1000,
    ]
    for n, packed in enumerate(cases):
        data = unrle(packed)
        rest = DD - len(data)
        packed += bytes([0x90, 0xFF, 0x20, rest >> 8, rest & 255])
        s.record(n, packed, len(packed), unrle(packed), 0, 1)
        s.put(n, unrle(packed))
    add("rle-forms.dms", s.bytes(), s)
    # A run past the end of the track, cut off; input left over, ignored.
    s = Section(mode=1)
    for n, packed in enumerate((b"cut\x90\xFF\0\x2D\0", b"cut\x90\xFF\0\x2B\xF0\x90\xFE\0")):
        data = unrle(packed)[:DD]
        s.record(n, packed, len(packed), data, 0, 1)
        s.put(n, data)
    add("rle-cut-run.dms", s.bytes(), s, xdms="any")
    s = Section(mode=1)
    for n, packed in enumerate((b"\x90\xFF\0\x2C\0left", b"\x90\xFF\0\x2C\0\x90")):
        data = unrle(packed[:5])
        s.record(n, packed, len(packed), data, 0, 1)
        s.put(n, data)
    add("rle-leftover.dms", s.bytes(), s, xdms="any")


ART = (b"\x1b[33m .---------------------------.\n"
       b" | \x1b[1mD M S   T E S T\x1b[0m           |\n"
       b" `---------------------------'\n caf\xe9 +46-000-0000\n")


def texts():
    advert = OFS[0][:4] + bytes(4) + b"  CALL NOWHERE BBS\n  24h\n".ljust(1016)
    longer = ART + prose(77, 900) + b"\n"
    # Texts before and after the disk tracks, and between them where the state
    # was reset anyway.
    each = [(0, BANNER, longer, DEEP), (0, 0, advert, 1), (0, BANNER, longer, SIMPLE),
            (1, BANNER, longer, QUICK), (3, 0, advert, 0), (3, BANNER, longer, MEDIUM),
            (80, BANNER, ART, 0), (80, DIZ, b"Synthetic DMS disk\n[1/1]\n", 0)]
    s = whole("", OFS, [DEEP], lambda n: n in (0, 2), texts=each, info=8 | 256, mode=4)
    add("texts-deep.dms", s.bytes(), s)
    s = whole("", OFS, [HEAVY2], lambda n: n in (0, 2), texts=[(0, BANNER, longer, HEAVY2)] + each,
              info=8 | 256)
    add("texts-heavy2.dms", s.bytes(), s)
    # The same between tracks that keep the state, which DMS itself would reset.
    each = [(0, DIZ, b"First description\n", 0), (1, BANNER, longer, MEDIUM), (2, 0, advert, 1),
            (3, BANNER, longer, HEAVY1), (4, DIZ, b"Second description\n", 0),
            (23, BANNER, longer, HEAVY2), (80, DIZ, prose(5, 300) + b"\n", 1)]
    s = whole("", OFS, [HEAVY2], texts=each, info=8 | 256)
    add("texts-between.dms", s.bytes(), s)
    s = Section(info=8)
    s.text(BANNER, ART, 0)
    add("banner-only.dms", s.bytes(), s, xdms="none")


def ranges():
    s = Section(mode=5)
    for n in (0, 1, 2, 40):
        s.disk(n, OFS[n], HEAVY1)
    s.disk(79, OFS[79], HEAVY1, False)
    add("partial.dms", s.bytes(), s)
    s = Section()
    for n in (40, 2, 0):
        s.disk(n, OFS[n], HEAVY2)
    s.disk(2, FFS[2], HEAVY2)
    s.disk(0, FFS[0], HEAVY2)
    s.disk(1, OFS[1], HEAVY2, False)
    add("order-repeats.dms", s.bytes(), s)
    # 7: over-formatted disk; and a text among the last cylinders.
    s = Section(size=DD)
    extra = [prose(200 + n, 500).ljust(DD, b"\0") for n in range(4)]
    for n in range(78, 80):
        s.disk(n, OFS[n], HEAVY2)
    for n in range(4):
        s.disk(80 + n, extra[n], HEAVY2, n < 3)
        if n == 1:
            s.text(DIZ, b"text on track 80\n")
    add("cylinders-80-83.dms", s.bytes(), s, xdms="merged")


def sizes():
    disk = cylinders(amigados("DmsHD", files(3), sectors=22), HD)
    s = whole("", disk, [HEAVY2], info=16)
    add("amiga-hd.dms", s.bytes(), s)
    disk = cylinders(fat12(18, 0xF0, 1, 9, 224, b"README  TXT", prose(4, 3000)), PC_HD)
    s = whole("", disk, [HEAVY1], mode=5, info=32 | 16, disk_type=0, disk_type2=0)
    add("pc-hd.dms", s.bytes(), s)
    disk = cylinders(fat12(9, 0xF9, 2, 3, 112, b"README  TXT", prose(6, 3000)), PC_DD)
    s = whole("", disk, [HEAVY1], mode=5, info=32, disk_type=0, disk_type2=0)
    add("pc-dd.dms", s.bytes(), s)


def encrypted():
    s = whole("", OFS, [HEAVY2], info=2, password=b"Secret")
    add("encrypted.dms", s.bytes(), s, password="Secret", notes=[("encrypted", "password Secret")])
    s = whole("", FFS, [1, 0, 5], info=2 | 8 | 256, password=b"kickstart",
              texts=[(0, BANNER, ART, 1), (2, DIZ, b"plain text\n", 0)], disk_type2=2)
    add("encrypted-texts.dms", s.bytes(), s, password="kickstart", zipped=True,
        notes=[("encrypted", "password kickstart")])


def multiple():
    """2, 13.6: sections, and a last distance carried from one to the next."""
    a = Section()
    a.disk(0, OFS[0], HEAVY2)
    a.disk(1, OFS[1], HEAVY2, False)
    b = Section(carry=a)
    distance = b.packer.last + 1
    middle_tokens = [120, 121, (5, distance), 0x90, 0xFF, 0]
    left = DD - 7
    middle_tokens += [left >> 8, left & 255]
    middle = b.packer.store(HEAVY2, middle_tokens)
    packed, _ = b.packer.encode(HEAVY2, middle_tokens, TABLES)
    b.record(0, packed, len(middle), unrle(middle), TABLES | RLE, HEAVY2)
    b.put(0, unrle(middle))
    b.packer.reset()
    b.disk(1, FFS[1], HEAVY2, False)
    assert distance > 1
    add("two-disks.dms", a.bytes() + b.bytes(), a, b, xdms="merged")
    empty = Section()
    s = Section()
    s.disk(0, OFS[0], HEAVY1, False)
    add("empty-first-header.dms", empty.bytes() + s.bytes(), s, xdms="merged")


def name_record(name, comment=None, protection=0, date=(5903, 754, 1000)):
    text = bytes([len(name)]) + name
    if comment is not None:
        text = bytes([len(comment) | 128]) + comment + text
    return struct.pack(">IIII", protection, *date) + text


def fms():
    style = dict(identifier=b"FILE", disk_type=0, disk_type2=7, creator=201)
    long = prose(60, 7000) + binary(61, 9000) + prose(60, 9000)
    a = Section(**style)
    a.file(b"docs/long.txt", long, leftover=(0, 0, 0))
    b = Section(carry=a, **style)
    b.file(b"docs/short.txt", prose(60, 2300))
    c = Section(carry=b, **style)
    c.file(b"tools/simple", binary(62, 3000), mode=1)
    add("files-203.fms", a.bytes() + b.bytes() + c.bytes(), a, b, c, xdms="merged")
    parts = []
    for name, comment, mode in ((b"plain", None, 6), (b"with comment", b"a comment", 5),
                                (b"stored", None, 0)):
        s = Section(carry=parts[-1] if parts else None, **dict(style, creator=204))
        s.file(name, prose(len(name), 3000), mode, name_record(name, comment))
        parts.append(s)
    add("files-204.fms", b"".join(p.bytes() for p in parts), *parts, xdms="merged")
    parts = []
    for name in (b"ram:../../escape", b"/up", b"dir//x", b"same", b"same", b"caf\xe9", b"."):
        s = Section(carry=parts[-1] if parts else None, **style)
        s.file(name, b"content of " + name, 0)
        parts.append(s)
    add("files-names.fms", b"".join(p.bytes() for p in parts), *parts, xdms="none")
    disk = Section()
    disk.disk(0, OFS[0], HEAVY2)
    disk.disk(1, OFS[1], HEAVY2, False)
    disk.text(DIZ, b"disk and file\n")
    f = Section(carry=disk, **dict(style, creator=204))
    f.file(b"extra.txt", prose(63, 2500), record=name_record(b"extra.txt"))
    f.text(DIZ, b"about the file\n")
    add("disk-and-file.dms", disk.bytes() + f.bytes(), disk, f, xdms="merged")


def inherited():
    """13.6: the packer started with a last distance of 5, not 0."""
    s = Section()
    s.packer.last = 5 - 1
    first = b"abcde" * 3 + prose(70, 300)
    tokens = [97, 98, 99, 100, 101, (10, 5)] + list(prose(70, 300)) + [0x90, 0xFF, 0]
    rest = DD - len(first)
    tokens += [rest >> 8, rest & 255]
    middle = s.packer.store(HEAVY2, tokens)
    packed, _ = s.packer.encode(HEAVY2, tokens, TABLES)
    s.record(0, packed, len(middle), unrle(middle), TABLES | RLE | KEEP, HEAVY2)
    s.put(0, unrle(middle))
    s.disk(1, OFS[1], HEAVY2, False)
    s.damaged = [(0, "unless recovered with last distance 5 (v = 4)")]
    add("inherited-distance.dms", s.bytes(), s, xdms="refuse")


def damage():
    def base(mode=HEAVY2, count=4, keep=False):
        s = Section(mode=mode)
        for n in range(count):
            s.disk(n, OFS[n] if n < 3 else OFS[40], mode, keep and n + 1 < count)
        return s

    def base_around(packed, middle, mode, forget=True):
        """Tracks 0 and 2 around a record 1 that changes no state."""
        s = Section()
        s.disk(0, OFS[0], HEAVY2, False)
        s.records.append(track_header(1, packed, middle, DD, TABLES | RLE, mode, sum(OFS[1]))
                         + packed)
        s.cylinders[1] = b""
        if forget:
            s.packer.lit = s.packer.dist = None
        s.disk(2, OFS[2], HEAVY2, False)
        return s

    def flip(record, at, value=1):
        out = bytearray(record)
        out[at] ^= value
        return bytes(out)

    s = base()
    data = flip(s.bytes(), 55)
    add("bad-file-header-crc.dms", data, s, xdms="refuse", notes=[("header-crc", "offset 0")])

    s = base()
    offset = 56 + len(s.records[0]) + len(s.records[1])
    s.records[2] = flip(s.records[2], 19)
    del s.cylinders[2], s.cylinders[3]
    add("bad-track-header-crc.dms", s.bytes(), s, xdms="refuse",
        notes=[("track-header-crc", "offset %d" % offset)])

    # The packed data is right, only its CRC is not: the track is good.
    s = base()
    s.records[1] = reseal(flip(s.records[1], 17))
    add("bad-data-crc-only.dms", s.bytes(), s, xdms="refuse", notes=[("data-crc", "track 1")])

    # A stored track with one changed byte: CRC and checksum both fail.
    s = Section(mode=0)
    s.disk(0, OFS[0], SIMPLE, False)
    s.disk(1, OFS[79], 0, False)
    s.records[1] = flip(s.records[1], 20 + 5000, 0x55)
    changed = bytearray(OFS[79])
    changed[5000] ^= 0x55
    s.cylinders[1] = bytes(changed)
    s.damaged = [(1, "data CRC and checksum")]
    add("bad-data.dms", s.bytes(), s, xdms="refuse", zipped=True)

    # Wrong checksum under correct CRCs; the state goes on to the next track.
    s = base(DEEP, keep=True)
    s.records[1] = reseal(flip(s.records[1], 15))
    s.damaged = [(1, "checksum")]
    add("bad-checksum.dms", s.bytes(), s, xdms="refuse")

    # Tables that are malformed; the next track brings its own.
    for name, table in (("incomplete", [(66, 9)] + [(0, 5)] * 65 + [(2, 5), (0, 5), (5, 9)]),
                        ("oversubscribed", [(3, 9), (1, 5), (1, 5), (1, 5)]),
                        ("count", [(511, 9)]), ("symbol", [(0, 9), (510, 9)]),
                        # One literal, then 16 of at most 15 distance symbols.
                        ("distance-count", [(0, 9), (65, 9), (16, 5)] + [(4, 4)] * 16)):
        bits = Bits()
        for value, n in table:
            bits.put(value, n)
        s = base_around(bits.bytes().ljust(400, b"\0"), 100, HEAVY2)
        s.damaged = [(1, "malformed table: %s" % name)]
        add("bad-table-%s.dms" % name, s.bytes(), s, xdms="refuse")

    s = base_around(b"\0" * 9, 9, 7, False)
    s.damaged = [(1, "mode 7")]
    add("bad-mode.dms", s.bytes(), s, xdms="refuse")

    # Heavy track without tables although none came before.
    s = Section()
    s.record(0, b"\x12\x34\x56\x78", 100, OFS[0], KEEP | RLE, HEAVY2)
    s.put(0, b"")
    s.disk(1, OFS[1], HEAVY2, False)
    s.damaged = [(0, "no tables yet")]
    add("bad-no-tables.dms", s.bytes(), s, xdms="refuse")

    # The input of the dictionary stage ends early under correct CRCs.
    s = Section(mode=3)
    text = prose(91, 900).ljust(DD, b"\0")
    middle = rle(text)
    tokens = s.packer.tokens(MEDIUM, middle)
    packed, ends = s.packer.encode(MEDIUM, tokens)
    packed = packed[:333]
    kept = whole_bytes(tokens, ends, len(packed))
    s.record(0, packed, len(middle), text, 0, MEDIUM)
    s.put(0, unrle(middle[:kept]))
    s.disk(1, OFS[1], MEDIUM, False)
    s.damaged = [(0, "input ends; %d intermediate bytes" % kept)]
    add("bad-short-input.dms", s.bytes(), s, xdms="refuse")

    # The run-length input ends early, inside a long run and before its end.
    s = Section(mode=1)
    for n, (packed, got) in enumerate(((b"abc\x90\xFF", b"abc"), (b"\x90\x20z", b"z" * 32))):
        s.record(n, packed, len(packed), got.ljust(DD, b"\0"), 0, 1)
        s.put(n, got)
        s.damaged.append((n, "run-length input ends"))
    s.records[0] = track_header(0, b"abc\x90\xFF", 5, DD, 0, 1, 1) + b"abc\x90\xFF"
    s.records[1] = track_header(1, b"\x90\x20z", 3, DD, 0, 1, 1) + b"\x90\x20z"
    add("bad-short-runs.dms", s.bytes(), s, xdms="refuse")

    # 16: the file ends inside the packed data of the last track.
    s = Section(mode=2)
    s.disk(0, OFS[0], QUICK)
    packer = s.packer
    text = prose(90, 700).ljust(DD, b"\0")
    middle = rle(text)
    tokens = packer.tokens(QUICK, middle)
    packed, ends = packer.encode(QUICK, tokens)
    s.record(1, packed, len(middle), text, 0, QUICK)
    cut = 200
    kept = whole_bytes(tokens, ends, cut)
    s.put(1, unrle(middle[:kept]))
    s.damaged = [(1, "file ends inside it; %d intermediate bytes" % kept)]
    data = s.bytes()
    data = data[:len(data) - len(packed) + cut]
    add("truncated-data.dms", data, s, xdms="refuse")

    s = base(count=3)
    data = s.bytes()[:-len(s.records[2]) + 11]
    del s.cylinders[2]
    add("truncated-header.dms", data, s, xdms="any",
        notes=[("trailing", "offset %d length 11" % (len(data) - 11))])

    s = base(count=3)
    data = s.bytes()
    tail = b"\r\nDownloaded from a board\r\n\x1a\x1a\x1a DMS! TR"
    add("trailing-data.dms", data + tail, s, xdms="any",
        notes=[("trailing", "offset %d length %d" % (len(data), len(tail)))])

    # 6, 7: records that are no disk tracks and no texts.
    s = base(count=2)
    good = s.records[1]
    odd = b"odd size"
    s.records[1:] = [track_header(84, odd, 8, 8, 0, 0, sum(odd)) + odd,
                     track_header(2, odd, 8, 8, 0, 0, sum(odd)) + odd,
                     track_header(3, b"\x90\xFF\0\x58\0", 5, HD, 0, 1, 0) + b"\x90\xFF\0\x58\0", good]
    add("unknown-tracks.dms", s.bytes(), s, xdms="none",
        notes=[("skipped", "track 84, 8 bytes"), ("skipped", "track 2, 8 bytes"),
               ("skipped", "track 3, %d bytes" % HD)])


def whole_bytes(tokens, ends, size):
    """What the tokens that lie entirely in the first `size` bytes give."""
    done = [t for t, end in zip(tokens, ends) if end <= size * 8]
    return sum(1 if isinstance(t, int) else t[0] for t in done)


def reseal(record):
    """The header CRC again, after a change to the header."""
    return record[:18] + struct.pack(">H", crc16(record[:18])) + record[20:]


# --- xDMS --------------------------------------------------------------------


def run_xdms(tool, data, password=None, force=False):
    with tempfile.TemporaryDirectory() as folder:
        source = os.path.join(folder, "in.dms")
        with open(source, "wb") as f:
            f.write(data)
        options = (["-p", password] if password else []) + (["-f"] if force else [])
        done = subprocess.run([tool, "-q", *options, "u", source, "+" + folder + "/out"],
                              capture_output=True, timeout=60)
        out = b""
        if os.path.exists(folder + "/out"):
            with open(folder + "/out", "rb") as f:
                out = f.read()
        return done.returncode, out


def shown(tool, kind, record, data):
    """Whether xDMS shows the text when it is the only record of an archive. It
    changes line ends and marks its output with blank lines."""
    with tempfile.NamedTemporaryFile(suffix=".dms") as f:
        f.write(Section().header() + record)
        f.flush()
        done = subprocess.run([tool, "-q", "b" if kind == "banner" else "d", f.name],
                              capture_output=True, timeout=60)
    return done.returncode == 0 and done.stdout.split() == data.split()


def merged(sections):
    """The disk tracks and file pieces of all sections as tracks 0, 1, ... of one
    disk section, which xDMS joins in file order."""
    records, joined = [], b""
    for s in sections:
        joined += bytes(s.joined) + b"".join(data for _, data in s.files)
        for r in s.records:
            number, size = struct.unpack_from(">H", r, 2)[0], struct.unpack_from(">H", r, 10)[0]
            if number >= 1000 and number != BANNER or number < 84 and size == s.size:
                records.append(reseal(r[:2] + struct.pack(">H", len(records)) + r[4:]))
    return Section().header() + b"".join(records), joined


def check(tool):
    results = {}
    for name, how, joined, password, sections in checks:
        data = archives[name][0]
        code, out = run_xdms(tool, data, password)
        same = code == 0 and out == joined
        if how == "disk":
            assert same, (name, code, len(out), len(joined))
            word = "same"
        elif how == "refuse":
            assert not same, name
            # With errors overridden it writes every cylinder, as far as it gets.
            out, section = run_xdms(tool, data, force=True)[1], sections[0]
            wanted = [section.cylinders[n].ljust(DD, b"\0") for n in sorted(section.cylinders)]
            equal = sum(out[i * DD:(i + 1) * DD] == w for i, w in enumerate(wanted))
            word = "refuses; forced: %d of %d cylinders the same" % (equal, len(wanted))
        elif how == "merged":
            data, joined = merged(sections)
            assert run_xdms(tool, data) == (0, joined), name
            word = "same after merging"
        else:
            word = "same" if same else "code %d, %d bytes" % (code, len(out))
        results[name] = word
        if password is None:
            texts = [(kind, record, text) for s in sections for kind, text, record in s.texts
                     if kind != "advert"]
            for text in texts:
                assert shown(tool, text[0], text[1], text[2]), (name, text[0])
            if texts:
                word += ", %d texts the same" % len(texts)
        print("xdms %-28s %s" % (name, word))
    print("%d archives, %d the same in xDMS" % (
        len(results), sum(w.startswith("same") for w in results.values())))


def main():
    out = sys.argv[1]
    for part in (modes, shared_buffer, deep_rebuild, heavy_tables, run_lengths, texts, ranges,
                 sizes, encrypted, multiple, fms, inherited, damage):
        part()
    if len(sys.argv) > 2:
        check(sys.argv[2])
    for name, (data, zipped) in archives.items():
        if zipped:
            name, data = name + ".gz", gzip.compress(data, 9, mtime=0)
        with open(os.path.join(out, name), "wb") as f:
            f.write(data)
    with open(os.path.join(out, "manifest.tsv"), "w", encoding="utf-8") as f:
        f.write("fixture\tkind\tname\tsize\tfnv64\tfnv64_zeroed\tnote\n")
        for row in rows:
            f.write("\t".join(map(str, row)) + "\n")


if __name__ == "__main__":
    main()
