//! The signed-in placeholder: who you are, and signing out. The room list
//! replaces it in phase 2.

use gpui::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _, Render, Styled as _, Task, Window, div, px,
};
use loaf_core::session::Account;

use crate::ui::button::{Button, Variant};
use crate::ui::surface::Surface;
use crate::ui::text::{Text, TextStyle, Tone};
use crate::ui::theme::{SPACE_2, SPACE_3, SPACE_8};

/// Shows the signed-in account.
pub struct SignedIn {
    /// Who is signed in; signs out.
    account: Account,
    /// The sign-out in flight; it can't be stopped, so the button stays
    /// disabled until the core reports signed out.
    signing_out: Option<Task<()>>,
}

impl SignedIn {
    /// The placeholder for `account`.
    pub const fn new(account: Account) -> Self {
        Self {
            account,
            signing_out: None,
        }
    }

    /// Signs out; the root shows sign-in once the core reports it.
    pub fn sign_out(&mut self, cx: &mut Context<Self>) {
        if self.signing_out.is_some() {
            return;
        }
        let account = self.account.clone();
        // The core finishes a sign-out even if this task is dropped with the page.
        self.signing_out = Some(cx.background_executor().spawn(async move { account.sign_out().await }));
        cx.notify();
    }
}

impl Render for SignedIn {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let user = self.account.user();
        let server = format!(":{}", user.server_name());
        let local = user
            .as_str()
            .strip_suffix(server.as_str())
            .unwrap_or(user.as_str())
            .to_owned();
        let label = if self.signing_out.is_some() {
            "signing out"
        } else {
            "sign out"
        };
        let (local_name, server_name) = (format!("signed in local {local}"), format!("signed in server {server}"));
        Surface::new(
            div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(SPACE_3)
                .px(SPACE_8)
                .child(Text::new(TextStyle::Eyebrow, "signed in").tone(Tone::Muted))
                .child(
                    div()
                        .flex()
                        .child(
                            div()
                                .debug_selector(move || local_name)
                                .child(Text::new(TextStyle::TitleLg, local)),
                        )
                        .child(
                            div()
                                .debug_selector(move || server_name)
                                .child(Text::new(TextStyle::TitleLg, server).tone(Tone::Muted)),
                        ),
                )
                .child(Text::new(TextStyle::Body, "The rest of your loaf is still rising.").tone(Tone::Body))
                .child(
                    div().mt(SPACE_2).min_w(px(160.0)).child(
                        Button::new("sign-out", label)
                            .variant(Variant::Outline)
                            .full_width()
                            .disabled(self.signing_out.is_some())
                            .on_click(cx.listener(|this, _, _, cx| this.sign_out(cx))),
                    ),
                ),
        )
    }
}
