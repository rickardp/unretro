// The redundancy layer (container.md 7). The parity bytes are not used: damage
// shows in the checksums of the streams.

use crate::compat::Vec;
use crate::formats::common::crc32::crc32;

const PACKETS: usize = 256;
const PAYLOAD: usize = 1020;
const CODEWORDS: usize = 1024;
const CODEWORD: usize = 255;

pub(super) const CUT_OFF: &str = "the recovery data is cut off";
const DAMAGED: &str = "the recovery data is damaged";

#[derive(Clone, Copy, PartialEq, Eq)]
struct Parameters {
    full: usize,
    data: usize,
    rest: usize,
}

impl Parameters {
    fn parse(bytes: &[u8; 8]) -> Option<Self> {
        let [c0, c1, c2, f0, f1, f2, data, rest] = *bytes;
        let parameters = Self {
            full: u32::from_be_bytes([0, f0, f1, f2]) as usize,
            data: data.into(),
            rest: rest.into(),
        };
        let fits = match parameters.full {
            CODEWORDS => rest == 0,
            full => full < CODEWORDS && rest <= data,
        };
        (u32::from_be_bytes([0, c0, c1, c2]) as usize == CODEWORDS
            && (1..255).contains(&data)
            && fits)
            .then_some(parameters)
    }

    // Bytes at the start of the interleaved codewords that hold all the data.
    fn needed(self) -> usize {
        let column = self.full + usize::from(self.rest > 0);
        (self.data - 1) * CODEWORDS + column
    }
}

// Packet `number` of a group: its parameters, payload and what follows.
type Packet<'a> = (Option<Parameters>, &'a [u8], &'a [u8]);

fn packet(data: &[u8], number: usize) -> Result<Packet<'_>, &'static str> {
    let Some((&tag, rest)) = data.split_first() else {
        return Err(CUT_OFF);
    };
    let header = match tag {
        0xB1 => 3,
        0xB2 => 11,
        _ => return Err(DAMAGED),
    };
    if rest.len() < header + 4 + PAYLOAD + 1 {
        return Err(CUT_OFF);
    }
    let (header, rest) = rest.split_at(header);
    let (checksum, rest) = rest.split_at(4);
    let (payload, rest) = rest.split_at(PAYLOAD);
    let parameters = header.get(3..).and_then(<[u8]>::first_chunk);
    let parsed = parameters.and_then(Parameters::parse);
    if crc32(header).to_be_bytes() != checksum
        || header[..3] != (number as u32).to_be_bytes()[1..]
        || rest[0] != 0xB3
        || parameters.is_some() != parsed.is_some()
    {
        return Err(DAMAGED);
    }
    Ok((parsed, payload, &rest[1..]))
}

// The protected element list, up to the first group that cannot be read, and
// what is wrong with that one.
pub(super) fn unwrap(mut data: &[u8]) -> (Vec<u8>, Option<&'static str>) {
    let mut list = Vec::new();
    let mut codewords = Vec::with_capacity(CODEWORDS * CODEWORD);
    loop {
        codewords.clear();
        let mut parameters = None;
        let mut problem = None;
        for number in 0..PACKETS {
            let (found, payload, rest) = match packet(data, number) {
                Ok(packet) => packet,
                Err(why) => {
                    problem = Some(why);
                    break;
                }
            };
            if number == 0 {
                parameters = found;
            }
            if parameters.is_none() || (found.is_some() && found != parameters) {
                problem = Some(DAMAGED);
                break;
            }
            codewords.extend_from_slice(payload);
            data = rest;
        }
        let Some(parameters) = parameters.filter(|known| known.needed() <= codewords.len()) else {
            return (list, problem);
        };
        for column in 0..parameters.full {
            let codeword = codewords[column..].iter().step_by(CODEWORDS);
            list.extend(codeword.take(parameters.data));
        }
        if parameters.rest > 0 {
            let codeword = codewords[parameters.full..].iter().step_by(CODEWORDS);
            list.extend(codeword.take(parameters.rest));
        }
        // Only a full group is followed by another one.
        if parameters.full < CODEWORDS || problem.is_some() || data.is_empty() {
            return (list, problem.filter(|_| parameters.full == CODEWORDS));
        }
    }
}

