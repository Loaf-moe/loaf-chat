//! Linux: gpui-component's title bar, where neither the compositor nor the
//! desktop draws one.

use std::env::var_os;
use std::ffi::OsStr;

use gpui::{
    AnyElement, App, Decorations, Empty, Global, InteractiveElement as _, IntoElement, ParentElement as _, RenderOnce,
    Styled as _, Subscription, Tiling, Window, WindowButtonLayout, div, px,
};
use gpui_component::TitleBar;

use super::{HEIGHT, SELECTOR, WindowChrome, trailing_alone, trailing_control};
use crate::ui::theme::{SPACE_2, Scheme};

/// How tall the line between Loaf's controls and the window buttons is.
const DIVIDER_HEIGHT: f32 = 20.0;

/// The window managers on which Loaf draws no title bar: tilers, and ones
/// that draw their own. As they name themselves in the desktop variables
/// (compared ignoring case); Wayland first, then X11.
///
/// ponytail: a new tiler needs adding here.
const TILING_DESKTOPS: &[&str] = &[
    "Hyprland",
    "niri",
    "sway",
    "scroll",
    "river",
    "umbriel",
    "dwl",
    "jay",
    "mango",
    "miracle-wm",
    "pinnacle",
    "cagebreak",
    "qtile",
    "i3",
    "bspwm",
    "xmonad",
    "dwm",
    "herbstluftwm",
    "spectrwm",
    "leftwm",
    "ratpoison",
    "stumpwm",
    // Floats by default, but draws its own title bars.
    "awesome",
];

/// Redraws the chrome when the compositor changes the decorations, which
/// gpui reports as an appearance change. The app's theme observer redraws
/// every window then too; the chrome watches for itself so it doesn't lean
/// on that.
struct Redraw {
    /// Held for as long as the window lives.
    _appearance: Subscription,
}

impl RenderOnce for WindowChrome {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        window.use_state(cx, |window, cx| Redraw {
            _appearance: cx.observe_window_appearance(window, |_, _, cx| cx.notify()),
        });
        let state = WindowState::of(window);
        let desktop = Desktop::current(cx);
        match (Chrome::for_window(state, desktop), self.trailing) {
            (Chrome::TitleBar, trailing) => title_bar(trailing, cx).into_any_element(),
            (Chrome::Nothing, Some(control)) => trailing_alone(control).into_any_element(),
            (Chrome::Nothing, None) => Empty.into_any_element(),
        }
    }
}

/// Whether the desktop puts window buttons at the title bar's right end.
fn has_buttons_at_the_end(cx: &App) -> bool {
    cx.button_layout()
        .unwrap_or_else(WindowButtonLayout::linux_default)
        .right
        .iter()
        .any(Option::is_some)
}

/// `control` at the end of the title bar's own row: before a line and the
/// window buttons where the desktop puts them there, else `space-2` in from
/// the window's edge.
fn trailing_in_bar(control: AnyElement, cx: &App) -> impl IntoElement {
    let scheme = *cx.global::<Scheme>();
    let row = div()
        .size_full()
        .flex()
        .items_center()
        .justify_end()
        .child(trailing_control(control));
    if has_buttons_at_the_end(cx) {
        row.child(
            div()
                .flex_none()
                .w(px(1.0))
                .h(px(DIVIDER_HEIGHT))
                .mx(SPACE_2)
                .bg(scheme.border),
        )
    } else {
        row.pr(SPACE_2)
    }
}

/// gpui-component's title bar, unpainted and borderless, across the top,
/// with `trailing` at its end.
fn title_bar(trailing: Option<AnyElement>, cx: &App) -> impl IntoElement {
    let trailing = trailing.map(|control| trailing_in_bar(control, cx));
    div()
        .debug_selector(|| SELECTOR.to_owned())
        .absolute()
        .top_0()
        .left_0()
        .w_full()
        // A column stretches the title bar across the window.
        .flex()
        .flex_col()
        .child(
            TitleBar::new()
                .h(px(HEIGHT))
                .bg(gpui::transparent_black())
                .border_0()
                .children(trailing),
        )
}

/// The kind of desktop this session runs, as far as the chrome cares. Read
/// from the environment the first time the chrome draws, and kept as a
/// global.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Desktop {
    /// A window manager in [`TILING_DESKTOPS`]: a tiler, whose users move and
    /// close windows with keys, or one that draws its own title bars.
    Tiling,
    /// Windows the user moves and stacks: KDE, GNOME, anything unknown.
    Stacking,
}

impl Desktop {
    /// The desktop this session runs, read from the environment once.
    fn current(cx: &mut App) -> Self {
        if let Some(desktop) = cx.try_global::<Self>() {
            return *desktop;
        }
        let desktop = Self::from_environment();
        cx.set_global(desktop);
        desktop
    }

