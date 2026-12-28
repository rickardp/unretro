use super::{
    ALPHABET, BINHEX_HEADER, CRC_TABLE, Decoder, RLE_MARKER, decode_mac_roman, find_binhex_start,
    invalid,
};
use crate::{
    EditErrorKind, Error, Result,
    edit::{
        ArchiveEditor, MemberData, MemberName, Payload,
        attributes::{AttributeEdits, FileAttributes, unsupported},
        budget::{Budget, limit_error},
    },
    sanitize_path_component,
};
use std::{
    collections::BTreeMap,
    io::{self, BufWriter, Write},
};

pub(crate) struct Editor {
    names: [String; 2],
    lossless: bool,
    header: Vec<u8>,
    sizes: [u32; 2],
    start: usize,
    end: usize,
}

pub(crate) fn open(bytes: &[u8], budget: &mut Budget) -> Result<Editor> {
    budget.check_members(2)?;
    let marker_end = find_binhex_start(bytes).ok_or_else(|| invalid("missing BinHex marker"))?
        + BINHEX_HEADER.len();
    let start = marker_end
        + bytes[marker_end..]
            .iter()
            .position(|&b| b == b':')
            .ok_or_else(|| invalid("missing opening colon"))?
        + 1;
    let end = start
        + bytes[start..]
            .iter()
            .position(|&b| b == b':')
            .ok_or_else(|| invalid("missing closing colon"))?;
    if bytes[end + 1..].iter().any(|b| !b.is_ascii_whitespace()) {
        return Err(Error::unsupported("BinHex has trailing content"));
    }
    let mut decoder = Decoder::new(&bytes[start..=end]);
    let n = decoder.read("name length")? as usize;
    if !(1..=63).contains(&n) {
        return Err(invalid("invalid Macintosh file name length"));
    }
    let mut header = vec![n as u8];
    for _ in 0..n + 11 {
        header.push(decoder.read("header")?);
    }
    if header[1 + n] != 0 {
        return Err(Error::unsupported("unknown BinHex version"));
    }
    let raw = decode_mac_roman(&header[1..=n]);
    let name = sanitize_path_component(&raw);
    let lossless = raw == name && !raw.eq_ignore_ascii_case("..namedfork") && !raw.contains('"');
    let rsrc = format!("{name}/..namedfork/rsrc");
    budget.charge(2, name.len() + rsrc.len(), 0)?;
    let sizes = [
        u32::from_be_bytes(decoder.read_array("data length")?),
        u32::from_be_bytes(decoder.read_array("resource length")?),
    ];
    decoder.verify_crc("header")?;
    if u64::from(sizes[0]) + u64::from(sizes[1]) > budget.remaining_retained() {
        return Err(limit_error("decoded BinHex forks"));
    }
    for size in sizes {
        copy_fork(&mut decoder, size, &mut io::sink())?;
    }
    // The macOS encoder can add one zero symbol after the padding of the last CRC.
    let mut spare_bits = 0;
    let mut clean = decoder.pending_run == 0;
    while clean {
        let Some(byte) = decoder.next_packed()? else {
            spare_bits += decoder.acc_bits;
            clean = decoder.acc & ((1 << decoder.acc_bits) - 1) == 0;
            break;
        };
        spare_bits += 8;
        clean = byte == 0 && spare_bits <= 10;
    }
    if !clean || spare_bits > 10 {
        return Err(invalid("extra bytes or invalid final encoding"));
    }
    Ok(Editor {
        names: [name, rsrc],
        lossless,
        header,
        sizes,
        start,
        end,
    })
}

fn copy_fork(decoder: &mut Decoder<'_>, length: u32, out: &mut dyn Write) -> Result<()> {
    let mut left = length as usize;
    let mut buf = [0u8; 8192];
    while left > 0 {
        let size = left.min(buf.len());
        for byte in &mut buf[..size] {
            *byte = decoder.read("fork")?;
        }
        out.write_all(&buf[..size])?;
        left -= size;
    }
    decoder.verify_crc("fork")
}

impl Editor {
    fn body<'a>(&self, bytes: &'a [u8]) -> Result<Decoder<'a>> {
        let mut d = Decoder::new(&bytes[self.start..=self.end]);
        for _ in 0..self.header.len() + 8 {
            d.read("header")?;
        }
        d.verify_crc("header")?;
        Ok(d)
    }
}

