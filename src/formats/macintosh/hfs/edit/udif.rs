use super::super::UdifBlockType;
use super::{Budget, big, invalid, long, unsupported};
use crate::{
    Result,
    edit::Payload,
    formats::common::crc32::{crc32, crc32_update},
};
use std::{
    io::{self, Read, Write},
    ops::Range,
};

const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub(super) struct Udif {
    xml: Range<usize>,
    encoded_table: Range<usize>,
    table: Vec<u8>,
}

fn checksum(bytes: &[u8], at: usize) -> Result<u32> {
    if long(bytes, at) != 2 || long(bytes, at + 4) != 32 {
        return Err(unsupported());
    }
    Ok(long(bytes, at + 8) as u32)
}

fn block_type(run: &[u8]) -> Result<UdifBlockType> {
    UdifBlockType::from_u32(long(run, 0) as u32).ok_or_else(unsupported)
}

fn expand_run(
    kind: UdifBlockType,
    stored: &[u8],
    target: &mut [u8],
    budget: &mut Budget,
) -> Result<()> {
    use crate::formats::common::{
        bzip2::encode::StreamLayout,
        xz_decode::{encode::count_streams, xz_decode},
        zlib::zlib_decode_exact,
    };
    let size = target.len() as u64;
    let decoded = match kind {
        UdifBlockType::Raw if stored.len() == target.len() => {
            target.copy_from_slice(stored);
            return Ok(());
        }
        UdifBlockType::Adc if super::super::adc_decompress(stored, target)? == target.len() => {
            return Ok(());
        }
        UdifBlockType::Zlib if zlib_decode_exact(stored, target)? == stored.len() => return Ok(()),
        UdifBlockType::Bz2 => {
            let (layout, data) =
                StreamLayout::parse(stored, size, |count| budget.check_members(count - 1))?;
            budget.charge(layout.len() - 1, 0, 0)?;
            data
        }
        UdifBlockType::Lzma => {
            budget.charge(count_streams(stored)? - 1, 0, 0)?;
            xz_decode(stored, size, size)?.data
        }
        _ => return Err(unsupported()),
    };
    if decoded.len() != target.len() {
        return Err(invalid());
    }
    target.copy_from_slice(&decoded);
    Ok(())
}

fn write_run(kind: UdifBlockType, old: &[u8], data: &[u8], out: &mut dyn Write) -> Result<()> {
    use crate::formats::common::{
        bzip2::encode::StreamLayout, xz_decode::encode::encode_streams_like,
    };
    match kind {
        UdifBlockType::Raw => out.write_all(data)?,
        UdifBlockType::Adc => {
            out.write_all(&crate::formats::macintosh::image_encode::adc_chunk(data))?
        }
        UdifBlockType::Zlib => {
            let level = [1, 3, 6, 9][usize::from(old[1] >> 6)];
            let mut encoder = flate2::write::ZlibEncoder::new(out, flate2::Compression::new(level));
            encoder.write_all(data)?;
            encoder.finish()?;
        }
        UdifBlockType::Bz2 => {
            let (layout, _) = StreamLayout::parse(old, data.len() as u64, |_| Ok(()))?;
            layout.encode(&Payload::Slice(data), out)?;
        }
        UdifBlockType::Lzma => encode_streams_like(old, &Payload::Slice(data), out)?,
        _ => return Err(unsupported()),
    }
    Ok(())
}

struct DataFork<'a> {
    out: &'a mut dyn Write,
    size: u64,
    crc: u32,
}

impl Write for DataFork<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let n = self.out.write(data)?;
        self.size += n as u64;
        self.crc = crc32_update(self.crc, &data[..n]);
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}

