// The header as an editor needs it: with everything that is stored about each
// entry, and refused if something in it would be lost.

use super::super::encode::{Encoded, Graph};
use super::*;
use crate::error::{Error, Result};
use crate::formats::common::crc32::crc32;

const ACCESSED: u64 = 0x13;
const START_POSITIONS: u64 = 0x18;
const PADDING: u64 = 0x19;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in super::super) enum Kind {
    // Has a part of a folder.
    Data,
    EmptyFile,
    Directory,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(in super::super) struct Record {
    pub(in super::super) name: String,
    // The name as stored, if `name` is not the same.
    raw_name: Option<Vec<u8>>,
    pub(in super::super) kind: Kind,
    pub(in super::super) is_anti: bool,
    // Folder and place in its output.
    pub(in super::super) place: Option<(usize, u64)>,
    pub(in super::super) size: u64,
    pub(in super::super) digest: Option<u32>,
    pub(in super::super) created: Option<u64>,
    accessed: Option<u64>,
    pub(in super::super) modified: Option<u64>,
    pub(in super::super) start: Option<u64>,
    pub(in super::super) attributes: Option<u32>,
}

impl Record {
    pub(in super::super) fn new(name: &str, kind: Kind, attributes: Option<u32>) -> Self {
        Self {
            name: String::from(name),
            raw_name: None,
            kind,
            is_anti: false,
            place: None,
            size: 0,
            digest: None,
            created: None,
            accessed: None,
            modified: None,
            start: None,
            attributes,
        }
    }

    pub(in super::super) fn has_exact_name(&self) -> bool {
        self.raw_name.is_none()
    }

    // The value of a property of 8 bytes.
    fn number(&self, id: u64) -> Option<u64> {
        match id {
            CREATED => self.created,
            ACCESSED => self.accessed,
            MODIFIED => self.modified,
            START_POSITIONS => self.start,
            _ => None,
        }
    }

    fn has(&self, id: u64) -> bool {
        if id == ATTRIBUTES {
            self.attributes.is_some()
        } else {
            self.number(id).is_some()
        }
    }

    // The mode, if it was made on Unix.
    pub(in super::super) fn mode(&self) -> Option<u32> {
        let attributes = self.attributes?;
        (attributes & 0x8000 != 0).then_some(attributes >> 16)
    }
}

fn unsupported(why: &str) -> Error {
    Error::unsupported(format!("editing a 7z archive {why}"))
}

#[derive(Default)]
pub(in super::super) struct Header {
    pub(in super::super) streams: Streams,
    pub(in super::super) records: Vec<Record>,
    pub(in super::super) additional: Streams,
    // Properties whose data is in an additional stream, by its number.
    pub(in super::super) elsewhere: Vec<(usize, u64)>,
}

// A header without its first byte.
pub(in super::super) fn read(
    mut reader: Reader<'_>,
    area: Area,
    memory: &mut Memory,
    unpack: &mut Unpack<'_>,
) -> Result<Header> {
    let malformed = super::super::malformed;
    let mut id = reader.number().map_err(malformed)?;
    if id == ARCHIVE_PROPERTIES {
        if reader.number().map_err(malformed)? != END {
            return Err(unsupported("with properties of its own"));
        }
        id = reader.number().map_err(malformed)?;
    }
    let mut additional = Streams::default();
    let mut external = Vec::new();
    if id == ADDITIONAL_STREAMS {
        (additional, external) =
            read_additional(&mut reader, area, memory, unpack).map_err(malformed)?;
        let digests = additional.parts.iter().map(|part| part.1);
        let is_damaged = |(data, digest): (&Vec<u8>, Option<u32>)| {
            digest.is_some_and(|digest| digest != crc32(data))
        };
        if reader.has_skipped() || additional.folders.iter().any(|it| it.parts != 1) {
            return Err(unsupported(
                "whose additional streams are described in an unknown way",
            ));
        }
        if external.iter().zip(digests).any(is_damaged) {
            return Err(malformed("fails its CRC check"));
        }
        id = reader.number().map_err(malformed)?;
    }
    let mut reader = reader;
    let mut streams = Streams::default();
    if id == MAIN_STREAMS {
        streams = Streams::read(&mut reader, area, &external, memory).map_err(malformed)?;
        if reader.has_skipped() {
            return Err(unsupported("with unknown properties"));
        }
        id = reader.number().map_err(malformed)?;
    }
    let mut records = Vec::new();
    let mut elsewhere = Vec::new();
    if id == FILES {
        (records, elsewhere) = read_records(&mut reader, &streams, &external, memory)?;
        id = reader.number().map_err(malformed)?;
    } else if !streams.parts.is_empty() {
        return Err(unsupported("without a file list"));
    }
    if id != END {
        return Err(malformed("has an unknown part"));
    }
    if reader.left() > 0 {
        return Err(unsupported("with data after its header"));
    }
    let is_used = |index| {
        streams.stream == Some(index) || elsewhere.iter().any(|&(stream, _)| stream == index)
    };
    if !(0..external.len()).all(is_used) {
        return Err(unsupported("with an additional stream of unknown use"));
    }
    elsewhere.sort_unstable();
    Ok(Header {
        streams,
        records,
        additional,
        elsewhere,
    })
}

// Records, and the properties that additional streams hold.
type Listed = (Vec<Record>, Vec<(usize, u64)>);

fn read_records<'a>(
    reader: &mut Reader<'a>,
    streams: &Streams,
    external: &'a External,
    memory: &mut Memory,
) -> Result<Listed> {
    let malformed = super::super::malformed;
    let count = reader.number().map_err(malformed)?;
    let count = usize::try_from(count).map_err(|_| malformed(TOO_MANY))?;
    let mut properties = [None; PADDING as usize];
    loop {
        let id = reader.number().map_err(malformed)?;
        if id == END {
            break;
        }
        let data = reader.sized().map_err(malformed)?;
        match id {
            PADDING if data.iter().all(|&byte| byte == 0) => {}
            EMPTY_STREAMS | EMPTY_FILES | ANTI_ITEMS | NAMES | CREATED | ACCESSED | MODIFIED
            | ATTRIBUTES | START_POSITIONS => {
                if properties[id as usize].replace(data).is_some() {
                    return Err(unsupported("with repeated properties"));
                }
            }
            _ => return Err(unsupported("with unknown properties")),
        }
    }
    if count > 0 && properties[NAMES as usize].is_none() {
        return Err(unsupported("without file names"));
    }
    parse_records(&properties, count, streams, external, memory).map_err(malformed)
}

