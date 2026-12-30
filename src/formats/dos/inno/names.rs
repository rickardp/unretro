// Member paths, from destination names with constants in them.

use super::super::listing::{clean_path, decode_name};
use super::codepages::{WINDOWS_1250, WINDOWS_1251, WINDOWS_1253, WINDOWS_1254, WINDOWS_1257};
use super::records::{FileEntry, Language};
use super::version::Layout;
use crate::compat::{String, Vec, format};

const DEFAULT: u32 = 1252;
// Of Windows. Many records can share the path of the uninstaller.
const MAX_PATH: usize = 260;

fn code_page_of(language: &Language) -> u32 {
    if let Some(page) = language.code_page.filter(|&page| page != 0) {
        return page;
    }
    if language.id > 0xFFFF {
        return DEFAULT;
    }
    if language.id == 0x0C1A {
        return 1251;
    }
    match language.id & 0x3FF {
        0x05 | 0x0E | 0x15 | 0x18 | 0x1A | 0x1B | 0x1C | 0x24 => 1250,
        0x02 | 0x19 | 0x22 | 0x23 | 0x2F => 1251,
        0x08 => 1253,
        0x1F | 0x2C => 1254,
        0x25..=0x27 => 1257,
        _ => DEFAULT,
    }
}

// How the strings of a setup header are encoded.
pub(super) enum Encoding {
    Utf16,
    // The upper half of the code page, or none for the usual one.
    Bytes(Option<&'static [u16; 128]>),
}

impl Encoding {
    pub(super) fn of(layout: &Layout, languages: &[Language]) -> Self {
        if layout.unicode {
            return Self::Utf16;
        }
        let page = match languages.first() {
            Some(first)
                if languages
                    .iter()
                    .all(|language| code_page_of(language) != DEFAULT) =>
            {
                code_page_of(first)
            }
            _ => DEFAULT,
        };
        Self::Bytes(match page {
            1250 => Some(&WINDOWS_1250),
            1251 => Some(&WINDOWS_1251),
            1253 => Some(&WINDOWS_1253),
            1254 => Some(&WINDOWS_1254),
            1257 => Some(&WINDOWS_1257),
            _ => None,
        })
    }

    pub(super) fn decode(&self, raw: &[u8]) -> String {
        match self {
            Self::Utf16 => {
                let units = raw
                    .chunks_exact(2)
                    .map(|pair| u16::from_le_bytes([pair[0], pair[1]]));
                char::decode_utf16(units)
                    .map(|unit| unit.unwrap_or(char::REPLACEMENT_CHARACTER))
                    .collect()
            }
            Self::Bytes(None) => decode_name(raw),
            Self::Bytes(Some(upper)) => {
                raw.iter()
                    .map(|&byte| match byte.checked_sub(0x80) {
                        None => Some(char::from(byte)),
                        Some(index) => char::from_u32(u32::from(upper[usize::from(index)]))
                            .filter(|&c| c != '\0'),
                    })
                    .collect::<Option<String>>()
                    .unwrap_or_else(|| decode_name(raw))
            }
        }
    }
}

// Where the constant that starts `text` ends, as the offset of its `}`.
fn end_of_constant(text: &str) -> Option<usize> {
    let mut depth = 0usize;
    text.bytes().position(|byte| {
        match byte {
            b'{' => depth += 1,
            b'}' => depth -= 1,
            _ => {}
        }
        depth == 0
    })
}

fn replace_constants(name: &str) -> String {
    let mut path = String::with_capacity(name.len());
    let mut rest = name;
    while let Some(start) = rest.find('{') {
        path.push_str(&rest[..start]);
        rest = &rest[start..];
        if let Some(after) = rest.strip_prefix("{{") {
            path.push('{');
            rest = after;
            continue;
        }
        let Some(end) = end_of_constant(rest) else {
            break;
        };
        let constant = &rest[1..end];
        if constant.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
            path.push_str(&constant.to_ascii_lowercase());
        } else {
            path.extend(constant.chars().map(|c| {
                if "\\/{}:|,%<>\"?*".contains(c) {
                    '_'
                } else {
                    c
                }
            }));
        }
        rest = &rest[end + 1..];
    }
    path.push_str(rest);
    path
}

pub(super) fn member_path(name: &str) -> String {
    clean_path(&replace_constants(name))
}

pub(super) fn uninstaller_path(directory: Option<&str>) -> String {
    let directory = directory.filter(|name| !name.is_empty()).unwrap_or("{app}");
    member_path(&format!("{directory}\\unins000.exe"))
}

pub(super) fn paths<'a>(
    files: Vec<FileEntry<'a>>,
    encoding: &'a Encoding,
    uninstall_dir: Option<&'a [u8]>,
) -> impl Iterator<Item = (String, u32)> + 'a {
    let uninstaller = uninstall_dir
        .map(|directory| uninstaller_path(Some(&encoding.decode(directory))))
        .filter(|path| path.len() <= MAX_PATH)
        .unwrap_or_else(|| uninstaller_path(None));
    files.into_iter().filter_map(move |file| {
        let location = file.location?;
        let path = match (file.destination, file.kind) {
            (b"", 1) => uninstaller.clone(),
            (b"", 2) => String::from("app/regsvr.exe"),
            (b"", _) => format!("file{location}"),
            (name, _) => member_path(&encoding.decode(name)),
        };
        Some((path, location))
    })
}
