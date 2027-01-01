// Where the image of a DOS or Windows program ends in its file. An archive
// joined to the program follows there.

const MAX_SECTIONS: usize = 96;

fn le16(data: &[u8], at: usize) -> Option<usize> {
    let bytes = data.get(at..)?.first_chunk()?;
    Some(usize::from(u16::from_le_bytes(*bytes)))
}

fn le32(data: &[u8], at: usize) -> Option<usize> {
    let bytes = data.get(at..)?.first_chunk()?;
    usize::try_from(u32::from_le_bytes(*bytes)).ok()
}

// End of the load image of an MZ program, if the input goes on behind it.
pub(crate) fn mz_image_end(data: &[u8]) -> Option<usize> {
    if !data.starts_with(b"MZ") && !data.starts_with(b"ZM") {
        return None;
    }
    let pages = le16(data, 4)?;
    let end = match le16(data, 2)? {
        0 => pages * 512,
        last @ 1..=511 => pages.checked_sub(1)? * 512 + last,
        _ => return None,
    };
    (end >= 28 && end < data.len()).then_some(end)
}

// Whether a ZIP or 7z archive starts in `data`, which then owns what follows:
// its stored members can look like the archive of the program.
#[cfg(feature = "dos")]
pub(crate) fn starts_other_archive(data: &[u8]) -> bool {
    data.windows(6)
        .any(|bytes| bytes.starts_with(b"PK\x03\x04") || bytes == b"7z\xBC\xAF\x27\x1C")
}

// `mz_image_end` for a Windows program (NE or PE), whose MZ image is only a stub.
pub(crate) fn windows_image_end(data: &[u8]) -> Option<usize> {
    if !data.starts_with(b"MZ") {
        return None;
    }
    let at = le32(data, 60)?;
    let header = data.get(at..)?;
    let end = if header.starts_with(b"PE\0\0") {
        pe_end(data, header)?
    } else if header.starts_with(b"NE") {
        ne_end(data, at)?
    } else {
        return None;
    };
    (end < data.len()).then_some(end)
}

// Sections that claim to start behind the end of the file are passed over: the
// Windows self-extractors of ARJ keep a marker in the offset of an unused one.
// A program that is itself cut off has nothing behind it.
fn pe_end(data: &[u8], header: &[u8]) -> Option<usize> {
    let sections = le16(header, 6).filter(|&count| count <= MAX_SECTIONS)?;
    let table = header.get(24 + le16(header, 20)?..)?;
    let end = table
        .chunks_exact(40)
        .take(sections)
        .filter_map(|section| {
            let size = le32(section, 16).filter(|&size| size > 0)?;
            let start = le32(section, 20).filter(|&start| (1..data.len()).contains(&start))?;
            Some(start.saturating_add(size))
        })
        .max()?;
    (end <= data.len()).then_some(end)
}

