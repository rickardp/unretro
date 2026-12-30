// The identifier of the setup header, and what depends on its version.

use crate::compat::{String, format};

pub(super) type Version = [u16; 4];

// The newest version whose layout is known.
const NEWEST: Version = [7, 2, 0, 0];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Layout {
    pub version: Version,
    // Made with another author's extensions of the compiler.
    pub isx: bool,
    pub unicode: bool,
    pub bits16: bool,
}

impl Layout {
    pub(super) fn from(&self, major: u16, minor: u16, patch: u16) -> bool {
        self.version >= [major, minor, patch, 0]
    }

    pub(super) fn before(&self, major: u16, minor: u16, patch: u16) -> bool {
        !self.from(major, minor, patch)
    }

    pub(super) fn isx_from(&self, major: u16, minor: u16, patch: u16) -> bool {
        self.isx && self.from(major, minor, patch)
    }

    pub(super) fn at_least(&self, version: Version) -> bool {
        self.version >= version
    }

    // Records and the header start with their size.
    pub(super) fn has_size_prefix(&self) -> bool {
        self.before(1, 3, 0)
    }

    // The other layout that was released under the same identifier.
    pub(super) fn second(&self) -> Option<Self> {
        let version = match self.version {
            [1, 3, 21, _] => [1, 3, 24, 0],
            [2, 0, 1, _] => [2, 0, 2, 0],
            [3, 0, 3, _] => [3, 0, 4, 0],
            [4, 2, 3, _] => [4, 2, 4, 0],
            [5, 5, 7, _] => [5, 6, 0, 0],
            _ => return None,
        };
        Some(Self { version, ..*self })
    }

    pub(super) fn is_too_new(&self) -> bool {
        self.version > NEWEST
    }

    pub(super) fn name(&self) -> String {
        let [major, minor, patch, build] = self.version;
        if build == 0 {
            format!("{major}.{minor}.{patch}")
        } else {
            format!("{major}.{minor}.{patch}.{build}")
        }
    }
}

fn number(text: &[u8]) -> Option<(u16, &[u8])> {
    let digits = text.iter().take_while(|byte| byte.is_ascii_digit()).count();
    let value = core::str::from_utf8(&text[..digits]).ok()?.parse().ok()?;
    Some((value, &text[digits..]))
}

// Three or four numbers. A letter after the third says nothing about the layout.
fn version(text: &[u8]) -> Option<(Version, &[u8])> {
    let (major, rest) = number(text)?;
    let (minor, rest) = number(rest.strip_prefix(b".")?)?;
    let (patch, mut rest) = number(rest.strip_prefix(b".")?)?;
    let mut build = 0;
    if let Some(more) = rest.strip_prefix(b".") {
        (build, rest) = number(more)?;
    } else if let [b'a'..=b'z' | b'A'..=b'Z', more @ ..] = rest {
        rest = more;
    }
    Some(([major, minor, patch, build], rest))
}

fn short_identifier(data: &[u8]) -> Option<Layout> {
    let text = data.first_chunk::<12>()?.strip_prefix(b"i")?;
    let text = text.strip_suffix(b"\x1A")?;
    let (mut version, rest) = version(text)?;
    let bits = &rest[rest.iter().take_while(|&&byte| byte == b'-').count()..];
    let bits16 = match bits {
        b"16" => true,
        b"32" => false,
        _ => return None,
    };
    // The second part had two digits before 1.2.0.
    if version[0] == 1 && version[1] >= 10 {
        version = [1, 1, version[1], version[2]];
    }
    Some(Layout {
        version,
        isx: false,
        unicode: false,
        bits16,
    })
}

fn long_identifier(data: &[u8]) -> Option<Layout> {
    let text = data.first_chunk::<64>()?;
    let end = text
        .iter()
        .position(|&byte| byte == 0)
        .unwrap_or(text.len());
    let (text, filler) = text.split_at(end);
    if filler.iter().any(|&byte| byte != 0) {
        return None;
    }
    let (mut isx, text) = match text.strip_prefix(b"My Inno Setup Extensions Setup Data (") {
        Some(text) => (true, text),
        None => (false, text.strip_prefix(b"Inno Setup Setup Data (")?),
    };
    let (mut newest, rest) = version(text)?;
    let mut rest = rest.strip_prefix(b")")?;
    if let Some(more) = rest.strip_prefix(b" with ISX (").filter(|_| !isx) {
        let (extension, more) = version(more)?;
        newest = newest.max(extension);
        isx = true;
        rest = more.strip_prefix(b")")?;
    }
    let unicode = match rest {
        b"" => newest >= [6, 3, 0, 0],
        b" (u)" | b" (U)" => true,
        _ => return None,
    };
    Some(Layout {
        version: newest,
        isx,
        unicode,
        bits16: false,
    })
}

// The identifier at the start of `data`, and its length.
pub(super) fn identify(data: &[u8]) -> Option<(Layout, usize)> {
    match data.first()? {
        b'i' => short_identifier(data).map(|layout| (layout, 12)),
        b'I' | b'M' => long_identifier(data).map(|layout| (layout, 64)),
        _ => None,
    }
}
