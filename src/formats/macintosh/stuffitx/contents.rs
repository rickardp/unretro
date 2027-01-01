// The entries, forks and streams of an archive, joined by their identifiers
// (container.md 4 to 6 and 8).

use crate::compat::{Cow, FastMap, String, Vec, format};
use crate::error::Result;
use crate::formats::common::crc32::crc32;
use crate::formats::members::{Member, MemberList};

use super::bits::{BitReader, align};
use super::catalog::{Record, Records, generated_name};
use super::codecs::{self, CodecError, Method};
use super::elements::{Element, Item, Stream, algorithm, attribute, kind};
use super::filters::Filter;

pub(super) const MAX_ELEMENTS: usize = 1 << 22;
// Files and folders. Each takes a few hundred bytes, however little is stored.
pub(super) const MAX_ENTRIES: usize = if cfg!(test) { 1 << 12 } else { 1 << 20 };
pub(super) const MAX_CATALOG: usize = 256 * 1024 * 1024;
pub(super) const MAX_DEPTH: usize = 100;

pub(super) const DATA_FORK: u64 = 0;
pub(super) const RESOURCE_FORK: u64 = 1;
pub(super) const THUMBNAIL: u64 = 3;

pub(super) type Problem = Cow<'static, str>;

// A file, a folder or the archive's own record.
struct Entry {
    kind: u64,
    identifier: u64,
    parent: u64,
    // `None`: the first one.
    catalog: Option<u64>,
    record: Option<u64>,
}

struct Fork {
    entry: u64,
    kind: u64,
    stream: u64,
    index: u64,
    len: u64,
}

pub(super) struct Packed {
    #[cfg(feature = "edit")]
    pub identifier: u64,
    pub len: Option<u64>,
    pub method: Method,
    pub filter: Option<u64>,
    // Why it cannot be read, whatever it holds.
    pub refused: Option<Problem>,
    pub checked: bool,
    pub stored_checked: bool,
    pub stream: Stream,
}

impl Packed {
    pub(super) fn new(element: &Element, stream: Stream) -> Self {
        let refused = element.algorithms.iter().find_map(|&(key, value, _)| {
            Some(match (key, value) {
                (algorithm::COMPRESSION | algorithm::FILTER, _)
                | (algorithm::CHECKSUM | algorithm::STORED_CHECKSUM, 0) => return None,
                (algorithm::ENCRYPTION, cipher) => {
                    let name = match cipher {
                        0 => "AES",
                        1 => "Blowfish",
                        2 => "DES",
                        3 => "RC4",
                        _ => "unknown cipher",
                    };
                    format!("encrypted ({name})").into()
                }
                (algorithm::CHECKSUM | algorithm::STORED_CHECKSUM, value) => {
                    format!("unsupported checksum {value}").into()
                }
                _ => format!("unsupported property {key}").into(),
            })
        });
        Self {
            #[cfg(feature = "edit")]
            identifier: element.attribute(attribute::IDENTIFIER).unwrap_or(0),
            len: element.attribute(attribute::LENGTH),
            method: Method::from_key(element.algorithm(algorithm::COMPRESSION)),
            filter: element.algorithm(algorithm::FILTER),
            refused,
            checked: element.algorithm(algorithm::CHECKSUM).is_some(),
            stored_checked: element.algorithm(algorithm::STORED_CHECKSUM).is_some(),
            stream,
        }
    }

    // The unpacked stream, if all that is stored about it agrees.
    #[cfg(feature = "edit")]
    pub(super) fn unpack(
        &self,
        data: &[u8],
        limit: usize,
    ) -> core::result::Result<Vec<u8>, Problem> {
        self.unpack_counted(data, limit, &mut 0)
    }

