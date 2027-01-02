//! A call's business with the homeserver as others see it: whether it is
//! over, and how long the delayed leave it left there may still come.

use core::time::Duration;

use tokio::sync::watch;
use tokio::time::{Instant, sleep_until};

/// A call's business with the homeserver, as its task holds it: dropping it
/// ends the call for every [`CallEnd`] made with it. It carries the time by
/// which the homeserver has sent any delayed leave it may still hold.
pub(crate) struct CallRun(watch::Sender<Option<Instant>>);

/// Says when a call has nothing more to ask the homeserver, and when the
/// homeserver can no longer take the device out of the room's call by itself.
/// The call's media may still be closing.
#[derive(Clone)]
pub(crate) struct CallEnd(watch::Receiver<Option<Instant>>);

impl CallRun {
    /// A call with no delayed leave, and what says when it ends.
    pub(crate) fn new() -> (Self, CallEnd) {
        let (run, end) = watch::channel(None);
        (Self(run), CallEnd(end))
    }

    /// Records that the homeserver may send a delayed leave until `delay`
    /// from now.
    pub(crate) fn expect_leave_within(&self, delay: Duration) {
        self.0.send_replace(Instant::now().checked_add(delay));
    }

    /// Records that a delayed leave the homeserver may hold may still be
    /// sent until `delay` from now.
    pub(crate) fn renew_expected_leave(&self, delay: Duration) {
        if self.0.borrow().is_some() {
            self.expect_leave_within(delay);
        }
    }

    /// Records that the homeserver holds no delayed leave.
    pub(crate) fn expect_no_leave(&self) {
        self.0.send_replace(None);
    }
}

impl CallEnd {
    /// Whether the call has ended and any delayed leave it left has been
    /// sent.
    pub(crate) fn is_settled(&self) -> bool {
        self.0.has_changed().is_err() && self.0.borrow().is_none_or(|sent_by| sent_by <= Instant::now())
    }

    /// Resolves once the call has ended.
    pub(crate) async fn wait(&mut self) {
        while self.0.changed().await.is_ok() {}
    }

    /// Resolves once the call has ended and any delayed leave it left has
    /// been sent.
    pub(crate) async fn wait_until_settled(&mut self) {
        self.wait().await;
        let sent_by = *self.0.borrow();
        if let Some(sent_by) = sent_by {
            sleep_until(sent_by).await;
        }
    }
}
