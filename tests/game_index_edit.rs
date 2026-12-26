//! Verify game archive directory layouts independently of the corresponding loaders.
#![cfg(all(feature = "edit", feature = "game"))]
use unretro::{EditErrorKind, Error, Loader};

fn wad(rows: &[(&[u8], &[u8])]) -> Vec<u8> {
    let mut bytes = b"PWAD".to_vec();
    bytes.extend((rows.len() as u32).to_le_bytes());
    bytes.extend([0; 4]);
    let mut table = Vec::new();
    for (name, data) in rows {
        // Marker offsets have no meaning. Some real tools leave out-of-range values.
        let at = if data.is_empty() {
            u32::MAX
        } else {
            bytes.len() as u32
        };
        table.extend(at.to_le_bytes());
        table.extend((data.len() as u32).to_le_bytes());
        let mut field = [0; 8];
        field[..name.len()].copy_from_slice(name);
        table.extend(field);
        bytes.extend_from_slice(data);
    }
    let at = bytes.len() as u32;
    bytes[8..12].copy_from_slice(&at.to_le_bytes());
    bytes.extend(table);
    bytes
}

fn le(b: &[u8]) -> usize {
    u32::from_le_bytes(b.try_into().unwrap()) as usize
}
fn be(b: &[u8]) -> usize {
    u32::from_be_bytes(b.try_into().unwrap()) as usize
}

#[test]
fn wad_edits_unique_lumps_and_preserves_markers_duplicates_and_names() {
    let bytes = wad(&[
        (b"MAP01", b""),
        (b"THINGS", b"a"),
        (b"map02", b""),
        (b"things", b"b"),
        (b"MUSIC", b"original"),
        (b"A/B", b"opaque"),
    ]);
    let mut tx = Loader::from_bytes(bytes, "levels.wad").edit().unwrap();
    assert!(
        matches!(tx.replace("THINGS",[]), Err(Error::Edit(e)) if e.kind==EditErrorKind::Ambiguous)
    );
    assert!(tx.replace("MAP01", b"bad").is_err());
    assert!(tx.add("A_B", []).is_err());
    assert!(tx.add("folder/x", []).is_err());
    tx.replace("music", b"updated").unwrap();
    tx.add("bonus", b"new").unwrap();
    let out = tx.commit_bytes().unwrap();
    assert_eq!(&out[..4], b"PWAD");
    assert_eq!(le(&out[4..8]), 7);
    let rows = out[le(&out[8..12])..].chunks_exact(16).collect::<Vec<_>>();
    for (i, (name, data)) in [
        (b"MAP01".as_slice(), b"".as_slice()),
        (b"THINGS", b"a"),
        (b"map02", b""),
        (b"things", b"b"),
        (b"MUSIC", b"updated"),
        (b"A/B", b"opaque"),
        (b"BONUS", b"new"),
    ]
    .into_iter()
    .enumerate()
    {
        let row = rows[i];
        let offset = le(&row[..4]);
        let n = le(&row[4..8]);
        assert_eq!(row[8..].split(|b| *b == 0).next().unwrap(), name);
        if n == 0 {
            assert_eq!(offset, u32::MAX as usize);
        } else {
            assert_eq!(&out[offset..offset + n], data);
        }
    }
    assert!(Loader::from_bytes(out, "levels.wad").edit().is_ok());
}

fn bundle(lb23: bool, tracks: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = if lb23 { b"LB23" } else { b"LB83" }.to_vec();
    out.extend([0; 4]);
    out.extend((tracks.len() as u32).to_be_bytes());
    let mut directory = Vec::new();
    for (name, payload) in tracks {
        if lb23 {
            let mut field = [0; 24];
            field[..name.len()].copy_from_slice(name.as_bytes());
            directory.extend(field);
        } else {
            let (stem, extension) = name.split_once('.').unwrap();
            let mut field = [0; 12];
            field[..stem.len()].copy_from_slice(stem.as_bytes());
            field[8..8 + extension.len()].copy_from_slice(extension.as_bytes());
            directory.extend(field);
        }
        directory.extend((out.len() as u32).to_be_bytes());
        directory.extend((payload.len() as u32).to_be_bytes());
        out.extend_from_slice(payload);
    }
    let at = out.len() as u32;
    out[4..8].copy_from_slice(&at.to_be_bytes());
    out.extend(directory);
    out
}

