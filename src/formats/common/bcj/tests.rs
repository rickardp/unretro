// Vectors of docs/xz/bcj.md, sections 15 and 16.

use super::Arch::{Arm, Arm64, ArmThumb, Ia64, PowerPc, RiscV, Sparc, X86};
use super::*;
use crate::compat::Vec;
use crate::formats::common::crc32::crc32;

const ALL: [Arch; 8] = [X86, PowerPc, Ia64, Arm, ArmThumb, Sparc, Arm64, RiscV];

// Name, filter, start offset, plain data, filtered data.
#[rustfmt::skip]
const VECTORS: &[(&str, Arch, u32, &str, &str)] = &[
    ("x86-1", X86, 0x0000_0000, "90E80000 00009090", "90E80600 00009090"),
    ("x86-2", X86, 0x0000_0000, "90909090 90E9F6FF FFFF", "90909090 90E90000 0000"),
    ("x86-3", X86, 0x0000_0000, "E8000000 01909090 90", "E8000000 01909090 90"),
    ("x86-4", X86, 0x0000_0000, "E8FFFFFF 00", "E8040000 FF"),
    ("x86-5", X86, 0x0000_0010, "E8F0FFFF 01E8F0FF FFFF", "E8F0FFFF 01E80A00 0000"),
    ("x86-6", X86, 0x0040_1000, "E8FB0F00 00C3", "E8002040 00C3"),
    ("x86-7", X86, 0xFFFF_FFFE, "E8100000 00E9FCFF FFFF", "E8130000 00E90400 0000"),
    ("x86-8", X86, 0x0000_0007, "CCE80102 0300", "CCE80E02 0300"),
    ("x86-9", X86, 0x0000_0000, "E8000000", "E8000000"),
    ("x86-10", X86, 0x0000_0000, "E8000000 00E80000 00", "E8050000 00E80000 00"),
    ("x86-11", X86, 0x0000_0000, "E8E81020 3000", "E8E81620 3000"),
    ("x86-12", X86, 0x0000_0100, "E8E810FF FE00", "E8E8EF00 0100"),
    ("x86-13", X86, 0x0001_0000, "E8E8FFFF FE00", "E8E80000 0100"),
    ("x86-14", X86, 0x0000_0100, "E890E8F9 FE2200", "E890E806 012400"),
    ("x86-15", X86, 0x0000_0100, "E89090E8 F8223300", "E89090E8 07263300"),
    ("x86-16", X86, 0x0000_0000, "E89090E8 F7FFFFFF", "E89090E8 08FFFFFF"),
    ("x86-17", X86, 0x0000_0100, "E8909090 E8F72233 00", "E8909090 E8002433 00"),
    ("x86-18", X86, 0x0000_0000, "E8E8E810 203000", "E8E8E810 203000"),
    ("x86-19", X86, 0x0000_0000, "E8E8E810 20E80044 3300", "E8E8E810 20E80044 3300"),
    ("x86-20", X86, 0x0000_0000, "E80000E8 00E81000 0000", "E80500E8 00E81A00 0000"),
    ("powerpc-1", PowerPc, 0x0000_0000, "60000000 48000101", "60000000 48000105"),
    ("powerpc-2", PowerPc, 0x0000_1000, "4BFFFFF1 4800000D", "48000FF1 48001011"),
    ("powerpc-3", PowerPc, 0x03FF_FFF0, "48000021 4BFFFFE1", "48000011 4BFFFFD5"),
    ("powerpc-4", PowerPc, 0x0000_0100, "48000010 48000012 48000013 4C000011 4BFFFFF1", "48000010 48000012 48000013 4C000011 48000101"),
    ("powerpc-5", PowerPc, 0x0000_0004, "48000001 480000", "48000005 480000"),
    ("powerpc-6", PowerPc, 0xFFFF_FFFC, "48000009 48000009", "48000005 48000009"),
    ("ia64-1", Ia64, 0x0000_0020, "10000000 01000000 00020000 30120050", "10000000 01000000 00020000 50120050"),
    ("ia64-2", Ia64, 0x0000_0010, "12001400 00140028 00002800 F0FFFF58", "12001400 00140030 00002800 00000050"),
    ("ia64-3", Ia64, 0x0000_0100, "16000400 001400F8 FF7FA8FF F0FFFF58", "16004400 00140078 0000ACFF F0000050"),
    ("ia64-4", Ia64, 0x0000_0100, "08000400 00140008 00002800 10000050", "08000400 00140008 00002800 10000050"),
    ("ia64-5", Ia64, 0x0000_0100, "17000400 00108008 0000A81F 10000057", "17000400 00108008 0000A81F 10010057"),
    ("ia64-6", Ia64, 0xFFFF_FFF0, "11000000 01000000 00020000 20000050 1D000000 01000000 00020000 20000050", "11000000 01000000 00020000 10000050 1D000000 01000000 00020000 20000050"),
    ("ia64-7", Ia64, 0x0000_0040, "10000000 01000000 00020000 00000050 10000000 01000000 00020000 000000", "10000000 01000000 00020000 40000050 10000000 01000000 00020000 000000"),
    ("arm-1", Arm, 0x0000_0000, "0000A0E1 FE0000EB", "0000A0E1 010100EB"),
    ("arm-2", Arm, 0x0000_8000, "FDFFFFEB FEFFFFEB", "FF1F00EB 012000EB"),
    ("arm-3", Arm, 0x0000_0100, "100000EA 1000000B 100000FB 100000EB", "100000EA 1000000B 100000FB 550000EB"),
    ("arm-4", Arm, 0x03FF_FFF0, "040000EB 030000EB", "020000EB 020000EB"),
    ("arm-5", Arm, 0xFFFF_FFFC, "010000EB 010000EB", "020000EB 030000EB"),
    ("arm-6", Arm, 0x0000_0000, "000000EB 0000EB", "020000EB 0000EB"),
    ("armthumb-1", ArmThumb, 0x0000_0000, "00BF00F0 00F800BF", "00BF00F0 03F800BF"),
    ("armthumb-2", ArmThumb, 0x0000_0100, "FFF7FEFF 00F010F8", "00F080F8 00F094F8"),
    ("armthumb-3", ArmThumb, 0x0000_0000, "00F000F0 01F801F8", "00F000F0 04F801F8"),
    ("armthumb-4", ArmThumb, 0x0000_0100, "00F000E8 00F000F0 00F801F8 00F000F8", "00F000E8 00F000F0 85F801F8 00F088F8"),
    ("armthumb-5", ArmThumb, 0xFFFF_FFFC, "FFF7FFFF 00F000F8", "FFF7FFFF 00F002F8"),
    ("armthumb-6", ArmThumb, 0x0000_0000, "00F000", "00F000"),
    ("armthumb-7", ArmThumb, 0x0000_0010, "00F000F8 00F000", "00F00AF8 00F000"),
    ("armthumb-8", ArmThumb, 0x003F_FFFE, "FFF3FFFF FFF3FFFF", "00F000F8 00F002F8"),
    ("sparc-1", Sparc, 0x0000_0000, "01000000 40000040", "01000000 40000041"),
    ("sparc-2", Sparc, 0x0000_4000, "7FFFFFFE 7FFFFF00", "40000FFE 40000F01"),
    ("sparc-3", Sparc, 0x0000_0010, "403FFFFF 40400000 7FC00000 7FBFFFFF 41000000", "7FC00003 40400000 7FC00006 7FBFFFFF 41000000"),
    ("sparc-4", Sparc, 0xFFFF_FFFC, "40000000 40000000", "7FFFFFFF 40000000"),
    ("sparc-5", Sparc, 0x0000_0008, "40000000 400000", "40000002 400000"),
    ("arm64-1", Arm64, 0x0000_0000, "1F2003D5 40000094", "1F2003D5 41000094"),
    ("arm64-2", Arm64, 0x0000_4000, "00F0FF97 FEFFFF97", "00000094 FF0F0094"),
    ("arm64-3", Arm64, 0x0000_3000, "000000B0 FEFFFFB0 010000D0", "20000090 1E000090 210000B0"),
    ("arm64-4", Arm64, 0x0000_0FFC, "02000090 02000090", "02000090 020000B0"),
    ("arm64-5", Arm64, 0x0000_5000, "E3FF0FF0 03001090 0300F090 E3FFEFF0", "2300F090 03001090 2300F0B0 E3FFEFF0"),
    ("arm64-6", Arm64, 0x0000_5000, "03000030 01000014 01000094", "03000030 01000014 03140094"),
    ("arm64-7", Arm64, 0xFFFF_FFFC, "01000094 01000094 040000B0", "00000094 01000094 040000B0"),
    ("arm64-8", Arm64, 0xFFFF_F000, "240000B0 00000094", "24000090 01FCFF97"),
    ("arm64-9", Arm64, 0x0000_0004, "00000094 000094", "01000094 000094"),
    ("riscv-1", RiscV, 0x0000_0000, "0100EF20 41340100 0100", "0100EF00 91A30100 0100"),
    ("riscv-2", RiscV, 0x0010_0000, "EFF21FF0 13000000", "EF72FF80 13000000"),
    ("riscv-3", RiscV, 0x0000_1000, "6F008000 EF018000 EF038000 13000000 13000000", "6F008000 EF018000 EF038000 13000000 13000000"),
    ("riscv-4", RiscV, 0x0000_0000, "13000000 EF000000 010001", "13000000 EF000000 010001"),
    ("riscv-5", RiscV, 0x0000_0000, "13000000 EF000000 13000000", "13000000 EF000002 13000000"),
    ("riscv-6", RiscV, 0x0000_2000, "97503412 E78060FD", "17710E08 12346FD6"),
    ("riscv-7", RiscV, 0x0000_0010, "13000000 17150000 9305F57F", "13000000 17315950 00001813"),
    ("riscv-8", RiscV, 0x0000_0800, "97070000 A3A15700", "17311A7A 00000805"),
    ("riscv-9", RiscV, 0x0000_0000, "17051000 93851400 13000000", "17051000 93851400 13000000"),
    ("riscv-10", RiscV, 0x0000_0000, "17051000 EF00EF00 12001300 00001300 0000", "17051000 EF00EF10 04031300 00001300 0000"),
    ("riscv-11", RiscV, 0x0000_0000, "17051000 92051500 13000000", "17051000 92051500 13000000"),
    ("riscv-12", RiscV, 0x0000_0000, "1700EF00 EF001000 13000000 13000000", "1700EF00 EF000402 13000000 13000000"),
    ("riscv-13", RiscV, 0x0000_0000, "EF00EF00 13000000 13000000", "EF708007 13000000 13000000"),
    ("riscv-14", RiscV, 0x0000_0000, "EF01EF00 10001300 00001300 0000", "EF01EF00 04011300 00001300 0000"),
    ("riscv-15", RiscV, 0x0000_2000, "17F1080A 78563412 13000000", "97503412 8FA08067 13000000"),
    ("riscv-16", RiscV, 0x0000_0000, "17110E08 13000000 17310E00 13000000 17310E10 13000000 13000000", "17110E08 13000000 17310E00 13000000 17310E10 13000000 13000000"),
    ("riscv-17", RiscV, 0x0000_0000, "97503412 13018167 13000000", "97503412 13018167 13000000"),
    ("riscv-18", RiscV, 0xFFFF_FFFE, "010017F3 FFFF6700 837F0100", "01001771 0630FFFF F7F80100"),
    ("riscv-19", RiscV, 0x0000_0000, "97000000 E78000", "97000000 E78000"),
];

