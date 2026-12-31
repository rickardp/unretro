//! Names of classic HFS volumes.
use crate::formats::macintosh::encoding::mac_roman_to_char;

/// The place of each Mac Roman character in the order of catalog keys, which
/// gives characters that differ only in case the same place.
#[rustfmt::skip]
const RANK: [u8; 256] = [
    0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15,
    16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31,
    32, 33, 34, 39, 40, 41, 42, 43, 46, 47, 48, 49, 50, 51, 52, 53,
    54, 55, 56, 57, 58, 59, 60, 61, 62, 63, 64, 65, 66, 67, 68, 69,
    70, 71, 81, 82, 84, 85, 90, 91, 92, 93, 98, 99, 100, 101, 102, 104,
    113, 114, 115, 116, 118, 119, 124, 125, 126, 127, 129, 130, 131, 132, 133, 134,
    77, 71, 81, 82, 84, 85, 90, 91, 92, 93, 98, 99, 100, 101, 102, 104,
    113, 114, 115, 116, 118, 119, 124, 125, 126, 127, 129, 135, 136, 137, 138, 139,
    73, 75, 83, 86, 103, 105, 120, 78, 72, 79, 73, 74, 75, 83, 86, 87,
    88, 89, 94, 95, 96, 97, 103, 109, 110, 111, 105, 106, 121, 122, 123, 120,
    140, 141, 142, 143, 144, 145, 146, 117, 147, 148, 149, 150, 151, 152, 76, 107,
    153, 154, 155, 156, 157, 158, 159, 160, 161, 162, 163, 80, 112, 164, 76, 107,
    165, 166, 167, 168, 169, 170, 171, 37, 38, 172, 32, 72, 74, 106, 108, 108,
    173, 174, 35, 36, 44, 45, 175, 176, 128, 177, 178, 179, 180, 181, 182, 183,
    184, 185, 186, 187, 188, 189, 190, 191, 192, 193, 194, 195, 196, 197, 198, 199,
    200, 201, 202, 203, 204, 205, 206, 207, 208, 209, 210, 211, 212, 213, 214, 215,
];

pub(super) fn ranks(name: &[u8]) -> impl Iterator<Item = u8> {
    name.iter().map(|&b| RANK[usize::from(b)])
}

fn encode_char(c: char) -> Option<u8> {
    if c.is_ascii() {
        return Some(c as u8);
    }
    (128..=255).find(|&b| mac_roman_to_char(b) == c)
}

pub(super) fn encode(name: &str) -> Option<Vec<u8>> {
    name.chars().map(encode_char).collect()
}

/// One spelling for all paths that a volume takes as the same.
pub(super) fn fold(path: &str) -> String {
    path.chars()
        .map(|c| match encode_char(c) {
            Some(b) if !b.is_ascii() => {
                let same = |other: &u8| RANK[usize::from(*other)] == RANK[usize::from(b)];
                let ascii = (0..128).find(same);
                mac_roman_to_char(ascii.or((128..=255).rfind(same)).unwrap_or(b))
            }
            _ => c.to_ascii_lowercase(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn order_ignores_case_but_not_accents() {
        let less = |a: &str, b: &str| {
            let [a, b] = [a, b].map(|name| encode(name).unwrap());
            ranks(&a).lt(ranks(&b))
        };
        // As hfsutils sorts the folders of a volume.
        for (a, b) in [
            ("a", "Ä"),
            ("Ä", "b"),
            ("`", "B"),
            ("æ", "`"),
            ("Z", "["),
            ("_", "{"),
            ("~", "†"),
            ("\"", "«"),
            ("«", "#"),
            ("s", "ß"),
            ("ß", "T"),
            ("9", ":"),
            (":", ";"),
            ("a", "ab"),
        ] {
            assert!(less(a, b) && !less(b, a), "{a} {b}");
        }
        for (a, b) in [
            ("ABCz", "abcZ"),
            ("ÄÖÜ", "äöü"),
            ("Ø", "ø"),
            (" ", "\u{a0}"),
        ] {
            assert!(!less(a, b) && !less(b, a), "{a} {b}");
            assert_eq!(fold(a), fold(b));
        }
        assert_ne!(fold("É"), fold("e"));
        assert_eq!(fold("a/\u{a0}/..NamedFork"), "a/ /..namedfork");
    }
}
