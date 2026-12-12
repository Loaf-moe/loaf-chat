//! The window's root view: routes the app's state to a screen.

use alloc::sync::Arc;
use gpui::{
    AnyElement, AppContext as _, Context, Entity, Global, IntoElement, ParentElement as _, Render, Styled as _,
    Subscription, Task, Window, div,
};

use loaf_core::core::AppState;
use loaf_core::session::SessionState;

use crate::bridge::{Bridge, SessionModel};
use crate::features::sign_in::SignInScreen;
use crate::features::signed_in::SignedIn;
use crate::startup::{self, Failure};
use crate::ui::button::{Button, TRY_AGAIN};
#[cfg(target_os = "macos")]
use crate::ui::drag_band::DragBand;
use crate::ui::fonts;
use crate::ui::heading::Heading;
use crate::ui::theme::Theme;

/// The server the sign-in screen discovers on open and goes back to.
pub struct Home(pub String);

impl Global for Home {}

/// What the window shows.
pub enum Root {
    /// The core is running; the page follows its session.
    Started {
        /// The session's state.
        session: Entity<SessionModel>,
        /// The page for that state.
        page: Page,
        /// Follows the session.
        _observing: Subscription,
    },
    /// The app couldn't start; "try again" retries.
    Failed(Failure),
    /// Starting again after a failure.
    Starting {
        /// The start; dropping it stops it.
        _task: Task<()>,
    },
}

/// The page for the session's state.
pub enum Page {
    /// Signed out: a fresh sign-in screen each time.
    SignIn(Entity<SignInScreen>),
    /// Signed in.
    SignedIn(Entity<SignedIn>),
}

impl Render for Root {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.global::<Theme>();
        let content: AnyElement = match self {
            Self::Started {
                page: Page::SignIn(screen),
                session: _,
                _observing: _,
            } => screen.clone().into_any_element(),
            Self::Started {
                page: Page::SignedIn(screen),
                session: _,
                _observing: _,
            } => screen.clone().into_any_element(),
            Self::Starting { _task: _ } => div().size_full().bg(theme.surface).into_any_element(),
            Self::Failed(failure) => div()
                .size_full()
                .flex()
                .flex_col()
                .gap_4()
                .items_center()
                .justify_center()
                .bg(theme.surface)
                .text_color(theme.text)
                .font_family(fonts::BODY)
                .child(Heading::new(failure.heading.clone(), ""))
                .child(div().text_color(theme.text_muted).child(failure.detail.clone()))
                .child(
                    div().w_48().child(
                        Button::primary("try-again", TRY_AGAIN)
                            .on_click(cx.listener(|this, _, window, cx| this.retry(window, cx))),
                    ),
                )
                .into_any_element(),
        };
        let root = div().relative().size_full().child(content);
        // macOS draws no title bar over the window; the band moves it.
        #[cfg(target_os = "macos")]
        let root = root.child(DragBand);
        root
    }
}

impl Root {
    /// The root for how startup went.
    pub fn new(started: Result<Bridge, Failure>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        match started {
            Ok(bridge) => Self::started(bridge, window, cx),
            Err(failure) => Self::Failed(failure),
        }
    }

    /// Keeps the bridge for the app and follows its session.
    fn started(bridge: Bridge, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let session = bridge.session_model(cx);
        cx.set_global(bridge);
        let page = Self::page_for(session.read(cx).state().clone(), window, cx);
        let observing = cx.observe_in(&session, window, |this, _, window, cx| this.follow_session(window, cx));
        // The core closes its store when told the app is going away.
        cx.on_app_quit(|_, cx| {
            let session = Arc::clone(cx.global::<Bridge>().core().session());
            cx.background_executor()
                .spawn(async move { session.set_app_state(AppState::Background).await })
        })
        .detach();
        Self::Started {
            session,
            page,
            _observing: observing,
        }
    }

    /// The page for `state`.
    fn page_for(state: SessionState, window: &mut Window, cx: &mut Context<Self>) -> Page {
        match state {
            SessionState::SignedOut(signed_out) => {
                let home = cx.global::<Home>().0.clone();
                Page::SignIn(cx.new(|cx| SignInScreen::new(home, signed_out, window, cx)))
            }
            SessionState::SignedIn(account) => Page::SignedIn(cx.new(|_| SignedIn::new(account))),
        }
    }

    /// Swaps the page when the session signs in or out; a page already
    /// showing its state stays as it is.
    fn follow_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Self::Started {
            session,
            page,
            _observing: _,
        } = self
        {
            let state = session.read(cx).state().clone();
            let showing = matches!(
                (&state, &*page),
                (SessionState::SignedOut(_), Page::SignIn(_)) | (SessionState::SignedIn(_), Page::SignedIn(_))
            );
            if !showing {
                *page = Self::page_for(state, window, cx);
                cx.notify();
            }
        }
    }

    /// Starts the core again after a failed start.
    fn retry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self, Self::Starting { _task: _ }) {
            return;
        }
        let starting = cx.spawn_in(window, async move |this, cx| {
            let started = startup::start().await;
            drop(this.update_in(cx, |this, window, cx| {
                *this = Self::new(started, window, cx);
                cx.notify();
            }));
        });
        *self = Self::Starting { _task: starting };
        cx.notify();
    }
}
