use crate::edit::attributes::{AttributeEdits, FileAttributes, encode, unsupported};
use crate::edit::{Payload, budget::Budget};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Write,
    ops::Range,
};

use super::{
    BLOCK, CHECKSUM, Layout, MAX_EXTENSION_SIZE, MODE, MTIME, NAME, PREFIX, PREFIX_LEN, PaxRecords,
    SIZE, TYPEFLAG, block_at, body_extent, field, has_member_data, header_path,
    is_extension_record, malformed, parse_decimal, parse_number, pax_time, until_nul,
};
use crate::edit::{ArchiveEditor, MemberData, MemberName};
use crate::{EditErrorKind, Error, Result, Timestamp};

// What eleven octal digits hold.
const USTAR_TIME_MAX: i64 = (1 << 33) - 1;

pub(crate) struct TarEditor {
    members: Vec<Member>,
    trailer: usize,
    first_pax: Option<usize>,
}

struct Member {
    name: String,
    header: usize,
    extensions: Vec<Range<usize>>,
    link: Option<String>,
    hardlink: bool,
    data: Range<usize>,
    next: usize,
    regular: bool,
    replaceable: bool,
    // A later hard link brings its own copy of the file.
    overwritten: bool,
    directory: bool,
    lossless: bool,
}

#[derive(Default)]
struct Extensions<'a> {
    pending: bool,
    local: Vec<Range<usize>>,
    link: Option<&'a [u8]>,
    long_link: Option<&'a [u8]>,
    path: Option<&'a [u8]>,
    long_name: Option<&'a [u8]>,
    size: Option<u64>,
    restricted: bool,
}

impl<'a> Extensions<'a> {
    fn pax(&mut self, body: &'a [u8], global: bool) -> Result<()> {
        let mut records = PaxRecords { rest: body };
        for (key, value) in records.by_ref() {
            if global {
                // Git archives use a global comment. Global path or size would
                // also affect newly appended members.
                if key != b"comment" {
                    return Err(Error::unsupported("editing TAR with global pax attributes"));
                }
                continue;
            }
            match key {
                b"path" => self.path = (!value.is_empty()).then_some(value),
                b"size" => {
                    self.size = if value.is_empty() {
                        None
                    } else {
                        Some(parse_decimal(value).ok_or_else(|| malformed("invalid pax size"))?)
                    };
                }
                b"linkpath" => self.link = (!value.is_empty()).then_some(value),
                b"mtime"
                | b"atime"
                | b"ctime"
                | b"uid"
                | b"gid"
                | b"uname"
                | b"gname"
                | b"comment"
                | b"hdrcharset"
                | b"charset"
                | b"LIBARCHIVE.creationtime" => {}
                k if k.starts_with(b"SCHILY.acl.") => {}
                k if k.starts_with(b"GNU.sparse.")
                    || k == b"SCHILY.realsize"
                    || k == b"SCHILY.filetype" =>
                {
                    return Err(Error::unsupported("editing a sparse or special pax TAR"));
                }
                _ => self.restricted = true,
            }
        }
        if !records.rest.is_empty() {
            return Err(malformed("truncated pax record"));
        }
        Ok(())
    }
}

impl Member {
    // The bodies of its pax headers.
    fn pax_records<'a>(&self, bytes: &'a [u8]) -> impl Iterator<Item = &'a [u8]> {
        self.extensions
            .iter()
            .filter_map(|range| pax_body(&bytes[range.clone()]))
    }

    fn has_acl(&self, bytes: &[u8]) -> bool {
        self.pax_records(bytes)
            .flat_map(|rest| PaxRecords { rest })
            .any(|(key, value)| {
                !value.is_empty()
                    && ([b"SCHILY.acl.access".as_slice(), b"SCHILY.acl.ace"].contains(&key)
                        || key.ends_with(b".system.posix_acl_access")
                        || key.ends_with(b".system.nfs4_acl"))
            })
    }

    // The stored bytes of its path, or with `link` of its link target. `name`
    // and `link` have replacement characters for those that are not UTF-8.
    fn stored_path(&self, bytes: &[u8], link: bool) -> Vec<u8> {
        let (key, long_flag): (&[u8], _) = if link {
            (b"linkpath", b'K')
        } else {
            (b"path", b'L')
        };
        let pax = self
            .pax_records(bytes)
            .flat_map(|rest| PaxRecords { rest })
            .filter(|&(found, _)| found == key)
            .last()
            .map(|(_, value)| value)
            .filter(|value| !value.is_empty());
        let long = || {
            let mut records = self.extensions.iter().rev().map(|r| &bytes[r.clone()]);
            let record = records.find(|record| record[TYPEFLAG] == long_flag)?;
            let len = usize::try_from(parse_number(field(record, SIZE))?).ok()?;
            record.get(BLOCK..BLOCK + len).map(until_nul)
        };
        let header = &bytes[self.header..self.header + BLOCK];
        match pax.or_else(long) {
            Some(path) => path.to_vec(),
            None if link => until_nul(&header[157..257]).to_vec(),
            None => header_path(header),
        }
    }

    // As the reader reports it.
    fn modified(&self, bytes: &[u8]) -> Option<Timestamp> {
        self.pax_records(bytes)
            .flat_map(|rest| PaxRecords { rest })
            .filter(|&(key, _)| key == b"mtime")
            .last()
            .and_then(|(_, value)| pax_time(value))
            .or_else(|| {
                let time = parse_number(field(&bytes[self.header..], MTIME))?;
                i64::try_from(time).ok().map(Timestamp::utc)
            })
    }
}

fn pax_body(record: &[u8]) -> Option<&[u8]> {
    if !matches!(record[TYPEFLAG], b'x' | b'X') {
        return None;
    }
    let len = parse_number(field(record, SIZE))?;
    record.get(BLOCK..BLOCK + usize::try_from(len).ok()?)
}

impl TarEditor {
    // Old writers store the target's size on links without data. After a new
    // pax header it would announce data.
    fn needs_empty_link(&self, member: &Member) -> bool {
        member.hardlink
            && member.data.is_empty()
            && self.first_pax.is_none_or(|at| at > member.header)
    }

