//! How each sign-in state looks: layout B, the brand panel beside the form.

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _, Render, Styled as _, Window, div, px,
};
use loaf_core::session::Server;

use super::copy::{ANOTHER_SERVER, continue_with, looking_for, to_server};
use super::password::PasswordForm;
use super::server_entry::{Lookup, ServerEntry};
use super::{LOAF_MOE, Screen, SignInScreen};
use crate::ui::brand_panel::BrandPanel;
use crate::ui::button::{Button, TRY_AGAIN};
use crate::ui::error_note::ErrorNote;
use crate::ui::fonts;
use crate::ui::heading::Heading;
use crate::ui::spinner::Spinner;
use crate::ui::text_field::TextField;
use crate::ui::theme::Theme;

impl Render for SignInScreen {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.global::<Theme>();
        let form = match &self.screen {
            Screen::Discovering { name, _task: _ } => vec![
                sign_in_heading(),
                subtitle(&theme, looking_for(name)),
                div().pt(px(8.0)).child(Spinner).into_any_element(),
            ],
            Screen::Choose {
                server,
                error,
                prefill: _,
            } => choices(&theme, server, error.as_deref(), cx),
            Screen::Browser {
                name,
                server: _,
                prefill: _,
                _task: _,
            } => vec![
                div()
                    .pb(px(8.0))
                    .flex()
                    .justify_center()
                    .child(Spinner)
                    .into_any_element(),
                Heading::new("Finish in your", "browser").into_any_element(),
                subtitle(&theme, format!("sign in on {name}, then come back here")),
                Button::secondary("cancel", "cancel")
                    .on_click(cx.listener(|this, _, _, cx| this.cancel_browser(cx)))
                    .into_any_element(),
            ],
            Screen::Password(form) => password(&theme, form, cx),
            Screen::ServerEntry(entry) => server_entry(&theme, entry, &self.home, cx),
            Screen::Unreachable { name: _, detail } => vec![
                Heading::new("Hmm,", "no answer").into_any_element(),
                subtitle(&theme, detail.clone()),
                Button::primary("retry", TRY_AGAIN)
                    .on_click(cx.listener(|this, _, _, cx| this.retry(cx)))
                    .into_any_element(),
                another_server(ANOTHER_SERVER.to_owned(), cx),
            ],
            Screen::NoWayIn { server } => vec![
                sign_in_heading(),
                subtitle(
                    &theme,
                    format!(
                        "can't sign in to {} from loaf: it offers no way in loaf supports",
                        server.name()
                    ),
                ),
                another_server(ANOTHER_SERVER.to_owned(), cx),
            ],
        };
        div()
            .size_full()
            .flex()
            .bg(theme.surface)
            .text_color(theme.text)
            .font_family(fonts::BODY)
            .child(BrandPanel)
            .child(
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .px(px(32.0))
                    .child(
                        div()
                            .w_full()
                            .max_w(px(340.0))
                            .flex()
                            .flex_col()
                            .gap(px(10.0))
                            .children(form),
                    ),
            )
    }
}

/// A server's ways in: one button per browser method, the password link,
/// and the way to another server.
fn choices(theme: &Theme, server: &Server, error: Option<&str>, cx: &Context<SignInScreen>) -> Vec<AnyElement> {
    let mut form = vec![sign_in_heading(), subtitle(theme, to_server(server.name()))];
    if let Some(error) = error {
        form.push(ErrorNote::new(error.to_owned()).into_any_element());
    }
    for (index, browser) in server.browser_sign_ins().into_iter().enumerate() {
        let label = continue_with(browser.name());
        let button = if index == 0 {
            Button::primary(("browser", index), label)
        } else {
            Button::secondary(("browser", index), label)
        };
        form.push(
            button
                .on_click(cx.listener(move |this, _, window, cx| this.start_browser(index, window, cx)))
                .into_any_element(),
        );
    }
    if server.password_sign_in().is_some() {
        form.push(
            Button::link("password", "use a username and password")
                .on_click(cx.listener(|this, _, window, cx| this.use_password(window, cx)))
                .into_any_element(),
        );
    }
    let another = if server.name() == LOAF_MOE {
        format!("not on {LOAF_MOE}? {ANOTHER_SERVER}")
    } else {
        ANOTHER_SERVER.to_owned()
    };
    form.push(another_server(another, cx));
    form
}

/// The username and password form.
fn password(theme: &Theme, form: &PasswordForm, cx: &Context<SignInScreen>) -> Vec<AnyElement> {
    let (label, enabled) = form.button_label(cx);
    let running = form.running.is_some();
    let mut elements = vec![sign_in_heading(), subtitle(theme, to_server(form.server.name()))];
    if let Some(error) = &form.error {
        elements.push(ErrorNote::new(error.clone()).into_any_element());
    }
    elements.push(
        TextField::new("username", &form.username)
            .disabled(running)
            .into_any_element(),
    );
    elements.push(
        TextField::new("password", &form.password)
            .disabled(running)
            .into_any_element(),
    );
    elements.push(
        Button::primary("sign-in", label)
            .disabled(!enabled)
            .on_click(cx.listener(|this, _, window, cx| this.submit_password(window, cx)))
            .into_any_element(),
    );
    elements.push(match form.server.browser_sign_ins().first() {
        Some(browser) => Button::link("back", format!("back to {}", continue_with(browser.name())))
            .on_click(cx.listener(|this, _, _, cx| this.back_to_choices(cx)))
            .into_any_element(),
        None => another_server(ANOTHER_SERVER.to_owned(), cx),
    });
    elements
}

/// The server field, the line saying where its lookup is, and "continue".
fn server_entry(theme: &Theme, entry: &ServerEntry, home: &str, cx: &Context<SignInScreen>) -> Vec<AnyElement> {
    let line = match &entry.lookup {
        Lookup::Idle | Lookup::Waiting { _timer: _ } => String::new(),
        Lookup::Looking { host, _task: _ } => looking_for(host),
        Lookup::Found { server, prefill: _ } => format!("found {}", server.name()),
        Lookup::Failed(message) => message.clone(),
    };
    let found = matches!(entry.lookup, Lookup::Found { server: _, prefill: _ });
    vec![
        Heading::new("Which", "server?").into_any_element(),
        subtitle(theme, "a name, a link, or your full @id".to_owned()),
        TextField::new("server", &entry.field).into_any_element(),
        div()
            .h(px(18.0))
            .px(px(4.0))
            .text_xs()
            .text_color(theme.text_muted)
            .debug_selector(|| format!("lookup {line}"))
            .child(line)
            .into_any_element(),
        Button::primary("continue", "continue")
            .disabled(!found)
            .on_click(cx.listener(|this, _, _, cx| this.continue_to_server(cx)))
            .into_any_element(),
        Button::link("home", format!("back to {home}"))
            .on_click(cx.listener(|this, _, _, cx| this.back_to_home(cx)))
            .into_any_element(),
    ]
}

/// "Sign *in*".
fn sign_in_heading() -> AnyElement {
    Heading::new("Sign", "in").into_any_element()
}

/// The link to the server field.
fn another_server(label: String, cx: &Context<SignInScreen>) -> AnyElement {
    Button::link("another", label)
        .on_click(cx.listener(|this, _, window, cx| this.use_another_server(window, cx)))
        .into_any_element()
}

/// The muted line under a heading.
fn subtitle(theme: &Theme, text: String) -> AnyElement {
    div()
        .pb(px(8.0))
        .text_sm()
        .text_color(theme.text_muted)
        .debug_selector(|| format!("subtitle {text}"))
        .child(text)
        .into_any_element()
}
