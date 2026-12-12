//! The browser step on macOS: `ASWebAuthenticationSession`, the system sheet
//! that shares Safari's sign-ins and returns to the app by itself.
#![expect(
    unsafe_code,
    reason = "ASWebAuthenticationSession is reached through objc2's unsafe bindings"
)]

use alloc::sync::Arc;
use core::mem;
use std::sync::Mutex;

use async_trait::async_trait;
use block2::RcBlock;
use dispatch2::{DispatchQueue, MainThreadBound};
use loaf_core::ports::auth_browser::{AuthBrowser, AuthBrowserError};
use objc2::rc::Retained;
use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{AllocAnyThread as _, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::NSApplication;
use objc2_authentication_services::{
    ASPresentationAnchor, ASWebAuthenticationPresentationContextProviding, ASWebAuthenticationSession,
    ASWebAuthenticationSessionCallback, ASWebAuthenticationSessionErrorCode,
};
use objc2_foundation::{NSError, NSString, NSURL};
use tokio::sync::oneshot;
use url::Url;

use super::lock;
use crate::identity::BUNDLE_ID;

/// The URL scheme the sheet watches for; the app's reverse domain.
const SCHEME: &str = BUNDLE_ID;

/// Signs in through the system's web authentication sheet.
pub struct WebAuthSheet;

/// What the sheet's completion handler reports, as the port's result.
pub fn callback_result(url: Option<Url>, error_code: Option<isize>) -> Result<Url, AuthBrowserError> {
    match (url, error_code) {
        (Some(url), None) => Ok(url),
        (None, Some(code)) if code == ASWebAuthenticationSessionErrorCode::CanceledLogin.0 => {
            Err(AuthBrowserError::Cancelled)
        }
        (Some(_) | None, Some(code)) => Err(AuthBrowserError::couldnt_open(format_args!(
            "the sheet failed with code {code}"
        ))),
        (None, None) => Err(AuthBrowserError::couldnt_open(
            "the sheet finished with neither a URL nor an error",
        )),
    }
}

#[async_trait]
impl AuthBrowser for WebAuthSheet {
    /// Where the provider sends the browser back to.
    async fn redirect_uri(&self) -> Result<Url, AuthBrowserError> {
        Url::parse(&format!("{SCHEME}:/callback")).map_err(|error| {
            tracing::error!(%error, "the redirect isn't a URL");
            AuthBrowserError::couldnt_open(error)
        })
    }

    async fn authenticate(&self, url: Url) -> Result<Url, AuthBrowserError> {
        let (sender, receiver) = oneshot::channel();
        let sender = Arc::new(Mutex::new(Some(sender)));
        let sheet = Arc::new(Mutex::new(Sheet::Waiting));
        let _cancel = CancelOnDrop(Arc::clone(&sheet));
        DispatchQueue::main().exec_async(move || {
            let Some(mtm) = MainThreadMarker::new() else {
                return;
            };
            let mut state = lock(&sheet);
            if matches!(*state, Sheet::Waiting) {
                match open(&url, &sender, mtm) {
                    Some(open) => *state = Sheet::Open(MainThreadBound::new(open, mtm)),
                    None => send(&sender, Err(AuthBrowserError::couldnt_open("the sheet wouldn't start"))),
                }
            }
        });
        receiver
            .await
            .unwrap_or_else(|_| Err(AuthBrowserError::couldnt_open("the sheet went away without an answer")))
    }
}

/// The result channel, shared by the completion handler and `open`.
type Sender = Arc<Mutex<Option<oneshot::Sender<Result<Url, AuthBrowserError>>>>>;

/// Where one `authenticate` call's sheet is.
enum Sheet {
    /// Queued for the main thread, not opened yet.
    Waiting,
    /// On screen (or finished); kept so it can be cancelled.
    Open(MainThreadBound<OpenSheet>),
    /// The caller stopped waiting.
    Dropped,
}

/// A started session and the anchor it presents over, kept alive together:
/// the session holds its context provider weakly.
struct OpenSheet {
    /// The running session.
    session: Retained<ASWebAuthenticationSession>,
    /// Its presentation context provider.
    _anchor: Retained<Anchor>,
}

/// Cancels the sheet when the `authenticate` future is dropped.
struct CancelOnDrop(Arc<Mutex<Sheet>>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        let previous = mem::replace(&mut *lock(&self.0), Sheet::Dropped);
        if let Sheet::Open(open) = previous {
            DispatchQueue::main().exec_async(move || {
                if let Some(mtm) = MainThreadMarker::new() {
                    let open = open.into_inner(mtm);
                    // SAFETY: `cancel` is called on the main thread on a session this
                    // code started; cancelling a finished session does nothing.
                    unsafe {
                        open.session.cancel();
                    }
                }
            });
        }
    }
}

