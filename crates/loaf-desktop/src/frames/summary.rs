//! Each window's frames over a period, as one line.

use alloc::collections::BTreeMap;
use core::fmt;
use core::time::Duration;

/// A frame a window drew.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Frame {
    /// The window, as GPUI numbers it.
    pub window: u64,
    /// How long drawing it took.
    pub draw: Duration,
    /// How many invalidations it gathered.
    pub invalidations: u64,
    /// The display's refresh interval when it was drawn, when known.
    pub refresh: Option<Duration>,
}

/// A frame a window handed to the platform, drawn just before or earlier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Present {
    /// The window, as GPUI numbers it.
    pub window: u64,
    /// How long handing it over took.
    pub took: Duration,
}

/// A frame request a window answered without drawing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Skip {
    /// The window, as GPUI numbers it.
    pub window: u64,
    /// Why it drew nothing.
    pub reason: SkipReason,
}

/// Why a frame request drew nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SkipReason {
    /// Nothing had changed.
    NothingChanged,
    /// The window was inactive and drawing was held to its slower rate.
    Inactive,
    /// The machine was hot.
    Thermal,
    /// The machine was saving power.
    LowPower,
    /// An animation's frame rate cap held it back.
    AnimationCap,
}

impl fmt::Display for SkipReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NothingChanged => "nothing changed",
            Self::Inactive => "inactive",
            Self::Thermal => "thermal",
            Self::LowPower => "low power",
            Self::AnimationCap => "animation cap",
        })
    }
}

/// One window's frames over a period.
#[derive(Debug, Clone, PartialEq)]
pub struct WindowFrames {
    /// The window, as GPUI numbers it.
    window: u64,
    /// The period they were drawn in.
    period: Duration,
    /// Frames drawn.
    drawn: usize,
    /// Frames presented.
    presented: usize,
    /// Draw times: median, 99th percentile, longest.
    draw: Option<Spread>,
    /// Present times: median, 99th percentile, longest.
    present: Option<Spread>,
    /// Invalidations gathered.
    invalidations: u64,
    /// The display's refresh interval, as last seen.
    refresh: Option<Duration>,
    /// Requests answered without drawing, by why.
    skipped: BTreeMap<SkipReason, usize>,
}

/// How a set of durations spread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Spread {
    /// The median.
    median: Duration,
    /// The 99th percentile.
    high: Duration,
    /// The longest.
    longest: Duration,
}

impl Spread {
    /// How `durations` spread, or `None` when there are none.
    fn of(mut durations: Vec<Duration>) -> Option<Self> {
        durations.sort_unstable();
        let longest = *durations.last()?;
        // Nearest rank: the smallest value at least that share are at or below.
        let rank = |share: usize| {
            let at = durations.len().saturating_mul(share).div_ceil(100);
            durations.get(at.saturating_sub(1)).copied().unwrap_or(longest)
        };
        Some(Self {
            median: rank(50),
            high: rank(99),
            longest,
        })
    }
}

/// One window's frames drawn, frames presented and requests skipped.
type Seen<'events> = (Vec<&'events Frame>, Vec<&'events Present>, Vec<&'events Skip>);

/// Each window's `frames`, `presents` and `skips` over `period`, by window;
/// a window with none of them has no summary.
pub fn summarise(frames: &[Frame], presents: &[Present], skips: &[Skip], period: Duration) -> Vec<WindowFrames> {
    let mut windows: BTreeMap<u64, Seen<'_>> = BTreeMap::new();
    for frame in frames {
        windows.entry(frame.window).or_default().0.push(frame);
    }
    for present in presents {
        windows.entry(present.window).or_default().1.push(present);
    }
    for skip in skips {
        windows.entry(skip.window).or_default().2.push(skip);
    }
    windows
        .into_iter()
        .map(|(window, (frames, presents, skips))| {
            let mut skipped = BTreeMap::new();
            for skip in skips {
                let count: &mut usize = skipped.entry(skip.reason).or_default();
                *count = count.saturating_add(1);
            }
            WindowFrames {
                window,
                period,
                drawn: frames.len(),
                presented: presents.len(),
                draw: Spread::of(frames.iter().map(|frame| frame.draw).collect()),
                present: Spread::of(presents.iter().map(|present| present.took).collect()),
                invalidations: frames
                    .iter()
                    .map(|frame| frame.invalidations)
                    .fold(0, u64::saturating_add),
                refresh: frames.iter().rev().find_map(|frame| frame.refresh),
                skipped,
            }
        })
        .collect()
}

/// `duration` in milliseconds, to a tenth.
#[expect(clippy::float_arithmetic, reason = "milliseconds to show")]
fn millis(duration: Duration) -> String {
    format!("{:.1}", duration.as_secs_f64() * 1000.0)
}