// How a group is made.
#[cfg(any(test, feature = "edit"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Layer {
    pub data: usize,
    // The distance between packets with parameters.
    every: usize,
}

#[cfg(any(test, feature = "edit"))]
impl Layer {
    // That of the first group.
    pub(super) fn find(mut data: &[u8]) -> Option<Self> {
        let (parameters, _, rest) = packet(data, 0).ok()?;
        let layer = parameters?.data;
        data = rest;
        for number in 1..PACKETS {
            let (parameters, _, rest) = packet(data, number).ok()?;
            if parameters.is_some() {
                return Some(Self {
                    data: layer,
                    every: number,
                });
            }
            data = rest;
        }
        None
    }

    // The most bytes one group holds.
    #[cfg(feature = "edit")]
    pub(super) const fn group(self) -> usize {
        CODEWORDS * self.data
    }

    pub(super) fn parity(self) -> Parity {
        Parity::new(CODEWORD - self.data)
    }

    pub(super) fn wrap(self, parity: &Parity, group: &[u8], packed: &mut Vec<u8>) {
        let k = self.data;
        let mut codewords = crate::compat::vec![0u8; CODEWORDS * CODEWORD];
        for (column, data) in group.chunks(k).enumerate() {
            let mut codeword = [0; CODEWORD];
            codeword[..data.len()].copy_from_slice(data);
            let check = parity.of(&codeword[..k]);
            codeword[k..].copy_from_slice(&check);
            for (row, &byte) in codeword.iter().enumerate() {
                codewords[row * CODEWORDS + column] = byte;
            }
        }
        let mut parameters = (CODEWORDS as u32).to_be_bytes()[1..].to_vec();
        parameters.extend_from_slice(&((group.len() / k) as u32).to_be_bytes()[1..]);
        parameters.extend_from_slice(&[k as u8, (group.len() % k) as u8]);
        for (number, payload) in codewords.chunks(PAYLOAD).enumerate() {
            let mut header = (number as u32).to_be_bytes()[1..].to_vec();
            if number % self.every == 0 {
                header.extend_from_slice(&parameters);
                packed.push(0xB2);
            } else {
                packed.push(0xB1);
            }
            packed.extend_from_slice(&header);
            packed.extend_from_slice(&crc32(&header).to_be_bytes());
            packed.extend_from_slice(payload);
            packed.push(0xB3);
        }
    }
}

// Reed-Solomon parity (section 7.4). For each byte that leaves the register,
// what is added to the rest of it: the generator, times that byte. Read from the
// other end of the codeword its roots are the inverse powers of 2.
#[cfg(any(test, feature = "edit"))]
pub(super) struct Parity(Vec<Vec<u8>>);

#[cfg(any(test, feature = "edit"))]
impl Parity {
    fn new(len: usize) -> Self {
        let double = |value: u8| (value << 1) ^ if value > 0x7F { 0x87 } else { 0 };
        let multiply = |a: u8, b: u8| {
            (0..8).rev().fold(0, |product, bit| {
                double(product) ^ if (b >> bit) & 1 == 1 { a } else { 0 }
            })
        };
        let half = (0..254).fold(1, |power, _| double(power));
        let mut root = 1;
        // Without the leading 1, the highest power first.
        let mut generator: Vec<u8> = Vec::new();
        for _ in 0..len {
            root = multiply(root, half);
            let mut above = 1;
            for value in &mut generator {
                let product = multiply(above, root);
                above = *value;
                *value ^= product;
            }
            generator.push(multiply(above, root));
        }
        let times = |byte| {
            generator
                .iter()
                .map(|&value| multiply(value, byte))
                .collect()
        };
        Self((0..=255).map(times).collect())
    }