#[test]
fn lb83_and_lb23_replace_raw_sound_keep_other_tracks_and_ids() {
    for lb23 in [false, true] {
        let bytes = bundle(
            lb23,
            &[
                ("OLD.IMX", b"iMUSabc"),
                ("VOICE.IMX", b"COMPencoded"),
                ("NEW.IMX", b"iMUSold"),
            ],
        );
        let mut tx = Loader::from_bytes(bytes.clone(), "audio.bun")
            .edit()
            .unwrap();
        assert!(tx.replace("voice.imx", b"iMUSnew").is_err());
        assert!(tx.replace("old.imx", b"COMPmalformed").is_err());
        assert!(tx.add("fourth.imx", b"malformed").is_err());
        tx.replace("old.imx", b"iMUSlongertrack").unwrap();
        tx.replace("new.imx", b"iMUSnew").unwrap();
        let out = tx.commit_bytes().unwrap();
        assert_eq!(be(&out[8..12]), 3);
        let stride = if lb23 { 32 } else { 20 };
        for (i, expected) in [b"iMUSlongertrack".as_slice(), b"COMPencoded", b"iMUSnew"]
            .into_iter()
            .enumerate()
        {
            let name_len = stride - 8;
            let row = be(&out[4..8]) + i * stride;
            let old = be(&bytes[4..8]) + i * stride;
            assert_eq!(&out[row..row + name_len], &bytes[old..old + name_len]);
            let offset = be(&out[row + name_len..row + name_len + 4]);
            let size = be(&out[row + name_len + 4..row + stride]);
            assert_eq!(&out[offset..offset + size], expected);
        }
        assert!(Loader::from_bytes(out, "audio.bun").edit().is_ok());
    }
}

#[test]
#[ignore = "inventory of compression methods accepted by the game archive editor"]
fn audit_imuse_block_codecs() {
    use unretro::{EntryType, VisitAction};
    for codec in 0u32..=3 {
        let mut literals = *b"iMUS";
        if codec > 1 {
            for start in 1..codec as usize {
                for i in (start..literals.len()).rev() {
                    literals[i] = literals[i].wrapping_sub(literals[i - 1]);
                }
            }
        }
        let packed = if codec == 0 {
            literals.to_vec()
        } else {
            // Four literal tokens followed by the long-match end marker.
            [&[0x2f, 0][..], &literals, &[0, 0, 0]].concat()
        };
        let mut track = b"COMP".to_vec();
        for field in [1u32, 0, 4, 32, packed.len() as u32, codec, 0] {
            track.extend(field.to_be_bytes());
        }
        track.extend(packed);
        for lb23 in [false, true] {
            let source = bundle(lb23, &[("TRACK.IMX", &track)]);
            let read = |bytes| {
                let mut tracks = Vec::new();
                Loader::from_bytes(bytes, "test.bun")
                    .visit(EntryType::Leaves, |e| {
                        tracks.push(e.data.to_vec());
                        Ok(VisitAction::Handled)
                    })
                    .unwrap();
                tracks
            };
            assert_eq!(read(source.clone()), [b"iMUS"]);
            let mut tx = Loader::from_bytes(source, "test.bun").edit().unwrap();
            let format = if lb23 { "LB23" } else { "LB83" };
            tx.replace("TRACK.IMX", b"iMUSnew").unwrap();
            let output = tx.commit_bytes().unwrap();
            assert_eq!(read(output.clone()), [b"iMUSnew"]);
            // Resolve the first track through the directory, including after relocation.
            let row = be(&output[4..8]) + if lb23 { 24 } else { 12 };
            let offset = be(&output[row..row + 4]);
            let retained = output.get(offset..offset + 4) == Some(b"COMP")
                && output.get(offset + 24..offset + 28) == Some(&codec.to_be_bytes());
            assert!(retained);
            assert_eq!(be(&output[offset + 12..offset + 16]), 7);
            let block = offset + be(&output[offset + 16..offset + 20]);
            let length = be(&output[offset + 20..offset + 24]);
            // Seven literal bytes, transformed independently, and the end token.
            let literal = match codec {
                0 | 1 => *b"iMUSnew",
                2 => [105, 228, 8, 254, 27, 247, 18],
                3 => [105, 228, 36, 246, 29, 220, 27],
                _ => unreachable!(),
            };
            if codec == 0 {
                assert_eq!(&output[block..block + length], &literal);
            } else {
                assert_eq!(length, 12);
                assert_eq!(&output[block..block + 2], &[0x7f, 1]);
                assert_eq!(&output[block + 2..block + 9], &literal);
                assert_eq!(output[block + 11], 0);
            }
            println!("iMUSE {format} codec {codec}: retained");
        }
    }
}

