//! Names of HFS Plus volumes.
use super::unicode_tables::{MARKS, PARTS, SMALL, UNSETTLED};
use std::cmp::Ordering;

const MAX_UNITS: usize = 255;
// First Hangul syllable and first letters of each kind.
const SYLLABLES: u32 = 0xac00;
const LEADS: u32 = 0x1100;
const VOWELS: u32 = 0x1161;
const TAILS: u32 = 0x11a7;

fn find<T: Copy>(table: &[T], c: u32, first: impl Fn(T) -> u32) -> Option<T> {
    let i = table.partition_point(|&row| first(row) <= c);
    i.checked_sub(1).map(|i| table[i])
}

/// The order of a combining mark among others; 0 for other characters.
fn class(c: char) -> u8 {
    let c = c as u32;
    find(&MARKS, c, |row| row.0)
        .filter(|&(first, len, _)| c - first < u32::from(len))
        .map_or(0, |(_, _, class)| class)
}

fn push_parts(c: char, out: &mut Vec<char>) {
    let code = c as u32;
    let pair = find(&PARTS, code, |row| row.0.into()).filter(|row| u32::from(row.0) == code);
    let push = |code: u32, out: &mut Vec<char>| out.extend(char::from_u32(code));
    if let Some((_, first, second)) = pair {
        push_parts(char::from_u32(first.into()).unwrap_or(c), out);
        if second != 0 {
            push(second.into(), out);
        }
    } else if let Some(i) = code.checked_sub(SYLLABLES).filter(|&i| i < 11_172) {
        push(LEADS + i / 588, out);
        push(VOWELS + i % 588 / 28, out);
        if i % 28 != 0 {
            push(TAILS + i % 28, out);
        }
    } else {
        out.push(c);
    }
}

/// The form in which volumes keep names: characters in parts, in canonical order.
fn decompose(name: &str) -> String {
    if name.is_ascii() {
        return name.to_owned();
    }
    let mut chars = Vec::with_capacity(name.len());
    for c in name.chars() {
        push_parts(c, &mut chars);
    }
    let marks = |a: &char, b: &char| class(*a) != 0 && class(*b) != 0;
    for run in chars.chunk_by_mut(marks) {
        run.sort_by_key(|&c| class(c));
    }
    chars.into_iter().collect()
}

pub(super) fn is_decomposed(name: &[u8]) -> bool {
    decode(name).is_none_or(|name| decompose(&name) == name)
}

/// The name as stored, or `None` if the volume cannot hold it.
pub(super) fn encode(name: &str) -> Option<Vec<u8>> {
    let unsettled = |c: char| {
        find(&UNSETTLED, c.into(), |row| row.0).is_some_and(|(_, last)| u32::from(c) <= last)
    };
    if name.chars().any(unsettled) {
        return None;
    }
    let name = decompose(name);
    let bytes: Vec<_> = name.encode_utf16().flat_map(u16::to_be_bytes).collect();
    (1..=MAX_UNITS * 2).contains(&bytes.len()).then_some(bytes)
}

fn units(name: &[u8]) -> impl Iterator<Item = u16> {
    name.chunks_exact(2)
        .map(|unit| u16::from_be_bytes([unit[0], unit[1]]))
}

pub(super) fn decode(name: &[u8]) -> Option<String> {
    char::decode_utf16(units(name))
        .collect::<Result<_, _>>()
        .ok()
}

// The character that stands for this one in comparisons, or `None` if they
// skip it.
fn fold(c: u16) -> Option<u16> {
    match c {
        // Sorts behind all others.
        0 => Some(0xffff),
        0x200c..=0x200f | 0x202a..=0x202e | 0x206a..=0x206f | 0xfeff => None,
        _ => {
            let row = find(&SMALL, c.into(), |row| row.0.into());
            let row = row.filter(|&(first, last, step, _)| c <= last && (c - first) % step == 0);
            Some(row.map_or(c, |(.., distance)| c + distance))
        }
    }
}