fn parse_records<'a>(
    properties: &[Option<&'a [u8]>],
    count: usize,
    streams: &Streams,
    external: &'a External,
    memory: &mut Memory,
) -> Parsed<Listed> {
    let property = |id: u64| properties[id as usize];
    let bits = |id: u64, count: usize| match property(id) {
        Some(data) if data.len() == count.div_ceil(8) => Ok(Some(Bits(data))),
        Some(_) => Err("has a property of the wrong size"),
        None => Ok(None),
    };
    let empty = bits(EMPTY_STREAMS, count)?;
    let empty_count = empty.as_ref().map_or(0, |bits| bits.ones(count));
    // This also bounds the count.
    if count - empty_count != streams.parts.len() {
        return Err("has more or fewer files than contents");
    }
    let empty_files = bits(EMPTY_FILES, empty_count)?;
    let anti = bits(ANTI_ITEMS, empty_count)?;
    let is_set = |bits: &Option<Bits<'_>>, index| bits.as_ref().is_some_and(|b| b.get(index));
    let mut elsewhere = Vec::new();
    let mut column = |id, width| {
        let column = property(id)
            .map(|data| Column::new(data, count, width, external))
            .transpose()?;
        let stream = column.as_ref().and_then(|column| column.values.stream);
        elsewhere.extend(stream.map(|stream| (stream, id)));
        Ok(column)
    };
    let mut times = [
        column(CREATED, 8)?,
        column(ACCESSED, 8)?,
        column(MODIFIED, 8)?,
        column(START_POSITIONS, 8)?,
    ];
    let mut attributes = column(ATTRIBUTES, 4)?;
    let mut names = Reader::new(property(NAMES).unwrap_or(&[0]));
    if let Some(others) = names.external(external)? {
        names.finished()?;
        elsewhere.extend(others.stream.map(|stream| (stream, NAMES)));
        names = others;
    }

    let mut parts = streams.parts.iter();
    let mut folders = streams.folders.iter().enumerate();
    // Folder, parts left in it, and place in it.
    let mut current = (0, 0, 0u64);
    let mut records = memory.list(count)?;
    let mut empties = 0;
    for index in 0..count {
        let from = names.pos;
        let name = read_name(&mut names, memory)?;
        let stored = &names.data[from..names.pos - 2];
        let is_exact = name
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .eq(stored.iter().copied());
        let raw_name = if is_exact {
            None
        } else {
            memory.text(stored.len())?;
            Some(stored.to_vec())
        };
        let mut time = |which: usize| match &mut times[which] {
            Some(column) => Ok(column.next(index)?.map(u64::from_le_bytes)),
            None => Ok(None),
        };
        let mut record = Record {
            name,
            raw_name,
            kind: Kind::Data,
            is_anti: false,
            place: None,
            size: 0,
            digest: None,
            created: time(0)?,
            accessed: time(1)?,
            modified: time(2)?,
            start: time(3)?,
            attributes: match &mut attributes {
                Some(column) => column.next(index)?.map(u32::from_le_bytes),
                None => None,
            },
        };
        if is_set(&empty, index) {
            record.kind = if is_set(&empty_files, empties) {
                Kind::EmptyFile
            } else {
                Kind::Directory
            };
            record.is_anti = is_set(&anti, empties);
            empties += 1;
        } else {
            while current.1 == 0 {
                let (index, folder) = folders.next().ok_or(TRUNCATED)?;
                current = (index, folder.parts, 0);
            }
            (record.size, record.digest) = *parts.next().ok_or(TRUNCATED)?;
            record.place = Some((current.0, current.2));
            current.1 -= 1;
            current.2 += record.size;
        }
        records.push(record);
    }
    names.finished()?;
    Ok((records, elsewhere))
}