impl Udif {
    pub(super) fn open(src: &[u8], budget: &mut Budget) -> Result<(Vec<u8>, Self)> {
        let trailer = &src[src.len() - 512..];
        let data_len = big(trailer, 32)?;
        let xml_len = big(trailer, 224)?;
        if long(trailer, 4) != 4
            || long(trailer, 8) != 512
            || big(trailer, 16)? != 0
            || big(trailer, 24)? != 0
            || big(trailer, 40)? != 0
            || big(trailer, 48)? != 0
            || long(trailer, 56) != 1
            || long(trailer, 60) != 1
            || big(trailer, 216)? != data_len
            || data_len.checked_add(xml_len) != Some(src.len() - 512)
            || trailer[232..352].iter().any(|&b| b != 0)
        {
            return Err(unsupported());
        }
        let xml = data_len..src.len() - 512;
        let text = std::str::from_utf8(&src[xml.clone()]).map_err(|_| invalid())?;
        // Restrict edits to a whole-volume blkx with optional opaque plst resources.
        for (i, tag) in text.match_indices("<key>") {
            let rest = &text[i + tag.len()..];
            let key = rest.split_once("</key>").ok_or_else(invalid)?.0;
            if !matches!(
                key,
                "resource-fork"
                    | "blkx"
                    | "Attributes"
                    | "CFName"
                    | "Data"
                    | "ID"
                    | "Name"
                    | "plst"
            ) {
                return Err(unsupported());
            }
        }
        let key = "<key>blkx</key>";
        let (before, after) = text.split_once(key).ok_or_else(unsupported)?;
        if after.contains(key) {
            return Err(unsupported());
        }
        let array = after
            .trim_start()
            .strip_prefix("<array>")
            .and_then(|s| s.split_once("</array>"))
            .ok_or_else(unsupported)?
            .0;
        if array.matches("<dict>").count() != 1 || array.matches("<data>").count() != 1 {
            return Err(unsupported());
        }
        let field = array
            .split_once("<data>")
            .and_then(|(_, s)| s.split_once("</data>"))
            .ok_or_else(unsupported)?
            .0;
        let start = before.len() + key.len() + after.find("<data>").ok_or_else(invalid)? + 6;
        let encoded_table = xml.start + start..xml.start + start + field.len();
        let symbols = field.bytes().filter(|c| !c.is_ascii_whitespace()).count();
        budget.charge(0, 0, symbols as u64)?;
        let table = super::super::decode_base64(field)?
            .into_boxed_slice()
            .into_vec();
        if table.len() < 244
            || symbols != table.len().div_ceil(3) * 4
            || &table[..4] != b"mish"
            || long(&table, 4) != 1
            || big(&table, 8)? != 0
            || big(&table, 24)? != 0
            || big(&table, 16)? != big(trailer, 492)?
            || (table.len() - 204) % 40 != 0
            || long(&table, 200) != (table.len() - 204) / 40
        {
            return Err(unsupported());
        }
        let sectors = big(&table, 16)?;
        let size = sectors.checked_mul(512).ok_or_else(invalid)?;
        crate::limits::checked_output_size(size as u64, "UDIF")?;
        budget.charge(0, 0, size as u64)?;
        let table_crc = checksum(&table, 64)?;
        if checksum(trailer, 80)? != crc32(&src[..data_len])
            || checksum(trailer, 352)? != crc32(&table_crc.to_be_bytes())
        {
            return Err(invalid());
        }
        let mut decode_budget = super::super::chunk_budget(src.len());
        super::super::charge_chunk(&mut decode_budget, size, "UDIF")?;
        let mut plain = crate::limits::zeroed_buffer(size, "UDIF")?;
        let (mut sector, mut cursor) = (0usize, 0usize);
        for (index, run) in table[204..].chunks_exact(40).enumerate() {
            let kind = block_type(run)?;
            let count = big(run, 16)?;
            let length = big(run, 32)?;
            if big(run, 8)? != sector || big(run, 24)? != cursor {
                return Err(unsupported());
            }
            if index + 1 == long(&table, 200) {
                if kind != UdifBlockType::Terminator
                    || count != 0
                    || length != 0
                    || sector != sectors
                    || cursor != data_len
                {
                    return Err(invalid());
                }
                break;
            }
            let next = sector
                .checked_add(count)
                .filter(|&n| n <= sectors)
                .ok_or_else(invalid)?;
            let end = cursor
                .checked_add(length)
                .filter(|&n| n <= data_len)
                .ok_or_else(invalid)?;
            if count == 0 || length == 0 {
                return Err(unsupported());
            }
            let target = &mut plain[sector * 512..next * 512];
            let stored = &src[cursor..end];
            expand_run(kind, stored, target, budget)?;
            cursor = end;
            sector = next;
        }
        if crc32(&plain) != table_crc {
            return Err(invalid());
        }
        Ok((
            plain,
            Self {
                xml,
                encoded_table,
                table,
            },
        ))
    }

