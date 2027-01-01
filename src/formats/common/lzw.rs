// The code stream of Unix `compress`, also used without its header by ARC,
// Spark and DiskDoubler. Section numbers refer to docs/compress/format.md.

use crate::compat::{Vec, vec};

pub(crate) const MIN_WIDTH: u32 = 9;
pub(crate) const MAX_WIDTH: u32 = 16;

pub(crate) const CLEAR: u32 = 256;

// A string is shorter than the table has entries.
#[cfg(any(feature = "dos", feature = "macintosh"))]
const MAX_STRING: usize = 1 << MAX_WIDTH;

// Reads `width` (9..=16) bits starting at stream bit `bit`, least significant
// bit first. The caller guarantees the code lies inside `data`.
pub(crate) fn read_code(data: &[u8], bit: u64, width: u32) -> u32 {
    let Ok(index) = usize::try_from(bit / 8) else {
        return 0;
    };
    let byte = |offset: usize| {
        index
            .checked_add(offset)
            .and_then(|at| data.get(at))
            .map_or(0, |&value| u32::from(value))
    };
    let raw = byte(0) | (byte(1) << 8) | (byte(2) << 16);
    (raw >> (bit % 8)) & ((1 << width) - 1)
}

pub(crate) struct Step {
    // A literal, an existing table entry or `entry` itself.
    pub code: u32,
    // The table entry that this code completes: the string of the previous
    // code and the first byte of this one.
    pub entry: Option<u32>,
}

// Reads the codes of a stream other than CLEAR.
#[derive(Clone)]
pub(crate) struct Codes {
    block_mode: bool,
    width_limit: u32,
    table_limit: u32,
    width: u32,
    free: u32,
    // Whether there is a previous code since the start or the last CLEAR.
    follows: bool,
    seen_code: bool,
    pos: u64,
    // Where the codes of the current width began.
    origin: u64,
}

impl Codes {
    // `max_width` is 9 to 16; the codes begin at byte `start`.
    pub(crate) fn new(max_width: u32, block_mode: bool, start: usize) -> Self {
        let pos = (start as u64) * 8;
        let mut codes = Self {
            block_mode,
            // Maximum width 9 is read the historical way: 10-bit codes once the
            // 512-entry table is full. Newer ncompress keeps 9-bit codes instead;
            // such streams fail here rather than being guessed at.
            width_limit: max_width.max(MIN_WIDTH + 1),
            table_limit: 1 << max_width,
            width: MIN_WIDTH,
            free: 0,
            follows: false,
            seen_code: false,
            pos,
            origin: pos,
        };
        codes.clear();
        codes
    }

    pub(crate) const fn table_size(&self) -> usize {
        self.table_limit as usize
    }

    fn clear(&mut self) {
        self.width = MIN_WIDTH;
        self.free = CLEAR + u32::from(self.block_mode);
        self.follows = false;
    }

    // Moves to the next multiple of eight codes from the origin. The skipped
    // bits hold arbitrary data.
    fn skip_group(&mut self) {
        let group = u64::from(self.width) * 8;
        let used = (self.pos - self.origin) % group;
        if used != 0 {
            self.pos = self.pos.saturating_add(group - used);
        }
        self.origin = self.pos;
    }

    pub(crate) fn next(&mut self, data: &[u8]) -> Result<Option<Step>, &'static str> {
        let total_bits = (data.len() as u64).saturating_mul(8);
        loop {
            if self.free >= 1 << self.width && self.width < self.width_limit {
                self.skip_group();
                self.width += 1;
            }
            // Left-over bits short of a whole code end the stream.
            if self.pos.saturating_add(u64::from(self.width)) > total_bits {
                return Ok(None);
            }
            let code = read_code(data, self.pos, self.width);
            self.pos += u64::from(self.width);

            if self.block_mode && code == CLEAR {
                if !self.seen_code {
                    return Err("stream starts with a CLEAR code");
                }
                self.skip_group();
                self.clear();
                continue;
            }
            self.seen_code = true;

            if !self.follows {
                if code >= CLEAR {
                    return Err("string code without a previous code");
                }
                self.follows = true;
                return Ok(Some(Step { code, entry: None }));
            }
            let entry = (self.free < self.table_limit).then_some(self.free);
            if code >= CLEAR && code >= self.free && entry != Some(code) {
                return Err("code beyond the string table");
            }
            self.free += u32::from(entry.is_some());
            return Ok(Some(Step { code, entry }));
        }
    }
}