struct Generated {
    arch: Arch,
    alphabet: &'static str,
    start: u32,
    crc: u32,
    // CRC32 of the result, bytes changed, CRC32 of the results for all
    // prefixes up to 256 bytes.
    encoded: (u32, usize, u32),
    decoded: (u32, usize, u32),
}

#[rustfmt::skip]
const GENERATED: &[Generated] = &[
    Generated { arch: X86, alphabet: "E8E8E9E9 000000FF FFFF01FE 107F8090", start: 0xFFFF_C003, crc: 0xB590_A275, encoded: (0x3C73_7A6E, 11_226, 0x8EAB_90FA), decoded: (0x77F9_5281, 10_767, 0x2305_E0E6) },
    Generated { arch: PowerPc, alphabet: "48494A4B 48010105 FD00FF02 03804B7F", start: 0xFFFF_C000, crc: 0xFC4F_C1BE, encoded: (0x5090_4EBE, 4_246, 0x4F6B_DF5B), decoded: (0x9DF2_9BD7, 4_841, 0x65DE_B033) },
    Generated { arch: Ia64, alphabet: "10121617 5054142C 0008A858 FF541228", start: 0xFFFF_C000, crc: 0x1A56_34F5, encoded: (0x0312_E2AB, 857, 0x5692_8D5E), decoded: (0x0035_D7B1, 1_004, 0x224D_30A9) },
    Generated { arch: Arm, alphabet: "EBEBEBEB 00FF0180 FEEA7F10 EFBE0840", start: 0xFFFF_C000, crc: 0xAD3D_5D38, encoded: (0xBE68_D303, 9_380, 0x4F54_E7C7), decoded: (0xFFF2_E230, 8_922, 0x2E7A_6582) },
    Generated { arch: ArmThumb, alphabet: "F0F7F3F8 FFFA0001 80EFF1F9 7FFF1040", start: 0xFFFF_C002, crc: 0x9D62_B143, encoded: (0xCE1A_DBE5, 7_789, 0x3E74_F7B7), decoded: (0xAFAE_DF29, 7_518, 0xF600_4699) },
    Generated { arch: Sparc, alphabet: "40407F7F 003FC0FF 8001407F 1720C1BF", start: 0xFFFF_C000, crc: 0xC9EE_EAA1, encoded: (0x5E50_017E, 3_155, 0x2119_CB79), decoded: (0x6E2A_5191, 3_306, 0x7834_5D6B) },
    Generated { arch: Arm64, alphabet: "949790B0 D0F0001F E0FFF00F 10209590", start: 0xFFFF_C000, crc: 0xFFDD_D921, encoded: (0x6DAE_233E, 9_947, 0xB4C1_9A2C), decoded: (0x2D25_2DB1, 9_980, 0x742E_A25D) },
    Generated { arch: RiscV, alphabet: "EF179717 97000113 8233EF0F 31F19267", start: 0xFFFF_C002, crc: 0x0C0A_1698, encoded: (0x33B7_876A, 5_184, 0x94F8_6678), decoded: (0x2FA2_A27F, 5_218, 0xC544_E087) },
];

