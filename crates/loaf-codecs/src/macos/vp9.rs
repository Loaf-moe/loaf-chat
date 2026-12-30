//! What VideoToolbox needs to know of a VP9 stream before it decodes it.

use alloc::vec;

use crate::backend::DecodeFailure;
use crate::macos::bits::{Bits, low_byte};
use crate::macos::bridge::VP9;
use crate::macos::decoder::Configuration;
use crate::picture::Size;

/// The three bytes every VP9 keyframe carries after its first flags.
const SYNC_CODE: u32 = 0x49_83_42;

/// The configuration `frame` states when it is a keyframe, as the `vpcC`
/// atom VideoToolbox opens a decoder from; `None` for any other frame.
pub(crate) fn keyframe_configuration(frame: &[u8]) -> Result<Option<Configuration>, DecodeFailure> {
    match Header::read(&mut Bits::of(frame)) {
        Some(Header::Keyframe(configuration)) => Ok(Some(configuration)),
        Some(Header::Other) => Ok(None),
        None => Err(DecodeFailure::Malformed),
    }
}

/// What a frame's header says of it.
enum Header {
    /// A keyframe, which states the stream's configuration.
    Keyframe(Configuration),
    /// Any other frame.
    Other,
}

impl Header {
    /// Reads a frame's uncompressed header, by section 6.2 of the VP9
    /// specification; `None` when it is no VP9 frame's.
    fn read(bits: &mut Bits<'_>) -> Option<Self> {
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
        let odd_profile = profile == 1 || profile == 3;
        let bit_depth = if profile >= 2 {
            if bits.flag()? { 12_u32 } else { 10 }
        } else {
            8
        };
        let colour_space = bits.number(3)?;
        let (full_range, subsampled_across, subsampled_down) = if colour_space == 7 {
            // sRGB is full range 4:4:4.
            if odd_profile {
                bits.skip(1)?;
            }
            (1, 0, 0)
        } else {
            let range = bits.number(1)?;
            if odd_profile {
                let across = bits.number(1)?;
                let down = bits.number(1)?;
                bits.skip(1)?;
                (range, across, down)
            } else {
                (range, 1, 1)
            }
        };
        let width = bits.number(16)?.checked_add(1)?;
        let height = bits.number(16)?.checked_add(1)?;
        // The atom's numbering: 1 is 4:2:0, 2 is 4:2:2, 3 is 4:4:4.
        let chroma = match (subsampled_across, subsampled_down) {
            (1, 1) => 1_u32,
            (1, 0) => 2,
            _ => 3,
        };
        // Primaries, transfer and matrix by the numbers of ISO/IEC 23001-8.
        let (primaries, transfer, matrix) = match colour_space {
            1 | 3 => (6, 6, 6),
            2 => (1, 1, 1),
            4 => (7, 7, 7),
            5 => (9, 14, 9),
            7 => (1, 13, 0),
            _ => (2, 2, 2),
        };
        let payload = vec![
            // Version 1, no flags.
            1,
            0,
            0,
            0,
            low_byte(profile),
            // The level, which VideoToolbox does not read.
            0,
            low_byte((bit_depth << 4_u32) | (chroma << 1_u32) | full_range),
            primaries,
            transfer,
            matrix,
            // VP9 has no initialisation data.
            0,
            0,
        ];
        Some(Self::Keyframe(Configuration::Atom {
            codec: VP9,
            size: Size::new(width, height)?,
            name: "vpcC",
            payload,
        }))
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;
    use crate::macos::decoder::Configuration;
    use crate::picture::Size;
    use crate::samples;

    #[test]
    fn a_keyframe_gives_the_stream_configuration() {
        let frames = samples::frames(samples::VP9);

        let configuration = keyframe_configuration(frames[0]).unwrap().unwrap();

        let Configuration::Atom {
            codec: _,
            size,
            name,
            payload,
        } = configuration
        else {
            panic!("expected an atom");
        };
        assert_eq!(size, Size::new(128, 72).unwrap());
        assert_eq!(name, "vpcC");
        // Version 1; profile 0; 8 bits, 4:2:0, video range; colours unspecified.
        assert_eq!(payload, [1, 0, 0, 0, 0, 0, 0x82, 2, 2, 2, 0, 0]);
    }

    #[test]
    fn a_delta_frame_gives_none() {
        let frames = samples::frames(samples::VP9);

        assert!(keyframe_configuration(frames[1]).unwrap().is_none());
    }

    #[test]
    fn bytes_that_are_no_frame_are_malformed() {
        keyframe_configuration(&[0x00; 16]).unwrap_err();
    }
}