// The state of decoding without reference to the output. Entries are chains
// of codes that lead to a literal.
#[derive(Clone)]
pub(crate) struct Strings {
    codes: Codes,
    previous: u32,
    // Of the string of the previous code.
    first_byte: u8,
    prefixes: Vec<u16>,
    last_bytes: Vec<u8>,
}

impl Strings {
    pub(crate) fn new(codes: Codes) -> Self {
        let size = codes.table_size();
        Self {
            codes,
            previous: 0,
            first_byte: 0,
            prefixes: vec![0; size],
            last_bytes: vec![0; size],
        }
    }

    #[cfg(feature = "common")]
    pub(crate) const fn input_read(&self) -> u64 {
        self.codes.pos / 8
    }

    // Appends the string of the next code; false at the end.
    pub(crate) fn step(&mut self, data: &[u8], out: &mut Vec<u8>) -> Result<bool, &'static str> {
        let Some(Step { code, entry }) = self.codes.next(data)? else {
            return Ok(false);
        };
        if let Some(entry) = entry {
            self.prefixes[entry as usize] = self.previous as u16;
            // Right if the code is this very entry.
            self.last_bytes[entry as usize] = self.first_byte;
        }
        self.previous = code;

        let start = out.len();
        let mut at = code;
        while at >= CLEAR {
            out.push(self.last_bytes[at as usize]);
            at = u32::from(self.prefixes[at as usize]);
        }
        out.push(at as u8);
        out[start..].reverse();
        self.first_byte = at as u8;
        if let Some(entry) = entry {
            self.last_bytes[entry as usize] = self.first_byte;
        }
        Ok(true)
    }
}

#[cfg(any(feature = "dos", feature = "macintosh"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(feature = "dos"), allow(dead_code))]
pub(crate) enum LzwError {
    Corrupt(&'static str),
    // More than `limit` bytes, or no memory for them.
    Limit,
}

// All strings of a stream without a header. With `clip` the output ends at
// `limit` bytes, wherever the stream is; otherwise having more is an error.
#[cfg(any(feature = "dos", feature = "macintosh"))]
pub(crate) fn decode(
    codes: &[u8],
    max_width: u32,
    block_mode: bool,
    limit: usize,
    clip: bool,
) -> Result<Vec<u8>, LzwError> {
    if !(MIN_WIDTH..=MAX_WIDTH).contains(&max_width) {
        return Err(LzwError::Corrupt("code width out of range"));
    }
    let mut strings = Strings::new(Codes::new(max_width, block_mode, 0));
    let mut out = Vec::new();
    while !clip || out.len() < limit {
        out.try_reserve(MAX_STRING).map_err(|_| LzwError::Limit)?;
        if !strings.step(codes, &mut out).map_err(LzwError::Corrupt)? {
            break;
        }
        if out.len() > limit {
            if !clip {
                return Err(LzwError::Limit);
            }
            out.truncate(limit);
        }
    }
    Ok(out)
}

#[cfg(all(test, any(feature = "dos", feature = "macintosh")))]
mod tests {
    use super::*;

    // Codes 65, 66, 257, 259, 258, 45, 262, 263, 264, 262, 144, 260 of nine
    // bits (docs/arc/README.md 3.5).
    const CODES: [u8; 14] = [
        0x41, 0x84, 0x04, 0x1C, 0x28, 0xB0, 0x85, 0xC1, 0x83, 0x08, 0x0D, 0x42, 0x22, 0x08,
    ];
    const TEXT: &[u8] = b"ABABABABA------------\x90ABAB";

    #[test]
    fn decodes_streams_without_a_header() {
        for width in [13, 16] {
            let out = decode(&CODES, width, true, TEXT.len(), false);
            assert_eq!(out.as_deref(), Ok(TEXT));
        }
        assert_eq!(
            decode(&CODES, 13, true, TEXT.len() - 1, false),
            Err(LzwError::Limit)
        );
        let clipped = decode(&CODES, 13, true, 10, true);
        assert_eq!(clipped.as_deref(), Ok(&TEXT[..10]));
        assert!(decode(&CODES, 17, true, 10, true).is_err());
        assert!(decode(&[0xFF; 4], 13, true, 10, true).is_err());
    }
}
