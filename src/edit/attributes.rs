use super::{
    ArchiveEditor,
    namespace::{canonical, storage_key},
};
use crate::{EditErrorKind, Error, Metadata, Result, Timestamp};
use std::collections::BTreeMap;

/// File attributes to store with an added, replaced or existing archive member.
///
/// A field left at `None` keeps what the member has, or the format's default
/// for a new member. `From<&Metadata>` copies what a reader reported.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct FileAttributes {
    /// Modification time.
    pub modified: Option<Timestamp>,
    /// Creation time.
    pub created: Option<Timestamp>,
    /// Unix permission bits (`0o777`).
    pub mode: Option<u32>,
    /// MS-DOS attributes: read-only `0x01`, hidden `0x02`, system `0x04` and
    /// archive `0x20`. `Some(0)` clears them.
    pub dos_attributes: Option<u8>,
    /// Mac file type code.
    #[cfg(feature = "macintosh")]
    pub type_code: Option<[u8; 4]>,
    /// Mac creator code.
    #[cfg(feature = "macintosh")]
    pub creator_code: Option<[u8; 4]>,
    /// Finder flags. `Some(0)` clears them.
    #[cfg(feature = "macintosh")]
    pub finder_flags: Option<u16>,
}

macro_rules! each_field {
    ($do:ident) => {
        $do!(modified);
        $do!(created);
        $do!(mode);
        $do!(dos_attributes);
        #[cfg(feature = "macintosh")]
        $do!(type_code);
        #[cfg(feature = "macintosh")]
        $do!(creator_code);
        #[cfg(feature = "macintosh")]
        $do!(finder_flags);
    };
}

impl FileAttributes {
    /// Attributes that change nothing.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Set the modification time.
    #[must_use]
    pub const fn with_modified(mut self, time: Timestamp) -> Self {
        self.modified = Some(time);
        self
    }

    /// Set the creation time.
    #[must_use]
    pub const fn with_created(mut self, time: Timestamp) -> Self {
        self.created = Some(time);
        self
    }

    /// Set the Unix permission bits.
    #[must_use]
    pub const fn with_mode(mut self, mode: u32) -> Self {
        self.mode = Some(mode);
        self
    }

    /// Set the MS-DOS attributes.
    #[must_use]
    pub const fn with_dos_attributes(mut self, attributes: u8) -> Self {
        self.dos_attributes = Some(attributes);
        self
    }

    /// Set the Mac type and creator codes.
    #[cfg(feature = "macintosh")]
    #[must_use]
    pub const fn with_type_creator(mut self, type_code: [u8; 4], creator_code: [u8; 4]) -> Self {
        self.type_code = Some(type_code);
        self.creator_code = Some(creator_code);
        self
    }

    /// Set the Finder flags.
    #[cfg(feature = "macintosh")]
    #[must_use]
    pub const fn with_finder_flags(mut self, flags: u16) -> Self {
        self.finder_flags = Some(flags);
        self
    }

    /// Whether no field is set.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    // `other` wins.
    pub(super) fn merge(&mut self, other: &Self) {
        macro_rules! merge {
            ($f:ident) => {
                self.$f = other.$f.or(self.$f);
            };
        }
        each_field!(merge);
    }

    pub(super) fn without(mut self, other: &Self) -> Self {
        macro_rules! clear {
            ($f:ident) => {
                if other.$f.is_some() {
                    self.$f = None;
                }
            };
        }
        each_field!(clear);
        self
    }
}

impl From<&Metadata> for FileAttributes {
    /// Compression fields are left out, and so are the setuid, setgid and
    /// sticky bits of the mode, which cannot be written. Metadata has no value
    /// for cleared Finder flags: beside a type or creator code, `None` becomes
    /// `Some(0)`.
    fn from(metadata: &Metadata) -> Self {
        Self {
            modified: metadata.modified,
            created: metadata.created,
            mode: metadata
                .mode
                .as_deref()
                .and_then(crate::attributes::parse_mode_string)
                .map(|mode| mode & 0o777),
            dos_attributes: metadata.dos_attributes,
            #[cfg(feature = "macintosh")]
            type_code: metadata.type_code,
            #[cfg(feature = "macintosh")]
            creator_code: metadata.creator_code,
            #[cfg(feature = "macintosh")]
            finder_flags: metadata
                .finder_flags
                .or(metadata.type_code.or(metadata.creator_code).map(|_| 0)),
        }
    }
}

