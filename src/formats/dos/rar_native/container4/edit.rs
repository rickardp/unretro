use super::*;
use crate::edit::budget::Budget;
use crate::formats::dos::rar::edit::{RarEditor, Record, bad};

fn block(bytes: &[u8], at: usize) -> Result<(&[u8], u16)> {
    let rest = bytes.get(at..).ok_or_else(bad)?;
    let n = usize::from(u16_at(rest, 5).ok_or_else(bad)?);
    let head = rest.get(..n).filter(|h| h.len() >= 7).ok_or_else(bad)?;
    if crc16(&head[2..]) != u16_at(head, 0).unwrap() {
        return Err(bad());
    }
    Ok((head, u16_at(head, 3).unwrap()))
}

pub(crate) fn open(bytes: &[u8], budget: &mut Budget) -> Result<RarEditor> {
    let (main, flags) = block(bytes, SIGNATURE.len())?;
    if main[2] != TYPE_ARCHIVE
        || flags & !(0x10 | ARCHIVE_SOLID) != 0
        || main.len() != 13
        || main[7..] != [0; 6]
    {
        return Err(Error::unsupported(
            "multi-volume, protected or extended RAR main header",
        ));
    }
    let solid_archive = flags & ARCHIVE_SOLID != 0;
    let prefix = SIGNATURE.len() + main.len();
    let mut at = prefix;
    let mut records = Vec::new();
    while at < bytes.len() {
        let (h, flags) = block(bytes, at)?;
        if h[2] == TYPE_END {
            if flags & !0x4000 != 0 || h.len() != 7 || at + h.len() != bytes.len() {
                return Err(Error::unsupported("extended RAR end record"));
            }
            break;
        }
        if h[2] != TYPE_FILE
            || flags & !(HAS_DATA | FILE_DIRECTORY | FILE_EXT_TIME | FILE_SOLID) != 0
        {
            return Err(Error::unsupported(
                "extended, encrypted or split RAR member",
            ));
        }
        let payload_start = at + h.len();
        let size = u32_at(h, 7).ok_or_else(bad)? as usize;
        let end = payload_start
            .checked_add(size)
            .filter(|&n| n <= bytes.len())
            .ok_or_else(bad)?;
        let part =
            parse_file_header(h, flags, 0, payload_start..end, false, false).ok_or_else(bad)?;
        if part.optional_area_dropped
            || part.name.is_empty()
            || !part.name.is_ascii()
            || part.name.contains(&0)
        {
            return Err(Error::unsupported(
                "ambiguous RAR name or malformed extended time",
            ));
        }
        let tail = &h[32 + part.name.len()..];
        if flags & FILE_EXT_TIME != 0 {
            let flags = u16_at(tail, 0).ok_or_else(bad)?;
            let mut want = 2;
            for i in 0..4 {
                let g = (flags >> (12 - i * 4)) & 15;
                if g & 8 != 0 {
                    want += usize::from(g & 3) + if i == 0 { 0 } else { 4 };
                }
            }
            if tail.len() != want {
                return Err(Error::unsupported("unknown classic RAR header tail"));
            }
        } else if !tail.is_empty() {
            return Err(Error::unsupported("unknown classic RAR header tail"));
        }
        budget.charge(1, part.name.len(), 0)?;
        let name = std::str::from_utf8(part.name).unwrap().replace('\\', "/");
        let directory = (part.unpack_version >= 20 && flags & FILE_DIRECTORY == FILE_DIRECTORY)
            || (part.host_os == 3 && part.attributes & 0xf000 == 0x4000)
            || (part.host_os != 3 && part.attributes & 0x10 != 0);
        let regular = match part.host_os {
            0..=2 => part.attributes & 0x418 == 0,
            // Without a file type it is a file, as for the reader.
            3 => matches!(part.attributes & 0xf000, 0 | 0x8000) && part.attributes & 0o6000 == 0,
            _ => false,
        };
        let stored = part.method == METHOD_STORED;
        if stored && part.unpacked_size != size as u64 {
            return Err(bad());
        }
        let supported = if stored {
            part.unpack_version <= 36
        } else {
            (0x31..=0x35).contains(&part.method)
                && matches!(part.unpack_version, 13 | 15 | 20 | 26 | 29 | 36)
        };
        let replaceable = !directory && regular && supported;
        records.push(Record {
            name,
            directory,
            replaceable,
            codec: (!stored).then_some(part.unpack_version),
            unpacked: part.unpacked_size,
            solid: if part.unpack_version <= 15 {
                solid_archive
            } else {
                flags & FILE_SOLID != 0
            },
            group: 0,
            starts_with_ppmd: matches!(part.unpack_version, 29 | 36)
                && bytes[payload_start..end]
                    .first()
                    .is_some_and(|b| b & 0x80 != 0),
            start: at,
            payload: payload_start..end,
            crc: Some(part.crc32),
            modified: part.times[0].and_then(crate::formats::dos::rar::rar4_modified),
            five: None,
        });
        at = end;
    }
    Ok(RarEditor {
        prefix,
        end: at,
        records,
        layout: crate::formats::dos::rar::Layout::Rar4,
        decoded: Default::default(),
    })
}
