//! File packed by Microsoft `COMPRESS.EXE` (`SZDD`, `SZ`, `KWAJ`) reader.
//!
//! Written from the format description in `docs/mscompress/`.

mod lzh;
mod lzss;
mod mszip;

use crate::compat::{String, Vec, format};
use crate::error::{Error, Result};
use crate::limits::OutputBudget;
use crate::sanitize_path_component;
use crate::{Container, ContainerFormat, ContainerInfo, Entry};

use super::listing::{
    Decoded, Listing, Member, Members, NO_MEMORY, OVER_BUDGET, copy_of, decode_name, le16, le32,
    slice,
};

const SZDD: &[u8] = b"SZDD\x88\xF0\x27\x33";
const KWAJ: &[u8] = b"KWAJ\x88\xF0\x27\xD1";
// The number of the part follows, or `SZ_FIRST`.
const SZ: &[u8] = b"SZ \x88\xF0\x27\x33";
const SZ_FIRST: u8 = 0xD1;
const SZ_MAX_PART: u8 = 9;

const SZDD_HEADER: usize = 14;
const SZ_HEADER: usize = 12;
const SZ_PART_HEADER: usize = 8;
const KWAJ_HEADER: usize = 14;

const HAS_SIZE: u16 = 1;
const HAS_UNKNOWN: u16 = 2;
const HAS_DATA: u16 = 4;
const HAS_NAME: u16 = 8;
const HAS_EXTENSION: u16 = 16;

// Bytes allowed per input byte. DEFLATE has the highest ratio, 1032.
const OUTPUT_RATIO: u64 = 1032;

const TRUNCATED: &str = "ends before its last byte";
const DAMAGED: &str = "has damaged compressed data";
const UNSUPPORTED: &str = "uses an unsupported compression method";
const LATER_PART: &str = "is a later part of a split file, whose first part is not available";
const NO_NEXT_PART: &str = "ends before its last byte, or goes on in a file that is not available";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Method {
    Stored,
    Xor,
    // Position in the ring buffer of the first byte.
    Lzss(usize),
    Lzh,
    MsZip,
    Unknown,
}

impl Method {
    const fn name(self) -> &'static str {
        match self {
            Self::Stored => "stored",
            Self::Xor => "xor",
            Self::Lzss(_) => "lzss",
            Self::Lzh => "lz+huffman",
            Self::MsZip => "mszip",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Szdd,
    // Part of a split file, or the only one; counted from 1.
    Sz(u8),
    Kwaj,
}

struct Header {
    kind: Kind,
    method: Method,
    // Offset of the compressed data.
    start: usize,
    size: Option<u32>,
    // Last character of the name; 0 if not recorded.
    missing: u8,
    name: Option<String>,
    extension: Option<String>,
}

impl Header {
    fn read(data: &[u8]) -> Option<Self> {
        let mut header = Self {
            kind: Kind::Szdd,
            method: Method::Unknown,
            start: SZDD_HEADER,
            size: None,
            missing: 0,
            name: None,
            extension: None,
        };
        if data.starts_with(SZDD) {
            header.method = match *data.get(8)? {
                b'A' => Method::Lzss(lzss::WINDOW - 16),
                b'B' => Method::Lzss(lzss::WINDOW - 18),
                _ => Method::Unknown,
            };
            header.missing = *data.get(9)?;
            header.size = Some(le32(data, 10)?);
        } else if data.starts_with(SZ) {
            header.method = Method::Lzss(lzss::WINDOW - 18);
            match *data.get(SZ.len())? {
                SZ_FIRST => {
                    header.kind = Kind::Sz(1);
                    header.start = SZ_HEADER;
                    header.size = Some(le32(data, 8)?);
                }
                part @ 2..=SZ_MAX_PART => {
                    header.kind = Kind::Sz(part);
                    header.start = SZ_PART_HEADER;
                }
                _ => return None,
            }
        } else if data.starts_with(KWAJ) {
            header.kind = Kind::Kwaj;
            header.method = match le16(data, 8)? {
                0 => Method::Stored,
                1 => Method::Xor,
                2 => Method::Lzss(lzss::WINDOW - 18),
                3 => Method::Lzh,
                4 => Method::MsZip,
                _ => Method::Unknown,
            };
            header.start = usize::from(le16(data, 10)?);
            let flags = le16(data, 12)?;
            let extensions = data.get(KWAJ_HEADER..header.start)?;
            // The data can be found without the extensions.
            let _ = header.read_extensions(extensions, flags);
        } else {
            return None;
        }
        (header.start <= data.len()).then_some(header)
    }