/// Attributes to patch into an encoded archive, by storage key.
#[derive(Default)]
pub(crate) struct AttributeEdits(BTreeMap<String, FileAttributes>);

impl AttributeEdits {
    pub(super) fn new(edits: BTreeMap<String, FileAttributes>) -> Self {
        Self(edits)
    }

    #[cfg(any(
        feature = "common",
        feature = "amiga",
        feature = "dos",
        feature = "macintosh",
        feature = "xz"
    ))]
    pub(crate) fn take(
        &mut self,
        backend: &dyn ArchiveEditor,
        name: &str,
    ) -> Option<FileAttributes> {
        self.0.remove(&storage_key(backend, &canonical(name)))
    }

    pub(crate) fn finish(self) -> Result<()> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(unsupported("member with new attributes is not addressable"))
        }
    }
}

pub(super) fn key(backend: &dyn ArchiveEditor, path: &str) -> String {
    storage_key(backend, &canonical(path))
}

pub(crate) fn unsupported(detail: impl Into<String>) -> Error {
    Error::edit(EditErrorKind::UnsupportedMetadata, "", detail)
}

#[cfg(any(
    feature = "common",
    feature = "amiga",
    feature = "dos",
    feature = "macintosh"
))]
pub(crate) mod encode {
    use super::*;

    fn range() -> Error {
        unsupported("time is outside the range the format can store")
    }

    fn zone(time: Timestamp, local: bool) -> Result<i64> {
        match (time.local, local) {
            (true, false) => Err(unsupported(
                "expected a UTC time, got a zone-less local one",
            )),
            (false, true) => Err(unsupported(
                "expected a zone-less local time, got a UTC one",
            )),
            _ => Ok(time.seconds),
        }
    }

    /// MS-DOS date and time, rounded down to two seconds.
    #[cfg(any(feature = "common", feature = "amiga", feature = "dos"))]
    pub(crate) fn dos(time: Timestamp) -> Result<(u16, u16)> {
        zone(time, true)?;
        time.to_dos().ok_or_else(range)
    }

    /// The time in the low word and the date in the high one.
    #[cfg(any(feature = "amiga", feature = "dos"))]
    pub(crate) fn dos_long(time: Timestamp) -> Result<[u8; 4]> {
        let (date, time) = dos(time)?;
        Ok(((u32::from(date) << 16) | u32::from(time)).to_le_bytes())
    }

    /// Nonzero unsigned Unix time; readers take zero as unset.
    #[cfg(any(feature = "common", feature = "amiga", feature = "dos"))]
    pub(crate) fn unix(time: Timestamp) -> Result<u32> {
        u32::try_from(zone(time, false)?)
            .ok()
            .filter(|&n| n != 0)
            .ok_or_else(range)
    }

    #[cfg(any(feature = "common", feature = "dos", feature = "macintosh"))]
    pub(crate) fn utc(time: Timestamp) -> Result<i64> {
        zone(time, false)
    }

    #[cfg(feature = "common")]
    pub(crate) fn unix_signed(time: Timestamp) -> Result<i32> {
        i32::try_from(zone(time, false)?).map_err(|_| range())
    }

    #[cfg(feature = "macintosh")]
    pub(crate) fn mac(time: Timestamp, local: bool) -> Result<[u8; 4]> {
        u32::try_from(zone(time, local)?.saturating_add(crate::metadata::MAC_EPOCH_OFFSET))
            .ok()
            .filter(|&n| n != 0)
            .map(u32::to_be_bytes)
            .ok_or_else(range)
    }

    /// Signed seconds from 2000, where the lowest value means unknown.
    #[cfg(feature = "macintosh")]
    pub(crate) fn apple(time: Timestamp) -> Result<[u8; 4]> {
        let epoch = crate::formats::macintosh::macbinary::APPLE_SINGLE_EPOCH;
        i32::try_from(zone(time, false)?.saturating_sub(epoch))
            .ok()
            .filter(|&n| n != i32::MIN)
            .map(i32::to_be_bytes)
            .ok_or_else(range)
    }

    /// Validate a format storing every Mac field; anything else is returned.
    #[cfg(feature = "macintosh")]
    pub(crate) fn check_mac(attributes: &FileAttributes, local: bool) -> Result<FileAttributes> {
        for time in attributes.modified.iter().chain(&attributes.created) {
            mac(*time, local)?;
        }
        Ok(FileAttributes {
            mode: attributes.mode,
            dos_attributes: attributes.dos_attributes,
            ..FileAttributes::default()
        })
    }

