use super::{Budget, FixedEditor, bare, udif::Udif};
use crate::{
    Result,
    edit::attributes::{AttributeEdits, FileAttributes},
    edit::{ArchiveEditor, MemberData, MemberName, Payload, budget::limit_error},
};
use std::{
    collections::BTreeMap,
    io::{Seek, SeekFrom, Write},
};

pub(super) fn open(bytes: &[u8], budget: &mut Budget) -> Result<Box<dyn ArchiveEditor>> {
    if is_image(bytes) {
        Ok(Box::new(open_volume(bytes, budget)?))
    } else {
        Ok(Box::new(bare(bytes, budget, false)?))
    }
}

fn is_image(bytes: &[u8]) -> bool {
    #[cfg(feature = "lisa")]
    if crate::formats::lisa::image::Dart::recognise(bytes).is_some() {
        return true;
    }
    super::super::is_udif(bytes)
}

fn open_volume(bytes: &[u8], budget: &mut Budget) -> Result<Volume> {
    #[cfg(feature = "lisa")]
    if !super::super::is_udif(bytes) {
        if let Some(dart) = crate::formats::lisa::image::Dart::recognise(bytes) {
            let (plain, layout) = Dart::open(&dart, budget)?;
            return Ok(Volume {
                forks: bare(&plain, budget, false)?,
                plain,
                image: Image::Dart(layout),
            });
        }
    }
    let (plain, layout) = Udif::open(bytes, budget)?;
    Ok(Volume {
        forks: bare(&plain, budget, true)?,
        plain,
        image: Image::Udif(layout),
    })
}

enum Image {
    Udif(Udif),
    #[cfg(feature = "lisa")]
    Dart(Dart),
}

struct Volume {
    forks: FixedEditor,
    plain: Vec<u8>,
    image: Image,
}

impl ArchiveEditor for Volume {
    fn members(&self) -> Box<dyn Iterator<Item = MemberName<'_>> + '_> {
        self.forks.members()
    }
    fn has_resource_forks(&self) -> bool {
        true
    }
    fn key(&self, name: &str) -> String {
        self.forks.key(name)
    }
    fn validate_add(&self, name: &str) -> Result<()> {
        self.forks.validate_add(name)
    }
    fn can_replace(&self, i: usize) -> Result<()> {
        self.forks.can_replace(i)
    }
    fn validate_size(&self, i: usize, size: usize) -> Result<()> {
        self.forks.validate_size(i, size)
    }
    fn can_set_attributes(&self, i: usize) -> Result<()> {
        self.forks.can_set_attributes(i)
    }
    fn check_attributes(
        &self,
        bytes: &[u8],
        index: Option<usize>,
        attributes: &FileAttributes,
    ) -> Result<FileAttributes> {
        self.forks.check_attributes(bytes, index, attributes)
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
        deleted: &std::collections::BTreeSet<usize>,
        edits: AttributeEdits,
        out: &mut dyn Write,
    ) -> Result<()> {
        let mut updated = tempfile::tempfile()?;
        self.forks
            .write(&self.plain, changes, additions, deleted, &mut updated)?;
        for (at, record) in self.forks.catalog_patches(&self.plain, edits)? {
            updated.seek(SeekFrom::Start(at as u64))?;
            updated.write_all(&record)?;
        }
        updated.rewind()?;
        self.encode(bytes, &mut updated, out)
    }
    fn member(&self, _: &[u8], i: usize, limit: u64) -> Result<MemberData> {
        match self.forks.member(&self.plain, i, limit)? {
            MemberData::Range(r) if r.len() as u64 <= limit => {
                Ok(MemberData::Owned(self.plain[r].to_vec()))
            }
            _ => Err(limit_error("decoded volume fork")),
        }
    }
    fn write(
        &self,
        bytes: &[u8],
        changes: &BTreeMap<usize, Payload<'_>>,
        additions: &[(String, Vec<u8>)],
        _deleted: &std::collections::BTreeSet<usize>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let mut updated = tempfile::tempfile()?;
        self.forks
            .write(&self.plain, changes, additions, _deleted, &mut updated)?;
        updated.rewind()?;
        self.encode(bytes, &mut updated, out)
    }
}

impl Volume {
    // Keep the stored form of everything `updated` leaves unchanged.
    fn encode(&self, bytes: &[u8], updated: &mut std::fs::File, out: &mut dyn Write) -> Result<()> {
        match &self.image {
            Image::Udif(u) => u.write(bytes, &self.plain, updated, out),
            #[cfg(feature = "lisa")]
            Image::Dart(d) => d.write(bytes, &self.plain, updated, out),
        }
    }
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
        use std::io::{Read, copy};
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
}
