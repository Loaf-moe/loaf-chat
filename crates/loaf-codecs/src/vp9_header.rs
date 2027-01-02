//! The start of a VP9 frame's header: whether it is a keyframe, and what a
//! keyframe says of its stream's samples.

use crate::bits::Bits;

/// The three bytes every VP9 keyframe carries after its first flags.
const SYNC_CODE: u32 = 0x49_83_42;

/// The colour space number that says the samples are sRGB.
pub(crate) const SRGB: u32 = 7;

/// What the start of a frame's header says of it.
pub(crate) enum FrameStart {
    /// A keyframe, which states the stream's configuration.
    Keyframe(KeyframeStart),
    /// Any other frame.
    Other,
}

/// What a keyframe's header says before its chroma layout and size.
pub(crate) struct KeyframeStart {
    /// The profile.
    #[cfg_attr(
        not(target_os = "macos"),
        expect(dead_code, reason = "only the atom VideoToolbox is opened from repeats it")
    )]
    pub profile: u32,
    /// How many bits a sample has.
    #[cfg_attr(
        not(target_os = "macos"),
        expect(dead_code, reason = "only the atom VideoToolbox is opened from repeats it")
    )]
    pub bit_depth: u32,
    /// The colour space, by VP9's own numbers.
    pub colour_space: u32,
    /// Whether the samples use every value from 0 to 255.
    pub is_full_range: bool,
}

impl FrameStart {
    /// Reads a frame's uncompressed header as far as a keyframe's colour
    /// range, by section 6.2 of the VP9 specification, leaving `bits` at
    /// what follows; `None` when it is no VP9 frame's.
    pub(crate) fn read(bits: &mut Bits<'_>) -> Option<Self> {
        if bits.number(2)? != 2 {
            return None;
        }
        let profile = bits.number(1)? | (bits.number(1)? << 1_u32);
        if profile == 3 {
            bits.skip(1)?;
        }
        let shows_an_earlier_frame = bits.flag()?;
        if shows_an_earlier_frame || bits.number(1)? != 0 {
            return Some(Self::Other);
        }
        // Whether it is shown, and whether it is error resilient.
        bits.skip(2)?;
        if bits.number(24)? != SYNC_CODE {
            return None;
        }
        let bit_depth = if profile >= 2 {
            if bits.flag()? { 12_u32 } else { 10 }
        } else {
            8
        };
        let colour_space = bits.number(3)?;
        // sRGB has no range bit: it is full range.
        let is_full_range = colour_space == SRGB || bits.flag()?;
        Some(Self::Keyframe(KeyframeStart {
            profile,
            bit_depth,
            colour_space,
            is_full_range,
        }))
    }
}

/// The primaries, transfer and matrix a VP9 colour space stands for, by
/// the numbers of ITU-T H.273; 2 is unspecified.
pub(crate) const fn colour_codes(colour_space: u32) -> (u8, u8, u8) {
    match colour_space {
        1 | 3 => (6, 6, 6),
        2 => (1, 1, 1),
        4 => (7, 7, 7),
        5 => (9, 14, 9),
        SRGB => (1, 13, 0),
        _ => (2, 2, 2),
    }
}
