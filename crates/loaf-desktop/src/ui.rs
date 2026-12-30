//! Loaf's design system for the desktop: tokens, fonts and components.
//! Feature code lays these out and never reads a token, sets a font, colour
//! or text size, or uses gpui-component directly.

pub mod alert_line;
pub mod assets;
pub mod avatar;
pub mod badge;
pub mod banner;
pub mod brand_panel;
pub mod button;
pub mod call_section;
pub mod card;
pub mod checkbox;
pub mod focus_ring;
pub mod fonts;
pub mod heading;
pub mod icon;
pub mod icon_button;
pub mod input;
pub mod inset_panel;
pub mod json;
pub mod lightbox;
pub mod link_card;
pub mod list_row;
pub mod loading_loaf;
pub mod logo;
pub mod menu;
pub mod message;
pub mod message_box;
pub mod message_list;
pub mod motion;
pub mod pane_header;
pub mod people_grid;
pub mod picture;
pub mod popover;
pub mod progress;
pub mod rich_text;
pub mod row_list;
pub mod segmented;
pub mod select;
pub mod selectable_text;
#[cfg(target_os = "linux")]
pub mod share_picker;
pub mod slider;
pub mod source_view;
pub mod space_rail;
pub mod surface;
pub mod switch;
pub mod tabs;
pub mod text;
pub mod theme;
pub mod tooltip;
pub mod video;
pub mod video_grid;
pub mod video_tile;
pub mod window_chrome;

/// The UI kit renders in both appearances, and buttons honour `disabled`.
#[cfg(test)]
mod unit_tests {
    use alloc::collections::BTreeSet;
    use alloc::rc::Rc;
    use alloc::sync::Arc;
    use core::cell::Cell;

    use gpui::{
        Context, IntoElement, Modifiers, ParentElement as _, Render, Styled as _, TestAppContext, Window,
        WindowAppearance, div,
    };

    use gpui::{AppContext as _, Entity};
    use gpui_component::input::InputState;
    use loaf_core::session::UserId;
    use loaf_core::timeline::Formatted;

    use super::avatar::Avatar;
    use super::brand_panel::BrandPanel;
    use super::button::{Button, Variant};
    use super::call_section::{CallControls, CallSection, CallStage, CameraControl, MicrophoneControl, ShareControl};
    use super::heading::Heading;
    use super::icon::IconName;
    use super::input::Input;
    use super::inset_panel::{Divider, InsetPanel};
    use super::list_row::{Lead, ListRow, ListSection, RowState};
    use super::message::{DayLabel, EmoteRow, LoadNotice, MessageBody, MessageRow};
    use super::progress::Progress;
    use super::rich_text::Spoilers;
    use super::row_list::{ListEntry, RowList, RowListState, RowSpec};
    use super::space_rail::{RailItem, SpaceRail};
    use super::surface::Surface;
    use super::text::TextStyle;
    use super::window_chrome::TitleBarRow;
    use crate::test_support::themed_window;

    /// What the gallery draws that tests find by name.
    const DRAWN: [&str; 19] = [
        "title-bar-row",
        "list-section Channels",
        "space-rail",
        "rail-item Home current",
        "rail-item Loaf",
        "inset-panel",
        "divider down",
        "divider across",
        "list-section Projects",
        "list-row general selected",
        "list-row infra muted",
        "list-row Myra",
        "progress 41",
        "text Today",
        "message-row lead",
        "message-text raw",
        "message-text emote",
        "loading-loaf",
        "call-section hangout",
    ];

    /// Every component, with a counter behind two buttons.
    struct Gallery {
        clicks: Rc<Cell<u32>>,
        field: Entity<InputState>,
        rows: Entity<RowListState>,
    }

    impl Gallery {
        fn new(clicks: Rc<Cell<u32>>, window: &mut Window, cx: &mut Context<Self>) -> Self {
            let field = cx.new(|cx| InputState::new(window, cx));
            let rows = cx.new(|cx| {
                let mut rows = RowListState::new(cx);
                rows.show(
                    vec![
                        ListEntry::Section("Projects".into()),
                        ListEntry::Row(
                            RowSpec::new("!infra:x", "infra")
                                .lead(Lead::Icon(IconName::Hash))
                                .unjoined("join"),
                        ),
                        ListEntry::Row(
                            RowSpec::new("!myra:x", "Myra")
                                .lead(Lead::Avatar(Avatar::person("@myra:x", "Myra")))
                                .nested(),
                        ),
                    ],
                    cx,
                );
                rows
            });
            Self { clicks, field, rows }
        }
    }

