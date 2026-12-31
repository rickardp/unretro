#!/usr/bin/env python3
"""Builds the fixtures of this directory; see README.md.

usage: make_fixtures.py OUTDIR

rdbtool and xdftool (amitools 0.11.0) must be on PATH, or in the directory
named by AMITOOLS_BIN. They write every AmigaDOS volume. Partition tables that
no tool writes are assembled here from the field tables of docs/rdb/rdb.md.
linux-affs.hdf.gz needs a Linux virtual machine and is not rebuilt: its rows
are carried over from the manifest that is in OUTDIR.
"""

import datetime
import gzip
import os
import struct
import subprocess
import sys
import tempfile

NULL = 0xFFFFFFFF
SECTOR = 512
BASE = datetime.datetime(1992, 2, 28, 12, 0, 0)
TOOLS = os.environ.get("AMITOOLS_BIN", "")
rows = []


# --- helpers -----------------------------------------------------------------


def fnv(data):
    value = 0xCBF29CE484222325
    for byte in data:
        value = ((value ^ byte) * 0x100000001B3) & 0xFFFFFFFFFFFFFFFF
    return "%016x" % value


def chunks(tag, size, step=512):
    """Numbered lines `step` bytes apart, padded with zeros: compresses well."""
    out = bytearray(size)
    for number, at in enumerate(range(0, size, step)):
        line = b"%s chunk %05d\n" % (tag.encode(), number)
        out[at : at + len(line)] = line[: max(0, size - at)]
    return bytes(out)


def text(tag, lines):
    return b"".join(b"%s, line %03d\n" % (tag.encode(), n) for n in range(lines))


def tool(name, image, *commands):
    """Runs one tool with several commands, given as tuples."""
    args = [os.path.join(TOOLS, name), image]
    for i, command in enumerate(commands):
        args += (["+"] if i else []) + [str(word) for word in command]
    done = subprocess.run(args, capture_output=True, text=True)
    if done.returncode:
        sys.exit(f"{' '.join(args)}\n{done.stdout}{done.stderr}")
    return done.stdout


def long_at(data, at, value=None):
    if value is not None:
        struct.pack_into(">I", data, at, value & NULL)
    return struct.unpack_from(">I", data, at)[0]


def fix(data, at, size=SECTOR, field=20, count=None):
    """Sets the checksum of one block so that its longs add up to zero."""
    longs = count or size // 4
    long_at(data, at + field, 0)
    long_at(data, at + field, -sum(struct.unpack_from(f">{longs}I", data, at)))


def row(image, kind, path, data=None, mtime="", detail=""):
    size = "" if data is None else len(data)
    digest = "" if data is None else fnv(data)
    rows.append((image, kind, path, str(size), digest, mtime, detail))


def save(outdir, image, data):
    with open(os.path.join(outdir, image + ".gz"), "wb") as raw:
        with gzip.GzipFile("", "wb", 9, raw, mtime=0) as packed:
            packed.write(bytes(data))


# --- partition tables, from docs/rdb/rdb.md ----------------------------------


class Part:
    def __init__(self, name, low, high, dos=b"DOS\x01", heads=1, sectors=16, **more):
        self.name = name if isinstance(name, bytes) else name.encode("latin-1")
        self.low, self.high, self.dos = low, high, dos
        self.heads, self.sectors = heads, sectors
        self.flags = more.get("flags", 0)
        self.priority = more.get("priority", 0)
        self.per_block = more.get("per_block", 1)
        self.reserved = more.get("reserved", 2)
        self.size_block = more.get("size_block", 128)
        self.table_size = more.get("table_size", 16)
        self.name_length = more.get("name_length", min(len(self.name), 31))
        self.start = low * heads * sectors * self.size_block * 4
        self.size = (high - low + 1) * heads * sectors * self.size_block * 4

    def detail(self):
        dos = "".join(chr(c) if 33 <= c <= 126 else "\\%d" % c for c in self.dos)
        return (
            f"dostype={dos if self.table_size >= 16 else 'none'} start={self.start}"
            f" flags={self.flags} priority={self.priority}"
            f" block={self.size_block * 4 * self.per_block} reserved={self.reserved}"
        )


def part_block(part, following):
    block = bytearray(SECTOR)
    block[:4] = b"PART"
    for index, value in ((1, 64), (3, 7), (4, following), (5, part.flags)):
        long_at(block, 4 * index, value)
    block[36] = part.name_length
    block[37 : 37 + min(len(part.name), 31)] = part.name[:31]
    environment = [
        part.table_size, part.size_block, 0, part.heads, part.per_block,
        part.sectors, part.reserved, 0, 0, part.low, part.high, 30, 0,
        0x7FFFFFFF, 0xFFFFFFFE, part.priority,
        struct.unpack(">I", part.dos)[0],
    ]
    for index, value in enumerate(environment):
        long_at(block, 128 + 4 * index, value)
    fix(block, 0, field=8, count=64)
    return block


