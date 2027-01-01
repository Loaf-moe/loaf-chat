//! Reading GPUI's profiler, in a build that links it.

use core::time::Duration;

use gpui::profiler::journal::{ForegroundJournalEntry, FrameSkipReason, IntervalBoundary};
use gpui::{App, FrameEvent, FrameTimingCollector, WindowId};

use super::TARGET;
use super::summary::{Frame, Present, Skip, SkipReason, summarise};

/// How often each window's frames are summarised.
const PERIOD: Duration = Duration::from_secs(5);

impl From<FrameSkipReason> for SkipReason {
    fn from(reason: FrameSkipReason) -> Self {
        match reason {
            FrameSkipReason::NoRenderNeeded => Self::NothingChanged,
            FrameSkipReason::InactiveFrameRateLimit => Self::Inactive,
            FrameSkipReason::ThermalFrameRateLimit => Self::Thermal,
            FrameSkipReason::LowPowerFrameRateLimit => Self::LowPower,
            FrameSkipReason::AnimationFrameRateLimit => Self::AnimationCap,
        }
    }
}

/// `window`'s slot number. GPUI's id keeps the slot's version in its high
/// half.
fn number(window: WindowId) -> u64 {
    window.as_u64() & u64::from(u32::MAX)
}

/// The frames drawn and presented that `events` record.
fn frames(events: Vec<FrameEvent>) -> (Vec<Frame>, Vec<Present>) {
    let mut frames = Vec::new();
    let mut presents = Vec::new();
    for event in events {
        match event {
            FrameEvent::Draw(timing) => frames.push(Frame {
                window: number(timing.window_id),
                draw: timing.draw_end.saturating_duration_since(timing.draw_start),
                invalidations: timing.invalidations,
                refresh: timing.refresh_interval,
            }),
            FrameEvent::Present(timing) => presents.push(Present {
                window: number(timing.window_id),
                took: timing.present_duration(),
            }),
        }
    }
    (frames, presents)
}

/// Logs each window's frames every [`PERIOD`] while `RUST_LOG` asks for
/// [`TARGET`] at debug.
pub fn record(cx: &App) {
    if !tracing::enabled!(target: TARGET, tracing::Level::DEBUG) {
        return;
    }
    gpui::set_trace_enabled(true);
    let mut drawn = FrameTimingCollector::new();
    let mut journal = cx.foreground_journal().collector();
    let timer = cx.background_executor().clone();
    cx.foreground_executor()
        .spawn(async move {
            loop {
                timer.timer(PERIOD).await;
                let drained = journal.collect_unseen();
                if drained.lost > 0 {
                    tracing::warn!(target: TARGET, lost = drained.lost, "frame telemetry lost journal entries");
                }
                let skips: Vec<Skip> = drained
                    .entries
                    .into_iter()
                    .filter_map(|entry| {
                        let ForegroundJournalEntry::Boundary(IntervalBoundary::FrameSkipped(skipped)) = entry else {
                            return None;
                        };
                        Some(Skip {
                            window: number(skipped.window_id),
                            reason: skipped.reason.into(),
                        })
                    })
                    .collect();
                let (frames, presents) = frames(drawn.collect_unseen());
                for summary in summarise(&frames, &presents, &skips, PERIOD) {
                    tracing::debug!(target: TARGET, "{summary}");
                }
            }
        })
        .detach();
}
