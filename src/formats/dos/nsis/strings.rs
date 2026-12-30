// Strings with variables; see `docs/nsis/header.md`, section 5.

use super::super::listing::{decode_name, le16, le32, slice};
use super::layout::Script;
use crate::compat::{String, Vec, format};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Encoding {
    // Variables written out.
    Text,
    // Single bytes for variables.
    V170,
    V196,
    V20a3,
    V20a5,
    V20a6,
    V20a7,
    // Codes with a number.
    V20b4p,
    V20b4,
    V20rc1,
    V2,
    V3,
    V3Wide,
    // The Unicode fork of 2.46.
    Fork,
}

impl Encoding {
    pub(super) const fn is_wide(self) -> bool {
        matches!(self, Self::V3Wide | Self::Fork)
    }

    // Lowest byte that stands for a variable.
    const fn base(self) -> u8 {
        match self {
            Self::V170 | Self::V196 => 221,
            Self::V20a3 | Self::V20a5 => 220,
            _ => 219,
        }
    }

    fn byte_variable(self, index: u8) -> String {
        let index = usize::from(index);
        // Numbers and registers, from `first` on.
        let numbered = |first: usize| number_variable(index - first);
        let tail: &[&str] = match self {
            Self::V170 => {
                return match index {
                    0 => "CMDLINE".into(),
                    1 => "HWNDPARENT".into(),
                    2..=21 => numbered(2),
                    _ => pick(&["INSTDIR", "OUTDIR", "EXEDIR"], &[], index - 22),
                };
            }
            Self::V196 | Self::V20a3 | Self::V20a5 => &["PLUGINSDIR"],
            Self::V20a6 => &["LANGUAGE", "PLUGINSDIR"],
            _ => {
                return match index {
                    0 => "HWNDPARENT".into(),
                    1..=20 => numbered(1),
                    _ => pick(
                        &["CMDLINE", "INSTDIR", "OUTDIR", "EXEDIR", "LANGUAGE"],
                        &["PLUGINSDIR"],
                        index - 21,
                    ),
                };
            }
        };
        match index {
            0 => "HWNDPARENT".into(),
            1..=20 => numbered(1),
            _ => pick(
                &["CMDLINE", "INSTDIR", "OUTDIR", "EXEDIR"],
                tail,
                index - 21,
            ),
        }
    }

    // Name of the variable with this number, in block tables and 2.0b4p.
    pub(super) fn variable(self, number: usize) -> String {
        const COMMON: [&str; 5] = ["CMDLINE", "INSTDIR", "OUTDIR", "EXEDIR", "LANGUAGE"];
        let folders: &[&str] = match self {
            _ if number < 20 => return number_variable(number),
            Self::V20b4p if number >= 25 => &["PLUGINSDIR"],
            Self::V20b4 if number >= 25 => &["TEMP", "_CLICK", "PLUGINSDIR"],
            Self::V20b4p | Self::V20b4 => &[],
            _ => {
                return match COMMON
                    .iter()
                    .chain(&["TEMP", "PLUGINSDIR"])
                    .nth(number - 20)
                {
                    Some(name) => (*name).into(),
                    None => format!("V{number}"),
                };
            }
        };
        if number < 25 {
            return COMMON[number - 20].into();
        }
        pick(folders, &["HWNDPARENT"], number - 25)
    }
}

const FOLDERS: [&str; 9] = [
    "PROGRAMFILES",
    "SMPROGRAMS",
    "SMSTARTUP",
    "DESKTOP",
    "STARTMENU",
    "QUICKLAUNCH",
    "TEMP",
    "WINDIR",
    "SYSDIR",
];

// The name at `index` in `head`, the folders and `tail` together.
fn pick(head: &[&str], tail: &[&str], index: usize) -> String {
    let name = head.iter().chain(&FOLDERS).chain(tail).nth(index);
    name.map_or_else(|| format!("V{index}"), |name| (*name).into())
}

fn number_variable(number: usize) -> String {
    match number {
        0..=9 => format!("{number}"),
        _ => format!("R{}", number - 10),
    }
}

