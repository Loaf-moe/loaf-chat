//! The toasts: the banners above the profile card, newest on top, each
//! there until its cause clears or for five seconds.

use core::time::Duration;

use gpui::{
    Context, ElementId, IntoElement, ParentElement as _, Render, Styled as _, Task, Window, div,
    prelude::FluentBuilder as _,
};

use crate::ui::banner::{Banner, BannerSlot};
use crate::ui::motion::DURATION_BASE;
use crate::ui::theme::SPACE_2;

/// How long a timed toast shows, from the moment it is shown.
const TIMED: Duration = Duration::from_secs(5);

/// What a toast that stays until its cause clears is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastCause {
    /// The server can't be reached.
    Sync,
    /// The call's connection dropped.
    CallConnection,
    /// The call's microphone can't be used.
    Microphone,
    /// The system refuses the call its camera.
    Camera,
    /// An update failed in a way the person should know of.
    Update,
}

/// One toast.
struct Toast {
    /// Its number, never used again: names its slot and what its timers end.
    id: u64,
    /// Whether it shows or is on its way out.
    state: ToastState,
}

/// Where a toast is in its life.
enum ToastState {
    /// On show until its cause clears.
    UntilCleared {
        /// Its cause.
        cause: ToastCause,
        /// What it says.
        banner: Banner,
    },
    /// On show for five seconds.
    Timed {
        /// What it says.
        banner: Banner,
        /// Takes it away once its time is up.
        _countdown: Task<()>,
    },
    /// Fading out in its slot.
    Leaving {
        /// Drops the toast once it has faded.
        _fade: Task<()>,
    },
}

impl Toast {
    /// Whether it is on show until `cause` clears.
    fn is_shown_for(&self, cause: ToastCause) -> bool {
        matches!(&self.state, ToastState::UntilCleared { cause: shown, banner: _ } if *shown == cause)
    }

