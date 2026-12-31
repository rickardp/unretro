// Filter 1: Excel worksheets with their fields sorted by kind (filters.md 6).

use crate::compat::Vec;

const TAG: u8 = b'w';
const SECTIONS: usize = 33;
// The fields of records that no known file has.
const UNKNOWN: [usize; 12] = [14, 17, 18, 19, 24, 25, 26, 27, 28, 29, 30, 31];
const OTHERS: usize = 32;

const DAMAGED: &str = "damaged data (Excel filter)";

struct Sections<'a>([&'a [u8]; SECTIONS]);

impl<'a> Sections<'a> {
    fn parse(data: &'a [u8]) -> Option<Self> {
        let (&TAG, mut data) = data.split_first()? else {
            return None;
        };
        let mut sections = [&[][..]; SECTIONS];
        for section in &mut sections {
            let (len, rest) = data.split_first_chunk::<4>()?;
            (*section, data) = rest.split_at_checked(u32::from_be_bytes(*len) as usize)?;
        }
        data.is_empty().then_some(Self(sections))
    }

    fn take(&mut self, section: usize, len: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.0[section].split_at_checked(len)?;
        self.0[section] = rest;
        Some(taken)
    }

    fn byte(&mut self, section: usize) -> Option<u8> {
        self.take(section, 1).map(|byte| byte[0])
    }

    fn pair(&mut self, first: usize) -> Option<[u8; 2]> {
        Some([self.byte(first)?, self.byte(first + 1)?])
    }
}

pub(super) fn restore(data: &[u8]) -> Result<Vec<u8>, &'static str> {
    let mut sections = Sections::parse(data).ok_or(DAMAGED)?;
    if UNKNOWN.iter().any(|&at| !sections.0[at].is_empty()) {
        return Err("unsupported filter 1 (BIFF) for these Excel records");
    }
    let mut out = Vec::new();
    // Every byte comes from a section.
    out.try_reserve_exact(data.len()).map_err(|_| DAMAGED)?;
    let mut previous = Cell::default();
    while !sections.0[0].is_empty() {
        previous.record(&mut sections, &mut out).ok_or(DAMAGED)?;
    }
    // What follows the last whole record.
    out.extend_from_slice(sections.0[OTHERS]);
    Ok(out)
}

// The low bytes of the last row and column, and the last range of columns.
#[derive(Default)]
struct Cell {
    row: u8,
    column: u8,
    range: [u8; 2],
}

impl Cell {
    fn record(&mut self, sections: &mut Sections<'_>, out: &mut Vec<u8>) -> Option<()> {
        let kind = sections.pair(0)?;
        let len = sections.pair(2)?;
        out.extend_from_slice(&kind);
        out.extend_from_slice(&len);
        match (u16::from_le_bytes(kind), u16::from_le_bytes(len)) {
            (2, 9) => {
                self.place(sections, out)?;
                out.extend_from_slice(&sections.pair(9)?);
            }
            (3, 15) => {
                self.place(sections, out)?;
                out.extend_from_slice(sections.take(11, 8)?);
            }
            (4, 8..) => {
                self.place(sections, out)?;
                let len = sections.byte(12)?;
                out.push(len);
                out.extend_from_slice(sections.take(13, len.into())?);
            }
            (5, 9) => {
                self.place(sections, out)?;
                out.extend_from_slice(&sections.pair(15)?);
            }
            (36, 4) => {
                for (at, column) in self.range.iter_mut().enumerate() {
                    *column = column.wrapping_add(sections.byte(20 + at)?);
                    out.push(*column);
                }
                out.extend_from_slice(&sections.pair(22)?);
            }
            (_, len) => out.extend_from_slice(sections.take(OTHERS, len.into())?),
        }
        Some(())
    }

    // Row, column and the attributes of a cell.
    fn place(&mut self, sections: &mut Sections<'_>, out: &mut Vec<u8>) -> Option<()> {
        let [row, row_high] = sections.pair(4)?;
        let [column, column_high] = sections.pair(6)?;
        self.row = self.row.wrapping_add(row);
        self.column = self.column.wrapping_add(column);
        out.extend_from_slice(&[self.row, row_high, self.column, column_high]);
        out.extend_from_slice(sections.take(8, 3)?);
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compat::vec;

    // Section 6.3.
    const SHEET: &[u8] = b"\x09\0\x04\0\x02\0\x10\0\
        \x24\0\x04\0\x01\x02\xA0\x09\
        \x04\0\x0A\0\xFF\0\x03\0abc\x02Q1\
        \x02\0\x09\0\0\x01\0\0abc\x19\x05\
        \x03\0\x0F\0\0\x01\x01\0abc12345678\
        \x05\0\x09\0\0\x01\x02\0abc\0\x01\
        \x05\0\x09";

    fn packed() -> Vec<u8> {
        let sections: [&[u8]; SECTIONS] = {
            let mut sections = [&[][..]; SECTIONS];
            sections[0] = b"\x09\x24\x04\x02\x03\x05";
            sections[1] = b"\0\0\0\0\0\0";
            sections[2] = b"\x04\x04\x0A\x09\x0F\x09";
            sections[3] = b"\0\0\0\0\0\0";
            sections[4] = b"\xFF\x01\0\0";
            sections[5] = b"\0\x01\x01\x01";
            sections[6] = b"\x03\xFD\x01\x01";
            sections[7] = b"\0\0\0\0";
            sections[8] = b"abcabcabcabc";
            sections[9] = b"\x19";
            sections[10] = b"\x05";
            sections[11] = b"12345678";
            sections[12] = b"\x02";
            sections[13] = b"Q1";
            sections[15] = b"\0";
            sections[16] = b"\x01";
            sections[20] = b"\x01";
            sections[21] = b"\x02";
            sections[22] = b"\xA0";
            sections[23] = b"\x09";
            sections[OTHERS] = b"\x02\0\x10\0\x05\0\x09";
            sections
        };
        let mut data = vec![TAG];
        for section in sections {
            data.extend_from_slice(&(section.len() as u32).to_be_bytes());
            data.extend_from_slice(section);
        }
        data
    }

    #[test]
    fn vector() {
        assert_eq!(restore(&packed()).unwrap(), SHEET);
    }

    #[test]
    fn damage_is_noticed() {
        let data = packed();
        for cut in 0..data.len() {
            assert_eq!(restore(&data[..cut]), Err(DAMAGED));
        }
        for at in 0..data.len() {
            let mut damaged = data.clone();
            damaged[at] ^= 0x41;
            if let Ok(sheet) = restore(&damaged) {
                assert!(sheet.len() <= data.len());
            }
        }
        // Section 14 with a byte in it.
        let mut other = vec![TAG];
        for at in 0..SECTIONS {
            other.extend_from_slice(&u32::from(at == 14).to_be_bytes());
            other.extend_from_slice(&[7][..usize::from(at == 14)]);
        }
        assert!(restore(&other).unwrap_err().contains("BIFF"));
    }
}