    pub(super) fn write(
        &self,
        src: &[u8],
        plain: &[u8],
        updated: &mut std::fs::File,
        out: &mut dyn Write,
    ) -> Result<()> {
        let mut table = self.table.clone();
        let mut fork = DataFork {
            out,
            size: 0,
            crc: u32::MAX,
        };
        let mut disk_crc = u32::MAX;
        for run in table[204..].chunks_exact_mut(40) {
            let old_at = big(run, 24)?;
            let old_len = big(run, 32)?;
            let start = fork.size;
            run[24..32].copy_from_slice(&start.to_be_bytes());
            let kind = block_type(run)?;
            if kind == UdifBlockType::Terminator {
                break;
            }
            let len = big(run, 16)? * 512;
            let at = big(run, 8)? * 512;
            let mut data = vec![0; len];
            updated.read_exact(&mut data)?;
            disk_crc = crc32_update(disk_crc, &data);
            let old = &src[old_at..old_at + old_len];
            if data == plain[at..at + len] {
                fork.write_all(old)?;
            } else {
                write_run(kind, old, &data, &mut fork)?;
            }
            run[32..40].copy_from_slice(&(fork.size - start).to_be_bytes());
        }
        let data_len = fork.size;
        let stored_crc = fork.crc;
        let table_crc = (!disk_crc).to_be_bytes();
        table[72..76].copy_from_slice(&table_crc);
        out.write_all(&src[self.xml.start..self.encoded_table.start])?;
        let mut symbols = table.chunks(3).flat_map(|chunk| {
            let a = chunk[0];
            let b = chunk.get(1).copied().unwrap_or(0);
            let c = chunk.get(2).copied().unwrap_or(0);
            [
                BASE64[(a >> 2) as usize],
                BASE64[(((a & 3) << 4) | (b >> 4)) as usize],
                if chunk.len() > 1 {
                    BASE64[(((b & 15) << 2) | (c >> 6)) as usize]
                } else {
                    b'='
                },
                if chunk.len() > 2 {
                    BASE64[(c & 63) as usize]
                } else {
                    b'='
                },
            ]
        });
        let mut buf = [0; 4096];
        for input in src[self.encoded_table.clone()].chunks(buf.len()) {
            for (target, &c) in buf.iter_mut().zip(input) {
                *target = if c.is_ascii_whitespace() {
                    c
                } else {
                    symbols.next().ok_or_else(invalid)?
                };
            }
            out.write_all(&buf[..input.len()])?;
        }
        out.write_all(&src[self.encoded_table.end..self.xml.end])?;
        // The reader budgets backed sectors against the entire image. A shorter
        // compressed run can cross that bound. Trailing plist whitespace funds
        // the original sectors without changing a run or its compression.
        let image_size = data_len + (src.len() - self.xml.start) as u64;
        let disk_size = plain.len() as u64;
        let padding = if disk_size > crate::limits::BUDGET_FLOOR {
            disk_size
                .div_ceil(super::super::MAX_CHUNK_EXPANSION)
                .saturating_sub(image_size)
        } else {
            0
        };
        let spaces = [b' '; 4096];
        let mut remaining = padding;
        while remaining > 0 {
            let n = remaining.min(spaces.len() as u64) as usize;
            out.write_all(&spaces[..n])?;
            remaining -= n as u64;
        }
        let mut trailer = src[self.xml.end..].to_vec();
        trailer[224..232].copy_from_slice(&(self.xml.len() as u64 + padding).to_be_bytes());
        trailer[32..40].copy_from_slice(&data_len.to_be_bytes());
        trailer[88..92].copy_from_slice(&(!stored_crc).to_be_bytes());
        trailer[216..224].copy_from_slice(&data_len.to_be_bytes());
        trailer[360..364].copy_from_slice(&crc32(&table_crc).to_be_bytes());
        out.write_all(&trailer)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{EditErrorKind, EditLimits, Error};

    #[test]
    fn embedded_empty_streams_share_the_transaction_member_budget() {
        // Empty streams generated with Python bz2 and lzma (CRC32).
        for (kind, empty) in [
            (UdifBlockType::Bz2, b"BZh9\x17rE8P\x90\x00\x00\x00\x00".as_slice()),
            (UdifBlockType::Lzma, b"\xfd7zXZ\x00\x00\x01\x69\x22\xde\x36\x00\x00\x00\x00\x1c\xdf\x44\x21\x90\x42\x99\x0d\x01\x00\x00\x00\x00\x01YZ".as_slice())
        ] {
            let mut budget = Budget::new(EditLimits { max_members: 2, ..EditLimits::default() });
            let packed = empty.repeat(3);
            expand_run(kind, &packed, &mut [], &mut budget).unwrap();
            assert!(matches!(expand_run(kind, &packed, &mut [], &mut budget),
                Err(Error::Edit(error)) if error.kind == EditErrorKind::ResourceLimit));
        }
    }
}
