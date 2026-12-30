//! The size, rate and bitrate a monitor is encoded at for a quality.

use loaf_codecs::{Bitrate, EncoderConfig, FrameRate, Size};
use loaf_core::calls::{ShareFrameRate, ShareQuality, ShareResolution};

/// The longest side, in pixels, VA-API's H.264 encoder takes on AMD's
/// driver.
const ENCODER_SIDE: u32 = 4096;

/// The largest box the sharer's own picture of the share is made in.
const PREVIEW_BOX: (u32, u32) = (640, 360);

/// How a monitor of `content` size is encoded at `quality`. "source" on
/// a monitor longer than the encoder takes on a side is 1440p.
pub(super) fn encoder_config(content: Size, mut quality: ShareQuality) -> Option<EncoderConfig> {
    if quality.resolution == ShareResolution::Source && !source_fits(content) {
        quality.resolution = ShareResolution::P1440;
    }
    let rows = quality.resolution.rows().map_or(ENCODER_SIDE, u32::from);
    let size = fitted(content, (ENCODER_SIDE, rows.min(ENCODER_SIDE)))?;
    let rate = FrameRate::new(u32::from(quality.frame_rate.frames_a_second()))?;
    Some(EncoderConfig::new(size, rate, bitrate(quality)?))
}

/// Whether content of `content` size can be sent at its own size.
pub(super) fn source_fits(content: Size) -> bool {
    content.width().max(content.height()) <= ENCODER_SIDE
}

/// The size the sharer's own picture of a share encoded at `encoded` is
/// made at.
pub(super) fn preview_size(encoded: Size) -> Option<Size> {
    fitted(encoded, PREVIEW_BOX)
}

/// `content` made small enough to fit `(width, height)`, its shape kept
/// and both sides even; never made larger.
fn fitted(content: Size, (width, height): (u32, u32)) -> Option<Size> {
    let (from_width, from_height) = (u64::from(content.width()), u64::from(content.height()));
    // The scale is the smaller of the two sides' ratios, as a fraction.
    let (numerator, denominator) =
        if from_width.checked_mul(u64::from(height))? <= from_height.checked_mul(u64::from(width))? {
            (u64::from(height), from_height)
        } else {
            (u64::from(width), from_width)
        };
    let scaled = |side: u64| -> Option<u32> {
        let side = if numerator < denominator {
            side.checked_mul(numerator)?.checked_div(denominator)?
        } else {
            side
        };
        let even = side.checked_sub(side.checked_rem(2)?)?;
        u32::try_from(even.max(2)).ok()
    };
    Size::new(scaled(from_width)?, scaled(from_height)?)
}

/// The bitrate a share starts at for `quality`, before the network asks
/// for another: by resolution at 30 frames a second, 0.6 times that at 15
/// and 1.5 times at 60.
fn bitrate(quality: ShareQuality) -> Option<Bitrate> {
    let at_30: u32 = match quality.resolution {
        ShareResolution::P720 => 1_500_000,
        ShareResolution::P1080 => 3_000_000,
        ShareResolution::P1440 => 5_000_000,
        ShareResolution::Source => 8_000_000,
    };
    let (times, by) = match quality.frame_rate {
        ShareFrameRate::Fps15 => (3, 5),
        ShareFrameRate::Fps30 => (1, 1),
        ShareFrameRate::Fps60 => (3, 2),
    };
    Bitrate::new(at_30.checked_mul(times)?.checked_div(by)?)
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    /// A quality of `resolution` at 30 frames a second.
    fn at(resolution: ShareResolution) -> ShareQuality {
        ShareQuality {
            resolution,
            frame_rate: ShareFrameRate::Fps30,
            ..ShareQuality::default()
        }
    }

    /// The size a monitor `width` by `height` is encoded at for `quality`.
    fn encoded(width: u32, height: u32, quality: ShareQuality) -> (u32, u32) {
        let size = encoder_config(Size::new(width, height).unwrap(), quality)
            .unwrap()
            .size();
        (size.width(), size.height())
    }

    #[test]
    fn a_monitor_is_encoded_at_the_chosen_rows_its_shape_kept() {
        assert_eq!(encoded(3840, 2160, at(ShareResolution::P1080)), (1920, 1080));
    }

    #[test]
    fn a_portrait_monitor_is_encoded_at_the_chosen_rows_with_even_sides() {
        assert_eq!(encoded(2160, 3840, at(ShareResolution::P1080)), (606, 1080));
    }

    #[test]
    fn a_monitor_smaller_than_the_choice_is_encoded_at_its_own_size() {
        assert_eq!(encoded(1280, 720, at(ShareResolution::P1440)), (1280, 720));
    }

    #[test]
    fn source_is_the_monitors_own_size() {
        assert_eq!(encoded(3840, 2160, at(ShareResolution::Source)), (3840, 2160));
    }

    #[test]
    fn source_on_a_monitor_larger_than_the_encoder_takes_is_1440p() {
        let config = encoder_config(Size::new(7680, 4320).unwrap(), at(ShareResolution::Source)).unwrap();
        assert_eq!((config.size().width(), config.size().height()), (2560, 1440));
        assert_eq!(config.bitrate().bits_a_second(), 5_000_000);
    }

    #[test]
    fn source_fits_content_as_long_as_the_encoder_takes_on_a_side() {
        assert!(source_fits(Size::new(4096, 2160).unwrap()));
        assert!(source_fits(Size::new(2160, 4096).unwrap()));
    }

    #[test]
    fn source_doesnt_fit_content_longer_than_the_encoder_takes_on_a_side() {
        assert!(!source_fits(Size::new(4098, 2160).unwrap()));
        assert!(!source_fits(Size::new(1440, 5120).unwrap()));
    }

    #[test]
    fn a_monitor_wider_than_the_encoder_takes_is_made_to_fit_it() {
        assert_eq!(encoded(5120, 1440, at(ShareResolution::P1440)), (4096, 1152));
    }

    #[test]
    fn the_bitrate_follows_the_resolution_and_frame_rate() {
        let bitrate = |resolution, frame_rate| {
            encoder_config(
                Size::new(3840, 2160).unwrap(),
                ShareQuality {
                    resolution,
                    frame_rate,
                    ..ShareQuality::default()
                },
            )
            .unwrap()
            .bitrate()
            .bits_a_second()
        };
        assert_eq!(bitrate(ShareResolution::P720, ShareFrameRate::Fps30), 1_500_000);
        assert_eq!(bitrate(ShareResolution::P1080, ShareFrameRate::Fps15), 1_800_000);
        assert_eq!(bitrate(ShareResolution::Source, ShareFrameRate::Fps60), 12_000_000);
    }

    #[test]
    fn the_frame_rate_is_the_chosen_one() {
        let config = encoder_config(
            Size::new(1920, 1080).unwrap(),
            ShareQuality {
                resolution: ShareResolution::P1080,
                frame_rate: ShareFrameRate::Fps60,
                ..ShareQuality::default()
            },
        )
        .unwrap();
        assert_eq!(config.frame_rate().frames_a_second(), 60);
    }

    #[test]
    fn the_sharers_own_picture_fits_a_small_box() {
        let preview = preview_size(Size::new(1920, 1080).unwrap()).unwrap();
        assert_eq!((preview.width(), preview.height()), (640, 360));
    }
}
