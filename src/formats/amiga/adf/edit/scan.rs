//! Checks a whole volume before it is edited.
use super::disk::{cache_record, cache_records};
use super::*;

struct Scan<'a, 'b> {
    bytes: &'a [u8],
    budget: &'b mut Budget,
    names: BTreeSet<String>,
    // The first hard link of each file or directory that has any.
    link_lists: Vec<(u32, i32, u32)>,
    // Hard links that no list has reached.
    hard_links: BTreeSet<u32>,
    editor: AdfEditor,
}

// Blocks of the volume whose root block is `root`. Images can be longer than
// their volume, by less than a track of 32 blocks on hard disks.
fn volume_blocks(bytes: &[u8], root: u32) -> Option<u32> {
    let blocks = block_count(bytes);
    [blocks, blocks & !31, 2 * DD_ROOT_BLOCK, 2 * HD_ROOT_BLOCK]
        .into_iter()
        .find(|&n| n <= blocks && n.div_ceil(2) == root)
}

// The bitmap blocks and the blocks that continue their list.
fn bitmap_blocks(bytes: &[u8], root: &[u8], blocks: u32) -> Result<(Vec<u32>, Vec<u32>)> {
    let count = (blocks - RESERVED).div_ceil(BITS_PER_BITMAP) as usize;
    let mut bitmap = Vec::new();
    let mut lists = Vec::new();
    let mut list = &root[316..416];
    let mut next = be32(root, 416);
    loop {
        bitmap.extend(
            list.chunks_exact(4)
                .map(|long| be32(long, 0))
                .take_while(|&number| number != 0),
        );
        if next == 0 || bitmap.len() > count {
            break;
        }
        // Each list block but the last is full, so a longer list is too long.
        if bitmap.len() != 25 + lists.len() * 127 {
            return Err(invalid("incomplete bitmap list"));
        }
        lists.push(next);
        let block = block(bytes, next).ok_or_else(|| invalid("bitmap outside the volume"))?;
        list = &block[..OFF_SEC_TYPE];
        next = be32(block, OFF_SEC_TYPE);
    }
    if bitmap.len() != count {
        return Err(invalid("bitmap does not match the volume size"));
    }
    Ok((bitmap, lists))
}

impl AdfEditor {
    pub(crate) fn open(bytes: &[u8], budget: &mut Budget) -> Result<Self> {
        // The reader also finds volumes that this editor cannot change.
        let volume = Volume::find(bytes).ok_or_else(|| invalid("no root block"))?;
        let root = volume.root;
        if volume.block_size != BLOCK_SIZE || find_root_block(bytes) != Some(root) {
            return Err(Error::unsupported(
                "editing this kind of Amiga hard disk volume",
            ));
        }
        let blocks = volume_blocks(bytes, root)
            .ok_or_else(|| Error::unsupported("ADF root block is not in the middle"))?;
        let r = block(bytes, root).unwrap();
        if be32(r, 312) != u32::MAX {
            return Err(invalid("bitmap is marked invalid"));
        }
        let long_names = has_long_names(bytes);
        if long_names && r[OFF_HASH_CHAIN..][..4] != bytes[..4] {
            return Err(invalid("root block of another file system type"));
        }
        let (bitmap, lists) = bitmap_blocks(bytes, r, blocks)?;
        let writable = Directory {
            block: root,
            writable: true,
        };
        let mut used = vec![false; blocks as usize];
        used[..RESERVED as usize].fill(true);
        let mut scan = Scan {
            bytes,
            names: BTreeSet::new(),
            link_lists: Vec::new(),
            hard_links: BTreeSet::new(),
            editor: Self {
                layout: Layout {
                    blocks,
                    root,
                    ffs: bytes[3] & 1 != 0,
                    international: bytes[3] >= 2,
                    long_names,
                    cached: matches!(bytes[3], 4 | 5),
                    bitmap,
                },
                records: Vec::new(),
                directories: BTreeMap::from([(String::new(), writable)]),
                linked: BTreeSet::new(),
                used,
                budget: budget.child(),
            },
            budget,
        };
        scan.claim(root)?;
        for number in lists {
            scan.claim(number)?;
        }
        for i in 0..scan.editor.layout.bitmap.len() {
            if !checksum_ok(scan.claim(scan.editor.layout.bitmap[i])?) {
                return Err(invalid("bitmap checksum"));
            }
        }
        scan.dir("", root, r, 0, false)?;
        scan.links()?;
        scan.compare_bitmap()?;
        if long_names {
            let count = be32(r, OFF_USED_BLOCKS) as usize;
            let used = scan.editor.used.iter().skip(RESERVED as usize);
            if count != 0 && count != used.filter(|&&used| used).count() {
                return Err(invalid("wrong number of used blocks in the root block"));
            }
        }
        Ok(scan.editor)
    }
}