impl fmt::Display for WindowFrames {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        #[expect(clippy::float_arithmetic, reason = "a rate to show")]
        let rate = f64::from(u32::try_from(self.drawn).unwrap_or(u32::MAX)) / self.period.as_secs_f64();
        write!(
            f,
            "window {}: {} drawn ({rate:.1}/s), {} presented",
            self.window, self.drawn, self.presented
        )?;
        if let Some(draw) = self.draw {
            write!(
                f,
                ", draw ms p50 {} p99 {} max {}",
                millis(draw.median),
                millis(draw.high),
                millis(draw.longest)
            )?;
        }
        if let Some(present) = self.present {
            write!(
                f,
                ", present ms p50 {} p99 {} max {}",
                millis(present.median),
                millis(present.high),
                millis(present.longest)
            )?;
        }
        write!(f, ", {} invalidations", self.invalidations)?;
        if let Some(refresh) = self.refresh {
            write!(f, ", refresh {} ms", millis(refresh))?;
        }
        if !self.skipped.is_empty() {
            f.write_str(", skipped:")?;
            for (reason, count) in &self.skipped {
                write!(f, " {reason} {count}")?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    /// A frame of `window` drawn in `draw_ms`.
    fn frame(window: u64, draw_ms: u64) -> Frame {
        Frame {
            window,
            draw: Duration::from_millis(draw_ms),
            invalidations: 1,
            refresh: Some(Duration::from_micros(16_667)),
        }
    }

    /// A present of `window` that took 1 ms.
    fn present(window: u64) -> Present {
        Present {
            window,
            took: Duration::from_millis(1),
        }
    }

    const PERIOD: Duration = Duration::from_secs(5);

    #[test]
    fn a_windows_frames_are_counted_over_the_period() {
        let frames = [frame(1, 2), frame(1, 2), frame(1, 2)];

        let [summary] = summarise(&frames, &[present(1), present(1)], &[], PERIOD)
            .try_into()
            .unwrap();

        assert_eq!((summary.drawn, summary.presented, summary.invalidations), (3, 2, 3));
    }

    #[test]
    fn a_present_counts_without_a_draw_in_the_period() {
        let [summary] = summarise(&[], &[present(1)], &[], PERIOD).try_into().unwrap();

        assert_eq!((summary.drawn, summary.presented), (0, 1));
    }

    #[test]
    fn draw_times_spread_into_median_high_and_longest() {
        let frames: Vec<Frame> = (1..=100).map(|ms| frame(1, ms)).collect();

        let [summary] = summarise(&frames, &[], &[], PERIOD).try_into().unwrap();

        assert_eq!(
            summary.draw,
            Some(Spread {
                median: Duration::from_millis(50),
                high: Duration::from_millis(99),
                longest: Duration::from_millis(100),
            })
        );
    }

    #[test]
    fn each_window_is_summarised_apart() {
        let frames = [frame(1, 2), frame(2, 3), frame(2, 3)];

        let drawn: Vec<(u64, usize)> = summarise(&frames, &[], &[], PERIOD)
            .iter()
            .map(|summary| (summary.window, summary.drawn))
            .collect();

        assert_eq!(drawn, [(1, 1), (2, 2)]);
    }

    #[test]
    fn skipped_requests_are_counted_by_why() {
        let skip = |reason| Skip { window: 1, reason };
        let skips = [
            skip(SkipReason::Inactive),
            skip(SkipReason::Inactive),
            skip(SkipReason::NothingChanged),
        ];

        let [summary] = summarise(&[], &[], &skips, PERIOD).try_into().unwrap();

        assert_eq!(
            summary.skipped,
            BTreeMap::from([(SkipReason::NothingChanged, 1), (SkipReason::Inactive, 2)])
        );
    }

    #[test]
    fn a_window_that_neither_drew_nor_skipped_has_no_summary() {
        assert_eq!(summarise(&[], &[], &[], PERIOD), []);
    }

    #[test]
    fn a_summary_reads_as_one_line() {
        let frames = [frame(1, 2), frame(1, 4)];
        let skips = [Skip {
            window: 1,
            reason: SkipReason::Inactive,
        }];

        let [summary] = summarise(&frames, &[present(1), present(1)], &skips, PERIOD)
            .try_into()
            .unwrap();

        assert_eq!(
            summary.to_string(),
            "window 1: 2 drawn (0.4/s), 2 presented, draw ms p50 2.0 p99 4.0 max 4.0, \
             present ms p50 1.0 p99 1.0 max 1.0, 2 invalidations, refresh 16.7 ms, skipped: inactive 1"
        );
    }
}
