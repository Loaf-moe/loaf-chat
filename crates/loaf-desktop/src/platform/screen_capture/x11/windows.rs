//! The windows the window manager lists, as the picker offers them.

use alloc::sync::Arc;
use std::process;

use gpui::RenderImage;
use image::{Frame, RgbaImage};
use x11rb::NONE;
use x11rb::protocol::xproto::{Atom, AtomEnum, ConnectionExt as _, MapState, Window};

use super::display::{Display, Named as _, XError, unless_lost};
use crate::platform::screen_capture::picks::{Away, SharedWindow};

/// The most of a property read at once, in 32-bit words: an icon set of
/// a few sizes up to 256 pixels square.
const PROPERTY_WORDS: u32 = 1 << 20;

/// The windows the window manager lists, Loaf's own and untitled ones
/// left out. A window that goes away while it is read is left out too.
///
/// # Errors
///
/// The server refused to give the list, or went away.
pub(super) fn list(display: &Display) -> Result<Vec<SharedWindow>, XError> {
    let root = display.root;
    let atoms = &display.atoms;
    let clients = cardinals(display, root, atoms._NET_CLIENT_LIST, AtomEnum::WINDOW.into())?.unwrap_or_default();
    let names = desktop_names(display)?;
    let own = process::id();
    let mut windows = Vec::new();
    for id in clients {
        windows.extend(unless_lost(read(display, id, own, &names))?.flatten());
    }
    Ok(windows)
}

/// The window that has the focus; `None` when none has, or when it is
/// Loaf's own or untitled. A window that goes away while it is read is
/// none too.
///
/// # Errors
///
/// The server refused to say which window has the focus, or went away.
pub(super) fn active(display: &Display) -> Result<Option<SharedWindow>, XError> {
    let atoms = &display.atoms;
    let active = cardinals(display, display.root, atoms._NET_ACTIVE_WINDOW, AtomEnum::WINDOW.into())?
        .and_then(|active| active.first().copied())
        .filter(|active| *active != NONE);
    let Some(id) = active else {
        return Ok(None);
    };
    let names = desktop_names(display)?;
    Ok(unless_lost(read(display, id, process::id(), &names))?.flatten())
}

/// Whether `window` still exists; a server that went away has none.
pub(super) fn exists(display: &Display, window: Window) -> bool {
    display
        .conn
        .get_window_attributes(window)
        .is_ok_and(|cookie| cookie.reply().is_ok())
}

/// Window `id` as the picker offers it; `None` for Loaf's own, whose
/// process is `own`, and for one with no title.
fn read(display: &Display, id: Window, own: u32, names: &[String]) -> Result<Option<SharedWindow>, XError> {
    let atoms = &display.atoms;
    if pid_of(display, id)? == Some(own) {
        return Ok(None);
    }
    let title = match text(display, id, atoms._NET_WM_NAME, atoms.UTF8_STRING)? {
        Some(title) => Some(title),
        None => text(display, id, AtomEnum::WM_NAME.into(), AtomEnum::ANY.into())?,
    };
    let Some(title) = title
        .map(|title| title.trim().to_owned())
        .filter(|title| !title.is_empty())
    else {
        return Ok(None);
    };
    let viewable = display
        .conn
        .get_window_attributes(id)
        .named("GetWindowAttributes")?
        .reply()
        .named("GetWindowAttributes")?
        .map_state
        == MapState::VIEWABLE;
    let desktop = cardinals(display, id, atoms._NET_WM_DESKTOP, AtomEnum::CARDINAL.into())?
        .and_then(|desktop| desktop.first().copied());
    let icon = cardinals(display, id, atoms._NET_WM_ICON, AtomEnum::CARDINAL.into())?.and_then(|icon| icon_from(&icon));
    Ok(Some(SharedWindow {
        id,
        title,
        icon,
        away: away_from(viewable, desktop, names),
    }))
}

/// The process `window`'s app runs as, when the window says.
pub(super) fn pid_of(display: &Display, window: Window) -> Result<Option<u32>, XError> {
    let pid = cardinals(display, window, display.atoms._NET_WM_PID, AtomEnum::CARDINAL.into())?;
    Ok(pid.and_then(|pid| pid.first().copied()))
}

/// The 32-bit words of `window`'s `property` of `kind`; `None` when it
/// has none.
fn cardinals(display: &Display, window: Window, property: Atom, kind: Atom) -> Result<Option<Vec<u32>>, XError> {
    let reply = display
        .conn
        .get_property(false, window, property, kind, 0, PROPERTY_WORDS)
        .named("GetProperty")?
        .reply()
        .named("GetProperty")?;
    Ok(reply
        .value32()
        .map(Iterator::collect)
        .filter(|words: &Vec<u32>| !words.is_empty()))
}

/// `window`'s text `property` of `kind`; `None` when it has none. A
/// `STRING` is Latin-1; any other text is read as UTF-8, as the ASCII of
/// a `COMPOUND_TEXT` is.
fn text(display: &Display, window: Window, property: Atom, kind: Atom) -> Result<Option<String>, XError> {
    let reply = display
        .conn
        .get_property(false, window, property, kind, 0, PROPERTY_WORDS)
        .named("GetProperty")?
        .reply()
        .named("GetProperty")?;
    if reply.format != 8 || reply.value.is_empty() {
        return Ok(None);
    }
    Ok(Some(if reply.type_ == Atom::from(AtomEnum::STRING) {
        reply.value.iter().copied().map(char::from).collect()
    } else {
        String::from_utf8_lossy(&reply.value).into_owned()
    }))
}

