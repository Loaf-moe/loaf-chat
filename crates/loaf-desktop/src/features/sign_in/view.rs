//! How each sign-in state looks: the brand panel beside a 340px form column.

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use loaf_core::session::{Server, SignedOut};

use super::copy::{
    self, ANOTHER_SERVER, COULDNT_SIGN_IN, NO_WAY_IN, USE_A_PASSWORD, cant_sign_in_to, continue_with, finish_on, found,
    looking_for, sign_in_to,
};
use super::password::{PasswordField, PasswordForm};
use super::server_entry::{Lookup, ServerEntry};
use super::{Screen, SignInScreen};
use crate::ui::banner::{Banner, BannerSlot, BannerTone};
use crate::ui::brand_panel::BrandPanel;
use crate::ui::button::{Button, TRY_AGAIN, Variant};
use crate::ui::input::Input;
use crate::ui::motion::arrive::PageFade;
use crate::ui::surface::Surface;
use crate::ui::text::{Text, TextStyle, Tone};
use crate::ui::theme::{SPACE_2, SPACE_3, SPACE_8};

/// The form column's widest.
const COLUMN: f32 = 340.0;

impl Render for SignInScreen {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = self.screen.page();
        let form = match &self.screen {
            Screen::Discovering { name, _task: _ } => vec![
                title(sign_in_to(name)),
                Text::new(TextStyle::Body, looking_for(name))
                    .tone(Tone::Muted)
                    .into_any_element(),
            ],
            Screen::Choose {
                server,
                error,
                prefill: _,
            } => choices(server, error.as_deref(), cx),
            Screen::Browser {
                name,
                server: _,
                prefill: _,
                _task: _,
            } => vec![
                title("finish in your browser"),
                Text::new(TextStyle::Body, finish_on(name))
                    .tone(Tone::Body)
                    .into_any_element(),
                Button::new("cancel", "cancel")
                    .variant(Variant::Outline)
                    .full_width()
                    .on_click(cx.listener(|this, _, _, cx| this.cancel_browser(cx)))
                    .into_any_element(),
            ],
            Screen::Password(form) => password(form, cx),
            Screen::ServerEntry(entry) => server_entry(entry, &self.home, cx),
            Screen::Unreachable {
                name,
                title: banner,
                detail,
            } => vec![
                title(sign_in_to(name)),
                Banner::new(BannerTone::Danger, banner.clone())
                    .body(detail.clone())
                    .into_any_element(),
                Button::new("retry", TRY_AGAIN)
                    .full_width()
                    .on_click(cx.listener(|this, _, _, cx| this.retry(cx)))
                    .into_any_element(),
                another_server(Variant::Ghost, cx),
            ],
            Screen::NoWayIn { server } => vec![
                title(sign_in_to(server.name())),
                Banner::new(BannerTone::Danger, cant_sign_in_to(server.name()))
                    .body(NO_WAY_IN)
                    .into_any_element(),
                another_server(Variant::Primary, cx),
            ],
        };
        Surface::new(
            div().size_full().flex().child(BrandPanel).child(scrolling_pane(
                div()
                    .debug_selector(|| "sign-in column".into())
                    .w_full()
                    .max_w(px(COLUMN))
                    .flex()
                    .flex_col()
                    .gap(SPACE_3)
                    .children(restore_banner(&self.signed_out))
                    .child(PageFade::new(page, div().flex().flex_col().gap(SPACE_3).children(form))),
            )),
        )
    }
}

/// The pane beside the brand panel, holding `column` in its middle. A
/// column taller than the window starts `space-3` from the top and scrolls
/// to `space-3` past its end.
fn scrolling_pane(column: impl IntoElement) -> impl IntoElement {
    div()
        .id("sign-in pane")
        .flex_1()
        .min_w_0()
        .h_full()
        .overflow_y_scroll()
        .child(
            div()
                .min_h_full()
                .flex()
                .items_center()
                .justify_center()
                .px(SPACE_8)
                .py(SPACE_3)
                .child(column),
        )
}

/// Why the stored session didn't restore, if it didn't: it stays on every
/// page until a sign-in attempt wipes the stored session.
fn restore_banner(signed_out: &SignedOut) -> Option<Banner> {
    signed_out.restore_error().map(|error| {
        let (title, body) = copy::restore_banner(&error);
        Banner::new(BannerTone::Danger, title).body(body)
    })
}

