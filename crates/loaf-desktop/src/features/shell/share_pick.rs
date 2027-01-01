//! The picker a share opens to ask what to share, answered here: Linux
//! has no system picker.

use gpui::{App, Context, FocusHandle, IntoElement, Render, SharedString, Task, Window};

use crate::messages;
use crate::platform::SharePicks;
use crate::platform::screen_capture::picks::{Away, Monitor, PickRequest, ShareTarget, SharedWindow, Thumbnails};
use crate::ui::share_picker::{Choice, ScreenChoice, SharePicker, WindowChoice};

/// A request being answered.
struct Open {
    /// The request.
    request: PickRequest,
    /// What is picked.
    picked: Choice,
    /// The pictures, as last taken.
    thumbnails: Thumbnails,
    /// Follows the pictures while the picker is open.
    _following: Task<()>,
}

/// The share picker, open while a share asks what to share.
pub struct SharePick {
    /// The request being answered, while one is.
    open: Option<Open>,
    /// Takes the picker's keys.
    focus: FocusHandle,
    /// Takes each request as it comes.
    _listening: Task<()>,
}

impl SharePick {
    /// A picker that opens for each request in `picks`.
    pub fn new(picks: SharePicks, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let listening = cx.spawn_in(window, async move |this, cx| {
            while let Some(request) = picks.next().await {
                let opened = this.update_in(cx, |this, window, cx| this.open(request, window, cx));
                if opened.is_err() {
                    return;
                }
            }
        });
        Self {
            open: None,
            focus: cx.focus_handle(),
            _listening: listening,
        }
    }

    /// Opens the picker for `request`, the first screen picked, or the
    /// focused window when no screen is offered; one already open is
    /// answered with nothing.
    fn open(&mut self, request: PickRequest, window: &mut Window, cx: &mut Context<Self>) {
        let mut thumbnails = request.thumbnails();
        let shown = thumbnails.borrow_and_update().clone();
        let picked = if request.offer().monitors.is_empty() {
            Choice::Focused
        } else {
            Choice::Screen(0)
        };
        let following = cx.spawn(async move |this, cx| {
            while thumbnails.changed().await.is_ok() {
                let taken = thumbnails.borrow_and_update().clone();
                let updated = this.update(cx, |this, cx| {
                    if let Some(open) = &mut this.open {
                        open.thumbnails = taken;
                        cx.notify();
                    }
                });
                if updated.is_err() {
                    return;
                }
            }
        });
        self.open = Some(Open {
            request,
            picked,
            thumbnails: shown,
            _following: following,
        });
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Picks `choice`.
    fn pick(&mut self, choice: Choice, cx: &mut Context<Self>) {
        if let Some(open) = &mut self.open {
            open.picked = choice;
            cx.notify();
        }
    }

    /// Shares `choice` and closes the picker.
    fn share(&mut self, choice: Choice, cx: &mut Context<Self>) {
        let Some(open) = self.open.take() else {
            return;
        };
        let offer = open.request.offer();
        let target = match choice {
            Choice::Screen(index) => offer.monitors.get(index).cloned().map(ShareTarget::Monitor),
            Choice::Focused => Some(ShareTarget::FocusedWindow),
            Choice::Window(index) => offer.windows.get(index).cloned().map(ShareTarget::Window),
        };
        if let Some(target) = target {
            open.request.pick(target);
        }
        cx.notify();
    }

    /// Closes the picker with nothing picked.
    fn cancel(&mut self, cx: &mut Context<Self>) {
        // The request dropped unanswered is answered with nothing.
        self.open = None;
        cx.notify();
    }
}

/// Where monitor `index` sits among `monitors`: left to right when they
/// are side by side, top to bottom when stacked; `None` for a lone one.
fn place(monitors: &[Monitor], index: usize) -> Option<&'static str> {
    let monitor = monitors.get(index)?;
    if monitors.len() < 2 {
        return None;
    }
    let side_by_side = monitors.iter().any(|other| other.x != monitor.x);
    let along = |listed: &Monitor| if side_by_side { listed.x } else { listed.y };
    let (first, last) = monitors
        .iter()
        .map(along)
        .fold((i16::MAX, i16::MIN), |(first, last), at| (first.min(at), last.max(at)));
    let at = along(monitor);
    Some(match (side_by_side, at == first, at == last) {
        (true, true, _) => "left",
        (true, _, true) => "right",
        (false, true, _) => "top",
        (false, _, true) => "bottom",
        _ => "middle",
    })
}

