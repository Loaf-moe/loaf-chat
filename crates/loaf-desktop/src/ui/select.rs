//! The design system's Select: a pill that shows one choice and opens a
//! Menu to change it.

use alloc::rc::Rc;

use gpui::{
    App, ElementId, InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, Pixels, RenderOnce,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_base::ElementExt as _;
use gpui_component::Icon;
use gpui_kit_assets::IconName;

use crate::ui::focus_ring::focus_ring;
use crate::ui::fonts;
use crate::ui::menu::Menu;
use crate::ui::motion::part_key;
use crate::ui::popover::Popover;
use crate::ui::theme::{CONTROL_SM, ICON_SM, LINE_HAIRLINE, OPACITY_DISABLED, RADIUS_FULL, SPACE_2, SPACE_3, Scheme};

/// What opening the menu runs.
type OnOpen = Rc<dyn Fn(&mut Window, &mut App)>;
/// What choosing an option runs, with the option's key.
type OnChoose = Rc<dyn Fn(&SharedString, &mut Window, &mut App)>;

/// One thing a select can be set to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectOption {
    /// What choosing it reports.
    pub key: SharedString,
    /// Its row's words.
    pub label: SharedString,
}

impl SelectOption {
    /// The option reported as `key`, listed as `label`.
    pub fn new(key: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self {
            key: key.into(),
            label: label.into(),
        }
    }
}

/// What a select remembers across frames.
struct Held {
    /// Whether its menu is open.
    open: bool,
    /// The row the up and down keys are at.
    highlighted: Option<usize>,
    /// How wide the pill was last drawn.
    width: Pixels,
}

impl Held {
    /// Moves the highlight one row down, or up, among `count` rows,
    /// stopping at the ends.
    fn step(&mut self, down: bool, count: usize) {
        let last = count.saturating_sub(1);
        self.highlighted = Some(match (self.highlighted, down) {
            (None, true) => 0,
            (None, false) => last,
            (Some(at), true) => at.saturating_add(1).min(last),
            (Some(at), false) => at.saturating_sub(1),
        });
    }
}

/// A pill showing the current choice, which opens a Menu of the options.
#[derive(IntoElement)]
pub struct Select {
    /// What it sets: how its state is kept and how tests find it.
    name: SharedString,
    /// The words in the pill: the current choice, or what is missing.
    label: SharedString,
    /// What it can be set to, in the menu's order.
    options: Vec<SelectOption>,
    /// The option that is the current choice.
    chosen: Option<usize>,
    /// Faded, and opening nothing.
    disabled: bool,
    /// What opening the menu runs.
    on_open: Option<OnOpen>,
    /// What choosing an option runs.
    on_choose: Option<OnChoose>,
}

impl Select {
    /// The select named `name` reading `label`, whose menu lists `options`
    /// with the one at `chosen` marked.
    pub fn new(
        name: impl Into<SharedString>,
        label: impl Into<SharedString>,
        options: Vec<SelectOption>,
        chosen: Option<usize>,
    ) -> Self {
        Self {
            name: name.into(),
            label: label.into(),
            options,
            chosen,
            disabled: false,
            on_open: None,
            on_choose: None,
        }
    }

    /// Fades it out; it opens nothing.
    #[must_use]
    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Runs `handler` as the menu opens, before the options are next read.
    #[must_use]
    pub fn on_open(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_open = Some(Rc::new(handler));
        self
    }

    /// Runs `handler` with the key of the option that is picked.
    #[must_use]
    pub fn on_choose(mut self, handler: impl Fn(&SharedString, &mut Window, &mut App) + 'static) -> Self {
        self.on_choose = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for Select {
    #[expect(
        clippy::too_many_lines,
        clippy::arithmetic_side_effects,
        reason = "one pill and its menu, read top to bottom; its width is three small lengths"
    )]
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scheme = *cx.global::<Scheme>();
        let id = ElementId::from(SharedString::from(format!("select {}", self.name)));
        let held = window.use_keyed_state(id.clone(), cx, |_, _| Held {
            open: false,
            highlighted: None,
            width: px(0.0),
        });
        let focus = window
            .use_keyed_state(part_key(&id, "focus"), cx, |_, cx| cx.focus_handle())
            .read(cx)
            .clone();
        let live = !self.disabled && !self.options.is_empty();
        let (open, highlighted, width) = {
            let held = held.read(cx);
            (held.open && live, held.highlighted, held.width)
        };
        let chosen = self.chosen;
        let name = self.name;

