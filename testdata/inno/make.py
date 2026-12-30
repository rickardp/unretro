#!/usr/bin/env python3
"""Writes the Inno Setup fixtures of this directory; see README.md.

Usage: make.py OUTPUT_DIRECTORY
"""
import bz2
import hashlib
import lzma
import os
import struct
import sys
import zlib

OUT = sys.argv[1]
MAGIC = b"zlb\x1a"
FILETIME = 116444736000000000 + 1078058096 * 10**7  # 2004-02-29 12:34:56
DOS_TIME = (12 << 11 | 34 << 5 | 28) | ((24 << 9 | 2 << 5 | 29) << 16)
MANIFEST = []


def u16(*values):
    return struct.pack("<%dH" % len(values), *values)


def u32(*values):
    return struct.pack("<%dI" % len(values), *(v & 0xFFFFFFFF for v in values))


def u64(*values):
    return struct.pack("<%dQ" % len(values), *values)


# Contents ----------------------------------------------------------------


def noise(seed, size):
    out = bytearray()
    while len(out) < size:
        seed ^= seed << 13 & 0xFFFFFFFF
        seed ^= seed >> 17
        seed ^= seed << 5 & 0xFFFFFFFF
        out.append(seed & 0xFF)
    return bytes(out)


def text(name, size):
    lines = b"".join(b"%05d %s\r\n" % (n, name) for n in range(size // 8))
    return lines[:size]


def code(size):
    """Calls with targets of both signs, some of them too far or cut off."""
    out = bytearray()
    n = 0
    while len(out) < size:
        target = (n * 7919) % 90000 - len(out)
        if n % 11 == 5:
            target = 0x12345678 + n
        out += b"\x55\x8b" + (b"\xe8" if n % 3 else b"\xe9") + u32(target)
        out += b"\xe8\xe9"[n % 2:n % 2 + 1] * (n % 7 == 3) + b"\x90" * (n % 4)
        n += 1
    return bytes(out[:size])


def filtered(data, form):
    """What the compiler stores for `data`."""
    out = bytearray(data)
    at = 0
    while at < len(out):
        if out[at] not in (0xE8, 0xE9):
            at += 1
            continue
        operand = at + 1
        if form == "whole":
            part = out[operand:operand + 4]
            value = int.from_bytes(part, "little") + operand + 4
            out[operand:operand + len(part)] = u32(value)[:len(part)]
            at = operand + 4
            continue
        if operand + 4 > min(len(out), (at | 0xFFFF) + 1):
            at += 1
            continue
        if out[operand + 3] in (0, 0xFF):
            low = int.from_bytes(out[operand:operand + 3], "little")
            out[operand:operand + 3] = u32(low + operand + 4)[:3]
            if form == "signed" and low & 0x800000:
                out[operand + 3] ^= 0xFF
        at = operand + 4
    return bytes(out)


# Compression -------------------------------------------------------------

LZMA_DICTIONARY = 1 << 16


def pack(method, data):
    if method == "stored":
        return data
    if method == "zlib":
        return zlib.compress(data, 9)
    if method == "bzip2":
        return bz2.compress(data)
    name = lzma.FILTER_LZMA1 if method == "lzma" else lzma.FILTER_LZMA2
    raw = lzma.compress(data, lzma.FORMAT_RAW, filters=[
        {"id": name, "dict_size": LZMA_DICTIONARY, "lc": 3, "lp": 0, "pb": 2}])
    return (b"\x5d" + u32(LZMA_DICTIONARY) if method == "lzma" else b"\x08") + raw


def block(data, style, stored=False):
    """A block of the setup header with its head."""
    packed = data if stored else pack("lzma" if style == "lzma" or style == "wide" else "zlib", data)
    parts = [packed[at:at + 4096] for at in range(0, len(packed), 4096)]
    body = b"".join(u32(zlib.crc32(part)) + part for part in parts)
    if style == "old":
        head = u32(0xFFFFFFFF if stored else len(packed), len(data))
    else:
        head = (u64 if style == "wide" else u32)(len(body)) + bytes([not stored])
    return u32(zlib.crc32(head)) + head + body


# Programs ----------------------------------------------------------------


def marked(table_offset):
    """The start of a program, with the marker at offset 48."""
    stub = b"MZ".ljust(48, b"\0") + b"Inno" + u32(table_offset, ~table_offset)
    return stub.ljust(256, b"\0")


def with_resource(table):
    """A program that is nothing but a section with resource 11111."""
    section = 0x200
    address = 0x1000
    node = lambda name, offset: u32(0, 0, 0) + u16(0, 1) + u32(name, offset)
    tree = node(10, 0x80000018) + node(11111, 0x80000030) + node(0, 0x48)
    tree += u32(address + 0x58, len(table), 0, 0) + table
    optional = bytearray(224)
    optional[0:2] = u16(0x10B)
    optional[16:40] = u32(address, address, address, 0x400000, 0x1000, 0x200)
    optional[40:48] = u16(4, 0, 0, 0)
    optional[48:52] = u16(4, 0)
    optional[56:64] = u32(0x2000, section)
    optional[68:70] = u16(2)
    optional[92:96] = u32(16)
    optional[112:120] = u32(address, len(tree))
    pe = b"PE\0\0" + u16(0x14C, 1) + u32(0, 0, 0) + u16(224, 0x102) + optional
    pe += b".rsrc\0\0\0" + u32(len(tree), address, 0x200, section, 0, 0, 0, 0x40000040)
    start = b"MZ".ljust(60, b"\0") + u32(64) + pe
    return start.ljust(section, b"\0") + tree.ljust(0x200, b"\0")


# Records -----------------------------------------------------------------


class Layout:
    """What differs between versions, from the tables of records.md."""

    def __init__(self, identifier, **fields):
        self.identifier = identifier
        self.unicode = False
        self.bits16 = False
        self.encoding = "cp1252"
        self.prefix = False
        self.__dict__.update(fields)

    def string(self, value):
        raw = value.encode("utf-16-le" if self.unicode else self.encoding)
        return u32(len(raw)) + raw

    def record(self, body):
        return u32(len(body)) + body if self.prefix else body

    def count(self, value):
        return u16(value) if self.bits16 else u32(value)


class File:
    def __init__(self, path, data, kind=0, method=None, chunk=None, filter=False,
                 encrypted=False, damaged=False, shown=None):
        self.path, self.data, self.kind, self.method = path, data, kind, method
        self.chunk, self.filter = chunk, filter
        self.encrypted, self.damaged = encrypted, damaged
        self.shown = shown or path.replace("{app}", "app").replace("\\", "/")


def chunks_of(files, method, form):
    """Chunks as (method, packed bytes, files), and the suboffset of each file."""
    chunks = []
    for file in files:
        data = filtered(file.data, form) if file.filter else file.data
        how = file.method or method
        if chunks and file.chunk is not None and chunks[-1]["key"] == file.chunk:
            last = chunks[-1]
        else:
            last = {"key": file.chunk, "method": how, "data": b"", "damaged": False}
            chunks.append(last)
        file.where = last
        file.offset = len(last["data"])
        last["data"] += data
        last["damaged"] |= file.damaged
    for chunk in chunks:
        chunk["packed"] = chunk["pack"] = pack(chunk["method"], chunk["data"]) \
            if chunk["method"] != "zstd" else b"\x28\xb5\x2f\xfd" + noise(9, 60)
        if chunk["damaged"]:
            at = len(chunk["packed"]) // 2
            half = bytes(b ^ 0x55 for b in chunk["packed"][at:at + 8])
            chunk["packed"] = chunk["packed"][:at] + half + chunk["packed"][at + 8:]
    return chunks


def place_inside(chunks, lead=b""):
    data = lead
    for chunk in chunks:
        chunk["slices"] = (0, 0)
        chunk["start"] = len(data)
        data += MAGIC + chunk["packed"]
    return data


def place_in_slices(chunks, size, magic, wide=False):
    head = len(magic) + (8 if wide else 4)
    slices = [b""]
    room = lambda: size - head - len(slices[-1])
    for chunk in chunks:
        if room() < 5:
            slices.append(b"")
        first, start = len(slices) - 1, head + len(slices[-1])
        rest = MAGIC + chunk["packed"]
        while rest:
            if not room():
                slices.append(b"")
            part = rest[:room()]
            slices[-1] += part
            rest = rest[len(part):]
        chunk["slices"], chunk["start"] = (first, len(slices) - 1), start
    return [magic + (u64 if wide else u32)(head + len(s)) + s for s in slices]


def checksum(kind, data):
    if kind == "adler32":
        return u32(zlib.adler32(data))
    if kind == "crc32":
        return u32(zlib.crc32(data))
    return hashlib.new(kind, data).digest()


def locations(layout, files):
    out = b""
    for file in files:
        chunk = file.where
        first, last = (n + layout.first_slice for n in chunk["slices"])
        out += u16(first, last) if layout.bits16 else u32(first, last)
        size = u64 if layout.wide else u32
        out += (u64 if layout.wide_start else u32)(chunk["start"])
        if layout.suboffset:
            out += u64(file.offset)
        out += size(len(file.data), len(chunk["pack"]))
        out += checksum(layout.checksum, file.data)
        out += u32(DOS_TIME) if layout.bits16 else u64(FILETIME)
        out += u32(0, 0)
        out += layout.location_flags(file)
    return out


def file_entries(layout, files):
    out = b""
    for number, file in enumerate(files):
        body = b"".join(layout.string(s) for s in layout.file_strings(file))
        body += bytes(layout.file_middle)
        word = u16 if layout.bits16 else u32
        body += word(number) + bytes(layout.file_end - 1) + bytes([file.kind])
        out += layout.record(body)
    # One entry without contents.
    body = b"".join(layout.string(s) for s in layout.file_strings(File("{app}\\nothing", b"")))
    word = u16 if layout.bits16 else u32
    body += bytes(layout.file_middle) + word(0xFFFFFFFF & (0xFFFF if layout.bits16 else ~0))
    return out + layout.record(body + bytes(layout.file_end))


def strings(layout, count, values):
    return b"".join(layout.string(values.get(n, "")) for n in range(count))


def empty(layout, size):
    """A record without text; `size` from the check table of records.md."""
    return layout.record(bytes(size - 4 if layout.prefix else size))


BMP = b"BM" + bytes(20)


def image(data=BMP):
    return u32(len(data)) + data


def write(name, data):
    with open(os.path.join(OUT, name), "wb") as out:
        out.write(data)


def fnv(data):
    value = 0xCBF29CE484222325
    for byte in data:
        value = (value ^ byte) * 0x100000001B3 & 0xFFFFFFFFFFFFFFFF
    return value


def expect(name, files, method):
    listed = 0
    for file in files:
        if file.encrypted or file.damaged or file.method == "zstd":
            continue
        listed += 1
        MANIFEST.append((name, file.shown, len(file.data), "%016x" % fnv(file.data),
                         file.where["method"]))
    if not listed:
        MANIFEST.append((name, "-", "-", "-", "-"))


def table(kind, total, header, data):
    start = b"rDlPtS" + {
        "02": b"02\x87eVx", "07": b"07\x87eVx",
        "1": b"\xcd\xe6\xd7\x7b\x0b\x2a", "2": b"\xcd\xe6\xd7\x7b\x0b\x2a"}[kind]
    if kind == "02":
        return start + u32(total, 0, 0, 0, 0, 0, header, data)
    if kind == "07":
        body = start + u32(total, 0, 0, 0, header, data)
    elif kind == "1":
        body = start + u32(1, total, 0, 0, 0, header, data)
    else:
        body = start + u32(2) + u64(total, 0) + u32(0, 0) + u64(header, data) + u32(0)
    return body + u32(zlib.crc32(body))


def write_program(name, kind, data, header):
    """A program with the chunks, if any, then the header."""
    if kind in ("1", "2"):
        size = len(with_resource(bytes(64)))
        total = size + len(data) + len(header)
        found = table(kind, total, size + len(data), size if data else 0)
        write(name, with_resource(found) + data + header)
        return
    at = 256 + len(data) + len(header)
    total = at + len(table(kind, 0, 0, 0))
    write(name, marked(at) + data + header
          + table(kind, total, 256 + len(data), 256 if data else 0))


# Fixtures ----------------------------------------------------------------

UNINSTALLER = b"MZ" + noise(77, 700)


def version_1_2(name, identifier, bits16, slices=None):
    layout = Layout(identifier, prefix=True, bits16=bits16, first_slice=1, wide=False,
                    wide_start=False, suboffset=False, checksum="adler32")
    layout.location_flags = lambda file: b"\0"
    layout.file_strings = lambda file: ("", file.path, "")
    ten = identifier.startswith(b"i1.2.10")
    layout.file_middle = 8
    # Attributes, ExternalSize, CopyMode, flags, FileType.
    layout.file_end = (2 if bits16 else 4) + (4 if ten else 0) + 1 + 2 + 1
    files = [
        File("", UNINSTALLER, kind=1, shown="app/unins000.exe"),
        File("{app}\\readme.txt", text(b"readme", 3000)),
        File("{sys}\\Library.dll", noise(3, 2500), shown="sys/Library.dll"),
        File("{app}\\readme.txt", text(b"another", 1500)),
    ]
    chunks = chunks_of(files, "zlib", None)
    counts = [1, len(files) + 1, len(files), 1, 1, 0, 1, 1, 1, 1]
    header = strings(layout, 7, {0: "Fixture", 1: "Fixture 1.0", 3: "{pf}\\Fixture", 6: "setup"})
    header += b"".join(layout.count(n) for n in counts)
    header += b"".join(layout.count(n) for n in (7, 0, 0))
    header += bytes(8 + 4 * 4 + (3 if bits16 else 4))
    sizes = (17, 39, 29, 17, 26) if bits16 else (17, 41, 29, 17, 26)
    first = layout.record(header) + b"License" + image()
    first += empty(layout, sizes[0]) + file_entries(layout, files)
    first += empty(layout, sizes[1]) + empty(layout, sizes[2])
    first += 2 * empty(layout, sizes[3]) + 2 * empty(layout, sizes[4])
    if slices:
        parts = place_in_slices(chunks, slices, b"idska32\x1a")
        for number, part in enumerate(parts):
            write("%s.%d" % (name, number + 1), part)
        data = b""
    else:
        magic = b"idska16\x1a" if bits16 else b"idska32\x1a"
        data = place_inside(chunks, magic + u32(0))
    second = locations(layout, files)
    head = identifier + block(first, "old") + block(second, "old", stored=bool(slices))
    write_program(name + ".exe", "02", data, head)
    expect(name + ".exe", files, "zlib")


def version_3_0_5():
    name = "bzip2-3.0.5.exe"
    identifier = b"Inno Setup Setup Data (3.0.5)".ljust(64, b"\0")
    layout = Layout(identifier, first_slice=1, wide=False, wide_start=False, suboffset=False,
                    checksum="adler32")
    layout.location_flags = lambda file: bytes([4 * (file.method == "bzip2")])
    layout.file_strings = lambda file: ("", file.path, "", "", "")
    layout.file_middle = 20
    layout.file_end = 4 + 4 + 4 + 1
    files = [
        File("{app}\\one.txt", text(b"bzip2", 5000), method="bzip2"),
        File("{app}\\damaged.txt", text(b"damaged", 5000), method="bzip2", damaged=True),
        File("{app}\\two.txt", text(b"zlib", 5000), method="zlib"),
        File("{code:GetDir|none}\\{{three}.bin", noise(5, 300), method="zlib",
             shown="code_GetDir_none/{three}.bin"),
    ]
    chunks = chunks_of(files, "zlib", None)
    header = strings(layout, 21, {0: "Fixture", 11: "setup"}) + bytes(32)
    header += u32(1, 1, 1, 1, len(files) + 1, len(files), 1, 1, 1, 1, 1, 1, 1)
    header += bytes(20 + 16 + 8 + 5 + 5)
    first = header + bytes(44) + image() + image(b"")
    # The method of the header is zlib, so no helper program follows.
    first += bytes(33 + 41 + 37 + 37) + file_entries(layout, files)
    first += bytes(64 + 45 + 47 + 2 * 33 + 2 * 58)
    data = place_inside(chunks)
    head = identifier + block(first, "old") + block(locations(layout, files), "old")
    write_program(name, "02", data, head)
    expect(name, files, "zlib")


def version_4_2_6():
    name = "lzma-4.2.6"
    identifier = b"Inno Setup Setup Data (4.2.6)".ljust(64, b"\0")
    layout = Layout(identifier, first_slice=0, wide=True, wide_start=False, suboffset=True,
                    checksum="md5", encoding="cp1251")
    # TimeStampInUTC, CallInstructionOptimized, ChunkCompressed
    layout.location_flags = lambda file: bytes([4 | 16 * file.filter | 128])
    layout.file_strings = lambda file: ("", file.path, "") + 6 * ("",)
    layout.file_middle = 20
    layout.file_end = 4 + 8 + 2 + 4 + 1
    files = [
        File("{app}\\\u041f\u0440\u0438\u043c\u0435\u0440.txt", text(b"solid", 4000), chunk=1),
        File("{app}\\program.exe", code(9001), chunk=1, filter=True),
        File("{app}\\noise.bin", noise(11, 9000), chunk=2),
        File("{app}\\last.txt", text(b"last", 1000), chunk=3),
    ]
    chunks = chunks_of(files, "lzma", "whole")
    parts = place_in_slices(chunks, 4000, b"idska32\x1a")
    header = strings(layout, 27, {0: "Fixture", 11: "setup"}) + bytes(32)
    header += u32(1, 1, 1, 1, 1, 1, 1, len(files) + 1, len(files), 1, 1, 1, 1, 1, 1, 1)
    header += bytes(20 + 16 + 24 + 8) + u32(1) + bytes(7) + b"\x03" + bytes(6)
    language = bytes(40) + u32(0x419, 1251) + bytes(16)
    first = header + language + bytes(12) + bytes(4) + bytes(46 + 62 + 50 + 55)
    first += file_entries(layout, files) + bytes(80 + 61 + 65 + 2 * 49 + 2 * 74)
    first += image() + image()
    head = identifier + block(first, "lzma") + block(locations(layout, files), "lzma", stored=True)
    write_program(name + ".exe", "07", b"", head)
    for number, part in enumerate(parts):
        write("%s-%d.bin" % (name, number + 1), part)
    expect(name + ".exe", files, "lzma")


def version_5_6():
    name = "lzma2-5.6.0-unicode.exe"
    identifier = b"Inno Setup Setup Data (5.5.7) (u)".ljust(64, b"\0")
    layout = Layout(identifier, first_slice=0, wide=True, wide_start=False, suboffset=True,
                    checksum="sha1", unicode=True)
    layout.location_flags = lambda file: u16(4 | 16 * file.filter | 128)
    layout.file_strings = lambda file: ("", file.path) + 8 * ("",)
    layout.file_middle = 20
    layout.file_end = 4 + 8 + 2 + 4 + 1
    files = [
        File("{app}\\\u65e5\u672c\\\u00e5\u00e4\u00f6.txt", text(b"unicode", 3000), chunk=1),
        # Longer than one block of the call filter.
        File("{app}\\program.exe", code(70001), chunk=1, filter=True),
        File("{app}\\empty", b"", chunk=1),
        File("{app}\\last.txt", text(b"last", 1000), chunk=2),
    ]
    chunks = chunks_of(files, "lzma2", "signed")
    header = strings(layout, 32, {0: "Fixture", 12: "setup"})
    header += u32(1, 1, 1, 1, 1, 1, 1, len(files) + 1, len(files), 1, 1, 1, 1, 1, 1, 1)
    header += bytes(20 + 8 + 1 + 28 + 8) + u32(1) + bytes(5) + b"\x04" + bytes(2 + 2 + 8 + 6)
    first = header + bytes(61 + 12 + 4 + 46 + 62 + 50 + 55) + file_entries(layout, files)
    first += bytes(84 + 61 + 65 + 2 * 49 + 2 * 79) + u32(2) + 2 * image() + u32(1) + image()
    data = place_inside(chunks)
    head = identifier + block(first, "lzma") + block(locations(layout, files), "lzma")
    write_program(name, "1", data, head)
    expect(name, files, "lzma2")


def version_7_2(name, files, method, slices):
    identifier = b"Inno Setup Setup Data (7.2.0)".ljust(64, b"\0")
    layout = Layout(identifier, first_slice=0, wide=True, wide_start=True, suboffset=True,
                    checksum="sha256", unicode=True)
    layout.location_flags = lambda file: bytes([
        2 | 4 * file.filter | 8 * file.encrypted | 16 * (file.method != "stored")])
    layout.file_strings = lambda file: ("", file.path) + 14 * ("",)
    layout.file_middle = 33 + 20
    layout.file_end = 4 + 8 + 2 + 1 + 8 + 1
    chunks = chunks_of(files, method, "signed")
    header = strings(layout, 42, {0: "Fixture"})
    header += u32(1, 1, 1, 1, 1, 1, 1, 1, len(files) + 1, len(files), 1, 1, 1, 1, 1, 1, 1)
    header += bytes(4 + 20 + 8 + 2 + 24 + 3 + 8) + u32(2 if slices else 1) + bytes(6)
    header += bytes([{"lzma2": 4, "zstd": 5}[method]]) + bytes(2 + 8 + 8)
    first = header + bytes(51 + 12 + 4 + 46 + 59 + 47 + 55 + 12) + file_entries(layout, files)
    first += bytes(100 + 61 + 66 + 2 * 49 + 2 * 84)
    png = b"\x89PNG\r\n\x1a\n" + bytes(10)
    first += u32(1) + image() + u32(1) + image(png) + u32(0) + u32(-1, -1, -1)
    if method == "zstd":
        first += image(b"MZ")
    encryption = bytes(49)
    head = identifier + u32(zlib.crc32(encryption)) + encryption + block(first, "wide")
    if slices:
        for number, part in enumerate(place_in_slices(chunks, slices, b"idskb32\x1a", wide=True)):
            write("%s-%d%s.bin" % (name, number // 2 + 1, "ab"[number % 2]), part)
        name += "-0.bin"
        write(name, head + block(locations(layout, files), "wide", stored=True))
    else:
        data = place_inside(chunks)
        name += ".exe"
        write_program(name, "2", data, head + block(locations(layout, files), "wide"))
    expect(name, files, method)


def short(value, size):
    return bytes([len(value)]) + value.encode("ascii").ljust(size - 1, b"\0")


def early_is():
    files = [File("%a\\PROGRAM.EXE", noise(21, 900), shown="app/PROGRAM.EXE"),
             File("%w\\README.TXT", text(b"early", 2000), shown="win/README.TXT")]
    chunks = chunks_of(files, "zlib", None)
    data = place_inside(chunks)
    header = b"IS\x01\x1a\x01\x20" + short("Fixture", 64) + short("Fixture 1.0", 64)
    header += short("", 64) + short("C:\\FIXTURE", 48) + short("Fixture", 48) + b"\1\1"
    header += u16(1, len(files), 1, 0, 1) + short("%a", 48)
    for file in files:
        header += b"\1\1" + u32(file.where["start"]) + short(file.path, 64) + u32(DOS_TIME)
        header += b"\xff" * 8 + u32(len(file.data), len(file.where["pack"]))
        header += checksum("adler32", file.data) + b"\0"
    os.makedirs(os.path.join(OUT, "is"), exist_ok=True)
    write("is/SETUP.0", header + bytes(289 + 310))
    write("is/SETUP.1", data)
    expect("is/SETUP.0", files, "zlib")


def stream(data, stored=False):
    packed = data if stored else zlib.compress(data)
    head = u32(0xFFFFFFFF if stored else len(packed), len(data)) + checksum("adler32", data)
    return checksum("adler32", head) + head + packed


def early_i108():
    files = [File("{app}\\PROGRAM.EXE", noise(22, 900)),
             File("{sys}\\README.TXT", text(b"i108", 2000), shown="sys/README.TXT")]
    chunks = chunks_of(files, "zlib", None)
    data = place_inside(chunks)
    header = short("Fixture", 64) + short("Fixture 1.0", 64) + short("", 64) + short("", 48)
    header += short("", 48) + u16(1, len(files), 0, 0, 0, 0, 0, 0) + u32(94) + bytes(9)
    out = b"i108h16\x1a" + stream(header) + stream(text(b"x", 800)[:94]) + stream(short("{app}", 48))
    for file in files:
        out += stream(u32(file.where["start"]) + short(file.path, 64) + u32(DOS_TIME)
                      + b"\xff" * 8 + u32(len(file.data), len(file.where["pack"]))
                      + checksum("adler32", file.data) + b"\0\0")
    os.makedirs(os.path.join(OUT, "i108"), exist_ok=True)
    write("i108/SETUP.0", out)
    write("i108/SETUP.1", data)
    expect("i108/SETUP.0", files, "zlib")


def early_i109():
    files = [File("", UNINSTALLER, shown="app/unins000.exe"),
             File("{app}\\README.TXT", text(b"i109", 2000)),
             File("{app}\\NOISE.BIN", noise(23, 1200))]
    chunks = chunks_of(files, "zlib", None)
    parts = place_in_slices(chunks, 1400, b"idska32\x1a")
    header = short("Fixture", 64) + short("Fixture 1.0", 64) + 3 * short("", 64) + bytes(64)
    header += u32(0, len(files), 0, 0, 0, 0, 0, 0) + u32(0) + bytes(14)
    out = b"i109-32\x1a" + stream(header)
    for file in files:
        out += stream(short(file.path, 64) + u64(FILETIME) + bytes(8)
                      + u32(len(file.data), len(file.where["pack"]))
                      + checksum("adler32", file.data) + bytes(3))
    for file in files:
        first, last = file.where["slices"]
        out += stream(u32(first + 1, last + 1, file.where["start"]), stored=True)
    stub = b"MZ".ljust(600, b"\0")
    found = b"rDlPtSVx\x87eVx" + u32(640 + len(out), 0, 0, 0, 0, 640, 0)
    os.makedirs(os.path.join(OUT, "i109"), exist_ok=True)
    write("i109/SETUP.EXE", stub + found + out)
    for number, part in enumerate(parts):
        write("i109/SETUP.%d" % (number + 1), part)
    expect("i109/SETUP.EXE", files, "zlib")


version_1_2("zlib-1.2.5", b"i1.2.5---32\x1a", False)
version_1_2("slices-1.2.10", b"i1.2.10--32\x1a", False, slices=1600)
version_1_2("win16-1.2.10", b"i1.2.10--16\x1a", True)
version_3_0_5()
version_4_2_6()
version_5_6()
version_7_2("external-7.2.0", [
    File("{app}\\stored.bin", noise(31, 5000), method="stored", chunk=1),
    File("{app}\\copy {{x}.txt", text(b"stored", 500), method="stored", chunk=1,
         shown="app/copy {x}.txt"),
    File("{app}\\secret.txt", text(b"secret", 900), chunk=2, encrypted=True),
    File("{commonpf32}\\Fixture\\program.exe", code(5000), chunk=3, filter=True,
         shown="commonpf32/Fixture/program.exe"),
], "lzma2", 2600)
version_7_2("zstd-7.2.0", [File("{app}\\file.txt", text(b"zstd", 900), method="zstd")], "zstd", None)
early_is()
early_i108()
early_i109()

MANIFEST.sort()
with open(os.path.join(OUT, "manifest.tsv"), "w", encoding="utf-8", newline="\n") as out:
    out.write("fixture\tpath\tsize\tfnv64\tmethod\n")
    for row in MANIFEST:
        out.write("\t".join(map(str, row)) + "\n")