impl ArchiveEditor for Editor {
    fn has_resource_forks(&self) -> bool {
        true
    }
    fn members(&self) -> Box<dyn Iterator<Item = MemberName<'_>> + '_> {
        Box::new(self.names.iter().map(|p| MemberName {
            path: p,
            alternate: None,
            directory: false,
            lossless: self.lossless,
        }))
    }
    fn validate_add(&self, path: &str) -> Result<()> {
        Err(Error::edit(
            EditErrorKind::UnsupportedMember,
            path,
            "BinHex has one data fork and one resource fork",
        ))
    }
    fn can_delete(&self, i: usize) -> Result<()> {
        if i == 1 {
            Ok(())
        } else {
            Err(Error::unsupported("BinHex data fork is required"))
        }
    }
    fn can_replace(&self, _: usize) -> Result<()> {
        Ok(())
    }
    fn check_attributes(
        &self,
        _: &[u8],
        _: Option<usize>,
        attributes: &FileAttributes,
    ) -> Result<FileAttributes> {
        if attributes.modified.or(attributes.created).is_some() {
            return Err(unsupported("BinHex stores no dates"));
        }
        Ok(FileAttributes {
            mode: attributes.mode,
            dos_attributes: attributes.dos_attributes,
            ..FileAttributes::default()
        })
    }
    fn set_attributes(
        &self,
        archive: Vec<u8>,
        mut edits: AttributeEdits,
        budget: &mut Budget,
    ) -> Result<Vec<u8>> {
        let mut written = open(&archive, budget)?;
        if let Some(attributes) = edits.take(&written, &written.names[0]) {
            // Length byte, name and version precede the Finder fields.
            let at = usize::from(written.header[0]) + 2;
            for (at, code) in [
                (at, attributes.type_code),
                (at + 4, attributes.creator_code),
            ] {
                if let Some(code) = code {
                    written.header[at..at + 4].copy_from_slice(&code);
                }
            }
            if let Some(flags) = attributes.finder_flags {
                written.header[at + 8..at + 10].copy_from_slice(&flags.to_be_bytes());
            }
        }
        edits.finish()?;
        let mut out = Vec::new();
        written.write(
            &archive,
            &BTreeMap::new(),
            &[],
            &Default::default(),
            &mut out,
        )?;
        Ok(out)
    }
    fn validate_size(&self, index: usize, size: usize) -> Result<()> {
        u32::try_from(size).map(|_| ()).map_err(|_| {
            Error::edit(
                EditErrorKind::ResourceLimit,
                &self.names[index],
                "fork exceeds BinHex length field",
            )
        })
    }
    fn member(&self, bytes: &[u8], i: usize, limit: u64) -> Result<MemberData> {
        let len = self.sizes[i];
        if u64::from(len) > limit {
            return Err(limit_error("decoded BinHex fork"));
        }
        let mut decoder = self.body(bytes)?;
        if i == 1 {
            copy_fork(&mut decoder, self.sizes[0], &mut io::sink())?;
        }
        let mut res = Vec::new();
        res.try_reserve_exact(len as usize)
            .map_err(|_| limit_error("decoded BinHex fork"))?;
        copy_fork(&mut decoder, len, &mut res)?;
        Ok(MemberData::Owned(res))
    }
    fn write(
        &self,
        bytes: &[u8],
        changes: &BTreeMap<usize, Payload<'_>>,
        _: &[(String, Vec<u8>)],
        deleted: &std::collections::BTreeSet<usize>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let mut lengths = self.sizes;
        if deleted.contains(&1) {
            lengths[1] = 0;
        }
        for (&i, p) in changes {
            self.validate_size(i, p.len())?;
            lengths[i] = p.len() as u32;
        }
        let mut decoder = self.body(bytes)?;
        out.write_all(&bytes[..self.start])?;
        let mut writer = Encoder::new(out);
        writer.write_all(&self.header)?;
        for len in lengths {
            writer.write_all(&len.to_be_bytes())?;
        }
        writer.seal()?;
        for (i, &size) in self.sizes.iter().enumerate() {
            if deleted.contains(&i) {
                copy_fork(&mut decoder, size, &mut io::sink())?;
            } else if let Some(payload) = changes.get(&i) {
                copy_fork(&mut decoder, size, &mut io::sink())?;
                payload.write_to(&mut writer)?;
            } else {
                copy_fork(&mut decoder, size, &mut writer)?;
            }
            writer.seal()?;
        }
        writer.finish()?;
        out.write_all(&bytes[self.end..])?;
        Ok(())
    }
}

struct Encoder<'a> {
    out: BufWriter<&'a mut dyn Write>,
    crc: u16,
    byte: u8,
    run: u8,
    acc: u16,
    bits: u8,
    column: u8,
}

impl<'a> Encoder<'a> {
    fn new(out: &'a mut dyn Write) -> Self {
        Self {
            out: BufWriter::new(out),
            crc: 0,
            byte: 0,
            run: 0,
            acc: 0,
            bits: 0,
            column: 1,
        }
    }
    fn symbol(&mut self, i: u8) -> io::Result<()> {
        if self.column == 64 {
            self.out.write_all(b"\r")?;
            self.column = 0;
        }
        self.out.write_all(&[ALPHABET[usize::from(i)]])?;
        self.column += 1;
        Ok(())
    }
    fn packed(&mut self, byte: u8) -> io::Result<()> {
        self.acc = (self.acc << 8) | u16::from(byte);
        self.bits += 8;
        while self.bits >= 6 {
            self.bits -= 6;
            self.symbol(((self.acc >> self.bits) & 63) as u8)?;
        }
        Ok(())
    }
    fn emit_run(&mut self) -> io::Result<()> {
        let (byte, count) = (self.byte, self.run);
        if count == 0 {
            return Ok(());
        }
        self.packed(byte)?;
        if byte == RLE_MARKER {
            self.packed(0)?;
        }
        if count > 3 || (count > 1 && byte == RLE_MARKER) {
            self.packed(RLE_MARKER)?;
            self.packed(count)?;
        } else {
            for _ in 1..count {
                self.packed(byte)?;
            }
        }
        self.run = 0;
        Ok(())
    }
    fn raw(&mut self, byte: u8) -> io::Result<()> {
        if self.run == 255 || byte != self.byte {
            self.emit_run()?;
        }
        self.byte = byte;
        self.run += 1;
        Ok(())
    }
    fn seal(&mut self) -> io::Result<()> {
        for b in self.crc.to_be_bytes() {
            self.raw(b)?;
        }
        self.crc = 0;
        Ok(())
    }
    fn finish(mut self) -> io::Result<()> {
        self.emit_run()?;
        if self.bits > 0 {
            self.symbol(((self.acc << (6 - self.bits)) & 63) as u8)?;
        }
        if self.column == 64 {
            self.out.write_all(b"\r")?;
        }
        self.out.flush()
    }
}

impl Write for Encoder<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        for &byte in bytes {
            self.crc = (self.crc << 8) ^ CRC_TABLE[usize::from((self.crc >> 8) as u8 ^ byte)];
            self.raw(byte)?;
        }
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}
