//! Asking the person what to share, through Loaf's own picker: Linux has
//! no system picker, so the capture asks the app's window, as macOS's
//! capture asks the system.

use alloc::sync::Arc;

use gpui::RenderImage;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::{Mutex, oneshot, watch};

/// A monitor that can be shared.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Monitor {
    /// The name of the output it is on, such as `DisplayPort-1`.
    pub output: String,
    /// Its left edge on the screen, in pixels.
    pub x: i16,
    /// Its top edge on the screen, in pixels.
    pub y: i16,
    /// Its width, in pixels.
    pub width: u16,
    /// Its height, in pixels.
    pub height: u16,
}

/// A small picture of each monitor a request offers, in its order; `None`
/// until one is taken.
#[derive(Clone, Default)]
pub struct Thumbnails(pub Vec<Option<Arc<RenderImage>>>);

/// The capture asking the person what to share.
pub struct PickRequest {
    /// The monitors that can be shared.
    monitors: Vec<Monitor>,
    /// The monitors' pictures, kept current while the request is open.
    thumbnails: watch::Receiver<Thumbnails>,
    /// Where the answer goes.
    answer: oneshot::Sender<Monitor>,
}

impl PickRequest {
    /// The monitors that can be shared.
    #[must_use]
    pub fn monitors(&self) -> &[Monitor] {
        &self.monitors
    }

    /// The monitors' pictures, and each new set of them while the request
    /// is open.
    #[must_use]
    pub fn thumbnails(&self) -> watch::Receiver<Thumbnails> {
        self.thumbnails.clone()
    }

    /// Answers with `monitor`. Dropping the request unanswered answers
    /// that nothing was picked.
    pub fn pick(self, monitor: Monitor) {
        // A capture that stopped waiting for the answer takes none.
        drop(self.answer.send(monitor));
    }
}

/// An open request, as its capture holds it.
pub struct AskedPick {
    /// Resolves with the monitor picked, or fails when nothing was.
    pub answer: oneshot::Receiver<Monitor>,
    /// Where the capture puts the monitors' pictures while the request is
    /// open.
    pub thumbnails: watch::Sender<Thumbnails>,
}

/// Where a capture sends its requests.
#[derive(Clone)]
pub struct SharePicker {
    /// The requests' way to the window.
    requests: UnboundedSender<PickRequest>,
}

impl SharePicker {
    /// Asks the person to pick one of `monitors`, shown with `thumbnails`;
    /// `None` when no window takes requests.
    #[must_use]
    pub fn ask(&self, monitors: Vec<Monitor>, thumbnails: Thumbnails) -> Option<AskedPick> {
        let (answer_to, answer) = oneshot::channel();
        let (thumbnails, shown) = watch::channel(thumbnails);
        let request = PickRequest {
            monitors,
            thumbnails: shown,
            answer: answer_to,
        };
        self.requests.send(request).ok()?;
        Some(AskedPick { answer, thumbnails })
    }
}

/// The requests the window answers.
#[derive(Clone)]
pub struct PickRequests {
    /// The requests, taken by whoever waits for one first.
    requests: Arc<Mutex<UnboundedReceiver<PickRequest>>>,
}

impl PickRequests {
    /// The next request; `None` once no capture can ask any more.
    pub async fn next(&self) -> Option<PickRequest> {
        self.requests.lock().await.recv().await
    }
}

/// A picker's two ends: the captures' and the window's.
#[must_use]
pub fn share_picks() -> (SharePicker, PickRequests) {
    let (requests, waiting) = unbounded_channel();
    (
        SharePicker { requests },
        PickRequests {
            requests: Arc::new(Mutex::new(waiting)),
        },
    )
}
