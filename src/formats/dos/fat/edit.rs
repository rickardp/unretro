use super::{
    Bpb, FatType, FatVolume, MAX_LFN_SLOTS, VolumeGeometry, creation_time, is_fat_boot_sector,
    parse_short_name,
};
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
    fs::File,
    io::{self, Read, Seek, SeekFrom, Write},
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
    // Its slots, from the first one of the long name to the short one.
    start: usize,
    slot: usize,
}
struct Directory {
    // Zero for the fixed root of FAT12 and FAT16.
    first: u32,
    writable: bool,
}
pub(crate) struct FatEditor {
    entries: Vec<Record>,
    // By lowercase path; the root is the empty one.
    directories: BTreeMap<String, Directory>,
    fsinfo_backup: Option<(u64, u64)>,
    // Counts the folders that a commit creates.
    budget: Budget,
}
// Edits must not depend on the clock. New entries get the earliest FAT date.
const FIRST_DATE: u16 = 0x21;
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
// The short name of a name that `fits_short`.
fn own_short(name: &str) -> [u8; 11] {
    let (base, ext) = name.split_once('.').unwrap_or((name, ""));
    let mut raw = [b' '; 11];
    raw[..base.len()].copy_from_slice(base.as_bytes());
    raw[8..8 + ext.len()].copy_from_slice(ext.as_bytes());
    raw.make_ascii_uppercase();
    raw
}
// Short names for names that do not fit: `BASE~n.EXT`.
struct Aliases {
    // Lowercase long and short names in use.
    taken: BTreeSet<String>,
    // The next number to try, by the letters that the alias keeps and the digits.
    next: BTreeMap<(String, String, usize), u32>,
}
impl Aliases {
    fn numbered(&mut self, name: &str) -> Result<[u8; 11]> {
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
        let (base, ext) = (field(base, 6), field(ext, 3));
        for digits in 1..=6 {
            let base = &base[..base.len().min(7 - digits)];
            let end = 10u32.pow(digits as u32);
            let key = (base.to_owned(), ext.clone(), digits);
            let next = self.next.entry(key).or_insert(end / 10);
            while *next < end {
                let base = format!("{base}~{next}");
                *next += 1;
                let mut raw = [b' '; 11];
                raw[..base.len()].copy_from_slice(base.as_bytes());
                raw[8..8 + ext.len()].copy_from_slice(ext.as_bytes());
                if self.taken.insert(parse_short_name(&raw)) {
                    return Ok(raw);
                }
            }
        }
        Err(Error::unsupported("no free FAT short name"))
    }
}
// Offsets of the long-name characters in a slot.
const LFN_UNITS: [usize; 13] = [1, 3, 5, 7, 9, 14, 16, 18, 20, 22, 24, 28, 30];
fn long_slots(name: &str, short: &[u8; 11]) -> Vec<[u8; 32]> {
    let parts = name.as_bytes().chunks(LFN_UNITS.len());
    let count = parts.len();
    let mut slots = Vec::with_capacity(count + 1);
    for (i, part) in parts.enumerate().rev() {
        let mut slot = [0; 32];
        slot[0] = (i + 1) as u8 | if i + 1 == count { 0x40 } else { 0 };
        slot[11] = 0xf;
        slot[13] = lfn_checksum(short);
        for (unit, at) in LFN_UNITS.into_iter().enumerate() {
            let value = match part.get(unit) {
                Some(&b) => u16::from(b),
                None if unit == part.len() => 0,
                None => 0xffff,
            };
            slot[at..at + 2].copy_from_slice(&value.to_le_bytes());
        }
        slots.push(slot);
    }
    slots
}
// An empty file.
fn short_slot(short: &[u8; 11]) -> [u8; 32] {
    let mut slot = [0; 32];
    slot[..11].copy_from_slice(short);
    for at in [16, 18, 24] {
        slot[at..at + 2].copy_from_slice(&FIRST_DATE.to_le_bytes());
    }
    slot
}
fn set_cluster(slot: &mut [u8; 32], cluster: u32) {
    let cluster = cluster.to_le_bytes();
    slot[20..22].copy_from_slice(&cluster[2..]);
    slot[26..28].copy_from_slice(&cluster[..2]);
}
fn folder_slot(short: &[u8; 11], cluster: u32) -> [u8; 32] {
    let mut slot = short_slot(short);
    slot[11] = 0x10;
    set_cluster(&mut slot, cluster);
    slot
}