    /// Tiling if any of the variables that name the desktop names a tiler.
    /// (`startx` sessions often set only the last two.)
    fn from_environment() -> Self {
        let tiles = ["XDG_CURRENT_DESKTOP", "XDG_SESSION_DESKTOP", "DESKTOP_SESSION"]
            .into_iter()
            .any(|variable| has_tiler_name(var_os(variable).as_deref()));
        if tiles { Self::Tiling } else { Self::Stacking }
    }
}

/// Whether a desktop variable's value, a colon-separated list of names,
/// names a tiling window manager. A name may be a session file's path.
fn has_tiler_name(value: Option<&OsStr>) -> bool {
    let names = value.and_then(OsStr::to_str).unwrap_or_default();
    names
        .split(':')
        .map(|name| name.rsplit_once('/').map_or(name, |(_, last)| last))
        .any(|name| TILING_DESKTOPS.iter().any(|tiler| tiler.eq_ignore_ascii_case(name)))
}

impl Global for Desktop {}

/// What the compositor says about a window.
#[derive(Debug, Clone, Copy)]
struct WindowState {
    /// Who draws the decorations, and how the window is tiled.
    decorations: Decorations,
    /// Maximised by the user.
    maximized: bool,
    /// Fullscreen.
    fullscreen: bool,
}

impl WindowState {
    /// What the compositor says about `window` now.
    fn of(window: &Window) -> Self {
        Self {
            decorations: window.window_decorations(),
            maximized: window.is_maximized(),
            fullscreen: window.is_fullscreen(),
        }
    }
}

/// Whether Loaf draws its title bar on a Linux window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Chrome {
    /// The compositor draws a title bar, or chose to draw none; the window is
    /// fullscreen; or the desktop tiles.
    Nothing,
    /// Loaf's title bar with the window buttons.
    TitleBar,
}

impl Chrome {
    /// The chrome for a window in `state` on `desktop`.
    fn for_window(state: WindowState, desktop: Desktop) -> Self {
        let Decorations::Client { tiling } = state.decorations else {
            return Self::Nothing;
        };
        // gpui reports a maximised window as tiled on every side, so only a
        // window tiled that way and not maximised was tiled by the compositor.
        let tiled_by_compositor = tiling == Tiling::tiled() && !state.maximized;
        if state.fullscreen || desktop == Desktop::Tiling || tiled_by_compositor {
            Self::Nothing
        } else {
            Self::TitleBar
        }
    }
}

#[cfg(test)]
mod unit_tests {
    use std::ffi::OsStr;

    use gpui::{
        Decorations, InteractiveElement as _, IntoElement, Modifiers, ParentElement as _, Render,
        StatefulInteractiveElement as _, Styled as _, TestAppContext, Tiling, VisualTestContext, WindowAppearance, div,
        px,
    };

    use super::{Chrome, Desktop, SELECTOR, WindowChrome, WindowState, has_tiler_name};
    use crate::test_support::{bounds, themed_window};
    use crate::ui::theme::SPACE_2;

    /// A window with `decorations`, neither maximised nor fullscreen.
    const fn window(decorations: Decorations) -> WindowState {
        WindowState {
            decorations,
            maximized: false,
            fullscreen: false,
        }
    }

    /// Client-side decorations, tiled as `tiling`.
    const fn client(tiling: Tiling) -> Decorations {
        Decorations::Client { tiling }
    }

    /// A page with the chrome over it.
    struct Chromed;

