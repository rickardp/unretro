// The records of a catalog (container.md 5.4).

use crate::compat::{String, format};
#[cfg(feature = "edit")]
use crate::compat::{Vec, vec};
#[cfg(feature = "edit")]
use crate::edit::attributes::{FileAttributes, encode, unsupported};
#[cfg(feature = "edit")]
use crate::error::Result;
use crate::formats::common::unix_mode::format_unix_mode;
use crate::formats::macintosh::encoding::decode_mac_roman;
use crate::{Metadata, Timestamp, sanitize_path_component};

#[cfg(feature = "edit")]
use super::bits::BitWriter;
use super::bits::{BitReader, align, read_p2};

// Seconds from 1601 to 1970.
const EPOCH: i64 = 11_644_473_600;
// 1904-01-01, which stands for no time, and the end of the year 9999.
const UNSET_TIME: u64 = 95_616_288_000_000_000;
const LAST_TIME: u64 = 2_650_467_744_000_000_000;

#[derive(Debug, Default)]
pub(super) struct Record {
    pub name: Option<String>,
    pub metadata: Metadata,
}

pub(super) struct Records<'a> {
    data: &'a [u8],
    bits: BitReader<'a>,
}

fn time(value: u64) -> Option<Timestamp> {
    (value != 0 && value != UNSET_TIME && value < LAST_TIME)
        .then(|| Timestamp::utc((value / 10_000_000) as i64 - EPOCH))
}

fn name(bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() {
        return None;
    }
    let name = core::str::from_utf8(bytes).map_or_else(|_| decode_mac_roman(bytes), String::from);
    Some(sanitize_path_component(&name))
}

impl<'a> Records<'a> {
    pub(super) const fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            bits: BitReader::new(data),
        }
    }

    // Fills `record` with the next one as far as it can be understood. After a
    // `None` the place of the records behind it is not known.
    pub(super) fn next(&mut self, record: &mut Record) -> Option<()> {
        loop {
            match read_p2(&mut self.bits)? {
                0 => break,
                1 => record.name = name(self.string()?),
                2 => record.metadata.modified = time(self.integer(8)?),
                3 => {
                    self.integer(4)?;
                }
                4 => {
                    let info = self.finder_information()?;
                    let [t0, t1, t2, t3, c0, c1, c2, c3, f0, f1, ..] = info;
                    record.metadata = core::mem::take(&mut record.metadata)
                        .with_type_creator([t0, t1, t2, t3], [c0, c1, c2, c3])
                        .with_finder_flags(u16::from_be_bytes([f0, f1]));
                }
                5 => {
                    self.finder_information()?;
                }
                6 => {
                    let has_owner = self.integer(1)? != 0;
                    let mode = self.integer(4)? as u32;
                    if has_owner {
                        self.integer(8)?;
                    }
                    record.metadata.mode = Some(format_unix_mode(0o100_000 | (mode & 0o7777)));
                }
                7 => {
                    read_p2(&mut self.bits)?;
                }
                8 => record.metadata.created = time(self.integer(8)?),
                9 | 11 | 12 => {
                    self.string()?;
                }
                10 => {
                    for _ in 0..read_p2(&mut self.bits)? {
                        align(&mut self.bits);
                        self.string()?;
                    }
                }
                _ => return None,
            }
        }
        align(&mut self.bits);
        Some(())
    }

    #[cfg(feature = "edit")]
    pub(super) fn position(&self) -> usize {
        self.bits.bit_pos().div_ceil(8) as usize
    }

    #[cfg(feature = "edit")]
    fn bytes(&mut self, len: usize) -> Option<Vec<u8>> {
        (0..len)
            .map(|_| self.bits.read_bits(8).map(|byte| byte as u8))
            .collect()
    }

    // `len` bytes, the most significant one first, from the current bit on.
    fn integer(&mut self, len: u32) -> Option<u64> {
        (0..len).try_fold(0, |value, _| {
            Some((value << 8) | u64::from(self.bits.read_bits(8)?))
        })
    }

    fn finder_information(&mut self) -> Option<[u8; 32]> {
        let mut info = [0; 32];
        for byte in &mut info {
            *byte = self.bits.read_bits(8)? as u8;
        }
        Some(info)
    }

    fn string(&mut self) -> Option<&'a [u8]> {
        let len = read_p2(&mut self.bits)?;
        align(&mut self.bits);
        let start = usize::try_from(self.bits.bit_pos() / 8).ok()?;
        self.bits.skip_bits(len.checked_mul(8)?)?;
        self.data.get(start..)?.get(..usize::try_from(len).ok()?)
    }
}