    /// Where a fixed-layout Mac header keeps each field.
    #[cfg(feature = "macintosh")]
    #[derive(Clone, Copy)]
    pub(crate) struct MacFields {
        pub type_code: usize,
        pub creator: usize,
        pub flags: usize,
        pub created: usize,
        pub modified: usize,
        pub local: bool,
    }

    #[cfg(feature = "macintosh")]
    impl MacFields {
        /// The length up to the end of the last field.
        pub(crate) fn span(&self) -> usize {
            [self.type_code, self.creator, self.created, self.modified]
                .into_iter()
                .fold(self.flags + 2, |end, at| end.max(at + 4))
        }

        pub(crate) fn patch(&self, header: &mut [u8], a: &FileAttributes) -> Result<()> {
            self.patch_finder(header, a);
            self.patch_dates(header, a)
        }

        pub(crate) fn patch_finder(&self, header: &mut [u8], a: &FileAttributes) {
            for (at, code) in [
                (self.type_code, a.type_code),
                (self.creator, a.creator_code),
            ] {
                if let Some(code) = code {
                    header[at..at + 4].copy_from_slice(&code);
                }
            }
            if let Some(flags) = a.finder_flags {
                header[self.flags..self.flags + 2].copy_from_slice(&flags.to_be_bytes());
            }
        }

        pub(crate) fn patch_dates(&self, header: &mut [u8], a: &FileAttributes) -> Result<()> {
            for (at, time) in [(self.created, a.created), (self.modified, a.modified)] {
                if let Some(time) = time {
                    header[at..at + 4].copy_from_slice(&mac(time, self.local)?);
                }
            }
            Ok(())
        }
    }

    /// Days since 1978, minutes and ticks of 1/50 second.
    #[cfg(feature = "amiga")]
    pub(crate) fn amiga(time: Timestamp, max_day: u32) -> Result<[u32; 3]> {
        let seconds = zone(time, true)?
            .checked_sub(crate::formats::amiga::adf::AMIGA_EPOCH_OFFSET)
            .and_then(|seconds| u64::try_from(seconds).ok())
            .ok_or_else(range)?;
        let day = u32::try_from(seconds / 86_400).map_err(|_| range())?;
        if day > max_day {
            return Err(range());
        }
        let (minutes, seconds) = (seconds % 86_400 / 60, seconds % 60);
        Ok([day, minutes as u32, seconds as u32 * 50])
    }

    /// Validate a format that only stores a modification time.
    #[cfg(any(
        feature = "common",
        feature = "amiga",
        feature = "dos",
        feature = "macintosh"
    ))]
    pub(crate) fn check_modified<T>(
        attributes: &FileAttributes,
        encode: impl FnOnce(Timestamp) -> Result<T>,
    ) -> Result<FileAttributes> {
        attributes.modified.map(encode).transpose()?;
        Ok(FileAttributes {
            modified: None,
            ..*attributes
        })
    }

    /// Replace the bits a file can have in the low byte, keeping the others.
    #[cfg(any(feature = "common", feature = "amiga", feature = "dos"))]
    pub(crate) fn dos_bits(old: u8, attributes: u8) -> u8 {
        (old & !crate::metadata::DOS_ATTRIBUTES) | attributes
    }

    /// Replace the permission bits, keeping the file type.
    #[cfg(any(
        feature = "common",
        feature = "amiga",
        feature = "dos",
        feature = "macintosh"
    ))]
    pub(crate) fn permissions(old: u32, mode: u32) -> u32 {
        (old & !0o777) | mode
    }

    /// `permissions` where readers take a zero field for an absent mode: that
    /// one gets the type of a regular file.
    #[cfg(any(feature = "amiga", feature = "dos"))]
    pub(crate) fn typed_permissions(old: u32, mode: u32) -> u32 {
        match permissions(old, mode) {
            0 => 0o100_000,
            mode => mode,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metadata_converts_to_what_can_be_written() {
        let metadata = Metadata::new().with_mode("-rwsr-xr-t");
        let found = FileAttributes::from(&metadata);
        assert_eq!(found, FileAttributes::new().with_mode(0o755));
        #[cfg(feature = "macintosh")]
        {
            let metadata = metadata.with_type_creator(*b"TEXT", *b"ttxt");
            assert_eq!(FileAttributes::from(&metadata).finder_flags, Some(0));
            let metadata = metadata.with_finder_flags(0x4000);
            assert_eq!(FileAttributes::from(&metadata).finder_flags, Some(0x4000));
        }
    }
}
