use super::*;
use crate::edit::{budget::Budget, fixed::FixedEditor};

pub(crate) struct CueLayout {
    sheet: Sheet,
}

impl CueLayout {
    pub(crate) fn parse(bytes: &[u8]) -> Result<Self> {
        let unicode = bytes.starts_with(&[0xff, 0xfe])
            || bytes.starts_with(&[0xfe, 0xff])
            || bytes.starts_with(&[0xef, 0xbb, 0xbf]);
        let text = decode_text(bytes, false)
            .ok_or_else(|| invalid("unsupported sheet encoding or text"))?;
        // The read path can recover skipped commands and search for renamed siblings.
        // The write path requires one unambiguous literal BINARY file.
        let mut file_count = 0;
        let mut mark_count = 0;
        for (key, args) in commands(&text) {
            if key.eq_ignore_ascii_case("FILE") {
                file_count += 1;
                let (file, kind) = if let Some(quoted) = args.strip_prefix('"') {
                    quoted
                        .split_once('"')
                        .map(|(f, t)| (f, t.trim_matches(is_blank)))
                } else {
                    let mut terms = words(args);
                    terms
                        .next()
                        .zip(terms.next())
                        .filter(|_| terms.next().is_none())
                }
                .ok_or_else(|| invalid("invalid FILE command"))?;
                if !kind.eq_ignore_ascii_case("BINARY")
                    || file.is_empty()
                    || file.contains('"')
                    || (!unicode && !file.is_ascii())
                {
                    return Err(invalid(
                        "only unambiguous BINARY track filenames can be edited",
                    ));
                }
            } else if key.eq_ignore_ascii_case("INDEX") {
                mark_count += 1;
                let items: Vec<_> = words(args).take(3).collect();
                if items.len() != 2
                    || !matches!(items[0], "00" | "01")
                    || time_frames(items[1]).is_none()
                {
                    return Err(invalid("unsupported INDEX command"));
                }
            } else if key.eq_ignore_ascii_case("TRACK") {
                if words(args).count() != 2 {
                    return Err(invalid("invalid TRACK command"));
                }
            } else if ![
                "REM",
                "TITLE",
                "PERFORMER",
                "SONGWRITER",
                "COMPOSER",
                "ARRANGER",
                "MESSAGE",
                "GENRE",
                "PREGAP",
                "POSTGAP",
                "FLAGS",
                "ISRC",
                "CATALOG",
            ]
            .iter()
            .any(|c| key.eq_ignore_ascii_case(c))
            {
                return Err(invalid("unsupported CUE command"));
            }
        }
        let sheet = parse(&text)?;
        if file_count != 1
            || sheet.files.len() != 1
            || sheet.files[0].marks.len() != mark_count
            || !usable_component(&sheet.files[0].name)
            || crate::sanitize_path_component(&sheet.files[0].name) != sheet.files[0].name
            || sheet
                .tracks
                .iter()
                .any(|t| !t.has_index1 || !matches!(t.mode, Mode::Cooked | Mode::Audio))
        {
            return Err(invalid(
                "editing requires one local BINARY file with cooked data or audio tracks",
            ));
        }
        Ok(Self { sheet })
    }
    pub(crate) fn file(&self) -> &str {
        &self.sheet.files[0].name
    }
    pub(crate) fn editor(&self, size: usize, budget: &mut Budget) -> Result<FixedEditor> {
        let spans = spans(&self.sheet.files[0].marks)
            .ok_or_else(|| invalid("ambiguous track boundaries"))?;
        let tracks = &self.sheet.tracks;
        let positions = layout(&spans, tracks, size);
        if positions.len() != tracks.len() {
            return Err(invalid("missing track boundaries"));
        }
        let mut editor = FixedEditor::new(0);
        for (i, pos) in positions {
            let e = pos.map_err(|s| invalid(&s))?;
            let mode = tracks[i].mode;
            let mode_size = mode
                .sector_size()
                .ok_or_else(|| invalid("unsupported track size"))?;
            let end = e
                .start
                .checked_add(
                    e.sectors
                        .checked_mul(mode_size)
                        .ok_or_else(|| invalid("track size overflow"))?,
                )
                .ok_or_else(|| invalid("track end overflow"))?;
            if end > size || (i + 1 == tracks.len() && end != size) {
                return Err(invalid("track file has a partial sector"));
            }
            let number = tracks[i].number;
            if mode.is_audio() {
                let tags = self.sheet.text.tags(number);
                editor.push_wave(
                    entry_name(number, mode, tags.as_ref()),
                    e.start..end,
                    wav::trailer(tags.as_ref()),
                    budget,
                )?;
            } else {
                editor.push(entry_name(number, mode, None), e.start..end, budget)?;
            }
        }
        Ok(editor)
    }
}
