use super::*;
use crate::edit::Payload;
use lzma_rust2::{Lzma2Options, Lzma2Writer};
use std::io::Write;

fn vint(out: &mut Vec<u8>, mut value: u64) {
    while value >= 128 {
        out.push(value as u8 | 128);
        value >>= 7;
    }
    out.push(value as u8);
}

fn invalid() -> Error {
    malformed("xz: invalid block layout")
}

struct Stream<'a> {
    header: &'a [u8; STREAM_HEADER_SIZE],
    blocks: &'a [u8],
    records: &'a [u8],
    count: u64,
    plain_size: u64,
    padding: &'a [u8],
    check: Check,
}

fn padded_block_size(unpadded: u64) -> Result<usize> {
    usize::try_from((unpadded + 3) & !3).map_err(|_| invalid())
}

// The footer locates the index; its block sizes locate the stream header
// even when compressed block data contains another stream's magic bytes.
fn last_stream(input: &[u8]) -> Result<(&[u8], Stream<'_>)> {
    let end = input.iter().rposition(|&x| x != 0).ok_or_else(invalid)? + 1;
    let (content, padding) = input.split_at(end);
    let (body, footer) = content
        .split_last_chunk::<STREAM_FOOTER_SIZE>()
        .ok_or_else(invalid)?;
    if padding.len() % 4 != 0
        || footer[10..] != FOOTER_MAGIC
        || crc32(&footer[4..10]).to_le_bytes() != footer[..4]
    {
        return Err(invalid());
    }
    let index_size = (u64::from(u32::from_le_bytes(footer[4..8].try_into().unwrap())) + 1) * 4;
    let start = body
        .len()
        .checked_sub(usize::try_from(index_size).map_err(|_| invalid())?)
        .ok_or_else(invalid)?;
    let (before_index, index) = body.split_at(start);
    let (covered, checksum) = index.split_last_chunk::<4>().ok_or_else(invalid)?;
    if crc32(covered).to_le_bytes() != *checksum {
        return Err(invalid());
    }
    let mut reader = Reader {
        rest: covered,
        overrun: invalid,
    };
    if reader.byte()? != 0 {
        return Err(invalid());
    }
    let count = reader.multibyte()?;
    let record_start = reader.rest;
    let mut packed_size = 0usize;
    let mut plain_size = 0u64;
    for _ in 0..count {
        let size = padded_block_size(reader.multibyte()?)?;
        packed_size = packed_size.checked_add(size).ok_or_else(invalid)?;
        plain_size = plain_size
            .checked_add(reader.multibyte()?)
            .ok_or_else(invalid)?;
    }
    let records = &record_start[..record_start.len() - reader.rest.len()];
    reader.padding(
        covered.len() - reader.rest.len(),
        "xz: invalid index padding",
    )?;
    if !reader.rest.is_empty() {
        return Err(invalid());
    }
    let first_block = before_index
        .len()
        .checked_sub(packed_size)
        .ok_or_else(invalid)?;
    let (prefix, blocks) = before_index.split_at(first_block);
    let (previous, header) = prefix
        .split_last_chunk::<STREAM_HEADER_SIZE>()
        .ok_or_else(invalid)?;
    if header[..6] != HEADER_MAGIC
        || footer[8..10] != header[6..8]
        || crc32(&header[6..8]).to_le_bytes() != header[8..12]
    {
        return Err(invalid());
    }
    Ok((
        previous,
        Stream {
            header,
            blocks,
            records,
            count,
            plain_size,
            padding,
            check: stream_flags(&header[6..8])?,
        },
    ))
}

pub(crate) fn count_streams(mut input: &[u8]) -> Result<usize> {
    let mut count = 0;
    loop {
        let (previous, _) = last_stream(input)?;
        count += 1;
        if previous.is_empty() {
            return Ok(count);
        }
        input = previous;
    }
}

pub(crate) fn encode_streams_like(
    original: &[u8],
    payload: &Payload<'_>,
    out: &mut dyn Write,
) -> Result<()> {
    let mut ends = Vec::new();
    let mut grow_at = None;
    let mut input = original;
    loop {
        let (previous, stream) = last_stream(input)?;
        if previous.is_empty() && ends.is_empty() {
            return stream.write(payload, out);
        }
        if grow_at.is_none() && stream.count != 0 {
            grow_at = Some(input.len());
        }
        ends.try_reserve(1).map_err(|_| out_of_memory())?;
        ends.push(input.len());
        if previous.is_empty() {
            break;
        }
        input = previous;
    }

    // Grow the last stream with blocks, or the final stream if all were blockless.
    let grow_at = grow_at.unwrap_or(original.len());
    let mut start = 0;
    let mut pos = 0;
    for &end in ends.iter().rev() {
        let (_, stream) = last_stream(&original[start..end])?;
        let next = if end == grow_at {
            payload.len()
        } else {
            pos + stream.plain_size.min((payload.len() - pos) as u64) as usize
        };
        stream.write(&payload.part(pos..next), out)?;
        start = end;
        pos = next;
    }
    Ok(())
}