// Name, plain data, .xz file.
#[cfg(any(feature = "common", feature = "xz", feature = "macintosh"))]
#[rustfmt::skip]
pub(crate) const FILES: &[(&str, &str, &str)] = &[
    ("x86", "90E80000 00009090", "FD377A58 5A000001 6922DE36 02010400 21010C00 D67C18AF 01000790 E8060000 00909000 B69AA3FB 00011C08 44602AC8 9042990D 01000000 0001595A"),
    ("powerpc", "60000000 48000101", "FD377A58 5A000001 6922DE36 02010500 21010C00 73AF4464 01000760 00000048 00010500 D70E7585 00011C08 44602AC8 9042990D 01000000 0001595A"),
    ("ia64", "16000400 001400F8 FF7FA8FF F0FFFF58", "FD377A58 5A000001 6922DE36 03010604 00010000 21010C00 C00CB98E 01000F16 00440000 14007800 00ACFFF0 00005000 2AB18ABE 00012810 E50B6C60 9042990D 01000000 0001595A"),
    ("arm", "FDFFFFEB FEFFFFEB", "FD377A58 5A000001 6922DE36 03010704 00800000 21010C00 B8861A4F 010007FF 1F00EB01 2000EB00 3B5A6754 00012008 BB19D9BB 9042990D 01000000 0001595A"),
    ("armthumb", "FFF7FEFF 00F010F8", "FD377A58 5A000001 6922DE36 03010804 00010000 21010C00 733C7090 01000700 F080F800 F094F800 92792C4B 00012008 BB19D9BB 9042990D 01000000 0001595A"),
    ("sparc", "7FFFFFFE 7FFFFF00", "FD377A58 5A000001 6922DE36 03010904 00400000 21010C00 8029CE9D 01000740 000FFE40 000F0100 C02A448F 00012008 BB19D9BB 9042990D 01000000 0001595A"),
    ("arm64", "000000B0 FEFFFFB0 010000D0", "FD377A58 5A000001 6922DE36 03010A04 00300000 21010C00 A842919A 01000B20 0000901E 00009021 0000B000 D35C0A81 0001240C A618D8D8 9042990D 01000000 0001595A"),
    ("riscv", "97503412 E78060FD", "FD377A58 5A000001 6922DE36 03010B04 00200000 21010C00 58B58D12 01000717 710E0812 346FD600 688D15EA 00012008 BB19D9BB 9042990D 01000000 0001595A"),
    ("blocks", "E8000000 0090E890 E8100000 00909090", "FD377A58 5A000001 6922DE36 03010404 00010000 21010C00 FDDC4C8A 010007E8 05010000 90E89000 EDB3ACAE 03010404 00010000 21010C00 FDDC4C8A 010007E8 15010000 90909000 DDDC942E 00022008 20080000 317E406B 3E300D8B 02000000 0001595A"),
    ("delta-x86", "90E81000 90E81000 90E81000", "FD377A58 5A000001 6922DE36 03020301 03040021 010C0000 5BB9AC9F E0000B00 095D0048 39FEC00D 09580000 00000000 8EAB38E1 0001250C E729C3C1 9042990D 01000000 0001595A"),
    ("x86-delta", "E8000000 00909090 E8F8FFFF FF909090", "FD377A58 5A000001 6922DE36 03020400 03010321 010C0000 68EBA7BE 01000FE8 05000018 8B9090E8 75707018 8B909000 9F0E61A3 00012810 E50B6C60 9042990D 01000000 0001595A"),
    ("three", "E8000000 000000EB E8000000 00000000 00", "FD377A58 5A000001 6922DE36 05030400 07040010 00000404 10000000 21010C00 CC0C66D2 010010E8 05000003 0400EBE8 2A000000 00000000 00000000 B0F77AA8 00013111 6B926B8C 9042990D 01000000 0001595A"),
    ("empty", "", "FD377A58 5A000001 6922DE36 00000000 1CDF4421 9042990D 01000000 0001595A"),
];