// The stored form of a time that `time` gives back.
#[cfg(feature = "edit")]
pub(super) fn stored_time(wanted: Timestamp) -> Result<u64> {
    let seconds = encode::utc(wanted)?;
    seconds
        .checked_add(EPOCH)
        .and_then(|seconds| u64::try_from(seconds).ok()?.checked_mul(10_000_000))
        .filter(|&value| time(value) == Some(wanted))
        .ok_or_else(|| unsupported("time is outside the range the format can store"))
}

#[cfg(feature = "edit")]
#[derive(Debug, Clone, PartialEq, Eq)]
enum Value {
    // Not aligned.
    Bytes(Vec<u8>),
    Number(u64),
    Text(Vec<u8>),
    Texts(Vec<Vec<u8>>),
}

// A record to change, with all that is in it.
#[cfg(feature = "edit")]
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Fields(Vec<(u64, Value)>);

#[cfg(feature = "edit")]
impl Fields {
    pub(super) fn new(name: &str) -> Self {
        Self(vec![(1, Value::Text(name.as_bytes().to_vec()))])
    }

    // `None` unless all of `data` is one record.
    pub(super) fn read(data: &[u8]) -> Option<Self> {
        let mut records = Records::new(data);
        let mut fields = Vec::new();
        loop {
            let key = read_p2(&mut records.bits)?;
            let value = match key {
                0 => break,
                1 | 9 | 11 | 12 => Value::Text(records.string()?.to_vec()),
                2 | 8 => Value::Bytes(records.bytes(8)?),
                3 => Value::Bytes(records.bytes(4)?),
                4 | 5 => Value::Bytes(records.bytes(32)?),
                6 => {
                    let mut value = records.bytes(5)?;
                    if value[0] != 0 {
                        value.extend(records.bytes(8)?);
                    }
                    Value::Bytes(value)
                }
                7 => Value::Number(read_p2(&mut records.bits)?),
                10 => {
                    let mut texts = Vec::new();
                    for _ in 0..read_p2(&mut records.bits)? {
                        align(&mut records.bits);
                        texts.push(records.string()?.to_vec());
                    }
                    Value::Texts(texts)
                }
                _ => return None,
            };
            fields.push((key, value));
        }
        align(&mut records.bits);
        (records.position() == data.len()).then_some(Self(fields))
    }

    pub(super) fn write(&self) -> Vec<u8> {
        let mut bits = BitWriter::default();
        let text = |bits: &mut BitWriter, text: &[u8]| {
            bits.p2(text.len() as u64);
            bits.align();
            bits.bytes.extend_from_slice(text);
        };
        for (key, value) in &self.0 {
            bits.p2(*key);
            match value {
                Value::Bytes(bytes) => {
                    for &byte in bytes {
                        bits.number(byte.into(), 8);
                    }
                }
                Value::Number(value) => bits.p2(*value),
                Value::Text(value) => text(&mut bits, value),
                Value::Texts(values) => {
                    bits.p2(values.len() as u64);
                    for value in values {
                        bits.align();
                        text(&mut bits, value);
                    }
                }
            }
        }
        bits.p2(0);
        bits.bytes
    }

    // The value of `key`, of which readers take the last one.
    fn bytes(&mut self, key: u64, default: &[u8]) -> &mut [u8] {
        let at = self.0.iter().rposition(|field| field.0 == key);
        let at = at.unwrap_or_else(|| {
            let at = self.0.iter().position(|field| field.0 > key);
            let at = at.unwrap_or(self.0.len());
            self.0.insert(at, (key, Value::Bytes(default.to_vec())));
            at
        });
        match &mut self.0[at].1 {
            Value::Bytes(bytes) => bytes,
            _ => unreachable!("key {key} holds bytes"),
        }
    }

    pub(super) fn set(&mut self, attributes: &FileAttributes) -> Result<()> {
        for (key, time) in [(2, attributes.modified), (8, attributes.created)] {
            if let Some(time) = time {
                let stored = stored_time(time)?.to_be_bytes();
                self.bytes(key, &[0; 8]).copy_from_slice(&stored);
            }
        }
        if let Some(mode) = attributes.mode {
            // Without an owner, and with the type of a file as from Windows.
            let field = &mut self.bytes(6, &[0, 0, 0, 0x80, 0])[1..5];
            let mut old = [0; 4];
            old.copy_from_slice(field);
            let new = encode::permissions(u32::from_be_bytes(old), mode);
            field.copy_from_slice(&new.to_be_bytes());
        }
        let codes = [(0, attributes.type_code), (4, attributes.creator_code)];
        for (at, code) in codes {
            if let Some(code) = code {
                self.bytes(4, &[0; 32])[at..at + 4].copy_from_slice(&code);
            }
        }
        if let Some(flags) = attributes.finder_flags {
            self.bytes(4, &[0; 32])[8..10].copy_from_slice(&flags.to_be_bytes());
        }
        Ok(())
    }
}

