//! What VideoToolbox needs to know of a VP9 stream before it decodes it.

use alloc::vec;

use crate::backend::DecodeFailure;
use crate::bits::{Bits, low_byte};
use crate::macos::bridge::VP9;
use crate::macos::decoder::Configuration;
use crate::picture::Size;
use crate::vp9_header::{self, FrameStart, KeyframeStart, SRGB};

/// The configuration `frame` states when it is a keyframe, as the `vpcC`
/// atom VideoToolbox opens a decoder from; `None` for any other frame.
pub(crate) fn keyframe_configuration(frame: &[u8]) -> Result<Option<Configuration>, DecodeFailure> {
    let mut bits = Bits::of(frame);
    match FrameStart::read(&mut bits) {
        Some(FrameStart::Keyframe(start)) => atom_of(&start, &mut bits).map(Some).ok_or(DecodeFailure::Malformed),
        Some(FrameStart::Other) => Ok(None),
        None => Err(DecodeFailure::Malformed),
    }
}

/// The `vpcC` atom for the keyframe whose header starts with `start` and
/// goes on in `bits`, by section 6.2 of the VP9 specification.
fn atom_of(start: &KeyframeStart, bits: &mut Bits<'_>) -> Option<Configuration> {
    let odd_profile = start.profile == 1 || start.profile == 3;
    let (subsampled_across, subsampled_down) = if start.colour_space == SRGB {
        // sRGB is 4:4:4.
        if odd_profile {
            bits.skip(1)?;
        }
        (0, 0)
    } else if odd_profile {
        let across = bits.number(1)?;
        let down = bits.number(1)?;
        bits.skip(1)?;
        (across, down)
    } else {
        (1, 1)
    };
    let width = bits.number(16)?.checked_add(1)?;
    let height = bits.number(16)?.checked_add(1)?;
    // The atom's numbering: 1 is 4:2:0, 2 is 4:2:2, 3 is 4:4:4.
    let chroma = match (subsampled_across, subsampled_down) {
        (1, 1) => 1_u32,
        (1, 0) => 2,
        _ => 3,
    };
    let (primaries, transfer, matrix) = vp9_header::colour_codes(start.colour_space);
    let payload = vec![
        // Version 1, no flags.
        1,
        0,
        0,
        0,
        low_byte(start.profile),
        // The level, which VideoToolbox does not read.
        0,
        low_byte((start.bit_depth << 4_u32) | (chroma << 1_u32) | u32::from(start.is_full_range)),
        primaries,
        transfer,
        matrix,
        // VP9 has no initialisation data.
        0,
        0,
    ];
    Some(Configuration::Atom {
        codec: VP9,
        size: Size::new(width, height)?,
        name: "vpcC",
        payload,
    })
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