pub(crate) fn hex(text: &str) -> Vec<u8> {
    let digits: Vec<u8> = text
        .chars()
        .filter_map(|c| c.to_digit(16))
        .map(|digit| digit as u8)
        .collect();
    digits
        .chunks_exact(2)
        .map(|pair| (pair[0] << 4) | pair[1])
        .collect()
}

fn whole(mut filter: Bcj, data: &[u8]) -> Vec<u8> {
    let mut data = data.to_vec();
    filter.run(&mut data);
    data
}

// Runs the filter as a streaming caller does.
fn pieces(mut filter: Bcj, mut data: &[u8], sizes: impl IntoIterator<Item = usize>) -> Vec<u8> {
    let max_rest = match filter.arch {
        X86 => 4,
        Ia64 => 15,
        RiscV => 7,
        _ => 3,
    };
    let (mut out, mut held) = (Vec::new(), Vec::new());
    let mut sizes = sizes.into_iter();
    loop {
        let size = sizes.next().unwrap_or(data.len()).min(data.len());
        let (piece, rest) = data.split_at(size);
        held.extend_from_slice(piece);
        let before = held.clone();
        let done = filter.run(&mut held);
        assert!(held.len() - done <= max_rest);
        assert_eq!(held[done..], before[done..]);
        out.extend(held.drain(..done));
        data = rest;
        if data.is_empty() {
            out.extend(held);
            return out;
        }
    }
}