    fn read_extensions(&mut self, mut rest: &[u8], flags: u16) -> Option<()> {
        if flags & HAS_SIZE != 0 {
            self.size = Some(le32(rest, 0)?);
            rest = &rest[4..];
        }
        if flags & HAS_UNKNOWN != 0 {
            rest = rest.get(2..)?;
        }
        if flags & HAS_DATA != 0 {
            let len = usize::from(le16(rest, 0)?);
            rest = &rest[2 + slice(rest, 2, len)?.len()..];
        }
        if flags & HAS_NAME != 0 {
            self.name = take_string(&mut rest, 8)?;
        }
        if flags & HAS_EXTENSION != 0 {
            self.extension = take_string(&mut rest, 3)?;
        }
        Some(())
    }

    // Name of the file inside one that is called `outer`.
    fn inner_name(&self, outer: &str) -> String {
        let stem = outer.strip_suffix(['_', '$']);
        let mut name = String::from(stem.unwrap_or(outer));
        if self.missing > b' ' && stem.is_some() {
            if let Some(missing) = decode_name(&[self.missing]).chars().next() {
                name.push(with_case_of(missing, &name));
            }
        }
        if self.name.is_some() || self.extension.is_some() {
            let (base, extension) = name
                .rsplit_once('.')
                .map_or((name.as_str(), ""), |(base, extension)| (base, extension));
            name = format!(
                "{}.{}",
                self.name.as_deref().unwrap_or(base),
                self.extension.as_deref().unwrap_or(extension)
            );
        }
        // A DOS name with an empty extension.
        let name = name.strip_suffix('.').unwrap_or(&name);
        if name.is_empty() {
            return String::from("_");
        }
        sanitize_path_component(name)
    }
}

// A string of at most `max` bytes and its terminator; `Some(None)` if empty.
#[allow(clippy::option_option)]
fn take_string(rest: &mut &[u8], max: usize) -> Option<Option<String>> {
    let len = rest.iter().take(max + 1).position(|&byte| byte == 0)?;
    let (raw, after) = rest.split_at(len);
    *rest = &after[1..];
    Some((len > 0).then(|| decode_name(raw)))
}

// `c` in the case of the last letter of `name`.
fn with_case_of(c: char, name: &str) -> char {
    match name.chars().rev().find(|c| c.is_alphabetic()) {
        Some(letter) if letter.is_uppercase() => {
            let mut upper = c.to_uppercase();
            upper.next().filter(|_| upper.next().is_none()).unwrap_or(c)
        }
        Some(letter) if letter.is_lowercase() => {
            let mut lower = c.to_lowercase();
            lower.next().filter(|_| lower.next().is_none()).unwrap_or(c)
        }
        _ => c,
    }
}

// Decodes all of `data`, which has `size` bytes unpacked if that is recorded.
fn decode(method: Method, data: &[u8], size: Option<u32>, budget: usize) -> Decoded<Vec<u8>> {
    let size = match size {
        Some(size) => Some(
            usize::try_from(size)
                .ok()
                .filter(|&size| size <= budget)
                .ok_or(OVER_BUDGET)?,
        ),
        None => None,
    };
    match method {
        Method::Stored | Method::Xor => {
            let mut out = copy_of(match size {
                Some(size) => data.get(..size).ok_or(TRUNCATED)?,
                None => data,
            })?;
            if method == Method::Xor {
                for byte in &mut out {
                    *byte ^= 0xFF;
                }
            }
            Ok(out)
        }
        Method::Lzss(start) => lzss::decode(data, start, size, budget),
        Method::Lzh => lzh::decode(data, size, budget),
        Method::MsZip => mszip::decode(data, size, budget),
        Method::Unknown => Err(UNSUPPORTED),
    }
}

// Name of a part of the split file `first`.
fn part_name(first: &str, part: u8) -> Option<String> {
    let stem = first.strip_suffix(['_', '$'])?;
    Some(format!("{stem}{part}"))
}

/// Check if data is a file packed by `COMPRESS.EXE`.
#[must_use]
pub fn is_mscompress_file(data: &[u8]) -> bool {
    Header::read(data).is_some()
}

/// Position of the file `name` in a set that another file, which `has_file`
/// finds, is read through; `None` for a file to be opened on its own.
#[must_use]
pub fn volume_position(name: &str, data: &[u8], has_file: &dyn Fn(&str) -> bool) -> Option<usize> {
    if !data.starts_with(SZ) {
        return None;
    }
    let part = *data
        .get(SZ.len())
        .filter(|part| (2..=SZ_MAX_PART).contains(*part))?;
    let stem = name.strip_suffix(char::from(b'0' + part))?;
    ['$', '_']
        .iter()
        .any(|mark| has_file(&format!("{stem}{mark}")))
        .then(|| usize::from(part) - 1)
}

/// Read-only file packed by Microsoft `COMPRESS.EXE`, which holds one file.
pub struct MsCompressContainer {
    prefix: String,
    consumed: Vec<String>,
    members: Members,
}

impl MsCompressContainer {
    /// Open `data`, a file called `name`. `sibling` is asked for the other
    /// parts of a split file by name, in the same directory as `name`.
    ///
    /// # Errors
    ///
    /// Fails if `data` is not in this format, or if `depth` is zero.
    pub fn from_bytes_with_siblings(
        data: &[u8],
        prefix: String,
        depth: u32,
        name: &str,
        sibling: &dyn Fn(&str) -> Option<Vec<u8>>,
    ) -> Result<Self> {
        if depth == 0 {
            return Err(Error::MaxDepthExceeded);
        }
        let header = Header::read(data)
            .ok_or_else(|| Error::invalid_format("Not a file packed by COMPRESS.EXE"))?;
        let path = header.inner_name(name);
        let packed = &data[header.start..];
        let mut consumed = Vec::new();
        let decoded = match header.kind {
            Kind::Sz(1) => decode_parts(&header, packed, name, sibling, &mut consumed),
            Kind::Sz(_) => Err(LATER_PART),
            _ => decode(header.method, packed, header.size, allowance(packed.len())),
        };

        let mut listing = Listing::new(data.len());
        match decoded {
            Ok(data) => listing.add(Member {
                path,
                data,
                method: header.method.name(),
                modified: None,
            }),
            Err(why) => listing.skip(&path, why),
        }
        Ok(Self {
            prefix,
            consumed,
            members: listing.finish(),
        })
    }

