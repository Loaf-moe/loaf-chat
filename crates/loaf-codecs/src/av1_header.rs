//! An AV1 stream's units, and what its sequence header says of the stream.

use crate::bits::Bits;
use crate::picture::Size;

/// The kind of unit that states the stream's configuration.
pub(crate) const SEQUENCE_HEADER: u8 = 1;

/// The kind of the first unit of `units`, the unit whole, and what follows
/// it; `None` when it is cut short or does not state its size.
pub(crate) fn first_unit(units: &[u8]) -> Option<(u8, &[u8], &[u8])> {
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

/// What a sequence header says of its stream.
#[cfg_attr(
    not(target_os = "macos"),
    expect(dead_code, reason = "only the atom VideoToolbox is opened from repeats the rest")
)]
pub(crate) struct SequenceHeader {
    /// The profile.
    pub profile: u32,
    /// The level of the first operating point.
    pub level: u32,
    /// The tier of the first operating point.
    pub tier: u32,
    /// The largest size a frame of the stream has.
    pub size: Size,
    /// The stream's samples.
    pub samples: Samples,
}

/// A sequence header's colour configuration.
#[cfg_attr(
    not(target_os = "macos"),
    expect(dead_code, reason = "only the atom VideoToolbox is opened from repeats the layout")
)]
pub(crate) struct Samples {
    /// 1 when samples are deeper than 8 bits.
    pub high_bit_depth: u32,
    /// 1 when samples are 12 bits deep.
    pub twelve_bit: u32,
    /// 1 when the stream has no chroma.
    pub monochrome: u32,
    /// 1 when chroma has half the columns.
    pub subsampled_across: u32,
    /// 1 when chroma has half the rows.
    pub subsampled_down: u32,
    /// Where chroma samples sit among luma samples.
    pub chroma_position: u32,
    /// The matrix the samples were made with, by its number in ITU-T
    /// H.273; 2 when the header names none.
    pub matrix: u32,
    /// Whether the samples use every value from 0 to 255.
    pub is_full_range: bool,
}

impl SequenceHeader {
    /// What `unit`, a whole sequence header unit, says; `None` when it is
    /// cut short.
    pub(crate) fn of(unit: &[u8]) -> Option<Self> {
        let (_, payload_at) = size_after(unit, payload_start(*unit.first()?))?;
        Self::read(unit.get(payload_at..)?)
    }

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
        let samples = Samples::read(&mut bits, profile)?;
        Some(Self {
            profile,
            level,
            tier,
            size: Size::new(width, height)?,
            samples,
        })
    }
}

impl Samples {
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
        let (subsampled_across, subsampled_down, chroma_position, is_full_range) = if monochrome == 1 {
            (1, 1, 0, bits.flag()?)
        } else if (primaries, transfer, matrix) == (1, 13, 0) {
            // sRGB is 4:4:4 in full range.
            (0, 0, 0, true)
        } else {
            let is_full_range = bits.flag()?;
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
            (across, down, position, is_full_range)
        };
        Some(Self {
            high_bit_depth,
            twelve_bit,
            monochrome,
            subsampled_across,
            subsampled_down,
            chroma_position,
            matrix,
            is_full_range,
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
