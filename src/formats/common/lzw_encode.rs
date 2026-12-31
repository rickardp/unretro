use std::{
    collections::HashMap,
    io::{self, Write},
};

const CLEAR: u32 = 256;
const MIN_WIDTH: u32 = 9;

// .Z aligns groups of eight codes at every change in width, including non-block streams.
struct Codes<'a> {
    out: &'a mut dyn Write,
    group: [u8; 16],
    bits: usize,
    width: u32,
}

impl Codes<'_> {
    fn emit(&mut self, code: u32) -> io::Result<()> {
        let start = self.bits / 8;
        let packed = (code << (self.bits % 8)).to_le_bytes();
        self.bits += self.width as usize;
        let end = self.bits.div_ceil(8);
        for (dest, byte) in self.group[start..end].iter_mut().zip(packed) {
            *dest |= byte;
        }
        if self.bits == self.width as usize * 8 {
            self.flush_group(true)?;
        }
        Ok(())
    }

    fn flush_group(&mut self, pad: bool) -> io::Result<()> {
        if self.bits != 0 {
            let len = if pad {
                self.width as usize
            } else {
                self.bits.div_ceil(8)
            };
            self.out.write_all(&self.group[..len])?;
            self.group.fill(0);
            self.bits = 0;
        }
        Ok(())
    }
}

pub(crate) struct Encoder<'a> {
    codes: Codes<'a>,
    dictionary: HashMap<(u32, u8), u32>,
    next: u32,
    max_width: u32,
    table_limit: u32,
    prefix: Option<u32>,
    // Length of the string of `prefix`, and how long one may get.
    length: usize,
    longest: usize,
    block: bool,
}

impl<'a> Encoder<'a> {
    pub(crate) fn new(max_width: u32, block: bool, out: &'a mut dyn Write) -> Self {
        Self {
            codes: Codes {
                out,
                group: [0; 16],
                bits: 0,
                width: MIN_WIDTH,
            },
            dictionary: HashMap::new(),
            next: CLEAR + u32::from(block),
            max_width,
            table_limit: 1 << max_width,
            prefix: None,
            length: 0,
            longest: usize::MAX,
            block,
        }
    }

    // Each code then stands for at most `longest` bytes.
    #[cfg(any(feature = "dos", feature = "macintosh"))]
    pub(crate) const fn with_longest(mut self, longest: usize) -> Self {
        self.longest = longest;
        self
    }

    pub(crate) fn finish(mut self) -> io::Result<()> {
        if let Some(prefix) = self.prefix {
            self.codes.emit(prefix)?;
        }
        self.codes.flush_group(false)
    }
}

impl Write for Encoder<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        for &byte in bytes {
            if let Some(prefix) = self.prefix {
                if self.length < self.longest {
                    if let Some(&code) = self.dictionary.get(&(prefix, byte)) {
                        self.prefix = Some(code);
                        self.length += 1;
                        continue;
                    }
                }
                self.codes.emit(prefix)?;
                // The decoder inserts its entry one code later than this encoder.
                if self.next == 1 << self.codes.width {
                    if self.codes.width < self.max_width {
                        self.codes.flush_group(true)?;
                        self.codes.width += 1;
                    } else if self.max_width == 9 && !self.block {
                        // Historical width-nine streams switch to ten bits on a full table.
                        self.codes.flush_group(true)?;
                        self.codes.width = 10;
                    }
                }
                if self.block && self.max_width == 9 && self.next == self.table_limit - 1 {
                    // Reset before different width-nine decoder dialects diverge.
                    self.codes.emit(CLEAR)?;
                    self.codes.flush_group(true)?;
                    self.dictionary.clear();
                    self.next = CLEAR + 1;
                } else if self.next < self.table_limit {
                    self.dictionary.insert((prefix, byte), self.next);
                    self.next += 1;
                }
            }
            self.prefix = Some(u32::from(byte));
            self.length = 1;
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.codes.out.flush()
    }
}
