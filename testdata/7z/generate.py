#!/usr/bin/env python3
"""Make the 7z fixtures, manifest.tsv and archives.tsv, and check them.

usage: generate.py WORKDIR [--check]

WORKDIR is a directory for temporary files. With --check the archives in this
directory are left alone and only compared with manifest.tsv.

Needs 7-Zip 26.01 as `7zz`; `7z` (p7zip-project 17.x, for the codecs 7-Zip does
not have) and `bsdtar`. The container layout follows DOC/7zFormat.txt of 7-Zip.
"""
import bz2
import hashlib
import io
import json
import lzma
import os
import shutil
import stat
import struct
import subprocess
import sys
import tarfile
import zlib
from collections import namedtuple
from pathlib import Path

HERE = Path(__file__).resolve().parent
SEVEN, P7ZIP, BSDTAR = "7zz", "7z", "bsdtar"
# One with libzstd, which that of macOS lacks.
LIBARCHIVE = "/opt/homebrew/opt/libarchive/bin/bsdtar"
SIGNATURE = b"7z\xbc\xaf\x27\x1c"
EPOCH = 116444736000000000
# 2009-02-03 04:05:06.1234567 UTC
MTIME = EPOCH + 1233633906 * 10**7 + 1234567
PASSWORD = "unretro"
ENV = dict(os.environ, TZ="UTC", LC_ALL="en_US.UTF-8")

Item = namedtuple("Item", "path kind data mtime ctime atime attr state",
                  defaults=(None, None, None, None, "ok"))
Link = namedtuple("Link", "target")


def crc32(data):
    return zlib.crc32(data)


def fnv64(data):
    value = 0xCBF29CE484222325
    for byte in data:
        value = ((value ^ byte) * 0x100000001B3) & 0xFFFFFFFFFFFFFFFF
    return "%016x" % value


# --- contents ---------------------------------------------------------------

class Rng:
    def __init__(self, seed):
        self.seed, self.count, self.pool = seed.encode(), 0, b""

    def bytes(self, size):
        while len(self.pool) < size:
            self.pool += hashlib.sha256(self.seed + b"%d" % self.count).digest()
            self.count += 1
        out, self.pool = self.pool[:size], self.pool[size:]
        return out

    def below(self, limit):
        return int.from_bytes(self.bytes(4), "little") % limit

    def pick(self, options):
        return options[self.below(len(options))]


WORDS = """amber anchor basin beacon bridge candle canyon cedar cobalt copper delta drift ember
fable falcon fern flint garnet glacier harbor hazel indigo island jasper kettle lantern lichen
marble meadow nickel ocean onyx orchard pebble pepper quartz raven ridge saffron salt shadow
silver spruce thistle timber umber valley velvet walnut willow winter yarrow zephyr""".split()


def text(size, seed="text"):
    rng, out, line = Rng(seed), [], 1
    total = 0
    while total < size:
        words = [rng.pick(WORDS) for _ in range(4 + rng.below(6))]
        out.append("%04d %s.\n" % (line, " ".join(words)))
        total += len(out[-1])
        line += 1
    return "".join(out).encode()[:size]


def counters(size):
    out, number = [], 0
    while number * 40 < size:
        out.append(b"row %07d  square %012d end.\n" % (number, number * number))
        number += 1
    return b"".join(out)[:size]


def noise(size, seed="noise"):
    return Rng(seed).bytes(size)


def table(size, width):
    """Records of `width` bytes whose fields change slowly."""
    rng, row, out = Rng("table%d" % width), bytearray(noise(width, "row")), bytearray()
    while len(out) < size:
        for i in range(width):
            row[i] = (row[i] + (i * 7 + 3) % 11 + rng.below(2)) & 255
        out += row
    return bytes(out[:size])


def far():
    """A repeat from 45000 bytes back, and runs far longer than 258 bytes."""
    block = noise(700, "far")
    return block + bytes(20000) + b"\xff" * 24300 + block + b"tail"


def code(cpu, size):
    """Invented instructions with calls to few absolute targets, so that every
    branch filter for `cpu` changes the data and helps."""
    rng = Rng(cpu)
    targets = [rng.below(1 << 20) & ~15 for _ in range(6)]
    out = bytearray()
    while len(out) < size:
        pos, target, call = len(out), rng.pick(targets), rng.below(3) == 0
        off = target - pos
        if cpu == "x86":
            if call:
                op = rng.pick([b"\xe8", b"\xe8", b"\xe9", b"\x0f\x84", b"\x0f\x8f"])
                out += op + struct.pack("<i", target - pos - len(op) - 4)
            else:
                out += rng.pick([b"\x55\x89\xe5", b"\x8b\x45\x08", b"\x83\xc4\x0c", b"\xc9\xc3",
                                 b"\x31\xc0", b"\x68\x00\x10\x40\x00", b"\x85\xc0\x74\x0a",
                                 b"\xe8\xe8\xff\xff\xff", b"\xe9\x00\xe8\x01\x00\x00", b"\x90"])
        elif cpu == "arm":
            word = 0xEB000000 | ((off - 8) >> 2 & 0xFFFFFF) if call else rng.pick(
                [0xE1A00001, 0xE5901004, 0xE92D4010, 0xE8BD8010, 0xE3A00000])
            out += struct.pack("<I", word)
        elif cpu == "armt":
            if call:
                off -= 4
                out += struct.pack("<HH", 0xF000 | off >> 12 & 0x7FF, 0xF800 | off >> 1 & 0x7FF)
            else:
                out += struct.pack("<H", rng.pick([0xB510, 0x2000, 0x4770, 0x6801, 0xBD10]))
        elif cpu == "arm64":
            if call and rng.below(2):
                word = 0x94000000 | off >> 2 & 0x3FFFFFF
            elif call:
                page = (target >> 12) - (pos >> 12)
                word = 0x90000000 | (page & 3) << 29 | (page >> 2 & 0x7FFFF) << 5 | rng.below(3)
            else:
                word = rng.pick([0xA9BF7BFD, 0x910003FD, 0xD65F03C0, 0xF9400000, 0x52800000])
            out += struct.pack("<I", word)
        elif cpu == "ppc":
            word = 0x48000001 | off & 0x3FFFFFC if call else rng.pick(
                [0x7C0802A6, 0x9421FFF0, 0x4E800020, 0x38600000, 0x80010014])
            out += struct.pack(">I", word)
        elif cpu == "sparc":
            word = 0x40000000 | off >> 2 & 0x3FFFFFFF if call else rng.pick(
                [0x01000000, 0x9DE3BFA0, 0x81C7E008, 0x81E80000, 0x90102000])
            out += struct.pack(">I", word)
        elif cpu == "riscv":
            kind = rng.below(3) if call else 3
            if kind == 0:  # jal ra
                word = (off >> 20 & 1) << 31 | (off >> 1 & 0x3FF) << 21 | (off >> 11 & 1) << 20
                out += struct.pack("<I", word | (off >> 12 & 0xFF) << 12 | 0xEF)
            elif kind < 3:  # auipc ra + jalr ra, or auipc a0 + addi a0
                high, low = off + 0x800 >> 12 & 0xFFFFF, off & 0xFFF
                reg, second = (1, 0x67) if kind == 1 else (10, 0x13)
                out += struct.pack("<II", high << 12 | reg << 7 | 0x17,
                                   low << 20 | reg << 15 | reg << 7 | second)
            else:
                out += rng.pick([struct.pack("<I", 0x00008067), struct.pack("<I", 0xFF010113),
                                 struct.pack("<H", 0x4501), struct.pack("<H", 0x8082)])
        elif cpu == "ia64":
            disp = (off >> 4) & 0x1FFFFF
            branch = 5 << 37 | (disp >> 20) << 36 | (disp & 0xFFFFF) << 13
            nop, template = 1 << 27, rng.pick([0x10, 0x16, 0x00, 0x12])
            slots = [nop, nop, nop]
            if template == 0x10:
                slots[2] = branch
            elif template == 0x16:
                slots = [branch] * 3
            elif template == 0x12:
                slots[1:] = [branch, branch]
            out += (template | slots[0] << 5 | slots[1] << 46 | slots[2] << 87).to_bytes(16, "little")
    return bytes(out[:size])


