//! What VideoToolbox needs to know of an AV1 stream before it decodes it,
//! and the stream's units as it takes them.

use alloc::vec;
use alloc::vec::Vec;

use crate::backend::DecodeFailure;
use crate::macos::bits::{Bits, low_byte};
use crate::macos::bridge::AV1;
use crate::macos::decoder::Configuration;
use crate::picture::Size;

/// The kind of unit that states the stream's configuration.
const SEQUENCE_HEADER: u8 = 1;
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

/// The kind of the first unit of `units`, the unit whole, and what follows
/// it; `None` when it is cut short or does not state its size.
fn first_unit(units: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let header = *units.first()?;
    let kind = (header >> 3_u8) & 0x0F;
    let has_size = header & 0x02 != 0;
    if !has_size {
        return None;
    }
    let (size, payload_at) = size_after(units, payload_start(header))?;
    let end = payload_at.checked_add(size)?;
    let (unit, following) = units.split_at_checked(end)?;
    Some((kind, unit, following))
}

/// Where a unit's size is written: after its header and the header's
/// extension, when it has one.
const fn payload_start(header: u8) -> usize {
    if header & 0x04 == 0 { 1 } else { 2 }
}

/// The size written at `at` in `unit`, seven bits to a byte, least
/// significant first, and where the bytes it counts start.
fn size_after(unit: &[u8], at: usize) -> Option<(usize, usize)> {
    let mut size = 0_usize;
    let mut cursor = at;
    for shift in (0_u32..).step_by(7).take(8) {
        let byte = *unit.get(cursor)?;
        cursor = cursor.checked_add(1)?;
        size |= usize::from(byte & 0x7F).checked_shl(shift)?;
        if byte & 0x80 == 0 {
            return Some((size, cursor));
        }
    }
    None
}

