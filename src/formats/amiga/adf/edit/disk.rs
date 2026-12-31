//! The blocks of a volume that an edit changes.
use super::*;

type Contents = Box<[u8; BLOCK_SIZE]>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Seal {
    // FFS file data.
    None,
    Header,
}

pub(super) struct Disk<'a> {
    layout: &'a Layout,
    source: &'a [u8],
    changed: BTreeMap<u32, (Seal, Contents)>,
    // One flag per block, set also for the reserved ones.
    used: Vec<bool>,
    // Whether any flag of `used` was touched.
    reallocated: bool,
    // Allocation starts at the root block and wraps around. No block fewer
    // than this many steps from there is free.
    search: u32,
    // Records of the changed directories, on volumes with caches.
    caches: BTreeMap<u32, Vec<Vec<u8>>>,
    // When the volume was last changed. Edits must not depend on the clock,
    // so this is also the date of the edit.
    now: Option<[u32; 3]>,
    // New directories.
    created: BTreeSet<u32>,
}

fn put32(block: &mut [u8; BLOCK_SIZE], at: usize, value: u32) {
    block[at..at + 4].copy_from_slice(&value.to_be_bytes());
}

fn seal(block: &mut [u8; BLOCK_SIZE], at: usize) {
    put32(block, at, 0);
    let sum = block.chunks_exact(4).fold(0u32, |sum, long| {
        sum.wrapping_sub(u32::from_be_bytes(long.try_into().unwrap()))
    });
    put32(block, at, sum);
}

fn date(block: &[u8], at: usize) -> [u32; 3] {
    [be32(block, at), be32(block, at + 4), be32(block, at + 8)]
}

impl<'a> Disk<'a> {
    pub(super) fn new(editor: &'a AdfEditor, source: &'a [u8]) -> Self {
        let root = block(source, editor.layout.root).unwrap();
        Self {
            layout: &editor.layout,
            source,
            changed: BTreeMap::new(),
            used: editor.used.clone(),
            reallocated: false,
            search: 0,
            caches: BTreeMap::new(),
            created: BTreeSet::new(),
            now: [OFF_DAYS, OFF_VOLUME_DATE]
                .into_iter()
                .map(|at| date(root, at))
                .filter(|&[days, minutes, ticks]| {
                    days <= u16::MAX.into() && minutes < 24 * 60 && ticks < 60 * 50
                })
                .max(),
        }
    }

    pub(super) fn block(&self, number: u32) -> &[u8] {
        match self.changed.get(&number) {
            Some((_, contents)) => &contents[..],
            None => block(self.source, number).unwrap(),
        }
    }

    // A block with a header checksum, to change some of its fields.
    fn header(&mut self, number: u32) -> &mut [u8; BLOCK_SIZE] {
        let source = self.source;
        let (_, contents) = self.changed.entry(number).or_insert_with(|| {
            let old = block(source, number).unwrap();
            (Seal::Header, Box::new(old.try_into().unwrap()))
        });
        contents
    }

    // A block of zeros in place of the old contents.
    fn fresh(&mut self, number: u32, seal: Seal) -> &mut [u8; BLOCK_SIZE] {
        self.changed
            .insert(number, (seal, Box::new([0; BLOCK_SIZE])));
        &mut self.changed.get_mut(&number).unwrap().1
    }

    fn allocate(&mut self) -> Result<u32> {
        let Layout { blocks, root, .. } = *self.layout;
        for step in self.search..blocks {
            let number = (root + step) % blocks;
            if !self.used[number as usize] {
                self.used[number as usize] = true;
                self.reallocated = true;
                self.search = step + 1;
                return Ok(number);
            }
        }
        let full = std::io::ErrorKind::StorageFull;
        Err(std::io::Error::new(full, "Amiga volume is full").into())
    }

    // A free block keeps the contents it has in the image.
    fn release(&mut self, number: u32) {
        let Layout { blocks, root, .. } = *self.layout;
        self.used[number as usize] = false;
        self.reallocated = true;
        self.changed.remove(&number);
        self.search = self.search.min((number + blocks - root) % blocks);
    }

    pub(super) fn set_date(&mut self, entry: u32, [days, minutes, ticks]: [u32; 3]) {
        let at = self.layout.date_at(entry);
        self.set_date_at(entry, at, [days, minutes, ticks]);
    }

    fn set_date_at(&mut self, number: u32, at: usize, value: [u32; 3]) {
        let block = self.header(number);
        for (i, value) in value.into_iter().enumerate() {
            put32(block, at + i * 4, value);
        }
    }

