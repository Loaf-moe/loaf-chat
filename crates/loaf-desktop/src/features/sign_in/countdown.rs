//! The rate-limit countdown: whole seconds until the server takes another try.

use core::time::Duration;

use gpui::{Context, Task};

use crate::messages;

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

    /// The retry button's label while counting, `None` once it reaches zero.
    #[must_use]
    pub fn label(&self) -> Option<String> {
        (self.left > 0).then(|| messages::try_again_in(self.left))
    }
}

#[cfg(test)]
mod unit_tests {
    use core::time::Duration;

    use gpui::{AppContext as _, TestAppContext};

    use super::Countdown;
    use crate::messages;

    #[gpui::test]
    fn countdown_ticks(cx: &mut TestAppContext) {
        let countdown = cx.new(|cx| Countdown::start(3, cx));
        let label = |cx: &mut TestAppContext| cx.read(|cx| countdown.read(cx).label());
        assert_eq!(label(cx).as_deref(), Some(messages::try_again_in(3).as_str()));
        cx.executor().advance_clock(Duration::from_secs(1));
        assert_eq!(label(cx).as_deref(), Some(messages::try_again_in(2).as_str()));
        cx.executor().advance_clock(Duration::from_secs(1));
        assert_eq!(label(cx).as_deref(), Some(messages::try_again_in(1).as_str()));
        cx.executor().advance_clock(Duration::from_secs(1));
        assert_eq!(label(cx), None);
    }
}
