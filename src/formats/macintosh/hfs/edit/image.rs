use super::{Budget, FixedEditor, bare, udif::Udif, volume::Volume};
use crate::{
    Result,
    edit::attributes::{AttributeEdits, FileAttributes},
    edit::{ArchiveEditor, MemberData, MemberName, Payload, budget::limit_error},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{Read, Seek, SeekFrom, Write},
    ops::Range,
};

pub(super) fn open(bytes: &[u8], budget: &mut Budget) -> Result<Box<dyn ArchiveEditor>> {
    if is_image(bytes) {
        Ok(Box::new(open_image(bytes, budget)?))
    } else {
        Ok(bare(bytes, budget, false)?.boxed())
    }
}

fn is_image(bytes: &[u8]) -> bool {
    #[cfg(feature = "lisa")]
    if crate::formats::lisa::image::Dart::recognise(bytes).is_some() {
        return true;
    }
    super::super::is_udif(bytes) || super::super::diskcopy_volume(bytes).is_some()
}

fn open_image(bytes: &[u8], budget: &mut Budget) -> Result<Image> {
    let mut checksummed = false;
    let (plain, wrapper) = if super::super::is_udif(bytes) {
        let (plain, layout) = Udif::open(bytes, budget)?;
        checksummed = true;
        (plain, Wrapper::Udif(layout))
    } else if let Some(disk) = super::super::diskcopy_volume(bytes) {
        let (plain, layout) = DiskCopy::open(bytes, disk, budget)?;
        (plain, Wrapper::DiskCopy(layout))
    } else {
        #[cfg(not(feature = "lisa"))]
        return Err(super::unsupported());
        #[cfg(feature = "lisa")]
        {
            let dart = crate::formats::lisa::image::Dart::recognise(bytes);
            let dart = dart.ok_or_else(super::unsupported)?;
            let (plain, layout) = Dart::open(&dart, budget)?;
            (plain, Wrapper::Dart(layout))
        }
    };
    Ok(Image {
        forks: bare(&plain, budget, checksummed)?,
        plain,
        wrapper,
    })
}

/// The editor of a decoded volume.
pub(super) enum Forks {
    Fixed(FixedEditor),
    Volume(Volume),
}
impl Forks {
    fn boxed(self) -> Box<dyn ArchiveEditor> {
        match self {
            Self::Fixed(editor) => Box::new(editor),
            Self::Volume(editor) => Box::new(editor),
        }
    }
    fn editor(&self) -> &dyn ArchiveEditor {
        match self {
            Self::Fixed(editor) => editor,
            Self::Volume(editor) => editor,
        }
    }
    fn update(
        &self,
        plain: &[u8],
        changes: &BTreeMap<usize, Payload<'_>>,
        additions: &[(String, Vec<u8>)],
        deleted: &BTreeSet<usize>,
        edits: AttributeEdits,
    ) -> Result<std::fs::File> {
        let mut updated = tempfile::tempfile()?;
        match self {
            Self::Fixed(editor) => {
                editor.write(plain, changes, additions, deleted, &mut updated)?;
                for (at, record) in editor.catalog_patches(plain, edits)? {
                    updated.seek(SeekFrom::Start(at as u64))?;
                    updated.write_all(&record)?;
                }
            }
            Self::Volume(editor) => {
                editor.write_patched(plain, changes, additions, deleted, edits, &mut updated)?;
            }
        }
        updated.rewind()?;
        Ok(updated)
    }
}

enum Wrapper {
    Udif(Udif),
    DiskCopy(DiskCopy),
    #[cfg(feature = "lisa")]
    Dart(Dart),
}

struct Image {
    forks: Forks,
    plain: Vec<u8>,
    wrapper: Wrapper,
}

