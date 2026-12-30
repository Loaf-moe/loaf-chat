//! When the capture sends its next frame.

use core::time::Duration;
use std::time::Instant;

/// How long an unchanged screen goes before its picture is sent again, so
/// a viewer who lost a frame isn't left without one.
const IDLE_REPEAT: Duration = Duration::from_secs(1);

/// How often an unchanged screen checks whether a viewer asked for a
/// keyframe.
const KEYFRAME_CHECK: Duration = Duration::from_millis(100);

/// What the capture does next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Next {
    /// Sends a frame now; `idle` when nothing asked for it but the time
    /// since the last.
    Send {
        /// Only the time since the last frame asks for this one.
        idle: bool,
    },
    /// Waits for the screen, the cursor or a viewer until then.
    Wait(Instant),
}

/// What a capture does at `now` that last sent a frame at `last` (`None`
/// before its first), sends at most one each `interval`, saw the screen or
/// the cursor change since (`changed`), and was asked for a keyframe
/// (`keyframe`).
pub(super) fn next(now: Instant, last: Option<Instant>, interval: Duration, changed: bool, keyframe: bool) -> Next {
    let after = |wait: Duration| last.map_or(now, |at| at.checked_add(wait).unwrap_or(now));
    let (due, idle_due) = (after(interval), after(IDLE_REPEAT));
    let idle = now >= idle_due;
    if now >= due && (changed || keyframe || idle) {
        Next::Send { idle }
    } else if changed || keyframe {
        Next::Wait(due)
    } else {
        Next::Wait(idle_due.min(now.checked_add(KEYFRAME_CHECK).unwrap_or(now)))
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    const INTERVAL: Duration = Duration::from_millis(33);

    fn later(start: Instant, millis: u64) -> Instant {
        start.checked_add(Duration::from_millis(millis)).unwrap()
    }

    #[test]
    fn the_first_frame_is_sent_at_once() {
        let now = Instant::now();

        assert!(matches!(
            next(now, None, INTERVAL, false, false),
            Next::Send { idle: _ }
        ));
    }

    #[test]
    fn a_change_is_sent_once_the_interval_has_passed() {
        let last = Instant::now();

        assert_eq!(
            next(later(last, 33), Some(last), INTERVAL, true, false),
            Next::Send { idle: false }
        );
    }

    #[test]
    fn a_change_within_the_interval_waits_for_its_end() {
        let last = Instant::now();

        assert_eq!(
            next(later(last, 10), Some(last), INTERVAL, true, false),
            Next::Wait(later(last, 33))
        );
    }

    #[test]
    fn a_keyframe_asked_for_is_sent_once_the_interval_has_passed() {
        let last = Instant::now();

        assert_eq!(
            next(later(last, 40), Some(last), INTERVAL, false, true),
            Next::Send { idle: false }
        );
    }

    #[test]
    fn a_keyframe_asked_for_within_the_interval_waits_for_its_end() {
        let last = Instant::now();

        assert_eq!(
            next(later(last, 10), Some(last), INTERVAL, false, true),
            Next::Wait(later(last, 33))
        );
    }

    #[test]
    fn an_unchanged_screen_sends_nothing_before_a_second() {
        let last = Instant::now();

        assert!(matches!(
            next(later(last, 950), Some(last), INTERVAL, false, false),
            Next::Wait(_)
        ));
    }

    #[test]
    fn an_unchanged_screen_is_sent_again_after_a_second() {
        let last = Instant::now();

        assert_eq!(
            next(later(last, 1000), Some(last), INTERVAL, false, false),
            Next::Send { idle: true }
        );
    }

    #[test]
    fn an_unchanged_screen_looks_for_keyframe_requests_every_tenth_of_a_second() {
        let last = Instant::now();
        let now = later(last, 200);

        assert_eq!(
            next(now, Some(last), INTERVAL, false, false),
            Next::Wait(later(last, 300))
        );
    }

    #[test]
    fn an_unchanged_screen_wakes_for_its_repeat_before_the_next_look() {
        let last = Instant::now();
        let now = later(last, 950);

        assert_eq!(
            next(now, Some(last), INTERVAL, false, false),
            Next::Wait(later(last, 1000))
        );
    }
}
