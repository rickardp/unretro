// Method 3: Deflate with a six-bit number of distance codes (codecs.md 8).

use crate::compat::Vec;
use crate::formats::common::inflate::inflate_wide;

use super::CodecError;

const WINDOW_BITS: u8 = 15;

pub(super) fn decode(packed: &[u8], limit: usize, out: &mut Vec<u8>) -> Result<(), CodecError> {
    let (&window_bits, stream) = packed
        .split_first()
        .ok_or(CodecError::Corrupt("deflate: no data"))?;
    if window_bits != WINDOW_BITS {
        return Err(CodecError::Unsupported("deflate with another window size"));
    }
    let result = inflate_wide(stream, limit, out);
    if out.len() > limit {
        return Err(CodecError::Limit);
    }
    match result {
        Err(_) if out.len() < limit => Err(CodecError::Corrupt("deflate: damaged data")),
        _ => Ok(()),
    }
}

#[cfg(feature = "edit")]
pub(super) use encode::encode;

#[cfg(feature = "edit")]
mod encode {
    use super::super::super::bits::BitWriter;
    use super::WINDOW_BITS;
    use crate::formats::common::lzh_encode::Code;
    use crate::formats::macintosh::encode_matches::{Item, lz_items};

    const BLOCK_ITEMS: usize = 32 << 10;
    const END_OF_BLOCK: usize = 256;
    // The order in which the lengths of the code lengths' own code are sent.
    const LENGTH_ORDER: [usize; 19] = [
        16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
    ];

    // Symbol, extra bits and their number (RFC 1951, 3.2.5). Steps double in
    // width after every `1 << group_bits` symbols, from the second group on.
    fn slot(value: usize, group_bits: u32) -> (usize, usize, u32) {
        if value < 2 << group_bits {
            return (value, 0, 0);
        }
        let width = value.ilog2() - group_bits;
        let group = value >> width;
        let symbol = ((width as usize) << group_bits) + group;
        (symbol, value - (group << width), width)
    }

    // The same of an item, and of the distance if it is a match.
    type Coded = ((usize, usize, u32), Option<(usize, usize, u32)>);

    fn symbols(item: Item) -> Coded {
        match item {
            Item::Literal(byte) => ((byte.into(), 0, 0), None),
            Item::Match { length, distance } => {
                let (symbol, extra, width) = match length {
                    258 => (28, 0, 0),
                    _ => slot(length - 3, 2),
                };
                ((257 + symbol, extra, width), Some(slot(distance - 1, 1)))
            }
        }
    }

    struct Words(Code);

    impl Words {
        // Two words at least, as not every decoder takes a single one.
        fn new(counts: &mut [usize], limit: u8) -> Self {
            for at in 0..2 {
                if counts.iter().filter(|&&count| count != 0).count() < 2 {
                    counts[at] = counts[at].max(1);
                }
            }
            Self(Code::with_limit(counts, limit))
        }

        fn length(&self, symbol: usize) -> u8 {
            self.0.lengths.get(symbol).copied().unwrap_or(0)
        }

        fn send(&self, bits: &mut BitWriter, (symbol, extra, width): (usize, usize, u32)) {
            for shift in (0..self.length(symbol)).rev() {
                bits.bit((self.0.words[symbol] >> shift) as u32);
            }
            bits.number(extra as u64, width);
        }
    }

    // Symbols with extra bits that give the lengths of the two codes.
    fn describe(lengths: &[u8]) -> Vec<(usize, usize, u32)> {
        let mut fields = Vec::new();
        for run in lengths.chunk_by(|a, b| a == b) {
            let symbol = usize::from(run[0]);
            let mut left = run.len();
            if symbol != 0 {
                fields.push((symbol, 0, 0));
                left -= 1;
            }
            while left >= 3 {
                let (repeat, first, width, most) = match (symbol, left) {
                    (0, 11..) => (18, 11, 7, 138),
                    (0, _) => (17, 3, 3, 10),
                    _ => (16, 3, 2, 6),
                };
                let count = left.min(most);
                fields.push((repeat, count - first, width));
                left -= count;
            }
            fields.extend(core::iter::repeat_n((symbol, 0, 0), left));
        }
        fields
    }