    // The entries of a directory changed. One that the edit creates keeps the
    // date of new entries.
    fn touch(&mut self, directory: u32) -> Result<()> {
        let at = self.layout.date_at(directory);
        let Some(now) = self.now.filter(|_| !self.created.contains(&directory)) else {
            return Ok(());
        };
        if date(self.block(directory), at) == now {
            return Ok(());
        }
        self.set_date_at(directory, at, now);
        if directory == self.layout.root {
            return Ok(());
        }
        self.cache_entry(be32(self.block(directory), OFF_PARENT), directory)
    }

    // The block and offset of the first pointer in the chain of `name` for
    // which `stop` holds, or of the zero that ends the chain, and its value.
    fn find_link(
        &self,
        directory: u32,
        name: &[u8],
        stop: impl Fn(u32) -> bool,
    ) -> (u32, usize, u32) {
        let mut place = (directory, self.layout.slot(name));
        loop {
            let next = be32(self.block(place.0), place.1);
            if next == 0 || stop(next) {
                return (place.0, place.1, next);
            }
            place = (next, OFF_HASH_CHAIN);
        }
    }

    // Add an entry without contents, protection or comment to a directory.
    // `cache_entry` must follow once the entry is complete.
    pub(super) fn create(&mut self, parent: u32, name: &[u8], kind: i32) -> Result<u32> {
        let number = self.allocate()?;
        let (block, at, next) = self.find_link(parent, name, |entry| entry > number);
        put32(self.header(block), at, number);
        self.touch(parent)?;

        let cache = if kind == ST_USERDIR && self.layout.cached {
            let cache = self.allocate()?;
            let block = self.fresh(cache, Seal::Header);
            put32(block, OFF_TYPE, T_CACHE);
            put32(block, OFF_OWN, cache);
            put32(block, 8, number);
            cache
        } else {
            0
        };
        if kind == ST_USERDIR {
            self.created.insert(number);
        }
        let name_at = self.layout.name_at();
        let entry = self.fresh(number, Seal::Header);
        put32(entry, OFF_TYPE, T_HEADER);
        put32(entry, OFF_OWN, number);
        // The date stays zero, the first day an Amiga knows.
        entry[name_at] = name.len() as u8;
        entry[name_at + 1..][..name.len()].copy_from_slice(name);
        put32(entry, OFF_HASH_CHAIN, next);
        put32(entry, OFF_PARENT, parent);
        put32(entry, OFF_EXTENSION, cache);
        put32(entry, OFF_SEC_TYPE, kind as u32);
        Ok(number)
    }

    pub(super) fn delete(&mut self, r: &Record) -> Result<()> {
        let header = self.block(r.block);
        if r.kind == Kind::Directory
            && header[OFF_TABLE..OFF_TABLE + TABLE_ENTRIES * 4] != [0; TABLE_ENTRIES * 4]
        {
            return Err(invalid("deleted directory is not empty"));
        }
        let next = be32(header, OFF_HASH_CHAIN);
        let name = entry_name(header, self.layout.long_names).unwrap();
        let (block, at, _) = self.find_link(r.parent, name, |entry| entry == r.block);
        put32(self.header(block), at, next);
        self.touch(r.parent)?;
        if self.layout.cached {
            self.cache(r.parent)
                .retain(|record| be32(record, 0) != r.block);
            self.caches.remove(&r.block);
        }
        for &number in [r.block]
            .iter()
            .chain(&r.data)
            .chain(&r.lists)
            .chain(&r.comment)
        {
            self.release(number);
        }
        Ok(())
    }

    // Free the blocks that a file does not need for `size` bytes.
    pub(super) fn shrink(&mut self, r: &Record, size: usize) {
        let data = size.div_ceil(self.layout.data_size());
        let spare = r.data.iter().skip(data);
        for &number in spare.chain(r.lists.iter().skip(extension_count(data))) {
            self.release(number);
        }
    }