#[test]
fn bundle_add_replace_delete_in_one_commit() {
    for long_names in [false, true] {
        let bytes = bundle(
            long_names,
            &[("TRACK.IMX", b"iMUSold"), ("DEL.IMX", b"COMPopaque")],
        );
        let mut tx = Loader::from_bytes(bytes, "bundle.bun").edit().unwrap();
        tx.replace("TRACK.IMX", b"iMUSnew").unwrap();
        tx.delete("DEL.IMX").unwrap();
        if !long_names {
            assert!(tx.add("BAD.LONG", b"iMUS").is_err());
        }
        tx.add("ADD.IMX", b"iMUSbonus").unwrap();
        let output = tx.commit_bytes().unwrap();
        assert_eq!(be(&output[8..12]), 2);
        let tx = Loader::from_bytes(output, "bundle.bun").edit().unwrap();
        assert_eq!(tx.read("TRACK.IMX").unwrap(), b"iMUSnew");
        assert_eq!(tx.read("ADD.IMX").unwrap(), b"iMUSbonus");
        assert!(tx.read("DEL.IMX").is_err());
    }
}

#[test]
fn deleting_the_final_wad_marker_leaves_a_writable_empty_directory() {
    let bytes = wad(&[(b"MARKER", b"")]);
    let mut tx = Loader::from_bytes(bytes, "levels.wad").edit().unwrap();
    assert!(tx.read("marker").unwrap().is_empty());
    tx.delete("marker").unwrap();
    let out = tx.commit_bytes().unwrap();
    assert_eq!(le(&out[4..8]), 0);
    let mut tx = Loader::from_bytes(out, "levels.wad").edit().unwrap();
    tx.add("lump", b"new").unwrap();
    let tx = Loader::from_bytes(tx.commit_bytes().unwrap(), "levels.wad")
        .edit()
        .unwrap();
    assert_eq!(tx.read("LUMP").unwrap(), b"new");
}

fn stored_comp(chunks: &[&[u8]]) -> Vec<u8> {
    let mut result = b"COMP".to_vec();
    result.extend((chunks.len() as u32).to_be_bytes());
    result.extend([0; 4]);
    result.extend((chunks.last().unwrap().len() as u32).to_be_bytes());
    let mut pos = 16 + chunks.len() * 16;
    for chunk in chunks {
        result.extend((pos as u32).to_be_bytes());
        result.extend((chunk.len() as u32).to_be_bytes());
        result.extend([0; 8]);
        pos += chunk.len();
    }
    for chunk in chunks {
        result.extend(*chunk);
    }
    result
}

#[test]
fn shared_imuse_track_tables_consume_one_bundle_scan_budget() {
    let track = stored_comp(&[b"iMUS", b"a", b"b", b"c", b"d", b"e"]);
    let mut bytes = bundle(false, &[("A.IMX", &track), ("B.IMX", b""), ("C.IMX", b"")]);
    let directory = be(&bytes[4..8]);
    let (first, others) = bytes[directory..].split_at_mut(20);
    for row in others.chunks_exact_mut(20) {
        row[12..].copy_from_slice(&first[12..]);
    }
    let err = Loader::from_bytes(bytes, "sounds.bun")
        .edit()
        .err()
        .unwrap();
    assert!(err.to_string().contains("block tables exceed"), "{err}");
}