    // The last deleted member that `link` leads to, and whether that is a hard
    // link to a file which stays.
    fn deleted_target(
        &self,
        link: &str,
        removed: &BTreeMap<String, usize>,
        cache: &mut BTreeMap<usize, (usize, bool)>,
    ) -> Result<Option<(usize, bool)>> {
        let Some(&first) = removed.get(&link_key(link)) else {
            return Ok(None);
        };
        let mut i = first;
        let mut chain = Vec::new();
        let resolved = loop {
            if let Some(&found) = cache.get(&i) {
                break found;
            }
            if chain.len() >= removed.len() {
                return Err(malformed("cyclic deleted hard-link targets"));
            }
            chain.push(i);
            let member = &self.members[i];
            if !member.hardlink {
                break (i, false);
            }
            let target = member.link.as_deref().unwrap();
            if let Some(&next) = removed.get(&link_key(target)) {
                i = next;
            } else {
                break (i, true);
            }
        };
        for i in chain {
            cache.insert(i, resolved);
        }
        Ok(Some(resolved))
    }

    #[cfg(test)]
    pub(crate) fn open(bytes: &[u8]) -> Result<Self> {
        Self::open_limited(bytes, &mut Budget::new(Default::default()))
    }
    pub(crate) fn open_limited(bytes: &[u8], budget: &mut Budget) -> Result<Self> {
        let mut members = Vec::new();
        let mut at = 0;
        let mut extensions = Extensions::default();
        let mut first_pax = None;
        loop {
            let header = block_at(bytes, at).ok_or_else(|| malformed("missing TAR end marker"))?;
            if header.iter().all(|&b| b == 0) {
                let trailer = &bytes[at..];
                if trailer.len() < 2 * BLOCK
                    || trailer.len() % BLOCK != 0
                    || trailer.iter().any(|&b| b != 0)
                    || extensions.pending
                {
                    return Err(malformed("incomplete end marker or trailing TAR records"));
                }
                protect_linked_data(&mut members);
                return Ok(Self {
                    members,
                    trailer: at,
                    first_pax,
                });
            }
            match Layout::of(header) {
                Some(Layout::Standard) => {}
                Some(Layout::Next) if at == 0 => {
                    return Err(Error::unsupported("editing a NeXT Installer TAR"));
                }
                _ => return Err(malformed("invalid header checksum")),
            }
            let flag = header[TYPEFLAG];
            let header_size = parse_number(field(header, SIZE))
                .ok_or_else(|| malformed("invalid member size"))?;
            let is_extension = is_extension_record(flag);
            let size = match flag {
                _ if !has_member_data(flag, first_pax.is_some()) => 0,
                _ if is_extension => {
                    if header_size > MAX_EXTENSION_SIZE {
                        return Err(malformed("oversized extension record"));
                    }
                    header_size
                }
                0 | b'0' | b'1' | b'7' => extensions.size.unwrap_or(header_size),
                _ => {
                    return Err(Error::unsupported(format!(
                        "editing TAR type flag {flag:#04x}"
                    )));
                }
            };
            let start = at + BLOCK;
            let (end, next) = body_extent(start, size)
                .filter(|&(_, next)| next <= bytes.len())
                .ok_or_else(|| malformed("truncated member or padding"))?;
            if is_extension {
                let body = &bytes[start..end];
                extensions.pending |= flag != b'g';
                if flag != b'g' {
                    extensions.local.push(at..next);
                }
                match flag {
                    b'L' => extensions.long_name = Some(until_nul(body)),
                    b'K' => extensions.long_link = Some(until_nul(body)),
                    _ => {
                        first_pax.get_or_insert(at);
                        extensions.pax(body, flag == b'g')?;
                    }
                }
            } else {
                let name_bytes = header_path(header);
                let path = String::from_utf8_lossy(
                    extensions
                        .path
                        .or(extensions.long_name)
                        .unwrap_or(&name_bytes),
                );
                let mode = parse_number(field(header, MODE));
                let directory = flag == b'5' || (matches!(flag, 0 | b'0') && path.ends_with('/'));
                if path.contains('\0') {
                    return Err(Error::unsupported(
                        "editing a TAR with embedded NUL in its path",
                    ));
                }
                let regular = matches!(flag, 0 | b'0' | b'7') && !path.ends_with('/');
                let replaceable = regular
                    && mode.is_some_and(|v| v & 0o6000 == 0)
                    && extensions.size.is_none()
                    && !extensions.restricted;
                let lossless = matches!(path, std::borrow::Cow::Borrowed(_));
                budget.charge(1, path.len(), 0)?;
                let name = path.into_owned();
                let link = matches!(flag, b'1' | b'2').then(|| {
                    String::from_utf8_lossy(
                        extensions
                            .link
                            .or(extensions.long_link)
                            .unwrap_or_else(|| until_nul(&header[157..257])),
                    )
                    .into_owned()
                });
                members.push(Member {
                    extensions: std::mem::take(&mut extensions.local),
                    link,
                    hardlink: flag == b'1',
                    name,
                    header: at,
                    data: start..end,
                    next,
                    regular,
                    replaceable,
                    overwritten: false,
                    directory,
                    lossless,
                });
                extensions = Extensions::default();
            }
            at = next;
        }
    }
}

impl ArchiveEditor for TarEditor {
    fn members(&self) -> Box<dyn Iterator<Item = MemberName<'_>> + '_> {
        Box::new(self.members.iter().map(|m| MemberName {
            path: &m.name,
            alternate: None,
            lossless: m.lossless,
            directory: m.directory,
        }))
    }

    fn member(&self, _bytes: &[u8], index: usize, _decoded_left: u64) -> Result<MemberData> {
        let member = &self.members[index];
        if !member.regular {
            return Err(Error::edit(
                EditErrorKind::UnsupportedMember,
                &member.name,
                "expected a regular TAR file",
            ));
        }
        Ok(MemberData::Range(member.data.clone()))
    }

    fn can_delete(&self, index: usize) -> Result<()> {
        if self.members[index].directory {
            return Err(Error::edit(
                EditErrorKind::UnsupportedMember,
                &self.members[index].name,
                "expected a file",
            ));
        }
        Ok(())
    }

