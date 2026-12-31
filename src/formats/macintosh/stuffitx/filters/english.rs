// Filter 0: common words written as numbers (filters.md 2).

use crate::compat::Vec;
use crate::formats::common::crc32::crc32;

const CRC32: u32 = 0xFB1D_CFD5;

pub(super) struct Dictionary<'a> {
    text: &'a [u8],
    // Where each word starts, and where one after the last would.
    starts: Vec<u32>,
}

impl<'a> Dictionary<'a> {
    // One word a line. `None` unless it is the list the format is defined with.
    #[allow(dead_code)] // No list is built in.
    pub(super) fn new(text: &'a [u8]) -> Option<Self> {
        (crc32(text) == CRC32).then(|| Self::of(text))
    }

    fn of(text: &'a [u8]) -> Self {
        let ends = text.iter().enumerate().filter(|&(_, &byte)| byte == b'\n');
        let starts = core::iter::once(0).chain(ends.map(|(at, _)| at as u32 + 1));
        Self {
            text,
            starts: starts.collect(),
        }
    }

    fn word(&self, number: usize) -> Option<&'a [u8]> {
        let start = *self.starts.get(number)? as usize;
        let end = *self.starts.get(number + 1)? as usize;
        self.text.get(start..end - 1)
    }

    // The first `len` bytes of the text that `data` stands for; `None` if there
    // are fewer.
    pub(super) fn expand(&self, data: &[u8], len: usize) -> Option<Vec<u8>> {
        let (&codes, data) = data.split_first_chunk::<4>()?;
        let [escape, lower, first, all] = codes;
        let clash = |at: usize| codes[at].is_ascii_alphabetic() || codes[..at].contains(&codes[at]);
        if (0..4).any(clash) {
            return None;
        }
        let mut out: Vec<u8> = Vec::new();
        out.try_reserve_exact(len).ok()?;
        let mut input = data.iter().copied();
        let mut sentence_start = true;
        while out.len() < len {
            let mut byte = input.next()?;
            if byte == escape {
                out.push(input.next()?);
                sentence_start = false;
                continue;
            }
            if byte != lower && byte != first && byte != all {
                if byte.is_ascii_alphabetic() && sentence_start {
                    byte ^= 0x20;
                }
                out.push(byte);
                sentence_start = match byte {
                    b'.' | b'?' | b'!' => true,
                    b' ' | b'\n' | b'\r' | b'\t' => sentence_start,
                    _ => false,
                };
                continue;
            }
            let mut number = 0;
            let mut terminator = None;
            for next in input.by_ref() {
                let digit = match next {
                    b'a'..=b'z' => next - b'a' + 1,
                    b'A'..=b'Z' => next - b'A' + 27,
                    _ => {
                        terminator = Some(next);
                        break;
                    }
                };
                number = number * 52 + usize::from(digit);
                if number + 1 >= self.starts.len() {
                    return None;
                }
            }
            let start = out.len();
            out.extend_from_slice(self.word(number)?);
            let word = &mut out[start..];
            if byte == all {
                word.make_ascii_uppercase();
            }
            if let Some(letter) = word.first_mut() {
                if byte == first {
                    letter.make_ascii_uppercase();
                }
                if sentence_start {
                    *letter ^= 0x20;
                }
            }
            if terminator == Some(escape) {
                terminator = input.next();
                // Cut off, unless the text ends with the word.
                if terminator.is_none() && out.len() < len {
                    return None;
                }
            }
            out.extend(terminator);
            sentence_start = matches!(terminator, Some(b'.' | b'?' | b'!'));
        }
        out.truncate(len);
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORDS: &[u8] = b"the\nand\nthat\nwas\nfor\n";

    fn expand(data: &[u8], len: usize) -> Option<Vec<u8>> {
        let data = [b"\x7F\x80\x81\x82", data].concat();
        Dictionary::of(WORDS).expand(&data, len)
    }

    #[test]
    fn vector() {
        // Section 2.4, with a word 77,079 as there.
        let mut words = WORDS.to_vec();
        for _ in 5..77_079 {
            words.extend_from_slice(b"x\n");
        }
        words.extend_from_slice(b"tableland\n");
        let data = b"\x7F\x80\x81\x82\x80 \x81a \x82b, \x80Bzo. \x80. \x80c";
        let text = b"The And THAT, tableland. The. Was";
        let dictionary = Dictionary::of(&words);
        assert_eq!(dictionary.expand(data, 33).unwrap(), text);
        assert_eq!(dictionary.expand(data, 20).unwrap(), text[..20]);
        assert_eq!(dictionary.expand(data, 34), None);
        assert!(Dictionary::new(&words).is_none());
        // Number 77,080.
        assert_eq!(dictionary.expand(b"\x7F\x80\x81\x82\x80Bzp", 1), None);
    }

    #[test]
    fn sentences_and_escapes() {
        assert_eq!(expand(b"one! 2 two", 10).unwrap(), b"One! 2 two");
        assert_eq!(expand(b"One.\r\n\"x\" y", 11).unwrap(), b"one.\r\n\"x\" y");
        assert_eq!(expand(b"\x7F\x80a.b", 4).unwrap(), b"\x80a.B");
        // An escaped letter ends the word, an escaped full stop the sentence.
        assert_eq!(
            expand(b"\x80\x7Fme \x80\x7F.b", 11).unwrap(),
            b"Theme the.B"
        );
        assert_eq!(expand(b"\x81a\x80b", 5).unwrap(), b"and\x80b");
    }

    #[test]
    fn rejects_bad_input() {
        let dictionary = Dictionary::of(WORDS);
        for data in [
            &b""[..],
            b"\x7F\x80\x81",
            b"\x7F\x80\x81\x7F",
            b"\x7F\x80Q\x82",
        ] {
            assert_eq!(dictionary.expand(data, 0), None);
        }
        for data in [&b"\x7F"[..], b"\x80e", b"\x80", b"\x80\x7F", b"abc"] {
            assert_eq!(expand(data, 4), None);
        }
        assert_eq!(expand(b"\x80", 3).unwrap(), b"The");
        assert_eq!(expand(b"\x80zzzzzzzzzzzzzzzzzzzzzzzzzzzzzz", 3), None);
    }
}