// What the header says about a folder that is written.
#[derive(PartialEq, Eq, Debug)]
pub(in super::super) struct Written {
    // Method, properties and count of inputs.
    coders: Vec<(u64, Vec<u8>, usize)>,
    feeds: Vec<Feed>,
    sizes: Vec<u64>,
    pub(in super::super) digest: Option<u32>,
    pub(in super::super) parts: Vec<(u64, Option<u32>)>,
    pub(in super::super) packed: Vec<(u64, Option<u32>)>,
}

impl Written {
    // A folder that is copied. `first` is the number of its first part.
    pub(in super::super) fn copied(streams: &Streams, index: usize, first: usize) -> Self {
        let folder = &streams.folders[index];
        let packed = folder.first_packed..folder.first_packed + folder.packed_count();
        Self {
            coders: folder
                .coders
                .iter()
                .map(|coder| (coder.method, coder.properties.clone(), coder.inputs.len()))
                .collect(),
            feeds: folder.feeds.clone(),
            sizes: folder.coders.iter().map(|coder| coder.size).collect(),
            digest: folder.digest,
            parts: streams.parts[first..first + folder.parts].to_vec(),
            packed: packed
                .map(|index| {
                    let digest = streams.packed_digests.get(index).copied().flatten();
                    (streams.packed[index].len() as u64, digest)
                })
                .collect(),
        }
    }

    pub(in super::super) fn encoded(graph: &Graph, encoded: &Encoded) -> Self {
        Self {
            coders: graph
                .coders
                .iter()
                .map(|coder| (coder.id, coder.properties.clone(), coder.inputs.len()))
                .collect(),
            feeds: graph.feeds.clone(),
            sizes: encoded.sizes.clone(),
            digest: None,
            parts: Vec::new(),
            packed: encoded.packed.iter().map(|&size| (size, None)).collect(),
        }
    }

    // What its coders produce, and that without the last one.
    pub(in super::super) fn output(&self) -> (u64, u64) {
        let all = self
            .sizes
            .iter()
            .fold(0u64, |sum, &size| sum.saturating_add(size));
        let own = self
            .parts
            .iter()
            .fold(0u64, |sum, part| sum.saturating_add(part.0));
        (own, all.saturating_sub(own))
    }

    #[cfg(test)]
    pub(in super::super) fn for_tests(
        coders: Vec<(u64, Vec<u8>, usize)>,
        sizes: Vec<u64>,
        parts: Vec<(u64, Option<u32>)>,
    ) -> Self {
        Self {
            coders,
            feeds: Vec::new(),
            sizes,
            digest: None,
            parts,
            packed: Vec::new(),
        }
    }

    #[cfg(test)]
    pub(in super::super) fn has_coders_of(&self, other: &Self) -> bool {
        self.coders == other.coders && self.feeds == other.feeds
    }

