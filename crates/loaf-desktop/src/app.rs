//! The window's root view: routes the app's state to a screen.

use alloc::sync::Arc;
use gpui::{
    AnyElement, AppContext as _, Context, Entity, Global, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, Styled as _, Subscription, Task, Window, div, px,
};

use loaf_core::core::AppState;
use loaf_core::session::{Account, Ended, SessionState};

use crate::bridge::{Bridge, ObservedSession, ObservedSettings, ObservedSync};
use crate::features::first_sync::FirstSync;
use crate::features::settings::{Closed, SettingsScreen};
use crate::features::shell::Shell;
use crate::features::sign_in::SignInScreen;
use crate::messages::TRY_AGAIN;
use crate::platform::system_settings::SystemAppearance;
use crate::startup::{self, Failure};
use crate::ui::button::Button;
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
        session: Entity<ObservedSession>,
        /// The page for that state.
        page: Page,
        /// Follows the session.
        _observing: Subscription,
        /// The settings page, over the page, and what closes it.
        settings: Option<(Entity<SettingsScreen>, Subscription)>,
        /// The settings, and what wears the appearance they pick as they
        /// and the system's appearance change.
        _wearing: (Entity<ObservedSettings>, [Subscription; 2]),
    },
    /// The app couldn't start; its button retries.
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
}

impl Render for Root {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Self::Started {
            settings: Some((screen, _)),
            session: _,
            page: _,
            _observing: _,
            _wearing: _,
        } = self
        {
            return div()
                .relative()
                .size_full()
                .child(screen.clone())
                .child(WindowChrome)
                .into_any_element();
        }
        let content: AnyElement = match self {
            Self::Started {
                page: Page::SignIn(screen),
                session: _,
                _observing: _,
                settings: _,
                _wearing: _,
            } => screen.clone().into_any_element(),
            Self::Started {
                page: Page::FirstSync { page, _following: _ },
                session: _,
                _observing: _,
                settings: _,
                _wearing: _,
            } => page.clone().into_any_element(),
            Self::Started {
                page: Page::Shell(shell),
                session: _,
                _observing: _,
                settings: _,
                _wearing: _,
            } => shell.clone().into_any_element(),
            Self::Started {
                page: Page::Ending,
                session: _,
                _observing: _,
                settings: _,
                _wearing: _,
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
        div()
            .relative()
            .size_full()
            .child(content)
            .child(WindowChrome)
            .into_any_element()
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
        let session = bridge.observe_session(cx);
        let settings = Bridge::observe_settings(bridge.core().settings(), cx);
        cx.set_global(bridge);
        startup::apply_settings(window, cx);
        let wearing = cx.observe_in(&settings, window, |_, _, window, cx| {
            startup::apply_settings(window, cx);
        });
        let following_system = cx.observe_global_in::<SystemAppearance>(window, |_, window, cx| {
            startup::apply_settings(window, cx);
        });
        let page = Self::build_page(&session, window, cx);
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
            settings: None,
            _wearing: (settings, [wearing, following_system]),
        }
    }

    /// The page for the state `session` holds.
    fn build_page(session: &Entity<ObservedSession>, window: &mut Window, cx: &mut Context<Self>) -> Page {
        match session.read(cx).state().clone() {
            SessionState::SignedOut(signed_out) => {
                let home = cx.global::<Home>().0.clone();
                Page::SignIn(cx.new(|cx| SignInScreen::new(home, signed_out, session, cx)))
            }
            SessionState::SignedIn(account) => Bridge::observe_sync(&account.rooms(), cx)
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
        sync: Entity<ObservedSync>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<Page, Ended> {
        if sync.read(cx).is_ready() {
            return Ok(Page::Shell(Shell::open(account, sync, window, cx)?));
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
                settings: _,
                _wearing: _,
            } => Some(page),
            Self::Started {
                page: Page::SignIn(_) | Page::Shell(_) | Page::Ending,
                session: _,
                _observing: _,
                settings: _,
                _wearing: _,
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
            settings: _,
            _wearing: _,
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
    /// showing its state stays.
    fn show_page_for_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Self::Started {
            session,
            page,
            _observing: _,
            settings: _,
            _wearing: _,
        } = self
        else {
            return;
        };
        if page.is_for(session.read(cx).state()) {
            return;
        }
        let session = session.clone();
        let page = Self::build_page(&session, window, cx);
        self.show(page, cx);
    }

    /// Shows the settings page over the page; does nothing while the core
    /// isn't running or it's already shown.
    pub fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Self::Started {
            settings: shown @ None,
            session: _,
            page,
            _observing: _,
            _wearing: _,
        } = self
        else {
            return;
        };
        let call = match page {
            Page::Shell(shell) => Some(shell.read(cx).call()),
            Page::SignIn(_) | Page::FirstSync { page: _, _following: _ } | Page::Ending => None,
        };
        let screen = cx.new(|cx| SettingsScreen::new(call, window, cx));
        let closing = cx.subscribe(&screen, |this, _, _: &Closed, cx| this.close_settings(cx));
        *shown = Some((screen, closing));
        cx.notify();
    }

    /// Takes the settings page away, back to the page under it.
    fn close_settings(&mut self, cx: &mut Context<Self>) {
        if let Self::Started {
            settings: shown,
            session: _,
            page: _,
            _observing: _,
            _wearing: _,
        } = self
        {
            *shown = None;
            cx.notify();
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