impl ArchiveEditor for Image {
    fn members(&self) -> Box<dyn Iterator<Item = MemberName<'_>> + '_> {
        self.forks.editor().members()
    }
    fn has_resource_forks(&self) -> bool {
        true
    }
    fn allows_fork_add(&self) -> bool {
        self.forks.editor().allows_fork_add()
    }
    fn key(&self, name: &str) -> String {
        self.forks.editor().key(name)
    }
    fn validate_add(&self, name: &str) -> Result<()> {
        self.forks.editor().validate_add(name)
    }
    fn validate_add_data(&self, name: &str, data: &[u8]) -> Result<()> {
        self.forks.editor().validate_add_data(name, data)
    }
    fn validate_add_directory(&self, name: &str) -> Result<()> {
        self.forks.editor().validate_add_directory(name)
    }
    fn can_delete_directory(&self, i: usize) -> Result<()> {
        self.forks.editor().can_delete_directory(i)
    }
    fn can_delete(&self, i: usize) -> Result<()> {
        self.forks.editor().can_delete(i)
    }
    fn delete_covers(&self, i: usize) -> Option<usize> {
        self.forks.editor().delete_covers(i)
    }
    fn can_replace(&self, i: usize) -> Result<()> {
        self.forks.editor().can_replace(i)
    }
    fn validate_size(&self, i: usize, size: usize) -> Result<()> {
        self.forks.editor().validate_size(i, size)
    }
    fn can_set_attributes(&self, i: usize) -> Result<()> {
        self.forks.editor().can_set_attributes(i)
    }
    fn check_attributes(
        &self,
        bytes: &[u8],
        index: Option<usize>,
        attributes: &FileAttributes,
    ) -> Result<FileAttributes> {
        let editor = self.forks.editor();
        editor.check_attributes(bytes, index, attributes)
    }
    // Encoding once keeps a single decoded copy of the volume in memory.
    fn patches_while_writing(&self) -> bool {
        true
    }
    fn write_patched(
        &self,
        bytes: &[u8],
        changes: &BTreeMap<usize, Payload<'_>>,
        additions: &[(String, Vec<u8>)],
        deleted: &BTreeSet<usize>,
        edits: AttributeEdits,
        out: &mut dyn Write,
    ) -> Result<()> {
        let plain = &self.plain;
        let mut updated = self
            .forks
            .update(plain, changes, additions, deleted, edits)?;
        self.encode(bytes, &mut updated, out)
    }
    fn member(&self, _: &[u8], i: usize, limit: u64) -> Result<MemberData> {
        match self.forks.editor().member(&self.plain, i, limit)? {
            MemberData::Range(r) if r.len() as u64 <= limit => {
                Ok(MemberData::Owned(self.plain[r].to_vec()))
            }
            MemberData::Range(_) => Err(limit_error("decoded volume fork")),
            data => Ok(data),
        }
    }
    fn write(
        &self,
        bytes: &[u8],
        changes: &BTreeMap<usize, Payload<'_>>,
        additions: &[(String, Vec<u8>)],
        deleted: &BTreeSet<usize>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let edits = AttributeEdits::default();
        self.write_patched(bytes, changes, additions, deleted, edits, out)
    }
}

impl Image {
    // Keep the stored form of everything `updated` leaves unchanged.
    fn encode(&self, bytes: &[u8], updated: &mut std::fs::File, out: &mut dyn Write) -> Result<()> {
        match &self.wrapper {
            Wrapper::Udif(u) => u.write(bytes, &self.plain, updated, out),
            Wrapper::DiskCopy(d) => d.write(bytes, updated, out),
            #[cfg(feature = "lisa")]
            Wrapper::Dart(d) => d.write(bytes, &self.plain, updated, out),
        }
    }
}

// Tags stay with their blocks, and the checksum follows the data.
struct DiskCopy {
    data: Range<usize>,
}
impl DiskCopy {
    const CHECKSUM: Range<usize> = 0x48..0x4c;

    fn open(bytes: &[u8], data: Range<usize>, budget: &mut Budget) -> Result<(Vec<u8>, Self)> {
        budget.charge(0, 0, data.len() as u64)?;
        let plain = bytes[data.clone()].to_vec();
        // Writers that left it out have no checksum to keep.
        let stored = &bytes[Self::CHECKSUM];
        if stored != [0; 4] && stored != checksum(0, &plain).to_be_bytes() {
            return Err(crate::Error::invalid_format("DiskCopy checksum mismatch"));
        }
        Ok((plain, Self { data }))
    }
    fn write(&self, bytes: &[u8], updated: &mut std::fs::File, out: &mut dyn Write) -> Result<()> {
        let mut header = bytes[..self.data.start].to_vec();
        if header[Self::CHECKSUM] != [0; 4] {
            let mut sum = 0;
            let mut chunk = vec![0; 64 * 1024];
            let mut left = self.data.len();
            while left > 0 {
                let part = &mut chunk[..left.min(64 * 1024)];
                updated.read_exact(part)?;
                sum = checksum(sum, part);
                left -= part.len();
            }
            updated.rewind()?;
            header[Self::CHECKSUM].copy_from_slice(&sum.to_be_bytes());
        }
        out.write_all(&header)?;
        std::io::copy(updated, out)?;
        out.write_all(&bytes[self.data.end..])?;
        Ok(())
    }
}
// `docs/lisa/images.md`, section 3.
fn checksum(sum: u32, data: &[u8]) -> u32 {
    data.chunks_exact(2).fold(sum, |sum, pair| {
        let word = u16::from_be_bytes([pair[0], pair[1]]);
        sum.wrapping_add(u32::from(word)).rotate_right(1)
    })
}