    pub(in super::super) fn coder_count(&self) -> usize {
        self.coders.len()
    }
}

#[derive(Default)]
struct Output(Vec<u8>);

impl Output {
    fn number(&mut self, value: u64) {
        let extra = (0..8)
            .find(|extra| value >> (7 * (extra + 1)) == 0)
            .unwrap_or(8usize);
        // The bits above the bytes that follow are below the first zero bit.
        let high = value.checked_shr(8 * extra as u32).unwrap_or(0) as u8;
        self.0.push(!(0xFFu16 >> extra) as u8 | high);
        self.0.extend_from_slice(&value.to_le_bytes()[..extra]);
    }

    fn bits(&mut self, items: impl Iterator<Item = bool>) {
        let mut byte = 0;
        let mut used = 0;
        for is_set in items {
            byte |= u8::from(is_set) << (7 - used);
            used += 1;
            if used == 8 {
                self.0.push(byte);
                (byte, used) = (0, 0);
            }
        }
        if used > 0 {
            self.0.push(byte);
        }
    }

    fn defined(&mut self, items: impl Iterator<Item = bool> + Clone) {
        let all = items.clone().all(|is_set| is_set);
        self.0.push(u8::from(all));
        if !all {
            self.bits(items);
        }
    }

    // Digests, unless there are none.
    fn digests(&mut self, items: impl Iterator<Item = Option<u32>> + Clone) {
        if items.clone().flatten().next().is_none() {
            return;
        }
        self.number(DIGESTS);
        self.defined(items.clone().map(|digest| digest.is_some()));
        for digest in items.flatten() {
            self.0.extend_from_slice(&digest.to_le_bytes());
        }
    }

    fn property(&mut self, id: u64, fill: impl FnOnce(&mut Self)) {
        let mut data = Self::default();
        fill(&mut data);
        self.number(id);
        self.number(data.0.len() as u64);
        self.0.append(&mut data.0);
    }

    // The data of a property, or the additional stream that has it.
    fn values(&mut self, id: u64, elsewhere: &[u64], records: &[Record]) {
        if let Some(stream) = elsewhere.iter().position(|&it| it == id) {
            self.0.push(1);
            self.number(stream as u64);
        } else {
            self.0.push(0);
            self.0.append(&mut values(id, records));
        }
    }

    // A value for each record that has one, unless none has.
    fn column(&mut self, id: u64, elsewhere: &[u64], records: &[Record]) {
        let defined = records.iter().map(|record| record.has(id));
        if defined.clone().any(|is_defined| is_defined) {
            self.property(id, |data| {
                data.defined(defined);
                data.values(id, elsewhere, records);
            });
        }
    }

    fn folder(&mut self, folder: &Written) {
        self.number(folder.coders.len() as u64);
        for (id, properties, inputs) in &folder.coders {
            let id = id.to_be_bytes();
            let id = &id[id.iter().take(7).take_while(|&&byte| byte == 0).count()..];
            let has_properties = !properties.is_empty();
            let flags =
                id.len() as u8 | (u8::from(*inputs != 1) << 4) | (u8::from(has_properties) << 5);
            self.0.push(flags);
            self.0.extend_from_slice(id);
            if *inputs != 1 {
                self.number(*inputs as u64);
                self.number(1);
            }
            if has_properties {
                self.number(properties.len() as u64);
                self.0.extend_from_slice(properties);
            }
        }
        // From the last input to the first, as 7-Zip has them for BCJ2.
        for (input, feed) in folder.feeds.iter().enumerate().rev() {
            if let Feed::Coder(coder) = feed {
                self.number(input as u64);
                self.number(u64::from(*coder));
            }
        }
        if folder.packed.len() > 1 {
            let mut inputs: Vec<_> = (0..folder.feeds.len())
                .filter_map(|input| match folder.feeds[input] {
                    Feed::Packed(index) => Some((index, input)),
                    Feed::Coder(_) => None,
                })
                .collect();
            inputs.sort_unstable();
            for (_, input) in inputs {
                self.number(input as u64);
            }
        }
    }

