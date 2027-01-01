//! Small pictures of the monitors and windows for the picker, made on the
//! X server.

use alloc::sync::Arc;

use gpui::RenderImage;
use image::{Frame, RgbaImage};
use loaf_codecs::Size;
use x11rb::NONE;
use x11rb::connection::Connection as _;
use x11rb::protocol::render::{ConnectionExt as _, CreatePictureAux, PictOp, Picture, Transform};
use x11rb::protocol::xproto::{ConnectionExt as _, ImageFormat, ImageOrder, SubwindowMode, Window};

use super::display::{DEPTH, Display, Named as _, XError, unless_lost};
use crate::platform::screen_capture::picks::{Offer, Thumbnails};

/// The largest box a thumbnail is made in.
const THUMBNAIL_BOX: (u32, u32) = (320, 180);

/// RENDER's fixed point one: 16 bits of fraction.
const FIXED_ONE: i32 = 1 << 16;

/// Takes a picture of each monitor and of each window on screen in
/// `offer`, shrunk on the server and read back. A window that goes away
/// meanwhile has none.
///
/// # Errors
///
/// The server refused a request, or went away.
pub(super) fn take(display: &Display, offer: &Offer) -> Result<Thumbnails, XError> {
    let conn = &display.conn;
    let screen = conn.generate_id().named("RenderCreatePicture")?;
    conn.render_create_picture(
        screen,
        display.root,
        display.opaque_format,
        &CreatePictureAux::new().subwindowmode(SubwindowMode::INCLUDE_INFERIORS),
    )
    .named("RenderCreatePicture")?;
    conn.render_set_picture_filter(screen, b"best", &[])
        .named("RenderSetPictureFilter")?;
    let monitors = offer
        .monitors
        .iter()
        .map(|monitor| {
            let area = Area {
                x: monitor.x,
                y: monitor.y,
                width: monitor.width,
                height: monitor.height,
            };
            thumbnail(display, screen, area)
        })
        .collect::<Result<Vec<_>, _>>();
    conn.render_free_picture(screen).named("RenderFreePicture")?;
    let windows = offer
        .windows
        .iter()
        .map(|window| match window.away {
            Some(_) => Ok(None),
            None => window_thumbnail(display, window.id),
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Thumbnails {
        monitors: monitors?,
        windows,
    })
}

/// A part of a drawable, in its pixels.
#[derive(Clone, Copy)]
struct Area {
    /// The left edge.
    x: i16,
    /// The top edge.
    y: i16,
    /// The width.
    width: u16,
    /// The height.
    height: u16,
}

/// A picture of `window`; `None` when it went away or has no size.
fn window_thumbnail(display: &Display, window: Window) -> Result<Option<Arc<RenderImage>>, XError> {
    let taken = (|| {
        let conn = &display.conn;
        let attributes = conn
            .get_window_attributes(window)
            .named("GetWindowAttributes")?
            .reply()
            .named("GetWindowAttributes")?;
        let geometry = conn
            .get_geometry(window)
            .named("GetGeometry")?
            .reply()
            .named("GetGeometry")?;
        let Some(format) = display.visual_formats.get(&attributes.visual).copied() else {
            return Ok(None);
        };
        let source = conn.generate_id().named("RenderCreatePicture")?;
        conn.render_create_picture(
            source,
            window,
            format,
            &CreatePictureAux::new().subwindowmode(SubwindowMode::INCLUDE_INFERIORS),
        )
        .named("RenderCreatePicture")?
        .check()
        .named("RenderCreatePicture")?;
        conn.render_set_picture_filter(source, b"best", &[])
            .named("RenderSetPictureFilter")?;
        let area = Area {
            x: 0,
            y: 0,
            width: geometry.width,
            height: geometry.height,
        };
        let taken = thumbnail(display, source, area);
        conn.render_free_picture(source).named("RenderFreePicture")?;
        taken
    })();
    Ok(unless_lost(taken)?.flatten())
}

/// A picture of `area` of `source`, drawn shrunk; `None` when its size
/// has no thumbnail.
fn thumbnail(display: &Display, source: Picture, area: Area) -> Result<Option<Arc<RenderImage>>, XError> {
    let Some(size) = shrunk(area.width, area.height) else {
        return Ok(None);
    };
    let (Ok(width), Ok(height)) = (u16::try_from(size.width()), u16::try_from(size.height())) else {
        return Ok(None);
    };
    let conn = &display.conn;
    let pixmap = conn.generate_id().named("CreatePixmap")?;
    conn.create_pixmap(DEPTH, pixmap, display.root, width, height)
        .named("CreatePixmap")?;
    let target = conn.generate_id().named("RenderCreatePicture")?;
    conn.render_create_picture(target, pixmap, display.opaque_format, &CreatePictureAux::new())
        .named("RenderCreatePicture")?;
    // Each thumbnail pixel samples the source at the area's corner plus
    // its position scaled up.
    let scale = |content: u16, thumbnail: u16| {
        i32::from(content)
            .checked_mul(FIXED_ONE)
            .and_then(|scaled| scaled.checked_div(i32::from(thumbnail)))
            .unwrap_or(FIXED_ONE)
    };
    let to_fixed = |position: i16| i32::from(position).saturating_mul(FIXED_ONE);
    let transform = Transform {
        matrix11: scale(area.width, width),
        matrix12: 0,
        matrix13: to_fixed(area.x),
        matrix21: 0,
        matrix22: scale(area.height, height),
        matrix23: to_fixed(area.y),
        matrix31: 0,
        matrix32: 0,
        matrix33: FIXED_ONE,
    };
    conn.render_set_picture_transform(source, transform)
        .named("RenderSetPictureTransform")?;
    // Checked, so a window gone meanwhile fails here and not later.
    let drawn = conn
        .render_composite(PictOp::SRC, source, NONE, target, 0, 0, 0, 0, 0, 0, width, height)
        .named("RenderComposite")
        .and_then(|cookie| cookie.check().named("RenderComposite"));
    let image = drawn.and_then(|()| {
        conn.get_image(ImageFormat::Z_PIXMAP, pixmap, 0, 0, width, height, u32::MAX)
            .named("GetImage")?
            .reply()
            .named("GetImage")
    });
    conn.render_free_picture(target).named("RenderFreePicture")?;
    conn.free_pixmap(pixmap).named("FreePixmap")?;
    let mut pixels = image?.data;
    let lsb_first = conn.setup().image_byte_order == ImageOrder::LSB_FIRST;
    for pixel in pixels.as_chunks_mut::<4>().0 {
        // GPUI draws blue, green, red, alpha.
        if !lsb_first {
            pixel.reverse();
        }
        pixel[3] = u8::MAX;
    }
    Ok(RgbaImage::from_raw(size.width(), size.height(), pixels)
        .map(|image| Arc::new(RenderImage::new(vec![Frame::new(image)]))))
}

/// The size a thumbnail of `width` by `height` is made at: its shape
/// kept, within [`THUMBNAIL_BOX`].
fn shrunk(width: u16, height: u16) -> Option<Size> {
    let (width, height) = (u32::from(width), u32::from(height));
    let (box_width, box_height) = THUMBNAIL_BOX;
    let (shrunk_width, shrunk_height) = if width.checked_mul(box_height)? >= height.checked_mul(box_width)? {
        (box_width, height.checked_mul(box_width)?.checked_div(width)?)
    } else {
        (width.checked_mul(box_height)?.checked_div(height)?, box_height)
    };
    Size::new(shrunk_width.min(width).max(1), shrunk_height.min(height).max(1))
}