    // Store the contents of a file. It has the blocks `data` and `lists`, of
    // which `shrink` has freed those that are too many.
    pub(super) fn store(
        &mut self,
        header: u32,
        contents: &Payload<'_>,
        mut data: Vec<u32>,
        mut lists: Vec<u32>,
    ) -> Result<()> {
        let (start, step) = (self.layout.data_start(), self.layout.data_size());
        let count = contents.len().div_ceil(step);
        let same_blocks = data.len() == count;
        data.truncate(count);
        lists.truncate(extension_count(count));
        while data.len() < count {
            if data.len() / TABLE_ENTRIES > lists.len() {
                lists.push(self.allocate()?);
            }
            data.push(self.allocate()?);
        }

        for (i, &number) in data.iter().enumerate() {
            let at = i * step;
            let part = contents.part(at..contents.len().min(at + step));
            let part = part.bytes()?;
            let ofs = !self.layout.ffs;
            let block = self.fresh(number, if ofs { Seal::Header } else { Seal::None });
            block[start..start + part.len()].copy_from_slice(&part);
            if ofs {
                put32(block, OFF_TYPE, T_DATA);
                put32(block, 4, header);
                put32(block, 8, i as u32 + 1);
                put32(block, 12, part.len() as u32);
                put32(block, 16, data.get(i + 1).copied().unwrap_or(0));
            }
        }

        let block = self.header(header);
        put32(block, OFF_BYTE_SIZE, contents.len() as u32);
        let protection = be32(block, OFF_PROTECTION);
        put32(block, OFF_PROTECTION, protection & !ARCHIVED);
        if same_blocks {
            return Ok(());
        }
        put32(block, OFF_FIRST, data.first().copied().unwrap_or(0));
        for &number in &lists {
            let list = self.fresh(number, Seal::Header);
            put32(list, OFF_TYPE, T_LIST);
            put32(list, OFF_OWN, number);
            put32(list, OFF_PARENT, header);
            put32(list, OFF_SEC_TYPE, ST_FILE as u32);
        }
        for i in 0..=lists.len() {
            let own = if i == 0 { header } else { lists[i - 1] };
            let list = self.header(own);
            let pointers = data.iter().skip(i * TABLE_ENTRIES).take(TABLE_ENTRIES);
            put32(list, OFF_COUNT, pointers.len() as u32);
            list[OFF_TABLE..OFF_TABLE + TABLE_ENTRIES * 4].fill(0);
            for (n, &pointer) in pointers.enumerate() {
                put32(list, OFF_TABLE_LAST - n * 4, pointer);
            }
            put32(list, OFF_EXTENSION, lists.get(i).copied().unwrap_or(0));
        }
        Ok(())
    }

    fn cache(&mut self, directory: u32) -> &mut Vec<Vec<u8>> {
        #[allow(clippy::map_entry)] // Reading the records borrows all of `self`.
        if !self.caches.contains_key(&directory) {
            let (_, records) = self.stored_cache(directory);
            self.caches.insert(directory, records);
        }
        self.caches.get_mut(&directory).unwrap()
    }

    // The cache blocks of a directory and the records in them.
    fn stored_cache(&self, directory: u32) -> (Vec<u32>, Vec<Vec<u8>>) {
        let (mut blocks, mut records) = (Vec::new(), Vec::new());
        let mut next = be32(self.block(directory), OFF_EXTENSION);
        while next != 0 {
            let cache = self.block(next);
            blocks.push(next);
            // Checked when the volume was opened.
            let stored = cache_records(cache).unwrap();
            records.extend(stored.into_iter().map(<[u8]>::to_vec));
            next = be32(cache, 16);
        }
        (blocks, records)
    }

    // Record the present state of an entry in the cache of its directory.
    pub(super) fn cache_entry(&mut self, directory: u32, entry: u32) -> Result<()> {
        if !self.layout.cached {
            return Ok(());
        }
        let record = cache_record(self.block(entry))
            .ok_or_else(|| invalid("entry does not fit a directory cache"))?;
        let records = self.cache(directory);
        match records.iter_mut().find(|r| be32(r, 0) == entry) {
            Some(old) => *old = record,
            None => records.push(record),
        }
        Ok(())
    }

    // Write the changed caches anew, reusing their blocks in order.
    pub(super) fn write_caches(&mut self) -> Result<()> {
        for (directory, records) in std::mem::take(&mut self.caches) {
            let mut parts: Vec<(u32, Vec<u8>)> = vec![(0, Vec::new())];
            for record in records {
                let (count, bytes) = parts.last_mut().unwrap();
                if bytes.len() + record.len() <= BLOCK_SIZE - OFF_TABLE {
                    *count += 1;
                    bytes.extend(record);
                } else {
                    parts.push((1, record));
                }
            }
            let (mut blocks, _) = self.stored_cache(directory);
            for number in blocks.drain(parts.len().min(blocks.len())..) {
                self.release(number);
            }
            while blocks.len() < parts.len() {
                blocks.push(self.allocate()?);
            }
            for (i, (count, bytes)) in parts.into_iter().enumerate() {
                let block = self.fresh(blocks[i], Seal::Header);
                put32(block, OFF_TYPE, T_CACHE);
                put32(block, OFF_OWN, blocks[i]);
                put32(block, 8, directory);
                put32(block, 12, count);
                put32(block, 16, blocks.get(i + 1).copied().unwrap_or(0));
                block[OFF_TABLE..OFF_TABLE + bytes.len()].copy_from_slice(&bytes);
            }
        }
        Ok(())
    }

