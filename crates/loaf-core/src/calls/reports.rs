//! What the account's calls report as it happens, to whoever listens.

use tokio::sync::broadcast;
use tokio::sync::broadcast::error::RecvError;

/// How many reports wait for a reader that is behind before the oldest is
/// dropped.
const WAITING_REPORTS: usize = 8;

/// Each `Report` of the account's calls, as it happens.
#[derive(Debug)]
pub struct Reports<Report> {
    /// The reports, as the account's calls send them.
    reports: broadcast::Receiver<Report>,
}

impl<Report: Clone> Reports<Report> {
    /// Where the account's calls send their reports.
    pub(crate) fn sender() -> broadcast::Sender<Report> {
        broadcast::Sender::new(WAITING_REPORTS)
    }

    /// The reports `sender` sends from here on.
    pub(crate) fn of(sender: &broadcast::Sender<Report>) -> Self {
        Self {
            reports: sender.subscribe(),
        }
    }

    /// The next report; `None` once the account has been signed out. A
    /// reader that is far behind skips to the newest.
    pub async fn next(&mut self) -> Option<Report> {
        loop {
            match self.reports.recv().await {
                Ok(report) => return Some(report),
                Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => return None,
            }
        }
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    #[tokio::test]
    async fn a_reader_that_is_behind_skips_to_the_ones_still_waiting() {
        let sender = Reports::<usize>::sender();
        let mut reports = Reports::of(&sender);
        for number in 0..=WAITING_REPORTS {
            sender.send(number).unwrap();
        }

        // The oldest was dropped to make room.
        assert_eq!(reports.next().await, Some(1));
    }
}
