// PPMd variant H with the range coder of 7z: docs/7z/codecs.md, section 5.

use super::input::{Bytes, Decode, STEP, Stage, corrupt, reserve};
use super::stream::{Boxed, NO_MEMORY, Stream, TRUNCATED};
use crate::compat::Vec;
use crate::error::{Error, Result};
use crate::formats::common::ppmd::{BINARY_SCALE, ByteSource, Model, RangeCoder, named, no_memory};

const TOP: u32 = 1 << 24;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct PpmdProperties {
    pub(super) order: u32,
    // Bytes the model may grow to. They are only taken as they are used.
    pub(super) memory: u32,
}

impl PpmdProperties {
    pub(super) fn parse(properties: &[u8]) -> Result<Self> {
        if let &[order @ 2..=64, a, b, c, d, ..] = properties {
            let memory = u32::from_le_bytes([a, b, c, d]);
            if (2048..=0xffff_ffdb).contains(&memory) {
                return Ok(Self {
                    order: u32::from(order),
                    memory,
                });
            }
        }
        Err(Error::unsupported("7z: PPMd properties"))
    }
}

// Normalised before a step, not after it: the last symbol then needs no input
// that it is not made of.
struct RangeDecoder {
    range: u32,
    code: u32,
}

fn truncated() -> Error {
    corrupt(TRUNCATED)
}

impl RangeDecoder {
    fn start<S: ByteSource>(src: &mut S) -> Result<Self> {
        let first = src.next_byte().ok_or_else(truncated)?;
        let mut code = 0;
        for _ in 0..4 {
            code = (code << 8) | u32::from(src.next_byte().ok_or_else(truncated)?);
        }
        if first != 0 || code == u32::MAX {
            return Err(corrupt("7z: bad start of PPMd data"));
        }
        Ok(Self {
            range: u32::MAX,
            code,
        })
    }

    // The range is never 0.
    #[inline(always)]
    fn normalise<S: ByteSource>(&mut self, src: &mut S) -> Result<()> {
        while self.range < TOP {
            let byte = src.next_byte().ok_or_else(truncated)?;
            self.range <<= 8;
            self.code = (self.code << 8) | u32::from(byte);
        }
        Ok(())
    }
}

impl RangeCoder for RangeDecoder {
    #[inline(always)]
    fn query<S: ByteSource>(
        &mut self,
        scale: u32,
        _: impl FnOnce(u8) -> u32,
        src: &mut S,
    ) -> Result<u32> {
        self.normalise(src)?;
        let unit = self
            .range
            .checked_div(scale)
            .filter(|&unit| unit != 0)
            .ok_or_else(|| corrupt("7z: bad PPMd context total"))?;
        self.range = unit;
        let value = self.code / unit;
        if value >= scale {
            return Err(corrupt("7z: PPMd code value out of range"));
        }
        Ok(value)
    }

    #[inline(always)]
    fn narrow<S: ByteSource>(&mut self, lo: u32, hi: u32, _: &mut S) -> Result<()> {
        if lo >= hi {
            return Err(corrupt("7z: PPMd model is inconsistent"));
        }
        self.code = self.code.wrapping_sub(self.range.wrapping_mul(lo));
        self.range = self.range.wrapping_mul(hi - lo);
        Ok(())
    }

    #[inline(always)]
    fn binary<S: ByteSource>(&mut self, _: u8, p: u32, src: &mut S) -> Result<bool> {
        self.normalise(src)?;
        let bound = self.range / BINARY_SCALE * p;
        let hit = self.code < bound;
        if hit {
            self.range = bound;
        } else {
            // Keeps the remainder of the division (5.3).
            self.code -= bound;
            self.range -= bound;
        }
        Ok(hit)
    }
}

struct Ppmd<'a> {
    input: Bytes<'a>,
    properties: PpmdProperties,
    memory_limit: u64,
    state: Option<(Model, RangeDecoder)>,
    left: u64,
}

// `size` is that of the output. The stream fails once the model has taken
// more than `memory_limit` bytes, and after the last byte if the input does not
// end as it should.
pub(super) fn ppmd(
    stream: Boxed<'_>,
    properties: PpmdProperties,
    memory_limit: u64,
    size: u64,
) -> impl Stream + '_ {
    Stage::new(Ppmd {
        input: Bytes::new(stream),
        properties,
        memory_limit,
        state: None,
        left: size,
    })
}