impl<'a> Scan<'a, '_> {
    fn claim(&mut self, number: u32) -> Result<&'a [u8]> {
        let used = self.editor.used.get_mut(number as usize);
        if std::mem::replace(
            used.ok_or_else(|| invalid("pointer outside the volume"))?,
            true,
        ) {
            return Err(invalid("block with more than one use"));
        }
        block(self.bytes, number).ok_or_else(|| invalid("pointer outside the volume"))
    }

    fn compare_bitmap(&self) -> Result<()> {
        let layout = &self.editor.layout;
        for (n, &used) in self.editor.used.iter().enumerate().skip(RESERVED as usize) {
            let i = n - RESERVED as usize;
            let map = layout.bitmap[i / BITS_PER_BITMAP as usize];
            let i = i % BITS_PER_BITMAP as usize;
            let map = block(self.bytes, map).unwrap();
            let free = be32(map, 4 + 4 * (i / 32)) & (1u32 << (i % 32)) != 0;
            if free == used {
                return Err(invalid("bitmap contradicts the blocks in use"));
            }
        }
        Ok(())
    }

    fn dir(
        &mut self,
        parent: &str,
        dir: u32,
        table: &'a [u8],
        depth: u32,
        protected: bool,
    ) -> Result<Vec<u32>> {
        if depth >= MAX_DIR_DEPTH {
            return Err(Error::unsupported("ADF directory depth"));
        }
        let mut entries = BTreeMap::new();
        for slot in 0..TABLE_ENTRIES {
            let at = OFF_TABLE + slot * 4;
            let mut number = be32(table, at);
            while number != 0 {
                let header = self.claim(number)?;
                if !checksum_ok(header)
                    || be32(header, OFF_TYPE) != T_HEADER
                    || be32(header, OFF_OWN) != number
                    || be32(header, OFF_PARENT) != dir
                {
                    return Err(invalid("damaged entry"));
                }
                self.entry(parent, dir, at, header, depth, protected)?;
                if self.editor.layout.cached {
                    entries.insert(number, header);
                }
                number = be32(header, OFF_HASH_CHAIN);
            }
        }
        if self.editor.layout.cached {
            self.caches(dir, be32(table, OFF_EXTENSION), entries)
        } else {
            Ok(Vec::new())
        }
    }

    fn entry(
        &mut self,
        parent: &str,
        dir: u32,
        slot: usize,
        header: &'a [u8],
        depth: u32,
        protected: bool,
    ) -> Result<()> {
        let layout = &self.editor.layout;
        let number = be32(header, OFF_OWN);
        let raw = entry_name(header, layout.long_names).ok_or_else(|| invalid("entry name"))?;
        if raw.contains(&b'/') || raw.contains(&b':') || layout.slot(raw) != slot {
            return Err(invalid("entry name"));
        }
        let name = join_path(parent, &latin1_name(raw));
        let key = layout.key(&name);
        let comment = if layout.long_names {
            self.comment(number, header, raw.len())?
        } else {
            None
        };
        self.budget.charge(1, name.len(), 0)?;
        if !self.names.insert(key.clone()) {
            return Err(invalid("two entries of the same name"));
        }
        let protection = be32(header, OFF_PROTECTION);
        let locked = protected || protection & PROTECT_WRITE != 0;
        let kind = sec_type(header);
        // Names that readers cannot show as they are have no path of their own.
        let shown: Vec<_> = name.split('/').map(sanitize_path_component).collect();
        let shown = shown.join("/");
        let mut record = Record {
            addressable: shown == name,
            kind: match kind {
                ST_USERDIR => Kind::Directory,
                ST_FILE => Kind::File,
                ST_SOFTLINK | ST_LINKDIR | ST_LINKFILE => Kind::Link,
                _ => return Err(Error::unsupported("unknown type of ADF entry")),
            },
            name: shown,
            block: number,
            parent: dir,
            size: 0,
            data: Vec::new(),
            lists: Vec::new(),
            comment,
            locked,
            undeletable: protection & PROTECT_DELETE != 0,
            inside_locked: protected,
        };
        match record.kind {
            Kind::Directory => {
                let directory = Directory {
                    block: number,
                    writable: !locked,
                };
                self.editor.directories.insert(key, directory);
                record.lists = self.dir(&name, number, header, depth + 1, locked)?;
            }
            Kind::File => {
                record.size = be32(header, OFF_BYTE_SIZE) as usize;
                self.file(&mut record, header)?;
            }
            Kind::Link if kind != ST_SOFTLINK => {
                self.hard_links.insert(number);
            }
            Kind::Link => {}
        }
        if record.kind != Kind::Link && be32(header, OFF_LINK_CHAIN) != 0 {
            let kind = if record.kind == Kind::File {
                ST_LINKFILE
            } else {
                ST_LINKDIR
            };
            self.link_lists
                .push((number, kind, be32(header, OFF_LINK_CHAIN)));
        }
        self.editor.records.push(record);
        Ok(())
    }

    // Each hard link must be in the list of the entry it points at.
    fn links(&mut self) -> Result<()> {
        for (entry, kind, mut next) in std::mem::take(&mut self.link_lists) {
            while next != 0 {
                // Fails on a cycle and on anything that is not a link.
                let known = self.hard_links.remove(&next);
                let link = block(self.bytes, next).filter(|link| {
                    known && sec_type(link) == kind && be32(link, OFF_REAL_ENTRY) == entry
                });
                let link = link.ok_or_else(|| invalid("damaged list of hard links"))?;
                next = be32(link, OFF_LINK_CHAIN);
            }
            self.editor.linked.insert(entry);
        }
        if !self.hard_links.is_empty() {
            return Err(invalid("hard link that is in no list"));
        }
        Ok(())
    }

    // The cache of a directory must hold one record for each entry. Only the
    // date may differ: that of a directory is not kept current.
    fn caches(
        &mut self,
        dir: u32,
        mut next: u32,
        mut entries: BTreeMap<u32, &[u8]>,
    ) -> Result<Vec<u32>> {
        let mut blocks = Vec::new();
        while next != 0 || blocks.is_empty() {
            let cache = self.claim(next)?;
            if !checksum_ok(cache)
                || be32(cache, OFF_TYPE) != T_CACHE
                || be32(cache, OFF_OWN) != next
                || be32(cache, 8) != dir
            {
                return Err(invalid("damaged directory cache"));
            }
            for record in cache_records(cache).ok_or_else(|| invalid("damaged directory cache"))? {
                let entry = entries.remove(&be32(record, 0)).and_then(cache_record);
                let same = entry.is_some_and(|entry| {
                    let name = usize::from(entry[23]);
                    // Without the date and the padding.
                    let end = 25 + name + usize::from(entry[24 + name]);
                    entry.len() == record.len()
                        && entry[..16] == record[..16]
                        && entry[22..end] == record[22..end]
                });
                if !same {
                    return Err(invalid("directory cache contradicts the directory"));
                }
            }
            blocks.push(next);
            next = be32(cache, 16);
        }
        if !entries.is_empty() {
            return Err(invalid("entry without a directory cache record"));
        }
        Ok(blocks)
    }

    fn comment(&mut self, entry: u32, header: &[u8], name_len: usize) -> Result<Option<u32>> {
        let inline =
            inline_comment_len(header, name_len).ok_or_else(|| invalid("comment length"))?;
        let number = be32(header, OFF_COMMENT_BLOCK);
        if number == 0 {
            return Ok(None);
        }
        if inline != 0 || !comment_block_ok(self.claim(number)?, number, entry) {
            return Err(invalid("damaged comment"));
        }
        Ok(Some(number))
    }

    fn file(&mut self, record: &mut Record, header: &'a [u8]) -> Result<()> {
        let (ffs, step) = (self.editor.layout.ffs, self.editor.layout.data_size());
        let (head, size) = (record.block, record.size);
        let mut remaining = size.div_ceil(step);
        let blocks = &mut record.data;
        let mut list = header;
        loop {
            let n = remaining.min(TABLE_ENTRIES);
            if be32(list, OFF_COUNT) as usize != n {
                return Err(invalid("file size and allocation disagree"));
            }
            for i in 0..n {
                let pointer = be32(list, OFF_TABLE_LAST - 4 * i);
                let data = self.claim(pointer)?;
                if !ffs {
                    let count = (size - blocks.len() * step).min(step);
                    if !checksum_ok(data)
                        || be32(data, OFF_TYPE) != T_DATA
                        || be32(data, 4) != head
                        || be32(data, 8) as usize != blocks.len() + 1
                        || be32(data, 12) as usize != count
                    {
                        return Err(invalid("damaged file data"));
                    }
                    if let Some(&last) = blocks.last() {
                        if be32(block(self.bytes, last).unwrap(), 16) != pointer {
                            return Err(invalid("damaged file data"));
                        }
                    }
                }
                blocks.push(pointer);
            }
            remaining -= n;
            let ext = be32(list, OFF_EXTENSION);
            if remaining == 0 {
                if ext != 0 {
                    return Err(invalid("file size and allocation disagree"));
                }
                break;
            }
            list = self.claim(ext)?;
            if !checksum_ok(list)
                || be32(list, OFF_TYPE) != T_LIST
                || be32(list, OFF_OWN) != ext
                || sec_type(list) != ST_FILE
                || be32(list, OFF_PARENT) != head
            {
                return Err(invalid("damaged extension block"));
            }
            record.lists.push(ext);
        }
        if !ffs
            && (be32(header, OFF_FIRST) != blocks.first().copied().unwrap_or(0)
                || blocks
                    .last()
                    .is_some_and(|&n| be32(block(self.bytes, n).unwrap(), 16) != 0))
        {
            return Err(invalid("damaged file data"));
        }
        Ok(())
    }
}
