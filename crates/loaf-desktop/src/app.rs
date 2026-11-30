//! The window's root view: routes the app's state to a screen.

use gpui::{
    AnyElement, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _, Subscription,
    Window, div,
};
use loaf_core::session::SessionState;

use crate::bridge::{Bridge, SessionModel};
use crate::features::sign_in::{LOAF_MOE, SignInScreen};
use crate::startup::{self, Failure};
use crate::ui::button::Button;
use crate::ui::fonts;
use crate::ui::heading::Heading;
use crate::ui::theme::Theme;

/// What the window shows.
pub enum Root {
    /// The core is running; the screen follows its session.
    Started {
        /// The session's state.
        session: Entity<SessionModel>,
        /// The sign-in screen, while signed out; a new one each time.
        sign_in: Option<Entity<SignInScreen>>,
        /// Follows the session.
        _observing: Subscription,
    },
    /// The app couldn't start; "try again" retries.
    Failed(Failure),
}

impl Render for Root {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.global::<Theme>();
        let content: AnyElement = match self {
            Self::Started {
                sign_in: Some(sign_in),
                session: _,
                _observing: _,
            } => sign_in.clone().into_any_element(),
            Self::Started {
                session,
                sign_in: None,
                _observing: _,
            } => {
                let line = match session.read(cx).state() {
                    SessionState::SignedOut => String::new(),
                    SessionState::SignedIn { user, device: _ } => format!("signed in as {}", user.as_str()),
                };
                centred(&theme)
                    .child(div().font_family(fonts::DISPLAY).text_3xl().child(line))
                    .into_any_element()
            }
            Self::Failed(failure) => centred(&theme)
                .child(Heading::new(failure.heading.clone(), ""))
                .child(div().text_color(theme.text_muted).child(failure.detail.clone()))
                .child(
                    div().w_48().child(
                        Button::primary("try-again", "try again")
                            .on_click(cx.listener(|this, _, window, cx| this.retry(window, cx))),
                    ),
                )
                .into_any_element(),
        };
        div().size_full().child(content)
    }
}

/// A full-window column with its content centred.
fn centred(theme: &Theme) -> gpui::Div {
    div()
        .size_full()
        .flex()
        .flex_col()
        .gap_4()
        .items_center()
        .justify_center()
        .bg(theme.surface)
        .text_color(theme.text)
        .font_family(fonts::BODY)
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
        let observing = cx.observe_in(&session, window, |this, _, window, cx| this.follow_session(window, cx));
        let mut root = Self::Started {
            session,
            sign_in: None,
            _observing: observing,
        };
        root.follow_session(window, cx);
        root
    }

    /// Shows a fresh sign-in screen when the session signs out, and drops it
    /// when it signs in.
    fn follow_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Self::Started {
            session,
            sign_in,
            _observing: _,
        } = self
        {
            match session.read(cx).state() {
                SessionState::SignedOut => {
                    if sign_in.is_none() {
                        *sign_in = Some(cx.new(|cx| SignInScreen::new(LOAF_MOE.to_owned(), window, cx)));
                    }
                }
                SessionState::SignedIn { user: _, device: _ } => *sign_in = None,
            }
            cx.notify();
        }
    }

    /// Starts the core again after a failed start.
    fn retry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        *self = Self::new(startup::start(), window, cx);
        cx.notify();
    }
}