def rdsk_block(cylinders, heads, sectors, partitions=NULL, handlers=NULL, ident=b"RDSK", unit=SECTOR):
    block = bytearray(SECTOR)
    block[:4] = ident
    values = {
        1: 64, 3: 7, 4: unit, 5: 0x17, 6: NULL, 7: partitions, 8: handlers,
        9: NULL, 16: cylinders, 17: sectors, 18: heads, 19: 1, 20: cylinders,
        24: cylinders, 25: cylinders, 26: 3, 32: 0, 33: 2 * heads * sectors - 1,
        34: 2, 35: cylinders - 1, 36: heads * sectors, 38: 15,
    }
    for index in range(10, 16):
        values[index] = NULL
    for index, value in values.items():
        long_at(block, 4 * index, value)
    block[160:192] = b"UNRETRO FIXTURE         1.0 "[:28].ljust(32, b"\0")
    fix(block, 0, field=8, count=64)
    return block


def disk(parts, cylinders, heads=1, sectors=16, at=0, ident=b"RDSK", fill=True):
    """A disk with `parts` listed in order in the blocks after `at`."""
    image = bytearray(cylinders * heads * sectors * SECTOR)
    first = at + 1
    image[at * SECTOR : (at + 1) * SECTOR] = rdsk_block(
        cylinders, heads, sectors, first if parts else NULL, ident=ident
    )
    for i, part in enumerate(parts):
        following = first + i + 1 if i + 1 < len(parts) else NULL
        where = (first + i) * SECTOR
        image[where : where + SECTOR] = part_block(part, following)
        if fill and 16 * SECTOR <= part.start < len(image) - 64:
            label = b"plain contents of partition %d\n" % i
            image[part.start : part.start + len(label)] = label
    return image


def list_parts(image, data, parts, names=None):
    for i, part in enumerate(parts):
        name = names[i] if names else part.name.decode("latin-1")
        row(image, "partition", name, data[part.start : part.start + part.size], detail=part.detail())


# --- AmigaDOS volumes, written by xdftool ------------------------------------


class Tree:
    """Files, directories and links in the order in which they are written."""

    def __init__(self, tag):
        self.tag, self.items = tag, []

    def file(self, path, data, comment="", protect=0):
        self.items.append(["file", path, data, comment, protect])
        return self

    def folder(self, path):
        self.items.append(["dir", path, None, "", 0])
        return self

    def hard(self, path, target):
        self.items.append(["hard", path, target, "", 0])
        return self

    def soft(self, path, target):
        self.items.append(["soft", path, target, "", 0])
        return self


def stamp(index):
    return BASE + datetime.timedelta(minutes=17 * index, seconds=index)


def write_volume(image, index, part, volume, tree):
    """Formats a volume and fills it; every date is fixed at the end."""
    open_with = ("open", f"part={index}")
    kind_of_volume = part.dos[3]
    with tempfile.TemporaryDirectory() as folder:
        steps = [open_with, ("format", volume, f"DOS{kind_of_volume}")]
        for i, (kind, path, value, comment, protect) in enumerate(tree.items):
            if kind == "file":
                source = os.path.join(folder, str(i))
                with open(source, "wb") as out:
                    out.write(value)
                steps.append(("write", source, path))
            elif kind == "dir":
                steps.append(("makedir", path))
            else:
                steps.append(("makelink", path, value) + (("hard",) if kind == "hard" else ()))
            if comment:
                steps.append(("comment", path, comment))
            if protect:
                steps.append(("protect", path, hex(protect)))
        # `root` does not work in the run that formats.
        for i, item in enumerate(tree.items):
            if item[0] in ("file", "dir"):
                steps.append(("time", item[1], stamp(i).strftime("%d.%m.%Y %H:%M:%S")))
        tool("xdftool", image, *steps)
        steps = [open_with]
        for what in "create_time", "disk_time", "time":
            steps.append(("root", what, BASE.strftime("%d.%m.%Y %H:%M:%S")))
        tool("xdftool", image, *steps)
    date_links(image, part.start, tree, part.size_block * 4 * part.per_block, kind_of_volume > 5)


def header(data, start, name, block=SECTOR, kind=None, long_names=False, end=None):
    """Byte position of the header with this name in the volume at `start`."""
    wanted = bytes([len(name)]) + name.encode("latin-1")
    field = 184 if long_names else 80
    for at in range(start, end or len(data) - block + 1, block):
        if long_at(data, at) == 2 and long_at(data, at + 4) == (at - start) // block:
            if data[at + block - field :][: len(wanted)] == wanted:
                if kind is None or long_at(data, at + block - 4) == kind & NULL:
                    return at
    sys.exit(f"no header {name}")