#[cfg(feature = "lisa")]
struct Dart {
    chunks: Vec<std::ops::Range<usize>>,
    tags: Vec<u8>,
    max_output: u64,
}

#[cfg(feature = "lisa")]
impl Dart {
    const DATA: usize = 40 * 512;
    const TAGS: usize = 40 * 12;

    fn open(
        dart: &crate::formats::lisa::image::Dart<'_>,
        budget: &mut Budget,
    ) -> Result<(Vec<u8>, Self)> {
        budget.charge(
            0,
            0,
            (dart.chunks * (Self::DATA + Self::TAGS + size_of::<std::ops::Range<usize>>())) as u64,
        )?;
        let mut plain = Vec::with_capacity(dart.chunks * Self::DATA);
        let mut tags = Vec::with_capacity(dart.chunks * Self::TAGS);
        let mut chunks = Vec::with_capacity(dart.chunks);
        dart.visit_chunks(dart.chunks, |range, chunk| {
            plain.extend_from_slice(&chunk[..Self::DATA]);
            tags.extend_from_slice(&chunk[Self::DATA..]);
            chunks.push(range);
            Ok(())
        })?;
        Ok((
            plain,
            Self {
                chunks,
                tags,
                max_output: budget.max_output_bytes(),
            },
        ))
    }

    fn write(
        &self,
        src: &[u8],
        plain: &[u8],
        updated: &mut std::fs::File,
        out: &mut dyn Write,
    ) -> Result<()> {
        use crate::formats::macintosh::image_encode::dart_chunk;
        use std::io::copy;
        let mut header = src[..self.chunks[0].start].to_vec();
        let tail = &src[self.chunks.last().unwrap().end..];
        let mut remaining = self
            .max_output
            .checked_sub((header.len() + tail.len()) as u64)
            .ok_or_else(|| limit_error("DART output"))?;
        let mut payload = tempfile::tempfile()?;
        let mut chunk = vec![0; Self::DATA + Self::TAGS];
        crate::edit::with_output_limit(&mut payload, &mut remaining, |writer| {
            for (i, stored) in self.chunks.iter().enumerate() {
                updated.read_exact(&mut chunk[..Self::DATA])?;
                if chunk[..Self::DATA] == plain[i * Self::DATA..(i + 1) * Self::DATA] {
                    writer.write_all(&src[stored.clone()])?;
                    continue;
                }
                chunk[Self::DATA..]
                    .copy_from_slice(&self.tags[i * Self::TAGS..(i + 1) * Self::TAGS]);
                let at = 4 + i * 2;
                if src[0] == 2 || header[at..at + 2] == [255, 255] {
                    writer.write_all(&chunk)?;
                } else {
                    let (entry, packed) = dart_chunk(src[0], &chunk)?;
                    header[at..at + 2].copy_from_slice(&entry.to_be_bytes());
                    writer.write_all(&packed)?;
                }
            }
            Ok(())
        })?;
        out.write_all(&header)?;
        payload.rewind()?;
        copy(&mut payload, out)?;
        out.write_all(tail)?;
        Ok(())
    }
}

#[cfg(all(test, feature = "lisa"))]
mod tests {
    use super::*;
    use crate::formats::{lisa::image::Dart as DartReader, macintosh::image_encode::dart_chunk};
    use crate::{EditLimits, Loader};
    use std::io::Read;