        let opens = {
            let (held, on_open) = (held.clone(), self.on_open);
            Rc::new(move |window: &mut Window, cx: &mut App| {
                let opened = held.update(cx, |held, cx| {
                    held.open = !held.open;
                    held.highlighted = chosen;
                    cx.notify();
                    held.open
                });
                if let Some(on_open) = on_open.as_ref().filter(|_| opened) {
                    on_open(window, cx);
                }
            })
        };
        let closes = {
            let held = held.clone();
            move |_: &mut Window, cx: &mut App| {
                held.update(cx, |held, cx| {
                    held.open = false;
                    cx.notify();
                });
            }
        };
        let picks = {
            let (keys, on_choose, closes) = (
                self.options.iter().map(|option| option.key.clone()).collect::<Vec<_>>(),
                self.on_choose,
                closes.clone(),
            );
            Rc::new(move |place: usize, window: &mut Window, cx: &mut App| {
                closes(window, cx);
                if let (Some(key), Some(on_choose)) = (keys.get(place), &on_choose) {
                    on_choose(key, window, cx);
                }
            })
        };

        let selector = format!("select {name}");
        let (click, key_opens, measured) = (Rc::clone(&opens), opens, held.clone());
        let pill = div()
            .id(id)
            .debug_selector(move || selector)
            .w_full()
            .h(CONTROL_SM)
            .px(SPACE_3)
            .flex()
            .items_center()
            .gap(SPACE_2)
            .rounded(RADIUS_FULL)
            .bg(scheme.surface)
            .border(LINE_HAIRLINE)
            .border_color(if open { scheme.focus } else { scheme.border_strong })
            .font_family(fonts::BODY)
            .text_size(px(13.0))
            .line_height(px(18.0))
            .text_color(if live { scheme.ink } else { scheme.ink_muted })
            .when(!live, |pill| pill.opacity(OPACITY_DISABLED))
            .when(live, |pill| {
                pill.track_focus(&focus.tab_stop(true))
                    .focus_visible(|style| style.shadow(focus_ring(&scheme)))
                    .cursor_pointer()
                    .on_click(move |_, window, cx| click(window, cx))
                    .on_key_down(move |event: &KeyDownEvent, window, cx| {
                        if event.keystroke.key == "down" && !open {
                            key_opens(window, cx);
                            cx.stop_propagation();
                        }
                    })
            })
            .on_prepaint(move |inside, _, cx| {
                // Measured inside the pill's edge on each side.
                let width = inside.size.width + LINE_HAIRLINE + LINE_HAIRLINE;
                if measured.read(cx).width != width {
                    measured.update(cx, |held, _| held.width = width);
                }
            })
            .child({
                let reads = format!("select {name} reads {}", self.label);
                div()
                    .debug_selector(move || reads)
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(self.label)
            })
            .child(
                div().flex_none().size(ICON_SM).child(
                    Icon::new(IconName::ChevronsUpDown)
                        .size(ICON_SM)
                        .text_color(scheme.ink_muted),
                ),
            );

        let count = self.options.len();
        let (stepped, key_picks, click_picks) = (held, Rc::clone(&picks), picks);
        Popover::menu(name.clone(), pill, width)
            .open(open)
            .on_close(closes)
            .on_key(move |event, window, cx| match event.keystroke.key.as_str() {
                "down" | "up" => {
                    let down = event.keystroke.key == "down";
                    stepped.update(cx, |held, cx| {
                        held.step(down, count);
                        cx.notify();
                    });
                }
                "enter" | "space" => {
                    if let Some(place) = stepped.read(cx).highlighted {
                        key_picks(place, window, cx);
                    }
                }
                _ => {}
            })
            .child(
                Menu::new(
                    name,
                    self.options.into_iter().map(|option| option.label).collect(),
                    chosen,
                )
                .highlighted(highlighted)
                .on_pick(move |place, window, cx| click_picks(place, window, cx)),
            )
    }
}

#[cfg(test)]
mod unit_tests {
    use core::cell::RefCell;

    use gpui::{Context, Modifiers, Render, TestAppContext, VisualTestContext, WindowAppearance};

    use super::*;
    use crate::test_support::{bounds, draw_frame, themed_window};
    use crate::ui::theme::SPACE_1;

    /// What a select's page saw happen.
    #[derive(Default)]
    struct Seen {
        /// How many times the menu opened.
        opens: u32,
        /// Every key chosen.
        chosen: Vec<SharedString>,
    }

    /// A select 240px wide with three microphones, the second chosen.
    struct Page {
        /// Whether it is disabled.
        disabled: bool,
        /// What happened.
        seen: Rc<RefCell<Seen>>,
    }

