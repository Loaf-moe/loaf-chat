//! The toasts: the banners above the profile card, newest on top, each
//! there until its cause clears or for five seconds.

use core::time::Duration;

use gpui::{
    Context, ElementId, IntoElement, ParentElement as _, Render, SharedString, Styled as _, Task, Window, div,
    prelude::FluentBuilder as _,
};

use crate::ui::banner::{Banner, BannerSlot};
use crate::ui::motion::DURATION_BASE;
use crate::ui::theme::SPACE_2;

/// How long a timed toast shows, from the moment it is shown.
const TIMED: Duration = Duration::from_secs(5);

/// How long a toast stays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastLife {
    /// Until its cause clears and [`Toasts::clear`] takes it away.
    UntilCleared,
    /// Five seconds.
    Timed,
}

/// Names a toast's cause.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToastKey(SharedString);

impl From<&'static str> for ToastKey {
    fn from(cause: &'static str) -> Self {
        Self(cause.into())
    }
}

impl From<String> for ToastKey {
    fn from(cause: String) -> Self {
        Self(cause.into())
    }
}

/// One toast.
struct Toast {
    /// Its number, never used again: names its slot and what its timers end.
    id: u64,
    /// Its cause.
    key: ToastKey,
    /// Whether it shows or is on its way out.
    state: ToastState,
}

/// Where a toast is in its life.
enum ToastState {
    /// On show.
    Shown {
        /// What it says.
        banner: Banner,
        /// Takes a timed toast away once its time is up; `None` until its
        /// cause clears.
        _countdown: Option<Task<()>>,
    },
    /// Fading out in its slot.
    Leaving {
        /// Drops the toast once it has faded.
        _fade: Task<()>,
    },
}

impl Toast {
    /// Whether it is the toast on show under `key`.
    fn is_shown_as(&self, key: &ToastKey) -> bool {
        self.key == *key
            && matches!(
                self.state,
                ToastState::Shown {
                    banner: _,
                    _countdown: _
                }
            )
    }

    /// Its banner in its slot, or the empty slot its banner fades out of.
    fn draw(&self) -> BannerSlot {
        let banner = match &self.state {
            ToastState::Shown { banner, _countdown: _ } => Some(banner.clone()),
            ToastState::Leaving { _fade: _ } => None,
        };
        BannerSlot::new(ElementId::NamedInteger("toast".into(), self.id), banner)
    }
}

/// The toasts above the profile card, several at once, with `space-2`
/// under each. With none it takes no room.
#[derive(Default)]
pub struct Toasts {
    /// The toasts on show and those fading out, newest first.
    toasts: Vec<Toast>,
    /// The next toast's number.
    next_id: u64,
}

impl Toasts {
    /// Shows `banner` under `key` for `life`: in the place of the toast
    /// with that key, whose time it starts again, or on top.
    pub fn show(&mut self, key: ToastKey, life: ToastLife, banner: Banner, cx: &mut Context<Self>) {
        let place = self.toasts.iter().position(|toast| toast.is_shown_as(&key));
        let id = place
            .and_then(|place| self.toasts.get(place))
            .map_or(self.next_id, |toast| toast.id);
        let countdown = match life {
            ToastLife::UntilCleared => None,
            ToastLife::Timed => Some(Self::run_after(TIMED, cx, move |toasts, cx| toasts.take_away(id, cx))),
        };
        let state = ToastState::Shown {
            banner,
            _countdown: countdown,
        };
        if let Some(toast) = place.and_then(|place| self.toasts.get_mut(place)) {
            toast.state = state;
        } else {
            self.toasts.insert(0, Toast { id, key, state });
            self.next_id = self.next_id.saturating_add(1);
        }
        cx.notify();
    }

    /// Takes the toast `key` away; nothing when there is none.
    pub fn clear(&mut self, key: &ToastKey, cx: &mut Context<Self>) {
        if let Some(id) = self
            .toasts
            .iter()
            .find(|toast| toast.is_shown_as(key))
            .map(|toast| toast.id)
        {
            self.take_away(id, cx);
        }
    }

