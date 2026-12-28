use super::{Bpb, FatType, FatVolume, creation_time, is_fat_boot_sector, parse_short_name};
use crate::{
    EditErrorKind, Error, Result,
    edit::{
        ArchiveEditor, MemberData, MemberName, Payload,
        attributes::{AttributeEdits, FileAttributes, encode},
        budget::{Budget, limit_error},
    },
};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, Read, Seek, SeekFrom, Write},
    ops::Range,
};

struct Record {
    name: String,
    alias: bool,
    directory: bool,
    protected: bool,
    // Only its own attributes protect the file, not those of a directory.
    unlockable: bool,
    first: u32,
    size: usize,
    slot: usize,
}
pub(crate) struct FatEditor {
    entries: Vec<Record>,
    // Writable directories, with any nonzero bytes stored after the end marker.
    directories: BTreeMap<String, Vec<Range<usize>>>,
    fsinfo_backup: Option<(u64, u64)>,
}
// Edits must not depend on the clock. New files get the earliest FAT date.
#[derive(Debug)]
struct FixedDate;
impl fatfs::TimeProvider for FixedDate {
    fn get_current_date(&self) -> fatfs::Date {
        self.get_current_date_time().date
    }
    fn get_current_date_time(&self) -> fatfs::DateTime {
        fatfs::DateTime {
            date: fatfs::Date {
                year: 1980,
                month: 1,
                day: 1,
            },
            time: fatfs::Time {
                hour: 0,
                min: 0,
                sec: 0,
                millis: 0,
            },
        }
    }
}
fn invalid(reason: &str) -> Error {
    Error::invalid_format(format!("FAT: {reason}"))
}
fn word(b: &[u8], p: usize) -> u16 {
    u16::from_le_bytes(b[p..p + 2].try_into().unwrap())
}
fn long(b: &[u8], p: usize) -> u32 {
    u32::from_le_bytes(b[p..p + 4].try_into().unwrap())
}
fn valid_name(n: &str) -> bool {
    !n.is_empty()
        && n.len() <= 255
        && n.is_ascii()
        && !n.ends_with(['.', ' '])
        && n.bytes()
            .all(|b| (32..127).contains(&b) && !b"*?<>:|\"/\\".contains(&b))
}
fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_owned()
    } else {
        format!("{dir}/{name}")
    }
}

// Whether `name` can be its own short name.
fn fits_short(name: &str) -> bool {
    let (base, ext) = name.split_once('.').unwrap_or((name, ""));
    (1..=8).contains(&base.len())
        && ext.len() <= 3
        && [base, ext].iter().all(|part| {
            part.bytes()
                .all(|b| b.is_ascii_graphic() && !b"\"*+,./:;<=>?[\\]|".contains(&b))
        })
}
// The alias Windows gives a name that does not fit: `BASE~n.EXT`.
fn numbered_alias(name: &str, taken: &BTreeSet<String>) -> Result<[u8; 11]> {
    let name = name.trim_start_matches(['.', ' ']);
    let (base, ext) = name.rsplit_once('.').unwrap_or((name, ""));
    let field = |part: &str, len: usize| -> String {
        part.chars()
            .filter(|c| !matches!(c, ' ' | '.'))
            .map(|c| match c {
                '+' | ',' | ';' | '=' | '[' | ']' => '_',
                c => c.to_ascii_uppercase(),
            })
            .take(len)
            .collect()
    };
    let ext = field(ext, 3);
    for n in 1..1_000_000 {
        let tail = format!("~{n}");
        let mut raw = [b' '; 11];
        let base = field(base, 8 - tail.len()) + &tail;
        raw[..base.len()].copy_from_slice(base.as_bytes());
        raw[8..8 + ext.len()].copy_from_slice(ext.as_bytes());
        if !taken.contains(&parse_short_name(&raw).to_ascii_lowercase()) {
            return Ok(raw);
        }
    }
    Err(Error::unsupported("no free FAT short name"))
}
// Offsets of a directory's slots, up to its end marker.
fn slots(volume: &FatVolume<'_>, first: u32) -> Vec<usize> {
    let g = &volume.geometry;
    let root = &volume.data[g.root_dir_offset..][..usize::from(g.root_entry_count) * 32];
    (first == 0)
        .then_some(root)
        .into_iter()
        .chain(volume.cluster_chain(first, usize::MAX))
        .flat_map(|part| {
            let at = part.as_ptr() as usize - volume.data.as_ptr() as usize;
            (at..at + part.len()).step_by(32)
        })
        .take_while(|&at| volume.data[at] != 0)
        .collect()
}