impl Stream<'_> {
    fn write(&self, payload: &Payload<'_>, out: &mut dyn Write) -> Result<()> {
        out.write_all(self.header)?;
        let mut records = Reader {
            rest: self.records,
            overrun: invalid,
        };
        let mut blocks = Reader {
            rest: self.blocks,
            overrun: invalid,
        };
        let mut pos = 0;
        let mut index = vec![0];
        let count = if self.count == 0 && payload.len() != 0 {
            1
        } else {
            self.count
        };
        vint(&mut index, count);
        for i in 0..count {
            let (chain, old_plain) = if self.count == 0 {
                (
                    Chain {
                        dict_size: 1 << 18,
                        deltas: [0; 3],
                        delta_count: 0,
                    },
                    0,
                )
            } else {
                let unpadded = records.multibyte()?;
                let block = blocks.take(padded_block_size(unpadded)?)?;
                let size = (usize::from(*block.first().ok_or_else(invalid)?) + 1) * 4;
                if size < 8 || unpadded <= (size + self.check.size()) as u64 {
                    return Err(invalid());
                }
                let (covered, checksum) = block
                    .get(..size)
                    .ok_or_else(invalid)?
                    .split_last_chunk::<4>()
                    .ok_or_else(invalid)?;
                if crc32(covered).to_le_bytes() != *checksum {
                    return Err(invalid());
                }
                (
                    parse_block_header(&covered[1..])?.chain,
                    records.multibyte()?,
                )
            };
            let end = if i + 1 == count {
                payload.len()
            } else {
                pos + old_plain.min((payload.len() - pos) as u64) as usize
            };
            let part = payload.part(pos..end);
            let plain = part.bytes()?;
            let unpadded = write_block(&chain, self.check, &plain, out)?;
            vint(&mut index, unpadded);
            vint(&mut index, plain.len() as u64);
            pos = end;
        }
        while index.len() % 4 != 0 {
            index.push(0);
        }
        let backwards = u32::try_from(index.len() / 4).map_err(|_| invalid())?;
        out.write_all(&index)?;
        out.write_all(&crc32(&index).to_le_bytes())?;
        let mut tail = backwards.to_le_bytes().to_vec();
        tail.extend(&self.header[6..8]);
        out.write_all(&crc32(&tail).to_le_bytes())?;
        out.write_all(&tail)?;
        out.write_all(&FOOTER_MAGIC)?;
        out.write_all(self.padding)?;
        Ok(())
    }
}

fn write_block(chain: &Chain, check: Check, plain: &[u8], out: &mut dyn Write) -> Result<u64> {
    let mut block = vec![0, chain.delta_count as u8];
    for &distance in &chain.deltas[..chain.delta_count] {
        block.extend([3, 1, (distance - 1) as u8]);
    }
    let prop = (0..=40)
        .find(|&p| lzma2_dict_size(p).ok() == Some(chain.dict_size))
        .ok_or_else(|| malformed("xz: invalid dictionary size"))?;
    block.extend([0x21, 1, prop]);
    while block.len() % 4 != 0 {
        block.push(0);
    }
    block[0] = (block.len() / 4) as u8;
    let crc = crc32(&block);
    block.extend(crc.to_le_bytes());
    out.write_all(&block)?;
    let mut opts = Lzma2Options::with_preset(0);
    opts.lzma_options.dict_size = chain.dict_size.min(opts.lzma_options.dict_size);
    let mut encoder = Lzma2Writer::new(super::super::CountingWriter::new(out), opts);
    {
        let mut filters: Box<dyn Write + '_> = Box::new(&mut encoder);
        for &distance in chain.deltas[..chain.delta_count].iter().rev() {
            filters = Box::new(lzma_rust2::filter::delta::DeltaWriter::new(
                filters, distance,
            ));
        }
        filters.write_all(plain)?;
    }
    let packed_size = encoder.finish()?.bytes;
    out.write_all(&[0; 3][..((4 - packed_size % 4) % 4) as usize])?;
    match check {
        Check::None => {}
        Check::Crc32 => out.write_all(&crc32(plain).to_le_bytes())?,
        Check::Crc64 => out.write_all(&crc64(plain).to_le_bytes())?,
        Check::Sha256 => out.write_all(&sha256(plain))?,
    }
    Ok((block.len() + check.size()) as u64 + packed_size)
}