    // `at` is the position of the first packed stream.
    fn streams(&mut self, at: u64, folders: &[Written], with_parts: bool) {
        let packed = folders.iter().flat_map(|folder| &folder.packed);
        self.number(PACK_INFO);
        self.number(at);
        self.number(packed.clone().count() as u64);
        self.number(SIZES);
        for (size, _) in packed.clone() {
            self.number(*size);
        }
        self.digests(packed.map(|(_, digest)| *digest));
        self.number(END);

        self.number(CODER_INFO);
        self.number(FOLDERS);
        self.number(folders.len() as u64);
        self.0.push(0);
        for folder in folders {
            self.folder(folder);
        }
        self.number(CODER_SIZES);
        for size in folders.iter().flat_map(|folder| &folder.sizes) {
            self.number(*size);
        }
        self.digests(folders.iter().map(|folder| folder.digest));
        self.number(END);

        if with_parts {
            self.number(SUBSTREAMS);
            if folders.iter().any(|folder| folder.parts.len() != 1) {
                self.number(SUBSTREAM_COUNTS);
                for folder in folders {
                    self.number(folder.parts.len() as u64);
                }
            }
            if folders.iter().any(|folder| folder.parts.len() > 1) {
                self.number(SIZES);
                for folder in folders {
                    let stored = folder.parts.len().saturating_sub(1);
                    for (size, _) in &folder.parts[..stored] {
                        self.number(*size);
                    }
                }
            }
            // Without the parts whose digest is that of their folder.
            let parts = folders
                .iter()
                .filter(|folder| folder.parts.len() != 1 || folder.digest.is_none())
                .flat_map(|folder| &folder.parts);
            self.digests(parts.map(|(_, digest)| *digest));
            self.number(END);
        }
        self.number(END);
    }

    // `elsewhere` has the property that each additional stream holds.
    fn files(&mut self, records: &[Record], elsewhere: &[u64]) {
        self.number(FILES);
        self.number(records.len() as u64);
        let empty = records.iter().filter(|record| record.kind != Kind::Data);
        if empty.clone().next().is_some() {
            self.property(EMPTY_STREAMS, |data| {
                data.bits(records.iter().map(|record| record.kind != Kind::Data));
            });
        }
        let is_file = |record: &Record| record.kind == Kind::EmptyFile;
        if empty.clone().any(is_file) {
            self.property(EMPTY_FILES, |data| data.bits(empty.clone().map(is_file)));
        }
        if empty.clone().any(|record| record.is_anti) {
            self.property(ANTI_ITEMS, |data| {
                data.bits(empty.map(|record| record.is_anti));
            });
        }
        self.property(NAMES, |data| data.values(NAMES, elsewhere, records));
        for id in [CREATED, ACCESSED, MODIFIED, START_POSITIONS, ATTRIBUTES] {
            self.column(id, elsewhere, records);
        }
        self.number(END);
    }
}

// What a property stores for all records, apart from which ones have it.
pub(in super::super) fn values(id: u64, records: &[Record]) -> Vec<u8> {
    let mut out = Vec::new();
    for record in records {
        if id == NAMES {
            match &record.raw_name {
                Some(raw) => out.extend_from_slice(raw),
                None => out.extend(record.name.encode_utf16().flat_map(u16::to_le_bytes)),
            }
            out.extend([0, 0]);
        } else if id == ATTRIBUTES {
            out.extend(record.attributes.into_iter().flat_map(u32::to_le_bytes));
        } else {
            out.extend(record.number(id).into_iter().flat_map(u64::to_le_bytes));
        }
    }
    out
}

// Folders with one property each, which begin at `at`.
#[derive(Default)]
pub(in super::super) struct Additional {
    pub(in super::super) at: u64,
    pub(in super::super) folders: Vec<Written>,
    pub(in super::super) properties: Vec<u64>,
}

// The header with its first byte. The folders begin at the start of the archive.
pub(in super::super) fn write(
    folders: &[Written],
    records: &[Record],
    additional: &Additional,
) -> Vec<u8> {
    let mut out = Output::default();
    out.number(HEADER);
    if !additional.folders.is_empty() {
        out.number(ADDITIONAL_STREAMS);
        out.streams(additional.at, &additional.folders, false);
    }
    if !folders.is_empty() {
        out.number(MAIN_STREAMS);
        out.streams(0, folders, true);
    }
    if !records.is_empty() {
        out.files(records, &additional.properties);
    }
    out.number(END);
    out.0
}

// What leads to a header that is packed as `folder`, which begins at `at`.
pub(in super::super) fn write_packed(at: u64, folder: Written) -> Vec<u8> {
    let mut out = Output::default();
    out.number(PACKED_HEADER);
    out.streams(at, &[folder], false);
    out.0
}
