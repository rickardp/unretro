// Filters applied before compression (filters.md). Each works on a whole
// stream.

mod biff;
mod english;

use crate::compat::{Cow, String, Vec, format};

use english::Dictionary;

const ENGLISH: u64 = 0;
const BIFF: u64 = 1;
const X86: u64 = 2;
const M68K: u64 = 4;
const TIFF: u64 = 6;

// The word list of filter 0. Its licence is not settled, so none is built in;
// `Dictionary::new` checks the text of one.
const fn dictionary() -> Option<Dictionary<'static>> {
    None
}

pub(super) struct Filter {
    kind: u64,
    dictionary: Option<Dictionary<'static>>,
}

impl Filter {
    // An error names the filter that is not supported.
    pub(super) fn new(kind: u64) -> Result<Self, Cow<'static, str>> {
        let missing = match kind {
            ENGLISH => match dictionary() {
                None => {
                    return Err("the English text filter needs the StuffIt X word list \
                         (dictionary with CRC-32 FB1DCFD5), which this build lacks"
                        .into());
                }
                dictionary => return Ok(Self { kind, dictionary }),
            },
            BIFF | X86 | M68K | TIFF => {
                return Ok(Self {
                    kind,
                    dictionary: None,
                });
            }
            3 => "PEFF",
            5 => "SPARC",
            7 => "WAV",
            8 => "WRT",
            _ => "unknown",
        };
        let message: String = format!("unsupported filter {kind} ({missing})");
        Err(message.into())
    }

    // More than the filter can take to give `len` bytes.
    pub(super) const fn input_limit(&self, len: usize) -> usize {
        match self.kind {
            X86 | M68K => len,
            _ => len.saturating_mul(2).saturating_add(256),
        }
    }

    // The original of `data`, which has `len` bytes unless there is an error.
    pub(super) fn undo(&self, mut data: Vec<u8>, len: usize) -> Result<Vec<u8>, &'static str> {
        match self.kind {
            BIFF => return biff::restore(&data),
            X86 => x86(&mut data, u32::wrapping_sub),
            M68K => m68k(&mut data, u16::wrapping_sub),
            TIFF => tiff(&mut data).ok_or("damaged data (TIFF filter)")?,
            _ => {
                let dictionary = self.dictionary.as_ref();
                return dictionary
                    .and_then(|dictionary| dictionary.expand(&data, len))
                    .ok_or("damaged data (English text filter)");
            }
        }
        Ok(data)
    }
}

// Whether `apply` gives what `undo` makes the original of. The English text
// filter needs its word list and nothing here makes BIFF records.
#[cfg(feature = "edit")]
pub(super) const fn can_apply(kind: u64) -> bool {
    matches!(kind, X86 | M68K | TIFF)
}

#[cfg(feature = "edit")]
pub(super) fn apply(kind: u64, mut data: Vec<u8>) -> Vec<u8> {
    match kind {
        X86 => x86(&mut data, u32::wrapping_add),
        M68K => m68k(&mut data, u16::wrapping_add),
        TIFF => {
            // The width of the image is but a hint, and 0 stands for none.
            let mut pieces = Vec::with_capacity(data.len() + data.len() / 8192 + 7);
            for piece in data.chunks(65_536).chain([&[][..]]) {
                pieces.extend_from_slice(&(piece.len() as u32).to_be_bytes());
                pieces.extend_from_slice(&[0; 3]);
                pieces.extend_from_slice(piece);
            }
            return pieces;
        }
        _ => debug_assert!(false, "filter {kind}"),
    }
    data
}

// Section 3. `shifted` takes the place of an operand off or, to filter, adds it.
// Both find the same operands: a byte that sets the history is no 0 or FF in
// the operand it is part of.
fn x86(data: &mut [u8], shifted: fn(u32, u32) -> u32) {
    // One less than the distance to the last opcode byte, which starts 6 back.
    let mut distance = 5usize;
    let mut history = 0u8;
    let mut at = 0;
    while let Some(&[opcode, a, b, c, top]) = data.get(at..).and_then(<[u8]>::first_chunk) {
        distance += 1;
        if opcode != 0xE8 && opcode != 0xE9 {
            at += 1;
            continue;
        }
        if distance > 5 {
            history = 0;
        }
        for _ in 0..distance.min(5) {
            history = (history & 0x77) << 1;
        }
        distance = 0;
        if top != 0 && top != 0xFF {
            history |= 1;
            at += 1;
            continue;
        }
        let shift = match history {
            0 => None,
            2 => Some(16),
            4 => Some(8),
            8 => Some(0),
            _ => {
                history |= 0x11;
                at += 1;
                continue;
            }
        };
        let place = (at as u32).wrapping_add(6);
        let mut operand = shifted(u32::from_le_bytes([a, b, c, top]), place);
        if let Some(shift) = shift {
            if matches!((operand >> shift) as u8, 0 | 0xFF) {
                operand = shifted(operand ^ ((1 << (shift + 8)) - 1), place);
            }
        }
        // The low 25 bits with their sign.
        let operand = ((operand << 7) as i32 >> 7) as u32;
        data[at + 1..at + 5].copy_from_slice(&operand.to_le_bytes());
        history = 0;
        distance = 4;
        at += 5;
    }
}