fn generate(alphabet: &str) -> Vec<u8> {
    let alphabet = hex(alphabet);
    let mut state = 1u32;
    (0..65_536)
        .map(|_| {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            alphabet[((state >> 16) & 15) as usize]
        })
        .collect()
}

#[test]
fn vectors_convert_in_both_directions() {
    for &(name, arch, start, plain, filtered) in VECTORS {
        let (plain, filtered) = (hex(plain), hex(filtered));
        assert_eq!(start % arch.alignment(), 0, "{name}");
        assert_eq!(whole(Bcj::encoder(arch, start), &plain), filtered, "{name}");
        assert_eq!(whole(Bcj::decoder(arch, start), &filtered), plain, "{name}");
    }
}

#[test]
fn vectors_convert_at_every_split() {
    for &(name, arch, start, plain, filtered) in VECTORS {
        let (plain, filtered) = (hex(plain), hex(filtered));
        for (make, from, to) in [
            (Bcj::encoder as fn(Arch, u32) -> Bcj, &plain, &filtered),
            (Bcj::decoder, &filtered, &plain),
        ] {
            for first in 0..=from.len() {
                for second in 0..=from.len() - first {
                    let out = pieces(make(arch, start), from, [first, second]);
                    assert_eq!(&out, to, "{name} cut after {first} and {second}");
                }
            }
            let single = core::iter::repeat_n(1, from.len());
            assert_eq!(&pieces(make(arch, start), from, single), to, "{name}");
        }
    }
}

