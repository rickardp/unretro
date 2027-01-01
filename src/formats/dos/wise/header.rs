//! The header between the program and the data. Its nine forms are told
//! apart only by whether what they lead to is right.

use super::member::{MAX_RATIO, Packing, unpack};
use super::program::Program;
use super::script::{self, Layout, Script};
use crate::compat::Vec;
use crate::formats::dos::listing::{le16, le32, le32_size, slice};

const MAX_INTERNAL: usize = 16 * 1024 * 1024;
// DEFLATE data and a checksum.
const MIN_MEMBER: usize = 6;
const MAX_ZEROS: usize = 4096;
const ZIP_MODE: u32 = 0x100;

// Bytes that probing one file may unpack.
const PROBE_WORK: usize = 512 * 1024 * 1024;

pub(super) struct Work(usize);

impl Work {
    pub(super) const fn new() -> Self {
        Self(PROBE_WORK)
    }

    fn unpack(&mut self, stored: &[u8], packing: Packing, limit: usize) -> Option<Vec<u8>> {
        let limit = limit
            .min(MAX_INTERNAL)
            .min(stored.len().saturating_mul(MAX_RATIO));
        self.0 = self.0.checked_sub(limit.saturating_add(stored.len()))?;
        let out = unpack(stored, packing, limit, &mut 0).ok()?;
        self.0 += limit - out.data.len();
        Some(out.data)
    }
}

// Offset of a size field, and whether it has 32 bits rather than 16.
type Field = (usize, bool);

struct Form {
    len: usize,
    // A zero byte comes before the fields.
    zero: bool,
    // Unpacked length of the script; its size follows.
    script: usize,
    // Sizes of the members behind the script, in their order.
    internal: &'static [Field],
    texts: Texts,
    layouts: &'static [Layout],
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Texts {
    None,
    // With the offset of the zero byte before the font size. The length of
    // the texts follows, and a colour table comes before the script.
    At(usize),
}

const COLOURS: usize = 81;

const INTERNAL_80: [Field; 10] = [
    (32, true),
    (36, false),
    (40, false),
    (44, false),
    (48, true),
    (56, false),
    (52, false),
    (60, false),
    (64, false),
    (68, true),
];

const FORMS: [Form; 8] = [
    Form {
        len: 30,
        zero: false,
        script: 14,
        internal: &[(22, true), (26, false)],
        texts: Texts::None,
        layouts: &script::FORM_30,
    },
    Form {
        len: 34,
        zero: false,
        script: 14,
        internal: &[(22, true), (26, false), (30, false)],
        texts: Texts::None,
        layouts: &script::FORM_34,
    },
    Form {
        len: 64,
        zero: false,
        script: 24,
        internal: &[
            (32, true),
            (36, false),
            (40, false),
            (44, false),
            (48, true),
            (52, true),
        ],
        texts: Texts::None,
        layouts: &script::FORM_64,
    },
    Form {
        len: 72,
        zero: false,
        script: 24,
        internal: &[
            (32, true),
            (36, false),
            (40, false),
            (44, false),
            (48, true),
            (56, false),
            (52, false),
            (60, true),
        ],
        texts: Texts::None,
        layouts: &script::FORM_72,
    },
    Form {
        len: 80,
        zero: false,
        script: 24,
        internal: &INTERNAL_80,
        texts: Texts::None,
        layouts: &script::FORM_80,
    },
    Form {
        len: 81,
        zero: true,
        script: 24,
        internal: &INTERNAL_80,
        texts: Texts::None,
        layouts: &script::FORM_81,
    },
    Form {
        len: 92,
        zero: true,
        script: 24,
        internal: &INTERNAL_80,
        texts: Texts::At(89),
        layouts: &script::FORM_92,
    },
    Form {
        len: 100,
        zero: true,
        script: 24,
        internal: &[
            (32, true),
            (36, false),
            (40, false),
            (44, false),
            (48, true),
            (56, false),
            (52, false),
            (60, false),
            (64, false),
            (88, true),
            (68, true),
        ],
        texts: Texts::At(97),
        layouts: &script::FORM_100,
    },
];

pub(super) struct Installer {
    pub packing: Packing,
    // `None` if no layout fits.
    pub script: Option<Script>,
    // The fifth to eighth byte of the script.
    pub total: u32,
    // Position after the script, and the sizes of what follows there.
    after_script: usize,
    internal: Vec<usize>,
}

impl Installer {
    pub(super) fn read(data: &[u8], program: &Program<'_>, work: &mut Work) -> Option<Self> {
        let (at, is_ne) = match program {
            Program::Ne(overlay) => (*overlay, true),
            Program::Pe(pe) => (pe.overlay()?, false),
        };
        if at >= data.len() {
            return None;
        }
        FORMS
            .iter()
            .find_map(|form| Self::read_form(data, at, form, work))
            .or_else(|| Self::read_oldest(data, at, work).filter(|_| is_ne))
    }