impl Ppmd<'_> {
    fn decode(&mut self, out: &mut Vec<u8>) -> Result<()> {
        if self.state.is_none() {
            let decoder = RangeDecoder::start(&mut self.input)?;
            let PpmdProperties { order, memory } = self.properties;
            let model = Model::with_limit(memory, order, self.memory_limit)?;
            self.state = Some((model, decoder));
        }
        let Some((model, decoder)) = &mut self.state else {
            return Ok(());
        };
        if self.left == 0 {
            decoder.normalise(&mut self.input)?;
            if decoder.code != 0 {
                return Err(corrupt("7z: PPMd data does not end properly"));
            }
            return self.input.finish("7z: data after the end of a PPMd stream");
        }
        reserve(out, STEP)?;
        while self.left > 0 && out.len() < STEP {
            out.push(model.decode(decoder, &mut self.input)?);
            self.left -= 1;
        }
        Ok(())
    }
}

impl Decode for Ppmd<'_> {
    fn fill(&mut self, out: &mut Vec<u8>) -> Result<()> {
        self.decode(out).map_err(|error| {
            let error = if error.message() == no_memory().message() {
                corrupt(NO_MEMORY)
            } else {
                named("7z: ", error)
            };
            self.input.blame(error)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::input::testing::{drain, failing, hex, noise, pieces};
    use super::*;
    use crate::formats::common::crc32::crc32;

    const P1: &str = "00 61 03 7c 3b 10 5f ee 10 33 f6 d0 cf 00 00";
    const P2: &str = "00 61 05 63 41 1f 8d db d4 b8 3e 29 dd 72 b6 59 16 75 01 e1 a9 7e 41 12 9e 83 ad 5e 21 b7 \
        f7 fe 0c 75 4d ec 9a 9f 53 f3 27 63 90 78 4a 00";
    const P2_OUTPUT: &[u8] = b"adcabbafcdfcfeafcfcefcfdaeafefacddcaccfdaceaabfbbdbedcabdada";

    const ABRA: &[u8] = b"abracadabra abracadabra";

    fn run(packed: &[u8], order: u32, memory: u32, size: usize, cut: usize) -> Outcome {
        let properties = PpmdProperties { order, memory };
        drain(ppmd(pieces(packed, cut), properties, u64::MAX, size as u64))
    }

    type Outcome = (Vec<u8>, Option<String>);

    // 5.1
    #[test]
    fn properties() {
        let parse = |text| PpmdProperties::parse(&hex(text)).ok();
        let ok = |order, memory| Some(PpmdProperties { order, memory });
        assert_eq!(parse("04 00 00 10 00"), ok(4, 1 << 20));
        assert_eq!(parse("40 02 08 00 00 ff"), ok(64, 2050));
        assert_eq!(parse("02 db ff ff ff"), ok(2, 0xffff_ffdb));
        for bad in [
            "",
            "04 00 00 10",
            "01 00 00 10 00",
            "41 00 00 10 00",
            "04 ff 07 00 00",
            "04 dc ff ff ff",
        ] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }

    // 11.2: the state after normalising, before each symbol.
    #[test]
    fn p1_trace() {
        let mut src = Bytes::new(pieces(&hex(P1), 4));
        let mut coder = RangeDecoder::start(&mut src).unwrap();
        let mut model = Model::new(1 << 20, 4).unwrap();
        let trace = [
            (1, 0xffff_ffff, 0x6103_7c3b),
            (2, 0xff00_ff00, 0x641b_9c10),
            (3, 0xfa1e_6600, 0x737f_6c5f),
            (4, 0xf19f_c700, 0x5947_89ee),
            (5, 0x047d_bc4e, 0x030c_9dae),
            (6, 0x0248_a000, 0x00d6_ce10),
            (7, 0x12fe_b500, 0x0e4d_7d33),
            (8, 0x0779_fb00, 0x027f_19f6),
            (9, 0x574d_e500, 0x07d3_08d0),
            (10, 0x1366_a4a8, 0x07d3_08d0),
            (11, 0x0a2d_1bd4, 0x07d3_08d0),
            (12, 0x08ef_2a74, 0x07d3_08d0),
            (13, 0x012c_fa00, 0x0062_f6cf),
            (14, 0x1158_1f00, 0),
            (17, 0x030d_b549, 0),
            (18, 0xc36d_5200, 0),
            (24, 0x459e_4ec1, 0),
        ];
        for (i, &symbol) in ABRA.iter().enumerate() {
            coder.normalise(&mut src).unwrap();
            if let Some((_, range, code)) = trace.iter().find(|row| row.0 == i + 1) {
                assert_eq!((coder.range, coder.code), (*range, *code), "{}", i + 1);
            }
            assert_eq!(model.decode(&mut coder, &mut src).unwrap(), symbol);
        }
        coder.normalise(&mut src).unwrap();
        assert_eq!((coder.range, coder.code), (0x459e_4ec1, 0));
        src.finish("left over").unwrap();
    }

    #[test]
    fn vectors() {
        assert_eq!(crc32(P2_OUTPUT), 0xcca5_c868);
        for cut in [1, 2, 7, 100] {
            assert_eq!(run(&hex(P1), 4, 1 << 20, 23, cut), (ABRA.to_vec(), None));
            assert_eq!(run(&hex(P2), 64, 2050, 60, cut), (P2_OUTPUT.to_vec(), None));
        }
        // Without output.
        assert_eq!(run(&[0; 5], 6, 1 << 20, 0, 9), (vec![], None));
    }

    // Offsets above 2^31, and nothing taken but what is written to.
    #[test]
    fn large_memory() {
        for memory in [0x4000_0000, 0x8000_0000, 0xc000_0001, 0xffff_ffdb] {
            assert_eq!(run(&hex(P1), 4, memory, 23, 9), (ABRA.to_vec(), None));
            let limited = |limit| {
                drain(ppmd(
                    pieces(&hex(P1), 9),
                    PpmdProperties { order: 4, memory },
                    limit,
                    23,
                ))
            };
            assert_eq!(limited(256 << 10), (ABRA.to_vec(), None));
            assert!(limited(64 << 10).1.unwrap().contains(NO_MEMORY));
        }
    }

    // 5.5, 5.6
    #[test]
    fn ends() {
        let mut long = hex(P1);
        long.push(0);
        let (out, error) = run(&long, 4, 1 << 20, 23, 5);
        assert_eq!(out, ABRA);
        assert!(error.unwrap().contains("after the end"));
        let (out, error) = run(&hex(P1), 4, 1 << 20, 12, 5);
        assert_eq!(out, ABRA[..12]);
        assert!(error.unwrap().contains("end properly"));
        // The end mark before the declared size.
        let (out, error) = run(&hex("00 ff 00 ff 00 00"), 4, 1 << 20, 1, 5);
        assert_eq!(out, b"");
        assert!(error.unwrap().contains("escape from the root"));
    }

    #[test]
    fn malformed() {
        for bad in ["01 61 03 7c 3b", "00 ff ff ff ff"] {
            assert!(
                run(&hex(bad), 4, 1 << 20, 23, 5)
                    .1
                    .unwrap()
                    .contains("bad start")
            );
        }
        let packed = hex(P2);
        for len in 0..packed.len() - 1 {
            let (out, error) = run(&packed[..len], 64, 2050, 60, 4);
            assert!(P2_OUTPUT.starts_with(&out), "{len}");
            assert!(error.is_some(), "{len}");
        }
        let stream = failing(&packed[..20], 3);
        let properties = PpmdProperties {
            order: 64,
            memory: 2050,
        };
        let (_, error) = drain(ppmd(stream, properties, u64::MAX, 60));
        assert!(error.unwrap().contains("the stage before"));
    }

    #[test]
    fn noise_never_panics() {
        for seed in 0..300 {
            let mut packed = noise(seed, 3000);
            packed[0] = 0;
            // Runs of zeros and ones lead to the likely and unlikely symbols.
            for (i, byte) in packed.iter_mut().enumerate().skip(5) {
                match (i / 64 + seed as usize) % 4 {
                    0 => *byte = 0,
                    1 => *byte = 0xff,
                    _ => {}
                }
            }
            let order = 2 + seed % 63;
            let memory = 2048 + seed * seed;
            let (out, _) = run(&packed, order, memory, 20_000, 500);
            assert!(out.len() <= 20_000);
        }
    }
}