    fn of(&self, data: &[u8]) -> Vec<u8> {
        let mut register = crate::compat::vec![0u8; self.0[0].len()];
        for byte in data {
            let out = byte ^ register[0];
            register.rotate_left(1);
            if let Some(last) = register.last_mut() {
                *last = 0;
            }
            for (value, add) in register.iter_mut().zip(&self.0[usize::from(out)]) {
                *value ^= add;
            }
        }
        register
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::compat::vec;

    pub(in crate::formats::macintosh::stuffitx) fn wrap(list: &[u8], k: usize) -> Vec<u8> {
        let every = if k == 223 { 8 } else { 32 };
        let layer = Layer { data: k, every };
        let parity = layer.parity();
        let mut packed = Vec::new();
        for group in list.chunks(CODEWORDS * k) {
            layer.wrap(&parity, group, &mut packed);
        }
        packed
    }

    #[test]
    fn parity_bytes() {
        // Section 7.4.
        for (k, first, counted) in [
            (
                247,
                &b"\x57\xC9\x7D\x1C\x1B\x03\xA9\x79"[..],
                &b"\x0A\x47\x2E\x9A\x22\xC6\x17\x64"[..],
            ),
            (
                223,
                b"\x3B\xB6\x87\x77\xCD\xDB\xB3\xFB\xC5\xAC\xE8\x4C\xF2\x54\x0D\x85\
                \x82\x0D\xFE\xB1\x37\xAB\xB5\x99\xE5\xB9\x3C\xF2\x97\x9E\x3F\x95",
                b"\x31\x4F\x1F\xC5\x94\x77\x64\xC2\x2C\x17\x9A\x0A\xA0\x51\x22\x3D\
                \x61\xD8\x9C\x2C\x09\x73\xE6\xA0\x95\xAA\x9F\x58\xC9\x18\xB8\xB9",
            ),
        ] {
            let parity = Parity::new(CODEWORD - k);
            let mut data = vec![0; k];
            data[0] = 1;
            assert_eq!(parity.of(&data), first);
            let data: Vec<u8> = (0..k as u8).collect();
            assert_eq!(parity.of(&data), counted);
        }
    }

    #[test]
    fn layers_are_found() {
        for k in [223, 247] {
            let packed = wrap(&sample(3000), k);
            let every = if k == 223 { 8 } else { 32 };
            assert_eq!(Layer::find(&packed), Some(Layer { data: k, every }));
            assert_eq!(Layer::find(&packed[..1036]), None);
        }
    }

    fn sample(len: usize) -> Vec<u8> {
        (0..len as u32)
            .map(|at| (at.wrapping_mul(at) >> 7) as u8)
            .collect()
    }

    #[test]
    fn gives_back_the_list() {
        for (len, k) in [(1, 223), (2285, 223), (300_000, 247), (1024 * 223, 223)] {
            let list = sample(len);
            assert_eq!(unwrap(&wrap(&list, k)), (list, None), "{len}");
        }
        // The first packet of a real file.
        let real = [
            0xB2, 0, 0, 0, 0, 4, 0, 0, 0, 0x0A, 0xDF, 0x37, 0x2C, 0x42, 0x6C, 0xF6,
        ];
        assert_eq!(wrap(&sample(2285), 223)[..16], real);
    }

    #[test]
    fn stops_at_damage() {
        let list = sample(300_000);
        let packed = wrap(&list, 247);
        let group = 8 * 1037 + 248 * 1029;
        let first = &list[..1024 * 247];
        for at in [group, group + 3, group + 6, group + 14, group + 1036] {
            let mut damaged = packed.clone();
            damaged[at] ^= 0x40;
            assert_eq!(unwrap(&damaged), (first.to_vec(), Some(DAMAGED)), "{at}");
        }
        assert_eq!(unwrap(&packed[..group]), (first.to_vec(), None));
        assert_eq!(
            unwrap(&packed[..group + 5]),
            (first.to_vec(), Some(CUT_OFF))
        );
        assert_eq!(unwrap(&[]), (Vec::new(), Some(CUT_OFF)));
        // Nothing but parity bytes is missing.
        assert_eq!(unwrap(&packed[..packed.len() - 5]), (list, None));
    }

    #[test]
    fn rejects_impossible_parameters() {
        let good = [0, 4, 0, 0, 0, 10, 223, 55];
        assert!(Parameters::parse(&good).is_some());
        for (at, value) in [(1, 5), (4, 5), (4, 4), (6, 0), (6, 255), (6, 54), (3, 1)] {
            let mut bad = good;
            bad[at] = value;
            assert!(Parameters::parse(&bad).is_none(), "{at}");
        }
    }
}
