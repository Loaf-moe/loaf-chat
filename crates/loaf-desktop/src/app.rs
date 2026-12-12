//! The window's root view: routes the app's state to a screen.

use alloc::sync::Arc;
use gpui::{
    AnyElement, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _, Subscription,
    Task, Window, div,
};

use loaf_core::core::AppState;
use loaf_core::session::SessionState;

use crate::bridge::{Bridge, SessionModel};
use crate::features::sign_in::{LOAF_MOE, SignInScreen};
use crate::features::signed_in::SignedIn;
use crate::startup::{self, Failure};
use crate::ui::button::{Button, TRY_AGAIN};
use crate::ui::fonts;
use crate::ui::heading::Heading;
use crate::ui::theme::Theme;
use crate::ui::window_chrome::WindowChrome;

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
        div().relative().size_full().child(content).child(WindowChrome)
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

    /// The page showing, once started.
    #[cfg(test)]
    #[must_use]
    pub const fn page(&self) -> Option<&Page> {
        match self {
            Self::Started {
                page,
                session: _,
                _observing: _,
            } => Some(page),
            Self::Failed(_) | Self::Starting { _task: _ } => None,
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
                Page::SignIn(cx.new(|cx| SignInScreen::new(LOAF_MOE.to_owned(), signed_out, window, cx)))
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

#[cfg(test)]
mod tests {
    #[cfg(target_os = "linux")]
    use gpui::{Decorations, Tiling};
    use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext, WindowAppearance};

    use super::{Page, Root};
    #[cfg(target_os = "macos")]
    use crate::startup::Failure;
    use crate::test_support::{Homeserver, Ports, eventually, signed_out, themed_window};
    use crate::ui::window_chrome::SELECTOR;

    /// A root on a bridge over `ports`.
    fn root<'cx>(cx: &'cx mut TestAppContext, ports: &Ports) -> (Entity<Root>, &'cx mut VisualTestContext) {
        cx.executor().allow_parking();
        let bridge = ports.bridge();
        themed_window(cx, WindowAppearance::Light, move |window, cx| {
            Root::new(Ok(bridge), window, cx)
        })
    }

    fn signed_in(cx: &mut VisualTestContext, root: &Entity<Root>) -> bool {
        cx.read(|cx| matches!(root.read(cx).page(), Some(Page::SignedIn(_))))
    }

    fn signing_in(cx: &mut VisualTestContext, root: &Entity<Root>) -> bool {
        cx.read(|cx| matches!(root.read(cx).page(), Some(Page::SignIn(_))))
    }

    /// Signs in once on `ports`, so their secrets hold a session.
    fn stored_session(ports: &Ports, server: &Homeserver) {
        let bridge = ports.bridge();
        let signed_out = signed_out(&bridge);
        let address = server.address();
        ports.block_on(async move {
            let server = signed_out.discover(&address).await.unwrap();
            server.password_sign_in().unwrap().sign_in("alice", "pw").await.unwrap();
        });
    }

    fn server(ports: &Ports) -> Homeserver {
        ports.block_on(async {
            let server = Homeserver::new().await;
            server.offers_password().await;
            server.accepts_password("alice", "pw").await;
            server.accepts_logout().await;
            server
        })
    }

    #[cfg(target_os = "macos")]
    #[gpui::test]
    fn the_sign_in_page_has_the_window_chrome(cx: &mut TestAppContext) {
        let ports = Ports::new();
        let (_, cx) = root(cx, &ports);
        assert!(cx.debug_bounds(SELECTOR).is_some());
    }

    /// gpui's test window reports server decorations, as a compositor that
    /// draws its own title bar does.
    #[cfg(target_os = "linux")]
    #[gpui::test]
    fn server_decorations_get_no_chrome(cx: &mut TestAppContext) {
        let ports = Ports::new();
        let (_, cx) = root(cx, &ports);
        assert!(cx.debug_bounds(SELECTOR).is_none());
    }

    #[cfg(target_os = "linux")]
    #[gpui::test]
    fn client_decorations_get_the_chrome(cx: &mut TestAppContext) {
        let ports = Ports::new();
        let (_, cx) = root(cx, &ports);
        let decorations = Decorations::Client {
            tiling: Tiling::default(),
        };
        let window = cx.update(|window, _| window.window_handle());
        cx.simulate_window_decorations_change(window, decorations);
        cx.run_until_parked();
        assert!(cx.debug_bounds(SELECTOR).is_some());
    }

    #[cfg(target_os = "macos")]
    #[gpui::test]
    fn the_failure_face_has_the_window_chrome(cx: &mut TestAppContext) {
        let failure = Failure {
            heading: "loaf couldn't start".to_owned(),
            detail: "why".to_owned(),
        };
        let (_, cx) = themed_window(cx, WindowAppearance::Light, move |window, cx| {
            Root::new(Err(failure), window, cx)
        });
        assert!(cx.debug_bounds(SELECTOR).is_some());
    }

    #[gpui::test]
    fn restored_session_opens_signed_in(cx: &mut TestAppContext) {
        let ports = Ports::new();
        let server = server(&ports);
        stored_session(&ports, &server);
        let (root, cx) = root(cx, &ports);
        assert!(signed_in(cx, &root));
        assert!(cx.debug_bounds("button sign out").is_some());
    }

    #[gpui::test]
    fn sign_out_returns_to_sign_in(cx: &mut TestAppContext) {
        let ports = Ports::new();
        let server = server(&ports);
        stored_session(&ports, &server);
        let (root, cx) = root(cx, &ports);
        cx.run_until_parked();
        let bounds = cx.debug_bounds("button sign out").unwrap();
        cx.simulate_click(bounds.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(signing_in(cx, &root) || cx.debug_bounds("button signing out…").is_some());
        eventually(cx, |cx| signing_in(cx, &root));
    }
}