/// The `av1C` atom for the stream `sequence_header` (the whole unit)
/// describes.
fn configuration_of(sequence_header: &[u8]) -> Option<Configuration> {
    let (_, payload_at) = size_after(sequence_header, payload_start(*sequence_header.first()?))?;
    let read = SequenceHeader::read(sequence_header.get(payload_at..)?)?;
    let mut payload = vec![
        // The marker bit and version 1.
        0x81,
        low_byte((read.profile << 5_u32) | read.level),
        low_byte(
            (read.tier << 7_u32)
                | (read.colour.high_bit_depth << 6_u32)
                | (read.colour.twelve_bit << 5_u32)
                | (read.colour.monochrome << 4_u32)
                | (read.colour.subsampled_across << 3_u32)
                | (read.colour.subsampled_down << 2_u32)
                | read.colour.chroma_position,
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

/// What the `av1C` atom repeats from a sequence header.
struct SequenceHeader {
    /// The profile.
    profile: u32,
    /// The level of the first operating point.
    level: u32,
    /// The tier of the first operating point.
    tier: u32,
    /// The largest size a frame of the stream has.
    size: Size,
    /// How the stream's samples are laid out.
    colour: Colour,
}

/// A sequence header's colour configuration, as the `av1C` atom repeats it.
struct Colour {
    /// 1 when samples are deeper than 8 bits.
    high_bit_depth: u32,
    /// 1 when samples are 12 bits deep.
    twelve_bit: u32,
    /// 1 when the stream has no chroma.
    monochrome: u32,
    /// 1 when chroma has half the columns.
    subsampled_across: u32,
    /// 1 when chroma has half the rows.
    subsampled_down: u32,
    /// Where chroma samples sit among luma samples.
    chroma_position: u32,
}

impl SequenceHeader {
    /// Reads a sequence header's payload, by section 5.5 of the AV1
    /// specification.
    fn read(payload: &[u8]) -> Option<Self> {
        let mut bits = Bits::of(payload);
        let profile = bits.number(3)?;
        // Whether it is a still picture.
        bits.skip(1)?;
        let reduced = bits.flag()?;
        let (level, tier) = if reduced {
            (bits.number(5)?, 0)
        } else {
            operating_points(&mut bits)?
        };
        let width_bits = bits.number(4)?.checked_add(1)?;
        let height_bits = bits.number(4)?.checked_add(1)?;
        let width = bits.number(width_bits)?.checked_add(1)?;
        let height = bits.number(height_bits)?.checked_add(1)?;
        if !reduced && bits.flag()? {
            // The lengths of frame ids.
            bits.skip(7)?;
        }
        // Superblock size, filter intra, intra edge filter.
        bits.skip(3)?;
        if !reduced {
            // Interintra, masked compound, warped motion, dual filter.
            bits.skip(4)?;
            let has_order_hint = bits.flag()?;
            if has_order_hint {
                // Joint compound and reference frame motion vectors.
                bits.skip(2)?;
            }
            let chooses_screen_content = bits.flag()?;
            let forces_screen_content = chooses_screen_content || bits.flag()?;
            if forces_screen_content && !bits.flag()? {
                // Whether motion vectors are whole numbers.
                bits.skip(1)?;
            }
            if has_order_hint {
                bits.skip(3)?;
            }
        }
        // Superresolution, the constrained directional filter, loop restoration.
        bits.skip(3)?;
        let colour = Colour::read(&mut bits, profile)?;
        Some(Self {
            profile,
            level,
            tier,
            size: Size::new(width, height)?,
            colour,
        })
    }
}

impl Colour {
    /// Reads a sequence header's colour configuration, by section 5.5.2
    /// of the AV1 specification.
    fn read(bits: &mut Bits<'_>, profile: u32) -> Option<Self> {
        let high_bit_depth = bits.number(1)?;
        let twelve_bit = if profile == 2 && high_bit_depth == 1 {
            bits.number(1)?
        } else {
            0
        };
        let monochrome = if profile == 1 { 0 } else { bits.number(1)? };
        let (primaries, transfer, matrix) = if bits.flag()? {
            (bits.number(8)?, bits.number(8)?, bits.number(8)?)
        } else {
            (2, 2, 2)
        };
        let (subsampled_across, subsampled_down, chroma_position) = if monochrome == 1 {
            // The colour range.
            bits.skip(1)?;
            (1, 1, 0)
        } else if (primaries, transfer, matrix) == (1, 13, 0) {
            // sRGB is 4:4:4.
            (0, 0, 0)
        } else {
            // The colour range.
            bits.skip(1)?;
            let (across, down) = match profile {
                0 => (1, 1),
                1 => (0, 0),
                _ if twelve_bit == 1 => {
                    let across = bits.number(1)?;
                    (across, if across == 1 { bits.number(1)? } else { 0 })
                }
                _ => (1, 0),
            };
            let position = if (across, down) == (1, 1) { bits.number(2)? } else { 0 };
            (across, down, position)
        };
        Some(Self {
            high_bit_depth,
            twelve_bit,
            monochrome,
            subsampled_across,
            subsampled_down,
            chroma_position,
        })
    }
}

/// Reads a full sequence header's timing and operating points, and gives
/// the level and tier of the first point.
fn operating_points(bits: &mut Bits<'_>) -> Option<(u32, u32)> {
    let mut decoder_model_delay_bits = None;
    let has_timing = bits.flag()?;
    if has_timing {
        // Units in a display tick, and the time scale.
        bits.skip(32)?;
        bits.skip(32)?;
        let equal_picture_interval = bits.flag()?;
        if equal_picture_interval {
            // Ticks a picture, as zeros, a one, then as many bits again.
            let mut zeros = 0_u32;
            while !bits.flag()? {
                zeros = zeros.checked_add(1)?;
            }
            bits.skip(zeros)?;
        }
        let has_decoder_model = bits.flag()?;
        if has_decoder_model {
            decoder_model_delay_bits = Some(bits.number(5)?.checked_add(1)?);
            // Units in a decoding tick, and two more lengths.
            bits.skip(32)?;
            bits.skip(10)?;
        }
    }
    let has_display_delay = bits.flag()?;
    let points = bits.number(5)?.checked_add(1)?;
    let mut first = None;
    for _ in 0..points {
        // Which layers the point decodes.
        bits.skip(12)?;
        let level = bits.number(5)?;
        let tier = if level > 7 { bits.number(1)? } else { 0 };
        first.get_or_insert((level, tier));
        if let Some(delay_bits) = decoder_model_delay_bits
            && bits.flag()?
        {
            bits.skip(delay_bits)?;
            bits.skip(delay_bits)?;
            bits.skip(1)?;
        }
        if has_display_delay && bits.flag()? {
            bits.skip(4)?;
        }
    }
    first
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