// Windows folder numbers, for the current user and for all users.
const SHELL_FOLDERS: [(u8, u8, &str); 32] = [
    (0x1A, 0x1A, "QUICKLAUNCH"),
    (0x1A, 0x04, "QUICKLAUNCH"),
    (0x24, 0x24, "WINDIR"),
    (0x25, 0x25, "SYSDIR"),
    (0x02, 0x17, "SMPROGRAMS"),
    (0x07, 0x18, "SMSTARTUP"),
    (0x10, 0x19, "DESKTOP"),
    (0x0B, 0x16, "STARTMENU"),
    (0x05, 0x2E, "DOCUMENTS"),
    (0x09, 0x09, "SENDTO"),
    (0x08, 0x08, "RECENT"),
    (0x06, 0x1F, "FAVORITES"),
    (0x0D, 0x35, "MUSIC"),
    (0x27, 0x36, "PICTURES"),
    (0x0E, 0x37, "VIDEOS"),
    (0x26, 0x26, "PROGRAMFILES"),
    (0x13, 0x13, "NETHOOD"),
    (0x14, 0x14, "FONTS"),
    (0x15, 0x2D, "TEMPLATES"),
    (0x1A, 0x23, "APPDATA"),
    (0x1C, 0x1C, "LOCALAPPDATA"),
    (0x1C, 0x23, "LOCALAPPDATA"),
    (0x1B, 0x1B, "PRINTHOOD"),
    (0x20, 0x20, "INTERNET_CACHE"),
    (0x21, 0x21, "COOKIES"),
    (0x22, 0x22, "HISTORY"),
    (0x28, 0x28, "PROFILE"),
    (0x30, 0x2F, "ADMINTOOLS"),
    (0x38, 0x38, "RESOURCES"),
    (0x39, 0x39, "RESOURCES_LOCALIZED"),
    (0x3B, 0x3B, "CDBURN_AREA"),
    (0x2B, 0x2B, "COMMONFILES"),
];

fn shell_folder(encoding: Encoding, user: u8, all: u8) -> String {
    let special = match all {
        0x04 => Some("QUICKLAUNCH"),
        0x0A => Some("COMMONFILES"),
        0x03 => Some("PROGRAMFILES"),
        _ => None,
    };
    if let Some(name) = special.filter(|_| encoding == Encoding::V20rc1) {
        return name.into();
    }
    // Two rows share their number with `APPDATA`.
    let quick = SHELL_FOLDERS[..2]
        .iter()
        .find(|row| (row.0, row.1) == (user, all));
    let rows = &SHELL_FOLDERS[2..];
    quick
        .or_else(|| rows.iter().find(|row| row.0 == user))
        .or_else(|| rows.iter().find(|row| row.1 == all))
        .map_or_else(|| format!("CSIDL{user:02X}"), |row| row.2.into())
}

// The encoding of the string block `block` behind a block table.
pub(super) fn block_encoding(block: &[u8]) -> Encoding {
    if block.starts_with(&[0, 0]) {
        let mut fork = false;
        for unit in block.chunks_exact(2) {
            match u16::from_le_bytes([unit[0], unit[1]]) {
                1..=4 => return Encoding::V3Wide,
                0xE000..=0xE003 => fork = true,
                _ => {}
            }
        }
        return if fork {
            Encoding::Fork
        } else {
            Encoding::V3Wide
        };
    }
    let (mut low, mut high) = (0usize, 0usize);
    for byte in block {
        low += usize::from((1..=3).contains(byte));
        high += usize::from(*byte >= 0xFD);
    }
    if low > high {
        return Encoding::V3;
    }
    let (mut b4, mut rc1, mut rc2) = (0usize, 0usize, 0usize);
    for window in block.windows(3) {
        let value = u16::from_le_bytes([window[1], window[2]]);
        match window[0] {
            0xFD => {
                b4 += usize::from(value >> 12 == 15 && (1..=37).contains(&(value & 0xFFF)));
                rc2 += usize::from(window[1] >= 0x80 && (0x80..0x88).contains(&window[2]));
            }
            0xFC => {
                rc1 += usize::from(value & 0x8000 != 0 && (1..=63).contains(&(value & 0x7FFF)));
            }
            _ => {}
        }
    }
    if b4 > rc2 && b4 >= rc1 {
        Encoding::V20b4
    } else if rc1 > rc2 {
        Encoding::V20rc1
    } else {
        Encoding::V2
    }
}

// A string with its variables written as `$` and a name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Text {
    pub text: String,
    // Length of the variable that it starts with.
    variable: usize,
}

impl Text {
    // Name of the variable that it starts with.
    pub(super) fn variable(&self) -> Option<&str> {
        self.text.get(1..self.variable)
    }

    // Whether it does not depend on the output folder.
    pub(super) fn is_absolute(&self) -> bool {
        let bytes = self.text.as_bytes();
        (self.variable > 0 && matches!(bytes.get(self.variable), None | Some(b'\\')))
            || bytes.get(1) == Some(&b':')
            || bytes.starts_with(b"\\\\")
    }

