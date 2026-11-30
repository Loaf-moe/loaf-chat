//! The rate-limit countdown: whole seconds until the server takes another try.

use core::time::Duration;

use gpui::{Context, Task};

/// Seconds left until another try, ticking down once a second; dropping it
/// stops the timer.
pub struct Countdown {
    /// Whole seconds left.
    left: u64,
    /// The ticking timer.
    _tick: Task<()>,
}

impl Countdown {
    /// Counts down from `seconds`.
    pub fn start(seconds: u64, cx: &mut Context<Self>) -> Self {
        let tick = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let ticked = this.update(cx, |this, cx| {
                    this.left = this.left.saturating_sub(1);
                    cx.notify();
                    this.left
                });
                if !matches!(ticked, Ok(left) if left > 0) {
                    break;
                }
            }
        });
        Self {
            left: seconds,
            _tick: tick,
        }
    }

    /// "try again in <n>s" while counting, `None` once it reaches zero.
    #[must_use]
    pub fn label(&self) -> Option<String> {
        (self.left > 0).then(|| format!("try again in {}s", self.left))
    }
}