// Section 4.
fn m68k(data: &mut [u8], shifted: fn(u16, u16) -> u16) {
    let mut at = 0;
    while let Some(&[a, b, c, d]) = data.get(at..).and_then(<[u8]>::first_chunk) {
        // JSR, JMP and LEA relative to the program counter.
        if matches!(
            (a, b),
            (0x4E, 0xBA)
                | (
                    0x41 | 0x43 | 0x45 | 0x47 | 0x49 | 0x4B | 0x4D | 0x4E | 0x4F,
                    0xFA
                )
        ) {
            let operand = shifted(u16::from_be_bytes([c, d]), at as u16);
            data[at + 2..at + 4].copy_from_slice(&operand.to_be_bytes());
            at += 2;
        }
        at += 2;
    }
}

// Section 5. Only the compressor needs the widths between the pieces.
fn tiff(data: &mut Vec<u8>) -> Option<()> {
    let (mut from, mut to) = (0usize, 0);
    loop {
        let (header, piece) = data.get(from..)?.split_first_chunk::<7>()?;
        let len = u32::from_be_bytes(*header.first_chunk()?) as usize;
        piece.get(..len)?;
        if len == 0 {
            data.truncate(to);
            return Some(());
        }
        data.copy_within(from + 7..from + 7 + len, to);
        from += 7 + len;
        to += len;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn x86_vector() {
        let mut data =
            *b"\x90\xE8\x0B\0\0\0\x90\xE9\x0E\xFE\xFF\xFF\x0F\xE8\0\0\0\x12\xE8\xE8\xFF\0\0\0\
            \xE8\0\0\x01\0\0\0\0\0";
        x86(&mut data, u32::wrapping_sub);
        assert_eq!(
            data,
            *b"\x90\xE8\x04\0\0\0\x90\xE9\x01\xFE\xFF\xFF\x0F\xE8\0\0\0\x12\xE8\xD0\xFF\0\0\0\
            \xE8\xE2\xFF\0\0\0\0\0\0"
        );
    }

    #[test]
    fn m68k_vector() {
        let mut data = *b"\x4E\x71\x4E\xBA\x01\x06\x4E\x71\x4E\xFA\0\0\x43\xFA\0\x0A\x48\x7A\0\x08\
            \x4E\x75\0\x4E\xBA\0\0\x61\0\0\x10\x41\xFA";
        m68k(&mut data, u16::wrapping_sub);
        assert_eq!(
            data,
            *b"\x4E\x71\x4E\xBA\x01\x04\x4E\x71\x4E\xFA\xFF\xF8\x43\xFA\xFF\xFE\x48\x7A\0\x08\
            \x4E\x75\0\x4E\xBA\0\0\x61\0\0\x10\x41\xFA"
        );
    }

    #[test]
    fn opcodes_at_the_end_stay() {
        for len in 0..5 {
            let mut data = crate::compat::vec![0xE8; len];
            x86(&mut data, u32::wrapping_sub);
            assert!(data.iter().all(|&byte| byte == 0xE8));
        }
        for len in 0..4 {
            let mut data = b"\x4E\xBA\0"[..len].to_vec();
            m68k(&mut data, u16::wrapping_sub);
            assert_eq!(data, b"\x4E\xBA\0"[..len]);
        }
    }

    #[test]
    #[cfg(feature = "edit")]
    fn applied_filters_can_be_undone() {
        // Mostly bytes that matter to the filters.
        let common = [
            0xE8, 0xE9, 0, 0xFF, 1, 0x7F, 0x80, 0x4E, 0xBA, 0xFA, 0x41, 0x90,
        ];
        let mut state = 1u32;
        let mut data = Vec::new();
        for len in (0..300).chain([65_535, 65_536, 65_537, 400_000]) {
            data.clear();
            for _ in 0..len {
                state = state.wrapping_mul(0x0019_660D).wrapping_add(0x3C6E_F35F);
                data.push(match (state >> 16) as usize % 16 {
                    at if at < common.len() => common[at],
                    _ => (state >> 24) as u8,
                });
            }
            for kind in [X86, M68K, TIFF] {
                let filtered = apply(kind, data.clone());
                let filter = Filter::new(kind).unwrap();
                assert!(filtered.len() <= filter.input_limit(len));
                assert_eq!(
                    filter.undo(filtered, len).as_ref(),
                    Ok(&data),
                    "{kind} {len}"
                );
            }
        }
        for kind in 0..10 {
            assert_eq!(can_apply(kind), [X86, M68K, TIFF].contains(&kind));
        }
    }

    #[test]
    fn tiff_vector() {
        let packed = b"\0\0\0\x05\0\0\0MM\0*\0\0\0\0\x03\0\x04\x14abc\0\0\0\0\0\0\0";
        let mut data = packed.to_vec();
        assert_eq!(tiff(&mut data), Some(()));
        assert_eq!(data, b"MM\0*\0abc");
        for cut in 0..packed.len() {
            assert_eq!(tiff(&mut packed[..cut].to_vec()), None);
        }
    }

    #[test]
    fn others_are_named() {
        assert!(
            [BIFF, X86, M68K, TIFF]
                .into_iter()
                .all(|kind| Filter::new(kind).is_ok())
        );
        for (kind, name) in [(0, "FB1DCFD5"), (3, "PEFF"), (7, "WAV"), (99, "unknown")] {
            let why = Filter::new(kind).err().unwrap();
            assert!(why.contains(name), "{why}");
        }
    }
}
