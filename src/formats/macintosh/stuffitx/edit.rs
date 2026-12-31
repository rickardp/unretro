// The element list is written anew with everything that has not changed copied
// byte for byte. Only streams that hold a changed fork and catalogs with a
// changed record are packed again.

use super::bits::{BitReader, BitWriter, align};
use super::catalog::{Fields, Record, Records, generated_name, stored_time};
use super::codecs::{self, CodecError, Method};
use super::contents::{
    DATA_FORK, MAX_CATALOG, MAX_DEPTH, MAX_ELEMENTS, MAX_ENTRIES, Packed, RESOURCE_FORK, THUMBNAIL,
};
use super::elements::{Element, Item, algorithm, attribute, kind, write_blocks};
use super::recovery::{self, Layer, Parity};
use super::{BUDGET_RATIO, SIGNATURE, filters, is_text_encoded, root};
use crate::edit::attributes::{AttributeEdits, FileAttributes};
use crate::edit::{
    ArchiveEditor, MemberData, MemberName, Payload,
    budget::{Budget, limit_error},
};
use crate::formats::common::crc32::crc32;
use crate::formats::macintosh::edit_forks::check_no_fork;
use crate::limits::{BUDGET_FLOOR, OutputBudget};
use crate::{EditErrorKind, Error, MAX_DECOMPRESSED_SIZE, Result};
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    io::{self, Write},
    ops::Range,
    sync::Mutex,
};

const RESOURCE_SUFFIX: &str = "/..namedfork/rsrc";
// What the reader charges for each path.
const ENTRY_COST: u64 = 256;
// Parameters of the catalogs in real archives.
const CATALOG_PARAMETERS: [u8; 2] = [16, 16];

fn damaged(why: impl std::fmt::Display) -> Error {
    Error::invalid_format(format!("StuffIt X: {why}"))
}

// Folder paths leading to `path`, outermost first.
fn parents(path: &str) -> impl Iterator<Item = &str> {
    path.match_indices('/').map(|(end, _)| &path[..end])
}

fn file_name(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, name)| name)
}

#[derive(Clone, Copy)]
enum Body {
    Entry(usize),
    Fork(usize),
    Data(usize),
    Catalog(usize),
    Index,
    Locator,
    Boundary,
    Other,
    End,
}

// An element in the list.
struct Node {
    element: Element,
    range: Range<usize>,
    body: Body,
}

struct Entry {
    kind: u64,
    identifier: u64,
    // An index into the entries.
    parent: Option<usize>,
    path: String,
    // Empty for all but files.
    resource: String,
    addressable: bool,
    // The first of its members.
    member: usize,
    forks: [Option<usize>; 2],
    thumbnail: Option<usize>,
    // It has forks of a kind that is not known.
    other_forks: bool,
}

struct Fork {
    entry: usize,
    kind: u64,
    stream: usize,
    index: u64,
    len: u64,
}

impl Fork {
    fn slot(&self) -> Option<usize> {
        match self.kind {
            DATA_FORK => Some(0),
            RESOURCE_FORK => Some(1),
            _ => None,
        }
    }
}

struct Data {
    packed: Packed,
    len: u64,
    // In the order of their place in the stream.
    forks: Vec<usize>,
    // Why it cannot be packed again.
    fixed: Option<Cow<'static, str>>,
}

struct Catalog {
    identifier: u64,
    packed: Packed,
    records: Vec<Range<usize>>,
    // The entry of each record.
    claimed: Vec<usize>,
    // Whether files or folders have records in it, not just the archive.
    lists_files: bool,
}

pub(crate) struct Editor {
    // Up to the first element behind the root, or up to the packets.
    front: usize,
    layer: Option<Layer>,
    nodes: Vec<Node>,
    entries: Vec<Entry>,
    forks: Vec<Fork>,
    streams: Vec<Data>,
    catalogs: Vec<Catalog>,
    // The entry of each member and which of its forks it is.
    members: Vec<(usize, usize)>,
    // By folded path.
    folders: BTreeMap<String, usize>,
    // New ones that the transaction counts, folded like `folders`.
    staged: BTreeSet<String>,
    next_identifier: u64,
    // Whether there is an index that lists none of the streams.
    has_empty_index: bool,
    // What follows the end of the element list.
    tail: Range<usize>,
    // Charged for created folders while writing; the transaction only counts
    // the files it is given.
    created: Mutex<Budget>,
}

impl Editor {
    pub(crate) fn open(bytes: &[u8], budget: &mut Budget) -> Result<Self> {
        if is_text_encoded(bytes) {
            return Err(Error::unsupported("text-encoded StuffIt X archives"));
        }
        let Some((root, mut bits)) = root(bytes) else {
            return Err(Error::unsupported("self-extracting StuffIt X archive"));
        };
        align(&mut bits);
        let front = SIGNATURE.len() + bits.bit_pos().div_ceil(8) as usize;
        let layer = match root.algorithms[..] {
            [] => None,
            [(algorithm::REDUNDANCY, 0, _)] => Some(find_layer(&bytes[front..])?),
            _ => return Err(Error::unsupported("StuffIt X archives with this property")),
        };
        let mut editor = Self {
            front,
            layer,
            nodes: Vec::new(),
            entries: Vec::new(),
            forks: Vec::new(),
            streams: Vec::new(),
            catalogs: Vec::new(),
            members: Vec::new(),
            folders: BTreeMap::new(),
            staged: BTreeSet::new(),
            next_identifier: 1,
            has_empty_index: false,
            tail: 0..0,
            created: Mutex::new(budget.child()),
        };
        let list = editor.list(bytes);
        editor.read_elements(&list, budget)?;
        editor.join_forks()?;
        editor.read_catalogs(&list, bytes.len(), budget)?;
        editor.check_index(&list)?;
        Ok(editor)
    }