/// The window manager's workspace names, by their number.
fn desktop_names(display: &Display) -> Result<Vec<String>, XError> {
    let atoms = &display.atoms;
    Ok(
        text(display, display.root, atoms._NET_DESKTOP_NAMES, atoms.UTF8_STRING)?
            .map_or_else(Vec::new, |names| names.split('\0').map(str::to_owned).collect()),
    )
}

/// The icon size the picker draws best from.
const ICON_SIDE: u32 = 32;

/// The icon in `_NET_WM_ICON`'s `cardinals` closest to [`ICON_SIDE`], as
/// GPUI draws it: blue, green, red, alpha; `None` when it holds none
/// whole.
pub(super) fn icon_from(cardinals: &[u32]) -> Option<Arc<RenderImage>> {
    let mut rest = cardinals;
    let mut best: Option<(u32, u32, &[u32])> = None;
    // Each icon is its width, its height, then its pixels row by row.
    while let [width, height, after @ ..] = rest {
        let Some(count) = width.checked_mul(*height).and_then(|count| usize::try_from(count).ok()) else {
            break;
        };
        let (Some(pixels), Some(next)) = (after.get(..count), after.get(count..)) else {
            break;
        };
        let closer = best.is_none_or(|(best_width, _, _)| width.abs_diff(ICON_SIDE) < best_width.abs_diff(ICON_SIDE));
        if count > 0 && closer {
            best = Some((*width, *height, pixels));
        }
        rest = next;
    }
    let (width, height, pixels) = best?;
    #[expect(
        clippy::big_endian_bytes,
        reason = "_NET_WM_ICON's alpha is its most significant byte"
    )]
    let bytes = pixels
        .iter()
        .flat_map(|argb| {
            let [alpha, red, green, blue] = argb.to_be_bytes();
            [blue, green, red, alpha]
        })
        .collect();
    RgbaImage::from_raw(width, height, bytes).map(|image| Arc::new(RenderImage::new(vec![Frame::new(image)])))
}

/// Why a window isn't on screen: `None` when it is `viewable`, else the
/// name of its workspace `desktop` among `names` when it has one.
pub(super) fn away_from(viewable: bool, desktop: Option<u32>, names: &[String]) -> Option<Away> {
    if viewable {
        return None;
    }
    let name = desktop
        .and_then(|desktop| usize::try_from(desktop).ok())
        .and_then(|desktop| names.get(desktop));
    Some(name.map_or(Away::Hidden, |name| Away::Workspace(name.clone())))
}

#[cfg(test)]
mod unit_tests {
    use core::iter;

    use super::*;

    /// An icon `side` pixels square, every pixel `argb`.
    fn icon(side: u32, argb: u32) -> Vec<u32> {
        let mut cardinals = vec![side, side];
        cardinals.extend(iter::repeat_n(
            argb,
            usize::try_from(side.checked_mul(side).unwrap()).unwrap(),
        ));
        cardinals
    }

    #[test]
    fn the_icon_closest_to_32_pixels_is_taken() {
        let cardinals = [icon(16, 0xff00_0000), icon(48, 0xff00_0000), icon(30, 0xff00_0000)].concat();

        let taken = icon_from(&cardinals).unwrap();

        assert_eq!(taken.size(0).width.0, 30_i32);
    }

    #[test]
    fn an_icons_pixels_are_drawn_blue_green_red_alpha() {
        let taken = icon_from(&icon(2, 0x8011_2233)).unwrap();

        assert_eq!(&taken.as_bytes(0).unwrap()[..4], [0x33_u8, 0x22, 0x11, 0x80]);
    }

    #[test]
    fn an_icon_cut_short_is_left_out() {
        let mut cardinals = [icon(16, 0xff00_0000), icon(32, 0xff00_0000)].concat();
        cardinals.pop();

        let taken = icon_from(&cardinals).unwrap();

        assert_eq!(taken.size(0).width.0, 16_i32);
    }

    #[test]
    fn no_icon_gives_none() {
        assert!(icon_from(&[]).is_none());
        assert!(icon_from(&[0, 0]).is_none());
    }

    #[test]
    fn a_viewable_window_is_on_screen() {
        assert_eq!(away_from(true, Some(3), &["1", "2", "3", "4"].map(str::to_owned)), None);
    }

    #[test]
    fn a_window_on_another_workspace_is_away_on_it() {
        let names = ["1", "2", "mail", "4"].map(str::to_owned);

        assert_eq!(
            away_from(false, Some(2), &names),
            Some(Away::Workspace("mail".to_owned()))
        );
    }

    #[test]
    fn a_window_hidden_with_no_named_workspace_is_hidden() {
        let names = ["1".to_owned()];

        assert_eq!(away_from(false, None, &names), Some(Away::Hidden));
        assert_eq!(away_from(false, Some(u32::MAX), &names), Some(Away::Hidden));
    }
}