/// A server's ways in: a button per browser method, the password form, and
/// the way to another server; a failed browser try's banner above them.
fn choices(server: &Server, error: Option<&str>, cx: &Context<SignInScreen>) -> Vec<AnyElement> {
    let banner = error.map(|error| Banner::new(BannerTone::Danger, COULDNT_SIGN_IN).body(error.to_owned()));
    let mut form = vec![
        title(sign_in_to(server.name())),
        BannerSlot::new("choices error", banner).into_any_element(),
    ];
    for (index, browser) in server.browser_sign_ins().into_iter().enumerate() {
        let variant = if index == 0 {
            Variant::Primary
        } else {
            Variant::Secondary
        };
        form.push(
            Button::new(("browser", index), continue_with(browser.name()))
                .variant(variant)
                .full_width()
                .on_click(cx.listener(move |this, _, window, cx| this.start_browser(index, window, cx)))
                .into_any_element(),
        );
    }
    if server.password_sign_in().is_some() {
        form.push(
            Button::new("password", USE_A_PASSWORD)
                .variant(Variant::Outline)
                .full_width()
                .on_click(cx.listener(|this, _, window, cx| this.use_password(window, cx)))
                .into_any_element(),
        );
    }
    form.push(another_server(Variant::Ghost, cx));
    form
}

/// The username and password form, each error under its field.
fn password(form: &PasswordForm, cx: &Context<SignInScreen>) -> Vec<AnyElement> {
    let (label, enabled) = form.button_label(cx);
    let running = form.running.is_some();
    let field_error = |field| form.error_for(field).map(SharedString::from);
    let banner = form
        .form_error()
        .map(|error| Banner::new(BannerTone::Danger, COULDNT_SIGN_IN).body(error));
    let mut elements = vec![
        title(sign_in_to(form.server.name())),
        BannerSlot::new("password error", banner).into_any_element(),
    ];
    elements.extend([
        Input::new("username", &form.username)
            .error(field_error(PasswordField::Username))
            .disabled(running)
            .into_any_element(),
        Input::new("password", &form.password)
            .error(field_error(PasswordField::Password))
            .disabled(running)
            .into_any_element(),
        Button::new("sign-in", label)
            .full_width()
            .disabled(!enabled)
            .on_click(cx.listener(|this, _, window, cx| this.submit_password(window, cx)))
            .into_any_element(),
        if form.server.browser_sign_ins().is_empty() {
            another_server(Variant::Ghost, cx)
        } else {
            Button::new("back", "back")
                .variant(Variant::Ghost)
                .full_width()
                .on_click(cx.listener(|this, _, _, cx| this.back_to_choices(cx)))
                .into_any_element()
        },
    ]);
    elements
}

/// The server field with its lookup as the hint, and "continue".
fn server_entry(entry: &ServerEntry, home: &str, cx: &Context<SignInScreen>) -> Vec<AnyElement> {
    let field = Input::new("server", &entry.field);
    let field = match &entry.lookup {
        Lookup::Idle | Lookup::Waiting { _timer: _ } => field,
        Lookup::Looking { host, _task: _ } => field.hint(looking_for(host)),
        Lookup::Found { server, prefill: _ } => field.hint(found(server.name())),
        Lookup::Failed(message) => field.error(Some(message.clone().into())),
    };
    let found = matches!(entry.lookup, Lookup::Found { server: _, prefill: _ });
    vec![
        title("which server?"),
        field.into_any_element(),
        Button::new("continue", "continue")
            .full_width()
            .disabled(!found)
            .on_click(cx.listener(|this, _, _, cx| this.continue_to_server(cx)))
            .into_any_element(),
        Button::new("home", format!("back to {home}"))
            .variant(Variant::Ghost)
            .full_width()
            .on_click(cx.listener(|this, _, _, cx| this.back_to_home(cx)))
            .into_any_element(),
    ]
}

/// The screen's title, with `space-2` under it.
fn title(text: impl Into<SharedString>) -> AnyElement {
    div()
        .pb(SPACE_2)
        .child(Text::new(TextStyle::TitleLg, text))
        .into_any_element()
}

/// The way to the server field.
fn another_server(variant: Variant, cx: &Context<SignInScreen>) -> AnyElement {
    Button::new("another", ANOTHER_SERVER)
        .variant(variant)
        .full_width()
        .on_click(cx.listener(|this, _, window, cx| this.use_another_server(window, cx)))
        .into_any_element()
}