// The furthest end of the segments with their relocations, the resources and
// the table of non-resident names.
fn ne_end(data: &[u8], at: usize) -> Option<usize> {
    let header = data.get(at..)?;
    let mut last = 0;
    let mut cover = |start: usize, len: usize| {
        if let Some(end) = start.checked_add(len).filter(|&end| end <= data.len()) {
            last = last.max(end);
        }
    };

    let shift = match le16(header, 50)? {
        0 => 9,
        shift => u32::try_from(shift).ok().filter(|&shift| shift < 16)?,
    };
    let segments = header.get(le16(header, 34)?..)?;
    for segment in segments.chunks_exact(8).take(le16(header, 28)?) {
        let start = le16(segment, 0)? << shift;
        if start == 0 {
            continue;
        }
        let len = match le16(segment, 2)? {
            0 => 0x1_0000,
            len => len,
        };
        cover(start, len);
        if le16(segment, 4)? & 0x0100 != 0 {
            if let Some(count) = start.checked_add(len).and_then(|end| le16(data, end)) {
                cover(start, len + 2 + count * 8);
            }
        }
    }

    // The resource table ends where the table of resident names starts.
    let (start, end) = (le16(header, 36)?, le16(header, 38)?);
    if start < end {
        let table = header.get(start..end)?;
        let shift = u32::try_from(le16(table, 0)?)
            .ok()
            .filter(|&shift| shift < 16)?;
        let mut at = 2;
        while let (Some(1..), Some(count)) = (le16(table, at), le16(table, at + 2)) {
            at += 8;
            let Some(resources) = table.get(at..at + count * 12) else {
                break;
            };
            for resource in resources.chunks_exact(12) {
                cover(le16(resource, 0)? << shift, le16(resource, 2)? << shift);
            }
            at += count * 12;
        }
    }

    cover(le32(header, 44)?, le16(header, 32)?);
    (last > 0).then_some(last)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::compat::{Vec, vec};

    pub(crate) fn put(data: &mut [u8], at: usize, bytes: &[u8]) {
        data[at..at + bytes.len()].copy_from_slice(bytes);
    }

    // An MZ program whose image is `len` bytes.
    pub(crate) fn dos_program(len: usize) -> Vec<u8> {
        let mut program = vec![0x90; len];
        put(&mut program, 0, b"MZ");
        put(&mut program, 2, &((len % 512) as u16).to_le_bytes());
        put(&mut program, 4, &(len.div_ceil(512) as u16).to_le_bytes());
        program
    }

    // A Windows program whose two sections end at `len`, and a third one
    // that claims to lie far outside the file.
    pub(crate) fn pe_program(len: usize) -> Vec<u8> {
        let mut program = vec![0; len];
        put(&mut program, 0, &dos_program(64));
        put(&mut program, 60, &64u32.to_le_bytes());
        put(&mut program, 64, b"PE\0\0");
        put(&mut program, 70, &3u16.to_le_bytes());
        put(&mut program, 84, &224u16.to_le_bytes());
        for (i, (size, start)) in [(512, 512), (len - 1024, 1024), (512, 0x734A_5261)]
            .into_iter()
            .enumerate()
        {
            let section = 64 + 24 + 224 + i * 40;
            put(&mut program, section + 16, &(size as u32).to_le_bytes());
            put(&mut program, section + 20, &(start as u32).to_le_bytes());
        }
        program
    }

    // A 16-bit Windows program of one segment with one relocation, one
    // resource of 32 bytes and a table of names, in this order.
    pub(crate) fn ne_program() -> Vec<u8> {
        let mut program = vec![0; 0x400 + 0x35 + 10 + 0x31 + 32 + 7];
        put(&mut program, 0, &dos_program(64));
        put(&mut program, 60, &64u32.to_le_bytes());
        let header = 64;
        put(&mut program, header, b"NE");
        put(&mut program, header + 28, &1u16.to_le_bytes());
        put(&mut program, header + 32, &7u16.to_le_bytes());
        put(&mut program, header + 34, &64u16.to_le_bytes());
        put(&mut program, header + 36, &72u16.to_le_bytes());
        put(&mut program, header + 38, &96u16.to_le_bytes());
        put(&mut program, header + 44, &0x490u32.to_le_bytes());
        put(&mut program, header + 50, &4u16.to_le_bytes());
        for (i, word) in [0x40u16, 0x35, 0x0100, 0x35].into_iter().enumerate() {
            put(&mut program, header + 64 + i * 2, &word.to_le_bytes());
        }
        put(&mut program, 0x435, &1u16.to_le_bytes());
        // Shift 4; one type with one resource at 0x470; the end.
        for (i, word) in [4u16, 0x800A, 1, 0, 0, 0x47, 2].into_iter().enumerate() {
            put(&mut program, header + 72 + i * 2, &word.to_le_bytes());
        }
        program
    }

    #[test]
    fn dos_images() {
        for len in [512, 600, 1024] {
            let program = dos_program(len);
            assert_eq!(mz_image_end(&program), None);
            assert_eq!(mz_image_end(&[&program[..], b"x"].concat()), Some(len));
            assert_eq!(windows_image_end(&[&program[..], b"x"].concat()), None);
        }
        let mut bad = dos_program(600);
        bad.push(0);
        bad[3] = 2;
        assert_eq!(mz_image_end(&bad), None);
    }

    #[test]
    fn windows_images() {
        for program in [pe_program(2048), ne_program()] {
            assert_eq!(windows_image_end(&program), None);
            let joined = [&program[..], b"archive"].concat();
            assert_eq!(windows_image_end(&joined), Some(program.len()));
            for len in 0..joined.len() {
                assert!(windows_image_end(&joined[..len]).is_none_or(|end| end < len));
            }
        }
    }

    // Each part of an NE program can be the last one.
    #[test]
    fn the_last_part_of_a_16_bit_program() {
        let joined = [&ne_program()[..], b"archive"].concat();
        let mut nameless = joined.clone();
        put(&mut nameless, 64 + 44, &[0; 4]);
        assert_eq!(windows_image_end(&nameless), Some(0x490));
        // Without a resource table.
        put(&mut nameless, 64 + 36, &96u16.to_le_bytes());
        assert_eq!(windows_image_end(&nameless), Some(0x43F));
        // Without relocations.
        put(&mut nameless, 64 + 64 + 4, &[0; 2]);
        assert_eq!(windows_image_end(&nameless), Some(0x435));
    }
}
