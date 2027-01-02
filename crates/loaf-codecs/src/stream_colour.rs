//! What a frame of a stream says of the colour of the stream's pictures.

use kodecs_h264::SpsMetadata;

use crate::annex_b::{self, UnitKind};
use crate::av1_header::{self, SEQUENCE_HEADER, SequenceHeader};
use crate::bits::Bits;
use crate::colour::{Matrix, MatrixNotDrawn, Range, StreamColour};
use crate::picture::Codec;
use crate::vp9_header::{self, FrameStart};

/// What `frame` of a `codec` stream says of the colour of the pictures
/// from it on: `Ok(None)` for a frame that does not restate the stream's
/// configuration, as no frame but a keyframe does.
///
/// # Errors
///
/// [`MatrixNotDrawn`] when the frame names a matrix nothing here draws.
pub(crate) fn stated_by(codec: Codec, frame: &[u8]) -> Result<Option<StreamColour>, MatrixNotDrawn> {
    match codec {
        Codec::H264 => stated_by_h264(frame),
        // VP8 has one colour: a keyframe's colour space bit is 0 for
        // BT.601, and its other value is reserved (RFC 6386, 9.2).
        Codec::Vp8 => Ok(Some(StreamColour {
            matrix: Some(Matrix::Bt601),
            range: Some(Range::Limited),
        })),
        Codec::Vp9 => stated_by_vp9(frame),
        Codec::Av1 => stated_by_av1(frame),
    }
}

/// What the sequence parameter set in `access_unit` says, when it has one.
/// A set whose colour can't be read states none.
fn stated_by_h264(access_unit: &[u8]) -> Result<Option<StreamColour>, MatrixNotDrawn> {
    let Some(set) = annex_b::units(access_unit).find(|unit| UnitKind::of(unit) == Some(UnitKind::SequenceParameters))
    else {
        return Ok(None);
    };
    let signal = SpsMetadata::parse(set, set.len())
        .ok()
        .and_then(|read| read.vui.ok().flatten())
        .and_then(|usability| usability.video_signal);
    let Some(signal) = signal else {
        return Ok(Some(StreamColour::UNSTATED));
    };
    let matrix = match signal.colour {
        Some(described) => Matrix::named_by(described.matrix)?,
        None => None,
    };
    Ok(Some(StreamColour {
        matrix,
        range: Some(Range::from_full_range_flag(signal.full_range)),
    }))
}

/// What `frame` says when it is a VP9 keyframe.
fn stated_by_vp9(frame: &[u8]) -> Result<Option<StreamColour>, MatrixNotDrawn> {
    let Some(FrameStart::Keyframe(start)) = FrameStart::read(&mut Bits::of(frame)) else {
        return Ok(None);
    };
    let (_, _, matrix) = vp9_header::colour_codes(start.colour_space);
    Ok(Some(StreamColour {
        matrix: Matrix::named_by(matrix)?,
        range: Some(Range::from_full_range_flag(start.is_full_range)),
    }))
}

/// What the sequence header in `temporal_unit` says, when it has one.
fn stated_by_av1(temporal_unit: &[u8]) -> Result<Option<StreamColour>, MatrixNotDrawn> {
    let mut rest = temporal_unit;
    while let Some((kind, unit, following)) = av1_header::first_unit(rest) {
        if kind == SEQUENCE_HEADER {
            let Some(header) = SequenceHeader::of(unit) else {
                return Ok(None);
            };
            // A number past a byte is no matrix of the table either.
            let code = u8::try_from(header.samples.matrix).unwrap_or(u8::MAX);
            return Ok(Some(StreamColour {
                matrix: Matrix::named_by(code)?,
                range: Some(Range::from_full_range_flag(header.samples.is_full_range)),
            }));
        }
        rest = following;
    }
    Ok(None)
}

#[cfg(test)]
mod unit_tests {
    use super::*;
    use crate::backend::EncoderBackend as _;
    use crate::colour::Colour;
    use crate::encoder::{EncoderConfig, Keyframe};
    use crate::picture::{Bitrate, FrameRate, Size};
    use crate::samples;
    use crate::software::h264::SoftwareEncoder;

    /// What a stream states when it names `matrix` and `range`.
    fn stating(matrix: Matrix, range: Range) -> StreamColour {
        Colour::new(matrix, range).into()
    }

    #[test]
    fn the_software_encoder_writes_its_pictures_colour_into_the_stream() {
        let size = Size::new(64, 48).unwrap();
        for colour in [
            Colour::new(Matrix::Bt601, Range::Limited),
            Colour::new(Matrix::Bt709, Range::Full),
            Colour::new(Matrix::Bt2020, Range::Limited),
            Colour::new(Matrix::Smpte240m, Range::Full),
        ] {
            let config = EncoderConfig::new(
                size,
                colour,
                FrameRate::new(30).unwrap(),
                Bitrate::new(500_000).unwrap(),
            );
            let mut encoder = SoftwareEncoder::open(&config).unwrap();
            let picture = samples::gradient_of(size, colour, 0);

            let keyframe = encoder.encode(&picture, Keyframe::Forced).unwrap().unwrap();
            let delta = encoder.encode(&picture, Keyframe::AsNeeded).unwrap().unwrap();

            assert_eq!(stated_by(Codec::H264, &keyframe.data), Ok(Some(colour.into())));
            assert_eq!(
                stated_by(Codec::H264, &delta.data),
                Ok(None),
                "a delta frame restates nothing"
            );
        }
    }

    #[test]
    fn a_vp9_keyframe_states_its_matrix_and_range() {
        let labelled = samples::frames(samples::VP9_BT709_FULL);
        let unlabelled = samples::frames(samples::VP9);

        assert_eq!(
            stated_by(Codec::Vp9, labelled[0]),
            Ok(Some(stating(Matrix::Bt709, Range::Full)))
        );
        // ffmpeg wrote no colour space, and the range bit every keyframe has.
        assert_eq!(
            stated_by(Codec::Vp9, unlabelled[0]),
            Ok(Some(StreamColour {
                matrix: None,
                range: Some(Range::Limited)
            }))
        );
        assert_eq!(stated_by(Codec::Vp9, unlabelled[1]), Ok(None));
    }

    #[test]
    fn an_av1_sequence_header_states_its_matrix_and_range() {
        let labelled = samples::frames(samples::AV1_BT2020_FULL);
        let unlabelled = samples::frames(samples::AV1);

        assert_eq!(
            stated_by(Codec::Av1, labelled[0]),
            Ok(Some(stating(Matrix::Bt2020, Range::Full)))
        );
        assert_eq!(
            stated_by(Codec::Av1, unlabelled[0]),
            Ok(Some(StreamColour {
                matrix: None,
                range: Some(Range::Limited)
            }))
        );
        assert_eq!(stated_by(Codec::Av1, unlabelled[1]), Ok(None));
    }

    #[test]
    fn a_matrix_nothing_draws_is_told_apart_from_none() {
        // A VP9 keyframe of profile 0 that says its samples are sRGB:
        // marker, profile 0, a shown keyframe, the sync code, then colour
        // space 7.
        let srgb = [0x82, 0x49, 0x83, 0x42, 0xE0, 0, 0, 0, 0];

        assert_eq!(stated_by(Codec::Vp9, &srgb), Err(MatrixNotDrawn { code: 0 }));
    }
}