// For an entry whose name is not known.
pub(super) fn generated_name(identifier: u64) -> String {
    format!("unnamed-{identifier}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_comment() {
        // Section 12, vector C.
        let data = b"\xE9\x1ATest Comment\x02";
        let mut records = Records::new(data);
        let mut record = Record::default();
        assert_eq!(records.next(&mut record), Some(()));
        assert!(record.name.is_none() && record.metadata.is_empty());
        assert_eq!(records.bits.bits_left(), 0);
        assert_eq!(records.next(&mut record), None);
        for cut in 0..data.len() {
            assert_eq!(Records::new(&data[..cut]).next(&mut record), None);
        }
        // Key 13.
        assert_eq!(Records::new(&[0xEF; 40]).next(&mut record), None);
    }

    #[test]
    #[cfg(feature = "edit")]
    fn fields_are_kept() {
        let vector = &super::super::tests::ARCHIVE[8..][..90];
        let start = vector.windows(3).position(|w| w == [0xCC, 0x61, 0x2E]);
        let start = start.unwrap();
        let mut records = Records::new(&vector[start..]);
        records.next(&mut Record::default()).unwrap();
        let record = &vector[start..][..records.position()];
        let fields = Fields::read(record).unwrap();
        assert_eq!(fields.write(), record);
        assert_eq!(fields.0.len(), 6);
        for cut in 0..record.len() {
            assert_eq!(Fields::read(&record[..cut]), None);
        }
        assert_eq!(Fields::read(&[record, &[2]].concat()), None);

        // Every key, in an order of its own.
        let bytes = |len| Value::Bytes((0..len).collect());
        let text = |text: &str| Value::Text(text.as_bytes().to_vec());
        let all = Fields(vec![
            (12, text("twelve")),
            (7, Value::Number(300)),
            (1, text("name")),
            (3, bytes(4)),
            (
                10,
                Value::Texts(vec![b"a".to_vec(), Vec::new(), b"bc".to_vec()]),
            ),
            (5, bytes(32)),
            (6, Value::Bytes((1..14).collect())),
            (11, text("")),
            (2, bytes(8)),
        ]);
        assert_eq!(Fields::read(&all.write()), Some(all.clone()));

        let mut changed = all.clone();
        let attributes = FileAttributes::new()
            .with_mode(0o750)
            .with_modified(Timestamp::utc(1_000_000_000))
            .with_type_creator(*b"TEXT", *b"ttxt");
        changed.set(&attributes).unwrap();
        let mut record = Record::default();
        let data = changed.write();
        Records::new(&data).next(&mut record).unwrap();
        // The other bits stay.
        assert_eq!(record.metadata.mode.as_deref(), Some("-rwxr-s---"));
        assert_eq!(record.metadata.modified, attributes.modified);
        assert_eq!(record.metadata.type_code, Some(*b"TEXT"));
        let same = |key: &u64| !matches!(key, 2 | 4 | 6);
        let rest = |fields: &Fields| -> Vec<_> {
            let fields = fields.0.iter().filter(|field| same(&field.0));
            fields.cloned().collect()
        };
        assert_eq!(rest(&changed), rest(&all));
    }

    #[test]
    #[cfg(feature = "edit")]
    fn stored_times() {
        for seconds in [0, 1, -1, 978_325_200, 1 - EPOCH, 253_402_300_799] {
            let wanted = Timestamp::utc(seconds);
            assert_eq!(time(stored_time(wanted).unwrap()), Some(wanted));
        }
        // 1601 and 1904 stand for no time.
        for seconds in [
            -EPOCH,
            -EPOCH - 1,
            -2_082_844_800,
            253_402_300_800,
            i64::MAX,
        ] {
            assert!(stored_time(Timestamp::utc(seconds)).is_err(), "{seconds}");
        }
    }

    #[test]
    fn times() {
        assert_eq!(
            time(126_227_988_000_000_000),
            Some(Timestamp::utc(978_325_200))
        );
        assert_eq!(time(0), None);
        assert_eq!(time(UNSET_TIME), None);
        assert_eq!(time(u64::MAX), None);
        assert_eq!(time(LAST_TIME - 1), Some(Timestamp::utc(253_402_300_799)));
    }

    #[test]
    fn names() {
        assert_eq!(name(b""), None);
        assert_eq!(name(b"..").as_deref(), Some("__"));
        assert_eq!(name(b"a/b\\c\0").as_deref(), Some("a_b_c_"));
        assert_eq!(name(b"\x8Eclair").as_deref(), Some("\u{E9}clair"));
        assert_eq!(
            name("\u{E9}clair".as_bytes()).as_deref(),
            Some("\u{E9}clair")
        );
    }
}
