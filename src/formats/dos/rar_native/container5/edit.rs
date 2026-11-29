use super::*;
use crate::edit::budget::Budget;
use crate::formats::dos::rar::edit::{Five, RarEditor, Record, bad};

pub(crate) fn open(bytes: &[u8], budget: &mut Budget) -> Result<RarEditor> {
    let main = read_block(bytes, SIGNATURE.len()).map_err(|_| bad())?;
    let single_zero = |body: &[u8]| {
        let mut f = Fields::new(body);
        f.vint() == Some(0) && f.remaining() == 0
    };
    let mut archive = Fields::new(main.body);
    if main.kind != 1
        || main.flags & !5 != 0
        || main.data_size != 0
        || !matches!(archive.vint(), Some(0 | ARCHIVE_SOLID))
        || archive.remaining() != 0
    {
        return Err(Error::unsupported(
            "multi-volume, locked, or extended RAR5 archive",
        ));
    }
    // Zero offsets are placeholders. Live offsets point to position-sensitive
    // service records, which require a separate quick-open/recovery writer.
    let mut main_extras = Records::new(main.extra);
    for (kind, mut fields) in main_extras.by_ref() {
        match kind {
            1 => {
                let flags = fields.vint().ok_or_else(bad)?;
                if flags & !3 != 0
                    || (0..flags.count_ones()).any(|_| fields.vint() != Some(0))
                    || fields.remaining() != 0
                {
                    return Err(Error::unsupported("active RAR5 archive locator"));
                }
            }
            2 => (), // Archive name and creation time are position independent.
            _ => return Err(Error::unsupported("unknown RAR5 archive extra record")),
        }
    }
    if main_extras.damaged {
        return Err(bad());
    }
    let prefix = main.data_start;
    let mut at = prefix;
    let mut records = Vec::new();
    loop {
        let b = read_block(bytes, at).map_err(|_| bad())?;
        if b.kind == 5 {
            if b.flags & !4 != 0 || b.data_start != bytes.len() || !single_zero(b.body) {
                return Err(Error::unsupported("extended RAR5 end record"));
            }
            break;
        }
        if b.kind != 2 || b.flags & !3 != 0 {
            return Err(Error::unsupported(
                "RAR5 service, encrypted or split record",
            ));
        }
        let header = parse_file_header_fields(b.body, true).ok_or_else(bad)?;
        if header.name.is_empty() || !header.name.is_ascii() {
            return Err(Error::unsupported("ambiguous RAR5 member name"));
        }
        if header.flags & !7 != 0 {
            return Err(Error::unsupported("unknown-size RAR5 member"));
        }
        let mut extras = Records::new(b.extra);
        let mut time = false;
        let mut hash_offset = None;
        for (kind, fields) in extras.by_ref() {
            if kind == 2 && hash_offset.is_none() {
                let mut hash = fields;
                if hash.vint() != Some(0) || hash.remaining() != 32 {
                    return Err(bad());
                }
                hash_offset = Some(hash.data.as_ptr() as usize - b.extra.as_ptr() as usize);
                continue;
            }
            if kind != 3 || time {
                return Err(Error::unsupported("unsupported RAR5 file extra record"));
            }
            let mut fields = fields;
            let f = fields.vint().ok_or_else(bad)?;
            let stamps = ((f >> 1) & 7).count_ones() as usize;
            let size = if f & 1 != 0 {
                4 + 4 * usize::from(f & 16 != 0)
            } else {
                8
            };
            if f & !31 != 0 || fields.remaining() != stamps * size {
                return Err(bad());
            }
            time = true;
        }
        if extras.damaged {
            return Err(bad());
        }
        let end = b.data_end(bytes.len()).ok_or_else(bad)?;
        budget.charge(1, header.name.len(), 0)?;
        let name = std::str::from_utf8(header.name).unwrap();
        if name.contains('\\') {
            return Err(Error::unsupported("ambiguous RAR5 path separator"));
        }
        let dir = header.flags & 1 != 0;
        let regular = match header.host_os {
            0 => header.attributes & 0x418 == 0,
            1 => header.attributes & 0xf000 == 0x8000 && header.attributes & 0o6000 == 0,
            _ => false,
        };
        let compression = Compression::parse(header.compression);
        let stored = compression.method == 0;
        if stored && b.data_size != header.unpacked_size {
            return Err(bad());
        }
        let replaceable = regular && !dir && compression.is_supported();
        records.push(Record {
            name: name.to_owned(),
            directory: dir,
            replaceable,
            codec: (!stored).then_some(u8::from(compression.algorithm == Some(Algorithm::Rar70))),
            unpacked: header.unpacked_size,
            solid: compression.solid,
            group: 0,
            starts_with_ppmd: false,
            start: at,
            payload: b.data_start..end,
            crc: header.crc32,
            five: Some(Five {
                compression: header.compression,
                has_crc: header.crc32.is_some(),
                hash_offset,
                host: header.host_os,
                attrs: header.attributes,
                mtime: header.mtime,
                extra: b.data_start - b.extra.len()..b.data_start,
            }),
        });
        at = end;
    }
    Ok(RarEditor {
        prefix,
        end: at,
        records,
        layout: crate::formats::dos::rar::Layout::Rar5,
        decoded: Default::default(),
    })
}

pub(crate) fn write_padded_header(
    original: &[u8],
    size: usize,
    out: &mut dyn std::io::Write,
) -> Result<()> {
    use crate::formats::dos::rar::edit::{put_vint_width, write_five_header};
    let mut fields = Fields::new(original.get(4..).ok_or_else(bad)?);
    let len = fields.vint().ok_or_else(bad)?;
    let size_width = original.len() - 4 - fields.remaining();
    let header = fields.bytes(len).ok_or_else(bad)?;
    let mut fields = Fields::new(header);
    fields.vint().ok_or_else(bad)?;
    let flags = fields.vint().ok_or_else(bad)?;
    if flags & HEADER_EXTRA != 0 {
        fields.vint().ok_or_else(bad)?;
    }
    let before = fields.remaining();
    fields.vint().ok_or_else(bad)?;
    let mut amended = header[..header.len() - before].to_vec();
    put_vint_width(&mut amended, size as u64, before - fields.remaining());
    amended.extend_from_slice(fields.data);
    write_five_header(&amended, size_width, out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extending_packed_data_preserves_padded_header_fields() {
        // Size, type, flags, and data length all use valid overlong vints.
        let original = [0, 0, 0, 0, 0x88, 0, 0x82, 0, 0x82, 0, 0x85, 0, 4, 7];
        let mut result = Vec::new();
        write_padded_header(&original, 64, &mut result).unwrap();
        assert_eq!(&result[4..10], &original[4..10]);
        assert_eq!(&result[10..], &[0xc0, 0, 4, 7]);
        let b = read_block(&result, 0).unwrap();
        assert_eq!((b.kind, b.flags, b.data_size), (2, 2, 64));
        assert_eq!(b.body, [4, 7]);

        let mut larger = Vec::new();
        write_padded_header(&original, 16384, &mut larger).unwrap();
        let b = read_block(&larger, 0).unwrap();
        assert_eq!((b.data_size, b.body), (16384, [4, 7].as_slice()));
    }
}