# --- a writer for layouts the programs do not produce -------------------------

def num(value):
    for extra in range(9):
        if extra == 8 or value < 1 << (7 * (extra + 1)):
            break
    if extra == 8:
        return b"\xff" + struct.pack("<Q", value)
    first = (0xFF00 >> extra & 0xFF) | value >> (8 * extra)
    return bytes([first]) + (value & (1 << 8 * extra) - 1).to_bytes(extra, "little")


def wide(value):
    """The longest spelling of a number."""
    return b"\xff" + struct.pack("<Q", value)


def bits(flags):
    out = bytearray((len(flags) + 7) // 8)
    for i, flag in enumerate(flags):
        if flag:
            out[i // 8] |= 0x80 >> i % 8
    return bytes(out)


def optional(values):
    """The "all are defined" byte and the bits after it."""
    if all(v is not None for v in values):
        return b"\x01"
    return b"\x00" + bits([v is not None for v in values])


def digests(values):
    return optional(values) + b"".join(struct.pack("<I", v) for v in values if v is not None)


Coder = namedtuple("Coder", "id props inputs", defaults=(b"", 1))
# binds: (input stream, output stream); packed: input streams in order of storage
Folder = namedtuple("Folder", "coders binds packed streams sizes contents crcs",
                    defaults=("each",))
COPY, LZMA, LZMA2 = b"\0", b"\3\1\1", b"\x21"
LZMA_PROPS = struct.pack("<BI", 93, 1 << 16)


def pack_lzma(data):
    return lzma.compress(data, lzma.FORMAT_RAW, filters=[
        dict(id=lzma.FILTER_LZMA1, dict_size=1 << 16, lc=3, lp=0, pb=2)])


def one(coder, stream, contents, crcs="each"):
    return Folder([coder], [], [0], [stream], [sum(map(len, contents))], contents, crcs)


def copy(*contents, crcs="each"):
    return one(Coder(COPY), b"".join(contents), list(contents), crcs)


def squeeze(*contents, crcs="each"):
    return one(Coder(LZMA, LZMA_PROPS), pack_lzma(b"".join(contents)), list(contents), crcs)


def streams_info(folders, pack_pos=0, n=num, pack_crcs=False, substreams=True):
    streams = [s for f in folders for s in f.streams]
    out = b"\x06" + n(pack_pos) + n(len(streams))
    out += b"\x09" + b"".join(n(len(s)) for s in streams)
    if pack_crcs:
        out += b"\x0a" + digests([crc32(s) for s in streams])
    out += b"\0\x07\x0b" + n(len(folders)) + b"\0"
    for f in folders:
        out += n(len(f.coders))
        for c in f.coders:
            flags = len(c.id) | (0x10 if c.inputs != 1 else 0) | (0x20 if c.props else 0)
            out += bytes([flags]) + c.id
            if c.inputs != 1:
                out += n(c.inputs) + n(1)
            if c.props:
                out += n(len(c.props)) + c.props
        for source, target in f.binds:
            out += n(source) + n(target)
        if len(f.packed) > 1:
            out += b"".join(n(i) for i in f.packed)
    out += b"\x0c" + b"".join(n(s) for f in folders for s in f.sizes)
    whole = [crc32(b"".join(f.contents)) if f.crcs == "whole" else None for f in folders]
    if any(w is not None for w in whole):
        out += b"\x0a" + digests(whole)
    out += b"\0"
    if substreams:
        out += b"\x08"
        if any(len(f.contents) != 1 for f in folders):
            out += b"\x0d" + b"".join(n(len(f.contents)) for f in folders)
        if any(len(f.contents) > 1 for f in folders):
            out += b"\x09" + b"".join(n(len(c)) for f in folders for c in f.contents[:-1])
        crcs = [crc32(c) if f.crcs == "each" else None for f in folders for c in f.contents
                if not (f.crcs == "whole" and len(f.contents) == 1)]
        if any(c is not None for c in crcs):
            out += b"\x0a" + digests(crcs)
        out += b"\0"
    return out + b"\0"


def files_info(items, n=num, extra=b"", start_pos=None):
    out = b"\x05" + n(len(items)) + extra

    def prop(kind, body):
        return bytes([kind]) + n(len(body)) + body
    empty = [i for i in items if not i.data]
    if empty:
        out += prop(0x0E, bits([not i.data for i in items]))
        if any(i.kind in ("file", "anti") for i in empty):
            out += prop(0x0F, bits([i.kind in ("file", "anti") for i in empty]))
        if any(i.kind.startswith("anti") for i in empty):
            out += prop(0x10, bits([i.kind.startswith("anti") for i in empty]))
    names = b"".join(i.path.encode("utf-16-le", "surrogatepass") + b"\0\0" for i in items)
    out += prop(0x11, b"\0" + names)
    for kind, field, form in ((0x12, "ctime", "<Q"), (0x13, "atime", "<Q"),
                              (0x14, "mtime", "<Q"), (0x15, "attr", "<I")):
        values = [getattr(i, field) for i in items]
        if any(v is not None for v in values):
            out += prop(kind, optional(values) + b"\0" + b"".join(
                struct.pack(form, v) for v in values if v is not None))
    if start_pos:
        out += prop(0x18, optional(start_pos) + b"\0" + b"".join(
            struct.pack("<Q", v) for v in start_pos))
    return out + b"\0"


def wrap(body, header, minor=4, major=0, header_crc=None, start_crc=None, offset=None, size=None):
    crc = crc32(header) if header_crc is None else header_crc
    start = struct.pack("<QQI", len(body) if offset is None else offset,
                        len(header) if size is None else size, crc)
    crc = crc32(start) if start_crc is None else start_crc
    return SIGNATURE + bytes([major, minor]) + struct.pack("<I", crc) + start + body + header


def encoded(body, header, times=1, squeezed=True):
    for _ in range(times):
        folder = (squeeze if squeezed else copy)(header, crcs="whole")
        header = b"\x17" + streams_info([folder], len(body), substreams=False)
        body += folder.streams[0]
    return body, header


def build(folders, items, gap=b"", n=num, extra=b"", props=b"", minor=4, start_pos=None,
          pack_crcs=False, encode=0, squeezed=True, before_header=b""):
    body = gap + b"".join(s for f in folders for s in f.streams)
    main = b"\x04" + streams_info(folders, len(gap), n, pack_crcs) if folders else b""
    header = b"\x01" + props + main + files_info(items, n, extra, start_pos) + b"\0"
    body += before_header
    if encode:
        body, header = encoded(body, header, encode, squeezed)
    return wrap(body, header, minor)


# --- a reader for headers, to compare names, times, attributes, sizes, CRCs ---

class Reader:
    def __init__(self, data):
        self.data, self.at = data, 0

    def take(self, size):
        out = self.data[self.at:self.at + size]
        assert len(out) == size, "header ends early"
        self.at += size
        return out

    def byte(self):
        return self.take(1)[0]

    def num(self):
        first, value = self.byte(), 0
        for i in range(8):
            if not first & 0x80 >> i:
                return value | (first & (0x80 >> i) - 1) << 8 * i
            value |= self.byte() << 8 * i
        return value

    def bits(self, count):
        raw = self.take((count + 7) // 8)
        return [bool(raw[i // 8] & 0x80 >> i % 8) for i in range(count)]

    def optional(self, count):
        return [True] * count if self.byte() else self.bits(count)

    def digests(self, count):
        return [struct.unpack("<I", self.take(4))[0] if d else None for d in self.optional(count)]


def read_streams(r):
    info = dict(pos=0, packs=[], folders=[], sizes=[], crcs=[], counts=None)
    while kind := r.byte():
        if kind == 6:
            info["pos"], count = r.num(), r.num()
            while sub := r.byte():
                if sub == 9:
                    info["packs"] = [r.num() for _ in range(count)]
                else:
                    assert sub == 10
                    r.digests(count)
        elif kind == 7:
            assert r.byte() == 11
            count = r.num()
            assert r.byte() == 0
            for _ in range(count):
                coders, total = [], 0
                for _ in range(r.num()):
                    flags = r.byte()
                    codec = r.take(flags & 15)
                    inputs = 1
                    if flags & 16:
                        inputs, outputs = r.num(), r.num()
                        assert outputs == 1
                    coders.append((codec, r.take(r.num()) if flags & 32 else b""))
                    total += inputs
                binds = [(r.num(), r.num()) for _ in range(len(coders) - 1)]
                if total - len(binds) > 1:
                    for _ in range(total - len(binds)):
                        r.num()
                info["folders"].append((coders, binds, total - len(binds)))
            assert r.byte() == 12
            sizes = [[r.num() for _ in f[0]] for f in info["folders"]]
            crcs = [None] * count
            while sub := r.byte():
                assert sub == 10
                crcs = r.digests(count)
            info["whole"] = [s[next(i for i in range(len(s)) if i not in [b[1] for b in f[1]])]
                             for s, f in zip(sizes, info["folders"])]
            info["counts"], info["fcrc"] = [1] * count, crcs
            info["sizes"], info["crcs"] = [[w] for w in info["whole"]], [[c] for c in crcs]
        else:
            assert kind == 8
            sub = r.byte()
            if sub == 13:
                info["counts"] = [r.num() for _ in info["folders"]]
                sub = r.byte()
            info["sizes"] = []
            for whole, count in zip(info["whole"], info["counts"]):
                part = [r.num() for _ in range(count - 1)] if sub == 9 else []
                info["sizes"].append(part + [whole - sum(part)] if count else [])
            if sub == 9:
                sub = r.byte()
            known = [c == 1 and f is not None for c, f in zip(info["counts"], info["fcrc"])]
            found = iter([None] * 100000)
            if sub == 10:
                found = iter(r.digests(sum(c for c, k in zip(info["counts"], known) if not k)))
                sub = r.byte()
            assert sub == 0
            info["crcs"] = [[f] if k else [next(found) for _ in range(c)]
                            for c, k, f in zip(info["counts"], known, info["fcrc"])]
    return info


def read_archive(data):
    """The list of (item without data, size, CRC) and the streams info."""
    major, minor = data[6:8]
    offset, size, crc = struct.unpack("<QQI", data[12:32])
    assert data[:6] == SIGNATURE and crc32(data[12:32]) == struct.unpack("<I", data[8:12])[0]
    if not size:
        return [], None
    header = data[32 + offset:32 + offset + size]
    assert crc32(header) == crc
    r = Reader(header)
    while (kind := r.byte()) == 0x17:
        info = read_streams(r)
        (coders, _, _), = info["folders"]
        packed = data[32 + info["pos"]:][:info["packs"][0]]
        (codec, props), = coders
        if codec == LZMA:
            d, dict_size = props[0], struct.unpack("<I", props[1:])[0]
            packed = lzma.LZMADecompressor(lzma.FORMAT_RAW, filters=[dict(
                id=lzma.FILTER_LZMA1, dict_size=dict_size, lc=d % 9, lp=d // 9 % 5,
                pb=d // 45)]).decompress(packed, info["whole"][0])
        else:
            assert codec == COPY, "encrypted header"
        assert len(packed) == info["whole"][0] and crc32(packed) == info["fcrc"][0]
        r = Reader(packed)
    assert kind == 1
    info, items = None, []
    while kind := r.byte():
        if kind == 2:
            while r.byte():
                r.take(r.num())
        elif kind == 4:
            info = read_streams(r)
        else:
            assert kind == 5
            count = r.num()
            found, empty = {}, []
            while prop := r.byte():
                body = Reader(r.take(r.num()))
                if prop == 14:
                    empty = body.bits(count)
                elif prop in (15, 16):
                    found[prop] = body.bits(sum(empty))
                elif prop == 17:
                    assert body.byte() == 0
                    raw, names, start = body.data, [], 1
                    for i in range(1, len(raw), 2):
                        if raw[i:i + 2] == b"\0\0":
                            names.append(raw[start:i].decode("utf-16-le", "surrogatepass"))
                            start = i + 2
                elif prop in (18, 19, 20, 21):
                    size, form = (4, "<I") if prop == 21 else (8, "<Q")
                    known = body.optional(count)
                    assert body.byte() == 0
                    found[prop] = [struct.unpack(form, body.take(size))[0] if k else None
                                   for k in known]
            empty = empty or [False] * count
            streams = iter([(s, c) for a, b in zip(info["sizes"], info["crcs"])
                            for s, c in zip(a, b)] if info else [])
            nothing, index = [None] * count, 0
            for i in range(count):
                size, crc, kind_ = 0, None, "file"
                if empty[i]:
                    is_file = 15 in found and found[15][index]
                    anti = 16 in found and found[16][index]
                    kind_ = ("anti" if is_file else "anti-dir") if anti else (
                        "file" if is_file else "dir")
                    index += 1
                else:
                    size, crc = next(streams)
                item = Item(names[i], kind_, None, *[found.get(p, nothing)[i]
                                                     for p in (20, 18, 19, 21)])
                if item.attr and item.attr >> 28 == 0xA:
                    item = item._replace(kind="symlink")
                items.append((item, size, crc))
    return items, info


# --- running the programs ------------------------------------------------------

def run(*args, ok=(0,), cwd=None, data=None):
    done = subprocess.run([str(a) for a in args], stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                          input=data or b"", cwd=cwd, env=ENV)
    if ok is not None and done.returncode not in ok:
        sys.exit("%s: %d\n%s%s" % (args, done.returncode, done.stdout.decode(errors="replace"),
                                   done.stderr.decode(errors="replace")))
    return done


def filetime_ns(value):
    return (value - EPOCH) * 100


class Maker:
    def __init__(self, work):
        self.work = work
        self.rows, self.archives, self.extra_methods = [], [], set()

    def tree(self, files, mtime=MTIME, modes=None):
        root = self.work / "tree"
        if root.exists():
            shutil.rmtree(root)
        root.mkdir()
        modes = modes or {}
        for path, content in files.items():
            target = root / path
            target.parent.mkdir(parents=True, exist_ok=True)
            if content is None:
                target.mkdir(exist_ok=True)
            elif isinstance(content, Link):
                target.symlink_to(content.target)
            else:
                target.write_bytes(content)
        for path, _ in sorted(files.items(), reverse=True):
            target = root / path
            if not target.is_symlink():
                target.chmod(modes.get(path, 0o755 if target.is_dir() else 0o644))
            os.utime(target, ns=(filetime_ns(mtime),) * 2, follow_symlinks=False)
        return root

    def tool(self, name, files, *args, program=SEVEN, note="", password=None, modes=None,
             order=None, changes=None, steps=None, mtime=MTIME, listed=True, volumes=False,
             codec_tool=SEVEN):
        """An archive written by 7-Zip."""
        root = self.tree(files, mtime, modes)
        target = self.work / "new.7z"
        for old in self.work.glob("new.7z*"):
            old.unlink()
        tops = order or sorted({p.split("/")[0] for p in files})
        for step in steps or [("a", list(args), tops)]:
            command, options, paths = step
            if program == LIBARCHIVE:
                run(program, "-cf", target, *options, "--", *paths, cwd=root)
            else:
                run(program, command, "-mmt=1", *options, target, "--", *paths, cwd=root)
        if changes is not None:
            expected = {i.path: i for i in changes}
        else:
            expected = {}
            for path, content in files.items():
                kind = "dir" if content is None else (
                    "symlink" if isinstance(content, Link) else "file")
                content = content.target.encode() if kind == "symlink" else content or b""
                expected[path] = Item(path, kind, content)
        if volumes:
            data = [p.read_bytes() for p in sorted(self.work.glob("new.7z.*"))]
            whole = b"".join(data)
        else:
            whole = target.read_bytes()
            data = whole
        items = []
        if listed:
            for item, size, crc in read_archive(whole)[0]:
                want = expected.pop(item.path)
                assert want.kind == item.kind, (name, item)
                assert len(want.data) == size and (not size or crc == crc32(want.data)), item
                assert item.mtime in (mtime, None), (name, item)
                items.append(item._replace(data=want.data))
            assert not expected, (name, expected)
        else:
            shown = self.listing(target, password)
            for entry in shown:
                want = expected.pop(entry["Path"])
                mode = (root / want.path).lstat().st_mode
                attr = mode << 16 | 0x8000 | (0x10 if want.kind == "dir" else 0x20)
                items.append(want._replace(mtime=mtime, attr=attr))
            assert not expected, (name, expected)
        self.add(name, data, items, note, password, tool=codec_tool)

    def listing(self, path, password=None, program=SEVEN, kind=()):
        out = run(program, "l", "-slt", "-sccUTF-8", "-p" + (password or "wrong"), *kind, path,
                  ok=None).stdout.decode(errors="replace")
        entries = []
        if "\n----------\n" not in out:
            return None
        for block in out.split("\n----------\n", 1)[1].split("\n\n"):
            entry = dict(line.split(" = ", 1) if " = " in line else (line[:-2], "")
                         for line in block.splitlines() if " =" in line)
            if "Path" in entry:
                entries.append(entry)
        return entries

    def add(self, name, data, items, note, password=None, tool=SEVEN):
        if isinstance(data, list):
            for index, part in enumerate(data, 1):
                (HERE / ("%s.%03d" % (name, index))).write_bytes(part)
            name, size = name + ".001", sum(map(len, data))
        else:
            (HERE / name).write_bytes(data)
            size = len(data)
        self.rows += [(name, item) for item in items]
        if not items:
            self.rows.append((name, None))
        self.archives.append(dict(archive=name, size=size, password=password or "-", tool=tool,
                                  note=note))

    # Compare with the programs: bytes, sizes, CRCs, times.
    def verify(self, archive, rows):
        name, path = archive["archive"], HERE / archive["archive"]
        password = None if archive["password"] == "-" else archive["password"]
        program = archive["tool"]
        done = run(program, "x", "-so", "-p" + (password or "wrong"), path, ok=None)
        shown = self.listing(path, password, program)
        problems = []
        if rows[0]["kind"] in ("empty", "unreadable"):
            good = (shown == [] and done.returncode == 0) if rows[0]["kind"] == "empty" else (
                shown is None or done.returncode)
            if not good:
                problems.append("7zz lists %r" % shown)
            archive["bsdtar"] = "ok" if not run(BSDTAR, "-tf", path, ok=None).returncode else "no"
            return problems
        if shown is None or len(shown) != len(rows):
            archive["bsdtar"] = "no"
            return ["7zz lists %s of %d entries" % (shown and len(shown), len(rows))]
        good = all(r["state"] == "ok" for r in rows)
        if good != (done.returncode == 0):
            problems.append("7zz exit code %d" % done.returncode)
        at, archive["method"] = 0, "|".join(dict.fromkeys(
            e["Method"] for e in shown if e.get("Method")))
        for row, entry in zip(rows, shown):
            size = int(row["size"])
            if not good:
                # What a damaged file does to the output of the rest varies.
                at = None
                alone = run(program, "x", "-so", path, "--", row["path"], ok=None)
                same = fnv64(alone.stdout) == row["fnv64"]
                # The exit code also covers the files in front of this one.
                if not (same if row["state"] == "ok" else alone.returncode):
                    problems.append("%s: 7zz content alone" % row["path"])
            if int(entry["Size"] or 0) != size:
                problems.append("%s: 7zz size %s" % (row["path"], entry["Size"]))
            if (entry.get("Anti") == "+") != row["kind"].startswith("anti"):
                problems.append("%s: 7zz anti" % row["path"])
            flags = entry.get("Attributes", "").split(" ")[0]
            if flags and ("D" in flags) != (row["kind"] in ("dir", "anti-dir")):
                problems.append("%s: 7zz folder" % row["path"])
            for field, label in (("mtime", "Modified"), ("ctime", "Created"),
                                 ("atime", "Accessed")):
                if not same_time(row[field], entry.get(label, ""), program == P7ZIP):
                    problems.append("%s: 7zz %s %s" % (row["path"], label, entry.get(label)))
            if size and at is not None:
                if fnv64(done.stdout[at:at + size]) != row["fnv64"]:
                    problems.append("%s: 7zz content" % row["path"])
                at += size
        if at is not None and at != len(done.stdout):
            problems.append("7zz wrote %d bytes, not %d" % (len(done.stdout), at))
        # bsdtar has no link targets in the output and no volumes.
        want = [r for r in rows if r["kind"] == "file"]
        done = run(BSDTAR, "-xOf", path, ok=None)
        at, same = 0, done.returncode == 0
        for row in want:
            size = int(row["size"])
            same = same and fnv64(done.stdout[at:at + size]) == row["fnv64"]
            at += size
        archive["bsdtar"] = "ok" if same and at == len(done.stdout) else "no"
        return problems


def same_time(stamp, shown, whole=False):
    if stamp == "-":
        return shown == ""
    seconds, ticks = divmod(int(stamp) - EPOCH, 10**7)
    if not 0 <= seconds < 253402300800:
        return True  # years a program may show in its own way
    import datetime
    day = datetime.datetime(1970, 1, 1) + datetime.timedelta(seconds=seconds)
    want = day.strftime("%Y-%m-%d %H:%M:%S")
    # p7zip shows whole seconds.
    return shown[:19] == want and (whole and len(shown) == 19 or int((shown[20:] or "0").ljust(7, "0")[:7]) == ticks)


# --- the fixtures ----------------------------------------------------------------

def make(m):
    prose, x86 = text(3000), code("x86", 2999)
    small = {"readme.txt": text(600, "readme"), "code.bin": code("x86", 1201)}
    pair = {"prose.txt": prose, "code.bin": x86}

    # Methods.
    def method(name, files, *args, **kw):
        m.tool("method-%s.7z" % name, files, *args, **kw)
    method("copy", small, "-m0=Copy")
    method("lzma", pair, "-m0=LZMA:d=64k")
    method("lzma-lc8-lp0-pb0", pair, "-m0=LZMA:lc=8:lp=0:pb=0:d=64k")
    method("lzma-lc0-lp4-pb4", {"table.bin": table(4000, 16)}, "-m0=LZMA:lc=0:lp=4:pb=4:d=64k")
    method("lzma-eos", pair, "-m0=LZMA:d=64k:eos", note="end marker in the LZMA stream")
    method("lzma-small-dictionary", {"far.bin": far(), "prose.txt": text(9000, "long")},
           "-m0=LZMA:d=4k", note="data larger than the 4 KiB dictionary")
    method("lzma-far", {"far.bin": far()}, "-m0=LZMA:d=64k")
    method("lzma2", pair, "-m0=LZMA2:d=64k")
    method("lzma2-stored-chunks", {"a-noise.bin": noise(2100), "b-prose.txt": prose,
                                   "c-noise.bin": noise(700, "n2")}, "-m0=LZMA2:d=64k",
           note="uncompressed chunks between compressed ones")
    method("lzma2-blocks", {"counters.txt": counters(10000) * 30}, "-m0=LZMA2:d=64k:c=64k",
           note="several independent blocks, dictionary resets")
    for order, files in ((2, pair), (3, {"far.bin": far(), "noise.bin": noise(3000)}), (4, pair),
                         (6, pair), (16, pair), (32, pair)):
        method("ppmd-o%d" % order, files, "-m0=PPMd:o=%d:mem=1m" % order)
    for order, files in ((6, {"counters.txt": counters(60000)}), (32, {"long.txt": text(24000, "long")})):
        name, sizes = "ppmd-o%d-restart" % order, []
        for memory in ("1m", "64k"):
            method(name, files, "-m0=PPMd:o=%d:mem=%s" % (order, memory),
                   note="64 KiB run out, the model starts again")
            sizes.append((HERE / ("method-%s.7z" % name)).read_bytes()[32:-120])
        assert sizes[0] != sizes[1], "memory did not run out"
        first = next(i for i, a in enumerate(m.rows) if a[0] == "method-%s.7z" % name)
        del m.rows[first], m.archives[-2]
    method("bzip2", pair, "-m0=BZip2")
    method("bzip2-multithreaded", {"counters.txt": counters(10000) * 26}, "-mmt=4",
           "-m0=BZip2:d=100k:pass=1", note="several 100k blocks compressed by 4 threads")
    method("bzip2-far", {"far.bin": far()}, "-m0=BZip2:pass=2")
    method("deflate", pair, "-m0=Deflate")
    method("deflate-stored", {"a-noise.bin": noise(900), "b-prose.txt": prose}, "-m0=Deflate")
    method("deflate-far", {"far.bin": far()}, "-m0=Deflate:fb=258:pass=3")
    method("deflate64", pair, "-m0=Deflate64")
    method("deflate64-far", {"far.bin": far()}, "-m0=Deflate64:fb=257",
           note="distance over 32 KiB, lengths over 258")
    short = {"prose.txt": text(500)}
    for codec in ("zstd", "brotli", "lz4", "lz5", "lizard"):
        # p7zip 17.05 writes broken LZ4 streams with one thread.
        method("other-" + codec, short, "-mmt=2", "-m0=" + codec, program=P7ZIP, codec_tool=P7ZIP, mtime=MTIME - 1234567,
               note="method of the 7-Zip-zstd family, not known to 7-Zip")
    m.tool("method-zstd-libarchive.7z", pair, "--format", "7zip", "--no-recursion",
           "--options", "7zip:compression=zstd", program=LIBARCHIVE, codec_tool=P7ZIP,
           mtime=MTIME - 1234567, note="written by libarchive 3.8.11, solid")

    # Filters: once in front of Copy, so the packed stream is the filtered data,
    # and once in front of LZMA over two files, the second at an odd offset.
    def changed(name, plain):
        data = (HERE / name).read_bytes()
        info = read_archive(data)[1]
        assert data[32:32 + info["packs"][0]] != plain, name + ": the filter changes nothing"

    filters = [("BCJ", "x86"), ("PPC", "ppc"), ("IA64", "ia64"), ("ARM", "arm"), ("ARMT", "armt"),
               ("SPARC", "sparc"), ("ARM64", "arm64"), ("RISCV", "riscv")]
    for name, cpu in filters:
        plain = code(cpu, 1599)
        m.tool("filter-%s-copy.7z" % name.lower(), {"code.bin": plain}, "-m0=" + name, "-m1=Copy")
        changed("filter-%s-copy.7z" % name.lower(), plain)
        solid = code(cpu, 5000)
        m.tool("filter-%s-lzma.7z" % name.lower(), {"a.bin": solid[:1003], "b.bin": solid[1003:]},
               "-m0=" + name, "-m1=LZMA:d=64k", note="solid, second file at an odd offset")
    for distance in (1, 2, 3, 4, 7, 16, 255, 256):
        plain = table(1500, distance if distance < 200 else 128)
        m.tool("filter-delta%d-copy.7z" % distance, {"table.bin": plain},
               "-m0=Delta:%d" % distance, "-m1=Copy")
        changed("filter-delta%d-copy.7z" % distance, plain)
    m.tool("filter-delta4-lzma2.7z", {"table.bin": table(6001, 4)}, "-m0=Delta:4", "-m1=LZMA2:d=64k")
    for name in ("Swap2", "Swap4"):
        for size in (800, 803):
            plain = table(size, 4)
            m.tool("filter-%s-%d-copy.7z" % (name.lower(), size), {"table.bin": plain},
                   "-m0=" + name, "-m1=Copy")
            changed("filter-%s-%d-copy.7z" % (name.lower(), size), plain)
        m.tool("filter-%s-lzma.7z" % name.lower(), {"table.bin": table(3001, 4)}, "-m0=" + name,
               "-m1=LZMA:d=64k")
    binds = ["-mb0:1", "-mb0s1:2", "-mb0s2:3"]
    m.tool("filter-bcj2-copy.7z", {"code.bin": x86}, "-m0=BCJ2", "-m1=Copy", "-m2=Copy",
           "-m3=Copy", *binds, note="four stored streams")
    m.tool("filter-bcj2-lzma.7z", {"a.bin": x86[:1003], "b.bin": x86[1003:]}, "-m0=BCJ2",
           "-m1=LZMA:d=64k", "-m2=LZMA:d=64k:lc=0:lp=2", "-m3=LZMA:d=64k:lc=0:lp=2", *binds)
    m.tool("filter-bcj2-default.7z", {"code.bin": code("x86", 9000)}, "-m0=BCJ2", "-m1=LZMA2:d=64k",
           note="7-Zip adds the methods of the other streams")
    m.tool("filter-bcj2-mixed.7z", {"code.bin": x86, "prose.txt": prose}, "-m0=BCJ2",
           "-m1=PPMd:o=4:mem=64k", "-m2=Deflate", "-m3=BZip2", *binds)
    m.tool("filter-bcj2-no-branches.7z", {"prose.txt": prose}, "-m0=BCJ2", "-m1=LZMA:d=64k",
           "-m2=LZMA:d=64k", "-m3=LZMA:d=64k", *binds, note="call and jump streams empty")

    # Chains.
    m.tool("chain-swap4-ppmd.7z", {"table.bin": table(2002, 4)}, "-m0=Swap4", "-m1=PPMd:o=4:mem=64k")
    m.tool("chain-bcj-delta-lzma2.7z", {"code.bin": x86}, "-m0=BCJ", "-m1=Delta:3",
           "-m2=LZMA2:d=64k")
    m.tool("chain-arm64-delta4-bzip2.7z", {"code.bin": code("arm64", 3000)}, "-m0=ARM64",
           "-m1=Delta:4", "-m2=BZip2")
    m.tool("chain-packers.7z", pair, "-m0=PPMd:o=3:mem=64k", "-m1=LZMA:d=64k", "-m2=Deflate",
           "-m3=Copy", note="packers after one another")
    m.tool("chain-seven.7z", {"table.bin": table(3003, 4)}, "-m0=Delta:4", "-m1=Swap2", "-m2=Delta:1",
           "-m3=PPC", "-m4=Swap4", "-m5=LZMA:d=64k", "-m6=BZip2")
    m.tool("chain-bcj2-delta-lzma.7z", {"code.bin": x86}, "-m0=BCJ2", "-m1=Delta:2",
           "-m2=LZMA:d=64k", "-m3=LZMA:d=64k", "-m4=LZMA:d=64k", "-mb0:1", "-mb1:2", "-mb0s1:3",
           "-mb0s2:4", note="a chain behind the main stream of BCJ2")

    # Blocks and folders.
    several = {"%c%d.%s" % (97 + i, i, ("txt", "bin")[i % 2]): text(300 + 90 * i, "s%d" % i)
               for i in range(9)}
    m.tool("solid-on.7z", several, "-m0=LZMA:d=64k", "-ms=on")
    m.tool("solid-off.7z", several, "-m0=LZMA:d=64k", "-ms=off")
    m.tool("solid-4-files.7z", several, "-m0=LZMA:d=64k", "-ms=4f")
    m.tool("solid-1k.7z", several, "-m0=LZMA:d=64k", "-ms=1k")
    m.tool("solid-by-extension.7z", several, "-m0=LZMA:d=64k", "-ms=e")
    m.tool("folders-methods.7z", {"1.txt": prose, "2.txt": text(500, "2"), "3.txt": text(501, "3"),
                                  "4.txt": text(502, "4"), "5.bin": x86, "6": None},
           note="six blocks, each with its own method", steps=[
               ("a", ["-m0=PPMd:o=6:mem=1m"], ["1.txt"]), ("a", ["-m0=Copy"], ["2.txt"]),
               ("a", ["-m0=Deflate"], ["3.txt"]), ("a", ["-m0=BZip2"], ["4.txt"]),
               ("a", ["-m0=BCJ2", "-m1=LZMA:d=64k"], ["5.bin", "6"])])

    # Headers and structure.
    mixed = {"docs": None, "docs/readme.txt": text(600, "readme"), "docs/empty.txt": b"",
             "docs/deep/er/leaf.txt": b"leaf\n", "docs/deep": None, "docs/deep/er": None,
             "void": None, "zero.bin": b"", "tool.sh": b"#!/bin/sh\nexit 0\n"}
    m.tool("header-plain.7z", mixed, "-mhc=off", "-m0=LZMA:d=64k", modes={"tool.sh": 0o755})
    m.tool("header-packed.7z", mixed, "-mhc=on", "-m0=LZMA:d=64k", modes={"tool.sh": 0o755})
    many = {"list/item-%03d.txt" % i: b"%d\n" % i for i in range(120)}
    m.tool("header-packed-120-files.7z", dict(many, **{"list": None}), "-m0=LZMA2:d=64k")
    m.tool("no-directory-entries.7z", {"a/b/c.txt": b"c\n", "a/d.txt": b"d\n"}, "-m0=Copy",
           "-mhc=off", order=["a/b/c.txt", "a/d.txt"])
    run(SEVEN, "a", m.work / "none.7z", "no-such-file", cwd=m.tree({}), ok=(1,))
    m.add("empty-start-header-only.7z", (m.work / "none.7z").read_bytes(), [],
          "32 bytes, no header")
    (m.work / "none.7z").unlink()
    m.add("empty-header-without-files.7z", wrap(b"", b"\x01\x00"), [], "header with nothing in it")
    m.tool("only-empty-files.7z", {"a.txt": b"", "b.txt": b"", "dir": None, "dir/c.txt": b""},
           note="no streams at all")
    m.tool("only-directories.7z", {"a": None, "a/b": None, "c": None})

    # Anti items: compare base.7z with a changed tree and write the difference.
    m.tree({"gone.txt": b"gone\n", "gone": None, "gone/x.txt": b"x\n", "same.txt": b"same\n",
            "zero.txt": b""})
    root, base = m.work / "tree", m.work / "base.7z"
    run(SEVEN, "a", base, ".", cwd=root)
    m.tree({"same.txt": b"same\n", "new.txt": b"new\n"})
    diff = m.work / "diff.7z"
    diff.unlink(missing_ok=True)
    run(SEVEN, "u", "-mmt=1", "-mhc=off", base, "-u-", "-up0q3r2x2y2z0w2!" + str(diff), ".", cwd=root)
    contents = {"new.txt": b"new\n"}
    items = [i._replace(data=contents.get(i.path, b"")) for i, _, _ in read_archive(diff.read_bytes())[0]]
    assert sum(i.kind.startswith("anti") for i in items) == 4, items
    m.add("anti-items.7z", diff.read_bytes(), items, "difference between two trees")
    base.unlink()

    # Times and attributes.
    m.tool("times-all.7z", {"a.txt": b"a\n", "d": None}, "-mtc=on", "-mta=on", "-mhc=off",
           note="modification, creation and access time")
    m.tool("times-none.7z", {"a.txt": b"a\n", "d": None}, "-mtm=off", "-mhc=off")
    m.tool("attributes-none.7z", {"a.txt": b"a\n", "d": None}, "-mtr=off", "-mhc=off")
    hour = 36 * 10**9
    odd = [0, 1, EPOCH - 1, EPOCH, EPOCH + 2**31 * 10**7 - 10**7, EPOCH + 2**31 * 10**7,
           EPOCH + 2**32 * 10**7 + 5, 159992928000000000 + hour, 2650467743999999999, 2**63 - 1,
           2**63, 2**64 - 1, None]
    odd = [Item("time-%02d.txt" % i, "file", b"%d\n" % i, t, None, None, 0x20)
           for i, t in enumerate(odd)]
    m.add("times-odd.7z", build([copy(*[i.data for i in odd])], odd), odd,
          "from FILETIME 0 to the largest value, one missing")
    part = [Item("%d.txt" % i, "file", b"%d\n" % i, MTIME + i if i % 2 else None,
                 MTIME + 10**7 if i > 7 else None, MTIME + 2 * 10**7 if i == 0 else None,
                 0x20 if i % 3 else None) for i in range(10)]
    m.add("times-and-attributes-partial.7z", build([copy(*[i.data for i in part])], part), part,
          "bit vectors of defined values, over one byte long")
    windows = [Item("a%03x.txt" % a, "file", b"%x\n" % a, MTIME, None, None, a)
               for a in (0, 1, 2, 4, 0x20, 0x27, 0x80, 0x100, 0x820, 0x2020)]
    windows += [Item("dir", "dir", b"", MTIME, None, None, 0x10),
                Item("hidden", "dir", b"", MTIME, None, None, 0x16)]
    m.add("attributes-windows.7z", build([copy(*[i.data for i in windows if i.data])], windows),
          windows, "read-only, hidden, system, archive, normal, temporary, compressed, not indexed")
    m.tool("attributes-unix.7z", {"m%04o" % mode: b"%o\n" % mode for mode in
                                  (0o400, 0o600, 0o644, 0o755, 0o777, 0o4755, 0o2755, 0o1644)},
           "-mhc=off", "-m0=Copy", modes={"m%04o" % mode: mode for mode in
                                          (0o400, 0o600, 0o644, 0o755, 0o777, 0o4755, 0o2755, 0o1644)})
    m.tool("symlinks.7z", {"file.txt": b"target\n", "dir": None, "link": Link("file.txt"),
                           "dirlink": Link("dir"), "dir/up": Link("../file.txt"),
                           "broken": Link("no/such/file"), "outside": Link("../../etc/hosts"),
                           "absolute": Link("/etc/hosts"), "ünï": Link("dir/ü")}, "-snl", "-mhc=off")

    # Names.
    names = ["Grüße.txt", "日本語.txt", "emoji 😀.txt", "e\u0301-decomposed.txt", "é-composed.txt",
             "עברית.txt", " leading.txt", "trailing ", "dot.", "semi;colon.txt", "a" * 200 + ".txt"]
    named = [Item(p, "file", b"%d\n" % i, MTIME, attr=0x20) for i, p in enumerate(names)]
    deep = "/".join("level%02d" % i for i in range(60)) + "/leaf.txt"
    named += [Item(deep, "file", b"deep\n", MTIME, attr=0x20),
              Item("x" * 3000, "file", b"long\n", MTIME, attr=0x20)]
    m.add("names-unicode-and-long.7z", build([squeeze(*[i.data for i in named])], named, encode=1),
          named, "")
    hostile = ["../up.txt", "a/../../up2.txt", "/absolute.txt", "//server/share/x", "C:/drive.txt",
               "C:\\windows\\back.txt", "..\\back-up.txt", "back\\slash.txt", "./dot.txt", "a/./b.txt",
               "a//double.txt", "slash-end/", "", ".", "..", "/", "CON", "nul.txt", "file:stream",
               "new\nline.txt", "tab\there.txt", "bell\x07.txt", "escape\x1b[31m.txt", "\ufeffbom.txt",
               "rtl\u202egnp.txt", "lone\ud800surrogate.txt", "\udc00", "wild*?.txt", "~/home.txt"]
    bad = [Item(p, "file", b"%d\n" % i, MTIME, attr=0x20) for i, p in enumerate(hostile)]
    m.add("names-hostile.7z", build([copy(*[i.data for i in bad])], bad), bad, "")
    twice = [Item("same.txt", "file", b"first\n", MTIME, attr=0x20),
             Item("same.txt", "file", b"second\n", MTIME, attr=0x20),
             Item("SAME.TXT", "file", b"upper case\n", MTIME, attr=0x20),
             Item("both", "file", b"a file\n", MTIME, attr=0x20),
             Item("both", "dir", b"", MTIME, attr=0x10),
             Item("both/inside.txt", "file", b"inside\n", MTIME, attr=0x20),
             Item("dir", "dir", b"", MTIME, attr=0x10), Item("dir", "dir", b"", MTIME, attr=0x10),
             Item("dir/", "dir", b"", MTIME, attr=0x10)]
    m.add("names-duplicate.7z", build([copy(*[i.data for i in twice if i.data])], twice), twice,
          "the same path twice, a file and a directory of one name")

    # Layouts that the format allows and that 7-Zip reads, but does not write now.
    a, b, c = text(400, "a"), text(500, "b"), text(300, "c")
    abc = [Item("a.txt", "file", a, MTIME, attr=0x20), Item("b.txt", "file", b, MTIME, attr=0x20),
           Item("c.txt", "file", c, MTIME, attr=0x20)]
    bare = [i._replace(attr=None) for i in abc]

    def layout(name, data, items, note):
        m.add("layout-%s.7z" % name, data, items, note)
    layout("version-0.2", build([squeeze(a, b, c)], bare, minor=2), bare,
           "archive version 0.2, no attributes")
    layout("version-0.3-stored-header", build([squeeze(a, b, c)], abc, minor=3, encode=1,
                                              squeezed=False), abc, "encoded header stored with Copy")
    layout("gaps", build([squeeze(a, b), copy(c)], abc, gap=b"gap before the streams",
                         before_header=b"gap before the header"), abc, "pack position not 0")
    layout("wide-numbers", build([squeeze(a, b), copy(c)], abc, n=wide), abc,
           "every number takes 9 bytes")
    layout("pack-crcs", build([squeeze(a, b), copy(c)], abc, pack_crcs=True), abc,
           "CRCs of the packed streams")
    layout("folder-crcs", build([squeeze(a, crcs="whole"), copy(b, crcs="whole"),
                                 copy(c)], abc), abc, "CRCs with the folders, one with the files")
    layout("folder-crc-of-solid", build([squeeze(a, b, c, crcs="whole")], abc), abc,
           "only a CRC over the whole solid block")
    layout("no-crcs", build([squeeze(a, b), copy(c, crcs="none")], abc), abc, "last file has no CRC")
    layout("dummy-and-unknown", build([copy(a, b, c)], abc, props=b"\x02\x40\x03abc\x00",
                                      extra=b"\x19\x05\0\0\0\0\0\x30\x02xy", start_pos=[7, 8, 9]),
           abc, "archive properties, padding, an unknown property and start positions")
    layout("empty-folder", build([squeeze(a, b), one(Coder(COPY), b"unused", []), copy(c)],
                                 abc), abc, "a folder that holds no file")
    zero = [abc[0], Item("zero.txt", "file", b"", MTIME, attr=0x20), abc[1]]
    header = files_info([i._replace(data=i.data or b"?") for i in zero])
    body = copy(a, b"", b)
    layout("zero-size-stream", wrap(body.streams[0], b"\x01\x04" + streams_info([body]) + header + b"\0"),
           zero, "an empty file as a stream of 0 bytes, not as an empty item")
    chain = Folder([Coder(b"\x03", b"\x01"), Coder(LZMA, LZMA_PROPS)], [(0, 1)], [1],
                   [pack_lzma(delta(a + b))], [900, 900], [a, b])
    layout("chain-reader-order", build([chain], abc[:2]), abc[:2],
           "Delta is the first coder, LZMA the last")
    chain = Folder([Coder(LZMA, LZMA_PROPS), Coder(b"\x03", b"\x01")], [(1, 0)], [0],
                   [pack_lzma(delta(a + b))], [900, 900], [a, b])
    layout("chain-packer-first", build([chain], abc[:2]), abc[:2],
           "LZMA is the first coder, Delta the last")
    # A start offset of 4096: what 7-Zip makes of the data behind 4096 other bytes.
    for name, codec, cpu in (("ARM64", b"\x0a", "arm64"), ("RISCV", b"\x0b", "riscv")):
        plain = code(cpu, 1599)
        m.tree({"x": bytes(4096) + plain})
        run(SEVEN, "a", m.work / "pc.7z", "x", "-m0=" + name, "-m1=Copy", cwd=m.work / "tree")
        packed = (m.work / "pc.7z").read_bytes()[32 + 4096:][:len(plain)]
        (m.work / "pc.7z").unlink()
        item = [Item("code.bin", "file", plain, MTIME, attr=0x20)]
        folder = one(Coder(codec, struct.pack("<I", 4096)), packed, [plain])
        m.add("filter-%s-offset.7z" % name.lower(), build([folder], item), item,
              "start offset 4096 in the properties")
    huge = one(Coder(LZMA, struct.pack("<BI", 93, 1 << 30)), pack_lzma(a), [a])
    layout("dictionary-1g", build([huge], abc[:1]), abc[:1], "1 GiB dictionary for 400 bytes")
    ppmd = read_archive((HERE / "method-ppmd-o6.7z").read_bytes())
    stream = (HERE / "method-ppmd-o6.7z").read_bytes()[32:][:ppmd[1]["packs"][0]]
    roomy = one(Coder(b"\3\4\1", struct.pack("<BI", 6, 1 << 30)), stream, [x86, prose])
    pairs = [Item("code.bin", "file", x86, MTIME, attr=0x20),
             Item("prose.txt", "file", prose, MTIME, attr=0x20)]
    layout("ppmd-memory-1g", build([roomy], pairs), pairs, "1 GiB of PPMd memory for 6 kB")
    many = [Item("%d.txt" % i, "file", text(30 + i, "m%d" % i), MTIME, attr=0x20) for i in range(40)]
    layout("40-folders", build([(squeeze, copy, deflate, bzip)[i % 4](item.data)
                                for i, item in enumerate(many)], many, encode=1), many,
           "LZMA, Copy, Deflate and BZip2 in turn")

    # Encryption.
    secret = {"secret.txt": text(700, "secret"), "code.bin": code("x86", 900), "zero.txt": b"",
              "dir": None}
    pw = "-p" + PASSWORD
    m.tool("encrypted-lzma2.7z", secret, pw, "-m0=LZMA2:d=64k", password=PASSWORD,
           note="names readable")
    m.tool("encrypted-copy.7z", secret, pw, "-m0=Copy", password=PASSWORD)
    m.tool("encrypted-bcj2.7z", secret, pw, "-m0=BCJ2", "-m1=LZMA:d=64k", password=PASSWORD)
    m.tool("encrypted-headers.7z", secret, pw, "-mhe=on", "-m0=LZMA2:d=64k", password=PASSWORD,
           listed=False, note="nothing can be listed without the password")
    m.tool("encrypted-unicode-password.7z", {"secret.txt": b"secret\n"}, "-ppässwörd €😀",
           "-m0=Copy", password="pässwörd €😀")
    m.tool("encrypted-some.7z", {"open.txt": b"open\n", "secret.txt": b"secret\n"},
           password=PASSWORD, note="open.txt is not encrypted", steps=[
               ("a", ["-m0=Copy"], ["open.txt"]), ("a", ["-m0=Copy", pw], ["secret.txt"])])

    # Volumes, self-extractors, other surroundings.
    m.tool("split.7z", {"noise.bin": noise(2000), "prose.txt": prose}, "-v1500b", "-m0=LZMA:d=64k",
           volumes=True, note="volumes of 1500 bytes")
    m.tool("split-tiny.7z", {"a.txt": b"tiny volumes\n"}, "-v20b", "-m0=Copy", "-mhc=off",
           volumes=True, note="volumes of 20 bytes, the signature header spans two")
    inner = build([squeeze(a, b), copy(c)], abc, encode=1)
    m.add("sfx-pe.exe", pe_stub() + inner, abc, "after a PE stub of 1024 bytes")
    config = "\ufeff;!@Install@!UTF-8!\r\nTitle=\"Synthetic\"\r\nRunProgram=\"none.exe\"\r\n;!@InstallEnd@!"
    m.add("sfx-pe-config.exe", pe_stub() + config.encode() + inner, abc,
          "configuration text between stub and archive")
    decoy = pe_stub(SIGNATURE + b"\0\x04 not an archive")
    m.add("sfx-pe-decoy.exe", decoy + inner, abc, "the 7z signature also occurs inside the stub")
    m.add("sfx-shell.run", b"#!/bin/sh\necho synthetic; exit 0\n" + inner, abc, "after a shell script")
    m.add("junk-after.7z", inner + b"\0" * 100 + noise(300, "junk"), abc, "400 bytes after the archive")
    tar = io.BytesIO()
    with tarfile.open(fileobj=tar, mode="w", format=tarfile.USTAR_FORMAT) as out:
        info = tarfile.TarInfo("in-tar.txt")
        info.size, info.mtime = 7, 1233633906
        out.addfile(info, io.BytesIO(b"in tar\n"))
    m.tool("nested.7z", {"inner.7z": inner, "outer.txt": b"outer\n", "sub": None,
                         "sub/inner.tar": tar.getvalue()}, "-m0=LZMA2:d=64k",
           note="inner.7z holds the files of junk-after.7z")

    # Damage.
    def broken(name, data, items, note):
        m.add("damaged-%s.7z" % name, data, items, note)

    def nothing(name, data, note):
        broken(name, data, [Item("-", "unreadable", b"", state="damaged")], note)
    states = [abc[0], abc[1]._replace(state="damaged"), abc[2]]
    stored = bytearray(build([copy(a, b, c)], abc))
    stored[32 + 450] ^= 1
    broken("one-file-of-solid", bytes(stored), states, "one bit flipped in b.txt, stored")
    good = build([squeeze(a, b, c)], abc)
    wrong = good.replace(struct.pack("<I", crc32(b)), struct.pack("<I", crc32(b) ^ 1), 1)
    head = struct.unpack("<QQ", wrong[12:28])
    broken("wrong-crc", wrap(wrong[32:32 + head[0]], wrong[32 + head[0]:]), states,
           "LZMA data intact, the CRC of b.txt is wrong")
    flipped = bytearray(good)
    flipped[32 + len(pack_lzma(a + b + c)) * 2 // 3] ^= 0x10
    broken("lzma-stream", bytes(flipped), [abc[0]] + [i._replace(state="damaged") for i in abc[1:]],
           "one bit flipped after two thirds of a solid LZMA block")
    cut = one(Coder(LZMA, LZMA_PROPS), pack_lzma(a + b)[:200], [a, b])
    broken("short-stream", build([cut, copy(c)], abc), [i._replace(state="damaged") for i in abc[:2]]
           + [abc[2]], "the first packed stream is cut, the next block is intact")
    nothing("truncated", good[:-60], "the end of the header is missing")
    nothing("truncated-data", good[:300], "the header is missing")
    nothing("header-crc", wrap(good[32:32 + head[0]], good[32 + head[0]:], header_crc=0x12345678),
            "wrong CRC of the header")
    nothing("start-header-crc", good[:8] + b"\0\0\0\1" + good[12:], "wrong CRC of the start header")
    nothing("header-offset", wrap(good[32:], b"", offset=2**62, size=100), "header far past the end")
    nothing("major-version", SIGNATURE + b"\x01" + good[7:], "archive version 1.4")
    broken("start-header-zero", SIGNATURE + b"\0\x04" + bytes(24) + good[32:], abc,
           "start header never written; 7-Zip finds the header at the end")
    body = good[32:32 + head[0]]
    nothing("file-count", wrap(body, b"\x01\x05" + num(2**60) + b"\0\0"), "2^60 files claimed")
    loop = Folder([Coder(COPY), Coder(COPY), Coder(COPY)], [(0, 1), (1, 0)], [2], [a], [400] * 3, [a])
    broken("coder-loop", build([loop], abc[:1]), [abc[0]._replace(state="damaged")],
           "two coders bound to each other")
    unknown = one(Coder(b"\x7f\x01\x02"), a, [a])
    broken("unknown-method", build([unknown, copy(b)], abc[:2]),
           [abc[0]._replace(state="unsupported"), abc[1]], "method 7F0102, the next block is stored")


def delta(data):
    return bytes((x - y) & 255 for x, y in zip(data, b"\0\0" + data))


def deflate(*contents):
    packer = zlib.compressobj(9, zlib.DEFLATED, -15)
    data = b"".join(contents)
    return one(Coder(b"\x04\x01\x08"), packer.compress(data) + packer.flush(), list(contents))


def bzip(*contents):
    return one(Coder(b"\x04\x02\x02"), bz2.compress(b"".join(contents)), list(contents))


def pe_stub(payload=b""):
    """A PE file of 1024 bytes whose whole program is `xor eax, eax; ret`."""
    dos = b"MZ".ljust(60, b"\0") + struct.pack("<I", 64)
    coff = struct.pack("<4sHHIIIHH", b"PE\0\0", 0x14C, 1, 0, 0, 0, 224, 0x102)
    head = struct.pack("<HBBIIIIIIIIIHHHHHHIIIIHHIIIIII", 0x10B, 1, 0, 512, 0, 0, 4096, 4096, 8192,
                       0x400000, 4096, 512, 4, 0, 0, 0, 4, 0, 0, 8192, 512, 0, 3, 0, 1 << 20, 4096,
                       1 << 20, 4096, 0, 16).ljust(224, b"\0")
    section = struct.pack("<8sIIIIIIHHI", b".text", 512, 4096, 512, 512, 0, 0, 0, 0, 0x60000020)
    return (dos + coff + head + section).ljust(512, b"\0") + (b"\x31\xc0\xc3\xcc" + payload).ljust(512, b"\xcc")


# --- the tables ---------------------------------------------------------------------

FIELDS = "archive kind path size fnv64 mtime ctime atime attributes state".split()


def escape(path):
    return json.dumps(path)[1:-1].replace('\\"', '"') if any(
        ord(c) < 32 or c == "\\" or 0xD800 <= ord(c) < 0xE000 for c in path) else path


def row(archive, item):
    if item is None:
        return dict(zip(FIELDS, [archive, "empty"] + ["-"] * 7 + ["ok"]))
    show = ["-" if v is None else str(v) for v in (item.mtime, item.ctime, item.atime)]
    attr = "-" if item.attr is None else "%08x" % item.attr
    size, hash_ = str(len(item.data)), fnv64(item.data)
    if item.kind == "unreadable":
        size = hash_ = "-"
    return dict(zip(FIELDS, [archive, item.kind, escape(item.path), size, hash_, *show, attr,
                             item.state]))


def table_text(fields, rows):
    return "".join("\t".join(str(r[f]) for f in fields) + "\n" for r in
                   [dict(zip(fields, fields))] + rows)


def load(name):
    lines = (HERE / name).read_text().splitlines()
    fields = lines[0].split("\t")
    return [dict(zip(fields, line.split("\t"))) for line in lines[1:]]


def main():
    work = Path(sys.argv[1]).resolve()
    m = Maker(work)
    if "--check" not in sys.argv:
        for old in list(HERE.glob("*.7z*")) + list(HERE.glob("sfx-*")):
            old.unlink()
        make(m)
        rows = [row(name, item) for name, item in m.rows]
        (HERE / "manifest.tsv").write_text(table_text(FIELDS, rows))
    else:
        rows, m.archives = load("manifest.tsv"), load("archives.tsv")
    failures = 0
    for archive in m.archives:
        before = dict(archive)
        archive.setdefault("method", "-")
        problems = m.verify(archive, [r for r in rows if r["archive"] == archive["archive"]])
        if "--check" in sys.argv and archive != before:
            problems.append("archives.tsv differs: %r" % archive)
        for problem in problems:
            failures += 1
            print("%s: %s" % (archive["archive"], problem))
    if "--check" not in sys.argv:
        fields = "archive size tool bsdtar password method note".split()
        for archive in m.archives:
            archive["note"] = archive["note"] or "-"
        (HERE / "archives.tsv").write_text(table_text(fields, m.archives))
    print("%d archives, %d rows, %d problems, not read by bsdtar: %s" % (
        len(m.archives), len(rows), failures,
        " ".join(a["archive"] for a in m.archives if a["bsdtar"] != "ok")))


main()
