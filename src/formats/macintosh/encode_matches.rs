//! Bounded sliding-window match search used by Macintosh format encoders.

#[derive(Clone, Copy)]
pub(crate) enum Item {
    Literal(u8),
    Match { length: usize, distance: usize },
}

pub(crate) fn lz_items(plain: &[u8], window: usize, max_match: usize, mut emit: impl FnMut(Item)) {
    let slots = plain.len().min(window).next_power_of_two();
    let mut head = vec![usize::MAX; slots];
    let mut previous = vec![usize::MAX; slots];
    let hash = |pos: usize| {
        let key = u32::from_be_bytes([0, plain[pos], plain[pos + 1], plain[pos + 2]]);
        (key.wrapping_mul(0x9e37_79b1) >> 16) as usize & (slots - 1)
    };
    let mut pos = 0;
    while pos < plain.len() {
        let limit = (plain.len() - pos).min(max_match);
        let mut length = 0;
        let mut distance = 0;
        if limit >= 3 {
            let mut candidate = head[hash(pos)];
            for _ in 0..16 {
                if candidate == usize::MAX || pos - candidate > window {
                    break;
                }
                if plain[candidate..candidate + 3] == plain[pos..pos + 3] {
                    let mut n = 3;
                    while n < limit && plain[candidate + n] == plain[pos + n] {
                        n += 1;
                    }
                    if n > length {
                        length = n;
                        distance = pos - candidate;
                    }
                    if n == limit {
                        break;
                    }
                }
                candidate = previous[candidate & (slots - 1)];
            }
        }
        let step = if length == 0 {
            emit(Item::Literal(plain[pos]));
            1
        } else {
            emit(Item::Match { length, distance });
            length
        };
        for p in pos..(pos + step).min(plain.len().saturating_sub(2)) {
            let key = hash(p);
            previous[p & (slots - 1)] = head[key];
            head[key] = p;
        }
        pos += step;
    }
}