#[test]
fn generated_data_matches_the_digests() {
    for case in GENERATED {
        let (arch, start) = (case.arch, case.start);
        let data = generate(case.alphabet);
        assert_eq!(crc32(&data), case.crc, "{arch:?}");
        for (make, expected) in [
            (Bcj::encoder as fn(Arch, u32) -> Bcj, case.encoded),
            (Bcj::decoder, case.decoded),
        ] {
            let out = whole(make(arch, start), &data);
            let changed = data.iter().zip(&out).filter(|(a, b)| a != b).count();
            let mut prefixes = Vec::new();
            for len in 0..=256 {
                prefixes.extend(whole(make(arch, start), &data[..len]));
            }
            assert_eq!(
                (crc32(&out), changed, crc32(&prefixes)),
                expected,
                "{arch:?}"
            );

            let ones = core::iter::repeat_n(1, data.len());
            assert!(pieces(make(arch, start), &data, ones) == out, "{arch:?}");
            let varied = (0..data.len()).map(|i| i * 7 % 21);
            assert!(pieces(make(arch, start), &data, varied) == out, "{arch:?}");
        }
        let encoded = whole(Bcj::encoder(arch, start), &data);
        assert!(whole(Bcj::decoder(arch, start), &encoded) == data);
        let decoded = whole(Bcj::decoder(arch, start), &data);
        assert!(whole(Bcj::encoder(arch, start), &decoded) == data);
    }
}

#[test]
fn every_length_and_start_offset_is_safe() {
    for arch in ALL {
        for case in GENERATED {
            let data = generate(case.alphabet);
            for len in 0..40 {
                for start in [0, 1, 16, u32::MAX - 15, u32::MAX] {
                    let start = start / arch.alignment() * arch.alignment();
                    let encoded = whole(Bcj::encoder(arch, start), &data[..len]);
                    assert_eq!(whole(Bcj::decoder(arch, start), &encoded), data[..len]);
                }
            }
        }
    }
}