    fn can_delete_directory(&self, index: usize) -> Result<()> {
        // A V7 folder is a file whose name ends in a slash.
        if !self.members[index].data.is_empty() {
            return Err(Error::edit(
                EditErrorKind::UnsupportedMember,
                &self.members[index].name,
                "folder record holds data",
            ));
        }
        Ok(())
    }

    fn can_replace(&self, index: usize) -> Result<()> {
        let member = self
            .members
            .get(index)
            .ok_or_else(|| malformed("invalid TAR member index"))?;
        if !member.replaceable {
            return Err(Error::edit(
                EditErrorKind::UnsupportedMember,
                &member.name,
                "special, privileged, extended or separately linked TAR member",
            ));
        }
        Ok(())
    }

    // `check_attributes` decides about those kept in the headers.
    fn can_set_attributes(&self, index: usize) -> Result<()> {
        if self.members[index].regular {
            return Ok(());
        }
        Err(Error::edit(
            EditErrorKind::UnsupportedMember,
            &self.members[index].name,
            "expected a regular TAR file",
        ))
    }

    fn check_attributes(
        &self,
        bytes: &[u8],
        index: Option<usize>,
        attributes: &FileAttributes,
    ) -> Result<FileAttributes> {
        let member = index.map(|i| &self.members[i]);
        let native = attributes.mode.is_some() || attributes.modified.is_some();
        if native && member.is_some_and(|m| m.overwritten) {
            return Err(unsupported("a later hard link brings its own attributes"));
        }
        if let Some(member) = member.filter(|_| attributes.mode.is_some()) {
            let old = stored_mode(&bytes[member.header..member.data.start])?;
            // The list grants access of its own, whatever the mode says.
            if attributes.mode != Some(old & 0o777) && member.has_acl(bytes) {
                return Err(unsupported(
                    "the entry has an access control list that would contradict the new mode",
                ));
            }
        }
        let rest = encode::check_modified(attributes, |time| {
            // Readers negate the digits of a pax time.
            let seconds = encode::utc(time)?;
            if seconds == i64::MIN {
                return Err(unsupported("time is outside the pax range"));
            }
            let full = |body: &[u8]| body.len() + 64 > MAX_EXTENSION_SIZE as usize;
            if member.is_some_and(|m| m.pax_records(bytes).any(full)) {
                return Err(unsupported("no space for a time in the pax header"));
            }
            Ok(())
        })?;
        Ok(FileAttributes { mode: None, ..rest })
    }

    fn set_attributes(
        &self,
        archive: Vec<u8>,
        mut edits: AttributeEdits,
        budget: &mut Budget,
    ) -> Result<Vec<u8>> {
        let written = Self::open_limited(&archive, budget)?;
        let mut out = Vec::with_capacity(archive.len());
        let mut cursor = 0;
        let mut pax_added = false;
        for member in &written.members {
            let edit = member.regular.then(|| edits.take(&written, &member.name));
            let Some(attributes) = edit.flatten() else {
                if pax_added && written.needs_empty_link(member) {
                    out.extend_from_slice(&archive[cursor..member.header]);
                    write_link(&archive, member, &mut out)?;
                    cursor = member.next;
                }
                continue;
            };
            let raw = &archive[member.header..member.data.start];
            let mut header: [u8; BLOCK] = raw.try_into().unwrap();
            if let Some(mode) = attributes.mode {
                let mode = encode::permissions(stored_mode(raw)?, mode);
                header[MODE.0..MODE.0 + MODE.1].copy_from_slice(format!("{mode:07o}\0").as_bytes());
            }
            // An equal time may have a fraction.
            let modified = attributes
                .modified
                .filter(|&time| member.modified(&archive) != Some(time));
            if let Some(time) = modified {
                let seconds = encode::utc(time)?;
                let field = seconds.clamp(0, USTAR_TIME_MAX);
                header[MTIME.0..MTIME.0 + MTIME.1]
                    .copy_from_slice(format!("{field:011o}\0").as_bytes());
                pax_added |= write_pax_time(
                    &archive,
                    member,
                    seconds,
                    field != seconds,
                    &mut cursor,
                    &mut out,
                )?;
            }
            out.extend_from_slice(&archive[cursor..member.header]);
            if header != *raw {
                set_checksum(&mut header);
            }
            out.extend_from_slice(&header);
            cursor = member.data.start;
        }
        edits.finish()?;
        out.extend_from_slice(&archive[cursor..]);
        Ok(out)
    }

    fn validate_add(&self, name: &str) -> Result<()> {
        if name.len().saturating_add(32) > MAX_EXTENSION_SIZE as usize {
            return Err(Error::edit(
                EditErrorKind::InvalidPath,
                name,
                "TAR name exceeds pax record limit",
            ));
        }
        Ok(())
    }

    fn validate_add_directory(&self, name: &str) -> Result<()> {
        self.validate_add(&format!("{name}/"))
    }

