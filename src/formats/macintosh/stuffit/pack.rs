use super::super::sit;
use crate::edit::Payload;
use crate::limits::OutputBudget;
use crate::{Error, Result};
use std::io::{self, BufWriter, Write};

// Each 0x90 count includes the literal emitted at the start of the run.
struct Rle<W>(W);
impl<W: Write> Write for Rle<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let mut at = 0;
        while at < bytes.len() {
            let byte = bytes[at];
            let mut end = at + 1;
            while end < bytes.len() && end - at < 255 && bytes[end] == byte {
                end += 1;
            }
            let count = (end - at) as u8;
            if byte == 0x90 {
                self.0.write_all(&[byte, 0])?;
                if count > 1 {
                    self.0.write_all(&[0x90, count])?;
                }
            } else if count >= 4 {
                self.0.write_all(&[byte, 0x90, count])?;
            } else {
                self.0.write_all(&bytes[at..end])?;
            }
            at = end;
        }
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

pub(super) fn checksum(payload: &Payload<'_>) -> io::Result<u16> {
    struct Crc(u16);
    impl Write for Crc {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0 = sit::crc16_update(self.0, bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut crc = Crc(0);
    payload.write_to(&mut crc)?;
    Ok(crc.0)
}

// Historical method 14 has other framings under the same method number.
pub(super) fn verify_method14(
    bytes: &[u8],
    fork: &sit::ForkInfo,
    budget: &mut OutputBudget,
) -> Result<()> {
    if fork.method != 14 {
        return Ok(());
    }
    let invalid = || Error::unsupported("unrecognized StuffIt method 14 framing");
    let range = super::edit::fork_range(*fork, bytes)?;
    let expected = u64::from(fork.unpacked_len);
    budget.charge(fork.unpacked_len as usize, "StuffIt")?;
    let compressed = &bytes[range];
    let mut decoder = flate2::Decompress::new(false);
    let mut scratch = [0; 8192];
    let mut crc = 0;
    loop {
        let consumed = decoder.total_in();
        let produced = decoder.total_out();
        let status = decoder
            .decompress(
                &compressed[consumed as usize..],
                &mut scratch,
                flate2::FlushDecompress::None,
            )
            .map_err(|_| invalid())?;
        if decoder.total_out() > expected {
            return Err(invalid());
        }
        let count = (decoder.total_out() - produced) as usize;
        crc = sit::crc16_update(crc, &scratch[..count]);
        if status == flate2::Status::StreamEnd {
            if decoder.total_out() != expected || crc != fork.checksum {
                return Err(invalid());
            }
            break;
        }
        if decoder.total_in() == consumed && count == 0 {
            return Err(invalid());
        }
    }
    Ok(())
}

pub(super) fn pack_payload(method: u8, payload: &Payload<'_>, out: &mut dyn Write) -> Result<()> {
    if payload.len() == 0 && method != 14 {
        return Ok(());
    }
    let mut writer = BufWriter::new(out);
    match method {
        0 => payload.write_to(&mut writer)?,
        1 => payload.write_to(&mut Rle(&mut writer))?,
        2 => {
            let mut encoder =
                crate::formats::common::lzw_encode::Encoder::new(14, true, &mut writer);
            payload.write_to(&mut encoder)?;
            encoder.finish()?;
        }
        14 => {
            let mut encoder = flate2::write::DeflateEncoder::new(&mut writer, Default::default());
            payload.write_to(&mut encoder)?;
            encoder.finish()?;
        }
        _ => writer.write_all(&super::encode::pack(method, &payload.bytes()?)?)?,
    }
    writer.flush()?;
    Ok(())
}