    // The elements behind the root.
    fn list<'a>(&self, bytes: &'a [u8]) -> Cow<'a, [u8]> {
        let list = &bytes[self.front..];
        match self.layer {
            None => list.into(),
            Some(_) => recovery::unwrap(list).0.into(),
        }
    }

    fn read_elements(&mut self, list: &[u8], budget: &mut Budget) -> Result<()> {
        // The entry, stream and index of each fork by identifier.
        let mut wanted = Vec::new();
        let mut entries = HashMap::new();
        let mut streams = HashMap::new();
        let mut bits = BitReader::new(list);
        let mut end = None;
        for _ in 0..MAX_ELEMENTS {
            align(&mut bits);
            let start = bits.bit_pos().div_ceil(8) as usize;
            let item = Item::read(list, &mut bits)
                .ok_or_else(|| damaged("the archive is cut off, damaged or has receipts"))?;
            align(&mut bits);
            let range = start..bits.bit_pos().div_ceil(8) as usize;
            let (element, body) = match item {
                Item::End => {
                    end = Some(range.end);
                    let element = Element::read(&mut BitReader::new(&list[start..]));
                    (element.ok_or_else(|| damaged("no end"))?, Body::End)
                }
                Item::Mark(element) => {
                    let boundary = element.kind == kind::BOUNDARY;
                    (
                        element,
                        if boundary {
                            Body::Boundary
                        } else {
                            Body::Other
                        },
                    )
                }
                Item::Entry(element) => {
                    if self.entries.len() == MAX_ENTRIES {
                        return Err(limit_error("StuffIt X files"));
                    }
                    known_attributes(
                        &element,
                        &[
                            attribute::IDENTIFIER,
                            attribute::PARENT,
                            attribute::CATALOG,
                            attribute::RECORD,
                        ],
                    )?;
                    budget.check_members(self.entries.len())?;
                    let at = self.entries.len();
                    let is_archive = element.kind == kind::ARCHIVE_RECORD;
                    let identifier = element.attribute(attribute::IDENTIFIER).unwrap_or(0);
                    if !is_archive && (identifier == 0 || entries.insert(identifier, at).is_some())
                    {
                        return Err(damaged(format!("identifier {identifier} is used twice")));
                    }
                    let parent = match element.attribute(attribute::PARENT).unwrap_or(0) {
                        0 => None,
                        parent => Some(
                            entries
                                .get(&parent)
                                .copied()
                                .filter(|&at| self.entry(at).is_some_and(Entry::is_folder))
                                .ok_or_else(|| damaged("a folder is not in the archive"))?,
                        ),
                    };
                    self.entries.push(Entry {
                        kind: element.kind,
                        identifier,
                        parent,
                        path: String::new(),
                        resource: String::new(),
                        addressable: true,
                        member: 0,
                        forks: [None; 2],
                        thumbnail: None,
                        other_forks: false,
                    });
                    (element, Body::Entry(at))
                }
                Item::Fork(element, kind) => {
                    known_attributes(
                        &element,
                        &[
                            attribute::PARENT,
                            attribute::STREAM,
                            attribute::INDEX,
                            attribute::LENGTH,
                        ],
                    )?;
                    if !element.algorithms.is_empty() {
                        return Err(Error::unsupported("StuffIt X fork with a property"));
                    }
                    wanted.push(
                        [attribute::PARENT, attribute::STREAM]
                            .map(|key| element.attribute(key).unwrap_or(0)),
                    );
                    self.forks.push(Fork {
                        entry: 0,
                        kind,
                        stream: 0,
                        index: element.attribute(attribute::INDEX).unwrap_or(0),
                        len: element.attribute(attribute::LENGTH).unwrap_or(0),
                    });
                    (element, Body::Fork(self.forks.len() - 1))
                }
                Item::Stream(element, stream) => {
                    if element.algorithm(algorithm::ENCRYPTION).is_some() {
                        return Err(Error::unsupported("encrypted StuffIt X archives"));
                    }
                    let body = match element.kind {
                        kind::DATA => {
                            stream_attributes(&element)?;
                            let packed = Packed::new(&element, stream);
                            let len = packed
                                .len
                                .ok_or_else(|| damaged("a stream has no length"))?;
                            let at = self.streams.len();
                            if streams.insert(packed.identifier, at).is_some() {
                                return Err(damaged("two streams have one identifier"));
                            }
                            self.streams.push(Data {
                                fixed: fixed(&packed),
                                packed,
                                len,
                                forks: Vec::new(),
                            });
                            Body::Data(at)
                        }
                        kind::CATALOG => {
                            stream_attributes(&element)?;
                            let packed = Packed::new(&element, stream);
                            let identifier = packed.identifier;
                            if self
                                .catalogs
                                .iter()
                                .any(|other| other.identifier == identifier)
                            {
                                return Err(damaged("two catalogs have one identifier"));
                            }
                            self.catalogs.push(Catalog {
                                identifier,
                                packed,
                                records: Vec::new(),
                                claimed: Vec::new(),
                                lists_files: false,
                            });
                            Body::Catalog(self.catalogs.len() - 1)
                        }
                        kind::INDEX => Body::Index,
                        kind::LOCATOR => Body::Locator,
                        kind::LINK => Body::Other,
                        other => {
                            return Err(Error::unsupported(format!(
                                "StuffIt X archive with elements of the unknown kind {other}"
                            )));
                        }
                    };
                    (element, body)
                }
            };
            let identifier = element.attribute(attribute::IDENTIFIER).unwrap_or(0);
            self.next_identifier = self.next_identifier.max(identifier.saturating_add(1));
            self.nodes.push(Node {
                element,
                range,
                body,
            });
            if end.is_some() {
                break;
            }
        }
        let end = end.ok_or_else(|| limit_error("StuffIt X elements"))?;
        self.tail = end..list.len();
        // Leaves room for all that a transaction can add.
        if self.next_identifier > 1 << 62 {
            return Err(Error::unsupported("StuffIt X identifiers this large"));
        }
        for (fork, [entry, stream]) in self.forks.iter_mut().zip(wanted) {
            fork.entry = *entries
                .get(&entry)
                .ok_or_else(|| damaged("a fork does not belong to any file"))?;
            fork.stream = *streams
                .get(&stream)
                .ok_or_else(|| damaged("the data of a file is not in the archive"))?;
        }
        Ok(())
    }

    fn entry(&self, at: usize) -> Option<&Entry> {
        self.entries.get(at)
    }

    fn join_forks(&mut self) -> Result<()> {
        for (at, fork) in self.forks.iter().enumerate() {
            let entry = &mut self.entries[fork.entry];
            if entry.kind != kind::FILE {
                return Err(damaged("a folder has data"));
            }
            let place = match (fork.slot(), fork.kind) {
                (Some(slot), _) => &mut entry.forks[slot],
                (None, THUMBNAIL) => &mut entry.thumbnail,
                _ => {
                    entry.other_forks = true;
                    self.streams[fork.stream].fixed =
                        Some("it holds a fork of unknown kind".into());
                    continue;
                }
            };
            if place.replace(at).is_some() {
                return Err(damaged("a file has two forks of the same kind"));
            }
        }
        for (at, fork) in self.forks.iter().enumerate() {
            self.streams[fork.stream].forks.push(at);
        }
        for stream in &mut self.streams {
            stream.forks.sort_by_key(|&fork| self.forks[fork].index);
            let forks = || stream.forks.iter().map(|&fork| &self.forks[fork]);
            // The length of a thumbnail is that of the image.
            if forks().any(|fork| fork.kind == THUMBNAIL) {
                if stream.forks.len() > 1 {
                    return Err(damaged("a thumbnail shares its data"));
                }
                continue;
            }
            // What the length of an unknown fork means matters only to others.
            if stream.forks.is_empty()
                || stream.forks.len() == 1 && forks().any(|fork| fork.slot().is_none())
            {
                continue;
            }
            let mut total = 0u64;
            for slot in stream
                .forks
                .chunk_by(|&a, &b| self.forks[a].index == self.forks[b].index)
            {
                let len = self.forks[slot[0]].len;
                if slot.iter().any(|&fork| self.forks[fork].len != len) {
                    return Err(damaged("two files claim the same data"));
                }
                total = total
                    .checked_add(len)
                    .ok_or_else(|| damaged("the lengths of the forks do not add up"))?;
            }
            if total != stream.len {
                return Err(damaged("the lengths of the forks do not add up"));
            }
        }
        Ok(())
    }

    // The names of all entries, which their paths are made of.
    fn read_catalogs(&mut self, list: &[u8], archive: usize, budget: &mut Budget) -> Result<()> {
        let mut claims: Vec<Vec<(u64, usize)>> = Vec::new();
        claims.resize_with(self.catalogs.len(), Vec::new);
        let mut passed = 0;
        for node in &self.nodes {
            let at = match node.body {
                Body::Entry(at) => at,
                Body::Catalog(at) => {
                    passed = at + 1;
                    continue;
                }
                _ => continue,
            };
            let catalog = match node.element.attribute(attribute::CATALOG) {
                None => (!self.catalogs.is_empty()).then_some(0),
                Some(wanted) => self.catalogs.iter().position(|c| c.identifier == wanted),
            };
            let catalog = catalog.ok_or_else(|| damaged("a catalog is missing"))?;
            // New files would come before the folder they are in.
            if catalog < passed && node.element.kind == kind::FOLDER {
                return Err(Error::unsupported(
                    "StuffIt X archive with folders behind their catalog",
                ));
            }
            let record = node.element.attribute(attribute::RECORD);
            let record = record.ok_or_else(|| damaged("an entry has no record"))?;
            claims[catalog].push((record, at));
            self.catalogs[catalog].lists_files |= node.element.kind != kind::ARCHIVE_RECORD;
        }
        let mut names = vec![None; self.entries.len()];
        let mut left = allowance(archive);
        for (catalog, mut claimed) in self.catalogs.iter_mut().zip(claims) {
            // One that nothing refers to is copied.
            if claimed.is_empty() {
                continue;
            }
            claimed.sort_unstable();
            if catalog.packed.filter.is_some() {
                return Err(Error::unsupported("StuffIt X catalog with a filter"));
            }
            let data = catalog
                .packed
                .unpack(list, left.min(MAX_CATALOG))
                .map_err(|why| damaged(format!("the catalog cannot be read: {why}")))?;
            left -= data.len();
            let mut records = Records::new(&data);
            for (number, (record, at)) in claimed.into_iter().enumerate() {
                let start = records.position();
                let mut found = Record::default();
                if record != number as u64 {
                    return Err(damaged("the records of the catalog do not fit the files"));
                }
                records
                    .next(&mut found)
                    .ok_or_else(|| damaged("the catalog is damaged or of an unknown kind"))?;
                catalog.records.push(start..records.position());
                catalog.claimed.push(at);
                names[at] = found.name;
            }
            if records.position() != data.len() {
                return Err(damaged("the catalog has records without a file"));
            }
        }
        for (at, name) in names.into_iter().enumerate() {
            let entry = &self.entries[at];
            if entry.kind == kind::ARCHIVE_RECORD {
                continue;
            }
            // As in traversal. The stored name is kept.
            let addressable = name
                .as_ref()
                .is_some_and(|name| !name.eq_ignore_ascii_case("..namedfork"));
            let name = name.unwrap_or_else(|| generated_name(entry.identifier));
            let (path, addressable) = match entry.parent {
                None => (name, addressable),
                Some(parent) => {
                    let parent = &self.entries[parent];
                    (
                        format!("{}/{name}", parent.path),
                        addressable && parent.addressable,
                    )
                }
            };
            let is_folder = entry.is_folder();
            if is_folder && path.matches('/').count() >= MAX_DEPTH {
                return Err(limit_error("StuffIt X folder depth"));
            }
            let entry = &mut self.entries[at];
            entry.member = self.members.len();
            entry.addressable = addressable;
            if is_folder {
                budget.charge(1, path.len(), 0)?;
                self.members.push((at, 0));
                self.folders.entry(path.to_lowercase()).or_insert(at);
            } else {
                entry.resource = format!("{path}{RESOURCE_SUFFIX}");
                budget.charge(2, path.len() + entry.resource.len(), 0)?;
                self.members.extend([(at, 0), (at, 1)]);
            }
            entry.path = path;
        }
        Ok(())
    }

    // The index can only be kept up to date if it says what is known of it.
    fn check_index(&mut self, list: &[u8]) -> Result<()> {
        let is_written_as = |node: &Node, content: &[u8]| {
            let mut written = Vec::new();
            write_stream(&node.element, content, None, &mut written)?;
            Ok::<_, Error>(written == list[node.range.clone()])
        };
        let mut index = None;
        let mut located = false;
        let mut is_empty = false;
        for node in &self.nodes {
            let known = match node.body {
                Body::Index if index.is_none() && self.layer.is_none() => {
                    index = Some(node.range.start);
                    let streams: Vec<_> = self.data_nodes().collect();
                    is_empty = !streams.is_empty() && is_written_as(node, &index_content(&[]))?;
                    is_empty || is_written_as(node, &index_content(&streams))?
                }
                Body::Locator if index.is_some() && !located => {
                    located = true;
                    let distance = node.range.start - index.unwrap_or(0);
                    is_written_as(node, &locator_content(&node.element, distance))?
                }
                Body::Index | Body::Locator => {
                    return Err(Error::unsupported("StuffIt X archive with several indexes"));
                }
                // New ones would come before these.
                Body::Entry(_) | Body::Fork(_) | Body::Data(_) | Body::Catalog(_)
                    if index.is_some() =>
                {
                    return Err(Error::unsupported(
                        "StuffIt X archive with files behind its index",
                    ));
                }
                _ => true,
            };
            if !known {
                return Err(Error::unsupported(
                    "StuffIt X archive with an index of an unknown kind",
                ));
            }
        }
        self.has_empty_index = is_empty;
        Ok(())
    }

    fn data_nodes(&self) -> impl Iterator<Item = Place> + '_ {
        self.nodes.iter().filter_map(|node| {
            let Body::Data(at) = node.body else {
                return None;
            };
            let packed = &self.streams[at].packed;
            let place = Place {
                identifier: packed.identifier,
                start: (self.front + node.range.start) as u64,
                len: packed.stream.len() as u64,
            };
            Some(place)
        })
    }

    fn missing_folders<'a>(&self, path: &'a str) -> impl Iterator<Item = &'a str> {
        parents(path).filter(|folder| !self.folders.contains_key(&folder.to_lowercase()))
    }

    // A fresh budget without the charges of an earlier write.
    fn charge_created(&self, members: usize, names: usize) -> Result<()> {
        let mut created = self.created.lock().unwrap();
        *created = created.child();
        created.charge(members, names, 0)
    }

    fn refuse(&self, fork: usize, why: &str) -> Error {
        let fork = &self.forks[fork];
        let entry = &self.entries[fork.entry];
        let path = if fork.kind == RESOURCE_FORK {
            &entry.resource
        } else {
            &entry.path
        };
        Error::edit(EditErrorKind::UnsupportedMember, path, why)
    }

    // The whole stream of a fork, whose own part is the only thing asked for.
    fn unpack(&self, list: &[u8], archive: usize, fork: usize, limit: u64) -> Result<Vec<u8>> {
        let stream = &self.streams[self.forks[fork].stream];
        if stream.len > limit {
            return Err(limit_error("decoded StuffIt X stream"));
        }
        let unpacked = stream.packed.unpack(list, allowance(archive));
        unpacked.map_err(|why| self.refuse(fork, &why))
    }
}

