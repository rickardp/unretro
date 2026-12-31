use super::*;
use crate::edit::Payload;
use lzma_rust2::{Lzma2Options, Lzma2Writer};
use std::io::{self, Write};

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
                        filters: [None; 3],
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

// `Lzma2Writer` copies incompressible chunks of about 64 KiB out of its window,
// which keeps only a dictionary's worth once it slides, after more than 256 KiB.
// Dictionaries no larger than a chunk get independent segments up to that size.
const FULL_CHUNK_DICT: u32 = 1 << 16;
const SEGMENT: usize = 1 << 18;

struct SegmentedLzma2<W: Write> {
    // Empty only after a failed write.
    encoder: Option<Lzma2Writer<W>>,
    options: Lzma2Options,
    segment: usize,
    left: usize,
}

impl<W: Write> SegmentedLzma2<W> {
    fn new(out: W, dict_size: u32) -> Self {
        let mut options = Lzma2Options::with_preset(0);
        options.lzma_options.dict_size = dict_size.min(options.lzma_options.dict_size);
        let segment = if dict_size <= FULL_CHUNK_DICT {
            SEGMENT
        } else {
            usize::MAX
        };
        Self {
            encoder: Some(Lzma2Writer::new(out, options.clone())),
            options,
            segment,
            left: segment,
        }
    }

    fn finish(self) -> io::Result<W> {
        self.encoder.ok_or_else(failed)?.finish()
    }
}

fn failed() -> io::Error {
    io::Error::other("xz: encoder failed earlier")
}

impl<W: Write> Write for SegmentedLzma2<W> {
    // Takes all of `data`: the delta filter cannot handle a short write.
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let mut rest = data;
        while !rest.is_empty() {
            if self.left == 0 {
                let mut full = self.encoder.take().ok_or_else(failed)?;
                // Completes the chunks without the end marker.
                full.flush()?;
                self.encoder = Some(Lzma2Writer::new(full.into_inner(), self.options.clone()));
                self.left = self.segment;
            }
            let (now, later) = rest.split_at(rest.len().min(self.left));
            self.encoder.as_mut().ok_or_else(failed)?.write_all(now)?;
            self.left -= now.len();
            rest = later;
        }
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.encoder.as_mut().ok_or_else(failed)?.flush()
    }
}

fn branch_id(arch: Arch) -> u8 {
    match arch {
        Arch::X86 => 0x04,
        Arch::PowerPc => 0x05,
        Arch::Ia64 => 0x06,
        Arch::Arm => 0x07,
        Arch::ArmThumb => 0x08,
        Arch::Sparc => 0x09,
        Arch::Arm64 => 0x0A,
        Arch::RiscV => 0x0B,
    }
}

struct BranchWriter<W: Write> {
    out: W,
    filter: Bcj,
    // Bytes that are not final yet.
    held: Vec<u8>,
    // Bytes of the block still to come; after the last one nothing is held.
    left: usize,
}

impl<W: Write> Write for BranchWriter<W> {
    // Takes all of `data`, like `SegmentedLzma2`.
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        for piece in data.chunks(1 << 16) {
            self.held.extend_from_slice(piece);
            self.left = self.left.checked_sub(piece.len()).ok_or_else(failed)?;
            let mut done = self.filter.run(&mut self.held);
            if self.left == 0 {
                done = self.held.len();
            }
            self.out.write_all(&self.held[..done])?;
            self.held.drain(..done);
        }
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}

