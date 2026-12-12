//! Test helpers the core's tests and the apps' tests share, behind the
//! `test-support` feature.

use alloc::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Mutex, PoisonError};

use tokio::sync::Notify;
use wiremock::{Request, Respond, ResponseTemplate};

/// An answer the test holds back: [`HeldResponse::arrived`] resolves once
/// the request reaches the server, and the server answers only after
/// [`HeldResponse::release`]. A test acts in that window knowing the
/// request is in flight, rather than guessing it from a sleep.
pub struct HeldResponse {
    /// Signalled by the server when the request arrives.
    arrived: Arc<Notify>,
    /// Lets the server answer.
    release: Sender<()>,
}

impl HeldResponse {
    /// A held `answer`, and the responder to mount it with.
    #[must_use]
    pub fn new(answer: ResponseTemplate) -> (Self, HeldResponder) {
        let arrived = Arc::new(Notify::new());
        let (release, released) = channel();
        let responder = HeldResponder {
            answer,
            arrived: Arc::clone(&arrived),
            released: Mutex::new(released),
        };
        (Self { arrived, release }, responder)
    }

    /// Waits until the request has reached the server.
    pub async fn wait_for_request(&self) {
        self.arrived.notified().await;
    }

    /// Lets the server answer.
    pub fn release(&self) {
        // A responder already dropped has nothing left to hold.
        self.release.send(()).unwrap_or_default();
    }
}

/// The server side of [`HeldResponse`], mounted on a wiremock server. While
/// it holds, it blocks wiremock's server thread, so every other request to
/// that server waits too.
pub struct HeldResponder {
    /// What the server answers once released.
    answer: ResponseTemplate,
    /// Tells the test the request arrived.
    arrived: Arc<Notify>,
    /// Waits for the test to let it answer.
    released: Mutex<Receiver<()>>,
}

impl Respond for HeldResponder {
    fn respond(&self, _request: &Request) -> ResponseTemplate {
        self.arrived.notify_one();
        // A test that already failed has dropped its end; answer anyway.
        self.released
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .recv()
            .unwrap_or_default();
        self.answer.clone()
    }
}