    impl Render for Gallery {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let live = Rc::clone(&self.clicks);
            let dead = Rc::clone(&self.clicks);
            Surface::new(
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .child(TitleBarRow)
                    .child(
                        div()
                            .flex()
                            .h_64()
                            .child(SpaceRail::new(Rc::new([RailItem {
                                id: "!loaf:x".into(),
                                name: "Loaf".into(),
                            }])))
                            .child(InsetPanel::new(
                                div()
                                    .flex()
                                    .size_full()
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .w_64()
                                            .child(ListSection::new("Channels").first(true))
                                            .child(ListRow::new("general", "general").state(RowState::Selected))
                                            .child(div().h_32().child(RowList::new(&self.rows))),
                                    )
                                    .child(Divider::Down)
                                    .child(div().flex_1().child(Divider::Across).child(Progress::new(130, 310))),
                            )),
                    )
                    .child(
                        div().size_full().flex().child(BrandPanel).child(messages()).child(
                            div()
                                .flex()
                                .flex_col()
                                .w_64()
                                .child(Heading::new(TextStyle::DisplayMd, "Sign").emphasis("in"))
                                .child(Input::new("note", &self.field).disabled(false))
                                .child(
                                    Button::new("go", "go")
                                        .full_width()
                                        .on_click(move |_, _, _| live.set(live.get().saturating_add(1))),
                                )
                                .child(
                                    Button::new("stop", "stop")
                                        .variant(Variant::Outline)
                                        .full_width()
                                        .disabled(true)
                                        .on_click(move |_, _, _| dead.set(dead.get().saturating_add(1))),
                                )
                                .child(Button::new("back", "back").variant(Variant::Ghost))
                                .child(
                                    CallSection::new(
                                        "hangout",
                                        CallStage::Joined,
                                        CallControls::new(
                                            MicrophoneControl::Muted,
                                            CameraControl::Off,
                                            ShareControl::Off,
                                        ),
                                    )
                                    .encrypted(true),
                                ),
                        ),
                    ),
            )
        }
    }

    /// One of each row a channel's messages draw.
    fn messages() -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .w_96()
            .child(DayLabel::new("Today"))
            .child(MessageRow::lead(
                "lead",
                UserId::try_from("@mika:x").unwrap(),
                "Mika",
                "9:12 AM",
                MessageBody::Text("morning".into()),
            ))
            .child(MessageRow::continued("raw", MessageBody::RawJson("{}".into())))
            .child(EmoteRow::new(
                "emote",
                Formatted::plain("waves").led_by("Mika", &UserId::try_from("@mika:x").unwrap()),
                Spoilers::new(BTreeSet::new(), Arc::new(|_, _| {})),
            ))
            .child(LoadNotice::loading_older("older", "loading older messages"))
            .child(LoadNotice::failed_older(
                "failed",
                "Couldn't load older messages: can't reach x.",
            ))
    }

    /// Asserts every name in [`DRAWN`] is drawn.
    fn assert_drawn(cx: &mut gpui::VisualTestContext) {
        for selector in DRAWN {
            assert!(cx.debug_bounds(selector).is_some(), "{selector} isn't drawn");
        }
    }

    fn click(cx: &mut gpui::VisualTestContext, selector: &'static str) {
        let bounds = cx.debug_bounds(selector).unwrap();
        cx.simulate_click(bounds.center(), Modifiers::none());
    }

    #[gpui::test]
    fn renders_light(cx: &mut TestAppContext) {
        let clicks = Rc::new(Cell::new(0));
        let (_, cx) = themed_window(cx, WindowAppearance::Light, |window, cx| {
            Gallery::new(clicks, window, cx)
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("button go").is_some());
        assert_drawn(cx);
    }

    #[gpui::test]
    fn renders_dark(cx: &mut TestAppContext) {
        let clicks = Rc::new(Cell::new(0));
        let (_, cx) = themed_window(cx, WindowAppearance::Dark, |window, cx| {
            Gallery::new(clicks, window, cx)
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("button back").is_some());
        assert_drawn(cx);
    }

    #[gpui::test]
    fn button_click_runs(cx: &mut TestAppContext) {
        let clicks = Rc::new(Cell::new(0));
        let counter = Rc::clone(&clicks);
        let (_, cx) = themed_window(cx, WindowAppearance::Light, |window, cx| {
            Gallery::new(counter, window, cx)
        });
        cx.run_until_parked();
        click(cx, "button go");
        assert_eq!(clicks.get(), 1);
    }

    #[gpui::test]
    fn button_disabled_ignores_click(cx: &mut TestAppContext) {
        let clicks = Rc::new(Cell::new(0));
        let counter = Rc::clone(&clicks);
        let (_, cx) = themed_window(cx, WindowAppearance::Light, |window, cx| {
            Gallery::new(counter, window, cx)
        });
        cx.run_until_parked();
        click(cx, "button stop");
        assert_eq!(clicks.get(), 0);
    }

    #[gpui::test]
    fn link_is_taller_than_its_padding(cx: &mut TestAppContext) {
        let clicks = Rc::new(Cell::new(0));
        let (_, cx) = themed_window(cx, WindowAppearance::Light, |window, cx| {
            Gallery::new(clicks, window, cx)
        });
        cx.run_until_parked();
        let bounds = cx.debug_bounds("button back").unwrap();
        assert!(bounds.size.height > gpui::px(8.0), "the label adds height: {bounds:?}");
    }
}
