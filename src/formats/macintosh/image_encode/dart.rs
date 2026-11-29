use std::io;

const DART_CHUNK: usize = 20960;

/// Returns the signed table entry and stored bytes for one data-and-tags chunk.
pub(crate) fn dart_chunk(kind: u8, plain: &[u8]) -> io::Result<(i16, Vec<u8>)> {
    if plain.len() != DART_CHUNK {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid DART chunk size",
        ));
    }
    let packed = match kind {
        0 => dart_rle(plain),
        // DART and LH1 differ in their initial dictionaries. This encoder
        // only references bytes already present in the current chunk.
        1 => crate::formats::common::lzh_encode::pack(b"-lh1-", plain)?,
        2 => return Ok((-1, plain.to_vec())),
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "unknown DART compression",
            ));
        }
    };
    if packed.len() > DART_CHUNK {
        return Ok((-1, plain.to_vec()));
    }
    let units = if kind == 0 {
        packed.len() / 2
    } else {
        packed.len()
    };
    Ok((units as i16, packed))
}

fn dart_literals(out: &mut Vec<u8>, bytes: &[u8]) {
    if !bytes.is_empty() {
        out.extend_from_slice(&((bytes.len() / 2) as i16).to_be_bytes());
        out.extend_from_slice(bytes);
    }
}

fn dart_rle(plain: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut pos = 0;
    let mut literals = 0;
    while pos < plain.len() {
        let word = &plain[pos..pos + 2];
        let mut end = pos + 2;
        while end < plain.len() && &plain[end..end + 2] == word {
            end += 2;
        }
        let count = ((end - pos) / 2) as i16;
        if count >= 3 || (count == 2 && pos == literals) {
            dart_literals(&mut out, &plain[literals..pos]);
            out.extend_from_slice(&(-count).to_be_bytes());
            out.extend_from_slice(word);
            literals = end;
        }
        pos = end;
    }
    dart_literals(&mut out, &plain[literals..]);
    out
}