    fn write(
        &self,
        bytes: &[u8],
        changes: &BTreeMap<usize, Payload<'_>>,
        additions: &[(String, Vec<u8>)],
        deleted: &BTreeSet<usize>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let mut cursor = 0;
        let removed: BTreeMap<_, _> = deleted
            .iter()
            .filter(|&&i| !self.members[i].directory)
            .map(|&i| (link_key(&self.members[i].name), i))
            .collect();
        let mut targets = BTreeMap::new();
        let mut promoted = BTreeMap::new();
        let mut pax_added = false;
        let preserve_pax_format = !deleted.is_empty()
            && self
                .members
                .iter()
                .enumerate()
                .any(|(i, m)| m.hardlink && !m.data.is_empty() && !deleted.contains(&i));
        let mut sidecars = Sidecars::new(additions);
        for (index, member) in self.members.iter().enumerate() {
            if let Some((name, payload)) = sidecars.take(&member.name, deleted.contains(&index)) {
                let start = member.extensions.first().map_or(member.header, |r| r.start);
                out.write_all(&bytes[cursor..start])?;
                pax_added |= write_new(name, payload, out)?;
                cursor = start;
            }
            let original_target =
                if !removed.is_empty() && member.hardlink && !deleted.contains(&index) {
                    self.deleted_target(member.link.as_deref().unwrap(), &removed, &mut targets)?
                } else {
                    None
                };
            if deleted.contains(&index) || original_target.is_some() {
                // Keep global pax headers even when interleaved with member extensions.
                for range in &member.extensions {
                    out.write_all(&bytes[cursor..range.start])?;
                    if preserve_pax_format && self.first_pax == Some(range.start) {
                        // Later pax hard links can carry a payload. Keep the format
                        // marker without attaching the deleted entry's metadata.
                        let mut marker = new_header(b'g');
                        set_path(&mut marker, "GlobalHead/unretro");
                        write_record(out, marker, &Payload::Slice(&[]))?;
                    }
                    cursor = range.end;
                }
                out.write_all(&bytes[cursor..member.header])?;
                cursor = member.next;
                if let Some((source, alias)) = original_target {
                    let source_member = &self.members[source];
                    let name = member.stored_path(bytes, false);
                    let target = if alias {
                        Some(source_member.stored_path(bytes, true))
                    } else {
                        promoted.get(&source).cloned()
                    };
                    if let Some(target) = target {
                        pax_added |= write_relocated(
                            bytes,
                            member,
                            &name,
                            Some(&target),
                            &bytes[member.data.clone()],
                            out,
                        )?;
                    } else {
                        let link = source_member.link.as_ref();
                        let link = link.map(|_| source_member.stored_path(bytes, true));
                        pax_added |= write_relocated(
                            bytes,
                            source_member,
                            &name,
                            link.as_deref(),
                            if member.data.is_empty() {
                                &bytes[source_member.data.clone()]
                            } else {
                                &bytes[member.data.clone()]
                            },
                            out,
                        )?;
                        promoted.insert(source, name);
                    }
                }
            } else if let Some(payload) = changes.get(&index) {
                out.write_all(&bytes[cursor..member.header])?;
                let mut header = [0; BLOCK];
                header.copy_from_slice(&bytes[member.header..member.data.start]);
                write_record(out, header, payload)?;
                cursor = member.next;
            } else if pax_added && self.needs_empty_link(member) {
                out.write_all(&bytes[cursor..member.header])?;
                write_link(bytes, member, out)?;
                cursor = member.next;
            }
        }
        out.write_all(&bytes[cursor..self.trailer])?;
        for (name, payload) in additions {
            if let Some((name, payload)) = sidecars.take(name, false) {
                write_new(name, payload, out)?;
            }
            if !sidecars.is_paired(name) {
                write_new(name, payload, out)?;
            }
        }
        out.write_all(&bytes[self.trailer..])?;
        Ok(())
    }
}

// New AppleDouble files by the key of the file they describe. macOS only
// applies one that comes directly before that file.
struct Sidecars<'a> {
    pending: BTreeMap<String, &'a (String, Vec<u8>)>,
    // Those written along with their owner, before or later.
    paired: BTreeSet<&'a str>,
}

impl<'a> Sidecars<'a> {
    fn new(additions: &'a [(String, Vec<u8>)]) -> Self {
        #[cfg(feature = "macintosh")]
        let pending: BTreeMap<_, _> = {
            use crate::formats::macintosh::apple_double::{data_fork_path, is_apple_double_file};
            additions
                .iter()
                .filter(|(_, data)| is_apple_double_file(data))
                .filter_map(|new| Some((link_key(&data_fork_path(&new.0)?), new)))
                .collect()
        };
        #[cfg(not(feature = "macintosh"))]
        let pending = BTreeMap::<String, &'a (String, Vec<u8>)>::new();
        let mut paired = BTreeSet::new();
        if !pending.is_empty() {
            for (name, _) in additions {
                if let Some(new) = pending.get(&link_key(name)) {
                    let new: &'a (String, Vec<u8>) = new;
                    paired.insert(new.0.as_str());
                }
            }
        }
        Self { pending, paired }
    }

    fn take(&mut self, owner: &str, deleted: bool) -> Option<&'a (String, Vec<u8>)> {
        if self.pending.is_empty() || deleted {
            return None;
        }
        let found = self.pending.remove(&link_key(owner))?;
        self.paired.insert(&found.0);
        Some(found)
    }

    fn is_paired(&self, name: &str) -> bool {
        self.paired.contains(name)
    }
}

fn write_link(bytes: &[u8], member: &Member, out: &mut dyn Write) -> Result<()> {
    let header: [u8; BLOCK] = bytes[member.header..member.data.start].try_into().unwrap();
    if parse_number(field(&header, SIZE)) == Some(0) {
        out.write_all(&header)?;
        return Ok(());
    }
    write_record(out, header, &Payload::Slice(&[]))
}

// The mode bits that the ustar field can hold beside new permissions.
fn stored_mode(header: &[u8]) -> Result<u32> {
    parse_number(field(header, MODE))
        .and_then(|mode| u32::try_from(mode).ok())
        .filter(|&mode| mode <= 0o7_777_777)
        .ok_or_else(|| unsupported("unreadable mode field"))
}

// Put a time into the pax headers of a member, which take precedence over the
// ustar field: into the last such record, or a new one if it is `needed`.
// Returns whether that took a new header.
fn write_pax_time(
    bytes: &[u8],
    member: &Member,
    seconds: i64,
    needed: bool,
    cursor: &mut usize,
    out: &mut Vec<u8>,
) -> Result<bool> {
    let value = seconds.to_string();
    let bodies = || {
        let ranges = member.extensions.iter().rev();
        ranges.filter_map(|range| Some((range, pax_body(&bytes[range.clone()])?)))
    };
    let last_time = |rest| {
        (PaxRecords { rest })
            .enumerate()
            .filter(|(_, (key, _))| *key == b"mtime")
            .last()
            .map(|(i, _)| i)
    };
    let dated = bodies().find_map(|(range, rest)| Some((range, rest, Some(last_time(rest)?))));
    let place = dated.or_else(|| {
        let (range, rest) = bodies().next().filter(|_| needed)?;
        Some((range, rest, None))
    });
    let mut pax = Vec::new();
    let Some((range, rest, time_at)) = place else {
        if needed {
            out.extend_from_slice(&bytes[*cursor..member.header]);
            *cursor = member.header;
            let mut header = new_header(b'x');
            set_path(&mut header, "PaxHeaders/unretro");
            append_pax(&mut pax, b"mtime", value.as_bytes());
            write_record(out, header, &Payload::Slice(&pax))?;
        }
        return Ok(needed);
    };
    for (i, (key, old)) in (PaxRecords { rest }).enumerate() {
        let changes = time_at == Some(i);
        append_pax(&mut pax, key, if changes { value.as_bytes() } else { old });
    }
    if time_at.is_none() {
        append_pax(&mut pax, b"mtime", value.as_bytes());
    }
    out.extend_from_slice(&bytes[*cursor..range.start]);
    let header = bytes[range.start..][..BLOCK].try_into().unwrap();
    write_record(out, header, &Payload::Slice(&pax))?;
    *cursor = range.end;
    Ok(false)
}