impl Entry {
    const fn is_folder(&self) -> bool {
        self.kind == kind::FOLDER
    }
}

// What all streams together may unpack to.
fn allowance(archive: usize) -> usize {
    let budget = OutputBudget::for_input(archive, BUDGET_RATIO);
    usize::try_from(budget.remaining()).unwrap_or(usize::MAX)
}

fn known_attributes(element: &Element, known: &[u64]) -> Result<()> {
    match element
        .attributes
        .iter()
        .find(|pair| !known.contains(&pair.0))
    {
        None => Ok(()),
        Some((key, _)) => Err(Error::unsupported(format!(
            "StuffIt X archive with the unknown attribute {key}"
        ))),
    }
}

fn stream_attributes(element: &Element) -> Result<()> {
    known_attributes(element, &[attribute::IDENTIFIER, attribute::LENGTH])
}

// Why nothing new can be put into a stream of this kind.
fn fixed(packed: &Packed) -> Option<Cow<'static, str>> {
    if let Some(why) = &packed.refused {
        return Some(why.clone());
    }
    if let Method::Other(key) = packed.method {
        let name = packed.method.name();
        return Some(format!("nothing can be packed with its method {key} ({name})").into());
    }
    match packed.filter {
        Some(0) => Some("its English text filter needs the StuffIt X word list".into()),
        Some(filter) if !filters::can_apply(filter) => {
            Some(format!("filter {filter} cannot be applied").into())
        }
        _ => None,
    }
}