#[test]
fn imuse_comp_tracks_share_the_remaining_encoded_output_limit() {
    let comp = stored_comp(&[b"iMUSa", b"b"]);
    let raw = b"iMUSunchanged";
    let added = b"iMUSadditional track";
    let bundle = bundle(
        false,
        &[("A.IMX", &comp), ("B.IMX", &comp), ("RAW.IMX", raw)],
    );
    let mut first = vec![3; 131_072];
    first[..4].copy_from_slice(b"iMUS");
    let second = b"iMUS";
    let edit = |limit| {
        let mut tx = Loader::from_bytes(bundle.clone(), "sounds.bun").edit_with_limits({
            let mut limits = unretro::EditLimits::default();
            limits.max_output_bytes = limit;
            limits
        })?;
        tx.replace("A.IMX", first.clone())?;
        tx.replace("B.IMX", second.as_slice())?;
        tx.add("NEW.IMX", added.as_slice())?;
        tx.commit_bytes()
    };
    let encoded = edit(u64::MAX).unwrap();
    // Emulate random access by block index, independently of sequential decoding.
    let comp = &encoded[12..];
    let count = be(&comp[4..8]);
    assert_eq!((count - 1) * 8192 + be(&comp[12..16]), first.len());
    for (i, expected) in first.chunks(8192).enumerate() {
        let row = &comp[16 + i * 16..];
        let offset = be(&row[..4]);
        assert_eq!(be(&row[4..8]), expected.len());
        assert_eq!(&comp[offset..offset + expected.len()], expected);
    }
    assert_eq!(edit(encoded.len() as u64).unwrap(), encoded);
    assert!(
        matches!(edit(encoded.len() as u64 - 1), Err(Error::Edit(err)) if err.kind == EditErrorKind::ResourceLimit)
    );
    let reopened = Loader::from_bytes(encoded, "sounds.bun").edit().unwrap();
    assert_eq!(reopened.read("A.IMX").unwrap(), first);
    assert_eq!(reopened.read("B.IMX").unwrap(), second);
    assert_eq!(reopened.read("RAW.IMX").unwrap(), raw);
    assert_eq!(reopened.read("NEW.IMX").unwrap(), added);
}

#[test]
fn nested_imuse_output_limit_includes_previously_encoded_siblings() {
    let comp = stored_comp(&[b"iMUSabc"]);
    let sounds = bundle(false, &[("SND.IMX", &comp)]);
    let first = wad(&[(b"DATA", b"a")]);
    let parent = wad(&[(b"FIRST", &first), (b"SOUNDS", &sounds)]);
    let limit = (first.len() + sounds.len() - 1) as u64;
    let mut tx = Loader::from_bytes(parent, "levels.wad")
        .edit_with_limits({
            let mut limits = unretro::EditLimits::default();
            limits.max_output_bytes = limit;
            limits
        })
        .unwrap();
    tx.container("FIRST")
        .unwrap()
        .replace("DATA", b"b")
        .unwrap();
    tx.container("SOUNDS")
        .unwrap()
        .replace("SND.IMX", b"iMUSxyz")
        .unwrap();
    let err = tx.commit_bytes().unwrap_err();
    assert!(
        matches!(&err, Error::Edit(e) if e.kind == EditErrorKind::ResourceLimit && e.path.eq_ignore_ascii_case("SOUNDS")),
        "{err:?}"
    );
}

#[test]
fn imuse_compressed_blocks_cross_control_words_and_expand_independently() {
    for codec in 1..=3u32 {
        let mut packed = stored_comp(&[b"iMUS"]);
        packed[20..24].copy_from_slice(&9u32.to_be_bytes());
        packed[24..28].copy_from_slice(&codec.to_be_bytes());
        let mut literals = *b"iMUS";
        for pass in 1..codec as usize {
            for i in (pass..literals.len()).rev() {
                literals[i] = literals[i].wrapping_sub(literals[i - 1]);
            }
        }
        packed.truncate(32);
        packed.extend([0x2f, 0]);
        packed.extend(literals);
        packed.extend([0; 3]);
        let mut data = b"iMUS".to_vec();
        data.extend((0..20000).map(|i| (i % 137) as u8));
        let mut tx = Loader::from_bytes(bundle(false, &[("S.IMX", &packed)]), "sounds.bun")
            .edit()
            .unwrap();
        tx.replace("s.imx", data.clone()).unwrap();
        let out = tx.commit_bytes().unwrap();
        let comp = &out[12..];
        assert_eq!(be(&comp[4..8]), 3);
        assert_eq!(be(&comp[12..16]), data.len() - 2 * 8192);
        for i in 0..3 {
            let row = &comp[16 + i * 16..];
            assert_eq!(be(&row[8..12]), codec as usize);
        }
        assert_eq!(
            Loader::from_bytes(out, "sounds.bun")
                .edit()
                .unwrap()
                .read("s.imx")
                .unwrap(),
            data
        );
    }
}
