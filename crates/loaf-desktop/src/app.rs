//! The window's root view: routes the app's state to a screen.

use alloc::sync::Arc;
use gpui::{
    AnyElement, AppContext as _, Context, Entity, Global, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, Styled as _, Subscription, Task, Window, div, px,
};

use loaf_core::core::AppState;
use loaf_core::session::SessionState;

use crate::bridge::{Bridge, SessionModel};
use crate::features::sign_in::SignInScreen;
use crate::features::signed_in::SignedIn;
use crate::startup::{self, Failure};
use crate::ui::button::{Button, TRY_AGAIN};
use crate::ui::selectable_text::SelectableText;
use crate::ui::surface::Surface;
use crate::ui::text::{Text, TextStyle, Tone};
use crate::ui::theme::{SPACE_2, SPACE_3, SPACE_8};
use crate::ui::window_chrome::WindowChrome;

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
            Self::Starting { _task: _ } => Surface::new(div()).into_any_element(),
            Self::Failed(failure) => {
                let name = format!("start failure {}: {}", failure.heading, failure.detail);
                Surface::new(
                    div()
                        .debug_selector(move || name)
                        .size_full()
                        .flex()
                        .flex_col()
                        .gap(SPACE_3)
                        .px(SPACE_8)
                        .items_center()
                        .justify_center()
                        .child(Text::new(TextStyle::TitleLg, failure.heading.clone()))
                        .child(
                            div().max_w(px(420.0)).text_center().child(
                                SelectableText::new("start failure detail", TextStyle::Body, failure.detail.clone())
                                    .tone(Tone::Body),
                            ),
                        )
                        .child(
                            div().mt(SPACE_2).min_w(px(160.0)).child(
                                Button::new("try-again", TRY_AGAIN)
                                    .full_width()
                                    .on_click(cx.listener(|this, _, window, cx| this.retry(window, cx))),
                            ),
                        ),
                )
                .into_any_element()
            }
        };
        div().relative().size_full().child(content).child(WindowChrome)
    }
}

impl Root {
    /// The root for how startup went.
    pub fn new(started: Result<Bridge, Failure>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        match started {
            Ok(bridge) => Self::from_bridge(bridge, window, cx),
            Err(failure) => Self::Failed(failure),
        }
    }

    /// Keeps the bridge for the app and follows its session.
    fn from_bridge(bridge: Bridge, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let session = bridge.session_model(cx);
        cx.set_global(bridge);
        let page = Self::build_page(session.read(cx).state().clone(), window, cx);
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
    fn build_page(state: SessionState, window: &mut Window, cx: &mut Context<Self>) -> Page {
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
                *page = Self::build_page(state, window, cx);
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