// The layer, if a new one of its kind around the same data is no different.
fn find_layer(packets: &[u8]) -> Result<Layer> {
    let layer = Layer::find(packets).ok_or_else(|| damaged("the recovery data is damaged"))?;
    let (list, problem) = recovery::unwrap(packets);
    if let Some(why) = problem {
        return Err(damaged(why));
    }
    let parity = layer.parity();
    let mut rest = packets;
    let mut packed = Vec::new();
    for group in list.chunks(layer.group()) {
        packed.clear();
        layer.wrap(&parity, group, &mut packed);
        rest = rest
            .strip_prefix(&packed[..])
            .ok_or_else(|| damaged("the recovery data shows damage or is of an unknown kind"))?;
    }
    if !rest.is_empty() {
        return Err(damaged("the recovery data is followed by other data"));
    }
    Ok(layer)
}

// Of a data element.
#[derive(Clone, Copy)]
struct Place {
    identifier: u64,
    start: u64,
    // Of the data stream with the sizes of its blocks.
    len: u64,
}

// Section 9.
fn index_content(streams: &[Place]) -> Vec<u8> {
    let mut streams = streams.to_vec();
    streams.sort_unstable_by_key(|place| place.identifier);
    let mut bits = BitWriter::default();
    bits.p2(streams.len() as u64);
    for place in streams {
        // Every header counts as 6 bytes, however long it is.
        for value in [1, place.identifier, 1, place.start, 2, place.len + 6, 0] {
            bits.p2(value);
        }
    }
    bits.bytes
}

// `distance` is that between the starts of both elements.
fn locator_content(element: &Element, distance: usize) -> Vec<u8> {
    let mut header = BitWriter::default();
    element.write(&mut header);
    // One byte more for the size of the content.
    let distance = distance + header.bytes.len() + 1;
    let mut bits = BitWriter::default();
    for value in [3, 9, 2, 1056, 3, distance as u64] {
        bits.p2(value);
    }
    bits.bytes
}

// `plain` is what `packed` was made of, if that is something else. Gives the
// length of the data stream.
fn write_stream(
    element: &Element,
    packed: &[u8],
    plain: Option<&[u8]>,
    out: &mut dyn Write,
) -> io::Result<u64> {
    let mut out = Output { out, at: 0 };
    let mut header = BitWriter::default();
    element.write(&mut header);
    out.write_all(&header.bytes)?;
    write_blocks(packed, &mut out)?;
    let len = out.at - header.bytes.len() as u64;
    let checksum = if element.algorithm(algorithm::CHECKSUM).is_some() {
        Some(crc32(plain.unwrap_or(packed)))
    } else {
        let stored = element.algorithm(algorithm::STORED_CHECKSUM);
        stored.map(|_| crc32(packed))
    };
    match checksum {
        Some(checksum) => write_blocks(&checksum.to_be_bytes(), &mut out)?,
        None => write_blocks(&[], &mut out)?,
    }
    Ok(len)
}

fn write_element(element: &Element, fork: Option<u64>, out: &mut dyn Write) -> io::Result<()> {
    let mut bits = BitWriter::default();
    element.write(&mut bits);
    if let Some(kind) = fork {
        bits.p2(kind);
    }
    out.write_all(&bits.bytes)
}

fn element(kind: u64, attributes: &[(u64, u64)], algorithms: &[(u64, u64)]) -> Element {
    Element {
        flag: true,
        kind,
        attributes: attributes.to_vec(),
        algorithms: algorithms
            .iter()
            .map(|&(key, value)| (key, value, 0))
            .collect(),
    }
}

fn pack(method: Method, old: &[u8], plain: &[u8]) -> Result<Vec<u8>> {
    codecs::encode(method, old, plain).map_err(|error| match error {
        CodecError::Limit => Error::Io(io::ErrorKind::OutOfMemory.into()),
        CodecError::Corrupt(why) | CodecError::Unsupported(why) => Error::unsupported(why),
    })
}

fn join(plain: &mut Vec<u8>, part: &[u8]) -> Result<()> {
    plain.try_reserve(part.len()).map_err(io::Error::other)?;
    plain.extend_from_slice(part);
    Ok(())
}

// Counts what passes.
struct Output<'a> {
    out: &'a mut dyn Write,
    at: u64,
}

impl Write for Output<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let len = self.out.write(bytes)?;
        self.at += len as u64;
        Ok(len)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}

// Puts the redundancy layer around what passes.
struct Layered<'a> {
    out: &'a mut dyn Write,
    layer: Layer,
    parity: Parity,
    group: Vec<u8>,
}

impl Layered<'_> {
    fn flush_group(&mut self) -> io::Result<()> {
        let mut packed = Vec::new();
        self.layer.wrap(&self.parity, &self.group, &mut packed);
        self.group.clear();
        self.out.write_all(&packed)
    }
}

impl Write for Layered<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let len = bytes.len().min(self.layer.group() - self.group.len());
        self.group.extend_from_slice(&bytes[..len]);
        if self.group.len() == self.layer.group() {
            self.flush_group()?;
        }
        Ok(len)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

// Part of the new contents of a stream.
enum Piece<'a> {
    // Of the old contents.
    Old(Range<usize>),
    New(Payload<'a>),
}

