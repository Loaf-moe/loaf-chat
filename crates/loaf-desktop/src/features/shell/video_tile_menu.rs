//! A video tile's popover: how loud the person or their screen share is
//! heard, and how the picture sits in its tile.

use alloc::rc::Rc;

use gpui::{App, Entity, IntoElement as _, Pixels, Point, SharedString, Window, px};
use loaf_core::calls::{PersonVolume, Picture, PictureKind};

use super::person_volume::draw_person_volume;
use crate::bridge::ObservedCall;
use crate::messages;
use crate::ui::list_row::IconName;
use crate::ui::popover::{Anchoring, Popover};
use crate::ui::segmented::Segmented;
use crate::ui::slider::Slider;
use crate::ui::text::{Text, TextStyle};
use crate::ui::video::Fit;

/// How wide the popover is.
const WIDTH: f32 = 240.0;
/// The ways a picture sits in its tile, in the order they are offered.
const FITS: [Fit; 2] = [Fit::Fill, Fit::Fit];

impl From<PictureKind> for Fit {
    /// How a picture of `kind` sits in its tile until that is changed: a
    /// camera covers it, a screen share shows whole.
    fn from(kind: PictureKind) -> Self {
        match kind {
            PictureKind::Camera => Self::Fill,
            PictureKind::Screen => Self::Fit,
        }
    }
}

/// The tile whose popover is open.
#[derive(Debug, Clone, PartialEq)]
pub struct TileMenu {
    /// The picture in the tile.
    pub picture: Picture,
    /// The name of who sends it.
    pub name: SharedString,
    /// Where in the window it opens: where the pointer was.
    pub at: Point<Pixels>,
}

impl TileMenu {
    /// What floats the popover at the pointer. For someone else's camera
    /// it holds their volume in `call`; for someone else's screen share,
    /// whose screen it is and how loud `call` plays the share. Every tile
    /// ends with the choice of how its picture sits, which is `fit` now:
    /// `on_fit` runs with another that is chosen. `on_close` runs on
    /// Escape and a click outside.
    pub fn anchoring(
        &self,
        call: Entity<ObservedCall>,
        fit: Fit,
        on_fit: impl Fn(Fit, &mut Window, &mut App) + 'static,
        on_close: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Anchoring {
        let target = self.clone();
        let (on_fit, on_close) = (Rc::new(on_fit), Rc::new(on_close));
        Rc::new(move |anchor, _, cx| {
            let (close, choose) = (Rc::clone(&on_close), Rc::clone(&on_fit));
            let number = target.picture.id.get();
            let popover = Popover::new(format!("tile {number}"), anchor)
                .open(true)
                .width(px(WIDTH))
                .on_close(move |window, cx| close(window, cx));
            let popover = match (target.picture.own, target.picture.kind) {
                (true, PictureKind::Camera | PictureKind::Screen) => popover,
                (false, PictureKind::Camera) => {
                    let (who, volume) = draw_person_volume(&call, &target.picture.user, &target.name, cx);
                    popover.child(who).child(volume)
                }
                (false, PictureKind::Screen) => popover
                    .child(Text::new(TextStyle::TitleSm, messages::screen_of(&target.name)).lead(IconName::Monitor))
                    .child(target.draw_share_volume(&call, cx)),
            };
            let chosen = FITS.iter().position(|offered| *offered == fit).unwrap_or_default();
            popover
                .child(
                    Segmented::new(
                        ("tile fit", number),
                        messages::PICTURE_FIT,
                        [messages::FILL.into(), messages::FIT.into()],
                        chosen,
                    )
                    .on_change(move |index, window, cx| {
                        if let Some(fit) = FITS.get(index) {
                            choose(*fit, window, cx);
                        }
                    }),
                )
                .into_any_element()
        })
    }

    /// The slider that sets how loud `call` plays the screen share in the
    /// tile.
    fn draw_share_volume(&self, call: &Entity<ObservedCall>, cx: &App) -> Slider {
        let percent = call.read(cx).share_volume_of(&self.picture.user).percent();
        let (call, user) = (call.clone(), self.picture.user.clone());
        Slider::new(messages::share_volume_of(&self.name), percent, PersonVolume::TOP)
            .icon(IconName::Volume2)
            .notch(PersonVolume::AS_SENT)
            .on_change(move |percent, _, cx| {
                if let Ok(volume) = PersonVolume::try_from(percent) {
                    call.read(cx).set_share_volume_of(&user, volume);
                }
            })
    }
}
