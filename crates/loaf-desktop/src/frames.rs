//! Frame telemetry: each window's frames over a few seconds, as one log
//! line under `loaf::frames`. Recorded only by a build with the
//! `frame-telemetry` feature, which links GPUI's profiler.

#[cfg(any(test, feature = "frame-telemetry"))]
#[cfg_attr(
    not(feature = "frame-telemetry"),
    expect(dead_code, reason = "the frame-telemetry build reads it; every build tests it")
)]
mod summary;

/// The log target the summaries go to.
pub const TARGET: &str = "loaf::frames";

#[cfg(feature = "frame-telemetry")]
mod recording;

#[cfg(feature = "frame-telemetry")]
pub use recording::record;

/// Says once that this build can't record the frames `RUST_LOG` asks for.
#[cfg(not(feature = "frame-telemetry"))]
pub fn record(_cx: &gpui::App) {
    if tracing::enabled!(target: TARGET, tracing::Level::DEBUG) {
        tracing::warn!(
            target: TARGET,
            "This build has no frame telemetry: build loaf-desktop with --features frame-telemetry (mise run desktop:frames)."
        );
    }
}
