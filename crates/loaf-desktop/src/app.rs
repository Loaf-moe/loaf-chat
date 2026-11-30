//! The window's root view: routes the app's state to a screen.

use std::path::PathBuf;

use gpui::{Context, IntoElement, ParentElement as _, Render, Styled as _, Window, div};
use gpui_component::button::Button;

use crate::bridge::Bridge;
use crate::startup;

use crate::ui::fonts;
use crate::ui::theme::Theme;

/// What the window shows.
pub enum Root {
    /// The core is running.
    Started,
    /// The core couldn't start: the data folder couldn't be created.
    Failed {
        /// The folder that couldn't be created.
        data_dir: PathBuf,
        /// Why, in the platform's words.
        message: String,
    },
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
            Self::Started => body.child(div().font_family(fonts::DISPLAY).text_3xl().child("loaf")),
            Self::Failed { data_dir, message } => body
                .child(
                    div()
                        .font_family(fonts::DISPLAY)
                        .text_2xl()
                        .child(format!("couldn't create the data folder at {}", data_dir.display())),
                )
                .child(div().text_color(theme.text_muted).child(message.clone()))
                .child(
                    Button::new("try-again")
                        .label("try again")
                        .on_click(cx.listener(|this, _, _, cx| this.retry(cx))),
                ),
        }
    }
}

impl Root {
    /// Starts the core again after a failed start.
    fn retry(&mut self, cx: &mut Context<Self>) {
        match Bridge::start(startup::config()) {
            Ok(bridge) => {
                cx.set_global(bridge);
                *self = Self::Started;
            }
            Err(error) => {
                if let Self::Failed { message, data_dir: _ } = self {
                    *message = error.to_string();
                }
            }
        }
        cx.notify();
    }
}