// Append a regular file, or a folder if the name ends in a slash; returns
// whether its name took a pax header.
fn write_new(name: &str, payload: &[u8], out: &mut dyn Write) -> Result<bool> {
    let folder = name.ends_with('/');
    let mut header = new_header(if folder { b'5' } else { b'0' });
    if folder {
        header[MODE.0..MODE.0 + MODE.1].copy_from_slice(b"0000755\0");
    }
    let long = !set_path(&mut header, name);
    if long {
        let mut pax_header = new_header(b'x');
        set_path(&mut pax_header, "PaxHeaders/unretro");
        write_record(out, pax_header, &Payload::Slice(&pax_path_record(name)))?;
        set_path(&mut header, if folder { "PaxFile/" } else { "PaxFile" });
    }
    write_record(out, header, &Payload::Slice(payload))?;
    Ok(long)
}

// A pax hard link can carry its own copy of the data, which extraction writes
// over the target, along with its attributes. Changing only the target would be
// undone.
fn protect_linked_data(members: &mut [Member]) {
    let mut pending: Vec<usize> = (0..members.len())
        .filter(|&i| members[i].hardlink && !members[i].data.is_empty())
        .collect();
    if pending.is_empty() {
        return;
    }
    let mut names = BTreeMap::<_, Vec<usize>>::new();
    for (i, member) in members.iter().enumerate() {
        names.entry(link_key(&member.name)).or_default().push(i);
    }
    while let Some(i) = pending.pop() {
        let target = members[i].link.as_deref().map(link_key);
        // Taking the entry visits each name once, also in a cycle.
        for i in target
            .and_then(|key| names.remove(&key))
            .unwrap_or_default()
        {
            members[i].replaceable = false;
            members[i].overwritten = true;
            if members[i].hardlink {
                pending.push(i);
            }
        }
    }
}

fn link_key(path: &str) -> String {
    let mut components = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." if components.last().is_some_and(|last| *last != "..") => {
                components.pop();
            }
            _ => components.push(part),
        }
    }
    components.join("/")
}

// When an unlink leaves other names for the same inode, promote one name to
// carry its data and point the surviving hard links at that name. Returns
// whether that took a pax header.
fn write_relocated(
    bytes: &[u8],
    source: &Member,
    name: &[u8],
    target: Option<&[u8]>,
    payload: &[u8],
    out: &mut dyn Write,
) -> Result<bool> {
    let mut header: [u8; BLOCK] = bytes[source.header..source.data.start].try_into().unwrap();
    let mut pax = Vec::new();
    for r in &source.extensions {
        let ext = &bytes[r.clone()];
        if matches!(ext[TYPEFLAG], b'x' | b'X') {
            let n = parse_number(field(ext, SIZE)).unwrap() as usize;
            for (key, value) in (PaxRecords {
                rest: &ext[BLOCK..BLOCK + n],
            }) {
                if !matches!(key, b"path" | b"linkpath" | b"size") {
                    append_pax(&mut pax, key, value);
                }
            }
        }
    }
    header[..100].fill(0);
    // The prefix field only exists in POSIX ustar.
    let ustar = &header[257..263] == b"ustar\0";
    if ustar {
        header[PREFIX..PREFIX + PREFIX_LEN].fill(0);
    }
    if name.len() <= 100 {
        header[..name.len()].copy_from_slice(name);
    } else if !ustar || !set_path(&mut header, name) {
        header[..7].copy_from_slice(b"PaxFile");
        append_pax(&mut pax, b"path", name);
    }
    header[157..257].fill(0);
    if let Some(link) = target {
        if link.len() <= 100 {
            header[157..157 + link.len()].copy_from_slice(link);
        } else {
            append_pax(&mut pax, b"linkpath", link);
        }
    }
    if !pax.is_empty() {
        let mut ext = new_header(b'x');
        set_path(&mut ext, "PaxHeaders/unretro");
        write_record(out, ext, &Payload::Slice(&pax))?;
    }
    write_record(out, header, &Payload::Slice(payload))?;
    Ok(!pax.is_empty())
}

fn new_header(flag: u8) -> [u8; BLOCK] {
    let mut header = [0; BLOCK];
    header[100..108].copy_from_slice(b"0000644\0");
    header[108..116].copy_from_slice(b"0000000\0");
    header[116..124].copy_from_slice(b"0000000\0");
    header[136..148].copy_from_slice(b"00000000000\0");
    header[TYPEFLAG] = flag;
    header[257..263].copy_from_slice(b"ustar\0");
    header[263..265].copy_from_slice(b"00");
    header
}

fn set_path(header: &mut [u8; BLOCK], path: impl AsRef<[u8]>) -> bool {
    let path = path.as_ref();
    let name = if path.len() <= NAME.1 {
        path
    } else {
        // With an empty prefix, a slash at the start would be lost.
        let Some(at) = (1..path.len())
            .rev()
            .filter(|&i| path[i] == b'/')
            // The name field must not stay empty for a folder.
            .find(|&i| i <= PREFIX_LEN && (1..=NAME.1).contains(&(path.len() - i - 1)))
        else {
            return false;
        };
        header[PREFIX..PREFIX + at].copy_from_slice(&path[..at]);
        &path[at + 1..]
    };
    header[..name.len()].copy_from_slice(name);
    true
}

