//! The window's root view: routes the app's state to a screen.

use alloc::sync::Arc;
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, Global, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Styled as _, Subscription, Task, Window, div, px,
};

use loaf_core::core::AppState;
use loaf_core::session::{Account, Ended, SessionState};

use crate::bridge::{Bridge, SessionModel, SyncModel};
use crate::features::first_sync::FirstSync;
use crate::features::shell::Shell;
use crate::features::sign_in::SignInScreen;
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

/// The page for the session's state and, signed in, the sync's.
pub enum Page {
    /// Signed out: a fresh sign-in screen each time.
    SignIn(Entity<SignInScreen>),
    /// Signed in, and no sync has finished on this device yet, or the
    /// server can't sync.
    FirstSync {
        /// The page.
        page: Entity<FirstSync>,
        /// Swaps in the shell once the sync is ready.
        _following: Subscription,
    },
    /// Signed in, and a sync has finished on this device.
    Shell(Entity<Shell>),
    /// Signed in, but the account was signed out before its page could be
    /// built: blank until the session reports signed out.
    Ending,
}

impl Page {
    /// Whether it is a page for the session in `state`: sign-in while signed
    /// out, the first-sync page or the shell while signed in.
    const fn is_for(&self, state: &SessionState) -> bool {
        matches!(
            (state, self),
            (SessionState::SignedOut(_), Self::SignIn(_))
                | (
                    SessionState::SignedIn(_),
                    Self::FirstSync { page: _, _following: _ } | Self::Shell(_) | Self::Ending
                )
        )
    }

    /// Redraws the sign-in screen; does nothing on the other pages.
    fn redraw_sign_in(&self, cx: &mut App) {
        if let Self::SignIn(screen) = self {
            screen.update(cx, |_, cx| cx.notify());
        }
    }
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
                page: Page::FirstSync { page, _following: _ },
                session: _,
                _observing: _,
            } => page.clone().into_any_element(),
            Self::Started {
                page: Page::Shell(shell),
                session: _,
                _observing: _,
            } => shell.clone().into_any_element(),
            Self::Started {
                page: Page::Ending,
                session: _,
                _observing: _,
            }
            | Self::Starting { _task: _ } => Surface::new(div()).into_any_element(),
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
        let observing = cx.observe_in(&session, window, |this, _, window, cx| {
            this.show_page_for_session(window, cx);
        });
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
            SessionState::SignedIn(account) => Bridge::sync_model(&account.rooms(), cx)
                .and_then(|sync| Self::build_signed_in_page(account, sync, window, cx))
                .unwrap_or(Page::Ending),
        }
    }

    /// The page for `account` by its sync's state: the shell once it is
    /// ready, the first-sync page until then.
    ///
    /// # Errors
    ///
    /// [`Ended`] when the account has already been signed out.
    fn build_signed_in_page(
        account: Account,
        sync: Entity<SyncModel>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<Page, Ended> {
        if sync.read(cx).is_ready() {
            return Ok(Page::Shell(Shell::open(account, sync, cx)?));
        }
        let following = cx.observe_in(&sync, window, |this, _, window, cx| {
            this.show_shell_once_synced(window, cx);
        });
        Ok(Page::FirstSync {
            page: cx.new(|cx| FirstSync::new(account, sync, cx)),
            _following: following,
        })
    }

    /// The page that follows `first_sync`, for its account and its sync.
    fn build_page_after(first_sync: &Entity<FirstSync>, window: &mut Window, cx: &mut Context<Self>) -> Page {
        let (account, sync) = {
            let first_sync = first_sync.read(cx);
            (first_sync.account().clone(), first_sync.sync().clone())
        };
        Self::build_signed_in_page(account, sync, window, cx).unwrap_or(Page::Ending)
    }

    /// The first-sync page; `None` while another page, or none, is shown.
    const fn first_sync_page(&self) -> Option<&Entity<FirstSync>> {
        match self {
            Self::Started {
                page: Page::FirstSync { page, _following: _ },
                session: _,
                _observing: _,
            } => Some(page),
            Self::Started {
                page: Page::SignIn(_) | Page::Shell(_) | Page::Ending,
                session: _,
                _observing: _,
            }
            | Self::Failed(_)
            | Self::Starting { _task: _ } => None,
        }
    }

    /// Shows `page` in place of the page shown, and redraws. Does nothing
    /// while the core isn't running.
    fn show(&mut self, page: Page, cx: &mut Context<Self>) {
        if let Self::Started {
            page: shown,
            session: _,
            _observing: _,
        } = self
        {
            *shown = page;
            cx.notify();
        }
    }

    /// Swaps the first-sync page for the shell once the sync is ready,
    /// unless the page is signing out: sign-in replaces it once that ends.
    fn show_shell_once_synced(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(first_sync) = self
            .first_sync_page()
            .filter(|first_sync| first_sync.read(cx).is_finished(cx))
            .cloned()
        else {
            return;
        };
        let page = Self::build_page_after(&first_sync, window, cx);
        self.show(page, cx);
    }

    /// Swaps the page when the session signs in or out. A page already
    /// showing its state stays; a sign-in screen redraws, since it reads
    /// the restore error, which a sign-in attempt clears, as it draws.
    fn show_page_for_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Self::Started {
            session,
            page,
            _observing: _,
        } = self
        else {
            return;
        };
        let state = session.read(cx).state().clone();
        if page.is_for(&state) {
            page.redraw_sign_in(cx);
            return;
        }
        let page = Self::build_page(state, window, cx);
        self.show(page, cx);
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