    #[test]
    fn dart_edits_nested_forks_and_preserves_raw_tags_and_padding() {
        let mut disk = Vec::new();
        flate2::read::GzDecoder::new(
            &include_bytes!("../../../../../testdata/mac-edit/mfs.img.gz")[..],
        )
        .read_to_end(&mut disk)
        .unwrap();
        let at = disk.windows(8).position(|w| w == b"original").unwrap();
        let rsrc_at = disk.windows(8).position(|w| w == b"Resource").unwrap();
        let fork = crate::formats::macintosh::resource_fork::build_test_fork(&[(
            *b"TEST",
            17,
            None,
            b"old resource",
        )]);
        let resource_at = rsrc_at + fork.windows(12).position(|w| w == b"old resource").unwrap();
        // The fixture's only MFS directory record starts at sector 4.
        disk[4 * 512 + 34..4 * 512 + 38].copy_from_slice(&(fork.len() as u32).to_be_bytes());
        disk[rsrc_at..rsrc_at + fork.len()].copy_from_slice(&fork);
        for kind in [0, 1, 2] {
            let mut input = vec![0; 84];
            input[..4].copy_from_slice(&[kind, 1, 1, 144]);
            let mut expected = Vec::new();
            for (i, data) in disk.chunks_exact(Dart::DATA).enumerate() {
                let mut track = data.to_vec();
                track.extend((0..Dart::TAGS).map(|j| (i * 13 + j) as u8));
                let (n, packed) = if kind == 2 {
                    (1, track.clone())
                } else {
                    dart_chunk(kind, &track).unwrap()
                };
                input[4 + i * 2..6 + i * 2].copy_from_slice(&n.to_be_bytes());
                input.extend(packed);
                expected.extend(track);
            }
            input.extend_from_slice(b"padding");
            let mut tx = Loader::from_bytes(input.clone(), "test.dart")
                .edit()
                .unwrap();
            tx.replace("Readme", b"modified").unwrap();
            tx.container("Readme/..namedfork/rsrc")
                .unwrap()
                .replace("TEST/#17", b"new resource")
                .unwrap();
            let output = tx.commit_bytes().unwrap();
            assert!(output.ends_with(b"padding"));
            let mut actual = Vec::new();
            let reader = DartReader::recognise(&output).unwrap();
            reader
                .visit_chunks(reader.chunks, |_, d| {
                    actual.extend_from_slice(d);
                    Ok(())
                })
                .unwrap();
            let offset = at + (at / Dart::DATA) * Dart::TAGS;
            expected[offset..offset + 8].copy_from_slice(b"modified");
            let offset = resource_at + (resource_at / Dart::DATA) * Dart::TAGS;
            expected[offset..offset + 12].copy_from_slice(b"new resource");
            assert!(actual == expected, "DART kind {kind}");
            let limits = EditLimits {
                max_retained_bytes: 1024,
                ..EditLimits::default()
            };
            assert!(
                Loader::from_bytes(input, "test.dart")
                    .edit_with_limits(limits)
                    .is_err()
            );
        }
    }

    #[test]
    fn dart_holds_a_volume_whose_files_moved() {
        let mut disk = Vec::new();
        flate2::read::GzDecoder::new(
            &include_bytes!("../../../../../testdata/mac-edit/classic.img.gz")[..],
        )
        .read_to_end(&mut disk)
        .unwrap();
        let text = vec![b't'; 30_000];
        let change = |bytes: Vec<u8>, name: &str| {
            let mut tx = Loader::from_bytes(bytes, name).edit().unwrap();
            tx.add("folder/new", text.clone()).unwrap();
            tx.replace("Readme", b"longer than before").unwrap();
            tx.commit_bytes().unwrap()
        };
        let mut input = vec![0; 84];
        input[..4].copy_from_slice(&[1, 1, 3, 32]);
        let mut tags = Vec::new();
        for (i, data) in disk.chunks_exact(Dart::DATA).enumerate() {
            let tag: Vec<_> = (0..Dart::TAGS).map(|j| (i * 13 + j) as u8).collect();
            let (n, packed) = dart_chunk(1, &[data, &tag].concat()).unwrap();
            input[4 + i * 2..6 + i * 2].copy_from_slice(&n.to_be_bytes());
            input.extend(packed);
            tags.push(tag);
        }
        let output = change(input, "test.dart");
        let plain = change(disk, "test.img");
        let mut chunks = plain.chunks_exact(Dart::DATA).zip(tags);
        let reader = DartReader::recognise(&output).unwrap();
        reader
            .visit_chunks(reader.chunks, |_, chunk| {
                let (data, tag) = chunks.next().unwrap();
                assert!(*chunk == [data, &tag].concat());
                Ok(())
            })
            .unwrap();
        assert!(chunks.next().is_none());
    }
}
