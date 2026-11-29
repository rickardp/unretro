use super::*;
use crate::edit::{
    ArchiveEditor, MemberData, MemberName, Payload,
    budget::{Budget, limit_error},
};
use std::{
    collections::{BTreeMap, HashSet},
    io::Write,
};

struct Record {
    name: String,
    blocks: Vec<u32>,
    size: usize,
    directory: bool,
    locked: bool,
}
pub(crate) struct AdfEditor {
    records: Vec<Record>,
    ffs: bool,
}
fn invalid() -> Error {
    Error::invalid_format("inconsistent or unsupported ADF layout")
}
struct Index<'a, 'b> {
    bytes: &'a [u8],
    budget: &'b mut Budget,
    used: Vec<bool>,
    names: HashSet<String>,
    editor: AdfEditor,
}

impl AdfEditor {
    pub(crate) fn open(bytes: &[u8], budget: &mut Budget) -> Result<Self> {
        if ![1760 * 512, 3520 * 512].contains(&bytes.len()) || bytes[3] > 3 {
            return Err(Error::unsupported(
                "expected an OFS or FFS floppy without a directory cache",
            ));
        }
        let root = find_root_block(bytes).ok_or_else(invalid)?;
        let r = block(bytes, root).unwrap();
        if be32(r, 312) != u32::MAX || r[320..420].iter().any(|b| *b != 0) || be32(r, 504) != 0 {
            return Err(invalid());
        }
        let mut ix = Index {
            bytes,
            budget,
            used: vec![false; bytes.len() / 512],
            names: HashSet::new(),
            editor: Self {
                records: Vec::new(),
                ffs: bytes[3] & 1 != 0,
            },
        };
        let map = ix.claim(be32(r, 316))?;
        if !checksum_ok(map) {
            return Err(invalid());
        }
        ix.claim(root)?;
        ix.dir("", root, r, 0, false)?;
        for (n, &used) in ix.used.iter().enumerate().skip(2) {
            let i = n - 2;
            let free = be32(map, 4 + 4 * (i / 32)) & (1u32 << (i % 32)) != 0;
            if free == used {
                return Err(invalid());
            }
        }
        Ok(ix.editor)
    }
}

impl<'a> Index<'a, '_> {
    fn claim(&mut self, n: u32) -> Result<&'a [u8]> {
        if n < 2 || std::mem::replace(self.used.get_mut(n as usize).ok_or_else(invalid)?, true) {
            return Err(invalid());
        }
        block(self.bytes, n).ok_or_else(invalid)
    }
    fn dir(
        &mut self,
        parent: &str,
        dir: u32,
        table: &[u8],
        depth: u32,
        protected: bool,
    ) -> Result<()> {
        if depth >= MAX_DIR_DEPTH {
            return Err(invalid());
        }
        for slot in 0..TABLE_ENTRIES {
            let mut number = be32(table, OFF_TABLE + slot * 4);
            while number != 0 {
                let h = self.claim(number)?;
                if !checksum_ok(h)
                    || be32(h, 0) != T_HEADER
                    || be32(h, 4) != number
                    || be32(h, 500) != dir
                {
                    return Err(invalid());
                }
                let n = h[OFF_NAME_LEN] as usize;
                if !(1..=30).contains(&n) {
                    return Err(invalid());
                }
                let raw = &h[OFF_NAME_LEN + 1..OFF_NAME_LEN + 1 + n];
                let name = std::str::from_utf8(raw).map_err(|_| invalid())?;
                if !raw.is_ascii()
                    || name == "."
                    || name == ".."
                    || name.contains(['/', ':', '\\'])
                    || name.chars().any(|c| c.is_control())
                {
                    return Err(invalid());
                }
                let hash = raw.iter().fold(n, |v, b| {
                    (v * 13 + usize::from(b.to_ascii_uppercase())) & 0x7ff
                }) % TABLE_ENTRIES;
                if hash != slot {
                    return Err(invalid());
                }
                let name = join_path(parent, name);
                self.budget.charge(1, name.len(), 0)?;
                if !self.names.insert(name.to_ascii_lowercase()) {
                    return Err(invalid());
                }
                let locked = protected || be32(h, 320) & 4 != 0;
                let kind = sec_type(h);
                let size = be32(h, OFF_BYTE_SIZE) as usize;
                let blocks = match kind {
                    ST_USERDIR => {
                        self.dir(&name, number, h, depth + 1, locked)?;
                        Vec::new()
                    }
                    ST_FILE => self.file(number, h, size)?,
                    _ => return Err(Error::unsupported("ADF links or special records")),
                };
                self.editor.records.push(Record {
                    name,
                    blocks,
                    size,
                    directory: kind == ST_USERDIR,
                    locked,
                });
                number = be32(h, OFF_HASH_CHAIN);
            }
        }
        Ok(())
    }
    fn file(&mut self, head: u32, header: &[u8], size: usize) -> Result<Vec<u32>> {
        let step = if self.editor.ffs { 512 } else { 488 };
        let mut remaining = size.div_ceil(step);
        let mut blocks = Vec::new();
        let mut list = header;
        loop {
            let n = remaining.min(TABLE_ENTRIES);
            if be32(list, 8) as usize != n {
                return Err(invalid());
            }
            for i in 0..n {
                let pointer = be32(list, OFF_TABLE_LAST - 4 * i);
                let data = self.claim(pointer)?;
                if !self.editor.ffs {
                    let count = (size - blocks.len() * step).min(step);
                    if !checksum_ok(data)
                        || be32(data, 0) != 8
                        || be32(data, 4) != head
                        || be32(data, 8) as usize != blocks.len() + 1
                        || be32(data, 12) as usize != count
                    {
                        return Err(invalid());
                    }
                    if let Some(&last) = blocks.last() {
                        if be32(block(self.bytes, last).unwrap(), 16) != pointer {
                            return Err(invalid());
                        }
                    }
                }
                blocks.push(pointer);
            }
            remaining -= n;
            let ext = be32(list, OFF_EXTENSION);
            if remaining == 0 {
                if ext != 0 {
                    return Err(invalid());
                }
                break;
            }
            list = self.claim(ext)?;
            if !checksum_ok(list)
                || be32(list, 0) != T_LIST
                || be32(list, 4) != ext
                || sec_type(list) != ST_FILE
                || be32(list, 500) != head
            {
                return Err(invalid());
            }
        }
        if !self.editor.ffs
            && (be32(header, 16) != blocks.first().copied().unwrap_or(0)
                || blocks
                    .last()
                    .is_some_and(|&n| be32(block(self.bytes, n).unwrap(), 16) != 0))
        {
            return Err(invalid());
        }
        Ok(blocks)
    }
}

