// What the installer readers share: little-endian fields, names, and a list of
// decoded members.

use crate::compat::{String, Vec, format};
use crate::error::Result;
use crate::limits::OutputBudget;
use crate::{Entry, Metadata, Timestamp};

// Bytes allowed per input byte. A DCL copy of 518 bytes takes at least 22
// bits, which is less than this.
pub(crate) const OUTPUT_RATIO: u64 = 256;

pub(crate) fn slice(data: &[u8], at: usize, len: usize) -> Option<&[u8]> {
    data.get(at..at.checked_add(len)?)
}

pub(crate) fn le16(data: &[u8], at: usize) -> Option<u16> {
    let bytes = data.get(at..)?.first_chunk()?;
    Some(u16::from_le_bytes(*bytes))
}

pub(crate) fn le32(data: &[u8], at: usize) -> Option<u32> {
    let bytes = data.get(at..)?.first_chunk()?;
    Some(u32::from_le_bytes(*bytes))
}

// A 32-bit offset or size.
pub(crate) fn le32_size(data: &[u8], at: usize) -> Option<usize> {
    usize::try_from(le32(data, at)?).ok()
}

// Windows-1252 from 0x80 to 0x9F; 0 where it assigns nothing.
const WINDOWS_1252: [u16; 32] = [
    0x20AC, 0, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021, 0x02C6, 0x2030, 0x0160, 0x2039,
    0x0152, 0, 0x017D, 0, 0, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014, 0x02DC,
    0x2122, 0x0161, 0x203A, 0x0153, 0, 0x017E, 0x0178,
];

// The code page is not recorded. Names with bytes that Windows-1252 does not
// assign are taken for DOS ones.
pub(crate) fn decode_name(raw: &[u8]) -> String {
    let windows: Option<String> = raw
        .iter()
        .map(|&byte| match byte {
            0x80..=0x9F => char::from_u32(u32::from(WINDOWS_1252[usize::from(byte - 0x80)]))
                .filter(|&c| c != '\0'),
            _ => Some(char::from(byte)),
        })
        .collect();
    windows.unwrap_or_else(|| super::arj::decode_cp437(raw))
}

// `path`, which has `\` separators, as a relative path safe to join.
pub(crate) fn clean_path(path: &str) -> String {
    let parts: Vec<&str> = path
        .split(['\\', '/'])
        .filter(|part| !part.is_empty() && *part != ".")
        .collect();
    if parts.is_empty() {
        return String::from("_");
    }
    crate::sanitize_archive_path(&parts.join("/")).into_owned()
}

pub(crate) struct Member {
    pub path: String,
    pub data: Vec<u8>,
    pub method: &'static str,
    pub modified: Option<Timestamp>,
}

// Decoded members, and why others are missing.
pub(crate) struct Listing {
    members: Vec<Member>,
    budget: OutputBudget,
    problems: usize,
    first_problem: String,
}

impl Listing {
    pub(crate) fn new(input_len: usize) -> Self {
        Self {
            members: Vec::new(),
            budget: OutputBudget::for_input(input_len, OUTPUT_RATIO),
            problems: 0,
            first_problem: String::new(),
        }
    }

    pub(crate) fn add(&mut self, member: Member) {
        self.members.push(member);
    }

    pub(crate) fn note(&mut self, problem: impl FnOnce() -> String) {
        if self.problems == 0 {
            self.first_problem = problem();
        }
        self.problems += 1;
    }

    pub(crate) fn skip(&mut self, path: &str, why: &str) {
        self.note(|| format!("'{path}' {why}"));
    }

    // Bytes that may still be decoded.
    pub(crate) fn allowance(&self) -> usize {
        usize::try_from(self.budget.remaining()).unwrap_or(usize::MAX)
    }

    pub(crate) fn charge(&mut self, bytes: usize) -> Decoded<()> {
        self.budget.charge(bytes, "").map_err(|_| OVER_BUDGET)
    }

    pub(crate) fn finish(self) -> Members {
        let index =
            crate::formats::PathIndex::new(self.members.iter().map(|member| member.path.as_str()));
        let skipped = match self.problems {
            0 => None,
            1 => Some(self.first_problem),
            more => Some(format!("{} (and {} more)", self.first_problem, more - 1)),
        };
        Members {
            members: self.members,
            index,
            skipped,
        }
    }
}

pub(crate) struct Members {
    members: Vec<Member>,
    pub index: crate::formats::PathIndex,
    pub skipped: Option<String>,
}

impl Members {
    pub(crate) fn len(&self) -> usize {
        self.members.len()
    }

    pub(crate) fn visit(
        &self,
        prefix: &str,
        visitor: &mut dyn FnMut(&Entry<'_>) -> Result<bool>,
    ) -> Result<()> {
        for member in &self.members {
            let path = format!("{prefix}/{}", member.path);
            let metadata = Metadata::new()
                .with_compression_method(member.method)
                .with_modified(member.modified);
            let entry = Entry::new(&path, prefix, &member.data).with_metadata(&metadata);
            if !visitor(&entry)? {
                break;
            }
        }
        Ok(())
    }

    pub(crate) fn get(&self, path: &str) -> Option<&[u8]> {
        let index = self.index.find(path)?;
        Some(&self.members.get(index)?.data)
    }
}

pub(crate) type Decoded<T> = core::result::Result<T, &'static str>;

pub(crate) const OVER_BUDGET: &str = "exceeds the size budget for this archive";
pub(crate) const NO_MEMORY: &str = "cannot be allocated";

pub(crate) fn copy_of(data: &[u8]) -> Decoded<Vec<u8>> {
    let mut copy = Vec::new();
    copy.try_reserve_exact(data.len()).map_err(|_| NO_MEMORY)?;
    copy.extend_from_slice(data);
    Ok(copy)
}
