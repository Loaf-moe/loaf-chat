//! Asking the person what to share, through Loaf's own picker: Linux has
//! no system picker, so the capture asks the app's window, as macOS's
//! capture asks the system.

use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;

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

/// Why a window isn't on screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Away {
    /// It is on the window manager's workspace of this name.
    Workspace(String),
    /// It is hidden some other way, such as minimised.
    Hidden,
}

/// A window that can be shared.
#[derive(Clone, Debug)]
pub struct SharedWindow {
    /// The X server's id for it.
    pub id: u32,
    /// Its title.
    pub title: String,
    /// Its icon, when it has one.
    pub icon: Option<Arc<RenderImage>>,
    /// Why it isn't on screen; `None` when it is.
    pub away: Option<Away>,
}

/// What can be picked to share.
#[derive(Clone, Debug)]
pub enum ShareTarget {
    /// A whole monitor.
    Monitor(Monitor),
    /// One window.
    Window(SharedWindow),
    /// Whichever window is focused, Loaf's own left out.
    FocusedWindow,
}

/// What a request offers.
#[derive(Clone, Debug, Default)]
pub struct Offer {
    /// The monitors.
    pub monitors: Vec<Monitor>,
    /// The windows, Loaf's own left out.
    pub windows: Vec<SharedWindow>,
}

/// A small picture of each monitor and window a request offers, in its
/// order; `None` until one is taken, and for a window not on screen.
#[derive(Clone, Default)]
pub struct Thumbnails {
    /// The monitors' pictures.
    pub monitors: Vec<Option<Arc<RenderImage>>>,
    /// The windows' pictures.
    pub windows: Vec<Option<Arc<RenderImage>>>,
}

impl Thumbnails {
    /// No picture yet for anything `offer` holds.
    #[must_use]
    pub fn none_for(offer: &Offer) -> Self {
        Self {
            monitors: vec![None; offer.monitors.len()],
            windows: vec![None; offer.windows.len()],
        }
    }
}

/// The capture asking the person what to share.
pub struct PickRequest {
    /// What can be shared.
    offer: Offer,
    /// Its pictures, kept current while the request is open.
    thumbnails: watch::Receiver<Thumbnails>,
    /// Where the answer goes.
    answer: oneshot::Sender<ShareTarget>,
}

impl PickRequest {
    /// What can be shared.
    #[must_use]
    pub const fn offer(&self) -> &Offer {
        &self.offer
    }

    /// The pictures, and each new set of them while the request is open.
    #[must_use]
    pub fn thumbnails(&self) -> watch::Receiver<Thumbnails> {
        self.thumbnails.clone()
    }

    /// Answers with `target`. Dropping the request unanswered answers
    /// that nothing was picked.
    pub fn pick(self, target: ShareTarget) {
        // A capture that stopped waiting for the answer takes none.
        drop(self.answer.send(target));
    }
}

/// An open request, as its capture holds it.
pub struct AskedPick {
    /// Resolves with what was picked, or fails when nothing was.
    pub answer: oneshot::Receiver<ShareTarget>,
    /// Where the capture puts the pictures while the request is open.
    pub thumbnails: watch::Sender<Thumbnails>,
}

/// Where a capture sends its requests.
#[derive(Clone)]
pub struct SharePicker {
    /// The requests' way to the window.
    requests: UnboundedSender<PickRequest>,
}

impl SharePicker {
    /// Asks the person to pick something `offer` holds, shown with
    /// `thumbnails`; `None` when no window takes requests.
    #[must_use]
    pub fn ask(&self, offer: Offer, thumbnails: Thumbnails) -> Option<AskedPick> {
        let (answer_to, answer) = oneshot::channel();
        let (thumbnails, shown) = watch::channel(thumbnails);
        let request = PickRequest {
            offer,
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