    // The changed blocks, by number.
    pub(super) fn finish(mut self) -> Result<BTreeMap<u32, Contents>> {
        self.write_caches()?;
        if self.changed.is_empty() {
            return Ok(BTreeMap::new());
        }
        let root = self.layout.root;
        if let Some(now) = self.now {
            self.set_date_at(root, OFF_VOLUME_DATE, now);
        }
        if self.reallocated && self.layout.long_names {
            let used = self.used.iter().skip(RESERVED as usize);
            let used = used.filter(|&&used| used).count();
            put32(self.header(root), OFF_USED_BLOCKS, used as u32);
        }
        let mut changed: BTreeMap<u32, Contents> = std::mem::take(&mut self.changed)
            .into_iter()
            .map(|(number, (kind, mut contents))| {
                if kind == Seal::Header {
                    seal(&mut contents, OFF_CHECKSUM);
                }
                (number, contents)
            })
            .collect();
        if self.reallocated {
            let used = self.used[RESERVED as usize..].chunks(BITS_PER_BITMAP as usize);
            for (&number, used) in self.layout.bitmap.iter().zip(used) {
                let old = self.block(number);
                let mut map: Contents = Box::new(old.try_into().unwrap());
                for (i, bits) in used.chunks(32).enumerate() {
                    let at = 4 + i * 4;
                    let mut long = be32(&map[..], at);
                    // Bits past the end of the volume are kept.
                    for (bit, &used) in bits.iter().enumerate() {
                        long = (long & !(1 << bit)) | (u32::from(!used) << bit);
                    }
                    put32(&mut map, at, long);
                }
                if map[4..] != old[4..] {
                    seal(&mut map, 0);
                    changed.insert(number, map);
                }
            }
        }
        Ok(changed)
    }
}

fn extension_count(data_blocks: usize) -> usize {
    data_blocks.saturating_sub(1) / TABLE_ENTRIES
}

// The records of a cache block; `None` when one runs over its end.
pub(super) fn cache_records(cache: &[u8]) -> Option<Vec<&[u8]>> {
    let mut rest = &cache[OFF_TABLE..];
    let mut records = Vec::new();
    for _ in 0..be32(cache, 12) {
        let name = usize::from(*rest.get(23)?);
        let comment = usize::from(*rest.get(24 + name)?);
        let len = (25 + name + comment).next_multiple_of(2);
        records.push(rest.get(..len)?);
        rest = &rest[len..];
    }
    Some(records)
}

// The cache record of an entry; `None` when its name or comment is too long.
// Volumes with caches have the old entry layout.
pub(super) fn cache_record(entry: &[u8]) -> Option<Vec<u8>> {
    let kind = sec_type(entry);
    let name = entry_name(entry, false)?;
    let comment = usize::from(entry[OFF_COMMENT]);
    if comment > MAX_COMMENT_LEN {
        return None;
    }
    let mut record = Vec::with_capacity(26 + name.len() + comment);
    record.extend_from_slice(&entry[OFF_OWN..OFF_OWN + 4]);
    let size = if kind == ST_FILE {
        be32(entry, OFF_BYTE_SIZE)
    } else {
        0
    };
    record.extend(size.to_be_bytes());
    record.extend_from_slice(&entry[OFF_PROTECTION..OFF_PROTECTION + 4]);
    record.extend_from_slice(&entry[OFF_PROTECTION - 4..OFF_PROTECTION]);
    for value in date(entry, OFF_DAYS) {
        record.extend((value as u16).to_be_bytes());
    }
    record.push(kind as u8);
    record.push(name.len() as u8);
    record.extend_from_slice(name);
    record.extend_from_slice(&entry[OFF_COMMENT..=OFF_COMMENT + comment]);
    if record.len() % 2 != 0 {
        record.push(0);
    }
    Some(record)
}