    fn read_form(data: &[u8], at: usize, form: &Form, work: &mut Work) -> Option<Self> {
        let header = slice(data, at, form.len)?;
        if form.zero && header[0] != 0 {
            return None;
        }
        let fields = &header[usize::from(form.zero)..];
        let zip = form.len >= 80 && le32(fields, 0)? & ZIP_MODE != 0;
        let packing = if zip { Packing::Zip } else { Packing::Deflate };

        let mut next = at + form.len;
        let mut colours = None;
        if let Texts::At(zero) = form.texts {
            if header[zero] != 0 {
                return None;
            }
            next += usize::from(header[zero + 2]);
            let member = Claimed::read(data, next, header, COLOURS + 4, COLOURS)?;
            next += member.stored.len();
            colours = Some(member);
        }
        let member = Claimed::read(data, next, fields, form.script, form.script + 4)?;
        next += member.stored.len();
        if let Some(colours) = colours {
            colours.unpack(packing, work)?;
        }
        let script = member.unpack(packing, work)?;
        let internal = form.internal.iter().filter_map(|&(at, wide)| {
            if wide {
                le32_size(fields, at)
            } else {
                le16(fields, at).map(usize::from)
            }
        });
        Some(Self {
            packing,
            total: le32(&script, 5)?,
            script: Script::parse(script, form.layouts),
            after_script: next,
            internal: internal.collect(),
        })
    }

    // The form of 13 bytes, whose members have no checksum.
    fn read_oldest(data: &[u8], overlay: usize, work: &mut Work) -> Option<Self> {
        let zeros = data[overlay..]
            .iter()
            .take(MAX_ZEROS + 1)
            .position(|&byte| byte != 0)?;
        let at = overlay + zeros;
        let flags = data[at];
        let mut next = at + 13;
        for _ in 0..1 + usize::from(flags & 0x10 != 0) {
            let size = le32_size(data, next).filter(|&size| size > 0)?;
            let stored = slice(data, next + 4, size)?;
            work.unpack(stored, Packing::Bare, usize::MAX)?;
            next += 4 + size;
        }
        let member = Claimed::read(data, next + 8, data.get(next..)?, 0, 4)?;
        let script = member.unpack(Packing::Bare, work)?;
        Some(Self {
            packing: Packing::Bare,
            total: le32(&script, 5)?,
            script: Some(Script::parse(script, &script::FORM_13)?),
            after_script: next + 8 + member.stored.len(),
            internal: Vec::new(),
        })
    }

    // Start of the data area. Some of the size fields are junk, so only a
    // valid member counts.
    pub(super) fn base(&self, data: &[u8], work: &mut Work) -> usize {
        let mut at = self.after_script;
        for &size in self.internal.iter().filter(|&&size| size >= MIN_MEMBER) {
            let stored = slice(data, at, size);
            if stored.is_some_and(|stored| work.unpack(stored, self.packing, usize::MAX).is_some())
            {
                at += size;
            }
        }
        at
    }
}

// A member of which the header gives both lengths.
struct Claimed<'a> {
    stored: &'a [u8],
    size: usize,
}

impl<'a> Claimed<'a> {
    fn read(
        data: &'a [u8],
        at: usize,
        header: &[u8],
        size_at: usize,
        stored_at: usize,
    ) -> Option<Self> {
        let size = le32_size(header, size_at)?;
        let len = le32_size(header, stored_at)?;
        if !(1..=MAX_INTERNAL).contains(&size)
            || !(MIN_MEMBER..=2 * MAX_INTERNAL).contains(&len)
            || size / MAX_RATIO > len
        {
            return None;
        }
        let stored = slice(data, at, len)?;
        Some(Self { stored, size })
    }

    fn unpack(&self, packing: Packing, work: &mut Work) -> Option<Vec<u8>> {
        work.unpack(self.stored, packing, self.size)
            .filter(|data| data.len() == self.size)
    }
}