/// The picker's screens: `monitors` named and placed, with `thumbnails`.
fn screens(monitors: &[Monitor], thumbnails: &Thumbnails) -> Vec<ScreenChoice> {
    monitors
        .iter()
        .enumerate()
        .map(|(index, monitor)| ScreenChoice {
            name: SharedString::from(monitor.output.clone()),
            detail: messages::monitor_detail(monitor.width, monitor.height, place(monitors, index)).into(),
            picture: thumbnails.monitors.get(index).cloned().flatten(),
        })
        .collect()
}

/// The picker's windows: `windows`, where they are when off screen, and
/// `thumbnails`.
fn windows(windows: &[SharedWindow], thumbnails: &Thumbnails) -> Vec<WindowChoice> {
    windows
        .iter()
        .enumerate()
        .map(|(index, window)| WindowChoice {
            title: SharedString::from(window.title.clone()),
            icon: window.icon.clone(),
            away: window.away.as_ref().map(|away| match away {
                Away::Workspace(name) => messages::on_workspace(name).into(),
                Away::Hidden => messages::NOT_ON_SCREEN.into(),
            }),
            picture: thumbnails.windows.get(index).cloned().flatten(),
        })
        .collect()
}

impl Render for SharePick {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(open) = &self.open else {
            return gpui::Empty.into_any_element();
        };
        let entity = cx.entity();
        let (picking, sharing, cancelling) = (entity.clone(), entity.clone(), entity);
        let offer = open.request.offer();
        SharePicker::new(
            screens(&offer.monitors, &open.thumbnails),
            windows(&offer.windows, &open.thumbnails),
            open.picked,
            self.focus.clone(),
            move |choice, _, cx: &mut App| picking.update(cx, |this, cx| this.pick(choice, cx)),
            move |choice, _, cx: &mut App| sharing.update(cx, |this, cx| this.share(choice, cx)),
            move |_, cx: &mut App| cancelling.update(cx, SharePick::cancel),
        )
        .into_any_element()
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    /// A monitor at `x`, `y`, `width` by `height`.
    fn monitor(x: i16, y: i16, width: u16, height: u16) -> Monitor {
        Monitor {
            output: format!("out {x} {y}"),
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn a_lone_monitor_has_no_place() {
        assert_eq!(place(&[monitor(0, 0, 1920, 1080)], 0), None);
    }

    #[test]
    fn monitors_side_by_side_are_placed_left_to_right() {
        let monitors = [
            monitor(0, 0, 1920, 1080),
            monitor(1920, 0, 1920, 1080),
            monitor(3840, 0, 1080, 1920),
        ];
        assert_eq!(place(&monitors, 0), Some("left"));
        assert_eq!(place(&monitors, 1), Some("middle"));
        assert_eq!(place(&monitors, 2), Some("right"));
    }

    #[test]
    fn stacked_monitors_are_placed_top_to_bottom() {
        let monitors = [monitor(0, 1080, 1920, 1080), monitor(0, 0, 1920, 1080)];
        assert_eq!(place(&monitors, 0), Some("bottom"));
        assert_eq!(place(&monitors, 1), Some("top"));
    }

    #[test]
    fn a_monitors_line_says_its_size_place_and_whether_it_stands_upright() {
        let monitors = [monitor(0, 1000, 3840, 2160), monitor(3840, 0, 2160, 3840)];
        let shown = screens(&monitors, &Thumbnails::default());
        assert_eq!(shown[0].detail.as_ref(), "3840 × 2160 · left");
        assert_eq!(shown[1].detail.as_ref(), "2160 × 3840 · right, portrait");
    }
}