    /// Fades out the toast numbered `id` and then drops it; under reduced
    /// motion it is dropped at once.
    fn take_away(&mut self, id: u64, cx: &mut Context<Self>) {
        if cx.reduce_motion() {
            self.drop_toast(id, cx);
            return;
        }
        let fade = Self::run_after(DURATION_BASE, cx, move |toasts, cx| toasts.drop_toast(id, cx));
        if let Some(toast) = self.toasts.iter_mut().find(|toast| toast.id == id) {
            toast.state = ToastState::Leaving { _fade: fade };
        }
        cx.notify();
    }

    /// Drops the toast numbered `id`.
    fn drop_toast(&mut self, id: u64, cx: &mut Context<Self>) {
        self.toasts.retain(|toast| toast.id != id);
        cx.notify();
    }

    /// Runs `act` on the toasts once `time` has passed, unless the task is
    /// dropped before.
    fn run_after(
        time: Duration,
        cx: &Context<Self>,
        act: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
    ) -> Task<()> {
        cx.spawn(async move |toasts, cx| {
            cx.background_executor().timer(time).await;
            // Toasts already gone have nothing to take away.
            drop(toasts.update(cx, act));
        })
    }
}

impl Render for Toasts {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(SPACE_2)
            .when(!self.toasts.is_empty(), |toasts| toasts.pb(SPACE_2))
            .children(self.toasts.iter().map(Toast::draw))
    }
}

#[cfg(test)]
mod unit_tests {
    use gpui::{Entity, TestAppContext, VisualTestContext, WindowAppearance, px};

    use super::*;
    use crate::test_support::{bounds, themed_window};
    use crate::ui::banner::BannerTone;

    /// No toasts yet, in a window that draws without motion.
    fn open(cx: &mut TestAppContext) -> (Entity<Toasts>, &mut VisualTestContext) {
        cx.update(|cx| cx.set_reduce_motion(true));
        let (toasts, cx) = themed_window(cx, WindowAppearance::Light, |_, _| Toasts::default());
        cx.run_until_parked();
        (toasts, cx)
    }

    /// Shows a toast keyed and titled `name` for `life`.
    fn show(toasts: &Entity<Toasts>, name: &'static str, life: ToastLife, cx: &mut VisualTestContext) {
        show_titled(toasts, name, name, life, cx);
    }

    /// Shows a toast keyed `key` and titled `title` for `life`.
    fn show_titled(
        toasts: &Entity<Toasts>,
        key: &'static str,
        title: &'static str,
        life: ToastLife,
        cx: &mut VisualTestContext,
    ) {
        toasts.update(cx, |toasts, cx| {
            toasts.show(key.into(), life, Banner::new(BannerTone::Info, title), cx);
        });
        cx.run_until_parked();
    }

    /// Takes the toast keyed `key` away.
    fn clear(toasts: &Entity<Toasts>, key: &'static str, cx: &mut VisualTestContext) {
        toasts.update(cx, |toasts, cx| toasts.clear(&key.into(), cx));
        cx.run_until_parked();
    }

    /// Lets `time` pass.
    fn advance(cx: &mut VisualTestContext, time: Duration) {
        cx.executor().advance_clock(time);
        cx.run_until_parked();
    }