impl FatEditor {
    // `fatfs` gives `.x` a blank base and overlooks long names spelled like an alias.
    fn repair_aliases(&self, image: &mut [u8], adds: &[(String, Vec<u8>)]) -> Result<()> {
        let mut added = BTreeMap::<String, BTreeSet<&str>>::new();
        for (path, _) in adds {
            let (parent, name) = path.rsplit_once('/').unwrap_or(("", path));
            added
                .entry(parent.to_ascii_lowercase())
                .or_default()
                .insert(name);
        }
        for (parent, added) in added {
            let volume = FatVolume::parse(image)?;
            let first = if parent.is_empty() {
                match volume.geometry.fat_type {
                    FatType::Fat32 => volume.geometry.root_cluster,
                    _ => 0,
                }
            } else {
                self.entries
                    .iter()
                    .find(|r| r.directory && !r.alias && r.name.eq_ignore_ascii_case(&parent))
                    .ok_or_else(|| invalid("missing directory"))?
                    .first
            };
            let mut taken = BTreeSet::new();
            let mut new = Vec::new();
            let mut long = Vec::new();
            for at in slots(&volume, first) {
                let slot = &volume.data[at..at + 32];
                if slot[0] == 0xe5 || slot[11] == 0xf {
                    if slot[0] != 0xe5 {
                        long.push(at);
                    }
                    continue;
                }
                let long = std::mem::take(&mut long);
                if slot[11] & 8 != 0 {
                    continue;
                }
                let short = parse_short_name(slot).to_ascii_lowercase();
                if !long.is_empty() {
                    let parts: Vec<_> = long.iter().map(|&at| &volume.data[at..at + 32]).collect();
                    let name = decode_lfn(&parts, slot)?;
                    taken.insert(name.to_ascii_lowercase());
                    if added.contains(name.as_str()) && !fits_short(&name) {
                        new.push((at, long, name, short));
                        continue;
                    }
                }
                taken.insert(short);
            }
            for (at, long, name, short) in new {
                if image[at] != b' ' && taken.insert(short) {
                    continue;
                }
                let alias = numbered_alias(&name, &taken)?;
                taken.insert(parse_short_name(&alias).to_ascii_lowercase());
                image[at..at + 11].copy_from_slice(&alias);
                for slot in long {
                    image[slot + 13] = lfn_checksum(&alias);
                }
            }
        }
        Ok(())
    }
    pub(crate) fn open(bytes: &[u8], budget: &mut Budget) -> Result<Self> {
        if !is_fat_boot_sector(bytes) {
            return Err(invalid("invalid boot sector"));
        }
        let bpb = Bpb::parse(bytes).ok_or_else(|| invalid("invalid BPB"))?;
        let volume = FatVolume::parse(bytes)?;
        let g = &volume.geometry;
        let sec = usize::from(bpb.bytes_per_sector);
        if (bpb.total_sectors() as u64) * sec as u64 != bytes.len() as u64
            || bpb.sectors_per_fat() == 0
        {
            return Err(invalid("inconsistent volume length"));
        }
        let fat_size = bpb.sectors_per_fat() as usize * sec;
        let bits = match g.fat_type {
            FatType::Fat12 => 12,
            FatType::Fat16 => 16,
            FatType::Fat32 => 32,
        };
        if (u64::from(g.total_data_clusters) + 2) * bits > fat_size as u64 * 8
            || g.total_data_clusters == 0
            || g.total_data_clusters > 0x0ffffff5
        {
            return Err(invalid("FAT too short or volume too large"));
        }
        let fat = &bytes[g.fat_offset..g.fat_offset + fat_size];
        if fat[0] != bytes[21]
            || (bpb.num_fats == 2
                && fat != &bytes[g.fat_offset + fat_size..g.fat_offset + 2 * fat_size])
        {
            return Err(invalid("inconsistent FAT mirrors or media descriptor"));
        }
        let fat32 = matches!(g.fat_type, FatType::Fat32);
        if fat32 != (bpb.root_entry_count == 0) || fat32 != (bpb.sectors_per_fat_16 == 0) {
            return Err(invalid("inconsistent FAT type"));
        }
        let bad = match g.fat_type {
            FatType::Fat12 => 0xff7,
            FatType::Fat16 => 0xfff7,
            FatType::Fat32 => 0xffffff7,
        };
        if fat32 && (word(bytes, 40) != 0 || word(bytes, 42) != 0) {
            return Err(Error::unsupported(
                "FAT32 active-FAT mode or extended version",
            ));
        }
        let status = bytes[if fat32 { 65 } else { 37 }];
        let entry1 = volume.read_fat_entry(1);
        let clean = match g.fat_type {
            FatType::Fat12 => true,
            FatType::Fat16 => entry1 & 0xc000 == 0xc000,
            FatType::Fat32 => entry1 & 0xc000000 == 0xc000000,
        };
        if status & 3 != 0 || !clean {
            return Err(invalid("volume is dirty or has I/O errors"));
        }
        let mut scan = Scan {
            vol: &volume,
            budget,
            seen: vec![false; g.total_data_clusters as usize + 2],
            keys: BTreeSet::new(),
            editor: Self {
                entries: Vec::new(),
                directories: BTreeMap::from([(String::new(), Vec::new())]),
                fsinfo_backup: None,
            },
        };
        if fat32 {
            scan.dir("", g.root_cluster, 0, 0, false)?;
        } else {
            let root =
                &bytes[g.root_dir_offset..g.root_dir_offset + usize::from(g.root_entry_count) * 32];
            scan.parse_dir("", 0, 0, 0, false, std::iter::once(root))?;
        }
        let mut free = 0;
        for n in 2..g.total_data_clusters + 2 {
            let val = volume.read_fat_entry(n);
            if val == 0 {
                free += 1;
            }
            if !scan.seen[n as usize] && val != 0 && val != bad {
                return Err(invalid("unreferenced allocated cluster"));
            }
        }
        if fat32 {
            let info = usize::from(word(bytes, 48));
            let backup = usize::from(word(bytes, 50));
            if info == 0
                || info >= usize::from(bpb.reserved_sectors)
                || (backup != 0
                    && (backup + info >= usize::from(bpb.reserved_sectors)
                        || bytes[backup * sec..backup * sec + sec] != bytes[..sec]))
            {
                return Err(Error::unsupported("unknown FAT32 reserved-sector layout"));
            }
            let fs = &bytes[info * sec..info * sec + sec];
            if long(fs, 0) != 0x41615252
                || long(fs, 484) != 0x61417272
                || long(fs, 508) != 0xaa550000
                || ![u32::MAX, free].contains(&long(fs, 488))
            {
                return Err(invalid("invalid FAT32 FSInfo"));
            }
            if backup != 0 {
                let second = &bytes[(backup + info) * sec..(backup + info + 1) * sec];
                if long(second, 0) == 0x41615252
                    && long(second, 484) == 0x61417272
                    && long(second, 508) == 0xaa550000
                {
                    scan.editor.fsinfo_backup = Some((
                        (info * sec + 488) as u64,
                        ((backup + info) * sec + 488) as u64,
                    ));
                }
            }
        }
        Ok(scan.editor)
    }
}