enum Change<'a> {
    Dropped,
    Packed(Vec<Piece<'a>>),
}

// A fork with a stream of its own.
struct NewFork<'a> {
    entry: u64,
    kind: u64,
    data: Payload<'a>,
}

struct NewEntry {
    kind: u64,
    identifier: u64,
    parent: u64,
    // Its number is the place among the new ones.
    record: Vec<u8>,
}

// What differs from the old archive. All keys are places in the lists of the
// editor.
#[derive(Default)]
struct Plan<'a> {
    gone_entries: HashSet<usize>,
    gone_forks: HashSet<usize>,
    // The index and the length.
    forks: HashMap<usize, (u64, u64)>,
    streams: HashMap<usize, Change<'a>>,
    // Unpacked. One without records is dropped.
    catalogs: HashMap<usize, Vec<u8>>,
    // The number of the record of an entry.
    records: HashMap<usize, u64>,
    new_entries: Vec<NewEntry>,
    // The number of the first record of the new entries.
    first_record: u64,
    new_forks: Vec<NewFork<'a>>,
    // What the reader charges for the whole archive.
    cost: u64,
}

impl Editor {
    // What happens to the forks of all files and to their streams.
    fn plan_forks<'a>(
        &self,
        changes: &BTreeMap<usize, Payload<'a>>,
        deleted: &BTreeSet<usize>,
        plan: &mut Plan<'a>,
    ) -> Result<()> {
        // `None`: it goes.
        let mut fates: BTreeMap<usize, Option<Payload<'a>>> = BTreeMap::new();
        for (at, entry) in self.entries.iter().enumerate() {
            if entry.kind != kind::FILE {
                continue;
            }
            if plan.gone_entries.contains(&at) {
                let forks = entry.forks.iter().chain([&entry.thumbnail]);
                fates.extend(forks.flatten().map(|&fork| (fork, None)));
                continue;
            }
            for (slot, kind) in [DATA_FORK, RESOURCE_FORK].into_iter().enumerate() {
                let member = entry.member + slot;
                let new = match changes.get(&member) {
                    // No fork has length 0 (5.2).
                    Some(new) => Some(new.clone()).filter(|new| new.len() != 0),
                    None if deleted.contains(&member) => None,
                    None => continue,
                };
                if let (0, Some(image)) = (slot, entry.thumbnail) {
                    match &new {
                        Some(new) => {
                            let index = self.forks[image].index;
                            plan.forks.insert(image, (index, new.len() as u64));
                        }
                        None => {
                            fates.insert(image, None);
                        }
                    }
                }
                match (entry.forks[slot], new) {
                    (Some(fork), new) => {
                        fates.insert(fork, new);
                    }
                    (None, Some(data)) => plan.new_forks.push(NewFork {
                        entry: entry.identifier,
                        kind,
                        data,
                    }),
                    (None, None) => {}
                }
            }
        }
        let streams: BTreeSet<_> = fates.keys().map(|&fork| self.forks[fork].stream).collect();
        for at in streams {
            let stream = &self.streams[at];
            let mut pieces = Vec::new();
            let mut forks = Vec::new();
            let mut changed = None;
            let mut offset = 0;
            for slot in self.slots(stream) {
                let len = self.forks[slot[0]].len;
                let range = offset as usize..(offset + len) as usize;
                offset += len;
                let (new, kept): (Vec<_>, Vec<_>) =
                    slot.iter().partition(|fork| fates.contains_key(fork));
                if kept.is_empty() {
                    changed = Some(slot[0]);
                } else {
                    forks.extend(kept.iter().map(|&&fork| (fork, (pieces.len() as u64, len))));
                    pieces.push(Piece::Old(range));
                }
                for &fork in new {
                    if let Some(Some(data)) = fates.remove(&fork) {
                        changed = Some(fork);
                        forks.push((fork, (pieces.len() as u64, data.len() as u64)));
                        pieces.push(Piece::New(data));
                    } else {
                        plan.gone_forks.insert(fork);
                    }
                }
            }
            if pieces.is_empty() {
                plan.streams.insert(at, Change::Dropped);
            } else if let Some(fork) = changed {
                if let Some(why) = &stream.fixed {
                    let shared = if self.slots(stream).count() > 1 {
                        "its data is packed together with that of other files, which cannot be done again: "
                    } else {
                        ""
                    };
                    return Err(self.refuse(fork, &format!("{shared}{why}")));
                }
                plan.forks.extend(forks);
                plan.streams.insert(at, Change::Packed(pieces));
            }
        }
        Ok(())
    }

    // The forks of a stream in their order. Those that share their contents are
    // in one slice.
    fn slots<'a>(&'a self, stream: &'a Data) -> impl Iterator<Item = &'a [usize]> + 'a {
        let index = |fork: usize| self.forks[fork].index;
        stream.forks.chunk_by(move |&a, &b| index(a) == index(b))
    }

    // New files and folders with the folders that lead there.
    fn plan_additions<'a>(
        &self,
        additions: &'a [(String, Vec<u8>)],
        edits: &mut AttributeEdits,
        next: &mut u64,
        plan: &mut Plan<'a>,
    ) -> Result<()> {
        let mut identifier = || {
            *next += 1;
            *next - 1
        };
        let resources: HashMap<_, _> = additions
            .iter()
            .filter_map(|(path, data)| Some((path.strip_suffix(RESOURCE_SUFFIX)?, data)))
            .map(|(owner, data)| (self.key(owner), data))
            .collect();
        let mut created = BTreeMap::new();
        // Without folders staged on their own, which the transaction counts.
        let (mut implied, mut implied_names) = (0, 0);
        for (path, data) in additions {
            if path.ends_with(RESOURCE_SUFFIX) {
                continue;
            }
            let mut parent = 0;
            for folder in parents(path) {
                let key = folder.to_lowercase();
                let known = self.folders.get(&key).copied();
                let known = known.filter(|at| !plan.gone_entries.contains(at));
                let known = known.map(|at| self.entries[at].identifier);
                if let Some(known) = known.or_else(|| created.get(&key).copied()) {
                    parent = known;
                    continue;
                }
                let new = identifier();
                implied += 1;
                implied_names += folder.len();
                created.insert(key, new);
                plan.new_entries.push(NewEntry {
                    kind: kind::FOLDER,
                    identifier: new,
                    parent,
                    record: Fields::new(file_name(folder)).write(),
                });
                plan.cost += entry_cost(folder, true);
                parent = new;
            }
            if let Some(folder) = path.strip_suffix('/') {
                implied -= 1;
                implied_names -= folder.len();
                continue;
            }
            let new = identifier();
            let mut fields = Fields::new(file_name(path));
            if let Some(attributes) = edits.take(self, path) {
                fields.set(&attributes)?;
            }
            plan.new_entries.push(NewEntry {
                kind: kind::FILE,
                identifier: new,
                parent,
                record: fields.write(),
            });
            plan.cost += entry_cost(path, false);
            let resource = resources.get(&self.key(path)).map_or(&[][..], |data| data);
            for (kind, data) in [(DATA_FORK, &data[..]), (RESOURCE_FORK, resource)] {
                if !data.is_empty() {
                    plan.new_forks.push(NewFork {
                        entry: new,
                        kind,
                        data: Payload::Slice(data),
                    });
                }
            }
        }
        if self.entries.len() + plan.new_entries.len() > MAX_ENTRIES
            || self.nodes.len() + 4 * plan.new_entries.len() + 2 * self.entries.len() + 8
                > MAX_ELEMENTS
        {
            return Err(limit_error("StuffIt X files"));
        }
        self.charge_created(implied, implied_names)
    }

    fn plan_catalogs(
        &self,
        list: &[u8],
        archive: usize,
        edits: &mut AttributeEdits,
        target: Option<usize>,
        plan: &mut Plan<'_>,
    ) -> Result<()> {
        for (at, catalog) in self.catalogs.iter().enumerate() {
            let adds = target == Some(at) && !plan.new_entries.is_empty();
            let mut attributes = HashMap::new();
            let mut gone = false;
            for &entry in &catalog.claimed {
                if plan.gone_entries.contains(&entry) {
                    gone = true;
                } else if self.entries[entry].kind == kind::FILE {
                    let found = edits.take(self, &self.entries[entry].path);
                    attributes.extend(found.map(|found| (entry, found)));
                }
            }
            if !gone && !adds && attributes.is_empty() {
                plan.cost = plan.cost.saturating_add(catalog.packed.len.unwrap_or(0));
                continue;
            }
            let old = catalog
                .packed
                .unpack(list, allowance(archive).min(MAX_CATALOG));
            let old = old.map_err(damaged)?;
            let mut new = Vec::with_capacity(old.len());
            let mut number = 0;
            for (&entry, range) in catalog.claimed.iter().zip(&catalog.records) {
                if plan.gone_entries.contains(&entry) {
                    continue;
                }
                let record = &old[range.clone()];
                match attributes.get(&entry) {
                    None => new.extend_from_slice(record),
                    Some(attributes) => {
                        let fields = Fields::read(record).filter(|f| f.write() == record);
                        let mut fields = fields.ok_or_else(|| {
                            let path = &self.entries[entry].path;
                            let why = "the attributes of this file are not stored in the known way";
                            Error::edit(EditErrorKind::UnsupportedMetadata, path, why)
                        })?;
                        fields.set(attributes)?;
                        new.extend_from_slice(&fields.write());
                    }
                }
                plan.records.insert(entry, number);
                number += 1;
            }
            if adds {
                plan.first_record = number;
                for entry in &plan.new_entries {
                    new.extend_from_slice(&entry.record);
                }
            }
            if new.len() > MAX_CATALOG {
                return Err(limit_error("StuffIt X catalog size"));
            }
            plan.cost = plan.cost.saturating_add(new.len() as u64);
            plan.catalogs.insert(at, new);
        }
        Ok(())
    }

    fn encode(
        &self,
        bytes: &[u8],
        changes: &BTreeMap<usize, Payload<'_>>,
        additions: &[(String, Vec<u8>)],
        deleted: &BTreeSet<usize>,
        mut edits: AttributeEdits,
        out: &mut dyn Write,
    ) -> Result<()> {
        let list = self.list(bytes);
        let mut plan = Plan::default();
        for (at, entry) in self.entries.iter().enumerate() {
            if entry.kind == kind::ARCHIVE_RECORD {
                continue;
            }
            if deleted.contains(&entry.member) {
                plan.gone_entries.insert(at);
                continue;
            }
            if entry
                .parent
                .is_some_and(|parent| plan.gone_entries.contains(&parent))
            {
                return Err(Error::edit(
                    EditErrorKind::Conflict,
                    &entry.path,
                    "its folder cannot be deleted without it",
                ));
            }
            plan.cost += entry_cost(&entry.path, entry.is_folder());
        }
        let mut next = self.next_identifier;
        // Entries that have to be described by one of the old catalogs go where
        // the last files are.
        let target = self
            .catalogs
            .iter()
            .rposition(|catalog| catalog.lists_files);
        self.plan_forks(changes, deleted, &mut plan)?;
        self.plan_additions(additions, &mut edits, &mut next, &mut plan)?;
        self.plan_catalogs(&list, bytes.len(), &mut edits, target, &mut plan)?;
        edits.finish()?;
        for (at, fork) in self.forks.iter().enumerate() {
            if !plan.gone_forks.contains(&at) {
                let len = plan.forks.get(&at).map_or(fork.len, |&(_, len)| len);
                plan.cost = plan.cost.saturating_add(len);
            }
        }
        for fork in &plan.new_forks {
            plan.cost = plan.cost.saturating_add(fork.data.len() as u64);
        }
        if target.is_none() {
            let records = plan
                .new_entries
                .iter()
                .map(|entry| entry.record.len() as u64);
            plan.cost = plan.cost.saturating_add(records.sum());
        }
        if plan.cost > MAX_DECOMPRESSED_SIZE {
            return Err(limit_error("decoded StuffIt X archive"));
        }

        out.write_all(&bytes[..self.front])?;
        let at = self.front as u64;
        let write = |out: &mut dyn Write| {
            let mut writer = Writer {
                editor: self,
                archive: bytes.len(),
                list: &list,
                plan: &plan,
                target,
                next,
                streams: Vec::new(),
                new_streams: Vec::new(),
                out: Output { out, at },
            };
            writer.write()
        };
        let Some(layer) = self.layer else {
            return write(out);
        };
        let mut layered = Layered {
            out,
            layer,
            parity: layer.parity(),
            group: Vec::with_capacity(layer.group()),
        };
        write(&mut layered)?;
        if !layered.group.is_empty() {
            layered.flush_group()?;
        }
        Ok(())
    }
}