fn pax_path_record(path: &str) -> Vec<u8> {
    let mut bytes = Vec::new();
    append_pax(&mut bytes, b"path", path.as_bytes());
    bytes
}

fn append_pax(out: &mut Vec<u8>, key: &[u8], value: &[u8]) {
    let body_len = 3 + key.len() + value.len();
    let mut len = body_len + 1;
    loop {
        let actual = body_len + len.ilog10() as usize + 1;
        if len == actual {
            break;
        }
        len = actual;
    }
    out.extend_from_slice(len.to_string().as_bytes());
    out.push(b' ');
    out.extend_from_slice(key);
    out.push(b'=');
    out.extend_from_slice(value);
    out.push(b'\n');
}

fn set_checksum(header: &mut [u8; BLOCK]) {
    let checksum = CHECKSUM.0..CHECKSUM.0 + CHECKSUM.1;
    header[checksum.clone()].fill(b' ');
    let sum: u32 = header.iter().map(|&b| u32::from(b)).sum();
    header[checksum].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
}

fn write_record(out: &mut dyn Write, mut header: [u8; BLOCK], data: &Payload<'_>) -> Result<()> {
    let len = data.len() as u64;
    if len > 0o77_777_777_777 {
        return Err(Error::unsupported(
            "TAR payload exceeds the ustar size field",
        ));
    }
    header[124..136].copy_from_slice(format!("{len:011o}\0").as_bytes());
    set_checksum(&mut header);
    out.write_all(&header)?;
    data.write_to(out)?;
    out.write_all(&[0; BLOCK][..(BLOCK - data.len() % BLOCK) % BLOCK])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use tar::{Archive, Builder, EntryType, Header};

    fn append(writer: &mut Builder<Vec<u8>>, path: &str, kind: EntryType, data: &[u8]) {
        let mut header = Header::new_gnu();
        header.set_entry_type(kind);
        header.set_mode(0o750);
        header.set_mtime(123_456_789);
        header.set_uid(123);
        header.set_gid(456);
        header.set_size(data.len() as u64);
        writer.append_data(&mut header, path, data).unwrap();
    }

    #[test]
    fn preserves_untouched_records_and_round_trips_gnu_and_pax_names() {
        let mut writer = Builder::new(Vec::new());
        append(&mut writer, "dir", EntryType::Directory, b"");
        append(&mut writer, "keep", EntryType::Regular, b"untouched");
        let long_name = format!("dir/{}", "a".repeat(130));
        append(&mut writer, &long_name, EntryType::Regular, b"old");
        let original = writer.into_inner().unwrap();
        let edit = TarEditor::open(&original).unwrap();
        assert_eq!(
            edit.members().map(|m| m.path).collect::<Vec<_>>(),
            ["dir", "keep", &long_name]
        );
        assert!(edit.can_replace(0).is_err());
        let prefix_len = edit.members[2].header;
        let new_name = format!("long/{}", "ü".repeat(70));
        let mut result = Vec::new();
        edit.write(
            &original,
            &[(2, Payload::Slice(&[7; 800]))].into(),
            &[(new_name.clone(), vec![]), ("sibling".into(), vec![1])],
            &Default::default(),
            &mut result,
        )
        .unwrap();
        assert_eq!(&result[..prefix_len], &original[..prefix_len]);

        let mut archive = Archive::new(result.as_slice());
        let mut entries = archive.entries().unwrap().map(|entry| {
            let mut entry = entry.unwrap();
            let path = entry.path().unwrap().to_string_lossy().into_owned();
            let mut bytes = Vec::new();
            entry.read_to_end(&mut bytes).unwrap();
            (path, bytes, entry.header().clone())
        });
        let (name, payload, header) = entries.nth(2).unwrap();
        assert_eq!(name, long_name);
        assert_eq!(payload, vec![7; 800]);
        assert_eq!((header.uid().unwrap(), header.gid().unwrap()), (123, 456));
        assert_eq!(header.mtime().unwrap(), 123_456_789);
        assert_eq!(header.mode().unwrap(), 0o750);
        let (name, bytes, _) = entries.next().unwrap();
        assert_eq!((name, bytes), (new_name.clone(), vec![]));
        assert_eq!(entries.next().unwrap().0, "sibling");
        assert!(entries.next().is_none());
        let reopened = TarEditor::open(&result).unwrap();
        assert!(reopened.members().any(|m| m.path == new_name));
    }

    #[test]
    fn next_installer_archives_are_read_only() {
        let mut bytes = super::super::tests::next_member("./a", 0, "", b"a");
        bytes.extend([0; 1024]);
        let error = TarEditor::open(&bytes).err().unwrap();
        assert!(error.to_string().contains("NeXT"), "{error}");
    }

    #[test]
    fn rejects_unsafe_rewrites_but_keeps_local_metadata_opaque() {
        let mut writer = Builder::new(Vec::new());
        writer
            .append_pax_extensions([("size", b"3".as_slice()), ("vendor.opaque", b"yes")])
            .unwrap();
        append(&mut writer, "protected", EntryType::Regular, b"123");
        let bytes = writer.into_inner().unwrap();
        let edit = TarEditor::open(&bytes).unwrap();
        assert!(edit.can_replace(0).is_err());
        let tx = crate::Loader::from_bytes(bytes.clone(), "root.tar")
            .edit()
            .unwrap();
        assert_eq!(tx.read("protected").unwrap(), b"123");
        let mut output = Vec::new();
        edit.write(
            &bytes,
            &BTreeMap::new(),
            &[("other".into(), vec![2])],
            &Default::default(),
            &mut output,
        )
        .unwrap();
        assert_eq!(&bytes[..edit.trailer], &output[..edit.trailer]);

        let mut truncated = bytes.clone();
        truncated.truncate(edit.trailer + BLOCK);
        assert!(TarEditor::open(&truncated).is_err());
        let mut damaged = bytes.clone();
        damaged[0] ^= 1;
        assert!(TarEditor::open(&damaged).is_err());
        let mut concatenated = bytes.clone();
        concatenated.extend_from_slice(&bytes);
        assert!(TarEditor::open(&concatenated).is_err());
    }

    #[test]
    fn privileged_modes_and_extended_attributes_are_copy_only() {
        let mut writer = Builder::new(Vec::new());
        writer
            .append_pax_extensions([("SCHILY.xattr.security.capability", b"opaque".as_slice())])
            .unwrap();
        append(&mut writer, "capability", EntryType::Regular, b"old");
        let mut setuid = Header::new_ustar();
        setuid.set_size(3);
        setuid.set_mode(0o4755);
        writer
            .append_data(&mut setuid, "setuid", b"old".as_slice())
            .unwrap();
        let bytes = writer.into_inner().unwrap();
        let mut tx = crate::Loader::from_bytes(bytes.clone(), "test.tar")
            .edit()
            .unwrap();
        for name in ["setuid", "capability"] {
            assert!(tx.replace(name, b"changed").is_err());
        }
        tx.add("ordinary", []).unwrap();
        let output = tx.commit_bytes().unwrap();
        let original_records = TarEditor::open(&bytes).unwrap().trailer;
        assert_eq!(bytes[..original_records], output[..original_records]);
    }

    #[test]
    fn writes_empty_archives_and_full_width_ustar_fields() {
        let bytes = vec![0; 1024];
        let edit = TarEditor::open(&bytes).unwrap();
        let prefix = "x".repeat(PREFIX_LEN);
        let name = "y".repeat(NAME.1);
        let path = format!("{prefix}/{name}");
        let mut out = Vec::new();
        edit.write(
            &bytes,
            &BTreeMap::new(),
            &[(path.clone(), vec![3; 512])],
            &Default::default(),
            &mut out,
        )
        .unwrap();
        assert_eq!(out.len(), 2048);
        let mut archive = Archive::new(out.as_slice());
        let mut entries = archive.entries().unwrap();
        let entry = entries.next().unwrap().unwrap();
        assert_eq!(entry.path().unwrap().to_str().unwrap(), path);
        assert_eq!(entry.header().size().unwrap(), 512);
        assert!(entries.next().is_none());
    }
    #[test]
    fn long_absolute_names_stay_absolute() {
        let long = format!("/{}", "n".repeat(100));
        for name in [
            long.clone(),
            format!("{}/", &long[..100]),
            format!("/d{long}"),
        ] {
            let mut out = Vec::new();
            write_new(&name, b"", &mut out).unwrap();
            let mut archive = Archive::new(out.as_slice());
            let entry = archive.entries().unwrap().next().unwrap().unwrap();
            assert_eq!(*entry.path_bytes(), *name.as_bytes());
        }

        // A name that takes over the data of a deleted one.
        let mut pax = Vec::new();
        append_pax(&mut pax, b"path", long.as_bytes());
        let size: [u8; 12] = format!("{:011o}\0", pax.len())
            .into_bytes()
            .try_into()
            .unwrap();
        let bytes = [
            raw("owner", b'0', b"00000000004\0", "", b"DATA"),
            raw("pax", b'x', &size, "", &pax),
            raw("link", b'1', b"00000000000\0", "owner", b""),
            vec![0; 1024],
        ]
        .concat();
        let mut tx = edit(&bytes);
        tx.delete("owner").unwrap();
        let out = tx.commit_bytes().unwrap();
        let mut archive = Archive::new(out.as_slice());
        let entry = archive.entries().unwrap().next().unwrap().unwrap();
        assert_eq!(*entry.path_bytes(), *long.as_bytes());
    }

    #[test]
    fn deleting_a_link_owner_keeps_names_that_are_not_utf8() {
        let latin = |len: usize| [&vec![b'd'; len][..], b"/caf\xe9"].concat();
        for len in [1, 120, 200] {
            let mut writer = Builder::new(Vec::new());
            append(&mut writer, "first", EntryType::Regular, b"data");
            let mut bytes = writer.into_inner().unwrap();
            bytes.truncate(2 * BLOCK);
            let link = |path: &[u8], target: &[u8], out: &mut Vec<u8>| {
                for (flag, value) in [(b'L', path), (b'K', target)] {
                    if value.len() > 100 {
                        let mut header = new_header(flag);
                        set_path(&mut header, "././@LongLink");
                        write_record(out, header, &Payload::Slice(value)).unwrap();
                    }
                }
                let mut header = new_header(b'1');
                let n = path.len().min(100);
                header[..n].copy_from_slice(&path[..n]);
                let n = target.len().min(100);
                header[157..157 + n].copy_from_slice(&target[..n]);
                write_record(out, header, &Payload::Slice(&[])).unwrap();
            };
            let (first, last) = (latin(len), latin(len + 1));
            link(b"second", b"first", &mut bytes);
            link(&first, b"second", &mut bytes);
            link(b"alias", &first, &mut bytes);
            link(&last, b"alias", &mut bytes);
            bytes.extend([0; 2 * BLOCK]);

            let paths = |bytes: &[u8]| -> Vec<(Vec<u8>, Option<Vec<u8>>)> {
                let mut archive = Archive::new(bytes);
                let entries = archive.entries().unwrap().map(|entry| {
                    let entry = entry.unwrap();
                    let link = entry.link_name_bytes().map(|link| link.into_owned());
                    (entry.path_bytes().into_owned(), link)
                });
                entries.collect()
            };
            let mut tx = crate::Loader::from_bytes(bytes, "a.tar").edit().unwrap();
            for name in ["first", "second", "alias"] {
                tx.delete(name).unwrap();
            }
            let out = tx.commit_bytes().unwrap();
            assert_eq!(paths(&out), [(first.clone(), None), (last, Some(first))]);
        }
    }

    #[test]
    fn deleting_a_tar_link_owner_keeps_its_surviving_links() {
        let mut builder = Builder::new(Vec::new());
        append(
            &mut builder,
            "owner",
            EntryType::Regular,
            b"original contents",
        );
        for (path, target) in [
            ("middle", "owner"),
            ("first", "middle"),
            ("second", "owner"),
        ] {
            let mut h = Header::new_gnu();
            h.set_entry_type(EntryType::Link);
            h.set_size(0);
            h.set_mode(0o640);
            builder.append_link(&mut h, path, target).unwrap();
        }
        append(&mut builder, "after", EntryType::Regular, b"untouched");
        let mut tx = crate::Loader::from_bytes(builder.into_inner().unwrap(), "links.tar")
            .edit()
            .unwrap();
        tx.delete("owner").unwrap();
        tx.delete("middle").unwrap();
        let bytes = tx.commit_bytes().unwrap();
        let dir = tempfile::tempdir().unwrap();
        Archive::new(bytes.as_slice()).unpack(dir.path()).unwrap();
        assert!(!dir.path().join("owner").exists());
        assert!(!dir.path().join("middle").exists());
        for name in ["first", "second"] {
            assert_eq!(
                std::fs::read(dir.path().join(name)).unwrap(),
                b"original contents"
            );
        }
        assert_eq!(
            std::fs::read(dir.path().join("after")).unwrap(),
            b"untouched"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            assert_eq!(
                dir.path().join("first").metadata().unwrap().ino(),
                dir.path().join("second").metadata().unwrap().ino()
            );
        }
    }

    #[test]
    fn removing_long_name_drops_its_local_extensions_and_keeps_global_pax() {
        let mut bytes = Vec::new();
        let long_name = "x".repeat(128);
        let mut extension = new_header(b'x');
        set_path(&mut extension, "meta");
        write_record(
            &mut bytes,
            extension,
            &Payload::Slice(&pax_path_record(&long_name)),
        )
        .unwrap();
        let mut global = new_header(b'g');
        set_path(&mut global, "global");
        write_record(&mut bytes, global, &Payload::Slice(b"15 comment=yes\n")).unwrap();
        let global = bytes[1024..].to_vec();
        for name in ["placeholder", "survivor"] {
            let mut header = new_header(b'0');
            set_path(&mut header, name);
            write_record(&mut bytes, header, &Payload::Slice(b"entry")).unwrap();
        }
        bytes.extend([0; 1024]);
        let mut tx = crate::Loader::from_bytes(bytes, "long.tar").edit().unwrap();
        tx.delete(&long_name).unwrap();
        let result = tx.commit_bytes().unwrap();
        assert!(result.starts_with(&global));
        let edit = TarEditor::open(&result).unwrap();
        assert_eq!(edit.members.len(), 1);
        assert_eq!(edit.members[0].name, "survivor");
    }

    fn raw(name: &str, flag: u8, size: &[u8; 12], link: &str, data: &[u8]) -> Vec<u8> {
        let mut header = new_header(flag);
        set_path(&mut header, name);
        header[124..136].copy_from_slice(size);
        header[157..157 + link.len()].copy_from_slice(link.as_bytes());
        header[148..156].fill(b' ');
        let sum: u32 = header.iter().map(|&b| u32::from(b)).sum();
        header[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
        let mut out = header.to_vec();
        out.extend_from_slice(data);
        out.resize(out.len().next_multiple_of(BLOCK), 0);
        out
    }

    fn edit(bytes: &[u8]) -> crate::EditTransaction {
        crate::Loader::from_bytes(bytes.to_vec(), "links.tar")
            .edit()
            .unwrap()
    }

    #[test]
    fn long_promoted_link_keeps_later_sized_links_readable() {
        let (none, four) = (b"00000000000\0", b"00000000004\0");
        let long = format!("d/{}", "n".repeat(120));
        let mut long_name = long.clone().into_bytes();
        long_name.push(0);
        let long_size = format!("{:011o}\0", long_name.len());
        let bytes = [
            raw("owner", b'0', four, "", b"DATA"),
            raw(
                "././@LongLink",
                b'L',
                long_size.as_bytes().try_into().unwrap(),
                "",
                &long_name,
            ),
            raw("short", b'1', none, "owner", b""),
            raw("other", b'0', four, "", b"next"),
            raw("sized", b'1', four, "other", b""),
            raw("tail", b'0', four, "", b"last"),
            vec![0; 1024],
        ]
        .concat();
        let mut tx = edit(&bytes);
        tx.delete("owner").unwrap();
        let output = tx.commit_bytes().unwrap();
        let tx = edit(&output);
        assert_eq!(tx.read(&long).unwrap(), b"DATA");
        assert_eq!(tx.read("other").unwrap(), b"next");
        assert_eq!(tx.read("tail").unwrap(), b"last");

        let mut archive = Archive::new(output.as_slice());
        let names: Vec<_> = archive
            .entries()
            .unwrap()
            .map(|e| e.unwrap().path().unwrap().to_str().unwrap().to_owned())
            .collect();
        assert_eq!(names, [long.as_str(), "other", "sized", "tail"]);
    }

    #[test]
    fn data_on_a_pax_link_blocks_replacing_its_targets() {
        let (none, four) = (b"00000000000\0", b"00000000004\0");
        let bytes = [
            raw("global", b'g', none, "", b""),
            raw("owner", b'0', four, "", b"DATA"),
            raw("middle", b'1', none, "./owner", b""),
            raw("copy", b'1', four, "middle", b"DATA"),
            raw("plain", b'0', four, "", b"free"),
            raw("link", b'1', none, "plain", b""),
            // A cycle must not hang the scan.
            raw("a", b'1', four, "b", b"loop"),
            raw("b", b'1', four, "a", b"loop"),
            vec![0; 1024],
        ]
        .concat();
        let mut tx = edit(&bytes);
        let error = tx.replace("owner", b"new").unwrap_err();
        assert!(matches!(error, Error::Edit(e) if e.kind == EditErrorKind::UnsupportedMember));
        tx.replace("plain", b"new").unwrap();
        let output = tx.commit_bytes().unwrap();
        let mut tx = edit(&output);
        assert_eq!(tx.read("plain").unwrap(), b"new");
        assert_eq!(tx.read("owner").unwrap(), b"DATA");
        // Without the copies the target can change again.
        tx.delete("copy").unwrap();
        let output = tx.commit_bytes().unwrap();
        edit(&output).replace("owner", b"new").unwrap();
    }
}