    impl Render for Chromed {
        fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
            div().relative().size_full().child(WindowChrome::default())
        }
    }

    /// A page whose chrome holds a control that counts its clicks.
    #[derive(Default)]
    struct WithControl {
        /// How many times the control was clicked.
        clicks: usize,
    }

    impl Render for WithControl {
        fn render(&mut self, _: &mut gpui::Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
            let control = div()
                .id("control")
                .debug_selector(|| "control".to_owned())
                .size(px(32.0))
                .on_click(cx.listener(|this, _, _, _| this.clicks = this.clicks.saturating_add(1)));
            div()
                .relative()
                .size_full()
                .child(WindowChrome::default().trailing(control))
        }
    }

    /// Has the compositor leave the decorations of `cx`'s window to Loaf.
    fn decorate_as_client(cx: &mut VisualTestContext) {
        let window = cx.update(|window, _| window.window_handle());
        let decorations = Decorations::Client {
            tiling: Tiling::default(),
        };
        cx.simulate_window_decorations_change(window, decorations);
        cx.run_until_parked();
    }

    #[gpui::test]
    #[expect(clippy::arithmetic_side_effects, reason = "pixel positions are small")]
    fn with_no_title_bar_the_trailing_control_sits_at_the_windows_edge(cx: &mut TestAppContext) {
        let (page, cx) = themed_window(cx, WindowAppearance::Light, |_, _| WithControl::default());
        cx.run_until_parked();
        assert!(cx.debug_bounds(SELECTOR).is_none());
        let control = bounds(cx, "control");
        let window = cx.update(|window, _| window.viewport_size());
        assert_eq!(control.right(), window.width - SPACE_2);
        assert!(control.bottom() <= px(super::HEIGHT));
        cx.simulate_click(control.center(), Modifiers::none());
        assert_eq!(page.read_with(cx, |page, _| page.clicks), 1);
    }

    #[gpui::test]
    #[expect(clippy::arithmetic_side_effects, reason = "pixel positions are small")]
    fn in_the_title_bar_the_trailing_control_takes_its_clicks(cx: &mut TestAppContext) {
        let (page, cx) = themed_window(cx, WindowAppearance::Light, |_, _| WithControl::default());
        decorate_as_client(cx);
        assert!(cx.debug_bounds(SELECTOR).is_some());
        let control = bounds(cx, "control");
        let window = cx.update(|window, _| window.viewport_size());
        // The window buttons, or `space-2`, come after it.
        assert!(control.right() <= window.width - SPACE_2);
        assert!(control.bottom() <= px(super::HEIGHT));
        cx.simulate_click(control.center(), Modifiers::none());
        assert_eq!(page.read_with(cx, |page, _| page.clicks), 1);
    }

    /// The one test that reads this machine's desktop; what it reads isn't
    /// asserted.
    #[gpui::test]
    fn the_chrome_reads_the_desktop_itself(cx: &mut TestAppContext) {
        cx.update(gpui_component::init);
        let (_, cx) = cx.add_window_view(|_, _| Chromed);
        cx.run_until_parked();
        assert!(cx.update(|_, cx| cx.has_global::<Desktop>()));
    }

    /// gpui's test window reports server decorations, as a compositor that
    /// draws its own title bar does.
    #[gpui::test]
    fn server_decorations_draw_no_chrome(cx: &mut TestAppContext) {
        let (_, cx) = themed_window(cx, WindowAppearance::Light, |_, _| Chromed);
        assert!(cx.debug_bounds(SELECTOR).is_none());
    }

    #[gpui::test]
    fn client_decorations_draw_the_chrome(cx: &mut TestAppContext) {
        let (_, cx) = themed_window(cx, WindowAppearance::Light, |_, _| Chromed);
        let window = cx.update(|window, _| window.window_handle());
        let decorations = Decorations::Client {
            tiling: Tiling::default(),
        };
        cx.simulate_window_decorations_change(window, decorations);
        cx.run_until_parked();
        assert!(cx.debug_bounds(SELECTOR).is_some());
    }

    #[test]
    fn server_decorations_get_nothing() {
        let chrome = Chrome::for_window(window(Decorations::Server), Desktop::Stacking);
        assert_eq!(chrome, Chrome::Nothing);
    }

    #[test]
    fn a_floating_client_window_gets_the_title_bar() {
        let chrome = Chrome::for_window(window(client(Tiling::default())), Desktop::Stacking);
        assert_eq!(chrome, Chrome::TitleBar);
    }

    #[test]
    fn a_half_tiled_window_keeps_the_title_bar() {
        let left_half = Tiling {
            top: true,
            left: true,
            bottom: true,
            right: false,
        };
        let chrome = Chrome::for_window(window(client(left_half)), Desktop::Stacking);
        assert_eq!(chrome, Chrome::TitleBar);
    }

    #[test]
    fn a_maximised_window_keeps_the_title_bar() {
        // gpui reports a maximised window as tiled on every side.
        let maximized = WindowState {
            maximized: true,
            ..window(client(Tiling::tiled()))
        };
        let chrome = Chrome::for_window(maximized, Desktop::Stacking);
        assert_eq!(chrome, Chrome::TitleBar);
    }

    #[test]
    fn a_window_tiled_on_every_side_gets_nothing() {
        let chrome = Chrome::for_window(window(client(Tiling::tiled())), Desktop::Stacking);
        assert_eq!(chrome, Chrome::Nothing);
    }

    #[test]
    fn a_fullscreen_window_gets_nothing() {
        let fullscreen = WindowState {
            fullscreen: true,
            ..window(client(Tiling::tiled()))
        };
        let chrome = Chrome::for_window(fullscreen, Desktop::Stacking);
        assert_eq!(chrome, Chrome::Nothing);
    }

    #[test]
    fn a_tiling_desktop_gets_nothing_even_when_it_grants_client_decorations() {
        let chrome = Chrome::for_window(window(client(Tiling::default())), Desktop::Tiling);
        assert_eq!(chrome, Chrome::Nothing);
    }

    #[test]
    fn a_session_file_path_names_its_tiler() {
        assert!(has_tiler_name(Some(OsStr::new("/usr/share/xsessions/bspwm"))));
    }

    #[test]
    fn a_tiler_is_named_in_any_case() {
        assert!(has_tiler_name(Some(OsStr::new("HYPRLAND"))));
    }

    #[test]
    fn any_name_in_the_list_counts() {
        assert!(has_tiler_name(Some(OsStr::new("sway:wlroots"))));
    }

    #[test]
    fn kde_gnome_and_an_unset_desktop_name_no_tiler() {
        for value in [Some(OsStr::new("KDE")), Some(OsStr::new("ubuntu:GNOME")), None] {
            assert!(!has_tiler_name(value), "{value:?}");
        }
    }
}
