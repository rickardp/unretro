// The files that the instructions name; see `docs/nsis/header.md`, section 6.

use super::layout::{Icons, Script, Uninstaller};
use super::strings::{Strings, Text};
use super::{Kind, Member};
use crate::Timestamp;
use crate::compat::{FastMap, String, Vec, format};
use crate::formats::dos::listing::clean_path;

const INSTALL_FOLDER: &str = "$INSTDIR";
const PLUGIN_FOLDER: &str = "$NETSCAPE_PLUGINS";
// Longer folders only come from strings that build on each other.
const MAX_FOLDER: usize = 32 * 1024;

const FILETIME_UNIX_OFFSET: i64 = 11_644_473_600;

fn file_time(high: u32, low: u32) -> Option<Timestamp> {
    let ticks = (u64::from(high) << 32) | u64::from(low);
    if ticks == 0 || ticks == u64::MAX {
        return None;
    }
    // Below 2^41.
    let seconds = (ticks / 10_000_000) as i64;
    Some(Timestamp::utc(seconds - FILETIME_UNIX_OFFSET))
}

fn path_of(full: &str) -> String {
    let relative = full
        .strip_prefix(INSTALL_FOLDER)
        .filter(|rest| rest.starts_with('\\'));
    clean_path(relative.unwrap_or(full))
}

struct Walk<'a> {
    strings: Strings<'a>,
    folder: String,
    // Folders kept in variables, by the name of the variable.
    saved: FastMap<String, String>,
    seen: FastMap<(String, usize), ()>,
    members: Vec<Member>,
}

impl Walk<'_> {
    fn set_folder(&mut self, offset: u32) {
        let mut text = self.strings.text(offset);
        if text.text.is_empty() {
            text.text.push_str(INSTALL_FOLDER);
        }
        let saved = match text.variable() {
            Some("OUTDIR") => Some(self.folder.clone()),
            Some(name) => self.saved.get(name).cloned(),
            None => None,
        };
        if let Some(saved) = saved {
            text.replace_variable(&saved);
        }
        self.strings.charge(text.text.len());
        if text.text.len() <= MAX_FOLDER {
            self.folder = text.text;
        }
    }

    fn assign(&mut self, variable: String, value: u32) {
        let value = self.strings.text(value);
        if value.text == "$OUTDIR" && value.variable().is_some() {
            self.strings.charge(self.folder.len());
            self.saved.insert(variable, self.folder.clone());
        } else {
            self.saved.remove(&variable);
        }
    }

    // `name` in `folder`, or as it is if it has a place of its own.
    fn join(&self, folder: &str, mut name: Text) -> String {
        if name.variable() == Some("OUTDIR") {
            name.replace_variable(&self.folder);
            return path_of(&name.text);
        }
        if name.is_absolute() {
            return path_of(&name.text);
        }
        path_of(&format!("{folder}\\{}", name.text))
    }

    fn add(&mut self, path: String, offset: usize, kind: Kind, modified: Option<Timestamp>) {
        self.strings.charge(path.len());
        if self.seen.insert((path.clone(), offset), ()).is_none() {
            self.members.push(Member {
                path,
                offset,
                kind,
                modified,
                alone: true,
            });
        }
    }

    fn uninstaller(&mut self, name: u32, at: Uninstaller) {
        let name = self.strings.text(name);
        let path = self.join(INSTALL_FOLDER, name);
        self.add(path, at.offset, Kind::Uninstaller(at.icons), None);
    }
}

// The members in the order of the script, and whether that is all of them.
pub(super) fn members(script: &[u8], layout: &Script) -> (Vec<Member>, bool) {
    let mut walk = Walk {
        strings: Strings::new(script, layout),
        folder: INSTALL_FOLDER.into(),
        saved: FastMap::default(),
        seen: FastMap::default(),
        members: Vec::new(),
    };
    let codes = layout.opcodes;
    if let (Some(name), Some(at)) = (layout.uninstaller_name, layout.uninstaller) {
        walk.uninstaller(name, at);
    }
    for [opcode, p1, p2, p3, p4, p5, _] in layout.entries(script) {
        if walk.strings.is_exhausted() {
            return (walk.members, false);
        }
        let (high, low) = if layout.high_first {
            (p4, p5)
        } else {
            (p5, p4)
        };
        let opcode = Some(opcode);
        if opcode == Some(codes.folder) && (!codes.folder_flag || p2 != 0) {
            walk.set_folder(p1);
        } else if opcode == Some(codes.file) {
            let Ok(offset) = usize::try_from(p3) else {
                continue;
            };
            let name = walk.strings.text(p2);
            let path = walk.join(&walk.folder, name);
            walk.add(path, offset, Kind::File, file_time(high, low));
        } else if opcode == codes.plugin && p2 == 0 {
            let Ok(offset) = usize::try_from(p3) else {
                continue;
            };
            let name = walk.strings.text(p1).text;
            let path = path_of(&format!("{PLUGIN_FOLDER}\\{name}"));
            walk.add(path, offset, Kind::File, file_time(high, low));
        } else if opcode == codes.uninstaller {
            let at = if layout.shared_uninstaller {
                layout.uninstaller
            } else {
                usize::try_from(p2).ok().map(|offset| Uninstaller {
                    offset,
                    icons: match usize::try_from(p3) {
                        Ok(0) => Icons::Complete,
                        len => Icons::Records {
                            len: len.unwrap_or(usize::MAX),
                        },
                    },
                })
            };
            if let Some(at) = at {
                walk.uninstaller(p1, at);
            }
        } else if opcode == codes.assign {
            let variable = usize::try_from(p1).unwrap_or(usize::MAX);
            walk.assign(layout.encoding.variable(variable), p2);
        }
    }
    (walk.members, true)
}