impl ArchiveEditor for AdfEditor {
    fn members(&self) -> Box<dyn Iterator<Item = MemberName<'_>> + '_> {
        Box::new(self.records.iter().map(|r| MemberName {
            path: &r.name,
            alternate: None,
            directory: r.directory,
            lossless: true,
        }))
    }
    fn key(&self, name: &str) -> String {
        name.to_ascii_lowercase()
    }
    fn validate_add(&self, _: &str) -> Result<()> {
        Err(Error::unsupported("adding files to ADF"))
    }
    fn can_replace(&self, i: usize) -> Result<()> {
        if self.records[i].directory || self.records[i].locked {
            return Err(Error::unsupported(
                "directory or write-protected Amiga file",
            ));
        }
        Ok(())
    }
    fn validate_size(&self, i: usize, len: usize) -> Result<()> {
        if self.records[i].size != len {
            return Err(Error::unsupported("ADF replacement must keep its size"));
        }
        Ok(())
    }
    fn member(&self, bytes: &[u8], i: usize, limit: u64) -> Result<MemberData> {
        let r = &self.records[i];
        if r.size as u64 > limit {
            return Err(limit_error("decoded ADF file"));
        }
        let mut contents = Vec::with_capacity(r.size);
        let start = if self.ffs { 0 } else { 24 };
        for &id in &r.blocks {
            let payload = &block(bytes, id).unwrap()[start..];
            contents.extend_from_slice(&payload[..payload.len().min(r.size - contents.len())]);
        }
        Ok(MemberData::Owned(contents))
    }
    fn write(
        &self,
        bytes: &[u8],
        changes: &BTreeMap<usize, Payload<'_>>,
        _: &[(String, Vec<u8>)],
        _deleted: &std::collections::BTreeSet<usize>,
        out: &mut dyn Write,
    ) -> Result<()> {
        // DD/HD floppy images are at most 1.76 MiB.
        let mut image = bytes.to_vec();
        let start = if self.ffs { 0 } else { 24 };
        for (&i, p) in changes {
            self.validate_size(i, p.len())?;
            let mut contents = Vec::with_capacity(p.len());
            p.write_to(&mut contents)?;
            for (&id, src) in self.records[i]
                .blocks
                .iter()
                .zip(contents.chunks(512 - start))
            {
                let offset = id as usize * 512;
                let b = &mut image[offset..offset + 512];
                b[start..start + src.len()].copy_from_slice(src);
                if !self.ffs {
                    b[20..24].fill(0);
                    let sum = (0..512)
                        .step_by(4)
                        .fold(0u32, |s, n| s.wrapping_sub(be32(b, n)));
                    b[20..24].copy_from_slice(&sum.to_be_bytes());
                }
            }
        }
        out.write_all(&image)?;
        Ok(())
    }
}