    fn send_block(bits: &mut BitWriter, items: &[Item], last: bool) {
        let (mut items_seen, mut distances_seen) = ([0; 286], [0; 30]);
        items_seen[END_OF_BLOCK] = 1;
        for (item, distance) in items.iter().copied().map(symbols) {
            items_seen[item.0] += 1;
            if let Some(distance) = distance {
                distances_seen[distance.0] += 1;
            }
        }
        let codes = Words::new(&mut items_seen, 15);
        let distance_codes = Words::new(&mut distances_seen, 15);
        let fields = describe(&[&codes.0.lengths[..], &distance_codes.0.lengths].concat());
        let mut uses = [0; 19];
        fields.iter().for_each(|&(symbol, ..)| uses[symbol] += 1);
        let own = Words::new(&mut uses, 7);
        let sent = LENGTH_ORDER
            .iter()
            .rposition(|&symbol| own.length(symbol) != 0)
            .map_or(4, |at| (at + 1).max(4));

        bits.bit(last.into());
        bits.number(2, 2);
        bits.number(codes.0.lengths.len() as u64 - 257, 5);
        bits.number(distance_codes.0.lengths.len() as u64 - 1, 6);
        bits.number(sent as u64 - 4, 4);
        for &symbol in &LENGTH_ORDER[..sent] {
            bits.number(own.length(symbol).into(), 3);
        }
        for field in fields {
            own.send(bits, field);
        }
        for (item, distance) in items.iter().copied().map(symbols) {
            codes.send(bits, item);
            if let Some(distance) = distance {
                distance_codes.send(bits, distance);
            }
        }
        codes.send(bits, (END_OF_BLOCK, 0, 0));
    }

    // Appends `plain` as one stream. All blocks are dynamic, as no others were
    // seen.
    pub(in super::super) fn encode(plain: &[u8], out: &mut Vec<u8>) {
        out.push(WINDOW_BITS);
        let mut bits = BitWriter::default();
        let mut items = Vec::new();
        lz_items(plain, 1 << WINDOW_BITS, 258, |item| {
            if items.len() == BLOCK_ITEMS {
                send_block(&mut bits, &items, false);
                items.clear();
            }
            items.push(item);
        });
        send_block(&mut bits, &items, true);
        out.append(&mut bits.bytes);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(text: &str) -> Vec<u8> {
        text.as_bytes()
            .chunks(2)
            .map(|pair| u8::from_str_radix(core::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect()
    }

    fn decode(packed: &[u8], limit: usize) -> Result<Vec<u8>, CodecError> {
        let mut out = Vec::new();
        super::decode(packed, limit, &mut out).map(|()| out)
    }

    // codec-vectors.md, M1 to M3.
    #[test]
    fn vectors() {
        let dynamic = hex(
            "0f6591b22c044218f6ef293880cf3bb98c2b8a8e8edbe91d5224a1f34129a54d\
             d2362ebf9f10b3b90d87f5296cd3bb9e559f5e1778c7e17cbdcf2d2f3dbb3e6c\
             d26e312bd172593d3e266eac2c86892f1afc48ba253df65d8b6d6124b71221c9\
             72a4a85cd44b2ec4586f7602c004ea1795d2a583af123318b8603c96bd75b630\
             4dcf2824b36c2a63e793794455a5ac8ec5a52711f317a903767325b904dd2a3c\
             846cbdf072a58d1cc111ada4f44d53d158f903",
        );
        let out = decode(&dynamic, 700).unwrap();
        assert_eq!(out.len(), 700);
        assert_eq!(crate::formats::common::crc32::crc32(&out), 0x5C7F_6F73);
        assert!(matches!(
            decode(&dynamic[..60], 700),
            Err(CodecError::Corrupt(_))
        ));

        let fixed = hex("0f4b4c2a4a4c4e4c49045289849800");
        let text = b"abracadabra".repeat(4);
        assert_eq!(decode(&fixed, 44).unwrap(), text);
        assert_eq!(decode(&fixed, 99).unwrap(), text);
        assert_eq!(decode(&fixed, 43), Err(CodecError::Limit));
        // Everything is there, only the end mark is not.
        assert_eq!(decode(&fixed[..14], 44).unwrap(), text);
        assert!(decode(&fixed[..14], 99).is_err());

        let stored = hex("0f010b00f4ff6162726163616461627261");
        assert_eq!(decode(&stored, 11).unwrap(), b"abracadabra");
        assert_eq!(decode(&stored, 10), Err(CodecError::Limit));
        let mut wider = stored;
        wider[0] = 16;
        assert!(matches!(
            decode(&wider, 11),
            Err(CodecError::Unsupported(_))
        ));
        assert!(decode(&[], 0).is_err());
    }
}