    // Puts `folder` in the place of the variable at the start.
    pub(super) fn replace_variable(&mut self, folder: &str) {
        self.text.replace_range(..self.variable, folder);
        self.variable = 0;
    }
}

fn push_variable(out: &mut Text, name: &str) {
    let first = out.text.is_empty();
    out.text.push('$');
    out.text.push_str(name);
    if first {
        out.variable = out.text.len();
    }
}

// `text`, which has its variables written out and `$$` for a dollar sign.
fn written_out(text: &str) -> Text {
    let variable = match text.strip_prefix('$') {
        Some(rest) => {
            let end = rest
                .find(|c: char| !c.is_ascii_alphanumeric())
                .unwrap_or(rest.len());
            let whole = end > 0 && matches!(rest.as_bytes().get(end), None | Some(b'\\'));
            if whole { end + 1 } else { 0 }
        }
        None => 0,
    };
    Text {
        text: text.replace("$$", "$"),
        variable,
    }
}

// A number in two bytes of 7 bits.
fn pair(low: u8, high: u8) -> u16 {
    (u16::from(high & 0x7F) << 7) | u16::from(low & 0x7F)
}

const MAX_CHARS: usize = 8192;
const MAX_DEPTH: usize = 8;

pub(super) struct Strings<'a> {
    block: &'a [u8],
    encoding: Encoding,
    // The language table in use.
    language: &'a [u8],
    // Characters that may still be read, for all strings together: they can
    // overlap and contain each other.
    work: usize,
}

// What a string is made of.
enum Part {
    Unit(u16),
    Literal(u16),
    Variable(String),
    Shell(u8, u8),
    // A string offset; negative for a string of the language.
    String(i32),
}

impl<'a> Strings<'a> {
    pub(super) fn new(script: &'a [u8], layout: &Script) -> Self {
        let language = layout.languages.and_then(|(at, size, count)| {
            let tables = slice(script, at, size.checked_mul(count)?)?;
            let english = |table: &&[u8]| le16(table, 0) == Some(1033);
            let mut all = tables.chunks_exact(size);
            all.clone().find(english).or_else(|| all.next())
        });
        Self {
            block: &script[layout.strings.clone()],
            encoding: layout.encoding,
            language: language.unwrap_or_default(),
            work: script.len().saturating_mul(256).clamp(1 << 20, 1 << 26),
        }
    }

    fn unit(&self, at: usize) -> Option<u16> {
        if self.encoding.is_wide() {
            le16(self.block, at.checked_mul(2)?)
        } else {
            self.block.get(at).copied().map(u16::from)
        }
    }

    // The part at `at` and its length; `None` at the end of the string.
    fn part(&self, at: usize) -> Option<(Part, usize)> {
        let unit = self.unit(at).filter(|&unit| unit != 0)?;
        let next = |step: usize| self.unit(at.checked_add(step)?).filter(|&unit| unit != 0);
        if self.encoding.is_wide() {
            let kind = match (self.encoding, unit) {
                (Encoding::Fork, 0xE000..=0xE003) => unit - 0xE000,
                (Encoding::V3Wide, 1..=4) => 4 - unit,
                _ => return Some((Part::Unit(unit), 1)),
            };
            let value = next(1)?;
            let [low, high] = value.to_le_bytes();
            let number = if self.encoding == Encoding::Fork {
                value & 0x7FFF
            } else {
                pair(low, high)
            };
            let part = match kind {
                0 => Part::Literal(value),
                1 => Part::Variable(self.encoding.variable(usize::from(number))),
                2 => Part::Shell(low, high),
                _ => Part::String(-1 - i32::from(number)),
            };
            return Some((part, 2));
        }

        let byte = unit as u8;
        let bytes = || Some([next(1)? as u8, next(2)? as u8]);
        let (literal, variable, shell, string) = match self.encoding {
            Encoding::Text => return Some((Part::Unit(unit), 1)),
            Encoding::V20b4p => (0xFF, 0xFD, 0, 0),
            Encoding::V20b4 => (0xFF, 0xFD, 0, 0xFE),
            Encoding::V20rc1 => (0xFF, 0xFC, 0xFD, 0xFE),
            Encoding::V2 => (0xFC, 0xFD, 0xFE, 0xFF),
            Encoding::V3 => (4, 3, 2, 1),
            _ => {
                if byte == 0xFF {
                    return Some((Part::Literal(next(1)?), 2));
                }
                let part = match byte.checked_sub(self.encoding.base()) {
                    Some(index) => Part::Variable(self.encoding.byte_variable(index)),
                    None => Part::Unit(unit),
                };
                return Some((part, 1));
            }
        };
        if byte == literal {
            return Some((Part::Literal(next(1)?), 2));
        }
        let pairs = matches!(self.encoding, Encoding::V2 | Encoding::V3);
        let part = if byte == variable {
            let [low, high] = bytes()?;
            let value = u16::from_le_bytes([low, high]);
            let number = match self.encoding {
                Encoding::V20b4p | Encoding::V20b4 => (value & 0x0FFF).wrapping_sub(1),
                Encoding::V20rc1 => value.wrapping_sub(1) & 0x7FFF,
                _ => pair(low, high),
            };
            Part::Variable(self.encoding.variable(usize::from(number)))
        } else if byte == shell {
            let [low, high] = bytes()?;
            Part::Shell(low, high)
        } else if byte == string {
            // A plain offset may have zero bytes.
            let low = self.unit(at.checked_add(1)?)? as u8;
            let high = self.unit(at.checked_add(2)?)? as u8;
            Part::String(if pairs {
                -1 - i32::from(pair(low, high))
            } else {
                i32::from(i16::from_le_bytes([low, high]))
            })
        } else {
            return Some((Part::Unit(unit), 1));
        };
        Some((part, 3))
    }

