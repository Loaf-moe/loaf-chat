//! A person's volume: how loud one other person in a call is heard, in a
//! popover by their tile in the people grid or their row under a voice
//! channel.

use alloc::rc::Rc;

use gpui::{
    App, Div, Entity, IntoElement as _, ParentElement as _, Pixels, Point, SharedString, Styled as _, Window, div, px,
};
use loaf_core::calls::PersonVolume;
use loaf_core::session::UserId;

use crate::bridge::ObservedCall;
use crate::messages;
use crate::ui::avatar::{Avatar, AvatarSize};
use crate::ui::icon::IconName;
use crate::ui::popover::{Alignment, Anchoring, Popover};
use crate::ui::slider::Slider;
use crate::ui::text::{Text, TextStyle};
use crate::ui::theme::{SPACE_2, SPACE_10};

/// How wide the popover is.
const WIDTH: f32 = 240.0;

/// Where a person's volume floats.
#[derive(Debug, Clone, PartialEq)]
pub enum VolumePlace {
    /// Under their tile in the people grid, centred on them.
    Grid,
    /// Beside the video, where the pointer was in the window.
    Video(Point<Pixels>),
    /// Under their row in the channel column, which has this key, from the
    /// row's avatar.
    Row(SharedString),
}

/// The person whose volume is open.
#[derive(Debug, Clone, PartialEq)]
pub struct VolumeTarget {
    /// Who.
    pub user: UserId,
    /// Their name.
    pub name: SharedString,
    /// Where it floats.
    pub place: VolumePlace,
}

/// Whether a person's volume is open, and whose.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum VolumeShown {
    /// Nobody's was opened, or the person it was for is gone.
    #[default]
    None,
    /// Open by this person.
    Open(VolumeTarget),
    /// Closed: it fades out by this person, and hands the focus back.
    Closing(VolumeTarget),
}

impl VolumeShown {
    /// The person it floats by, open or fading out.
    pub const fn target(&self) -> Option<&VolumeTarget> {
        match self {
            Self::None => None,
            Self::Open(target) | Self::Closing(target) => Some(target),
        }
    }

    /// What floats it by the person's tile or row: their avatar and name
    /// over a slider that sets how loud `call` plays them. `on_close` runs
    /// on Escape and a click outside. `None` with nobody to float it by.
    pub fn anchoring(
        &self,
        call: Entity<ObservedCall>,
        on_close: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Option<Anchoring> {
        let is_open = matches!(self, Self::Open(_));
        let target = self.target()?.clone();
        let on_close = Rc::new(on_close);
        Some(Rc::new(move |anchor, _, cx| {
            let percent = call.read(cx).audio().volume_of(&target.user).percent();
            let (close, call, user) = (Rc::clone(&on_close), call.clone(), target.user.clone());
            let close = Rc::clone(&on_close);
            let popover = Popover::new(target.popover_name(), anchor)
                .open(is_open)
                .width(px(WIDTH))
                .on_close(move |window, cx| close(window, cx));
            let popover = match target.place {
                VolumePlace::Grid => popover.alignment(Alignment::Centre),
                VolumePlace::Row(_) => popover.fill_width().inset(SPACE_10),
            };
            popover
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(SPACE_2)
                        .min_w_0()
                        .child(
                            Avatar::person(target.user.as_str().to_owned(), target.name.clone()).size(AvatarSize::Xs),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .child(Text::new(TextStyle::TitleSm, target.name.clone())),
                        ),
                )
                .child(
                    Slider::new(messages::volume_of(&target.name), percent, PersonVolume::TOP)
                        .icon(IconName::Volume2)
                        .notch(PersonVolume::AS_SENT)
                        .on_change(move |percent, _, cx| {
                            if let Ok(volume) = PersonVolume::try_from(percent) {
                                call.read(cx).set_volume_of(&user, volume);
                            }
                        }),
                )
                .into_any_element()
        }))
    }
}

impl VolumeTarget {
    /// What the popover is called: a name of its own for each person and
    /// place, so one that opens as another closes is a new popover.
    fn popover_name(&self) -> String {
        match self.place {
            VolumePlace::Grid | VolumePlace::Video(_) => format!("volume of {}", self.user.as_str()),
            VolumePlace::Row(_) => format!("row volume of {}", self.user.as_str()),
        }
    }
}

/// A person's volume as a popover shows it: the avatar and name of `user`,
/// who is called `name`, and a slider that sets how loud `call` plays
/// them.
pub fn draw_person_volume(call: &Entity<ObservedCall>, user: &UserId, name: &SharedString, cx: &App) -> (Div, Slider) {
    let percent = call.read(cx).settings().volume_of(user).percent();
    let who = div()
        .flex()
        .items_center()
        .gap(SPACE_2)
        .min_w_0()
        .child(Avatar::person(user.as_str().to_owned(), name.clone()).size(AvatarSize::Xs))
        .child(
            div()
                .min_w_0()
                .truncate()
                .child(Text::new(TextStyle::TitleSm, name.clone())),
        );
    let (call, user) = (call.clone(), user.clone());
    let volume = Slider::new(messages::volume_of(name), percent, PersonVolume::TOP)
        .icon(IconName::Volume2)
        .notch(PersonVolume::AS_SENT)
        .on_change(move |percent, _, cx| {
            if let Ok(volume) = PersonVolume::try_from(percent) {
                call.read(cx).set_volume_of(&user, volume);
            }
        });
    (who, volume)
}