    // Names, as passed to `sibling`, of the files that were used.
    pub(crate) fn consumed_siblings(&self) -> &[String] {
        &self.consumed
    }
}

fn allowance(input_len: usize) -> usize {
    let budget = OutputBudget::for_input(input_len, OUTPUT_RATIO);
    usize::try_from(budget.remaining()).unwrap_or(usize::MAX)
}

// A split file is cut anywhere, so that the parts are decoded as one.
fn decode_parts(
    header: &Header,
    first: &[u8],
    name: &str,
    sibling: &dyn Fn(&str) -> Option<Vec<u8>>,
    consumed: &mut Vec<String>,
) -> Decoded<Vec<u8>> {
    let mut joined = Vec::new();
    for part in 2..=SZ_MAX_PART {
        let packed = if joined.is_empty() { first } else { &joined };
        let decoded = decode(header.method, packed, header.size, allowance(packed.len()));
        if decoded != Err(TRUNCATED) {
            return decoded;
        }
        let next = part_name(name, part).ok_or(NO_NEXT_PART)?;
        let data = sibling(&next)
            .filter(|data| data.starts_with(SZ) && data.get(SZ.len()).copied() == Some(part))
            .ok_or(NO_NEXT_PART)?;
        let more = &data[SZ_PART_HEADER..];
        let missing = if joined.is_empty() { first } else { &[] };
        joined
            .try_reserve(missing.len().saturating_add(more.len()))
            .map_err(|_| NO_MEMORY)?;
        joined.extend_from_slice(missing);
        joined.extend_from_slice(more);
        consumed.push(next);
    }
    decode(header.method, &joined, header.size, allowance(joined.len()))
}

impl Container for MsCompressContainer {
    fn prefix(&self) -> &str {
        &self.prefix
    }

    fn visit(&self, visitor: &mut dyn FnMut(&Entry<'_>) -> Result<bool>) -> Result<()> {
        self.members.visit(&self.prefix, visitor)
    }

    fn skipped_entries(&self) -> Option<String> {
        self.members.skipped.clone()
    }

    fn info(&self) -> ContainerInfo {
        ContainerInfo {
            path: self.prefix.clone(),
            format: ContainerFormat::MsCompress,
            entry_count: Some(self.members.len()),
        }
    }

    fn get_file(&self, path: &str) -> Option<&[u8]> {
        self.members.get(path)
    }
}

#[cfg(test)]
mod tests;