// Of the path and the name in a record. Paths of folders count twice.
fn entry_cost(path: &str, folder: bool) -> u64 {
    let name = file_name(path).len();
    ENTRY_COST + 1 + (path.len() + name + if folder { path.len() } else { 0 }) as u64
}

struct Writer<'a> {
    editor: &'a Editor,
    archive: usize,
    list: &'a [u8],
    plan: &'a Plan<'a>,
    // The catalog that new entries go to, if there is one.
    target: Option<usize>,
    // The next free identifier.
    next: u64,
    streams: Vec<Place>,
    // The identifiers of new ones.
    new_streams: Vec<u64>,
    out: Output<'a>,
}

impl Writer<'_> {
    fn write(&mut self) -> Result<()> {
        let nodes = &self.editor.nodes;
        // Without a catalog of files, new ones make a section of their own
        // (4.6) in front of the last boundary.
        let new_section = self.target.is_none() && !self.plan.new_entries.is_empty();
        let end = nodes
            .iter()
            .position(|node| matches!(node.body, Body::Index | Body::Locator | Body::End));
        let end = end.unwrap_or(nodes.len());
        let boundary = nodes[..end]
            .iter()
            .rposition(|node| matches!(node.body, Body::Boundary) && node.element.flag);
        let mut index = 0;
        for (at, node) in nodes.iter().enumerate() {
            if new_section && at == boundary.unwrap_or(end) {
                self.new_section()?;
                if boundary.is_none() {
                    write_element(&element(kind::BOUNDARY, &[], &[]), None, &mut self.out)?;
                }
            }
            if at == end {
                self.new_data()?;
                self.pad()?;
            }
            match node.body {
                Body::Entry(entry) => self.entry(node, entry)?,
                Body::Fork(fork) => self.fork(node, fork)?,
                Body::Data(stream) => self.data(node, stream)?,
                Body::Catalog(catalog) => self.catalog(node, catalog)?,
                Body::Index => {
                    index = self.out.at;
                    let streams = if self.editor.has_empty_index {
                        &[][..]
                    } else {
                        &self.streams
                    };
                    let content = index_content(streams);
                    write_stream(&node.element, &content, None, &mut self.out)?;
                }
                Body::Locator => {
                    let content = locator_content(&node.element, (self.out.at - index) as usize);
                    write_stream(&node.element, &content, None, &mut self.out)?;
                }
                Body::Boundary | Body::Other | Body::End => self.copy(node)?,
            }
        }
        self.out.write_all(&self.list[self.editor.tail.clone()])?;
        Ok(())
    }

    fn copy(&mut self, node: &Node) -> Result<()> {
        Ok(self.out.write_all(&self.list[node.range.clone()])?)
    }

    fn identifier(&mut self) -> u64 {
        self.next += 1;
        self.next - 1
    }

    fn entry(&mut self, node: &Node, entry: usize) -> Result<()> {
        if self.plan.gone_entries.contains(&entry) {
            return Ok(());
        }
        match self.plan.records.get(&entry) {
            Some(&record) if node.element.attribute(attribute::RECORD) != Some(record) => {
                let mut element = node.element.clone();
                element.set_attribute(attribute::RECORD, record);
                Ok(write_element(&element, None, &mut self.out)?)
            }
            _ => self.copy(node),
        }
    }

    fn fork(&mut self, node: &Node, fork: usize) -> Result<()> {
        if self.plan.gone_forks.contains(&fork) {
            return Ok(());
        }
        let Some(&(index, len)) = self.plan.forks.get(&fork) else {
            return self.copy(node);
        };
        let mut element = node.element.clone();
        element.set_attribute(attribute::INDEX, index);
        element.set_attribute(attribute::LENGTH, len);
        let kind = self.editor.forks[fork].kind;
        Ok(write_element(&element, Some(kind), &mut self.out)?)
    }

    fn data(&mut self, node: &Node, at: usize) -> Result<()> {
        let stream = &self.editor.streams[at];
        let mut place = Place {
            identifier: stream.packed.identifier,
            start: self.out.at,
            len: stream.packed.stream.len() as u64,
        };
        match self.plan.streams.get(&at) {
            Some(Change::Dropped) => return Ok(()),
            None => self.copy(node)?,
            Some(Change::Packed(pieces)) => {
                let plain = match &pieces[..] {
                    [Piece::New(data)] => data.bytes()?,
                    pieces => self.joined(stream, pieces)?.into(),
                };
                let mut element = node.element.clone();
                element.set_attribute(attribute::LENGTH, plain.len() as u64);
                let old = stream.packed.stream.contents(self.list);
                let method = stream.packed.method;
                let packed = match stream.packed.filter {
                    Some(filter) => pack(method, &old, &filters::apply(filter, plain.to_vec()))?,
                    None => pack(method, &old, &plain)?,
                };
                place.len = write_stream(&element, &packed, Some(&plain), &mut self.out)?;
            }
        }
        self.streams.push(place);
        Ok(())
    }

    fn joined(&self, stream: &Data, pieces: &[Piece<'_>]) -> Result<Vec<u8>> {
        let old = if pieces.iter().any(|piece| matches!(piece, Piece::Old(_))) {
            self.editor
                .unpack(self.list, self.archive, stream.forks[0], u64::MAX)?
        } else {
            Vec::new()
        };
        let mut plain = Vec::new();
        for piece in pieces {
            match piece {
                Piece::Old(range) => join(&mut plain, &old[range.clone()])?,
                Piece::New(data) => join(&mut plain, &data.bytes()?)?,
            }
        }
        Ok(plain)
    }

    fn catalog(&mut self, node: &Node, at: usize) -> Result<()> {
        if self.target == Some(at) {
            let first = (at > 0).then(|| self.editor.catalogs[at].identifier);
            self.new_entries(first)?;
        }
        match self.plan.catalogs.get(&at) {
            None => self.copy(node)?,
            Some(new) if new.is_empty() => {}
            Some(new) => {
                let mut element = node.element.clone();
                element.set_attribute(attribute::LENGTH, new.len() as u64);
                let packed = &self.editor.catalogs[at].packed;
                let packed = pack(packed.method, &packed.stream.contents(self.list), new)?;
                write_stream(&element, &packed, Some(new), &mut self.out)?;
            }
        }
        if self.target == Some(at) {
            self.new_forks()?;
        }
        Ok(())
    }

    fn new_section(&mut self) -> Result<()> {
        let identifier = self.identifier();
        let first = !self.editor.catalogs.is_empty();
        self.new_entries(first.then_some(identifier))?;
        let records: Vec<_> = self
            .plan
            .new_entries
            .iter()
            .map(|e| &e.record[..])
            .collect();
        let records = records.concat();
        let packed = pack(Method::Brimstone, &CATALOG_PARAMETERS, &records)?;
        let len = records.len() as u64;
        let attributes = [
            (attribute::IDENTIFIER, identifier),
            (attribute::LENGTH, len),
        ];
        let element = element(kind::CATALOG, &attributes, &[(algorithm::COMPRESSION, 0)]);
        write_stream(&element, &packed, None, &mut self.out)?;
        self.new_forks()
    }

    // An entry names its catalog unless that is the first one.
    fn new_entries(&mut self, catalog: Option<u64>) -> Result<()> {
        for (entry, record) in self.plan.new_entries.iter().zip(self.plan.first_record..) {
            let mut attributes = vec![
                (attribute::IDENTIFIER, entry.identifier),
                (attribute::PARENT, entry.parent),
            ];
            attributes.extend(catalog.map(|catalog| (attribute::CATALOG, catalog)));
            attributes.push((attribute::RECORD, record));
            write_element(&element(entry.kind, &attributes, &[]), None, &mut self.out)?;
        }
        Ok(())
    }

    fn new_forks(&mut self) -> Result<()> {
        for fork in &self.plan.new_forks {
            let stream = self.identifier();
            self.new_streams.push(stream);
            let attributes = [
                (attribute::PARENT, fork.entry),
                (attribute::STREAM, stream),
                (attribute::INDEX, 0),
                (attribute::LENGTH, fork.data.len() as u64),
            ];
            let element = element(kind::FORK, &attributes, &[]);
            write_element(&element, Some(fork.kind), &mut self.out)?;
        }
        Ok(())
    }

    fn new_data(&mut self) -> Result<()> {
        for (fork, &identifier) in self.plan.new_forks.iter().zip(&self.new_streams) {
            let plain = fork.data.bytes()?;
            let mut packed = pack(Method::Brimstone, &[], &plain)?;
            let mut method = 0;
            if packed.len() >= plain.len() {
                // As real archives do with what does not get smaller.
                packed = pack(Method::Scrambled, &[], &plain)?;
                method = 5;
            }
            let len = plain.len() as u64;
            let attributes = [
                (attribute::IDENTIFIER, identifier),
                (attribute::LENGTH, len),
            ];
            let algorithms = [(algorithm::CHECKSUM, 0), (algorithm::COMPRESSION, method)];
            let element = element(kind::DATA, &attributes, &algorithms);
            let start = self.out.at;
            let len = write_stream(&element, &packed, Some(&plain), &mut self.out)?;
            self.streams.push(Place {
                identifier,
                start,
                len,
            });
        }
        Ok(())
    }

    // Data that packs too well would exceed what the reader allows for an
    // archive of this size.
    fn pad(&mut self) -> Result<()> {
        let wanted = self.plan.cost.div_ceil(BUDGET_RATIO);
        if self.plan.cost <= BUDGET_FLOOR || wanted <= self.out.at {
            return Ok(());
        }
        let len = wanted - self.out.at;
        let clue = element(kind::CLUE, &[(attribute::LENGTH, len)], &[]);
        write_element(&clue, None, &mut self.out)?;
        io::copy(&mut io::Read::take(io::repeat(0), len), &mut self.out)?;
        Ok(())
    }
}

