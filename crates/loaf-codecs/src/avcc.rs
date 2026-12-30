//! H.264 access units as VideoToolbox frames them: each unit after its
//! length.

use alloc::vec::Vec;

use crate::encoder::FrameKind;
use crate::error::BackendError;

/// What goes before each unit of an Annex B stream.
const START_CODE: [u8; 4] = [0, 0, 0, 1];

/// The access unit in `sample`, whose units each follow a length of
/// `length_bytes` bytes, as an Annex B stream. A keyframe starts with
/// `parameter_sets`, which VideoToolbox keeps out of its samples.
pub(crate) fn to_annex_b(
    sample: &[u8],
    length_bytes: usize,
    parameter_sets: &[Vec<u8>],
    kind: FrameKind,
) -> Result<Vec<u8>, BackendError> {
    let mut stream = Vec::with_capacity(sample.len().saturating_add(64));
    if kind == FrameKind::Key {
        for set in parameter_sets {
            stream.extend_from_slice(&START_CODE);
            stream.extend_from_slice(set);
        }
    }
    let mut rest = sample;
    while !rest.is_empty() {
        let (length, after) = rest
            .split_at_checked(length_bytes)
            .ok_or(BackendError::TruncatedSample)?;
        // The length is written most significant byte first.
        let length = length
            .iter()
            .try_fold(0_usize, |length, byte| {
                length.checked_mul(256)?.checked_add(usize::from(*byte))
            })
            .ok_or(BackendError::TruncatedSample)?;
        let (unit, following) = after.split_at_checked(length).ok_or(BackendError::TruncatedSample)?;
        stream.extend_from_slice(&START_CODE);
        stream.extend_from_slice(unit);
        rest = following;
    }
    Ok(stream)
}

/// `units` one after another, each after its length in four bytes.
pub(crate) fn from_units<'unit>(units: impl IntoIterator<Item = &'unit [u8]>) -> Vec<u8> {
    let mut sample = Vec::new();
    for unit in units {
        // A unit is far shorter than four bytes can count.
        let length = u32::try_from(unit.len()).unwrap_or(u32::MAX);
        sample.extend((0..4_u32).rev().map(|byte| low_byte(length >> byte.saturating_mul(8))));
        sample.extend_from_slice(unit);
    }
    sample
}

/// The lowest eight bits of `value`.
fn low_byte(value: u32) -> u8 {
    u8::try_from(value & 0xFF).unwrap_or(u8::MAX)
}

#[cfg(test)]
mod unit_tests {
    use alloc::vec;
    use alloc::vec::Vec;

    use super::*;
    use crate::encoder::FrameKind;
    use crate::error::BackendError;

    #[test]
    fn avcc_lengths_become_start_codes() {
        let sample = [0, 0, 0, 2, 0x41, 0xAA, 0, 0, 0, 1, 0x06];

        let stream = to_annex_b(&sample, 4, &[], FrameKind::Delta).unwrap();

        assert_eq!(stream, [0, 0, 0, 1, 0x41, 0xAA, 0, 0, 0, 1, 0x06]);
    }

    #[test]
    fn a_keyframe_starts_with_its_parameter_sets() {
        let sets: [Vec<u8>; 2] = [vec![0x67, 1], vec![0x68, 2]];

        let stream = to_annex_b(&[0, 1, 0x65], 2, &sets, FrameKind::Key).unwrap();

        assert_eq!(stream, [0, 0, 0, 1, 0x67, 1, 0, 0, 0, 1, 0x68, 2, 0, 0, 0, 1, 0x65]);
    }

    #[test]
    fn a_delta_frame_leaves_the_parameter_sets_out() {
        let sets: [Vec<u8>; 1] = [vec![0x67, 1]];

        let stream = to_annex_b(&[0, 1, 0x41], 2, &sets, FrameKind::Delta).unwrap();

        assert_eq!(stream, [0, 0, 0, 1, 0x41]);
    }

    #[test]
    fn a_sample_shorter_than_its_length_is_malformed() {
        let outcome = to_annex_b(&[0, 0, 0, 9, 0x41], 4, &[], FrameKind::Delta);

        assert!(matches!(outcome, Err(BackendError::TruncatedSample)), "{outcome:?}");
    }

    #[test]
    fn units_are_written_after_their_lengths() {
        let units: [&[u8]; 2] = [&[0x65, 1, 2], &[0x06]];

        assert_eq!(from_units(units), [0, 0, 0, 3, 0x65, 1, 2, 0, 0, 0, 1, 0x06]);
    }
}
