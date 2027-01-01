// The XML table of contents. Values keep their place in the text, so that an
// edit can patch them and leave everything else as it is.

use core::ops::Range;

use super::malformed;
use crate::compat::{Cow, String, ToString, Vec, vec};
use crate::error::Result;

// Folders nest as elements.
const MAX_DEPTH: usize = 1024;

// A value and where its text is.
type Spanned<T> = (T, Range<usize>);

pub(super) struct Digest {
    pub style: String,
    pub hex: Spanned<String>,
}

// Where a file's data or one of its extended attributes lies in the heap.
#[derive(Default)]
pub(super) struct Blob {
    pub element: Range<usize>,
    // Extended attributes only.
    #[cfg_attr(not(feature = "edit"), allow(dead_code))]
    pub id: Option<u64>,
    pub name: String,
    pub offset: Option<Spanned<u64>>,
    // As stored, and once decoded.
    pub length: Option<Spanned<u64>>,
    pub size: Option<Spanned<u64>>,
    pub encoding: Option<String>,
    pub archived: Option<Digest>,
    pub extracted: Option<Digest>,
    // It has elements that are not known here.
    #[cfg_attr(not(feature = "edit"), allow(dead_code))]
    pub extra: bool,
}

#[derive(Default, PartialEq, Eq)]
pub(super) enum Kind {
    #[default]
    File,
    Directory,
    // The first name of a file with several.
    Original,
    // Another name of the file with this ID.
    Link(String),
    Other,
}

#[derive(Default)]
#[cfg_attr(not(feature = "edit"), allow(dead_code))]
pub(super) struct File {
    pub element: Range<usize>,
    // Where the end tag starts.
    pub end: usize,
    pub parent: Option<usize>,
    pub id: String,
    pub name: Vec<u8>,
    pub kind: Kind,
    // The value of the `link` attribute of a hard link.
    pub link: Range<usize>,
    pub mode: Option<Spanned<String>>,
    pub mtime: Option<Spanned<String>>,
    pub data: Option<Blob>,
    pub attributes: Vec<Blob>,
}

#[derive(Default)]
#[cfg_attr(not(feature = "edit"), allow(dead_code))]
pub(super) struct Toc {
    pub files: Vec<File>,
    pub checksum: Option<(String, Blob)>,
    pub signed: bool,
    // Something unknown points into the heap.
    pub foreign: bool,
    // Where the end tag of `toc` starts.
    pub end: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Context {
    Document,
    Xar,
    Toc,
    File(usize),
    Data(usize),
    Attribute(usize),
    Checksum,
    // Holds text only.
    Value,
    Other,
}

struct Open<'a> {
    name: &'a str,
    attributes: Range<usize>,
    start: usize,
    text: Range<usize>,
    context: Context,
}

struct Parser<'a> {
    text: &'a str,
    toc: Toc,
    // Files and extended attributes that may still follow.
    records_left: usize,
}

pub(super) fn parse(text: &str, max_records: usize) -> Result<Toc> {
    let mut parser = Parser {
        text,
        toc: Toc::default(),
        records_left: max_records,
    };
    let mut stack = vec![Open {
        name: "",
        attributes: 0..0,
        start: 0,
        text: 0..0,
        context: Context::Document,
    }];
    let mut pos = 0;
    let bad = || malformed("the table of contents is not well-formed");
    while let Some(at) = text[pos..].find('<') {
        let start = pos + at;
        let rest = &text[start..];
        let until = |end: &str| rest.find(end).map(|at| start + at + end.len());
        if rest.starts_with("<!--") {
            pos = until("-->").ok_or_else(bad)?;
            continue;
        }
        if rest.starts_with("<?") {
            pos = until("?>").ok_or_else(bad)?;
            continue;
        }
        // Neither a document type nor CDATA occurs in these.
        if rest.starts_with("<!") {
            return Err(malformed("unsupported markup in the table of contents"));
        }
        pos = start + tag_len(rest).ok_or_else(bad)?;
        if let Some(name) = rest.strip_prefix("</") {
            let open = stack.pop().ok_or_else(bad)?;
            let name = &name[..pos - start - 3];
            if stack.is_empty() || name.trim_end() != open.name {
                return Err(bad());
            }
            let parent = stack.last().map_or(Context::Other, |open| open.context);
            let open = Open {
                text: open.text.start..start,
                ..open
            };
            parser.close(&open, parent, pos)?;
            continue;
        }
        let parent = stack.last().map_or(Context::Other, |open| open.context);
        let empty = rest[..pos - start].ends_with("/>");
        let inner = start + 1..pos - if empty { 2 } else { 1 };
        let name_len = text[inner.clone()]
            .find(|c: char| c.is_ascii_whitespace())
            .unwrap_or(inner.len());
        let name = &text[inner.start..inner.start + name_len];
        let attributes = inner.start + name_len..inner.end;
        let open = Open {
            name,
            context: parser.open(name, parent, attributes.clone(), start)?,
            attributes,
            start,
            text: pos..pos,
        };
        if empty {
            parser.close(&open, parent, pos)?;
        } else {
            if stack.len() >= MAX_DEPTH {
                return Err(malformed("the table of contents nests too deeply"));
            }
            stack.push(open);
        }
    }
    if stack.len() != 1 || parser.toc.end == 0 {
        return Err(bad());
    }
    Ok(parser.toc)
}