    // `made` becomes what to charge: after an error the bytes decoded up to
    // there. It is never more than `limit`.
    fn unpack_counted(
        &self,
        data: &[u8],
        limit: usize,
        made: &mut usize,
    ) -> core::result::Result<Vec<u8>, Problem> {
        *made = 0;
        if let Some(why) = &self.refused {
            return Err(why.clone());
        }
        let len = self.len.ok_or("its length is missing")?;
        let len = usize::try_from(len)
            .ok()
            .filter(|&len| len <= limit)
            .ok_or("larger than the size limit")?;
        let filter = self.filter.map(Filter::new).transpose()?;
        let packed = self.stream.contents(data);
        if self.stored_checked && self.stream.checksum != Some(crc32(&packed)) {
            return Err("checksum mismatch".into());
        }
        let input_limit = filter
            .as_ref()
            .map_or(len, |filter| filter.input_limit(len));
        let mut unpacked = if len == 0 {
            Vec::new()
        } else {
            let decoded = codecs::decode(self.method, &packed, input_limit, made);
            // The input of a filter can be longer than its output.
            *made = len.min(*made);
            decoded.map_err(|error| match error {
                CodecError::Corrupt(why) => Problem::from(format!("damaged data ({why})")),
                CodecError::Unsupported(what) => format!("unsupported: {what}").into(),
                CodecError::Limit => "longer than its stated length".into(),
            })?
        };
        if let Some(filter) = filter {
            unpacked = filter.undo(unpacked, len)?;
        }
        if unpacked.len() != len {
            return Err("not of its stated length".into());
        }
        *made = len;
        if self.checked && self.stream.checksum != Some(crc32(&unpacked)) {
            return Err("checksum mismatch".into());
        }
        Ok(unpacked)
    }
}

#[derive(Default)]
enum Content {
    #[default]
    Absent,
    // Unpacked with this method.
    Read(Vec<u8>, Method),
    // An index into the list of problems.
    Failed(usize),
}

// Where the element of a stream starts. It is read again when it is needed, as
// an element takes a few bytes in the archive and a `Packed` over a hundred.
struct Place {
    identifier: u64,
    start: usize,
}

impl Place {
    // The stream and what its position refers to.
    fn open<'a>(&self, data: &'a [u8]) -> Option<(Packed, &'a [u8])> {
        let data = data.get(self.start..)?;
        match Item::read(data, &mut BitReader::new(data))? {
            Item::Stream(element, stream) => Some((Packed::new(&element, stream), data)),
            _ => None,
        }
    }
}

pub(super) struct Contents<'a> {
    // What the places of the streams refer to.
    data: &'a [u8],
    entries: Vec<Entry>,
    forks: Vec<Fork>,
    streams: Vec<Place>,
    catalogs: Vec<Place>,
    // Elements of a kind that is not known.
    unknown: usize,
    incomplete: Option<&'static str>,
}

impl<'a> Contents<'a> {
    // Reads elements up to the end mark.
    pub(super) fn read(data: &'a [u8], bits: &mut BitReader<'_>) -> Self {
        let mut contents = Self {
            data,
            entries: Vec::new(),
            forks: Vec::new(),
            streams: Vec::new(),
            catalogs: Vec::new(),
            unknown: 0,
            incomplete: None,
        };
        for _ in 0..MAX_ELEMENTS {
            align(bits);
            let start = usize::try_from(bits.bit_pos() / 8).unwrap_or(usize::MAX);
            let Some(item) = Item::read(data, bits) else {
                contents.incomplete = Some("the archive is cut off or damaged");
                return contents;
            };
            match item {
                Item::End => return contents,
                Item::Mark(_) => {}
                Item::Entry(_) if contents.entries.len() == MAX_ENTRIES => break,
                Item::Entry(element) => contents.entries.push(Entry {
                    kind: element.kind,
                    identifier: element.attribute(attribute::IDENTIFIER).unwrap_or(0),
                    parent: element.attribute(attribute::PARENT).unwrap_or(0),
                    catalog: element.attribute(attribute::CATALOG),
                    record: element.attribute(attribute::RECORD),
                }),
                Item::Fork(element, kind) => contents.forks.push(Fork {
                    entry: element.attribute(attribute::PARENT).unwrap_or(0),
                    kind,
                    stream: element.attribute(attribute::STREAM).unwrap_or(0),
                    index: element.attribute(attribute::INDEX).unwrap_or(0),
                    len: element.attribute(attribute::LENGTH).unwrap_or(0),
                }),
                Item::Stream(element, _) => {
                    let place = Place {
                        identifier: element.attribute(attribute::IDENTIFIER).unwrap_or(0),
                        start,
                    };
                    match element.kind {
                        kind::DATA => contents.streams.push(place),
                        kind::CATALOG => contents.catalogs.push(place),
                        kind::INDEX | kind::LOCATOR | kind::LINK => {}
                        _ => contents.unknown += 1,
                    }
                }
            }
        }
        contents.incomplete = Some("the archive has too many elements");
        contents
    }

