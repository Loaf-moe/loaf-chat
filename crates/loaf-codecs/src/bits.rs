//! Reading a codec header a few bits at a time.

/// A header's bits, read from the most significant of each byte.
pub(crate) struct Bits<'header> {
    /// The header.
    bytes: &'header [u8],
    /// How many bits have been read.
    read: usize,
}

impl<'header> Bits<'header> {
    /// The bits of `bytes`, from its first.
    pub(crate) const fn of(bytes: &'header [u8]) -> Self {
        Self { bytes, read: 0 }
    }

    /// The next `count` bits as a number; `None` when the header ends
    /// first. `count` is at most 32.
    pub(crate) fn number(&mut self, count: u32) -> Option<u32> {
        let mut value = 0_u32;
        for _ in 0..count {
            let byte = *self.bytes.get(self.read.checked_div(8)?)?;
            let place = u32::try_from(self.read.checked_rem(8)?).ok()?;
            let bit = (u32::from(byte) >> 7_u32.checked_sub(place)?) & 1;
            value = (value << 1_u32) | bit;
            self.read = self.read.checked_add(1)?;
        }
        Some(value)
    }

    /// The next bit as a flag.
    pub(crate) fn flag(&mut self) -> Option<bool> {
        Some(self.number(1)? == 1)
    }

    /// Passes over the next `count` bits.
    pub(crate) fn skip(&mut self, count: u32) -> Option<()> {
        self.number(count).map(|_| ())
    }
}

/// The lowest eight bits of `value`.
#[cfg(target_os = "macos")]
pub(crate) fn low_byte(value: u32) -> u8 {
    u8::try_from(value & 0xFF).unwrap_or(u8::MAX)
}