fn read_at(disk: &mut File, at: usize, len: usize) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    data.try_reserve_exact(len)
        .map_err(|_| limit_error("FAT tables"))?;
    data.resize(len, 0);
    disk.seek(SeekFrom::Start(at as u64))?;
    disk.read_exact(&mut data)?;
    Ok(data)
}
fn write_at(disk: &mut File, at: usize, data: &[u8]) -> io::Result<()> {
    disk.seek(SeekFrom::Start(at as u64))?;
    disk.write_all(data)
}
fn full(reason: &str) -> Error {
    io::Error::new(io::ErrorKind::StorageFull, reason).into()
}

// The slots of a directory that gets new entries.
struct Slots {
    // None for the fixed root of FAT12 and FAT16.
    clusters: Vec<u32>,
    data: Vec<u8>,
    // By length of an entry: no free run that fits it starts before this slot.
    search: [usize; MAX_LFN_SLOTS + 2],
}
// More would exceed the 2 MiB that FAT allows a directory.
const MAX_DIR_SLOTS: usize = 65_536;

// The allocation tables of a volume on disk that is being edited.
struct Tables<'a> {
    disk: &'a mut File,
    geometry: VolumeGeometry,
    // The volume up to the end of the first FAT.
    head: Vec<u8>,
    fats: usize,
    // Where to look for a free cluster first.
    next: u32,
    // The free count in the FAT32 FSInfo sector, followed by the hint.
    fsinfo: Option<usize>,
}
impl<'a> Tables<'a> {
    // `boot` starts with the boot sector.
    fn new(disk: &'a mut File, boot: &[u8]) -> Result<Self> {
        let bpb = Bpb::parse(boot).ok_or_else(|| invalid("invalid BPB"))?;
        let sector = usize::from(bpb.bytes_per_sector);
        let geometry = FatVolume::parse(boot)?.geometry;
        let fat_size = bpb.sectors_per_fat() as usize * sector;
        let head = read_at(disk, 0, geometry.fat_offset + fat_size)?;
        let fsinfo = (geometry.fat_type == FatType::Fat32)
            .then(|| usize::from(word(boot, 48)) * sector + 488);
        Ok(Self {
            disk,
            fats: usize::from(bpb.num_fats),
            next: fsinfo.map_or(2, |at| long(&head, at + 4)),
            fsinfo,
            geometry,
            head,
        })
    }
    // Store the FATs and the FSInfo sector.
    fn finish(self) -> Result<()> {
        write_at(self.disk, 0, &self.head)?;
        let fat = &self.head[self.geometry.fat_offset..];
        for copy in 1..self.fats {
            write_at(self.disk, self.geometry.fat_offset + copy * fat.len(), fat)?;
        }
        Ok(())
    }
    fn set_fat_entry(&mut self, cluster: u32, value: u32) {
        let cluster = cluster as usize;
        let fat = &mut self.head[self.geometry.fat_offset..];
        match self.geometry.fat_type {
            FatType::Fat12 => {
                let at = cluster * 3 / 2;
                let (old, value) = (word(fat, at), value as u16 & 0xfff);
                let new = if cluster % 2 == 0 {
                    (old & 0xf000) | value
                } else {
                    (old & 0xf) | (value << 4)
                };
                fat[at..at + 2].copy_from_slice(&new.to_le_bytes());
            }
            FatType::Fat16 => {
                fat[cluster * 2..][..2].copy_from_slice(&(value as u16).to_le_bytes());
            }
            FatType::Fat32 => {
                let at = cluster * 4;
                // The top four bits are reserved.
                let new = (long(fat, at) & 0xf000_0000) | (value & 0x0fff_ffff);
                fat[at..at + 4].copy_from_slice(&new.to_le_bytes());
            }
        }
    }
    fn fat_entry(&self, cluster: u32) -> Result<u32> {
        Ok(FatVolume::parse(&self.head)?.read_fat_entry(cluster))
    }
    // Free the chain that starts at `cluster`; zero is the empty one.
    fn release(&mut self, mut cluster: u32) -> Result<()> {
        while cluster != 0 && !self.geometry.fat_type.is_eof(cluster) {
            let next = self.fat_entry(cluster)?;
            self.set_fat_entry(cluster, 0);
            if let Some(at) = self.fsinfo {
                let free = long(&self.head, at);
                if free != u32::MAX {
                    self.head[at..at + 4].copy_from_slice(&(free + 1).to_le_bytes());
                }
            }
            cluster = next;
        }
        Ok(())
    }
    // Take a free cluster and append it to the chain that ends at `last`, if any.
    fn allocate(&mut self, last: Option<u32>) -> Result<u32> {
        let volume = FatVolume::parse(&self.head)?;
        let end = self.geometry.total_data_clusters + 2;
        let start = Some(self.next).filter(|n| (2..end).contains(n));
        let start = start.unwrap_or(2);
        let cluster = (start..end)
            .chain(2..start)
            .find(|&n| volume.read_fat_entry(n) == 0)
            .ok_or_else(|| full("FAT volume is full"))?;
        self.set_fat_entry(cluster, u32::MAX);
        if let Some(last) = last {
            self.set_fat_entry(last, cluster);
        }
        self.next = cluster + 1;
        if let Some(at) = self.fsinfo {
            let free = long(&self.head, at);
            if free != u32::MAX {
                self.head[at..at + 4].copy_from_slice(&(free - 1).to_le_bytes());
            }
            self.head[at + 4..at + 8].copy_from_slice(&self.next.to_le_bytes());
        }
        Ok(cluster)
    }
    fn write_cluster(&mut self, cluster: u32, data: &[u8]) -> Result<()> {
        let at = self.geometry.cluster_to_offset(cluster).unwrap();
        Ok(write_at(self.disk, at, data)?)
    }
    // Store the contents of a file and return its first cluster.
    fn store(&mut self, data: &Payload<'_>) -> Result<u32> {
        let mut first = 0;
        let mut last = None;
        let size = self.geometry.cluster_size;
        for at in (0..data.len()).step_by(size) {
            let part = data.part(at..data.len().min(at + size));
            let cluster = self.allocate(last)?;
            self.write_cluster(cluster, &part.bytes()?)?;
            if last.replace(cluster).is_none() {
                first = cluster;
            }
        }
        Ok(first)
    }
    // Store the contents of the file whose short slot is at `at`.
    fn store_file(&mut self, at: usize, mut slot: [u8; 32], data: &Payload<'_>) -> Result<()> {
        set_cluster(&mut slot, self.store(data)?);
        slot[28..].copy_from_slice(&(data.len() as u32).to_le_bytes());
        Ok(write_at(self.disk, at, &slot)?)
    }
    fn load(&mut self, first: u32) -> Result<Slots> {
        let g = &self.geometry;
        let mut clusters = Vec::new();
        let mut data = Vec::new();
        if first == 0 {
            let len = usize::from(g.root_entry_count) * 32;
            data = read_at(self.disk, g.root_dir_offset, len)?;
        } else {
            let volume = FatVolume::parse(&self.head)?;
            let mut cluster = first;
            while !g.fat_type.is_eof(cluster) {
                let at = g.cluster_to_offset(cluster).unwrap();
                data.extend(read_at(self.disk, at, g.cluster_size)?);
                clusters.push(cluster);
                cluster = volume.read_fat_entry(cluster);
            }
        }
        // A new entry can overwrite the end marker and expose what follows.
        if let Some(end) = data.chunks_exact(32).position(|slot| slot[0] == 0) {
            data[end * 32..].fill(0);
        }
        Ok(Slots {
            clusters,
            data,
            search: [0; MAX_LFN_SLOTS + 2],
        })
    }
    fn save(&mut self, slots: &Slots) -> Result<()> {
        if slots.clusters.is_empty() {
            write_at(self.disk, self.geometry.root_dir_offset, &slots.data)?;
        }
        let parts = slots.data.chunks(self.geometry.cluster_size);
        for (&cluster, part) in slots.clusters.iter().zip(parts) {
            self.write_cluster(cluster, part)?;
        }
        Ok(())
    }
    // Put `entry` in the first free run that fits it. Returns where its last
    // slot is on disk.
    fn insert(&mut self, slots: &mut Slots, entry: &[[u8; 32]]) -> Result<usize> {
        let count = slots.data.len() / 32;
        let mut at = slots.search[entry.len()];
        let mut run = 0;
        while run < entry.len() && at < count {
            run = match slots.data[at * 32] {
                0 | 0xe5 => run + 1,
                _ => 0,
            };
            at += 1;
        }
        let start = at - run;
        let end = start + entry.len();
        slots.search[entry.len()] = end;
        if slots.clusters.is_empty() && end > count {
            return Err(full("FAT root directory is full"));
        }
        if end > MAX_DIR_SLOTS {
            return Err(full("FAT directory is full"));
        }
        let size = self.geometry.cluster_size;
        while slots.data.len() < end * 32 {
            let cluster = self.allocate(slots.clusters.last().copied())?;
            slots.clusters.push(cluster);
            slots.data.resize(slots.data.len() + size, 0);
        }
        slots.data[start * 32..end * 32].copy_from_slice(entry.as_flattened());
        let last = (end - 1) * 32;
        Ok(match slots.clusters.get(last / size) {
            Some(&cluster) => self.geometry.cluster_to_offset(cluster).unwrap() + last % size,
            None => self.geometry.root_dir_offset + last,
        })
    }
}
impl FatVolume<'_> {
    // Where the slots of an entry are. They can continue in another cluster.
    fn entry_slots(&self, r: &Record) -> impl Iterator<Item = usize> {
        let (base, size) = (self.geometry.data_region_offset, self.geometry.cluster_size);
        std::iter::successors(Some(r.start), move |&at| {
            let next = at + 32;
            if at == r.slot {
                None
            } else if next > base && (next - base) % size == 0 {
                let cluster = ((at - base) / size) as u32 + 2;
                self.geometry
                    .cluster_to_offset(self.read_fat_entry(cluster))
            } else {
                Some(next)
            }
        })
    }
}
// Lowercase long and short names in a directory.
fn used_names(slots: &[u8]) -> Result<BTreeSet<String>> {
    let mut names = BTreeSet::new();
    let mut long = Vec::new();
    for slot in slots.chunks_exact(32) {
        match slot[0] {
            0 => break,
            0xe5 => continue,
            _ if slot[11] == 0xf => {
                long.push(slot);
                continue;
            }
            _ => {}
        }
        if !long.is_empty() {
            names.insert(decode_lfn(&long, slot)?.to_ascii_lowercase());
            long.clear();
        }
        if slot[11] & 8 == 0 {
            names.insert(parse_short_name(slot));
        }
    }
    Ok(names)
}

