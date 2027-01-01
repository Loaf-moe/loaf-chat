//! What a quality chosen while sharing changes in the share.

use loaf_core::calls::{ShareCursor, ShareQuality};

/// What a quality chosen while sharing changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Requalified {
    /// The encoder is opened again: the size or frame rate changed.
    encoder: bool,
    /// The cursor is now drawn or left out; `None` when that stays.
    cursor: Option<ShareCursor>,
}

impl Requalified {
    /// Whether the encoder is opened again: the size or frame rate changed.
    pub(super) const fn reopens_encoder(self) -> bool {
        self.encoder
    }

    /// Whether the cursor is now drawn or left out; `None` when that stays.
    pub(super) const fn cursor(self) -> Option<ShareCursor> {
        self.cursor
    }
}

/// What choosing `chosen` changes in a share sent at `was`.
pub(super) fn requalified(was: ShareQuality, chosen: ShareQuality) -> Requalified {
    Requalified {
        encoder: (was.resolution, was.frame_rate) != (chosen.resolution, chosen.frame_rate),
        cursor: (was.cursor != chosen.cursor).then_some(chosen.cursor),
    }
}

/// Where the cursor is drawn: what `ask` says when it is shown; nowhere
/// when it is hidden, and `ask` isn't run.
pub(super) fn drawn_at<Spot, Error>(
    cursor: ShareCursor,
    ask: impl FnOnce() -> Result<Spot, Error>,
) -> Result<Spot, Error>
where
    Spot: Default,
{
    match cursor {
        ShareCursor::Shown => ask(),
        ShareCursor::Hidden => Ok(Spot::default()),
    }
}

#[cfg(test)]
mod unit_tests {
    use loaf_core::calls::{ShareFrameRate, ShareResolution, ShareSound};

    use super::*;

    fn quality(resolution: ShareResolution, cursor: ShareCursor) -> ShareQuality {
        ShareQuality {
            resolution,
            frame_rate: ShareFrameRate::Fps30,
            cursor,
            ..ShareQuality::default()
        }
    }

    #[test]
    fn turning_the_sound_off_changes_nothing_in_the_picture() {
        let was = quality(ShareResolution::P1080, ShareCursor::Shown);
        let chosen = ShareQuality {
            sound: ShareSound::Off,
            ..was
        };

        assert_eq!(
            requalified(was, chosen),
            Requalified {
                encoder: false,
                cursor: None,
            }
        );
    }

    #[test]
    fn hiding_the_cursor_keeps_the_encoder() {
        let was = quality(ShareResolution::P1080, ShareCursor::Shown);

        let changed = requalified(was, quality(ShareResolution::P1080, ShareCursor::Hidden));

        assert_eq!(
            changed,
            Requalified {
                encoder: false,
                cursor: Some(ShareCursor::Hidden),
            }
        );
    }

    #[test]
    fn another_size_opens_the_encoder_again_and_keeps_the_cursor() {
        let was = quality(ShareResolution::P1080, ShareCursor::Hidden);

        let changed = requalified(was, quality(ShareResolution::P720, ShareCursor::Hidden));

        assert_eq!(
            changed,
            Requalified {
                encoder: true,
                cursor: None,
            }
        );
    }

    #[test]
    fn another_frame_rate_opens_the_encoder_again() {
        let was = quality(ShareResolution::P1080, ShareCursor::Shown);
        let chosen = ShareQuality {
            frame_rate: ShareFrameRate::Fps60,
            ..was
        };

        assert!(requalified(was, chosen).reopens_encoder());
    }

    #[test]
    fn another_size_with_the_cursor_shown_changes_both() {
        let was = quality(ShareResolution::P1080, ShareCursor::Hidden);

        let changed = requalified(was, quality(ShareResolution::Source, ShareCursor::Shown));

        assert_eq!(
            changed,
            Requalified {
                encoder: true,
                cursor: Some(ShareCursor::Shown),
            }
        );
    }

    #[test]
    fn a_hidden_cursor_is_drawn_nowhere_without_asking_where_the_pointer_is() {
        let drawn: Result<Option<(i16, i16)>, ()> =
            drawn_at(ShareCursor::Hidden, || panic!("the pointer was asked for"));

        assert_eq!(drawn, Ok(None));
    }

    #[test]
    fn a_shown_cursor_is_drawn_where_the_pointer_is() {
        let drawn: Result<Option<(i16, i16)>, ()> = drawn_at(ShareCursor::Shown, || Ok(Some((4, 7))));

        assert_eq!(drawn, Ok(Some((4, 7))));
    }
}