    /// Its banner in its slot, or the empty slot its banner fades out of.
    fn draw(&self) -> BannerSlot {
        let banner = match &self.state {
            ToastState::UntilCleared { cause: _, banner } | ToastState::Timed { banner, _countdown: _ } => {
                Some(banner.clone())
            }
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
    /// Shows `banner` until [`Self::clear`] is told `cause` has cleared: in
    /// the place of the toast on show for `cause`, or on top.
    pub fn show_until_cleared(&mut self, cause: ToastCause, banner: Banner, cx: &mut Context<Self>) {
        let state = ToastState::UntilCleared { cause, banner };
        if let Some(toast) = self.toasts.iter_mut().find(|toast| toast.is_shown_for(cause)) {
            toast.state = state;
        } else {
            let id = self.take_id();
            self.toasts.insert(0, Toast { id, state });
        }
        cx.notify();
    }

    /// Shows `banner` on top for five seconds.
    pub fn show_timed(&mut self, banner: Banner, cx: &mut Context<Self>) {
        let id = self.take_id();
        let countdown = Self::run_after(TIMED, cx, move |toasts, cx| toasts.take_away(id, cx));
        let state = ToastState::Timed {
            banner,
            _countdown: countdown,
        };
        self.toasts.insert(0, Toast { id, state });
        cx.notify();
    }

    /// Takes the next toast's number.
    const fn take_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id = id.saturating_add(1);
        id
    }

    /// Takes the toast on show for `cause` away; nothing when there is none.
    pub fn clear(&mut self, cause: ToastCause, cx: &mut Context<Self>) {
        if let Some(id) = self
            .toasts
            .iter()
            .find(|toast| toast.is_shown_for(cause))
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

    /// Shows a toast titled `title` until `cause` clears.
    fn show_until_cleared(toasts: &Entity<Toasts>, cause: ToastCause, title: &'static str, cx: &mut VisualTestContext) {
        toasts.update(cx, |toasts, cx| {
            toasts.show_until_cleared(cause, Banner::new(BannerTone::Info, title), cx);
        });
        cx.run_until_parked();
    }

    /// Shows a toast titled `title` for five seconds.
    fn show_timed(toasts: &Entity<Toasts>, title: &'static str, cx: &mut VisualTestContext) {
        toasts.update(cx, |toasts, cx| {
            toasts.show_timed(Banner::new(BannerTone::Info, title), cx);
        });
        cx.run_until_parked();
    }

    /// Takes the toast for `cause` away.
    fn clear(toasts: &Entity<Toasts>, cause: ToastCause, cx: &mut VisualTestContext) {
        toasts.update(cx, |toasts, cx| toasts.clear(cause, cx));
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
        show_until_cleared(&toasts, ToastCause::Sync, "a", cx);
        show_timed(&toasts, "b", cx);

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
        show_timed(&toasts, "a", cx);
        advance(cx, Duration::from_secs(3));
        show_timed(&toasts, "b", cx);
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
        show_until_cleared(&toasts, ToastCause::Sync, "a", cx);
        show_timed(&toasts, "b", cx);
        show_until_cleared(&toasts, ToastCause::CallConnection, "c", cx);
        assert_eq!(drawn(cx), ["c", "b", "a"]);
        // A banner's words are 14px in from its top and bottom.
        let (above, below) = (bounds(cx, "banner: c"), bounds(cx, "banner: b"));
        assert_eq!(below.top() - above.bottom(), px(28.0) + SPACE_2);
    }

    #[gpui::test]
    fn showing_a_cause_again_replaces_its_toast_in_place(cx: &mut TestAppContext) {
        let (toasts, cx) = open(cx);
        show_until_cleared(&toasts, ToastCause::Sync, "a", cx);
        show_until_cleared(&toasts, ToastCause::CallConnection, "b", cx);

        show_until_cleared(&toasts, ToastCause::Sync, "c", cx);
        assert_eq!(drawn(cx), ["b", "c"], "c takes a's place");
    }

    #[gpui::test]
    fn clearing_takes_only_that_causes_toast(cx: &mut TestAppContext) {
        let (toasts, cx) = open(cx);
        show_until_cleared(&toasts, ToastCause::Sync, "a", cx);
        show_until_cleared(&toasts, ToastCause::CallConnection, "b", cx);
        show_timed(&toasts, "c", cx);
        clear(&toasts, ToastCause::CallConnection, cx);
        assert_eq!(drawn(cx), ["c", "a"]);
        clear(&toasts, ToastCause::CallConnection, cx);
        assert_eq!(drawn(cx), ["c", "a"]);
    }

    #[gpui::test]
    fn a_toast_fades_before_it_goes_and_its_cause_can_show_again(cx: &mut TestAppContext) {
        let (toasts, cx) = open(cx);
        cx.update(|_, cx| cx.set_reduce_motion(false));
        show_until_cleared(&toasts, ToastCause::Sync, "a", cx);
        show_until_cleared(&toasts, ToastCause::CallConnection, "b", cx);
        clear(&toasts, ToastCause::Sync, cx);
        assert_eq!(drawn(cx), ["b", "a"], "gone at once");

        show_until_cleared(&toasts, ToastCause::Sync, "c", cx);
        assert_eq!(drawn(cx), ["c", "b", "a"]);
        advance(cx, DURATION_BASE);
        assert_eq!(drawn(cx), ["c", "b"]);
    }

    #[gpui::test]
    fn two_toasts_with_one_title_are_both_drawn_in_full(cx: &mut TestAppContext) {
        let (toasts, cx) = open(cx);
        toasts.update(cx, |toasts, cx| {
            for body in ["one", "two"] {
                let banner = Banner::new(BannerTone::Danger, "can't hear everyone").body(body);
                toasts.show_timed(banner, cx);
            }
        });
        cx.run_until_parked();
        let first = bounds(cx, "error: can't hear everyone one");
        let second = bounds(cx, "error: can't hear everyone two");
        assert!(second.bottom() < first.top());
    }
}
