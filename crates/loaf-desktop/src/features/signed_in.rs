//! The signed-in placeholder: who you are, and signing out. The room list
//! replaces it in phase 2.

use alloc::sync::Arc;

use gpui::{Context, IntoElement, ParentElement as _, Render, Styled as _, Task, Window, div, px};
use loaf_core::session::UserId;

use crate::bridge::Bridge;
use crate::ui::button::Button;
use crate::ui::fonts;
use crate::ui::theme::Theme;

/// Shows the signed-in account.
pub struct SignedIn {
    /// Who is signed in.
    user: UserId,
    /// The sign-out in flight; it can't be stopped, so the button stays
    /// disabled until the core reports signed out.
    signing_out: Option<Task<Option<()>>>,
}

impl SignedIn {
    /// The placeholder for `user`.
    pub const fn new(user: UserId) -> Self {
        Self {
            user,
            signing_out: None,
        }
    }

    /// Signs out; the root shows sign-in once the core reports it.
    pub fn sign_out(&mut self, cx: &mut Context<Self>) {
        if self.signing_out.is_some() {
            return;
        }
        let session = Arc::clone(cx.global::<Bridge>().core().session());
        // The core finishes a sign-out even if this task is dropped with the page.
        self.signing_out = Some(cx.global::<Bridge>().run(cx, async move { session.sign_out().await }));
        cx.notify();
    }
}

impl Render for SignedIn {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.global::<Theme>();
        let server = self.user.server_name();
        let local = self.user.as_str().strip_suffix(server).unwrap_or(self.user.as_str());
        let label = if self.signing_out.is_some() {
            "signing out…"
        } else {
            "sign out"
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(8.0))
            .bg(theme.surface)
            .text_color(theme.text)
            .font_family(fonts::BODY)
            .child(
                div()
                    .font_family(fonts::MONO)
                    .text_xs()
                    .text_color(theme.text_muted)
                    .child("SIGNED IN"),
            )
            .child(
                div()
                    .flex()
                    .font_family(fonts::DISPLAY)
                    .text_size(px(30.0))
                    .child(local.to_owned())
                    .child(div().text_color(theme.accent).child(server.to_owned())),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(theme.text_muted)
                    .child("the rest of your loaf is still rising 🍞"),
            )
            .child(
                div().pt(px(8.0)).w(px(160.0)).child(
                    Button::secondary("sign-out", label)
                        .disabled(self.signing_out.is_some())
                        .on_click(cx.listener(|this, _, _, cx| this.sign_out(cx))),
                ),
            )
    }
}
