//! The window's root view: routes the app's state to a screen.

use gpui::{Context, Entity, IntoElement, ParentElement as _, Render, Styled as _, Subscription, Window, div};
use gpui_component::button::Button;

use loaf_core::session::SessionState;

use crate::bridge::{Bridge, SessionModel};
use crate::startup::{self, Failure};
use crate::ui::fonts;
use crate::ui::theme::Theme;

/// What the window shows.
pub enum Root {
    /// The core is running; the screen follows its session.
    Started {
        /// The session's state.
        session: Entity<SessionModel>,
        /// Re-renders when it changes.
        _observing: Subscription,
    },
    /// The app couldn't start; "try again" retries.
    Failed(Failure),
}

impl Render for Root {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.global::<Theme>();
        let body = div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .bg(theme.surface)
            .text_color(theme.text)
            .font_family(fonts::BODY);
        match self {
            Self::Started { session, _observing: _ } => {
                let line = match session.read(cx).state() {
                    SessionState::SignedOut => "signed out".to_owned(),
                    SessionState::SignedIn { user, device: _ } => format!("signed in as {}", user.as_str()),
                };
                body.child(div().font_family(fonts::DISPLAY).text_3xl().child("loaf"))
                    .child(div().text_color(theme.text_muted).child(line))
            }
            Self::Failed(failure) => body
                .child(
                    div()
                        .font_family(fonts::DISPLAY)
                        .text_2xl()
                        .child(failure.heading.clone()),
                )
                .child(div().text_color(theme.text_muted).child(failure.detail.clone()))
                .child(
                    Button::new("try-again")
                        .label("try again")
                        .on_click(cx.listener(|this, _, _, cx| this.retry(cx))),
                ),
        }
    }
}

impl Root {
    /// The root for how startup went.
    pub fn new(started: Result<Bridge, Failure>, cx: &mut Context<Self>) -> Self {
        match started {
            Ok(bridge) => Self::started(bridge, cx),
            Err(failure) => Self::Failed(failure),
        }
    }

    /// Keeps the bridge for the app and follows its session.
    fn started(bridge: Bridge, cx: &mut Context<Self>) -> Self {
        let session = bridge.session_model(cx);
        cx.set_global(bridge);
        let observing = cx.observe(&session, |_, _, cx| cx.notify());
        Self::Started {
            session,
            _observing: observing,
        }
    }

    /// Starts the core again after a failed start.
    fn retry(&mut self, cx: &mut Context<Self>) {
        *self = Self::new(startup::start(), cx);
        cx.notify();
    }
}
