use super::*;
use crate::edit::{budget::Budget, fixed::FixedEditor};

pub(crate) fn open(bytes: &[u8], budget: &mut Budget) -> Result<FixedEditor> {
    let image = parse(bytes).ok_or_else(|| Error::invalid_format("invalid NRG layout"))?;
    let deny = || Error::unsupported("NRG track or metadata layout is not editable");
    if !consistent(&image.tracks) {
        return Err(deny());
    }
    let footer = if bytes.len() >= 12 && &bytes[bytes.len() - 12..bytes.len() - 8] == b"NER5" {
        12
    } else {
        8
    };
    let mut chain = &bytes[image.data_end as usize..bytes.len() - footer];
    let mut saw_session = false;
    let mut saw_tracks = false;
    let mut cue = None;
    loop {
        let (hdr, rest) = chain.split_at_checked(8).ok_or_else(deny)?;
        let (body, next) = rest
            .split_at_checked(field(hdr, 4, 4) as usize)
            .ok_or_else(deny)?;
        let tag = &hdr[..4];
        if matches!(tag, b"DAOX" | b"DAOI" | b"ETN2" | b"ETNF" | b"TINF")
            && core::mem::replace(&mut saw_tracks, true)
        {
            return Err(deny());
        }
        let valid = match tag {
            b"END!" => {
                if !body.is_empty() || !next.is_empty() {
                    return Err(deny());
                }
                break;
            }
            b"DAOX" | b"DAOI" => {
                let stride = if tag == b"DAOX" { 42 } else { 30 };
                body.len() == DAO_HEADER + stride * image.tracks.len()
                    && field(body, 0, 4) == body.len() as u64
                    && body[20] == 1
                    && usize::from(body[21]) == image.tracks.len()
            }
            b"ETN2" => body.len() % 32 == 0,
            b"ETNF" => body.len() % 20 == 0,
            b"TINF" => body.len() % 12 == 0,
            b"SINF" => {
                !core::mem::replace(&mut saw_session, true)
                    && body.len() == 4
                    && field(body, 0, 4) == image.tracks.len() as u64
            }
            b"CUES" | b"CUEX" => cue.replace((tag == b"CUEX", body)).is_none(),
            b"MTYP" | b"MEDI" => body.len() == 4,
            b"CDTX" => body.len() % 18 == 0,
            b"TOCT" => body.len() == 2,
            _ => false,
        };
        if !valid {
            return Err(deny());
        }
        chain = next;
    }
    if let Some((extended, positions)) = cue {
        validate_cue(extended, positions, &image.tracks).ok_or_else(deny)?;
    }
    budget.check_members(image.tracks.len())?;
    let mut editor = FixedEditor::new(0);
    for (i, track) in image.tracks.iter().enumerate() {
        let e = extent(track, image.data_end).map_err(|_| deny())?;
        let end = track.end.ok_or_else(deny)?;
        let sector = e.sector_size as u64;
        if end > image.data_end
            || (end - e.start) % sector != 0
            || (e.start - track.first) % sector != 0
            || mode(track.mode).is_none_or(|(_, implied)| implied != e.sector_size)
        {
            return Err(deny());
        }
        let number = u8::try_from(i + 1).map_err(|_| deny())?;
        let tags = image.text.tags(number);
        let name = entry_name(number, e.kind, tags.as_ref());
        let range = e.start as usize..end as usize;
        if e.sector_size == e.kind.output_per_sector() {
            if e.kind == Kind::Audio {
                editor.push_wave(name, range, wav::trailer(tags.as_ref()), budget)?;
            } else {
                editor.push(name, range, budget)?;
            }
        } else {
            editor.push_unsupported(name, budget)?;
        }
    }
    Ok(editor)
}

// Some consumers locate tracks using the cue index instead of the DAO offsets.
fn validate_cue(extended: bool, bytes: &[u8], tracks: &[Declared]) -> Option<()> {
    let entries = bytes.chunks_exact(8);
    if !entries.remainder().is_empty() {
        return None;
    }
    let mut entries = entries.peekable();
    let position = |row: &[u8], track, index, audio| {
        if row[1] != track || row[2] != index || (row[0] & 0x40 == 0) != audio {
            return None;
        }
        if extended {
            Some(i64::from(i32::from_be_bytes(row[4..].try_into().ok()?)))
        } else {
            let bcd = |b: u8| {
                (b >> 4 < 10 && b & 15 < 10).then_some(i64::from(b >> 4) * 10 + i64::from(b & 15))
            };
            let (m, s, f) = (bcd(row[5])?, bcd(row[6])?, bcd(row[7])?);
            (s < 60 && f < 75).then_some((m * 60 + s) * 75 + f - 150)
        }
    };
    let audio = |track: &Declared| Some(mode(track.mode)?.0 == Kind::Audio);
    let mut frame = position(entries.next()?, 0, 0, audio(tracks.first()?)?)?;
    let mut previous_end = 0;
    for (i, track) in tracks.iter().enumerate() {
        let sector = i64::try_from(track.sector_size?).ok()?;
        if sector == 0 || previous_end != track.first {
            return None;
        }
        previous_end = track.end?;
        let n = u8::try_from(i + 1).ok()?;
        let bcd = ((n / 10) << 4) | (n % 10);
        if entries.peek().is_some_and(|row| row[2] == 0)
            && position(entries.next()?, bcd, 0, audio(track)?)? != frame
        {
            return None;
        }
        frame = frame.checked_add(i64::try_from(track.start - track.first).ok()? / sector)?;
        if (i == 0 && frame != 0) || position(entries.next()?, bcd, 1, audio(track)?)? != frame {
            return None;
        }
        frame = frame.checked_add(i64::try_from(track.end? - track.start).ok()? / sector)?;
    }
    (position(entries.next()?, 0xaa, 1, audio(tracks.last()?)?)? == frame
        && entries.next().is_none())
    .then_some(())
}
