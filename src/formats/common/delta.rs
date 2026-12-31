// The Delta filter of `.xz` and 7z for data that comes in pieces.
pub(crate) struct Delta {
    distance: usize,
    // The latest plain bytes, at its position modulo the size.
    history: [u8; 256],
    pos: usize,
}

impl Delta {
    pub(crate) const fn new(distance: usize) -> Self {
        Self {
            distance,
            history: [0; 256],
            pos: 0,
        }
    }

    pub(crate) fn undo(&mut self, data: &mut [u8]) {
        for byte in data {
            let earlier = self.history[self.pos.wrapping_sub(self.distance) % 256];
            *byte = byte.wrapping_add(earlier);
            self.history[self.pos % 256] = *byte;
            self.pos = self.pos.wrapping_add(1);
        }
    }

    #[cfg(all(feature = "edit", feature = "dos"))]
    pub(crate) fn apply(&mut self, data: &mut [u8]) {
        for byte in data {
            let earlier = self.history[self.pos.wrapping_sub(self.distance) % 256];
            self.history[self.pos % 256] = *byte;
            *byte = byte.wrapping_sub(earlier);
            self.pos = self.pos.wrapping_add(1);
        }
    }
}
