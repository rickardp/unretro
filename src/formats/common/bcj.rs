// Branch (BCJ) filters, written from docs/xz/bcj.md. They turn the relative
// targets of branch instructions into absolute ones before compression, and
// back after decompression. They keep the length and never fail.

#[cfg(test)]
pub(crate) mod tests;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Arch {
    X86,
    PowerPc,
    Ia64,
    Arm,
    ArmThumb,
    Sparc,
    Arm64,
    RiscV,
}

impl Arch {
    // Every start offset has to be a multiple of this.
    pub(crate) const fn alignment(self) -> u32 {
        match self {
            Self::X86 => 1,
            Self::ArmThumb | Self::RiscV => 2,
            Self::PowerPc | Self::Arm | Self::Sparc | Self::Arm64 => 4,
            Self::Ia64 => 16,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Direction {
    Encode,
    Decode,
}

impl Direction {
    const fn apply(self, value: u32, amount: u32) -> u32 {
        match self {
            Self::Encode => value.wrapping_add(amount),
            Self::Decode => value.wrapping_sub(amount),
        }
    }
}

// One filter over one run of data, such as a block of an .xz file.
pub(crate) struct Bcj {
    arch: Arch,
    direction: Direction,
    // Of the first byte that is not final yet, modulo 2^32.
    position: u32,
    // x86: bit d-1 is set if the byte d places back is a skipped opcode.
    pending: u8,
}

impl Bcj {
    // `start` is the position of the first byte, usually 0. The caller checks
    // that it is a multiple of `arch.alignment()`.
    pub(crate) const fn encoder(arch: Arch, start: u32) -> Self {
        Self::new(arch, Direction::Encode, start)
    }

    pub(crate) const fn decoder(arch: Arch, start: u32) -> Self {
        Self::new(arch, Direction::Decode, start)
    }

    const fn new(arch: Arch, direction: Direction, start: u32) -> Self {
        Self {
            arch,
            direction,
            position: start,
            pending: 0,
        }
    }

    // Converts `data` in place and returns how many leading bytes are final.
    // The rest, at most 15 bytes, is unchanged: pass it again, followed by
    // more data. At the end of the data the rest is final as it is, so one
    // call converts data that is complete.
    pub(crate) fn run(&mut self, data: &mut [u8]) -> usize {
        let (direction, position) = (self.direction, self.position);
        let done = match self.arch {
            Arch::X86 => self.x86(data),
            Arch::PowerPc => units(data, position, |unit, at| powerpc(unit, at, direction)),
            Arch::Ia64 => units(data, position, |unit, at| ia64(unit, at, direction)),
            Arch::Arm => units(data, position, |unit, at| arm(unit, at, direction)),
            Arch::ArmThumb => arm_thumb(data, position, direction),
            Arch::Sparc => units(data, position, |unit, at| sparc(unit, at, direction)),
            Arch::Arm64 => units(data, position, |unit, at| arm64(unit, at, direction)),
            Arch::RiscV => riscv(data, position, direction),
        };
        self.position = position.wrapping_add(done as u32);
        done
    }

    fn x86(&mut self, data: &mut [u8]) -> usize {
        let mut at = 0;
        while let Some(&mut [opcode, ref mut operand @ ..]) =
            data.get_mut(at..).and_then(<[u8]>::first_chunk_mut::<5>)
        {
            if opcode & 0xFE != 0xE8 {
                self.pending = (self.pending << 1) & 7;
                at += 1;
                continue;
            }
            let amount = self.position.wrapping_add(at as u32).wrapping_add(5);
            if let Some(converted) = x86_operand(*operand, self.pending, amount, self.direction) {
                *operand = converted;
                self.pending = 0;
                at += 5;
            } else {
                self.pending = ((self.pending << 1) | 1) & 7;
                at += 1;
            }
        }
        at
    }
}

const fn is_sign_byte(byte: u8) -> bool {
    matches!(byte, 0 | 0xFF)
}

fn x86_operand(
    operand: [u8; 4],
    pending: u8,
    amount: u32,
    direction: Direction,
) -> Option<[u8; 4]> {
    if !is_sign_byte(operand[3]) {
        return None;
    }
    let mut value = direction.apply(u32::from_le_bytes(operand), amount);
    // Index of the byte where the operand of a skipped opcode ends. It must
    // not look like a sign byte before or after the conversion.
    let overlap = match pending {
        0 => None,
        1 => Some(2),
        2 => Some(1),
        4 => Some(0),
        _ => return None,
    };
    if let Some(index) = overlap {
        if is_sign_byte(operand[index]) {
            return None;
        }
        if is_sign_byte(value.to_le_bytes()[index]) {
            value = direction.apply(value ^ ((0x100 << (8 * index)) - 1), amount);
        }
    }
    let [a, b, c, top] = value.to_le_bytes();
    Some([a, b, c, if top & 1 == 1 { 0xFF } else { 0 }])
}

// For filters that look at each whole unit on its own.
fn units<const N: usize>(
    data: &mut [u8],
    position: u32,
    convert: impl Fn(&mut [u8; N], u32),
) -> usize {
    let mut done = 0;
    for unit in data.chunks_exact_mut(N) {
        if let Ok(unit) = unit.try_into() {
            convert(unit, position.wrapping_add(done as u32));
        }
        done += N;
    }
    done
}

fn powerpc(unit: &mut [u8; 4], position: u32, direction: Direction) {
    const FIELD: u32 = 0x03FF_FFFC;
    let word = u32::from_be_bytes(*unit);
    // bl
    if word & !FIELD == 0x4800_0001 {
        let target = direction.apply(word & FIELD, position) & FIELD;
        *unit = (word & !FIELD | target).to_be_bytes();
    }
}

fn ia64(bundle: &mut [u8; 16], position: u32, direction: Direction) {
    // Bit n is set if slot n can hold a branch.
    let slots = match bundle[0] & 0x1F {
        0x10 | 0x11 | 0x18 | 0x19 | 0x1C | 0x1D => 0b100,
        0x12 | 0x13 => 0b110,
        0x16 | 0x17 => 0b111,
        _ => return,
    };
    let mut bits = u128::from_le_bytes(*bundle);
    for slot in (0..3).filter(|slot| (slots >> slot) & 1 == 1) {
        let shift = 5 + 41 * slot;
        let instruction = (bits >> shift) as u64;
        // br.call
        if (instruction >> 37) & 0xF != 5 || (instruction >> 9) & 7 != 0 {
            continue;
        }
        let field = ((instruction >> 13) & 0xF_FFFF | (instruction >> 16) & 0x10_0000) as u32;
        let target = u128::from(direction.apply(field, position >> 4));
        bits &= !(((0xF_FFFF << 13) | (1 << 36)) << shift);
        bits |= (((target & 0xF_FFFF) << 13) | (((target >> 20) & 1) << 36)) << shift;
    }
    *bundle = bits.to_le_bytes();
}

fn arm(unit: &mut [u8; 4], position: u32, direction: Direction) {
    let word = u32::from_le_bytes(*unit);
    // bl, always
    if word >> 24 == 0xEB {
        let target = direction.apply(word, position.wrapping_add(8) >> 2);
        *unit = (0xEB00_0000 | target & 0x00FF_FFFF).to_le_bytes();
    }
}

fn arm_thumb(data: &mut [u8], position: u32, direction: Direction) -> usize {
    let mut at = 0;
    while let Some(unit) = data.get_mut(at..).and_then(<[u8]>::first_chunk_mut::<4>) {
        let pair = u32::from_le_bytes(*unit);
        // The two halves of bl.
        if pair & 0xF800_F800 != 0xF800_F000 {
            at += 2;
            continue;
        }
        let amount = position.wrapping_add(at as u32).wrapping_add(4) >> 1;
        let target = direction.apply(((pair & 0x7FF) << 11) | (pair >> 16) & 0x7FF, amount);
        *unit = (0xF800_F000 | ((target & 0x7FF) << 16) | (target >> 11) & 0x7FF).to_le_bytes();
        at += 4;
    }
    at
}

fn sparc(unit: &mut [u8; 4], position: u32, direction: Direction) {
    let word = u32::from_be_bytes(*unit);
    // call with a displacement that sign-extends from bit 22
    if matches!(word >> 22, 0x100 | 0x1FF) {
        let target = direction.apply(word, position >> 2) & 0x7F_FFFF;
        let sign = if target >> 22 == 1 { 0x3F80_0000 } else { 0 };
        *unit = (0x4000_0000 | sign | target).to_be_bytes();
    }
}

fn arm64(unit: &mut [u8; 4], position: u32, direction: Direction) {
    const PAGE_BITS: u32 = 0x60FF_FFE0;
    let word = u32::from_le_bytes(*unit);
    if word >> 26 == 0x25 {
        // bl
        let target = direction.apply(word, position >> 2);
        *unit = (0x9400_0000 | target & 0x03FF_FFFF).to_le_bytes();
    } else if word & 0x9F00_0000 == 0x9000_0000 {
        // adrp, within 512 MiB
        let field = (word >> 29) & 3 | (word >> 3) & 0x1F_FFFC;
        if !matches!(field >> 17, 0 | 0xF) {
            return;
        }
        let page = direction.apply(field, position >> 12) & 0x3_FFFF;
        let sign = if page >> 17 == 1 { 0x1C_0000 } else { 0 };
        let page = page | sign;
        *unit = (word & !PAGE_BITS | ((page & 3) << 29) | ((page & 0x1F_FFFC) << 3)).to_le_bytes();
    }
}

fn riscv(data: &mut [u8], position: u32, direction: Direction) -> usize {
    const AUIPC: u32 = 0x17;
    // auipc into x2, the register that marks a packed pair.
    const PACKED: u32 = AUIPC | (2 << 7);

    let mut at = 0;
    while let Some(unit) = data.get_mut(at..).and_then(<[u8]>::first_chunk_mut::<8>) {
        let here = position.wrapping_add(at as u32);
        let [b0, b1, b2, b3, tail @ ..] = *unit;
        let first = u32::from_le_bytes([b0, b1, b2, b3]);
        let register = (first >> 7) & 0x1F;
        if first & 0x7F == 0x6F {
            // jal, converted if the link register is x1 or x5
            if !matches!(register, 1 | 5) {
                at += 2;
                continue;
            }
            [unit[1], unit[2], unit[3]] = match direction {
                Direction::Encode => jal_absolute(first, here),
                Direction::Decode => jal_relative([b1, b2, b3], here),
            };
            at += 4;
            continue;
        }
        if first & 0x7F != AUIPC {
            at += 2;
            continue;
        }
        if register == 0 {
            at += 4;
            continue;
        }

        let (new_first, new_tail) = if register == 2 {
            // Bits 0-19 of the second instruction, with its base register.
            let low = first >> 12;
            let base = first >> 27;
            if low & 3 != 3 || matches!(base, 0 | 2) {
                at += 4;
                continue;
            }
            let (high, immediate) = match direction {
                Direction::Decode => {
                    let distance = u32::from_be_bytes(tail).wrapping_sub(here);
                    (distance.wrapping_add(0x800), distance)
                }
                // Plain data that already looks packed.
                Direction::Encode => {
                    let raw = u32::from_le_bytes(tail);
                    (raw, raw)
                }
            };
            (
                AUIPC | (base << 7) | high & 0xFFFF_F000,
                (low | (immediate << 20)).to_le_bytes(),
            )
        } else {
            let second = u32::from_le_bytes(tail);
            if second & 3 != 3 || (second >> 15) & 0x1F != register {
                at += 6;
                continue;
            }
            let high = first & 0xFFFF_F000;
            let tail = match direction {
                Direction::Encode => high
                    .wrapping_add((second as i32 >> 20) as u32)
                    .wrapping_add(here)
                    .to_be_bytes(),
                Direction::Decode => (high | (second >> 20)).to_le_bytes(),
            };
            (PACKED | (second << 12), tail)
        };
        let [c0, c1, c2, c3] = new_first.to_le_bytes();
        let [c4, c5, c6, c7] = new_tail;
        *unit = [c0, c1, c2, c3, c4, c5, c6, c7];
        at += 8;
    }
    at
}

// Bytes 1 to 3 of a jal with its target as bits 1-20, big-endian, above the
// low half of byte 1.
fn jal_absolute(word: u32, position: u32) -> [u8; 3] {
    let displacement = word & 0xF_F000
        | (((word >> 20) & 1) << 11)
        | (((word >> 21) & 0x3FF) << 1)
        | ((word >> 31) << 20);
    let [_, high, middle, low] = (displacement.wrapping_add(position) >> 1).to_be_bytes();
    [((word >> 8) & 0xF) as u8 | (high << 4), middle, low]
}

fn jal_relative([b1, b2, b3]: [u8; 3], position: u32) -> [u8; 3] {
    let target = u32::from_be_bytes([0, b1 >> 4, b2, b3]) << 1;
    let displacement = target.wrapping_sub(position);
    let word = (u32::from(b1 & 0xF) << 8)
        | displacement & 0xF_F000
        | (((displacement >> 11) & 1) << 20)
        | (((displacement >> 1) & 0x3FF) << 21)
        | (((displacement >> 20) & 1) << 31);
    let [_, b1, b2, b3] = word.to_le_bytes();
    [b1, b2, b3]
}