    /// Which of the toasts titled `a`, `b` and `c` are drawn, from the top
    /// down.
    fn drawn(cx: &mut VisualTestContext) -> Vec<&'static str> {
        let mut drawn: Vec<_> = [("a", "banner: a"), ("b", "banner: b"), ("c", "banner: c")]
            .into_iter()
            .filter_map(|(title, selector)| Some((cx.debug_bounds(selector)?.top(), title)))
            .collect();
        drawn.sort_by(|(first, _), (second, _)| first.partial_cmp(second).unwrap());
        drawn.into_iter().map(|(_, title)| title).collect()
    }

    #[gpui::test]
    fn a_timed_toast_leaves_after_five_seconds_and_a_permanent_one_stays(cx: &mut TestAppContext) {
        let (toasts, cx) = open(cx);
        show(&toasts, "a", ToastLife::UntilCleared, cx);
        show(&toasts, "b", ToastLife::Timed, cx);

        advance(cx, Duration::from_millis(4_999));
        assert_eq!(drawn(cx), ["b", "a"]);
        advance(cx, Duration::from_millis(1));
        assert_eq!(drawn(cx), ["a"]);
        advance(cx, Duration::from_secs(60));
        assert_eq!(drawn(cx), ["a"]);
    }

    #[gpui::test]
    fn two_timed_toasts_each_keep_their_own_five_seconds(cx: &mut TestAppContext) {
        let (toasts, cx) = open(cx);
        show(&toasts, "a", ToastLife::Timed, cx);
        advance(cx, Duration::from_secs(3));
        show(&toasts, "b", ToastLife::Timed, cx);
        assert_eq!(drawn(cx), ["b", "a"]);

        advance(cx, Duration::from_secs(2));
        assert_eq!(drawn(cx), ["b"]);
        advance(cx, Duration::from_secs(3));
        assert_eq!(drawn(cx), [""; 0]);
    }

    #[gpui::test]
    #[expect(clippy::arithmetic_side_effects, reason = "pixel positions are small")]
    fn the_newest_toast_is_on_top(cx: &mut TestAppContext) {
        let (toasts, cx) = open(cx);
        for name in ["a", "b", "c"] {
            show(&toasts, name, ToastLife::UntilCleared, cx);
        }
        assert_eq!(drawn(cx), ["c", "b", "a"]);
        // A banner's words are 14px in from its top and bottom.
        let (above, below) = (bounds(cx, "banner: c"), bounds(cx, "banner: b"));
        assert_eq!(below.top() - above.bottom(), px(28.0) + SPACE_2);
    }

    #[gpui::test]
    fn showing_a_key_again_replaces_that_toast_only(cx: &mut TestAppContext) {
        let (toasts, cx) = open(cx);
        show(&toasts, "sync", ToastLife::UntilCleared, cx);
        show_titled(&toasts, "sync", "a", ToastLife::Timed, cx);
        show(&toasts, "b", ToastLife::UntilCleared, cx);
        advance(cx, Duration::from_secs(3));

        show_titled(&toasts, "sync", "c", ToastLife::Timed, cx);
        assert_eq!(drawn(cx), ["b", "c"], "c takes a's place");
        assert!(cx.debug_bounds("banner: sync").is_none());
        // The five seconds start again with the new banner.
        advance(cx, Duration::from_secs(3));
        assert_eq!(drawn(cx), ["b", "c"]);
        advance(cx, Duration::from_secs(2));
        assert_eq!(drawn(cx), ["b"]);
    }

    #[gpui::test]
    fn clearing_takes_only_that_toast(cx: &mut TestAppContext) {
        let (toasts, cx) = open(cx);
        for name in ["a", "b", "c"] {
            show(&toasts, name, ToastLife::UntilCleared, cx);
        }
        clear(&toasts, "b", cx);
        assert_eq!(drawn(cx), ["c", "a"]);
        clear(&toasts, "nothing", cx);
        assert_eq!(drawn(cx), ["c", "a"]);
    }

    #[gpui::test]
    fn a_toast_fades_before_it_goes_and_its_key_can_show_again(cx: &mut TestAppContext) {
        let (toasts, cx) = open(cx);
        cx.update(|_, cx| cx.set_reduce_motion(false));
        show(&toasts, "a", ToastLife::UntilCleared, cx);
        show(&toasts, "b", ToastLife::UntilCleared, cx);
        clear(&toasts, "a", cx);
        assert_eq!(drawn(cx), ["b", "a"], "gone at once");

        show_titled(&toasts, "a", "c", ToastLife::UntilCleared, cx);
        assert_eq!(drawn(cx), ["c", "b", "a"]);
        advance(cx, DURATION_BASE);
        assert_eq!(drawn(cx), ["c", "b"]);
    }

    #[gpui::test]
    fn two_toasts_with_one_title_are_both_drawn_in_full(cx: &mut TestAppContext) {
        let (toasts, cx) = open(cx);
        toasts.update(cx, |toasts, cx| {
            for (key, body) in [("first", "one"), ("second", "two")] {
                let banner = Banner::new(BannerTone::Danger, "can't hear everyone").body(body);
                toasts.show(key.into(), ToastLife::Timed, banner, cx);
            }
        });
        cx.run_until_parked();
        let first = bounds(cx, "error: can't hear everyone one");
        let second = bounds(cx, "error: can't hear everyone two");
        assert!(second.bottom() < first.top());
    }
}