// Up to and including the `>` that ends a tag.
fn tag_len(tag: &str) -> Option<usize> {
    let mut quote = None;
    tag.bytes()
        .position(|byte| {
            match (quote, byte) {
                (None, b'>') => return true,
                (None, b'"' | b'\'') => quote = Some(byte),
                (Some(open), _) if open == byte => quote = None,
                _ => {}
            }
            false
        })
        .map(|at| at + 1)
}

impl<'a> Parser<'a> {
    fn attribute(&self, attributes: &Range<usize>, wanted: &str) -> Option<Spanned<Cow<'a, str>>> {
        let mut at = attributes.start;
        loop {
            let rest = self.text.get(at..attributes.end)?;
            let equals = rest.find('=')?;
            let after = &rest[equals + 1..];
            let quote = after.find(['"', '\''])?;
            let value = at + equals + 1 + quote + 1;
            let mark = after[quote..].chars().next()?;
            let len = self.text.get(value..attributes.end)?.find(mark)?;
            let range = value..value + len;
            if rest[..equals].trim() == wanted {
                return Some((unescape(&self.text[range.clone()]), range));
            }
            at = range.end + 1;
        }
    }

    fn style(&self, attributes: &Range<usize>) -> String {
        self.attribute(attributes, "style")
            .map_or_else(String::new, |(style, _)| style.into_owned())
    }

    fn record(&mut self) -> Result<()> {
        self.records_left = self
            .records_left
            .checked_sub(1)
            .ok_or_else(|| malformed("too many files"))?;
        Ok(())
    }

    fn open(
        &mut self,
        name: &str,
        parent: Context,
        attributes: Range<usize>,
        start: usize,
    ) -> Result<Context> {
        let id = |parser: &Self| parser.attribute(&attributes, "id").map(|(id, _)| id);
        Ok(match (parent, name) {
            (Context::Document, "xar") => Context::Xar,
            (Context::Xar, "toc") => Context::Toc,
            (Context::Toc | Context::File(_), "file") => {
                self.record()?;
                let id = id(self).map_or_else(String::new, Cow::into_owned);
                self.toc.files.push(File {
                    element: start..start,
                    id,
                    parent: match parent {
                        Context::File(i) => Some(i),
                        _ => None,
                    },
                    ..File::default()
                });
                Context::File(self.toc.files.len() - 1)
            }
            (Context::Toc, "checksum") => {
                self.toc.checksum = Some((self.style(&attributes), Blob::default()));
                Context::Checksum
            }
            (Context::Toc, "signature" | "x-signature") => {
                self.toc.signed = true;
                Context::Other
            }
            (Context::File(i), "data") => {
                self.toc.files[i].data = Some(Blob::default());
                Context::Data(i)
            }
            (Context::File(i), "ea") => {
                self.record()?;
                let id = id(self).and_then(|id| id.parse().ok());
                self.toc.files[i].attributes.push(Blob {
                    id,
                    ..Blob::default()
                });
                Context::Attribute(i)
            }
            (Context::File(_), "name" | "type" | "mode" | "mtime")
            | (Context::Data(_) | Context::Attribute(_) | Context::Checksum, _) => Context::Value,
            _ => Context::Other,
        })
    }

    fn close(&mut self, open: &Open<'_>, parent: Context, end: usize) -> Result<()> {
        let element = open.start..end;
        match open.context {
            Context::Toc => {
                if open.text.is_empty() {
                    return Err(malformed("the table of contents is empty"));
                }
                self.toc.end = open.text.end;
            }
            Context::File(i) => {
                let file = &mut self.toc.files[i];
                file.element = element;
                file.end = open.text.end;
            }
            Context::Data(_) | Context::Attribute(_) => {
                if let Some(blob) = self.blob(open.context) {
                    blob.element = element;
                }
            }
            Context::Value => match parent {
                Context::File(i) => self.file_value(i, open),
                _ => self.blob_value(parent, open)?,
            },
            Context::Other => self.toc.foreign |= open.name == "offset",
            Context::Document | Context::Xar | Context::Checksum => {}
        }
        Ok(())
    }

    fn file_value(&mut self, i: usize, open: &Open<'_>) {
        let raw = &self.text[open.text.clone()];
        let value = unescape(raw);
        let trimmed = (value.trim().to_string(), open.text.clone());
        let link = self.attribute(&open.attributes, "link");
        let encoded = self
            .attribute(&open.attributes, "enctype")
            .is_some_and(|(style, _)| style == "base64");
        let file = &mut self.toc.files[i];
        match open.name {
            "name" => {
                file.name = encoded
                    .then(|| super::super::hfs::decode_base64(raw).ok())
                    .flatten()
                    .unwrap_or_else(|| value.into_owned().into_bytes());
            }
            "mode" => file.mode = Some(trimmed),
            "mtime" => file.mtime = Some(trimmed),
            _ => {
                let link = link.unwrap_or_default();
                file.kind = match trimmed.0.as_str() {
                    "file" => Kind::File,
                    "directory" => Kind::Directory,
                    "hardlink" if link.0 == "original" => Kind::Original,
                    "hardlink" => Kind::Link(link.0.into_owned()),
                    _ => Kind::Other,
                };
                file.link = link.1;
            }
        }
    }

    fn blob(&mut self, context: Context) -> Option<&mut Blob> {
        match context {
            Context::Data(i) => self.toc.files[i].data.as_mut(),
            Context::Attribute(i) => self.toc.files[i].attributes.last_mut(),
            Context::Checksum => self.toc.checksum.as_mut().map(|(_, blob)| blob),
            _ => None,
        }
    }

    fn blob_value(&mut self, parent: Context, open: &Open<'_>) -> Result<()> {
        let range = open.text.clone();
        let value = unescape(&self.text[range.clone()]);
        let value = value.trim();
        let digest = || Digest {
            style: self.style(&open.attributes),
            hex: (value.to_string(), range.clone()),
        };
        let number = || {
            let number = value
                .parse()
                .map_err(|_| malformed("unreadable number in the table of contents"))?;
            Ok::<_, crate::Error>(Some((number, range.clone())))
        };
        let mut found = Blob::default();
        match open.name {
            "name" => found.name = value.to_string(),
            "offset" => found.offset = number()?,
            "length" => found.length = number()?,
            "size" => found.size = number()?,
            "encoding" => found.encoding = Some(self.style(&open.attributes)),
            "archived-checksum" => found.archived = Some(digest()),
            "extracted-checksum" => found.extracted = Some(digest()),
            _ => found.extra = true,
        }
        let Some(blob) = self.blob(parent) else {
            return Ok(());
        };
        match open.name {
            "name" => blob.name = found.name,
            "offset" => blob.offset = found.offset,
            "length" => blob.length = found.length,
            "size" => blob.size = found.size,
            "encoding" => blob.encoding = found.encoding,
            "archived-checksum" => blob.archived = found.archived,
            "extracted-checksum" => blob.extracted = found.extracted,
            _ => blob.extra = true,
        }
        Ok(())
    }
}

// An unknown or damaged reference stays as it is.
fn unescape(text: &str) -> Cow<'_, str> {
    if !text.contains('&') {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        // The longest is `&#x10FFFF;`, give or take leading zeros.
        let end = rest.bytes().take(16).position(|byte| byte == b';');
        let found = end.and_then(|end| {
            let name = &rest[1..end];
            let c = match name {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                _ => {
                    let number = name.strip_prefix('#')?;
                    let code = match number.strip_prefix('x') {
                        Some(hex) => u32::from_str_radix(hex, 16),
                        None => number.parse(),
                    };
                    char::from_u32(code.ok()?)?
                }
            };
            Some((c, end + 1))
        });
        let (c, len) = found.unwrap_or(('&', 1));
        out.push(c);
        rest = &rest[len..];
    }
    out.push_str(rest);
    Cow::Owned(out)
}
