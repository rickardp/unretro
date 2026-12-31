// The two CRC-16 of old archivers, both with initial value 0 and no final XOR.

const fn arc_table() -> [u16; 256] {
    let mut table = [0u16; 256];
    let mut i = 0;
    while i < 256 {
        let mut reg = i as u16;
        let mut bit = 0;
        while bit < 8 {
            reg = if reg & 1 != 0 {
                (reg >> 1) ^ 0xA001
            } else {
                reg >> 1
            };
            bit += 1;
        }
        table[i] = reg;
        i += 1;
    }
    table
}

#[cfg(feature = "macintosh")]
const fn xmodem_table() -> [u16; 256] {
    let mut table = [0u16; 256];
    let mut i = 0;
    while i < 256 {
        let mut reg = (i as u16) << 8;
        let mut bit = 0;
        while bit < 8 {
            reg = if reg & 0x8000 != 0 {
                (reg << 1) ^ 0x1021
            } else {
                reg << 1
            };
            bit += 1;
        }
        table[i] = reg;
        i += 1;
    }
    table
}

static ARC: [u16; 256] = arc_table();
#[cfg(feature = "macintosh")]
static XMODEM: [u16; 256] = xmodem_table();

// Polynomial 8005 reflected ("123456789" gives BB3D): LHA, ARC, ZOO, StuffIt.
// Continues from `crc`, so a header can be summed in pieces with its own
// checksum field taken as zeros.
pub(crate) fn arc_update(crc: u16, data: &[u8]) -> u16 {
    data.iter().fold(crc, |reg, &byte| {
        (reg >> 8) ^ ARC[usize::from((reg as u8) ^ byte)]
    })
}

#[cfg_attr(not(feature = "macintosh"), allow(dead_code))]
pub(crate) fn arc(data: &[u8]) -> u16 {
    arc_update(0, data)
}

// Polynomial 1021, high bit first ("123456789" gives 31C3): PackIt and
// DiskDoubler.
#[cfg(feature = "macintosh")]
pub(crate) fn xmodem_update(crc: u16, data: &[u8]) -> u16 {
    data.iter().fold(crc, |reg, &byte| {
        (reg << 8) ^ XMODEM[usize::from((reg >> 8) as u8 ^ byte)]
    })
}

#[cfg(feature = "macintosh")]
pub(crate) fn xmodem(data: &[u8]) -> u16 {
    xmodem_update(0, data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_values() {
        assert_eq!(arc(b"123456789"), 0xBB3D);
        assert_eq!(arc_update(arc(b"1234"), b"56789"), 0xBB3D);
        #[cfg(feature = "macintosh")]
        {
            assert_eq!(xmodem(b"123456789"), 0x31C3);
            assert_eq!(xmodem_update(xmodem(b"1234"), b"56789"), 0x31C3);
        }
    }
}