    // Unpacks each stream once and adds the files to `list`. `cut` says why
    // `data` may end early.
    pub(super) fn deliver(
        mut self,
        list: &mut MemberList,
        cut: Option<&'static str>,
    ) -> Result<()> {
        if let Some(why) = self.incomplete {
            list.incomplete(cut.unwrap_or(why));
        }
        if self.unknown > 0 {
            list.note(|| format!("{} element(s) of an unknown kind", self.unknown));
        }
        let mut records = self.read_catalogs(list)?;
        let mut problems: Vec<Problem> = Vec::new();
        let mut files = self.read_forks(list, &mut problems)?;

        // Paths of the folders so far, by identifier.
        let mut folders: FastMap<u64, String> = FastMap::default();
        for (at, entry) in self.entries.iter().enumerate() {
            if !matches!(entry.kind, kind::FILE | kind::FOLDER) {
                continue;
            }
            let Record { name, metadata } = core::mem::take(&mut records[at]);
            let name = name.unwrap_or_else(|| generated_name(entry.identifier));
            // Folders come before their contents (4.6), so there are no cycles.
            let parent = folders.get(&entry.parent).map_or("", String::as_str);
            let path = list.join(parent, &name)?;
            if entry.parent != 0 && !folders.contains_key(&entry.parent) {
                list.note(|| format!("'{path}': its folder is not in the archive"));
            }
            if entry.kind == kind::FOLDER {
                // The contents of one too deep go to the top, like those of a
                // folder that is not there.
                if path.matches('/').count() < MAX_DEPTH {
                    list.charge(path.len())?;
                    folders
                        .entry(entry.identifier)
                        .or_insert_with(|| path.clone());
                } else {
                    list.note(|| format!("'{name}' is nested too deeply"));
                }
                list.add_directory(path);
                continue;
            }
            let [data, resource] = core::mem::take(&mut files[at]);
            let (data, data_method) = match data {
                Content::Absent => (Vec::new(), None),
                Content::Read(data, method) => (data, Some(method)),
                Content::Failed(why) => {
                    list.skip(path, &problems[why]);
                    continue;
                }
            };
            let (resource_fork, resource_method) = match resource {
                Content::Absent => (Vec::new(), None),
                Content::Read(data, method) => (data, Some(method)),
                // Nothing is left of a file without a data fork.
                Content::Failed(why) if data_method.is_none() => {
                    list.skip(path, &problems[why]);
                    continue;
                }
                Content::Failed(why) => {
                    list.note(|| format!("'{path}' (resource fork): {}", problems[why]));
                    (Vec::new(), None)
                }
            };
            let mut metadata = metadata;
            metadata.compression_method = match (data_method, resource_method) {
                (Some(data), Some(resource)) if data != resource => {
                    Some(format!("data:{}, rsrc:{}", data.name(), resource.name()))
                }
                (Some(method), _) | (None, Some(method)) => Some(method.name().into()),
                (None, None) => None,
            };
            list.add(Member {
                path,
                data,
                resource_fork,
                metadata,
            });
        }
        Ok(())
    }

