//! What VideoToolbox needs to know of an AV1 stream before it decodes it,
//! and the stream's units as it takes them.

use alloc::vec;
use alloc::vec::Vec;

use crate::av1_header::{SEQUENCE_HEADER, SequenceHeader, first_unit};
use crate::backend::DecodeFailure;
use crate::bits::low_byte;
use crate::macos::bridge::AV1;
use crate::macos::decoder::Configuration;

/// The kind of unit that only marks where a temporal unit starts.
const TEMPORAL_DELIMITER: u8 = 2;

/// The configuration `temporal_unit` states when it carries a sequence
/// header, as the `av1C` atom VideoToolbox opens a decoder from, and the
/// unit as VideoToolbox takes it: without its temporal delimiters.
pub(crate) fn parts_of(temporal_unit: &[u8]) -> Result<(Option<Configuration>, Vec<u8>), DecodeFailure> {
    let mut configuration = None;
    let mut sample = Vec::with_capacity(temporal_unit.len());
    let mut rest = temporal_unit;
    while !rest.is_empty() {
        let (kind, unit, following) = first_unit(rest).ok_or(DecodeFailure::Malformed)?;
        if kind == SEQUENCE_HEADER {
            configuration = Some(configuration_of(unit).ok_or(DecodeFailure::Malformed)?);
        }
        if kind != TEMPORAL_DELIMITER {
            sample.extend_from_slice(unit);
        }
        rest = following;
    }
    Ok((configuration, sample))
}

/// The `av1C` atom for the stream `sequence_header` (the whole unit)
/// describes.
fn configuration_of(sequence_header: &[u8]) -> Option<Configuration> {
    let read = SequenceHeader::of(sequence_header)?;
    let mut payload = vec![
        // The marker bit and version 1.
        0x81,
        low_byte((read.profile << 5_u32) | read.level),
        low_byte(
            (read.tier << 7_u32)
                | (read.samples.high_bit_depth << 6_u32)
                | (read.samples.twelve_bit << 5_u32)
                | (read.samples.monochrome << 4_u32)
                | (read.samples.subsampled_across << 3_u32)
                | (read.samples.subsampled_down << 2_u32)
                | read.samples.chroma_position,
        ),
        // No initial presentation delay.
        0,
    ];
    payload.extend_from_slice(sequence_header);
    Some(Configuration::Atom {
        codec: AV1,
        size: read.size,
        name: "av1C",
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
    fn the_first_unit_gives_the_stream_configuration() {
        let units = samples::frames(samples::AV1);

        let (configuration, sample) = parts_of(units[0]).unwrap();

        let Some(Configuration::Atom {
            codec: _,
            size,
            name,
            payload,
        }) = configuration
        else {
            panic!("expected an atom");
        };
        assert_eq!(size, Size::new(128, 72).unwrap());
        assert_eq!(name, "av1C");
        // Marker and version 1; main profile; 8 bits, 4:2:0.
        assert_eq!(payload[0], 0x81);
        assert_eq!(payload[1] >> 5_u8, 0);
        assert_eq!(payload[2] & 0x7C, 0x0C);
        // The sample has no temporal delimiter, which is the unit's first two bytes.
        assert_eq!(sample, units[0][2..]);
    }

    #[test]
    fn a_later_unit_gives_no_configuration() {
        let units = samples::frames(samples::AV1);

        let (configuration, _) = parts_of(units[1]).unwrap();

        assert!(configuration.is_none());
    }

    #[test]
    fn a_unit_cut_short_is_malformed() {
        let units = samples::frames(samples::AV1);

        let half = units[0].len().div_ceil(2);

        parts_of(&units[0][..half]).unwrap_err();
    }
}