fn write_block(chain: &Chain, check: Check, plain: &[u8], out: &mut dyn Write) -> Result<u64> {
    let mut block = vec![0, chain.filters.iter().flatten().count() as u8];
    for filter in chain.filters.iter().flatten() {
        match *filter {
            Filter::Delta { distance } => block.extend([3, 1, (distance - 1) as u8]),
            Filter::Branch { arch, start } => {
                block.push(branch_id(arch));
                if start == 0 {
                    block.push(0);
                } else {
                    block.push(4);
                    block.extend(start.to_le_bytes());
                }
            }
        }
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
    let mut encoder = SegmentedLzma2::new(super::super::CountingWriter::new(out), chain.dict_size);
    {
        let mut filters: Box<dyn Write + '_> = Box::new(&mut encoder);
        for filter in chain.filters.iter().rev().flatten() {
            filters = match *filter {
                Filter::Delta { distance } => Box::new(
                    lzma_rust2::filter::delta::DeltaWriter::new(filters, distance),
                ),
                Filter::Branch { arch, start } => Box::new(BranchWriter {
                    out: filters,
                    filter: Bcj::encoder(arch, start),
                    held: Vec::new(),
                    left: plain.len(),
                }),
            };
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

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(len: usize) -> Vec<u8> {
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        (0..len)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                state as u8
            })
            .collect()
    }

    fn single_block(chain: &Chain, plain: &[u8]) -> Vec<u8> {
        let mut file = [&HEADER_MAGIC[..], &[0, 1]].concat();
        file.extend(crc32(&[0, 1]).to_le_bytes());
        let unpadded = write_block(chain, Check::Crc32, plain, &mut file).unwrap();
        let mut index = vec![0, 1];
        vint(&mut index, unpadded);
        vint(&mut index, plain.len() as u64);
        index.resize(index.len().next_multiple_of(4), 0);
        file.extend(&index);
        file.extend(crc32(&index).to_le_bytes());
        let mut tail = ((index.len() / 4) as u32).to_le_bytes().to_vec();
        tail.extend([0, 1]);
        file.extend(crc32(&tail).to_le_bytes());
        file.extend(tail);
        file.extend(FOOTER_MAGIC);
        file
    }

    // The decoder enforces the declared dictionary.
    #[test]
    fn small_dictionaries_hold_incompressible_payloads() {
        let noise = noise(700_000);
        let far = noise[..60_000].repeat(6);
        let mixed = [&noise[..300_000], &[7; 300_000], &noise[300_000..]].concat();
        for kib in [4, 8, 32, 48, 64, 96, 128, 256] {
            for filters in [[None; 3], [Some(Filter::Delta { distance: 3 }), None, None]] {
                let chain = Chain {
                    dict_size: kib << 10,
                    filters,
                };
                let original = single_block(&chain, b"old");
                for plain in [
                    &noise[..SEGMENT - 1],
                    &noise[..SEGMENT],
                    &noise[..=SEGMENT],
                    &noise[..270_000],
                    &noise,
                    &far,
                    &mixed,
                ] {
                    let mut out = Vec::new();
                    encode_streams_like(&original, &Payload::Slice(plain), &mut out).unwrap();
                    assert_eq!(out[12..20], original[12..20]);
                    let case = format!("{kib} KiB, {filters:?}, {} bytes", plain.len());
                    let decoded =
                        xz_decode(&out, 0, u64::MAX).unwrap_or_else(|e| panic!("{case}: {e}"));
                    assert!(decoded.data == plain, "{case}");
                }
            }
        }
    }

    #[cfg(all(feature = "common", feature = "xz"))]
    fn in_pieces(input: &[u8]) -> Vec<u8> {
        use crate::formats::common::pieces::Pieces;
        let mut streams = super::super::pieces::Streams::start(input);
        let mut out = Vec::new();
        while let Some(piece) = streams.next().unwrap() {
            out.extend_from_slice(piece);
        }
        out
    }

    // The filters see the payload in pieces cut by the one before.
    #[test]
    fn branch_filters_are_kept_and_applied() {
        let branch = |arch, start| Some(Filter::Branch { arch, start });
        let delta = Some(Filter::Delta { distance: 4 });
        // Dense in opcodes of every architecture.
        let code: Vec<u8> = noise(200_000)
            .iter()
            .map(|&x| {
                b"\xE8\xE9\x00\xFF\xEB\x94\x90\x17\xEF\x48\x01\x40\x7F\xF0\xF8\x97"
                    [usize::from(x & 15)]
            })
            .collect();
        for filters in [
            [branch(Arch::X86, 0), None, None],
            [branch(Arch::PowerPc, 4), None, None],
            [branch(Arch::Ia64, 0x4000), None, None],
            [branch(Arch::Arm, 0xFFFF_FFFC), None, None],
            [branch(Arch::ArmThumb, 2), None, None],
            [branch(Arch::Sparc, 0), None, None],
            [branch(Arch::Arm64, 0x5000), None, None],
            [branch(Arch::RiscV, 6), None, None],
            [delta, branch(Arch::X86, 1), None],
            [branch(Arch::X86, 1), delta, None],
            [
                branch(Arch::Ia64, 16),
                branch(Arch::RiscV, 0),
                branch(Arch::X86, 9),
            ],
        ] {
            let chain = Chain {
                dict_size: 1 << 16,
                filters,
            };
            for len in [0, 1, 4, 5, 7, 8, 15, 16, 17, 4095, 4096, 65_541, code.len()] {
                let original = single_block(&chain, b"old");
                assert_eq!(xz_decode(&original, 0, u64::MAX).unwrap().data, b"old");
                let mut out = Vec::new();
                encode_streams_like(&original, &Payload::Slice(&code[..len]), &mut out).unwrap();
                let header = (usize::from(original[12]) + 1) * 4;
                assert_eq!(out[..12 + header], original[..12 + header]);
                let decoded = xz_decode(&out, 0, u64::MAX).unwrap();
                assert!(decoded.data == code[..len], "{filters:?}, {len} bytes");
                #[cfg(all(feature = "common", feature = "xz"))]
                assert!(in_pieces(&out) == code[..len], "{filters:?}, {len} bytes");
            }
        }
    }
}
