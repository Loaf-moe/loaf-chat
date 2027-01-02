//! H.264 access units as a decoder is fed them: NAL units after start
//! codes (Annex B).

use core::iter;

/// The three bytes every start code ends with.
const START_CODE: [u8; 3] = [0, 0, 1];

/// The NAL units of `stream` in order, each without its start code.
pub(crate) fn units(stream: &[u8]) -> impl Iterator<Item = &[u8]> {
    let mut rest = stream;
    iter::from_fn(move || {
        let after = rest.get(start_code_end(rest)?..)?;
        let end = start_code(after).unwrap_or(after.len());
        let (unit, following) = after.split_at_checked(end)?;
        rest = following;
        Some(without_zeros_at_the_end(unit))
    })
}

/// Where the first start code of `stream` starts.
fn start_code(stream: &[u8]) -> Option<usize> {
    stream.windows(START_CODE.len()).position(|bytes| bytes == START_CODE)
}

/// Where the first start code of `stream` ends.
fn start_code_end(stream: &[u8]) -> Option<usize> {
    start_code(stream)?.checked_add(START_CODE.len())
}

/// `unit` up to its last byte that isn't zero. A unit never ends in a zero
/// byte, so one before the next start code is that code's own first byte.
fn without_zeros_at_the_end(unit: &[u8]) -> &[u8] {
    let kept = unit
        .iter()
        .rposition(|byte| *byte != 0)
        .map_or(0, |last| last.saturating_add(1));
    unit.get(..kept).unwrap_or(unit)
}

/// What a NAL unit carries, as far as Loaf tells units apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UnitKind {
    /// A sequence parameter set.
    SequenceParameters,
    /// A picture parameter set.
    PictureParameters,
    /// A slice of a picture a stream can start from (an IDR picture).
    KeySlice,
    /// Anything else.
    Other,
}

impl UnitKind {
    /// What `unit` carries; `None` for an empty unit.
    pub(crate) fn of(unit: &[u8]) -> Option<Self> {
        let header = unit.first()?;
        Some(match header & 0x1F {
            7 => Self::SequenceParameters,
            8 => Self::PictureParameters,
            5 => Self::KeySlice,
            _ => Self::Other,
        })
    }
}

#[cfg(test)]
mod unit_tests {
    use alloc::vec::Vec;

    use super::*;

    #[test]
    fn units_are_split_at_three_and_four_byte_start_codes() {
        let stream = [0, 0, 0, 1, 0x67, 1, 2, 0, 0, 1, 0x68, 3, 0, 0, 0, 1, 0x65, 4, 5];

        let found: Vec<&[u8]> = units(&stream).collect();

        assert_eq!(found, [&[0x67, 1, 2][..], &[0x68, 3], &[0x65, 4, 5]]);
    }

    #[test]
    fn bytes_before_the_first_start_code_are_no_unit() {
        let found: Vec<&[u8]> = units(&[9, 9, 0, 0, 1, 0x41, 7]).collect();

        assert_eq!(found, [&[0x41, 7][..]]);
    }

    #[test]
    fn a_stream_with_no_start_code_has_no_units() {
        assert_eq!(units(&[1, 2, 3, 4]).count(), 0);
    }

    #[test]
    fn a_unit_is_named_by_its_first_byte() {
        assert_eq!(UnitKind::of(&[0x67, 1]), Some(UnitKind::SequenceParameters));
        assert_eq!(UnitKind::of(&[0x68]), Some(UnitKind::PictureParameters));
        assert_eq!(UnitKind::of(&[0x65]), Some(UnitKind::KeySlice));
        assert_eq!(UnitKind::of(&[0x41]), Some(UnitKind::Other));
        assert_eq!(UnitKind::of(&[]), None);
    }
}