struct Scan<'a, 'b> {
    vol: &'a FatVolume<'a>,
    budget: &'b mut Budget,
    seen: Vec<bool>,
    keys: BTreeSet<String>,
    editor: FatEditor,
}
impl<'a> Scan<'a, '_> {
    fn chain(&mut self, mut n: u32) -> Result<Vec<u32>> {
        let mut result = Vec::new();
        loop {
            if n < 2
                || n as usize >= self.seen.len()
                || std::mem::replace(&mut self.seen[n as usize], true)
            {
                return Err(invalid("invalid, cyclic or shared cluster chain"));
            }
            result.push(n);
            n = self.vol.read_fat_entry(n);
            if self.vol.geometry.fat_type.is_eof(n) {
                return Ok(result);
            }
        }
    }
    fn dir(
        &mut self,
        parent: &str,
        first: u32,
        parent_cluster: u32,
        depth: u32,
        protected: bool,
    ) -> Result<()> {
        if depth > super::MAX_DIR_DEPTH {
            return Err(Error::unsupported("FAT directory depth"));
        }
        let chain = self.chain(first)?;
        let vol = self.vol;
        let parts = chain.iter().map(|&c| {
            let at = vol.geometry.cluster_to_offset(c).unwrap();
            &vol.data[at..at + vol.geometry.cluster_size]
        });
        self.parse_dir(parent, first, parent_cluster, depth, protected, parts)
    }
    fn parse_dir(
        &mut self,
        parent: &str,
        first: u32,
        parent_cluster: u32,
        depth: u32,
        protected: bool,
        parts: impl Iterator<Item = &'a [u8]>,
    ) -> Result<()> {
        let mut lfn = Vec::<&[u8]>::new();
        let mut dots = [false; 2];
        let mut tail = Vec::<Range<usize>>::new();
        let mut ended = false;
        for part in parts {
            let base = part.as_ptr() as usize - self.vol.data.as_ptr() as usize;
            for (i, s) in part.chunks_exact(32).enumerate() {
                let slot = base + i * 32;
                ended |= s[0] == 0;
                if ended {
                    if s.iter().any(|b| *b != 0) {
                        match tail.last_mut() {
                            Some(r) if r.end == slot => r.end += 32,
                            _ => tail.push(slot..slot + 32),
                        }
                    }
                    continue;
                }
                if s[0] == 0xe5 {
                    if !lfn.is_empty() {
                        return Err(invalid("orphaned long filename"));
                    }
                    continue;
                }
                if s[11] == 0xf {
                    if lfn.len() >= 20 {
                        return Err(invalid("long filename exceeds 255 units"));
                    }
                    lfn.push(s);
                    continue;
                }
                let cluster = (u32::from(word(s, 20)) << 16) | u32::from(word(s, 26));
                let size = long(s, 28) as usize;
                let directory = s[11] & 16 != 0;
                if s[11] & 8 != 0 {
                    if s[11] != 8
                        || !parent.is_empty()
                        || !lfn.is_empty()
                        || cluster != 0
                        || size != 0
                    {
                        return Err(invalid("invalid volume label"));
                    }
                    continue;
                }
                if !s[..11].is_ascii() || s[11] & 0xc0 != 0 {
                    return Err(Error::unsupported(
                        "non-ASCII FAT short name or unknown attributes",
                    ));
                }
                if s[0] == b' '
                    || (s[0] == b'.' && s[..11] != *b".          " && s[..11] != *b"..         ")
                {
                    return Err(invalid("invalid short basename"));
                }
                if s[0] != b'.'
                    && ![&s[..8], &s[8..11]].iter().all(|field| {
                        let end = field.iter().position(|b| *b == b' ').unwrap_or(field.len());
                        field[end..].iter().all(|b| *b == b' ')
                            && field[..end]
                                .iter()
                                .all(|b| b.is_ascii_graphic() && !b"\"*+,./:;<=>?[\\]|".contains(b))
                    })
                {
                    return Err(invalid("invalid FAT short name"));
                }
                let short = parse_short_name(s);
                if short == "." || short == ".." {
                    let i = usize::from(short == "..");
                    let expected = if i == 0 { first } else { parent_cluster };
                    if parent.is_empty()
                        || !directory
                        || size != 0
                        || cluster != expected
                        || !lfn.is_empty()
                        || std::mem::replace(&mut dots[i], true)
                    {
                        return Err(invalid("invalid dot directory"));
                    }
                    continue;
                }
                let name = if lfn.is_empty() {
                    short.clone()
                } else {
                    decode_lfn(&lfn, s)?
                };
                lfn.clear();
                if !valid_name(&name) || !valid_name(&short) {
                    return Err(Error::unsupported("ambiguous or unsupported FAT filename"));
                }
                let path = join(parent, &name);
                let locked = protected || s[11] & 5 != 0;
                self.record(Record {
                    name: path.clone(),
                    alias: false,
                    directory,
                    protected: locked,
                    unlockable: !protected && !directory,
                    first: cluster,
                    size,
                    slot,
                })?;
                if !short.eq_ignore_ascii_case(&name) {
                    self.record(Record {
                        name: join(parent, &short),
                        alias: true,
                        directory,
                        protected: true,
                        unlockable: false,
                        first: 0,
                        size: 0,
                        slot,
                    })?;
                }
                if directory {
                    if size != 0 {
                        return Err(invalid("nonzero directory length"));
                    }
                    if !locked {
                        self.editor
                            .directories
                            .insert(path.to_ascii_lowercase(), Vec::new());
                    }
                    self.dir(
                        &path,
                        cluster,
                        if parent.is_empty() { 0 } else { first },
                        depth + 1,
                        locked,
                    )?;
                } else if size == 0 {
                    if cluster != 0 {
                        return Err(Error::unsupported("preallocated empty FAT file"));
                    }
                } else if self.chain(cluster)?.len()
                    != size.div_ceil(self.vol.geometry.cluster_size)
                {
                    return Err(invalid("file length and allocation disagree"));
                }
            }
        }
        if !lfn.is_empty() || (!parent.is_empty() && dots != [true, true]) {
            return Err(invalid("incomplete directory"));
        }
        if let Some(stale) = self
            .editor
            .directories
            .get_mut(&parent.to_ascii_lowercase())
        {
            *stale = tail;
        }
        Ok(())
    }
    fn record(&mut self, r: Record) -> Result<()> {
        self.budget.charge(1, r.name.len(), 0)?;
        if !self.keys.insert(r.name.to_ascii_lowercase()) {
            return Err(invalid("colliding FAT name or alias"));
        }
        self.editor.entries.push(r);
        Ok(())
    }
}
fn lfn_checksum(short: &[u8]) -> u8 {
    short[..11]
        .iter()
        .fold(0u8, |c, b| c.rotate_right(1).wrapping_add(*b))
}
fn decode_lfn(slots: &[&[u8]], short: &[u8]) -> Result<String> {
    let checksum = lfn_checksum(short);
    let mut units = Vec::new();
    for (i, s) in slots.iter().rev().enumerate() {
        let seq = (i + 1) as u8 | if i + 1 == slots.len() { 0x40 } else { 0 };
        if s[0] != seq || s[12] != 0 || s[13] != checksum || word(s, 26) != 0 {
            return Err(invalid("invalid long filename slots"));
        }
        for p in [1, 3, 5, 7, 9, 14, 16, 18, 20, 22, 24, 28, 30] {
            units.push(word(s, p));
        }
    }
    let len = units.iter().position(|&u| u == 0).unwrap_or(units.len());
    if units[len.saturating_add(1).min(units.len())..]
        .iter()
        .any(|u| *u != 0xffff)
    {
        return Err(invalid("invalid long filename padding"));
    }
    String::from_utf16(&units[..len]).map_err(|_| invalid("invalid UTF-16 filename"))
}