    // Offset of string `number` of the language.
    fn language_string(&self, number: usize) -> Option<u32> {
        le32(self.language, number.checked_mul(4)?.checked_add(10)?)
    }

    // Name of the folder that the registry value named at `user` holds.
    fn registry_folder(&mut self, user: u8, out: &mut Text, depth: usize) {
        let mut name = Text::default();
        self.expand(i32::from(user & 0x3F), &mut name, depth + 1);
        let name = match name.text.as_str() {
            "ProgramFilesDir" => "PROGRAMFILES",
            "CommonFilesDir" => "COMMONFILES",
            other => other,
        };
        let wide = if user & 0x40 == 0 { "" } else { "64" };
        push_variable(out, &format!("{name}{wide}"));
    }

    fn expand(&mut self, offset: i32, out: &mut Text, depth: usize) {
        let Ok(mut at) = usize::try_from(offset) else {
            // No compact header has them in a path.
            if self.language.is_empty() {
                return;
            }
            let number = usize::try_from(-1 - i64::from(offset)).unwrap_or(usize::MAX);
            match self.language_string(number) {
                None => out.text.push_str(&format!("$({number})")),
                Some(0 | u32::MAX) => {}
                Some(at) => {
                    if let Some(at) = i32::try_from(at).ok().filter(|_| depth < MAX_DEPTH) {
                        self.expand(at, out, depth + 1);
                    }
                }
            }
            return;
        };
        let mut run = Vec::new();
        while out.text.len() + run.len() < MAX_CHARS && self.work > 0 {
            self.work -= 1;
            let Some((part, len)) = self.part(at) else {
                break;
            };
            at += len;
            if let Part::Unit(unit) | Part::Literal(unit) = part {
                run.push(unit);
                continue;
            }
            self.flush(&mut run, out);
            match part {
                Part::Variable(name) => push_variable(out, &name),
                Part::Shell(user, _) if user & 0x80 != 0 => {
                    if depth < MAX_DEPTH {
                        self.registry_folder(user, out, depth);
                    }
                }
                Part::Shell(user, all) => {
                    push_variable(out, &shell_folder(self.encoding, user, all));
                }
                Part::String(offset) => {
                    if depth < MAX_DEPTH {
                        self.expand(offset, out, depth + 1);
                    }
                }
                Part::Unit(_) | Part::Literal(_) => {}
            }
        }
        self.flush(&mut run, out);
    }

    fn flush(&self, run: &mut Vec<u16>, out: &mut Text) {
        if self.encoding.is_wide() {
            out.text
                .extend(char::decode_utf16(run.drain(..)).map(|c| c.unwrap_or('\u{FFFD}')));
        } else {
            let bytes: Vec<u8> = run.drain(..).map(|unit| unit as u8).collect();
            out.text.push_str(&decode_name(&bytes));
        }
    }

    pub(super) fn text(&mut self, offset: u32) -> Text {
        let mut out = Text::default();
        self.expand(offset as i32, &mut out, 0);
        if self.encoding == Encoding::Text {
            return written_out(&out.text);
        }
        out
    }

    // Counts `bytes` made from strings.
    pub(super) fn charge(&mut self, bytes: usize) {
        self.work = self.work.saturating_sub(bytes);
    }

    pub(super) const fn is_exhausted(&self) -> bool {
        self.work == 0
    }
}