pub(super) fn order(a: &[u8], b: &[u8]) -> Ordering {
    units(a).filter_map(fold).cmp(units(b).filter_map(fold))
}

/// One spelling for all paths that a volume takes as the same.
pub(super) fn fold_path(path: &str) -> String {
    let fold = |c: char| match u16::try_from(u32::from(c)) {
        Ok(unit) => fold(unit).and_then(|unit| char::from_u32(unit.into())),
        Err(_) => Some(c),
    };
    let fold = |part: &str| -> String {
        let folded: String = decompose(part).chars().filter_map(fold).collect();
        // The names without anything to compare are one name.
        if folded.is_empty() && !part.is_empty() {
            "\u{1}".to_owned()
        } else {
            folded
        }
    };
    path.split('/').map(fold).collect::<Vec<_>>().join("/")
}

/// The same for volumes that tell upper from lower case.
pub(super) fn exact_path(path: &str) -> String {
    decompose(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stored(name: &str) -> Vec<u8> {
        name.encode_utf16().flat_map(u16::to_be_bytes).collect()
    }

    // As `hdiutil makehybrid` stores and sorts names.
    #[test]
    fn names_are_stored_in_parts() {
        for (name, parts) in [
            ("Café", "Cafe\u{301}"),
            ("Ǻ", "A\u{30a}\u{301}"),
            ("ᾂ", "α\u{313}\u{300}\u{345}"),
            ("한글", "\u{1112}\u{1161}\u{11ab}\u{1100}\u{1173}\u{11af}"),
            ("が", "か\u{3099}"),
            ("a\u{301}\u{323}", "a\u{323}\u{301}"),
            ("a\u{323}b\u{301}", "a\u{323}b\u{301}"),
            // Characters for compatibility stay.
            ("ﬁ Å ①", "ﬁ A\u{30a} ①"),
            ("\u{212b}\u{f900}", "\u{212b}\u{f900}"),
        ] {
            assert_eq!(encode(name), Some(stored(parts)), "{name}");
            assert_eq!(encode(parts), Some(stored(parts)), "{name}");
            assert!(is_decomposed(&stored(parts)));
            assert_eq!(is_decomposed(&stored(name)), name == parts);
        }
        assert_eq!(encode("\u{1d15e}"), None);
        assert_eq!(encode(""), None);
        assert!(encode(&"é".repeat(127)).is_some());
        assert!(encode(&"é".repeat(128)).is_none());
    }

    #[test]
    fn order_ignores_case_and_some_characters() {
        let compare = |a: &str, b: &str| order(&stored(a), &stored(b));
        for (a, b) in [
            ("a", "B"),
            ("[", "Z"),
            ("_", "a"),
            ("a", "a\u{301}"),
            ("z", "æ"),
            ("z", "\0"),
            ("\u{fffd}", "\0"),
            ("", "a"),
            // By UTF-16 units.
            ("🎉", "\u{ff01}"),
        ] {
            assert!(compare(a, b).is_lt() && compare(b, a).is_gt(), "{a} {b}");
        }
        for (a, b) in [
            ("README", "ReadMe"),
            ("ÆØÞ", "æøþ"),
            ("ΣЯ", "σя"),
            ("Ǆ", "ǅ"),
            ("a\u{200d}b\u{feff}", "ab"),
        ] {
            assert!(compare(a, b).is_eq(), "{a} {b}");
            assert_eq!(fold_path(a), fold_path(b));
        }
        for (a, b) in [("ς", "σ"), ("ß", "SS"), ("İ", "i"), ("é", "e")] {
            assert_ne!(fold_path(a), fold_path(b), "{a} {b}");
        }
        assert_eq!(fold_path("É/B"), fold_path("e\u{301}/b"));
        assert_eq!(fold_path("a/\u{200d}"), "a/\u{1}");
        assert_ne!(exact_path("A"), exact_path("a"));
        assert_eq!(exact_path("É"), exact_path("E\u{301}"));
    }
}