impl ArchiveEditor for Editor {
    fn has_resource_forks(&self) -> bool {
        true
    }
    fn key(&self, path: &str) -> String {
        path.to_lowercase()
    }
    fn members(&self) -> Box<dyn Iterator<Item = MemberName<'_>> + '_> {
        Box::new(self.members.iter().map(|&(at, slot)| {
            let entry = &self.entries[at];
            MemberName {
                path: [&entry.path, &entry.resource][slot],
                alternate: None,
                directory: entry.is_folder(),
                lossless: entry.addressable,
            }
        }))
    }
    fn validate_add(&self, path: &str) -> Result<()> {
        let file = path.strip_suffix(RESOURCE_SUFFIX).unwrap_or(path);
        validate_folders(file, parents(file).count())?;
        let (mut missing, mut names) = (0, 0);
        for folder in self.missing_folders(file) {
            validate_name(file_name(folder), path)?;
            if !self.staged.contains(&folder.to_lowercase()) {
                missing += 1;
                names += folder.len();
            }
        }
        validate_name(file_name(file), path)?;
        if missing != 0 {
            // Check that the folders fit together with the file, then release
            // them: they may be shared, so `write` counts them.
            self.charge_created(missing + 1, names + path.len())?;
            self.charge_created(0, 0)?;
        }
        Ok(())
    }
    fn validate_add_directory(&self, path: &str) -> Result<()> {
        validate_folders(path, parents(path).count() + 1)?;
        check_no_fork(path)
    }
    fn directory_staged(&mut self, path: &str) {
        self.staged.insert(path.to_lowercase());
    }
    fn can_delete_directory(&self, _: usize) -> Result<()> {
        Ok(())
    }
    fn allows_fork_add(&self) -> bool {
        true
    }
    fn can_set_attributes(&self, _: usize) -> Result<()> {
        Ok(())
    }
    fn check_attributes(
        &self,
        _: &[u8],
        _: Option<usize>,
        attributes: &FileAttributes,
    ) -> Result<FileAttributes> {
        for time in attributes.modified.iter().chain(&attributes.created) {
            stored_time(*time)?;
        }
        Ok(FileAttributes {
            dos_attributes: attributes.dos_attributes,
            ..FileAttributes::default()
        })
    }
    fn can_delete(&self, index: usize) -> Result<()> {
        self.check_forks(index)
    }
    fn delete_covers(&self, index: usize) -> Option<usize> {
        (self.members[index].1 == 0).then_some(index + 1)
    }
    fn can_replace(&self, index: usize) -> Result<()> {
        self.check_forks(index)?;
        let (at, slot) = self.members[index];
        let Some(fork) = self.entries[at].forks[slot] else {
            return Ok(());
        };
        match &self.streams[self.forks[fork].stream].fixed {
            None => Ok(()),
            Some(why) => Err(self.refuse(fork, why)),
        }
    }
    fn member(&self, bytes: &[u8], index: usize, limit: u64) -> Result<MemberData> {
        let (at, slot) = self.members[index];
        let Some(fork) = self.entries[at].forks[slot] else {
            return Ok(MemberData::Owned(Vec::new()));
        };
        let mut data = self.unpack(&self.list(bytes), bytes.len(), fork, limit)?;
        let stream = &self.streams[self.forks[fork].stream];
        let mut offset = 0;
        for slot in self.slots(stream) {
            let len = self.forks[slot[0]].len as usize;
            if slot.contains(&fork) {
                data.truncate(offset + len);
                data.drain(..offset);
                break;
            }
            offset += len;
        }
        Ok(MemberData::Owned(data))
    }
    // Attributes are in the catalog, which is packed.
    fn patches_while_writing(&self) -> bool {
        true
    }
    fn write_patched(
        &self,
        bytes: &[u8],
        changes: &BTreeMap<usize, Payload<'_>>,
        additions: &[(String, Vec<u8>)],
        deleted: &BTreeSet<usize>,
        edits: AttributeEdits,
        out: &mut dyn Write,
    ) -> Result<()> {
        self.encode(bytes, changes, additions, deleted, edits, out)
    }
    fn write(
        &self,
        bytes: &[u8],
        changes: &BTreeMap<usize, Payload<'_>>,
        additions: &[(String, Vec<u8>)],
        deleted: &BTreeSet<usize>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let edits = AttributeEdits::default();
        self.encode(bytes, changes, additions, deleted, edits, out)
    }
}

impl Editor {
    fn check_forks(&self, index: usize) -> Result<()> {
        let entry = &self.entries[self.members[index].0];
        if entry.other_forks {
            return Err(Error::edit(
                EditErrorKind::UnsupportedMember,
                &entry.path,
                "this file has a fork of unknown kind",
            ));
        }
        Ok(())
    }
}

fn validate_folders(path: &str, depth: usize) -> Result<()> {
    if depth > MAX_DEPTH {
        return Err(Error::edit(
            EditErrorKind::InvalidPath,
            path,
            "StuffIt X folders nested too deeply",
        ));
    }
    Ok(())
}

// Names are UTF-8 (5.6); the longest that Mac OS X had is the limit.
fn validate_name(name: &str, path: &str) -> Result<()> {
    if name.is_empty()
        || name.encode_utf16().count() > 255
        || name.eq_ignore_ascii_case("..namedfork")
        || crate::sanitize_path_component(name) != name
    {
        return Err(Error::edit(
            EditErrorKind::InvalidPath,
            path,
            "expected names of 1 to 255 characters",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