    // The record of each entry (5.4).
    fn read_catalogs(&mut self, list: &mut MemberList) -> Result<Vec<Record>> {
        let mut records: Vec<Record> = Vec::new();
        records.resize_with(self.entries.len(), Record::default);
        let first = self.catalogs.first().map(|catalog| catalog.identifier);
        let mut claims: FastMap<u64, Vec<(u64, usize)>> = FastMap::default();
        for (at, entry) in self.entries.iter().enumerate() {
            let Some(catalog) = entry.catalog.or(first) else {
                continue;
            };
            let claimed = claims.entry(catalog).or_default();
            claimed.push((entry.record.unwrap_or(claimed.len() as u64), at));
        }
        for catalog in core::mem::take(&mut self.catalogs) {
            // One without claims is of no use.
            let Some(mut claimed) = claims.remove(&catalog.identifier) else {
                continue;
            };
            let Some((catalog, data)) = catalog.open(self.data) else {
                continue;
            };
            let limit = list.allowance().min(MAX_CATALOG);
            let mut made = 0;
            let unpacked = catalog.unpack_counted(data, limit, &mut made);
            list.charge(made)?;
            let data = match unpacked {
                Ok(data) => data,
                Err(why) => {
                    list.note(|| format!("names and dates cannot be read: {why}"));
                    continue;
                }
            };
            claimed.sort_unstable();
            let mut source = Records::new(&data);
            let mut number = 0;
            let mut claimed = claimed.into_iter().peekable();
            while claimed.peek().is_some() {
                let mut record = Record::default();
                let known = source.next(&mut record);
                while let Some((_, at)) = claimed.next_if(|&(index, _)| index == number) {
                    list.charge(record.name.as_ref().map_or(0, String::len))?;
                    records[at].name.clone_from(&record.name);
                    records[at].metadata = record.metadata.clone();
                }
                number += 1;
                if known.is_none() {
                    list.incomplete("the catalog is damaged or of an unknown kind");
                    break;
                }
            }
        }
        for (record, entry) in records.iter().zip(&self.entries) {
            if record.name.is_none() && entry.kind != kind::ARCHIVE_RECORD {
                list.note(|| format!("entry {} has no known name", entry.identifier));
            }
        }
        Ok(records)
    }

    // The data and resource forks of each entry (5.2).
    fn read_forks(
        &mut self,
        list: &mut MemberList,
        problems: &mut Vec<Problem>,
    ) -> Result<Vec<[Content; 2]>> {
        let mut files: Vec<[Content; 2]> = Vec::new();
        files.resize_with(self.entries.len(), Default::default);
        let mut owners: FastMap<u64, usize> = FastMap::default();
        for (at, entry) in self.entries.iter().enumerate() {
            if entry.kind == kind::ARCHIVE_RECORD {
                continue;
            }
            let owner = *owners.entry(entry.identifier).or_insert(at);
            if owner != at {
                list.note(|| format!("identifier {} is used twice", entry.identifier));
            }
        }

        problems.push("its data is not in the archive".into());
        let mut unknown = 0;
        // Which contents a fork is for, along with its place in a stream.
        let mut slots = Vec::with_capacity(self.forks.len());
        for fork in core::mem::take(&mut self.forks) {
            let part = match fork.kind {
                DATA_FORK => Some(0),
                RESOURCE_FORK => Some(1),
                THUMBNAIL => None,
                _ => {
                    unknown += 1;
                    None
                }
            };
            let target = part.and_then(|part| {
                let at = *owners.get(&fork.entry)?;
                let content = &mut files[at][part];
                if self.entries[at].kind != kind::FILE || !matches!(content, Content::Absent) {
                    return None;
                }
                *content = Content::Failed(0);
                Some((at, part))
            });
            if part.is_some() && target.is_none() {
                list.note(|| format!("a fork does not belong to any file ({})", fork.entry));
            }
            slots.push((fork.stream, fork.index, fork.len, target));
        }
        if unknown > 0 {
            list.note(|| format!("{unknown} fork(s) of an unknown kind"));
        }
        slots.sort_by_key(|&(stream, index, ..)| (stream, index));

        // Of streams with the same identifier the first one counts.
        let mut seen: FastMap<u64, ()> = FastMap::default();
        for stream in core::mem::take(&mut self.streams) {
            let first = slots.partition_point(|slot| slot.0 < stream.identifier);
            let wanted = &slots[first..];
            let count = wanted.partition_point(|slot| slot.0 == stream.identifier);
            let wanted = &wanted[..count];
            if count == 0 || seen.insert(stream.identifier, ()).is_some() {
                continue;
            }
            if wanted.iter().all(|slot| slot.3.is_none()) {
                continue;
            }
            let Some((stream, data)) = stream.open(self.data) else {
                continue;
            };
            let mut made = 0;
            let unpacked = forks_fit(&stream, wanted)
                .and_then(|()| stream.unpack_counted(data, list.allowance(), &mut made));
            list.charge(made)?;
            match unpacked {
                Ok(data) => {
                    let method = stream.method;
                    hand_out(data, wanted, list, |(at, part), data| {
                        files[at][part] = Content::Read(data, method);
                    })?;
                }
                Err(why) => {
                    for (at, part) in wanted.iter().filter_map(|slot| slot.3) {
                        files[at][part] = Content::Failed(problems.len());
                    }
                    problems.push(why);
                }
            }
        }
        Ok(files)
    }
}

