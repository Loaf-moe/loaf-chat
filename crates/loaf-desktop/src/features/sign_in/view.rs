//! How each sign-in state looks: the brand panel beside a 340px form column.

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use loaf_core::session::{RestoreError, Server};

use super::password::{PasswordField, PasswordForm};
use super::server_entry::{Lookup, ServerEntry};
use super::{Screen, SignInScreen};
use crate::features::settings;
use crate::messages;
use crate::ui::banner::{Banner, BannerSlot, BannerTone};
use crate::ui::brand_panel::BrandPanel;
use crate::ui::button::{Button, Variant};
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
                title(messages::sign_in_to(name)),
                Text::new(TextStyle::Body, messages::looking_for(name))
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
                title(messages::FINISH_IN_YOUR_BROWSER),
                Text::new(TextStyle::Body, messages::sign_in_on(name))
                    .tone(Tone::Body)
                    .into_any_element(),
                Button::new("cancel", messages::CANCEL)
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
                title(messages::sign_in_to(name)),
                Banner::new(BannerTone::Danger, banner.clone())
                    .body(detail.clone())
                    .into_any_element(),
                Button::new("retry", messages::TRY_AGAIN)
                    .full_width()
                    .on_click(cx.listener(|this, _, _, cx| this.retry(cx)))
                    .into_any_element(),
                another_server(Variant::Ghost, cx),
            ],
            Screen::NoWayIn { server } => vec![
                title(messages::sign_in_to(server.name())),
                Banner::new(BannerTone::Danger, messages::cant_sign_in_to(server.name()))
                    .body(messages::OFFERS_NO_WAY_IN)
                    .into_any_element(),
                another_server(Variant::Primary, cx),
            ],
        };
        Surface::new(
            div().size_full().flex().child(BrandPanel).child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(scrolling_pane(
                        div()
                            .debug_selector(|| "sign-in column".into())
                            .w_full()
                            .max_w(px(COLUMN))
                            .flex()
                            .flex_col()
                            .gap(SPACE_3)
                            .children(self.restore_error.as_ref().map(restore_banner))
                            .child(PageFade::new(page, div().flex().flex_col().gap(SPACE_3).children(form))),
                    ))
                    .child(div().absolute().top(SPACE_3).right(SPACE_3).child(settings::gear())),
            ),
        )
    }
}

/// The pane beside the brand panel, holding `column` in its middle. A
/// column taller than the window starts `space-3` from the top and scrolls
/// to `space-3` past its end.
fn scrolling_pane(column: impl IntoElement) -> impl IntoElement {
    div().id("sign-in pane").size_full().overflow_y_scroll().child(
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

/// Why the stored session didn't restore: it stays on every page until a
/// sign-in attempt starts.
fn restore_banner(error: &RestoreError) -> Banner {
    let messages::BannerText { title, body } = messages::BannerText::for_restore(error);
    Banner::new(BannerTone::Danger, title).body(body)
}

/// A server's ways in: a button per browser method, the password form, and
/// the way to another server; a failed browser try's banner above them.
fn choices(server: &Server, error: Option<&str>, cx: &Context<SignInScreen>) -> Vec<AnyElement> {
    let banner = error.map(|error| Banner::new(BannerTone::Danger, messages::COULDNT_SIGN_IN).body(error.to_owned()));
    let mut form = vec![
        title(messages::sign_in_to(server.name())),
        BannerSlot::new("choices error", banner).into_any_element(),
    ];
    for (index, browser) in server.browser_sign_ins().into_iter().enumerate() {
        let variant = if index == 0 {
            Variant::Primary
        } else {
            Variant::Secondary
        };
        form.push(
            Button::new(("browser", index), messages::continue_with(browser.name()))
                .variant(variant)
                .full_width()
                .on_click(cx.listener(move |this, _, window, cx| this.start_browser(index, window, cx)))
                .into_any_element(),
        );
    }
    if server.password_sign_in().is_some() {
        form.push(
            Button::new("password", messages::USE_A_PASSWORD)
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
        .map(|error| Banner::new(BannerTone::Danger, messages::COULDNT_SIGN_IN).body(error));
    let mut elements = vec![
        title(messages::sign_in_to(form.server.name())),
        BannerSlot::new("password error", banner).into_any_element(),
    ];
    elements.extend([
        Input::new(messages::USERNAME, &form.username)
            .error(field_error(PasswordField::Username))
            .disabled(running)
            .into_any_element(),
        Input::new(messages::PASSWORD, &form.password)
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
            Button::new("back", messages::BACK)
                .variant(Variant::Ghost)
                .full_width()
                .on_click(cx.listener(|this, _, _, cx| this.back_to_choices(cx)))
                .into_any_element()
        },
    ]);
    elements
}

/// The server field with its lookup as the hint, and the continue button.
fn server_entry(entry: &ServerEntry, home: &str, cx: &Context<SignInScreen>) -> Vec<AnyElement> {
    let field = Input::new(messages::SERVER, &entry.field);
    let field = match &entry.lookup {
        Lookup::Idle | Lookup::Waiting { _timer: _ } => field,
        Lookup::Looking { host, _task: _ } => field.hint(messages::looking_for(host)),
        Lookup::Found { server, prefill: _ } => field.hint(messages::found(server.name())),
        Lookup::Failed(message) => field.error(Some(message.clone().into())),
    };
    let found = matches!(entry.lookup, Lookup::Found { server: _, prefill: _ });
    vec![
        title(messages::WHICH_SERVER),
        field.into_any_element(),
        Button::new("continue", messages::CONTINUE)
            .full_width()
            .disabled(!found)
            .on_click(cx.listener(|this, _, _, cx| this.continue_to_server(cx)))
            .into_any_element(),
        Button::new("home", messages::back_to(home))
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
    Button::new("another", messages::USE_ANOTHER_SERVER)
        .variant(variant)
        .full_width()
        .on_click(cx.listener(|this, _, window, cx| this.use_another_server(window, cx)))
        .into_any_element()
}