impl ArchiveEditor for FatEditor {
    fn members(&self) -> Box<dyn Iterator<Item = MemberName<'_>> + '_> {
        Box::new(self.entries.iter().map(|r| MemberName {
            path: &r.name,
            alternate: None,
            directory: r.directory,
            lossless: !r.alias,
        }))
    }
    fn key(&self, path: &str) -> String {
        path.to_ascii_lowercase()
    }
    fn validate_add(&self, path: &str) -> Result<()> {
        let (parent, name) = path.rsplit_once('/').unwrap_or(("", path));
        if !valid_name(name) || !self.directories.contains_key(&parent.to_ascii_lowercase()) {
            return Err(Error::edit(
                EditErrorKind::InvalidPath,
                path,
                "expected an ASCII file name in an existing writable directory",
            ));
        }
        Ok(())
    }
    fn check_attributes(
        &self,
        _: &[u8],
        _: Option<usize>,
        attributes: &FileAttributes,
    ) -> Result<FileAttributes> {
        let rest = encode::check_modified(attributes, encode::dos_long)?;
        attributes.created.map(encode::dos_long).transpose()?;
        Ok(FileAttributes {
            created: None,
            dos_attributes: None,
            ..rest
        })
    }
    fn set_attributes(
        &self,
        mut archive: Vec<u8>,
        mut edits: AttributeEdits,
        budget: &mut Budget,
    ) -> Result<Vec<u8>> {
        let written = Self::open(&archive, budget)?;
        for r in written.entries.iter().filter(|r| !r.alias && !r.directory) {
            let Some(attributes) = edits.take(&written, &r.name) else {
                continue;
            };
            let slot = &mut archive[r.slot..r.slot + 32];
            if let Some(time) = attributes.modified {
                slot[22..26].copy_from_slice(&encode::dos_long(time)?);
            }
            if let Some(bits) = attributes.dos_attributes {
                slot[11] = encode::dos_bits(slot[11], bits);
            }
            // An equal time can hold more hundredths than `time` tells.
            if let Some(time) = attributes
                .created
                .filter(|time| creation_time(slot) != Some(*time))
            {
                // Units of 10 ms on top of the two-second time.
                slot[13] = (time.seconds & 1) as u8 * 100;
                slot[14..18].copy_from_slice(&encode::dos_long(time)?);
            }
        }
        edits.finish()?;
        Ok(archive)
    }
    fn can_unlock(&self, i: usize) -> bool {
        self.entries[i].unlockable
    }
    fn can_set_attributes(&self, i: usize) -> Result<()> {
        if self.can_unlock(i) {
            return Ok(());
        }
        self.can_replace(i)
    }
    fn can_delete(&self, i: usize) -> Result<()> {
        self.can_replace(i)
    }
    fn can_replace(&self, i: usize) -> Result<()> {
        let r = &self.entries[i];
        if r.protected || r.directory || r.alias {
            return Err(Error::unsupported(
                "protected file, directory or short-name alias",
            ));
        }
        Ok(())
    }
    fn validate_size(&self, _: usize, len: usize) -> Result<()> {
        u32::try_from(len)
            .map(|_| ())
            .map_err(|_| limit_error("FAT file size"))
    }
    fn member(&self, bytes: &[u8], i: usize, limit: u64) -> Result<MemberData> {
        let r = &self.entries[i];
        if r.size as u64 > limit {
            return Err(limit_error("decoded FAT file"));
        }
        let vol = FatVolume::parse(bytes)?;
        let mut result = Vec::new();
        result
            .try_reserve_exact(r.size)
            .map_err(|_| limit_error("decoded FAT file"))?;
        for part in vol.cluster_chain(r.first, r.size) {
            result.extend_from_slice(part);
        }
        Ok(MemberData::Owned(result))
    }
    fn write(
        &self,
        bytes: &[u8],
        changes: &BTreeMap<usize, Payload<'_>>,
        adds: &[(String, Vec<u8>)],
        deleted: &std::collections::BTreeSet<usize>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let mut disk = tempfile::tempfile()?;
        disk.write_all(bytes)?;
        // A new entry can overwrite the end marker and expose stale slots after it.
        let parents: BTreeSet<_> = adds
            .iter()
            .map(|(name, _)| name.rsplit_once('/').map_or("", |(parent, _)| parent))
            .map(str::to_ascii_lowercase)
            .collect();
        for range in parents
            .iter()
            .filter_map(|parent| self.directories.get(parent))
            .flatten()
        {
            disk.seek(SeekFrom::Start(range.start as u64))?;
            io::copy(&mut io::repeat(0).take(range.len() as u64), &mut disk)?;
        }
        disk.rewind()?;
        let options = fatfs::FsOptions::new().time_provider(&FixedDate);
        let fs = fatfs::FileSystem::new(&mut disk, options)?;
        {
            let root = fs.root_dir();
            for &index in deleted {
                root.remove(&self.entries[index].name)?;
            }
            // Release the old chains before any replacement needs to grow.
            for (&i, data) in changes {
                self.validate_size(i, data.len())?;
                root.open_file(&self.entries[i].name)?.truncate()?;
            }
            for (&i, data) in changes {
                let mut file = root.open_file(&self.entries[i].name)?;
                data.write_to(&mut file)?;
                file.flush()?;
            }
            // Names that serve as their own alias go first, before `fatfs` can
            // give that alias to another file.
            let (short, long): (Vec<_>, Vec<_>) = adds
                .iter()
                .partition(|(path, _)| fits_short(path.rsplit('/').next().unwrap_or_default()));
            for (name, bytes) in short.into_iter().chain(long) {
                self.validate_size(0, bytes.len())?;
                match root.open_file(name) {
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    Ok(_) => return Err(invalid("new FAT name conflicts with a short-name alias")),
                    Err(e) => return Err(e.into()),
                }
                let mut file = root.create_file(name)?;
                file.write_all(bytes)?;
                file.flush()?;
            }
        }
        fs.unmount()?;
        // Replacements keep the stored modification time and date.
        for &i in changes.keys() {
            let at = self.entries[i].slot + 22;
            disk.seek(SeekFrom::Start(at as u64))?;
            disk.write_all(&bytes[at..at + 4])?;
        }
        if let Some((source, backup)) = self.fsinfo_backup {
            let mut hints = [0u8; 8];
            disk.seek(SeekFrom::Start(source))?;
            disk.read_exact(&mut hints)?;
            disk.seek(SeekFrom::Start(backup))?;
            disk.write_all(&hints)?;
        }
        if disk.metadata()?.len() != bytes.len() as u64 {
            return Err(invalid("volume size changed"));
        }
        disk.rewind()?;
        if adds
            .iter()
            .any(|(path, _)| !fits_short(path.rsplit('/').next().unwrap_or_default()))
        {
            let mut image = Vec::new();
            image
                .try_reserve_exact(bytes.len())
                .map_err(|_| limit_error("FAT volume"))?;
            disk.read_to_end(&mut image)?;
            self.repair_aliases(&mut image, adds)?;
            out.write_all(&image)?;
        } else {
            io::copy(&mut disk, out)?;
        }
        Ok(())
    }
}