impl FatEditor {
    // Delete and replace files by where their slots are in `bytes`, the volume
    // before the edit. Looking up paths would read a folder again for each one.
    fn change_entries(
        &self,
        disk: &mut File,
        bytes: &[u8],
        changes: &BTreeMap<usize, Payload<'_>>,
        deleted: &BTreeSet<usize>,
    ) -> Result<()> {
        let volume = FatVolume::parse(bytes)?;
        let mut tables = Tables::new(disk, bytes)?;
        for &i in deleted {
            let r = &self.entries[i];
            for at in volume.entry_slots(r) {
                write_at(tables.disk, at, &[0xe5])?;
            }
            tables.release(r.first)?;
        }
        // Release the old chains before any replacement needs to grow.
        for (&i, data) in changes {
            self.validate_size(i, data.len())?;
            tables.release(self.entries[i].first)?;
        }
        for (&i, data) in changes {
            // Replacements keep the stored times.
            let at = self.entries[i].slot;
            let slot = bytes[at..at + 32].try_into().unwrap();
            tables.store_file(at, slot, data)?;
        }
        tables.finish()
    }
    // The deepest stored directory above `path`, and the rest of the path.
    fn split_stored<'p>(&self, path: &'p str) -> (&'p str, &'p str) {
        path.rmatch_indices('/')
            .map(|(i, _)| (&path[..i], &path[i + 1..]))
            .find(|(dir, _)| self.directories.contains_key(&dir.to_ascii_lowercase()))
            .unwrap_or(("", path))
    }
    // Store `adds`, along with the folders they need.
    fn add_entries(&self, disk: &mut File, boot: &[u8], adds: &[(String, Vec<u8>)]) -> Result<()> {
        let mut budget = self.budget.child();
        // Each name with the index of its file, or none for a folder. By
        // lowercase parent, which sorts each folder before its contents.
        let mut new = BTreeMap::<String, Vec<(&str, Option<usize>)>>::new();
        let mut folders = BTreeSet::new();
        for (i, (path, data)) in adds.iter().enumerate() {
            self.validate_size(0, data.len())?;
            let (stored, rest) = self.split_stored(path);
            let mut parent = stored.to_ascii_lowercase();
            let staged_folder = rest.ends_with('/');
            let mut parts = rest.trim_end_matches('/').split('/').peekable();
            while let Some(name) = parts.next() {
                let key = join(&parent, &name.to_ascii_lowercase());
                let last = parts.peek().is_none();
                let file = (last && !staged_folder).then_some(i);
                if file.is_some() || folders.insert(key.clone()) {
                    // The transaction counts what is staged on its own.
                    if !last {
                        budget.charge(1, key.len(), 0)?;
                    }
                    new.entry(parent).or_default().push((name, file));
                }
                parent = key;
            }
        }
        let mut created = BTreeMap::<String, u32>::new();
        let mut tables = Tables::new(disk, boot)?;
        // Where the short slot of each file is on disk, and what it holds.
        let mut files = vec![(0, [0; 32]); adds.len()];
        for (parent, names) in &new {
            let first = match self.directories.get(parent) {
                Some(stored) => stored.first,
                None => created[parent],
            };
            let mut slots = tables.load(first)?;
            let mut taken = used_names(&slots.data)?;
            // Aliases must avoid all names of this commit.
            for (name, _) in names {
                if !taken.insert(name.to_ascii_lowercase()) {
                    return Err(invalid("new FAT name conflicts with a short-name alias"));
                }
            }
            let mut aliases = Aliases {
                taken,
                next: BTreeMap::new(),
            };
            for &(name, file) in names {
                let short = if fits_short(name) {
                    own_short(name)
                } else {
                    aliases.numbered(name)?
                };
                let mut entry = long_slots(name, &short);
                if let Some(i) = file {
                    let slot = short_slot(&short);
                    entry.push(slot);
                    files[i] = (tables.insert(&mut slots, &entry)?, slot);
                    continue;
                }
                let cluster = tables.allocate(None)?;
                entry.push(folder_slot(&short, cluster));
                tables.insert(&mut slots, &entry)?;
                // The root counts as cluster 0, also where it has a number.
                let above = if parent.is_empty() { 0 } else { first };
                let mut dots = vec![0; tables.geometry.cluster_size];
                dots[..32].copy_from_slice(&folder_slot(b".          ", cluster));
                dots[32..64].copy_from_slice(&folder_slot(b"..         ", above));
                tables.write_cluster(cluster, &dots)?;
                created.insert(join(parent, &name.to_ascii_lowercase()), cluster);
            }
            tables.save(&slots)?;
        }
        for ((_, data), (at, slot)) in adds.iter().zip(files) {
            if !data.is_empty() {
                tables.store_file(at, slot, &Payload::Slice(data))?;
            }
        }
        tables.finish()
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
        if bpb.total_sectors_16 != 0 && (bpb.total_sectors_32 != 0 || g.fat_type == FatType::Fat32)
        {
            return Err(invalid("ambiguous volume length"));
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
        let root = Directory {
            first: if fat32 { g.root_cluster } else { 0 },
            writable: true,
        };
        let mut scan = Scan {
            vol: &volume,
            seen: vec![false; g.total_data_clusters as usize + 2],
            keys: BTreeSet::new(),
            editor: Self {
                entries: Vec::new(),
                directories: BTreeMap::from([(String::new(), root)]),
                fsinfo_backup: None,
                budget: budget.child(),
            },
            budget,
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
        let mut start = 0;
        let mut dots = [false; 2];
        'parts: for part in parts {
            let base = part.as_ptr() as usize - self.vol.data.as_ptr() as usize;
            for (i, s) in part.chunks_exact(32).enumerate() {
                let slot = base + i * 32;
                if s[0] == 0 {
                    break 'parts;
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
                    if lfn.is_empty() {
                        start = slot;
                    }
                    lfn.push(s);
                    continue;
                }
                if lfn.is_empty() {
                    start = slot;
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
                    start,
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
                        start,
                        slot,
                    })?;
                }
                if directory {
                    if size != 0 {
                        return Err(invalid("nonzero directory length"));
                    }
                    self.editor.directories.insert(
                        path.to_ascii_lowercase(),
                        Directory {
                            first: cluster,
                            writable: !locked,
                        },
                    );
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
        for p in LFN_UNITS {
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
        let fail = |reason: &str| Err(Error::edit(EditErrorKind::InvalidPath, path, reason));
        let depth = path.matches('/').count();
        let most = super::MAX_DIR_DEPTH as usize;
        if depth > most {
            return fail("folders are nested too deeply");
        }
        let (stored, rest) = self.split_stored(path);
        if !rest.split('/').all(valid_name) {
            return fail("expected ASCII names of up to 255 characters that FAT can store");
        }
        if !self.directories[&stored.to_ascii_lowercase()].writable {
            return fail("the folder is read-only or a system folder");
        }
        // Readers skip a folder at the deepest level.
        if rest.contains('/') && depth == most {
            return fail("folders are nested too deeply");
        }
        Ok(())
    }
    fn validate_add_directory(&self, path: &str) -> Result<()> {
        // Readers skip a folder at the deepest level.
        if path.matches('/').count() + 1 >= super::MAX_DIR_DEPTH as usize {
            return Err(Error::edit(
                EditErrorKind::InvalidPath,
                path,
                "folders are nested too deeply",
            ));
        }
        Ok(())
    }
    fn can_delete_directory(&self, i: usize) -> Result<()> {
        if self.entries[i].protected {
            return Err(Error::unsupported("read-only or system folder"));
        }
        Ok(())
    }
    // The short-name alias goes with its entry.
    fn delete_covers(&self, i: usize) -> Option<usize> {
        self.entries.get(i + 1)?.alias.then_some(i + 1)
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
        deleted: &BTreeSet<usize>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let mut disk = tempfile::tempfile()?;
        disk.write_all(bytes)?;
        if !changes.is_empty() || !deleted.is_empty() {
            self.change_entries(&mut disk, bytes, changes, deleted)?;
        }
        if !adds.is_empty() {
            self.add_entries(&mut disk, bytes, adds)?;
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
        io::copy(&mut disk, out)?;
        Ok(())
    }
}