def date_links(image, start, tree, block=SECTOR, long_names=False):
    """Dates the links: the tool sets the date of what they lead to."""
    with open(image, "rb") as raw:
        data = bytearray(raw.read())
    for i, (kind, path, _, _, _) in enumerate(tree.items):
        if kind not in ("soft", "hard"):
            continue
        name = path.split("/")[-1]
        at = header(data, start, name, block, 3 if kind == "soft" else -4, long_names)
        when = stamp(i) - datetime.datetime(1978, 1, 1)
        field = at + block - (60 if long_names else 92)
        old = struct.unpack_from(">3I", data, field)
        new = (when.days, when.seconds // 60, when.seconds % 60 * 50)
        struct.pack_into(">3I", data, field, *new)
        fix(data, at, block)
        # A directory cache repeats the date in 16-bit words before the type
        # byte and the name.
        record = struct.pack(">3H", *old)
        label = bytes([len(name)]) + name.encode("latin-1")
        for cache in range(start, len(data) - block + 1, block):
            if long_at(data, cache) != 33 or long_at(data, cache + 4) != (cache - start) // block:
                continue
            place = data.find(label, cache, cache + block)
            if place > 0 and data[place - 7 : place - 1] == record:
                struct.pack_into(">3H", data, place - 7, *new)
                fix(data, cache, block)
    with open(image, "wb") as raw:
        raw.write(data)


def list_volume(image, prefix, tree, damaged=()):
    contents = {item[1]: item[2] for item in tree.items if item[0] == "file"}
    for i, (kind, path, value, comment, protect) in enumerate(tree.items):
        when = stamp(i).strftime("%Y-%m-%d %H:%M:%S")
        detail = []
        if comment:
            detail.append(f"comment={comment}")
        if protect:
            detail.append(f"protect={protect:#x}")
        if path in damaged:
            row(image, "damaged", prefix + path, None, when, damaged[path])
        elif kind == "file":
            row(image, kind if value else "empty", prefix + path, value, when, " ".join(detail))
        elif kind == "hard" and value in contents:
            row(image, kind, prefix + path, contents[value], when, f"target={value}")
        elif kind == "dir":
            row(image, kind, prefix + path, None, when)
        else:
            row(image, "softlink" if kind == "soft" else "dirlink", prefix + path, None, when, f"target={value}")


def standard_tree(tag, big, name_limit=30):
    tree = Tree(tag)
    tree.file("Read Me.txt", text(tag, 40), comment="A comment, for people", protect=0x40)
    tree.file("empty", b"")
    tree.folder("Docs").folder("Docs/Notes").folder("Nothing")
    tree.file("Docs/Notes/deep.txt", text(tag + " deep", 3))
    tree.file("Docs/big.bin", chunks(tag + " big", big))
    tree.file("one", b"1", protect=0x2)
    tree.file("block.bin", chunks(tag + " block", 512))
    tree.file("block+1.bin", chunks(tag + " block", 513))
    tree.file("\u00c9t\u00e9 \u00e0 No\u00ebl.txt", text("latin-1", 2))
    tree.hard("Docs/hard.txt", "Read Me.txt")
    tree.hard("again.txt", "Read Me.txt")
    tree.soft("soft", "Docs/big.bin")
    tree.soft("Docs/up", "/one")
    if name_limit > 30:
        name = "A name of one hundred and seven characters, the most that the Amiga allows for a file in a long-name volume"
        assert len(name) == 107
        tree.file(name, text("long", 5), comment="Kept in a comment block of its own because the name leaves too little room")
        tree.file("Longer than the old limit of thirty.txt", text("medium", 4), comment="inline")
        tree.folder("A directory with a name that is also too long")
        tree.file("A directory with a name that is also too long/inside", b"inside\n")
    return tree


def small_tree(tag, many=0):
    tree = Tree(tag).file("hello.txt", text(tag, 4)).folder("Sub").file("Sub/data.bin", chunks(tag, 3000))
    for i in range(many):
        tree.file(f"n{i:03d}", b"%d\n" % i)
    return tree


# --- images written by the tools ---------------------------------------------


def dostypes(out, work):
    image = "dostypes.hdf"
    path = os.path.join(work, image)
    tool("rdbtool", path, ("create", "chs=98,2,16"), ("init", "rdb_cyls=2"))
    parts = []
    for kind in range(8):
        flags = {0: ("bootable", "pri=5"), 5: ("automount=false",)}.get(kind, ())
        tool("rdbtool", path, ("open",), ("add", "size=12", f"name=T{kind}", f"dostype=DOS{kind}", *flags))
        parts.append(
            Part(f"T{kind}", 2 + 12 * kind, 13 + 12 * kind, b"DOS" + bytes([kind]), 2, 16,
                 flags={0: 1, 5: 2}.get(kind, 0), priority=5 if kind == 0 else 0)
        )
    trees = [standard_tree(f"DOS{k}", 40000, 107 if k > 5 else 30) for k in range(8)]
    for kind, tree in enumerate(trees):
        write_volume(path, kind, parts[kind], f"Type {kind}", tree)
    data = bytearray(open(path, "rb").read())
    # amitools does not make hard links to directories: turn one file link of
    # T1 and T3 into a link to `Docs`, which contains it.
    for kind in 1, 3:
        part = parts[kind]
        link = header(data, part.start, "hard.txt")
        folder = header(data, part.start, "Docs")
        real = header(data, part.start, "Read Me.txt")
        other = header(data, part.start, "again.txt")
        long_at(data, link + 508, 4)
        long_at(data, link + 468, (folder - part.start) // SECTOR)
        long_at(data, link + 472, 0)
        long_at(data, folder + 472, (link - part.start) // SECTOR)
        long_at(data, real + 472, (other - part.start) // SECTOR)
        long_at(data, other + 472, 0)
        for at in link, folder, real, other:
            fix(data, at)
        for item in trees[kind].items:
            if item[1] == "Docs/hard.txt":
                item[2] = "Docs"
    save(out, image, data)
    list_parts(image, data, parts)
    for part, tree in zip(parts, trees):
        list_volume(image, part.name.decode() + "/", tree)


def blocksizes(out, work):
    image = "blocksizes.hdf"
    path = os.path.join(work, image)
    plan = [
        ("F1024", 1024, 3, 12), ("F2048", 2048, 1, 34), ("F4096", 4096, 3, 12), ("F8192", 8192, 5, 14),
        ("O1024", 1024, 0, 12), ("O8192", 8192, 2, 14), ("L2048", 2048, 7, 8), ("L8192", 8192, 6, 20),
    ]
    tool("rdbtool", path, ("create", f"chs={sum(p[3] for p in plan) + 1},1,64"), ("init", "rdb_cyls=1"))
    low, parts, trees = 1, [], []
    for name, size, kind, cylinders in plan:
        tool("rdbtool", path, ("open",), ("add", f"size={cylinders}", f"name={name}", f"dostype=DOS{kind}", f"bs={size}"))
        parts.append(Part(name, low, low + cylinders - 1, b"DOS" + bytes([kind]), 1, 64, per_block=size // 512))
        low += cylinders
        # More than one pointer table: extension blocks at 1024 and 2048.
        big = {"F1024": 210000, "O1024": 205000, "F2048": 940000}.get(name, 5 * size + 77)
        tree = Tree(name).file("hello.txt", text(name, 4)).file("empty", b"")
        tree.folder("Sub").file("Sub/big.bin", chunks(name, big, 2048))
        tree.file("Sub/exact.bin", chunks(name, size)).hard("Sub/link", "hello.txt")
        if kind > 5:
            tree.file("A name of more than thirty characters.txt", text(name, 2), comment="inline")
            tree.file("n" * 107, text(name, 3), comment="c" * 79)
        trees.append(tree)
    for index, (name, *_) in enumerate(plan):
        write_volume(path, index, parts[index], name, trees[index])
    data = open(path, "rb").read()
    save(out, image, data)
    list_parts(image, data, parts)
    for part, tree in zip(parts, trees):
        list_volume(image, part.name.decode() + "/", tree)
    # The volumes of blocks of 4096 and 2048 bytes alone, without a table.
    for bare, index, extra in ("bare-ffs4096.hdf", 2, 3 * SECTOR), ("bare-long2048.hdf", 6, 0):
        part = parts[index]
        volume = data[part.start : part.start + part.size] + b"\xa5" * extra
        save(out, bare, volume)
        list_volume(bare, "", trees[index])


def reserved(out, work):
    image = "reserved.hdf"
    parts, trees, low = [], [], 1
    for blocks, cylinders in (1, 11), (3, 12), (8, 11), (40, 12):
        parts.append(Part(f"R{blocks}", low, low + cylinders - 1, b"DOS\x01", 1, 17, reserved=blocks))
        trees.append(small_tree(f"R{blocks}"))
        low += cylinders
    path = os.path.join(work, image)
    with open(path, "wb") as raw:
        raw.write(disk(parts, low, 1, 17, fill=False))
    for index, tree in enumerate(trees):
        write_volume(path, index, parts[index], f"Res{index}", tree)
    data = open(path, "rb").read()
    save(out, image, data)
    list_parts(image, data, parts)
    for part, tree in zip(parts, trees):
        list_volume(image, part.name.decode() + "/", tree)


def handlers(out, work):
    image = "handlers.hdf"
    path = os.path.join(work, image)
    tool("rdbtool", path, ("create", "chs=12,2,16"), ("init", "rdb_cyls=2"))
    plan = [("PFS", "PFS3", b"PFS\x03"), ("SFS", "SFS0", b"SFS\0"), ("Work", "DOS3", b"DOS\x03"), ("root", "0x554e4901", b"UNI\x01")]
    parts = []
    for i, (name, kind, dos) in enumerate(plan):
        size = 6 if name == "Work" else 1
        low = parts[-1].high + 1 if parts else 2
        tool("rdbtool", path, ("open",), ("add", f"size={size}", f"name={name}", f"dostype={kind}"))
        parts.append(Part(name, low, low + size - 1, dos, 2, 16))
    code = b"\x00\x00\x03\xf3" + bytes(8)
    files = [
        ("PFS3", b"PFS\x03", "19.2", code + chunks("first handler", 1488), "FileSystem-PFS3"),
        ("DOS3", b"DOS\x03", "45.16", code + chunks("second handler", 480), "FileSystem-DOS3"),
        ("DOS3", b"DOS\x03", "40.1", code + chunks("third handler", 20), "FileSystem-DOS3-2"),
    ]
    for i, (kind, _, version, data, _) in enumerate(files):
        source = os.path.join(work, f"handler{i}")
        with open(source, "wb") as raw:
            raw.write(data)
        tool("rdbtool", path, ("open",), ("fsadd", source, f"fs={kind}", f"version={version}"))
    tree = small_tree("Work")
    write_volume(path, 2, parts[2], "Work", tree)
    data = bytearray(open(path, "rb").read())
    # Contents of the file systems no reader here knows: a signature and text.
    for index, mark in (0, b"PFS\x01"), (1, b"SFS\0"), (3, b"\0\0\0\0"):
        filler = mark + chunks(f"unknown {index}", 2000)
        data[parts[index].start : parts[index].start + len(filler)] = filler
    save(out, image, data)
    list_parts(image, data, parts)
    list_volume(image, "Work/", tree)
    for _, dos, version, contents, name in files:
        row(image, "handler", name, contents, detail=f"version={version}")


def small_disk(work, name, count=3, cylinders=6, **more):
    """`count` partitions A, B, C ... with an FFS volume each."""
    parts = [
        Part("ABCDEFGH"[i], 1 + cylinders * i, cylinders * (i + 1), b"DOS\x01", 1, 16)
        for i in range(count)
    ]
    trees = [small_tree(f"{name} {part.name.decode()}") for part in parts]
    path = os.path.join(work, name)
    with open(path, "wb") as raw:
        raw.write(disk(parts, 1 + cylinders * count, fill=False))
    for index, tree in enumerate(trees):
        write_volume(path, index, parts[index], f"Vol{index}", tree)
    data = bytearray(open(path, "rb").read())
    return data, parts, trees


def list_small(image, data, parts, trees, keep):
    for index in keep:
        list_parts(image, data, [parts[index]])
        list_volume(image, parts[index].name.decode() + "/", trees[index])


# --- table variants ----------------------------------------------------------


def tables(out, work):
    base, parts, trees = small_disk(work, "table")

    def variant(image, keep, change, note=None):
        data = bytearray(base)
        data = change(data) or data
        save(out, image, data)
        if keep is None:
            row(image, "reject", "", detail=note)
            return
        list_small(image, data, parts, trees, keep)
        if note:
            row(image, "warning", "", detail=note)

    def part_change(index, field, value, valid=True):
        def change(data):
            at = (1 + index) * SECTOR
            long_at(data, at + field, value)
            if valid:
                fix(data, at, field=8, count=64)
        return change

    def moved(data):
        # RDSK in block 5 and the PART blocks in the order C, A, B.
        rdsk, blocks = data[:512], [data[512 * n : 512 * n + 512] for n in (1, 2, 3)]
        data[: 512 * 16] = bytes(512 * 16)
        data[446 + 16 : 510] = bytes(48)
        data[510:512] = b"\x55\xaa"
        for block, where, following in zip(blocks, (11, 12, 10), (12, 10, NULL)):
            long_at(block, 16, following)
            fix(block, 0, field=8, count=64)
            data[512 * where : 512 * where + 512] = block
        long_at(rdsk, 28, 11)
        fix(rdsk, 0, field=8, count=64)
        data[512 * 5 : 512 * 6] = rdsk

    def last_place(data, block=15):
        data[512 * block : 512 * (block + 1)] = data[:512]
        data[:512] = bytes(512)

    def two(data):
        # A damaged RDSK in block 0 and a good one in block 4.
        data[512 * 4 : 512 * 5] = data[:512]
        data[130] ^= 1

    def windows(data):
        data[0xDC:0xE0] = b"\x12\x34\x56\x78"

    def cdsk(data):
        data[:4] = b"CDSK"
        fix(data, 0, field=8, count=64)

    def longer(data):
        # SummedLongs 128 in all blocks, with text in the longs above 64.
        for n in range(4):
            long_at(data, 512 * n + 4, 128)
            data[512 * n + 300 : 512 * n + 304] = b"tail"
            fix(data, 512 * n, field=8, count=128)

    every = (0, 1, 2)
    variant("rdsk-block5.hdf", every, moved)
    variant("rdsk-block15.hdf", every, last_place)
    variant("rdsk-second.hdf", every, two)
    variant("rdsk-windows.hdf", every, windows)
    variant("rdsk-cdsk.hdf", every, cdsk)
    variant("rdsk-summed128.hdf", every, longer)
    variant("part-loop.hdf", every, part_change(2, 16, 1), "list returns to block 1")
    variant("part-self.hdf", (0,), part_change(0, 16, 1), "block 1 points to itself")
    variant("part-badsum.hdf", (0,), part_change(1, 100, 1, False), "checksum of block 2 wrong")
    variant("part-badnext.hdf", (0, 1), part_change(1, 16, 0x7FFFFFFF), "next pointer beyond the image")
    variant("rdsk-block16.hdf", None, lambda d: last_place(d, 16), "RDSK beyond the first 16 blocks")

    def bad_sum(data):
        data[0xE0] ^= 1

    variant("rdsk-badsum.hdf", None, bad_sum, "RDSK checksum wrong")
    variant("rdsk-bb256.hdf", None, lambda d: (long_at(d, 16, 256), fix(d, 0, field=8, count=64))[1], "BlockBytes 256")

    # The table claims three partitions; the file ends inside the second.
    end = parts[1].start + parts[1].size // 2 + 100
    image = "short.hdf"
    data = base[:end]
    save(out, image, data)
    list_small(image, data, parts, trees, (0,))
    list_parts(image, data, [parts[1]])
    row(image, "warning", "", detail="partition B cut, partition C beyond the image")

    # Only the area of the table, as saved by RDB backup tools.
    save(out, "table-only.hdf", base[: 16 * SECTOR])
    row("table-only.hdf", "warning", "", detail="no partition inside the image; empty container")

    # The whole disk as the only partition, and one around the table.
    image = "part-around.hdf"
    data = disk([Part("ALL", 0, 7), Part("SOME", 0, 5), Part("TAIL", 6, 7)], 8)
    save(out, image, data)
    list_parts(image, data, [Part("ALL", 0, 7), Part("SOME", 0, 5), Part("TAIL", 6, 7)])
    # ALL and SOME hold the table itself, so neither is opened again.

    image = "empty-table.hdf"
    save(out, image, disk([], 4))
    row(image, "container", "", detail="valid table without partitions; empty container")

    # A PC partition of type 0x76 holding the disk at sector 63.
    image = "mbr-type76.hdf"
    data = bytearray(63 * SECTOR) + base
    data[446:462] = bytes([0, 0, 2, 0, 0x76, 0, 0, 0]) + struct.pack("<II", 63, len(base) // SECTOR)
    data[510:512] = b"\x55\xaa"
    save(out, image, data)
    row(image, "partition", "p0.img", base, detail=f"PC partition type 0x76 start={63 * SECTOR}")
    for i, tree in enumerate(trees):
        part = parts[i]
        name = "p0.img/" + part.name.decode()
        row(image, "partition", name, base[part.start : part.start + part.size], detail=part.detail())
        list_volume(image, name + "/", tree)


def names(out):
    image = "names.hdf"
    plan = [
        (Part("DH0", 1, 1), "p0.img"),
        (Part("dh0", 2, 2), "p1.img"),
        (Part("", 3, 3), "p2.img"),
        (Part("a/b", 4, 4), "p3.img"),
        (Part("..", 5, 5), "p4.img"),
        (Part("Gr\u00f6\u00dfe 2", 6, 6), "Gr\u00f6\u00dfe 2"),
        (Part("N" * 31, 7, 7), "N" * 31),
        (Part(b"M" * 31, 8, 8, name_length=40), "M" * 31),
        (Part(b"DH1\0E_ME", 9, 9, name_length=3), "DH1"),
        (Part("p1.img", 10, 10), "p9.img"),
        (Part("DH2:", 11, 11), "p10.img"),
        (Part("DH3\n", 12, 12), "p11.img"),
        (Part("TWICE", 13, 13), "TWICE"),
        (Part("Same range", 13, 13), "Same range"),
    ]
    parts = [part for part, _ in plan]
    data = disk(parts, 14)
    save(out, image, data)
    list_parts(image, data, parts, [name for _, name in plan])


def geometry(out):
    image = "geometry.hdf"
    good = [
        Part("GOOD", 1, 2),
        Part("BIGSECT", 3, 3, size_block=1024, sectors=2),
        Part("NOTYPE", 4, 4, table_size=15),
        Part("LONGTAB", 5, 5, table_size=100),
    ]
    bad = [
        (Part("BACKWARD", 6, 5), "HighCyl below LowCyl"),
        (Part("NOHEADS", 6, 6, heads=0), "Surfaces 0"),
        (Part("NOTRACK", 6, 6, sectors=0), "BlocksPerTrack 0"),
        (Part("NOSIZE", 6, 6, size_block=0), "SizeBlock 0"),
        (Part("SIZE100", 6, 6, size_block=100), "SizeBlock 100"),
        (Part("SHORTTAB", 6, 6, table_size=9), "TableSize 9"),
        (Part("WIDE", 1, NULL, heads=NULL, sectors=NULL, size_block=128), "product above 64 bits"),
        (Part("WRAP", 0x80000000, 0x80000001, heads=0x10000, sectors=0x10000, size_block=8192), "start is 2^78 bytes, 0 modulo 2^64"),
        (Part("FAR", 0x7FFFFFFF, 0x7FFFFFFF), "beyond the image"),
    ]
    # BIGSECT: one cylinder is 2 x 4096 bytes, so cylinder 3 starts at 24,576.
    parts = good[:2] + [part for part, _ in bad] + good[2:]
    data = disk(parts, 8, 1, 16)
    save(out, image, data)
    list_parts(image, data, good)
    for part, why in bad:
        row(image, "warning", part.name.decode(), detail=why)


def handler_errors(out):
    """Lists of LSEG blocks that break off, repeat or are shared."""
    image = "handler-errors.hdf"
    part = Part("DH0", 1, 1)
    data = disk([part], 2, 1, 32)

    def put(where, ident, following, longs=64, values=(), contents=b""):
        block = bytearray(SECTOR)
        block[:4] = ident
        long_at(block, 4, longs)
        long_at(block, 12, 7)
        long_at(block, 16, following)
        for at, value in values:
            long_at(block, at, value)
        block[20 : 20 + len(contents)] = contents
        if ident == b"FSHD":
            block[32:36] = b"DOS\x01"
        fix(block, 0, field=8, count=longs)
        data[where * SECTOR : (where + 1) * SECTOR] = block

    contents = b"\x00\x00\x03\xf3" + chunks("complete", 116)
    put(3, b"FSHD", 4, values=((36, 0x270001), (72, 10)))
    put(4, b"FSHD", 5, values=((36, 0x270002), (72, 11)))
    put(5, b"FSHD", 6, values=((36, 0x270003), (72, NULL)))
    put(6, b"FSHD", 7, values=((36, 0x270004), (72, 14)))
    put(7, b"FSHD", NULL, values=((36, 0x270005), (72, 10)))
    put(10, b"LSEG", NULL, 5 + len(contents) // 4, contents=contents)
    put(11, b"LSEG", 12, 128, contents=b"\x00\x00\x03\xf3" + bytes(488))
    put(12, b"LSEG", 11, 128, contents=bytes(492))
    put(14, b"LSEG", 15, 128, contents=b"\x00\x00\x03\xf3" + bytes(488))
    long_at(data, 32, 3)
    fix(data, 0, field=8, count=64)
    save(out, image, data)
    list_parts(image, data, [part])
    row(image, "handler", "FileSystem-DOS1", contents, detail="version=39.1")
    row(image, "warning", "handler 1", detail="LSEG list is a loop")
    row(image, "warning", "handler 3", detail="LSEG list ends at a block of zeros")
    row(image, "warning", "handler 4", detail="LSEG list already used by handler 0")


def big_blocks(out, work):
    """BlockBytes 4096: pointers count 4096-byte blocks."""
    image = "bb4096.hdf"
    path = os.path.join(work, image)
    part = Part("K4", 2, 7, b"DOS\x03", 1, 8, size_block=1024)
    data = bytearray(8 * 8 * 4096)
    data[:512] = rdsk_block(8, 1, 8, 1, unit=4096)
    data[4096 : 4096 + 512] = part_block(part, NULL)
    # The volume is written on an ordinary disk of 512-byte sectors.
    plain = Part("K4", 1, 6, b"DOS\x03", 1, 64, per_block=8)
    with open(path, "wb") as raw:
        raw.write(disk([plain], 7, 1, 64, fill=False))
    tree = small_tree("K4")
    write_volume(path, 0, plain, "K4", tree)
    volume = open(path, "rb").read()[plain.start : plain.start + plain.size]
    data[part.start : part.start + part.size] = volume
    save(out, image, data)
    list_parts(image, data, [part])
    list_volume(image, "K4/", tree)


# --- volume variants ---------------------------------------------------------


def volumes(out, work):
    """Damaged volumes, each in its own partition."""
    image = "damaged.hdf"
    names_ = ["LINKS", "CHAIN", "EXT", "SIZE", "DATA", "HEADER", "CUTPTR", "PARENT"]
    parts, trees = [], []
    for i, name in enumerate(names_):
        dos = b"DOS\0" if name == "DATA" else b"DOS\x01"
        parts.append(Part(name, 1 + 12 * i, 12 * (i + 1), dos, 1, 16))
        tree = small_tree(name)
        # EXT: two full pointer tables, so that the second can be read twice.
        big = 144 * SECTOR if name == "EXT" else 38000
        tree.file("Sub/big.bin", chunks(name, big)).hard("Sub/link", "hello.txt").file("last", b"last\n")
        if name == "CHAIN":
            # The chain ends at hello.txt, so nothing may follow it there.
            tree.items = [item for item in tree.items if item[1] != "Sub/link"]
        trees.append(tree)
    path = os.path.join(work, image)
    with open(path, "wb") as raw:
        raw.write(disk(parts, 1 + 12 * len(parts), fill=False))
    for index, (part, tree) in enumerate(zip(parts, trees)):
        write_volume(path, index, part, part.name.decode(), tree)
    data = bytearray(open(path, "rb").read())
    start = {part.name.decode(): part.start for part in parts}

    at = header(data, start["LINKS"], "link")
    long_at(data, at + 468, long_at(data, at + 4))
    fix(data, at)
    at = header(data, start["CHAIN"], "hello.txt")
    long_at(data, at + 496, long_at(data, at + 4))
    fix(data, at)
    at = header(data, start["EXT"], "big.bin")
    extension = start["EXT"] + long_at(data, at + 504) * SECTOR
    long_at(data, extension + 504, long_at(data, extension + 4))
    long_at(data, at + 324, 80000)
    fix(data, at)
    fix(data, extension)
    at = header(data, start["SIZE"], "hello.txt")
    long_at(data, at + 324, NULL)
    fix(data, at)
    at = header(data, start["DATA"], "hello.txt")
    first = start["DATA"] + long_at(data, at + 308) * SECTOR
    data[first + 24] ^= 0x20
    changed = bytes([trees[4].items[0][2][0] ^ 0x20]) + trees[4].items[0][2][1:]
    trees[4].items[0][2] = changed
    data[header(data, start["HEADER"], "hello.txt") + 400] ^= 1
    at = header(data, start["CUTPTR"], "data.bin")
    long_at(data, at + 304, 0x00FFFFFF)
    fix(data, at)
    at = header(data, start["PARENT"], "data.bin")
    long_at(data, at + 500, 0x7FFFFFFF)
    fix(data, at)

    save(out, image, data)
    problems = {
        "LINKS": {"Sub/link": "hard link that names itself"},
        "CHAIN": {},
        "EXT": {"Sub/big.bin": "extension block that names itself"},
        "SIZE": {"hello.txt": "size 0xFFFFFFFF"},
        "DATA": {},
        "HEADER": {"hello.txt": "header checksum wrong"},
        "CUTPTR": {"Sub/data.bin": "second data pointer beyond the volume"},
        "PARENT": {},
    }
    # The link in SIZE and HEADER leads to the damaged file.
    for name in "SIZE", "HEADER":
        problems[name]["Sub/link"] = "hard link to the damaged hello.txt"
    list_parts(image, data, parts)
    for part, tree in zip(parts, trees):
        list_volume(image, part.name.decode() + "/", tree, problems[part.name.decode()])
    row(image, "warning", "CHAIN", detail="hash chain of hello.txt returns to itself; each file once")
    row(image, "warning", "DATA", detail="data block checksum wrong; hello.txt delivered as stored")
    row(image, "warning", "PARENT", detail="wrong parent in the header of Sub/data.bin")


def bare(out, work):
    """Volumes without a partition table."""
    plain = bytearray(700 * SECTOR)

    def volume(name, kind, tree, sectors=700):
        path = os.path.join(work, name)
        part = Part("X", 1, 1, b"DOS" + bytes([kind]), 1, sectors)
        with open(path, "wb") as raw:
            raw.write(disk([part], 2, 1, sectors, fill=False))
        write_volume(path, 0, part, "Bare", tree)
        return bytearray(open(path, "rb").read()[part.start : part.start + part.size])

    tree = small_tree("bare", many=100)
    data = volume("bare", 0, tree)
    save(out, "bare-ofs.hdf", data)
    list_volume("bare-ofs.hdf", "", tree)

    # Sixty sectors of other data behind the volume: the root is off centre.
    tree = small_tree("trailing")
    data = volume("trailing", 1, tree) + b"\xe5" * (60 * SECTOR)
    save(out, "bare-trailing.hdf", data)
    list_volume("bare-trailing.hdf", "", tree)

    # Types that share the short layout: a DOS\6 boot block from before long
    # names existed, and two of the multi-user file system.
    tree = small_tree("international")
    tree.file("\u00c9t\u00e9.txt", b"latin-1\n")
    data = volume("intl", 3, tree)
    for image, kind in ("bare-dos7-short.hdf", b"DOS\x07"), ("bare-muf3.hdf", b"muF\x03"), ("bare-mufs.hdf", b"muFS"):
        data[:4] = kind
        save(out, image, data)
        list_volume(image, "", tree)

    # An empty volume, and an empty one whose bitmap block is damaged.
    empty = volume("empty", 1, Tree("empty"), 64)
    save(out, "bare-empty.hdf", empty)
    row("bare-empty.hdf", "container", "", detail="valid volume without entries; empty container")
    bitmap = long_at(empty, 32 * SECTOR + 512 - 196)
    empty[bitmap * SECTOR + 8] ^= 1
    save(out, "bare-no-bitmap.hdf", empty)
    row("bare-no-bitmap.hdf", "reject", "", detail="possible root without evidence: no entries, bitmap block damaged")

    # Formatted twice. The first root stays behind at block 350; the second
    # volume covers the first 300 sectors and overwrites the old headers.
    old = volume("old", 1, small_tree("old"))
    new_tree = small_tree("new")
    new = volume("new", 1, new_tree, 640)
    data = bytearray(new)
    data[349 * SECTOR : 351 * SECTOR] = old[349 * SECTOR : 351 * SECTOR]
    save(out, "bare-stale-root.hdf", data)
    list_volume("bare-stale-root.hdf", "", new_tree)
    data = plain
    data[:4] = b"DOS\x01"
    data[350 * SECTOR : 351 * SECTOR] = old[350 * SECTOR : 351 * SECTOR]
    save(out, "bare-only-stale-root.hdf", data)
    row("bare-only-stale-root.hdf", "reject", "", detail="the only root block has no valid entry")
    save(out, "bare-unformatted.hdf", b"DOS\x01" + bytes(SECTOR * 64 - 4))
    row("bare-unformatted.hdf", "reject", "", detail="type in the boot block, no root block")


def main():
    out = sys.argv[1]
    with tempfile.TemporaryDirectory() as work:
        for build in dostypes, blocksizes, reserved, handlers, tables, big_blocks, volumes, bare:
            build(out, work)
    names(out)
    geometry(out)
    handler_errors(out)
    manifest = os.path.join(out, "manifest.tsv")
    if os.path.exists(manifest):
        with open(manifest, encoding="utf-8") as lines:
            kept = [line.rstrip("\n").split("\t") for line in lines]
        rows.extend(tuple(line) for line in kept if line[0] == "linux-affs.hdf")
    with open(manifest, "w", encoding="utf-8", newline="\n") as table:
        table.write("image\tkind\tpath\tsize\tfnv64\tmtime\tdetail\n")
        for line in rows:
            table.write("\t".join(line) + "\n")


if __name__ == "__main__":
    main()