// Stream, index and length of a fork, and the file and its part it is for.
type Slot = (u64, u64, u64, Option<(usize, usize)>);

// The forks fill the stream in the order of their indices. Those with the same
// index share their contents. An empty file has no fork but leaves its index out.
fn forks_fit(stream: &Packed, slots: &[Slot]) -> core::result::Result<(), Problem> {
    let mut total = Some(0u64);
    let mut last = None;
    for &(_, index, len, _) in slots {
        match last {
            Some((same, other)) if same == index => {
                if other != len {
                    return Err("two of its files claim the same data".into());
                }
            }
            _ => total = total.and_then(|total| total.checked_add(len)),
        }
        last = Some((index, len));
    }
    if total != stream.len {
        return Err("the lengths of the forks do not add up".into());
    }
    Ok(())
}

// Cuts `data` into forks that passed `forks_fit`.
fn hand_out(
    data: Vec<u8>,
    slots: &[Slot],
    list: &mut MemberList,
    mut deliver: impl FnMut((usize, usize), Vec<u8>),
) -> Result<()> {
    if let [(.., Some(target))] = *slots {
        deliver(target, data);
        return Ok(());
    }
    let mut rest = &data[..];
    for forks in slots.chunk_by(|a, b| a.1 == b.1) {
        // Fits, as the lengths add up to that of the data.
        let (fork, behind) = rest.split_at(forks[0].2 as usize);
        rest = behind;
        for (number, target) in forks.iter().filter_map(|slot| slot.3).enumerate() {
            if number > 0 {
                list.charge(fork.len())?;
            }
            deliver(target, fork.to_vec());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::tests::Writer;
    use super::*;

    #[test]
    fn unused_streams_take_little_memory() {
        const COUNT: usize = 1000;
        let mut writer = Writer::default();
        for kind in [kind::DATA, kind::CATALOG] {
            for _ in 0..COUNT {
                writer.element(kind, &[], &[]);
                writer.stream(b"");
                writer.stream(b"");
            }
        }
        writer.element(kind::END, &[], &[]);
        let contents = Contents::read(&writer.bytes, &mut BitReader::new(&writer.bytes));
        assert_eq!(contents.incomplete, None);
        for list in [&contents.streams, &contents.catalogs] {
            assert_eq!(list.len(), COUNT);
            assert!(size_of_val(&list[..]) <= 8 * writer.bytes.len() / 2);
        }
    }
}