    impl Render for Page {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let (opened, chose) = (Rc::clone(&self.seen), Rc::clone(&self.seen));
            let options = vec![
                SelectOption::new("default", "System default (Built-in)"),
                SelectOption::new("usb", "USB Microphone"),
                SelectOption::new("headset", "Headset"),
            ];
            div().p(px(40.0)).child(
                div().w(px(240.0)).child(
                    Select::new("input", "USB Microphone", options, Some(1))
                        .disabled(self.disabled)
                        .on_open(move |_, _| {
                            let mut seen = opened.borrow_mut();
                            seen.opens = seen.opens.saturating_add(1);
                        })
                        .on_choose(move |key, _, _| chose.borrow_mut().chosen.push(key.clone())),
                ),
            )
        }
    }

    /// Opens the page, with reduced motion so the menu arrives at once.
    fn open(cx: &mut TestAppContext, disabled: bool) -> (Rc<RefCell<Seen>>, &mut VisualTestContext) {
        cx.update(|cx| cx.set_reduce_motion(true));
        let seen = Rc::<RefCell<Seen>>::default();
        let page = Page {
            disabled,
            seen: Rc::clone(&seen),
        };
        let (_, cx) = themed_window(cx, WindowAppearance::Light, |_, _| page);
        cx.run_until_parked();
        (seen, cx)
    }

    /// Clicks the middle of what carries `selector`, and draws what follows.
    fn click(cx: &mut VisualTestContext, selector: &str) {
        let at = bounds(cx, selector).center();
        cx.simulate_click(at, Modifiers::none());
        cx.run_until_parked();
        draw_frame(cx);
    }

    #[gpui::test]
    #[expect(clippy::arithmetic_side_effects, reason = "pixel positions are small")]
    fn the_select_lists_its_options_and_ticks_the_chosen(cx: &mut TestAppContext) {
        let (seen, cx) = open(cx, false);
        assert!(cx.debug_bounds("popover input").is_none());

        click(cx, "select input");

        let (pill, menu) = (bounds(cx, "select input"), bounds(cx, "popover input"));
        assert_eq!(pill.size.height, px(32.0));
        assert_eq!(menu.top(), pill.bottom() + SPACE_1);
        assert_eq!((menu.left(), menu.size.width), (pill.left(), pill.size.width));
        let rows = ["System default (Built-in)", "USB Microphone", "Headset"]
            .map(|row| bounds(cx, &format!("menu-row {row}")));
        assert!(rows[0].bottom() <= rows[1].top() && rows[1].bottom() <= rows[2].top());
        assert!(cx.debug_bounds("menu-row USB Microphone chosen").is_some());
        assert!(cx.debug_bounds("menu-row Headset chosen").is_none());
        assert_eq!(seen.borrow().opens, 1);
    }

    #[gpui::test]
    fn choosing_an_option_reports_its_key(cx: &mut TestAppContext) {
        let (seen, cx) = open(cx, false);
        click(cx, "select input");

        click(cx, "menu-row Headset");

        assert_eq!(seen.borrow().chosen, ["headset"]);
        assert!(cx.debug_bounds("popover input").is_none());
    }

    #[gpui::test]
    fn the_keys_open_it_move_through_it_and_pick(cx: &mut TestAppContext) {
        let (seen, cx) = open(cx, false);

        cx.update(|window, cx| {
            window.focus_next(cx);
            window.draw(cx).clear(cx);
        });
        cx.simulate_keystrokes("down");
        draw_frame(cx);
        assert!(cx.debug_bounds("menu-row USB Microphone highlighted").is_some());

        cx.simulate_keystrokes("down");
        draw_frame(cx);
        assert!(cx.debug_bounds("menu-row Headset highlighted").is_some());
        cx.simulate_keystrokes("down up up enter");
        draw_frame(cx);

        assert_eq!(seen.borrow().chosen, ["default"]);
        assert!(cx.debug_bounds("popover input").is_none());
    }

    #[gpui::test]
    fn escape_and_a_click_outside_close_it_without_a_change(cx: &mut TestAppContext) {
        let (seen, cx) = open(cx, false);

        click(cx, "select input");
        cx.simulate_keystrokes("escape");
        draw_frame(cx);
        assert!(cx.debug_bounds("popover input").is_none());

        click(cx, "select input");
        assert!(cx.debug_bounds("popover input").is_some());
        cx.simulate_click(gpui::point(px(5.0), px(5.0)), Modifiers::none());
        draw_frame(cx);

        assert!(cx.debug_bounds("popover input").is_none());
        assert_eq!(seen.borrow().chosen, Vec::<SharedString>::new());
    }

    #[gpui::test]
    fn a_click_on_the_open_select_closes_its_menu(cx: &mut TestAppContext) {
        let (_, cx) = open(cx, false);

        click(cx, "select input");
        click(cx, "select input");

        assert!(cx.debug_bounds("popover input").is_none());
    }

    #[gpui::test]
    fn a_disabled_select_opens_nothing(cx: &mut TestAppContext) {
        let (seen, cx) = open(cx, true);

        click(cx, "select input");

        assert!(cx.debug_bounds("popover input").is_none());
        assert_eq!(seen.borrow().opens, 0);
    }
}
