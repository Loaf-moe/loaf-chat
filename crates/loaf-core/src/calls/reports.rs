//! What the account's calls report as it happens, to whoever listens.

use tokio::sync::broadcast;
use tokio::sync::broadcast::error::RecvError;

/// How many reports wait for a reader that is behind before the oldest is
/// dropped.
const WAITING_REPORTS: usize = 8;

/// Each `Report` of the account's calls, as it happens.
#[derive(Debug)]
pub struct Reports<Report> {
    /// The reports; `None` for a sign-in that has ended.
    reports: Option<broadcast::Receiver<Report>>,
}

impl<Report: Clone> Reports<Report> {
    /// Where the account's calls send their reports.
    pub(crate) fn sender() -> broadcast::Sender<Report> {
        broadcast::Sender::new(WAITING_REPORTS)
    }

    /// The reports `sender` sends from here on.
    pub(crate) fn of(sender: &broadcast::Sender<Report>) -> Self {
        Self {
            reports: Some(sender.subscribe()),
        }
    }

    /// Reports that have ended, for a sign-in that has.
    pub(crate) const fn ended() -> Self {
        Self { reports: None }
    }

    /// The next report; `None` once the account has been signed out. A
    /// reader that is far behind skips to the newest.
    pub async fn next(&mut self) -> Option<Report> {
        let reports = self.reports.as_mut()?;
        loop {
            match reports.recv().await {
                Ok(report) => return Some(report),
                Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => return None,
            }
        }
    }
}