/// Starts a session for `url`, or `None` if it couldn't be started.
fn open(url: &Url, sender: &Sender, mtm: MainThreadMarker) -> Option<OpenSheet> {
    let page = NSURL::URLWithString(&NSString::from_str(url.as_str()))?;
    // SAFETY: a plain class constructor taking a valid NSString.
    let callback = unsafe { ASWebAuthenticationSessionCallback::callbackWithCustomScheme(&NSString::from_str(SCHEME)) };
    let handler_sender = Arc::clone(sender);
    let handler = RcBlock::new(move |callback_url: *mut NSURL, error: *mut NSError| {
        // SAFETY: the session passes null or a valid object for each argument,
        // alive for the duration of this call.
        let callback_url = unsafe { callback_url.as_ref() }
            .and_then(NSURL::absoluteString)
            .and_then(|text| Url::parse(&text.to_string()).ok());
        // SAFETY: as above.
        let code = unsafe { error.as_ref() }.map(NSError::code);
        send(&handler_sender, callback_result(callback_url, code));
    });
    // SAFETY: `page` and `callback` are valid; the session copies the block.
    let session = unsafe {
        ASWebAuthenticationSession::initWithURL_callback_completionHandler(
            ASWebAuthenticationSession::alloc(),
            &page,
            &callback,
            RcBlock::as_ptr(&handler),
        )
    };
    let anchor = Anchor::new(mtm);
    // SAFETY: called on the main thread before `start`, with a provider kept
    // alive in `OpenSheet` for as long as the session.
    unsafe {
        session.setPresentationContextProvider(Some(ProtocolObject::from_ref(&*anchor)));
    }
    // SAFETY: a plain property setter, before `start`.
    unsafe {
        session.setPrefersEphemeralWebBrowserSession(false);
    }
    // SAFETY: on the main thread, with the provider set.
    let started = unsafe { session.start() };
    if started {
        tracing::info!("web authentication sheet opened");
    } else {
        tracing::warn!("web authentication sheet refused to start");
    }
    started.then_some(OpenSheet {
        session,
        _anchor: anchor,
    })
}

/// Sends the result once; later calls do nothing.
fn send(sender: &Sender, result: Result<Url, AuthBrowserError>) {
    if let Some(sender) = lock(sender).take() {
        // The receiver is gone when the caller stopped waiting; nothing to do then.
        drop(sender.send(result));
    }
}

define_class!(
    /// Tells the sheet which window to present over: the key window, else the
    /// app's first window.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "LoafWebAuthAnchor"]
    struct Anchor;

    unsafe impl NSObjectProtocol for Anchor {}

    unsafe impl ASWebAuthenticationPresentationContextProviding for Anchor {
        #[unsafe(method_id(presentationAnchorForWebAuthenticationSession:))]
        fn presentation_anchor(&self, _session: &ASWebAuthenticationSession) -> Retained<ASPresentationAnchor> {
            let app = NSApplication::sharedApplication(self.mtm());
            let window = app.keyWindow().or_else(|| app.windows().firstObject());
            window.map_or_else(NSObject::new, |window| {
                Retained::into_super(Retained::into_super(window))
            })
        }
    }
);

impl Anchor {
    /// A new anchor, made on the main thread.
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(());
        // SAFETY: NSObject's `init` on a freshly allocated object.
        unsafe { msg_send![super(this), init] }
    }
}

#[cfg(test)]
mod unit_tests {
    use loaf_core::ports::auth_browser::{AuthBrowser as _, AuthBrowserError};
    use url::Url;

    use super::{WebAuthSheet, callback_result};

    #[tokio::test]
    async fn redirect_is_apple_callback() {
        let redirect = WebAuthSheet.redirect_uri().await.unwrap();
        assert_eq!(redirect.as_str(), "moe.loaf.chat:/callback");
    }

    #[test]
    fn callback_url_is_the_result() {
        let url = Url::parse("moe.loaf.chat:/callback?loginToken=x").unwrap();
        assert_eq!(callback_result(Some(url.clone()), None), Ok(url));
    }

    #[test]
    fn cancelled_login_is_cancelled() {
        assert_eq!(callback_result(None, Some(1)), Err(AuthBrowserError::Cancelled));
    }

    #[test]
    fn anything_else_couldnt_open() {
        assert_eq!(
            callback_result(None, Some(2)),
            Err(AuthBrowserError::couldnt_open("the sheet failed with code 2"))
        );
        assert_eq!(
            callback_result(None, None),
            Err(AuthBrowserError::couldnt_open(
                "the sheet finished with neither a URL nor an error"
            ))
        );
    }
}
